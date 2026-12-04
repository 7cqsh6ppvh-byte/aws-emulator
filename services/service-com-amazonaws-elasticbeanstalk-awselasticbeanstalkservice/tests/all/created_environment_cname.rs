// SPDX-License-Identifier: CC0-1.0

//! The `CNAME` the call that LAUNCHES an environment answers with, over this
//! service's awsQuery surface.
//!
//! RULE: a launch resolves the CNAME its prefix forms — the `CNAMEPrefix` the
//! request stated, or the one generated from the environment's own name for a
//! request that stated none — in the call that accepts it, so the
//! `EnvironmentDescription` that call answers with CARRIES that `CNAME`
//! (`EnvironmentDescription$CNAME`, "the URL to the CNAME for this environment",
//! target `DNSCname` @length 1..255) and every later read of the environment
//! reports the same value. One name is held by one live environment, so the name
//! the launch published is exactly the one `CheckDNSAvailability` then reports the
//! prefix as taken for and the one a second launch asking for that prefix is
//! refused by name for.
//!
//! The rows span what the rule generalises over: whether the request stated a
//! prefix or left it to be generated, the prefix's length at both ends of the
//! `DNSCnamePrefix` @length(4, 63) bound and one length between them, its case
//! (a prefix is a host name label, and DNS compares labels case-insensitively),
//! and the Region the launch is addressed to (the same prefix in two Regions is
//! two names).
//!
//! `launch_phase_guard.rs` holds the same rule across the launch's own
//! transition, and `published_environment_name.rs` the FORM of the published
//! value; this suite is about the launching call's own answer.

use crate::lifecycle::{
    assert_published_cname, wait_for_status, Answer, Emulator, SOLUTION_STACK, TEST_REGION,
};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every row launches under.
const APPLICATION: &str = "created-cname-app";

/// The modelled length bounds of `DNSCname`, the shape
/// `EnvironmentDescription$CNAME` targets (@length min 1 max 255).
const DNS_CNAME_LENGTH: std::ops::RangeInclusive<usize> = 1..=255;

/// One row: the Region the launch is addressed to, the environment it launches
/// and the `CNAMEPrefix` it states, if any.
struct Row {
    case: &'static str,
    region: &'static str,
    environment_name: &'static str,
    cname_prefix: Option<String>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a prefix the request stated",
            region: TEST_REGION,
            environment_name: "created-stated-env",
            cname_prefix: Some("created-stated-site".to_string()),
        },
        Row {
            case: "no prefix at all, generated from the environment name",
            region: TEST_REGION,
            environment_name: "created-generated-env",
            cname_prefix: None,
        },
        Row {
            // The shortest prefix `DNSCnamePrefix` admits.
            case: "a prefix at the shortest published length",
            region: TEST_REGION,
            environment_name: "created-shortest-env",
            cname_prefix: Some("abcd".to_string()),
        },
        Row {
            // The longest prefix `DNSCnamePrefix` admits.
            case: "a prefix at the longest published length",
            region: TEST_REGION,
            environment_name: "created-longest-env",
            cname_prefix: Some("c".repeat(63)),
        },
        Row {
            case: "a prefix between the published bounds",
            region: TEST_REGION,
            environment_name: "created-middling-env",
            cname_prefix: Some("c".repeat(30)),
        },
        Row {
            case: "a prefix in mixed case",
            region: TEST_REGION,
            environment_name: "created-mixed-env",
            cname_prefix: Some("Created-MIXED-Case".to_string()),
        },
        Row {
            case: "another Region",
            region: "eu-central-1",
            environment_name: "created-elsewhere-env",
            // The same prefix as the first row: in another Region it is another
            // name, which no environment of that Region holds.
            cname_prefix: Some("created-stated-site".to_string()),
        },
    ]
}

impl Row {
    /// The CNAME PREFIX this launch ends up holding: the one it stated, and the
    /// environment's own name for a launch that stated none ("if not specified,
    /// the CNAME is generated automatically by appending a random alphanumeric
    /// string to the environment name", so the leading label is that name).
    fn held_prefix(&self) -> String {
        self.cname_prefix
            .clone()
            .unwrap_or_else(|| self.environment_name.to_string())
    }

    /// The `CreateEnvironment` parameters this row launches with.
    fn params(&self) -> Vec<(&str, &str)> {
        let mut params: Vec<(&str, &str)> = vec![
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", self.environment_name),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        if let Some(prefix) = self.cname_prefix.as_deref() {
            params.push(("CNAMEPrefix", prefix));
        }
        params
    }
}

/// Call `action` in `region`, failing the named case unless it answered 200.
async fn ok_in(emulator: &Emulator, case: &str, region: &str, action: &str, params: &[(&str, &str)]) -> Answer {
    let answer = emulator.call_in_region(region, action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from {action}, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// Create the application every row launches under.
async fn given_application(emulator: &Emulator) {
    ok_in(
        emulator,
        "setup",
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;
}

/// The `CNAME` `DescribeEnvironments` reports for `environment_id` in `region`,
/// or `None` when the report carries none.
async fn reported_cname(
    emulator: &Emulator,
    case: &str,
    region: &str,
    environment_id: &str,
) -> Option<String> {
    ok_in(
        emulator,
        case,
        region,
        "DescribeEnvironments",
        &[
            ("EnvironmentIds.member.1", environment_id),
            ("IncludeDeleted", "true"),
        ],
    )
    .await
    .value("Environments/member/CNAME")
    .map(str::to_string)
}

/// RULE: the launching call answers with the CNAME its prefix formed, and every
/// read of that environment — while it is still launching and once it has
/// settled — reports the same value.
#[tokio::test]
async fn the_launching_call_answers_with_the_cname_its_prefix_formed() {
    let emulator = Emulator::new();
    given_application(&emulator).await;

    // Every row is launched first and waited on afterwards, so the transition the
    // clock owes each environment is waited for as a CONDITION rather than once
    // per row in turn.
    let mut launched: Vec<(String, String)> = Vec::new();
    for row in rows() {
        let case = row.case;
        let created = ok_in(
            &emulator,
            case,
            row.region,
            "CreateEnvironment",
            &row.params(),
        )
        .await;
        let environment_id = created.expect("EnvironmentId", case).to_string();
        assert_eq!(
            created.value("Status"),
            Some(eb::state::STATUS_LAUNCHING),
            "case {case:?}: a new environment starts Launching, got body {}",
            created.body
        );

        // The member is there, within the length the model publishes it in, and
        // it is the name this environment's prefix forms in this Region.
        let cname = created.expect("CNAME", case).to_string();
        assert!(
            DNS_CNAME_LENGTH.contains(&cname.len()),
            "case {case:?}: expected a CNAME within the modelled {DNS_CNAME_LENGTH:?}, got {} in \
             {cname:?}",
            cname.len()
        );
        let prefix = row.held_prefix();
        assert_published_cname(case, &cname, row.region, &prefix);

        // The prefix reads back out of the published value, which is what a
        // client recovers the name it was granted from.
        let carried = eb::state::environment_address_parts(&cname).unwrap_or_else(|| {
            panic!("case {case:?}: expected the published value to name a prefix, got {cname:?}")
        });
        assert_eq!(
            carried,
            (
                row.region,
                service_common::data_plane_addressing::dns_label(&prefix).as_str()
            ),
            "case {case:?}: the published CNAME must name this prefix in this Region, got \
             {cname:?}"
        );

        // A read of the environment while it is still launching reports the same
        // value the launch answered with.
        assert_eq!(
            reported_cname(&emulator, case, row.region, &environment_id)
                .await
                .as_deref(),
            Some(cname.as_str()),
            "case {case:?}: a read of the launched environment must report the CNAME the launch \
             published"
        );
        launched.push((environment_id, cname));
    }

    // And once the provisioning the launch started has finished — waited for as
    // the CONDITION, never as a fixed time — the environment still publishes that
    // same name.
    for (row, (environment_id, published)) in rows().into_iter().zip(launched) {
        let case = row.case;
        wait_for_status(&emulator, case, row.environment_name, eb::state::STATUS_READY).await;
        assert_eq!(
            reported_cname(&emulator, case, row.region, &environment_id)
                .await
                .as_deref(),
            Some(published.as_str()),
            "case {case:?}: the settled environment must keep the CNAME its launch published"
        );
    }
}

/// RULE at the one-holder invariant: the name the launch published is the name it
/// HOLDS, so `CheckDNSAvailability` reports that prefix taken from the launching
/// call onwards and a second launch asking for it is refused by that very name.
#[tokio::test]
async fn the_cname_the_launch_published_is_the_name_it_holds() {
    let emulator = Emulator::new();
    given_application(&emulator).await;

    for row in rows() {
        let case = row.case;
        let created = ok_in(
            &emulator,
            case,
            row.region,
            "CreateEnvironment",
            &row.params(),
        )
        .await;
        let cname = created.expect("CNAME", case).to_string();
        // The prefix a client recovers from the published value is the one the
        // check reports on, and it is taken from this call onwards — the launch
        // is not waited for.
        let prefix = eb::state::environment_address_parts(&cname)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the published value to name a prefix, got {cname:?}")
            })
            .1
            .to_string();
        let checked = ok_in(
            &emulator,
            case,
            row.region,
            "CheckDNSAvailability",
            &[("CNAMEPrefix", prefix.as_str())],
        )
        .await;
        assert_eq!(
            checked.value("Available"),
            Some("false"),
            "case {case:?}: the prefix the launch took must report unavailable, got body {}",
            checked.body
        );
        assert!(
            checked.value("FullyQualifiedCNAME").is_none(),
            "case {case:?}: a prefix that is not available names no CNAME to reserve, got body {}",
            checked.body
        );

        // And a second launch asking for that prefix is refused for the name the
        // first one published, which is the value a client read out of its
        // response.
        let refused = emulator
            .call_in_region(
                row.region,
                "CreateEnvironment",
                &[
                    ("ApplicationName", APPLICATION),
                    ("EnvironmentName", "created-intruder-env"),
                    ("SolutionStackName", SOLUTION_STACK.as_str()),
                    ("CNAMEPrefix", prefix.as_str()),
                ],
            )
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: a prefix a launch holds cannot be taken, got {} and body {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "InvalidParameterValue",
            "case {case:?}: unexpected error code in {}",
            refused.body
        );
        let expected = format!("DNS name ({cname}) is not available.");
        assert_eq!(
            refused.error_message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.error_message()
        );
    }
}
