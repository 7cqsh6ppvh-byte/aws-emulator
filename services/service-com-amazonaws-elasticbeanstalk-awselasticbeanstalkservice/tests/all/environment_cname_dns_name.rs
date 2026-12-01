// SPDX-License-Identifier: CC0-1.0

//! The CNAME an environment publishes, the PREFIX that value names, and the DNS
//! name that prefix forms — over the service's awsQuery HTTP surface.
//!
//! The rule under test: `EnvironmentDescription$CNAME` ("the URL to the CNAME for
//! this environment", target `DNSCname` @length 1..255, from
//! `smithy_query(query="operation", operation="DescribeEnvironments")`) names
//! EXACTLY the CNAME prefix the environment holds — the one the launch supplied,
//! or, for a launch that supplied none, the environment's own NAME, with no
//! further generated segment of its own. That prefix is the documented route back
//! to the environment: a client reads it out of the published value, hands it to
//! `CheckDNSAvailability` ("the fully qualified CNAME to reserve when
//! CreateEnvironment is called with the provided prefix") and is told the name is
//! taken, and the DNS name that prefix forms in the environment's Region —
//! `<prefix>.<region>.elasticbeanstalk.com` — is a name this emulator serves that
//! environment at, so a request naming it is answered for that environment.
//!
//! The rows span what the rule generalises over: whether the launch supplied the
//! CNAME prefix or left it to be generated, the prefix's length at both ends of
//! the `DNSCnamePrefix` @length(4, 63) bound, its case (a prefix is a host name
//! label, and DNS compares labels case-insensitively), and the Region — the same
//! prefix in two Regions is two names. The second test holds the one-holder
//! invariant: a launch whose environment name is a prefix another live environment
//! already holds takes a name of its own instead of a second claim on that one.
//!
//! WHERE the published value is reached is `published_environment_name.rs`'s and
//! `published_address_hosts.rs`'s subject — the socket this emulator serves the
//! environment plane on — so this suite asserts only that the value is that
//! address and spends its rows on the prefix it names.
//!
//! The HTTP harness (the router, the form encoder and the XML element reader) is
//! the shared one `lifecycle.rs` owns, so this suite adds no second copy of it.

use crate::harness::{wait_for_status, Answer, Emulator, SOLUTION_STACK};
use crate::lifecycle::{assert_published_cname, CNAME_ZONE, TEST_REGION};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every environment below is launched under.
const APPLICATION: &str = "cname-prefix-app";

/// The modelled length bounds of `DNSCname`, the shape the member targets.
const DNS_CNAME_LENGTH: std::ops::RangeInclusive<usize> = 1..=255;

/// The shortest `CNAMEPrefix` the model admits (`DNSCnamePrefix` @length 4..63).
const SHORTEST_PREFIX: &str = "abcd";

/// The status this emulator answers a request it serves an environment at whose
/// environment runs no application: the status a proxy answers for a request it
/// has no upstream for (`src/service/environment_plane.rs`,
/// `NO_APPLICATION_STATUS`) — an answer for that environment, as opposed to the
/// 404 a name no environment of this store holds is answered with.
const NO_APPLICATION_STATUS: u16 = 502;

/// And the status a name no environment of this store holds is answered with
/// (same module, `NOT_SERVED_STATUS`).
const NOT_SERVED_STATUS: u16 = 404;

/// One launch, and the prefix the value it publishes must name.
struct PrefixRow {
    case: &'static str,
    region: &'static str,
    environment_name: &'static str,
    /// The `CNAMEPrefix` the launch supplies, or `None` for a launch that leaves
    /// it to be generated ("if not specified, the CNAME is generated
    /// automatically by appending a random alphanumeric string to the environment
    /// name").
    cname_prefix: Option<String>,
}

/// The rows, one per form the rule generalises over.
fn rows() -> Vec<PrefixRow> {
    vec![
        PrefixRow {
            case: "a supplied prefix",
            region: TEST_REGION,
            environment_name: "cname-prefix-supplied",
            cname_prefix: Some("cname-prefix-supplied-site".to_string()),
        },
        PrefixRow {
            case: "a generated prefix",
            region: TEST_REGION,
            environment_name: "cname-prefix-generated",
            cname_prefix: None,
        },
        PrefixRow {
            case: "a prefix at the length trait's minimum",
            region: TEST_REGION,
            environment_name: "cname-prefix-min",
            cname_prefix: Some(SHORTEST_PREFIX.to_string()),
        },
        PrefixRow {
            case: "a prefix at the length trait's maximum",
            region: TEST_REGION,
            environment_name: "cname-prefix-max",
            cname_prefix: Some("q".repeat(63)),
        },
        PrefixRow {
            case: "a prefix in mixed case",
            region: TEST_REGION,
            environment_name: "cname-prefix-mixed",
            cname_prefix: Some("Cname-Prefix-Mixed-Case".to_string()),
        },
        PrefixRow {
            // The same prefix in two Regions is two names, which is why the
            // Region is part of the name.
            case: "another Region",
            region: "eu-central-1",
            environment_name: "cname-prefix-elsewhere",
            cname_prefix: Some("cname-prefix-supplied-site".to_string()),
        },
        PrefixRow {
            // A generated prefix in another Region, so the generated half of the
            // rule is asserted outside this suite's own Region too.
            case: "a generated prefix in another Region",
            region: "eu-central-1",
            environment_name: "cname-prefix-generated-elsewhere",
            cname_prefix: None,
        },
    ]
}

/// Call `action` signed for `region`, failing the named case unless it answered
/// 200.
async fn ok_in(
    emulator: &Emulator,
    case: &str,
    region: &str,
    action: &str,
    params: &[(&str, &str)],
) -> Answer {
    let answer = emulator.call_in_region(region, action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from {action}, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// The `CNAME` `DescribeEnvironments` reports for the environment
/// `environment_name` in `region`.
async fn published_cname(
    emulator: &Emulator,
    case: &str,
    region: &str,
    environment_name: &str,
) -> String {
    ok_in(
        emulator,
        case,
        region,
        "DescribeEnvironments",
        &[("EnvironmentNames.member.1", environment_name)],
    )
    .await
    .expect("Environments/member/CNAME", case)
    .to_string()
}

/// What a request naming the host `host` is answered with: a client that resolved
/// that name to this emulator, carrying no credential of any kind and nothing but
/// the name to say which environment the request is for.
async fn answered_at(emulator: &Emulator, host: &str) -> Answer {
    emulator.get_url(&format!("http://{host}/")).await
}

/// RULE: the published `CNAME` names exactly the CNAME prefix the environment
/// holds — the supplied one, or the environment's own name for a launch that
/// supplied none — that prefix is reported taken by `CheckDNSAvailability`, and the
/// DNS name it forms in the environment's Region is a name this emulator serves
/// that environment at.
#[tokio::test]
async fn the_published_cname_names_the_prefix_the_environment_holds() {
    let emulator = Emulator::new();
    ok_in(
        &emulator,
        "setup",
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    for row in rows() {
        let case = row.case;
        let mut params: Vec<(&str, &str)> = vec![
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", row.environment_name),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        if let Some(prefix) = row.cname_prefix.as_deref() {
            params.push(("CNAMEPrefix", prefix));
        }
        ok_in(&emulator, case, row.region, "CreateEnvironment", &params).await;
        // The environment is assigned what its launch reserved once the
        // provisioning has finished — waited for as the CONDITION the environment
        // reaches, never as a fixed time.
        wait_for_status(
            &emulator,
            case,
            row.environment_name,
            eb::state::STATUS_READY,
        )
        .await;
        let cname = published_cname(&emulator, case, row.region, row.environment_name).await;

        // The prefix the environment holds: the one the launch supplied, or — for
        // a launch that supplied none — the environment's own NAME, with no
        // further generated segment of this service's own. As ONE DNS label, since
        // a prefix is a host name label and this service folds it the same way it
        // compares it.
        let prefix = row
            .cname_prefix
            .clone()
            .unwrap_or_else(|| row.environment_name.to_string());
        let label = service_common::data_plane_addressing::dns_label(&prefix);

        // The published value is within the member's modelled length and is the
        // address this emulator answers this prefix at in this Region, which the
        // shared assertion spells out.
        assert!(
            DNS_CNAME_LENGTH.contains(&cname.len()),
            "case {case:?}: expected a CNAME within the modelled {DNS_CNAME_LENGTH:?}, got {} in \
             {cname:?}",
            cname.len()
        );
        assert_published_cname(case, &cname, row.region, &prefix);

        // And what it NAMES: exactly that prefix, read back the one way this
        // service reads a published value, with nothing appended to it.
        let (named_region, named_prefix) =
            eb::state::environment_address_parts(&cname).unwrap_or_else(|| {
                panic!("case {case:?}: expected the published value to name a prefix, got {cname:?}")
            });
        assert_eq!(
            (named_region, named_prefix),
            (row.region, label.as_str()),
            "case {case:?}: the published value must name this prefix in this Region, got \
             {cname:?}"
        );

        // The documented route back: the prefix is one `CheckDNSAvailability`
        // accepts, and this environment holds it, so the report says the name is
        // not available and reserves none for this caller.
        assert!(
            named_prefix.chars().count() >= SHORTEST_PREFIX.len()
                && eb::state::is_legal_cname_prefix(named_prefix),
            "case {case:?}: expected a usable CNAME prefix to recover, got {named_prefix:?}"
        );
        let checked = ok_in(
            &emulator,
            case,
            row.region,
            "CheckDNSAvailability",
            &[("CNAMEPrefix", named_prefix)],
        )
        .await;
        assert_eq!(
            checked.value("Available"),
            Some("false"),
            "case {case:?}: the prefix this environment holds must not be available, got body {}",
            checked.body
        );
        assert!(
            checked.value("FullyQualifiedCNAME").is_none(),
            "case {case:?}: a prefix that is not available reserves no name, got body {}",
            checked.body
        );

        // And the DNS name that prefix forms in this Region is one this emulator
        // SERVES the environment at: a request naming it is answered for this
        // environment, which runs no application here.
        let formed = format!("{named_prefix}.{}.{CNAME_ZONE}", row.region);
        let answered = answered_at(&emulator, &formed).await;
        assert_eq!(
            answered.status, NO_APPLICATION_STATUS,
            "case {case:?}: a request naming {formed:?} must be answered for the environment \
             holding that prefix, got {} and body {}",
            answered.status, answered.body
        );
        // A prefix no environment of this store holds is answered by nothing,
        // which is what makes the answer above this environment's.
        let unheld = format!("{named_prefix}-unheld.{}.{CNAME_ZONE}", row.region);
        let answered = answered_at(&emulator, &unheld).await;
        assert_eq!(
            answered.status, NOT_SERVED_STATUS,
            "case {case:?}: a prefix no environment holds must be served nothing, got {} for \
             {unheld:?}",
            answered.status
        );

        // Every read reports the same value: it is the environment's, not the
        // reading caller's.
        assert_eq!(
            published_cname(&emulator, case, row.region, row.environment_name).await,
            cname,
            "case {case:?}: every read must report the same published value"
        );
    }
}

/// RULE at the one-holder invariant: a launch that supplied no `CNAMEPrefix` holds
/// its environment's own name, and where ANOTHER live environment already holds
/// that name as its prefix the launch takes a prefix of its own — since two
/// environments can neither reserve nor answer at one name — leaving the holder's
/// own name where it was.
#[tokio::test]
async fn a_generated_prefix_another_environment_holds_is_not_taken_twice() {
    let case = "a generated prefix another environment holds";
    let emulator = Emulator::new();
    ok_in(
        &emulator,
        case,
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;
    // The holder takes, as its own supplied prefix, the name the second launch's
    // environment is called.
    let contested = "cname-prefix-contested";
    ok_in(
        &emulator,
        case,
        TEST_REGION,
        "CreateEnvironment",
        &[
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", "cname-prefix-holder"),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
            ("CNAMEPrefix", contested),
        ],
    )
    .await;
    wait_for_status(
        &emulator,
        case,
        "cname-prefix-holder",
        eb::state::STATUS_READY,
    )
    .await;
    let held = published_cname(&emulator, case, TEST_REGION, "cname-prefix-holder").await;
    assert_published_cname(case, &held, TEST_REGION, contested);

    // The launch that names no prefix, whose environment is called exactly that.
    ok_in(
        &emulator,
        case,
        TEST_REGION,
        "CreateEnvironment",
        &[
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", contested),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ],
    )
    .await;
    wait_for_status(&emulator, case, contested, eb::state::STATUS_READY).await;
    let generated = published_cname(&emulator, case, TEST_REGION, contested).await;
    let (_region, generated_prefix) = eb::state::environment_address_parts(&generated)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the second launch to name a prefix, got {generated:?}")
        });
    assert_ne!(
        generated_prefix, contested,
        "case {case:?}: the prefix another environment holds must not be taken twice, got \
         {generated:?}"
    );
    assert_eq!(
        published_cname(&emulator, case, TEST_REGION, "cname-prefix-holder").await,
        held,
        "case {case:?}: the holder's own value must stay where it was"
    );
    // Both prefixes are held, each by the environment that took it, and each is
    // answered for that environment.
    for (which, value) in [("the holder", &held), ("the second launch", &generated)] {
        let (_region, prefix) =
            eb::state::environment_address_parts(value).unwrap_or_else(|| {
                panic!("case {case:?}: expected {which} to name a prefix, got {value:?}")
            });
        let checked = ok_in(
            &emulator,
            case,
            TEST_REGION,
            "CheckDNSAvailability",
            &[("CNAMEPrefix", prefix)],
        )
        .await;
        assert_eq!(
            checked.value("Available"),
            Some("false"),
            "case {case:?}: the prefix {which} holds must not be available, got body {}",
            checked.body
        );
        let answered = answered_at(&emulator, &format!("{prefix}.{TEST_REGION}.{CNAME_ZONE}")).await;
        assert_eq!(
            answered.status, NO_APPLICATION_STATUS,
            "case {case:?}: the name {which}'s prefix forms must be answered for its own \
             environment, got {} and body {}",
            answered.status, answered.body
        );
    }
}
