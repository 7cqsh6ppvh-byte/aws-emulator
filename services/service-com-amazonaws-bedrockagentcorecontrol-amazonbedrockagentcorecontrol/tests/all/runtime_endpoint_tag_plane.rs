// SPDX-License-Identifier: CC0-1.0

//! The TAG PLANE reached through an ARN that NESTS a sub-resource under its parent —
//! an agent runtime's endpoint — driven end to end over the wire path (a `restJson1`
//! request through the multi-service router into the mounted service), so what is
//! asserted is what a client sees.
//!
//! THE RULE UNDER TEST: the resource part of a `resourceArn` is the PATH it carries —
//! one `<type>/<id>` pair followed by any number of sub-resource pairs
//! (`TaggableResourcesArn`'s pattern `([a-z-]+/[^/]+)(?:/[a-z-]+/[^/]+)*`,
//! `smithy_query(query="operation",operation="ListTagsForResource")`) — so an ARN that
//! nests a sub-resource addresses THAT sub-resource and every tag operation is served
//! against the tag map the sub-resource's own record holds: a read reports it, a write
//! merges into it, an untag removes from it, and the parent's map and every sibling's
//! are left exactly as they were. A path of this form naming no resource this account
//! holds is the 404 this plane answers, carrying the error code `NotFoundException`.
//!
//! The endpoint the SERVICE establishes inside `CreateAgentRuntime` carries the tag set
//! that create carried, as its own from then on: a later tag write against the runtime's
//! ARN is served against the runtime's map and leaves the endpoint's snapshot alone, and
//! an endpoint created afterwards carries only the tags its own create named.
//!
//! The tables span what the rule generalises over: WHICH endpoint is addressed (the
//! service-managed one and caller-created ones), the shape of the tag set a row starts
//! from and writes (empty, several pairs, an empty value, the longest key and value the
//! model admits, the whole character class the pattern allows), the OPERATION asked (all
//! three, so each answer is the plane's and not one handler's), the tag set the runtime
//! was CREATED with (absent, empty, one pair, three pairs) and the ways a nested path
//! can name nothing (an endpoint name no endpoint carries, a runtime this account does
//! not hold, an endpoint just deleted, a runtime whose deletion is under way, and a
//! sub-resource type this service publishes no resource under).

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::state;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The Region every row signs for.
const REGION: &str = "us-east-1";

/// The access key id every row signs with: the account's own published credential.
const KEY_ID: &str = "AKIDEXAMPLE";

/// A role ARN inside `RoleArn`'s pattern `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AgentRole";

/// The endpoint this service establishes for every agent runtime, which
/// `CreateAgentRuntime` itself publishes an ARN for.
const MANAGED_ENDPOINT: &str = "DEFAULT";

/// How every tag operation words a `resourceArn` it resolves no resource of this account
/// for.
const RESOURCE_MISSING: &str = "Resource was not found";

/// The error code this service's tag plane answers for a resource it resolves nothing for.
/// The model declares `ResourceNotFoundException` for the three operations
/// (`smithy_query(query="operation",operation="ListTagsForResource,TagResource,\
/// UntagResource")`) and no shape of this name at all; the code a client matches on is the
/// one this plane is served with, which is what the rows below assert.
const NOT_FOUND_CODE: &str = "NotFoundException";

/// `TagKey`'s published ceiling, `len 1..128`
/// (`smithy_query(query="shape",shape="TagKey")`).
const MAX_TAG_KEY_LEN: usize = 128;

/// `TagValue`'s published ceiling, `len 0..256`
/// (`smithy_query(query="shape",shape="TagValue")`).
const MAX_TAG_VALUE_LEN: usize = 256;

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={KEY_ID}/20260101/{REGION}/bedrock-agentcore/aws4_request, \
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

/// Percent-encode every byte a URI component may not carry literally, leaving the
/// unreserved set (RFC 3986 `ALPHA / DIGIT / "-" / "." / "_" / "~"`) alone.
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
/// non-greedy `@httpLabel` — which is what carries a NESTED ARN's own slashes through the
/// route (`smithy_query(query="operation",operation="TagResource")`).
fn tags_uri(arn: &str) -> String {
    format!("/tags/{}", percent_encoded(arn))
}

/// `TagResource`: `POST /tags/{resourceArn}` carrying the tag map.
async fn tag(
    router: &MultiServiceRouter,
    arn: &str,
    tags: &BTreeMap<String, String>,
) -> (u16, Value) {
    let mut body = Map::new();
    body.insert(
        "tags".to_string(),
        Value::Object(
            tags.iter()
                .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                .collect(),
        ),
    );
    send(router, "POST", &tags_uri(arn), Some(&Value::Object(body))).await
}

/// `ListTagsForResource`: `GET /tags/{resourceArn}`.
async fn list_tags(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    send(router, "GET", &tags_uri(arn), None).await
}

/// `UntagResource`: `DELETE /tags/{resourceArn}?tagKeys=…`, the keys on the query string.
async fn untag(router: &MultiServiceRouter, arn: &str, keys: &[&str]) -> (u16, Value) {
    let query = keys
        .iter()
        .map(|key| format!("tagKeys={}", percent_encoded(key)))
        .collect::<Vec<_>>()
        .join("&");
    send(
        router,
        "DELETE",
        &format!("{}?{query}", tags_uri(arn)),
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

/// The `tags` member of a `ListTagsForResource` answer, as a map a test compares.
fn reported_tags(body: &Value) -> BTreeMap<String, String> {
    body.get("tags")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tags_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// A container artifact whose URI satisfies `RuntimeContainerUri`'s ECR pattern.
fn container_artifact() -> Value {
    json!({"containerConfiguration": {
        "containerUri": "public.ecr.aws/agentcore/demo:v1"
    }})
}

/// Create one agent runtime, carrying `tags` when the row names a set, and answer its
/// `agentRuntimeId` and `agentRuntimeArn`.
async fn create_runtime(
    router: &MultiServiceRouter,
    name: &str,
    tags: Option<&BTreeMap<String, String>>,
) -> (String, String) {
    let mut body = Map::new();
    body.insert(
        "agentRuntimeName".to_string(),
        Value::String(name.to_string()),
    );
    body.insert("agentRuntimeArtifact".to_string(), container_artifact());
    body.insert("roleArn".to_string(), Value::String(ROLE_ARN.to_string()));
    if let Some(tags) = tags {
        body.insert(
            "tags".to_string(),
            Value::Object(
                tags.iter()
                    .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                    .collect(),
            ),
        );
    }
    let (status, created) = send(router, "PUT", "/runtimes/", Some(&Value::Object(body))).await;
    assert_eq!(
        status, 202,
        "setup: the agent runtime {name:?} a tag case addresses is created, got {status} \
         ({created})"
    );
    (
        text(&created, "agentRuntimeId"),
        text(&created, "agentRuntimeArn"),
    )
}

/// `CreateAgentRuntimeEndpoint`: `PUT /runtimes/{agentRuntimeId}/runtime-endpoints/`,
/// carrying the endpoint's own tag set when the row names one.
async fn create_endpoint(
    router: &MultiServiceRouter,
    runtime_id: &str,
    name: &str,
    tags: Option<&BTreeMap<String, String>>,
) {
    let mut body = Map::new();
    body.insert("name".to_string(), Value::String(name.to_string()));
    if let Some(tags) = tags {
        body.insert(
            "tags".to_string(),
            Value::Object(
                tags.iter()
                    .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                    .collect(),
            ),
        );
    }
    let (status, created) = send(
        router,
        "PUT",
        &format!("/runtimes/{runtime_id}/runtime-endpoints/"),
        Some(&Value::Object(body)),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the endpoint {name:?} a tag case addresses is created, got {status} ({created})"
    );
}

/// Every endpoint of `runtime_id` as `ListAgentRuntimeEndpoints` reports it: the name it
/// is addressed by, mapped to the `agentRuntimeEndpointArn` the SERVICE hands back — the
/// value a client puts in a tag request.
async fn published_endpoint_arns(
    router: &MultiServiceRouter,
    runtime_id: &str,
) -> BTreeMap<String, String> {
    let (status, listed) = send(
        router,
        "POST",
        &format!("/runtimes/{runtime_id}/runtime-endpoints/"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the endpoints of {runtime_id} are listed, got {status} ({listed})"
    );
    listed
        .get("runtimeEndpoints")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    (
                        text(entry, "name"),
                        text(entry, "agentRuntimeEndpointArn"),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The ARN of ONE endpoint of `runtime_id`, as the listing published it.
async fn endpoint_arn(router: &MultiServiceRouter, runtime_id: &str, name: &str) -> String {
    let published = published_endpoint_arns(router, runtime_id).await;
    published
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("setup: the listing publishes an ARN for {name:?}: {published:?}"))
}

/// What one row of the round-trip table addresses: an endpoint of the runtime, the tag set
/// its own create left it holding, the set a write merges in and the keys an untag removes.
struct EndpointRow {
    case: &'static str,
    endpoint: &'static str,
    /// `None` for the endpoint the SERVICE establishes, which no caller creates.
    created_with: Option<BTreeMap<String, String>>,
    initial: BTreeMap<String, String>,
    written: BTreeMap<String, String>,
    removed: Vec<String>,
}

/// RULE: every tag operation addressed by an endpoint's own ARN is served against the tag
/// map that endpoint's record carries — the read reports it, the write merges into it and
/// the untag removes from it — whichever endpoint of the runtime is addressed and whatever
/// the tag set looks like.
#[tokio::test]
async fn tags_round_trip_on_a_nested_runtime_endpoint_arn() {
    let router = router();
    let runtime_tags = tags_of(&[("env", "dev")]);
    let (runtime_id, runtime_arn) =
        create_runtime(&router, "nested_tag_runtime", Some(&runtime_tags)).await;

    let longest_key = format!("k{}", "K".repeat(MAX_TAG_KEY_LEN - 1));
    let longest_value = "v".repeat(MAX_TAG_VALUE_LEN);
    let class_key = "path/like:key=1+2@x-y.z";
    let rows = vec![
        EndpointRow {
            case: "the service-managed endpoint, holding the runtime's create-time tags",
            endpoint: MANAGED_ENDPOINT,
            created_with: None,
            initial: runtime_tags.clone(),
            written: tags_of(&[("env", "prod"), ("team", "core")]),
            removed: vec!["env".to_string()],
        },
        EndpointRow {
            case: "a caller-created endpoint that carried no tag of its own",
            endpoint: "plain_endpoint",
            created_with: None,
            initial: BTreeMap::new(),
            written: tags_of(&[("team", "agents"), ("environment", "prod")]),
            removed: vec!["team".to_string()],
        },
        EndpointRow {
            case: "a caller-created endpoint with three pairs, one replaced by the write",
            endpoint: "tagged_endpoint",
            created_with: Some(tags_of(&[("a", "1"), ("b", "2"), ("c", "3")])),
            initial: tags_of(&[("a", "1"), ("b", "2"), ("c", "3")]),
            written: tags_of(&[("b", "two")]),
            removed: vec!["c".to_string()],
        },
        EndpointRow {
            case: "the longest key and value the model admits, and a write with an empty value",
            endpoint: "bounded_endpoint",
            created_with: Some(BTreeMap::from([(
                longest_key.clone(),
                longest_value.clone(),
            )])),
            initial: BTreeMap::from([(longest_key.clone(), longest_value.clone())]),
            written: tags_of(&[("placeholder", "")]),
            removed: vec![longest_key.clone()],
        },
        EndpointRow {
            case: "the character class the tag pattern allows",
            endpoint: "class_endpoint",
            created_with: Some(tags_of(&[(
                class_key,
                "a value with spaces . _ : / = + @ -",
            )])),
            initial: tags_of(&[(class_key, "a value with spaces . _ : / = + @ -")]),
            written: tags_of(&[("second.key", "v")]),
            removed: vec![class_key.to_string()],
        },
    ];

    // Every endpoint a row addresses, created before any tag call, so a row's write can be
    // shown to leave the endpoints beside it alone.
    for row in &rows {
        if row.endpoint != MANAGED_ENDPOINT {
            create_endpoint(&router, &runtime_id, row.endpoint, row.created_with.as_ref()).await;
        }
    }

    let mut expected: BTreeMap<&str, BTreeMap<String, String>> = BTreeMap::new();
    for row in &rows {
        let case = row.case;
        let arn = endpoint_arn(&router, &runtime_id, row.endpoint).await;

        let (status, answer) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, row.initial.clone()),
            "case {case:?}: expected HTTP 200 reporting {:?} for {arn}, got {status} ({answer})",
            row.initial
        );

        let (status, answer) = tag(&router, &arn, &row.written).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected the write on {arn} served 204, got {status} ({answer})"
        );

        let mut merged = row.initial.clone();
        merged.extend(row.written.clone());
        let (status, answer) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, merged.clone()),
            "case {case:?}: expected the merged set {merged:?}, got {status} ({answer})"
        );

        let keys: Vec<&str> = row.removed.iter().map(String::as_str).collect();
        let (status, answer) = untag(&router, &arn, &keys).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected the untag of {keys:?} served 204, got {status} ({answer})"
        );

        let mut remaining = merged;
        for key in &row.removed {
            remaining.remove(key);
        }
        let (status, answer) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, remaining.clone()),
            "case {case:?}: expected {remaining:?} once {keys:?} were removed, got {status} \
             ({answer})"
        );
        expected.insert(row.endpoint, remaining);
    }

    // Each endpoint still reports exactly what its own row left, so no row's write reached
    // another endpoint's map.
    for (endpoint, tags) in &expected {
        let arn = endpoint_arn(&router, &runtime_id, endpoint).await;
        let (status, answer) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, tags.clone()),
            "case {endpoint:?} after every row: expected {tags:?} untouched, got {status} \
             ({answer})"
        );
    }

    // The runtime's own tag set is what its create carried: no write against an endpoint's
    // ARN reached the parent's map.
    let (status, answer) = list_tags(&router, &runtime_arn).await;
    assert_eq!(
        (status, reported_tags(&answer)),
        (200, runtime_tags),
        "case \"the runtime's own tags after every endpoint write\": expected them untouched, \
         got {status} ({answer})"
    );
}

/// What one row of the snapshot table creates: the runtime's name and the tag set its
/// create carried (`None` for a create that named no `tags` member at all).
struct SnapshotRow {
    case: &'static str,
    runtime: &'static str,
    created_with: Option<BTreeMap<String, String>>,
}

/// RULE: the endpoint this service establishes inside `CreateAgentRuntime` carries the tag
/// set that create carried, as its OWN from then on — a later tag write against the
/// runtime's ARN is served against the runtime's map alone — and an endpoint created
/// afterwards carries only the tags its own create named.
#[tokio::test]
async fn the_managed_endpoint_holds_the_creates_tag_snapshot() {
    let router = router();

    let rows = vec![
        SnapshotRow {
            case: "a create that named no tags at all",
            runtime: "snapshot_none",
            created_with: None,
        },
        SnapshotRow {
            case: "a create that named an empty tag set",
            runtime: "snapshot_empty",
            created_with: Some(BTreeMap::new()),
        },
        SnapshotRow {
            case: "a create with one pair",
            runtime: "snapshot_one",
            created_with: Some(tags_of(&[("env", "dev")])),
        },
        SnapshotRow {
            case: "a create with three pairs, one with an empty value",
            runtime: "snapshot_three",
            created_with: Some(tags_of(&[("env", "dev"), ("team", "core"), ("owner", "")])),
        },
    ];

    for row in rows {
        let case = row.case;
        let at_create = row.created_with.clone().unwrap_or_default();
        let (runtime_id, runtime_arn) =
            create_runtime(&router, row.runtime, row.created_with.as_ref()).await;
        let managed = endpoint_arn(&router, &runtime_id, MANAGED_ENDPOINT).await;

        let (status, answer) = list_tags(&router, &managed).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, at_create.clone()),
            "case {case:?}: expected the managed endpoint to report the create's tags \
             {at_create:?}, got {status} ({answer})"
        );

        // The runtime's own tag set is rewritten afterwards: a merge that replaces a key,
        // adds one, and a removal.
        let (status, answer) = tag(
            &router,
            &runtime_arn,
            &tags_of(&[("env", "prod"), ("stage", "later")]),
        )
        .await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected the runtime's own tag write served 204, got {status} \
             ({answer})"
        );
        let (status, answer) = untag(&router, &runtime_arn, &["team"]).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected the runtime's own untag served 204, got {status} ({answer})"
        );

        let mut on_runtime = at_create.clone();
        on_runtime.extend(tags_of(&[("env", "prod"), ("stage", "later")]));
        on_runtime.remove("team");
        let (status, answer) = list_tags(&router, &runtime_arn).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, on_runtime),
            "case {case:?}: expected the runtime's own tags to carry the writes, got {status} \
             ({answer})"
        );

        let (status, answer) = list_tags(&router, &managed).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, at_create.clone()),
            "case {case:?}: expected the managed endpoint to still report {at_create:?} after \
             the runtime's own tag writes, got {status} ({answer})"
        );

        // An endpoint created now, with no tags of its own, inherits nothing.
        create_endpoint(&router, &runtime_id, "later_endpoint", None).await;
        let later = endpoint_arn(&router, &runtime_id, "later_endpoint").await;
        let (status, answer) = list_tags(&router, &later).await;
        assert_eq!(
            (status, reported_tags(&answer)),
            (200, BTreeMap::new()),
            "case {case:?}: expected an endpoint created later to report an empty tag set, got \
             {status} ({answer})"
        );
    }
}

/// RULE: a nested resource path naming no resource this account holds is the 404 this plane
/// answers (the error code `NotFoundException`), whichever of the three operations asked, and
/// nothing is written for it.
#[tokio::test]
async fn a_nested_path_naming_no_held_resource_is_the_served_404() {
    let router = router();
    let kept_tags = tags_of(&[("keep", "me")]);
    let (runtime_id, _) = create_runtime(&router, "absent_nested_runtime", Some(&kept_tags)).await;
    create_endpoint(&router, &runtime_id, "removed_endpoint", None).await;
    let removed = endpoint_arn(&router, &runtime_id, "removed_endpoint").await;
    let (status, answer) = send(
        &router,
        "DELETE",
        &format!("/runtimes/{runtime_id}/runtime-endpoints/removed_endpoint/"),
        None,
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the endpoint a row addresses after its delete is deleted, got {status} ({answer})"
    );

    // A runtime of its own, holding only the endpoint this service manages, so its delete
    // is accepted; the managed endpoint goes with the runtime.
    let (deleting_id, _) = create_runtime(&router, "deleting_nested_runtime", Some(&kept_tags)).await;
    let deleting_managed = endpoint_arn(&router, &deleting_id, MANAGED_ENDPOINT).await;
    let (status, answer) =
        send(&router, "DELETE", &format!("/runtimes/{deleting_id}/"), None).await;
    assert_eq!(
        status, 202,
        "setup: the runtime whose deletion a row addresses is deleted, got {status} ({answer})"
    );

    // (case, the ARN addressed) — each satisfies `TaggableResourcesArn`'s nested form.
    let absent: Vec<(&str, String)> = vec![
        (
            "an endpoint name this runtime does not hold",
            state::runtime_endpoint_arn(REGION, &runtime_id, "nothing_here"),
        ),
        (
            "an endpoint of a runtime this account does not hold",
            state::runtime_endpoint_arn(REGION, "absentRuntime-0123456789", MANAGED_ENDPOINT),
        ),
        ("an endpoint deleted a moment ago", removed),
        (
            "the managed endpoint of a runtime whose deletion is under way",
            deleting_managed,
        ),
        (
            // `TaggableResourcesArn` admits the path; this service publishes no resource
            // under it, so it names nothing rather than resolving to the runtime leading it.
            "a nested sub-resource type this service publishes nothing under",
            format!(
                "arn:aws:bedrock-agentcore:{REGION}:{}:runtime/{runtime_id}/runtime-version/1",
                ::engine::emulator_account_id()
            ),
        ),
        (
            "an endpoint ARN of another Region than the one signed for",
            state::runtime_endpoint_arn("eu-west-3", &runtime_id, MANAGED_ENDPOINT),
        ),
    ];

    for (case, arn) in absent {
        for (operation, (status, answer)) in [
            (
                "TagResource",
                tag(&router, &arn, &tags_of(&[("probe", "absent")])).await,
            ),
            ("ListTagsForResource", list_tags(&router, &arn).await),
            ("UntagResource", untag(&router, &arn, &["probe"]).await),
        ] {
            assert_eq!(
                (status, error_code(&answer).as_str(), text(&answer, "message")),
                (404, NOT_FOUND_CODE, RESOURCE_MISSING.to_string()),
                "case {case:?} ({operation}) on {arn}: expected HTTP 404 {NOT_FOUND_CODE} \
                 {RESOURCE_MISSING:?}, got {status} ({answer})"
            );
        }
    }

    // None of the refusals wrote anything: the endpoint this service manages for the
    // surviving runtime still reports that runtime's create-time snapshot.
    let managed = endpoint_arn(&router, &runtime_id, MANAGED_ENDPOINT).await;
    let (status, answer) = list_tags(&router, &managed).await;
    assert_eq!(
        (status, reported_tags(&answer)),
        (200, kept_tags),
        "case \"the managed endpoint after every refusal\": expected its tags untouched, got \
         {status} ({answer})"
    );
}
