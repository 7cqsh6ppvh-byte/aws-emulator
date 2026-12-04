// SPDX-License-Identifier: CC0-1.0

//! WHICH gate answers an MSK request that names a cluster this endpoint holds no
//! record of AND is faulty in some other way too, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared `kafka_harness`).
//!
//! RULE under test, across every operation of this service whose target is one
//! cluster — whether that cluster arrives as the `{ClusterArn}` path label
//! (`BatchAssociateScramSecret`) or as a body member
//! (`CreateVpcConnection`'s `TargetClusterArn`): a cluster REFERENCE of the shape
//! Amazon MSK mints that this endpoint resolves no cluster for is answered as the
//! service's ABSENCE — HTTP 404, wire code `NotFoundException`,
//! `invalidParameter` naming the cluster member and the service's one fixed
//! not-found sentence as the whole message — AHEAD of every gate that judges
//! something else: the per-member syntax of the request BODY, and the
//! authorization seam, which decides a value standing for no cluster resource at
//! all and not a reference this endpoint merely holds nothing under. Neither of
//! those may preempt the absence, so a client branching on the status class and
//! the error code is told to create or re-resolve the cluster rather than sent to
//! correct a body member or to remediate a policy.
//!
//! The rows span what the rule generalises over: which operation answers and how
//! it is addressed (a path label on a POST under `/v1/clusters/{ClusterArn}`, and
//! a body member on a POST to `/v1/vpc-connection`), which other member of the
//! request is at fault (`secretArnList`, `vpcId`, `clientSubnets`,
//! `securityGroups`, `authentication`), what makes that member refusable (free
//! text where an ARN belongs, an empty entry, a secret's name rather than its
//! ARN, another service's ARN beside a usable entry, a value that is no EC2 id,
//! an empty list, an unpublished scheme, and a body unusable in every member at
//! once) — crossed with the three ways a reference of the minted shape resolves
//! to nothing on this endpoint: a cluster that was never created, one that was
//! created here and deleted, and a live cluster of another region's endpoint.
//!
//! The controls pin the other side, so the suite cannot pass against a handler
//! that refuses everything: the IDENTICAL requests against a cluster this
//! endpoint does hold are answered about the body member instead, a request whose
//! only fault is the absent cluster earns the same absence, and a request that is
//! wrong in nothing is served.

use serde_json::{json, Value};

use service_com_amazonaws_kafka_kafka::state::RESOURCE_NOT_FOUND_MESSAGE;

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, ConnectionRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The status and wire error code (the JSON envelope's `__type`) this service
/// reports a resource reference it holds no record of with. Spelled out here
/// rather than read from the service, so a drift in the service's own constants
/// fails this suite.
const NOT_FOUND_STATUS: u16 = 404;
/// See [`NOT_FOUND_STATUS`].
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The member every cluster-scoped refusal of this service names as the
/// parameter at fault — the cluster's generic wire spelling, which is what the
/// absence names whatever the operation's own input member is called.
const CLUSTER_ARN: &str = "clusterArn";

/// The wire error code of this service's authorization refusal, which must never
/// be what answers a reference this endpoint merely resolves no cluster under.
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// A cluster ARN of this account and region whose identifier segment is of the
/// form this service mints (the cluster's uuid and its ordinal) but which names
/// no cluster of any endpoint.
fn never_created(name: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/33333333-4444-4555-8666-777777777777-1")
}

/// A Secrets Manager secret ARN of the form `SecretArnList` carries, so a row can
/// place an unusable entry beside a usable one.
fn secret_arn(name: &str) -> String {
    format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:AmazonMSK_{name}")
}

/// How a row addresses the cluster it acts on, which is the thing this rule has
/// to hold across.
#[derive(Clone)]
enum Call {
    /// `BatchAssociateScramSecret`: the cluster is the `{ClusterArn}` path label
    /// and the secret references are a body member.
    AssociateScramSecret(Vec<String>),
    /// `CreateVpcConnection`: the cluster is the `TargetClusterArn` BODY member,
    /// and the request is addressed to no resource at all.
    CreateVpcConnection(ConnectionRequest),
}

/// One row: an operation naming one cluster, with ONE other fault beside it.
struct Row {
    /// What the row is, named in every assertion it makes.
    case: String,
    call: Call,
    /// The wire member the SAME request is refused about once its cluster
    /// resolves, or `None` for a body unusable in several members at once, where
    /// WHICH of them answers is another suite's business and only the class is
    /// this one's.
    once_resolved: Option<&'static str>,
}

/// Every row of the table.
fn rows() -> Vec<Row> {
    let scram = |case: &str, list: Vec<String>| Row {
        case: format!("BatchAssociateScramSecret with {case}"),
        call: Call::AssociateScramSecret(list),
        once_resolved: Some("secretArnList"),
    };
    let connection = |case: &str, request: ConnectionRequest, member: Option<&'static str>| Row {
        case: format!("CreateVpcConnection with {case}"),
        call: Call::CreateVpcConnection(request),
        once_resolved: member,
    };

    vec![
        // The recorded instance of the path-addressed half: a secret reference
        // that is no ARN at all, which the body's own syntax gate would refuse.
        scram(
            "a secretArnList entry that is no ARN at all",
            vec!["not-an-arn".to_string()],
        ),
        scram("an empty secretArnList entry", vec![String::new()]),
        scram(
            "a secret's name rather than its ARN",
            vec!["AmazonMSK_orders-1a2b3c".to_string()],
        ),
        scram(
            "another service's ARN beside a usable entry",
            vec![
                secret_arn("orders-1a2b3c"),
                "arn:aws:s3:::a-bucket/a-key".to_string(),
            ],
        ),
        // And the body-addressed half, one unusable member at a time.
        connection(
            "a vpcId that is no EC2 VPC id",
            ConnectionRequest {
                vpc_id: "not-a-vpc-id",
                ..ConnectionRequest::to("")
            },
            Some("vpcId"),
        ),
        connection(
            "no clientSubnets",
            ConnectionRequest {
                client_subnets: Vec::new(),
                ..ConnectionRequest::to("")
            },
            Some("clientSubnets"),
        ),
        connection(
            "no securityGroups",
            ConnectionRequest {
                security_groups: Vec::new(),
                ..ConnectionRequest::to("")
            },
            Some("securityGroups"),
        ),
        // `SASL` is not one of the schemes this service publishes for a VPC
        // connection (`VPC_CONNECTION_AUTHENTICATION_TYPES`).
        connection(
            "an authentication scheme the service does not publish",
            ConnectionRequest {
                authentication: "SASL",
                ..ConnectionRequest::to("")
            },
            Some("authentication"),
        ),
        connection(
            "every body member unusable at once",
            ConnectionRequest {
                authentication: "SASL",
                vpc_id: "not-a-vpc-id",
                client_subnets: Vec::new(),
                security_groups: Vec::new(),
                ..ConnectionRequest::to("")
            },
            None,
        ),
        // The control row inside the table: the absent cluster is the ONLY thing
        // wrong with this request, so it must answer the same way as every row
        // above.
        connection(
            "a body that is wrong in nothing",
            ConnectionRequest::to(""),
            None,
        ),
    ]
}

/// Send `row` against the cluster `cluster_arn` names, whichever way that row
/// addresses it.
async fn send(emulator: &Emulator, cluster_arn: &str, row: &Row) -> Reply {
    match &row.call {
        Call::AssociateScramSecret(list) => {
            emulator
                .call(
                    "POST",
                    &format!("/v1/clusters/{}/scram-secrets", pct(cluster_arn)),
                    Some(json!({ "secretArnList": list })),
                )
                .await
        }
        Call::CreateVpcConnection(request) => {
            emulator
                .create_vpc_connection(&ConnectionRequest {
                    target_cluster_arn: cluster_arn.to_string(),
                    ..request.clone()
                })
                .await
        }
    }
}

/// Assert `reply` is this service's absence, on every facet a client branches
/// on: the status, the wire code, the member named and the whole message — and
/// that none of the submitted request reached that message.
fn assert_cluster_absence(reply: &Reply, case: &str, cluster_arn: &str) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (NOT_FOUND_STATUS, NOT_FOUND_CODE),
        "case {case}: expected the service's absence for a cluster this endpoint holds no record \
         of, got {} {}",
        reply.status,
        reply.body
    );
    assert_ne!(
        reply.error_code(),
        ACCESS_DENIED_CODE,
        "case {case}: a reference this endpoint resolves no cluster under is an absence, not an \
         authorization refusal, got {}",
        reply.body
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(CLUSTER_ARN),
        "case {case}: expected the refusal to name {CLUSTER_ARN}, got {}",
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        RESOURCE_NOT_FOUND_MESSAGE,
        "case {case}: expected the service's one fixed not-found sentence, got {:?}",
        reply.error_message()
    );
    for leaked in [cluster_arn, REGION, ACCOUNT] {
        assert!(
            !reply.error_message().contains(leaked),
            "case {case}: the sentence is fixed, so {leaked:?} must not reach it, got {:?}",
            reply.error_message()
        );
    }
}

/// RULE: the cluster a request names is resolved before any other gate decides
/// it, so a reference of the minted shape this endpoint holds no cluster under is
/// answered as the service's 404 absence naming the cluster member — whatever
/// else the request carried, and whichever way the operation names its cluster.
#[tokio::test]
async fn an_absent_cluster_is_answered_before_every_other_gate() {
    let emulator = Emulator::new();

    // The two clusters the controls run against — one serving SASL/SCRAM, one
    // admitting a VPC connection — plus the two that have to be CREATED to
    // resolve to nothing here: one this endpoint deletes, and a live cluster of
    // another region's endpoint. All four are created before anything is polled,
    // so they settle over one wait.
    let scram_live = emulator
        .create_ok(&ClusterRequest {
            sasl_scram: Some(true),
            ..ClusterRequest::named("preempt-scram-live")
        })
        .await;
    let connection_live = emulator
        .create_ok(&ClusterRequest::vpc_connection_target("preempt-vpc-live"))
        .await;
    let doomed = emulator
        .create_ok(&ClusterRequest::named("preempt-deleted"))
        .await;
    let elsewhere = emulator
        .create_ok_in("eu-central-1", &ClusterRequest::named("preempt-elsewhere"))
        .await;

    poll_until_active(&emulator, &scram_live, "preempt-scram-live").await;
    poll_until_active(&emulator, &connection_live, "preempt-vpc-live").await;
    poll_until_active(&emulator, &doomed, "preempt-deleted").await;
    let deleted = emulator
        .call("DELETE", &format!("/v1/clusters/{}", pct(&doomed)), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "expected DeleteCluster to be accepted, got {} {}",
        deleted.status, deleted.body
    );

    let never = never_created("preempt-ghost");
    let unresolvable: [(&str, &str); 3] = [
        ("a cluster never created", never.as_str()),
        ("a cluster this endpoint deleted", doomed.as_str()),
        ("a live cluster of another region", elsewhere.as_str()),
    ];

    for (cluster_case, cluster_arn) in unresolvable {
        for row in rows() {
            let case = format!("{} against {cluster_case}", row.case);
            let reply = send(&emulator, cluster_arn, &row).await;
            assert_cluster_absence(&reply, &case, cluster_arn);
        }
    }

    // Nothing of it registered a VPC connection: a refused create writes nothing.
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

    // The CONTROL: the IDENTICAL requests against a cluster this endpoint DOES
    // hold are answered about the body member instead — which is what makes every
    // answer above the cluster gate rather than a handler that refuses everything.
    for row in rows() {
        let Some(member) = row.once_resolved else {
            continue;
        };
        let held = match row.call {
            Call::AssociateScramSecret(_) => scram_live.as_str(),
            Call::CreateVpcConnection(_) => connection_live.as_str(),
        };
        let case = format!("{} against a cluster this endpoint holds", row.case);
        let reply = send(&emulator, held, &row).await;
        assert_eq!(
            (reply.status, reply.error_code()),
            (400, "BadRequestException"),
            "case {case}: expected the body member to be refused once the cluster resolves, got {} \
             {}",
            reply.status,
            reply.body
        );
        let named = reply.at("/invalidParameter").as_str().unwrap_or_default();
        assert!(
            named.eq_ignore_ascii_case(member),
            "case {case}: expected the refusal to blame {member}, got {}",
            reply.body
        );
    }

    // And the request that is wrong in NOTHING is served against that same held
    // cluster, so the body the table built really is one this service accepts.
    let accepted = emulator
        .create_vpc_connection(&ConnectionRequest::to(&connection_live))
        .await;
    assert_eq!(
        accepted.status, 200,
        "expected a create against a held, settled cluster to be served, got {} {}",
        accepted.status, accepted.body
    );
    assert!(
        accepted.at("/vpcConnectionArn").is_string(),
        "expected the served create to mint a connection ARN, got {}",
        accepted.body
    );
    // Read back through the operation that owns the record, so the control proves
    // a connection was really registered rather than merely answered.
    let described = emulator
        .describe_vpc_connection(
            accepted
                .at("/vpcConnectionArn")
                .as_str()
                .expect("the served create reported an ARN"),
        )
        .await;
    assert_eq!(
        described.at("/targetClusterArn").as_str(),
        Some(connection_live.as_str()),
        "expected the registered connection to read back against its target cluster, got {}",
        described.body
    );
    assert_ne!(
        described.at("/vpcConnectionArn"),
        &Value::Null,
        "expected the registered connection to read back by ARN, got {}",
        described.body
    );
}
