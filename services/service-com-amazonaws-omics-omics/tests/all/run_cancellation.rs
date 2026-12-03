// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `CancelRun`.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns; only the cancel helpers live here.
//!
//! The rule under test: a cancel asks that a run go no further. A run that is still
//! advancing stops advancing — it moves to the transient `STOPPING` and the clock owes it
//! the terminal `CANCELLED` — and a run that is already winding down or has already
//! stopped is left exactly as it stands, because what the cancel asks for already holds of
//! it; either way the call is accepted with the modelled 202 and no body. An id no stored
//! run carries is the modelled `ResourceNotFoundException` (HTTP 404).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{
    assert_absent, assert_members, assert_timestamp, await_run_status, call, created_id,
    delete_run, emulator, error_code, get_run, items, list_runs, start_run, start_run_body,
    workflow_for_runs,
};

/// The modelled `RunStatus` values a run rests in once nothing further is owed to it.
/// Source: `smithy_query(query="shape",shape="RunStatus")` -> PENDING | STARTING |
/// RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED, less the three
/// in-flight values and the transient `STOPPING`.
const TERMINAL_RUN_STATUSES: &[&str] = &["COMPLETED", "DELETED", "CANCELLED", "FAILED"];

/// The two `RunStatus` values a run put on the cancel path can report: it is winding down,
/// or the clock has already stopped it. Source: the same modelled enum.
const CANCEL_PATH_STATUSES: &[&str] = &["STOPPING", "CANCELLED"];

/// The terminal `RunStatus` a cancelled run rests in.
const CANCELLED: &str = "CANCELLED";

/// The terminal `RunStatus` a run this emulator never executed otherwise ends in.
const FAILED: &str = "FAILED";

/// The `statusMessage` a cancelled run must carry.
///
/// The literal the emulator is REQUIRED to report, not the handler's own constant: a run
/// that stopped because its caller asked it to must SAY so, and the wording is checked
/// here rather than echoed.
const CANCELLED_STATUS_MESSAGE: &str =
    "The run was cancelled on request, so it stopped before it finished.";

/// `POST /run/{id}/cancel`.
pub(crate) async fn cancel_run(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(router, "POST", &format!("/run/{id}/cancel"), None).await
}

/// Cancel the run, asserting the modelled 202 with no body.
async fn cancel_accepted(router: &MultiServiceRouter, case: &str, id: &str) {
    let (status, body) = cancel_run(router, id).await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected the modelled 202 for CancelRun on run {id}, got {body:?}"
    );
    assert_eq!(
        body,
        Value::Null,
        "case {case:?}: CancelRun answers no body, got {body:?}"
    );
}

/// The run as `GetRun` reports it, after asserting the read succeeded.
async fn read_run(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = get_run(router, id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 reading run {id}, got {body:?}"
    );
    body
}

/// The `status` member of a run response.
fn status_of(case: &str, body: &Value) -> String {
    body.get("status")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: response carried no status, got {body:?}"))
        .to_string()
}

/// Start one run on its own workflow, and answer `(workflow id, run id)`.
async fn run_to_cancel(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let token = case.replace(' ', "-");
    let workflow_id = workflow_for_runs(router, &token).await;
    let body = start_run_body(&workflow_id, &token, &json!({ "name": format!("run-{token}") }));
    let (status, response) = start_run(router, &body).await;
    let run_id = created_id(case, status, &response);
    (workflow_id, run_id)
}

/// Assert a cancelled run's whole record: the terminal status, the message that says why
/// it stopped, the stop instant, and no failure — a cancel is not a failure.
fn assert_cancelled_record(case: &str, body: &Value) {
    assert_members(
        case,
        "GetRun",
        &json!({
            "status": CANCELLED,
            "statusMessage": CANCELLED_STATUS_MESSAGE,
        }),
        body,
    );
    assert_absent(case, &["failureReason"], body);
    let stop_time = assert_timestamp(case, "stopTime", body);
    let creation_time = assert_timestamp(case, "creationTime", body);
    assert!(
        creation_time <= stop_time,
        "case {case:?}: expected creationTime {creation_time} at or before \
         stopTime {stop_time}, got {body:?}"
    );
}

#[tokio::test]
async fn a_cancel_stops_a_run_that_is_still_in_flight() {
    let case = "in flight";
    let router = emulator();
    let (_, run_id) = run_to_cancel(&router, case).await;

    // The span the clock owes a fresh run is non-zero, so a cancel issued straight after
    // the start reaches a run that is still advancing.
    cancel_accepted(&router, case, &run_id).await;

    let stopping = read_run(&router, case, &run_id).await;
    let status = status_of(case, &stopping);
    assert!(
        CANCEL_PATH_STATUSES.contains(&status.as_str()),
        "case {case:?}: a cancelled run must be winding down or already stopped \
         (one of {CANCEL_PATH_STATUSES:?}), got {stopping:?}"
    );

    // The terminal status is the cancelled one, never the end of the progression a run
    // nobody cancelled walks to.
    let cancelled = await_run_status(&router, &run_id, CANCELLED).await;
    assert_cancelled_record(case, &cancelled);

    // A read changes nothing: the record a second read reports is the same one.
    let again = read_run(&router, case, &run_id).await;
    assert_members(
        case,
        "GetRun",
        &json!({
            "status": CANCELLED,
            "stopTime": cancelled.get("stopTime").cloned().unwrap_or(Value::Null),
            "statusMessage": CANCELLED_STATUS_MESSAGE,
        }),
        &again,
    );
}

#[tokio::test]
async fn a_cancelled_run_is_what_every_reader_reports() {
    let case = "readers";
    // One workflow and one run per case, so nothing another case stored can be mistaken
    // for this one's record.
    let router = emulator();
    let (_, run_id) = run_to_cancel(&router, case).await;
    cancel_accepted(&router, case, &run_id).await;
    await_run_status(&router, &run_id, CANCELLED).await;

    // `ListRuns` answers from the same record `GetRun` does, so the status filter finds
    // the run under the status it now holds and under no other.
    for (query, expected) in [
        (format!("?status={CANCELLED}"), true),
        (format!("?status={FAILED}"), false),
        ("".to_string(), true),
    ] {
        let (status, body) = list_runs(&router, &query).await;
        let page = items(case, status, &body);
        let found = page.iter().any(|item| {
            item.get("id").and_then(Value::as_str) == Some(run_id.as_str())
                && item.get("status").and_then(Value::as_str) == Some(CANCELLED)
        });
        assert_eq!(
            found, expected,
            "case {case:?}: ListRuns{query:?} must {} run {run_id} as {CANCELLED}, \
             got {page:?}",
            if expected { "report" } else { "not report" }
        );
    }

    // "You can only delete a run that has reached a COMPLETED, FAILED, or CANCELLED
    // stage": a cancelled run has, so its metadata is reclaimable.
    let (status, body) = delete_run(&router, &run_id).await;
    assert_eq!(
        status, 202,
        "case {case:?}: a cancelled run must be deletable, got {body:?}"
    );
    let (status, body) = get_run(&router, &run_id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: a deleted run must be gone, got {body:?}"
    );
}

#[tokio::test]
async fn a_cancel_of_a_run_that_no_longer_advances_changes_nothing() {
    let router = emulator();

    // The table spans the states a run can be in when a cancel arrives and it is NOT
    // still advancing: winding down after a first cancel, already cancelled, and already
    // stopped by the clock without any cancel at all.
    for (case, first_cancel, settled_status) in [
        ("already winding down", true, None),
        ("already cancelled", true, Some(CANCELLED)),
        ("already stopped by the clock", false, Some(FAILED)),
    ] {
        let (_, run_id) = run_to_cancel(&router, case).await;
        if first_cancel {
            cancel_accepted(&router, case, &run_id).await;
        }
        if let Some(expected) = settled_status {
            await_run_status(&router, &run_id, expected).await;
        }

        let before = read_run(&router, case, &run_id).await;
        cancel_accepted(&router, case, &run_id).await;
        let after = read_run(&router, case, &run_id).await;

        match settled_status {
            // A run that has already stopped keeps every member of its record: the
            // repeated cancel asked for what already held of it.
            Some(_) => assert_eq!(
                after, before,
                "case {case:?}: a repeated cancel must change nothing about run {run_id}"
            ),
            // A run still winding down stays on the cancel path and reaches the
            // cancelled end state exactly once.
            None => {
                let status = status_of(case, &after);
                assert!(
                    CANCEL_PATH_STATUSES.contains(&status.as_str()),
                    "case {case:?}: run {run_id} must stay on the cancel path \
                     (one of {CANCEL_PATH_STATUSES:?}), got {after:?}"
                );
                let cancelled = await_run_status(&router, &run_id, CANCELLED).await;
                assert_cancelled_record(case, &cancelled);
            }
        }

        // Whatever the row, the status a run rests in is terminal and the cancel never
        // moved it to the progression's own end.
        let rested =
            await_run_status(&router, &run_id, settled_status.unwrap_or(CANCELLED)).await;
        let status = status_of(case, &rested);
        assert!(
            TERMINAL_RUN_STATUSES.contains(&status.as_str()),
            "case {case:?}: run {run_id} must rest in a terminal status, got {rested:?}"
        );
    }
}

#[tokio::test]
async fn cancelling_a_run_this_store_does_not_hold_is_the_modelled_404() {
    let case = "not found";
    let router = emulator();
    let (workflow_id, run_id) = run_to_cancel(&router, case).await;

    // A deleted run is an id this store no longer holds, so it answers as an id it never
    // held: wait for the clock to make the run deletable, then take it away.
    await_run_status(&router, &run_id, FAILED).await;
    let (status, body) = delete_run(&router, &run_id).await;
    assert_eq!(
        status, 202,
        "case {case:?}: a finished run must be deletable, got {body:?}"
    );

    // The table spans the ways an id can fail to name a run: one this emulator never
    // minted, the widest the modelled `RunId` admits (1..18 digits), one whose run was
    // deleted, and the id of a resource of another kind.
    for (row, id) in [
        ("never minted", "1".to_string()),
        ("the widest id the model admits", "9".repeat(18)),
        ("a deleted run", run_id.clone()),
        ("a workflow id", workflow_id.clone()),
    ] {
        let (status, body) = cancel_run(&router, &id).await;
        assert_eq!(
            status, 404,
            "case {row:?}: expected the modelled 404 for run id {id:?}, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {row:?}: expected ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(format!("Run {id} not found").as_str()),
            "case {row:?}: unexpected refusal message, got {body:?}"
        );
    }
}

#[tokio::test]
async fn a_cancel_touches_only_the_run_it_names() {
    let case = "one-record";
    let router = emulator();
    let workflow_id = workflow_for_runs(&router, case).await;

    let mut ids = Vec::new();
    for n in 0..2u32 {
        let body = start_run_body(
            &workflow_id,
            &format!("{case}-{n}"),
            &json!({ "name": format!("run-{n}") }),
        );
        let (status, response) = start_run(&router, &body).await;
        ids.push(created_id(case, status, &response));
    }

    cancel_accepted(&router, case, &ids[0]).await;

    // The cancelled run rests in the cancelled status; the run nobody cancelled walks the
    // progression to the end its own execution established — which, for a workflow this
    // emulator holds no definition content for, is the modelled failure status.
    let cancelled = await_run_status(&router, &ids[0], CANCELLED).await;
    assert_cancelled_record(case, &cancelled);

    let untouched = await_run_status(&router, &ids[1], FAILED).await;
    assert_members(
        case,
        "GetRun",
        &json!({
            "status": FAILED,
            "failureReason": "This emulator holds no definition for the workflow.",
        }),
        &untouched,
    );
}
