// SPDX-License-Identifier: CC0-1.0

//! The RESPONSE CODE a program inside a managed node's guest reads off its own instance
//! metadata read, observed the way a client observes anything that happens inside an instance —
//! a Run Command invocation whose script makes the read and prints what the client it made it
//! with reported — with Systems Manager, Amazon EC2 and IAM on one engine
//! ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test: the metadata client inside a node's guest reports what the transfer it made
//! came to wherever the invocation asks it to (`-w`/`--write-out`), so `%{http_code}` carries
//! the status the node's metadata service answered that request with — the served status for a
//! path it publishes a value at, and the status it refuses the request with otherwise — while
//! the value itself goes where the invocation said to put it (`-o`). A script therefore decides
//! what to do next on the code of its own metadata read, which is how every in-guest credential
//! probe is written.
//!
//! Why a client cares: a script that reads the response code of its metadata read and goes no
//! further unless it is the served one does nothing at all when the client reports no code, and
//! the whole in-guest credential chain hangs off exactly that read.
//!
//! The rows differ along what the rule generalises over: the CLASS of answer the read gets — a
//! value the service publishes, a path it publishes nothing at, a read presenting no session
//! token where the node requires one, a method the addressed path does not take, and a token
//! request that does not state the lifetime it asks for — and, within the served class, two
//! different categories so the rule is not read off one path.
//!
//! The reported invocation is the other half of what such a probe needs and is asserted here
//! too: the agent in the guest brings the invocation to a TERMINAL status carrying the response
//! code the script ended on and the streams it wrote, both for a script that succeeds and for
//! one that fails.

use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, AL2023_NAME_PATTERN,
};
use super::guest_instance_profile_identity::{
    online, profile_carrying_role, settled_invocation, TERMINAL,
};

/// The metadata service's own address, read from the service that publishes it to its guest
/// rather than written here, with the scheme a documented read names it under.
fn metadata() -> String {
    format!("http://{}", ec2::state::metadata_address())
}

/// What one read of the node's metadata service is answered with.
#[derive(Debug, Clone, Copy)]
enum Answered {
    /// The name of the role the node's instance profile carries.
    RoleName,
    /// The node's own instance id.
    InstanceId,
    /// Nothing: the body of a refused read is the service's own error page, which the metadata
    /// service of a node publishes none of.
    Nothing,
}

/// One read a script inside the guest makes, and what the metadata service answers it with.
#[derive(Debug)]
struct Read {
    /// What the case is.
    case: &'static str,
    /// The words of the read after the client's own name: `$IMDS` is the metadata address the
    /// script holds and `$TOKEN` the session token it asked for first.
    words: &'static str,
    /// The response code the metadata service answers the read with, in the three-digit form
    /// `%{http_code}` is documented to carry it in.
    status: &'static str,
    /// What the read saves.
    body: Answered,
}

/// The reads one script makes, one per class of answer.
///
/// The statuses are the ones the Amazon EC2 User Guide publishes for a request to the instance
/// metadata service ("Instance metadata and user data": a served read, a category the service
/// holds nothing at, a read without a valid session token where the instance requires one, a
/// method the addressed path does not take, and a token request that states no lifetime).
const READS: &[Read] = &[
    Read {
        case: "the role listing, which is what an in-guest credential probe reads first",
        words: "-H \"X-aws-ec2-metadata-token: $TOKEN\" \
                \"$IMDS/latest/meta-data/iam/security-credentials/\"",
        status: "200",
        body: Answered::RoleName,
    },
    Read {
        case: "another category the node publishes a value at",
        words: "-H \"X-aws-ec2-metadata-token: $TOKEN\" \"$IMDS/latest/meta-data/instance-id\"",
        status: "200",
        body: Answered::InstanceId,
    },
    Read {
        case: "credentials under a name that is not the role's, which nothing is published at",
        words: "-H \"X-aws-ec2-metadata-token: $TOKEN\" \
                \"$IMDS/latest/meta-data/iam/security-credentials/not-the-role\"",
        status: "404",
        body: Answered::Nothing,
    },
    Read {
        case: "a read presenting no session token on a node that requires one",
        words: "\"$IMDS/latest/meta-data/instance-id\"",
        status: "401",
        body: Answered::Nothing,
    },
    Read {
        case: "a read of the token path, which takes the token request's method alone",
        words: "-H \"X-aws-ec2-metadata-token: $TOKEN\" \"$IMDS/latest/api/token\"",
        status: "405",
        body: Answered::Nothing,
    },
    Read {
        case: "a token request that does not state the lifetime it asks for",
        words: "-X PUT \"$IMDS/latest/api/token\"",
        status: "400",
        body: Answered::Nothing,
    },
];

/// RULE: a metadata read inside the guest reports the status the metadata service answered it
/// with wherever the invocation asks for it, and saves the value where it was told to.
#[tokio::test]
async fn an_in_guest_metadata_read_reports_the_status_the_service_answered() {
    let case = "the metadata reads of one in-guest probe";
    let role_name = "imds-read-status-role";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile =
        profile_carrying_role(&emulator, case, "imds-read-status-profile", role_name).await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;

    // One script making every read: each saves its answer to a file of the machine's own
    // storage, asks the client to write the response code, and prints the pair — which is
    // exactly the shape of the probes that read credentials from inside an instance.
    let mut commands = vec![
        format!("IMDS={}", metadata()),
        "TOKEN=$(curl -s -X PUT \"$IMDS/latest/api/token\" \
         -H \"X-aws-ec2-metadata-token-ttl-seconds: 21600\")"
            .to_string(),
    ];
    for (index, read) in READS.iter().enumerate() {
        commands.push(format!(
            "CODE=$(curl -s -o /tmp/read.{index} -w \"%{{http_code}}\" {})",
            read.words
        ));
        commands.push(format!(
            "echo \"{index} $CODE [$(cat /tmp/read.{index})]\""
        ));
    }

    let invocation = settled_invocation(&emulator, case, &instance, &commands).await;
    let reported = invocation["Status"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        reported, "Success",
        "case {case:?}: expected the script to run to completion, got {invocation}"
    );
    assert_eq!(
        invocation["ResponseCode"].as_i64(),
        Some(0),
        "case {case:?}: expected the script's own exit status, got {invocation}"
    );
    let written = invocation["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(
        lines.len(),
        READS.len(),
        "case {case:?}: expected one line per read, got {written:?}"
    );
    for (index, read) in READS.iter().enumerate() {
        let case = read.case;
        let line = lines[index];
        let expected_body = match read.body {
            Answered::RoleName => role_name.to_string(),
            Answered::InstanceId => instance.clone(),
            Answered::Nothing => String::new(),
        };
        let expected = format!("{index} {} [{expected_body}]", read.status);
        assert_eq!(
            line, expected,
            "case {case:?}: expected the read to report {expected:?}, got {line:?} \
             (whole read {written:?})"
        );
    }
}

/// RULE: the agent in the guest brings the invocation to a terminal status carrying the response
/// code the script ended on and the streams it wrote — whatever the script came to.
#[tokio::test]
async fn an_invocation_reports_the_status_and_response_code_the_script_ended_on() {
    // (what the case is, the script, whether it is to succeed)
    let rows: &[(&str, &[&str], bool)] = &[
        (
            "a script whose every command the guest performs",
            &["echo delivered"],
            true,
        ),
        (
            "a script whose last command names a program the guest has none of",
            &["echo delivered", "definitely-not-a-program-of-this-guest"],
            false,
        ),
    ];
    for (case, script, succeeding) in rows {
        let emulator = Emulator::new();
        let image = emulator.image(case, AL2023_NAME_PATTERN).await;
        let profile = profile_carrying_role(
            &emulator,
            case,
            "imds-invocation-profile",
            "imds-invocation-role",
        )
        .await;
        let instance = emulator.launch(case, &image, Some(&profile)).await;
        emulator.launched_ago(&instance, launched_long_enough_ago());
        online(&emulator, case, &instance).await;

        let commands: Vec<String> = script.iter().map(|line| (*line).to_string()).collect();
        let invocation = settled_invocation(&emulator, case, &instance, &commands).await;
        let reported = invocation["Status"].as_str().unwrap_or_default().to_string();
        assert!(
            TERMINAL.contains(&reported.as_str()),
            "case {case:?}: expected a terminal status, got {reported:?}: {invocation}"
        );
        let code = invocation["ResponseCode"].as_i64().unwrap_or_default();
        if *succeeding {
            assert_eq!(
                (reported.as_str(), code),
                ("Success", 0),
                "case {case:?}: expected the script's own success, got {invocation}"
            );
            assert_eq!(
                invocation["StandardOutputContent"].as_str(),
                Some("delivered\n"),
                "case {case:?}: expected what the script wrote, got {invocation}"
            );
        } else {
            assert_eq!(
                reported, "Failed",
                "case {case:?}: expected the script's own failure, got {invocation}"
            );
            assert_ne!(
                code, 0,
                "case {case:?}: expected a non-zero response code, got {invocation}"
            );
            assert!(
                !invocation["StandardErrorContent"]
                    .as_str()
                    .unwrap_or_default()
                    .is_empty(),
                "case {case:?}: expected a diagnostic beside the failure, got {invocation}"
            );
        }
    }
}
