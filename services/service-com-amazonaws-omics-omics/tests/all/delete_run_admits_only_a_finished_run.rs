// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what `DeleteRun` admits, and for the refusal it answers a
//! run that is still in flight.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns.
//!
//! The rule under test: `DeleteRun` admits only a run that has reached one of the stages
//! its own documentation names ("You can only delete a run that has reached a COMPLETED,
//! FAILED, or CANCELLED stage"). A run still in flight is refused on the REQUEST — the
//! modelled `ValidationException` (HTTP 400) — and the sentence states that the run the
//! request named is active, with the run id taken from the request path and nothing else
//! of the run in it: not the status it holds, and not the set of statuses the operation
//! admits. The refusal leaves the record in place, and the same call is accepted once the
//! clock has taken the run to a stage the operation admits.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{
    await_run_status, created_id, delete_run, emulator, error_code, get_run, start_run,
    start_run_body, workflow_for_runs,
};
use crate::run_cancellation::cancel_run;

/// The `RunStatus` values a run holds while work is still in flight for it: the entries of
/// the progression before its terminal one, plus the transient status a cancel puts a run
/// in. Source: `smithy_query(query="shape",shape="RunStatus")` -> PENDING | STARTING |
/// RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED.
const IN_FLIGHT_RUN_STATUSES: &[&str] = &["PENDING", "STARTING", "RUNNING", "STOPPING"];

/// Start one run on its own workflow and answer its id.
async fn run_of_its_own(router: &MultiServiceRouter, case: &str) -> String {
    let token = case.replace(' ', "-");
    let workflow_id = workflow_for_runs(router, &token).await;
    let body = start_run_body(&workflow_id, &token, &json!({ "name": format!("run-{token}") }));
    let (status, response) = start_run(router, &body).await;
    created_id(case, status, &response)
}

/// The `status` member of a run response, after asserting the read succeeded.
fn read_status(case: &str, status: u16, body: &Value) -> String {
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetRun, got {body:?}"
    );
    body.get("status")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the run carried no status, got {body:?}"))
        .to_string()
}

/// A row of the table: which run the delete names, how the request spells its id, and
/// whether the run was cancelled first so the delete meets a run winding down rather than
/// one still advancing.
struct Row {
    case: &'static str,
    cancel_first: bool,
    /// A prefix the request puts in front of the minted digits, so the sentence is
    /// asserted to carry the id the REQUEST carried rather than the stored one.
    zeros: &'static str,
}

#[tokio::test]
async fn deleting_a_run_that_is_still_in_flight_is_refused_as_an_active_run() {
    let router = emulator();

    // The rows differ along which run the delete names, how the request spells its id,
    // and which in-flight status the run holds: every one answers the same sentence, with
    // its own run id in it.
    let rows = [
        Row {
            case: "a run that has just started",
            cancel_first: false,
            zeros: "",
        },
        Row {
            case: "another run, so the id in the sentence is this request's",
            cancel_first: false,
            zeros: "",
        },
        Row {
            case: "a run whose id the request spells with leading zeros",
            cancel_first: false,
            zeros: "00",
        },
        Row {
            case: "a run winding down after a cancel",
            cancel_first: true,
            zeros: "",
        },
    ];

    for row in &rows {
        let case = row.case;
        let run_id = run_of_its_own(&router, case).await;
        if row.cancel_first {
            let (status, body) = cancel_run(&router, &run_id).await;
            assert_eq!(
                status, 202,
                "case {case:?}: expected the modelled 202 from CancelRun, got {body:?}"
            );
        }

        // The span the clock owes a fresh run is non-zero, so the run the delete below
        // reaches is still in flight; this read is here so a failure says which status it
        // was in.
        let (status, body) = get_run(&router, &run_id).await;
        let in_flight = read_status(case, status, &body);
        assert!(
            IN_FLIGHT_RUN_STATUSES.contains(&in_flight.as_str()),
            "case {case:?}: a run read straight after it was started must still be in \
             flight (one of {IN_FLIGHT_RUN_STATUSES:?}), got {body:?}"
        );

        let requested = format!("{}{run_id}", row.zeros);
        let (status, body) = delete_run(&router, &requested).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 deleting the {in_flight} run {requested}, \
             got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body:?}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(format!("Run {requested} is active").as_str()),
            "case {case:?}: the refusal must name the run the request asked to delete and \
             nothing else of it, got {body:?}"
        );

        // The refusal left the run alone: it is still readable, and still advancing to a
        // status the delete admits, at which point the same call is accepted.
        let (status, body) = get_run(&router, &run_id).await;
        read_status(case, status, &body);
        let settled = if row.cancel_first { "CANCELLED" } else { "FAILED" };
        await_run_status(&router, &run_id, settled).await;
        let (status, body) = delete_run(&router, &requested).await;
        assert_eq!(
            status, 202,
            "case {case:?}: a {settled} run must be deletable, got {body:?}"
        );
        let (status, body) = get_run(&router, &run_id).await;
        assert_eq!(
            status, 404,
            "case {case:?}: an accepted delete must remove the record, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body:?}"
        );
    }
}
