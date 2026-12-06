// SPDX-License-Identifier: CC0-1.0

//! Which refusal an ARN-addressed tagging write is answered when the ARN names no resource of
//! this service AND the `tags` map it carries is one an existing resource would be refused for.
//!
//! THE RULE: the resource a request is ABOUT is resolved against state first, so a tagging write
//! whose `resourceArn` names no resource this emulator holds is answered the tagging surface's
//! own not-found — HTTP 404 `NotFoundException`, its fixed generic sentence, naming no resource
//! back — whatever the request's other members carry. The size of the map a write asks to store
//! is this service's judgement about what an EXISTING resource would be asked to carry, so it is
//! reached only once that resource is there; against a resource that exists the same map is still
//! refused 400 `ValidationException`.
//!
//! The rows span what the rule generalises over: the COUNT of entries the map carries (none, one,
//! the published maximum, one past it, well past it), the FORM of its keys and values (entries at
//! the published key and value lengths, alone and past the maximum count), WHICH resource class
//! the ARN spells, which region and account it names, and WHICH tagging write is made (the write
//! and the removal). The published entry maximum is the only part of a tag map the handler judges
//! for itself — a key or value outside its modelled length never reaches it — so it is what these
//! rows vary.
//!
//! Every assertion goes through the real request path, so what it pins is the emulator's HTTP
//! behaviour rather than an internal helper.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The region the suite signs with.
const REGION: &str = "eu-central-1";

/// The account id every emulated ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The wire error CODE and the whole sentence an ARN-addressed tag call answers for an ARN that
/// names no resource, spelled out here so a change of wording fails this suite.
const TAGGING_NOT_FOUND_CODE: &str = "NotFoundException";
const TAGGING_NOT_FOUND_SENTENCE: &str = "Resource was not found";

/// The greatest number of tags one resource carries.
///
/// Source: `UntagResourceInput$tagKeys` is modelled `length(min: 0, max: 50)`
/// (`smithy_query(query="operation", operation="UntagResource")`), so no resource holds more
/// than 50 distinct tag keys.
const MAX_TAGS: usize = 50;

/// The published length bounds of a tag key and of a tag value.
///
/// Source: `smithy_query(query="shape", shape="TagKey,TagValue")` — `TagKey` is length 1..128,
/// `TagValue` length 0..256.
const MAX_TAG_KEY_LEN: usize = 128;
const MAX_TAG_VALUE_LEN: usize = 256;

/// The sentence a write past the published entry maximum is refused with, once the resource it
/// names is there.
const TOO_MANY_TAGS_SENTENCE: &str =
    "Invalid Input - 'tags'. Tags must not contain more than 50 entries.";

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator carrying only this service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// Percent-encode one value the way an AWS SDK does for a single path segment or one
/// query-parameter value: an ARN carries both `:` and `/`, so nothing outside the unreserved set
/// survives raw.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Send one request and return its status and parsed JSON body (`Value::Null` when the body is
/// empty).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://docdb-elastic.{REGION}.amazonaws.com{path}"))
        .header("host", format!("docdb-elastic.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// The `message` member of an error response.
fn message_of(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// A tag map as a JSON object.
fn tag_object(tags: &BTreeMap<String, String>) -> Value {
    let mut object = Map::new();
    for (key, value) in tags {
        object.insert(key.clone(), Value::String(value.clone()));
    }
    Value::Object(object)
}

/// `GET /tags/{resourceArn}` — `ListTagsForResource`, the reader every write is proved through.
async fn list_tags(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(router, "GET", &format!("/tags/{}", encode(arn)), None).await
}

/// `POST /tags/{resourceArn}` — `TagResource`, whose `tags` map travels in the body.
async fn tag_resource(
    router: &MultiServiceRouter,
    arn: &str,
    tags: &BTreeMap<String, String>,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/tags/{}", encode(arn)),
        Some(json!({"tags": tag_object(tags)})),
    )
    .await
}

/// `DELETE /tags/{resourceArn}?tagKeys=…` — `UntagResource`. `tagKeys` is an `@httpQuery` list,
/// so each key travels as its own repeated `tagKeys=` parameter.
async fn untag_resource(router: &MultiServiceRouter, arn: &str, keys: &[String]) -> (u16, Value) {
    let query: Vec<String> = keys
        .iter()
        .map(|key| format!("tagKeys={}", encode(key)))
        .collect();
    call(
        router,
        "DELETE",
        &format!("/tags/{}?{}", encode(arn), query.join("&")),
        None,
    )
    .await
}

/// The tag map reported by `ListTagsForResource` for `arn`.
async fn persisted_tags(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (status, body) = list_tags(router, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading the tags back is HTTP 200, got {status} with {body}"
    );
    let object = body
        .get("tags")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("case {case:?}: the response carries a tags map, got {body}"));
    object
        .iter()
        .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
        .collect()
}

/// Create one untagged cluster and return its `clusterArn`.
async fn create_cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/cluster",
        Some(json!({
            "clusterName": name,
            "authType": "PLAIN_TEXT",
            "adminUserName": "admin",
            "adminUserPassword": "Secret123!",
            "shardCapacity": 2,
            "shardCount": 1,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating cluster {name:?} must succeed, got {status} with {created}"
    );
    created["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the created cluster carries its ARN"))
        .to_string()
}

/// Take one untagged snapshot of `cluster_arn` and return its `snapshotArn`.
async fn create_snapshot(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    cluster_arn: &str,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/cluster-snapshot",
        Some(json!({"clusterArn": cluster_arn, "snapshotName": name})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating snapshot {name:?} must succeed, got {status} with {created}"
    );
    created["snapshot"]["snapshotArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the created snapshot carries its ARN"))
        .to_string()
}

/// A map of `count` distinct entries, each key and value inside its modelled length.
fn sized_map(count: usize) -> BTreeMap<String, String> {
    (0..count)
        .map(|index| (format!("key{index}"), format!("value{index}")))
        .collect()
}

/// A map of `count` distinct entries, each key AT the published key length and each value AT the
/// published value length — the largest map of that count a boundary-valid request can carry.
fn longest_entries_map(count: usize) -> BTreeMap<String, String> {
    (0..count)
        .map(|index| {
            let prefix = format!("{index:03}");
            let key = format!("{prefix}{}", "k".repeat(MAX_TAG_KEY_LEN - prefix.len()));
            (key, "v".repeat(MAX_TAG_VALUE_LEN))
        })
        .collect()
}

/// The `tags` maps the rows vary over: every one is boundary-valid (each key and value inside its
/// modelled length), so the only thing a handler has left to judge about them is the entry count.
fn tag_maps() -> Vec<(String, BTreeMap<String, String>)> {
    vec![
        ("no entries".to_string(), sized_map(0)),
        ("one entry".to_string(), sized_map(1)),
        ("a handful of entries".to_string(), sized_map(7)),
        (
            format!("entries up to the published maximum ({MAX_TAGS})"),
            sized_map(MAX_TAGS),
        ),
        (
            format!("one entry past the published maximum ({})", MAX_TAGS + 1),
            sized_map(MAX_TAGS + 1),
        ),
        (
            format!("well past the published maximum ({})", MAX_TAGS * 3),
            sized_map(MAX_TAGS * 3),
        ),
        (
            "one entry at the published key and value lengths".to_string(),
            longest_entries_map(1),
        ),
        (
            format!(
                "{} entries, each at the published key and value lengths",
                MAX_TAGS + 1
            ),
            longest_entries_map(MAX_TAGS + 1),
        ),
    ]
}

/// ARNs this store holds nothing under: well formed, so a refusal can only be about the resource
/// being absent.
fn absent_arns() -> Vec<(&'static str, String)> {
    vec![
        (
            "a cluster ARN in the signing region",
            format!("arn:aws:docdb-elastic:{REGION}:{ACCOUNT}:cluster/00000000-0000-0000-0000-000000000009"),
        ),
        (
            "a snapshot ARN in the signing region",
            format!("arn:aws:docdb-elastic:{REGION}:{ACCOUNT}:cluster-snapshot/00000000-0000-0000-0000-000000000009"),
        ),
        (
            "a cluster ARN in another region and account",
            "arn:aws:docdb-elastic:us-west-2:210987654321:cluster/11111111-2222-3333-4444-555555555555".to_string(),
        ),
    ]
}

/// Assert one response is the tagging surface's not-found and nothing else.
fn assert_tagging_not_found(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 404,
        "case {case:?}: a tagging write naming no resource is HTTP 404, got {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        TAGGING_NOT_FOUND_CODE,
        "case {case:?}: expected a {TAGGING_NOT_FOUND_CODE}, got {body}"
    );
    assert_eq!(
        message_of(body),
        TAGGING_NOT_FOUND_SENTENCE,
        "case {case:?}: expected {TAGGING_NOT_FOUND_SENTENCE:?}, got {body}"
    );
    assert!(
        body["resourceType"].is_null() && body["resourceId"].is_null(),
        "case {case:?}: the generic refusal names no resource, got {body}"
    );
}

#[tokio::test]
async fn tagging_an_absent_resource_is_the_tagging_not_found_whatever_the_map_carries() {
    let router = emulator();
    // A cluster and a snapshot DO exist, so every row below names a resource that is genuinely
    // absent from a store that is not empty.
    let present = create_cluster(&router, "the present cluster", "tagsize-present").await;
    create_snapshot(
        &router,
        "the present snapshot",
        "tagsize-present-snapshot",
        &present,
    )
    .await;

    for (which, absent) in absent_arns() {
        for (map_case, tags) in tag_maps() {
            let case = format!("{map_case} / {which}");
            let (status, body) = tag_resource(&router, &absent, &tags).await;
            assert_tagging_not_found(&case, status, &body);

            // The refused write persisted nothing: the ARN still holds no resource at all.
            let (status, body) = list_tags(&router, &absent).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a refused write must persist nothing, got {status} with {body}"
            );
        }

        // The removal is the same surface: it, too, answers one refusal for an ARN that resolves
        // to nothing, whichever keys it names (`tagKeys` is modelled at most MAX_TAGS long, so
        // the published maximum is the largest list a boundary-valid request carries).
        for count in [1, 7, MAX_TAGS] {
            let keys: Vec<String> = sized_map(count).into_keys().collect();
            let case = format!("the removal of {count} keys / {which}");
            let (status, body) = untag_resource(&router, &absent, &keys).await;
            assert_tagging_not_found(&case, status, &body);
        }
    }
}

#[tokio::test]
async fn the_size_of_the_map_is_still_judged_once_the_resource_is_there() {
    // The other side of the rule: the published entry maximum is reached as soon as the resource
    // resolves, so the SAME maps the rows above carried are refused 400 ValidationException
    // against a resource that exists once they are past it, and stored when they are not — which
    // is what makes the 404s an answer about the resource and not a bound this service stopped
    // judging.
    let router = emulator();

    for (index, (map_case, tags)) in tag_maps().into_iter().enumerate() {
        // Each row writes onto resources of its own, carrying no tags yet, so the count a row
        // writes is the count the resource would end up carrying.
        let cluster_arn = create_cluster(
            &router,
            &map_case,
            &format!("tagsize-cluster-{index}"),
        )
        .await;
        let snapshot_arn = create_snapshot(
            &router,
            &map_case,
            &format!("tagsize-snapshot-{index}"),
            &cluster_arn,
        )
        .await;

        for (kind, arn) in [("a cluster", &cluster_arn), ("a snapshot", &snapshot_arn)] {
            let case = format!("{map_case} / {kind} that exists");
            let (status, body) = tag_resource(&router, arn, &tags).await;
            if tags.len() <= MAX_TAGS {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a map within the published maximum is stored, got {status} \
                     with {body}"
                );
                let stored = persisted_tags(&router, &case, arn).await;
                assert_eq!(
                    stored, tags,
                    "case {case:?}: expected the written map read back, got {} entries",
                    stored.len()
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a map past the published maximum is HTTP 400, got {status} \
                     with {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "ValidationException",
                    "case {case:?}: expected a ValidationException, got {body}"
                );
                assert_eq!(
                    message_of(&body),
                    TOO_MANY_TAGS_SENTENCE,
                    "case {case:?}: expected {TOO_MANY_TAGS_SENTENCE:?}, got {body}"
                );
                let stored = persisted_tags(&router, &case, arn).await;
                assert!(
                    stored.is_empty(),
                    "case {case:?}: the refused write must persist nothing, got {stored:?}"
                );
            }
        }
    }
}
