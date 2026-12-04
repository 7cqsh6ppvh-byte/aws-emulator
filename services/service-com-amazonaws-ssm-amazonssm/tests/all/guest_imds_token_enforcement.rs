// SPDX-License-Identifier: CC0-1.0

//! The ENFORCEMENT BOUNDARY of a managed node's own instance metadata service, observed the way
//! a client observes anything that happens inside an instance: a Run Command invocation whose
//! script makes the reads and prints what the client it made them with reported, with Systems
//! Manager, Amazon EC2 and IAM on one engine ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test, in two halves:
//!
//! * A node's metadata service serves a read presenting no session token exactly when the
//!   `HttpTokens` the instance runs with NOW is `optional`, and refuses it with HTTP 401 when
//!   that member is `required` — "if the state is `required`, you must send a session token with
//!   any instance metadata retrieval requests" (`InstanceMetadataOptionsResponse$HttpTokens`) —
//!   so a `ModifyInstanceMetadataOptions` that changes the member changes what the guest is
//!   answered, in either direction, while a read presenting a token the service issued stays
//!   served.
//! * A token request is answered with a token exactly when the lifetime it states is inside the
//!   range the service issues one for, and refused with HTTP 400 and NO TOKEN AT ALL otherwise:
//!   the lifetime header's value is "the lifetime of the token, in seconds. The maximum is
//!   21,600 seconds (6 hours)" (Amazon EC2 User Guide, "Use IMDSv2"), and the shortest lifetime
//!   a token is issued for is one second.
//!
//! Why a client cares: a client that hardens its instances by requiring IMDSv2 verifies the
//! hardening FROM the instance, after flipping the member on an instance that is already
//! running, and every modern SDK on an instance asks for a token before it reads anything — so a
//! guest that keeps answering the mode its launch chose, or that hands back a token for a
//! lifetime the service issues none for, breaks both.
//!
//! The rows span what each half generalises over: for the mode, the DIRECTION the modify moves
//! it in (to `optional`, to `required`, and back) and whether the read presents a token; for the
//! lifetime, each published bound of the range and one past it, a value well inside it, one far
//! above and a negative one.
//!
//! What is pinned elsewhere and not re-asserted here: the mode an instance's own LAUNCH chose,
//! and the status of a read, of a token request at the longest lifetime and of one past it, are
//! [`super::guest_shell_utilities`]'s table; what the service publishes AT each path, and the
//! body beside each status, are [`super::guest_metadata_read_status`]'s. Neither moves an
//! instance between modes after it is running, and neither asks whether a refused token request
//! issued a token — which is what the second half below reads back through the node that
//! requires one.

use std::time::{Duration, Instant};

use service_common::instance_metadata_service::{
    LONGEST_TOKEN_LIFETIME, SHORTEST_TOKEN_LIFETIME,
};

use super::ec2_instance_managed_nodes::{launched_long_enough_ago, Emulator, AL2023_NAME_PATTERN};
use super::guest_instance_profile_identity::{
    metadata, online, profile_carrying_role, settled_invocation,
};

/// How long a case looks for the metadata options of an instance to reach the state the clock
/// owes them, far longer than the span that move takes.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look-again cycle pauses.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// `InstanceMetadataOptionsResponse$State` once "the parameter modifications are successfully
/// applied to the instance", which is the state a read of the guest is made against.
const APPLIED: &str = "applied";

/// The two words `HttpTokens` carries (`InstanceMetadataOptionsResponse$HttpTokens`).
const REQUIRED: &str = "required";
const OPTIONAL: &str = "optional";

/// The metadata options `DescribeInstances` reports for `instance_id`: the state the last change
/// to them is in, and the `HttpTokens` the instance runs with.
async fn reported_options(emulator: &Emulator, case: &str, instance_id: &str) -> (String, String) {
    let body = emulator
        .ec2(case, "DescribeInstances", &[("InstanceId.1", instance_id)])
        .await;
    let options = Emulator::answered(&body, "metadataOptions").unwrap_or_else(|| {
        panic!("case {case:?}: expected the instance to report its metadata options: {body}")
    });
    (
        Emulator::answered(&options, "state").unwrap_or_default(),
        Emulator::answered(&options, "httpTokens").unwrap_or_default(),
    )
}

/// Ask for `http_tokens` on `instance_id` and look until the API reports the change applied, so
/// the guest is read against options that are in force rather than still on their way: "when you
/// modify the parameters on a running instance, the API responds with a state of `pending`"
/// (`InstanceMetadataOptionsResponse$State`).
async fn apply_http_tokens(emulator: &Emulator, case: &str, instance_id: &str, http_tokens: &str) {
    emulator
        .ec2(
            case,
            "ModifyInstanceMetadataOptions",
            &[("InstanceId", instance_id), ("HttpTokens", http_tokens)],
        )
        .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (state, reported) = reported_options(emulator, case, instance_id).await;
        if state == APPLIED {
            assert_eq!(
                reported, http_tokens,
                "case {case:?}: expected the applied options to report HttpTokens \
                 {http_tokens:?}, got {reported:?}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the metadata options to be applied, still {state:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Run `commands` in the node's guest through Run Command and answer the LINES they wrote, once
/// the agent in that guest has brought the invocation to a terminal status.
///
/// The invocation's own success is asserted here: a script whose commands the guest did not
/// perform has nothing to read, so every case below starts from the script having run to
/// completion with its own exit status.
async fn probe(
    emulator: &Emulator,
    case: &str,
    instance_id: &str,
    commands: &[String],
) -> Vec<String> {
    let invocation = settled_invocation(emulator, case, instance_id, commands).await;
    assert_eq!(
        (
            invocation["Status"].as_str(),
            invocation["ResponseCode"].as_i64()
        ),
        (Some("Success"), Some(0)),
        "case {case:?}: expected the probe to run to completion in the guest, got {invocation}"
    );
    invocation["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// One move of the node's metadata options, made while the instance is already running and
/// already a managed node.
#[derive(Debug)]
struct Mode {
    /// What the case is.
    case: &'static str,
    /// The `HttpTokens` the modify asks for.
    requested: &'static str,
}

/// The moves one node is put through, in the order a case walks them: the rows differ in the
/// DIRECTION the change goes, which is what this half of the rule generalises over — and the last
/// row flips back, so what the guest enforces is the mode in force NOW rather than the strictest
/// one the instance was ever put in.
const MODES: &[Mode] = &[
    Mode {
        case: "a modify that makes the session token optional",
        requested: OPTIONAL,
    },
    Mode {
        case: "a modify that requires the session token",
        requested: REQUIRED,
    },
    Mode {
        case: "a modify back to optional, after the node required a token",
        requested: OPTIONAL,
    },
];

/// The script one mode's probe runs: a token request, a read presenting no token and a read
/// presenting that token — each saving its answer to a file of the machine's own storage, asking
/// the client to write the response code, and printing the pair, which is the shape every
/// in-guest metadata probe is written in.
fn mode_script() -> Vec<String> {
    vec![
        format!("IMDS={}", metadata()),
        format!(
            "TOKEN=$(curl -s -X PUT \"$IMDS/latest/api/token\" \
             -H \"X-aws-ec2-metadata-token-ttl-seconds: {LONGEST_TOKEN_LIFETIME}\")"
        ),
        "PLAIN=$(curl -s -o /tmp/plain -w \"%{http_code}\" \
         \"$IMDS/latest/meta-data/instance-id\")"
            .to_string(),
        "echo \"plain $PLAIN [$(cat /tmp/plain)]\"".to_string(),
        "HELD=$(curl -s -o /tmp/held -w \"%{http_code}\" \
         -H \"X-aws-ec2-metadata-token: $TOKEN\" \"$IMDS/latest/meta-data/instance-id\")"
            .to_string(),
        "echo \"token $HELD [$(cat /tmp/held)]\"".to_string(),
    ]
}

/// RULE: a token-less metadata read inside the guest is served exactly when the instance's
/// `HttpTokens` is `optional` and refused `401` when it is `required` — so a modify of that
/// member on a running node changes what its guest is answered, in either direction, while a read
/// presenting a token the service issued is served either way.
#[tokio::test]
async fn a_modify_of_the_token_mode_changes_what_the_guest_is_answered() {
    let case = "a node read after each modify of its metadata options";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile =
        profile_carrying_role(&emulator, case, "imds-mode-profile", "imds-mode-role").await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;

    for mode in MODES {
        let case = mode.case;
        // The modify asserts the API reports the member it asked for, applied, so the mode the
        // guest is read against is that word.
        apply_http_tokens(&emulator, case, &instance, mode.requested).await;
        let requires_token = mode.requested == REQUIRED;

        let lines = probe(&emulator, case, &instance, &mode_script()).await;
        let expected = vec![
            if requires_token {
                "plain 401 []".to_string()
            } else {
                format!("plain 200 [{instance}]")
            },
            format!("token 200 [{instance}]"),
        ];
        assert_eq!(
            lines, expected,
            "case {case:?}: with HttpTokens {:?}, expected the guest's reads to report \
             {expected:?}, got {lines:?}",
            mode.requested
        );
    }
}

/// One token request a script inside the guest makes.
#[derive(Debug)]
struct Lifetime {
    /// What the case is.
    case: String,
    /// The value the request's lifetime header states.
    stated: String,
    /// Whether the service issues a token for it.
    issued: bool,
}

/// The lifetimes one script asks a token for, one row per class: each published bound of the
/// range the service issues a token for and one past it, a value well inside it, one far above it
/// and a negative one.
///
/// The bounds are the service's own published range rather than numbers written here, so this
/// table and the range it is about cannot drift apart; that range is the lifetime header's, whose
/// value is "the lifetime of the token, in seconds. The maximum is 21,600 seconds (6 hours)"
/// (Amazon EC2 User Guide, "Use IMDSv2"), the shortest lifetime a token is issued for being one
/// second.
fn lifetimes() -> Vec<Lifetime> {
    let row = |case: &str, stated: i64, issued: bool| Lifetime {
        case: format!("{case} ({stated} second(s))"),
        stated: stated.to_string(),
        issued,
    };
    vec![
        row(
            "the shortest lifetime a token is issued for",
            SHORTEST_TOKEN_LIFETIME,
            true,
        ),
        row(
            "one second below that shortest lifetime",
            SHORTEST_TOKEN_LIFETIME - 1,
            false,
        ),
        row("a negative lifetime", -SHORTEST_TOKEN_LIFETIME, false),
        row(
            "a lifetime well inside the range, as an SDK's own token request states",
            LONGEST_TOKEN_LIFETIME / 6,
            true,
        ),
        row(
            "the longest lifetime the header publishes",
            LONGEST_TOKEN_LIFETIME,
            true,
        ),
        row(
            "one second past that longest lifetime",
            LONGEST_TOKEN_LIFETIME + 1,
            false,
        ),
        row(
            "a lifetime far above the longest",
            LONGEST_TOKEN_LIFETIME * 10,
            false,
        ),
    ]
}

/// RULE: a token request is answered with a token exactly when the lifetime it states is inside
/// the range the service issues one for, and refused `400` with NO token otherwise — so a read
/// presenting what such a request came back with is refused on a node that requires a token.
#[tokio::test]
async fn a_token_is_issued_only_for_a_lifetime_inside_the_published_range() {
    let case = "the lifetimes one node's token requests state";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile =
        profile_carrying_role(&emulator, case, "imds-ttl-profile", "imds-ttl-role").await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;
    // The node is put in the mode where the TOKEN is what decides a read, so WHETHER a request was
    // answered with one is observable in the read that presents what came back — not only in the
    // status of the request itself.
    apply_http_tokens(&emulator, case, &instance, REQUIRED).await;

    let rows = lifetimes();
    let mut commands = vec![format!("IMDS={}", metadata())];
    for (index, lifetime) in rows.iter().enumerate() {
        commands.push(format!(
            "CODE=$(curl -s -o /tmp/token.{index} -w \"%{{http_code}}\" -X PUT \
             \"$IMDS/latest/api/token\" \
             -H \"X-aws-ec2-metadata-token-ttl-seconds: {}\")",
            lifetime.stated
        ));
        commands.push(format!("TOKEN=$(cat /tmp/token.{index})"));
        commands.push(format!(
            "READ=$(curl -s -o /tmp/read.{index} -w \"%{{http_code}}\" \
             -H \"X-aws-ec2-metadata-token: $TOKEN\" \"$IMDS/latest/meta-data/instance-id\")"
        ));
        commands.push(format!(
            "echo \"{index} $CODE $READ [$(cat /tmp/read.{index})]\""
        ));
    }

    let lines = probe(&emulator, case, &instance, &commands).await;
    assert_eq!(
        lines.len(),
        rows.len(),
        "case {case:?}: expected one line per token request, got {lines:?}"
    );
    for (index, lifetime) in rows.iter().enumerate() {
        let case = &lifetime.case;
        let expected = if lifetime.issued {
            format!("{index} 200 200 [{instance}]")
        } else {
            format!("{index} 400 401 []")
        };
        assert_eq!(
            lines[index], expected,
            "case {case:?}: a request stating {:?} expected to report {expected:?}, got {:?} \
             (whole probe {lines:?})",
            lifetime.stated, lines[index]
        );
    }
}
