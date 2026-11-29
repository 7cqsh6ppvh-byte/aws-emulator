// SPDX-License-Identifier: CC0-1.0

//! How this service FRAMES an answer that carries no content, and how it frames one that
//! does.
//!
//! The rule under test, in one sentence: an answer at this service's no-content status
//! carries no body bytes and STATES the length it has (`content-length: 0`), whichever
//! operation produced it and whatever the caller sent; an answer that carries content keeps
//! the body its renderer wrote and states that body's own length, never the empty one.
//!
//! Grounding: `smithy_query(query="operation", operation="TagResource,UntagResource")` — the
//! output shapes of both tag writes (`TagResourceResponse`, `UntagResourceResponse`) declare
//! NO member, so restJson1 has no payload to serialize for their successes and the only wire
//! requirement left is the framing of that empty body. They are the two operations of this
//! model whose success is answered at the no-content status
//! (`service_common::no_content_responses::NO_CONTENT_STATUS`, which both state as their
//! `SUCCESS_STATUS`); the framing itself is the status's, applied at the one protocol seam
//! every modelled answer of this service passes through, so it covers an operation added at
//! that status later as well.
//!
//! The suites are TABLES: the rows differ along which write a caller makes, which kind of
//! resource its ARN names, how MANY keys one call carries (one, several, the modelled
//! ceiling), the form of those keys and values, and whether the keys were on the resource to
//! begin with — not one recorded request. Each row also reads the resource's tags back, so
//! the framing under assertion is that of a write that really happened.
//!
//! Every suite drives the real wire path (`MultiServiceRouter::dispatch`), so the modelled
//! constraints, the restJson1 (de)serializers, the `@httpLabel` ARN segment and the
//! `@httpQuery` key list are exercised exactly as a client would exercise them.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::MAX_TAGS_PER_RESOURCE;
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::EmulatedService;
use service_common::no_content_responses::NO_CONTENT_STATUS;
use smithy_server_runtime::MultiServiceRouter;

/// The length an answer carrying no content states for the body it does not carry.
const NO_CONTENT_LENGTH: &str = "0";

/// The one route the three tag operations share (`POST` adds, `GET` lists, `DELETE`
/// removes), with the resource's ARN as its single `@httpLabel` segment.
///
/// SOURCE: `smithy_query(query="operation",
/// operation="TagResource,ListTagsForResource,UntagResource")` — all three are bound to
/// `/v2/tags/{resourceArn}`.
const TAGS: &str = "/v2/tags";

/// The modelled routes these suites drive beside the tag route.
const CREATE_POLICY: &str = "/v2/create-policy";
const CREATE_SERVICE: &str = "/v2/create-service";
const CREATE_SYSTEM: &str = "/v2/create-system";
const GET_POLICY: &str = "/v2/get-policy";

/// The Region these suites sign for, and the account every emulated ARN carries.
const REGION: &str = "us-east-1";
const ACCOUNT: &str = "000000000000";

/// The IAM role `CreateService`'s `@required` `permissionModel` names.
const INVOKER_ROLE: &str = "ResilienceHubRole";

/// `TagKeyList`'s modelled ceiling: the most keys ONE `UntagResource` call may name.
///
/// SOURCE: `smithy_query(query="operation", operation="UntagResource")` — `tagKeys` carries
/// `length {min: 1, max: 50}`.
const MAX_TAG_KEYS_PER_CALL: usize = 50;

/// `TagKey`'s and `TagValue`'s modelled ceilings.
///
/// SOURCE: `smithy_query(query="shape", shape="TagKey,TagValue")` — `length {min: 1, max:
/// 128}` for a key and `length {min: 0, max: 256}` for a value, so the EMPTY string is a
/// value.
const TAG_KEY_MAX_LENGTH: usize = 128;
const TAG_VALUE_MAX_LENGTH: usize = 256;

/// An emulator holding only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header whose credential scope names this service's signing name
/// (`resiliencehub`) and the Region these suites sign for. Signature verification is off for
/// these tests, so the value only has to parse.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY00000000/20260101/{REGION}\
         /resiliencehub/aws4_request, SignedHeaders=host;x-amz-date, \
         Signature=0123456789abcdef"
    )
}

/// What the emulator answered: the status, the framing header under test, and the raw body
/// bytes — which is what the header has to agree with.
#[derive(Debug, Clone)]
struct Answer {
    status: u16,
    content_length: Option<String>,
    body: Vec<u8>,
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("a JSON body serializes"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let content_length = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    Answer {
        status,
        content_length,
        body: response.into_body().to_vec(),
    }
}

/// The characters that travel literally in a path segment or a query value: RFC 3986's
/// unreserved set (the alphanumerics plus `-`, `.`, `_` and `~`).
const URI_COMPONENT: &::percent_encoding::AsciiSet = &::percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// An ARN inside a single `@httpLabel` path segment, or a tag key inside one `@httpQuery`
/// value: everything outside the unreserved set travels percent-encoded, so an ARN stays ONE
/// segment and a key carrying a space or a `:` stays one value.
fn encoded(value: &str) -> String {
    ::percent_encoding::utf8_percent_encode(value, URI_COMPONENT).to_string()
}

/// One kind of resource this service holds and tags: how a row creates one, and the member
/// the create answers its ARN under.
#[derive(Debug, Clone, Copy)]
struct Kind {
    label: &'static str,
    create_route: &'static str,
    member: &'static str,
    arn_member: &'static str,
}

/// Every taggable resource of this store: a resilience policy, a service and a system.
const KINDS: [Kind; 3] = [
    Kind {
        label: "policy",
        create_route: CREATE_POLICY,
        member: "policy",
        arn_member: "policyArn",
    },
    Kind {
        label: "service",
        create_route: CREATE_SERVICE,
        member: "service",
        arn_member: "serviceArn",
    },
    Kind {
        label: "system",
        create_route: CREATE_SYSTEM,
        member: "system",
        arn_member: "systemArn",
    },
];

/// Create one resource of `kind`, named `name`, and answer its ARN.
async fn create(router: &MultiServiceRouter, kind: &Kind, case: &str, name: &str) -> String {
    let body = match kind.label {
        "service" => json!({
            "name": name,
            "regions": [REGION],
            "permissionModel": {"invokerRoleName": INVOKER_ROLE},
        }),
        _ => json!({"name": name}),
    };
    let answer = call(router, "POST", kind.create_route, Some(body)).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: expected HTTP 200 creating a {}, got {} {:?}",
        kind.label,
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    let parsed: Value =
        serde_json::from_slice(&answer.body).expect("a create answers a JSON body");
    parsed[kind.member][kind.arn_member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no {} in {parsed:?}", kind.arn_member))
        .to_string()
}

/// One write a row makes: the keys and values `TagResource` adds, or the keys
/// `UntagResource` removes.
#[derive(Debug, Clone)]
enum Write {
    Add(Vec<(String, String)>),
    Remove(Vec<String>),
}

/// Make `write` against `arn` and answer how it was framed.
async fn write_tags(router: &MultiServiceRouter, arn: &str, write: &Write) -> Answer {
    match write {
        Write::Add(pairs) => {
            let mut tags = Map::new();
            for (key, value) in pairs {
                tags.insert(key.clone(), Value::String(value.clone()));
            }
            call(
                router,
                "POST",
                &format!("{TAGS}/{}", encoded(arn)),
                Some(json!({"tags": Value::Object(tags)})),
            )
            .await
        }
        Write::Remove(keys) => {
            let query = keys
                .iter()
                .map(|key| format!("tagKeys={}", encoded(key)))
                .collect::<Vec<_>>()
                .join("&");
            call(
                router,
                "DELETE",
                &format!("{TAGS}/{}?{query}", encoded(arn)),
                None,
            )
            .await
        }
    }
}

/// Assert that `answer` is framed as one carrying no content: the no-content status, no body
/// bytes at all, and the length it states for that empty body.
fn assert_no_content(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, NO_CONTENT_STATUS,
        "case {case:?}: expected HTTP {NO_CONTENT_STATUS}, got {} {:?}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    assert!(
        answer.body.is_empty(),
        "case {case:?}: an answer carrying no content has no body bytes, got {:?}",
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(
        answer.content_length.as_deref(),
        Some(NO_CONTENT_LENGTH),
        "case {case:?}: expected the answer to state content-length \
         {NO_CONTENT_LENGTH}, got {:?}",
        answer.content_length
    );
}

/// `count` distinct tags, for a row that cares how MANY keys one call carries rather than
/// what they say.
fn many_tags(count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|index| (format!("key-{index}"), format!("value-{index}")))
        .collect()
}

/// The keys of `pairs`.
fn keys_of(pairs: &[(String, String)]) -> Vec<String> {
    pairs.iter().map(|(key, _)| key.clone()).collect()
}

/// The sequences of writes this suite frames, each applied to a resource of its own so the
/// rows are independent of one another.
fn write_rows() -> Vec<(String, Vec<Write>)> {
    let ceiling = many_tags(MAX_TAGS_PER_RESOURCE.min(MAX_TAG_KEYS_PER_CALL));
    let pair = vec![
        ("alpha".to_string(), "one".to_string()),
        ("beta".to_string(), "two".to_string()),
    ];
    let reserved_key = "team name:ops".to_string();
    vec![
        (
            "one key added".to_string(),
            vec![Write::Add(vec![("env".to_string(), "prod".to_string())])],
        ),
        (
            "a key added and then removed".to_string(),
            vec![
                Write::Add(vec![("env".to_string(), "prod".to_string())]),
                Write::Remove(vec!["env".to_string()]),
            ],
        ),
        (
            "a key overwritten with another value".to_string(),
            vec![
                Write::Add(vec![("env".to_string(), "prod".to_string())]),
                Write::Add(vec![("env".to_string(), "staging".to_string())]),
            ],
        ),
        (
            "a key the resource never carried removed".to_string(),
            vec![Write::Remove(vec!["never-set".to_string()])],
        ),
        (
            "the same keys removed twice, the second removing nothing".to_string(),
            vec![
                Write::Add(pair.clone()),
                Write::Remove(keys_of(&pair)),
                Write::Remove(keys_of(&pair)),
            ],
        ),
        (
            format!(
                "as many keys as one call may carry ({}) added and removed",
                ceiling.len()
            ),
            vec![Write::Add(ceiling.clone()), Write::Remove(keys_of(&ceiling))],
        ),
        (
            "a key and a value whose characters the URI reserves".to_string(),
            vec![
                Write::Add(vec![(reserved_key.clone(), "a/b & c=d".to_string())]),
                Write::Remove(vec![reserved_key]),
            ],
        ),
        (
            "a key and a value at their modelled ceilings".to_string(),
            vec![Write::Add(vec![(
                "k".repeat(TAG_KEY_MAX_LENGTH),
                "v".repeat(TAG_VALUE_MAX_LENGTH),
            )])],
        ),
        (
            "a value at TagValue's modelled floor, the empty string".to_string(),
            vec![Write::Add(vec![("blank".to_string(), String::new())])],
        ),
        (
            "a key carrying non-ASCII text".to_string(),
            vec![
                Write::Add(vec![("propriétaire".to_string(), "équipe ☃".to_string())]),
                Write::Remove(vec!["propriétaire".to_string()]),
            ],
        ),
    ]
}

/// The tag map `writes` leave on a resource that started with none.
fn tags_after(writes: &[Write]) -> Map<String, Value> {
    let mut tags = Map::new();
    for write in writes {
        match write {
            Write::Add(pairs) => {
                for (key, value) in pairs {
                    tags.insert(key.clone(), Value::String(value.clone()));
                }
            }
            Write::Remove(keys) => {
                for key in keys {
                    tags.remove(key);
                }
            }
        }
    }
    tags
}

#[tokio::test]
async fn every_no_content_answer_carries_no_body_and_states_its_length() {
    let router = emulator();

    for kind in KINDS {
        for (index, (row, writes)) in write_rows().into_iter().enumerate() {
            let case = format!("a {} with {row}", kind.label);
            let arn = create(
                &router,
                &kind,
                &case,
                &format!("Framed-{}-{index}", kind.label),
            )
            .await;

            for (step, write) in writes.iter().enumerate() {
                let step_case = format!("{case} (write {})", step + 1);
                let answer = write_tags(&router, &arn, write).await;
                assert_no_content(&step_case, &answer);
            }

            // The framing under assertion is that of writes that really happened: the
            // resource's own listing reports what the sequence left on it.
            let listed = call(&router, "GET", &format!("{TAGS}/{}", encoded(&arn)), None).await;
            assert_eq!(
                listed.status,
                200,
                "case {case:?}: expected HTTP 200 from ListTagsForResource, got {} {:?}",
                listed.status,
                String::from_utf8_lossy(&listed.body)
            );
            let parsed: Value =
                serde_json::from_slice(&listed.body).expect("a listing answers a JSON body");
            let expected = Value::Object(tags_after(&writes));
            assert_eq!(
                parsed["tags"], expected,
                "case {case:?}: expected the listing to report {expected:?}, got {:?}",
                parsed["tags"]
            );
        }
    }
}

#[tokio::test]
async fn an_answer_that_carries_content_states_the_length_it_carries() {
    let router = emulator();

    // A live policy to read, and an ARN of the same form naming nothing, so the rows cover
    // both the successes whose output HAS members and the refusals.
    let policy = create(&router, &KINDS[0], "a policy to read", "Carried").await;
    let tagged = write_tags(
        &router,
        &policy,
        &Write::Add(vec![("env".to_string(), "prod".to_string())]),
    )
    .await;
    assert_no_content("tagging the policy under read", &tagged);

    let absent = format!("arn:aws:resiliencehub:{REGION}:{ACCOUNT}:policy/not-there");
    // Below `Arn`'s modelled minimum length of 31, so this one is refused before any handler
    // runs — the other half of the answers that carry content.
    let malformed = "arn:aws:resiliencehub:a";

    let rows: Vec<(&str, &str, String, Option<Value>, u16)> = vec![
        (
            "ListTagsForResource on a tagged policy",
            "GET",
            format!("{TAGS}/{}", encoded(&policy)),
            None,
            200,
        ),
        (
            "GetPolicy",
            "GET",
            format!("{GET_POLICY}?policyArn={}", encoded(&policy)),
            None,
            200,
        ),
        (
            "CreatePolicy",
            "POST",
            CREATE_POLICY.to_string(),
            Some(json!({"name": "Another"})),
            200,
        ),
        (
            "TagResource on an ARN naming nothing",
            "POST",
            format!("{TAGS}/{}", encoded(&absent)),
            Some(json!({"tags": {"env": "prod"}})),
            404,
        ),
        (
            "UntagResource on an ARN naming nothing",
            "DELETE",
            format!("{TAGS}/{}?tagKeys=env", encoded(&absent)),
            None,
            404,
        ),
        (
            "UntagResource with a resourceArn under Arn's modelled minimum length",
            "DELETE",
            format!("{TAGS}/{}?tagKeys=env", encoded(malformed)),
            None,
            400,
        ),
    ];

    for (case, method, uri, body, expected_status) in rows {
        let answer = call(&router, method, &uri, body).await;
        assert_eq!(
            answer.status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert!(
            !answer.body.is_empty(),
            "case {case:?}: this answer carries content, so it has body bytes"
        );
        if let Some(stated) = answer.content_length.as_deref() {
            assert_eq!(
                stated,
                answer.body.len().to_string(),
                "case {case:?}: a stated length must be the length of the body carried \
                 ({} bytes), got {stated:?}",
                answer.body.len()
            );
        }
    }
}
