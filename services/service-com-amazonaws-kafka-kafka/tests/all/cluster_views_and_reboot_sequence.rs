// SPDX-License-Identifier: CC0-1.0

//! The two projections of ONE cluster, and the asynchronous statuses a client
//! drives a topic and a broker restart through — both over the same
//! `MultiServiceRouter` the emulator serves from.
//!
//! RULE 1: `ClusterInfo` (`DescribeCluster`) and `Cluster`
//! (`DescribeClusterV2`) are two projections of one stored record, so at any one
//! moment they report the SAME lifecycle state, identity, current version and
//! broker count — v2 nesting the provisioned members under `Provisioned` where v1
//! flattens them — and neither read CONSUMES the phase the record is in: a cluster
//! still being provisioned reports `CREATING` to both readers however many times
//! either is called, until the instant the service owes the transition passes.
//!
//! RULE 2: every asynchronous status this sequence walks reaches its TERMINAL
//! value, and the configuration a client set survives it: a created topic settles
//! to `ACTIVE`, an accepted `UpdateTopic` is readable back as the same base64
//! topic-configuration string, and each `RebootBroker` hands back a cluster
//! operation that reaches `REBOOT_COMPLETE` with the cluster passing
//! `REBOOTING_BROKER` and returning to `ACTIVE` — so a client that polls either
//! lifecycle reaches a verdict instead of polling forever.
//!
//! Each suite asserts its rule over a TABLE whose rows differ along what the rule
//! generalises over — which API created the cluster, how many brokers it holds, the
//! broker type and volume size it was asked for, which of its brokers is restarted,
//! and the configuration values submitted — rather than along one recorded request.
//! Every wait is a wait for the CONDITION under a generous deadline, and the one
//! phase a suite must read while it is still in flight is held open through the
//! harness's [`hold_until`], so no assertion here depends on how fast the host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::kafka_harness::{hold_until, pct, Emulator, Owed, Reply, HELD_WINDOW};

/// How long a suite waits for a value the clock owes a cluster, a topic or a
/// cluster operation before calling it a failure: far longer than any span this
/// service owes a transition, so a deadline says nothing about how fast the host
/// runs.
const SETTLED_DEADLINE: Duration = Duration::from_secs(90);

/// The cadence an unsettled record is re-read at — a probing interval, not a bound
/// on the transition.
const PROBE_INTERVAL: Duration = Duration::from_millis(50);

/// Which create API a row stands its cluster up through: the two creates that mint
/// a provisioned cluster, whose readers must then agree about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Create {
    /// `CreateCluster`, `POST /v1/clusters`.
    V1,
    /// `CreateClusterV2`, `POST /api/v2/clusters`, with a `Provisioned` block.
    V2,
}

/// One row of the cluster table: the shape of the cluster a row stands up, and
/// which API it is created through.
#[derive(Debug, Clone)]
struct ClusterRow {
    case: &'static str,
    create: Create,
    name: &'static str,
    brokers: i64,
    instance_type: &'static str,
    subnets: &'static [&'static str],
    /// `EBSStorageInfo$VolumeSize`, in GiB — `None` where the row omits the member
    /// and leaves the service's own default.
    volume_size: Option<i64>,
}

impl ClusterRow {
    /// The `BrokerNodeGroupInfo` both creates carry, which is where the broker
    /// type, the client subnets and the volume size travel.
    fn broker_node_group_info(&self) -> Value {
        let mut info = json!({
            "instanceType": self.instance_type,
            "clientSubnets": self.subnets,
        });
        if let Some(volume_size) = self.volume_size {
            info["storageInfo"] = json!({ "ebsStorageInfo": { "volumeSize": volume_size } });
        }
        info
    }

    /// The body this row submits, in the shape its own create API takes: the v1
    /// create flattens the provisioned members onto the request, the v2 create
    /// nests them under `Provisioned`.
    fn body(&self) -> Value {
        match self.create {
            Create::V1 => json!({
                "clusterName": self.name,
                "kafkaVersion": KAFKA_VERSION,
                "numberOfBrokerNodes": self.brokers,
                "brokerNodeGroupInfo": self.broker_node_group_info(),
            }),
            Create::V2 => json!({
                "clusterName": self.name,
                "provisioned": {
                    "kafkaVersion": KAFKA_VERSION,
                    "numberOfBrokerNodes": self.brokers,
                    "brokerNodeGroupInfo": self.broker_node_group_info(),
                },
            }),
        }
    }

    fn uri(&self) -> &'static str {
        match self.create {
            Create::V1 => "/v1/clusters",
            Create::V2 => "/api/v2/clusters",
        }
    }
}

/// An Apache Kafka version Amazon MSK still offers for a NEW cluster, so every row
/// is admitted: the version is not what these rules generalise over.
const KAFKA_VERSION: &str = "3.9.x";

/// Create the row's cluster and hand back the ARN the service minted, asserting
/// that the create itself reported the cluster still being provisioned.
async fn create_cluster(emulator: &Emulator, row: &ClusterRow) -> String {
    let reply = emulator.call("POST", row.uri(), Some(row.body())).await;
    assert_eq!(
        reply.status, 200,
        "case {:?}: expected the create to return 200, got {} {}",
        row.case, reply.status, reply.body
    );
    assert_eq!(
        reply.at("/state").as_str(),
        Some("CREATING"),
        "case {:?}: a create reports the cluster still being provisioned, got {}",
        row.case,
        reply.body
    );
    reply
        .at("/clusterArn")
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: the create reported no clusterArn", row.case))
        .to_string()
}

/// The `clusterInfo` `DescribeCluster` reports, as a value a suite can read
/// members off.
async fn v1_view(emulator: &Emulator, arn: &str, case: &str) -> Value {
    let reply = emulator.describe(arn).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected DescribeCluster to answer, got {} {}",
        reply.status, reply.body
    );
    reply.at("/clusterInfo").clone()
}

/// The `clusterInfo` `DescribeClusterV2` reports for the same ARN.
async fn v2_view(emulator: &Emulator, arn: &str, case: &str) -> Value {
    let reply = emulator.describe_v2(arn).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected DescribeClusterV2 to answer, got {} {}",
        reply.status, reply.body
    );
    reply.at("/clusterInfo").clone()
}

/// A member of a cluster view, as a string — every member compared below is one.
fn member(view: &Value, pointer: &str, case: &str, reader: &str) -> String {
    view.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the {reader} view reports no {pointer}: {view}"))
        .to_string()
}

/// Assert the two views of one cluster agree on the members BOTH shapes carry:
/// the lifecycle state, the identity, the current version and the broker count
/// (flattened on v1, nested under `Provisioned` on v2).
fn assert_views_agree(v1: &Value, v2: &Value, case: &str, moment: &str) {
    for pointer in ["/state", "/clusterArn", "/clusterName", "/currentVersion"] {
        let (left, right) = (
            member(v1, pointer, case, "v1"),
            member(v2, pointer, case, "v2"),
        );
        assert_eq!(
            left, right,
            "case {case:?}: {moment}: the v1 and v2 reads of one cluster must report the same \
             {pointer}, got v1 {left:?} and v2 {right:?}"
        );
    }
    let v1_brokers = v1.pointer("/numberOfBrokerNodes").cloned();
    let v2_brokers = v2.pointer("/provisioned/numberOfBrokerNodes").cloned();
    assert_eq!(
        v1_brokers, v2_brokers,
        "case {case:?}: {moment}: v1 numberOfBrokerNodes and v2 provisioned.numberOfBrokerNodes \
         must be the same count, got {v1_brokers:?} and {v2_brokers:?}"
    );
    assert_eq!(
        v1.pointer("/activeOperationArn").cloned(),
        v2.pointer("/activeOperationArn").cloned(),
        "case {case:?}: {moment}: both views must report the same activeOperationArn, got \
         {:?} and {:?}",
        v1.pointer("/activeOperationArn"),
        v2.pointer("/activeOperationArn")
    );
}

/// Read both views and hand them back, asserting they agree — the one reading
/// every step of the first suite takes.
async fn agreeing_views(
    emulator: &Emulator,
    arn: &str,
    case: &str,
    moment: &str,
) -> (Value, Value) {
    let v1 = v1_view(emulator, arn, case).await;
    let v2 = v2_view(emulator, arn, case).await;
    assert_views_agree(&v1, &v2, case, moment);
    (v1, v2)
}

/// Poll `DescribeCluster` until it reports `state`, and hand back both views at
/// that moment. Waits for the CONDITION, since the transition is one the clock owes
/// the cluster.
async fn poll_cluster_state(
    emulator: &Emulator,
    arn: &str,
    state: &str,
    case: &str,
) -> (Value, Value) {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let v1 = v1_view(emulator, arn, case).await;
        if member(&v1, "/state", case, "v1") == state {
            let v2 = v2_view(emulator, arn, case).await;
            assert_views_agree(&v1, &v2, case, &format!("once the cluster reported {state}"));
            return (v1, v2);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster never reported {state}, last read {v1}"
        );
        std::thread::sleep(PROBE_INTERVAL);
    }
}

/// `RebootBroker` on `broker_id`, which must be accepted, handing back the cluster
/// operation ARN it reports.
async fn reboot_broker(emulator: &Emulator, arn: &str, broker_id: &str, case: &str) -> String {
    let reply = emulator
        .call(
            "PUT",
            &format!("/v1/clusters/{}/reboot-broker", pct(arn)),
            Some(json!({ "brokerIds": [broker_id] })),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected RebootBroker({broker_id}) to be accepted, got {} {}",
        reply.status, reply.body
    );
    reply
        .at("/clusterOperationArn")
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: RebootBroker({broker_id}) reported no clusterOperationArn")
        })
        .to_string()
}

/// `DescribeClusterOperationV2`'s `OperationState` for `operation` — the reader a
/// client that was handed a `ClusterOperationArn` polls.
async fn operation_state_v2(emulator: &Emulator, operation: &str, case: &str) -> String {
    let reply = emulator
        .call("GET", &format!("/api/v2/operations/{}", pct(operation)), None)
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected the operation ARN to resolve, got {} {}",
        reply.status, reply.body
    );
    member(
        &reply.at("/clusterOperationInfo").clone(),
        "/operationState",
        case,
        "operation",
    )
}

/// Poll that reader until the operation reports `state`.
async fn poll_operation_state(emulator: &Emulator, operation: &str, state: &str, case: &str) {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let reported = operation_state_v2(emulator, operation, case).await;
        if reported == state {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the operation never reported {state}, last read {reported}"
        );
        std::thread::sleep(PROBE_INTERVAL);
    }
}

/// RULE 1, over the table: the v1 and v2 reads of one cluster never disagree, and
/// the phase a cluster is in is not consumed by reading it.
#[tokio::test]
async fn the_v1_and_v2_cluster_views_agree_at_every_moment_of_the_lifecycle() {
    let rows = [
        ClusterRow {
            case: "v1 create, two burstable brokers on a 1 GiB volume",
            create: Create::V1,
            name: "views-v1-two",
            brokers: 2,
            instance_type: "kafka.t3.small",
            subnets: &["subnet-a", "subnet-b"],
            volume_size: Some(1),
        },
        ClusterRow {
            case: "v1 create, three standard brokers, default volume",
            create: Create::V1,
            name: "views-v1-three",
            brokers: 3,
            instance_type: "kafka.m5.large",
            subnets: &["subnet-a", "subnet-b", "subnet-c"],
            volume_size: None,
        },
        ClusterRow {
            case: "v2 create, two standard brokers on a 10 GiB volume",
            create: Create::V2,
            name: "views-v2-two",
            brokers: 2,
            instance_type: "kafka.m5.large",
            subnets: &["subnet-a", "subnet-b"],
            volume_size: Some(10),
        },
    ];

    let emulator = Emulator::new();
    for row in rows {
        let case = row.case;
        let arn = create_cluster(&emulator, &row).await;

        // The provisioning phase is held open, so what the reads below report is
        // the rule rather than a race with the span: a client reads the cluster
        // through BOTH APIs, several times, while it is still being provisioned.
        hold_until(&emulator, Owed::ClusterActivation(&arn), HELD_WINDOW);
        for probe in 1..=3 {
            let moment = format!("read {probe} while the cluster is still being provisioned");
            let (v1, v2) = agreeing_views(&emulator, &arn, case, &moment).await;
            for (reader, view) in [("v1", &v1), ("v2", &v2)] {
                assert_eq!(
                    member(view, "/state", case, reader),
                    "CREATING",
                    "case {case:?}: {moment}: the {reader} read of a cluster still being \
                     provisioned reports CREATING, got {view}"
                );
            }
            assert_eq!(
                v2.pointer("/clusterType").and_then(Value::as_str),
                Some("PROVISIONED"),
                "case {case:?}: {moment}: the v2 read reports the cluster's kind, got {v2}"
            );
        }

        // Owed now: the next read of either API materialises the transition, and
        // both must then report the settled cluster.
        hold_until(&emulator, Owed::ClusterActivation(&arn), Duration::ZERO);
        let (active_v1, _) = poll_cluster_state(&emulator, &arn, "ACTIVE", case).await;
        assert_eq!(
            active_v1.pointer("/numberOfBrokerNodes").and_then(Value::as_i64),
            Some(row.brokers),
            "case {case:?}: the settled cluster holds the brokers the create asked for, got {}",
            active_v1
        );
        let settled_version = member(&active_v1, "/currentVersion", case, "v1");

        // A restart of one broker moves the cluster into a state both views must
        // report, with the operation ARN both views must name.
        let operation = reboot_broker(&emulator, &arn, "1", case).await;
        let (rebooting_v1, _) =
            agreeing_views(&emulator, &arn, case, "while a broker is restarting").await;
        assert_eq!(
            member(&rebooting_v1, "/state", case, "v1"),
            "REBOOTING_BROKER",
            "case {case:?}: a cluster whose broker is restarting reports REBOOTING_BROKER, got {}",
            rebooting_v1
        );
        assert_eq!(
            rebooting_v1
                .pointer("/activeOperationArn")
                .and_then(Value::as_str),
            Some(operation.as_str()),
            "case {case:?}: the restarting cluster names the operation the call handed back, got {}",
            rebooting_v1
        );

        let (after_v1, _) = poll_cluster_state(&emulator, &arn, "ACTIVE", case).await;
        assert_eq!(
            member(&after_v1, "/currentVersion", case, "v1"),
            settled_version,
            "case {case:?}: a restart changes no cluster attribute, so the version is unchanged"
        );
        assert_eq!(
            after_v1.pointer("/numberOfBrokerNodes").and_then(Value::as_i64),
            Some(row.brokers),
            "case {case:?}: the cluster's broker inventory survives the restart, got {after_v1}"
        );
    }
}

/// One row of the topic-and-restart table: the cluster it runs on, the topic it
/// creates and the two configurations it sets, in order.
#[derive(Debug, Clone)]
struct SequenceRow {
    cluster: ClusterRow,
    topic: &'static str,
    partitions: i64,
    replication: i64,
    /// `retention.ms` values, submitted one after the other: the first before the
    /// brokers are restarted, the second after.
    retentions: [&'static str; 2],
}

/// The base64 topic-configuration string a client sets `retention.ms` with, which
/// is what `TopicInfo$Configs` carries on the wire.
fn retention_configs(retention_ms: &str) -> String {
    ::aws_smithy_types::base64::encode(json!({ "retention.ms": retention_ms }).to_string())
}

/// `DescribeTopic` for `topic` on `cluster_arn`, which must answer.
async fn describe_topic(emulator: &Emulator, cluster_arn: &str, topic: &str, case: &str) -> Reply {
    let reply = emulator
        .call(
            "GET",
            &format!("/v1/clusters/{}/topics/{}", pct(cluster_arn), pct(topic)),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected DescribeTopic to answer, got {} {}",
        reply.status, reply.body
    );
    reply
}

/// Poll `DescribeTopic` until the topic reports `ACTIVE`, and hand that read back.
async fn poll_topic_active(
    emulator: &Emulator,
    cluster_arn: &str,
    topic: &str,
    case: &str,
) -> Reply {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let described = describe_topic(emulator, cluster_arn, topic, case).await;
        if described.at("/status").as_str() == Some("ACTIVE") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the topic never reported ACTIVE, last read {}",
            described.body
        );
        std::thread::sleep(PROBE_INTERVAL);
    }
}

/// The broker ids `ListNodes` reports for `cluster_arn`, in the order it reports
/// them, spelled as a `RebootBroker` request carries them.
///
/// `BrokerNodeInfo$BrokerId` is a `__double` in the model, so the id travels as a
/// number and is read back as one.
async fn listed_broker_ids(emulator: &Emulator, cluster_arn: &str, case: &str) -> Vec<String> {
    let reply = emulator
        .call("GET", &format!("/v1/clusters/{}/nodes", pct(cluster_arn)), None)
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected ListNodes to answer, got {} {}",
        reply.status, reply.body
    );
    reply
        .at("/nodeInfoList")
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: ListNodes reported no nodeInfoList: {}", reply.body))
        .iter()
        .map(|node| {
            let id = node
                .pointer("/brokerNodeInfo/brokerId")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("case {case:?}: a node reported no brokerId: {node}"));
            format!("{}", id as i64)
        })
        .collect()
}

/// RULE 2, over the table: the topic status, the topic configuration and the
/// cluster operation each reach their terminal value, so a client polling any of
/// them reaches a verdict.
#[tokio::test]
async fn the_topic_and_broker_restart_statuses_each_reach_a_terminal_value() {
    let rows = [
        SequenceRow {
            cluster: ClusterRow {
                case: "two burstable brokers on a 1 GiB volume",
                create: Create::V1,
                name: "sequence-two-brokers",
                brokers: 2,
                instance_type: "kafka.t3.small",
                subnets: &["subnet-a", "subnet-b"],
                volume_size: Some(1),
            },
            topic: "orders",
            partitions: 1,
            replication: 1,
            retentions: ["3600000", "7200000"],
        },
        SequenceRow {
            cluster: ClusterRow {
                case: "three standard brokers, replicated topic",
                create: Create::V2,
                name: "sequence-three-brokers",
                brokers: 3,
                instance_type: "kafka.m5.large",
                subnets: &["subnet-a", "subnet-b", "subnet-c"],
                volume_size: Some(10),
            },
            topic: "payments.inbound",
            partitions: 2,
            replication: 2,
            retentions: ["-1", "86400000"],
        },
    ];

    let emulator = Emulator::new();
    for row in rows {
        let case = row.cluster.case;
        let arn = create_cluster(&emulator, &row.cluster).await;
        poll_cluster_state(&emulator, &arn, "ACTIVE", case).await;

        // The topic is created on the settled cluster, reports the phase it is in,
        // and reaches ACTIVE without any further call to push it there.
        let created = emulator
            .call(
                "POST",
                &format!("/v1/clusters/{}/topics", pct(&arn)),
                Some(json!({
                    "topicName": row.topic,
                    "partitionCount": row.partitions,
                    "replicationFactor": row.replication,
                })),
            )
            .await;
        assert_eq!(
            (created.status, created.at("/status").as_str()),
            (200, Some("CREATING")),
            "case {case:?}: CreateTopic reports the topic still being created, got {} {}",
            created.status,
            created.body
        );
        let settled = poll_topic_active(&emulator, &arn, row.topic, case).await;
        assert_eq!(
            settled.at("/topicName").as_str(),
            Some(row.topic),
            "case {case:?}: the settled topic is the one that was created, got {}",
            settled.body
        );

        // The first configuration, set before the restart.
        let first = row.retentions[0];
        let updated = emulator
            .call(
                "PUT",
                &format!("/v1/clusters/{}/topics/{}", pct(&arn), pct(row.topic)),
                Some(json!({ "configs": retention_configs(first) })),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected UpdateTopic to be accepted, got {} {}",
            updated.status, updated.body
        );
        let echoed = poll_topic_active(&emulator, &arn, row.topic, case).await;
        assert_eq!(
            echoed.at("/configs").as_str(),
            Some(retention_configs(first).as_str()),
            "case {case:?}: DescribeTopic must echo the configuration that was set, got {}",
            echoed.body
        );

        // Every broker the cluster reports is restarted in turn, one call each, and
        // each restart's operation is polled to its terminal state through the ARN
        // the call handed back.
        let broker_ids = listed_broker_ids(&emulator, &arn, case).await;
        assert_eq!(
            broker_ids.len(),
            usize::try_from(row.cluster.brokers).expect("a row's broker count fits a usize"),
            "case {case:?}: ListNodes reports one node per broker, got {broker_ids:?}"
        );
        for broker_id in &broker_ids {
            let operation = reboot_broker(&emulator, &arn, broker_id, case).await;
            assert_eq!(
                operation_state_v2(&emulator, &operation, case).await,
                "REBOOT_IN_PROGRESS",
                "case {case:?}: broker {broker_id}'s restart is in progress until its span elapses"
            );
            poll_operation_state(&emulator, &operation, "REBOOT_COMPLETE", case).await;
            let (back, _) = poll_cluster_state(&emulator, &arn, "ACTIVE", case).await;
            assert_eq!(
                back.pointer("/activeOperationArn").and_then(Value::as_str),
                None,
                "case {case:?}: a cluster with no operation in flight names none, got {back}"
            );
            let survived = describe_topic(&emulator, &arn, row.topic, case).await;
            assert_eq!(
                (
                    survived.at("/status").as_str(),
                    survived.at("/configs").as_str()
                ),
                (Some("ACTIVE"), Some(retention_configs(first).as_str())),
                "case {case:?}: the topic is usable and keeps its configuration across broker \
                 {broker_id}'s restart, got {}",
                survived.body
            );
        }

        // And the topic still takes a new configuration once the brokers are back.
        let second = row.retentions[1];
        let again = emulator
            .call(
                "PUT",
                &format!("/v1/clusters/{}/topics/{}", pct(&arn), pct(row.topic)),
                Some(json!({ "configs": retention_configs(second) })),
            )
            .await;
        assert_eq!(
            again.status, 200,
            "case {case:?}: expected the second UpdateTopic to be accepted, got {} {}",
            again.status, again.body
        );
        let echoed = poll_topic_active(&emulator, &arn, row.topic, case).await;
        assert_eq!(
            echoed.at("/configs").as_str(),
            Some(retention_configs(second).as_str()),
            "case {case:?}: DescribeTopic must echo the second configuration, got {}",
            echoed.body
        );
    }
}
