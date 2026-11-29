// SPDX-License-Identifier: CC0-1.0

//! What `UpdateJobExecution` tells a device it REFUSED about the execution it refused
//! it against.
//!
//! THE RULE under test: a refusal this operation decides by comparing the request with
//! the job execution the service HOLDS — a status the execution's current state forbids,
//! or an `expectedVersion` that is not the stored version — reports that execution's
//! current state in the error body, as the modelled `executionState` object (`status`,
//! `statusDetails`, `versionNumber`); a refusal decided from the REQUEST alone reports
//! none, because there is no stored state it was refused against.
//!
//! The service documents it for both paths: `InvalidStateTransitionException` is "an
//! update attempted to change the job execution to a state that is invalid because of
//! the job execution's current state … In this case, the body of the error message also
//! contains the executionState field", and a mismatched `expectedVersion` is "rejected
//! with a VersionMismatch error, and an ErrorResponse that contains the current job
//! execution status data is returned. (This makes it unnecessary to perform a separate
//! DescribeJobExecution request in order to obtain the job execution status data.)"
//! The second sentence is the point of the rule, and for a FINISHED execution it is the
//! only way the state is reachable at all: that execution's own read is refused 410.
//!
//! The same division decides WHEN each refusal is reached: a refusal settled from the
//! request's own members is answered before any stored execution is read, so it
//! outranks every refusal decided against that execution and the member at fault is
//! what the caller is told about.
//!
//! The tables span the rule rather than one case: every stage an execution can be
//! refused in (both pending statuses and every terminal status of the model's
//! `JobExecutionStatus` catalog), every status the refusal can be requested with, a
//! stored map of details and none at all, and versions named on either side of the
//! stored one. The state the body reports is checked against the state the service
//! really holds — `DescribeJobExecution` for an execution still live, and the refusal's
//! own repetition for a finished one.
//!
//! Every request goes over the wire (restJson1 through the multi-service router), so
//! what is asserted is the HTTP behaviour a device agent sees.

use serde_json::{json, Value};
use service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::ops::types::JOB_EXECUTION_STATUS_VALUES;
use service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::state::{
    is_pending_status, now_epoch_seconds, MAX_STATUS_DETAIL_NAME_LEN, MAX_STATUS_DETAIL_PAIRS,
    MAX_STATUS_DETAIL_VALUE_LEN, MAX_STEP_TIMEOUT_MINUTES, MIN_STEP_TIMEOUT_MINUTES,
    STATUS_IN_PROGRESS, STATUS_QUEUED, STATUS_SUCCEEDED,
};

use crate::support::{error_code, error_message, Emulator, StoredExecution};

/// The two statuses an execution is still pending in, which are the stages a device
/// update can be refused in while the execution is still live.
const PENDING_STAGES: [&str; 2] = [STATUS_QUEUED, STATUS_IN_PROGRESS];

/// The wire error code of a refused transition (HTTP 409).
const TRANSITION_REFUSAL: &str = "InvalidStateTransitionException";
/// The wire error code of a refused request (HTTP 400).
const REQUEST_REFUSAL: &str = "InvalidRequestException";

/// A `statusDetails` map the rows store on the execution before refusing it, so the
/// state the refusal reports has details to carry.
fn details() -> Value {
    json!({"stage": "download", "attempt": "1"})
}

/// How far through its lifecycle a status leaves an execution: enqueued, taken up by its
/// device, finished. Stated here independently of the handler, so the rows this suite
/// drives are not chosen by the code under test.
fn lifecycle_stage(status: &str) -> u8 {
    match status {
        STATUS_QUEUED => 0,
        STATUS_IN_PROGRESS => 1,
        _ => 2,
    }
}

/// Whether an update of an execution in `current` to `requested` is one the execution's
/// own state admits: an update may repeat its stage or carry it forward, and `REJECTED`
/// is reachable only from `QUEUED`.
fn transition_is_legal(current: &str, requested: &str) -> bool {
    if requested == "REJECTED" {
        return current == STATUS_QUEUED;
    }
    lifecycle_stage(requested) >= lifecycle_stage(current)
}

/// The `executionState` an error body carries, as the triple this suite asserts on, or
/// `None` when the body carries no such member at all.
fn reported_state(body: &Value) -> Option<(String, Value, i64)> {
    let state = body.get("executionState")?;
    Some((
        state["status"].as_str().unwrap_or_default().to_string(),
        state["statusDetails"].clone(),
        state["versionNumber"].as_i64().unwrap_or_default(),
    ))
}

/// RULE, on the 409: a status the stored execution's current state refuses is answered
/// with that state — the status the execution is really in, the details it really
/// holds and the version it is really at.
///
/// The table is every (stage, requested status) pair the state machine refuses, over
/// both pending stages and the whole modelled `JobExecutionStatus` catalog, and each
/// row's reported state is checked against what a read of the same execution reports.
#[tokio::test]
async fn a_refused_transition_reports_the_state_it_was_refused_against() {
    let emulator = Emulator::new();

    for current in PENDING_STAGES {
        for requested in JOB_EXECUTION_STATUS_VALUES {
            if transition_is_legal(current, requested) {
                continue;
            }
            let case = format!("{current} -> {requested}");
            let thing = format!(
                "laser-refused-{}-{}",
                current.to_lowercase().replace('_', "-"),
                requested.to_lowercase().replace('_', "-")
            );
            let id = emulator.start_command_on(&thing, None).await;

            // Arrange the stage the row is refused in, and a stored map of details the
            // refusal must carry back.
            let (status, arranged) = emulator
                .update(
                    &thing,
                    &id,
                    json!({
                        "status": current,
                        "statusDetails": details(),
                        "includeJobExecutionState": true,
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 arranging the stage, got {status} {arranged}"
            );
            let stored_version = arranged["executionState"]["versionNumber"]
                .as_i64()
                .unwrap_or_default();

            let (status, refused) = emulator
                .update(&thing, &id, json!({"status": requested}))
                .await;
            assert_eq!(
                status, 409,
                "case {case:?}: expected 409, got {status} {refused}"
            );
            assert_eq!(
                error_code(&refused),
                TRANSITION_REFUSAL,
                "case {case:?}: expected {TRANSITION_REFUSAL}, got {refused}"
            );
            assert!(
                !error_message(&refused).is_empty(),
                "case {case:?}: a refusal states its reason, got {refused}"
            );
            assert_eq!(
                reported_state(&refused),
                Some((current.to_string(), details(), stored_version)),
                "case {case:?}: expected the refusal to report {current} at version {stored_version} with the stored details, got {refused}"
            );

            // The state reported is the state the service holds: the same execution's
            // own read answers exactly that, so the device needed no second call.
            let (status, described) = emulator.describe(&thing, &id, "").await;
            assert_eq!(
                status, 200,
                "case {case:?}: the refused update leaves a live execution, got {status} {described}"
            );
            assert_eq!(
                reported_state(&refused),
                Some((
                    described["execution"]["status"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    described["execution"]["statusDetails"].clone(),
                    described["execution"]["versionNumber"]
                        .as_i64()
                        .unwrap_or_default(),
                )),
                "case {case:?}: the state the refusal reported must be the state a read reports, got {refused} and {described}"
            );
        }
    }
}

/// RULE, on the 409 for an execution that has FINISHED: the body reports the status it
/// finished in — the case the error's own documentation gives ("an attempt to change a
/// request in state SUCCESS to state IN_PROGRESS"). This is the path where the rule
/// earns its keep: a finished execution's read is refused 410, so the refusal body is
/// the only place its state is reachable.
///
/// The rows are every TERMINAL value of the modelled catalog, each driven with every
/// status an update can name — and the repetition also pins that a refusal writes
/// nothing: the version the body reports never moves.
#[tokio::test]
async fn an_update_of_a_finished_execution_reports_the_status_it_finished_in() {
    let emulator = Emulator::new();

    for terminal in JOB_EXECUTION_STATUS_VALUES
        .iter()
        .filter(|status| !is_pending_status(status))
    {
        let thing = format!("laser-finished-{}", terminal.to_lowercase().replace('_', "-"));
        let id = emulator.start_command_on(&thing, None).await;

        // Every terminal status is reachable from QUEUED, `REJECTED` included ("Only
        // queued jobs can be rejected").
        let (status, finished) = emulator
            .update(
                &thing,
                &id,
                json!({
                    "status": terminal,
                    "statusDetails": details(),
                    "includeJobExecutionState": true,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {terminal:?}: expected 200 finishing the execution, got {status} {finished}"
        );
        let finished_version = finished["executionState"]["versionNumber"]
            .as_i64()
            .unwrap_or_default();

        // The execution's own read is refused, which is why the refusal below has to
        // carry the state.
        let (status, described) = emulator.describe(&thing, &id, "").await;
        assert_eq!(
            status, 410,
            "case {terminal:?}: a finished execution's read is refused, got {status} {described}"
        );

        for requested in JOB_EXECUTION_STATUS_VALUES {
            let case = format!("{terminal} -> {requested}");
            let (status, refused) = emulator
                .update(&thing, &id, json!({"status": requested}))
                .await;
            assert_eq!(
                status, 409,
                "case {case:?}: expected 409, got {status} {refused}"
            );
            assert_eq!(
                error_code(&refused),
                TRANSITION_REFUSAL,
                "case {case:?}: expected {TRANSITION_REFUSAL}, got {refused}"
            );
            assert_eq!(
                reported_state(&refused),
                Some((terminal.to_string(), details(), finished_version)),
                "case {case:?}: expected the refusal to report {terminal} at version {finished_version} with the stored details, got {refused}"
            );
        }
    }
}

/// RULE, on the 400 for a mismatched `expectedVersion`: the body carries the "current
/// job execution status data", so the device can re-read its own version from the
/// refusal and retry — the separate `DescribeJobExecution` the member's documentation
/// calls unnecessary.
///
/// The rows span the stage the execution is in when the guard fails (freshly queued with
/// no details at all, queued with details, in progress, and FINISHED — the version guard
/// is decided before the execution's own state is), and for each, versions named on
/// either side of the stored one and at a distance from it.
#[tokio::test]
async fn a_mismatched_expected_version_reports_the_current_job_execution_state() {
    let emulator = Emulator::new();

    // (case, the update that arranges the stage, the status and details the state must
    // report)
    let rows: Vec<(&str, Option<Value>, &str, Value)> = vec![
        (
            "a freshly queued execution holding no details",
            None,
            STATUS_QUEUED,
            Value::Null,
        ),
        (
            "a queued execution holding details",
            Some(json!({"status": STATUS_QUEUED, "statusDetails": details()})),
            STATUS_QUEUED,
            details(),
        ),
        (
            "an execution taken up by its device",
            Some(json!({"status": STATUS_IN_PROGRESS, "statusDetails": details()})),
            STATUS_IN_PROGRESS,
            details(),
        ),
        (
            "an execution that has already finished",
            Some(json!({"status": "SUCCEEDED", "statusDetails": details()})),
            "SUCCEEDED",
            details(),
        ),
    ];

    for (case, arrangement, expected_status, expected_details) in rows {
        let thing = format!(
            "laser-guard-{}",
            case.replace(' ', "-").replace(['\'', ','], "")
        );
        let id = emulator.start_command_on(&thing, None).await;

        let mut stored_version = 1_i64;
        if let Some(mut arrangement) = arrangement {
            arrangement["includeJobExecutionState"] = json!(true);
            let (status, arranged) = emulator.update(&thing, &id, arrangement).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 arranging the stage, got {status} {arranged}"
            );
            stored_version = arranged["executionState"]["versionNumber"]
                .as_i64()
                .unwrap_or_default();
        }

        // Versions on either side of the stored one, near and far, plus zero — which no
        // execution ever carries.
        let named: Vec<i64> = [-1_i64, 1, -5, 5, 97]
            .iter()
            .map(|offset| stored_version + offset)
            .chain(std::iter::once(0))
            .filter(|version| *version != stored_version)
            .collect();

        for expected_version in named {
            let row = format!("{case} expectedVersion={expected_version}");
            let (status, refused) = emulator
                .update(
                    &thing,
                    &id,
                    json!({"status": STATUS_IN_PROGRESS, "expectedVersion": expected_version}),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {row:?}: expected 400, got {status} {refused}"
            );
            assert_eq!(
                error_code(&refused),
                REQUEST_REFUSAL,
                "case {row:?}: expected {REQUEST_REFUSAL}, got {refused}"
            );
            assert_eq!(
                error_message(&refused),
                format!("Expected version {expected_version} but found version {stored_version}"),
                "case {row:?}: the message names both versions, got {refused}"
            );
            assert_eq!(
                reported_state(&refused),
                Some((
                    expected_status.to_string(),
                    expected_details.clone(),
                    stored_version
                )),
                "case {row:?}: expected the refusal to report {expected_status} at version {stored_version}, got {refused}"
            );
        }

        // The version the body reported is the one the guard then accepts, which is what
        // makes the reported state usable for the retry: no separate read in between.
        if is_pending_status(expected_status) {
            let (status, accepted) = emulator
                .update(
                    &thing,
                    &id,
                    json!({
                        "status": STATUS_IN_PROGRESS,
                        "expectedVersion": stored_version,
                        "includeJobExecutionState": true,
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the version the refusal reported is accepted, got {status} {accepted}"
            );
            assert_eq!(
                accepted["executionState"]["versionNumber"].as_i64(),
                Some(stored_version + 1),
                "case {case:?}: the accepted retry advances the version once, got {accepted}"
            );
        }
    }
}

/// RULE, the other side: a refusal decided from the REQUEST alone reports no execution
/// state — there is no stored state it was refused against, so the body is the one the
/// model declares.
///
/// The rows span the request-only refusals of this operation: a `stepTimeoutInMinutes`
/// outside its documented range (on both sides, and the value one past each published
/// bound), a `statusDetails` name outside the map's key constraints, and a `jobId` that
/// names no execution at all.
#[tokio::test]
async fn a_refusal_decided_from_the_request_alone_reports_no_execution_state() {
    let emulator = Emulator::new();
    let thing = "laser-request-only";
    let id = emulator.start_command_on(thing, None).await;

    // (case, the jobId named, the request body, the status and code expected)
    let rows: Vec<(&str, String, Value, u16, &str)> = vec![
        (
            "a step timeout one minute under the published minimum",
            id.clone(),
            json!({
                "status": STATUS_IN_PROGRESS,
                "stepTimeoutInMinutes": MIN_STEP_TIMEOUT_MINUTES - 1,
            }),
            400,
            REQUEST_REFUSAL,
        ),
        (
            "a step timeout one minute over the published maximum",
            id.clone(),
            json!({
                "status": STATUS_IN_PROGRESS,
                "stepTimeoutInMinutes": MAX_STEP_TIMEOUT_MINUTES + 1,
            }),
            400,
            REQUEST_REFUSAL,
        ),
        (
            "a step timeout below the one value that cancels the timer",
            id.clone(),
            json!({"status": STATUS_IN_PROGRESS, "stepTimeoutInMinutes": -2}),
            400,
            REQUEST_REFUSAL,
        ),
        (
            "a statusDetails name outside the map key's own pattern",
            id.clone(),
            json!({"status": STATUS_IN_PROGRESS, "statusDetails": {"step name": "v"}}),
            400,
            REQUEST_REFUSAL,
        ),
        (
            "a jobId naming no execution of this thing",
            "no-such-execution".to_string(),
            json!({"status": STATUS_IN_PROGRESS}),
            404,
            "ResourceNotFoundException",
        ),
    ];

    for (case, job_id, body, expected_status, expected_code) in rows {
        let (status, refused) = emulator.update(thing, &job_id, body).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            expected_code,
            "case {case:?}: expected {expected_code}, got {refused}"
        );
        assert_eq!(
            reported_state(&refused),
            None,
            "case {case:?}: a request-only refusal reports no execution state, got {refused}"
        );
    }
}

/// The `jobId` the rows that deliberately name no execution send.
const UNKNOWN_JOB_ID: &str = "no-such-job";

/// One fault a request carries in its OWN members, as the fragment of an update body
/// that carries it and the member its refusal has to name.
struct RequestFault {
    case: &'static str,
    members: Value,
    names: &'static str,
}

/// The faults this operation settles from the request alone, spanning the members that
/// carry one (`statusDetails`, `stepTimeoutInMinutes`, `executionNumber`), which side
/// of a `statusDetails` pair is at fault (the name, the value, how many pairs), the
/// dimension the bound is crossed along (length, pattern, count, range) and the bound's
/// direction. The bounds themselves come from the shared constants the handler applies,
/// so a row is one step past the published limit rather than a number written out here.
fn request_only_faults() -> Vec<RequestFault> {
    let over_long_value = "v".repeat(MAX_STATUS_DETAIL_VALUE_LEN + 1);
    let over_long_name = "n".repeat(MAX_STATUS_DETAIL_NAME_LEN + 1);
    // One pair more than a job execution's details may hold, every pair of it
    // admissible on its own.
    let too_many_pairs: serde_json::Map<String, Value> = (0..=MAX_STATUS_DETAIL_PAIRS)
        .map(|index| (format!("pair-{index}"), json!("v")))
        .collect();

    vec![
        RequestFault {
            case: "a statusDetails value one character past the published ceiling",
            members: json!({"statusDetails": {"step": over_long_value}}),
            names: "statusDetails",
        },
        RequestFault {
            case: "a statusDetails name one character past the key shape's maximum",
            members: json!({"statusDetails": {over_long_name.clone(): "v"}}),
            names: "statusDetails",
        },
        RequestFault {
            case: "a statusDetails name outside the key shape's pattern",
            members: json!({"statusDetails": {"step name": "v"}}),
            names: "statusDetails",
        },
        RequestFault {
            case: "one pair more than a job execution's details may hold",
            members: json!({"statusDetails": Value::Object(too_many_pairs)}),
            names: "statusDetails",
        },
        RequestFault {
            // The declared length the boundary's own constraint walk reports, so the
            // rule holds whichever layer words the refusal.
            case: "an empty statusDetails value",
            members: json!({"statusDetails": {"step": ""}}),
            names: "statusDetails",
        },
        RequestFault {
            case: "a stepTimeoutInMinutes one minute past the documented maximum",
            members: json!({"stepTimeoutInMinutes": MAX_STEP_TIMEOUT_MINUTES + 1}),
            names: "stepTimeoutInMinutes",
        },
        RequestFault {
            case: "a stepTimeoutInMinutes one minute under the documented minimum",
            members: json!({"stepTimeoutInMinutes": MIN_STEP_TIMEOUT_MINUTES - 1}),
            names: "stepTimeoutInMinutes",
        },
        RequestFault {
            case: "an executionNumber under the first ordinal an execution carries",
            members: json!({"executionNumber": 0}),
            names: "executionNumber",
        },
    ]
}

/// What the store holds when the update arrives — arranged through the real handlers,
/// so each row is a state a device can really put the service in.
#[derive(Clone, Copy)]
enum Arrange {
    /// The thing holds no execution at all.
    NoExecution,
    /// The thing holds a queued execution, and the request names another job.
    UnknownJob,
    /// The execution has already finished, because its device reported a terminal
    /// status.
    Finished,
    /// The execution is live and its armed deadline has passed, so the clock owes it
    /// `TIMED_OUT`.
    DeadlinePassed,
    /// The execution is live and the request names a version the service does not hold.
    VersionMismatch,
    /// The execution is live and the request's status would carry it backward.
    BackwardStatus,
}

/// One stored state, with the refusal that state decides for a request carrying no
/// fault of its own.
struct StateRow {
    case: &'static str,
    /// One device per row, so the rows cannot interfere with each other.
    thing: &'static str,
    arrange: Arrange,
    /// (HTTP status, wire error code) the state itself decides.
    baseline: (u16, &'static str),
    /// A fragment of that refusal's message, which names the state it was decided
    /// against.
    baseline_message: &'static str,
    /// Whether that refusal reports the stored execution's state.
    baseline_reports_state: bool,
}

/// The states this operation can refuse an update against: the 404 for an execution it
/// does not hold (with and without other executions for the thing), the 409 for one
/// that has finished — by its device's own report and by the clock — the 400 for a
/// version it does not hold, and the 409 for a status the execution's stage refuses.
fn state_rows() -> Vec<StateRow> {
    vec![
        StateRow {
            case: "a thing holding no execution at all",
            thing: "laser-precedence-empty",
            arrange: Arrange::NoExecution,
            baseline: (404, "ResourceNotFoundException"),
            baseline_message: "not found for",
            baseline_reports_state: false,
        },
        StateRow {
            case: "a jobId naming no execution of a thing that holds one",
            thing: "laser-precedence-other",
            arrange: Arrange::UnknownJob,
            baseline: (404, "ResourceNotFoundException"),
            baseline_message: "not found for",
            baseline_reports_state: false,
        },
        StateRow {
            case: "an execution its device already finished",
            thing: "laser-precedence-finished",
            arrange: Arrange::Finished,
            baseline: (409, TRANSITION_REFUSAL),
            baseline_message: "has already finished with status SUCCEEDED",
            baseline_reports_state: true,
        },
        StateRow {
            case: "an execution whose armed deadline has passed",
            thing: "laser-precedence-late",
            arrange: Arrange::DeadlinePassed,
            baseline: (409, TRANSITION_REFUSAL),
            baseline_message: "has already finished with status TIMED_OUT",
            baseline_reports_state: true,
        },
        StateRow {
            case: "a live execution and a version the service does not hold",
            thing: "laser-precedence-version",
            arrange: Arrange::VersionMismatch,
            baseline: (400, REQUEST_REFUSAL),
            baseline_message: "Expected version",
            baseline_reports_state: true,
        },
        StateRow {
            case: "a live execution and a status that would carry it backward",
            thing: "laser-precedence-backward",
            arrange: Arrange::BackwardStatus,
            baseline: (409, TRANSITION_REFUSAL),
            baseline_message: "cannot be changed to be QUEUED",
            baseline_reports_state: true,
        },
    ]
}

/// A row once its state is arranged: the `jobId` its request names, the members its
/// request adds beside `status`, the status it reports, and the stored record as the
/// shared store holds it (absent for a row that has no execution to name).
struct Seeded {
    job_id: String,
    members: Value,
    requested_status: &'static str,
    stored: Option<StoredExecution>,
}

/// Put one row's state in place through the handlers a device drives.
async fn seed_state_row(emulator: &Emulator, row: &StateRow) -> Seeded {
    let case = row.case;
    match row.arrange {
        Arrange::NoExecution => Seeded {
            job_id: UNKNOWN_JOB_ID.to_string(),
            members: json!({}),
            requested_status: STATUS_IN_PROGRESS,
            stored: None,
        },
        Arrange::UnknownJob => {
            let _started = emulator.start_command_on(row.thing, None).await;
            Seeded {
                job_id: UNKNOWN_JOB_ID.to_string(),
                members: json!({}),
                requested_status: STATUS_IN_PROGRESS,
                stored: None,
            }
        }
        Arrange::Finished => {
            let id = emulator.start_command_on(row.thing, None).await;
            // Every terminal status is reachable from QUEUED.
            let (status, finished) = emulator
                .update(row.thing, &id, json!({"status": STATUS_SUCCEEDED}))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 finishing the execution, got {status} {finished}"
            );
            let stored = emulator.stored_execution(row.thing, &id);
            Seeded {
                job_id: id,
                members: json!({}),
                requested_status: STATUS_IN_PROGRESS,
                stored: Some(stored),
            }
        }
        Arrange::DeadlinePassed => {
            let id = emulator.start_command_on(row.thing, None).await;
            let (status, taken_up) = emulator
                .update(
                    row.thing,
                    &id,
                    json!({
                        "status": STATUS_IN_PROGRESS,
                        "stepTimeoutInMinutes": MIN_STEP_TIMEOUT_MINUTES,
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 arming the step timer, got {status} {taken_up}"
            );
            // Time passing is what a live service waits for; the stored deadline is
            // moved behind the current instant instead, so the test waits for nothing.
            let passed = now_epoch_seconds() - 1;
            emulator.with_stored_execution(row.thing, &id, |record| {
                record.step_timeout_expires_at = Some(passed);
            });
            let stored = emulator.stored_execution(row.thing, &id);
            Seeded {
                job_id: id,
                members: json!({}),
                // A forward transition, so the only thing that can refuse it is the
                // deadline the clock has already passed.
                requested_status: STATUS_SUCCEEDED,
                stored: Some(stored),
            }
        }
        Arrange::VersionMismatch => {
            let id = emulator.start_command_on(row.thing, None).await;
            let stored = emulator.stored_execution(row.thing, &id);
            Seeded {
                job_id: id,
                members: json!({"expectedVersion": stored.version_number + 1}),
                requested_status: STATUS_IN_PROGRESS,
                stored: Some(stored),
            }
        }
        Arrange::BackwardStatus => {
            let id = emulator.start_command_on(row.thing, None).await;
            let (status, taken_up) = emulator
                .update(row.thing, &id, json!({"status": STATUS_IN_PROGRESS}))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 taking the execution up, got {status} {taken_up}"
            );
            let stored = emulator.stored_execution(row.thing, &id);
            Seeded {
                job_id: id,
                members: json!({}),
                requested_status: STATUS_QUEUED,
                stored: Some(stored),
            }
        }
    }
}

/// The update body a row sends: the status it reports, the members its state needs,
/// and the fault's members when it carries one.
fn update_body(seeded: &Seeded, fault: Option<&RequestFault>) -> Value {
    let mut body = json!({
        "status": seeded.requested_status,
        "includeJobExecutionState": true,
    });
    let fragments = [Some(&seeded.members), fault.map(|fault| &fault.members)];
    for members in fragments.into_iter().flatten() {
        for (name, value) in members
            .as_object()
            .expect("a row's members are a JSON object")
        {
            body[name] = value.clone();
        }
    }
    body
}

/// RULE: a refusal this operation settles from the request's own members alone —
/// nothing the store holds enters it — is answered BEFORE any stored execution is
/// read, so it outranks every refusal decided against that execution (the 404 for one
/// the service does not hold, the 409 for one whose current state refuses the update,
/// the 400 for a version it does not hold). The caller is told which member is at
/// fault, the answer carries no execution state, and nothing is written.
///
/// The table is every one of those faults against every one of those states, so the
/// answer is pinned not to depend on the state at all.
#[tokio::test]
async fn a_request_only_refusal_outranks_every_refusal_decided_against_the_stored_execution() {
    let emulator = Emulator::new();

    for row in state_rows() {
        let seeded = seed_state_row(&emulator, &row).await;

        for fault in request_only_faults() {
            let case = format!("{} carrying {}", row.case, fault.case);
            let (status, refused) = emulator
                .update(
                    row.thing,
                    &seeded.job_id,
                    update_body(&seeded, Some(&fault)),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} {refused}"
            );
            assert_eq!(
                error_code(&refused),
                REQUEST_REFUSAL,
                "case {case:?}: expected {REQUEST_REFUSAL}, got {refused}"
            );
            assert!(
                error_message(&refused).contains(fault.names),
                "case {case:?}: expected the refusal to name {}, got {refused}",
                fault.names
            );
            assert_eq!(
                reported_state(&refused),
                None,
                "case {case:?}: a request-only refusal reports no execution state, got {refused}"
            );

            if let Some(before) = &seeded.stored {
                let after = emulator.stored_execution(row.thing, &seeded.job_id);
                assert_eq!(
                    &after, before,
                    "case {case:?}: the refused request must write nothing, got {after:?}"
                );
            }
        }
    }
}

/// RULE, from the other side: only a fault in the request's own members outranks the
/// stored state, so the SAME states, met by a request carrying no such fault, each
/// decide their own refusal — naming the state it was decided against, and reporting
/// that state wherever the service holds one.
///
/// This is what keeps the precedence above honest: the request-only check cannot have
/// swallowed the state refusals, and the `TIMED_OUT` the clock owes is still
/// materialised by the call that reads the execution.
#[tokio::test]
async fn the_stored_state_still_decides_the_refusal_for_a_request_carrying_no_fault() {
    let emulator = Emulator::new();

    for row in state_rows() {
        let case = row.case;
        let seeded = seed_state_row(&emulator, &row).await;
        let (expected_status, expected_code) = row.baseline;

        let (status, answered) = emulator
            .update(row.thing, &seeded.job_id, update_body(&seeded, None))
            .await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            expected_code,
            "case {case:?}: expected {expected_code}, got {answered}"
        );
        assert!(
            error_message(&answered).contains(row.baseline_message),
            "case {case:?}: expected the refusal to state {:?}, got {answered}",
            row.baseline_message
        );
        assert_eq!(
            reported_state(&answered).is_some(),
            row.baseline_reports_state,
            "case {case:?}: expected the refusal to report an execution state: {}, got {answered}",
            row.baseline_reports_state
        );
    }
}
