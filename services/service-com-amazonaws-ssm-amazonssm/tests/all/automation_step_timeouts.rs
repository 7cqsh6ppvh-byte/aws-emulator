// SPDX-License-Identifier: CC0-1.0

//! What a step's own `timeoutSeconds` does to the step and to the automation, end to end.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and reads the execution
//! back through `GetAutomationExecution`.
//!
//! The rules under test:
//!
//! * a step still running when the window its own `timeoutSeconds` gave it closes ends
//!   `TimedOut`, and the automation ends `TimedOut` with it when that step is critical;
//! * a step the runbook continues past is not critical, so the walk goes on past a step that
//!   outlived its window and the automation still reaches `Success`;
//! * a rate-controlled automation whose child timed out ends `Failed`: the parent's status is
//!   what its children's add up to, and a child that did not succeed is a failed target.
//!
//! Neither the pickup a start is owed nor a step's own window is WAITED for here: both are
//! instants this service holds, so the cases move the clock to them through the service's own
//! state ([`close_windows`], `automation_step_actions::pick_up`) and then read. Nothing here
//! depends on how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;

use crate::automation_step_actions::{at_rest, pick_up, runbook, started, step, text};
use crate::parameter_store::{call, router_with_engine, REGION};

/// Let the clock reach the instant every open step's own `timeoutSeconds` window closes at.
///
/// The window is an instant this service holds on the step it opened
/// (`automation::StepExecutionRecord::timeout_at`), so a case that asserts what outliving it
/// does moves the clock to it through the store rather than sleeping for the span the runbook
/// declared.
fn close_windows(engine: &Arc<engine::InMemoryEngine>) {
    let long_ago = SystemTime::now() - Duration::from_secs(3_600);
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    for ((held, _), execution) in store.automation_executions.iter_mut() {
        if held != REGION {
            continue;
        }
        for step in execution.steps.iter_mut() {
            if step.timeout_at.is_some() {
                step.timeout_at = Some(long_ago);
            }
        }
    }
}

/// How many reads an execution is given to come to rest, polling for the CONDITION rather
/// than for a span.
const READS_UNTIL_AT_REST: usize = 200;

/// Read one execution back.
async fn read(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    execution_id: &str,
) -> Value {
    let (status, response) = call(
        router,
        "GetAutomationExecution",
        &json!({"AutomationExecutionId": execution_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetAutomationExecution, got {status} with \
         {response:?}"
    );
    response["AutomationExecution"].clone()
}

/// A runbook whose first step waits out a span it will not finish inside its own window, with
/// the flow members the row declares, followed by a step that runs after it.
fn waiting_runbook(flow: &Value) -> Value {
    let mut waiting = json!({
        "name": "outlast",
        "action": "aws:sleep",
        // Far longer than the window below, so the step is still running when it closes.
        "inputs": {"Duration": "PT1H"},
        "timeoutSeconds": 30,
    });
    for (member, value) in flow.as_object().cloned().unwrap_or_default() {
        waiting[member] = value;
    }
    json!({
        "schemaVersion": "0.3",
        "mainSteps": [
            waiting,
            {"name": "after", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
        ],
    })
}

/// A step that outlives its own `timeoutSeconds` ends `TimedOut`, and what that does to the
/// automation is what the step's own flow members say.
#[tokio::test]
async fn a_step_that_outlives_its_timeout_ends_timed_out() {
    let (router, engine) = router_with_engine();

    // One row per combination the step's flow members admit: the default (critical, aborts),
    // a step the runbook continues past, a step the runbook declares non-critical, and a
    // step the runbook continues past AND calls critical.
    let rows = vec![
        (
            "the default, which is critical",
            json!({}),
            "TimedOut",
            "Pending",
        ),
        (
            "a step the runbook continues past",
            json!({"onFailure": "Continue"}),
            "Success",
            "Success",
        ),
        (
            "a step the runbook declares non-critical",
            json!({"onFailure": "Continue", "isCritical": false}),
            "Success",
            "Success",
        ),
        (
            "a step the runbook continues past and calls critical",
            json!({"onFailure": "Continue", "isCritical": true}),
            "TimedOut",
            "Success",
        ),
    ];

    for (case, flow, expected, expected_after) in rows {
        let name = format!(
            "Timeout-{}",
            case.chars()
                .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
                .collect::<String>()
        );
        runbook(&router, &name, &waiting_runbook(&flow)).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);

        // Inside its own window the step is simply running: the timeout is a window, not an
        // outcome of having been read.
        let running = read(&router, case, &id).await;
        assert_eq!(
            (
                text(&running, "AutomationExecutionStatus"),
                text(&step(&running, "outlast"), "StepStatus"),
            ),
            ("InProgress".to_string(), "InProgress".to_string()),
            "case {case:?}: expected the step to be running inside its window, got {running}"
        );

        close_windows(&engine);
        let execution = at_rest(&router, case, &id).await;
        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            expected,
            "case {case:?}: expected the execution to end {expected}, got {execution}"
        );
        let outlast = step(&execution, "outlast");
        assert_eq!(
            text(&outlast, "StepStatus"),
            "TimedOut",
            "case {case:?}: expected the step itself to report TimedOut, got {outlast}"
        );
        assert_eq!(
            text(&step(&execution, "after"), "StepStatus"),
            expected_after,
            "case {case:?}: expected the step after it to report {expected_after}, got \
             {execution}"
        );
    }
}

/// A step that declares no `timeoutSeconds` has no window to outlive: closing every window
/// leaves it running.
#[tokio::test]
async fn a_step_that_declares_no_timeout_has_no_window_to_outlive() {
    let (router, engine) = router_with_engine();
    let case = "a wait with no timeoutSeconds";
    let content = json!({
        "schemaVersion": "0.3",
        "mainSteps": [
            {"name": "outlast", "action": "aws:sleep", "inputs": {"Duration": "PT1H"}},
        ],
    });
    runbook(&router, "NoTimeout", &content).await;
    let id = started(&router, case, &json!({"DocumentName": "NoTimeout"})).await;
    pick_up(&engine);
    close_windows(&engine);

    let execution = read(&router, case, &id).await;
    assert_eq!(
        (
            text(&execution, "AutomationExecutionStatus"),
            text(&step(&execution, "outlast"), "StepStatus"),
        ),
        ("InProgress".to_string(), "InProgress".to_string()),
        "case {case:?}: expected the step with no window to keep running, got {execution}"
    );
}

/// A rate-controlled automation whose child timed out ends `Failed`: the parent's status is
/// the aggregate of its children's.
#[tokio::test]
async fn a_rate_controlled_automation_with_a_timed_out_child_ends_failed() {
    let (router, engine) = router_with_engine();
    // One target waits out a span inside its window and the other does not, so one child
    // succeeds and one times out.
    let content = json!({
        "schemaVersion": "0.3",
        "parameters": {"Pause": {"type": "String", "default": "PT0S"}},
        "mainSteps": [{
            "name": "wait",
            "action": "aws:sleep",
            "inputs": {"Duration": "{{ Pause }}"},
            "timeoutSeconds": 30,
        }],
    });
    runbook(&router, "RateTimeout", &content).await;
    let case = "a target that outlives its window";
    let id = started(
        &router,
        case,
        &json!({
            "DocumentName": "RateTimeout",
            "TargetParameterName": "Pause",
            "Targets": [{"Key": "ParameterValues", "Values": ["PT0S", "PT1H"]}],
        }),
    )
    .await;
    pick_up(&engine);
    // The children are released and walked at the pickup; the one that is still waiting is
    // then held to its own window.
    let _ = read(&router, case, &id).await;
    close_windows(&engine);

    let mut last = Value::Null;
    for _ in 0..READS_UNTIL_AT_REST {
        last = read(&router, case, &id).await;
        if text(&last, "AutomationExecutionStatus") == "Failed" {
            break;
        }
        ::tokio::task::yield_now().await;
    }
    assert_eq!(
        text(&last, "AutomationExecutionStatus"),
        "Failed",
        "case {case:?}: expected the parent of a timed-out child to end Failed, got {last}"
    );
    let summary = last["TargetsSummary"].clone();
    assert_eq!(
        (
            summary["TotalCount"].as_i64(),
            summary["FailedCount"].as_i64(),
            summary["SuccessfulCount"].as_i64(),
        ),
        (Some(2), Some(1), Some(1)),
        "case {case:?}: expected one target to have failed and one to have succeeded, got {last}"
    );
}
