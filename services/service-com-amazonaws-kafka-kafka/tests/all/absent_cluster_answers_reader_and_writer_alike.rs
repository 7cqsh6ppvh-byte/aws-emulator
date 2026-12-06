// SPDX-License-Identifier: CC0-1.0

//! What a caller learns about a cluster ARN this endpoint holds no cluster for when
//! it asks the same question twice — once as a WRITER of the cluster's connectivity
//! configuration and once as its READER — driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared `kafka_harness`).
//!
//! RULE under test: what such an ARN is answered with follows WHAT could grant the
//! call. The cluster READERS rest on the caller's own identity-based documents, which
//! are in force whether or not the cluster exists, so each reports the absence in ONE
//! answer — HTTP 404 `NotFoundException`, the service's single fixed not-found
//! sentence, and the member that carried the reference named in `invalidParameter`.
//! The connectivity WRITER configures the surface a cluster's own resource-based
//! policy is attached for, so the grant for it can rest on a document living ON the
//! cluster the request addresses, and a cluster this endpoint holds no record of
//! carries none: it reaches no grant and is refused by the IAM layer (HTTP 403
//! `AccessDeniedException`, the sentence naming the calling principal, the action and
//! the ARN as submitted, and no member at fault). Both decisions are taken before any
//! member of the body is read, so neither moves with what the request quotes.
//!
//! The rows differ along what the rule generalises over: the FORM of the well-formed
//! cluster ARN (the identifier a cluster carries — a uuid with the ordinal this
//! service appends, another ordinal, the serverless marker, no type segment at all,
//! upper-case hexadecimal — and the name's own shape), crossed with the
//! `CurrentVersion` the request quotes (a token of the shape the service mints, the
//! version a cluster this endpoint really holds is at, and a bare ordinal that is no
//! version token at all) and the connectivity BODY it carries, since none of those
//! members is read for a target the call never resolves.
//!
//! The boundaries are pinned beside it: the refusals are repeatable and register
//! nothing (the ARNs above never appear in the cluster listing), the SAME ARN in
//! ANOTHER account is answered exactly as the writer answers this account's — nothing
//! this account holds carries a policy over a resource of another one — and the
//! cluster this endpoint DOES hold has the identical request accepted and applied,
//! so the rows are answers about the target rather than about the caller or a
//! service refusing everything.
//!
//! What this suite owns, beside `connectivity_absent_cluster_refusal.rs` (which owns
//! WHICH refusal a connectivity mutation takes for an absent cluster, over the ways
//! this endpoint comes to hold none and the bodies the request carries): that the
//! writer's and both readers' answers each follow what could grant them, over the
//! FORMS a well-formed cluster identifier takes and the `CurrentVersion` forms a
//! caller may quote.

use serde_json::{json, Value};
use service_com_amazonaws_kafka_kafka::state::authorization::caller_principal;
use service_com_amazonaws_kafka_kafka::state::{
    CLUSTER_ARN_MEMBER, RESOURCE_NOT_FOUND_MESSAGE, SERVERLESS_CLUSTER_ARN_SEGMENT,
};

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The status, wire code and whole sentence the service reports a resource it does
/// not hold with, written out here rather than read from the service so a drift in
/// its own constants fails this suite. The apostrophe is U+2019, as the service
/// writes it.
const NOT_FOUND_STATUS: u16 = 404;
const NOT_FOUND_CODE: &str = "NotFoundException";
const RESOURCE_NOT_FOUND: &str = "The requested resource doesn\u{2019}t exist.";

/// The status and wire code an authorization refusal carries, which the
/// another-account boundary below pins.
///
/// This service's model declares no shape for that refusal — its 403 is
/// `ForbiddenException` — because the decision is taken AHEAD of the service, by the
/// layer that answers `AccessDeniedException` for every AWS API alike; a client
/// branches on the code, so the code AWS answers is the one this boundary expects
/// rather than one of the operation's own error shapes. The sibling suite
/// `absent_resource_refusal_class.rs` owns the whole sentence it carries.
const ACCESS_DENIED_STATUS: u16 = 403;
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// An account this emulator does not serve, so nothing it holds carries a policy
/// over a resource that ARN names.
const OTHER_ACCOUNT: &str = "999999999999";

/// The IAM action this operation asks for: `kafka:<ApiName>`, which is how AWS
/// publishes the actions of this service, so an authorization refusal of this call
/// names it.
const ACTION: &str = "kafka:UpdateConnectivity";

/// The four facets a client branches on, read off one answer as a whole so the
/// writer's and the readers' answers are compared as wholes rather than facet by
/// facet.
type Refusal<'reply> = (u16, &'reply str, &'reply str, Option<&'reply str>);

/// Those facets of `reply`.
fn refusal_facets(reply: &Reply) -> Refusal<'_> {
    (
        reply.status,
        reply.error_code(),
        reply.error_message(),
        reply.at("/invalidParameter").as_str(),
    )
}

/// The one answer the rule requires for a cluster ARN this endpoint resolves no
/// cluster under.
const REPORTED_ABSENT: Refusal<'static> = (
    NOT_FOUND_STATUS,
    NOT_FOUND_CODE,
    RESOURCE_NOT_FOUND,
    Some(CLUSTER_ARN_MEMBER),
);

/// Assert `reply` is that answer.
fn assert_reported_absent(reply: &Reply, case: &str) {
    assert_eq!(
        refusal_facets(reply),
        REPORTED_ABSENT,
        "case {case:?}: expected {REPORTED_ABSENT:?}, got {} {}",
        reply.status,
        reply.body
    );
}

/// Assert `reply` reached no grant over `target`: the IAM sentence for a decision no
/// resource-based policy allowed, naming the ARN as submitted, and no member at fault.
fn assert_reaches_no_grant(reply: &Reply, case: &str, target: &str) {
    let expected = format!(
        "User: {} is not authorized to perform: {ACTION} on resource: {target} \
         because no resource-based policy allows the {ACTION} action",
        caller_principal(),
    );
    assert_eq!(
        refusal_facets(reply),
        (
            ACCESS_DENIED_STATUS,
            ACCESS_DENIED_CODE,
            expected.as_str(),
            None
        ),
        "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED_CODE} {expected:?}, \
         got {} {}",
        reply.status,
        reply.body
    );
}

/// `UpdateConnectivity` against `target`, which the model binds to
/// `PUT /v1/clusters/{ClusterArn}/connectivity`.
async fn update_connectivity(emulator: &Emulator, target: &str, body: &Value) -> Reply {
    emulator
        .call(
            "PUT",
            &format!("/v1/clusters/{}/connectivity", pct(target)),
            Some(body.clone()),
        )
        .await
}

/// A well-formed cluster ARN of `account` in this suite's Region naming
/// `name`/`identifier`.
fn cluster_arn(account: &str, name: &str, identifier: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{account}:cluster/{name}/{identifier}")
}

/// Every `CurrentVersion` form the rows quote: `(case, value)`.
///
/// `live` is the version a cluster this endpoint really holds reports, so one row
/// quotes a version that IS current — for another cluster — and one quotes a bare
/// ordinal, which is no version token of this service at all. Neither is read for a
/// target that resolves to nothing.
fn current_versions(live: &str) -> Vec<(&'static str, String)> {
    vec![
        // 'K' and 13 more characters of the token alphabet: the shape this service
        // mints a cluster's `CurrentVersion` in
        // (`service_com_amazonaws_kafka_kafka::state::is_current_version_token`).
        ("a-token-of-the-minted-shape", "KABCDEFGH01234".to_string()),
        ("the-version-a-live-cluster-is-at", live.to_string()),
        ("a-bare-ordinal", "1".to_string()),
    ]
}

/// Every connectivity body the rows carry: `(case, body members besides the
/// version)`, one per member `UpdateConnectivity` can change.
fn connectivity_members() -> Vec<(&'static str, Value)> {
    vec![
        (
            "public-access-on",
            json!({ "connectivityInfo": { "publicAccess": { "type": "SERVICE_PROVIDED_EIPS" } } }),
        ),
        (
            "public-access-off",
            json!({ "connectivityInfo": { "publicAccess": { "type": "DISABLED" } } }),
        ),
        (
            "vpc-connectivity-sasl-scram",
            json!({
                "connectivityInfo": {
                    "vpcConnectivity": {
                        "clientAuthentication": { "sasl": { "scram": { "enabled": true } } },
                    },
                },
            }),
        ),
        (
            "zookeeper-access",
            json!({ "zookeeperAccess": { "enabled": true } }),
        ),
    ]
}

/// One request body: the version and the members, as the wire carries them.
fn body(version: &str, members: &Value) -> Value {
    let mut body = json!({ "currentVersion": version });
    for (member, value) in members.as_object().expect("the members are a JSON object") {
        body[member] = value.clone();
    }
    body
}

/// Every form of a well-formed cluster ARN the rows name, as `(case, ARN)`, none of
/// which this endpoint holds a cluster under.
fn absent_targets() -> Vec<(&'static str, String)> {
    vec![
        (
            "a-uuid-with-the-first-ordinal",
            cluster_arn(ACCOUNT, "never-created", "11111111-2222-4333-8444-555555555555-1"),
        ),
        (
            "a-uuid-with-a-later-ordinal",
            cluster_arn(ACCOUNT, "never-created", "11111111-2222-4333-8444-555555555555-9"),
        ),
        (
            "no-type-segment-at-all",
            cluster_arn(ACCOUNT, "never-created", "11111111-2222-4333-8444-555555555555"),
        ),
        (
            // The marker this service appends to a SERVERLESS cluster's ARN, so the
            // row names a cluster of the other kind — which is a refusal about the
            // cluster's kind only once a cluster has been resolved.
            "the-serverless-marker",
            cluster_arn(
                ACCOUNT,
                "never-created",
                &format!("11111111-2222-4333-8444-555555555555-{SERVERLESS_CLUSTER_ARN_SEGMENT}"),
            ),
        ),
        (
            "an-upper-case-uuid",
            cluster_arn(ACCOUNT, "never-created", "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE-1"),
        ),
        (
            "a-name-of-digits-and-hyphens",
            cluster_arn(ACCOUNT, "0-1-2-3", "99999999-8888-4777-8666-555555555555-2"),
        ),
    ]
}

/// RULE: the connectivity writer reaches no grant for a well-formed cluster ARN this
/// endpoint resolves nothing under, and the cluster readers report it absent in ONE
/// answer — whatever the ARN's form and whatever the request quotes.
#[tokio::test]
async fn an_absent_clusters_answer_follows_what_could_grant_the_call() {
    // The sentence is a requirement of this refusal, so the rows assert it as written
    // out above and this ONE assertion holds the service's own constant to it: a
    // deliberate change to that constant fails here rather than as N row failures.
    assert_eq!(
        RESOURCE_NOT_FOUND_MESSAGE, RESOURCE_NOT_FOUND,
        "the service's not-found sentence must stay the one AWS answers, got \
         {RESOURCE_NOT_FOUND_MESSAGE:?}"
    );
    let emulator = Emulator::new();
    // A cluster this endpoint really holds: its version is what one row quotes, and
    // the controls at the end are served for it.
    let live = emulator
        .create_ok(&ClusterRequest::named("absent-cluster-pair-live"))
        .await;
    let live_version = poll_until_active(&emulator, &live, "the created cluster").await;

    let targets = absent_targets();
    for (target_case, target) in &targets {
        for (version_case, version) in current_versions(&live_version) {
            for (member_case, members) in connectivity_members() {
                let case = format!("{target_case}/{version_case}/{member_case}");
                let written = update_connectivity(&emulator, target, &body(&version, &members))
                    .await;
                assert_reaches_no_grant(&written, &format!("UpdateConnectivity/{case}"), target);
            }
        }

        // The pair the rule is about: the WRITER's answer, asked once more over the
        // same ARN — which also shows the refusal is a REPORT, since the calls above
        // neither created the cluster nor spent anything — and then each READER of
        // that ARN, which rests on the caller's own documents and so reports the
        // absence instead.
        let written = update_connectivity(
            &emulator,
            target,
            &body(&live_version, &connectivity_members()[0].1),
        )
        .await;
        assert_reaches_no_grant(
            &written,
            &format!("UpdateConnectivity-again/{target_case}"),
            target,
        );
        for (reader, reply) in [
            ("DescribeCluster", emulator.describe(target).await),
            ("DescribeClusterV2", emulator.describe_v2(target).await),
        ] {
            assert_reported_absent(&reply, &format!("{target_case}/{reader}"));
        }
    }

    // CONTROL (the same rule, on the ACCOUNT): the same ARN forms in an account this
    // emulator does not serve are refused in exactly those words too — nothing this
    // account holds carries a policy over another account's resource — so the writer's
    // refusal above is not an answer about the account the ARN names. The whole
    // sentence is read, not just the status, so the row is an answer about the
    // ACCOUNT rather than any refusal that happens to be a 403.
    for (target_case, target) in &targets {
        let foreign = target.replace(ACCOUNT, OTHER_ACCOUNT);
        let reply = update_connectivity(
            &emulator,
            &foreign,
            &body(&live_version, &connectivity_members()[0].1),
        )
        .await;
        assert_reaches_no_grant(&reply, &format!("{target_case}/another-account"), &foreign);
    }

    // CONTROL: none of the refused calls registered a cluster, so the listing still
    // names only the cluster this endpoint created.
    let listed = emulator.list("").await;
    assert_eq!(
        listed.status, 200,
        "expected ListClusters to succeed, got {} {}",
        listed.status, listed.body
    );
    let names: Vec<String> = listed
        .at("/clusterInfoList")
        .as_array()
        .map(|clusters| {
            clusters
                .iter()
                .map(|cluster| cluster["clusterName"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        names,
        vec!["absent-cluster-pair-live".to_string()],
        "expected the refusals to register nothing, got {names:?}"
    );

    // CONTROL (the boundary above the rule): the identical request against the
    // cluster this endpoint DOES hold is accepted and applied, read back through the
    // cluster's own reader once the clock has made the change due.
    let accepted = update_connectivity(
        &emulator,
        &live,
        &body(&live_version, &connectivity_members()[0].1),
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "case \"a cluster this endpoint holds\": expected the update to be accepted, got {} {}",
        accepted.status, accepted.body
    );
    let settled = poll_until_active(&emulator, &live, "the accepted update").await;
    assert_ne!(
        settled, live_version,
        "case \"a cluster this endpoint holds\": an accepted update must move the cluster's \
         version, got {settled:?}"
    );
    let described = emulator.describe(&live).await;
    assert_eq!(
        described.at("/clusterInfo/brokerNodeGroupInfo/connectivityInfo/publicAccess/type"),
        &json!("SERVICE_PROVIDED_EIPS"),
        "case \"a cluster this endpoint holds\": expected the applied connectivity to read \
         back, got {}",
        described.body
    );
}
