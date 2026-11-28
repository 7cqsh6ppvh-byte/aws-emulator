// SPDX-License-Identifier: CC0-1.0

//! The NESTING a durable execution's operations are recorded with, and what the replay state
//! reports of the operations nested below a context that has COMPLETED.
//!
//! RULE: `OperationUpdate$ParentId` is "the unique identifier of the parent operation, if this
//! operation is running within a child context", so the nesting a checkpoint declares is the
//! operation's own fact and is recorded with it — `GetDurableExecutionHistory` reports it as
//! `Event$ParentId` and `GetDurableExecutionState` as `Operation$ParentId`. And
//! `GetDurableExecutionState` states what that nesting decides: "completed operations with
//! children don't include child operation details since they don't need to be replayed", which
//! `ContextDetails$ReplayChildren` is the report of ("whether the state data of child
//! operations of this completed context should be included"). So while a context is still
//! running its children carry their state data, and once it has completed the context's own
//! result stands in for them and every operation nested below it — at any depth — is reported
//! without its details.
//!
//! The rows differ along what the rule generalises over: the depth of the nesting (a child of a
//! context, and an operation nested below that child), the type of the nested operation (a
//! step, a wait), and whether the context above it has completed.
//!
//! Every assertion is over real HTTP requests through the router — the checkpoints that record
//! the nesting go through `CheckpointDurableExecution`, and the state is read back through
//! `GetDurableExecutionState` — so a nesting no checkpoint recorded fails here.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_checkpoints::{checkpoint, current_token, start_execution};
use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, package_bytes, router_on, zip_file, Answer,
    ROLE,
};

/// The `DurableConfig$ExecutionTimeout` the function here runs under, in seconds: far longer
/// than this suite takes, so nothing times out while it reads.
const EXECUTION_TIMEOUT: u64 = 3_600;

/// The contexts and the operations nested below them, by the ids their checkpoints carry.
const COMPLETED_CONTEXT: &str = "ctx-done";
const RUNNING_CONTEXT: &str = "ctx-live";
const CHILD_OF_COMPLETED: &str = "done-step";
const GRANDCHILD_OF_COMPLETED: &str = "done-wait";
const CHILD_OF_RUNNING: &str = "live-step";

/// The durable function whose execution this suite checkpoints.
async fn create_durable_function(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "DurableConfig": { "ExecutionTimeout": EXECUTION_TIMEOUT },
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must answer 201, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    make_activation_due(engine);
}

/// `GetDurableExecutionState` on `arn`, carrying `token`. The label is not greedy, so the
/// ARN's slashes are percent-encoded in the path exactly as an SDK encodes them, and so are
/// the characters a base64 token carries that a query field would read as something else.
async fn state(router: &MultiServiceRouter, arn: &str, token: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!(
            "/2025-12-01/durable-executions/{}/state?CheckpointToken={}",
            arn.replace('/', "%2F"),
            token
                .replace('+', "%2B")
                .replace('/', "%2F")
                .replace('=', "%3D")
        ),
        &Value::Null,
    )
    .await
}

/// `GetDurableExecutionHistory` on `arn`, which is where the recorded nesting is read back
/// event by event.
async fn history(router: &MultiServiceRouter, arn: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!(
            "/2025-12-01/durable-executions/{}/history",
            arn.replace('/', "%2F")
        ),
        &Value::Null,
    )
    .await
}

/// The operations an answer reported, in the order it reported them.
fn operations(answer: &Answer) -> Vec<Value> {
    answer
        .json()
        .get("Operations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// RULE: the nesting a checkpoint declares is recorded, and the state data of the operations
/// nested below a COMPLETED context is left out of the replay state.
#[tokio::test]
async fn the_operations_nested_below_a_completed_context_report_no_state_data() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "durable-nested-operations";
    create_durable_function(&router, &engine, function).await;

    let name = "nested";
    let arn = start_execution(&engine, function, name, b"{}");
    let carried = current_token(&engine, function, name).expect("a running execution holds a token");

    // A context that COMPLETED, with a step nested inside it and a wait nested inside that
    // step — so the rule is exercised past the first level of nesting — beside a context still
    // RUNNING with a step of its own.
    let applied = checkpoint(
        &router,
        &arn,
        &json!({
            "CheckpointToken": carried,
            "Updates": [
                { "Id": COMPLETED_CONTEXT, "Type": "CONTEXT", "Action": "START",
                  "Name": "finished-branch" },
                { "Id": CHILD_OF_COMPLETED, "ParentId": COMPLETED_CONTEXT, "Type": "STEP",
                  "Action": "START", "Name": "inner" },
                { "Id": CHILD_OF_COMPLETED, "ParentId": COMPLETED_CONTEXT, "Type": "STEP",
                  "Action": "SUCCEED", "Payload": "{\"inner\":true}" },
                { "Id": GRANDCHILD_OF_COMPLETED, "ParentId": CHILD_OF_COMPLETED,
                  "Type": "WAIT", "Action": "START", "WaitOptions": { "WaitSeconds": 5 } },
                { "Id": COMPLETED_CONTEXT, "Type": "CONTEXT", "Action": "SUCCEED",
                  "Payload": "{\"context\":\"finished\"}" },
                { "Id": RUNNING_CONTEXT, "Type": "CONTEXT", "Action": "START",
                  "Name": "live-branch" },
                { "Id": CHILD_OF_RUNNING, "ParentId": RUNNING_CONTEXT, "Type": "STEP",
                  "Action": "START", "Name": "still-needed" },
                { "Id": CHILD_OF_RUNNING, "ParentId": RUNNING_CONTEXT, "Type": "STEP",
                  "Action": "SUCCEED", "Payload": "{\"inner\":\"still-needed\"}" },
            ],
        }),
    )
    .await;
    assert_eq!(
        applied.status,
        200,
        "the checkpoint of the nested operations must be applied, got {} {}",
        applied.status,
        String::from_utf8_lossy(&applied.body)
    );

    // The nesting reached the history, which is the one record every read projects.
    let recorded = history(&router, &arn).await;
    assert_eq!(
        recorded.status,
        200,
        "the history of the execution is answered 200, got {} {}",
        recorded.status,
        String::from_utf8_lossy(&recorded.body)
    );
    let events = recorded
        .json()
        .get("Events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let parent_of_event = |id: &str| -> Option<String> {
        events
            .iter()
            .find(|event| event.get("Id").and_then(Value::as_str) == Some(id))
            .and_then(|event| event.get("ParentId").and_then(Value::as_str))
            .map(str::to_string)
    };
    for (case, id, parent) in [
        (
            "the step inside the completed context",
            CHILD_OF_COMPLETED,
            COMPLETED_CONTEXT,
        ),
        (
            "the wait inside that step",
            GRANDCHILD_OF_COMPLETED,
            CHILD_OF_COMPLETED,
        ),
        (
            "the step inside the running context",
            CHILD_OF_RUNNING,
            RUNNING_CONTEXT,
        ),
    ] {
        assert_eq!(
            parent_of_event(id).as_deref(),
            Some(parent),
            "case {case:?}: the recorded event must name the operation it runs inside, got {}",
            String::from_utf8_lossy(&recorded.body)
        );
    }

    let current =
        current_token(&engine, function, name).expect("the applied checkpoint rotated the token");
    let read = state(&router, &arn, &current).await;
    assert_eq!(
        read.status,
        200,
        "the replay state is answered 200, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    let reported = operations(&read);
    let one = |id: &str| -> Value {
        reported
            .iter()
            .find(|operation| operation.get("Id").and_then(Value::as_str) == Some(id))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "the operation {id} must be reported, got {}",
                    String::from_utf8_lossy(&read.body)
                )
            })
    };

    // Each row is one reported operation, the operation it must name as its parent, the details
    // member its own type reports its state data in, and whether that data must be reported —
    // which the status of the context ABOVE it decides, not its own.
    let rows: Vec<(&str, &str, Option<&str>, &str, bool)> = vec![
        (
            "the completed context itself",
            COMPLETED_CONTEXT,
            None,
            "ContextDetails",
            true,
        ),
        (
            "a step nested inside the completed context",
            CHILD_OF_COMPLETED,
            Some(COMPLETED_CONTEXT),
            "StepDetails",
            false,
        ),
        (
            "a wait nested below that step",
            GRANDCHILD_OF_COMPLETED,
            Some(CHILD_OF_COMPLETED),
            "WaitDetails",
            false,
        ),
        (
            "a step nested inside the running context",
            CHILD_OF_RUNNING,
            Some(RUNNING_CONTEXT),
            "StepDetails",
            true,
        ),
    ];
    for (case, id, parent, member, keeps_its_data) in rows {
        let operation = one(id);
        assert_eq!(
            operation.get("ParentId").and_then(Value::as_str),
            parent,
            "case {case:?}: expected the parent {parent:?}, got {operation}"
        );
        assert_eq!(
            operation.get(member).is_some(),
            keeps_its_data,
            "case {case:?}: expected its {member} to be reported = {keeps_its_data}, got \
             {operation}"
        );
    }

    // What a replay uses in place of the children's state data is the completed context's own
    // result, and `ReplayChildren` is the report of which of the two each context's children
    // got.
    assert_eq!(
        one(COMPLETED_CONTEXT).pointer("/ContextDetails/Result"),
        Some(&json!(r#"{"context":"finished"}"#)),
        "the completed context must report its own result, got {}",
        one(COMPLETED_CONTEXT)
    );
    assert_eq!(
        one(CHILD_OF_RUNNING).pointer("/StepDetails/Result"),
        Some(&json!(r#"{"inner":"still-needed"}"#)),
        "the step inside the running context must report the result a replay still needs, got {}",
        one(CHILD_OF_RUNNING)
    );
    for (case, id, replay_children) in [
        ("the completed context", COMPLETED_CONTEXT, false),
        ("the running context", RUNNING_CONTEXT, true),
    ] {
        assert_eq!(
            one(id).pointer("/ContextDetails/ReplayChildren"),
            Some(&json!(replay_children)),
            "case {case:?}: expected ReplayChildren {replay_children}, got {}",
            one(id)
        );
    }
}
