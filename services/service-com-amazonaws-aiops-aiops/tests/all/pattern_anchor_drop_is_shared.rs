// SPDX-License-Identifier: CC0-1.0

//! The anchor drop a `@pattern` clause quotes an expression through is the SHARED one.
//!
//! The rule under test: a Smithy `@pattern` is an unanchored FIND, so the `^`/`$` a model
//! writes at the very ends of the expression are how it demands a whole-string match
//! rather than part of the grammar a caller has to satisfy — and this service quotes the
//! expression with those two ends decided INDEPENDENTLY, each end's drop performed by the
//! one shared rendering in `service_common::validation` rather than by a rule restated in
//! this crate. The expression a clause quotes is therefore
//! `unanchored_at_the_close(unanchored_at_the_open(declared))`, except for the one member
//! whose live class this service publishes wider than the model's, which keeps its
//! override.
//!
//! No response byte changes: every row below is the text the recordings show, expressed as
//! the shared home renders it, so a rewording on either side fails here instead of
//! drifting silently.
//!
//! The expression rows differ along what the rule generalises over — which END the model
//! anchors (both, only the open, only the close, neither), whether a trailing `$` is
//! ESCAPED (and whether the backslash before it is itself escaped), whether the anchors
//! sit around the model's own branches instead of around the whole expression, and the
//! empty body an anchor pair alone leaves. The wire rows drive the real path — the
//! production `MultiServiceRouter`, restJson1 deserialization, the centralized constraint
//! walk and this service's handler-applied key rules — across the operations that reach
//! the rendering: `CreateInvestigationGroup`, `UpdateInvestigationGroup` and
//! `TagResource`.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_aiops_aiops::state;
use service_common::validation::{unanchored_at_the_close, unanchored_at_the_open};
use service_common::validation_message::{
    map_key_set_requirement, map_value_set_requirement, requirement,
};
use smithy_server_runtime::{MultiServiceRouter, ViolationKind};

/// The Region every request below signs for.
const REGION: &str = "us-west-2";

/// A role ARN that satisfies the modelled `RoleArn`
/// (`smithy_query(query="shape",shape="RoleArn")`: `@length` 20..2048, `@pattern`
/// `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// An SNS topic ARN a `chatbotNotificationChannel` entry may be keyed by, satisfying the
/// modelled `SNSTopicArn` (`smithy_query(query="shape",shape="SNSTopicArn")`: `@length`
/// 20..2048, `@pattern` `^arn:.*$`).
const TOPIC_ARN: &str = "arn:aws:sns:us-west-2:000000000000:my-private-topic";

/// A configuration ARN satisfying the modelled `ChatConfigurationArn`
/// (`smithy_query(query="shape",shape="ChatConfigurationArn")`: `@length` 20..2048,
/// `@pattern` `^arn:.*$`), so a row breaking a KEY rule breaks nothing else.
const CHAT_ARN: &str = "arn:aws:chatbot::000000000000:chat-configuration/slack-channel/ops";

/// The error code every constraint refusal carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `TagKey`'s modelled constraints (`smithy_query(query="shape",shape="TagKey")`:
/// `@length` 1..128, `@pattern` `^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$`).
const TAG_KEY_MIN_LENGTH: i64 = 1;
const TAG_KEY_MAX_LENGTH: i64 = 128;
const MODEL_TAG_KEY_PATTERN: &str = r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$";

/// `TagValue`'s modelled constraints (`smithy_query(query="shape",shape="TagValue")`:
/// `@length` 1..256, `@pattern` `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`).
const TAG_VALUE_MIN_LENGTH: i64 = 1;
const TAG_VALUE_MAX_LENGTH: i64 = 256;
const MODEL_TAG_VALUE_PATTERN: &str = r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$";

/// The `@length` `SNSTopicArn` declares, the bound bundled beside its character class.
const TOPIC_ARN_MIN_LENGTH: i64 = 20;
const TOPIC_ARN_MAX_LENGTH: i64 = 2048;

/// The `@pattern` every ARN shape of this model declares, as the model writes it.
const MODEL_ARN_PATTERN: &str = r"^arn:.*$";

/// `name`'s modelled `@pattern`
/// (`smithy_query(query="shape",shape="StringWithPatternAndLengthLimits")`), the one
/// expression this service publishes a WIDER form of rather than the model's own.
const MODEL_NAME_PATTERN: &str = r"^[\-_A-Za-z0-9\[\]\(\)\{\}\.: ]+$";

/// The class this service's recorded refusals quote for `name`: the modelled class plus
/// `!`, `?`, `@` and `;`, and without the anchors.
const SERVICE_NAME_PATTERN: &str = r"[\-_A-Za-z0-9\[\]\(\)\{\}\.:!?@; ]+";

/// Every expression this model declares as the MODEL writes it, so a row can assert that
/// no refusal quotes the anchored text.
const ANCHORED_MODEL_PATTERNS: &[&str] = &[
    MODEL_ARN_PATTERN,
    MODEL_TAG_KEY_PATTERN,
    MODEL_TAG_VALUE_PATTERN,
    MODEL_NAME_PATTERN,
];

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_aiops_aiops::EmulatedService::new(
        engine,
    ));
    router
}

/// A request signed for `aiops` in [`REGION`], the signal the router routes on.
fn request(method: &str, uri: &str, body: Option<&Value>) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("aiops.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDAIOPSTEST/20260101/{REGION}/aiops/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status, error code and `message` of one call.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, String, String) {
    let response = router.dispatch(request(method, uri, body)).await;
    let status = response.status().as_u16();
    let header_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(header_type)
        .unwrap_or_default()
        // An error `__type` may be namespaced (`com.amazonaws.aiops#Foo`).
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (status, code, message)
}

/// Percent-encode a value for use as one `@httpLabel` path segment, which is what an SDK
/// does: a non-greedy label may not carry a raw `/`.
fn label(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '/' => "%2F".to_string(),
            ' ' => "%20".to_string(),
            ':' => "%3A".to_string(),
            other => other.to_string(),
        })
        .collect()
}

/// A `CreateInvestigationGroup` body carrying `members` beside the required ones.
fn create_body(members: Vec<(&str, Value)>) -> Value {
    let mut body = Map::new();
    body.insert("name".to_string(), json!("anchor-drop"));
    body.insert("roleArn".to_string(), json!(ROLE_ARN));
    for (member, value) in members {
        body.insert(member.to_string(), value);
    }
    Value::Object(body)
}

/// The expression a clause quotes for the modelled `declared`, as the SHARED module
/// renders it: the two ends decided independently, neither rule spelled here.
fn shared_rendering(declared: &str) -> String {
    unanchored_at_the_close(&unanchored_at_the_open(declared))
}

/// The requirements `TagKey` states, as a clause bundles them.
fn tag_key_requirements() -> Vec<String> {
    vec![
        requirement(ViolationKind::MaxLength(TAG_KEY_MAX_LENGTH)),
        requirement(ViolationKind::MinLength(TAG_KEY_MIN_LENGTH)),
        requirement(ViolationKind::Pattern(shared_rendering(
            MODEL_TAG_KEY_PATTERN,
        ))),
    ]
}

/// The requirements `TagValue` states, as a clause bundles them.
fn tag_value_requirements() -> Vec<String> {
    vec![
        requirement(ViolationKind::MaxLength(TAG_VALUE_MAX_LENGTH)),
        requirement(ViolationKind::MinLength(TAG_VALUE_MIN_LENGTH)),
        requirement(ViolationKind::Pattern(shared_rendering(
            MODEL_TAG_VALUE_PATTERN,
        ))),
    ]
}

/// The requirements `SNSTopicArn` states, as a clause bundles them.
fn topic_key_requirements() -> Vec<String> {
    vec![
        requirement(ViolationKind::MaxLength(TOPIC_ARN_MAX_LENGTH)),
        requirement(ViolationKind::MinLength(TOPIC_ARN_MIN_LENGTH)),
        requirement(ViolationKind::Pattern(shared_rendering(MODEL_ARN_PATTERN))),
    ]
}

/// One wire row: the case, the request, and the message the service must answer with.
struct Case {
    name: &'static str,
    method: &'static str,
    uri: String,
    body: Value,
    expected: String,
}

#[tokio::test]
async fn the_expression_a_clause_quotes_is_the_shared_anchor_drop() {
    // Rows: which END the model anchors, how an escape changes what the closing `$` is,
    // anchors the model writes around its own branches rather than around the whole
    // expression, and the two expressions this model actually declares.
    for (case, declared, expected) in [
        ("both ends anchored, the form this model declares", r"^arn:.*$", "arn:.*"),
        ("only the open anchored", r"^arn:.*", "arn:.*"),
        ("only the close anchored", r"arn:.*$", "arn:.*"),
        ("neither end anchored", r"[a-z]{1,4}", r"[a-z]{1,4}"),
        ("an escaped trailing dollar is a literal, not an anchor", r"^costs\$", r"costs\$"),
        ("the backslash before the closing anchor is itself escaped", r"^costs\\$", r"costs\\"),
        ("anchors around the model's own branches", r"(^a$)|(^b$)", r"(^a$)|(^b$)"),
        ("an anchor pair around a top-level alternation", r"^a|b$", r"a|b"),
        ("an anchor pair around nothing", r"^$", ""),
        (
            "the tag-key class this model declares",
            MODEL_TAG_KEY_PATTERN,
            r"([\p{L}\p{Z}\p{N}_.:/=+\-@]+)",
        ),
        (
            "the tag-value class this model declares",
            MODEL_TAG_VALUE_PATTERN,
            r"([\p{L}\p{Z}\p{N}_.:/=+\-@]*)",
        ),
    ] {
        let actual = state::applied_pattern(declared);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        // And it is the SHARED rendering that produced it, not a rule this crate spells:
        // a reword on either side breaks this row rather than drifting silently.
        let shared = shared_rendering(declared);
        assert_eq!(
            actual, shared,
            "case {case:?}: expected the shared rendering {shared:?}, got {actual:?}"
        );
    }

    // The one member whose live class is wider than the model's keeps its published
    // override, which the anchor drop never reaches: the override is the expression
    // itself, anchors and all already decided by what this service publishes.
    let applied = state::applied_pattern(MODEL_NAME_PATTERN);
    assert_eq!(
        applied, SERVICE_NAME_PATTERN,
        "case {:?}: expected {SERVICE_NAME_PATTERN:?}, got {applied:?}",
        "the published name class"
    );
    let dropped = shared_rendering(MODEL_NAME_PATTERN);
    assert_ne!(
        applied, dropped,
        "case {:?}: the override must win over the anchor drop {dropped:?}, got {applied:?}",
        "the published name class"
    );
}

#[tokio::test]
async fn every_operation_quoting_an_expression_quotes_it_through_the_shared_drop() {
    let router = emulator();

    // A key outside the modelled key class, used by the rows that drive the
    // handler-applied key rule; `*` is in none of this model's key classes.
    let bad_tag_key = "no*stars*here";
    // Long enough to satisfy `SNSTopicArn`'s `@length`, so only its class is broken.
    let bad_topic_key = "sns-topic-but-not-an-arn-at-all";

    let cases = [
        Case {
            name: "CreateInvestigationGroup with a tag key outside its class",
            method: "POST",
            uri: "/investigationGroups".to_string(),
            body: create_body(vec![("tags", json!({ bad_tag_key: "ops" }))]),
            expected: state::validation_message(
                "tags",
                &map_key_set_requirement(&tag_key_requirements()),
            ),
        },
        Case {
            name: "TagResource with a tag key outside its class",
            method: "POST",
            uri: format!("/tags/{}", label(ROLE_ARN)),
            body: json!({ "tags": { bad_tag_key: "ops" } }),
            expected: state::validation_message(
                "tags",
                &map_key_set_requirement(&tag_key_requirements()),
            ),
        },
        Case {
            name: "CreateInvestigationGroup with a channel key outside its class",
            method: "POST",
            uri: "/investigationGroups".to_string(),
            body: create_body(vec![(
                "chatbotNotificationChannel",
                json!({ bad_topic_key: [CHAT_ARN] }),
            )]),
            expected: state::validation_message(
                "chatbotNotificationChannel",
                &map_key_set_requirement(&topic_key_requirements()),
            ),
        },
        Case {
            name: "UpdateInvestigationGroup with a channel key outside its class",
            method: "PATCH",
            uri: "/investigationGroups/no-such-group".to_string(),
            body: json!({ "chatbotNotificationChannel": { bad_topic_key: [CHAT_ARN] } }),
            expected: state::validation_message(
                "chatbotNotificationChannel",
                &map_key_set_requirement(&topic_key_requirements()),
            ),
        },
        Case {
            name: "CreateInvestigationGroup with a tag value outside its class",
            method: "POST",
            uri: "/investigationGroups".to_string(),
            body: create_body(vec![("tags", json!({ "CostCentre": "no*stars*here" }))]),
            expected: state::validation_message(
                "tags",
                &map_value_set_requirement(&tag_value_requirements()),
            ),
        },
        Case {
            name: "CreateInvestigationGroup with a role ARN outside its class",
            method: "POST",
            uri: "/investigationGroups".to_string(),
            body: json!({
                "name": "anchor-drop",
                "roleArn": "not-an-arn-but-long-enough-for-the-bound",
            }),
            expected: state::validation_message(
                "roleArn",
                &requirement(ViolationKind::Pattern(shared_rendering(MODEL_ARN_PATTERN))),
            ),
        },
        Case {
            name: "CreateInvestigationGroup with a name outside the published class",
            method: "POST",
            uri: "/investigationGroups".to_string(),
            body: json!({ "name": "anchor*drop", "roleArn": ROLE_ARN }),
            expected: state::validation_message(
                "name",
                &requirement(ViolationKind::Pattern(SERVICE_NAME_PATTERN.to_string())),
            ),
        },
    ];

    for case in cases {
        let Case {
            name,
            method,
            uri,
            body,
            expected,
        } = case;
        let (status, code, message) = call(&router, method, &uri, Some(&body)).await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected 400, got {status} / {code} / {message:?}"
        );
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {name:?}: expected {VALIDATION_EXCEPTION}, got {code} / {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {name:?}: expected {expected:?}, got {message:?}"
        );
        for declared in ANCHORED_MODEL_PATTERNS {
            assert!(
                !message.contains(declared),
                "case {name:?}: the clause must quote the expression without the anchors \
                 a model spells a whole-string match with, not {declared:?}, got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_expression_the_rendering_admits_is_still_accepted_and_read_back() {
    // The rule is about how a refusal QUOTES an expression, so what the boundary admits
    // must not change: a request whose values every class above admits is stored and read
    // back through `GetInvestigationGroup`.
    let router = emulator();
    let body = create_body(vec![
        ("tags", json!({ "CostCentre-4711": "ops" })),
        (
            "chatbotNotificationChannel",
            json!({ TOPIC_ARN: [CHAT_ARN] }),
        ),
    ]);
    let (status, code, message) = call(&router, "POST", "/investigationGroups", Some(&body)).await;
    assert_eq!(
        status, 201,
        "creating the group: expected 201, got {status} / {code} / {message:?}"
    );

    let response = router
        .dispatch(request("GET", "/investigationGroups", None))
        .await;
    let listed: Value = serde_json::from_slice(&response.into_body()).expect("a JSON body");
    let arn = listed
        .get("investigationGroups")
        .and_then(Value::as_array)
        .and_then(|groups| groups.first())
        .and_then(|group| group.get("arn"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no created group in {listed:?}"))
        .to_string();

    let response = router
        .dispatch(request(
            "GET",
            &format!("/investigationGroups/{}", label(&arn)),
            None,
        ))
        .await;
    let status = response.status().as_u16();
    let group: Value = serde_json::from_slice(&response.into_body()).expect("a JSON body");
    assert_eq!(
        status, 200,
        "reading the group back: expected 200, got {status} / {group:?}"
    );
    assert_eq!(
        group.get("name").and_then(Value::as_str),
        Some("anchor-drop"),
        "reading the group back: expected the stored name, got {group:?}"
    );
    assert_eq!(
        group
            .get("chatbotNotificationChannel")
            .and_then(|channel| channel.get(TOPIC_ARN)),
        Some(&json!([CHAT_ARN])),
        "reading the group back: expected the stored channel, got {group:?}"
    );
}
