// SPDX-License-Identifier: CC0-1.0

//! The cron GRAMMAR a rule's `ScheduleExpression` may be written in, driven over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter` — so routing, deserialization, the modelled-constraint validator, the
//! handler and serialization are all exercised.
//!
//! RULE: a `cron(...)` `ScheduleExpression` is read in the six-field grammar EventBridge
//! publishes for it — "Minutes Hours Day-of-month Month Day-of-week Year" — whose fields are
//! written with the wildcards its schedule-expression reference lists for each of them,
//! `L` (the last day of the month or of the week), `W` (the nearest weekday) and `#` (the nth
//! weekday of the month) included, and in which a range whose ends are the wrong way round
//! runs through the end of its field's own values and on from their start. A rule carrying
//! such an expression is created like any other, and reports the expression back verbatim.
//!
//! The rows differ along which wildcard the expression carries, which field carries it,
//! whether the field's values are written as numbers or as names, and whether the statement
//! stands beside a list, a step or a range — with the ordinary documented form as a control,
//! and with the statements written where the reference does not document them as the refused
//! rows, so the grammar cannot pass by accepting everything.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The event bus a scheduled rule lives on, which is the only bus EventBridge fires one on.
const DEFAULT_BUS: &str = "default";

/// The state every rule below is written in, so no row's rule is on the clock: the grammar is
/// what these rows are about, not the firing.
const DISABLED: &str = "DISABLED";

/// The message this service answers a schedule expression it will not take: the parameter
/// clause alone, written out here rather than imported so a wrong constant in the
/// implementation cannot make a row pass.
const NOT_VALID: &str = "Parameter ScheduleExpression is not valid.";

/// The emulator: one router carrying only this service over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One `awsJson1_1` call against the router, with the status and the parsed body it answers.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let credential = format!(
        "AKIDTESTTESTTEST/20260101/{REGION}/events/aws4_request, SignedHeaders=host, \
         Signature=0000"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "events.us-west-2.amazonaws.com")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", format!("AWS4-HMAC-SHA256 Credential={credential}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`), without its namespace; the empty string on a success.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `message` member of a failure body.
fn message(body: &Value) -> &str {
    body.get("message").and_then(Value::as_str).unwrap_or_default()
}

/// The account every rule below belongs to, which is the `CreatedBy` one reports.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The ARN a rule of that name on the account's default event bus carries.
fn rule_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{}:rule/{name}", account())
}

/// The string member `member` of a `DescribeRule` body.
fn described(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Every cron expression of the published grammar a rule may be written with: the wildcards
/// the schedule-expression reference lists for each field, each written both the ways that
/// field admits, and the ordinary form as the control.
const ACCEPTED: &[(&str, &str)] = &[
    // The control: the form `ScheduleExpression`'s own documentation gives as its example.
    ("the documented form", "cron(0 20 * * ? *)"),
    ("a range of weekdays", "cron(0 18 ? * MON-FRI *)"),
    // `L` and `W` in the day-of-month field.
    ("the last day of the month", "cron(0 12 L * ? *)"),
    ("the last weekday of the month", "cron(0 8 LW * ? *)"),
    ("the weekday nearest a day of the month", "cron(0 12 15W * ? *)"),
    ("the weekday nearest the first of the month", "cron(0 12 1W * ? *)"),
    // `L` and `#` in the day-of-week field, by number and by name.
    ("the nth weekday of the month, by number", "cron(0 12 ? * 6#3 *)"),
    ("the nth weekday of the month, by name", "cron(30 9 ? * TUE#2 *)"),
    ("the last such weekday of the month", "cron(0 10 ? * 6L *)"),
    ("the last day of the week", "cron(0 10 ? * L *)"),
    // A range whose ends are the wrong way round, in each field that admits a range.
    ("an hour range past midnight", "cron(0 22-2 * * ? *)"),
    ("a minute range past the hour", "cron(58-2 * * * ? *)"),
    ("a month range past the year, by name", "cron(0 12 1 NOV-FEB ? *)"),
    ("a month range past the year, by number", "cron(0 12 1 11-2 ? *)"),
    ("a weekday range past the week", "cron(0 12 ? * FRI-MON *)"),
    // The statements beside the ordinary wildcards, which they restrict as always.
    ("a step and a wrap-around range beside a statement", "cron(0/15 22-2 L * ? *)"),
    ("a list of hours beside an nth weekday", "cron(0 8,20 ? * 2#1 *)"),
    ("a statement in a named month", "cron(0 12 L JAN,JUL ? *)"),
];

/// The cron expressions the published grammar does NOT read: a wildcard standing in a field
/// the reference does not document it in, a value past the ones its field admits, and the two
/// day fields stating a day between them in a way the form does not define.
const REFUSED: &[(&str, &str)] = &[
    ("a day of the month past the longest one", "cron(0 12 32W * ? *)"),
    ("an nth weekday no month holds", "cron(0 12 ? * 6#9 *)"),
    ("the nearest weekday as an hour", "cron(0 15W * * ? *)"),
    ("the last day of the month as a minute", "cron(L 12 * * ? *)"),
    ("the nth weekday as a month", "cron(0 12 1 6#3 ? *)"),
    ("a statement in both day fields", "cron(0 12 L * 6#3 *)"),
    ("a statement beside an hour past the day", "cron(0 24 L * ? *)"),
    ("a wrap-around range of hours past the day", "cron(0 25-2 * * ? *)"),
];

/// RULE: an expression of the published cron grammar creates the rule, which reports the
/// expression back exactly as it was submitted.
#[tokio::test]
async fn put_rule_takes_every_cron_expression_the_published_grammar_reads() {
    let router = emulator();
    for (index, (case, expression)) in ACCEPTED.iter().enumerate() {
        let name = format!("dialect-{index}");
        let (status, written) = call(
            &router,
            "PutRule",
            &json!({ "Name": name, "ScheduleExpression": expression, "State": DISABLED }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {expression:?} to be accepted, got {status} {written}"
        );
        let arn = written
            .get("RuleArn")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            arn,
            rule_arn(&name),
            "case {case:?}: expected the rule's own ARN, got {written}"
        );

        // Read back through the implemented reader, which is where a client looks for the
        // rule this call created.
        let (status, read) = call(&router, "DescribeRule", &json!({ "Name": name })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeRule answered {status} {read}"
        );
        for (member, expected) in [
            ("Name", name.clone()),
            ("Arn", rule_arn(&name)),
            ("ScheduleExpression", (*expression).to_string()),
            ("State", DISABLED.to_string()),
            ("EventBusName", DEFAULT_BUS.to_string()),
            ("CreatedBy", account()),
        ] {
            let actual = described(&read, member);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {member} {expected:?}, got {actual:?} ({read})"
            );
        }
    }
}

/// RULE: a cron expression the published grammar does not read is refused with the parameter
/// clause this service states for one, and no rule is created for it.
#[tokio::test]
async fn put_rule_refuses_a_cron_expression_the_published_grammar_does_not_read() {
    let router = emulator();
    for (index, (case, expression)) in REFUSED.iter().enumerate() {
        let name = format!("refused-{index}");
        let (status, body) = call(
            &router,
            "PutRule",
            &json!({ "Name": name, "ScheduleExpression": expression, "State": DISABLED }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {expression:?} to be refused, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert_eq!(
            message(&body),
            NOT_VALID,
            "case {case:?}: expected {NOT_VALID:?}, got {:?}",
            message(&body)
        );
        let (status, read) = call(&router, "DescribeRule", &json!({ "Name": name })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a refused PutRule creates no rule, got {status} {read}"
        );
        assert_eq!(
            error_code(&read),
            "ResourceNotFoundException",
            "case {case:?}: expected the rule to be missing, got {read}"
        );
    }
}

/// RULE: a rule written with one of these expressions is a rule like any other — a second
/// `PutRule` over the name REPLACES the expression it carries and keeps the ARN minted when
/// the rule was created, and `ListRules` reports the rule with the expression it now has.
#[tokio::test]
async fn a_rule_written_with_a_wildcard_expression_is_updated_and_listed_like_any_other() {
    let case = "a rule rewritten from one statement of the grammar to another";
    let router = emulator();
    let name = "payroll";
    let (status, written) = call(
        &router,
        "PutRule",
        &json!({ "Name": name, "ScheduleExpression": "cron(0 12 L * ? *)", "State": DISABLED }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRule answered {status} {written}"
    );

    let updated = "cron(0 12 ? * 6#3 *)";
    let (status, again) = call(
        &router,
        "PutRule",
        &json!({ "Name": name, "ScheduleExpression": updated, "State": DISABLED }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the second PutRule answered {status} {again}"
    );
    assert_eq!(
        again.get("RuleArn").and_then(Value::as_str),
        written.get("RuleArn").and_then(Value::as_str),
        "case {case:?}: expected the ARN minted when the rule was created, got {again}"
    );

    let (status, read) = call(&router, "DescribeRule", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeRule answered {status} {read}"
    );
    let actual = described(&read, "ScheduleExpression");
    assert_eq!(
        actual, updated,
        "case {case:?}: expected the expression the update carried, got {actual:?}"
    );

    let (status, listed) = call(&router, "ListRules", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListRules answered {status} {listed}"
    );
    let reported = listed["Rules"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Rules list in {listed}"))
        .iter()
        .find(|rule| rule.get("Name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("case {case:?}: the rule is not listed: {listed}"))
        .clone();
    assert_eq!(
        reported.get("ScheduleExpression").and_then(Value::as_str),
        Some(updated),
        "case {case:?}: expected the listed rule to carry the expression it has, got {reported}"
    );
}
