// SPDX-License-Identifier: CC0-1.0

//! The filter list a step-execution report takes is a CONJUNCTION over DISTINCT keys.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.DescribeAutomationStepExecutions` and an `awsJson1_1` body — so
//! what is asserted is what a client sees.
//!
//! The rule under test: each filter of the list narrows by one property of a step execution,
//! and a list naming one key TWICE would be two answers to the same question, so the report
//! is refused `InvalidFilterKey` naming the key the caller repeated rather than served under
//! one reading of it. A list whose keys are all distinct is served, however many of them
//! there are.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_step_actions::{runbook, started};
use crate::parameter_store::{call, error_code, error_message, router};

/// A runbook of one step that takes no time, so an execution of it exists to be reported on.
fn one_step_content() -> Value {
    json!({
        "schemaVersion": "0.3",
        "mainSteps": [{
            "name": "pause",
            "action": "aws:sleep",
            "inputs": {"Duration": "PT0S"},
        }],
    })
}

/// One filter of the list.
fn filter(key: &str, values: &[&str]) -> Value {
    json!({ "Key": key, "Values": values })
}

/// The step-execution report of `execution_id` narrowed by `filters`.
async fn report(
    router: &MultiServiceRouter,
    execution_id: &str,
    filters: Value,
) -> (u16, Value) {
    call(
        router,
        "DescribeAutomationStepExecutions",
        &json!({ "AutomationExecutionId": execution_id, "Filters": filters }),
    )
    .await
}

/// RULE: one filter per key. The rows differ along WHICH key is repeated, how many values
/// each copy carries, where in the list the repeat sits, and how long the list is.
#[tokio::test]
async fn a_repeated_step_execution_filter_key_is_refused() {
    let router = router();
    runbook(&router, "StepFilterKeyUniqueness", &one_step_content()).await;
    let execution_id = started(
        &router,
        "a one-step automation",
        &json!({ "DocumentName": "StepFilterKeyUniqueness" }),
    )
    .await;

    // (case, the filter list, the key the refusal names) — the keys are the modelled
    // `StepExecutionFilterKey` values
    // (`smithy_query(query="shape", shape="StepExecutionFilterKey")`).
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "the step name twice, one value each",
            json!([filter("StepName", &["pause"]), filter("StepName", &["other"])]),
            "StepName",
        ),
        (
            "the step name twice, the same value both times",
            json!([filter("StepName", &["pause"]), filter("StepName", &["pause"])]),
            "StepName",
        ),
        (
            "the step name twice, several values each",
            json!([
                filter("StepName", &["pause", "other"]),
                filter("StepName", &["third"]),
            ]),
            "StepName",
        ),
        (
            "the action twice, which is another key of the same set",
            json!([
                filter("Action", &["aws:sleep"]),
                filter("Action", &["aws:runCommand"]),
            ]),
            "Action",
        ),
        (
            "the status twice",
            json!([
                filter("StepExecutionStatus", &["Success"]),
                filter("StepExecutionStatus", &["Failed"]),
            ]),
            "StepExecutionStatus",
        ),
        (
            "a repeat AFTER a distinct filter, which keeps the repeated key",
            json!([
                filter("Action", &["aws:sleep"]),
                filter("StepName", &["pause"]),
                filter("StepName", &["other"]),
            ]),
            "StepName",
        ),
        (
            "a repeat SPANNING a distinct filter",
            json!([
                filter("StepName", &["pause"]),
                filter("Action", &["aws:sleep"]),
                filter("StepName", &["other"]),
            ]),
            "StepName",
        ),
    ];

    for (case, filters, repeated) in rows {
        let (status, body) = report(&router, &execution_id, filters).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "InvalidFilterKey".to_string()),
            "case {case:?}: expected the report refused for a repeated key, got {status} with \
             {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Cannot specify duplicate filter keys for {repeated}"),
            "case {case:?}: expected the refusal to name the repeated key, got {body}"
        );
    }
}

/// RULE, the other side: a list whose keys are all distinct is served, at one filter and at
/// several.
#[tokio::test]
async fn a_step_execution_filter_list_of_distinct_keys_is_served() {
    let router = router();
    runbook(&router, "StepFilterKeyDistinct", &one_step_content()).await;
    let execution_id = started(
        &router,
        "a one-step automation",
        &json!({ "DocumentName": "StepFilterKeyDistinct" }),
    )
    .await;

    // (case, the filter list) — the list's modelled length is 1..6, so a request carrying
    // none is the one the walk refuses rather than a row here.
    let rows: Vec<(&str, Value)> = vec![
        ("one filter", json!([filter("StepName", &["pause"])])),
        (
            "two distinct keys",
            json!([filter("StepName", &["pause"]), filter("Action", &["aws:sleep"])]),
        ),
        (
            "three distinct keys",
            json!([
                filter("StepName", &["pause"]),
                filter("Action", &["aws:sleep"]),
                filter("StepExecutionStatus", &["Success"]),
            ]),
        ),
    ];

    for (case, filters) in rows {
        let (status, body) = report(&router, &execution_id, filters).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the report served, got {status} with {body}"
        );
        assert!(
            body["StepExecutions"].is_array(),
            "case {case:?}: expected a report carrying StepExecutions, got {body}"
        );
    }
}
