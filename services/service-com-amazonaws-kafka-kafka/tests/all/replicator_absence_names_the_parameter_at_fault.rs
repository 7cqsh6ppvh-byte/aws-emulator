// SPDX-License-Identifier: CC0-1.0

//! WHICH words Amazon MSK answers a REPLICATOR reference it resolves nothing for, read
//! where a client reads them: over the same `MultiServiceRouter` the emulator serves from
//! (the shared `kafka_harness`).
//!
//! RULE: the surface that states a parameter at fault inside its message — the Replicator
//! APIs, which say `Invalid parameter <member>: ` before every such refusal — states a
//! reference that resolved to NOTHING that way too: HTTP 404 `NotFoundException` whose
//! message is that framing of the member that carried the reference followed by the
//! service's fixed sentence for an absent resource, with the same member reported in
//! `invalidParameter` and no part of the request in the text. The families whose refusals
//! frame no parameter in their message answer that sentence BARE, so which form a caller
//! gets is the surface's and not the condition's.
//!
//! The rows differ along what the rule generalises over: for the framed form, the operation
//! that resolves a replicator by ARN (its reader, its delete and the replication update),
//! the HTTP method that carries it, the name and identifier segments the ARN spells, the
//! Region and the account it names, and HOW the endpoint comes to hold no replicator under
//! the ARN — one it never minted, and one it minted here and released; for the bare form,
//! the resource family (cluster, topic, channel, VPC connection, cluster policy) and the
//! operation that resolves it.

use serde_json::{json, Value};

use crate::kafka_harness::{pct, ClusterRequest, Emulator, Reply, ACCOUNT, REGION};

/// The sentence Amazon MSK answers for a resource it does not hold (the apostrophe is the
/// TYPOGRAPHIC one, U+2019, as the service writes it). Written out here rather than imported
/// from the service, so an assertion cannot agree with a constant that is wrong.
const ABSENT_SENTENCE: &str = "The requested resource doesn\u{2019}t exist.";

/// The wire name of the member every Replicator operation carries its target's ARN in
/// (`ReplicatorArn`'s lowerCamel wire name, the `@httpLabel` of
/// `GET|DELETE /replication/v1/replicators/{ReplicatorArn}`).
const REPLICATOR_ARN_MEMBER: &str = "replicatorArn";

/// The wire name of the member a cluster-scoped call carries its target's ARN in.
const CLUSTER_ARN_MEMBER: &str = "clusterArn";

/// The wire name of the member `DeleteVpcConnection` carries its target's ARN in.
const VPC_CONNECTION_ARN_MEMBER: &str = "vpcConnectionArn";

/// The service-execution role a `CreateReplicator` request passes.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/msk-replicator";

/// A `CurrentVersion` of the shape this service mints, so a request quoting one is answered
/// about the resource its path names rather than about the member's own form.
const VERSION_TOKEN: &str = "K3AEGXETSR30VB";

/// The identifier form Amazon MSK assigns a resource: a UUID, then the ordinal of the
/// resource within the registry.
const ISSUED_IDENTIFIER: &str = "4d8c1f7a-2b3e-4c5d-9a8b-7c6d5e4f3a2b-1";

/// An account this emulator does not serve, for the rows naming another account's resource.
const OTHER_ACCOUNT: &str = "999999999999";

/// Another Region, for the row served by an endpoint that could hold no such replicator.
const OTHER_REGION: &str = "eu-central-1";

/// How the surface a row addresses states the parameter at fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// The sentence alone, with the member reported only in `invalidParameter`.
    Bare,
    /// The sentence behind this surface's `Invalid parameter <member>: ` framing.
    Parameter,
}

/// The WHOLE message the rule calls for, in `framing`, about `member`.
fn expected_message(framing: Framing, member: &str) -> String {
    match framing {
        Framing::Bare => ABSENT_SENTENCE.to_string(),
        Framing::Parameter => format!("Invalid parameter {member}: {ABSENT_SENTENCE}"),
    }
}

/// An Amazon MSK ARN of `region` and `account` naming `resource` — the form this service
/// mints, for something it never minted.
fn kafka_arn(region: &str, account: &str, resource: &str) -> String {
    format!("arn:aws:kafka:{region}:{account}:{resource}")
}

/// A replicator ARN of `region` and `account` naming `name` and `identifier`.
fn replicator_arn(region: &str, account: &str, name: &str, identifier: &str) -> String {
    kafka_arn(region, account, &format!("replicator/{name}/{identifier}"))
}

/// Assert `reply` is the 404 the rule calls for: `framing`'s message about `member`, that
/// member in `invalidParameter`, and nothing of `reference`, the Region or the account in
/// the text.
fn assert_absent(reply: &Reply, case: &str, member: &str, framing: Framing, reference: &str) {
    let expected = expected_message(framing, member);
    assert_eq!(
        (reply.status, reply.error_code(), reply.error_message()),
        (404, "NotFoundException", expected.as_str()),
        "case {case:?}: expected 404 NotFoundException {expected:?}, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(member),
        "case {case:?}: expected the refusal to name {member:?} at fault, got {}",
        reply.body
    );
    for leaked in [reference, REGION, ACCOUNT] {
        assert!(
            !reply.error_message().contains(leaked),
            "case {case:?}: the message must carry no part of the request ({leaked:?}), got {:?}",
            reply.error_message()
        );
    }
}

/// The three operations that resolve a replicator by the ARN on their own path, as
/// `(operation, method, path suffix, body)`.
fn replicator_calls(
    region: &str,
    account: &str,
) -> Vec<(&'static str, &'static str, &'static str, Option<Value>)> {
    vec![
        ("DescribeReplicator", "GET", "", None),
        ("DeleteReplicator", "DELETE", "", None),
        (
            // Both ends of the replication are named and the quoted version is of the
            // shape the service mints, so the request passes its own body rules and is
            // answered about the replicator its path names.
            "UpdateReplicationInfo",
            "PUT",
            "/replication-info",
            Some(json!({
                "currentVersion": VERSION_TOKEN,
                "sourceKafkaClusterArn": kafka_arn(
                    region,
                    account,
                    &format!("cluster/framing-source/{ISSUED_IDENTIFIER}"),
                ),
                "targetKafkaClusterArn": kafka_arn(
                    region,
                    account,
                    &format!("cluster/framing-target/{ISSUED_IDENTIFIER}"),
                ),
            })),
        ),
    ]
}

/// Address `arn` through every operation that resolves a replicator on its own path, from an
/// endpoint serving `region`, and assert each answer takes the framed form.
async fn assert_every_replicator_path(
    emulator: &Emulator,
    case: &str,
    region: &str,
    account: &str,
    arn: &str,
) {
    for (operation, method, suffix, body) in replicator_calls(region, account) {
        let reply = emulator
            .call_in(
                region,
                method,
                &format!("/replication/v1/replicators/{}{suffix}", pct(arn)),
                body,
            )
            .await;
        assert_absent(
            &reply,
            &format!("{operation}: {case}"),
            REPLICATOR_ARN_MEMBER,
            Framing::Parameter,
            arn,
        );
    }
}

/// RULE, on the surface that frames the parameter: whatever a well-formed replicator ARN
/// spells, and whichever of its operations is called, a reference this endpoint resolves no
/// replicator for carries the framed message.
#[tokio::test]
async fn a_replicator_reference_that_resolves_to_nothing_names_the_parameter_in_the_message() {
    let emulator = Emulator::new();

    // Every way a well-formed replicator ARN can name no replicator of the endpoint that is
    // asked, as `(case, ARN, the serving Region, the account the ARN names)`.
    let rows: Vec<(String, String, &str, &str)> = vec![
        (
            "a name and an identifier of the forms the service issues".to_string(),
            replicator_arn(REGION, ACCOUNT, "never-minted", ISSUED_IDENTIFIER),
            REGION,
            ACCOUNT,
        ),
        (
            "a name of digits alone".to_string(),
            replicator_arn(REGION, ACCOUNT, "20261129", ISSUED_IDENTIFIER),
            REGION,
            ACCOUNT,
        ),
        (
            "a hyphenated name and an ordinal that counts further".to_string(),
            replicator_arn(
                REGION,
                ACCOUNT,
                "never-minted-at-all",
                "4d8c1f7a-2b3e-4c5d-9a8b-7c6d5e4f3a2b-128",
            ),
            REGION,
            ACCOUNT,
        ),
        (
            "an identifier that is a bare word".to_string(),
            replicator_arn(REGION, ACCOUNT, "never-minted", "ghost"),
            REGION,
            ACCOUNT,
        ),
        (
            "another account's replicator".to_string(),
            replicator_arn(REGION, OTHER_ACCOUNT, "never-minted", ISSUED_IDENTIFIER),
            REGION,
            OTHER_ACCOUNT,
        ),
        (
            "another Region's endpoint".to_string(),
            replicator_arn(OTHER_REGION, ACCOUNT, "never-minted", ISSUED_IDENTIFIER),
            OTHER_REGION,
            ACCOUNT,
        ),
    ];

    for (case, arn, region, account) in &rows {
        assert_every_replicator_path(&emulator, case, region, account, arn).await;
    }
}

/// RULE, the other end of its generalisation: a replicator this endpoint really MINTED and
/// then released is answered in exactly the same framed words, from the same operations —
/// the repeated delete included, which is how a caller tearing one down sees the condition.
#[tokio::test]
async fn a_released_replicator_is_worded_like_one_never_minted() {
    let emulator = Emulator::new();
    let source = emulator
        .create_ok(&ClusterRequest::named("framing-source"))
        .await;
    let target = emulator
        .create_ok(&ClusterRequest::named("framing-target"))
        .await;
    let created = emulator
        .call(
            "POST",
            "/replication/v1/replicators",
            Some(json!({
                "replicatorName": "framing-released",
                "serviceExecutionRoleArn": ROLE_ARN,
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

    assert_every_replicator_path(
        &emulator,
        "a replicator this endpoint minted and released",
        REGION,
        ACCOUNT,
        &held,
    )
    .await;
}

/// RULE, the CONTRAST that makes it the surface's and not the condition's: the families
/// whose refusals frame no parameter in their message answer the same sentence BARE for the
/// same condition, with the member at fault reported only in `invalidParameter`.
#[tokio::test]
async fn the_families_that_frame_no_parameter_answer_the_sentence_bare() {
    let emulator = Emulator::new();
    let cluster = kafka_arn(
        REGION,
        ACCOUNT,
        &format!("cluster/never-minted/{ISSUED_IDENTIFIER}"),
    );
    let channel = kafka_arn(
        REGION,
        ACCOUNT,
        &format!("channel/never-minted/{ISSUED_IDENTIFIER}"),
    );
    let connection = kafka_arn(
        REGION,
        ACCOUNT,
        &format!("vpc-connection/{ACCOUNT}/never-minted/4d8c1f7a-2b3e-4c5d-9a8b-7c6d5e4f3a2b"),
    );

    // The rows differ along the family the reference names and the operation that resolves
    // it, as `(case, method, URI, the member at fault, the reference)`.
    let rows: Vec<(&str, &str, String, &str, &str)> = vec![
        (
            "DeleteCluster",
            "DELETE",
            format!("/v1/clusters/{}", pct(&cluster)),
            CLUSTER_ARN_MEMBER,
            cluster.as_str(),
        ),
        (
            "DescribeCluster",
            "GET",
            format!("/v1/clusters/{}", pct(&cluster)),
            CLUSTER_ARN_MEMBER,
            cluster.as_str(),
        ),
        (
            "DeleteTopic",
            "DELETE",
            format!("/v1/clusters/{}/topics/never-minted", pct(&cluster)),
            CLUSTER_ARN_MEMBER,
            cluster.as_str(),
        ),
        (
            "DeleteChannel",
            "DELETE",
            format!(
                "/v1/clusters/{}/channels/{}",
                pct(&cluster),
                pct(&channel)
            ),
            CLUSTER_ARN_MEMBER,
            cluster.as_str(),
        ),
        (
            "DeleteClusterPolicy",
            "DELETE",
            format!("/v1/clusters/{}/policy", pct(&cluster)),
            CLUSTER_ARN_MEMBER,
            cluster.as_str(),
        ),
        (
            "DeleteVpcConnection",
            "DELETE",
            format!("/v1/vpc-connection/{}", pct(&connection)),
            VPC_CONNECTION_ARN_MEMBER,
            connection.as_str(),
        ),
    ];

    for (case, method, uri, member, reference) in &rows {
        let reply = emulator.call(method, uri, None).await;
        assert_absent(&reply, case, member, Framing::Bare, reference);
    }
}
