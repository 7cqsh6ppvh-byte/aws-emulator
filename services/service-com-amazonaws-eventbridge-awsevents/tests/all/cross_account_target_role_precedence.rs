// SPDX-License-Identifier: CC0-1.0

//! WHICH of the two refusals a target naming another account's resource is answered
//! with, driven over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`, so
//! routing, deserialization, the modelled-constraint validator, the handler and
//! serialization are all exercised.
//!
//! The rule under test: EventBridge invokes the resources "that you own" under the
//! permissions that account gave it (`PutTargets`), so a target naming a resource
//! OUTSIDE the rule's own account is reached only by assuming "the IAM role to be used
//! for this target when the rule is triggered" (`Target$RoleArn`) — "you must specify a
//! `RoleArn` with proper permissions in the `Target` structure" (`Target`). That is a
//! requirement on the REQUEST, so an entry naming another account and no role is
//! refused HTTP 400 `ValidationException` stating the member it left out, whatever
//! class the ARN names and before any permission is consulted; the SAME entry carrying
//! a role is a complete request, and is then answered by whether the resource it names
//! is one a rule reaches at all.
//!
//! Each row is driven TWICE, once with the role and once without, so the pair is what
//! the precedence is read off: the two answers differ in the role alone. The rows
//! differ along the SERVICE and resource type the ARN names (a function, a queue, a
//! topic, a log group, a delivery stream, a state machine, a table, an event bus), the
//! ACCOUNT it names, the PARTITION and Region it is written in, and whether the class
//! is one that needs a role inside this account at all.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "ap-southeast-2";

/// The event pattern every rule below carries.
const PATTERN: &str = r#"{"source":["com.demo.payments"]}"#;

/// Accounts that are not this emulator's own, so what a refusal is about is read off
/// the ARN the request carried rather than off one account id.
const FOREIGN_ACCOUNT: &str = "222233334444";
const OTHER_FOREIGN_ACCOUNT: &str = "555566667777";

/// The emulator: one router carrying only this service over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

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

/// The refusal's sentence, from whichever member this service reports it in.
fn detail(body: &Value) -> &str {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The account this emulator's own resources belong to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// A role of this account for EventBridge to assume for a target.
fn invoke_role() -> String {
    format!("arn:aws:iam::{}:role/payments-invoke", account())
}

/// What the service states for a target naming no role for an invocation it could only
/// make as one: the fixed text, the target's ARN as the request gave it, and the
/// terminator.
fn role_required(arn: &str) -> String {
    format!("RoleArn is required for target {arn}.")
}

/// What the service states for a complete target naming a resource of another account
/// that is not that account's event bus.
fn access_denied(arn: &str) -> String {
    format!(
        "Access to the resource {arn} is denied. Reason: Adding cross-account target is not \
         permitted."
    )
}

/// A rule on the default bus carrying [`PATTERN`], asserted to be created.
async fn given_rule(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(
        router,
        "PutRule",
        &json!({ "Name": name, "EventPattern": PATTERN }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the rule must be created, got {status} {body}"
    );
}

/// The targets the rule `name` holds, in the order it reports them.
async fn listed_targets(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<Value> {
    let (status, body) = call(router, "ListTargetsByRule", &json!({ "Rule": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {body}"
    );
    body["Targets"].as_array().cloned().unwrap_or_default()
}

/// What the SAME entry carrying a role is answered with, once the request is complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WithRole {
    /// 400 `AccessDeniedException`: a resource of another account that is not that
    /// account's event bus.
    Denied,
    /// 200: the one destination of another account a rule reaches.
    Installed,
}

/// One row: the ARN a target names, and what the complete request naming it answers.
struct Row {
    case: &'static str,
    arn: String,
    with_role: WithRole,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded class: a function of another account, which needs no role
            // at all inside this one.
            case: "a function of another account",
            arn: format!("arn:aws:lambda:{REGION}:{FOREIGN_ACCOUNT}:function:settle"),
            with_role: WithRole::Denied,
        },
        Row {
            case: "a queue of another account",
            arn: format!("arn:aws:sqs:{REGION}:{FOREIGN_ACCOUNT}:settlements"),
            with_role: WithRole::Denied,
        },
        Row {
            // A second foreign account, in a Region that is not the request's.
            case: "a topic of a second foreign account in another Region",
            arn: format!("arn:aws:sns:eu-central-1:{OTHER_FOREIGN_ACCOUNT}:settlements"),
            with_role: WithRole::Denied,
        },
        Row {
            case: "a log group of another account",
            arn: format!("arn:aws:logs:{REGION}:{FOREIGN_ACCOUNT}:log-group:/payments:*"),
            with_role: WithRole::Denied,
        },
        Row {
            case: "a delivery stream of another account",
            arn: format!("arn:aws:firehose:{REGION}:{FOREIGN_ACCOUNT}:deliverystream/settlements"),
            with_role: WithRole::Denied,
        },
        Row {
            // A class that needs a role INSIDE this account too: the sentence is the
            // same one either way, so the two reasons never word it differently.
            case: "a state machine of another account",
            arn: format!("arn:aws:states:{REGION}:{FOREIGN_ACCOUNT}:stateMachine:settle"),
            with_role: WithRole::Denied,
        },
        Row {
            // A class EventBridge names no target of at all, in another partition.
            case: "a table of another account of another partition",
            arn: format!(
                "arn:aws-us-gov:dynamodb:us-gov-west-1:{OTHER_FOREIGN_ACCOUNT}:table/settlements"
            ),
            with_role: WithRole::Denied,
        },
        Row {
            // The destination `PutTargets` documents by name: once the request names
            // the role the publication is made as, it is installed.
            case: "the event bus of another account",
            arn: format!("arn:aws:events:{REGION}:{FOREIGN_ACCOUNT}:event-bus/partner"),
            with_role: WithRole::Installed,
        },
    ]
}

#[tokio::test]
async fn a_target_of_another_account_naming_no_role_is_refused_for_the_missing_member() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let rule = format!("xacct-role-precedence-{index}");
        given_rule(&router, case, &rule).await;
        let arn = row.arn;

        // Without the role: the request is incomplete, whatever class the ARN names.
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [{ "Id": "t", "Arn": arn }] }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the entry naming no role to be refused, got {status} {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "ValidationException",
            "case {case:?}: expected ValidationException, got {code:?} in {body}"
        );
        let expected = role_required(&arn);
        let actual = detail(&body);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        let stored = listed_targets(&router, case, &rule).await;
        assert!(
            stored.is_empty(),
            "case {case:?}: a refused request installs no target, got {stored:?}"
        );

        // With it: the same entry is answered by which resource it names.
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({
                "Rule": rule,
                "Targets": [{ "Id": "t", "Arn": arn, "RoleArn": invoke_role() }],
            }),
        )
        .await;
        let stored = listed_targets(&router, case, &rule).await;
        match row.with_role {
            WithRole::Denied => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the complete entry to be denied, got {status} {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code, "AccessDeniedException",
                    "case {case:?}: expected AccessDeniedException, got {code:?} in {body}"
                );
                let expected = access_denied(&arn);
                let actual = detail(&body);
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected {expected:?}, got {actual:?}"
                );
                assert!(
                    stored.is_empty(),
                    "case {case:?}: a refused request installs no target, got {stored:?}"
                );
            }
            WithRole::Installed => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the complete entry to be installed, got {status} \
                     {body}"
                );
                // Read back through the implemented reader: what was accepted is what
                // a later caller gets.
                assert_eq!(
                    stored.len(),
                    1,
                    "case {case:?}: expected the rule to hold one target, got {stored:?}"
                );
                assert_eq!(
                    stored[0]["Arn"].as_str().unwrap_or_default(),
                    arn,
                    "case {case:?}: expected the stored ARN to be {arn:?}, got {stored:?}"
                );
                assert_eq!(
                    stored[0]["RoleArn"].as_str().unwrap_or_default(),
                    invoke_role(),
                    "case {case:?}: expected the stored RoleArn to be the role named, got \
                     {stored:?}"
                );
            }
        }
    }
}

/// A target of THIS account is untouched by the account rule: it is judged by its class
/// alone, so a function of this account carrying no role is installed and a data stream
/// of this account carrying none is refused the same sentence the rows above are. The
/// boundary is the ACCOUNT the ARN names, not the Region it is written in, and an ARN
/// carrying no account at all names no account to be outside of.
#[tokio::test]
async fn a_target_of_this_account_is_judged_by_its_class_alone() {
    let router = emulator();
    let account = account();
    // (case, the target ARN, whether the entry naming no role is refused for one)
    let rows = [
        (
            "a function of this account",
            format!("arn:aws:lambda:{REGION}:{account}:function:settle"),
            false,
        ),
        (
            "a queue of another Region of this account",
            format!("arn:aws:sqs:us-east-1:{account}:settlements"),
            false,
        ),
        (
            "an ARN carrying no account",
            "arn:aws:s3:::payments-archive".to_string(),
            false,
        ),
        (
            "a data stream of this account",
            format!("arn:aws:kinesis:{REGION}:{account}:stream/settlements"),
            true,
        ),
        (
            "a state machine of this account",
            format!("arn:aws:states:{REGION}:{account}:stateMachine:settle"),
            true,
        ),
    ];

    for (index, (case, arn, role_required_for_it)) in rows.iter().enumerate() {
        let rule = format!("own-account-class-{index}");
        given_rule(&router, case, &rule).await;
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [{ "Id": "t", "Arn": arn }] }),
        )
        .await;
        let stored = listed_targets(&router, case, &rule).await;
        if *role_required_for_it {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the entry naming no role to be refused, got {status} \
                 {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "ValidationException",
                "case {case:?}: expected ValidationException, got {code:?} in {body}"
            );
            let expected = role_required(arn);
            let actual = detail(&body);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            assert!(
                stored.is_empty(),
                "case {case:?}: a refused request installs no target, got {stored:?}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: expected the entry to be installed, got {status} {body}"
        );
        assert_eq!(
            stored.len(),
            1,
            "case {case:?}: expected the rule to hold one target, got {stored:?}"
        );
        assert_eq!(
            stored[0]["Arn"].as_str().unwrap_or_default(),
            arn.as_str(),
            "case {case:?}: expected the stored ARN to be {arn:?}, got {stored:?}"
        );
    }
}
