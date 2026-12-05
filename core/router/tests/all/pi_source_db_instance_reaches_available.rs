// SPDX-License-Identifier: CC0-1.0

//! The Performance Insights SOURCE DB INSTANCE: the resource a client provisions before it
//! can read any Performance Insights answer, driven on the ASSEMBLED emulator the way a
//! client that places its database in its own VPC drives it.
//!
//! RULE: an accepted `CreateDBInstance` is answered in the TRANSIENT `creating` status and
//! then converges to `available` in bounded time on the service's own clock — no further
//! call of the caller's performs the promotion, and a REPORT is what materialises it, so a
//! client that only ever reads (`DescribeDBInstances`) reaches the status it is owed. That
//! holds whatever optional members the create carried: the storage type it asked for, the
//! Performance Insights retention period it asked for, the engine, and the VPC placement
//! are all settings of the instance, none of them a gate on provisioning finishing. Once
//! the instance is available, the `DbiResourceId` it published is the handle Performance
//! Insights addresses it by, and the engine Amazon RDS recorded for that id is what decides
//! which `ServiceType` may read it: the owning one is served, the other is refused with the
//! modelled `InvalidArgumentException` naming that engine, and the refusal changes nothing
//! the owning `ServiceType` sees.
//!
//! The suite lives beside the router because the flow spans three services: Amazon EC2 owns
//! the VPC, the subnets and the security group the instance is placed in, Amazon RDS mints
//! the instance and its resource id, and Performance Insights answers for that id. A
//! crate-local RDS suite can see no EC2 answer at all, and the `pi` crate's own suites can
//! only seed the shared data-source directory by hand.
//!
//! The span a provisioning instance is owed is deliberately NON-ZERO — a caller reading
//! straight after the create still observes `creating`, exactly as it would against the real
//! service — so what is pinned here is CONVERGENCE in bounded time, never an instant answer:
//! every wait is a poll loop over a reporting call
//! ([`crate::rds_cluster_lifecycle_calls::await_available_instance`]) and nothing asserts on
//! how long the host took.
//!
//! Sources: `smithy_query(query="doc", shape="DBInstance", member="DBInstanceStatus")` on the
//! rds model ("Specifies the current state of this database"),
//! `smithy_query(query="doc", shape="CreateDBInstanceMessage", member="StorageType")` for the
//! storage types a create may ask for, and
//! `smithy_query(query="doc", shape="ListAvailableResourceDimensionsRequest", member="Identifier")`
//! on the pi model ("To use an Amazon RDS DB instance as a data source, specify its
//! DbiResourceId value").

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::element;
use crate::rds_cluster_lifecycle_calls::{
    authorization, await_available_instance, build_router, query, served, REGION,
    STATUS_AVAILABLE,
};

/// The `X-Amz-Target` prefix the Performance Insights model answers.
const PI_TARGET_PREFIX: &str = "PerformanceInsightsv20180227";

/// The TRANSIENT status a create of a DB instance is answered in.
///
/// `pub(crate)` with the three helpers below, which the sibling suite
/// [`crate::pi_source_instance_converges_through_any_report`] drives the same recorded flow
/// through: one placement, one Performance Insights call and one transient status for both,
/// rather than a second copy of each.
pub(crate) const CREATING: &str = "creating";

/// The class and the allocation every instance below is ordered in — the shape a
/// Performance Insights client provisions its source instance with.
const CLASS: &str = "db.t3.medium";
const STORAGE_GIB: &str = "20";

/// The master user every instance below is created with, and its password: test
/// credentials, and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// The documented default `PerformanceInsightsRetentionPeriod` — "7 ... the default" — which
/// an instance that collects Performance Insights and names no period is retained for.
const DEFAULT_RETENTION: &str = "7";

/// One row of the convergence table: the shape of the create, and what the settled instance
/// must then report.
struct SourceCase {
    case: &'static str,
    identifier: &'static str,
    /// The engine the instance runs, which is also the engine the ownership refusal names.
    engine: &'static str,
    /// The `StorageType` the create asks for, or `None` to leave it to the service.
    storage_type: Option<&'static str>,
    /// The `PerformanceInsightsRetentionPeriod` the create asks for, or `None` to leave it
    /// to the documented default.
    retention: Option<&'static str>,
}

/// The rows span what the rule generalises over: the engine family (both of the families a
/// Performance Insights client provisions), the storage type (`gp2`, `gp3`, and none at all,
/// so the service picks), and the retention period (the documented default asked for
/// explicitly, a long one, and none at all). The recorded source instance — `gp2` storage
/// with a retention period of 7 — is ONE row among them.
const SOURCE_CASES: &[SourceCase] = &[
    SourceCase {
        case: "gp2 storage with the default retention asked for explicitly",
        identifier: "emu-pi-source-gp2",
        engine: "mysql",
        storage_type: Some("gp2"),
        retention: Some(DEFAULT_RETENTION),
    },
    SourceCase {
        case: "gp3 storage with a long retention period",
        identifier: "emu-pi-source-gp3",
        engine: "postgres",
        storage_type: Some("gp3"),
        retention: Some("465"),
    },
    SourceCase {
        case: "gp3 storage with no retention period named",
        identifier: "emu-pi-source-default-retention",
        engine: "postgres",
        storage_type: Some("gp3"),
        retention: None,
    },
    SourceCase {
        case: "no storage type named, so the service picks one",
        identifier: "emu-pi-source-default-storage",
        engine: "mariadb",
        storage_type: None,
        retention: Some("31"),
    },
];

/// One Amazon EC2 call that must be served, answered with its XML body.
pub(crate) async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, "ec2", "2016-11-15", action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EC2 {action} must be served, got {status} with {body}"
    );
    body
}

/// One Performance Insights call, answered with the HTTP status and the parsed body.
pub(crate) async fn pi(
    router: &MultiServiceRouter,
    operation: &str,
    input: Value,
) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("pi.{REGION}.amazonaws.com"))
        .header("authorization", authorization("pi"))
        .header("x-amz-target", format!("{PI_TARGET_PREFIX}.{operation}"))
        .header("content-type", "application/x-amz-json-1.1")
        .body(Bytes::from(input.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let rendered = String::from_utf8_lossy(response.body()).to_string();
    let parsed: Value = serde_json::from_str(&rendered).unwrap_or(Value::String(rendered));
    (status, parsed)
}

/// The wire error code of an awsJson answer, without its namespace prefix.
fn error_code(body: &Value) -> String {
    let raw = body.get("__type").and_then(Value::as_str).unwrap_or_default();
    raw.rsplit(['#', ':']).next().unwrap_or(raw).to_string()
}

/// The error message of an awsJson answer.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Where a source instance is placed: the DB subnet group over the subnets Amazon EC2
/// allocated, and the security group the instance belongs to.
pub(crate) struct Placement {
    pub(crate) subnet_group: String,
    pub(crate) security_group: String,
}

/// Allocate that placement for one row: a VPC, one subnet per Availability Zone, a security
/// group, and a DB subnet group over the subnets — the prerequisites the recorded flow
/// creates before the instance.
pub(crate) async fn allocate_placement(
    router: &MultiServiceRouter,
    case: &str,
    index: usize,
) -> Placement {
    let cidr = format!("10.{}.0.0/16", 60 + index);
    let vpc_id = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", cidr.as_str())]).await,
        "vpcId",
    );
    let mut subnets: Vec<String> = Vec::new();
    for (position, zone) in [format!("{REGION}a"), format!("{REGION}b")].iter().enumerate() {
        let subnet_cidr = format!("10.{}.{position}.0/24", 60 + index);
        subnets.push(element(
            &ec2(
                router,
                case,
                "CreateSubnet",
                &[
                    ("VpcId", vpc_id.as_str()),
                    ("CidrBlock", subnet_cidr.as_str()),
                    ("AvailabilityZone", zone.as_str()),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    let security_group = element(
        &ec2(
            router,
            case,
            "CreateSecurityGroup",
            &[
                ("GroupName", &format!("emu-pi-source-{index}")),
                ("GroupDescription", "the group the source instance belongs to"),
                ("VpcId", vpc_id.as_str()),
            ],
        )
        .await,
        "groupId",
    );
    let subnet_group = format!("emu-pi-source-{index}-subnets");
    served(
        router,
        case,
        "CreateDBSubnetGroup",
        &[
            ("DBSubnetGroupName", subnet_group.as_str()),
            ("DBSubnetGroupDescription", "the source instance's subnets"),
            ("SubnetIds.SubnetIdentifier.1", subnets[0].as_str()),
            ("SubnetIds.SubnetIdentifier.2", subnets[1].as_str()),
        ],
    )
    .await;
    Placement {
        subnet_group,
        security_group,
    }
}

/// `CreateDBInstance` for one row, answered with its XML body.
async fn create_source_instance(
    router: &MultiServiceRouter,
    row: &SourceCase,
    placement: &Placement,
) -> String {
    let mut members: Vec<(&str, &str)> = vec![
        ("DBInstanceIdentifier", row.identifier),
        ("Engine", row.engine),
        ("DBInstanceClass", CLASS),
        ("AllocatedStorage", STORAGE_GIB),
        ("MasterUsername", MASTER_USER),
        ("MasterUserPassword", MASTER_PASSWORD),
        ("BackupRetentionPeriod", "0"),
        ("MultiAZ", "false"),
        ("PubliclyAccessible", "false"),
        ("EnablePerformanceInsights", "true"),
        ("DBSubnetGroupName", placement.subnet_group.as_str()),
        (
            "VpcSecurityGroupIds.VpcSecurityGroupId.1",
            placement.security_group.as_str(),
        ),
    ];
    if let Some(storage_type) = row.storage_type {
        members.push(("StorageType", storage_type));
    }
    if let Some(retention) = row.retention {
        members.push(("PerformanceInsightsRetentionPeriod", retention));
    }
    served(router, row.case, "CreateDBInstance", &members).await
}

#[tokio::test]
async fn a_performance_insights_source_instance_converges_to_available_with_nothing_but_reports() {
    let router = build_router();
    // The id of the first row's settled instance, which the refusal rows at the end are
    // addressed by: the sentences a client of a REAL data source meets are asserted against
    // an id this emulator minted rather than one this suite chose.
    let mut first_resource_id = String::new();

    for (index, row) in SOURCE_CASES.iter().enumerate() {
        let placement = allocate_placement(&router, row.case, index).await;
        let created = create_source_instance(&router, row, &placement).await;
        let answered = element(&created, "DBInstanceStatus");
        assert_eq!(
            answered, CREATING,
            "case {:?}: expected the create to be answered in {CREATING:?} — the span a \
             provisioning instance is owed is not zero — got {answered:?} in {created}",
            row.case
        );

        // The wait a client performs before it uses the instance: a reporting call, looked
        // at again until the status the clock owes it is there.
        let settled = await_available_instance(&router, row.case, row.identifier).await;
        let status = element(&settled, "DBInstanceStatus");
        assert_eq!(
            status, STATUS_AVAILABLE,
            "case {:?}: expected {STATUS_AVAILABLE:?}, got {status:?} in {settled}",
            row.case
        );
        // A report does not move a settled status: the next read answers the same thing.
        let again = served(
            &router,
            row.case,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", row.identifier)],
        )
        .await;
        assert_eq!(
            element(&again, "DBInstanceStatus"),
            STATUS_AVAILABLE,
            "case {:?}: an available instance must stay available, got {again}",
            row.case
        );

        // What a Performance Insights client reads off the settled instance: the monitoring
        // settings the create carried, and the immutable id it addresses the data source by.
        assert_eq!(
            element(&settled, "PerformanceInsightsEnabled"),
            "true",
            "case {:?}: expected the instance to report Performance Insights on, got {settled}",
            row.case
        );
        assert_eq!(
            element(&settled, "PerformanceInsightsRetentionPeriod"),
            row.retention.unwrap_or(DEFAULT_RETENTION),
            "case {:?}: expected the retention period the create asked for (or the documented \
             default), got {settled}",
            row.case
        );
        let resource_id = element(&settled, "DbiResourceId");
        assert!(
            resource_id.starts_with("db-"),
            "case {:?}: expected a minted DbiResourceId on the settled instance, got {settled}",
            row.case
        );
        let reported_engine = element(&settled, "Engine");

        // The data source is readable through Performance Insights under the ServiceType that
        // OWNS it, by the id Amazon RDS minted …
        let (status, served_answer) = pi(
            &router,
            "ListAvailableResourceDimensions",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "Metrics": ["db.load"],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: the owning ServiceType must be served, got {status} with {served_answer}",
            row.case
        );
        let groups: Vec<String> = served_answer
            .get("MetricDimensions")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.get("Groups").and_then(Value::as_array))
                    .flatten()
                    .filter_map(|group| group.get("Group").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            groups.contains(&"db.sql".to_string()) && !groups.contains(&"db.query".to_string()),
            "case {:?}: expected the dimension groups of a non-DocumentDB engine, got \
             {groups:?}",
            row.case
        );

        // … and refused under the other one, which names the engine the addressed resource
        // runs rather than serving that engine's vocabulary for it.
        let (status, refused) = pi(
            &router,
            "ListAvailableResourceDimensions",
            json!({
                "ServiceType": "DOCDB",
                "Identifier": resource_id,
                "Metrics": ["db.load"],
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "InvalidArgumentException"),
            "case {:?}: expected the modelled argument refusal under DOCDB, got {status} with \
             {refused}",
            row.case
        );
        assert_eq!(
            error_message(&refused),
            format!("The specified ServiceType is invalid for engine {reported_engine}."),
            "case {:?}: expected the refusal to name the engine the instance runs, got {refused}",
            row.case
        );
        assert!(
            refused.get("MetricDimensions").is_none(),
            "case {:?}: expected no catalog in a refusal, got {refused}",
            row.case
        );

        // The refusal changed nothing the owning ServiceType sees.
        let (status, after) = pi(
            &router,
            "ListAvailableResourceDimensions",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "Metrics": ["db.load"],
            }),
        )
        .await;
        assert_eq!(
            (status, &after),
            (200, &served_answer),
            "case {:?}: expected the same catalog after the refusal, got {status} with {after}",
            row.case
        );
        if index == 0 {
            first_resource_id = resource_id;
        }
    }

    refusal_sentences_of(&router, &first_resource_id).await;
}

/// RULE: the sentences this service refuses a request about a data source with are its own,
/// and fixed where it takes nothing from the request — asserted here against the
/// `DbiResourceId` Amazon RDS minted above, so they are the refusals a client of a real data
/// source meets.
async fn refusal_sentences_of(router: &MultiServiceRouter, resource_id: &str) {
    assert!(
        resource_id.starts_with("db-"),
        "the refusal rows need the minted DbiResourceId of a settled instance, got \
         {resource_id:?}"
    );

    // The metric-type vocabulary `ListAvailableResourceMetrics` publishes, as that member's
    // own documentation lists it: "os (OS counter metrics)", "db (DB load metrics)",
    // "db.sql.stats (per-SQL metrics)", "db.sql_tokenized.stats (per-SQL digest metrics)".
    let published_types = "os, db, db.sql.stats, db.sql_tokenized.stats";
    // The whole sentence `ListAvailableResourceDimensions` refuses an unsupported metric
    // with: fixed text, with no part taken from the request.
    let only_db_load = concat!(
        "The specified isn't supported. ",
        "ListAvailableResourceDimensions supports only the db.load metric. ",
        "Set Metrics to [\"db.load\"], and try again.",
    );
    // And the whole sentence a `NextToken` this service never issued is refused with. Every
    // sentence here is written out rather than read off the handler, so a reworded refusal
    // fails this suite.
    let invalid_token = "Specify a valid token.";

    // Each row: what the request gets wrong, the operation, the input, and the whole sentence
    // the service refuses it with. The rows span the three refusals a client of a settled
    // data source meets — an unknown metric TYPE (alone and beside a published one), a metric
    // this operation does not retrieve dimensions for (alone and beside the one it does), and
    // a pagination token this service never issued (two forms).
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "an unknown metric type",
            "ListAvailableResourceMetrics",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "MetricTypes": ["osx"],
            }),
            format!("osx type is unknown. Valid values are: {published_types}"),
        ),
        (
            "an unknown metric type beside a published one",
            "ListAvailableResourceMetrics",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "MetricTypes": ["db", "osx"],
            }),
            format!("osx type is unknown. Valid values are: {published_types}"),
        ),
        (
            "another unknown metric type",
            "ListAvailableResourceMetrics",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "MetricTypes": ["db.load"],
            }),
            format!("db.load type is unknown. Valid values are: {published_types}"),
        ),
        (
            "a metric this operation retrieves no dimensions for",
            "ListAvailableResourceDimensions",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "Metrics": ["db.load.avg"],
            }),
            only_db_load.to_string(),
        ),
        (
            "the supported metric beside an unsupported one",
            "ListAvailableResourceDimensions",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "Metrics": ["db.load", "os.cpuUtilization.user.avg"],
            }),
            only_db_load.to_string(),
        ),
        (
            "the raw per-session load type",
            "ListAvailableResourceDimensions",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "Metrics": ["db.sampledload"],
            }),
            only_db_load.to_string(),
        ),
        (
            "a pagination token this service never issued",
            "ListPerformanceAnalysisReports",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "NextToken": "c2ltMnJlYWwtbmV2ZXItaXNzdWVkLXRva2Vu",
            }),
            invalid_token.to_string(),
        ),
        (
            "another token form this service never issued",
            "ListPerformanceAnalysisReports",
            json!({
                "ServiceType": "RDS",
                "Identifier": resource_id,
                "NextToken": "AAAA_1234==",
            }),
            invalid_token.to_string(),
        ),
    ];

    for (label, operation, input, expected) in rows {
        let (status, answer) = pi(router, operation, input).await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "InvalidArgumentException"),
            "case {label}: expected the modelled argument refusal from {operation}, got {status} \
             with {answer}"
        );
        assert_eq!(
            error_message(&answer),
            expected,
            "case {label}: expected the service's own sentence from {operation}, got {answer}"
        );
    }
}
