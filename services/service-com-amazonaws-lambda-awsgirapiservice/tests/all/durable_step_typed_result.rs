// SPDX-License-Identifier: CC0-1.0

//! What a STEP's result looks like in a durable execution's history.
//!
//! THE RULE: an operation's result payload in a durable execution's history is the JSON the
//! operation's own work produced, with nothing wrapped around it —
//! `StepSucceededDetails$Result` and `ExecutionSucceededDetails$Result` target the SAME shape
//! (`EventResult`, `smithy_query(query="shape", shape="StepSucceededDetails")`), whose
//! `Payload` is "the result payload", so a step's result is recorded exactly as the
//! execution's own is and decodes with one plain `json` read. A step's payload is therefore
//! NOT a typed-value envelope of the form `{"t": <tag>, "v": <value>}`: a client reading step
//! checkpoints out of the history gets the value the step returned.
//!
//! The rows differ along what the rule generalises over: the KIND of value the step returns —
//! a map, a sequence, nesting of both, text, a whole number, a number with a fraction, a
//! boolean and nothing at all — each asserted to arrive as the very JSON value it is. Two
//! rows differ only in the TYPES inside one map, which is what a typed envelope would have
//! told apart and plain JSON records as it is.
//!
//! Every row RUNS the handler: the payload under test is the one the runtime's own durable SDK
//! checkpointed while the step ran, read back over the wire through
//! `GetDurableExecutionHistory`, and each row also reads the SAME history's
//! `ExecutionSucceeded` result, so the two results of one history are proved to be encoded the
//! same way.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_completion::{
    created_key, read_history, result_payload, router_with_key_service, wait_until_active,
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

/// One row: the value the step returns, which its recorded result must BE.
struct Returned {
    /// What makes this row its own case.
    case: &'static str,
    /// The value the step returns, which the recorded payload must decode to.
    value: Value,
}

/// RULE: the step's checkpointed result is the JSON its work returned, the way the execution's
/// own result is recorded — no envelope around it.
#[tokio::test]
async fn a_step_result_is_checkpointed_as_the_json_it_returned() {
    let rows = [
        Returned {
            case: "a map of scalars",
            value: json!({ "charged": 7, "note": "ok" }),
        },
        Returned {
            case: "a map whose values are text where the row above has numbers",
            value: json!({ "charged": "7", "note": "ok" }),
        },
        Returned {
            case: "a sequence of mixed scalars",
            value: json!([1, "two", false]),
        },
        Returned {
            case: "a map nesting a map and a sequence",
            value: json!({ "outer": { "inner": [1, 2] } }),
        },
        Returned {
            case: "text",
            value: json!("hello"),
        },
        Returned {
            case: "a whole number",
            value: json!(7),
        },
        Returned {
            case: "a number with a fraction",
            value: json!(1.5),
        },
        Returned {
            case: "a boolean",
            value: json!(true),
        },
        Returned {
            case: "nothing at all",
            value: Value::Null,
        },
    ];

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_with_key_service(&engine);
    let key_arn = created_key(&router).await;
    let name = "durable-step-result";
    create_echo_function(&router, name, &key_arn).await;
    wait_until_active(&engine, &router, "the step-result function", name, "$LATEST").await;

    for (index, row) in rows.iter().enumerate() {
        let execution = format!("exec-step-result-{index}");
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
        let decoded: Value = serde_json::from_str(&payload).unwrap_or_else(|error| {
            panic!(
                "case {:?}: expected the payload to be JSON, got {payload:?} ({error})",
                row.case
            )
        });
        assert_eq!(
            decoded, row.value,
            "case {:?}: expected the step's recorded result to be {:?}, got {decoded:?} from \
             {payload:?}",
            row.case, row.value
        );
        // The SAME history's execution result, read the one way a result payload is read:
        // both results of one history decode with a plain `json` read.
        let execution_result = result_payload(&reported).unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the execution's own result in the history, got {reported}",
                row.case
            )
        });
        assert_eq!(
            execution_result,
            json!({ "got": row.value }),
            "case {:?}: expected the execution's recorded result to be the handler's own JSON, \
             got {execution_result:?}",
            row.case
        );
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
