// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the elements the shared `rds` Query front door publishes on the DB
//! cluster and DB instance records it answers with — names this view's model declares no
//! member for, so no handler of the crate can project one.
//!
//! The rules under test:
//!
//! * every cluster record this door answers with carries `DocdbAnalyticsEnabled` and
//!   `CustomDataGroupPresent`, both off: no input and no operation of this door turns
//!   analytics on, and a data group is one of the "data groups that you created"
//!   (`DBCluster$CustomDataGroupPresent`, the one view of this door whose model declares a
//!   member for it), which a view serving no operation that creates one holds none of;
//! * the record a cluster READ answers with carries the cluster's own
//!   `DBActivityStreamStatus` as well — `stopped` for a cluster on which no database activity
//!   stream was ever started, which is every cluster of this view — while the record a
//!   cluster-CHANGING call answers with carries no stream state;
//! * every instance record carries `HttpEndpointEnabled`, off: the RDS Data API HTTP endpoint
//!   is a DB CLUSTER's, so an instance has none to enable, which the sibling catalogue shape
//!   publishes as `OrderableDBInstanceOption$SupportsHttpEndpoint` for this engine too.
//!
//! The rules generalise over the cluster's and the instance's other inputs (none of them is
//! an input to any of the four elements) and over the operation whose envelope carries the
//! record, so the table below spans BOTH: each row is a differently shaped cluster with a
//! differently shaped member, and every row is read through the create and the describe
//! envelope of both resources. The cluster-changing envelopes a cluster reaches only once it
//! has settled are driven in their own test.
//!
//! Every test drives the service over its real wire protocol (awsQuery form bodies in, XML
//! out) through the same [`MultiServiceRouter`](smithy_server_runtime::MultiServiceRouter) the
//! production router uses, with the wire harness this target shares
//! (`tests/all/cluster_lifecycle.rs`), and every assertion reads the raw XML — so an element
//! the serializer omits fails rather than reading as a default.

use std::time::{Duration, Instant};

use crate::cluster_lifecycle::{count, text, texts, Docdb};

/// What the two capability elements report on every cluster record of this view.
const CLUSTER_FLAGS_OFF: &str = "false";

/// What the activity-stream element reports for a cluster on which none was ever started.
const STREAM_STOPPED: &str = "stopped";

/// What the Data API endpoint element reports on every instance record of this engine.
const INSTANCE_HTTP_ENDPOINT_OFF: &str = "false";

/// Which answer a cluster record was read out of: the report the cluster READ serves, or the
/// envelope of a call that changed the cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClusterAnswer {
    /// `DescribeDBClusters`, the read that reports the stored cluster.
    Read,
    /// A call that created, changed or removed the cluster.
    Change,
}

/// Assert the elements this door publishes on a cluster record: the two flags on every answer,
/// and the activity-stream state exactly on the read's own report.
fn assert_cluster_elements(case: &str, xml: &str, answer: ClusterAnswer, clusters: usize) {
    for element in ["DocdbAnalyticsEnabled", "CustomDataGroupPresent"] {
        let reported = texts(xml, element);
        assert_eq!(
            reported.len(),
            clusters,
            "case {case:?}: expected {element} on each of the {clusters} cluster record(s) \
             and on none of them twice, got {reported:?} in {xml}"
        );
        for (index, value) in reported.iter().enumerate() {
            assert_eq!(
                value, CLUSTER_FLAGS_OFF,
                "case {case:?} (cluster {index}): expected {element}={CLUSTER_FLAGS_OFF}, got \
                 {value:?} in {xml}"
            );
        }
    }
    let stream = texts(xml, "DBActivityStreamStatus");
    match answer {
        ClusterAnswer::Read => {
            assert_eq!(
                stream.len(),
                clusters,
                "case {case:?}: the cluster read reports the stream state of each of its \
                 {clusters} cluster record(s), got {stream:?} in {xml}"
            );
            for (index, value) in stream.iter().enumerate() {
                assert_eq!(
                    value, STREAM_STOPPED,
                    "case {case:?} (cluster {index}): no activity stream was ever started on \
                     this cluster, so the read must report {STREAM_STOPPED:?}, got {value:?} \
                     in {xml}"
                );
            }
        }
        ClusterAnswer::Change => assert!(
            stream.is_empty(),
            "case {case:?}: a call that changes a cluster answers from the record it wrote and \
             reports no activity-stream state, got {stream:?} in {xml}"
        ),
    }
}

/// Assert the element this door publishes on an instance record, on each of the `instances`
/// records the answer holds.
fn assert_instance_elements(case: &str, xml: &str, instances: usize) {
    let reported = texts(xml, "HttpEndpointEnabled");
    assert_eq!(
        reported.len(),
        instances,
        "case {case:?}: expected HttpEndpointEnabled on each of the {instances} instance \
         record(s) and on none of them twice, got {reported:?} in {xml}"
    );
    for (index, value) in reported.iter().enumerate() {
        assert_eq!(
            value, INSTANCE_HTTP_ENDPOINT_OFF,
            "case {case:?} (instance {index}): a DocumentDB instance has no Data API HTTP \
             endpoint, so the element must report {INSTANCE_HTTP_ENDPOINT_OFF:?}, got \
             {value:?} in {xml}"
        );
    }
}

/// One row of the table: a cluster and a member of it, each shaped differently.
struct RecordCase {
    /// What a failing assertion names.
    label: &'static str,
    /// The cluster's identifier; its member is named after it.
    identifier: &'static str,
    /// What this row's `CreateDBCluster` carries beyond the identifier and the engine.
    cluster_params: Vec<(&'static str, &'static str)>,
    /// The member's `DBInstanceClass`.
    instance_class: &'static str,
    /// What this row's `CreateDBInstance` carries beyond the four parameters every member's
    /// create names.
    instance_params: Vec<(&'static str, &'static str)>,
}

impl RecordCase {
    /// The member this row creates in its cluster.
    fn member(&self) -> String {
        format!("{}-1", self.identifier)
    }
}

/// The table: clusters differing in the inputs `CreateDBCluster` takes — credentials, port,
/// retention, encryption, protection, log exports, storage type, Serverless capacity, network
/// type and availability zones — each with a member differing in the inputs
/// `CreateDBInstance` takes. None of them is an input to any of the four elements, which is
/// exactly the rule.
fn record_cases() -> Vec<RecordCase> {
    vec![
        RecordCase {
            label: "the bare minimum, on the smallest published class",
            identifier: "elements-minimal",
            cluster_params: vec![],
            instance_class: "db.t3.medium",
            instance_params: vec![],
        },
        RecordCase {
            label: "with master credentials, on a chosen port",
            identifier: "elements-credentials",
            cluster_params: vec![
                ("MasterUsername", "admin"),
                ("MasterUserPassword", "secret99"),
                ("Port", "27018"),
            ],
            instance_class: "db.r5.large",
            instance_params: vec![("AutoMinorVersionUpgrade", "true"), ("PromotionTier", "1")],
        },
        RecordCase {
            label: "encrypted, retained at the published maximum, protected from deletion",
            identifier: "elements-encrypted",
            cluster_params: vec![
                ("StorageEncrypted", "true"),
                ("KmsKeyId", "alias/aws/rds"),
                ("BackupRetentionPeriod", "35"),
                ("DeletionProtection", "true"),
            ],
            instance_class: "db.r6g.xlarge",
            instance_params: vec![("EnablePerformanceInsights", "true")],
        },
        RecordCase {
            label: "exporting logs, with Serverless capacity across two zones",
            identifier: "elements-serverless",
            cluster_params: vec![
                ("EnableCloudwatchLogsExports.member.1", "audit"),
                ("CopyTagsToSnapshot", "true"),
                ("StorageType", "iopt1"),
                ("ServerlessV2ScalingConfiguration.MinCapacity", "0.5"),
                ("ServerlessV2ScalingConfiguration.MaxCapacity", "8"),
                ("AvailabilityZones.AvailabilityZone.1", "us-east-1a"),
                ("AvailabilityZones.AvailabilityZone.2", "us-east-1b"),
                ("NetworkType", "IPV4"),
            ],
            instance_class: "db.r7g.large",
            instance_params: vec![("CopyTagsToSnapshot", "true")],
        },
    ]
}

#[tokio::test]
async fn every_cluster_and_instance_record_carries_the_elements_this_door_publishes() {
    let docdb = Docdb::new();

    for case in record_cases() {
        let mut cluster_params: Vec<(&str, &str)> = vec![
            ("DBClusterIdentifier", case.identifier),
            ("Engine", "docdb"),
        ];
        cluster_params.extend(case.cluster_params.iter().copied());

        // 1. The cluster a create answers with.
        let created = docdb
            .ok(case.label, "CreateDBCluster", &cluster_params)
            .await;
        assert_cluster_elements(
            &format!("{} / CreateDBCluster", case.label),
            &created,
            ClusterAnswer::Change,
            1,
        );

        // 2. The instance a create answers with.
        let member = case.member();
        let mut instance_params: Vec<(&str, &str)> = vec![
            ("DBInstanceIdentifier", member.as_str()),
            ("DBInstanceClass", case.instance_class),
            ("Engine", "docdb"),
            ("DBClusterIdentifier", case.identifier),
        ];
        instance_params.extend(case.instance_params.iter().copied());
        let member_created = docdb
            .ok(case.label, "CreateDBInstance", &instance_params)
            .await;
        assert_instance_elements(
            &format!("{} / CreateDBInstance", case.label),
            &member_created,
            1,
        );

        // 3. The instance the read reports out of state.
        let described_instance = docdb
            .ok(
                case.label,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", member.as_str())],
            )
            .await;
        assert_instance_elements(
            &format!("{} / DescribeDBInstances", case.label),
            &described_instance,
            1,
        );

        // 4. The cluster the read reports out of state, which is the one answer that carries
        //    the activity-stream state.
        let described = docdb
            .ok(
                case.label,
                "DescribeDBClusters",
                &[("DBClusterIdentifier", case.identifier)],
            )
            .await;
        assert_cluster_elements(
            &format!("{} / DescribeDBClusters", case.label),
            &described,
            ClusterAnswer::Read,
            1,
        );
    }

    // The whole page: every cluster the account holds, and every instance, carries the
    // elements — a record is projected the same way however many the report lists.
    let clusters = docdb.ok("every cluster", "DescribeDBClusters", &[]).await;
    assert_eq!(
        count(&clusters, "DBCluster"),
        record_cases().len(),
        "case \"every cluster\": expected one record per cluster created, got {clusters}"
    );
    assert_cluster_elements(
        "every cluster",
        &clusters,
        ClusterAnswer::Read,
        record_cases().len(),
    );

    let instances = docdb.ok("every instance", "DescribeDBInstances", &[]).await;
    assert_instance_elements("every instance", &instances, record_cases().len());
}

/// How long [`poll_until_available`] keeps looking: far longer than the window the service
/// owes a new cluster, so a loaded or slow host cannot decide the outcome.
const AVAILABLE_DEADLINE: Duration = Duration::from_secs(30);

/// Describe `identifier` until it reports `available`, and answer with that response.
///
/// A new cluster is created `creating` and the clock owes it `available`; the service never
/// sleeps for that, so a test that needs the settled cluster looks again until the CONDITION
/// holds rather than waiting a fixed time.
async fn poll_until_available(docdb: &Docdb, case: &str, identifier: &str) -> String {
    let deadline = Instant::now() + AVAILABLE_DEADLINE;
    loop {
        let xml = docdb
            .ok(case, "DescribeDBClusters", &[("DBClusterIdentifier", identifier)])
            .await;
        if text(&xml, "Status") == "available" {
            return xml;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {identifier} never reached `available`, last answer {xml}"
        );
        // Inside the poll loop: look again shortly rather than spinning the CPU. The wait is
        // the runtime's own timer (this crate builds tokio with its `time` feature), so the
        // test's worker is not blocked while it passes.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn the_envelopes_of_a_settled_cluster_carry_the_same_elements() {
    let docdb = Docdb::new();
    let identifier = "elements-settled";
    let case = "a settled cluster";

    docdb
        .ok(
            case,
            "CreateDBCluster",
            &[("DBClusterIdentifier", identifier), ("Engine", "docdb")],
        )
        .await;
    // The read of the settled cluster: still the one answer that carries the stream state.
    let settled = poll_until_available(&docdb, case, identifier).await;
    assert_cluster_elements(
        &format!("{case} / DescribeDBClusters"),
        &settled,
        ClusterAnswer::Read,
        1,
    );

    // A modify answers with the changed cluster.
    let modified = docdb
        .ok(
            case,
            "ModifyDBCluster",
            &[
                ("DBClusterIdentifier", identifier),
                ("BackupRetentionPeriod", "7"),
            ],
        )
        .await;
    assert_eq!(
        text(&modified, "BackupRetentionPeriod"),
        "7",
        "case {case:?}: the modify must really have been applied, got {modified}"
    );
    assert_cluster_elements(
        &format!("{case} / ModifyDBCluster"),
        &modified,
        ClusterAnswer::Change,
        1,
    );

    // And so does the delete, the last path that answers with a cluster.
    let deleted = docdb
        .ok(
            case,
            "DeleteDBCluster",
            &[
                ("DBClusterIdentifier", identifier),
                ("SkipFinalSnapshot", "true"),
            ],
        )
        .await;
    assert_eq!(
        text(&deleted, "Status"),
        "deleting",
        "case {case:?}: the delete must report the deleting status, got {deleted}"
    );
    assert_cluster_elements(
        &format!("{case} / DeleteDBCluster"),
        &deleted,
        ClusterAnswer::Change,
        1,
    );
}

/// The model that generated this crate, beside it.
const MODEL_PATH: &str = "smithy-model/com-amazonaws-docdb-amazonrdsv19.json";

/// How many operations this service's model declares.
///
/// Stated so the test below is a statement of this service's surface: a model that grows or
/// shrinks fails here rather than quietly leaving a new operation out of the rule.
const MODELLED_OPERATIONS: usize = 56;

/// The records this front door publishes elements on, as the model names the shapes.
const PUBLISHED_RECORDS: [&str; 2] = ["DBCluster", "DBInstance"];

/// Every shape the closure of `shape` reaches, itself included — the structures, lists and maps
/// a response of that shape can carry.
fn closure_of(shapes: &serde_json::Map<String, serde_json::Value>, shape: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut pending = vec![shape.to_string()];
    while let Some(next) = pending.pop() {
        if seen.contains(&next) {
            continue;
        }
        seen.push(next.clone());
        let Some(definition) = shapes.get(&next) else {
            continue;
        };
        // Every slot a shape can target another shape through: a structure's or union's
        // members, a list's element, and a map's key and value.
        let mut targets: Vec<&serde_json::Value> = Vec::new();
        if let Some(members) = definition.get("members").and_then(|m| m.as_object()) {
            targets.extend(members.values());
        }
        for slot in ["member", "key", "value"] {
            if let Some(target) = definition.get(slot) {
                targets.push(target);
            }
        }
        for target in targets {
            if let Some(name) = target.get("target").and_then(|t| t.as_str()) {
                pending.push(name.to_string());
            }
        }
    }
    seen
}

/// RULE applied to the whole surface: an operation of this service is served with this door's
/// published record elements exactly when its response can carry one of the records the door
/// publishes them on — because what carries the elements is the RECORD, not the call that
/// reports it.
///
/// Both halves are read off the MODEL rather than from a second hand-written list: an
/// operation that starts answering with a cluster or an instance fails here instead of
/// silently answering without the elements, and one that answers with neither fails here if it
/// is wired anyway.
#[test]
fn every_operation_that_answers_with_one_of_these_records_is_served_with_their_elements() {
    let model = std::fs::read_to_string(MODEL_PATH)
        .expect("the model that generated this crate ships beside it");
    let model: serde_json::Value =
        serde_json::from_str(&model).expect("the model that generated this crate is JSON");
    let shapes = model["shapes"]
        .as_object()
        .expect("a Smithy model declares shapes");
    let operations: Vec<(&str, &serde_json::Value)> = shapes
        .iter()
        .filter(|(_, shape)| shape["type"] == "operation")
        .filter_map(|(id, shape)| id.rsplit('#').next().map(|name| (name, shape)))
        .collect();
    assert_eq!(
        operations.len(),
        MODELLED_OPERATIONS,
        "case the model's surface: expected this service's {MODELLED_OPERATIONS} operations, \
         got {}",
        operations.len()
    );

    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let table = service_com_amazonaws_docdb_amazonrdsv19::service::published_record_elements::published_record_table(&engine);
    let mut served = 0;
    for (operation, shape) in operations {
        let output = shape["output"]["target"]
            .as_str()
            .expect("every operation of this model declares an output shape");
        let closure = closure_of(shapes, output);
        let answers_with_a_record = closure.iter().any(|shape| {
            shape
                .rsplit('#')
                .next()
                .is_some_and(|name| PUBLISHED_RECORDS.contains(&name))
        });
        assert_eq!(
            table.get(operation).is_some(),
            answers_with_a_record,
            "case {operation}: its response {} one of {PUBLISHED_RECORDS:?}, so it must be \
             served with this door's published record elements: {}",
            match answers_with_a_record {
                true => "can carry",
                false => "carries none of",
            },
            match answers_with_a_record {
                true => "it is missing from the table, or keyed under another name",
                false => "it is wired anyway",
            }
        );
        served += usize::from(answers_with_a_record);
    }
    assert!(
        served > 0,
        "case the model's surface: no operation of this service answers with one of \
         {PUBLISHED_RECORDS:?}, so this rule would be vacuous"
    );
}
