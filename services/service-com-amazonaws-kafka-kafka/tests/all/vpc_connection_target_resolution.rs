// SPDX-License-Identifier: CC0-1.0

//! What `CreateVpcConnection` answers a `TargetClusterArn` this endpoint resolves
//! no cluster for, driven end to end over the same `MultiServiceRouter` the
//! emulator serves from (the shared `kafka_harness`).
//!
//! RULE under test: a cluster REFERENCE of the shape Amazon MSK mints that this
//! endpoint holds no cluster under is an ABSENCE, and every operation of this
//! service answers it as one — HTTP 404 `NotFoundException` naming the cluster
//! member at fault in `invalidParameter`, carrying the service's one fixed
//! not-found sentence — whatever the operation's published error union lists, which
//! is also what the other operation naming its cluster in the BODY answers
//! (`GetCompatibleKafkaVersions`). The authorization decision this create takes is
//! taken on the REQUEST, before the target is resolved, so it still answers a value
//! that stands for no cluster resource at all; a value naming a resource of another
//! KIND, and one whose identifier segment carries no cluster uuid, are no cluster
//! reference the service can act on, so the operation refuses them as the parameter
//! it cannot read (`crate::cluster_reference_shape_precedence` pins that side).
//!
//! The rows span what the rule generalises over — every way a reference of the
//! minted shape resolves to no cluster of this endpoint:
//!
//! * a cluster ARN of this account and region naming a cluster that was never
//!   created;
//! * one that stops at the cluster's uuid, carrying no type segment after it;
//! * a cluster that WAS created here and then deleted;
//! * a live cluster of ANOTHER region's endpoint;
//!
//! each submitted with a usable body and with a body that is unusable in every
//! other member too, since the target is resolved before the rest of the body is
//! read. The two readings that are NOT an absence are rows of their own: a value
//! that is no cluster reference at all, and an ARN of another resource kind.
//!
//! Its control is the other side of the rule: the same request against a cluster
//! this endpoint does hold, in a state that serves private connectivity, is
//! served — so the suite could not pass against a handler that refuses
//! everything.

use service_com_amazonaws_kafka_kafka::state::{
    authorization::caller_principal, RESOURCE_NOT_FOUND_MESSAGE,
};

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, ConnectionRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The status and wire error code (the JSON envelope's `__type`) of the absence
/// this service reports a reference it holds no record of with: `NotFoundException`
/// and its own `@httpError`. Spelled out here rather than read from the service, so
/// a drift in the service's own constants fails this suite.
const NOT_FOUND_STATUS: u16 = 404;
/// See [`NOT_FOUND_STATUS`].
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The member every cluster-scoped refusal of this service names as the parameter
/// at fault.
const CLUSTER_ARN: &str = "clusterArn";

/// The IAM action this operation asks for.
const ACTION: &str = "kafka:CreateVpcConnection";

/// The resource an authorization decision taken over no resource names.
const ANY_RESOURCE: &str = "*";

/// The sentence AWS refuses an action nothing granted with: the principal that
/// signed, the action asked for, and the resource the decision was taken over.
/// Written out here rather than rendered through the implementation.
fn not_authorized(resource: &str) -> String {
    format!(
        "User: {} is not authorized to perform: {ACTION} on resource: {resource}",
        caller_principal()
    )
}

/// Assert `reply` is the service's absence: the fixed not-found sentence, naming
/// the cluster member, with nothing of the submitted `target` in it.
fn assert_cluster_not_found(reply: &Reply, case: &str, target: &str) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (NOT_FOUND_STATUS, NOT_FOUND_CODE),
        "case {case}: expected the service's absence, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        RESOURCE_NOT_FOUND_MESSAGE,
        "case {case}: expected the fixed not-found sentence, got {:?}",
        reply.error_message()
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(CLUSTER_ARN),
        "case {case}: expected the refusal to name {CLUSTER_ARN}, got {}",
        reply.body
    );
    assert!(
        !reply.error_message().contains(target),
        "case {case}: the sentence is fixed, so the submitted target must not reach it, got {:?}",
        reply.error_message()
    );
}

/// A cluster of this account and region whose identifier segment is of the form
/// this service mints (a uuid and the cluster's ordinal) but which names no
/// cluster.
fn never_created(name: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/11111111-2222-4333-8444-555555555555-1")
}

/// RULE: every cluster reference this endpoint resolves no cluster for is the
/// service's absence — whatever the reference was written as, and whatever else
/// the request carried.
#[tokio::test]
async fn a_target_this_endpoint_holds_no_cluster_for_is_answered_as_an_absence() {
    let emulator = Emulator::new();

    // The two targets that have to be CREATED to resolve to nothing: one this
    // endpoint held and deleted, and a live cluster of another region's endpoint.
    let doomed = emulator
        .create_ok(&ClusterRequest::named("no-target-deleted"))
        .await;
    let elsewhere = emulator
        .create_ok_in("eu-central-1", &ClusterRequest::named("no-target-elsewhere"))
        .await;
    poll_until_active(&emulator, &doomed, "no-target-deleted").await;
    let deleted = emulator
        .call("DELETE", &format!("/v1/clusters/{}", pct(&doomed)), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "expected DeleteCluster to be accepted, got {} {}",
        deleted.status, deleted.body
    );

    let unresolvable: Vec<(&str, String)> = vec![
        ("a cluster never created", never_created("no-target-ghost")),
        (
            "a reference that stops at the cluster uuid",
            format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/no-target-bare-uuid/11111111-2222-4333-8444-555555555555"),
        ),
        ("a cluster this endpoint deleted", doomed.clone()),
        ("a live cluster of another region", elsewhere.clone()),
    ];

    for (case, target) in &unresolvable {
        let reply = emulator
            .create_vpc_connection(&ConnectionRequest {
                target_cluster_arn: target.clone(),
                ..ConnectionRequest::to("")
            })
            .await;
        assert_cluster_not_found(&reply, case, target);

        // The target is resolved before the rest of the body is read, so the same
        // absence answers a request whose other members are unusable too.
        let unusable = ConnectionRequest {
            target_cluster_arn: target.clone(),
            authentication: "SASL",
            vpc_id: "not-a-vpc-id",
            client_subnets: Vec::new(),
            security_groups: Vec::new(),
            ..ConnectionRequest::to("")
        };
        let reply = emulator.create_vpc_connection(&unusable).await;
        assert_cluster_not_found(&reply, &format!("{case}, with an unusable body"), target);
    }

    // Nothing was registered by any of it: this endpoint lists no VPC connection.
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

    // The CONTROL: the same request against a cluster this endpoint does hold,
    // settled and serving SASL/IAM, is served — so every refusal above was about
    // the target rather than a handler that refuses every create.
    let served = emulator.vpc_connection_target("no-target-served").await;
    let accepted = emulator
        .create_vpc_connection(&ConnectionRequest::to(&served))
        .await;
    assert_eq!(
        accepted.status, 200,
        "case a cluster this endpoint holds: expected the create to be served, got {} {}",
        accepted.status, accepted.body
    );
    assert!(
        accepted.at("/vpcConnectionArn").is_string(),
        "case a cluster this endpoint holds: expected the create to mint an ARN, got {}",
        accepted.body
    );
}

/// RULE, on the two readings that are no absence: a value that stands for no
/// cluster resource at all reaches no grant for an action only a cluster's own
/// resource-based policy can grant, so the authorization decision — taken on the
/// request, over the wildcard, since a target named in the BODY is not the
/// resource the request addressed — is what answers it; and an ARN naming a
/// resource of another KIND is no cluster reference, so the operation refuses it
/// as the parameter it cannot read. Neither echoes the submitted value.
#[tokio::test]
async fn a_value_that_is_no_cluster_reference_is_not_an_absence() {
    let emulator = Emulator::new();

    for (case, target) in [
        ("not-an-arn-at-all", "not-an-arn-at-all".to_string()),
        (
            "a cluster reference carrying no id segment",
            format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/no-id-segment"),
        ),
    ] {
        let reply = emulator
            .create_vpc_connection(&ConnectionRequest {
                target_cluster_arn: target.clone(),
                ..ConnectionRequest::to("")
            })
            .await;
        assert_eq!(
            (reply.status, reply.error_code()),
            (403, "AccessDeniedException"),
            "case {case}: expected the authorization refusal, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.error_message(),
            not_authorized(ANY_RESOURCE),
            "case {case}: expected the denial over the wildcard, got {:?}",
            reply.error_message()
        );
        assert!(
            !reply.error_message().contains(target.as_str()),
            "case {case}: the decision was taken over no resource, so the submitted target must \
             not reach the message, got {:?}",
            reply.error_message()
        );
    }

    let another_kind = format!(
        "arn:aws:kafka:{REGION}:{ACCOUNT}:replicator/no-target/11111111-2222-4333-8444-555555555555-1"
    );
    let case = "another resource kind of this service";
    let reply = emulator
        .create_vpc_connection(&ConnectionRequest {
            target_cluster_arn: another_kind.clone(),
            ..ConnectionRequest::to("")
        })
        .await;
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "BadRequestException"),
        "case {case}: expected the parameter refusal, got {} {}",
        reply.status,
        reply.body
    );
    assert!(
        !reply.error_message().contains(another_kind.as_str()),
        "case {case}: the refusal must not echo the submitted target, got {:?}",
        reply.error_message()
    );
}
