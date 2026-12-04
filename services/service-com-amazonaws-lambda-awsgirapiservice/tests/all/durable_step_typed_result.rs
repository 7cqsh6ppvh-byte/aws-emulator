// SPDX-License-Identifier: CC0-1.0

//! What a STEP's result looks like in a durable execution's history.
//!
//! THE RULE: a step's result travels through the execution's history, where a client — or the
//! durable SDK itself — reads it back, so the SDK checkpoints it as a tree of TYPED nodes
//! rather than as plain JSON: `StepSucceededDetails.Result.Payload` is JSON whose every node
//! is `{"t": <tag>, "v": <value>}`, where the tag says what the value is, a map's value
//! carries typed nodes under its own keys, a sequence's carries typed nodes in order, and a
//! scalar's carries the value itself. Decoding that tree therefore yields exactly the value
//! the step's work returned, with its types intact — which plain JSON cannot say, because a
//! map of strings and a map of numbers read the same.
//!
//! The rows differ along what the rule generalises over: the KIND of value the step returns —
//! a map, a sequence, nesting of both, text, a whole number, a number with a fraction, a
//! boolean and nothing at all — each asserted on the tag its node carries and on the value the
//! tree decodes back to.
//!
//! Every row RUNS the handler: the payload under test is the one the runtime's own durable SDK
//! checkpointed while the step ran, read back over the wire through
//! `GetDurableExecutionHistory`.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_completion::{
    created_key, read_history, router_with_key_service, wait_until_active,
    DURABLE_EXECUTION_ARN_HEADER,
};
use crate::function_lifecycle::{create_function, send, Answer, ROLE};
use crate::synchronous_invoke_run::package;

/// The `EventType` a step that succeeded is recorded under (`smithy_query(query="shape",
/// shape="EventType")`).
const STEP_SUCCEEDED: &str = "StepSucceeded";

/// The request header `Invoke$DurableExecutionName` is bound to.
const EXECUTION_NAME_HEADER: &str = "x-amz-durable-execution-name";

/// The runtime the handler below runs on: a managed Python runtime, which is what supplies the
/// durable-execution programming model on a handler's import path.
const DURABLE_RUNTIME: &str = "python3.13";

/// A handler whose one step returns whatever the event carries, so the result checkpointed for
/// the step is a value this suite chose and the handler's own answer proves the step produced
/// it.
const ECHO_STEP_HANDLER: &str = r#"
from aws_durable_execution_sdk_python import durable_execution, durable_step


@durable_step
def echo(context, value):
    return value


@durable_execution
def lambda_handler(event, context):
    return {"got": context.step(echo(event["value"]))}
"#;

/// One row: the value the step returns, and the tag its typed node must carry.
struct Returned {
    /// What makes this row its own case.
    case: &'static str,
    /// The tag the node of the step's result must carry.
    tag: &'static str,
    /// The value the step returns, which the node must decode back to.
    value: Value,
}

/// RULE: the step's checkpointed result is the typed-value tree of what its work returned —
/// the tag says what the value is and the tree decodes back to that value.
#[tokio::test]
async fn a_step_result_is_checkpointed_as_a_typed_value() {
    let rows = [
        Returned {
            case: "a map of scalars",
            tag: "m",
            value: json!({ "charged": 7, "note": "ok" }),
        },
        Returned {
            case: "a sequence of mixed scalars",
            tag: "l",
            value: json!([1, "two", false]),
        },
        Returned {
            case: "a map nesting a map and a sequence",
            tag: "m",
            value: json!({ "outer": { "inner": [1, 2] } }),
        },
        Returned {
            case: "text",
            tag: "s",
            value: json!("hello"),
        },
        Returned {
            case: "a whole number",
            tag: "i",
            value: json!(7),
        },
        Returned {
            case: "a number with a fraction",
            tag: "d",
            value: json!(1.5),
        },
        Returned {
            case: "a boolean",
            tag: "b",
            value: json!(true),
        },
        Returned {
            case: "nothing at all",
            tag: "n",
            value: Value::Null,
        },
    ];

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_with_key_service(&engine);
    let key_arn = created_key(&router).await;
    let name = "durable-typed-step";
    create_echo_function(&router, name, &key_arn).await;
    wait_until_active(&engine, &router, "the typed-step function", name, "$LATEST").await;

    for (index, row) in rows.iter().enumerate() {
        let execution = format!("exec-typed-{index}");
        let invoked = invoke_durable_with(&router, name, &execution, &row.value).await;
        assert_eq!(
            invoked.status,
            200,
            "case {:?}: expected 200 from Invoke, got {} {}",
            row.case,
            invoked.status,
            String::from_utf8_lossy(&invoked.body)
        );
        assert_eq!(
            invoked.json(),
            json!({ "got": row.value }),
            "case {:?}: expected the handler to answer the value its step returned, got {}",
            row.case,
            String::from_utf8_lossy(&invoked.body)
        );
        let arn = invoked
            .header(DURABLE_EXECUTION_ARN_HEADER)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the invocation of a durable function must answer an execution \
                     ARN",
                    row.case
                )
            });

        let history = read_history(&router, &arn, "?IncludeExecutionData=true").await;
        assert_eq!(
            history.status,
            200,
            "case {:?}: expected 200 from GetDurableExecutionHistory, got {} {}",
            row.case,
            history.status,
            String::from_utf8_lossy(&history.body)
        );
        let reported = history.json();
        let payload = step_result_payload(&reported).unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a {STEP_SUCCEEDED} event carrying its result, got \
                 {reported}",
                row.case
            )
        });
        let node: Value = serde_json::from_str(&payload).unwrap_or_else(|error| {
            panic!(
                "case {:?}: expected the payload to be JSON, got {payload:?} ({error})",
                row.case
            )
        });
        assert_eq!(
            node.get("t").and_then(Value::as_str),
            Some(row.tag),
            "case {:?}: expected the node's tag to be {:?}, got {node}",
            row.case,
            row.tag
        );
        let decoded = untyped(&node, row.case);
        assert_eq!(
            decoded, row.value,
            "case {:?}: expected the typed payload to decode to {:?}, got {decoded:?}",
            row.case, row.value
        );
    }
}

/// The value a typed node stands for: `m` is a map of typed values under its own keys, `l` a
/// sequence of them, and every other tag a scalar whose value is carried as it is. A node that
/// is not of that form fails the case, because a reader of the history cannot decode it.
fn untyped(node: &Value, case: &str) -> Value {
    let tag = node
        .get("t")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a typed node with a tag, got {node}"));
    let value = node
        .get("v")
        .unwrap_or_else(|| panic!("case {case:?}: expected a typed node with a value, got {node}"));
    match tag {
        "m" => {
            let held = value.as_object().unwrap_or_else(|| {
                panic!("case {case:?}: expected a map of typed values, got {value}")
            });
            Value::Object(
                held.iter()
                    .map(|(key, held)| (key.clone(), untyped(held, case)))
                    .collect(),
            )
        }
        "l" => {
            let held = value.as_array().unwrap_or_else(|| {
                panic!("case {case:?}: expected a sequence of typed values, got {value}")
            });
            Value::Array(held.iter().map(|held| untyped(held, case)).collect())
        }
        _ => value.clone(),
    }
}

/// The `Result.Payload` of the first `StepSucceeded` event a history reports, or `None` when
/// it reports none.
fn step_result_payload(history: &Value) -> Option<String> {
    history
        .get("Events")?
        .as_array()?
        .iter()
        .find(|event| event.get("EventType").and_then(Value::as_str) == Some(STEP_SUCCEEDED))?
        .pointer("/StepSucceededDetails/Result/Payload")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// `Invoke` on the function, SYNCHRONOUSLY, carrying `value` as the event's own value and
/// naming the durable execution it starts.
///
/// The shared durable-invocation helper of this target sends the event its own suite owns, so
/// a suite that chooses the event sends the call itself — the same request either way.
async fn invoke_durable_with(
    router: &MultiServiceRouter,
    name: &str,
    execution: &str,
    value: &Value,
) -> Answer {
    send(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/invocations"),
        "application/json",
        serde_json::to_vec(&json!({ "value": value })).expect("the event serializes"),
        &[
            ("x-amz-invocation-type", "RequestResponse".to_string()),
            (EXECUTION_NAME_HEADER, execution.to_string()),
        ],
    )
    .await
}

/// A durable function on `name` running [`ECHO_STEP_HANDLER`], its payload data encrypted
/// under `key_arn`.
async fn create_echo_function(router: &MultiServiceRouter, name: &str, key_arn: &str) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": DURABLE_RUNTIME,
            "Handler": "lambda_function.lambda_handler",
            "Timeout": 30,
            "DurableConfig": { "KMSKeyArn": key_arn, "ExecutionTimeout": 900 },
            "Code": { "ZipFile": base64_of(&package(ECHO_STEP_HANDLER)) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "setup {name:?}: expected 201 from CreateFunction, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// The deployment archive as `Code$ZipFile` carries it.
fn base64_of(bytes: &[u8]) -> Value {
    use base64::Engine as _;
    json!(base64::engine::general_purpose::STANDARD.encode(bytes))
}
