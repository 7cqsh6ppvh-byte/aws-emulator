// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the other side of `DeleteRun`'s rule: the run the clock has
//! taken to a stage the operation admits, and what the id reaches afterwards.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns; the refusal a run still in flight answers is asserted in
//! `delete_run_admits_only_a_finished_run`.
//!
//! The rule under test: a run that has reached one of the stages `DeleteRun` admits is
//! reclaimable whichever of them it reached, and the delete removes the record — so every
//! reader stops reporting it, a second delete is the modelled `ResourceNotFoundException`
//! (HTTP 404), and so is a cancel of it, worded for the run id the request carried.

use serde_json::{json, Value};

use crate::private_workflow_runs::{
    await_run_status, created_id, delete_run, emulator, error_code, get_run, items, list_runs,
    start_run, start_run_body, workflow_for_runs,
};
use crate::run_cancellation::cancel_run;

/// A row of the table: how the run reaches a stage `DeleteRun` admits, and which status
/// that is.
struct Row {
    case: &'static str,
    /// Whether the run is cancelled, so it rests in the cancelled end state rather than
    /// in the one its own progression ends in.
    cancel: bool,
    /// The terminal `RunStatus` the row's run settles in.
    /// Source: `smithy_query(query="shape",shape="RunStatus")` -> PENDING | STARTING |
    /// RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED.
    settled: &'static str,
}

#[tokio::test]
async fn a_run_the_clock_has_finished_is_deletable_and_then_reaches_nothing() {
    let router = emulator();

    // The rows differ along HOW the run stopped — its own progression, and a cancel —
    // because the rule is about the run having stopped, not about which way it did.
    let rows = [
        Row {
            case: "a run the clock took to the end of its progression",
            cancel: false,
            settled: "FAILED",
        },
        Row {
            case: "a run a cancel stopped",
            cancel: true,
            settled: "CANCELLED",
        },
    ];

    for row in &rows {
        let case = row.case;
        let token = case.replace(' ', "-");
        let workflow_id = workflow_for_runs(&router, &token).await;
        let body = start_run_body(&workflow_id, &token, &json!({ "name": format!("run-{token}") }));
        let (status, response) = start_run(&router, &body).await;
        let run_id = created_id(case, status, &response);

        if row.cancel {
            let (status, body) = cancel_run(&router, &run_id).await;
            assert_eq!(
                status, 202,
                "case {case:?}: expected the modelled 202 from CancelRun, got {body:?}"
            );
        }
        let settled = await_run_status(&router, &run_id, row.settled).await;

        // A cancel of a run that has already stopped asks for what already holds of it:
        // it is accepted and leaves the record it found, so the status the delete below
        // judges is the one every reader reports.
        let (status, body) = cancel_run(&router, &run_id).await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected the modelled 202 cancelling a stopped run, got {body:?}"
        );
        for read in 0..3u32 {
            let (status, again) = get_run(&router, &run_id).await;
            assert_eq!(
                status, 200,
                "case {case:?} read {read}: expected 200 from GetRun, got {again:?}"
            );
            assert_eq!(
                again, settled,
                "case {case:?} read {read}: a cancel of a stopped run must leave the \
                 record it found"
            );
        }

        // The delete is admitted, and every reader stops reporting the run.
        let (status, body) = delete_run(&router, &run_id).await;
        assert_eq!(
            status, 202,
            "case {case:?}: a {} run must be deletable, got {body:?}",
            row.settled
        );
        let (status, body) = get_run(&router, &run_id).await;
        assert_eq!(
            status, 404,
            "case {case:?}: a deleted run must be gone from GetRun, got {body:?}"
        );
        let (status, body) = list_runs(&router, "").await;
        let page = items(case, status, &body);
        assert!(
            !page
                .iter()
                .any(|item| item.get("id").and_then(Value::as_str) == Some(run_id.as_str())),
            "case {case:?}: a deleted run must not be listed, got {page:?}"
        );

        // And the id now reaches nothing, on the delete that already took it and on a
        // cancel, both worded for the id the request carried.
        let expected = format!("Run {run_id} not found");
        for (operation, answer) in [
            ("DeleteRun", delete_run(&router, &run_id).await),
            ("CancelRun", cancel_run(&router, &run_id).await),
        ] {
            let (status, body) = answer;
            assert_eq!(
                status, 404,
                "case {case:?}: {operation} on a deleted run must be the modelled 404, \
                 got {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?}: {operation} must answer ResourceNotFoundException, got {body:?}"
            );
            assert_eq!(
                body.get("message").and_then(Value::as_str),
                Some(expected.as_str()),
                "case {case:?}: {operation} must answer {expected:?}, got {body:?}"
            );
        }
    }
}
