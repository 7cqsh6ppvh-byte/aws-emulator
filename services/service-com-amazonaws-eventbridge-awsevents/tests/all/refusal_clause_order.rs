// SPDX-License-Identifier: CC0-1.0

//! The ORDER this service states the clauses of one `ValidationException` in, end to end
//! over the wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`)
//! through the real `MultiServiceRouter`.
//!
//! The RULE asserted here: when one request member breaks several of the constraints its
//! shape declares, the refusal states that member's clauses in the order the front door
//! CHECKS the value — the `@length` CEILING on its size first, then the `@pattern`
//! expression it must match, then every other requirement, the `@length` FLOOR included —
//! and the members themselves stay in the order the validating walk reported them. So a
//! value LONGER than its member admits is refused for its size first and its grammar
//! second, and one SHORTER than its member admits for its grammar first and its size
//! second — whichever operation, member and bound value are involved.
//!
//! Nothing but the order is this suite's subject: the envelope (`1 validation error
//! detected: ` for one clause, `<n> validation errors detected: ` over clauses joined with
//! `; `), the value echo, the member path and each requirement sentence are asserted as
//! they already stand, so a change of order cannot quietly reword a clause.
//!
//! The rows span the class rather than one case: they differ along the OPERATION (ten of
//! them), along the MEMBER (a required name, an optional bus name, a name prefix, a home
//! region, a partner account id), along the bound DIRECTION (a `@length` floor and a
//! `@length` ceiling), along the bound VALUE (1, 9, 12, 20, 64) and along the NUMBER of
//! members one request breaks. The controls at the end pin what the order must leave alone:
//! a single-clause refusal, a bound-only refusal, a `@range` refusal and an absent required
//! member.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The error code every input-constraint refusal of this service answers under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `RuleName`'s modelled expression, which `DescribeRule.Name`, `DisableRule.Name`,
/// `ListTargetsByRule.Rule`, `PutRule.Name` and `ListRules.NamePrefix` all target
/// (`smithy_query(query="shape", shape="RuleName")`: `@length 1..64`).
const RULE_NAME_PATTERN: &str = r"^[\.\-_A-Za-z0-9]+$";

/// `ReplayName`'s modelled expression, which `CancelReplay.ReplayName` targets
/// (`smithy_query(query="shape", shape="ReplayName")`: `@length 1..64`).
const REPLAY_NAME_PATTERN: &str = r"^[\.\-_A-Za-z0-9]+$";

/// `EventBusNameOrArn`'s modelled expression, which `DescribeRule.EventBusName` and
/// `DisableRule.EventBusName` target
/// (`smithy_query(query="shape", shape="EventBusNameOrArn")`: `@length 1..1600`).
const EVENT_BUS_NAME_PATTERN: &str =
    r"^(arn:aws[\w-]*:events:[a-z]+-[a-z]+-[\w-]+:[0-9]{12}:event-bus\/)?[/\.\-_A-Za-z0-9]+$";

/// `EventSourceNamePrefix`'s modelled expression, which `ListEventSources.NamePrefix`
/// targets (`smithy_query(query="operation", operation="ListEventSources")`:
/// `@length 1..256`).
const EVENT_SOURCE_NAME_PREFIX_PATTERN: &str = r"^[/\.\-_A-Za-z0-9]+$";

/// `EndpointName`'s modelled expression, which `ListEndpoints.NamePrefix` targets
/// (`smithy_query(query="operation", operation="ListEndpoints")`: `@length 1..64`).
const ENDPOINT_NAME_PATTERN: &str = r"^[\.\-_A-Za-z0-9]+$";

/// `HomeRegion`'s modelled expression, which `ListEndpoints.HomeRegion` targets
/// (`smithy_query(query="operation", operation="ListEndpoints")`: `@length 9..20`) — the
/// one member of these rows whose `@length` floor is not 1 and whose ceiling is not 64.
const HOME_REGION_PATTERN: &str = r"^[\-a-z0-9]+$";

/// `AccountId`'s modelled expression, which `CreatePartnerEventSource.Account` and
/// `DeletePartnerEventSource.Account` target (`smithy_query(query="shape",
/// shape="AccountId")`: `@length 12..12`) — a member whose floor and ceiling are the same
/// twelve characters.
const ACCOUNT_ID_PATTERN: &str = r"^\d{12}$";

/// A partner event source name both partner-event-source rows carry, inside
/// `EventSourceName`'s own expression and bounds, so the only member those rows break is the
/// account id.
const PARTNER_EVENT_SOURCE_NAME: &str = "aws.partner/sim2real/probe";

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

/// One clause of a refusal: the value that was rejected, the member path it sat at and the
/// requirement it failed. Spelled out here rather than imported, so a wrong clause in the
/// implementation cannot make a row pass.
fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The whole message over `clauses`, in the order they are given.
fn envelope(clauses: &[String]) -> String {
    match clauses {
        [only] => format!("1 validation error detected: {only}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// The requirement clause for a `@pattern` violation: the expression quoted as this service
/// publishes it — for every shape in this suite the model's text without the whole-value
/// `^`/`$` pair. It panics on a constant that is not a whole-value expression, so a model
/// text that changed shape fails this suite rather than quietly weakening it.
fn pattern_requirement(model_pattern: &str) -> String {
    let body = model_pattern
        .strip_prefix('^')
        .and_then(|inside| inside.strip_suffix('$'))
        .unwrap_or_else(|| {
            panic!("the modelled pattern {model_pattern:?} must wrap the whole value")
        });
    format!("Member must satisfy regular expression pattern: {body}")
}

/// The requirement clause for a `@length` FLOOR violation.
fn min_length_requirement(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The requirement clause for a `@length` CEILING violation.
fn max_length_requirement(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// Call `operation` with `body` and read back the refusal it answers: the status, the error
/// code and the message.
async fn refused(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, String, String) {
    let (status, answered) = events(router, operation, body).await;
    (
        status,
        error_code(&answered),
        error_message(&answered),
    )
}

/// A value that breaks BOTH its member's expression and one of its member's `@length`
/// bounds is refused with the CEILING clause before the expression clause and the expression
/// clause before the FLOOR clause — over every operation, member, bound direction and bound
/// value below.
#[tokio::test]
async fn one_members_clauses_are_stated_in_the_order_the_value_is_checked_in() {
    let router = emulator();
    let over_long_rule_name = "!".repeat(65);
    let over_long_home_region = "A".repeat(21);
    let over_long_account = "not-an-account";
    let rows: [(&str, &str, Value, String); 12] = [
        (
            "DescribeRule's required name, submitted empty",
            "DescribeRule",
            json!({ "Name": "" }),
            envelope(&[
                clause("", "name", &pattern_requirement(RULE_NAME_PATTERN)),
                clause("", "name", &min_length_requirement(1)),
            ]),
        ),
        (
            "DisableRule's optional bus name, submitted empty beside a legal rule name",
            "DisableRule",
            json!({ "Name": "a-rule", "EventBusName": "" }),
            envelope(&[
                clause(
                    "",
                    "eventBusName",
                    &pattern_requirement(EVENT_BUS_NAME_PATTERN),
                ),
                clause("", "eventBusName", &min_length_requirement(1)),
            ]),
        ),
        (
            "CancelReplay's required replay name, submitted empty",
            "CancelReplay",
            json!({ "ReplayName": "" }),
            envelope(&[
                clause("", "replayName", &pattern_requirement(REPLAY_NAME_PATTERN)),
                clause("", "replayName", &min_length_requirement(1)),
            ]),
        ),
        (
            "ListEventSources' name prefix, submitted empty",
            "ListEventSources",
            json!({ "NamePrefix": "" }),
            envelope(&[
                clause(
                    "",
                    "namePrefix",
                    &pattern_requirement(EVENT_SOURCE_NAME_PREFIX_PATTERN),
                ),
                clause("", "namePrefix", &min_length_requirement(1)),
            ]),
        ),
        (
            "ListTargetsByRule's required rule, submitted empty",
            "ListTargetsByRule",
            json!({ "Rule": "" }),
            envelope(&[
                clause("", "rule", &pattern_requirement(RULE_NAME_PATTERN)),
                clause("", "rule", &min_length_requirement(1)),
            ]),
        ),
        (
            "ListEndpoints' name prefix, submitted empty",
            "ListEndpoints",
            json!({ "NamePrefix": "" }),
            envelope(&[
                clause(
                    "",
                    "namePrefix",
                    &pattern_requirement(ENDPOINT_NAME_PATTERN),
                ),
                clause("", "namePrefix", &min_length_requirement(1)),
            ]),
        ),
        (
            "ListRules' name prefix, submitted empty",
            "ListRules",
            json!({ "NamePrefix": "" }),
            envelope(&[
                clause("", "namePrefix", &pattern_requirement(RULE_NAME_PATTERN)),
                clause("", "namePrefix", &min_length_requirement(1)),
            ]),
        ),
        (
            "a home region below its floor of 9 and outside its expression",
            "ListEndpoints",
            json!({ "HomeRegion": "US" }),
            envelope(&[
                clause(
                    "US",
                    "homeRegion",
                    &pattern_requirement(HOME_REGION_PATTERN),
                ),
                clause("US", "homeRegion", &min_length_requirement(9)),
            ]),
        ),
        (
            "a home region past its ceiling of 20 and outside its expression",
            "ListEndpoints",
            json!({ "HomeRegion": over_long_home_region.clone() }),
            envelope(&[
                clause(
                    &over_long_home_region,
                    "homeRegion",
                    &max_length_requirement(20),
                ),
                clause(
                    &over_long_home_region,
                    "homeRegion",
                    &pattern_requirement(HOME_REGION_PATTERN),
                ),
            ]),
        ),
        (
            "a rule name past its ceiling of 64 and outside its expression",
            "PutRule",
            json!({ "Name": over_long_rule_name.clone() }),
            envelope(&[
                clause(
                    &over_long_rule_name,
                    "name",
                    &max_length_requirement(64),
                ),
                clause(
                    &over_long_rule_name,
                    "name",
                    &pattern_requirement(RULE_NAME_PATTERN),
                ),
            ]),
        ),
        (
            "a partner account id past its ceiling of 12 and outside its expression",
            "CreatePartnerEventSource",
            json!({ "Name": PARTNER_EVENT_SOURCE_NAME, "Account": over_long_account }),
            envelope(&[
                clause(over_long_account, "account", &max_length_requirement(12)),
                clause(
                    over_long_account,
                    "account",
                    &pattern_requirement(ACCOUNT_ID_PATTERN),
                ),
            ]),
        ),
        (
            "the same account id on the delete, below its floor of 12 and outside its \
             expression",
            "DeletePartnerEventSource",
            json!({ "Name": PARTNER_EVENT_SOURCE_NAME, "Account": "nope" }),
            envelope(&[
                clause("nope", "account", &pattern_requirement(ACCOUNT_ID_PATTERN)),
                clause("nope", "account", &min_length_requirement(12)),
            ]),
        ),
    ];

    for (case, operation, body, expected) in rows {
        let (status, code, message) = refused(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {message:?}"
        );
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?} with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// Two members broken at once: the MEMBERS keep the order the walk reported them in — the
/// order the input shape declares them — and each member's own clauses are ordered inside
/// its own run, so the count and the clause set are the ones the request earned.
#[tokio::test]
async fn each_members_clauses_are_ordered_within_that_members_own_run() {
    let router = emulator();
    let expected = envelope(&[
        clause("", "name", &pattern_requirement(RULE_NAME_PATTERN)),
        clause("", "name", &min_length_requirement(1)),
        clause(
            "",
            "eventBusName",
            &pattern_requirement(EVENT_BUS_NAME_PATTERN),
        ),
        clause("", "eventBusName", &min_length_requirement(1)),
    ]);
    // Both members are submitted empty, so each earns an expression clause and a floor
    // clause: four in all, the two about the rule name first, because that is the member
    // the input shape declares first.
    let body = json!({ "Name": "", "EventBusName": "" });
    let (status, code, message) = refused(&router, "DescribeRule", &body).await;
    assert_eq!(
        status, 400,
        "two broken members: expected HTTP 400, got {status} with {message:?}"
    );
    assert_eq!(
        code, VALIDATION_EXCEPTION,
        "two broken members: expected {VALIDATION_EXCEPTION}, got {code:?} with {message:?}"
    );
    assert_eq!(
        message, expected,
        "two broken members: expected {expected:?}, got {message:?}"
    );
}

/// What the order leaves alone: a refusal carrying ONE clause reads exactly as it did, for
/// every requirement class this surface answers — an expression on its own, a bound on its
/// own, a `@range` and an absent required member.
#[tokio::test]
async fn a_refusal_with_one_clause_is_unchanged() {
    let router = emulator();
    let off_pattern_name = "bad name!";
    let over_long_prefix = "x".repeat(65);
    let rows: [(&str, &str, Value, String); 4] = [
        (
            "a rule name inside its bounds but outside its expression",
            "DescribeRule",
            json!({ "Name": off_pattern_name }),
            envelope(&[clause(
                off_pattern_name,
                "name",
                &pattern_requirement(RULE_NAME_PATTERN),
            )]),
        ),
        (
            "a name prefix past its ceiling that its expression admits",
            "ListEndpoints",
            json!({ "NamePrefix": over_long_prefix.clone() }),
            envelope(&[clause(
                &over_long_prefix,
                "namePrefix",
                &max_length_requirement(64),
            )]),
        ),
        (
            "a page size below the range its shape declares",
            "ListRules",
            json!({ "Limit": 0 }),
            envelope(&[clause(
                "0",
                "limit",
                "Member must have value greater than or equal to 1",
            )]),
        ),
        (
            "the required rule name left out altogether",
            "DescribeRule",
            json!({}),
            "1 validation error detected: Value null at 'name' failed to satisfy constraint: \
             Member must not be null"
                .to_string(),
        ),
    ];

    for (case, operation, body, expected) in rows {
        let (status, code, message) = refused(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {message:?}"
        );
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?} with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}
