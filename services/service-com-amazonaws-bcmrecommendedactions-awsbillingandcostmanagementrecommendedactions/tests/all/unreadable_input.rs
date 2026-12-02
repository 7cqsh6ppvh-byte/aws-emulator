// SPDX-License-Identifier: CC0-1.0

//! Every refusal of `ListRecommendedActions`' input states the modelled
//! `ValidationException$reason`, including the refusals of an input this service
//! could not READ.
//!
//! `reason` is REQUIRED by the model and `ValidationExceptionReason` declares one
//! value for each class: `cannotParse` for a value the service could not read at
//! all, `fieldValidationFailed` for one it read and does not accept. So the class a
//! refusal states must follow from whether the value was readable — never from
//! whether the failure happened to have a member-level form the framework could
//! describe.
//!
//! The suite sends RAW request bytes, because the inputs it reasons about are
//! bodies a JSON value cannot express: a member present with the wrong JSON type,
//! and text that is not JSON at all.
//!
//! It also pins what a refusal of an unreadable input may SAY: the class of JSON
//! value that arrived and the modelled type it could not be read into, never the
//! value itself — so two requests differing only in what an unreadable member
//! carried are refused with the same strings, and a refusal names at most the shared
//! number of members ([`service_common::validation::MAX_VIOLATIONS`]), asserted here
//! against the shared crate rather than against a number restated in this file.

use std::sync::Arc;

use aws_smithy_schema::ShapeType;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bcmrecommendedactions_awsbillingandcostmanagementrecommendedactions as bcm;

// The handler's own refusal builder for an input the service could not read, the
// facts it states a member with, and the ceiling this service echoes a caller value
// at — the size the cases below span, because it is where a refusal that DID state a
// caller's value would have started eliding it.
use bcm::ops::list_recommended_actions::{
    cannot_parse_input, ListRecommendedActionsErrorModeled, UnreadableMember, MAX_ECHOED_VALUE,
};

/// The awsJson1_0 target this service answers.
const TARGET: &str = "AWSBillingAndCostManagementRecommendedActions.ListRecommendedActions";

/// A SigV4 `Authorization` header whose credential scope names this service's
/// signing name — the routing signal the router reads. The signature is not
/// checked: request authentication is off for these tests.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261028/us-east-1/bcm-recommended-actions/aws4_request, SignedHeaders=host;x-amz-target, Signature=0000000000000000000000000000000000000000000000000000000000000000";

/// The media type a refusal of the REQUEST announces: the one the model's protocol
/// trait declares (see the `crate::service` module docs).
const REFUSAL_MEDIA_TYPE: &str = "application/x-amz-json-1.0";

/// The `ValidationExceptionReason` values the model publishes
/// (`smithy_query(query="shape", shape="ValidationExceptionReason")`).
const PUBLISHED_REASONS: [&str; 4] = [
    "unknownOperation",
    "cannotParse",
    "fieldValidationFailed",
    "other",
];

/// One emulator: a shared engine, and a router with this service mounted on it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// A fresh emulator, holding the inventory the service computed for this
    /// account.
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(bcm::EmulatedService::new(engine));
        Self { router }
    }

    /// `ListRecommendedActions` with `body` as the payload BYTES, reporting the
    /// status, the announced media type and the parsed payload.
    async fn list_bytes(&self, body: &str) -> (u16, String, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", "bcm-recommended-actions.us-east-1.amazonaws.com")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", TARGET)
            .header("authorization", AUTHORIZATION)
            .body(bytes::Bytes::from(body.as_bytes().to_vec()))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let payload = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or_else(|error| {
                panic!(
                    "response body is not JSON ({error}): {}",
                    String::from_utf8_lossy(response.body())
                )
            })
        };
        (status, content_type, payload)
    }
}

/// The wire error code of a failure response (`__type`, bare or namespaced).
fn error_code(case: &str, body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: error body carries no __type: {body}"));
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// The `reason` a refusal states, asserted to be one the model publishes.
fn reason(case: &str, body: &Value) -> String {
    let stated = body
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a refusal must state a reason, got {body}"));
    assert!(
        PUBLISHED_REASONS.contains(&stated),
        "case {case:?}: expected a modelled reason out of {PUBLISHED_REASONS:?}, got \
         {stated:?} in {body}"
    );
    stated.to_string()
}

/// The member names a refusal's `fieldList` carries, in ascending order so a case
/// does not depend on the order the members were written in.
fn field_names(case: &str, body: &Value) -> Vec<String> {
    let mut names: Vec<String> = body
        .get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a fieldList array, got {body}"))
        .iter()
        .map(|field| {
            field
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a fieldList entry must name its member, got {body}")
                })
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// Assert the shared shape of a refusal: a 400 `ValidationException` in the media
/// type a request refusal announces, carrying a non-empty message and reporting no
/// page.
fn assert_refusal(case: &str, status: u16, media_type: &str, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} with {body}"
    );
    assert_eq!(
        media_type, REFUSAL_MEDIA_TYPE,
        "case {case:?}: expected media type {REFUSAL_MEDIA_TYPE:?}, got {media_type:?} with \
         {body}"
    );
    let code = error_code(case, body);
    assert_eq!(
        code, "ValidationException",
        "case {case:?}: expected a ValidationException, got {code:?} in {body}"
    );
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a refusal must state a message, got {body}"));
    assert!(
        !message.is_empty(),
        "case {case:?}: expected a non-empty message, got {message:?} in {body}"
    );
    assert!(
        body.get("recommendedActions").is_none(),
        "case {case:?}: a refused request must not report a page, got {body}"
    );
}

/// One unreadable-input case: the raw body, and the input members whose values the
/// refusal must name.
struct UnreadableCase {
    case: &'static str,
    body: &'static str,
    members: Vec<&'static str>,
}

/// A member present with a value of a JSON type the member cannot hold, for each
/// member of the input shape (`smithy_query(query="operation",
/// operation="ListRecommendedActions")`: `filter`, `maxResults`, `nextToken`) and
/// for the shapes nested under `filter`. The rows differ along the member, the JSON
/// type sent, the depth the unreadable value sits at, and how many members are
/// unreadable at once.
fn unreadable_cases() -> Vec<UnreadableCase> {
    vec![
        UnreadableCase {
            case: "maxResults as a string",
            body: r#"{"maxResults": "ten"}"#,
            members: vec!["maxResults"],
        },
        UnreadableCase {
            case: "maxResults as a boolean",
            body: r#"{"maxResults": true}"#,
            members: vec!["maxResults"],
        },
        UnreadableCase {
            case: "maxResults as an array",
            body: r#"{"maxResults": [1]}"#,
            members: vec!["maxResults"],
        },
        UnreadableCase {
            case: "maxResults as a fraction",
            body: r#"{"maxResults": 1.5}"#,
            members: vec!["maxResults"],
        },
        UnreadableCase {
            case: "nextToken as a number",
            body: r#"{"nextToken": 7}"#,
            members: vec!["nextToken"],
        },
        UnreadableCase {
            case: "nextToken as an object",
            body: r#"{"nextToken": {"offset": 1}}"#,
            members: vec!["nextToken"],
        },
        UnreadableCase {
            case: "filter as an array",
            body: r#"{"filter": []}"#,
            members: vec!["filter"],
        },
        UnreadableCase {
            case: "filter.actions as a number",
            body: r#"{"filter": {"actions": 7}}"#,
            members: vec!["filter"],
        },
        UnreadableCase {
            case: "an action's values as a string",
            body: r#"{"filter": {"actions": [
                {"key": "FEATURE", "matchOption": "EQUALS", "values": "BUDGETS"}
            ]}}"#,
            members: vec!["filter"],
        },
        UnreadableCase {
            case: "an action's key as a number",
            body: r#"{"filter": {"actions": [
                {"key": 1, "matchOption": "EQUALS", "values": ["BUDGETS"]}
            ]}}"#,
            members: vec!["filter"],
        },
        UnreadableCase {
            case: "a filter value as a number",
            body: r#"{"filter": {"actions": [
                {"key": "FEATURE", "matchOption": "EQUALS", "values": [7]}
            ]}}"#,
            members: vec!["filter"],
        },
        UnreadableCase {
            case: "two unreadable members at once",
            body: r#"{"maxResults": "ten", "nextToken": 7}"#,
            members: vec!["maxResults", "nextToken"],
        },
        UnreadableCase {
            case: "three unreadable members at once",
            body: r#"{"filter": 1, "maxResults": "ten", "nextToken": 7}"#,
            members: vec!["filter", "maxResults", "nextToken"],
        },
        UnreadableCase {
            case: "an unreadable member beside a readable one",
            body: r#"{"maxResults": "ten", "nextToken": "0123"}"#,
            members: vec!["maxResults"],
        },
        UnreadableCase {
            case: "an unreadable member beside a key the model does not declare",
            body: r#"{"notAModelledMember": [1, 2], "maxResults": "ten"}"#,
            members: vec!["maxResults"],
        },
    ]
}

#[tokio::test]
async fn a_member_the_service_cannot_read_is_refused_as_cannot_parse_naming_that_member() {
    let emulator = Emulator::new();

    for UnreadableCase {
        case,
        body,
        members,
    } in unreadable_cases()
    {
        let (status, media_type, payload) = emulator.list_bytes(body).await;
        assert_refusal(case, status, &media_type, &payload);

        let stated = reason(case, &payload);
        assert_eq!(
            stated, "cannotParse",
            "case {case:?}: expected reason cannotParse for a value the service could not \
             read, got {stated:?} in {payload}"
        );

        let mut expected: Vec<String> = members.iter().map(|name| (*name).to_string()).collect();
        expected.sort();
        let named = field_names(case, &payload);
        assert_eq!(
            named, expected,
            "case {case:?}: expected the refusal to name {expected:?}, got {named:?} in \
             {payload}"
        );
        for field in payload
            .get("fieldList")
            .and_then(Value::as_array)
            .unwrap_or(&Vec::new())
        {
            let message = field.get("message").and_then(Value::as_str).unwrap_or("");
            assert!(
                !message.is_empty(),
                "case {case:?}: each named member must say why it failed, got {field}"
            );
        }
    }
}

#[tokio::test]
async fn a_body_that_names_no_member_is_still_refused_as_cannot_parse() {
    let emulator = Emulator::new();

    // Bodies with nothing member-level to name: a JSON value that is not this
    // input's object, and text that is not JSON at all. `fieldList` is optional in
    // the model, so a refusal with no member to name carries none — but `reason` is
    // required, so it is stated all the same.
    let cases: Vec<(&str, &str)> = vec![
        ("an array", "[1, 2]"),
        ("a string", "\"ten\""),
        ("a number", "7"),
        ("a boolean", "true"),
        ("an unterminated object", "{\"maxResults\": 1"),
        ("a truncated member", "{\"maxResults\":"),
        ("a bare brace", "{"),
        ("text that is not JSON", "not json at all"),
        ("an object key that is not a string", "{1: 2}"),
    ];

    for (case, body) in cases {
        let (status, media_type, payload) = emulator.list_bytes(body).await;
        assert_refusal(case, status, &media_type, &payload);

        let stated = reason(case, &payload);
        assert_eq!(
            stated, "cannotParse",
            "case {case:?}: expected reason cannotParse for a body the service could not \
             read, got {stated:?} in {payload}"
        );
        assert!(
            payload.get("fieldList").is_none(),
            "case {case:?}: a refusal that names no member must carry no fieldList, got \
             {payload}"
        );
    }
}

#[tokio::test]
async fn a_value_the_service_reads_and_refuses_still_states_field_validation_failed() {
    let emulator = Emulator::new();

    // The other side of the rule: these values ARE readable — the service read them
    // and refused what they say — so they keep the member-level reason, which is what
    // tells a client the difference between a value to re-type and a value to change.
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        (
            "maxResults below the published range",
            r#"{"maxResults": 0}"#,
            vec!["maxResults"],
        ),
        (
            "maxResults above the published range",
            r#"{"maxResults": 1001}"#,
            vec!["maxResults"],
        ),
        (
            "an action key outside the published set",
            r#"{"filter": {"actions": [
                {"key": "NOT_A_REAL_FILTER_KEY", "matchOption": "EQUALS", "values": ["BUDGETS"]}
            ]}}"#,
            vec!["filter.actions.1.member.key"],
        ),
        (
            "an empty values list",
            r#"{"filter": {"actions": [
                {"key": "FEATURE", "matchOption": "EQUALS", "values": []}
            ]}}"#,
            vec!["filter.actions.1.member.values"],
        ),
    ];

    for (case, body, members) in cases {
        let (status, media_type, payload) = emulator.list_bytes(body).await;
        assert_refusal(case, status, &media_type, &payload);

        let stated = reason(case, &payload);
        assert_eq!(
            stated, "fieldValidationFailed",
            "case {case:?}: expected reason fieldValidationFailed for a value the service \
             read, got {stated:?} in {payload}"
        );
        let mut expected: Vec<String> = members.iter().map(|name| (*name).to_string()).collect();
        expected.sort();
        let named = field_names(case, &payload);
        assert_eq!(
            named, expected,
            "case {case:?}: expected the refusal to name {expected:?}, got {named:?} in \
             {payload}"
        );
    }
}

#[tokio::test]
async fn a_readable_input_is_still_served() {
    let emulator = Emulator::new();

    // The refusal paths must not claim a request they have nothing to refuse: every
    // row below is readable and within every modelled constraint, including the
    // bounds of `maxResults` and a body that names no member at all.
    let cases: Vec<(&str, &str)> = vec![
        ("an empty object", "{}"),
        ("an empty body", ""),
        ("the lowest page size", r#"{"maxResults": 1}"#),
        ("the highest page size", r#"{"maxResults": 1000}"#),
        (
            "a filter",
            r#"{"filter": {"actions": [
                {"key": "SEVERITY", "matchOption": "NOT_EQUALS", "values": ["CRITICAL"]}
            ]}}"#,
        ),
        (
            "a key the model does not declare",
            r#"{"notAModelledMember": [1, 2]}"#,
        ),
    ];

    for (case, body) in cases {
        let (status, _, payload) = emulator.list_bytes(body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {payload}"
        );
        assert!(
            payload.get("recommendedActions").is_some(),
            "case {case:?}: expected a reported page, got {payload}"
        );
    }
}

/// The `ValidationException` the handler states for an input it could not READ.
///
/// Built by calling that builder directly, which is the function the input validator
/// calls for that class (`src/service.rs`).
fn cannot_parse(case: &str, members: &[UnreadableMember]) -> bcm::ops::types::ValidationException {
    match cannot_parse_input(members) {
        ListRecommendedActionsErrorModeled::ValidationException(stated) => stated,
        other => panic!("case {case:?}: expected a ValidationException, got {other:?}"),
    }
}

/// The `message` of a refusal, and the `message` of each of its `fieldList` entries
/// in the order the body lists them: every string a client surfaces and matches on.
fn stated_messages(case: &str, body: &Value) -> (String, Vec<String>) {
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a refusal must state a message, got {body}"))
        .to_string();
    let clauses = body
        .get("fieldList")
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .map(|field| {
                    field
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: an entry must say why it failed, got {body}")
                        })
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    (message, clauses)
}

/// One refusal of a member this service could not read: the member the refusal must
/// name, the value the request carried in it, and the sentence the refusal states
/// about it.
struct ClassCase {
    case: &'static str,
    member: &'static str,
    value: Value,
    sentence: &'static str,
}

/// The sentences a refusal of an unreadable member may state, over the members this
/// input declares.
///
/// The CLASS names and the sentence are the shared ones every service in this tree
/// states for a value the member it is bound to cannot be read from
/// (`service_common::json_wire_values`: `json_value_class` for the class,
/// `coercion_message` for the sentence, which spells the modelled type with its
/// grammatical article). The modelled type of each member comes from the model
/// (`smithy_query(query="operation", operation="ListRecommendedActions")`:
/// `maxResults` targets `MaxResults`, an integer; `nextToken` targets `NextToken`, a
/// string; `filter` targets `RequestFilter`, a structure).
///
/// The rows differ along the member, its modelled type, the JSON class sent, the
/// MAGNITUDE and length of the value within one class (a number no 32-bit integer
/// holds, one just past its width, a negative one, a fraction; a short string and a
/// long one), and the DEPTH the unreadable value sits at — a value nested inside a
/// member whose own value does read is stated as the carrier it is, because a member
/// schema carries its target's kind and not its target's schema.
fn class_cases() -> Vec<ClassCase> {
    vec![
        ClassCase {
            case: "maxResults as a short string",
            member: "maxResults",
            value: json!("ten"),
            sentence: "STRING_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as a long string",
            member: "maxResults",
            value: json!("ten thousand and one, written out at length".repeat(40)),
            sentence: "STRING_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as a boolean",
            member: "maxResults",
            value: json!(true),
            sentence: "BOOLEAN_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as an array",
            member: "maxResults",
            value: json!([1]),
            sentence: "ARRAY_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as an object",
            member: "maxResults",
            value: json!({"size": 1}),
            sentence: "OBJECT_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as a fraction",
            member: "maxResults",
            value: json!(1.5),
            sentence: "NUMBER_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as a number far past the width of an integer",
            member: "maxResults",
            value: json!(99_999_999_999_999_i64),
            sentence: "NUMBER_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as the number one past the width of an integer",
            member: "maxResults",
            value: json!(i64::from(i32::MAX) + 1),
            sentence: "NUMBER_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "maxResults as a negative number past the width of an integer",
            member: "maxResults",
            value: json!(i64::from(i32::MIN) - 1),
            sentence: "NUMBER_VALUE can not be converted to an Integer",
        },
        ClassCase {
            case: "nextToken as a number",
            member: "nextToken",
            value: json!(7),
            sentence: "NUMBER_VALUE can not be converted to a String",
        },
        ClassCase {
            case: "nextToken as a boolean",
            member: "nextToken",
            value: json!(false),
            sentence: "BOOLEAN_VALUE can not be converted to a String",
        },
        ClassCase {
            case: "nextToken as an object",
            member: "nextToken",
            value: json!({"offset": 1}),
            sentence: "OBJECT_VALUE can not be converted to a String",
        },
        ClassCase {
            case: "nextToken as an array",
            member: "nextToken",
            value: json!(["0123"]),
            sentence: "ARRAY_VALUE can not be converted to a String",
        },
        ClassCase {
            case: "filter as an array",
            member: "filter",
            value: json!([]),
            sentence: "ARRAY_VALUE can not be converted to a Structure",
        },
        ClassCase {
            case: "filter as a number",
            member: "filter",
            value: json!(1),
            sentence: "NUMBER_VALUE can not be converted to a Structure",
        },
        ClassCase {
            case: "filter as a string",
            member: "filter",
            value: json!("BUDGETS"),
            sentence: "STRING_VALUE can not be converted to a Structure",
        },
        ClassCase {
            case: "an unreadable value one level inside filter",
            member: "filter",
            value: json!({"actions": 7}),
            sentence: "OBJECT_VALUE carries a value that can not be read",
        },
        ClassCase {
            case: "an unreadable value three levels inside filter",
            member: "filter",
            value: json!({"actions": [
                {"key": 1, "matchOption": "EQUALS", "values": ["BUDGETS"]}
            ]}),
            sentence: "OBJECT_VALUE carries a value that can not be read",
        },
        ClassCase {
            case: "a long unreadable value nested inside filter",
            member: "filter",
            value: json!({"actions": [
                {"key": "FEATURE", "matchOption": "EQUALS",
                 "values": "BUDGETS, and every other feature there is".repeat(40)}
            ]}),
            sentence: "OBJECT_VALUE carries a value that can not be read",
        },
    ]
}

#[tokio::test]
async fn a_cannot_parse_refusal_states_the_class_of_the_value_and_not_the_value() {
    let emulator = Emulator::new();

    for ClassCase {
        case,
        member,
        value,
        sentence,
    } in class_cases()
    {
        let body = serde_json::to_string(&json!({member: value})).expect("serialize the body");
        let (status, media_type, payload) = emulator.list_bytes(&body).await;
        assert_refusal(case, status, &media_type, &payload);

        let stated = reason(case, &payload);
        assert_eq!(
            stated, "cannotParse",
            "case {case:?}: expected reason cannotParse, got {stated:?} in {payload}"
        );
        let named = field_names(case, &payload);
        assert_eq!(
            named,
            vec![member.to_string()],
            "case {case:?}: expected the refusal to name {member:?}, got {named:?} in {payload}"
        );

        // The member's own entry states the requirement alone and names no path (its
        // `name` member already does); the summary names the path and the same
        // requirement. Neither states the value the request sent.
        let (message, clauses) = stated_messages(case, &payload);
        assert_eq!(
            clauses,
            vec![sentence.to_string()],
            "case {case:?}: expected the entry to state {sentence:?}, got {clauses:?}"
        );
        let expected =
            format!("The request could not be read. Value at '{member}' is not readable: {sentence}.");
        assert_eq!(
            message, expected,
            "case {case:?}: expected the summary {expected:?}, got {message:?}"
        );
    }
}

/// Values differing along what a refusal must not vary with: byte length (well under
/// the ceiling [`MAX_ECHOED_VALUE`] this service holds an echoed value to, just under
/// it, at it, just past it, many times it — rounded up to a whole character, so each
/// case states the length it actually sent) and encoding (ASCII, 3-byte and 4-byte
/// characters, which a refusal that stated a prefix of the value would cut at
/// different lengths).
fn request_values() -> Vec<(String, String)> {
    let mut values = Vec::new();
    for (length, bytes) in [
        ("well under the ceiling", 3_usize),
        ("one byte under the ceiling", MAX_ECHOED_VALUE - 1),
        ("exactly at the ceiling", MAX_ECHOED_VALUE),
        ("one byte past the ceiling", MAX_ECHOED_VALUE + 1),
        ("many times the ceiling", MAX_ECHOED_VALUE * 20),
    ] {
        for (encoding, unit) in [
            ("ascii", "K"),
            ("3-byte characters", "\u{20ac}"),
            ("4-byte characters", "\u{1f9fe}"),
        ] {
            values.push((
                format!("a value {length} in {encoding}"),
                unit.repeat(bytes.div_ceil(unit.len())),
            ));
        }
    }
    values
}

#[tokio::test]
async fn no_string_a_refusal_states_is_sized_by_the_request() {
    let emulator = Emulator::new();

    // A refusal of this input states no value the request carried, so no string in
    // it can be sized by the request: whatever a member carried, the refusal of that
    // member is the SAME body — which is what lets a client match the message
    // exactly. Both classes the modelled `reason` draws are here, because the rule is
    // about how this service words a refusal and not about which layer found the
    // fault: a value it could not read, and a value it read and refused.
    #[allow(clippy::type_complexity)]
    let families: Vec<(&str, &str, fn(&str) -> Value)> = vec![
        (
            "a maxResults the service cannot read",
            "cannotParse",
            |value: &str| json!({"maxResults": value}),
        ),
        (
            "a filter key outside the published set",
            "fieldValidationFailed",
            |value: &str| {
                json!({"filter": {"actions": [
                    {"key": value, "matchOption": "EQUALS", "values": ["BUDGETS"]}
                ]}})
            },
        ),
    ];

    for (family, expected_reason, body_of) in families {
        let mut reference: Option<(String, Value)> = None;
        for (label, value) in request_values() {
            let case = format!("{family}: {label} ({} bytes)", value.len());
            let body = serde_json::to_string(&body_of(&value)).expect("serialize the body");
            let (status, media_type, payload) = emulator.list_bytes(&body).await;
            assert_refusal(&case, status, &media_type, &payload);

            let stated = reason(&case, &payload);
            assert_eq!(
                stated, expected_reason,
                "case {case:?}: expected reason {expected_reason:?}, got {stated:?} in {payload}"
            );

            // Nothing of the value is stated: not the value, and not a prefix of it
            // on any character boundary.
            let rendered = payload.to_string();
            let prefix: String = value.chars().take(2).collect();
            assert!(
                !rendered.contains(&prefix),
                "case {case:?}: expected the refusal to state nothing of the value, got \
                 {rendered}"
            );
            // Nor its SIZE: a refusal that elided the value would state the byte
            // count it elided, which no fixed sentence of this service carries.
            if value.len() > MAX_ECHOED_VALUE {
                assert!(
                    !rendered.contains(&value.len().to_string()),
                    "case {case:?}: expected the refusal to state nothing of the value's \
                     size, got {rendered}"
                );
            }
            // And it is the same body whatever the value was: one string a client can
            // match, for every value of this family.
            match &reference {
                None => reference = Some((case.clone(), payload)),
                Some((first, expected)) => assert_eq!(
                    &payload, expected,
                    "case {case:?}: expected the same refusal as {first:?}, got {payload}"
                ),
            }
        }
    }
}

#[test]
fn a_refusal_names_at_most_the_shared_number_of_members() {
    // Each named member is stated into the body as an entry carrying its own name
    // and clause, so the COUNT is what turns a request-chosen number of unreadable
    // members into an arbitrarily large refusal. The ceiling is the SHARED one the
    // framework's constraint walk itself stops collecting at, read from the shared
    // crate here rather than restated, so this expectation and the handler's cap
    // cannot disagree. (The other refusal path's cap is pinned on the wire by
    // `tests/all/list_recommended_actions.rs`'s
    // `a_refusal_names_at_most_the_capped_number_of_members`; this is the cap on the
    // unreadable-input path, which that test does not reach.)
    let cap = service_common::validation::MAX_VIOLATIONS;
    for count in [0_usize, 1, 2, cap - 1, cap, cap + 1, cap * 5] {
        let case = format!("{count} unreadable members");
        let members: Vec<UnreadableMember> = (0..count)
            .map(|index| UnreadableMember {
                path: format!("member{index}"),
                class: service_common::json_wire_values::STRING_VALUE,
                unreadable_as: Some(ShapeType::Integer),
            })
            .collect();
        let stated = cannot_parse(&case, &members);
        assert_eq!(
            stated.reason, "cannotParse",
            "case {case:?}: expected reason cannotParse, got {:?}",
            stated.reason
        );
        // The model makes `fieldList` optional where `reason` is required, so a
        // refusal with no member to name carries no list at all.
        let named = stated.field_list.unwrap_or_default();
        assert_eq!(
            named.len(),
            count.min(cap),
            "case {case:?}: expected at most {cap} named members, got {}",
            named.len()
        );
    }
}

