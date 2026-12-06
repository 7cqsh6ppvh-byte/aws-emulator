// SPDX-License-Identifier: CC0-1.0

//! WHICH of this service's transitions hold a caller in a transient value, over
//! the whole family of cluster updates.
//!
//! RULE under test: a cluster CONFIGURATION change answers the handle of the
//! cluster operation it filed and no status of the cluster
//! (`{ClusterArn, ClusterOperationArn}` is the whole output of every `Update*`
//! operation in the model), so the handle a caller is given back is the unit of
//! WORK and not a transient status to poll: the change is in effect for that
//! caller's FIRST read. The cluster reads `ACTIVE` at the new `CurrentVersion`
//! with no active operation, and the operation the call answered reads back
//! `UPDATE_COMPLETE` with the instant it ended.
//!
//! The rows differ along WHICH update made the change — eight of the ten
//! cluster-update operations this crate serves, each writing a different member of
//! the stored cluster — so the rule is the family's and not one route's. The other
//! two are driven under the same rule by the suites that own them:
//! `cluster_configuration_update.rs` for `UpdateClusterConfiguration` and
//! `kafka_version_update.rs` for `UpdateClusterKafkaVersion`, each of which needs a
//! stored configuration or a version ladder of its own to call at all.
//!
//! The CONTRAST row is `RebootBroker`, whose response is the same pair and which
//! therefore shares the first half of the rule, but which changes no cluster
//! attribute at all: what it has to be observable AS is a rolling restart of the
//! nodes, so it keeps a span of its own and its first read reports the cluster
//! `REBOOTING_BROKER` with the operation `REBOOT_IN_PROGRESS`. Without it the rule
//! would read as "no cluster operation is ever observable", which is not it.
//!
//! Every read here is the FIRST one taken after the call it is about, so a change
//! that needed a second probe fails. Nothing sleeps: the only wait is the shared
//! poll-until-ACTIVE helper for the cluster's own creation span.

use serde_json::{json, Value};

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The two states MSK reports a configuration change's operation in, and the two
/// it reports a node restart's in. Spelled out here rather than imported, so an
/// assertion cannot agree with a constant that is wrong.
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const REBOOT_IN_PROGRESS: &str = "REBOOT_IN_PROGRESS";

/// One row: the update, how it is called, and the member a reader reports the
/// change back under once it has landed.
struct UpdateRow {
    case: &'static str,
    method: &'static str,
    /// The path under `/v1/clusters/{ClusterArn}` the operation is bound to.
    suffix: &'static str,
    /// The body, over the `CurrentVersion` the cluster will accept its next change
    /// from.
    body: fn(&str) -> Value,
    /// Where a cluster reader reports the value this change moves.
    applied_at: &'static str,
    /// What that member reads once the change is in effect.
    applied: Value,
}

/// Eight of this crate's cluster-update operations, each carrying a change to a
/// different member of the stored cluster. The other two are driven by the suites
/// named in this module's header.
fn update_rows() -> Vec<UpdateRow> {
    vec![
        UpdateRow {
            case: "UpdateStorage",
            method: "PUT",
            suffix: "/storage",
            body: |version| json!({ "currentVersion": version, "volumeSizeGB": 1234 }),
            applied_at: "/clusterInfo/brokerNodeGroupInfo/storageInfo/ebsStorageInfo/volumeSize",
            applied: json!(1234),
        },
        UpdateRow {
            case: "UpdateBrokerStorage",
            method: "PUT",
            suffix: "/nodes/storage",
            body: |version| {
                json!({
                    "currentVersion": version,
                    // `BrokerEBSVolumeInfo$KafkaBrokerNodeId` documents the keyword
                    // ALL: the change applies to every broker of the cluster.
                    "targetBrokerEBSVolumeInfo": [
                        { "kafkaBrokerNodeId": "ALL", "volumeSizeGB": 2345 }
                    ],
                })
            },
            applied_at: "/clusterInfo/brokerNodeGroupInfo/storageInfo/ebsStorageInfo/volumeSize",
            applied: json!(2345),
        },
        UpdateRow {
            case: "UpdateBrokerCount",
            method: "PUT",
            suffix: "/nodes/count",
            body: |version| {
                json!({ "currentVersion": version, "targetNumberOfBrokerNodes": 6 })
            },
            applied_at: "/clusterInfo/numberOfBrokerNodes",
            applied: json!(6),
        },
        UpdateRow {
            case: "UpdateBrokerType",
            method: "PUT",
            suffix: "/nodes/type",
            body: |version| {
                json!({ "currentVersion": version, "targetInstanceType": "kafka.m5.xlarge" })
            },
            applied_at: "/clusterInfo/brokerNodeGroupInfo/instanceType",
            applied: json!("kafka.m5.xlarge"),
        },
        UpdateRow {
            case: "UpdateConnectivity",
            method: "PUT",
            suffix: "/connectivity",
            body: |version| {
                json!({
                    "currentVersion": version,
                    "connectivityInfo": {
                        "vpcConnectivity": {
                            "clientAuthentication": { "sasl": { "iam": { "enabled": true } } },
                        },
                    },
                })
            },
            applied_at: "/clusterInfo/brokerNodeGroupInfo/connectivityInfo/vpcConnectivity\
                         /clientAuthentication/sasl/iam/enabled",
            applied: json!(true),
        },
        UpdateRow {
            case: "UpdateMonitoring",
            method: "PUT",
            suffix: "/monitoring",
            body: |version| {
                json!({ "currentVersion": version, "enhancedMonitoring": "PER_BROKER" })
            },
            applied_at: "/clusterInfo/enhancedMonitoring",
            applied: json!("PER_BROKER"),
        },
        UpdateRow {
            case: "UpdateSecurity",
            method: "PATCH",
            suffix: "/security",
            body: |version| {
                json!({
                    "currentVersion": version,
                    "encryptionInfo": {
                        "encryptionInTransit": { "clientBroker": "TLS" },
                    },
                })
            },
            applied_at: "/clusterInfo/encryptionInfo/encryptionInTransit/clientBroker",
            applied: json!("TLS"),
        },
        UpdateRow {
            case: "UpdateRebalancing",
            method: "PUT",
            suffix: "/rebalancing",
            body: |version| {
                json!({ "currentVersion": version, "rebalancing": { "status": "PAUSED" } })
            },
            applied_at: "/clusterInfo/rebalancing/status",
            applied: json!("PAUSED"),
        },
    ]
}

/// RULE: a cluster configuration change is in effect for the caller's FIRST read
/// of the cluster and of the operation the call answered.
#[tokio::test]
async fn every_cluster_update_is_in_effect_for_the_callers_first_read() {
    let emulator = Emulator::new();
    for row in update_rows() {
        let case = row.case;
        let arn = emulator
            .create_ok(&ClusterRequest {
                brokers: 3,
                ..ClusterRequest::named(&format!("first-read-{}", case.to_lowercase()))
            })
            .await;
        let version = poll_until_active(&emulator, &arn, case).await;

        let accepted = emulator
            .call(
                row.method,
                &format!("/v1/clusters/{}{}", pct(&arn), row.suffix),
                Some((row.body)(&version)),
            )
            .await;
        assert_eq!(
            accepted.status, 200,
            "case {case}: expected the update to be accepted, got {} {}",
            accepted.status, accepted.body
        );
        let operation_arn = accepted.body["clusterOperationArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: an accepted update must hand back a clusterOperationArn, got {}",
                    accepted.body
                )
            })
            .to_string();
        assert!(
            operation_arn
                .starts_with(&format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster-operation/")),
            "case {case}: expected a cluster-operation ARN of this endpoint, got {operation_arn:?}"
        );

        // The FIRST read of the operation the call answered: it is complete, and it
        // reports the instant it ended.
        let operation = describe_operation(&emulator, &operation_arn).await;
        assert_eq!(
            operation
                .at("/clusterOperationInfo/operationState")
                .as_str(),
            Some(UPDATE_COMPLETE),
            "case {case}: expected {UPDATE_COMPLETE} on the caller's first read of the \
             operation its update answered, got {}",
            operation.body
        );
        assert!(
            !operation.at("/clusterOperationInfo/endTime").is_null(),
            "case {case}: a complete operation reports when it ended, got {}",
            operation.body
        );

        // And the FIRST read of the cluster: serving again, at the submitted value
        // and a new version, with no operation of its own in flight.
        let described = emulator.describe(&arn).await;
        assert_eq!(
            described.at("/clusterInfo/state").as_str(),
            Some("ACTIVE"),
            "case {case}: expected the cluster ACTIVE on the first read after the update, got {}",
            described.body
        );
        assert!(
            described.at("/clusterInfo/activeOperationArn").is_null(),
            "case {case}: a completed update is no longer the cluster's active operation, got {}",
            described.body
        );
        assert_eq!(
            described.at(row.applied_at),
            &row.applied,
            "case {case}: expected {} to read {} on the first read, got {}",
            row.applied_at,
            row.applied,
            described.body
        );
        assert_ne!(
            described.at("/clusterInfo/currentVersion").as_str(),
            Some(version.as_str()),
            "case {case}: an accepted update generates the cluster's next version, got {}",
            described.body
        );
    }
}

/// RULE (the contrast): a node restart answers the same pair and changes no cluster
/// attribute, so it is NOT a configuration change — it keeps a span of its own, and
/// the caller's first read reports it still rolling.
#[tokio::test]
async fn a_node_restart_is_still_observable_while_it_rolls() {
    // Rows: the restart differs along WHICH node it names, so what is asserted is
    // the operation's own span rather than one request's.
    let rows: &[(&str, Value)] = &[
        ("the first node", json!({ "brokerIds": ["1"] })),
        ("another node", json!({ "brokerIds": ["2"] })),
    ];

    let emulator = Emulator::new();
    for (index, (case, body)) in rows.iter().enumerate() {
        let arn = emulator
            .create_ok(&ClusterRequest {
                brokers: 3,
                ..ClusterRequest::named(&format!("first-read-reboot-{index}"))
            })
            .await;
        poll_until_active(&emulator, &arn, case).await;

        let accepted = emulator
            .call(
                "PUT",
                &format!("/v1/clusters/{}/reboot-broker", pct(&arn)),
                Some(body.clone()),
            )
            .await;
        assert_eq!(
            accepted.status, 200,
            "case {case}: expected the restart to be accepted, got {} {}",
            accepted.status, accepted.body
        );
        let operation_arn = accepted.body["clusterOperationArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case}: RebootBroker handed back no clusterOperationArn")
            })
            .to_string();

        let operation = describe_operation(&emulator, &operation_arn).await;
        assert_eq!(
            operation
                .at("/clusterOperationInfo/operationState")
                .as_str(),
            Some(REBOOT_IN_PROGRESS),
            "case {case}: expected {REBOOT_IN_PROGRESS} while the restart rolls, got {}",
            operation.body
        );
        let described = emulator.describe(&arn).await;
        assert_eq!(
            (
                described.at("/clusterInfo/state").as_str(),
                described.at("/clusterInfo/activeOperationArn").as_str(),
            ),
            (Some("REBOOTING_BROKER"), Some(operation_arn.as_str())),
            "case {case}: expected the cluster REBOOTING_BROKER on the restart's own \
             operation, got {}",
            described.body
        );

        // And it settles on the clock, without any caller having to ask twice.
        poll_until_active(&emulator, &arn, case).await;
        assert!(
            emulator
                .describe(&arn)
                .await
                .at("/clusterInfo/activeOperationArn")
                .is_null(),
            "case {case}: a landed restart is no longer the cluster's active operation"
        );
    }
}

/// `DescribeClusterOperation`: `GET /v1/operations/{ClusterOperationArn}`, per the
/// operation's `http` binding in the model.
async fn describe_operation(emulator: &Emulator, operation_arn: &str) -> Reply {
    emulator
        .call("GET", &format!("/v1/operations/{}", pct(operation_arn)), None)
        .await
}
