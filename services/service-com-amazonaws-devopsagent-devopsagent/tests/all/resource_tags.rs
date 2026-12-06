// SPDX-License-Identifier: CC0-1.0

//! The tag plane of this service, end to end over the router the emulator serves:
//! `TagResource`, `ListTagsForResource` and `UntagResource` on
//! `/tags/{resourceArn}`, plus the tags a `CreateAgentSpace` carries.
//!
//! The rules these suites pin, each asserted over a SET of inputs rather than over
//! one recorded request:
//!
//! * a tag write adds or overwrites the keys it names in the addressed resource's
//!   stored tag set and leaves every other key alone, and a read of that resource
//!   reports exactly what was stored — through the tag plane and through the
//!   resource's own `GetAgentSpace`;
//! * a tag key in the namespace AWS reserves for its own system tags (`aws:`,
//!   whatever its case) cannot be written by a caller: every surface that takes
//!   caller-supplied tag keys refuses the whole request with HTTP 400
//!   `BadRequestException` and that class's fixed sentence, and stores nothing;
//! * a `resourceArn` that names no resource of this service is answered by the tag
//!   plane's own HTTP 404 `NotFoundException` with its fixed sentence, whichever of
//!   the three operations addressed it;
//! * one resource's tag set is bounded, and the write that would take it past the
//!   bound is refused with the modelled quota error.
//!
//! Every case drives the service through the same router the emulator serves, so
//! routes, status codes, the protocol envelope and the stored state are all
//! exercised.

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::MAX_TAGS_PER_RESOURCE;

/// A SigV4 credential scope naming this service's signing name (`aidevops`) and the
/// region these requests are served in. Signature verification is switched off for
/// these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The region the credential scope above names, which is the region an ARN these
/// tests build carries.
const REGION: &str = "us-west-2";

/// The error code the tag plane words a reserved tag key with. It is in no
/// operation's modelled error set, which is why it is written out here.
const RESERVED_KEY_CODE: &str = "BadRequestException";

/// The whole sentence that refusal carries: fixed text, with no variable part — it
/// names neither the key, nor the member, nor the resource. Written out here rather
/// than reused from the service so this suite pins the text itself.
const RESERVED_KEY_MESSAGE: &str =
    "Invalid tag key. Customers cannot set tag keys starting with aws: (case insensitive)";

/// The error code and the whole sentence the tag plane answers an ARN that names no
/// resource of this service with.
const NOT_FOUND_CODE: &str = "NotFoundException";
const NOT_FOUND_MESSAGE: &str = "Resource was not found";

/// The error code a write past the tags one resource carries answers with (the
/// modelled `ServiceQuotaExceededException`, HTTP 402), and its whole sentence.
const QUOTA_CODE: &str = "ServiceQuotaExceededException";
const QUOTA_STATUS: u16 = 402;

/// The published bounds of `TagKey` and `TagValue` (`@length(min: 1, max: 128)` and
/// `@length(min: 0, max: 256)`), from `smithy_query(query="shape",
/// shape="TagKey,TagValue")`.
const TAG_KEY_MAX_LEN: usize = 128;
const TAG_VALUE_MAX_LEN: usize = 256;

/// The account every request this emulator serves is signed for, which is the
/// account scope an ARN of this service names.
fn caller_account() -> &'static str {
    ::emulator_server::emulator_account_id()
}

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine),
    );
    router
}

/// Send one request and return its status and parsed body (`Value::Null` for an
/// empty body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an error response.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The unreserved characters of RFC 3986: every other byte of a URI component
/// travels percent-encoded.
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// A value as a URI component: every byte outside the unreserved set travels
/// percent-encoded, which is what an ARN's `:` and `/` and a tag key's punctuation
/// need in order to reach the server as one label or one query value.
fn percent_encoded(value: &str) -> String {
    utf8_percent_encode(value, UNRESERVED).to_string()
}

/// The ARN of one AgentSpace, in the form the model's `AgentSpaceArn` states
/// (`arn:aws:aidevops:<region>:<account>:agentspace/<agentSpaceId>`).
fn agent_space_arn(agent_space_id: &str) -> String {
    format!(
        "arn:aws:aidevops:{REGION}:{}:agentspace/{agent_space_id}",
        caller_account()
    )
}

/// The tag-plane route for one resource.
fn tags_uri(resource_arn: &str) -> String {
    format!("/tags/{}", percent_encoded(resource_arn))
}

/// The `UntagResource` route for one resource and the keys to remove, which travel
/// as repeated `tagKeys` query parameters.
fn untag_uri(resource_arn: &str, keys: &[&str]) -> String {
    let query: Vec<String> = keys
        .iter()
        .map(|key| format!("tagKeys={}", percent_encoded(key)))
        .collect();
    format!("{}?{}", tags_uri(resource_arn), query.join("&"))
}

/// Create an AgentSpace carrying `tags` and return its id.
async fn create_space(router: &MultiServiceRouter, name: &str, tags: &Value) -> String {
    let mut body = Map::new();
    body.insert("name".to_string(), json!(name));
    if !tags.as_object().expect("tags is an object").is_empty() {
        body.insert("tags".to_string(), tags.clone());
    }
    let (status, body) = call(
        router,
        "POST",
        "/v1/agentspaces",
        Some(Value::Object(body)),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateAgentSpace, got {status} ({body})"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// The tags `ListTagsForResource` reports for one resource, as a sorted map so two
/// tag sets compare independently of their iteration order.
async fn listed_tags(router: &MultiServiceRouter, case: &str, arn: &str) -> BTreeMap<String, String> {
    let (status, body) = call(router, "GET", &tags_uri(arn), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListTagsForResource, got {status} ({body})"
    );
    let tags = body["tags"]
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: no tags map in {body}"));
    tags.iter()
        .map(|(key, value)| {
            (
                key.clone(),
                value
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: tag {key:?} is not a string"))
                    .to_string(),
            )
        })
        .collect()
}

/// The tags `GetAgentSpace` reports for one AgentSpace: the same stored set, read
/// through the resource's own operation. An absent member is an empty set, which is
/// how a resource carrying no tags is reported there.
async fn space_tags(
    router: &MultiServiceRouter,
    case: &str,
    agent_space_id: &str,
) -> BTreeMap<String, String> {
    let (status, body) = call(
        router,
        "GET",
        &format!("/v1/agentspaces/{agent_space_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAgentSpace, got {status} ({body})"
    );
    match body["tags"].as_object() {
        Some(tags) => tags
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value.as_str().unwrap_or_default().to_string(),
                )
            })
            .collect(),
        None => BTreeMap::new(),
    }
}

/// A JSON object of tags as a sorted map, for comparing an expectation against what
/// a read reported.
fn expected_tags(tags: &Value) -> BTreeMap<String, String> {
    tags.as_object()
        .expect("expected tags is an object")
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                value.as_str().expect("tag value is a string").to_string(),
            )
        })
        .collect()
}

/// Assert one answer is an operation's empty success: HTTP 204, and an output
/// carrying no members (which the restJson1 envelope renders as an empty document).
fn assert_empty_success(case: &str, operation: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 204,
        "case {case:?}: expected 204 from {operation}, got {status} ({body})"
    );
    let no_members = match body {
        Value::Null => true,
        Value::Object(members) => members.is_empty(),
        _ => false,
    };
    assert!(
        no_members,
        "case {case:?}: {operation} answers an output with no members, got {body}"
    );
}

/// Assert one answer is the tag plane's reserved-key refusal: HTTP 400, the code
/// that class carries, and its whole sentence.
fn assert_reserved_key_refusal(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400 for a reserved tag key, got {status} ({body})"
    );
    assert_eq!(
        error_code(body),
        RESERVED_KEY_CODE,
        "case {case:?}: expected {RESERVED_KEY_CODE}, got {body}"
    );
    let actual = error_message(body);
    assert_eq!(
        actual, RESERVED_KEY_MESSAGE,
        "case {case:?}: expected the reserved-key sentence {RESERVED_KEY_MESSAGE:?}, got {actual:?}"
    );
}

/// Assert one answer is the tag plane's absent-resource answer: HTTP 404, the code
/// that class carries, and its whole sentence.
fn assert_tag_plane_not_found(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404 for an ARN naming no resource, got {status} ({body})"
    );
    assert_eq!(
        error_code(body),
        NOT_FOUND_CODE,
        "case {case:?}: expected {NOT_FOUND_CODE}, got {body}"
    );
    let actual = error_message(body);
    assert_eq!(
        actual, NOT_FOUND_MESSAGE,
        "case {case:?}: expected the tag plane's not-found sentence {NOT_FOUND_MESSAGE:?}, got {actual:?}"
    );
}

/// RULE: a tag write adds or overwrites the keys it names and leaves every other key
/// alone; a read of the resource reports exactly the stored set, through the tag
/// plane and through the resource's own operation.
///
/// The rows differ along what the rule generalises over: how many keys one request
/// carries, whether a key is new or already held, the character classes `TagKey` and
/// `TagValue` admit, each member's published maximum length, an empty value, an
/// empty request, and whether the keys arrived in one call or several.
#[tokio::test]
async fn tags_written_are_the_tags_every_read_reports() {
    let long_key = "k".repeat(TAG_KEY_MAX_LEN);
    let long_value = "v".repeat(TAG_VALUE_MAX_LEN);
    let cases: Vec<(&str, Value, Vec<Value>, Value)> = vec![
        (
            "one key onto an untagged resource",
            json!({}),
            vec![json!({"team": "devops"})],
            json!({"team": "devops"}),
        ),
        (
            "several keys in one call",
            json!({}),
            vec![json!({"team": "devops", "env": "test", "owner": "ops"})],
            json!({"team": "devops", "env": "test", "owner": "ops"}),
        ),
        (
            "overwrite the value of a key the resource holds",
            json!({"env": "test"}),
            vec![json!({"env": "prod"})],
            json!({"env": "prod"}),
        ),
        (
            "add beside the tags the create carried",
            json!({"env": "test"}),
            vec![json!({"owner": "ops"})],
            json!({"env": "test", "owner": "ops"}),
        ),
        (
            "a request naming no key changes nothing",
            json!({"env": "test"}),
            vec![json!({})],
            json!({"env": "test"}),
        ),
        (
            "an empty value is a value",
            json!({}),
            vec![json!({"marker": ""})],
            json!({"marker": ""}),
        ),
        (
            "the whole character class TagKey and TagValue admit",
            json!({}),
            vec![json!({"cost:center/2 =+-_.@": "vàl üe 1"})],
            json!({"cost:center/2 =+-_.@": "vàl üe 1"}),
        ),
        (
            "key at its maximum length, value at its maximum length",
            json!({}),
            vec![json!({long_key.clone(): long_value.clone()})],
            json!({long_key.clone(): long_value.clone()}),
        ),
        (
            "two calls accumulate",
            json!({}),
            vec![json!({"a": "1"}), json!({"b": "2"})],
            json!({"a": "1", "b": "2"}),
        ),
        (
            "a later call replaces only the key it names",
            json!({"a": "1", "b": "2"}),
            vec![json!({"a": "9"})],
            json!({"a": "9", "b": "2"}),
        ),
    ];

    let router = new_router();
    for (case, created_with, writes, expected) in cases {
        let space_id = create_space(&router, case, &created_with).await;
        let arn = agent_space_arn(&space_id);
        for write in &writes {
            let (status, body) = call(
                &router,
                "POST",
                &tags_uri(&arn),
                Some(json!({"tags": write})),
            )
            .await;
            assert_empty_success(case, "TagResource", status, &body);
        }
        let expected = expected_tags(&expected);
        let listed = listed_tags(&router, case, &arn).await;
        assert_eq!(
            listed, expected,
            "case {case:?}: ListTagsForResource reported {listed:?}, expected {expected:?}"
        );
        let through_the_resource = space_tags(&router, case, &space_id).await;
        assert_eq!(
            through_the_resource, expected,
            "case {case:?}: GetAgentSpace reported {through_the_resource:?}, expected {expected:?}"
        );
        // A read reports; it does not change what a later caller sees.
        let again = listed_tags(&router, case, &arn).await;
        assert_eq!(
            again, expected,
            "case {case:?}: a second ListTagsForResource reported {again:?}, expected {expected:?}"
        );
    }
}

/// RULE: a resource that carries no tags lists an empty tag set rather than being
/// reported absent.
#[tokio::test]
async fn an_untagged_resource_lists_an_empty_tag_set() {
    let router = new_router();
    let space_id = create_space(&router, "untagged", &json!({})).await;
    let listed = listed_tags(&router, "untagged", &agent_space_arn(&space_id)).await;
    assert!(
        listed.is_empty(),
        "case \"untagged\": expected an empty tag set, got {listed:?}"
    );
}

/// RULE: the ARN this service REPORTS for a resource is an ARN its tag plane
/// accepts back as input — one spelling of the resource type, so a client that takes
/// an agent-space ARN out of a response can tag the resource it names without
/// building the value itself.
///
/// The ARN here is not written by this test: it is read off the goal the created
/// space is seeded with (`ListGoals` reports `Goal$agentSpaceArn`), which is the only
/// place this service hands an agent-space ARN to a caller.
#[tokio::test]
async fn the_arn_this_service_reports_is_the_arn_its_tag_plane_resolves() {
    let router = new_router();
    let space_id = create_space(&router, "reported-arn", &json!({})).await;

    let (status, body) = call(
        &router,
        "POST",
        &format!("/backlog/agent-space/{space_id}/goals/list"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"reported-arn\": expected 200 from ListGoals, got {status} ({body})"
    );
    let reported = body["goals"][0]["agentSpaceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case \"reported-arn\": no agentSpaceArn in {body}"))
        .to_string();

    let (status, body) = call(
        &router,
        "POST",
        &tags_uri(&reported),
        Some(json!({"tags": {"via": "the reported arn"}})),
    )
    .await;
    assert_empty_success("reported-arn", "TagResource", status, &body);
    let listed = listed_tags(&router, "reported-arn", &reported).await;
    assert_eq!(
        listed.get("via").map(String::as_str),
        Some("the reported arn"),
        "case \"reported-arn\": tagging through the ARN the service reported ({reported}) stored {listed:?}"
    );
    // And the same resource is addressed either way: the id in the reported ARN is
    // the one the create returned, so a read through it reports the same tag.
    let through_the_resource = space_tags(&router, "reported-arn", &space_id).await;
    assert_eq!(
        through_the_resource, listed,
        "case \"reported-arn\": GetAgentSpace reported {through_the_resource:?}, the tag plane {listed:?}"
    );
}

/// RULE: a tag key in the namespace AWS reserves for its own system tags cannot be
/// written by a caller — every surface that takes caller-supplied tag keys refuses
/// the whole request and stores nothing.
///
/// The rows differ along what the rule generalises over: the case of the prefix, what
/// follows it, and the bare prefix itself.
#[tokio::test]
async fn a_reserved_tag_key_is_refused_on_every_surface_that_takes_one() {
    // Keys in the reserved namespace. Each satisfies `TagKey`'s own `@length` and
    // `@pattern`, so the refusal is the namespace rule rather than a modelled
    // constraint.
    let reserved = [
        "aws:origin",
        "AWS:ORIGIN",
        "Aws:cost-center",
        "aws:",
        "aws:a/b",
    ];

    let router = new_router();
    let baseline = json!({"env": "test"});
    let space_id = create_space(&router, "reserved-keys", &baseline).await;
    let arn = agent_space_arn(&space_id);
    let expected = expected_tags(&baseline);

    for key in reserved {
        // Refused on a tag write...
        let (status, body) = call(
            &router,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {key: "x"}})),
        )
        .await;
        assert_reserved_key_refusal(&format!("TagResource {key:?}"), status, &body);

        // ... refused on a tag write that also names an ordinary key, and the
        // ordinary key is not written either: the request is refused whole.
        let (status, body) = call(
            &router,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {key: "x", "ordinary": "y"}})),
        )
        .await;
        assert_reserved_key_refusal(&format!("TagResource {key:?} beside an ordinary key"), status, &body);

        // ... refused on a removal ...
        let (status, body) = call(&router, "DELETE", &untag_uri(&arn, &[key]), None).await;
        assert_reserved_key_refusal(&format!("UntagResource {key:?}"), status, &body);

        // ... and refused on the create that would carry it.
        let (status, body) = call(
            &router,
            "POST",
            "/v1/agentspaces",
            Some(json!({"name": "reserved-at-create", "tags": {key: "x"}})),
        )
        .await;
        assert_reserved_key_refusal(&format!("CreateAgentSpace {key:?}"), status, &body);

        // Nothing any of those calls carried reached the store.
        let listed = listed_tags(&router, &format!("after {key:?}"), &arn).await;
        assert_eq!(
            listed, expected,
            "case {key:?}: a refused request must store nothing; the resource now carries {listed:?}, expected {expected:?}"
        );
    }
}

/// RULE: the rule is about the reserved NAMESPACE, so a key that merely resembles it
/// is an ordinary tag key and is written like any other.
#[tokio::test]
async fn a_key_that_only_resembles_the_reserved_namespace_is_an_ordinary_key() {
    // Rows differ in where the prefix's text appears: without the colon, inside the
    // key, after another segment, and after a leading separator the charset admits.
    let ordinary = ["awsome", "aws", "my:aws:key", "AWSLOGS", "a:aws:b", " aws:x"];

    let router = new_router();
    let space_id = create_space(&router, "lookalike-keys", &json!({})).await;
    let arn = agent_space_arn(&space_id);

    for key in ordinary {
        let (status, body) = call(
            &router,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {key: "value"}})),
        )
        .await;
        assert_eq!(
            status, 204,
            "case {key:?}: expected 204 from TagResource, got {status} ({body})"
        );
        let listed = listed_tags(&router, key, &arn).await;
        assert_eq!(
            listed.get(key).map(String::as_str),
            Some("value"),
            "case {key:?}: expected the key to be stored, the resource carries {listed:?}"
        );

        let (status, body) = call(&router, "DELETE", &untag_uri(&arn, &[key]), None).await;
        assert_eq!(
            status, 204,
            "case {key:?}: expected 204 from UntagResource, got {status} ({body})"
        );
        let listed = listed_tags(&router, key, &arn).await;
        assert!(
            !listed.contains_key(key),
            "case {key:?}: expected the key to be removed, the resource carries {listed:?}"
        );
    }
}

/// RULE: a removal drops exactly the keys it names and leaves every other key alone;
/// a key the resource does not carry removes nothing and the call still succeeds.
///
/// The rows differ along what the rule generalises over: how many keys are named,
/// whether each is held or absent, and a request naming none at all.
#[tokio::test]
async fn a_removal_drops_exactly_the_keys_it_names() {
    let cases: Vec<(&str, Value, Vec<&str>, Value)> = vec![
        (
            "one of several",
            json!({"a": "1", "b": "2", "c": "3"}),
            vec!["b"],
            json!({"a": "1", "c": "3"}),
        ),
        (
            "several at once",
            json!({"a": "1", "b": "2", "c": "3"}),
            vec!["a", "c"],
            json!({"b": "2"}),
        ),
        (
            "every key the resource holds",
            json!({"a": "1", "b": "2"}),
            vec!["a", "b"],
            json!({}),
        ),
        (
            "a key the resource does not hold",
            json!({"a": "1"}),
            vec!["absent"],
            json!({"a": "1"}),
        ),
        (
            "a held key beside an absent one",
            json!({"a": "1", "b": "2"}),
            vec!["b", "absent"],
            json!({"a": "1"}),
        ),
        (
            "a key whose punctuation travels encoded",
            json!({"cost:center/2": "x", "keep": "y"}),
            vec!["cost:center/2"],
            json!({"keep": "y"}),
        ),
    ];

    let router = new_router();
    for (case, created_with, removed, expected) in cases {
        let space_id = create_space(&router, case, &created_with).await;
        let arn = agent_space_arn(&space_id);
        let (status, body) = call(&router, "DELETE", &untag_uri(&arn, &removed), None).await;
        assert_empty_success(case, "UntagResource", status, &body);
        let expected = expected_tags(&expected);
        let listed = listed_tags(&router, case, &arn).await;
        assert_eq!(
            listed, expected,
            "case {case:?}: after the removal the resource carries {listed:?}, expected {expected:?}"
        );
        // `@idempotent`: repeating the removal answers the same way and changes
        // nothing further.
        let (status, _) = call(&router, "DELETE", &untag_uri(&arn, &removed), None).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected 204 from a repeated UntagResource, got {status}"
        );
        let listed = listed_tags(&router, case, &arn).await;
        assert_eq!(
            listed, expected,
            "case {case:?}: the repeated removal changed the resource to {listed:?}"
        );
    }
}

/// RULE: a `resourceArn` that names no resource of this service is answered by the
/// tag plane's own absent-resource answer, whichever of its three operations was
/// addressed.
///
/// The rows differ along what the rule generalises over: a resource of this kind that
/// never existed, one that existed and was deleted, each of the other resource kinds
/// the modelled `resourceArn` admits, and another account's.
#[tokio::test]
async fn the_tag_plane_reports_an_arn_naming_no_resource_as_not_found() {
    let router = new_router();

    // A space that existed and was deleted: its ARN names nothing once it is gone.
    let deleted_id = create_space(&router, "deleted", &json!({"env": "test"})).await;
    let deleted_arn = agent_space_arn(&deleted_id);
    let (status, body) = call(
        &router,
        "DELETE",
        &format!("/v1/agentspaces/{deleted_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case \"deleted\": expected 204 from DeleteAgentSpace, got {status} ({body})"
    );

    let account = caller_account();
    let cases: Vec<(&str, String)> = vec![
        (
            "an agentspace that never existed",
            agent_space_arn("11111111-2222-3333-4444-555555555555"),
        ),
        ("an agentspace that was deleted", deleted_arn),
        (
            "a registered service",
            format!("arn:aws:aidevops:{REGION}:{account}:service/some-service"),
        ),
        (
            "a private connection",
            format!("arn:aws:aidevops:{REGION}:{account}:private-connection/conn-1"),
        ),
        (
            "another account's agentspace",
            format!("arn:aws:aidevops:{REGION}:210987654321:agentspace/11111111-2222-3333-4444-555555555555"),
        ),
    ];

    for (case, arn) in cases {
        let (status, body) = call(
            &router,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {"env": "test"}})),
        )
        .await;
        assert_tag_plane_not_found(&format!("TagResource on {case}"), status, &body);

        let (status, body) = call(&router, "GET", &tags_uri(&arn), None).await;
        assert_tag_plane_not_found(&format!("ListTagsForResource on {case}"), status, &body);

        let (status, body) = call(&router, "DELETE", &untag_uri(&arn, &["env"]), None).await;
        assert_tag_plane_not_found(&format!("UntagResource on {case}"), status, &body);
    }
}

/// RULE: a `resourceArn` that is not an ARN of this service at all fails the
/// modelled `@pattern` on that member, so it is refused by the boundary as this
/// service's `ValidationException` rather than reported absent.
#[tokio::test]
async fn a_resource_arn_outside_the_modelled_pattern_is_a_constraint_refusal() {
    // Rows differ in which part of the pattern fails: not an ARN, the wrong ARN
    // namespace, a resource type the pattern does not admit, and an account that is
    // not twelve digits.
    let account = caller_account();
    let cases: Vec<(&str, String)> = vec![
        ("not an ARN at all", "not-an-arn".to_string()),
        (
            "another service's namespace",
            format!("arn:aws:s3:{REGION}:{account}:agentspace/a"),
        ),
        (
            "a resource type the pattern does not admit",
            format!("arn:aws:aidevops:{REGION}:{account}:trigger/a"),
        ),
        (
            "an account that is not twelve digits",
            format!("arn:aws:aidevops:{REGION}:12345:agentspace/a"),
        ),
    ];

    let router = new_router();
    for (case, arn) in cases {
        let (status, body) = call(
            &router,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {"env": "test"}})),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for a resourceArn outside the modelled pattern, got {status} ({body})"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
    }
}

/// RULE: one resource's tag set is bounded; the write that would take it past the
/// bound is refused with the modelled quota error and stores nothing, while a write
/// that only overwrites keys the resource already carries is still accepted at the
/// bound.
#[tokio::test]
async fn one_resource_s_tag_set_is_bounded() {
    let router = new_router();
    let space_id = create_space(&router, "bounded", &json!({})).await;
    let arn = agent_space_arn(&space_id);

    // At the bound: one call carrying exactly as many keys as a resource may hold.
    let at_the_bound: Map<String, Value> = (0..MAX_TAGS_PER_RESOURCE)
        .map(|n| (format!("key-{n}"), json!("v")))
        .collect();
    let (status, body) = call(
        &router,
        "POST",
        &tags_uri(&arn),
        Some(json!({"tags": at_the_bound})),
    )
    .await;
    assert_eq!(
        status, 204,
        "case \"at the bound\": expected 204 for {MAX_TAGS_PER_RESOURCE} tags, got {status} ({body})"
    );
    let listed = listed_tags(&router, "at the bound", &arn).await;
    assert_eq!(
        listed.len(),
        MAX_TAGS_PER_RESOURCE,
        "case \"at the bound\": expected {MAX_TAGS_PER_RESOURCE} stored tags, got {}",
        listed.len()
    );

    // Overwriting keys the resource already carries adds none, so it is accepted at
    // the bound.
    let (status, body) = call(
        &router,
        "POST",
        &tags_uri(&arn),
        Some(json!({"tags": {"key-0": "overwritten"}})),
    )
    .await;
    assert_eq!(
        status, 204,
        "case \"overwrite at the bound\": expected 204, got {status} ({body})"
    );
    let listed = listed_tags(&router, "overwrite at the bound", &arn).await;
    assert_eq!(
        listed.get("key-0").map(String::as_str),
        Some("overwritten"),
        "case \"overwrite at the bound\": expected the overwrite to be stored, got {listed:?}"
    );

    // One key past the bound is refused, and the stored set is left as it was.
    let (status, body) = call(
        &router,
        "POST",
        &tags_uri(&arn),
        Some(json!({"tags": {"one-too-many": "v"}})),
    )
    .await;
    assert_eq!(
        status, QUOTA_STATUS,
        "case \"past the bound\": expected {QUOTA_STATUS}, got {status} ({body})"
    );
    assert_eq!(
        error_code(&body),
        QUOTA_CODE,
        "case \"past the bound\": expected {QUOTA_CODE}, got {body}"
    );
    let actual = error_message(&body);
    let expected = format!("A resource cannot carry more than {MAX_TAGS_PER_RESOURCE} tags.");
    assert_eq!(
        actual, expected,
        "case \"past the bound\": expected {expected:?}, got {actual:?}"
    );
    let listed = listed_tags(&router, "past the bound", &arn).await;
    assert_eq!(
        listed.len(),
        MAX_TAGS_PER_RESOURCE,
        "case \"past the bound\": a refused write must store nothing, the resource carries {}",
        listed.len()
    );
    assert!(
        !listed.contains_key("one-too-many"),
        "case \"past the bound\": the refused key was stored: {listed:?}"
    );

    // The same bound holds on the create that carries the tags, which is the other
    // surface a caller supplies them on.
    let past_the_bound: Map<String, Value> = (0..=MAX_TAGS_PER_RESOURCE)
        .map(|n| (format!("key-{n}"), json!("v")))
        .collect();
    let (status, body) = call(
        &router,
        "POST",
        "/v1/agentspaces",
        Some(json!({"name": "too-many-tags-at-create", "tags": past_the_bound})),
    )
    .await;
    assert_eq!(
        status, QUOTA_STATUS,
        "case \"past the bound at create\": expected {QUOTA_STATUS}, got {status} ({body})"
    );
    assert_eq!(
        error_code(&body),
        QUOTA_CODE,
        "case \"past the bound at create\": expected {QUOTA_CODE}, got {body}"
    );
}
