// SPDX-License-Identifier: CC0-1.0

//! WHAT this service says about a reference it resolves no resource for, across its
//! resource FAMILIES — driven end to end over the same router the emulator serves from
//! (the shared `kafka_harness`).
//!
//! RULE: a well-formed Amazon MSK ARN this endpoint holds no resource under is HTTP 404
//! `NotFoundException` whose `message` carries the service's ONE fixed not-found sentence
//! about the resource and nothing of the request, whatever family the ARN names; the input
//! member that carried the reference is reported in `invalidParameter`, which is the member
//! the model declares for naming it. One condition, one sentence, with the attribution where
//! the model puts it — introduced, on the surfaces that state a parameter at fault that way
//! (the REPLICATOR APIs, RECORDED), by that surface's `Invalid parameter <member>: ` framing
//! and by nothing else.
//!
//! The rows span what the rule generalises over: the resource family the ARN names
//! (cluster, replicator), the operation that resolves it (both cluster readers, both
//! replicator readers, the replicator mutation that resolves its path after validating its
//! body), the HTTP method that carries it, and the Region segment of the ARN — this
//! endpoint's and another's. A rule worded per family, or per operation, cannot pass the
//! table.

use serde_json::{json, Value};

use crate::kafka_harness::{pct, Emulator, Reply, ACCOUNT, REGION};

/// The sentence any call of this service answers such a reference with. Written out here
/// rather than imported from the service, so an assertion cannot agree with a constant
/// that is wrong.
const RESOURCE_NOT_FOUND: &str = "The requested resource doesn\u{2019}t exist.";

/// How the surface a row addresses states a parameter at fault: bare, the sentence alone
/// (the cluster APIs and every other family whose refusals carry no member framing), or
/// behind the `Invalid parameter <member>: ` framing the replicator APIs introduce it with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    Bare,
    Parameter,
}

/// The whole message a call that resolved nothing answers: the service's one sentence, in
/// the framing that surface states a parameter at fault with. The member at fault travels in
/// `invalidParameter` either way.
fn expected_message(framing: Framing, member: &str) -> String {
    match framing {
        Framing::Bare => RESOURCE_NOT_FOUND.to_string(),
        Framing::Parameter => format!("Invalid parameter {member}: {RESOURCE_NOT_FOUND}"),
    }
}

/// The wire name of the member a CLUSTER call carries its target's ARN in.
const CLUSTER_ARN_MEMBER: &str = "clusterArn";

/// The wire name of the member a REPLICATOR call carries its target's ARN in.
const REPLICATOR_ARN_MEMBER: &str = "replicatorArn";

/// The identifier form Amazon MSK assigns a resource: a UUID, then the ordinal of the
/// resource within the registry.
const ISSUED_IDENTIFIER: &str = "7f1a9c2e-8d3b-4f6a-9e0c-1b2d3e4f5a6b-1";

/// A `CurrentVersion` of the shape this service mints (`K` and thirteen characters of its
/// token alphabet), so a request carrying one is refused on the resource it names rather
/// than on the member's own form.
const VERSION_TOKEN: &str = "K3AEGXETSR30VB";

/// A well-formed ARN of `region` naming `resource_type`/`name`/[`ISSUED_IDENTIFIER`] — the
/// form this service mints, for a resource it never minted.
fn never_minted_arn(region: &str, resource_type: &str, name: &str) -> String {
    format!("arn:aws:kafka:{region}:{ACCOUNT}:{resource_type}/{name}/{ISSUED_IDENTIFIER}")
}

/// One row: the case, the request to make, and the member the refusal must blame — which is
/// also what decides how the sentence is introduced.
struct Row {
    case: String,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
    /// How the surface the row addresses introduces that member in the message.
    framing: Framing,
    /// The ARN the request carries, which must appear nowhere in the message.
    reference: String,
}

/// Every (family, operation, Region) combination the rule covers.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for region in [REGION, "eu-central-1"] {
        let cluster = never_minted_arn(region, "cluster", "never-minted-cluster");
        let replicator = never_minted_arn(region, "replicator", "never-minted-replicator");
        rows.push(Row {
            case: format!("DescribeCluster on a cluster ARN of {region}"),
            method: "GET",
            uri: format!("/v1/clusters/{}", pct(&cluster)),
            body: None,
            member: CLUSTER_ARN_MEMBER,
            framing: Framing::Bare,
            reference: cluster.clone(),
        });
        rows.push(Row {
            case: format!("DescribeClusterV2 on a cluster ARN of {region}"),
            method: "GET",
            uri: format!("/api/v2/clusters/{}", pct(&cluster)),
            body: None,
            member: CLUSTER_ARN_MEMBER,
            framing: Framing::Bare,
            reference: cluster.clone(),
        });
        rows.push(Row {
            case: format!("DescribeReplicator on a replicator ARN of {region}"),
            method: "GET",
            uri: format!("/replication/v1/replicators/{}", pct(&replicator)),
            body: None,
            member: REPLICATOR_ARN_MEMBER,
            framing: Framing::Parameter,
            reference: replicator.clone(),
        });
        rows.push(Row {
            case: format!("DeleteReplicator on a replicator ARN of {region}"),
            method: "DELETE",
            uri: format!("/replication/v1/replicators/{}", pct(&replicator)),
            body: None,
            member: REPLICATOR_ARN_MEMBER,
            framing: Framing::Parameter,
            reference: replicator.clone(),
        });
        rows.push(Row {
            // Both ends of the replication are named and the quoted version is of the
            // shape the service mints, so the request passes its own body rules and is
            // answered about the replicator its path names.
            case: format!("UpdateReplicationInfo on a replicator ARN of {region}"),
            method: "PUT",
            uri: format!(
                "/replication/v1/replicators/{}/replication-info",
                pct(&replicator)
            ),
            body: Some(json!({
                "currentVersion": VERSION_TOKEN,
                "sourceKafkaClusterArn": never_minted_arn(region, "cluster", "source"),
                "targetKafkaClusterArn": never_minted_arn(region, "cluster", "target"),
            })),
            member: REPLICATOR_ARN_MEMBER,
            framing: Framing::Parameter,
            reference: replicator.clone(),
        });
    }
    rows
}

/// Assert `reply` is the 404 the rule calls for: that one sentence as the message, in the
/// surface's framing, the member at fault in `invalidParameter`, and nothing of the request
/// in the text.
fn assert_not_found(reply: &Reply, case: &str, member: &str, framing: Framing, reference: &str) {
    let expected = expected_message(framing, member);
    assert_eq!(
        (reply.status, reply.error_code()),
        (404, "NotFoundException"),
        "case {case:?}: expected 404 NotFoundException, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        expected,
        "case {case:?}: expected the message {expected:?}, got {:?}",
        reply.error_message()
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(member),
        "case {case:?}: expected the refusal to blame {member:?}, got {}",
        reply.body
    );
    for leaked in [reference, REGION, ACCOUNT] {
        assert!(
            !reply.error_message().contains(leaked),
            "case {case:?}: the message must carry no part of the request ({leaked:?}), got \
             {:?}",
            reply.error_message()
        );
    }
}

/// RULE: one sentence for one condition, across the families and the operations that
/// resolve a reference — bare, or behind the framing its surface states a parameter at fault
/// with.
#[tokio::test]
async fn every_family_words_an_unresolvable_reference_alike() {
    let emulator = Emulator::new();
    for row in rows() {
        let reply = emulator.call(row.method, &row.uri, row.body.clone()).await;
        assert_not_found(&reply, &row.case, row.member, row.framing, &row.reference);
    }
}

/// RULE, the other end of it: a replicator this endpoint really HELD and released is
/// answered in those same words — the wording is about the condition, not about whether
/// this endpoint ever minted the resource.
#[tokio::test]
async fn a_released_replicator_is_worded_like_one_never_minted() {
    let emulator = Emulator::new();
    let source = emulator
        .create_ok(&crate::kafka_harness::ClusterRequest::named(
            "wording-wide-source",
        ))
        .await;
    let target = emulator
        .create_ok(&crate::kafka_harness::ClusterRequest::named(
            "wording-wide-target",
        ))
        .await;
    let created = emulator
        .call(
            "POST",
            "/replication/v1/replicators",
            Some(json!({
                "replicatorName": "wording-wide-released",
                "serviceExecutionRoleArn": "arn:aws:iam::000000000000:role/msk-replicator",
                "kafkaClusters": [
                    {
                        "amazonMskCluster": { "mskClusterArn": source },
                        "vpcConfig": { "subnetIds": ["subnet-0a1b2c3d", "subnet-0a1b2c3e"] },
                    },
                    {
                        "amazonMskCluster": { "mskClusterArn": target },
                        "vpcConfig": { "subnetIds": ["subnet-0a1b2c3d", "subnet-0a1b2c3e"] },
                    },
                ],
                "replicationInfoList": [{
                    "sourceKafkaClusterArn": source,
                    "targetKafkaClusterArn": target,
                    "targetCompressionType": "NONE",
                    "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
                    "topicReplication": { "topicsToReplicate": [".*"] },
                }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case \"create the replicator to release\": expected 200, got {} {}",
        created.status, created.body
    );
    let held = created
        .at("/replicatorArn")
        .as_str()
        .expect("CreateReplicator reported no replicatorArn")
        .to_string();
    let deleted = emulator
        .call(
            "DELETE",
            &format!("/replication/v1/replicators/{}", pct(&held)),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "case \"release the replicator\": expected 200, got {} {}",
        deleted.status, deleted.body
    );

    let reply = emulator
        .call(
            "GET",
            &format!("/replication/v1/replicators/{}", pct(&held)),
            None,
        )
        .await;
    assert_not_found(
        &reply,
        "DescribeReplicator on a replicator this endpoint released",
        REPLICATOR_ARN_MEMBER,
        Framing::Parameter,
        &held,
    );
}
