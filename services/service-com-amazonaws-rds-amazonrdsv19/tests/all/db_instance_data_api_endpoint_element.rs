// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Data API HTTP endpoint element this front door publishes on a DB
//! INSTANCE record.
//!
//! The rule under test: every `DBInstance` envelope this door answers with carries
//! `HttpEndpointEnabled`, and it reports the RDS Data API HTTP endpoint OFF for every DB
//! instance, because that endpoint is a DB CLUSTER's and no DB instance has one of its own:
//! `DBCluster` carries the only modelled member for the flag, `CreateDBCluster` and
//! `ModifyDBCluster` carry the only `EnableHttpEndpoint` input, and `EnableHttpEndpoint` /
//! `DisableHttpEndpoint` address a cluster by `ResourceArn` ("The Amazon Resource Name (ARN)
//! of the DB cluster"). A client that gates a Data API call on the flag therefore reads a
//! definite value rather than an absence it would have to treat as unknown.
//!
//! Source for the member sets and the two toggles:
//! `smithy_query(query="shape", shape="DBInstance,DBCluster")` and
//! `smithy_query(query="operation", operation="EnableHttpEndpoint")`.
//!
//! The tables span what the rule generalises over:
//!
//! * the operations that answer with a DB instance — `CreateDBInstance`,
//!   `DescribeDBInstances`, `ModifyDBInstance`, `RebootDBInstance` and `DeleteDBInstance`,
//!   each of which projects the same record;
//! * the engines whose own wire this emulator serves beside one it serves none for, an
//!   instance that names a `Port` of its own and one that names none;
//! * and — the row that pins the element as the INSTANCE's rather than its cluster's — a
//!   member of an Aurora DB cluster whose Data API endpoint IS on, where the cluster record
//!   reports the endpoint enabled in the same emulator state.
//!
//! Every call goes over the wire through `crate::db_instances::emulator`, as a real awsQuery
//! form POST, and every wait is a poll for the CONDITION through the one poll loop this test
//! target shares — nothing here sleeps for a span.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_read_replicas_of_clusters::poll_cluster_until_available;
use crate::db_instances::{call, emulator, expect_ok, optional_text, text, the_instance};
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// The element the front door publishes on a DB instance record.
const ELEMENT: &str = "HttpEndpointEnabled";

/// What that element must report on a DB INSTANCE: the Data API HTTP endpoint is a DB
/// cluster's, so an instance has none of its own that could be on.
const INSTANCE_EXPECTED: &str = "false";

/// Assert one `DBInstance` envelope reports the element, and reports the endpoint off.
fn assert_endpoint_reported_off(case: &str, operation: &str, instance: &str) {
    let reported = optional_text(instance, ELEMENT);
    assert_eq!(
        reported.as_deref(),
        Some(INSTANCE_EXPECTED),
        "case {case:?}: the {operation} envelope must report {ELEMENT} \
         {INSTANCE_EXPECTED:?} — a DB instance has no Data API HTTP endpoint of its own — \
         got {reported:?} in {instance}"
    );
}

/// One row of the standalone-instance table.
struct InstanceCase {
    /// Why this row is in the table.
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    class: &'static str,
    /// What the create carries beyond the three required members.
    extra: &'static [(&'static str, &'static str)],
}

/// The rows differ along the engine the instance runs — engines whose own wire this emulator
/// serves (MySQL, PostgreSQL) beside one it serves none for (Oracle) — and along whether the
/// create names a port and storage of its own.
const INSTANCE_CASES: &[InstanceCase] = &[
    InstanceCase {
        case: "a mysql instance taking every default",
        identifier: "emu-dbi-http-mysql",
        engine: "mysql",
        class: "db.t3.medium",
        extra: &[],
    },
    InstanceCase {
        case: "a postgres instance on a port of its own",
        identifier: "emu-dbi-http-pg",
        engine: "postgres",
        class: "db.m6i.large",
        extra: &[("Port", "5433"), ("AllocatedStorage", "20")],
    },
    InstanceCase {
        case: "an oracle instance, an engine this emulator serves no wire for",
        identifier: "emu-dbi-http-ora",
        engine: "oracle-se2",
        class: "db.m5.xlarge",
        extra: &[("AllocatedStorage", "40")],
    },
];

/// `CreateDBInstance` for one row, as the `<DBInstance>` the create answered with.
async fn create_instance(router: &MultiServiceRouter, row: &InstanceCase) -> String {
    let mut params: Vec<(&str, &str)> = vec![
        ("DBInstanceIdentifier", row.identifier),
        ("Engine", row.engine),
        ("DBInstanceClass", row.class),
    ];
    params.extend(row.extra.iter().copied());
    let body = expect_ok(row.case, call(router, "CreateDBInstance", &params).await);
    the_instance(row.case, &body)
}

/// `DescribeDBInstances` for one instance, polled until it reports `available` — the status
/// every call below needs it in — as the `<DBInstance>` the report settled on.
async fn instance_once_available(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let (body, _polls) = poll_until(
        case,
        &format!("DB instance {identifier} reaching available"),
        || read_instance(router, identifier),
        |status, body| status == 200 && text(body, "DBInstanceStatus") == "available",
    )
    .await;
    the_instance(case, &body)
}

/// One call that answers with the instance, as the `<DBInstance>` it answered with.
async fn mutate(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let body = expect_ok(case, call(router, action, params).await);
    the_instance(case, &body)
}

#[tokio::test]
async fn every_db_instance_envelope_reports_the_data_api_endpoint_off() {
    let router = emulator();

    for row in INSTANCE_CASES {
        // The create's own envelope.
        let created = create_instance(&router, row).await;
        assert_endpoint_reported_off(row.case, "CreateDBInstance", &created);

        // ROUND TRIP: the read that polls the create reports the same element.
        let described = instance_once_available(&router, row.case, row.identifier).await;
        assert_endpoint_reported_off(row.case, "DescribeDBInstances", &described);

        // A modification the instance accepts, and the reboot a client runs after one: each
        // answers with the same record, so each carries the element too.
        let modified = mutate(
            &router,
            row.case,
            "ModifyDBInstance",
            &[
                ("DBInstanceIdentifier", row.identifier),
                ("BackupRetentionPeriod", "3"),
                ("ApplyImmediately", "true"),
            ],
        )
        .await;
        assert_endpoint_reported_off(row.case, "ModifyDBInstance", &modified);

        instance_once_available(&router, row.case, row.identifier).await;
        let rebooted = mutate(
            &router,
            row.case,
            "RebootDBInstance",
            &[("DBInstanceIdentifier", row.identifier)],
        )
        .await;
        assert_endpoint_reported_off(row.case, "RebootDBInstance", &rebooted);

        // The terminal envelope a client keeps after the delete.
        instance_once_available(&router, row.case, row.identifier).await;
        let deleted = mutate(
            &router,
            row.case,
            "DeleteDBInstance",
            &[
                ("DBInstanceIdentifier", row.identifier),
                ("SkipFinalSnapshot", "true"),
            ],
        )
        .await;
        assert_endpoint_reported_off(row.case, "DeleteDBInstance", &deleted);
    }
}

#[tokio::test]
async fn a_member_of_a_cluster_serving_the_data_api_still_reports_its_own_endpoint_off() {
    let router = emulator();
    let case = "an aurora-mysql member of a cluster whose Data API endpoint is on";
    let cluster = "emu-dbi-http-cluster";
    let member = "emu-dbi-http-member";

    expect_ok(
        case,
        call(
            &router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", cluster),
                ("Engine", "aurora-mysql"),
                ("MasterUsername", "clusteradmin"),
                ("MasterUserPassword", "a-strong-password-1"),
                ("EnableHttpEndpoint", "true"),
            ],
        )
        .await,
    );
    let reported_cluster = poll_cluster_until_available(&router, case, cluster).await;

    // The cluster this member belongs to serves the Data API in this very state, which is
    // what makes the member's own element the instance's answer rather than its cluster's.
    let on_the_cluster = optional_text(&reported_cluster, ELEMENT);
    assert_eq!(
        on_the_cluster.as_deref(),
        Some("true"),
        "case {case:?}: the cluster's create asked for the Data API endpoint, so the cluster \
         must report {ELEMENT} \"true\", got {on_the_cluster:?} in {reported_cluster}"
    );

    let created = mutate(
        &router,
        case,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", member),
            ("Engine", "aurora-mysql"),
            ("DBInstanceClass", "db.r5.large"),
            ("DBClusterIdentifier", cluster),
        ],
    )
    .await;
    assert_endpoint_reported_off(case, "CreateDBInstance", &created);

    let described = instance_once_available(&router, case, member).await;
    assert_endpoint_reported_off(case, "DescribeDBInstances", &described);

    let deleted = mutate(
        &router,
        case,
        "DeleteDBInstance",
        &[
            ("DBInstanceIdentifier", member),
            ("SkipFinalSnapshot", "true"),
        ],
    )
    .await;
    assert_endpoint_reported_off(case, "DeleteDBInstance", &deleted);
}
