// SPDX-License-Identifier: CC0-1.0

//! The Aurora Serverless v2 scaling configuration a DB CLUSTER REPORTS, and the refusal of an
//! idle period outside the range the member takes.
//!
//! THE RULE: `ServerlessV2ScalingConfigurationInfo$SecondsUntilAutoPause` is "the number of
//! seconds an Aurora Serverless v2 DB instance must be idle before Aurora attempts to
//! automatically pause it. This property is only shown when the minimum capacity for the cluster
//! is set to 0 ACUs. Changing the minimum capacity to a nonzero value removes this property. If
//! you later change the minimum capacity back to 0 ACUs, this property is reset to its default
//! value unless you specify it again … This value ranges between 300 seconds (five minutes) and
//! 86,400 seconds (one day). The default is 300 seconds." So the member a cluster reports follows
//! its MINIMUM CAPACITY, not whether the caller typed a value in:
//!
//! * a minimum of 0 ACUs reports the idle period the cluster will really apply — the one the
//!   request named, else the service default of 300 seconds;
//! * any higher minimum, and a configuration that names no minimum at all, reports no such
//!   member.
//!
//! And a value outside the range the member takes is refused with `InvalidParameterValue` (HTTP
//! 400) and the fixed sentence Amazon RDS answers, which interpolates nothing from the request.
//!
//! The rows below span what the rule generalises over: the configured minimum (0, the half-ACU
//! floor, a whole number of ACUs, and none at all) and the idle period the request names (none,
//! each published bound, and a value between them). The refusal rows span each published bound
//! and one second past it, on the create and on the modification alike — one rule for both. The
//! last test walks the three sentences above by rescaling ONE cluster off zero and back.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps, and every reported
//! configuration is read back through `DescribeDBClusters`. A modification is refused on a
//! cluster that is not `available`, so each one waits for that CONDITION through the poll loop
//! `lifecycle_poll_loops.rs` keeps rather than for a span.

use crate::db_instance_engine_endpoint::{
    wire_login, Wire, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, emulator, expect_error, expect_ok, optional_text, subtrees, text};
use crate::lifecycle_poll_loops::poll_until;
use smithy_server_runtime::MultiServiceRouter;

/// The code a value outside the range the member takes is refused with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The whole sentence that refusal carries, written out here rather than read off the crate
/// under test: the wording is part of what this suite pins. It has no variable part — neither
/// the value the request sent nor the member path appears in it.
const OUT_OF_RANGE_MESSAGE: &str = "SecondsUntilAutoPause must be from 300 to 86400 seconds.";

/// The idle period a cluster that can pause applies when its request named none: "The default is
/// 300 seconds".
const DEFAULT_SECONDS: &str = "300";

/// The published bounds of the member's range: "This value ranges between 300 seconds (five
/// minutes) and 86,400 seconds (one day)."
const LOWEST_SECONDS: &str = "300";
const HIGHEST_SECONDS: &str = "86400";

/// The engine every cluster below runs, and the capacity ceiling they share.
const ENGINE: &str = "aurora-postgresql";

/// One row of the report table: the `ServerlessV2ScalingConfiguration` members a create carries,
/// and the `SecondsUntilAutoPause` the cluster must report afterwards.
struct ReportRow {
    case: &'static str,
    identifier: &'static str,
    /// `MinCapacity`, or `None` for a configuration that names none.
    minimum: Option<&'static str>,
    /// `MaxCapacity`.
    maximum: &'static str,
    /// `SecondsUntilAutoPause`, or `None` for a request that names none.
    seconds: Option<&'static str>,
    /// The idle period the cluster reports, or `None` for a cluster that shows none.
    reported_seconds: Option<&'static str>,
}

const REPORT_ROWS: &[ReportRow] = &[
    ReportRow {
        case: "a scale-to-zero minimum with no idle period named",
        identifier: "emu-sv2-report-zero-default",
        minimum: Some("0"),
        maximum: "1",
        seconds: None,
        reported_seconds: Some(DEFAULT_SECONDS),
    },
    ReportRow {
        case: "a scale-to-zero minimum with the lowest idle period the member takes",
        identifier: "emu-sv2-report-zero-lowest",
        minimum: Some("0"),
        maximum: "4",
        seconds: Some(LOWEST_SECONDS),
        reported_seconds: Some(LOWEST_SECONDS),
    },
    ReportRow {
        case: "a scale-to-zero minimum with an idle period inside the range",
        identifier: "emu-sv2-report-zero-middle",
        minimum: Some("0"),
        maximum: "8",
        seconds: Some("3600"),
        reported_seconds: Some("3600"),
    },
    ReportRow {
        case: "a scale-to-zero minimum with the highest idle period the member takes",
        identifier: "emu-sv2-report-zero-highest",
        minimum: Some("0"),
        maximum: "16",
        seconds: Some(HIGHEST_SECONDS),
        reported_seconds: Some(HIGHEST_SECONDS),
    },
    ReportRow {
        case: "the half-ACU minimum, which never scales to zero",
        identifier: "emu-sv2-report-half",
        minimum: Some("0.5"),
        maximum: "4",
        seconds: None,
        reported_seconds: None,
    },
    ReportRow {
        case: "the half-ACU minimum with an idle period named anyway",
        identifier: "emu-sv2-report-half-named",
        minimum: Some("0.5"),
        maximum: "4",
        seconds: Some("900"),
        reported_seconds: None,
    },
    ReportRow {
        case: "a whole number of ACUs as the minimum",
        identifier: "emu-sv2-report-two-acus",
        minimum: Some("2"),
        maximum: "8",
        seconds: None,
        reported_seconds: None,
    },
    ReportRow {
        case: "a configuration that names no minimum at all",
        identifier: "emu-sv2-report-no-minimum",
        minimum: None,
        maximum: "2",
        seconds: None,
        reported_seconds: None,
    },
];

/// The `ServerlessV2ScalingConfiguration` parameters of one call: only the members the call
/// STATES, so a rescale that leaves one out is sent as a client would send it.
fn scaling_params(
    minimum: Option<&str>,
    maximum: Option<&str>,
    seconds: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut params: Vec<(&'static str, String)> = Vec::new();
    if let Some(maximum) = maximum {
        params.push((
            "ServerlessV2ScalingConfiguration.MaxCapacity",
            maximum.to_string(),
        ));
    }
    if let Some(minimum) = minimum {
        params.push((
            "ServerlessV2ScalingConfiguration.MinCapacity",
            minimum.to_string(),
        ));
    }
    if let Some(seconds) = seconds {
        params.push((
            "ServerlessV2ScalingConfiguration.SecondsUntilAutoPause",
            seconds.to_string(),
        ));
    }
    params
}

/// `CreateDBCluster` with one scaling configuration, answering the status and the body.
async fn create_cluster(
    router: &MultiServiceRouter,
    identifier: &str,
    minimum: Option<&str>,
    maximum: &str,
    seconds: Option<&str>,
) -> (u16, String) {
    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", identifier.to_string()),
        ("Engine", ENGINE.to_string()),
    ];
    params.extend(scaling_params(minimum, Some(maximum), seconds));
    call(router, "CreateDBCluster", &params).await
}

/// Wait until the cluster reports `available`, which is the state a modification needs it in.
async fn wait_available(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    let read = [("DBClusterIdentifier", identifier.to_string())];
    let (body, _polls) = poll_until(
        case,
        "the cluster",
        || call(router, "DescribeDBClusters", &read),
        |status, body| status == 200 && text(body, "Status") == "available",
    )
    .await;
    body
}

/// The one `ServerlessV2ScalingConfiguration` subtree a cluster report carries.
fn configuration_of(case: &str, body: &str) -> String {
    let found = subtrees(body, "ServerlessV2ScalingConfiguration");
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one reported scaling configuration, got {body}"
    );
    found.into_iter().next().expect("checked just above")
}

/// The one `ServerlessV2ScalingConfiguration` subtree the cluster `identifier` reports now.
async fn reported_configuration(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBClusters",
            &[("DBClusterIdentifier", identifier)],
        )
        .await,
    );
    configuration_of(case, &body)
}

/// The capacity `member` of a reported configuration, as the number it carries.
fn reported_capacity(case: &str, configuration: &str, member: &str) -> f64 {
    let carried = optional_text(configuration, member)
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} in {configuration}"));
    carried.parse::<f64>().unwrap_or_else(|_| {
        panic!("case {case:?}: expected {member} to be a number, got {carried:?}")
    })
}

#[tokio::test]
async fn the_reported_idle_period_follows_the_clusters_minimum_capacity() {
    let router = emulator();

    for row in REPORT_ROWS {
        let case = row.case;
        expect_ok(
            case,
            create_cluster(
                &router,
                row.identifier,
                row.minimum,
                row.maximum,
                row.seconds,
            )
            .await,
        );
        let configuration = reported_configuration(&router, case, row.identifier).await;
        let reported = optional_text(&configuration, "SecondsUntilAutoPause");
        assert_eq!(
            reported.as_deref(),
            row.reported_seconds,
            "case {case:?}: expected the reported idle period {:?}, got {reported:?} in \
             {configuration}",
            row.reported_seconds
        );
        // The capacities the request named are reported beside it, so a row passes on the
        // member under test rather than on a configuration that reports nothing at all.
        let maximum = reported_capacity(case, &configuration, "MaxCapacity");
        let expected_maximum = row.maximum.parse::<f64>().expect("a capacity");
        assert_eq!(
            maximum, expected_maximum,
            "case {case:?}: expected MaxCapacity {expected_maximum}, got {maximum} in \
             {configuration}"
        );
        if let Some(minimum) = row.minimum {
            let reported_minimum = reported_capacity(case, &configuration, "MinCapacity");
            let expected_minimum = minimum.parse::<f64>().expect("a capacity");
            assert_eq!(
                reported_minimum, expected_minimum,
                "case {case:?}: expected MinCapacity {expected_minimum}, got \
                 {reported_minimum} in {configuration}"
            );
        }
    }

    // And the report survives the bring-up: a client that waits for its cluster reads the same
    // idle period the create's own report carried.
    let waited = &REPORT_ROWS[0];
    let body = wait_available(&router, waited.case, waited.identifier).await;
    let configuration = configuration_of(waited.case, &body);
    assert_eq!(
        optional_text(&configuration, "SecondsUntilAutoPause").as_deref(),
        waited.reported_seconds,
        "case {:?}: expected the available cluster to report the same idle period, got \
         {configuration}",
        waited.case
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scale_to_zero_clusters_member_comes_up_and_the_cluster_serves_the_rows_committed_to_it() {
    let router = emulator();
    let case = "a scale-to-zero cluster with a db.serverless member";
    let identifier = "emu-sv2-report-serving";
    let member = "emu-sv2-report-serving-writer";

    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", identifier.to_string()),
        ("Engine", ENGINE.to_string()),
        ("DatabaseName", DATABASE.to_string()),
        ("MasterUsername", MASTER_USER.to_string()),
        ("MasterUserPassword", MASTER_PASSWORD.to_string()),
    ];
    params.extend(scaling_params(Some("0"), Some("1"), None));
    expect_ok(case, call(&router, "CreateDBCluster", &params).await);
    let body = wait_available(&router, case, identifier).await;
    // The configuration it reports is the one the rule gives it, on a cluster that is really
    // serving: the idle period is not decoration on a record nothing reads.
    let configuration = configuration_of(case, &body);
    assert_eq!(
        optional_text(&configuration, "SecondsUntilAutoPause").as_deref(),
        Some(DEFAULT_SECONDS),
        "case {case:?}: expected the default idle period, got {configuration}"
    );

    expect_ok(
        case,
        call(
            &router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", member),
                ("DBClusterIdentifier", identifier),
                ("Engine", ENGINE),
                ("DBInstanceClass", "db.serverless"),
            ],
        )
        .await,
    );
    let read = [("DBInstanceIdentifier", member)];
    poll_until(
        case,
        "the member instance",
        || call(&router, "DescribeDBInstances", &read),
        |status, body| status == 200 && text(body, "DBInstanceStatus") == "available",
    )
    .await;

    // And the rows a client commits through the cluster's own endpoint are there when it reads
    // them back.
    let endpoint = text(&body, "Endpoint");
    let port: u16 = text(&body, "Port")
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected the port the engine listens on"));
    let mut session = wire_login(case, Wire::Postgres, &endpoint, port, DATABASE).await;
    session
        .run(case, "CREATE TABLE ledger (id integer PRIMARY KEY)")
        .await;
    session.run(case, "INSERT INTO ledger (id) VALUES (1)").await;
    let rows = session.run(case, "SELECT id FROM ledger").await;
    assert_eq!(
        rows.only().map(ToString::to_string),
        Some("1".to_string()),
        "case {case:?}: expected the committed row to be served back, got {rows:?}"
    );
}

struct RangeRow {
    case: &'static str,
    seconds: &'static str,
    accepted: bool,
}

/// The rows span each published bound and one second past it, which is what a range
/// generalises over, plus a zero that is nowhere near it.
const RANGE_ROWS: &[RangeRow] = &[
    RangeRow {
        case: "one second below the lowest idle period",
        seconds: "299",
        accepted: false,
    },
    RangeRow {
        case: "the lowest idle period the member takes",
        seconds: LOWEST_SECONDS,
        accepted: true,
    },
    RangeRow {
        case: "the highest idle period the member takes",
        seconds: HIGHEST_SECONDS,
        accepted: true,
    },
    RangeRow {
        case: "one second above the highest idle period",
        seconds: "86401",
        accepted: false,
    },
    RangeRow {
        case: "an idle period of zero seconds",
        seconds: "0",
        accepted: false,
    },
];

#[tokio::test]
async fn an_idle_period_outside_the_range_is_refused_with_the_published_sentence() {
    let router = emulator();

    // The cluster the modification rows run against, so each is answered about the value it
    // names rather than about a cluster that is not there.
    let live = "emu-sv2-range-live";
    expect_ok(
        "the cluster the modifications run against",
        create_cluster(&router, live, Some("0"), "4", None).await,
    );

    for (index, row) in RANGE_ROWS.iter().enumerate() {
        let case = format!("CreateDBCluster: {}", row.case);
        let created = format!("emu-sv2-range-{index}");
        let answer = create_cluster(&router, &created, Some("0"), "4", Some(row.seconds)).await;
        if row.accepted {
            expect_ok(&case, answer);
        } else {
            let body = expect_error(&case, answer, 400, INVALID_PARAMETER_VALUE);
            let message = text(&body, "Message");
            assert_eq!(
                message, OUT_OF_RANGE_MESSAGE,
                "case {case:?}: expected the published refusal, got {message:?}"
            );
            // A refused create stores nothing: the identifier it named resolves to no cluster.
            expect_error(
                &case,
                call(
                    &router,
                    "DescribeDBClusters",
                    &[("DBClusterIdentifier", created.as_str())],
                )
                .await,
                404,
                "DBClusterNotFoundFault",
            );
        }

        // The modification holds the same range and answers it with the same sentence.
        let case = format!("ModifyDBCluster: {}", row.case);
        wait_available(&router, &case, live).await;
        let mut params: Vec<(&str, String)> = vec![("DBClusterIdentifier", live.to_string())];
        params.extend(scaling_params(Some("0"), Some("4"), Some(row.seconds)));
        let answer = call(&router, "ModifyDBCluster", &params).await;
        if row.accepted {
            expect_ok(&case, answer);
            continue;
        }
        let body = expect_error(&case, answer, 400, INVALID_PARAMETER_VALUE);
        let message = text(&body, "Message");
        assert_eq!(
            message, OUT_OF_RANGE_MESSAGE,
            "case {case:?}: expected the published refusal, got {message:?}"
        );
    }
}

/// One step of the rescale walk: the members it STATES, and the configuration the cluster
/// reports afterwards.
struct RescaleStep {
    case: &'static str,
    /// `MinCapacity`, where the rescale states one.
    minimum: Option<&'static str>,
    /// `MaxCapacity`, where the rescale states one.
    maximum: Option<&'static str>,
    /// `SecondsUntilAutoPause`, where the rescale states one.
    names_seconds: Option<&'static str>,
    /// The capacities the cluster reports afterwards.
    reported_minimum: &'static str,
    reported_maximum: &'static str,
    /// The idle period it reports afterwards, or `None` for a cluster that shows none.
    reported_seconds: Option<&'static str>,
}

/// The sentences the member's documentation states about a rescale, in order, and the merge a
/// rescale that states ONE member is: the others keep the values the cluster has.
const RESCALE_STEPS: &[RescaleStep] = &[
    RescaleStep {
        case: "changing the minimum to a nonzero value removes the property",
        minimum: Some("0.5"),
        maximum: Some("4"),
        names_seconds: None,
        reported_minimum: "0.5",
        reported_maximum: "4.0",
        reported_seconds: None,
    },
    RescaleStep {
        case: "changing the minimum back to 0 ACUs resets the property to its default",
        minimum: Some("0"),
        maximum: Some("4"),
        names_seconds: None,
        reported_minimum: "0.0",
        reported_maximum: "4.0",
        reported_seconds: Some(DEFAULT_SECONDS),
    },
    RescaleStep {
        case: "a rescale to 0 ACUs that specifies the idle period reports that one",
        minimum: Some("0"),
        maximum: Some("4"),
        names_seconds: Some("1800"),
        reported_minimum: "0.0",
        reported_maximum: "4.0",
        reported_seconds: Some("1800"),
    },
    RescaleStep {
        // A rescale that states the CEILING alone leaves the floor and the idle period where
        // they are: a modification states what it changes.
        case: "a rescale of the ceiling alone keeps the floor and the idle period",
        minimum: None,
        maximum: Some("8"),
        names_seconds: None,
        reported_minimum: "0.0",
        reported_maximum: "8.0",
        reported_seconds: Some("1800"),
    },
    RescaleStep {
        // And one that states the FLOOR alone keeps the ceiling it was given above.
        case: "a rescale of the floor alone keeps the ceiling",
        minimum: Some("0"),
        maximum: None,
        names_seconds: None,
        reported_minimum: "0.0",
        reported_maximum: "8.0",
        reported_seconds: Some("1800"),
    },
];

#[tokio::test]
async fn rescaling_the_minimum_removes_the_idle_period_and_taking_it_back_to_zero_resets_it() {
    let router = emulator();
    let identifier = "emu-sv2-rescaled";
    let created = "a cluster created at zero ACUs with no idle period named";

    expect_ok(
        created,
        create_cluster(&router, identifier, Some("0"), "4", None).await,
    );
    let configuration = reported_configuration(&router, created, identifier).await;
    assert_eq!(
        optional_text(&configuration, "SecondsUntilAutoPause").as_deref(),
        Some(DEFAULT_SECONDS),
        "case {created:?}: expected the default idle period, got {configuration}"
    );

    for step in RESCALE_STEPS {
        let case = step.case;
        wait_available(&router, case, identifier).await;
        let mut params: Vec<(&str, String)> = vec![("DBClusterIdentifier", identifier.to_string())];
        params.extend(scaling_params(step.minimum, step.maximum, step.names_seconds));
        expect_ok(case, call(&router, "ModifyDBCluster", &params).await);
        let configuration = reported_configuration(&router, case, identifier).await;
        let reported = optional_text(&configuration, "SecondsUntilAutoPause");
        assert_eq!(
            reported.as_deref(),
            step.reported_seconds,
            "case {case:?}: expected the idle period {:?}, got {reported:?} in {configuration}",
            step.reported_seconds
        );
        // The capacities a rescale did not state are the ones the cluster keeps.
        for (member, expected) in [
            ("MinCapacity", step.reported_minimum),
            ("MaxCapacity", step.reported_maximum),
        ] {
            let carried = reported_capacity(case, &configuration, member);
            let expected = expected.parse::<f64>().expect("a capacity");
            assert_eq!(
                carried, expected,
                "case {case:?}: expected {member} {expected}, got {carried} in {configuration}"
            );
        }
    }
}
