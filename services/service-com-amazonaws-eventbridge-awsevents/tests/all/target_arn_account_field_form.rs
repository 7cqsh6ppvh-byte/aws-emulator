// SPDX-License-Identifier: CC0-1.0

//! The ACCOUNT FIELD of an ARN-valued member of a request, driven over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter`.
//!
//! RULE under test: A MEMBER DOCUMENTED AS AN ARN HOLDS A WELL-FORMED ARN IN EVERY FIELD,
//! AND A WELL-FORMED ACCOUNT FIELD IS AN ACCOUNT ID OR NOTHING AT ALL — every AWS account is
//! identified by exactly twelve digits, and an ARN of a partition- or Region-global resource
//! leaves the field empty, so a value carrying anything else there (a wildcard, a template
//! that was never substituted, a partial id) names no resource of any account. Such a value
//! is no ARN, so the request is refused HTTP 400 `ValidationException` with the family's
//! ARN-format sentence — `Parameter <the submitted value> is not valid. Reason: Provided Arn
//! is not in correct format.` — before anything is stored, and NOT as a question about
//! access to another account's resource, which is the verdict a well-formed ARN of another
//! account gets. Nothing of a refused request is attached: `ListTargetsByRule` reports the
//! targets the rule already carried and no more.
//!
//! The rows span what the rule generalises over: WHICH field is malformed and how (a
//! wildcard, an unsubstituted template, an id a digit short, text that is no number), WHICH
//! ARN-valued member of a target carries it (`Arn`, `RoleArn`, `DeadLetterConfig.Arn`) and
//! WHICH service's resource the ARN names — beside the accepted rows that pin the other
//! side of the rule: the account's own id, and the empty field a global resource's ARN
//! carries.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The rule every case attaches its targets to.
const RULE: &str = "on-order-shipped";

/// The emulator: one router carrying only this service over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One call over this service's wire, as its status and parsed body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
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
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code (`__type`), without its namespace.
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
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The account this emulator presents, whose id is the one well-formed account field of a
/// resource it owns.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The sentence this family states for a member documented as an ARN that holds something
/// that is not one: fixed text whose one variable part is the submitted value, written out
/// here rather than imported so a wrong constant in the implementation cannot make a row
/// pass.
fn not_an_arn(value: &str) -> String {
    format!("Parameter {value} is not valid. Reason: Provided Arn is not in correct format.")
}

/// A rule of the default bus every case attaches to.
async fn given_rule(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "PutRule",
        &json!({
            "Name": RULE,
            "EventPattern": json!({
                "source": ["com.example.orders"],
                "detail-type": ["OrderShipped"],
            })
            .to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the rule every case attaches to must be created, got {status}: {body}"
    );
}

/// The `Id`s `ListTargetsByRule` reports for the rule, in the order it reports them.
async fn attached(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, body) = call(router, "ListTargetsByRule", &json!({"Rule": RULE})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the target listing must be served, got {status}: {body}"
    );
    body["Targets"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|target| target["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// One refused row: the target a client submitted, and the value the refusal echoes back.
struct RefusedRow {
    case: &'static str,
    target: Value,
    /// The value the refusal names: the first ARN-valued member of the target, in the
    /// request's own order, that holds no ARN.
    refused: String,
}

/// RULE: a target whose ARN-valued member carries an account field that is no account id is
/// refused as the malformed ARN it is, and nothing of the request is attached.
#[tokio::test]
async fn an_account_field_that_names_no_account_is_no_arn() {
    let router = emulator();
    given_rule(&router).await;

    let account = account();
    let role = format!("arn:aws:iam::{account}:role/events-invoke");
    let rows = [
        // The field the issue's own case got wrong: a wildcard where the account id belongs,
        // which names every account rather than one.
        RefusedRow {
            case: "a wildcard account in an automation-definition target ARN",
            target: json!({
                "Id": "runbook",
                "Arn": format!("arn:aws:ssm:{REGION}:*:automation-definition/restart"),
                "RoleArn": role.clone(),
            }),
            refused: format!("arn:aws:ssm:{REGION}:*:automation-definition/restart"),
        },
        // The same defect in another service's resource: the rule is about the FIELD, not
        // about which resource the ARN names.
        RefusedRow {
            case: "a wildcard account in a queue target ARN",
            target: json!({
                "Id": "queue",
                "Arn": format!("arn:aws:sqs:{REGION}:*:orders"),
            }),
            refused: format!("arn:aws:sqs:{REGION}:*:orders"),
        },
        // A template a client assembled its ARN with and never substituted.
        RefusedRow {
            case: "an unsubstituted template where the account id belongs",
            target: json!({
                "Id": "templated",
                "Arn": format!("arn:aws:sns:{REGION}:${{AccountId}}:orders"),
            }),
            refused: format!("arn:aws:sns:{REGION}:${{AccountId}}:orders"),
        },
        // An id one digit short of an account id, which is the mistype a client makes most.
        RefusedRow {
            case: "an account id one digit short",
            target: json!({
                "Id": "short",
                "Arn": format!("arn:aws:sqs:{REGION}:{}:orders", &account[..account.len() - 1]),
            }),
            refused: format!("arn:aws:sqs:{REGION}:{}:orders", &account[..account.len() - 1]),
        },
        // Text that is no number at all in the field.
        RefusedRow {
            case: "an account field that is not digits",
            target: json!({
                "Id": "named-account",
                "Arn": format!("arn:aws:sqs:{REGION}:my-account:orders"),
            }),
            refused: format!("arn:aws:sqs:{REGION}:my-account:orders"),
        },
        // The ROLE a target is invoked as is an ARN-valued member too, and is held to the
        // same form.
        RefusedRow {
            case: "a wildcard account in the role the target is invoked as",
            target: json!({
                "Id": "role-wildcard",
                "Arn": format!("arn:aws:sqs:{REGION}:{account}:orders"),
                "RoleArn": "arn:aws:iam::*:role/events-invoke",
            }),
            refused: "arn:aws:iam::*:role/events-invoke".to_string(),
        },
        // So is the dead-letter destination a target spills to.
        RefusedRow {
            case: "a wildcard account in the dead-letter destination",
            target: json!({
                "Id": "dead-letter-wildcard",
                "Arn": format!("arn:aws:sqs:{REGION}:{account}:orders"),
                "DeadLetterConfig": {"Arn": format!("arn:aws:sqs:{REGION}:*:spill")},
            }),
            refused: format!("arn:aws:sqs:{REGION}:*:spill"),
        },
    ];

    for row in &rows {
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({"Rule": RULE, "Targets": [row.target.clone()]}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the request refused, got {status}: {body}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected the malformed-ARN refusal rather than a verdict about \
             access, got {body}",
            row.case
        );
        assert_eq!(
            message(&body),
            not_an_arn(&row.refused),
            "case {:?}: expected the family's ARN-format sentence echoing {:?}, got {body}",
            row.case,
            row.refused
        );
        let listed = attached(&router, row.case).await;
        assert!(
            listed.is_empty(),
            "case {:?}: a refused request attaches nothing, got {listed:?}",
            row.case
        );
    }
}

/// RULE, the other side: an account field that names ONE account — the account's own id — is
/// well formed, so the target is attached.
#[tokio::test]
async fn an_account_id_in_every_arn_valued_member_is_well_formed() {
    let router = emulator();
    given_rule(&router).await;

    let account = account();
    let rows: [(&str, Value); 2] = [
        (
            "the account's own id, which every resource it owns carries",
            json!({
                "Id": "runbook",
                "Arn": format!("arn:aws:ssm:{REGION}:{account}:automation-definition/restart"),
                "RoleArn": format!("arn:aws:iam::{account}:role/events-invoke"),
            }),
        ),
        (
            "a target with a dead-letter destination of the same account",
            json!({
                "Id": "queue",
                "Arn": format!("arn:aws:sqs:{REGION}:{account}:orders"),
                "DeadLetterConfig": {"Arn": format!("arn:aws:sqs:{REGION}:{account}:spill")},
            }),
        ),
    ];

    let mut expected: Vec<String> = Vec::new();
    for (case, target) in rows {
        let id = target["Id"].as_str().unwrap_or_default().to_string();
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({"Rule": RULE, "Targets": [target.clone()]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the target accepted, got {status}: {body}"
        );
        assert_eq!(
            body["FailedEntryCount"].as_i64(),
            Some(0),
            "case {case:?}: expected no failed entry, got {body}"
        );
        expected.push(id);
        let listed = attached(&router, case).await;
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the accepted targets attached in the order they were \
             added, got {listed:?}"
        );
    }
}

/// RULE, over ANOTHER member documented as an ARN: `ListRuleNamesByTarget`'s `TargetArn` is
/// held to the same form, so the field grammar is the service's rather than one operation's
/// — and an EMPTY account field, which the ARN of a resource no account owns carries, is
/// well formed there too.
#[tokio::test]
async fn the_same_form_holds_for_every_member_documented_as_an_arn() {
    let router = emulator();
    given_rule(&router).await;

    let account = account();
    // (case, the ARN submitted, whether it is admitted)
    let rows: [(&str, String, bool); 4] = [
        (
            "the account's own id",
            format!("arn:aws:sqs:{REGION}:{account}:orders"),
            true,
        ),
        (
            "an empty account field, which a partition-global resource's ARN carries",
            "arn:aws:s3:::reports".to_string(),
            true,
        ),
        (
            "a wildcard where the account id belongs",
            format!("arn:aws:sqs:{REGION}:*:orders"),
            false,
        ),
        (
            "an account field that is not digits",
            format!("arn:aws:sqs:{REGION}:my-account:orders"),
            false,
        ),
    ];

    for (case, arn, admitted) in rows {
        let (status, body) = call(
            &router,
            "ListRuleNamesByTarget",
            &json!({"TargetArn": arn.clone()}),
        )
        .await;
        if admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected a well-formed ARN to be read, got {status}: {body}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected the request refused, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected the malformed-ARN refusal, got {body}"
        );
        assert_eq!(
            message(&body),
            not_an_arn(&arn),
            "case {case:?}: expected the family's ARN-format sentence echoing {arn:?}, got \
             {body}"
        );
    }
}
