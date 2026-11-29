// SPDX-License-Identifier: CC0-1.0

//! The TAG PLANE of this control plane addressed through a MEMORY ARN
//! (`arn:aws:bedrock-agentcore:{region}:{account}:memory/{memoryId}`), driven end to end
//! over the wire path (a `restJson1` request through the multi-service router into the
//! mounted service), so what is asserted is what a client sees.
//!
//! THE RULE UNDER TEST: a memory is a resource this plane tags like any other taggable
//! family — `ListTagsForResource` answers HTTP 200 with the tag set the memory's own
//! record carries (the set `CreateMemory.tags` persisted, plus whatever this plane has
//! written since), `TagResource` merges the submitted keys into that set and answers the
//! modelled 204 carrying no member, and `UntagResource` removes exactly the keys it names
//! and answers 204 too. The ARN is resolved to a memory this account holds in the Region
//! signed for first, so a memory ARN naming no such memory — including one whose deletion
//! this service has already accepted — is the 404 this plane is served with (the error code
//! `NotFoundException`), and the tag set of one resource is never the tag set of another.
//!
//! The tables span what the rule generalises over: the SHAPE and SIZE of the tag set (no
//! tag at all, several pairs, an empty value, the longest key and value the model admits,
//! the whole character class the pattern allows, and the ceiling `TagsMap` publishes), the
//! OPERATION asked (all three, so each answer is the plane's and not one handler's), and
//! the way an ARN can name no memory (never created, another Region, another account,
//! another id suffix, and a memory on its way out).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::state;

// The pieces of the request harness that are this crate's and not this plane's: the
// router over one shared engine, how a request is signed, how a response's code, text and
// empty output are read. One copy, shared with the suites already using it, so no suite
// keeps its own idea of them.
use super::harness::{authorization, carries_no_member, error_code, router, text, REGION};

/// How every tag operation words a `resourceArn` of a taggable type that names no
/// resource this account holds (`crate::state::tagged_resource_not_found`).
const RESOURCE_MISSING: &str = "Resource was not found";

/// The error code this service's tag plane is served with for an ARN it resolves no
/// resource for. The model declares `ResourceNotFoundException` for all three operations
/// (`smithy_query(query="operation",operation="ListTagsForResource")`) and no shape of this
/// name at all; what a client branches on is the code the service answers, which is what the
/// rows below assert.
const NOT_FOUND_CODE: &str = "NotFoundException";

/// `TagKey`'s published ceiling, `len 1..128`
/// (`smithy_query(query="shape",shape="TagKey")`).
const MAX_TAG_KEY_LEN: usize = 128;

/// `TagValue`'s published ceiling, `len 0..256`
/// (`smithy_query(query="shape",shape="TagValue")`).
const MAX_TAG_VALUE_LEN: usize = 256;

/// How many tags one resource holds at most: `TagsMap`'s own ceiling, `len 0..50`
/// (`smithy_query(query="shape",shape="TagsMap")`), which bounds both the map a create
/// carries and the set a resource ends up holding.
const MAX_TAGS_PER_RESOURCE: usize = 50;

/// `eventExpiryDuration` is `@required` on `CreateMemory` and ranges 3..365
/// (`smithy_query(query="operation",operation="CreateMemory")`); the rule under test does
/// not depend on it, so every row carries the same value.
const EVENT_EXPIRY_DAYS: i64 = 30;

/// How long a row waits for a condition the clock owes before giving up: generous, because
/// what is waited for is the condition and not a span.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a row waits between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

fn send_body(body: Option<&Value>) -> Bytes {
    body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    })
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request
        .body(send_body(body))
        .expect("a well-formed request");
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
/// non-greedy `@httpLabel`.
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
    body.insert("tags".to_string(), tag_object(tags));
    send(router, "POST", &tags_uri(arn), Some(&Value::Object(body))).await
}

/// `ListTagsForResource`: `GET /tags/{resourceArn}`.
async fn list_tags(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    send(router, "GET", &tags_uri(arn), None).await
}

/// `UntagResource`: `DELETE /tags/{resourceArn}?tagKeys=…`, the keys on the query string.
async fn untag(router: &MultiServiceRouter, arn: &str, keys: &[String]) -> (u16, Value) {
    let query = keys
        .iter()
        .map(|key| format!("tagKeys={}", percent_encoded(key)))
        .collect::<Vec<_>>()
        .join("&");
    send(router, "DELETE", &format!("{}?{query}", tags_uri(arn)), None).await
}

/// A tag map as a JSON object, for a request body.
fn tag_object(tags: &BTreeMap<String, String>) -> Value {
    Value::Object(
        tags.iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// The `tags` member of a `ListTagsForResource` answer, as a map a test compares.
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

fn tags_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// `CreateMemory`: `POST /memories/create` carrying `tags`, which answers 202 with the
/// memory it minted. The id and the ARN it reported are what the rows address.
async fn create_memory(
    router: &MultiServiceRouter,
    name: &str,
    tags: &BTreeMap<String, String>,
) -> (String, String) {
    let (status, created) = send(
        router,
        "POST",
        "/memories/create",
        Some(&json!({
            "name": name,
            "eventExpiryDuration": EVENT_EXPIRY_DAYS,
            "tags": tag_object(tags),
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the memory a tag case addresses is created, got {status} ({created})"
    );
    (
        text(&created["memory"], "id"),
        text(&created["memory"], "arn"),
    )
}

/// `DeleteMemory`: `DELETE /memories/{memoryId}/delete`.
async fn delete_memory(router: &MultiServiceRouter, memory_id: &str) -> (u16, Value) {
    send(
        router,
        "DELETE",
        &format!("/memories/{memory_id}/delete"),
        None,
    )
    .await
}

/// `GetMemory`: `GET /memories/{memoryId}/details`.
async fn get_memory(router: &MultiServiceRouter, memory_id: &str) -> (u16, Value) {
    send(
        router,
        "GET",
        &format!("/memories/{memory_id}/details"),
        None,
    )
    .await
}

/// `CreateAgentRuntime`, for the row that proves one family's tag set is not another's.
async fn create_runtime(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = send(
        router,
        "PUT",
        "/runtimes/",
        Some(&json!({
            "agentRuntimeName": name,
            "agentRuntimeArtifact": {"containerConfiguration": {
                "containerUri": "public.ecr.aws/agentcore/demo:v1"
            }},
            "roleArn": "arn:aws:iam::000000000000:role/AgentRole",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the agent runtime a tag case addresses is created, got {status} ({created})"
    );
    text(&created, "agentRuntimeArn")
}

/// Look again until the memory `memory_id` names is gone — the removal an accepted
/// deletion owes is driven by the clock, so the row waits for the CONDITION rather than
/// for a span of its own choosing.
async fn await_removed(router: &MultiServiceRouter, case: &str, memory_id: &str) {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, body) = get_memory(router, memory_id).await;
        if status == 404 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deleted memory was never removed, last answer {status} ({body})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A tag set of `count` distinct pairs, for the row that probes the published ceiling.
fn tag_set_of(count: usize) -> BTreeMap<String, String> {
    (0..count)
        .map(|index| (format!("key{index:02}"), format!("value{index:02}")))
        .collect()
}

/// One row of the round-trip table: the memory it creates and the three tag sets the
/// rule is driven with — what `CreateMemory` persists, what `TagResource` then writes,
/// and which keys `UntagResource` removes.
struct RoundTrip {
    case: &'static str,
    name: &'static str,
    created: BTreeMap<String, String>,
    written: BTreeMap<String, String>,
    removed: Vec<String>,
}

/// RULE: the tag set a memory carries is the one its own record holds — what
/// `CreateMemory.tags` persisted is reported by `ListTagsForResource`, a `TagResource`
/// merges its keys into that set (a key already held takes the submitted value, a key the
/// request does not name is left alone), and an `UntagResource` removes exactly the keys
/// it names — whatever the tag set looks like and however large it is.
#[tokio::test]
async fn a_memorys_tag_set_round_trips_through_the_tag_plane() {
    let router = router();

    let longest_key = format!("k{}", "K".repeat(MAX_TAG_KEY_LEN - 1));
    let longest_value = "v".repeat(MAX_TAG_VALUE_LEN);

    // Each row differs along the shape and the size of the tag set, which is what the rule
    // generalises over.
    let rows: Vec<RoundTrip> = vec![
        RoundTrip {
            case: "no tag at create, two written afterwards",
            name: "untaggedAtCreate",
            created: BTreeMap::new(),
            written: tags_of(&[("team", "agents"), ("environment", "prod")]),
            removed: vec!["environment".to_string()],
        },
        RoundTrip {
            case: "two pairs at create, one replaced and one added",
            name: "twoPairsAtCreate",
            created: tags_of(&[("team", "agents"), ("environment", "dev")]),
            written: tags_of(&[("environment", "prod"), ("owner", "memory-team")]),
            removed: vec!["team".to_string()],
        },
        RoundTrip {
            case: "a tag whose value is empty",
            name: "emptyValueTag",
            created: tags_of(&[("placeholder", "")]),
            written: tags_of(&[("alsoEmpty", "")]),
            removed: vec!["placeholder".to_string()],
        },
        RoundTrip {
            case: "the longest key and value the model admits",
            name: "longestKeyAndValue",
            created: BTreeMap::from([(longest_key.clone(), longest_value)]),
            written: BTreeMap::from([(longest_key.clone(), String::new())]),
            removed: vec![longest_key],
        },
        RoundTrip {
            case: "the character class the pattern allows",
            name: "characterClassTags",
            created: tags_of(&[("path/like:key=1+2@x-y.z", "a value with spaces . _ : / = + @ -")]),
            written: tags_of(&[("second.key_1", "Another Value")]),
            removed: vec!["path/like:key=1+2@x-y.z".to_string()],
        },
        RoundTrip {
            case: "the tag set at the published ceiling, a held key replaced",
            name: "tagSetAtTheCeiling",
            created: tag_set_of(MAX_TAGS_PER_RESOURCE),
            written: tags_of(&[("key00", "replaced while full")]),
            removed: vec!["key01".to_string()],
        },
    ];

    for RoundTrip {
        case,
        name,
        created,
        written,
        removed,
    } in rows
    {
        let (_, arn) = create_memory(&router, name, &created).await;

        // What the create persisted is what the plane reports, before anything else wrote.
        let (status, reported) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&reported)),
            (200, created.clone()),
            "case {case:?}: expected the create-time tag set back, got {status} ({reported})"
        );

        let (status, answer) = tag(&router, &arn, &written).await;
        assert_eq!(
            (status, carries_no_member(&answer)),
            (204, true),
            "case {case:?}: expected HTTP 204 with no member from TagResource, got {status} \
             ({answer})"
        );

        let mut expected = created.clone();
        expected.extend(written.clone());
        let (status, merged) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&merged)),
            (200, expected.clone()),
            "case {case:?}: expected the merged tag set, got {status} ({merged})"
        );

        // The keys the untag names go, and nothing else does; a key the memory does not
        // carry removes nothing, and the operation is idempotent.
        let mut named = removed.clone();
        named.push("neverWritten".to_string());
        let (status, answer) = untag(&router, &arn, &named).await;
        assert_eq!(
            (status, carries_no_member(&answer)),
            (204, true),
            "case {case:?}: expected HTTP 204 with no member from UntagResource, got {status} \
             ({answer})"
        );
        for key in &removed {
            expected.remove(key);
        }
        let (status, remaining) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&remaining)),
            (200, expected.clone()),
            "case {case:?}: expected only the named keys removed, got {status} ({remaining})"
        );

        let (status, answer) = untag(&router, &arn, &named).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected a repeated UntagResource to be accepted, got {status} \
             ({answer})"
        );
        let (status, unchanged) = list_tags(&router, &arn).await;
        assert_eq!(
            (status, reported_tags(&unchanged)),
            (200, expected),
            "case {case:?}: expected the repeat to change nothing, got {status} ({unchanged})"
        );
    }
}

/// RULE: a memory ARN that names no memory this account holds in the Region signed for is
/// the 404 this plane serves, whichever of the three operations asked, and nothing it
/// touches is written.
#[tokio::test]
async fn a_memory_arn_naming_no_held_memory_is_not_found() {
    let router = router();
    let held_tags = tags_of(&[("keep", "me")]);
    let (held_id, held_arn) = create_memory(&router, "heldMemory", &held_tags).await;
    let stored_name = held_id
        .rsplit_once('-')
        .map(|(name, _)| name.to_string())
        .unwrap_or_default();

    // (case, the ARN addressed) — each carries the memory resource type and satisfies
    // `TaggableResourcesArn`, so every answer below is the handler's and not the
    // boundary's.
    let absent: Vec<(&str, String)> = vec![
        (
            "a memory id nothing was created under",
            state::memory_arn(REGION, "absentMemory-0123456789"),
        ),
        (
            "a held memory's name with another id suffix",
            state::memory_arn(REGION, &format!("{stored_name}-zzzzzzzzzz")),
        ),
        (
            "a held memory's id in another Region than the request",
            state::memory_arn("eu-west-2", &held_id),
        ),
        (
            "a held memory's id under another account",
            state::memory_arn(REGION, &held_id)
                .replace(::engine::emulator_account_id(), "210987654321"),
        ),
    ];

    for (case, arn) in absent {
        for (operation, (status, answer)) in [
            (
                "TagResource",
                tag(&router, &arn, &tags_of(&[("probe", "absent")])).await,
            ),
            ("ListTagsForResource", list_tags(&router, &arn).await),
            (
                "UntagResource",
                untag(&router, &arn, &["probe".to_string()]).await,
            ),
        ] {
            assert_eq!(
                (status, error_code(&answer).as_str(), text(&answer, "message")),
                (404, NOT_FOUND_CODE, RESOURCE_MISSING.to_string()),
                "case {case:?} ({operation}): expected HTTP 404 {NOT_FOUND_CODE} \
                 {RESOURCE_MISSING:?}, got {status} ({answer})"
            );
        }
    }

    let (status, still_there) = list_tags(&router, &held_arn).await;
    assert_eq!(
        (status, reported_tags(&still_there)),
        (200, held_tags),
        "case \"the held memory after every refusal\": expected its tags untouched, got {status} \
         ({still_there})"
    );
}

/// RULE: a memory whose deletion this service has already accepted carries no tag plane —
/// the tags go with the memory — so every tag operation on it is the 404 this plane serves,
/// both while the removal the clock owes is still pending and once it has been made due.
#[tokio::test]
async fn a_deleting_memory_carries_no_tag_plane() {
    let router = router();

    let kept_tags = tags_of(&[("keep", "me")]);
    let (_, kept_arn) = create_memory(&router, "keptMemory", &kept_tags).await;

    let doomed_tags = tags_of(&[("owner", "doomed")]);
    let (doomed_id, doomed_arn) = create_memory(&router, "doomedMemory", &doomed_tags).await;
    // Readable while the memory was there, so what the delete takes away is a tag set that
    // really was served.
    let (status, reported) = list_tags(&router, &doomed_arn).await;
    assert_eq!(
        (status, reported_tags(&reported)),
        (200, doomed_tags),
        "setup: the live memory reports its create-time tags, got {status} ({reported})"
    );

    let (status, accepted) = delete_memory(&router, &doomed_id).await;
    assert_eq!(
        (status, text(&accepted, "status")),
        (202, "DELETING".to_string()),
        "setup: the delete is accepted and the memory reports DELETING, got {status} ({accepted})"
    );

    // (phase, whether the clock-owed removal is waited for first)
    for (phase, await_first) in [
        ("while the removal is still owed", false),
        ("after the removal came due", true),
    ] {
        if await_first {
            await_removed(&router, phase, &doomed_id).await;
        }
        for (operation, (status, answer)) in [
            (
                "TagResource",
                tag(&router, &doomed_arn, &tags_of(&[("after", "delete")])).await,
            ),
            ("ListTagsForResource", list_tags(&router, &doomed_arn).await),
            (
                "UntagResource",
                untag(&router, &doomed_arn, &["owner".to_string()]).await,
            ),
        ] {
            assert_eq!(
                (status, error_code(&answer).as_str(), text(&answer, "message")),
                (404, NOT_FOUND_CODE, RESOURCE_MISSING.to_string()),
                "case {phase:?} ({operation}): expected HTTP 404 {NOT_FOUND_CODE} \
                 {RESOURCE_MISSING:?}, got {status} ({answer})"
            );
        }
    }

    let (status, still_there) = list_tags(&router, &kept_arn).await;
    assert_eq!(
        (status, reported_tags(&still_there)),
        (200, kept_tags),
        "case \"the kept memory after every refusal\": expected its tags untouched, got {status} \
         ({still_there})"
    );
}

/// RULE: the tag set this plane writes is the ADDRESSED resource's own, so a write through
/// one ARN is invisible through every other — another memory's ARN as much as another
/// family's.
#[tokio::test]
async fn a_tag_write_reaches_only_the_addressed_resource() {
    let router = router();

    let (_, first) = create_memory(&router, "firstMemory", &tags_of(&[("stage", "one")])).await;
    let (_, second) = create_memory(&router, "secondMemory", &tags_of(&[("stage", "two")])).await;
    let runtime = create_runtime(&router, "neighbour_runtime").await;
    let (status, answer) = tag(&router, &runtime, &tags_of(&[("stage", "runtime")])).await;
    assert_eq!(
        status, 204,
        "setup: the neighbouring runtime takes its own tags, got {status} ({answer})"
    );

    let (status, answer) = tag(
        &router,
        &first,
        &tags_of(&[("stage", "one-updated"), ("onlyOnFirst", "yes")]),
    )
    .await;
    assert_eq!(
        status, 204,
        "case \"a write through the first memory's ARN\": expected HTTP 204, got {status} \
         ({answer})"
    );
    let (status, answer) = untag(&router, &first, &["onlyOnFirst".to_string()]).await;
    assert_eq!(
        status, 204,
        "case \"a removal through the first memory's ARN\": expected HTTP 204, got {status} \
         ({answer})"
    );

    // (case, the ARN read, the tag set that resource must still report)
    let expected: Vec<(&str, &String, BTreeMap<String, String>)> = vec![
        (
            "the memory the write addressed",
            &first,
            tags_of(&[("stage", "one-updated")]),
        ),
        (
            "the other memory of the same account",
            &second,
            tags_of(&[("stage", "two")]),
        ),
        (
            "the runtime of another family",
            &runtime,
            tags_of(&[("stage", "runtime")]),
        ),
    ];

    for (case, arn, tags) in expected {
        let (status, reported) = list_tags(&router, arn).await;
        assert_eq!(
            (status, reported_tags(&reported)),
            (200, tags),
            "case {case:?}: expected only its own tag set, got {status} ({reported})"
        );
    }
}
