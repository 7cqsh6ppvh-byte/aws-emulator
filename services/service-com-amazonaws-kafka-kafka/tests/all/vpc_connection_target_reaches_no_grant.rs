// SPDX-License-Identifier: CC0-1.0

//! What `CreateVpcConnection` answers a `TargetClusterArn` this endpoint resolves
//! no cluster for, driven end to end over the same `MultiServiceRouter` the
//! emulator serves from (the shared `kafka_harness`).
//!
//! RULE under test: `kafka:CreateVpcConnection` is an action only the TARGET
//! cluster's own resource-based policy can grant, that document lives ON the
//! cluster, and a cluster this endpoint holds no record of carries none — so a
//! target it resolves no cluster for reaches no grant and the call is refused by
//! the authorization decision (HTTP 403 `AccessDeniedException`, the sentence AWS
//! words a request nothing granted in), never as an absent resource. The
//! operation's modelled error union binds no `NotFoundException`
//! (`smithy_query(query="operation", operation="CreateVpcConnection")` lists
//! BadRequest 400, Unauthorized 401, Forbidden 403, TooManyRequests 429,
//! InternalServerError 500 and ServiceUnavailable 503), so a 404 is a class the
//! operation cannot carry at all.
//!
//! The resource that denial names is the WILDCARD for every such target: the
//! cluster is named in the request BODY rather than addressed by the request, so
//! the decision is taken over no resource and nothing the request submitted
//! reaches the message.
//!
//! The rows span what the rule generalises over — every way a target can resolve
//! to no cluster of this endpoint:
//!
//! * a value that is not an ARN at all;
//! * a cluster ARN whose identifier segment is not one this service ever minted;
//! * a well-formed cluster ARN of this account and region naming a cluster that
//!   was never created;
//! * a cluster that WAS created here and then deleted;
//! * a live cluster of ANOTHER region's endpoint.
//!
//! Its control is the other side of the rule: the same request against a cluster
//! this endpoint does hold, in a state that serves private connectivity, is
//! served — so the suite could not pass against a handler that refuses
//! everything.

use service_com_amazonaws_kafka_kafka::state::authorization::caller_principal;

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, ConnectionRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The HTTP status an authorization refusal carries, and the wire error code (the
/// JSON envelope's `__type`) that goes with it. Spelled out here rather than read
/// from the service, so a drift in the service's own constants fails this suite.
const ACCESS_DENIED_STATUS: u16 = 403;
/// See [`ACCESS_DENIED_STATUS`].
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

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

/// Assert `reply` is the authorization denial over the wildcard, carrying nothing
/// of the submitted `target`.
fn assert_denied_over_the_wildcard(reply: &Reply, case: &str, target: &str) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (ACCESS_DENIED_STATUS, ACCESS_DENIED_CODE),
        "case {case}: expected the authorization denial, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        not_authorized(ANY_RESOURCE),
        "case {case}: expected the denial over the wildcard, got {:?}",
        reply.error_message()
    );
    if !target.is_empty() {
        assert!(
            !reply.error_message().contains(target),
            "case {case}: the decision was taken over no resource, so the submitted target must \
             not reach the message, got {:?}",
            reply.error_message()
        );
    }
    assert!(
        !reply.error_message().contains("because"),
        "case {case}: no document was reached, so the sentence names none, got {:?}",
        reply.error_message()
    );
}

/// A cluster of this account and region whose identifier segment is of the form
/// this service mints (a uuid and the cluster's ordinal) but which names no
/// cluster.
fn never_created(name: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/11111111-2222-4333-8444-555555555555-1")
}

/// RULE: every target this endpoint resolves no cluster for is the authorization
/// denial over the wildcard — whatever the value was written as, and whatever
/// else the request carried.
#[tokio::test]
async fn a_target_this_endpoint_holds_no_cluster_for_reaches_no_grant() {
    let emulator = Emulator::new();

    // The two targets that have to be CREATED to resolve to nothing: one this
    // endpoint held and deleted, and a live cluster of another region's endpoint.
    let doomed = emulator
        .create_ok(&ClusterRequest::named("no-grant-deleted"))
        .await;
    let elsewhere = emulator
        .create_ok_in("eu-central-1", &ClusterRequest::named("no-grant-elsewhere"))
        .await;
    poll_until_active(&emulator, &doomed, "no-grant-deleted").await;
    let deleted = emulator
        .call("DELETE", &format!("/v1/clusters/{}", pct(&doomed)), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "expected DeleteCluster to be accepted, got {} {}",
        deleted.status, deleted.body
    );

    let unresolvable: Vec<(&str, String)> = vec![
        ("not-an-arn-at-all", "not-an-arn-at-all".to_string()),
        (
            "an identifier segment this service never minted",
            format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/no-grant-malformed/not-a-valid-uuid"),
        ),
        ("a cluster never created", never_created("no-grant-ghost")),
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
        assert_denied_over_the_wildcard(&reply, case, target);

        // The decision precedes the body, so the same denial answers a request
        // whose other members are unusable too.
        let unusable = ConnectionRequest {
            target_cluster_arn: target.clone(),
            authentication: "SASL",
            vpc_id: "not-a-vpc-id",
            client_subnets: Vec::new(),
            security_groups: Vec::new(),
            ..ConnectionRequest::to("")
        };
        let reply = emulator.create_vpc_connection(&unusable).await;
        assert_denied_over_the_wildcard(&reply, &format!("{case}, with an unusable body"), target);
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
    // settled and serving SASL/IAM, is served — so every denial above was about
    // the target rather than a handler that refuses every create.
    let served = emulator.vpc_connection_target("no-grant-served").await;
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

/// RULE, read off the model: `CreateVpcConnection` answers no `NotFoundException`
/// at all, for any target — its modelled error union binds none, so a client
/// dispatching on that shape has no branch to take. Asserted over the same class
/// of unresolvable targets, including one that IS an ARN of this service but of
/// another resource kind (which the operation refuses as the parameter it cannot
/// read).
#[tokio::test]
async fn no_target_is_ever_answered_as_an_absent_resource() {
    let emulator = Emulator::new();
    let another_kind = format!(
        "arn:aws:kafka:{REGION}:{ACCOUNT}:replicator/no-grant/11111111-2222-4333-8444-555555555555-1"
    );
    let targets: Vec<(&str, String)> = vec![
        ("not-an-arn-at-all", "not-an-arn-at-all".to_string()),
        (
            "an identifier segment this service never minted",
            format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/no-grant-malformed/not-a-valid-uuid"),
        ),
        ("a cluster never created", never_created("no-grant-ghost")),
        ("another resource kind of this service", another_kind),
    ];

    for (case, target) in &targets {
        let reply = emulator
            .create_vpc_connection(&ConnectionRequest {
                target_cluster_arn: target.clone(),
                ..ConnectionRequest::to("")
            })
            .await;
        assert_ne!(
            reply.status, 404,
            "case {case}: this operation models no not-found error, got {} {}",
            reply.status, reply.body
        );
        assert_ne!(
            reply.error_code(),
            "NotFoundException",
            "case {case}: this operation models no not-found error, got {}",
            reply.body
        );
        // And whichever of its own refusals it answers, the message carries
        // nothing of the submitted target.
        assert!(
            !reply.error_message().contains(target.as_str()),
            "case {case}: the refusal must not echo the submitted target, got {:?}",
            reply.error_message()
        );
    }
}
