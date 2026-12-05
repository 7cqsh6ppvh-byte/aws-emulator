// SPDX-License-Identifier: CC0-1.0

//! The ONE name a CNAME prefix forms: what `CheckDNSAvailability` reports for a
//! prefix and what the environment holding that prefix publishes as its `CNAME`
//! are the SAME value.
//!
//! RULE: `CheckDNSAvailability$FullyQualifiedCNAME` is "the fully qualified CNAME
//! to reserve when CreateEnvironment is called with the provided prefix"
//! (`smithy_query(operation="CheckDNSAvailability")`), so it is the name the
//! environment that reserves that prefix then answers at —
//! `EnvironmentDescription$CNAME`, "the URL to the CNAME for this environment".
//! One prefix in one Region is one name, so the two reads cannot disagree about
//! it: a client that reads the report, creates the environment and reads its
//! description back is told the same hostname both times, and a client that reads
//! the report after the environment has been TERMINATED and its prefix freed is
//! told the name that environment held.
//!
//! The table spans what the rule generalises over: a prefix a caller supplies and
//! one the launch derives for itself, a prefix read back before the environment
//! exists and after it is gone, the Region the prefix is asked about in, and a
//! prefix that passes between two environments through `SwapEnvironmentCNAMEs`.
//! What the name's own FORM is holds in `fully_qualified_cname_form.rs` and
//! `published_environment_name.rs`; this suite is about the two reads AGREEING.

use crate::lifecycle::{wait_for_status, Emulator, SOLUTION_STACK, TEST_REGION};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every environment below is launched under.
const APPLICATION: &str = "cname-agreement-app";

/// One prefix the two reads are made about.
struct Row {
    case: &'static str,
    environment: &'static str,
    /// The `CNAMEPrefix` the launch supplies, or `None` for a launch that leaves
    /// the service to derive one.
    prefix: Option<&'static str>,
    /// The Region the environment is launched in and the prefix asked about.
    region: &'static str,
}

/// The rows.
const ROWS: &[Row] = &[
    Row {
        case: "a prefix the caller supplied",
        environment: "agree-supplied",
        prefix: Some("agree-supplied-prefix"),
        region: TEST_REGION,
    },
    Row {
        case: "a prefix the launch derived for itself",
        environment: "agree-derived",
        prefix: None,
        region: TEST_REGION,
    },
    Row {
        case: "a prefix in another Region",
        environment: "agree-other-region",
        prefix: Some("agree-other-prefix"),
        region: "eu-central-1",
    },
];

/// The `FullyQualifiedCNAME` `CheckDNSAvailability` reports for `prefix` in
/// `region`, beside the `Available` it reports with it.
async fn checked(
    emulator: &Emulator,
    case: &str,
    region: &str,
    prefix: &str,
) -> (String, Option<String>) {
    let answer = emulator
        .call_in_region(region, "CheckDNSAvailability", &[("CNAMEPrefix", prefix)])
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from CheckDNSAvailability, got {} and body {}",
        answer.status, answer.body
    );
    (
        answer.expect("Available", case).to_string(),
        answer.value("FullyQualifiedCNAME").map(str::to_string),
    )
}

/// The `CNAME` `DescribeEnvironments` reports for `environment` in `region`.
async fn published_cname(emulator: &Emulator, case: &str, region: &str, environment: &str) -> String {
    let described = emulator
        .call_in_region(
            region,
            "DescribeEnvironments",
            &[
                ("EnvironmentNames.member.1", environment),
                ("IncludeDeleted", "true"),
            ],
        )
        .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: expected 200 from DescribeEnvironments, got {} and body {}",
        described.status, described.body
    );
    described
        .expect("Environments/member/CNAME", case)
        .to_string()
}

/// The CNAME PREFIX a published name carries: its first dot-label, which is the
/// documented route back to the prefix a client hands to
/// `CheckDNSAvailability`.
fn prefix_of(case: &str, cname: &str) -> String {
    cname
        .split('.')
        .next()
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a published name whose first label is its prefix, got {cname:?}")
        })
        .to_string()
}

/// Create the fixture application.
async fn application(emulator: &Emulator, case: &str, region: &str) {
    let created = emulator
        .call_in_region(region, "CreateApplication", &[("ApplicationName", APPLICATION)])
        .await;
    assert!(
        created.status == 200 || created.error_code() == "InvalidParameterValue",
        "case {case:?}: expected the fixture application, got {} and body {}",
        created.status,
        created.body
    );
}

/// RULE: the name `CheckDNSAvailability` reports for a prefix is the name the
/// environment holding that prefix publishes — before that environment exists,
/// and again once it has been terminated and the prefix is free.
#[tokio::test]
async fn one_prefix_names_one_cname_in_both_reads() {
    let emulator = Emulator::new();

    for row in ROWS {
        application(&emulator, row.case, row.region).await;

        // What the report says the prefix WOULD reserve, read before anything
        // holds it. A launch that derives its own prefix has none to ask about
        // yet, so this read is made for the prefixes a caller supplies.
        let before = match row.prefix {
            Some(prefix) => {
                let (available, named) = checked(&emulator, row.case, row.region, prefix).await;
                assert_eq!(
                    available, "true",
                    "case {:?}: nothing holds {prefix} yet, got {available}",
                    row.case
                );
                named
            }
            None => None,
        };

        let mut params: Vec<(&str, &str)> = vec![
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", row.environment),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        if let Some(prefix) = row.prefix {
            params.push(("CNAMEPrefix", prefix));
        }
        let launched = emulator
            .call_in_region(row.region, "CreateEnvironment", &params)
            .await;
        assert_eq!(
            launched.status, 200,
            "case {:?}: expected 200 from CreateEnvironment, got {} and body {}",
            row.case, launched.status, launched.body
        );
        let cname = launched.expect("CNAME", row.case).to_string();
        // The launch the clock owes is waited out before the environment is
        // acted on: an environment still in its initial launch takes no action.
        wait_for_status_in(&emulator, row, eb::state::STATUS_READY).await;

        // The launching call, every later read and the report made before the
        // launch all name the SAME hostname.
        assert_eq!(
            published_cname(&emulator, row.case, row.region, row.environment).await,
            cname,
            "case {:?}: every read of the environment reports the name it holds",
            row.case
        );
        if let Some(before) = before.as_deref() {
            assert_eq!(
                before, cname,
                "case {:?}: the name the prefix was reported to reserve is the name the \
                 environment that took it publishes",
                row.case
            );
        }

        // The prefix the name carries is the one a client recovers from it, and
        // asking about it now says the environment holds it.
        let prefix = prefix_of(row.case, &cname);
        let (available, named) = checked(&emulator, row.case, row.region, &prefix).await;
        assert_eq!(
            available, "false",
            "case {:?}: the launched environment holds {prefix}, got {available}",
            row.case
        );
        assert_eq!(
            named, None,
            "case {:?}: a prefix that is not available reserves no name for this caller, got \
             {named:?}",
            row.case
        );

        // And once the environment is gone the prefix is free again, and the
        // name it reserves is exactly the one that environment held.
        let terminated = emulator
            .call_in_region(
                row.region,
                "TerminateEnvironment",
                &[("EnvironmentName", row.environment)],
            )
            .await;
        assert_eq!(
            terminated.status, 200,
            "case {:?}: expected 200 from TerminateEnvironment, got {} and body {}",
            row.case, terminated.status, terminated.body
        );
        wait_for_status_in(&emulator, row, eb::state::STATUS_TERMINATED).await;
        let (freed, named) = checked(&emulator, row.case, row.region, &prefix).await;
        assert_eq!(
            freed, "true",
            "case {:?}: the terminated environment freed {prefix}, got {freed}",
            row.case
        );
        assert_eq!(
            named.as_deref(),
            Some(cname.as_str()),
            "case {:?}: the freed prefix resolves to the hostname the environment held",
            row.case
        );
    }
}

/// [`wait_for_status`] in the row's own Region.
async fn wait_for_status_in(emulator: &Emulator, row: &Row, expected: &str) {
    if row.region == TEST_REGION {
        wait_for_status(emulator, row.case, row.environment, expected).await;
        return;
    }
    // The shared poll signs for the suite's Region; another Region's records are
    // read by asking in it, so the same CONDITION is polled for here.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        let status = emulator
            .call_in_region(
                row.region,
                "DescribeEnvironments",
                &[
                    ("EnvironmentNames.member.1", row.environment),
                    ("IncludeDeleted", "true"),
                ],
            )
            .await;
        if status.value("Environments/member/Status") == Some(expected) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {:?}: environment {} never reached {expected}, got body {}",
            row.case,
            row.environment,
            status.body
        );
        tokio::time::sleep(crate::lifecycle::POLL_INTERVAL).await;
    }
}

/// RULE: the name follows the PREFIX and not the environment, so after a
/// `SwapEnvironmentCNAMEs` each environment publishes the name of the prefix it
/// now holds — and `CheckDNSAvailability` reports each of those prefixes taken,
/// by the environment answering at it.
#[tokio::test]
async fn a_swapped_prefix_is_published_by_the_environment_holding_it() {
    let case = "a swapped prefix";
    let emulator = Emulator::new();
    application(&emulator, case, TEST_REGION).await;

    let environments = [
        ("agree-swap-blue", "agree-swap-blue-prefix"),
        ("agree-swap-green", "agree-swap-green-prefix"),
    ];
    let mut published = Vec::new();
    for (environment, prefix) in environments {
        let launched = emulator
            .call(
                "CreateEnvironment",
                &[
                    ("ApplicationName", APPLICATION),
                    ("EnvironmentName", environment),
                    ("SolutionStackName", SOLUTION_STACK.as_str()),
                    ("CNAMEPrefix", prefix),
                ],
            )
            .await;
        assert_eq!(
            launched.status, 200,
            "case {case:?}: expected 200 from CreateEnvironment for {environment}, got {} and \
             body {}",
            launched.status, launched.body
        );
        published.push(launched.expect("CNAME", case).to_string());
        wait_for_status(&emulator, case, environment, eb::state::STATUS_READY).await;
    }

    let swapped = emulator
        .call(
            "SwapEnvironmentCNAMEs",
            &[
                ("SourceEnvironmentName", environments[0].0),
                ("DestinationEnvironmentName", environments[1].0),
            ],
        )
        .await;
    assert_eq!(
        swapped.status, 200,
        "case {case:?}: expected 200 from SwapEnvironmentCNAMEs, got {} and body {}",
        swapped.status, swapped.body
    );

    // Each environment now publishes the name the other held, and the prefix in
    // each of those names is still reported as taken.
    for (at, (environment, _)) in environments.iter().enumerate() {
        let now_held = published_cname(&emulator, case, TEST_REGION, environment).await;
        let was_the_others = published[1 - at].clone();
        assert_eq!(
            now_held, was_the_others,
            "case {case:?}: the swap gives {environment} the name the other environment held"
        );
        let prefix = prefix_of(case, &now_held);
        let (available, named) = checked(&emulator, case, TEST_REGION, &prefix).await;
        assert_eq!(
            available, "false",
            "case {case:?}: {environment} answers at {prefix}, so it is not available, got \
             {available}"
        );
        assert_eq!(
            named, None,
            "case {case:?}: a prefix that is not available reserves no name, got {named:?}"
        );
    }
}
