// SPDX-License-Identifier: CC0-1.0

//! WHERE this service reports a constraint an ELEMENT of a collection broke, and what the
//! clause about it states — driven over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`, so routing,
//! deserialization and the modelled-constraint validator are all exercised.
//!
//! Three rules, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A constraint violated by an ELEMENT of a list is reported ONCE, at the member the list
//!    sat at — not at the offending element — quoting the whole collection that member held
//!    and requiring the element shape's WHOLE declared set, nested inside
//!    `Member must satisfy constraint: [ … ]`. The rows differ along the operation, the
//!    member, the depth it sits at, how many elements the list carried, which of them
//!    offended, and which constraint each broke.
//! 2. Everything else keeps its own clause and its own path: a scalar member of the request,
//!    a member INSIDE a structure element of a list, and a constraint the COLLECTION ITSELF
//!    broke.
//! 3. A clause quoting a collection whose elements carry a `@sensitive` member states every
//!    element, with the marker that stands for a withheld value in place of each such value
//!    — so the refusal says which parameters were rejected without returning the secrets the
//!    connection was being created with.
//!
//! Every bound and expression the rows expect is the MODEL's, written out here rather than
//! imported, so a wrong constant in the implementation cannot make a row pass. Each is cited
//! on the constant that carries it.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The error code every refused input member of this service answers under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `TargetIdList`'s element shape: `@length 1..64` and
/// `@pattern ^[\.\-_A-Za-z0-9]+$`
/// (`smithy_query(query="shape", shape="TargetIdList")`).
const TARGET_ID_MAX: usize = 64;
const TARGET_ID_MIN: usize = 1;
const TARGET_ID_PATTERN_BODY: &str = r"[\.\-_A-Za-z0-9]+";

/// `TagKeyList`'s element shape `TagKey`: `@length 1..128` and no `@pattern`
/// (`smithy_query(query="shape", shape="TagKeyList")`).
const TAG_KEY_MAX: usize = 128;
const TAG_KEY_MIN: usize = 1;

/// `ReplayDestinationFilters`' element shape `Arn`: `@length 1..1600`
/// (`smithy_query(query="shape", shape="ReplayDestinationFilters")`).
const FILTER_ARN_MAX: usize = 1600;
const FILTER_ARN_MIN: usize = 1;

/// `EventResourceList`'s element shape `EventResource`: `@length 0..2048`
/// (`smithy_query(query="shape", shape="EventResourceList")`).
const EVENT_RESOURCE_MAX: usize = 2048;
const EVENT_RESOURCE_MIN: usize = 0;

/// `RuleName`: `@length 1..64` — the scalar member the control rows use
/// (`smithy_query(query="shape", shape="RuleName")`).
const RULE_NAME_MAX: usize = 64;

/// `TargetIdList` itself: `@length 1..100`, the collection's own bound
/// (`smithy_query(query="shape", shape="TargetIdList")`).
const TARGET_ID_LIST_MIN: usize = 1;

/// `ConnectionHttpParameters`' three parameter lists: `@length 0..100` each
/// (`smithy_query(query="shape", shape="ConnectionHttpParameters")`).
const CONNECTION_PARAMETERS_MAX: usize = 100;

/// What a rendered structure states in place of the value of a member the model marks
/// `@sensitive` — the marker AWS's validation layer prints there.
const WITHHELD: &str = "*** REDACTED ***";

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One `awsJson1_1` call to this service.
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let credential = format!(
        "AKIDTESTTESTTEST/20260101/{REGION}/events/aws4_request, SignedHeaders=host, \
         Signature=0000"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!("AWS4-HMAC-SHA256 Credential={credential}"),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    (status, parsed)
}

/// The wire error code of a failure body (`__type` on awsJson), without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
        .unwrap_or_default()
}

/// The `message` a failure body carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The whole message a refusal of ONE constraint carries: the counted envelope over one
/// clause naming the value, the member and the requirement.
fn one_error(value: &str, member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: {requirement}"
    )
}

/// The requirement a clause states at a COLLECTION member for a constraint its ELEMENTS
/// broke: the element shape's whole declared set, nested.
fn element_set(requirements: &[String]) -> String {
    format!(
        "Member must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The `@length` maximum requirement, as a clause states it.
fn at_most(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

/// The `@length` minimum requirement, as a clause states it.
fn at_least(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// The `@pattern` requirement, as a clause states it: this service publishes an expression
/// without the whole-value anchoring pair the model writes around it
/// (`tests/all/published_pattern_expression.rs` is the rule's own suite).
fn matching(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// A list as the value half of a clause quotes one.
fn quoted_list(elements: &[&str]) -> String {
    format!("[{}]", elements.join(", "))
}

/// RULE 1: a constraint an ELEMENT of a list broke is reported at the member the list sat
/// at, over the element shape's whole set, quoting the whole collection — once, however many
/// elements offended and however many constraints each broke.
#[tokio::test]
async fn an_element_constraint_is_reported_at_the_collection_over_the_whole_element_set() {
    let router = emulator();

    let over_long_id = "i".repeat(TARGET_ID_MAX + 1);
    let over_long_key = "k".repeat(TAG_KEY_MAX + 1);
    let over_long_arn = "a".repeat(FILTER_ARN_MAX + 1);
    let over_long_resource = "r".repeat(EVENT_RESOURCE_MAX + 1);
    let target_id_set = element_set(&[
        at_most(TARGET_ID_MAX),
        at_least(TARGET_ID_MIN),
        matching(TARGET_ID_PATTERN_BODY),
    ]);
    let tag_key_set = element_set(&[at_most(TAG_KEY_MAX), at_least(TAG_KEY_MIN)]);
    let filter_arn_set = element_set(&[at_most(FILTER_ARN_MAX), at_least(FILTER_ARN_MIN)]);
    let event_resource_set =
        element_set(&[at_most(EVENT_RESOURCE_MAX), at_least(EVENT_RESOURCE_MIN)]);

    // (case, operation, request, the whole message the refusal must carry)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "one id past TargetId's maximum",
            "RemoveTargets",
            json!({ "Rule": "a-rule", "Ids": [over_long_id] }),
            one_error(
                &quoted_list(&[over_long_id.as_str()]),
                "ids",
                &target_id_set,
            ),
        ),
        (
            "an empty id, which breaks the element's minimum AND its expression at once",
            "RemoveTargets",
            json!({ "Rule": "a-rule", "Ids": [""] }),
            one_error(&quoted_list(&[""]), "ids", &target_id_set),
        ),
        (
            "three ids with the SECOND outside the expression: the list is quoted in order",
            "RemoveTargets",
            json!({ "Rule": "a-rule", "Ids": ["first", "bad id!", "third"] }),
            one_error(
                &quoted_list(&["first", "bad id!", "third"]),
                "ids",
                &target_id_set,
            ),
        ),
        (
            "two offending ids: one offending member is one validation error",
            "RemoveTargets",
            json!({ "Rule": "a-rule", "Ids": ["bad id!", "also bad!"] }),
            one_error(
                &quoted_list(&["bad id!", "also bad!"]),
                "ids",
                &target_id_set,
            ),
        ),
        (
            "one tag key past TagKey's maximum, whose element shape declares no expression",
            "UntagResource",
            json!({
                "ResourceARN": "arn:aws:events:us-west-2:000000000000:rule/a-rule",
                "TagKeys": [over_long_key],
            }),
            one_error(
                &quoted_list(&[over_long_key.as_str()]),
                "tagKeys",
                &tag_key_set,
            ),
        ),
        (
            "two tag keys, the FIRST empty",
            "UntagResource",
            json!({
                "ResourceARN": "arn:aws:events:us-west-2:000000000000:rule/a-rule",
                "TagKeys": ["", "a-key"],
            }),
            one_error(&quoted_list(&["", "a-key"]), "tagKeys", &tag_key_set),
        ),
        (
            "a filter ARN past Arn's maximum, on a member NESTED inside a structure",
            "StartReplay",
            json!({
                "ReplayName": "a-replay",
                "EventSourceArn": "arn:aws:events:us-west-2:000000000000:archive/an-archive",
                "EventStartTime": 1_767_225_600,
                "EventEndTime": 1_767_229_200,
                "Destination": {
                    "Arn": "arn:aws:events:us-west-2:000000000000:event-bus/default",
                    "FilterArns": [over_long_arn],
                },
            }),
            one_error(
                &quoted_list(&[over_long_arn.as_str()]),
                "destination.filterArns",
                &filter_arn_set,
            ),
        ),
        (
            "an event resource past EventResource's maximum, two collections deep",
            "PutEvents",
            json!({
                "Entries": [{
                    "Source": "com.example",
                    "DetailType": "Thing",
                    "Detail": "{}",
                    "Resources": [over_long_resource],
                }],
            }),
            one_error(
                &quoted_list(&[over_long_resource.as_str()]),
                "entries.1.member.resources",
                &event_resource_set,
            ),
        ),
    ];

    for (case, operation, request, expected) in &rows {
        let (status, refused) = events(&router, operation, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {refused}"
        );
        let code = error_code(&refused);
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?} in {refused}"
        );
        let actual = error_message(&refused);
        assert_eq!(
            &actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE 2: every violation that is NOT a collection element's keeps its own clause and its
/// own member path — a scalar member of the request, a member inside a STRUCTURE element,
/// and a constraint the collection ITSELF broke.
#[tokio::test]
async fn a_violation_that_is_no_elements_keeps_its_own_clause() {
    let router = emulator();

    let over_long_rule = "r".repeat(RULE_NAME_MAX + 1);
    // (case, operation, request, the whole message the refusal must carry)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a scalar member of the request",
            "RemoveTargets",
            json!({ "Rule": over_long_rule, "Ids": ["an-id"] }),
            one_error(&over_long_rule, "rule", &at_most(RULE_NAME_MAX)),
        ),
        (
            "a member INSIDE a structure element, which keeps the element's own path",
            "PutTargets",
            json!({
                "Rule": "a-rule",
                "Targets": [{
                    "Id": "bad id!",
                    "Arn": "arn:aws:sqs:us-west-2:000000000000:a-queue",
                }],
            }),
            one_error(
                "bad id!",
                "targets.1.member.id",
                &matching(TARGET_ID_PATTERN_BODY),
            ),
        ),
        (
            "the COLLECTION's own length, which is not a constraint of its elements",
            "RemoveTargets",
            json!({ "Rule": "a-rule", "Ids": [] }),
            one_error("[]", "ids", &at_least(TARGET_ID_LIST_MIN)),
        ),
    ];

    for (case, operation, request, expected) in &rows {
        let (status, refused) = events(&router, operation, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {refused}"
        );
        let code = error_code(&refused);
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?} in {refused}"
        );
        let actual = error_message(&refused);
        assert_eq!(
            &actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// The value every parameter below carries, and the one every row asserts appears NOWHERE in
/// the refusal: the clause states the marker in its place.
const PARAMETER_VALUE: &str = "a-parameter-value-no-message-may-carry";
/// The API key the connections below are created with — a `@sensitive` member too, so no
/// refusal of this operation may carry it either.
const API_KEY_VALUE: &str = "an-api-key-no-message-may-carry";

/// One `ConnectionHttpParameters` parameter as the request carries it.
fn parameter(index: usize, secret: bool) -> Value {
    json!({
        "Key": format!("x-trace-{index:03}"),
        "Value": PARAMETER_VALUE,
        "IsValueSecret": secret,
    })
}

/// That same parameter as the clause quoting its list prints it: the element shape over every
/// member it declares, with the marker in place of the `@sensitive` value.
fn printed_parameter(shape: &str, index: usize, secret: bool) -> String {
    format!("{shape}(key=x-trace-{index:03}, value={WITHHELD}, isValueSecret={secret})")
}

/// RULE 3: the clause about a parameter list over the count the service accepts quotes the
/// list ELEMENT FOR ELEMENT, with every `@sensitive` value stated as the marker that stands
/// for a withheld one — and no value the request carried appears anywhere in the body.
#[tokio::test]
async fn a_quoted_parameter_list_states_the_marker_in_place_of_each_secret_value() {
    let router = emulator();

    let over_the_bound = CONNECTION_PARAMETERS_MAX + 1;
    // (case, the `ConnectionHttpParameters` member, the shape its elements are, the flag the
    // request sets on each)
    let rows: [(&str, &str, &str, bool); 3] = [
        (
            "header parameters",
            "HeaderParameters",
            "ConnectionHeaderParameter",
            false,
        ),
        (
            "body parameters",
            "BodyParameters",
            "ConnectionBodyParameter",
            true,
        ),
        (
            "query string parameters",
            "QueryStringParameters",
            "ConnectionQueryStringParameter",
            false,
        ),
    ];

    for (case, member, shape, secret) in rows {
        let sent: Vec<Value> = (0..over_the_bound)
            .map(|index| parameter(index, secret))
            .collect();
        let printed: Vec<String> = (0..over_the_bound)
            .map(|index| printed_parameter(shape, index, secret))
            .collect();
        let request = json!({
            "Name": "a-connection",
            "AuthorizationType": "API_KEY",
            "AuthParameters": {
                "ApiKeyAuthParameters": {
                    "ApiKeyName": "x-api-key",
                    "ApiKeyValue": API_KEY_VALUE,
                },
                "InvocationHttpParameters": { member: sent },
            },
        });
        let (status, refused) = events(&router, "CreateConnection", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {refused}"
        );
        let code = error_code(&refused);
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?} in {refused}"
        );
        let quoted: Vec<&str> = printed.iter().map(String::as_str).collect();
        let expected = one_error(
            &quoted_list(&quoted),
            &format!(
                "authParameters.invocationHttpParameters.{}",
                member[..1].to_lowercase() + &member[1..]
            ),
            &at_most(CONNECTION_PARAMETERS_MAX),
        );
        let actual = error_message(&refused);
        assert_eq!(
            &actual, &expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        for withheld in [PARAMETER_VALUE, API_KEY_VALUE] {
            assert!(
                !actual.contains(withheld),
                "case {case:?}: the refusal must carry {WITHHELD:?} rather than {withheld:?}, \
                 got {actual:?}"
            );
        }
    }
}

/// A list INSIDE the count the service accepts is not refused on its count at all: the same
/// request with exactly as many parameters as the bound admits creates the connection, so the
/// rows above are refused by the bound and not by anything else about them.
#[tokio::test]
async fn a_parameter_list_at_the_bound_is_accepted() {
    let router = emulator();

    let sent: Vec<Value> = (0..CONNECTION_PARAMETERS_MAX)
        .map(|index| parameter(index, false))
        .collect();
    let request = json!({
        "Name": "a-connection-at-the-bound",
        "AuthorizationType": "API_KEY",
        "AuthParameters": {
            "ApiKeyAuthParameters": {
                "ApiKeyName": "x-api-key",
                "ApiKeyValue": API_KEY_VALUE,
            },
            "InvocationHttpParameters": { "HeaderParameters": sent },
        },
    });
    let (status, created) = events(&router, "CreateConnection", &request).await;
    assert_eq!(
        status, 200,
        "a list at the bound must be accepted, got {status} {created}"
    );
    let arn = created
        .get("ConnectionArn")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        arn.contains(":connection/a-connection-at-the-bound/"),
        "the created connection must be reported by its ARN, got {created}"
    );
}
