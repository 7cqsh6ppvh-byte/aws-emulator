// SPDX-License-Identifier: CC0-1.0

//! How Amazon MSK refuses a request whose RESOURCE REFERENCE it cannot act on,
//! driven end to end over the same router the emulator serves from (the shared
//! `kafka_harness`).
//!
//! RULES under test, each asserted over a table whose rows differ along what the
//! rule generalises over — which operation, which member carried the reference,
//! which kind of resource it names, and how the reference fails to resolve:
//!
//! 1. A reference this endpoint resolves no resource for is ONE refusal: HTTP 404
//!    `NotFoundException` whose message is the service's single fixed sentence,
//!    with the request member at fault carried in `invalidParameter` —
//!    by the camelCase wire name the request itself uses — and nothing of the
//!    request or of this endpoint's own state (no ARN, no region, no account) in
//!    the text. It holds for every operation that resolves such a reference,
//!    `CreateVpcConnection` included — the shape is this SERVICE's, so an
//!    operation whose own union does not list it widens it in and answers the
//!    same payload (`vpc_connection_target_resolution.rs`). Every
//!    resource family of this service states that one sentence, whether or not
//!    this endpoint ever held one — the replicator surface introducing it with
//!    the member at fault, as it introduces every parameter at fault.
//! 2. A reference is resolved BEFORE the rest of the body is read, so a request
//!    that both names a resource this endpoint holds none of and carries a member
//!    the service would not accept is answered about the RESOURCE.
//! 3. The tagging operations take the ARN of a resource of a kind this service
//!    TAGS; a `ResourceArn` naming any other kind is the caller's own input to
//!    fix — HTTP 400 `BadRequestException` in a fixed sentence — whether or not
//!    that resource exists, and a value that is not an ARN at all is refused on
//!    its syntax in that sentence's own form, while a well-formed ARN of a
//!    taggable kind that names nothing stays the modelled 404.
//! 4. The list of Kafka clusters a replicator spans is a SET, so a list naming one
//!    cluster twice is refused on that member in the service's fixed sentence for
//!    it.

use serde_json::{json, Value};

// The service's own wire member names and fixed sentences, so what the handlers
// raise and what this suite pins cannot drift apart silently. The texts
// themselves are written out below rather than imported, so an assertion cannot
// agree with a constant that is wrong.
use service_com_amazonaws_kafka_kafka::state::TAGGABLE_RESOURCE_TYPES;

use crate::kafka_harness::{pct, ClusterRequest, Emulator, Reply, ACCOUNT, REGION};

/// The whole message Amazon MSK answers a resource reference it resolves nothing
/// for with (the apostrophe is U+2019, as the service writes it): one fixed
/// sentence, which is why every row below asserts it EQUAL rather than contained.
const RESOURCE_NOT_FOUND: &str = "The requested resource doesn\u{2019}t exist.";

/// How the surface a row addresses states the parameter at fault: bare, the sentence
/// alone, or behind the `Invalid parameter <member>: ` framing the replicator surface
/// introduces every parameter at fault with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    Bare,
    Parameter,
}

/// The WHOLE message a refusal that resolved nothing carries: the service's one fixed
/// sentence about the resource, in the framing the surface it addresses states a parameter at
/// fault with (RECORDED) — bare for the families that frame none, introduced by the member at
/// fault on the replicator surface, which reports it in `invalidParameter` either way. Stated
/// here rather than read from the code under test.
fn not_found_message(framing: Framing, member: &str) -> String {
    match framing {
        Framing::Bare => RESOURCE_NOT_FOUND.to_string(),
        Framing::Parameter => format!("Invalid parameter {member}: {RESOURCE_NOT_FOUND}"),
    }
}

/// The whole message the tagging operations answer a well-formed `ResourceArn` they cannot
/// accept as the ARN of a taggable MSK resource with. Also fixed end to end.
const INVALID_TAG_RESOURCE_ARN: &str = "Invalid input resource arn";

/// And the whole message they answer a `ResourceArn` that is not an ARN AT ALL with: the same
/// sentence plus the reason such a value could not be read. Fixed end to end too.
const INVALID_TAG_RESOURCE_ARN_SYNTAX: &str = "Invalid input resource arn: bad syntax";

/// The whole message `CreateReplicator` answers a cluster list that names one
/// cluster twice with.
const DUPLICATE_KAFKA_CLUSTERS: &str = "Kafka cluster list contains duplicate cluster ARNs. \
                                        Please ensure all the cluster ARNs are unique.";

/// The service-execution role a `CreateReplicator` request passes.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/msk-replicator";

/// One Secrets Manager secret ARN of the form `SecretArnList` carries.
const GOOD_SECRET: &str =
    "arn:aws:secretsmanager:us-west-2:000000000000:secret:AmazonMSK_resolution-1a2b3c";

/// A well-formed cluster ARN of this account and region that names no cluster: a
/// reference the service can read and resolve nothing for, which is what every
/// not-found row is about.
fn ghost_cluster(name: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/00000000-0000-0000-0000-000000000000-1")
}

/// The same, for a replicator.
fn ghost_replicator(name: &str) -> String {
    format!(
        "arn:aws:kafka:{REGION}:{ACCOUNT}:replicator/{name}/00000000-0000-0000-0000-000000000000-1"
    )
}

/// Assert `reply` is the service's one not-found refusal, naming `member` as the
/// parameter at fault and carrying NOTHING of `reference` — the reference itself,
/// the region or the account — in its message.
fn assert_not_found(reply: &Reply, case: &str, member: &str, framing: Framing, reference: &str) {
    let expected = not_found_message(framing, member);
    assert_eq!(
        (reply.status, reply.error_code()),
        (404, "NotFoundException"),
        "case {case}: expected 404 NotFoundException, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        expected,
        "case {case}: expected the service's not-found refusal for {member} ({expected:?}), \
         got {:?}",
        reply.error_message()
    );
    for leaked in [reference, REGION, ACCOUNT] {
        assert!(
            !reply.error_message().contains(leaked),
            "case {case}: the message must carry no part of the request ({leaked:?}), got {:?}",
            reply.error_message()
        );
    }
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(member),
        "case {case}: expected the refusal to name {member} at fault, got {}",
        reply.body
    );
}

/// One `KafkaClusters` entry naming an Amazon MSK cluster by ARN, with the client
/// VPC configuration every entry carries.
fn msk_cluster(arn: &str) -> Value {
    json!({
        "amazonMskCluster": { "mskClusterArn": arn },
        "vpcConfig": { "subnetIds": ["subnet-0a1b2c3d", "subnet-0a1b2c3e"] },
    })
}

/// One row of the not-found table: the operation, how the request reaches it, the
/// reference it carries and the member the refusal must name.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
    /// How the surface it addresses introduces that member in the message.
    framing: Framing,
    reference: String,
}

/// RULE 1: every operation that resolves a resource REFERENCE answers a reference
/// this endpoint holds nothing for with the same 404 `NotFoundException`, the same
/// one fixed sentence, and the member that carried the reference named by its wire
/// name.
#[tokio::test]
async fn an_unresolvable_resource_reference_is_one_fixed_not_found_refusal() {
    let emulator = Emulator::new();
    let cluster = ghost_cluster("resolution-ghost");
    let replicator = ghost_replicator("resolution-ghost");

    /// One row, spelled out once so the table below reads as data.
    fn row(
        case: &'static str,
        method: &'static str,
        uri: String,
        body: Option<Value>,
        member: &'static str,
        framing: Framing,
        reference: &str,
    ) -> Row {
        Row {
            case,
            method,
            uri,
            body,
            member,
            framing,
            reference: reference.to_string(),
        }
    }

    // The rows span the surfaces that resolve a reference and model the shape:
    // both cluster readers, the cluster sub-resource readers, the replicator
    // reader and its delete, and the two SCRAM batch writers.
    let rows: Vec<Row> = vec![
        row(
            "DescribeCluster",
            "GET",
            format!("/v1/clusters/{}", pct(&cluster)),
            None,
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "DescribeClusterV2",
            "GET",
            format!("/api/v2/clusters/{}", pct(&cluster)),
            None,
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "ListNodes",
            "GET",
            format!("/v1/clusters/{}/nodes", pct(&cluster)),
            None,
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "ListScramSecrets",
            "GET",
            format!("/v1/clusters/{}/scram-secrets", pct(&cluster)),
            None,
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "GetBootstrapBrokers",
            "GET",
            format!("/v1/clusters/{}/bootstrap-brokers", pct(&cluster)),
            None,
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "BatchAssociateScramSecret",
            "POST",
            format!("/v1/clusters/{}/scram-secrets", pct(&cluster)),
            Some(json!({ "secretArnList": [GOOD_SECRET] })),
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "BatchDisassociateScramSecret",
            "PATCH",
            format!("/v1/clusters/{}/scram-secrets", pct(&cluster)),
            Some(json!({ "secretArnList": [GOOD_SECRET] })),
            "clusterArn",
            Framing::Bare,
            &cluster,
        ),
        row(
            "DescribeReplicator",
            "GET",
            format!("/replication/v1/replicators/{}", pct(&replicator)),
            None,
            "replicatorArn",
            Framing::Parameter,
            &replicator,
        ),
        row(
            "DeleteReplicator",
            "DELETE",
            format!("/replication/v1/replicators/{}", pct(&replicator)),
            None,
            "replicatorArn",
            Framing::Parameter,
            &replicator,
        ),
    ];

    for row in rows {
        let reply = emulator.call(row.method, &row.uri, row.body).await;
        assert_not_found(&reply, row.case, row.member, row.framing, &row.reference);
    }
}

/// RULE 1, on the replicator surface: the replicator APIs word every reference
/// they resolve nothing for the same way — the service's one fixed sentence behind
/// this surface's `Invalid parameter replicatorArn: ` framing, with `replicatorArn`
/// in `invalidParameter` too — whether
/// the ARN names a replicator this region HELD and released or one it never
/// minted. Both are the same 404 `NotFoundException`, both name `replicatorArn`
/// in `invalidParameter`, and neither carries anything of the request.
#[tokio::test]
async fn a_released_replicator_is_worded_like_one_that_never_existed() {
    let emulator = Emulator::new();
    let one = emulator
        .create_ok(&ClusterRequest::named("released-one"))
        .await;
    let two = emulator
        .create_ok(&ClusterRequest::named("released-two"))
        .await;
    let created = emulator
        .call(
            "POST",
            "/replication/v1/replicators",
            Some(json!({
                "replicatorName": "released-replicator",
                "serviceExecutionRoleArn": ROLE_ARN,
                "kafkaClusters": [msk_cluster(&one), msk_cluster(&two)],
                "replicationInfoList": [{
                    "sourceKafkaClusterArn": one,
                    "targetKafkaClusterArn": two,
                    "targetCompressionType": "NONE",
                    "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
                    "topicReplication": { "topicsToReplicate": [".*"] },
                }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "expected the replicator this suite releases to be created, got {} {}",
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
        "expected DeleteReplicator to answer 200, got {} {}",
        deleted.status, deleted.body
    );

    // The one fixed refusal the replicator APIs answer for every reference they
    // resolve nothing for, with no part of the ARN in it.
    let released_message = not_found_message(Framing::Parameter, "replicatorArn");

    // The rows differ along which operation addresses the released replicator —
    // its reader, its delete and the replication update, which is every operation
    // that resolves a replicator by ARN.
    for (case, method, uri, body) in [
        (
            "DescribeReplicator",
            "GET",
            format!("/replication/v1/replicators/{}", pct(&held)),
            None,
        ),
        (
            "DeleteReplicator",
            "DELETE",
            format!("/replication/v1/replicators/{}", pct(&held)),
            None,
        ),
        (
            "UpdateReplicationInfo",
            "PUT",
            format!(
                "/replication/v1/replicators/{}/replication-info",
                pct(&held)
            ),
            Some(json!({
                "currentVersion": "K2EUQ1WTGCTBG2",
                "sourceKafkaClusterArn": one,
                "targetKafkaClusterArn": two,
                "topicReplication": {
                    "topicsToReplicate": [".*"],
                    "topicsToExclude": [],
                    "detectAndCopyNewTopics": true,
                    "copyTopicConfigurations": true,
                    "copyAccessControlListsForTopics": false,
                },
            })),
        ),
    ] {
        let reply = emulator.call(method, &uri, body).await;
        assert_eq!(
            (reply.status, reply.error_code(), reply.error_message()),
            (404, "NotFoundException", released_message.as_str()),
            "case {case} on a released replicator: expected the service's one fixed refusal, \
             got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.at("/invalidParameter").as_str(),
            Some("replicatorArn"),
            "case {case} on a released replicator: expected the refusal to name replicatorArn, \
             got {}",
            reply.body
        );
        assert!(
            !reply.error_message().contains(held.as_str()),
            "case {case}: the message must carry no part of the ARN, got {:?}",
            reply.error_message()
        );
    }

    // An ARN of the same shape this region never minted is answered in exactly the
    // same words, from the same operations: the release is not something the
    // wording reports.
    let never = ghost_replicator("released-never-minted");
    for (case, method, uri) in [
        (
            "DescribeReplicator",
            "GET",
            format!("/replication/v1/replicators/{}", pct(&never)),
        ),
        (
            "DeleteReplicator",
            "DELETE",
            format!("/replication/v1/replicators/{}", pct(&never)),
        ),
    ] {
        let reply = emulator.call(method, &uri, None).await;
        assert_not_found(
            &reply,
            &format!("{case} on a never-minted ARN"),
            "replicatorArn",
            Framing::Parameter,
            &never,
        );
    }
}

/// RULE 2: the resource a call acts on is resolved BEFORE the rest of the body is
/// read, so a request that both names a cluster this endpoint holds none of and
/// carries a `SecretArnList` entry naming a resource the service would not accept
/// is answered about the CLUSTER. The same request against a cluster that IS there
/// is answered about the entry, which is what makes this a gate ORDER rather than
/// a blanket answer. An entry that references no resource at all is not of this
/// rule: it is decided from the request alone
/// (`scram_secret_reference_order.rs`).
#[tokio::test]
async fn a_scram_batch_answers_the_cluster_miss_before_the_secret_list() {
    let emulator = Emulator::new();
    let ghost = ghost_cluster("scram-order-ghost");
    let live = emulator
        .create_ok(&ClusterRequest {
            sasl_scram: Some(true),
            ..ClusterRequest::named("scram-order-live")
        })
        .await;

    // The rows differ along HOW the secret list is unusable — another service's
    // ARN, this service's own, a Secrets Manager ARN naming no secret, and an
    // unusable entry behind a usable one — and along which batch operation is
    // asked for. Every entry IS an ARN, so each references some resource and the
    // absent cluster is what the request is answered about.
    let lists: Vec<(&str, Value)> = vec![
        (
            "another-service",
            json!(["arn:aws:s3:::a-bucket/a-key"]),
        ),
        (
            "a-secret-arn-naming-no-secret",
            json!([format!(
                "arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:"
            )]),
        ),
        (
            "usable-then-unusable",
            json!([GOOD_SECRET, "arn:aws:s3:::a-bucket/a-key"]),
        ),
    ];

    for (list_case, secrets) in &lists {
        for (operation, method) in [
            ("BatchAssociateScramSecret", "POST"),
            ("BatchDisassociateScramSecret", "PATCH"),
        ] {
            let case = format!("{operation} with {list_case} against an absent cluster");
            let reply = emulator
                .call(
                    method,
                    &format!("/v1/clusters/{}/scram-secrets", pct(&ghost)),
                    Some(json!({ "secretArnList": secrets })),
                )
                .await;
            assert_not_found(&reply, &case, "clusterArn", Framing::Bare, &ghost);
        }

        // The same list against a cluster that IS there: the association reads the
        // entries, so this one is the parameter refusal naming the list.
        let case = format!("BatchAssociateScramSecret with {list_case} against a live cluster");
        let reply = emulator
            .call(
                "POST",
                &format!("/v1/clusters/{}/scram-secrets", pct(&live)),
                Some(json!({ "secretArnList": secrets })),
            )
            .await;
        assert_eq!(
            (reply.status, reply.error_code()),
            (400, "BadRequestException"),
            "case {case}: expected the parameter refusal once the cluster resolves, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.at("/invalidParameter").as_str(),
            Some("secretArnList"),
            "case {case}: expected the refusal to name secretArnList, got {}",
            reply.body
        );
    }
}

/// RULE 3: the tagging operations serve the resource kinds this service TAGS; an
/// ARN of any other kind is the caller's own input to fix, whether or not the
/// resource it names exists, while a well-formed ARN of a taggable kind that names
/// nothing is the modelled miss.
#[tokio::test]
async fn the_tagging_operations_refuse_an_arn_of_a_kind_they_do_not_tag() {
    let emulator = Emulator::new();

    // A configuration that EXISTS: no API of this service gives a configuration a
    // `Tags` member, so its own ARN is not a tagging target even though the
    // resource is there.
    let configuration = emulator
        .create_configuration_ok("resolution-untaggable", None, b"num.partitions=1\n")
        .await;
    // A cluster that exists, to show the same operations do serve a kind this
    // service tags.
    let cluster = emulator
        .create_ok(&ClusterRequest::named("resolution-taggable"))
        .await;

    // The kinds the service tags are the ones whose API gives the resource a
    // `Tags` member; a configuration and a cluster operation are not among them.
    for untaggable in ["configuration", "cluster-operation"] {
        assert!(
            !TAGGABLE_RESOURCE_TYPES.contains(&untaggable),
            "case {untaggable}: the service must tag no resource of this kind, got \
             {TAGGABLE_RESOURCE_TYPES:?}"
        );
    }

    // Rows: the live configuration's own ARN, a cluster-operation ARN, an ARN of
    // another vendor's service, and a value that is no ARN at all — every one of
    // them a `ResourceArn` this surface cannot act on, each with the sentence its class
    // earns: the one that is no ARN at all is refused on its syntax.
    let refused: Vec<(&str, String, &str)> = vec![
        (
            "a live configuration",
            configuration.clone(),
            INVALID_TAG_RESOURCE_ARN,
        ),
        (
            "a cluster operation",
            format!(
                "arn:aws:kafka:{REGION}:{ACCOUNT}:cluster-operation/resolution/\
                 00000000-0000-0000-0000-000000000000-1"
            ),
            INVALID_TAG_RESOURCE_ARN,
        ),
        (
            "another service's ARN",
            format!("arn:aws:sqs:{REGION}:{ACCOUNT}:queue/resolution"),
            INVALID_TAG_RESOURCE_ARN,
        ),
        (
            "not an ARN at all",
            "resolution-not-an-arn".to_string(),
            INVALID_TAG_RESOURCE_ARN_SYNTAX,
        ),
    ];

    for (case, arn, expected) in &refused {
        for (operation, method, uri, body) in [
            (
                "TagResource",
                "POST",
                format!("/v1/tags/{}", pct(arn)),
                Some(json!({ "tags": { "env": "prod" } })),
            ),
            (
                "UntagResource",
                "DELETE",
                format!("/v1/tags/{}?tagKeys=env", pct(arn)),
                None,
            ),
            (
                "ListTagsForResource",
                "GET",
                format!("/v1/tags/{}", pct(arn)),
                None,
            ),
        ] {
            let case = format!("{operation} on {case}");
            let reply = emulator.call(method, &uri, body).await;
            assert_eq!(
                (reply.status, reply.error_code(), reply.error_message()),
                (400, "BadRequestException", *expected),
                "case {case}: expected the fixed input refusal, got {} {}",
                reply.status,
                reply.body
            );
            assert!(
                !reply.error_message().contains(arn.as_str()),
                "case {case}: the message must carry no part of the value it refused, got {:?}",
                reply.error_message()
            );
        }
    }

    // A well-formed ARN of a TAGGABLE kind that names nothing is the other
    // refusal: the modelled 404, not this input error.
    let absent = ghost_cluster("resolution-absent");
    let reply = emulator
        .call("GET", &format!("/v1/tags/{}", pct(&absent)), None)
        .await;
    assert_eq!(
        (reply.status, reply.error_code()),
        (404, "NotFoundException"),
        "case an absent cluster: expected the modelled miss, got {} {}",
        reply.status,
        reply.body
    );

    // And the live cluster is served: the refusals above are about the ARN's kind,
    // not about the surface.
    let tagged = emulator
        .call(
            "POST",
            &format!("/v1/tags/{}", pct(&cluster)),
            Some(json!({ "tags": { "env": "prod" } })),
        )
        .await;
    assert_eq!(
        tagged.status, 204,
        "expected TagResource on a cluster to answer 204, got {} {}",
        tagged.status, tagged.body
    );
    let listed = emulator
        .call("GET", &format!("/v1/tags/{}", pct(&cluster)), None)
        .await;
    assert_eq!(
        listed.at("/tags"),
        &json!({ "env": "prod" }),
        "expected the stored tag to be reported back, got {}",
        listed.body
    );
}

/// RULE 4: the Kafka clusters a replicator spans are a SET, so a `KafkaClusters`
/// list naming one cluster twice is refused on that member, in the service's fixed
/// sentence for it, and registers nothing.
#[tokio::test]
async fn a_cluster_list_that_names_one_cluster_twice_is_refused_on_that_member() {
    let emulator = Emulator::new();
    let one = emulator
        .create_ok(&ClusterRequest::named("duplicate-one"))
        .await;
    let two = emulator
        .create_ok(&ClusterRequest::named("duplicate-two"))
        .await;

    /// A self-managed Apache Kafka cluster entry, named by the id its caller gave
    /// it.
    fn apache(id: &str) -> Value {
        json!({
            "apacheKafkaCluster": {
                "apacheKafkaClusterId": id,
                "bootstrapBrokerString": format!("b-1.{id}.example.internal:9092"),
            },
            "vpcConfig": { "subnetIds": ["subnet-0a1b2c3d", "subnet-0a1b2c3e"] },
        })
    }

    // The rows differ along HOW the list repeats a cluster: the same MSK ARN
    // twice, the same self-managed Apache Kafka cluster twice, and a flow whose
    // two ends name one of the clusters — the one condition, stated about the one
    // member.
    let rows: Vec<(&str, Vec<Value>, Value)> = vec![
        (
            "the same MSK cluster twice",
            vec![msk_cluster(&one), msk_cluster(&one)],
            json!({
                "sourceKafkaClusterArn": one,
                "targetKafkaClusterArn": one,
                "targetCompressionType": "NONE",
                "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
                "topicReplication": { "topicsToReplicate": [".*"] },
            }),
        ),
        (
            "the same Apache Kafka cluster twice",
            vec![apache("broker-one"), apache("broker-one")],
            json!({
                "sourceKafkaClusterId": "broker-one",
                "targetKafkaClusterId": "broker-one",
                "targetCompressionType": "NONE",
                "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
                "topicReplication": { "topicsToReplicate": [".*"] },
            }),
        ),
        (
            "a flow between one of two distinct clusters",
            vec![msk_cluster(&one), msk_cluster(&two)],
            json!({
                "sourceKafkaClusterArn": two,
                "targetKafkaClusterArn": two,
                "targetCompressionType": "NONE",
                "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
                "topicReplication": { "topicsToReplicate": [".*"] },
            }),
        ),
    ];

    for (index, (case, clusters, flow)) in rows.into_iter().enumerate() {
        let reply = emulator
            .call(
                "POST",
                "/replication/v1/replicators",
                Some(json!({
                    "replicatorName": format!("duplicate-clusters-{index}"),
                    "serviceExecutionRoleArn": ROLE_ARN,
                    "kafkaClusters": clusters,
                    "replicationInfoList": [flow],
                })),
            )
            .await;
        assert_eq!(
            (reply.status, reply.error_code(), reply.error_message()),
            (400, "BadRequestException", DUPLICATE_KAFKA_CLUSTERS),
            "case {case}: expected the fixed duplicate-cluster refusal, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.at("/invalidParameter").as_str(),
            Some("kafkaClusters"),
            "case {case}: expected the refusal to name kafkaClusters, got {}",
            reply.body
        );
        // Nothing was registered: the listing is still empty.
        let listed = emulator
            .call("GET", "/replication/v1/replicators", None)
            .await;
        assert_eq!(
            listed.at("/replicators").as_array().map(Vec::len),
            Some(0),
            "case {case}: a refused create must register no replicator, got {}",
            listed.body
        );
    }

    // The apache-cluster helper keeps the rows above honest about what an entry
    // is: a cluster named by id is one too, and a list naming two DISTINCT
    // clusters is accepted.
    let accepted = emulator
        .call(
            "POST",
            "/replication/v1/replicators",
            Some(json!({
                "replicatorName": "duplicate-clusters-distinct",
                "serviceExecutionRoleArn": ROLE_ARN,
                "kafkaClusters": [msk_cluster(&one), msk_cluster(&two)],
                "replicationInfoList": [{
                    "sourceKafkaClusterArn": one,
                    "targetKafkaClusterArn": two,
                    "targetCompressionType": "NONE",
                    "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
                    "topicReplication": { "topicsToReplicate": [".*"] },
                }],
            })),
        )
        .await;
    assert_eq!(
        accepted.status, 200,
        "expected a list of two distinct clusters to be accepted, got {} {}",
        accepted.status, accepted.body
    );
}
