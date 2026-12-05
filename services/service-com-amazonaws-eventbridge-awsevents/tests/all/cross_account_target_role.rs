// SPDX-License-Identifier: CC0-1.0

//! WHICH destinations of another account a rule may be wired to, driven over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter`, so routing, deserialization, the modelled-constraint validator,
//! the handler and serialization are all exercised.
//!
//! The rule under test: a target naming a resource of ANOTHER account is reached only
//! as "the IAM role to be used for this target when the rule is triggered"
//! (`Target$RoleArn`), so an entry naming one and carrying no role is refused HTTP 400
//! `ValidationException` whose sentence names the missing member and the target's own
//! ARN as the request gave it — the request's own shape, answered before the access it
//! asks for. A COMPLETE such entry is then judged by WHICH resource it names: the ONE
//! destination of another account a rule reaches is that account's EVENT BUS — "if
//! another Amazon Web Services account is in the same region and has granted you
//! permission (using `PutPermission`), you can send events to that account: set that
//! account's event bus as a target of the rules in your account" (`PutTargets`) — so an
//! entry naming any OTHER resource of another account is refused HTTP 400
//! `AccessDeniedException`, whose sentence names the target's own ARN and the reason it
//! was denied. A target of THIS account is judged only by its class: the classes
//! EventBridge delivers to by making an API call need "the IAM role to be used for this
//! target when the rule is triggered" (`Target$RoleArn`) and are refused
//! `ValidationException` when the entry names none.
//!
//! The rows differ along the SERVICE and resource type the ARN names (a function, a
//! queue, a topic, a log group, a delivery stream, an ECS cluster, an event bus, a
//! bucket), the ACCOUNT it names (two accounts that are not this one, this one, and
//! none at all), the PARTITION and Region it is written in, whether the entry
//! carries a `RoleArn`, and the number of entries in the batch — so what each
//! refusal is about is read off the request rather than off a constant.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "eu-west-2";

/// The event pattern every rule below carries.
const PATTERN: &str = r#"{"source":["com.demo.orders"]}"#;

/// Two accounts that are not this emulator's own, so a refusal's subject is read
/// off the ARN the request carried rather than off one account id.
const FOREIGN_ACCOUNT: &str = "111122223333";
const OTHER_FOREIGN_ACCOUNT: &str = "444455556666";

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
        .header("host", "events.eu-west-2.amazonaws.com")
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

/// The wire error code (`__type`), without its namespace; the empty string on a
/// success.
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
    format!("arn:aws:iam::{}:role/events-invoke", account())
}

/// What the service states for a target that names no role for an invocation it
/// could only make as one: the fixed text, the target's ARN as the request gave it,
/// and the terminator.
fn role_required(arn: &str) -> String {
    format!("RoleArn is required for target {arn}.")
}

/// What the service states for a target naming a resource of another account that is not
/// that account's event bus: the fixed text, the target's ARN as the request gave it, and
/// the reason the access was denied.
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

/// One row: the target entry a `PutTargets` request carries, and what the service
/// answers for it.
struct Row {
    case: &'static str,
    target: Value,
    expected: Expected,
}

/// What a target entry is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// It is installed on the rule.
    Installed,
    /// 400 `AccessDeniedException`: a COMPLETE entry naming a resource of another
    /// account that is not that account's event bus.
    Denied,
    /// 400 `ValidationException`: an entry that names no role for an invocation
    /// EventBridge could only make as one — a class it delivers to by making an API
    /// call, or a resource outside this account.
    RoleRequired,
}

fn rows() -> Vec<Row> {
    let account = account();
    vec![
        Row {
            // The function of another account, naming no role: the account boundary
            // is crossed only as a role, so what the entry left out is what the
            // caller is told — before whether that function is reachable at all.
            case: "a function of another account, naming no role",
            target: json!({
                "Id": "t1",
                "Arn": format!("arn:aws:lambda:{REGION}:{FOREIGN_ACCOUNT}:function:orders"),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            // The same function naming a role: the request is complete, and the
            // account's own resources are that account's to invoke.
            case: "a function of another account, naming a role",
            target: json!({
                "Id": "t2",
                "Arn": format!("arn:aws:lambda:{REGION}:{FOREIGN_ACCOUNT}:function:orders"),
                "RoleArn": invoke_role(),
            }),
            expected: Expected::Denied,
        },
        Row {
            case: "a queue of another account, naming no role",
            target: json!({
                "Id": "t3",
                "Arn": format!("arn:aws:sqs:{REGION}:{FOREIGN_ACCOUNT}:orders"),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            case: "a queue of another account, naming a role",
            target: json!({
                "Id": "t4",
                "Arn": format!("arn:aws:sqs:{REGION}:{FOREIGN_ACCOUNT}:orders"),
                "RoleArn": invoke_role(),
            }),
            expected: Expected::Denied,
        },
        Row {
            // A second foreign account, and a Region that is not the request's: the
            // sentence is about the ARN the request carried, whichever it is.
            case: "a topic of a second foreign account in another Region, naming no role",
            target: json!({
                "Id": "t5",
                "Arn": format!("arn:aws:sns:us-east-1:{OTHER_FOREIGN_ACCOUNT}:orders"),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            case: "a log group of another account, naming no role",
            target: json!({
                "Id": "t6",
                "Arn": format!("arn:aws:logs:{REGION}:{FOREIGN_ACCOUNT}:log-group:/demo:*"),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            case: "a delivery stream of another account, naming no role",
            target: json!({
                "Id": "t7",
                "Arn": format!(
                    "arn:aws:firehose:{REGION}:{FOREIGN_ACCOUNT}:deliverystream/orders"
                ),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            // Another PARTITION, where the account is still another account.
            case: "a function of another account of another partition, naming no role",
            target: json!({
                "Id": "t8",
                "Arn": format!(
                    "arn:aws-cn:lambda:cn-north-1:{OTHER_FOREIGN_ACCOUNT}:function:orders"
                ),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            // An ECS cluster of another account, with everything its own class asks for:
            // the account is what it is refused for.
            case: "an ECS cluster of another account, naming a role",
            target: json!({
                "Id": "t9",
                "Arn": format!("arn:aws:ecs:{REGION}:{FOREIGN_ACCOUNT}:cluster/orders"),
                "RoleArn": invoke_role(),
                "EcsParameters": {
                    "TaskDefinitionArn": format!(
                        "arn:aws:ecs:{REGION}:{FOREIGN_ACCOUNT}:task-definition/orders:1"
                    ),
                },
            }),
            expected: Expected::Denied,
        },
        Row {
            // The destination `PutTargets` documents by name, which is reached as
            // the role the target hands it exactly as a bus of this account is.
            case: "the event bus of another account, naming a role",
            target: json!({
                "Id": "t10",
                "Arn": format!("arn:aws:events:{REGION}:{FOREIGN_ACCOUNT}:event-bus/partner"),
                "RoleArn": invoke_role(),
            }),
            expected: Expected::Installed,
        },
        Row {
            case: "the event bus of another account, naming no role",
            target: json!({
                "Id": "t11",
                "Arn": format!("arn:aws:events:{REGION}:{FOREIGN_ACCOUNT}:event-bus/partner"),
            }),
            expected: Expected::RoleRequired,
        },
        Row {
            // A function of THIS account needs no role: the denial is about whose
            // resource the target names.
            case: "a function of this account, naming no role",
            target: json!({
                "Id": "t12",
                "Arn": format!("arn:aws:lambda:{REGION}:{account}:function:orders"),
            }),
            expected: Expected::Installed,
        },
        Row {
            // Another REGION of this account is still a resource this account owns.
            case: "a queue of another Region of this account, naming no role",
            target: json!({
                "Id": "t13",
                "Arn": format!("arn:aws:sqs:us-west-2:{account}:orders"),
            }),
            expected: Expected::Installed,
        },
        Row {
            // An ARN carrying no account at all is nobody's account to be outside
            // of.
            case: "an ARN carrying no account, naming no role",
            target: json!({ "Id": "t14", "Arn": "arn:aws:s3:::orders-archive" }),
            expected: Expected::Installed,
        },
        Row {
            // The class rule still holds INSIDE the account: a stream EventBridge
            // delivers to by calling Kinesis is refused for the role it names none of.
            case: "a data stream of this account, naming no role",
            target: json!({
                "Id": "t15",
                "Arn": format!("arn:aws:kinesis:{REGION}:{account}:stream/telemetry"),
            }),
            expected: Expected::RoleRequired,
        },
    ]
}

#[tokio::test]
async fn a_target_of_another_account_is_denied_unless_it_is_that_accounts_event_bus() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let rule = format!("cross-account-role-{index}");
        given_rule(&router, case, &rule).await;
        let arn = row.target["Arn"].as_str().unwrap_or_default().to_string();
        let id = row.target["Id"].as_str().unwrap_or_default().to_string();
        let role = row.target.get("RoleArn").cloned();

        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [row.target] }),
        )
        .await;

        let stored = listed_targets(&router, case, &rule).await;
        if row.expected != Expected::Installed {
            let (expected_code, expected_message) = match row.expected {
                Expected::Denied => ("AccessDeniedException", access_denied(&arn)),
                _ => ("ValidationException", role_required(&arn)),
            };
            assert_eq!(
                status, 400,
                "case {case:?}: expected the request to be refused, got {status} {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, expected_code,
                "case {case:?}: expected {expected_code}, got {code:?} in {body}"
            );
            let actual = detail(&body);
            assert_eq!(
                actual, expected_message,
                "case {case:?}: expected {expected_message:?}, got {actual:?}"
            );
            assert!(
                stored.is_empty(),
                "case {case:?}: a refused request installs no target, got {stored:?}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: expected the target to be installed, got {status} {body}"
        );
        assert_eq!(
            body["FailedEntryCount"],
            json!(0),
            "case {case:?}: PutTargets reported a failed entry: {body}"
        );
        // Read back through the implemented reader: what was accepted is what a
        // later caller gets, ARN and role alike.
        assert_eq!(
            stored.len(),
            1,
            "case {case:?}: expected the rule to hold one target, got {stored:?}"
        );
        assert_eq!(
            stored[0]["Id"].as_str().unwrap_or_default(),
            id,
            "case {case:?}: expected the stored target to be {id:?}, got {stored:?}"
        );
        assert_eq!(
            stored[0]["Arn"].as_str().unwrap_or_default(),
            arn,
            "case {case:?}: expected the stored ARN to be {arn:?}, got {stored:?}"
        );
        assert_eq!(
            stored[0].get("RoleArn").cloned(),
            role,
            "case {case:?}: expected the stored RoleArn to be {role:?}, got {stored:?}"
        );
    }
}

#[tokio::test]
async fn one_cross_account_entry_refuses_the_whole_request() {
    let router = emulator();
    let case = "a batch whose second entry names another account's function";
    let rule = "cross-account-role-batch";
    given_rule(&router, case, rule).await;
    let account = account();
    let foreign = format!("arn:aws:lambda:{REGION}:{FOREIGN_ACCOUNT}:function:orders");

    // Naming no role, the batch is refused for the member that entry left out.
    let (status, body) = call(
        &router,
        "PutTargets",
        &json!({
            "Rule": rule,
            "Targets": [
                { "Id": "own", "Arn": format!("arn:aws:sqs:{REGION}:{account}:orders") },
                { "Id": "foreign", "Arn": foreign },
            ],
        }),
    )
    .await;

    assert_eq!(
        status, 400,
        "case {case:?}: expected the whole request to be refused, got {status} {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, "ValidationException",
        "case {case:?}: expected ValidationException, got {code:?} in {body}"
    );
    let expected = role_required(&foreign);
    let actual = detail(&body);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected {expected:?}, got {actual:?}"
    );
    let stored = listed_targets(&router, case, rule).await;
    assert!(
        stored.is_empty(),
        "case {case:?}: a refused request installs no target, got {stored:?}"
    );

    // Naming one, the batch is complete and refused for the access it asks for.
    let (status, body) = call(
        &router,
        "PutTargets",
        &json!({
            "Rule": rule,
            "Targets": [
                { "Id": "own", "Arn": format!("arn:aws:sqs:{REGION}:{account}:orders") },
                { "Id": "foreign", "Arn": foreign, "RoleArn": invoke_role() },
            ],
        }),
    )
    .await;

    assert_eq!(
        status, 400,
        "case {case:?}: expected the whole request to be refused, got {status} {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, "AccessDeniedException",
        "case {case:?}: expected AccessDeniedException, got {code:?} in {body}"
    );
    let expected = access_denied(&foreign);
    let actual = detail(&body);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected {expected:?}, got {actual:?}"
    );
    let stored = listed_targets(&router, case, rule).await;
    assert!(
        stored.is_empty(),
        "case {case:?}: a refused request installs no target, got {stored:?}"
    );

    // The same batch whose second entry names a function of THIS account is installed
    // whole, in the order the request carried.
    let (status, body) = call(
        &router,
        "PutTargets",
        &json!({
            "Rule": rule,
            "Targets": [
                { "Id": "own", "Arn": format!("arn:aws:sqs:{REGION}:{account}:orders") },
                {
                    "Id": "foreign",
                    "Arn": format!("arn:aws:lambda:{REGION}:{account}:function:orders"),
                    "RoleArn": invoke_role(),
                },
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the repaired batch to be installed, got {status} {body}"
    );
    let stored = listed_targets(&router, case, rule).await;
    let ids: Vec<&str> = stored
        .iter()
        .map(|target| target["Id"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        ids,
        vec!["own", "foreign"],
        "case {case:?}: expected the rule to hold both entries in order, got {stored:?}"
    );
}
