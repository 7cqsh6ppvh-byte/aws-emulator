// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a worker may SAY about the session actions it holds, in
//! the `updatedSessionActions` map of `UpdateWorkerSchedule`.
//!
//! The rules under test:
//!
//! * an entry that carries no `completedStatus` is a report of progress on an action the
//!   worker is still working on, so it says when the report was taken (`updatedAt`) and
//!   says nothing about when the action ended (`endedAt`): an entry carrying `endedAt`, or
//!   leaving `updatedAt` out, is refused with HTTP 400 `ValidationException`
//!   (`FIELD_VALIDATION_FAILED`), whichever other members it carries;
//! * that refusal holds whether or not the action has been reported on before, and is
//!   atomic: every action the refused request named reads back exactly as it was, so a
//!   refused report neither moves a status nor records progress;
//! * an entry that carries a `completedStatus` is the worker reporting the action finished,
//!   so it MAY say when the action ended and need not say when the report was taken;
//! * the entries are checked before their ids are resolved against the worker's own
//!   sessions, so a report this service will not record earns the 400 whether or not its ids
//!   name actions the worker holds, and the 404 for an id no session of the worker holds is
//!   what a well-formed request earns.
//!
//! The harness (`Fixture`, `template`) is the `get_session_action` suite's, so these tests
//! go through routing, deserialization, constraint validation, the handler and
//! serialization, exactly as the router does in production — and the action each report is
//! about is one the scheduler really handed a worker.

use serde_json::{json, Map, Value};

use crate::farm_queue_job::{error_code, string_at};
use crate::get_session_action::{template, Fixture, Handed};

/// An instant a worker reports, in the modeled `date-time` wire form
/// (`smithy_query(query="shape", shape="UpdatedSessionActionInfo")`: every timestamp member
/// of the entry carries `@timestampFormat("date-time")`, so an RFC 3339 string).
const REPORTED_AT: &str = "2026-01-01T00:00:00Z";

/// A later instant, for the member a report says the action ended at.
const REPORTED_LATER: &str = "2026-01-01T00:05:00Z";

/// The refusal a progress report that says when its action ended earns. Fixed text: no id,
/// member value or timestamp of the request appears in it.
const ENDED_AT_REFUSED: &str =
    "Failed to update session action: endedAt cannot be provided for update actions";

/// The refusal a progress report that does not say when it was taken earns. Fixed text in
/// the same way.
const UPDATED_AT_REFUSED: &str =
    "Failed to update session action: updatedAt is required for update actions";

/// The task-run action the scheduler handed this fixture's worker.
async fn handed_task_run(fixture: &Fixture, case: &str) -> Handed {
    let handed = fixture.handed_until(case).await;
    handed
        .iter()
        .find(|action| action.kind() == "taskRun")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a task-run action in {handed:?}"))
}

/// Report `report` for `session_action_id` and answer what `UpdateWorkerSchedule` said.
async fn report(fixture: &Fixture, session_action_id: &str, report: Value) -> (u16, Value) {
    let mut reported = Map::new();
    reported.insert(session_action_id.to_string(), report);
    fixture.schedule_call(reported).await
}

/// The members of a read action that say what the worker has reported about it, as one
/// comparable value: what a refused report must leave exactly as it was.
fn reported_state(action: &Value) -> Value {
    let members = [
        "status",
        "startedAt",
        "endedAt",
        "workerUpdatedAt",
        "progressPercent",
        "progressMessage",
        "processExitCode",
        "manifests",
    ];
    let mut state = Map::new();
    for member in members {
        state.insert(
            member.to_string(),
            action.get(member).cloned().unwrap_or(Value::Null),
        );
    }
    Value::Object(state)
}

/// Every progress report this service refuses, as `(case, entry, the refusal it earns)`.
///
/// The rows differ along which rule the entry breaks and along what else it carries: the
/// fully filled-in progress report of a worker that also stamped an end, an entry whose only
/// extra member is the end, and an undated report of each kind of progress a worker sends
/// (a start and a percentage, nothing at all, a message, manifests, an exit code).
fn refused_reports() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        (
            "a dated progress report that also says the action ended",
            json!({
                "startedAt": REPORTED_AT,
                "updatedAt": REPORTED_AT,
                "progressPercent": 40.0,
                "progressMessage": "rendering",
                "endedAt": REPORTED_LATER,
            }),
            ENDED_AT_REFUSED,
        ),
        (
            "a dated progress report whose only other member is endedAt",
            json!({"updatedAt": REPORTED_AT, "endedAt": REPORTED_LATER}),
            ENDED_AT_REFUSED,
        ),
        (
            "an undated progress report of a start and a percentage",
            json!({"startedAt": REPORTED_AT, "progressPercent": 25.0}),
            UPDATED_AT_REFUSED,
        ),
        (
            "an entry that reports nothing at all",
            json!({}),
            UPDATED_AT_REFUSED,
        ),
        (
            "an undated progress report of a message alone",
            json!({"progressMessage": "still going"}),
            UPDATED_AT_REFUSED,
        ),
        (
            "an undated progress report of manifests alone",
            json!({"manifests": [{
                "outputManifestPath": "output/frame.exr",
                "outputManifestHash": "fedcba9876543210",
            }]}),
            UPDATED_AT_REFUSED,
        ),
        (
            "an undated progress report of an exit code alone",
            json!({"processExitCode": 0}),
            UPDATED_AT_REFUSED,
        ),
    ]
}

/// Send every refused row against `action_id` and assert each is refused as the row says and
/// changes nothing a later read of the action sees.
async fn every_refused_report_leaves_the_action_alone(
    fixture: &Fixture,
    job_id: &str,
    action_id: &str,
    stage: &str,
) {
    let before = fixture.read_action_ok(stage, job_id, action_id).await;
    for (case, entry, message) in refused_reports() {
        let (status, body) = report(fixture, action_id, entry.clone()).await;
        assert_eq!(
            (
                status,
                error_code(&body),
                string_at(&body, "message"),
                string_at(&body, "reason"),
            ),
            (
                400,
                "ValidationException".to_string(),
                message.to_string(),
                "FIELD_VALIDATION_FAILED".to_string(),
            ),
            "case {case:?} on an action {stage}: expected the report to be refused, got {status} \
             with {body}"
        );

        let after = fixture.read_action_ok(stage, job_id, action_id).await;
        assert_eq!(
            reported_state(&after),
            reported_state(&before),
            "case {case:?} on an action {stage}: expected the refused report to leave the action \
             as it was, got {after}"
        );
    }
}

#[tokio::test]
async fn a_progress_report_is_refused_unless_it_is_dated_and_says_nothing_of_ending() {
    let case = "progress report validation";
    let fixture = Fixture::new("report-validation").await;
    let job_id = fixture
        .job(json!({
            "template": template("Reports", 1),
            "templateType": "JSON",
            "priority": 50,
        }))
        .await;
    let action_id = handed_task_run(&fixture, case).await.session_action_id;

    // The rule, before the worker has reported anything about the action: an entry with no
    // completedStatus is progress, so it must say when it was taken and must not say when
    // the action ended.
    every_refused_report_leaves_the_action_alone(
        &fixture,
        &job_id,
        &action_id,
        "not reported on yet",
    )
    .await;

    // The same entry that is dated and says nothing of ending is accepted, and the action
    // moves to RUNNING carrying the progress it reported.
    let (status, body) = report(
        &fixture,
        &action_id,
        json!({
            "startedAt": REPORTED_AT,
            "updatedAt": REPORTED_AT,
            "progressPercent": 25.0,
            "progressMessage": "rendering",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected a dated progress report to be accepted, got {status} with {body}"
    );
    let running = fixture.read_action_ok(case, &job_id, &action_id).await;
    assert_eq!(
        (
            string_at(&running, "status"),
            running.get("progressPercent").cloned(),
            running.get("progressMessage").cloned(),
            running.get("endedAt").cloned(),
        ),
        (
            "RUNNING".to_string(),
            Some(json!(25.0)),
            Some(json!("rendering")),
            None,
        ),
        "case {case:?}: expected the accepted report to be recorded on a running action, got \
         {running}"
    );

    // The same rule while the action is already RUNNING: every refused row is refused again
    // and the progress the accepted report recorded is kept.
    every_refused_report_leaves_the_action_alone(&fixture, &job_id, &action_id, "already RUNNING")
        .await;
    let kept = fixture.read_action_ok(case, &job_id, &action_id).await;
    assert_eq!(
        reported_state(&kept),
        reported_state(&running),
        "case {case:?}: expected the running action to keep what it had recorded, got {kept}"
    );
}

/// One row of the precedence table: the case, the entries the request's map carries, and the
/// status, error code and message (empty where the refusal names a resource instead) it
/// earns.
type PrecedenceRow<'a> = (&'a str, Vec<(&'a String, Value)>, u16, &'a str, &'a str);

#[tokio::test]
async fn the_reported_entries_are_checked_before_their_ids_are_resolved() {
    // The rule: what the worker said about each entry is checked as a whole BEFORE the ids
    // are resolved against the worker's own sessions, so a request carrying a report this
    // service will not record earns the 400 whether or not its ids name actions this worker
    // holds, and the 404 for an id it does not hold is what a well-formed request earns. The
    // rows differ along which id the entry names (one the worker holds, one no session
    // holds), along whether the entry is well formed, and along a map that mixes the two.
    let case = "shape before id";
    let fixture = Fixture::new("report-precedence").await;
    let job_id = fixture
        .job(json!({
            "template": template("Precedence", 1),
            "templateType": "JSON",
            "priority": 50,
        }))
        .await;
    let action_id = handed_task_run(&fixture, case).await.session_action_id;
    // A session action id this emulator minted for nothing, satisfying the modeled
    // `^sessionaction-[0-9a-f]{32}-(0|([1-9][0-9]{0,9}))$` pattern so the request passes the
    // boundary validator and the handler is what decides the outcome.
    let absent_action = format!("sessionaction-{}-7", "0".repeat(32));
    let before = fixture.read_action_ok(case, &job_id, &action_id).await;

    let dated = json!({"updatedAt": REPORTED_AT, "progressPercent": 10.0});
    let undated = json!({"progressPercent": 10.0});
    let rows: Vec<PrecedenceRow> = vec![
        (
            "an undated entry on an id no session holds",
            vec![(&absent_action, undated.clone())],
            400,
            "ValidationException",
            UPDATED_AT_REFUSED,
        ),
        (
            "an entry carrying endedAt on an id no session holds",
            vec![(
                &absent_action,
                json!({"updatedAt": REPORTED_AT, "endedAt": REPORTED_LATER}),
            )],
            400,
            "ValidationException",
            ENDED_AT_REFUSED,
        ),
        (
            "a well-formed entry on an id no session holds",
            vec![(&absent_action, dated.clone())],
            404,
            "ResourceNotFoundException",
            "",
        ),
        (
            "a well-formed completion on an id no session holds",
            vec![(
                &absent_action,
                json!({"completedStatus": "SUCCEEDED", "processExitCode": 0}),
            )],
            404,
            "ResourceNotFoundException",
            "",
        ),
        (
            "a well-formed entry on a held id beside an undated one on an unheld id",
            vec![(&action_id, dated.clone()), (&absent_action, undated.clone())],
            400,
            "ValidationException",
            UPDATED_AT_REFUSED,
        ),
    ];

    for (row, entries, status_wanted, code_wanted, message_wanted) in rows {
        let mut reported = Map::new();
        for (id, entry) in entries {
            reported.insert(id.clone(), entry);
        }
        let (status, body) = fixture.schedule_call(reported).await;
        assert_eq!(
            (status, error_code(&body)),
            (status_wanted, code_wanted.to_string()),
            "case {row:?}: expected {status_wanted} {code_wanted}, got {status} with {body}"
        );
        if !message_wanted.is_empty() {
            assert_eq!(
                string_at(&body, "message"),
                message_wanted,
                "case {row:?}: expected the refusal {message_wanted:?}, got {body}"
            );
        } else {
            // The 404 names the session action the request reported on, as every other
            // refusal of this service names the resource it could not find.
            assert_eq!(
                (
                    string_at(&body, "resourceType"),
                    string_at(&body, "resourceId"),
                ),
                ("session-action".to_string(), absent_action.clone()),
                "case {row:?}: expected the 404 to name the unheld session action, got {body}"
            );
        }

        // Whatever the refusal was, the action this worker holds is untouched — including in
        // the row whose map also carried a well-formed entry for it.
        let after = fixture.read_action_ok(case, &job_id, &action_id).await;
        assert_eq!(
            reported_state(&after),
            reported_state(&before),
            "case {row:?}: expected the refused request to record nothing, got {after}"
        );
    }
}

#[tokio::test]
async fn a_completion_report_may_say_the_action_ended_and_need_not_say_when_it_was_taken() {
    // The rule: an entry carrying a `completedStatus` is the worker reporting the action
    // FINISHED, so `endedAt` belongs on it and `updatedAt` is not required of it. The rows
    // differ along the `CompletedStatus` reported
    // (`smithy_query(query="shape", shape="CompletedStatus")`: SUCCEEDED, FAILED,
    // INTERRUPTED, CANCELED, NEVER_ATTEMPTED) and along which timestamps the entry carries.
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "a successful run reported with both timestamps",
            json!({
                "completedStatus": "SUCCEEDED",
                "processExitCode": 0,
                "startedAt": REPORTED_AT,
                "updatedAt": REPORTED_LATER,
                "endedAt": REPORTED_LATER,
                "progressPercent": 100.0,
            }),
            "SUCCEEDED",
        ),
        (
            "a successful run reported with endedAt and no updatedAt",
            json!({
                "completedStatus": "SUCCEEDED",
                "processExitCode": 0,
                "startedAt": REPORTED_AT,
                "endedAt": REPORTED_LATER,
            }),
            "SUCCEEDED",
        ),
        (
            "a failed run reported with endedAt alone",
            json!({"completedStatus": "FAILED", "processExitCode": 137, "endedAt": REPORTED_LATER}),
            "FAILED",
        ),
        (
            "a cancelled run reported with neither timestamp",
            json!({"completedStatus": "CANCELED"}),
            "CANCELED",
        ),
        (
            "a run never attempted, reported with endedAt alone",
            json!({"completedStatus": "NEVER_ATTEMPTED", "endedAt": REPORTED_LATER}),
            "NEVER_ATTEMPTED",
        ),
    ];

    for (case, entry, expected_status) in cases {
        let fixture = Fixture::new("completion-reports").await;
        let job_id = fixture
            .job(json!({
                "template": template("Completions", 1),
                "templateType": "JSON",
                "priority": 50,
            }))
            .await;
        let action_id = handed_task_run(&fixture, case).await.session_action_id;

        let (status, body) = report(&fixture, &action_id, entry.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the completion report to be accepted, got {status} with \
             {body}"
        );

        let read = fixture.read_action_ok(case, &job_id, &action_id).await;
        assert_eq!(
            string_at(&read, "status"),
            expected_status,
            "case {case:?}: expected the reported status to be recorded, got {read}"
        );
        assert!(
            read.get("endedAt").is_some(),
            "case {case:?}: expected a completed action to carry when it ended, got {read}"
        );
    }
}
