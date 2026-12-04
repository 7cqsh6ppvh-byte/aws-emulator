// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal Amazon MSK answers for a reference this endpoint resolves no resource
//! for, read where a client reads it: over the same `MultiServiceRouter` the emulator
//! serves from (the shared `kafka_harness`).
//!
//! RULE 1 — a reference that resolved to NOTHING is ONE answer for every resource family
//! of this service: HTTP 404 `NotFoundException` whose `message` is the service's
//! single fixed sentence about the resource, with the input member that carried the
//! reference reported in `invalidParameter`, the member the model declares for that
//! attribution, and nothing of the request's own value in the text — introduced, on the
//! surfaces that state a parameter at fault that way (the REPLICATOR APIs, RECORDED), by
//! that surface's `Invalid parameter <member>: ` framing and by nothing else.
//!
//! RULE 2 — a call that CONFIGURES a cluster's multi-VPC private connectivity surface is
//! granted by the CALLER's own identity-based documents — it is not one of the actions a
//! cluster's own resource-based policy governs — and those hold whether or not the cluster
//! exists: a cluster ARN of the caller's own account that this endpoint holds no cluster
//! for is therefore reported absent, by rule 1's one answer, exactly as a call on any
//! other part of a cluster is. Two targets nothing this account holds can allow are the
//! contrast: an ARN of ANOTHER account, and the MANAGEMENT of a client connection made
//! over that surface, which IS one of the actions a cluster policy governs. Both reach no
//! grant and are refused as unauthorized (HTTP 403
//! `AccessDeniedException`, the IAM sentence naming the calling principal, the action and
//! the ARN as submitted, closing on the clause for a decision no resource-based policy
//! allowed), which is the contrast that makes rule 2 about WHAT could grant the call.
//!
//! The rows differ along what each rule generalises over: for rule 1, the replicator
//! operation that resolves the ARN (its reader's own route and its delete), the HTTP method
//! that carries it, the name and identifier segments the
//! ARN spells, and the Region and account it names; for rule 2, the way this endpoint comes
//! to hold no cluster under the submitted ARN and the body the call carries.

use serde_json::{json, Value};
use service_com_amazonaws_kafka_kafka::state::authorization::caller_principal;
use service_com_amazonaws_kafka_kafka::state::{CLUSTER_ARN_MEMBER, RESOURCE_NOT_FOUND_MESSAGE};

use crate::kafka_harness::{pct, Emulator, Reply, ACCOUNT, REGION};

/// The status and wire code this service reports a resource it does not hold with, written
/// out here rather than read from the service so a drift in its own constants fails this
/// suite.
const NOT_FOUND_STATUS: u16 = 404;
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The whole message it carries: the service's one fixed sentence (the apostrophe is the
/// TYPOGRAPHIC one, U+2019, as the service writes it) and nothing in front of it.
const NOT_FOUND_SENTENCE: &str = "The requested resource doesn\u{2019}t exist.";

/// The status and wire code of the authorization refusal rule 2 calls for.
const ACCESS_DENIED_STATUS: u16 = 403;
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The wire name of the member every replicator operation carries its target's ARN in.
const REPLICATOR_ARN_MEMBER: &str = "replicatorArn";

/// An account that is not the one this emulator serves, for the rows whose ARN names
/// another account's resource — which this endpoint holds no replicator of either.
const OTHER_ACCOUNT: &str = "999999999999";

/// Another Region's endpoint, for the rows that address a resource from an endpoint that
/// could not hold it.
const OTHER_REGION: &str = "eu-west-1";

/// A replicator ARN of `region` and `account` naming `name` and `identifier` — the form this
/// service mints, for a replicator it never minted.
fn replicator_arn(region: &str, account: &str, name: &str, identifier: &str) -> String {
    format!("arn:aws:kafka:{region}:{account}:replicator/{name}/{identifier}")
}

/// A cluster ARN of this account naming `name` and `identifier`.
fn cluster_arn(name: &str, identifier: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/{identifier}")
}

/// The identifier form Amazon MSK assigns a resource: a UUID, then the ordinal of the
/// resource within the registry.
const ISSUED_IDENTIFIER: &str = "0a1b2c3d-4e5f-4a7b-8c9d-0e1f2a3b4c5d-1";

/// How the surface a row addresses states the parameter at fault: bare, the sentence alone
/// (the cluster surface), or behind the `Invalid parameter <member>: ` framing the
/// replicator surface introduces every parameter at fault with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    Bare,
    Parameter,
}

/// The whole message a refusal that resolved nothing carries: the one fixed sentence, in the
/// framing the surface it addresses states a parameter at fault with — the member at fault
/// travels in `invalidParameter` either way.
fn absence_message(framing: Framing, member: &str) -> String {
    match framing {
        Framing::Bare => NOT_FOUND_SENTENCE.to_string(),
        Framing::Parameter => format!("Invalid parameter {member}: {NOT_FOUND_SENTENCE}"),
    }
}

/// Assert `reply` reported an absence in the one answer rule 1 calls for, naming `member`
/// at fault and nothing of `reference` in its text.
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
        "case {case:?}: the sentence carries no part of the request, got {:?}",
        reply.error_message()
    );
}

/// The service's constant is the sentence this suite writes out, so the two cannot drift.
#[test]
fn the_service_states_the_one_sentence_this_suite_pins() {
    assert_eq!(
        RESOURCE_NOT_FOUND_MESSAGE, NOT_FOUND_SENTENCE,
        "the service's own not-found sentence must be the one this suite pins, got {:?}",
        RESOURCE_NOT_FOUND_MESSAGE
    );
}

/// RULE 1: every replicator operation that resolves its target by ARN answers a reference it
/// resolves no replicator for with the service's not-found sentence behind this surface's
/// parameter framing — whatever the ARN
/// spells, whichever Region and account it names, and whichever operation was called.
#[tokio::test]
async fn an_absent_replicator_is_reported_in_the_services_one_sentence() {
    let emulator = Emulator::new();

    // Every way a well-formed replicator ARN can name no replicator of this endpoint, as
    // `(case, ARN, the endpoint's region)`.
    let references: Vec<(String, String, &str)> = vec![
        (
            "the identifier form the service mints".to_string(),
            replicator_arn(REGION, ACCOUNT, "never-created", ISSUED_IDENTIFIER),
            REGION,
        ),
        (
            "another name segment".to_string(),
            replicator_arn(REGION, ACCOUNT, "another-name-9", ISSUED_IDENTIFIER),
            REGION,
        ),
        (
            "a digits-only name segment".to_string(),
            replicator_arn(REGION, ACCOUNT, "12345", ISSUED_IDENTIFIER),
            REGION,
        ),
        (
            "an identifier segment of another form".to_string(),
            replicator_arn(REGION, ACCOUNT, "never-created", "a-bare-word"),
            REGION,
        ),
        (
            "another account's replicator".to_string(),
            replicator_arn(REGION, OTHER_ACCOUNT, "never-created", ISSUED_IDENTIFIER),
            REGION,
        ),
        (
            "another Region's endpoint".to_string(),
            replicator_arn(OTHER_REGION, ACCOUNT, "never-created", ISSUED_IDENTIFIER),
            OTHER_REGION,
        ),
    ];

    // Every operation that resolves a replicator on its own path, as
    // `(operation, method, body)`.
    let operations: Vec<(&str, &str, Option<Value>)> = vec![
        ("DescribeReplicator", "GET", None),
        ("DeleteReplicator", "DELETE", None),
    ];

    for (reference_case, reference, region) in &references {
        for (operation, method, body) in &operations {
            let reply = emulator
                .call_in(
                    region,
                    method,
                    &format!("/replication/v1/replicators/{}", pct(reference)),
                    body.clone(),
                )
                .await;
            assert_reported_absent(
                &reply,
                &format!("{reference_case}/{operation}"),
                REPLICATOR_ARN_MEMBER,
                Framing::Parameter,
                reference,
            );
        }
    }

    // The CONTRAST that makes rule 1 one answer for every family: a cluster reference this
    // endpoint resolves nothing for carries the same sentence about the resource, naming its
    // own member — bare, because the cluster surface frames no parameter in its text.
    let absent_cluster = cluster_arn("never-created", ISSUED_IDENTIFIER);
    let reply = emulator
        .call(
            "GET",
            &format!("/v1/clusters/{}", pct(&absent_cluster)),
            None,
        )
        .await;
    assert_reported_absent(
        &reply,
        "a cluster reference/DescribeCluster",
        CLUSTER_ARN_MEMBER,
        Framing::Bare,
        &absent_cluster,
    );
}

/// RULE 2: a mutation of a cluster's CONNECTIVITY surface reports a cluster ARN this
/// endpoint holds no cluster for as the absence it is, whatever the body carries — the
/// same answer a mutation of any other part of the same cluster gives, since what grants
/// all of them are the caller's own identity-based documents, which hold whether or not
/// the cluster exists. Two targets nothing this account holds can allow are the contrast:
/// an ARN of ANOTHER account, and the management of a client VPC connection made over
/// that surface — one of the actions a cluster's own resource-based policy governs, which
/// a cluster this endpoint holds no record of carries none of. Both reach no grant and
/// are refused as unauthorized.
#[tokio::test]
async fn an_absent_cluster_is_reported_absent_by_every_mutation_of_it() {
    let emulator = Emulator::new();
    let version = "K3AEGXETSR30VB";

    let targets: Vec<(&str, String)> = vec![
        ("never-created", cluster_arn("never-created", ISSUED_IDENTIFIER)),
        (
            "another-identifier",
            cluster_arn("never-created", "99999999-8888-4777-8666-555555555555-7"),
        ),
        ("another-name", cluster_arn("other-name", ISSUED_IDENTIFIER)),
    ];

    // Each body the connectivity configuration can carry, including one the cluster
    // itself would refuse: the target is decided before any member of the body is read.
    let bodies: Vec<(&str, Value)> = vec![
        (
            "public-access",
            json!({
                "currentVersion": version,
                "connectivityInfo": { "publicAccess": { "type": "SERVICE_PROVIDED_EIPS" } },
            }),
        ),
        (
            "network-type",
            json!({ "currentVersion": version, "connectivityInfo": { "networkType": "DUAL" } }),
        ),
        (
            "zookeeper-access",
            json!({ "currentVersion": version, "zookeeperAccess": { "enabled": true } }),
        ),
        ("nothing-to-change", json!({ "currentVersion": version })),
    ];

    // Each connection reference the MANAGEMENT call can carry, including one that
    // resolves to nothing: the target cluster is decided before any member of the body
    // is read there too.
    let connections: Vec<(&str, Value)> = vec![
        (
            "a connection reference of the form the service mints",
            json!({
                "vpcConnectionArn": format!(
                    "arn:aws:kafka:{REGION}:{ACCOUNT}:vpc-connection/aaaaaaaaaaaa/ghost/vpc-0a1b2c3d"
                ),
            }),
        ),
        (
            "a connection reference of no ARN shape at all",
            json!({ "vpcConnectionArn": "not-an-arn" }),
        ),
    ];

    for (target_case, target) in &targets {
        for (body_case, body) in &bodies {
            let reply = emulator
                .call(
                    "PUT",
                    &format!("/v1/clusters/{}/connectivity", pct(target)),
                    Some(body.clone()),
                )
                .await;
            assert_reported_absent(
                &reply,
                &format!("{target_case}/{body_case}"),
                CLUSTER_ARN_MEMBER,
                Framing::Bare,
                target,
            );
        }

        // The contrast: the same ARN in an account this emulator does not serve is
        // allowed by nothing it holds, so THAT target reaches no grant and is refused
        // as unauthorized over the ARN as submitted.
        let foreign = target.replace(ACCOUNT, OTHER_ACCOUNT);
        let reply = emulator
            .call(
                "PUT",
                &format!("/v1/clusters/{}/connectivity", pct(&foreign)),
                Some(bodies[0].1.clone()),
            )
            .await;
        let case = format!("{target_case}/another-account");
        assert_eq!(
            (reply.status, reply.error_code()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED_CODE),
            "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED_CODE}, got {} {}",
            reply.status,
            reply.body
        );
        let expected = format!(
            "User: {} is not authorized to perform: kafka:UpdateConnectivity on resource: \
             {foreign} because no resource-based policy allows the kafka:UpdateConnectivity \
             action",
            caller_principal()
        );
        assert_eq!(
            reply.error_message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            reply.error_message()
        );
        assert_eq!(
            reply.at("/invalidParameter"),
            &Value::Null,
            "case {case:?}: an authorization refusal names no parameter at fault, got {}",
            reply.body
        );

        // The other contrast: the MANAGEMENT of a client connection made over that
        // surface IS one of the actions a cluster's own policy governs, so an absent
        // target carries no document for it and that call reaches no grant either.
        for (body_case, body) in &connections {
            let reply = emulator
                .call(
                    "PUT",
                    &format!("/v1/clusters/{}/client-vpc-connection", pct(target)),
                    Some(body.clone()),
                )
                .await;
            let case = format!("{target_case}/{body_case}");
            assert_eq!(
                (reply.status, reply.error_code()),
                (ACCESS_DENIED_STATUS, ACCESS_DENIED_CODE),
                "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED_CODE}, got {} {}",
                reply.status,
                reply.body
            );
            let expected = format!(
                "User: {} is not authorized to perform: kafka:RejectClientVpcConnection on \
                 resource: {target} because no resource-based policy allows the \
                 kafka:RejectClientVpcConnection action",
                caller_principal()
            );
            assert_eq!(
                reply.error_message(),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                reply.error_message()
            );
            assert_eq!(
                reply.at("/invalidParameter"),
                &Value::Null,
                "case {case:?}: an authorization refusal names no parameter at fault, got {}",
                reply.body
            );
        }

        // Every other part of the same cluster reports the same absence, so the rows
        // above are answers about the TARGET rather than about which part of the
        // cluster the call changes.
        for (operation, suffix, body) in [
            (
                "UpdateConnectivity",
                "/connectivity",
                json!({
                    "currentVersion": version,
                    "connectivityInfo": { "publicAccess": { "type": "SERVICE_PROVIDED_EIPS" } },
                }),
            ),
            (
                "UpdateStorage",
                "/storage",
                json!({ "currentVersion": version, "volumeSizeGB": 200 }),
            ),
            (
                "UpdateMonitoring",
                "/monitoring",
                json!({ "currentVersion": version, "enhancedMonitoring": "PER_BROKER" }),
            ),
        ] {
            let reply = emulator
                .call(
                    "PUT",
                    &format!("/v1/clusters/{}{suffix}", pct(target)),
                    Some(body),
                )
                .await;
            assert_reported_absent(
                &reply,
                &format!("{target_case}/{operation}"),
                CLUSTER_ARN_MEMBER,
                Framing::Bare,
                target,
            );
        }
    }
}
