// SPDX-License-Identifier: CC0-1.0

//! The sentence a maintenance-window task that the addressed window does not hold is refused
//! with, pinned over the whole class rather than over one dead id.
//!
//! ONE rule: **an operation that addresses a task of a maintenance window by `WindowTaskId`,
//! where the named window holds no task under that id, is refused HTTP 400
//! `DoesNotExistException` whose message names the KIND of resource that does not exist and
//! the id the request carried — `Maintenance window task <WindowTaskId> does not exist` — and
//! nothing else, the addressed window's id included.** The id is copied from the request
//! verbatim, and the refusal happens before anything is written.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the OPERATION that addresses the task (`GetMaintenanceWindowTask`, the reporting one,
//!   and `UpdateMaintenanceWindowTask`, the mutating one — the two operations the model binds
//!   `WindowTaskId` on beside the deregistration, which treats a task the window no longer
//!   holds as the state the request asks for);
//! * WHY the window holds no such task: no register ever minted the id, a register of another
//!   window of the same Region minted it, a register at ANOTHER Region's endpoint minted it,
//!   and a deregistration took it;
//! * the FORM of the id the request carries: the lower-case 8-4-4-4-12 hexadecimal the
//!   register mints, and the upper-case hexadecimal the published expression also admits
//!   (`smithy_query(query="shape",shape="MaintenanceWindowTaskId")`:
//!   `^[0-9a-fA-F]{8}\-…$`), which the sentence must echo as written;
//! * what the update CARRIES besides the two ids: nothing at all, a one-member patch, and a
//!   replacing update stating the member a replacement requires.
//!
//! Every call goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — and every task these cases address was registered
//! through `RegisterTaskWithMaintenanceWindow` here, so each refusal is computed from
//! persisted state.
//!
//! The WINDOW's own not-found sentence is the separate refusal, and `all/maintenance_window_
//! refusal_wording.rs` pins it beside this one; what is added here is the span that file's
//! table does not carry — the id's upper-case form, a task of another Region's endpoint, the
//! members an update carries beside the two ids, and the read-back proving a refused update
//! wrote nothing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, error_code, error_message, router, REGION};

/// A second Region's endpoint, so one row addresses a task whose register ran elsewhere: a
/// window and its tasks belong to the Region they were created through.
const OTHER_REGION: &str = "eu-central-1";

/// An id of the published 8-4-4-4-12 form that no register has minted.
const UNMINTED_TASK_ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

/// The same form written in the UPPER-case hexadecimal the published expression also admits,
/// and which no register has minted either.
const UNMINTED_UPPER_TASK_ID: &str = "0F1E2D3C-4B5A-6978-8796-A5B4C3D2E1F0";

/// The sentence the service refuses a task id the addressed window holds no task for with.
fn task_does_not_exist(window_task_id: &str) -> String {
    format!("Maintenance window task {window_task_id} does not exist")
}

/// Create a maintenance window at `region`'s endpoint and answer the id it minted.
async fn window(router: &MultiServiceRouter, case: &str, region: &str, name: &str) -> String {
    let (status, response) = call_in_region(
        router,
        region,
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
        "case {case:?}: the window this case needs must be created, got {status} {response}"
    );
    response["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create reports a WindowId, got {response}"))
        .to_string()
}

/// Register one task with `window_id` at `region`'s endpoint and answer the id it minted.
async fn task(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    window_id: &str,
    priority: i32,
) -> String {
    let (status, response) = call_in_region(
        router,
        region,
        "RegisterTaskWithMaintenanceWindow",
        &json!({
            "WindowId": window_id,
            "TaskArn": "AWS-RunShellScript",
            "TaskType": "RUN_COMMAND",
            "Priority": priority,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task this case needs must be registered, got {status} {response}"
    );
    response["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a register reports an id, got {response}"))
        .to_string()
}

/// Read one task back, asserting the read is served, and answer the reported task.
async fn read_task(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    window_id: &str,
    window_task_id: &str,
) -> Value {
    let (status, response) = call_in_region(
        router,
        region,
        "GetMaintenanceWindowTask",
        &json!({ "WindowId": window_id, "WindowTaskId": window_task_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task that does exist must be readable, got {status} {response}"
    );
    response
}

/// Assert `body` is refused by the rule's sentence for `window_task_id` under `operation`.
async fn refused_by_the_task_sentence(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    window_id: &str,
    window_task_id: &str,
    body: &Value,
) {
    let (status, response) = call_in_region(router, REGION, operation, body).await;
    let expected = task_does_not_exist(window_task_id);
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "DoesNotExistException"),
        "case {case:?}: expected 400 DoesNotExistException, got {status} {response}"
    );
    let stated = error_message(&response);
    assert_eq!(
        stated, expected,
        "case {case:?}: expected {expected:?}, got {stated:?}"
    );
    assert!(
        !stated.contains(window_id),
        "case {case:?}: the task sentence carries no window id, got {stated:?}"
    );
}

/// The rule over every way a window comes to hold no task under the id a READ or an UPDATE
/// addresses, and over both forms the published expression admits that id in.
#[tokio::test]
async fn a_task_id_the_window_does_not_hold_is_refused_by_that_id_alone() {
    let router = router();
    let case = "the task-not-found sentence";

    let here = window(&router, case, REGION, "task-sentence-here").await;
    let sibling = window(&router, case, REGION, "task-sentence-sibling").await;
    let far = window(&router, case, OTHER_REGION, "task-sentence-far").await;

    // The task of THIS window that stays registered: what every refusal below must leave
    // untouched, and the proof the window itself is alive while its task id is not.
    let live_task = task(&router, case, REGION, &here, 1).await;
    // A task of another window of the same Region, and one of a window at another Region's
    // endpoint: both ids exist, neither names a task of `here`.
    let sibling_task = task(&router, case, REGION, &sibling, 2).await;
    let far_task = task(&router, case, OTHER_REGION, &far, 3).await;
    // A task of this window that a deregistration took.
    let removed_task = task(&router, case, REGION, &here, 4).await;
    let (status, response) = call_in_region(
        &router,
        REGION,
        "DeregisterTaskFromMaintenanceWindow",
        &json!({ "WindowId": here, "WindowTaskId": removed_task }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the deregistration must be served, got {status} {response}"
    );

    // (case, the id the request addresses)
    let dead_ids: Vec<(&str, &str)> = vec![
        ("an id no register minted", UNMINTED_TASK_ID),
        (
            "an id no register minted, written in upper-case hexadecimal",
            UNMINTED_UPPER_TASK_ID,
        ),
        (
            "an id another window of this Region holds",
            sibling_task.as_str(),
        ),
        (
            "an id a window at another Region's endpoint holds",
            far_task.as_str(),
        ),
        ("an id a deregistration took", removed_task.as_str()),
    ];

    for (reason, dead_id) in dead_ids {
        // (case, operation, the members the request carries beside the two ids)
        let requests: Vec<(String, &str, Value)> = vec![
            (format!("{reason}, on the read"), "GetMaintenanceWindowTask", json!({})),
            (
                format!("{reason}, on an update carrying nothing else"),
                "UpdateMaintenanceWindowTask",
                json!({}),
            ),
            (
                format!("{reason}, on a one-member update"),
                "UpdateMaintenanceWindowTask",
                json!({ "Priority": 9 }),
            ),
            (
                format!("{reason}, on a replacing update"),
                "UpdateMaintenanceWindowTask",
                json!({
                    "Replace": true,
                    "TaskArn": "AWS-RunPowerShellScript",
                    "Description": "replaced",
                }),
            ),
        ];

        for (case, operation, extra) in requests {
            let mut body = json!({ "WindowId": here, "WindowTaskId": dead_id });
            for (name, value) in extra.as_object().expect("the extra members are an object") {
                body[name] = value.clone();
            }
            refused_by_the_task_sentence(&router, &case, operation, &here, dead_id, &body).await;
        }
    }

    // None of those refusals wrote anything: the task this window does hold is exactly as its
    // register left it, and so is the sibling window's task every refusal named.
    let read = read_task(&router, case, REGION, &here, &live_task).await;
    assert_eq!(
        (read["Priority"].as_i64(), read["TaskArn"].as_str()),
        (Some(1), Some("AWS-RunShellScript")),
        "case {case:?}: the live task is as its register left it, got {read}"
    );
    let read = read_task(&router, case, REGION, &sibling, &sibling_task).await;
    assert_eq!(
        (read["Priority"].as_i64(), read["TaskArn"].as_str()),
        (Some(2), Some("AWS-RunShellScript")),
        "case {case:?}: the sibling task is as its register left it, got {read}"
    );
    let read = read_task(&router, case, OTHER_REGION, &far, &far_task).await;
    assert_eq!(
        (read["Priority"].as_i64(), read["TaskArn"].as_str()),
        (Some(3), Some("AWS-RunShellScript")),
        "case {case:?}: the other Region's task is as its register left it, got {read}"
    );
}
