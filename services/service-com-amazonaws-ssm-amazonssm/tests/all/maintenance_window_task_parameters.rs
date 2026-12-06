// SPDX-License-Identifier: CC0-1.0

//! What `TaskInvocationParameters` a maintenance-window task may be registered — and updated —
//! with, end to end over the front door a client uses.
//!
//! The rule both writes are held to, from the member's own documentation on each of them
//! (`RegisterTaskWithMaintenanceWindowRequest$TaskInvocationParameters`,
//! `UpdateMaintenanceWindowTaskRequest$TaskInvocationParameters`): "the parameters that the
//! task should use during execution. Populate only the fields that match the task type. All
//! other fields should be empty." Two things make a stated structure one no run could
//! dispatch, and each is refused 400 `ValidationException` with nothing written:
//!
//! 1. a block for a task type OTHER than the task's own — every row of the first table below
//!    is one task type paired with one block, so each of the four types is shown to take its
//!    own block and to refuse each of the other three;
//! 2. text that is no JSON document in a member the model documents as one — "the inputs for
//!    the `STEP_FUNCTIONS` task" (`MaintenanceWindowStepFunctionsParameters$Input`), handed to
//!    `StartExecution` as the execution's input, and "JSON to provide to your Lambda function
//!    as input" (`MaintenanceWindowLambdaParameters$Payload`), handed to `Invoke` as the
//!    function's payload. The rows span the classes of document (object, array, string,
//!    number, literal, a template whose pseudo parameters stand inside strings, none at all)
//!    and the classes of text that is none (prose, a truncated value, a document with trailing
//!    text, another notation's quoting, an unquoted member name).
//!
//! An accepted registration is read back through `GetMaintenanceWindowTask`, and a refused one
//! leaves the window's tasks exactly as they were, so neither refusal is asserted on its status
//! alone. The mismatched-block refusal states the one sentence the service answers for the
//! structure as a whole (it names no member, task type or window); the JSON one names the
//! member and the task type it was stated for, so a client can tell the two apart by text.
//!
//! The structure is read BEFORE the window id is resolved, so a register that breaks the rule
//! and names a window this endpoint holds none of is answered by the body's own refusal; one row
//! pins that order.
//!
//! Every case goes through the shared harness in `all/parameter_store.rs`, which dispatches
//! `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, error_code, error_message, router, REGION};

/// The four `MaintenanceWindowTaskType` values (the modelled enum of that shape), each with
/// the invocation-parameter block that MATCHES it and a `TaskArn` of the form its own
/// documentation describes for that type.
const TASK_TYPES: &[(&str, &str, &str)] = &[
    ("RUN_COMMAND", "RunCommand", "AWS-RunShellScript"),
    ("AUTOMATION", "Automation", "AWS-RestartEC2Instance"),
    (
        "STEP_FUNCTIONS",
        "StepFunctions",
        "arn:aws:states:us-west-2:123456789012:stateMachine:maintenance",
    ),
    (
        "LAMBDA",
        "Lambda",
        "arn:aws:lambda:us-west-2:123456789012:function:maintenance",
    ),
];

/// A stated instance of each block, carrying only members that block's own shape declares.
fn block_body(block: &str) -> Value {
    match block {
        "RunCommand" => json!({ "Comment": "the maintenance run", "TimeoutSeconds": 600 }),
        "Automation" => json!({ "DocumentVersion": "$DEFAULT" }),
        "StepFunctions" => json!({ "Name": "maintenance-run" }),
        "Lambda" => json!({ "Qualifier": "$LATEST" }),
        other => panic!("no such invocation-parameter block: {other:?}"),
    }
}

/// What a write refusing a block that is no block of the task's own type says: the one sentence
/// the service answers for the structure as a whole, which carries no part of the request — no
/// member name, no task type, no window id, no value.
const MISMATCH_MESSAGE: &str = "Task Invocation Parameters must contain an entry only for the \
                                Task Type specified in the Window Task.";

/// What a write refusing text that is no JSON document says, naming the member stated and the
/// task type whose block it belongs to.
fn not_json_message(member: &str, task_type: &str) -> String {
    format!("The {member} parameter for {task_type} must be valid JSON.")
}

/// Create a window at [`REGION`]'s endpoint and answer the id it minted.
///
/// The schedule names a weekly instant rather than one that is due, so no run of the window
/// opens while the case runs: every case here is about what the WRITE admits.
async fn window(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, response) = call_in_region(
        router,
        REGION,
        "CreateMaintenanceWindow",
        &json!({
            "Name": name,
            "Schedule": "cron(0 3 ? * SUN *)",
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window this case registers tasks with must be created, got {status} \
         {response}"
    );
    response["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create reports a WindowId, got {response}"))
        .to_string()
}

/// A register body for `task_type` carrying `parameters` as its `TaskInvocationParameters`.
fn register_body(window_id: &str, task_type: &str, task_arn: &str, parameters: &Value) -> Value {
    json!({
        "WindowId": window_id,
        "TaskType": task_type,
        "TaskArn": task_arn,
        "MaxConcurrency": "1",
        "MaxErrors": "1",
        "Targets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
        "TaskInvocationParameters": parameters,
    })
}

/// `RegisterTaskWithMaintenanceWindow` at [`REGION`]'s endpoint.
async fn register(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call_in_region(router, REGION, "RegisterTaskWithMaintenanceWindow", body).await
}

/// The same write, asserting it succeeded, and answering the `WindowTaskId` it minted.
async fn register_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, response) = register(router, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the register {body} must succeed, got {status} {response}"
    );
    response["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a register reports a WindowTaskId, got {response}")
        })
        .to_string()
}

/// Assert `body` is refused 400 `ValidationException` carrying `message`.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
    message: &str,
) {
    let (status, response) = call_in_region(router, REGION, operation, body).await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected {operation} to be refused, got {status} {response}"
    );
    assert_eq!(
        error_message(&response),
        message,
        "case {case:?}: expected the refusal to state the rule, got {response}"
    );
}

/// The `TaskInvocationParameters` `GetMaintenanceWindowTask` reports for one task.
async fn reported_parameters(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    window_task_id: &str,
) -> Value {
    let (status, response) = call_in_region(
        router,
        REGION,
        "GetMaintenanceWindowTask",
        &json!({ "WindowId": window_id, "WindowTaskId": window_task_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read of {window_task_id:?} must succeed, got {status} {response}"
    );
    response["TaskInvocationParameters"].clone()
}

/// The ids of the tasks a window holds, as `DescribeMaintenanceWindowTasks` reports them.
async fn task_ids_of(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<String> {
    let (status, response) = call_in_region(
        router,
        REGION,
        "DescribeMaintenanceWindowTasks",
        &json!({ "WindowId": window_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the describe of {window_id:?}'s tasks must succeed, got {status} \
         {response}"
    );
    let mut ids: Vec<String> = response["Tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|task| task["WindowTaskId"].as_str().unwrap_or_default().to_string())
        .collect();
    ids.sort();
    ids
}

/// RULE, half 1: a task takes the invocation-parameter block that MATCHES its type and refuses
/// a block of any other type — whichever of the four types it is, and whichever of the other
/// three blocks is stated, alone or beside its own.
#[tokio::test]
async fn only_the_block_that_matches_the_task_type_is_registered() {
    let router = router();
    let case = "the block table";
    let window_id = window(&router, case, "invocation-block-table").await;
    let mut accepted: Vec<String> = Vec::new();

    for (task_type, matching, task_arn) in TASK_TYPES {
        // Its OWN block is what the registration takes, and what a read reports back.
        let own = json!({ *matching: block_body(matching) });
        let why = format!("a {task_type} task carrying its own {matching} block");
        let window_task_id =
            register_ok(&router, &why, &register_body(&window_id, task_type, task_arn, &own)).await;
        assert_eq!(
            reported_parameters(&router, &why, &window_id, &window_task_id).await,
            own,
            "case {why:?}: expected the read to report the block the register stated"
        );
        accepted.push(window_task_id);

        for (_, foreign, _) in TASK_TYPES.iter().filter(|(_, block, _)| block != matching) {
            // The foreign block ALONE, and the foreign block beside the matching one: either
            // way a field that does not match the task type was populated.
            let rows = [
                ("alone", json!({ *foreign: block_body(foreign) })),
                (
                    "beside its own",
                    json!({ *matching: block_body(matching), *foreign: block_body(foreign) }),
                ),
            ];
            for (how, parameters) in rows {
                let why = format!("a {task_type} task carrying the {foreign} block {how}");
                assert_refused(
                    &router,
                    &why,
                    "RegisterTaskWithMaintenanceWindow",
                    &register_body(&window_id, task_type, task_arn, &parameters),
                    MISMATCH_MESSAGE,
                )
                .await;
            }
        }
    }

    // Which refusal wins when the request breaks this rule AND names a window this endpoint
    // holds none of: the structure is read before the window is resolved, so the body's own
    // refusal is the answer and no window is looked up.
    let why = "a foreign block on a register naming a window nothing minted";
    assert_refused(
        &router,
        why,
        "RegisterTaskWithMaintenanceWindow",
        &register_body(
            "mw-00000000000000000",
            "STEP_FUNCTIONS",
            "arn:aws:states:us-west-2:123456789012:stateMachine:maintenance",
            &json!({ "Lambda": block_body("Lambda") }),
        ),
        MISMATCH_MESSAGE,
    )
    .await;

    // Nothing a refusal touched was written: the window holds exactly the tasks the accepted
    // registers minted.
    accepted.sort();
    assert_eq!(
        task_ids_of(&router, case, &window_id).await,
        accepted,
        "case {case:?}: expected only the accepted registers to have written a task"
    );
}

/// The documents a member the model documents as JSON is handed, and the text that is none.
///
/// (case, the text, whether it is a JSON document)
const DOCUMENTS: &[(&str, &str, bool)] = &[
    ("an object", "{\"probe\":\"value\"}", true),
    (
        "a template whose pseudo parameters stand inside strings",
        "{\"run\":\"{{WINDOW_EXECUTION_ID}}\",\"target\":\"{{TARGET_ID}}\"}",
        true,
    ),
    ("an array", "[1,2,3]", true),
    ("a string", "\"the input\"", true),
    ("a number", "17", true),
    ("a literal", "null", true),
    ("none at all, which the modelled length admits", "", true),
    ("prose", "run the state machine", false),
    ("a truncated value", "{\"probe\":", false),
    ("a document with trailing text", "{} and more", false),
    ("another notation's quoting", "'the input'", false),
    ("an unquoted member name", "{probe:1}", false),
];

/// RULE, half 2: a member the model documents as a JSON document is held to BEING one — the
/// `STEP_FUNCTIONS` task's `Input` and the `LAMBDA` task's `Payload` alike — and an accepted
/// one is read back exactly as it was stated.
#[tokio::test]
async fn a_member_documented_as_a_json_document_must_be_one() {
    let router = router();
    let case = "the document table";
    let window_id = window(&router, case, "invocation-json-table").await;
    let mut accepted: Vec<String> = Vec::new();

    for (why, text, is_document) in DOCUMENTS {
        // The same text in each of the two members, each in the block of its own task type: one
        // reading of "a JSON document" rather than one per member.
        let rows = [
            (
                "STEP_FUNCTIONS",
                "arn:aws:states:us-west-2:123456789012:stateMachine:maintenance",
                "Input",
                "Step Functions",
                json!({ "StepFunctions": { "Input": text } }),
            ),
            (
                "LAMBDA",
                "arn:aws:lambda:us-west-2:123456789012:function:maintenance",
                "Payload",
                "Lambda",
                // A blob member travels as the base64 of its bytes.
                json!({ "Lambda": { "Payload": ::aws_smithy_types::base64::encode(text) } }),
            ),
        ];
        for (task_type, task_arn, member, words, parameters) in rows {
            let why = format!("the {words} {member} parameter stating {why}");
            let body = register_body(&window_id, task_type, task_arn, &parameters);
            if *is_document {
                let window_task_id = register_ok(&router, &why, &body).await;
                assert_eq!(
                    reported_parameters(&router, &why, &window_id, &window_task_id).await,
                    parameters,
                    "case {why:?}: expected the read to report the document the register stated"
                );
                accepted.push(window_task_id);
            } else {
                assert_refused(
                    &router,
                    &why,
                    "RegisterTaskWithMaintenanceWindow",
                    &body,
                    &not_json_message(member, words),
                )
                .await;
            }
        }
    }

    accepted.sort();
    assert_eq!(
        task_ids_of(&router, case, &window_id).await,
        accepted,
        "case {case:?}: expected only the registers stating a document to have written a task"
    );
}

/// RULE, both halves, on the UPDATE: no update changes a task's type, so an update's structure
/// is held to the type the TASK holds — and a refused update leaves the task exactly as it was.
#[tokio::test]
async fn an_update_is_held_to_the_type_the_task_holds() {
    let router = router();
    let case = "the update case";
    let window_id = window(&router, case, "invocation-update").await;
    let stated = json!({ "StepFunctions": { "Input": "{\"probe\":\"first\"}" } });
    let window_task_id = register_ok(
        &router,
        case,
        &register_body(
            &window_id,
            "STEP_FUNCTIONS",
            "arn:aws:states:us-west-2:123456789012:stateMachine:maintenance",
            &stated,
        ),
    )
    .await;

    let update = |parameters: Value| {
        json!({
            "WindowId": window_id,
            "WindowTaskId": window_task_id,
            "TaskInvocationParameters": parameters,
        })
    };

    // (case, the structure the update supplies, the refusal it earns)
    let refused: Vec<(&str, Value, String)> = vec![
        (
            "a Lambda block on a STEP_FUNCTIONS task",
            json!({ "Lambda": { "Qualifier": "$LATEST" } }),
            MISMATCH_MESSAGE.to_string(),
        ),
        (
            "a RunCommand block on a STEP_FUNCTIONS task",
            json!({ "RunCommand": { "Comment": "the maintenance run" } }),
            MISMATCH_MESSAGE.to_string(),
        ),
        (
            "an Input that is no JSON document",
            json!({ "StepFunctions": { "Input": "run the state machine" } }),
            not_json_message("Input", "Step Functions"),
        ),
    ];
    for (why, parameters, message) in refused {
        assert_refused(
            &router,
            why,
            "UpdateMaintenanceWindowTask",
            &update(parameters),
            &message,
        )
        .await;
        assert_eq!(
            reported_parameters(&router, why, &window_id, &window_task_id).await,
            stated,
            "case {why:?}: expected the refused update to have written nothing"
        );
    }

    // The task's OWN block, carrying a document, is what the update takes — and what the read
    // reports once it has.
    let replaced = json!({ "StepFunctions": { "Input": "{\"probe\":\"second\"}" } });
    let (status, response) = call_in_region(
        &router,
        REGION,
        "UpdateMaintenanceWindowTask",
        &update(replaced.clone()),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the update stating the matching block and a document must succeed, got \
         {status} {response}"
    );
    assert_eq!(
        reported_parameters(&router, case, &window_id, &window_task_id).await,
        replaced,
        "case {case:?}: expected the read to report what the accepted update persisted"
    );
}

/// The RULE as the TEXT a client branches on: whatever the task's type, whichever of the other
/// three blocks is stated and whichever shape the violation takes (that block alone, or beside
/// the task's own), both writes answer the ONE fixed sentence the service states for a
/// mis-typed invocation structure — never a sentence carrying a member name, a task type, a
/// window id or any other part of the request, and never one of the per-member JSON refusals
/// this same validation raises.
#[tokio::test]
async fn the_mismatched_block_refusal_is_one_fixed_sentence_on_both_writes() {
    let router = router();
    let case = "the refusal-text table";
    let window_id = window(&router, case, "invocation-block-text").await;

    for (task_type, matching, task_arn) in TASK_TYPES {
        // A task of this type, stating only its own block: what the update rows below update,
        // and what each refused update must leave untouched.
        let own = json!({ *matching: block_body(matching) });
        let why = format!("a {task_type} task stating only its own {matching} block");
        let window_task_id =
            register_ok(&router, &why, &register_body(&window_id, task_type, task_arn, &own)).await;

        for (_, foreign, _) in TASK_TYPES.iter().filter(|(_, block, _)| block != matching) {
            let shapes = [
                ("alone", json!({ *foreign: block_body(foreign) })),
                (
                    "beside its own",
                    json!({ *matching: block_body(matching), *foreign: block_body(foreign) }),
                ),
            ];
            for (how, parameters) in shapes {
                let registering =
                    format!("registering a {task_type} task with the {foreign} block {how}");
                assert_refused(
                    &router,
                    &registering,
                    "RegisterTaskWithMaintenanceWindow",
                    &register_body(&window_id, task_type, task_arn, &parameters),
                    MISMATCH_MESSAGE,
                )
                .await;

                let updating =
                    format!("updating a {task_type} task with the {foreign} block {how}");
                assert_refused(
                    &router,
                    &updating,
                    "UpdateMaintenanceWindowTask",
                    &json!({
                        "WindowId": window_id,
                        "WindowTaskId": window_task_id,
                        "TaskInvocationParameters": parameters,
                    }),
                    MISMATCH_MESSAGE,
                )
                .await;
                assert_eq!(
                    reported_parameters(&router, &updating, &window_id, &window_task_id).await,
                    own,
                    "case {updating:?}: expected the refused update to have written nothing"
                );
            }
        }
    }

    // Nothing of a request can appear in the sentence, so no caller sees it vary: neither the
    // window it named, nor the type it registered, nor the block it populated.
    for part in [
        window_id.as_str(),
        "RUN_COMMAND",
        "AUTOMATION",
        "STEP_FUNCTIONS",
        "LAMBDA",
        "RunCommand",
        "Automation",
        "StepFunctions",
        "Lambda",
    ] {
        assert!(
            !MISMATCH_MESSAGE.contains(part),
            "case {part:?}: expected the refusal to carry no part of the request, got \
             {MISMATCH_MESSAGE:?}"
        );
    }

    // And it is none of the OTHER ValidationExceptions this validation raises, so a client
    // branching on the text tells a mis-typed structure apart from a member that is no JSON
    // document.
    for (member, words) in [("Input", "Step Functions"), ("Payload", "Lambda")] {
        let other = not_json_message(member, words);
        assert_ne!(
            MISMATCH_MESSAGE, other,
            "case {member:?}: expected the mismatch refusal to differ from {other:?}"
        );
    }
}
