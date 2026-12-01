// SPDX-License-Identifier: CC0-1.0

//! The PRECEDENCE between the two client errors a cluster-scoped refusal can be,
//! driven end to end over the same `MultiServiceRouter` the emulator serves from
//! (the shared `kafka_harness`).
//!
//! RULE under test: a refusal that is a function of the REQUEST alone is decided
//! before anything the request names is resolved, so
//!
//! 1. `CreateVpcConnection` refuses a `TargetClusterArn` whose identifier segment
//!    carries no cluster uuid — the segment Amazon MSK mints from the cluster's own
//!    identity, `cluster/<name>/<uuid>` with the cluster's type segment after it —
//!    as the parameter it cannot read: HTTP 400 `BadRequestException`, naming the
//!    cluster member in `invalidParameter` and carrying the service's fixed
//!    parameter sentence, with the submitted value not echoed. Only a reference of
//!    that minted shape can name a cluster at all, so only it can be the ABSENCE
//!    this endpoint reports with its 404 (`crate::vpc_connection_target_resolution`
//!    pins that side over every way such a reference resolves to nothing).
//! 2. `BatchAssociateScramSecret` resolves the cluster the batch ADDRESSES before
//!    anything its `SecretArnList` carries: a cluster this endpoint holds no record
//!    of answers the batch whatever the list spells, and once that cluster resolves
//!    an entry that is no Secrets Manager secret reference — one that is no ARN at
//!    all among them — is refused with HTTP 400 `BadRequestException` and the
//!    service's fixed secret-ARN sentence
//!    (`crate::scram_secret_reference_order` carries the table for both kinds of
//!    entry).
//!
//! The rows span what the rule generalises over — every way an identifier segment
//! can fail to carry a uuid (a word, a bare ordinal, a group short, a group long, a
//! non-hexadecimal digit, a uuid missing its last group) beside every form of the
//! minted one that does (the provisioned ordinal, the serverless marker, upper-case
//! hexadecimal, and the bare uuid) — and the two cluster readings a readable batch
//! is answered under.
//!
//! The controls are the other side of each rule: a cluster this endpoint DOES hold,
//! in a state that serves private connectivity, is served, and a readable batch
//! against a live SASL/SCRAM cluster is accepted — so neither rule is satisfied by a
//! handler that refuses everything.

use serde_json::json;

use service_com_amazonaws_kafka_kafka::state::{
    BAD_REQUEST_MESSAGE, RESOURCE_NOT_FOUND_MESSAGE, SECRET_ARN_INVALID_MESSAGE,
};

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, ConnectionRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The member every cluster-scoped refusal of this service names as the parameter
/// at fault, as the request spells it on the wire.
const CLUSTER_ARN: &str = "clusterArn";

/// The member a refusal of the secret list names.
const SECRET_ARN_LIST: &str = "secretArnList";

/// A uuid of the 8-4-4-4-12 hexadecimal form, which is what a cluster's identifier
/// segment carries.
const UUID: &str = "11111111-2222-4333-8444-555555555555";

/// A cluster ARN of this account and region whose resource field is
/// `cluster/<name>/<identifier>`.
fn cluster_arn(name: &str, identifier: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/{identifier}")
}

/// Every way a cluster ARN's identifier segment can fail to carry a cluster uuid.
/// The first row is the form the recorded divergence names; the rest walk each
/// field of the uuid, so the table does not rest on one spelling.
fn identifiers_carrying_no_uuid() -> Vec<(&'static str, String)> {
    vec![
        ("a word", "not-a-valid-uuid".to_string()),
        ("a bare ordinal", "1".to_string()),
        ("the cluster's name again", "shape-precedence".to_string()),
        ("a uuid missing its last group", "11111111-2222-4333-8444".to_string()),
        (
            "a group one digit short",
            "1111111-2222-4333-8444-555555555555-1".to_string(),
        ),
        (
            "a group one digit long",
            "111111111-2222-4333-8444-555555555555-1".to_string(),
        ),
        (
            "a non-hexadecimal digit",
            "1111111z-2222-4333-8444-555555555555-1".to_string(),
        ),
        (
            "the groups separated by something else",
            "11111111_2222_4333_8444_555555555555".to_string(),
        ),
    ]
}

/// Every form of the identifier segment that DOES carry a cluster uuid: the
/// provisioned ordinal this service appends, the serverless marker, upper-case
/// hexadecimal, and a reference that stops at the uuid.
fn identifiers_carrying_a_uuid() -> Vec<(&'static str, String)> {
    vec![
        ("a provisioned ordinal", format!("{UUID}-1")),
        ("a two-digit ordinal", format!("{UUID}-27")),
        ("the serverless marker", format!("{UUID}-s2")),
        ("upper-case hexadecimal", format!("{}-1", UUID.to_uppercase())),
        ("the bare uuid", UUID.to_string()),
    ]
}

/// Assert `reply` is the parameter refusal: the service's fixed sentence as the
/// WHOLE message, naming the cluster member, with nothing of `submitted` in it.
fn assert_malformed_reference(reply: &Reply, case: &str, submitted: &str) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "BadRequestException"),
        "case {case:?}: expected 400 BadRequestException for an identifier that carries no \
         cluster uuid, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        BAD_REQUEST_MESSAGE,
        "case {case:?}: expected the service's fixed parameter sentence, got {:?}",
        reply.error_message()
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(CLUSTER_ARN),
        "case {case:?}: expected the refusal to name {CLUSTER_ARN}, got {}",
        reply.body
    );
    assert!(
        !reply.error_message().contains(submitted),
        "case {case:?}: the sentence is fixed, so the submitted value must not reach it, got {:?}",
        reply.error_message()
    );
}

/// Assert `reply` is the service's absence, naming the cluster member.
fn assert_absent_cluster(reply: &Reply, case: &str) {
    assert_eq!(
        (reply.status, reply.error_code(), reply.error_message()),
        (404, "NotFoundException", RESOURCE_NOT_FOUND_MESSAGE),
        "case {case:?}: expected the service's 404 absence for a reference of the minted shape, \
         got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(CLUSTER_ARN),
        "case {case:?}: expected the absence to name {CLUSTER_ARN}, got {}",
        reply.body
    );
}

/// RULE 1: the SHAPE of the cluster reference decides which client error
/// `CreateVpcConnection` answers — the parameter refusal for an identifier that
/// carries no cluster uuid, the absence for one that does and resolves to nothing —
/// and neither registers a connection.
#[tokio::test]
async fn a_cluster_identifier_carrying_no_uuid_is_a_parameter_refusal_not_an_absence() {
    let emulator = Emulator::new();

    for (case, identifier) in identifiers_carrying_no_uuid() {
        let target = cluster_arn("shape-precedence", &identifier);
        let reply = emulator
            .create_vpc_connection(&ConnectionRequest::to(&target))
            .await;
        assert_malformed_reference(&reply, case, &target);

        // Decided on the request alone, so the same refusal comes back when the
        // rest of the body is unusable too.
        let unusable = ConnectionRequest {
            target_cluster_arn: target.clone(),
            vpc_id: "not-a-vpc-id",
            client_subnets: Vec::new(),
            security_groups: Vec::new(),
            ..ConnectionRequest::to(&target)
        };
        let reply = emulator.create_vpc_connection(&unusable).await;
        assert_malformed_reference(&reply, case, &target);
    }

    // The other side: an identifier of every minted form names a cluster, so a
    // reference this endpoint holds nothing for is the absence instead.
    for (case, identifier) in identifiers_carrying_a_uuid() {
        let target = cluster_arn("shape-precedence-absent", &identifier);
        let reply = emulator
            .create_vpc_connection(&ConnectionRequest::to(&target))
            .await;
        assert_absent_cluster(&reply, case);
    }

    // Nothing above registered a connection.
    let listed = emulator.call("GET", "/v1/vpc-connections", None).await;
    assert_eq!(
        listed
            .at("/vpcConnections")
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        0,
        "a refused create must register nothing, got {}",
        listed.body
    );

    // The CONTROL: a cluster this endpoint holds, settled and serving the scheme
    // the request asks for, is served.
    let served = emulator
        .create_ok(&ClusterRequest::vpc_connection_target(
            "shape-precedence-live",
        ))
        .await;
    poll_until_active(&emulator, &served, "shape-precedence-live").await;
    let accepted = emulator
        .create_vpc_connection(&ConnectionRequest::to(&served))
        .await;
    assert_eq!(
        accepted.status, 200,
        "case a cluster this endpoint holds: expected the create to be served, got {} {}",
        accepted.status, accepted.body
    );
}

/// RULE 2: an entry `BatchAssociateScramSecret` cannot read as a Secrets Manager
/// secret reference is refused about the LIST once the addressed cluster resolves,
/// while a cluster this endpoint holds no record of answers the batch first —
/// whichever kind of entry the list carries.
#[tokio::test]
async fn a_secret_entry_that_is_no_arn_is_refused_once_the_addressed_cluster_resolves() {
    let emulator = Emulator::new();
    let live = emulator
        .create_ok(&ClusterRequest {
            sasl_scram: Some(true),
            ..ClusterRequest::named("shape-precedence-scram")
        })
        .await;
    poll_until_active(&emulator, &live, "shape-precedence-scram").await;
    let absent = cluster_arn("shape-precedence-scram-absent", &format!("{UUID}-1"));

    // The rows differ along what makes the entry unreadable and along the cluster
    // it is submitted against. Every row is a value that is no ARN at all, and the
    // ADDRESSED cluster is what decides which refusal it earns.
    let unreadable = [
        ("free text", "not-a-secrets-manager-arn"),
        ("a secret name", "AmazonMSK_orders-1a2b3c"),
        ("a truncated ARN", "arn:aws:secretsmanager"),
    ];
    for (entry_case, entry) in unreadable {
        // A cluster this endpoint holds no record of answers the batch, whatever
        // the list spells.
        assert_absent_cluster(
            &associate(&emulator, &absent, &[entry.to_string()]).await,
            &format!("{entry_case} against the absent cluster"),
        );
        // Once the cluster resolves, the list is what the batch is refused about.
        let case = format!("{entry_case} against the live cluster");
        let reply = associate(&emulator, &live, &[entry.to_string()]).await;
        assert_eq!(
            (reply.status, reply.error_code(), reply.error_message()),
            (400, "BadRequestException", SECRET_ARN_INVALID_MESSAGE),
            "case {case}: expected the fixed secret-ARN refusal, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.at("/invalidParameter").as_str(),
            Some(SECRET_ARN_LIST),
            "case {case}: expected the refusal to name {SECRET_ARN_LIST}, got {}",
            reply.body
        );
    }

    // A batch whose entries are all ARNs is answered the same way: the absent
    // cluster answers it, whether the entry names a secret or some other resource,
    // and the live cluster serves the readable one.
    let readable = [format!(
        "arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:AmazonMSK_orders-1a2b3c"
    )];
    assert_absent_cluster(
        &associate(&emulator, &absent, &readable).await,
        "a readable batch against an absent cluster",
    );
    assert_absent_cluster(
        &associate(
            &emulator,
            &absent,
            &["arn:aws:s3:::a-bucket/a-key".to_string()],
        )
        .await,
        "an ARN of another resource against an absent cluster",
    );
    let accepted = associate(&emulator, &live, &readable).await;
    assert_eq!(
        accepted.status, 200,
        "case a readable batch against the live cluster: expected it to be served, got {} {}",
        accepted.status, accepted.body
    );
}

/// `BatchAssociateScramSecret` against `cluster` with `secrets`.
async fn associate(emulator: &Emulator, cluster: &str, secrets: &[String]) -> Reply {
    emulator
        .call(
            "POST",
            &format!("/v1/clusters/{}/scram-secrets", pct(cluster)),
            Some(json!({ "secretArnList": secrets })),
        )
        .await
}
