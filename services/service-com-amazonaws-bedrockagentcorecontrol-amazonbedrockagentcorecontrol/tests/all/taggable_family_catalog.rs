// SPDX-License-Identifier: CC0-1.0

//! What a tag ARN has to BE for this plane to resolve it, driven end to end over the wire
//! path (a `restJson1` request through the multi-service router into the mounted service).
//!
//! THE RULE UNDER TEST: a tag call is served only for the ARN this service itself PUBLISHED
//! for a resource it still holds — the resource path in this emulator's own partition,
//! account and Region — and the tag set it is served against is that resource's own record's.
//! So an ARN that differs from the published one in any of those parts, or whose path nests a
//! sub-resource type this service publishes nothing under, names no resource and earns the
//! 404 this plane answers; it is never served the tag set of the resource leading its path.
//!
//! The rows span what the rule generalises over: the part of the ARN that differs (the
//! Region, the account, the partition), and a path that nests a sub-resource this service
//! does not publish. A policy engine is the family they are driven on; `tag_plane.rs`,
//! `policy_engine_tag_plane.rs`, `memory_tag_plane.rs` and `runtime_endpoint_tag_plane.rs`
//! are the suites for each family's own tag sets, and nothing here repeats them.

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as agentcore;

/// The Region every row signs for.
const REGION: &str = "us-east-1";

/// The account every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// The error code this plane answers for an ARN it resolves no resource for. The model
/// declares `ResourceNotFoundException` for all three operations and no shape of this name at
/// all; what a client branches on is the code the service answers.
const NOT_FOUND_CODE: &str = "NotFoundException";

/// How every tag operation words a `resourceArn` of a taggable type that names no resource
/// this account holds.
const RESOURCE_MISSING: &str = "Resource was not found";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(agentcore::EmulatedService::new(engine));
    router
}

fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Percent-encode every byte a URI component may not carry literally, leaving RFC 3986's
/// unreserved set alone.
fn percent_encoded(value: &str) -> String {
    /// Everything outside RFC 3986's unreserved set is encoded.
    const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(value, UNRESERVED).to_string()
}

/// The `/tags/{resourceArn}` path of `arn`, with the label encoded as a client encodes a
/// non-greedy `@httpLabel`.
fn tags_uri(arn: &str) -> String {
    format!("/tags/{}", percent_encoded(arn))
}

/// `TagResource`: `POST /tags/{resourceArn}` carrying the tag map.
async fn tag(router: &MultiServiceRouter, arn: &str, key: &str, value: &str) -> (u16, Value) {
    send(
        router,
        "POST",
        &tags_uri(arn),
        Some(&json!({"tags": {key: value}})),
    )
    .await
}

/// `ListTagsForResource`: `GET /tags/{resourceArn}`.
async fn list_tags(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    send(router, "GET", &tags_uri(arn), None).await
}

/// `UntagResource`: `DELETE /tags/{resourceArn}?tagKeys=…`.
async fn untag(router: &MultiServiceRouter, arn: &str, key: &str) -> (u16, Value) {
    send(
        router,
        "DELETE",
        &format!("{}?tagKeys={}", tags_uri(arn), percent_encoded(key)),
        None,
    )
    .await
}

/// The error code `restJson1` puts in `__type` / `x-amzn-errortype`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `tags` member of a `ListTagsForResource` answer, as a map a row compares.
fn reported_tags(body: &Value) -> BTreeMap<String, String> {
    body.get("tags")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: only the ARN this service published for a resource it holds is resolved; an ARN of
/// the same resource path that differs in Region, account or partition, or that nests a
/// sub-resource type this service publishes nothing under, resolves nothing — and none of
/// those calls reaches the tag set of the resource leading the path.
#[tokio::test]
async fn only_the_published_arn_of_a_held_resource_is_resolved() {
    let router = router();
    let (status, created) = send(
        &router,
        "POST",
        "/policy-engines",
        Some(&json!({"name": "ArnShapeEngine", "tags": {"owner": "governance"}})),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the policy engine every row is built around must be created, got {status} \
         ({created})"
    );
    let published = text(&created, "policyEngineArn");
    let engine_id = text(&created, "policyEngineId");
    let held = BTreeMap::from([("owner".to_string(), "governance".to_string())]);

    // The published ARN is served against the set the create persisted.
    let (status, listed) = list_tags(&router, &published).await;
    assert_eq!(
        (status, reported_tags(&listed)),
        (200, held.clone()),
        "case \"the ARN the create published\": expected HTTP 200 and the create's own tag set, \
         got {status} ({listed})"
    );

    // (case, the ARN addressed) — each is the same resource PATH, differing only in a part of
    // the ARN this service fixes, or nesting a sub-resource type it publishes nothing under.
    let unresolved: Vec<(&str, String)> = vec![
        (
            "the same path in another Region than the one signed for",
            format!("arn:aws:bedrock-agentcore:eu-west-3:{ACCOUNT}:policy-engine/{engine_id}"),
        ),
        (
            "the same path under another account",
            format!("arn:aws:bedrock-agentcore:{REGION}:210987654321:policy-engine/{engine_id}"),
        ),
        (
            "the same path in another partition",
            format!(
                "arn:aws-us-gov:bedrock-agentcore:{REGION}:{ACCOUNT}:policy-engine/{engine_id}"
            ),
        ),
        (
            // `TaggableResourcesArn` admits the nested path; this service publishes no
            // resource under it, so it names nothing rather than resolving to the engine
            // that leads it.
            "a nested sub-resource type this service publishes nothing under",
            format!(
                "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:policy-engine/{engine_id}/\
                 policy-version/1"
            ),
        ),
    ];

    for (case, arn) in unresolved {
        for (operation, (status, answer)) in [
            ("TagResource", tag(&router, &arn, "probe", "unresolved").await),
            ("ListTagsForResource", list_tags(&router, &arn).await),
            ("UntagResource", untag(&router, &arn, "owner").await),
        ] {
            assert_eq!(
                (status, error_code(&answer).as_str(), text(&answer, "message")),
                (404, NOT_FOUND_CODE, RESOURCE_MISSING.to_string()),
                "case {case:?} ({operation}) on {arn}: expected HTTP 404 {NOT_FOUND_CODE} \
                 {RESOURCE_MISSING:?}, got {status} ({answer})"
            );
        }
    }

    // None of those calls wrote, replaced or removed anything on the engine itself.
    let (status, still_there) = list_tags(&router, &published).await;
    assert_eq!(
        (status, reported_tags(&still_there)),
        (200, held),
        "case \"the engine after every unresolved ARN\": expected its tag set untouched, got \
         {status} ({still_there})"
    );
}
