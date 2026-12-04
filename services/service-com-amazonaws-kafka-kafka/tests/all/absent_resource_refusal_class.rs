// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal Amazon MSK answers a reference this endpoint resolves no resource
//! for, driven end to end over the same `MultiServiceRouter` the emulator serves
//! from (the shared `kafka_harness`).
//!
//! Two rules, one question — what a caller is told about a resource that is not
//! there — asserted over tables rather than over one request:
//!
//! 1. The refusal CLASS follows what could GRANT the call. The grant for a call
//!    that MANAGES a client connection made over the multi-VPC private connectivity
//!    surface — the surface a cluster's own resource-based policy is attached for —
//!    can rest on a document that lives ON the target cluster, and a cluster this
//!    endpoint holds no record of carries no document at all: such a call reaches no
//!    grant and is refused by the IAM layer (HTTP 403, `AccessDeniedException`, the
//!    sentence naming the calling principal, the action and the ARN as submitted,
//!    closing on the clause for a decision no resource-based policy allowed). Every
//!    other cluster-scoped call — the connectivity CONFIGURATION among them, which no
//!    cluster policy grants — rests on the caller's own identity-based documents,
//!    which are in force whether or not the cluster exists, so it reports the absence
//!    as the absence it is.
//! 2. That report is ONE answer for every resource family of this service whose
//!    reader models it: HTTP 404 `NotFoundException` whose message is the
//!    service's single fixed sentence — which the replicator surface introduces with
//!    the member at fault, as it introduces every parameter at fault — with the input
//!    member that carried the
//!    reference named in `invalidParameter`, the member the model declares for that
//!    attribution ("The parameter that caused the error"), and no part of the
//!    request's own value in the text. (The
//!    CONFIGURATION family is the one this does not cover: its readers answer that
//!    surface's own recorded parameter refusal, which `configuration_*` suites
//!    pin.)
//!
//! The rows differ along what each rule generalises over: for rule 1, the operation
//! and the surface it acts on, crossed with the way this endpoint comes to hold no
//! cluster under the submitted ARN; for rule 2, the resource FAMILY (cluster,
//! cluster operation, channel, VPC connection, replicator), the operation that
//! resolves the reference, the HTTP method that carries it, and — on the replicator
//! family, whose wording this suite was written for — the identifier form, the
//! Region and the ACCOUNT the ARN names.

use serde_json::{json, Value};
use service_com_amazonaws_kafka_kafka::state::authorization::caller_principal;

use crate::kafka_harness::{pct, poll_until_active, ClusterRequest, Emulator, Reply, REGION};

/// The status and wire code the service reports a resource it does not hold with,
/// written out here rather than read from the service so a drift in its own
/// constants fails this suite.
const NOT_FOUND_STATUS: u16 = 404;
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The whole message it carries (the apostrophe is U+2019, as the service writes
/// it), likewise written out.
const RESOURCE_NOT_FOUND: &str = "The requested resource doesn\u{2019}t exist.";

/// The status and wire code an authorization refusal carries.
const ACCESS_DENIED_STATUS: u16 = 403;
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The account this emulator serves, and one it does not — the rows naming the
/// second reference a resource this endpoint could hold nothing of either way.
const OWN_ACCOUNT: &str = "000000000000";
const OTHER_ACCOUNT: &str = "999999999999";

/// A Region whose endpoint is not the one the rows are served by.
const OTHER_REGION: &str = "eu-central-1";

/// A `CurrentVersion` of the shape this service mints, so a request carrying one is
/// answered about the resource it names rather than about the member's own form.
const VERSION_TOKEN: &str = "K3AEGXETSR30VB";

/// The identifier form Amazon MSK assigns a resource: a UUID, then the ordinal of
/// the resource within the registry.
const ISSUED_IDENTIFIER: &str = "11111111-2222-4333-8444-555555555555-1";

/// The whole sentence AWS refuses a request no RESOURCE-based policy allows with:
/// fixed text around the calling principal, the action asked for and the resource
/// the decision was taken over.
fn no_resource_policy_message(action: &str, resource: &str) -> String {
    format!(
        "User: {} is not authorized to perform: {action} on resource: {resource} \
         because no resource-based policy allows the {action} action",
        caller_principal()
    )
}

/// A well-formed ARN of this service naming `resource_type`/`name`/`identifier` in
/// `region` and `account` — the form this service mints, for a resource it never
/// minted.
fn kafka_arn(region: &str, account: &str, resource_type: &str, name: &str, identifier: &str) -> String {
    format!("arn:aws:kafka:{region}:{account}:{resource_type}/{name}/{identifier}")
}

/// How the surface a row addresses states the parameter at fault: bare, the sentence
/// alone (the cluster, channel, cluster-operation and VPC-connection surfaces), or
/// behind the `Invalid parameter <member>: ` framing the replicator surface
/// introduces every parameter at fault with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    Bare,
    Parameter,
}

/// The whole message a call that resolved nothing answers: the one fixed sentence, in the
/// framing the surface it addresses states a parameter at fault with. The member at fault
/// travels in `invalidParameter` either way.
fn absence_message(framing: Framing, member: &str) -> String {
    match framing {
        Framing::Bare => RESOURCE_NOT_FOUND.to_string(),
        Framing::Parameter => format!("Invalid parameter {member}: {RESOURCE_NOT_FOUND}"),
    }
}

/// Assert `reply` reported an absence: the fixed sentence for `member` as the WHOLE
/// message, `member` named in `invalidParameter`, and nothing of `reference` in the text.
fn assert_reported_absent(
    reply: &Reply,
    case: &str,
    member: &str,
    framing: Framing,
    reference: &str,
) {
    let expected = absence_message(framing, member);
    assert_eq!(
        (reply.status, reply.error_code(), reply.error_message()),
        (NOT_FOUND_STATUS, NOT_FOUND_CODE, expected.as_str()),
        "case {case:?}: expected {NOT_FOUND_STATUS} {NOT_FOUND_CODE} {expected:?}, \
         got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(member),
        "case {case:?}: expected the refusal to name {member:?} at fault, got {}",
        reply.body
    );
    assert!(
        !reply.error_message().contains(reference),
        "case {case:?}: the message must carry no part of the request, got {:?}",
        reply.error_message()
    );
}

/// Assert `reply` refused the call over `target` as unauthorized, in the sentence
/// for a decision no resource-based policy allowed.
fn assert_reaches_no_grant(reply: &Reply, case: &str, action: &str, target: &str) {
    let expected = no_resource_policy_message(action, target);
    assert_eq!(
        (reply.status, reply.error_code(), reply.error_message()),
        (ACCESS_DENIED_STATUS, ACCESS_DENIED_CODE, expected.as_str()),
        "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED_CODE} {expected:?}, \
         got {} {}",
        reply.status,
        reply.body
    );
}

/// One cluster-scoped call: the operation, how the model binds it under the cluster
/// path label, the body it carries, and whether the grant for it can rest on a
/// document attached to the TARGET cluster.
struct ClusterCall {
    operation: &'static str,
    method: &'static str,
    suffix: &'static str,
    body: Option<Value>,
    grant_can_rest_on_the_targets_own_policy: bool,
}

/// The calls rule 1 is driven over: the ones over the multi-VPC connectivity surface
/// — its CONFIGURATION, and the management of a client connection made over it —
/// against the mutations and reads of every other part of a cluster.
fn cluster_calls() -> Vec<ClusterCall> {
    vec![
        ClusterCall {
            operation: "UpdateConnectivity",
            method: "PUT",
            suffix: "/connectivity",
            body: Some(json!({
                "currentVersion": VERSION_TOKEN,
                "connectivityInfo": { "publicAccess": { "type": "DISABLED" } },
            })),
            // The CONFIGURATION of that surface is not one of the actions a cluster
            // policy governs, so the caller's own documents are what grant it and they
            // hold whether or not the cluster exists.
            grant_can_rest_on_the_targets_own_policy: false,
        },
        ClusterCall {
            operation: "RejectClientVpcConnection",
            method: "PUT",
            suffix: "/client-vpc-connection",
            body: Some(json!({
                "vpcConnectionArn": kafka_arn(
                    REGION,
                    OWN_ACCOUNT,
                    "vpc-connection",
                    "aaaaaaaaaaaa",
                    "ghost/vpc-0a1b2c3d",
                ),
            })),
            grant_can_rest_on_the_targets_own_policy: true,
        },
        ClusterCall {
            operation: "DescribeCluster",
            method: "GET",
            suffix: "",
            body: None,
            grant_can_rest_on_the_targets_own_policy: false,
        },
        ClusterCall {
            operation: "UpdateStorage",
            method: "PUT",
            suffix: "/storage",
            body: Some(json!({ "currentVersion": VERSION_TOKEN, "volumeSizeGB": 200 })),
            grant_can_rest_on_the_targets_own_policy: false,
        },
        ClusterCall {
            operation: "UpdateBrokerType",
            method: "PUT",
            suffix: "/nodes/type",
            body: Some(json!({
                "currentVersion": VERSION_TOKEN,
                "targetInstanceType": "kafka.m5.xlarge",
            })),
            grant_can_rest_on_the_targets_own_policy: false,
        },
        ClusterCall {
            operation: "ListClusterOperations",
            method: "GET",
            suffix: "/operations",
            body: None,
            grant_can_rest_on_the_targets_own_policy: false,
        },
    ]
}

/// RULE 1: for one and the same absent target, the refusal class follows the surface
/// the call acts on — no grant for the client-connection surface a cluster policy
/// governs, the reported absence for every other part of the cluster.
#[tokio::test]
async fn the_refusal_for_an_absent_cluster_follows_the_surface_the_call_acts_on() {
    let emulator = Emulator::new();
    // A cluster this endpoint really holds, so the rows are answers about the
    // target they name rather than about a service refusing everything, and so the
    // "another region" row addresses a cluster that does exist somewhere.
    let live = emulator
        .create_ok(&ClusterRequest::named("refusal-class-live"))
        .await;
    poll_until_active(&emulator, &live, "the created cluster").await;

    // A cluster created and then DELETED: this endpoint holds no cluster under its
    // ARN any more, which the rules cover exactly as a name never created.
    let deleted = emulator
        .create_ok(&ClusterRequest::named("refusal-class-deleted"))
        .await;
    let deleted_version = poll_until_active(&emulator, &deleted, "the cluster to delete").await;
    let removed = emulator
        .call(
            "DELETE",
            &format!(
                "/v1/clusters/{}?currentVersion={}",
                pct(&deleted),
                deleted_version
            ),
            None,
        )
        .await;
    assert_eq!(
        removed.status, 200,
        "case \"deleted\": expected DeleteCluster to be accepted, got {} {}",
        removed.status, removed.body
    );

    // Every way this endpoint comes to hold no cluster under a well-formed cluster
    // ARN, as `(case, ARN, the endpoint's region)`.
    let targets: Vec<(&str, String, &str)> = vec![
        (
            "never-created",
            kafka_arn(
                REGION,
                OWN_ACCOUNT,
                "cluster",
                "refusal-class-never",
                ISSUED_IDENTIFIER,
            ),
            REGION,
        ),
        (
            "another-identifier",
            kafka_arn(
                REGION,
                OWN_ACCOUNT,
                "cluster",
                "refusal-class-never",
                "99999999-8888-4777-8666-555555555555-7",
            ),
            REGION,
        ),
        ("deleted", deleted.clone(), REGION),
        ("another-region", live.clone(), OTHER_REGION),
    ];

    for (target_case, target, region) in &targets {
        for call in cluster_calls() {
            let case = format!("{target_case}/{}", call.operation);
            let reply = emulator
                .call_in(
                    region,
                    call.method,
                    &format!("/v1/clusters/{}{}", pct(target), call.suffix),
                    call.body.clone(),
                )
                .await;
            if call.grant_can_rest_on_the_targets_own_policy {
                assert_reaches_no_grant(
                    &reply,
                    &case,
                    &format!("kafka:{}", call.operation),
                    target,
                );
            } else {
                assert_reported_absent(&reply, &case, "clusterArn", Framing::Bare, target);
            }
        }
    }
}

/// One reference rule 2 is driven over: the family, the request that resolves it,
/// and the member its refusal must name.
struct Reference {
    case: String,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
    /// How the surface it addresses introduces that member in the message.
    framing: Framing,
    reference: String,
}

/// Every family, operation and ARN shape rule 2 covers.
fn references() -> Vec<Reference> {
    let mut rows: Vec<Reference> = Vec::new();

    // The REPLICATOR family, whose wording this suite was written for, across the
    // identifier form, the Region and the account the ARN names — none of which is
    // read: a reference this endpoint resolves no replicator for is one answer.
    let identifiers = [
        ("the identifier form the service mints", ISSUED_IDENTIFIER),
        (
            "a UUID with no ordinal",
            "0a1b2c3d-4e5f-4a7b-8c9d-0e1f2a3b4c5d",
        ),
        ("an identifier that is a bare word", "ghost"),
    ];
    for region in [REGION, OTHER_REGION] {
        for account in [OWN_ACCOUNT, OTHER_ACCOUNT] {
            for (identifier_case, identifier) in identifiers {
                let arn = kafka_arn(region, account, "replicator", "never-minted", identifier);
                rows.push(Reference {
                    case: format!("DescribeReplicator, {identifier_case}, {region}/{account}"),
                    method: "GET",
                    uri: format!("/replication/v1/replicators/{}", pct(&arn)),
                    body: None,
                    member: "replicatorArn",
                    framing: Framing::Parameter,
                    reference: arn.clone(),
                });
                rows.push(Reference {
                    case: format!("DeleteReplicator, {identifier_case}, {region}/{account}"),
                    method: "DELETE",
                    uri: format!("/replication/v1/replicators/{}", pct(&arn)),
                    body: None,
                    member: "replicatorArn",
                    framing: Framing::Parameter,
                    reference: arn.clone(),
                });
                rows.push(Reference {
                    // Both ends of the replication are named and the quoted version
                    // is of the shape the service mints, so the request passes its
                    // own body rules and is answered about its path's replicator.
                    case: format!("UpdateReplicationInfo, {identifier_case}, {region}/{account}"),
                    method: "PUT",
                    uri: format!(
                        "/replication/v1/replicators/{}/replication-info",
                        pct(&arn)
                    ),
                    body: Some(json!({
                        "currentVersion": VERSION_TOKEN,
                        "sourceKafkaClusterArn": kafka_arn(
                            region, account, "cluster", "source", ISSUED_IDENTIFIER,
                        ),
                        "targetKafkaClusterArn": kafka_arn(
                            region, account, "cluster", "target", ISSUED_IDENTIFIER,
                        ),
                    })),
                    member: "replicatorArn",
                    framing: Framing::Parameter,
                    reference: arn,
                });
            }
        }
    }

    // The other families, each answered by an operation that resolves its own kind
    // of reference, so rule 2 is the service's rather than one surface's.
    let cluster = kafka_arn(REGION, OWN_ACCOUNT, "cluster", "never-minted", ISSUED_IDENTIFIER);
    rows.push(Reference {
        case: "DescribeClusterV2 on a cluster".to_string(),
        method: "GET",
        uri: format!("/api/v2/clusters/{}", pct(&cluster)),
        body: None,
        member: "clusterArn",
        framing: Framing::Bare,
        reference: cluster.clone(),
    });
    rows.push(Reference {
        case: "DescribeChannel on a cluster".to_string(),
        method: "GET",
        uri: format!(
            "/v1/clusters/{}/channels/{}",
            pct(&cluster),
            pct(&kafka_arn(
                REGION,
                OWN_ACCOUNT,
                "channel",
                "never-minted",
                ISSUED_IDENTIFIER
            ))
        ),
        body: None,
        member: "clusterArn",
        framing: Framing::Bare,
        reference: cluster.clone(),
    });
    let operation_arn = format!(
        "arn:aws:kafka:{REGION}:{OWN_ACCOUNT}:cluster-operation/never-minted/\
         {ISSUED_IDENTIFIER}/99999999-8888-4777-8666-555555555555"
    );
    rows.push(Reference {
        case: "DescribeClusterOperationV2 on a cluster operation".to_string(),
        method: "GET",
        uri: format!("/api/v2/operations/{}", pct(&operation_arn)),
        body: None,
        member: "clusterOperationArn",
        framing: Framing::Bare,
        reference: operation_arn,
    });
    let connection = format!(
        "arn:aws:kafka:{REGION}:{OWN_ACCOUNT}:vpc-connection/{OWN_ACCOUNT}/never-minted/\
         11111111-2222-4333-8444-555555555555"
    );
    rows.push(Reference {
        case: "DescribeVpcConnection on a VPC connection".to_string(),
        method: "GET",
        uri: format!("/v1/vpc-connection/{}", pct(&connection)),
        body: None,
        member: "vpcConnectionArn",
        framing: Framing::Bare,
        reference: connection,
    });

    rows
}

/// RULE 2: one sentence, one attribution member, for every family and every
/// operation that resolves a reference to nothing.
#[tokio::test]
async fn every_family_reports_an_unresolvable_reference_in_the_one_fixed_sentence() {
    let emulator = Emulator::new();
    let rows = references();
    assert!(
        rows.len() > 10,
        "the table must span the families and the forms, got {} rows",
        rows.len()
    );
    for row in rows {
        let reply = emulator.call(row.method, &row.uri, row.body.clone()).await;
        assert_reported_absent(&reply, &row.case, row.member, row.framing, &row.reference);
    }
}
