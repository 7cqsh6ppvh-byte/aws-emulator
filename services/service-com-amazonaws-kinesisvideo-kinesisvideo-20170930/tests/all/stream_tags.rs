// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage for the stream TAGGING surface of Kinesis Video Streams:
//! `TagStream`, `UntagStream`, `ListTagsForStream`, and the modelled refusals the
//! tagging inputs carry (`TagResource`'s `ResourceARN` included).
//!
//! The rule under test: a stream's tags are per-stream state, so `TagStream` MERGES
//! the request's key/value pairs into the ones the stream already holds (a repeated
//! key takes the new value), `UntagStream` removes exactly the listed keys, and
//! `ListTagsForStream` reports exactly the map those two left behind — for either
//! identifier form (`StreamName` or `StreamARN`) and for any key/value the modelled
//! `TagKey`/`TagValue` constraints admit.
//!
//! Each case is a ROW of a table spanning what the rule generalises over — tag count
//! (1, 3, and the modelled maximum of 50), value form (ordinary, empty, the modelled
//! maximum length), key form (the full modelled character class, maximum length) and
//! identifier form — rather than the single recorded request from the issue.
//!
//! Every case drives the real request walk (route -> deserialize -> validate ->
//! handle -> serialize) through [`MultiServiceRouter::dispatch`], so a response here
//! is the same bytes a client on the socket would see, headers included.
//!
//! The suites at the end of this file state how the two tagging surfaces this service
//! models relate: a resource carries ONE tag map, the trio keyed on the open
//! `ResourceARN` addresses whichever resource kind that ARN's resource segment names,
//! and the trio keyed on `StreamName`/`StreamARN` resolves streams only — and then that
//! a tag key or value this service stores is one the shape the model targets admits, its
//! `@pattern` included, wherever the string reaches a handler.

use std::collections::BTreeMap;
use std::sync::Arc;

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use smithy_server_runtime::MultiServiceRouter;

/// A router carrying only this service, over its own engine, with request
/// authentication off so a case can send an unsigned-but-scoped request.
fn harness() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(kvs::EmulatedService::new(engine));
    router
}

/// The emulator endpoint every case addresses.
const ENDPOINT_HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// One response, as a client sees it.
struct Reply {
    status: u16,
    content_type: Option<String>,
    error_type: Option<String>,
    body: serde_json::Value,
}

/// POST one restJson1 call and return its status, the wire headers that carry the
/// error identity, and the parsed JSON body.
async fn call(router: &MultiServiceRouter, path: &str, body: serde_json::Value) -> Reply {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{ENDPOINT_HOST}{path}"))
        .header("host", ENDPOINT_HOST)
        .header("content-type", "application/json")
        // The SigV4 credential scope is what routes the request to this service and
        // names its region; the signature itself is not checked here.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/kinesisvideo/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string)
    };
    let content_type = header("content-type");
    let error_type = header("x-amzn-errortype");
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    };
    Reply {
        status,
        content_type,
        error_type,
        body: parsed,
    }
}

/// The wire error code of a failure body (`__type`), with any Smithy namespace
/// stripped.
fn error_code(body: &serde_json::Value) -> String {
    body.get("__type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .rsplit('#')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Assert a reply is the modelled failure `code` with `status`, in the restJson1
/// envelope this service speaks: `application/json` plus `x-amzn-errortype` naming
/// the modelled error.
fn assert_modeled_failure(case: &str, reply: &Reply, status: u16, code: &str) {
    assert_eq!(
        reply.status, status,
        "case {case:?}: expected HTTP {status}, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        error_code(&reply.body),
        code,
        "case {case:?}: expected error code {code}, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.content_type.as_deref(),
        Some("application/json"),
        "case {case:?}: expected restJson1 content-type application/json, got {:?}",
        reply.content_type
    );
    assert_eq!(
        reply.error_type.as_deref(),
        Some(code),
        "case {case:?}: expected x-amzn-errortype {code}, got {:?}",
        reply.error_type
    );
}

/// Create `name` and return its `StreamARN`.
async fn create_stream(router: &MultiServiceRouter, name: &str) -> String {
    let reply = call(
        router,
        "/createStream",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {name:?}: CreateStream failed with {:?}",
        reply.body
    );
    reply
        .body
        .get("StreamARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "case {name:?}: CreateStream returned no StreamARN: {:?}",
                reply.body
            )
        })
        .to_string()
}

/// The tags `ListTagsForStream` reports for `identifier`, as a sorted map.
async fn read_tags(
    router: &MultiServiceRouter,
    case: &str,
    identifier: serde_json::Value,
) -> BTreeMap<String, String> {
    let reply = call(router, "/listTagsForStream", identifier).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: ListTagsForStream failed with {:?}",
        reply.body
    );
    assert_eq!(
        reply.content_type.as_deref(),
        Some("application/json"),
        "case {case:?}: expected restJson1 content-type application/json, got {:?}",
        reply.content_type
    );
    // A stream's tags are never truncated (at most 50 of them, and the modelled
    // `Tags` map holds 50), so the response carries no resume token — and the member
    // still reaches the wire, as JSON `null` rather than an absent key.
    assert_eq!(
        reply.body.get("NextToken"),
        Some(&serde_json::Value::Null),
        "case {case:?}: expected NextToken present and null, got {:?}",
        reply.body
    );
    let tags = reply
        .body
        .get("Tags")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: ListTagsForStream returned no Tags map: {:?}",
                reply.body
            )
        });
    tags.iter()
        .map(|(key, value)| {
            (
                key.clone(),
                value
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: tag {key:?} is not a string: {value:?}")
                    })
                    .to_string(),
            )
        })
        .collect()
}

/// A tag key built from every character class the modelled `TagKey` `@pattern`
/// `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$` admits: letters (including non-ASCII), a
/// separator, digits, and each punctuation character it lists.
const WIDE_KEY: &str = "Ünicode Key_0.9:a/b=c+d-e@f";

/// How the stream under test is named in the tagging request: the rule holds for
/// either modelled identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Name,
    Arn,
}

/// One row of the tagging table.
struct Case {
    name: &'static str,
    stream: &'static str,
    by: By,
    /// The tags one `TagStream` call sets, as `(key, value)` pairs.
    tags: &'static [(&'static str, &'static str)],
    /// A second `TagStream` call, overlapping the first where the row exercises the
    /// merge.
    retag: &'static [(&'static str, &'static str)],
    /// The keys `UntagStream` then removes — including, in some rows, a key the
    /// stream never carried.
    untag: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "a single tag, named by StreamName",
        stream: "tags-single",
        by: By::Name,
        tags: &[("Department", "Engineering")],
        retag: &[],
        untag: &["Department"],
    },
    Case {
        name: "three tags, named by StreamARN",
        stream: "tags-three",
        by: By::Arn,
        tags: &[("env", "prod"), ("owner", "video"), ("tier", "gold")],
        retag: &[],
        untag: &["owner"],
    },
    Case {
        name: "a repeated key takes the new value and a new key is added",
        stream: "tags-merge",
        by: By::Name,
        tags: &[("env", "staging"), ("owner", "video")],
        retag: &[("env", "prod"), ("region", "us-east-1")],
        untag: &["owner", "absent-key"],
    },
    Case {
        name: "an empty tag value, which TagValue's length 0..256 admits",
        stream: "tags-empty-value",
        by: By::Arn,
        tags: &[("marker", ""), ("env", "prod")],
        retag: &[],
        untag: &["marker"],
    },
    Case {
        name: "a key spanning TagKey's whole character class",
        stream: "tags-wide-key",
        by: By::Name,
        tags: &[(WIDE_KEY, "set")],
        retag: &[(WIDE_KEY, "reset")],
        untag: &[],
    },
    Case {
        name: "removing every tag leaves an empty map, not a missing one",
        stream: "tags-drained",
        by: By::Name,
        tags: &[("a", "1"), ("b", "2")],
        retag: &[],
        untag: &["a", "b"],
    },
    Case {
        name: "untagging a key the stream never carried changes nothing",
        stream: "tags-untag-absent",
        by: By::Arn,
        tags: &[("keep", "me")],
        retag: &[],
        untag: &["never-set"],
    },
];

/// The request body naming the stream under test the way the row asks for.
fn identifier(by: By, stream: &str, arn: &str) -> serde_json::Value {
    match by {
        By::Name => serde_json::json!({ "StreamName": stream }),
        By::Arn => serde_json::json!({ "StreamARN": arn }),
    }
}

/// `identifier` with `extra`'s members merged in.
fn with(mut body: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    let extra = extra
        .as_object()
        .expect("the extra members are an object")
        .clone();
    let target = body.as_object_mut().expect("the body is an object");
    for (key, value) in extra {
        target.insert(key, value);
    }
    body
}

/// A `(key, value)` slice as a JSON tag map.
fn tag_map(tags: &[(&str, &str)]) -> serde_json::Value {
    serde_json::Value::Object(
        tags.iter()
            .map(|(key, value)| ((*key).to_string(), serde_json::Value::from(*value)))
            .collect(),
    )
}

#[tokio::test]
async fn tagging_a_stream_merges_removes_and_reads_back_through_either_identifier() {
    let router = harness();

    for case in CASES {
        let arn = create_stream(&router, case.stream).await;
        let id = identifier(case.by, case.stream, &arn);

        // Nothing has been tagged yet: the report is an empty map, not a 404 and not
        // a missing member.
        let initial = read_tags(&router, case.name, id.clone()).await;
        assert!(
            initial.is_empty(),
            "case {:?}: a freshly created stream carries no tags, got {initial:?}",
            case.name
        );

        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        for round in [case.tags, case.retag] {
            if round.is_empty() {
                continue;
            }
            let reply = call(
                &router,
                "/tagStream",
                with(id.clone(), serde_json::json!({ "Tags": tag_map(round) })),
            )
            .await;
            assert_eq!(
                reply.status, 200,
                "case {:?}: TagStream failed with {:?}",
                case.name, reply.body
            );
            assert_eq!(
                reply.body,
                serde_json::json!({}),
                "case {:?}: TagStream models no output members, got {:?}",
                case.name,
                reply.body
            );
            for (key, value) in round {
                expected.insert((*key).to_string(), (*value).to_string());
            }

            let observed = read_tags(&router, case.name, id.clone()).await;
            assert_eq!(
                observed, expected,
                "case {:?}: after TagStream expected {expected:?}, got {observed:?}",
                case.name
            );
        }

        if !case.untag.is_empty() {
            let reply = call(
                &router,
                "/untagStream",
                with(
                    id.clone(),
                    serde_json::json!({ "TagKeyList": case.untag }),
                ),
            )
            .await;
            assert_eq!(
                reply.status, 200,
                "case {:?}: UntagStream failed with {:?}",
                case.name, reply.body
            );
            assert_eq!(
                reply.body,
                serde_json::json!({}),
                "case {:?}: UntagStream models no output members, got {:?}",
                case.name,
                reply.body
            );
            for key in case.untag {
                expected.remove(*key);
            }

            let observed = read_tags(&router, case.name, id.clone()).await;
            assert_eq!(
                observed, expected,
                "case {:?}: after UntagStream expected {expected:?}, got {observed:?}",
                case.name
            );
        }

        // Both identifier forms name the one stored record, whichever the tagging
        // calls used.
        let by_other = match case.by {
            By::Name => identifier(By::Arn, case.stream, &arn),
            By::Arn => identifier(By::Name, case.stream, &arn),
        };
        let observed = read_tags(&router, case.name, by_other).await;
        assert_eq!(
            observed, expected,
            "case {:?}: the other identifier form must report the same tags, got {observed:?}",
            case.name
        );
    }
}

/// The per-resource ceiling is the MERGED tag count, so a stream can hold the
/// modelled maximum and one key past it is refused with the error the model declares
/// for exactly that case — leaving the stored tags untouched.
#[tokio::test]
async fn a_stream_holds_the_modeled_maximum_tags_and_refuses_one_more() {
    let router = harness();
    let stream = "tags-at-the-limit";
    create_stream(&router, stream).await;

    let max = kvs::state::MAX_TAGS_PER_RESOURCE;
    // The ceiling is the MODEL's, not the implementation's: `ResourceTags` is
    // `@length(min: 1, max: 50)` (`smithy_query(query="shape", shape="ResourceTags")`),
    // so the literal is asserted here and every bound below is taken from it.
    assert_eq!(
        max, 50,
        "case \"the modelled ceiling\": ResourceTags' modelled maximum is 50, got {max}"
    );
    let full: Vec<(String, String)> = (0..max)
        .map(|index| (format!("key-{index}"), format!("value-{index}")))
        .collect();
    let as_json = serde_json::Value::Object(
        full.iter()
            .map(|(key, value)| (key.clone(), serde_json::Value::from(value.clone())))
            .collect(),
    );

    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({ "StreamName": stream, "Tags": as_json }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case \"{max} tags\": TagStream failed with {:?}",
        reply.body
    );

    let expected: BTreeMap<String, String> = full.into_iter().collect();
    let observed = read_tags(
        &router,
        "the modeled maximum",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed.len(),
        max,
        "case \"{max} tags\": expected {max} tags, got {}",
        observed.len()
    );
    assert_eq!(
        observed, expected,
        "case \"{max} tags\": expected {expected:?}, got {observed:?}"
    );

    // One key past the ceiling: refused, and nothing is written.
    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({
            "StreamName": stream,
            "Tags": { "one-too-many": "x" }
        }),
    )
    .await;
    assert_modeled_failure(
        "one tag past the per-resource limit",
        &reply,
        400,
        "TagsPerResourceExceededLimitException",
    );
    let observed = read_tags(
        &router,
        "after the refused TagStream",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed, expected,
        "case \"one tag past the per-resource limit\": the refusal must not write, \
         expected {expected:?}, got {observed:?}"
    );

    // Re-setting a key the stream already holds stays within the ceiling.
    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({
            "StreamName": stream,
            "Tags": { "key-0": "replaced" }
        }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case \"re-set an existing key at the limit\": TagStream failed with {:?}",
        reply.body
    );
    let observed = read_tags(
        &router,
        "after re-setting a key at the limit",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed.get("key-0").map(String::as_str),
        Some("replaced"),
        "case \"re-set an existing key at the limit\": expected the new value, got {observed:?}"
    );
    assert_eq!(
        observed.len(),
        max,
        "case \"re-set an existing key at the limit\": expected {max} tags, got {}",
        observed.len()
    );
}

/// What a refused tagging request must answer.
///
/// `code` is the error shape the refusal names, which for a request refused BEFORE the
/// handler ran is the one the stack fronting that operation states a refusal with (this
/// crate's `service::refusal_envelope`): the generic validation one on the stream-addressed
/// operations, this service's modelled `InvalidArgumentException` on the rest and on every
/// refusal a handler states itself.
struct Refusal {
    name: &'static str,
    path: &'static str,
    body: fn(&str) -> serde_json::Value,
    status: u16,
    code: &'static str,
}

/// A `StreamARN` that is well formed per `ResourceARN`'s modelled `@pattern` but
/// names no stored stream: a real ARN shape for a stream nobody created.
const UNKNOWN_ARN: &str = "arn:aws:kinesisvideo:us-east-1:000000000000:stream/absent-stream/1";

/// A `StreamARN` the modelled `@pattern` rejects (no `arn:` prefix, no partition, no
/// resource path).
const MALFORMED_ARN: &str = "not-an-arn";

/// A tag key one character past `TagKey`'s modelled maximum length.
fn over_long_tag_key() -> String {
    "k".repeat(kvs::state::MAX_TAG_KEY_LENGTH + 1)
}

/// A one-entry tag map whose key is one character past `TagKey`'s modelled maximum
/// length.
fn over_long_tag_map() -> serde_json::Value {
    serde_json::Value::Object(
        [(over_long_tag_key(), serde_json::Value::from("1"))]
            .into_iter()
            .collect(),
    )
}

const REFUSALS: &[Refusal] = &[
    Refusal {
        name: "ListTagsForStream for a stream that does not exist",
        path: "/listTagsForStream",
        body: |_| serde_json::json!({ "StreamName": "no-such-stream" }),
        status: 404,
        code: "ResourceNotFoundException",
    },
    Refusal {
        name: "ListTagsForStream for a well-formed ARN naming no stream",
        path: "/listTagsForStream",
        body: |_| serde_json::json!({ "StreamARN": UNKNOWN_ARN }),
        status: 404,
        code: "ResourceNotFoundException",
    },
    Refusal {
        name: "TagStream for a stream that does not exist",
        path: "/tagStream",
        body: |_| serde_json::json!({ "StreamName": "no-such-stream", "Tags": { "a": "1" } }),
        status: 404,
        code: "ResourceNotFoundException",
    },
    Refusal {
        name: "UntagStream for a stream that does not exist",
        path: "/untagStream",
        body: |_| serde_json::json!({ "StreamName": "no-such-stream", "TagKeyList": ["a"] }),
        status: 404,
        code: "ResourceNotFoundException",
    },
    Refusal {
        name: "ListTagsForStream with a malformed streamARN",
        path: "/listTagsForStream",
        body: |_| serde_json::json!({ "StreamARN": MALFORMED_ARN }),
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        name: "TagStream with a malformed streamARN",
        path: "/tagStream",
        body: |_| serde_json::json!({ "StreamARN": MALFORMED_ARN, "Tags": { "a": "1" } }),
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        name: "UntagStream with a malformed streamARN",
        path: "/untagStream",
        body: |_| serde_json::json!({ "StreamARN": MALFORMED_ARN, "TagKeyList": ["a"] }),
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        name: "TagResource with a malformed resourceARN",
        path: "/TagResource",
        body: |_| {
            serde_json::json!({
                "ResourceARN": MALFORMED_ARN,
                "Tags": [{ "Key": "a", "Value": "1" }]
            })
        },
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "ListTagsForStream naming neither identifier",
        path: "/listTagsForStream",
        body: |_| serde_json::json!({}),
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "TagStream naming neither identifier",
        path: "/tagStream",
        body: |_| serde_json::json!({ "Tags": { "a": "1" } }),
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "UntagStream naming neither identifier",
        path: "/untagStream",
        body: |_| serde_json::json!({ "TagKeyList": ["a"] }),
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "ListTagsForStream whose StreamName and StreamARN disagree",
        path: "/listTagsForStream",
        body: |arn| serde_json::json!({ "StreamName": "other-stream", "StreamARN": arn }),
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "ListTagsForStream with a NextToken this listing never issued",
        path: "/listTagsForStream",
        body: |_| {
            serde_json::json!({ "StreamName": "refusals-stream", "NextToken": "bm90LWEtdG9rZW4=" })
        },
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "TagStream with an empty tag key, below TagKey's minimum length",
        path: "/tagStream",
        body: |_| serde_json::json!({ "StreamName": "refusals-stream", "Tags": { "": "1" } }),
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "UntagStream with an empty tag key, below TagKey's minimum length",
        path: "/untagStream",
        body: |_| {
            serde_json::json!({ "StreamName": "refusals-stream", "TagKeyList": ["keep", ""] })
        },
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        name: "TagStream with a tag key one past TagKey's maximum length",
        path: "/tagStream",
        body: |_| {
            serde_json::json!({
                "StreamName": "refusals-stream",
                "Tags": over_long_tag_map()
            })
        },
        status: 400,
        code: "InvalidArgumentException",
    },
    Refusal {
        name: "UntagStream with a tag key one past TagKey's maximum length",
        path: "/untagStream",
        body: |_| {
            serde_json::json!({
                "StreamName": "refusals-stream",
                "TagKeyList": [over_long_tag_key()]
            })
        },
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        name: "TagStream with an empty Tags map, below ResourceTags' minimum length",
        path: "/tagStream",
        body: |_| serde_json::json!({ "StreamName": "refusals-stream", "Tags": {} }),
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        name: "UntagStream with an empty TagKeyList, below its minimum length",
        path: "/untagStream",
        body: |_| serde_json::json!({ "StreamName": "refusals-stream", "TagKeyList": [] }),
        status: 400,
        code: "ValidationException",
    },
];

/// Every modelled refusal of the tagging surface, in the restJson1 envelope: the
/// status and the error code are the contract, and both must arrive as
/// `application/json` with `x-amzn-errortype` naming the modelled error.
#[tokio::test]
async fn the_tagging_surface_refuses_bad_requests_with_its_modeled_errors() {
    let router = harness();
    let arn = create_stream(&router, "refusals-stream").await;

    for refusal in REFUSALS {
        let reply = call(&router, refusal.path, (refusal.body)(&arn)).await;
        assert_modeled_failure(refusal.name, &reply, refusal.status, refusal.code);
    }
}

/// A tag key and value AT each modelled length bound are accepted and read back
/// unchanged; one character past the key's bound is refused.
///
/// The bounds are `TagKey` `@length(min: 1, max: 128)` and `TagValue`
/// `@length(min: 0, max: 256)`, from
/// `smithy_query(query="shape", shape="TagKey,TagValue")`.
#[tokio::test]
async fn tag_keys_and_values_at_the_modeled_length_bounds_round_trip() {
    let router = harness();
    let stream = "tags-at-the-length-bounds";
    create_stream(&router, stream).await;

    let shortest_key = "k".repeat(kvs::state::MIN_TAG_KEY_LENGTH);
    let longest_key = "k".repeat(kvs::state::MAX_TAG_KEY_LENGTH);
    // `TagValue`'s modelled bounds: an empty value and a 256-character one.
    let shortest_value = String::new();
    let longest_value = "v".repeat(256);

    let expected: BTreeMap<String, String> = [
        (shortest_key.clone(), longest_value.clone()),
        (longest_key.clone(), shortest_value.clone()),
    ]
    .into_iter()
    .collect();
    let tags = serde_json::Value::Object(
        expected
            .iter()
            .map(|(key, value)| (key.clone(), serde_json::Value::from(value.clone())))
            .collect(),
    );

    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({ "StreamName": stream, "Tags": tags }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case \"keys and values at the modelled bounds\": TagStream failed with {:?}",
        reply.body
    );

    let observed = read_tags(
        &router,
        "keys and values at the modelled bounds",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed, expected,
        "case \"keys and values at the modelled bounds\": expected {expected:?}, \
         got {observed:?}"
    );

    // One character past the key bound, on the same stream: refused, and the stored
    // tags are unchanged.
    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({ "StreamName": stream, "Tags": over_long_tag_map() }),
    )
    .await;
    assert_modeled_failure(
        "a key one past TagKey's maximum length",
        &reply,
        400,
        "InvalidArgumentException",
    );
    let observed = read_tags(
        &router,
        "after the refused over-long key",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed, expected,
        "case \"a key one past TagKey's maximum length\": the refusal must not write, \
         expected {expected:?}, got {observed:?}"
    );
}

/// One `TagStream` carrying more tags than `ResourceTags`' modelled maximum is
/// refused at the boundary, and the stream is left untagged.
#[tokio::test]
async fn one_tag_stream_call_past_the_modeled_tags_maximum_is_refused() {
    let router = harness();
    let stream = "tags-over-the-request-limit";
    create_stream(&router, stream).await;

    let max = kvs::state::MAX_TAGS_PER_RESOURCE;
    for count in [max, max + 1] {
        let tags = serde_json::Value::Object(
            (0..count)
                .map(|index| {
                    (
                        format!("key-{index}"),
                        serde_json::Value::from(format!("value-{index}")),
                    )
                })
                .collect(),
        );
        let reply = call(
            &router,
            "/tagStream",
            serde_json::json!({ "StreamName": stream, "Tags": tags }),
        )
        .await;
        if count <= max {
            assert_eq!(
                reply.status, 200,
                "case \"{count} tags in one call\": expected HTTP 200, got {} with {:?}",
                reply.status, reply.body
            );
        } else {
            assert_modeled_failure(
                "51 tags in one call",
                &reply,
                400,
                // Refused at the boundary on a stream-addressed operation, which the stream
                // stack states as the generic validation refusal (this crate's
                // `service::refusal_envelope`).
                "ValidationException",
            );
        }
    }

    let observed = read_tags(
        &router,
        "after the refused oversized TagStream",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed.len(),
        max,
        "case \"51 tags in one call\": the refusal must not write, expected {max} tags, got {}",
        observed.len()
    );
}

/// The one-entry tag map a cross-surface case expects to read back.
fn one_tag(key: &str, value: &str) -> BTreeMap<String, String> {
    [(key.to_string(), value.to_string())].into_iter().collect()
}

/// The text of a refusal, from the `Message` member every error shape of this model
/// declares.
fn message(body: &serde_json::Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Which of this service's two tagging surfaces a call arrives on.
///
/// `ResourceArn` is the trio keyed on the bare `ResourceARN`, whose modelled
/// `@pattern` (`…:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+`) leaves the resource TYPE open —
/// `TagResource`, `UntagResource`, `ListTagsForResource`. `Stream` is the trio keyed
/// on the `StreamName`/`StreamARN` pair — `TagStream`, `UntagStream`,
/// `ListTagsForStream`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surface {
    ResourceArn,
    Stream,
}

/// Set one tag on the resource `arn` names, over `surface`.
async fn write_one_tag(
    router: &MultiServiceRouter,
    surface: Surface,
    case: &str,
    arn: &str,
    key: &str,
    value: &str,
) {
    let (path, body) = match surface {
        Surface::ResourceArn => (
            "/TagResource",
            serde_json::json!({
                "ResourceARN": arn,
                "Tags": [{ "Key": key, "Value": value }]
            }),
        ),
        Surface::Stream => (
            "/tagStream",
            serde_json::json!({ "StreamARN": arn, "Tags": tag_map(&[(key, value)]) }),
        ),
    };
    let reply = call(router, path, body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: {path} expected HTTP 200, got {} with {:?}",
        reply.status, reply.body
    );
}

/// Remove one tag key from the resource `arn` names, over `surface`.
async fn remove_one_tag(
    router: &MultiServiceRouter,
    surface: Surface,
    case: &str,
    arn: &str,
    key: &str,
) {
    let (path, body) = match surface {
        Surface::ResourceArn => (
            "/UntagResource",
            serde_json::json!({ "ResourceARN": arn, "TagKeyList": [key] }),
        ),
        Surface::Stream => (
            "/untagStream",
            serde_json::json!({ "StreamARN": arn, "TagKeyList": [key] }),
        ),
    };
    let reply = call(router, path, body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: {path} expected HTTP 200, got {} with {:?}",
        reply.status, reply.body
    );
}

/// The tags `ListTagsForResource` reports for `arn`, as a sorted map — the
/// `ResourceARN`-keyed companion of [`read_tags`].
async fn read_resource_tags(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let reply = call(
        router,
        "/ListTagsForResource",
        serde_json::json!({ "ResourceARN": arn }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: ListTagsForResource expected HTTP 200, got {} with {:?}",
        reply.status, reply.body
    );
    // The whole tag map of a resource fits in one page, so no resume token is minted —
    // and the member still reaches the wire, as JSON `null`.
    assert_eq!(
        reply.body.get("NextToken"),
        Some(&serde_json::Value::Null),
        "case {case:?}: expected NextToken present and null, got {:?}",
        reply.body
    );
    let tags = reply
        .body
        .get("Tags")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: ListTagsForResource returned no Tags map: {:?}",
                reply.body
            )
        });
    tags.iter()
        .map(|(key, value)| {
            (
                key.clone(),
                value
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: tag {key:?} is not a string: {value:?}")
                    })
                    .to_string(),
            )
        })
        .collect()
}

/// The tags `surface` reports for the resource `arn` names.
async fn read_tags_of(
    router: &MultiServiceRouter,
    surface: Surface,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    match surface {
        Surface::ResourceArn => read_resource_tags(router, case, arn).await,
        Surface::Stream => read_tags(router, case, serde_json::json!({ "StreamARN": arn })).await,
    }
}

/// RULE: a resource carries ONE tag map, so whichever of this service's two tagging
/// surfaces writes a tag, every surface that addresses that same resource reports it —
/// the `ResourceARN`-keyed trio addresses whichever resource kind the ARN's resource
/// segment names (`channel` or `stream`, the two this service mints), so for a stream
/// both trios reach the one stored map.
///
/// The rows span the four (writing surface, reading surface) pairs, so the rule is
/// proved in both cross-surface directions as well as within each surface.
#[tokio::test]
async fn both_tagging_surfaces_of_a_stream_reach_the_one_stored_tag_map() {
    let router = harness();

    for (index, writer) in [Surface::ResourceArn, Surface::Stream]
        .into_iter()
        .enumerate()
    {
        for (offset, reader) in [Surface::ResourceArn, Surface::Stream]
            .into_iter()
            .enumerate()
        {
            let case = format!("written over {writer:?}, read over {reader:?}");
            let stream = format!("cross-surface-{index}-{offset}");
            let arn = create_stream(&router, &stream).await;

            write_one_tag(&router, writer, &case, &arn, "owner", "team").await;
            let observed = read_tags_of(&router, reader, &case, &arn).await;
            let expected = one_tag("owner", "team");
            assert_eq!(
                observed, expected,
                "case {case:?}: a tag written on one surface must be reported by the other, \
                 expected {expected:?}, got {observed:?}"
            );

            // The value a second write sets under the same key replaces the first, on
            // the one map, whichever surface carries it.
            write_one_tag(&router, writer, &case, &arn, "owner", "other-team").await;
            let observed = read_tags_of(&router, reader, &case, &arn).await;
            let expected = one_tag("owner", "other-team");
            assert_eq!(
                observed, expected,
                "case {case:?}: a repeated key takes the new value, expected {expected:?}, \
                 got {observed:?}"
            );

            remove_one_tag(&router, writer, &case, &arn, "owner").await;
            let observed = read_tags_of(&router, reader, &case, &arn).await;
            assert!(
                observed.is_empty(),
                "case {case:?}: a removal on one surface must be reported by the other, \
                 expected an empty map, got {observed:?}"
            );
        }
    }
}

/// RULE: the `ResourceARN` a tagging request carries selects the stored record by its
/// resource KIND and name together, so a stream and a signaling channel registered
/// under the one name keep their own tag maps.
#[tokio::test]
async fn the_resource_arn_surface_keeps_the_two_resource_kinds_of_one_name_apart() {
    let router = harness();

    let shared = "one-name-two-kinds";
    let stream_arn = create_stream(&router, shared).await;
    let reply = call(
        &router,
        "/createSignalingChannel",
        serde_json::json!({ "ChannelName": shared }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "CreateSignalingChannel expected HTTP 200, got {} with {:?}",
        reply.status, reply.body
    );
    let channel_arn = reply
        .body
        .get("ChannelARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "CreateSignalingChannel returned no ChannelARN: {:?}",
                reply.body
            )
        })
        .to_string();

    // (case, the ARN addressed, the value its own map must carry)
    let rows: Vec<(&str, &str, &str)> = vec![
        ("the stream of that name", stream_arn.as_str(), "stream"),
        ("the channel of that name", channel_arn.as_str(), "channel"),
    ];
    for (case, arn, value) in &rows {
        write_one_tag(&router, Surface::ResourceArn, case, arn, "kind", value).await;
    }
    for (case, arn, value) in &rows {
        let observed = read_resource_tags(&router, case, arn).await;
        let expected = one_tag("kind", value);
        assert_eq!(
            observed, expected,
            "case {case:?}: each kind keeps its own tag map, expected {expected:?}, \
             got {observed:?}"
        );
    }

    // Untagging one of them leaves the other's map alone.
    remove_one_tag(
        &router,
        Surface::ResourceArn,
        "the stream of that name",
        &stream_arn,
        "kind",
    )
    .await;
    let observed = read_resource_tags(&router, "the stream of that name", &stream_arn).await;
    assert!(
        observed.is_empty(),
        "case \"the stream of that name\": its own key must be gone, got {observed:?}"
    );
    let observed = read_resource_tags(&router, "the channel of that name", &channel_arn).await;
    let expected = one_tag("kind", "channel");
    assert_eq!(
        observed, expected,
        "case \"the channel of that name\": a removal on the stream must leave the channel's \
         map as it was, expected {expected:?}, got {observed:?}"
    );
}

/// RULE: an operation keyed on a `StreamARN` resolves STREAMS only, so an ARN naming a
/// resource of another kind this service mints resolves to no stream and is the
/// modelled `ResourceNotFoundException` (HTTP 404) worded for a stream — while the
/// trio keyed on the open `ResourceARN` addresses that same ARN's own kind and serves
/// it.
#[tokio::test]
async fn the_stream_keyed_surface_refuses_an_arn_of_another_resource_kind() {
    let router = harness();

    let reply = call(
        &router,
        "/createSignalingChannel",
        serde_json::json!({ "ChannelName": "kind-scoped" }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "CreateSignalingChannel expected HTTP 200, got {} with {:?}",
        reply.status, reply.body
    );
    let channel_arn = reply
        .body
        .get("ChannelARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "CreateSignalingChannel returned no ChannelARN: {:?}",
                reply.body
            )
        })
        .to_string();

    // (case, path, the rest of the request) — the three operations of the stream-keyed
    // trio, each handed the channel's ARN in its `StreamARN`.
    let rows: Vec<(&str, &str, serde_json::Value)> = vec![
        (
            "ListTagsForStream handed a channel ARN",
            "/listTagsForStream",
            serde_json::json!({}),
        ),
        (
            "TagStream handed a channel ARN",
            "/tagStream",
            serde_json::json!({ "Tags": { "owner": "team" } }),
        ),
        (
            "UntagStream handed a channel ARN",
            "/untagStream",
            serde_json::json!({ "TagKeyList": ["owner"] }),
        ),
    ];
    for (case, path, extra) in rows {
        let reply = call(
            &router,
            path,
            with(
                serde_json::json!({ "StreamARN": channel_arn.clone() }),
                extra,
            ),
        )
        .await;
        assert_modeled_failure(case, &reply, 404, "ResourceNotFoundException");
        let actual = message(&reply.body);
        assert_eq!(
            actual,
            kvs::state::STREAM_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the stream not-found sentence {:?}, got {actual:?}",
            kvs::state::STREAM_NOT_FOUND_MESSAGE
        );
    }

    // The same ARN, on the surface whose key leaves the resource type open, names the
    // channel it was minted for and is served.
    write_one_tag(
        &router,
        Surface::ResourceArn,
        "the channel's own surface",
        &channel_arn,
        "owner",
        "team",
    )
    .await;
    let observed = read_resource_tags(&router, "the channel's own surface", &channel_arn).await;
    let expected = one_tag("owner", "team");
    assert_eq!(
        observed, expected,
        "case \"the channel's own surface\": the ResourceARN-keyed trio must serve the kind \
         the ARN names, expected {expected:?}, got {observed:?}"
    );
}

// ---------------------------------------------------------------------------
// `TagKey`/`TagValue`'s modelled CHARACTER CLASS
// ---------------------------------------------------------------------------
//
// The rule: a tag key or value this service stores is one the shape the model targets
// admits — `TagKey`'s and `TagValue`'s `@length` AND their `@pattern` — wherever that
// string reaches a handler, the key side of a tag MAP included, so the keys the tagging
// half accepts are exactly the keys the untagging half takes back.
//
// The character classes below are read off those two expressions, from
// `smithy_query(query="shape", shape="TagKey,TagValue")`:
// `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$` and `^[\p{L}\p{Z}\p{N}_.:/=+\-@]*$` — Unicode
// letters, separators and numbers, plus `_ . : / = + - @`. Each row is a different kind
// of character the class does or does not admit, rather than a different spelling of one.

/// Strings the modelled `@pattern` does NOT admit, each `(case, value)`: ASCII
/// punctuation the class omits, a currency symbol, a control character (which is not a
/// `\p{Z}` separator) and a pictographic symbol (which is in no admitted category).
const OUTSIDE_THE_CLASS: &[(&str, &str)] = &[
    ("an exclamation mark", "bad!key"),
    ("a number sign", "one#two"),
    ("a comma", "one,two"),
    ("a parenthesis pair", "one(two)"),
    ("an asterisk", "one*two"),
    ("a percent sign", "one%two"),
    ("a currency symbol", "one$two"),
    ("a tab, a control character rather than a separator", "one\ttwo"),
    ("a pictographic symbol", "one 🎥 two"),
    ("a double quote", "one\"two\""),
    ("a backslash", "one\\two"),
    ("a semicolon", "one;two"),
];

/// Strings the modelled `@pattern` DOES admit, each `(case, value)`, spanning the
/// categories the expression names rather than the ASCII letters the recorded case used.
const INSIDE_THE_CLASS: &[(&str, &str)] = &[
    ("Cyrillic letters", "ключ"),
    ("Han characters", "日本語"),
    ("a no-break space, a separator that is not a plain space", "owner\u{00a0}team"),
    ("Arabic-Indic digits", "١٢٣"),
    ("every punctuation character the class lists", "a_b.c:d/e=f+g-h@i"),
    ("a Roman numeral, a number that is not a digit", "Ⅻ"),
    ("a vulgar fraction, another member of the number category", "½"),
    ("a combining-mark letter sequence", "Ünicode"),
];

/// Assert `reply` is a refused request that states the `@pattern` requirement for
/// `pattern` and quotes none of `rejected`.
fn assert_pattern_refusal(case: &str, reply: &Reply, code: &str, pattern: &str, rejected: &str) {
    assert_modeled_failure(case, reply, 400, code);
    let stated = message(&reply.body);
    assert!(
        stated.starts_with("1 validation error detected: "),
        "case {case:?}: expected the counted validation envelope, got {stated:?}"
    );
    assert!(
        stated.contains("Member must satisfy regular expression pattern:"),
        "case {case:?}: expected a clause stating the pattern requirement, got {stated:?}"
    );
    assert!(
        stated.contains(pattern),
        "case {case:?}: expected the clause to quote {pattern:?}, got {stated:?}"
    );
    assert!(
        !stated.contains(rejected),
        "case {case:?}: the clause must quote no rejected value, but {rejected:?} appears in \
         {stated:?}"
    );
}

/// A tag key outside `TagKey`'s modelled character class is refused by every operation
/// that accepts one — the MAP-keyed `TagStream` and `CreateStream` as much as the
/// list-keyed `UntagStream` — and nothing is written.
///
/// This is the key half of the rule: before the fix the map's key reached the store
/// unchecked, so `TagStream` stored a key `UntagStream` could not be handed back.
#[tokio::test]
async fn a_tag_key_outside_the_modeled_character_class_is_refused_everywhere() {
    let router = harness();
    let stream = "tag-key-character-class";
    create_stream(&router, stream).await;

    // One legal tag, so every refusal below can be shown to have written nothing.
    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({ "StreamName": stream, "Tags": { "keep": "me" } }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case \"a legal tag\": TagStream failed with {:?}",
        reply.body
    );
    let expected = one_tag("keep", "me");

    for (index, (case, key)) in OUTSIDE_THE_CLASS.iter().enumerate() {
        // `TagStream`: the key arrives as a MAP key, which no walk ahead of the handler
        // reads as a value, so the handler states the refusal.
        let reply = call(
            &router,
            "/tagStream",
            serde_json::json!({ "StreamName": stream, "Tags": tag_map(&[(key, "v")]) }),
        )
        .await;
        assert_pattern_refusal(
            case,
            &reply,
            "InvalidArgumentException",
            kvs::state::TAG_KEY_PATTERN,
            key,
        );
        let observed = read_tags(&router, case, serde_json::json!({ "StreamName": stream })).await;
        assert_eq!(
            observed, expected,
            "case {case:?}: a refused TagStream must write nothing, expected {expected:?}, \
             got {observed:?}"
        );

        // `UntagStream`: the same string as a LIST member, which the walk does read as a
        // constrained leaf, so the boundary refuses it — the reason the key may never be
        // stored in the first place.
        let reply = call(
            &router,
            "/untagStream",
            serde_json::json!({ "StreamName": stream, "TagKeyList": [*key] }),
        )
        .await;
        assert_modeled_failure(case, &reply, 400, "ValidationException");

        // `CreateStream`: the same map, at create time — refused, and no stream is left
        // behind for a later call to read.
        let planted = format!("tag-key-outside-{index}");
        let reply = call(
            &router,
            "/createStream",
            serde_json::json!({ "StreamName": planted, "Tags": tag_map(&[(key, "v")]) }),
        )
        .await;
        assert_pattern_refusal(
            case,
            &reply,
            "InvalidArgumentException",
            kvs::state::TAG_KEY_PATTERN,
            key,
        );
        let reply = call(
            &router,
            "/describeStream",
            serde_json::json!({ "StreamName": planted }),
        )
        .await;
        assert_modeled_failure(case, &reply, 404, "ResourceNotFoundException");
    }
}

/// A tag value outside `TagValue`'s modelled character class is refused, and nothing is
/// written — on the map-keyed `TagStream` and at create time alike.
///
/// A map's VALUE is a constrained leaf the request walk DOES read (the value shape's
/// constraints ride on the map member), so this half is the boundary's refusal; the rows
/// pin that the service refuses the same class on both sides of a tag pair.
#[tokio::test]
async fn a_tag_value_outside_the_modeled_character_class_is_refused() {
    let router = harness();
    let stream = "tag-value-character-class";
    create_stream(&router, stream).await;
    let expected: BTreeMap<String, String> = BTreeMap::new();

    for (index, (case, value)) in OUTSIDE_THE_CLASS.iter().enumerate() {
        let reply = call(
            &router,
            "/tagStream",
            serde_json::json!({ "StreamName": stream, "Tags": tag_map(&[("k", value)]) }),
        )
        .await;
        // A map's VALUE, unlike its key, IS a leaf the request walk reads, so this
        // refusal is the one that walk states — the generic validation envelope the stack
        // fronting a stream-addressed operation answers with.
        assert_modeled_failure(case, &reply, 400, "ValidationException");
        let observed = read_tags(&router, case, serde_json::json!({ "StreamName": stream })).await;
        assert_eq!(
            observed, expected,
            "case {case:?}: a refused TagStream must write nothing, expected no tags, got \
             {observed:?}"
        );

        let planted = format!("tag-value-outside-{index}");
        let reply = call(
            &router,
            "/createStream",
            serde_json::json!({ "StreamName": planted, "Tags": tag_map(&[("k", value)]) }),
        )
        .await;
        // `CreateStream` names no stream by the selector pair, so its refusals — the
        // walk's included — carry this service's modelled `InvalidArgumentException`.
        assert_modeled_failure(case, &reply, 400, "InvalidArgumentException");
        let reply = call(
            &router,
            "/describeStream",
            serde_json::json!({ "StreamName": planted }),
        )
        .await;
        assert_modeled_failure(case, &reply, 404, "ResourceNotFoundException");
    }
}

/// A key and a value the modelled character class DOES admit are stored as sent, reported
/// back unchanged, and removable by the same string — through `TagStream`, through
/// `CreateStream`, and back out through `UntagStream`.
///
/// The other half of the rule: enforcing the expression must refuse nothing the model
/// admits, including the categories past the ASCII letters of the recorded case.
#[tokio::test]
async fn a_tag_key_and_value_the_modeled_character_class_admits_round_trip() {
    let router = harness();
    let stream = "tag-class-round-trip";
    create_stream(&router, stream).await;

    for (index, (case, text)) in INSIDE_THE_CLASS.iter().enumerate() {
        // The same string on both sides of one pair, so the row covers the key shape and
        // the value shape at once.
        let reply = call(
            &router,
            "/tagStream",
            serde_json::json!({ "StreamName": stream, "Tags": tag_map(&[(text, text)]) }),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: TagStream must accept what the modelled class admits, got {} with \
             {:?}",
            reply.status, reply.body
        );
        let observed = read_tags(&router, case, serde_json::json!({ "StreamName": stream })).await;
        let expected = one_tag(text, text);
        assert_eq!(
            observed, expected,
            "case {case:?}: expected the tag stored as sent {expected:?}, got {observed:?}"
        );

        // The key the tagging half accepted is a key the untagging half takes back.
        let reply = call(
            &router,
            "/untagStream",
            serde_json::json!({ "StreamName": stream, "TagKeyList": [*text] }),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: UntagStream must remove the key TagStream accepted, got {} with {:?}",
            reply.status, reply.body
        );
        let observed = read_tags(&router, case, serde_json::json!({ "StreamName": stream })).await;
        assert!(
            observed.is_empty(),
            "case {case:?}: expected the key removed, got {observed:?}"
        );

        // And the same pair at create time, where the identical map is read.
        let created = format!("tag-class-created-{index}");
        let reply = call(
            &router,
            "/createStream",
            serde_json::json!({ "StreamName": created, "Tags": tag_map(&[(text, text)]) }),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: CreateStream must accept what the modelled class admits, got {} with \
             {:?}",
            reply.status, reply.body
        );
        let observed =
            read_tags(&router, case, serde_json::json!({ "StreamName": created })).await;
        assert_eq!(
            observed, expected,
            "case {case:?}: expected the created stream's tags {expected:?}, got {observed:?}"
        );
    }

    // An empty value, which `TagValue`'s `@length(min: 0)` admits and its expression
    // matches, is still accepted beside the rows above.
    let reply = call(
        &router,
        "/tagStream",
        serde_json::json!({ "StreamName": stream, "Tags": { "marker": "" } }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case \"an empty value\": TagStream failed with {:?}",
        reply.body
    );
    let observed = read_tags(
        &router,
        "an empty value",
        serde_json::json!({ "StreamName": stream }),
    )
    .await;
    assert_eq!(
        observed,
        one_tag("marker", ""),
        "case \"an empty value\": expected the empty value stored, got {observed:?}"
    );
}

/// A tag key outside `TagKey`'s modelled LENGTH band is refused by the map-keyed
/// operations with the same clause the character class is refused with: one refusal
/// naming the whole set a key must satisfy, at each published bound and one past it.
#[tokio::test]
async fn a_tag_key_outside_the_modeled_length_band_is_refused_by_the_map_keyed_operations() {
    let router = harness();
    let stream = "tag-key-length-band";
    create_stream(&router, stream).await;

    let min = kvs::state::MIN_TAG_KEY_LENGTH;
    let max = kvs::state::MAX_TAG_KEY_LENGTH;
    // (case, the key, whether the modelled band admits it): each published bound, one
    // past each of them.
    let rows: Vec<(&str, String, bool)> = vec![
        ("one character below the minimum", "k".repeat(min - 1), false),
        ("at the minimum", "k".repeat(min), true),
        ("at the maximum", "k".repeat(max), true),
        ("one character past the maximum", "k".repeat(max + 1), false),
    ];

    for (case, key, admitted) in &rows {
        let reply = call(
            &router,
            "/tagStream",
            serde_json::json!({
                "StreamName": stream,
                "Tags": tag_map(&[(key.as_str(), "v")])
            }),
        )
        .await;
        if *admitted {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {:?}",
                reply.status, reply.body
            );
            let reply = call(
                &router,
                "/untagStream",
                serde_json::json!({ "StreamName": stream, "TagKeyList": [key.clone()] }),
            )
            .await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: UntagStream failed with {:?}",
                reply.body
            );
        } else {
            assert_modeled_failure(case, &reply, 400, "InvalidArgumentException");
            let stated = message(&reply.body);
            assert!(
                stated.contains("Map keys must satisfy constraint:"),
                "case {case:?}: expected the map-key clause, got {stated:?}"
            );
        }
    }
}

/// The tagging surfaces that reach `TagKey`/`TagValue` through a STRUCTURE member —
/// `TagResource` and `CreateSignalingChannel`, whose `Tag` carries `Key` and `Value` —
/// refuse the same character class, and write nothing when they do.
///
/// Those members are constrained leaves the request walk reads, so the rule holds there
/// through the boundary rather than through a handler; the rows pin that it holds, so the
/// whole tagging surface admits one set of keys and values.
#[tokio::test]
async fn the_structure_keyed_tagging_surface_refuses_the_same_character_class() {
    let router = harness();
    let arn = create_stream(&router, "tag-structure-class").await;

    for (index, (case, text)) in OUTSIDE_THE_CLASS.iter().enumerate() {
        // The key half, as `Tag$Key`.
        let reply = call(
            &router,
            "/TagResource",
            serde_json::json!({
                "ResourceARN": arn.clone(),
                "Tags": [{ "Key": *text, "Value": "v" }]
            }),
        )
        .await;
        assert_modeled_failure(case, &reply, 400, "InvalidArgumentException");

        // The value half, as `Tag$Value`.
        let reply = call(
            &router,
            "/TagResource",
            serde_json::json!({
                "ResourceARN": arn.clone(),
                "Tags": [{ "Key": "k", "Value": *text }]
            }),
        )
        .await;
        assert_modeled_failure(case, &reply, 400, "InvalidArgumentException");

        // And the same structure at channel-create time.
        let reply = call(
            &router,
            "/createSignalingChannel",
            serde_json::json!({
                "ChannelName": format!("tag-structure-channel-{index}"),
                "Tags": [{ "Key": *text, "Value": "v" }]
            }),
        )
        .await;
        assert_modeled_failure(case, &reply, 400, "InvalidArgumentException");
    }

    let observed = read_resource_tags(&router, "after the refused structure tags", &arn).await;
    assert!(
        observed.is_empty(),
        "case \"after the refused structure tags\": a refused tag write must store nothing, \
         got {observed:?}"
    );
}

/// RULE: a tag pair `CreateStream` carries is held to the LENGTH bands of the shapes the
/// `ResourceTags` map targets — `TagKey` `@length(min: 1, max: 128)` and `TagValue`
/// `@length(min: 0, max: 256)` — so a pair outside them is refused 400
/// `InvalidArgumentException` and no stream is left behind, while one at each published
/// bound is stored and reported back by `ListTagsForStream`.
///
/// The sibling suite above pins the same bands on the map-keyed tagging operations; these
/// rows are the create, where the map reaches the store for the first time.
#[tokio::test]
async fn create_stream_holds_its_tags_to_the_modeled_length_bands() {
    let router = harness();
    let min_key = kvs::state::MIN_TAG_KEY_LENGTH;
    let max_key = kvs::state::MAX_TAG_KEY_LENGTH;
    let max_value = kvs::state::MAX_TAG_VALUE_LENGTH;

    // (case, the key, the value, whether the modelled bands admit the pair): each
    // published bound of both shapes and one character past each one a string can pass.
    let rows: Vec<(&str, String, String, bool)> = vec![
        (
            "an empty key, one character below TagKey's minimum",
            "k".repeat(min_key - 1),
            "v".to_string(),
            false,
        ),
        (
            "a key at TagKey's minimum",
            "k".repeat(min_key),
            "v".to_string(),
            true,
        ),
        (
            "a key at TagKey's maximum",
            "k".repeat(max_key),
            "v".to_string(),
            true,
        ),
        (
            "a key one character past TagKey's maximum",
            "k".repeat(max_key + 1),
            "v".to_string(),
            false,
        ),
        (
            "an empty value, TagValue's own minimum",
            "k".to_string(),
            String::new(),
            true,
        ),
        (
            "a value at TagValue's maximum",
            "k".to_string(),
            "v".repeat(max_value),
            true,
        ),
        (
            "a value one character past TagValue's maximum",
            "k".to_string(),
            "v".repeat(max_value + 1),
            false,
        ),
        (
            "a value far past TagValue's maximum",
            "k".to_string(),
            "v".repeat(300),
            false,
        ),
    ];

    for (index, (case, key, value, admitted)) in rows.iter().enumerate() {
        // `StreamName`'s modelled pattern is ^[a-zA-Z0-9_.-]+$, so the row index names
        // the stream rather than the prose label.
        let stream = format!("create-tag-length-{index}");
        let reply = call(
            &router,
            "/createStream",
            serde_json::json!({
                "StreamName": &stream,
                "Tags": tag_map(&[(key.as_str(), value.as_str())]),
            }),
        )
        .await;
        if *admitted {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {:?}",
                reply.status, reply.body
            );
            let observed = read_tags(&router, case, serde_json::json!({ "StreamName": &stream }))
                .await;
            let expected = one_tag(key, value);
            assert_eq!(
                observed, expected,
                "case {case:?}: expected the created stream to carry {expected:?}, got \
                 {observed:?}"
            );
        } else {
            assert_modeled_failure(case, &reply, 400, "InvalidArgumentException");
            // A refused create stores nothing, so the stream it named is missing —
            // which is also what keeps a tag outside the bands out of a later listing.
            let reply = call(
                &router,
                "/describeStream",
                serde_json::json!({ "StreamName": &stream }),
            )
            .await;
            assert_modeled_failure(case, &reply, 404, "ResourceNotFoundException");
        }
    }
}
