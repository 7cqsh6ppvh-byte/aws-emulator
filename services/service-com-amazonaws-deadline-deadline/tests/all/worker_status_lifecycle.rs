// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the status a worker's own data plane is served in.
//!
//! The rule under test: this service SERIALISES a worker's lifecycle. A call of the
//! worker-facing data plane is accepted only from a status that permits it, and a call from
//! any other status is refused 409 `ConflictException` / `STATUS_CONFLICT` naming the worker,
//! the status it is in and the statuses the call IS valid in — leaving the worker exactly as
//! it was:
//!
//! * a stop report (`UpdateWorker` with `STOPPING` or `STOPPED`), a poll of the schedule
//!   (`UpdateWorkerSchedule`) and a read of a job's entities (`BatchGetJobEntity`) are the
//!   calls of a worker that is SERVING its fleet, so each is valid in exactly the statuses
//!   the service's own refusal lists for them;
//! * a start report (`UpdateWorker` with `STARTED`) is valid in every status but the two a
//!   worker is on its way out of its fleet in, and has to carry the `capabilities` the
//!   scheduler matches work against.
//!
//! The tables below span the catalogue: every modelled `WorkerStatus`
//! (`crate::delete_worker::WORKER_STATUSES`, held to the model's own value set there) crossed
//! with each `UpdatedWorkerStatus` an agent can report, and each of the three data-plane
//! calls read in every one of those statuses. The expected lists are the service's own, read
//! from the one place the handlers decide on them (`crate::state::WORKER_WORKING_STATUSES`,
//! `crate::state::WORKER_STARTABLE_STATUSES`), so a row cannot pin a list this emulator does
//! not act on.

use serde_json::{json, Value};

use service_com_amazonaws_deadline_deadline::state as deadline_state;

use crate::delete_worker::{worker_in_status, WORKER_STATUSES};
use crate::farm_queue_job::{error_code, string_at, Emulator};
use crate::worker::{create_fleet_with_max, get_worker_path, worker_capabilities};

/// `PATCH .../workers/{workerId}` carrying `body`.
async fn update_worker(
    emulator: &Emulator,
    farm_id: &str,
    fleet_id: &str,
    worker_id: &str,
    body: Value,
) -> (u16, Value) {
    emulator
        .call(
            "PATCH",
            &get_worker_path(farm_id, fleet_id, worker_id),
            Some(body),
            None,
        )
        .await
}

/// The status `GetWorker` reports for `worker_id`.
async fn worker_status(emulator: &Emulator, farm_id: &str, fleet_id: &str, worker_id: &str) -> String {
    let (status, worker) = emulator
        .get(&get_worker_path(farm_id, fleet_id, worker_id))
        .await;
    assert_eq!(
        status, 200,
        "GetWorker {worker_id}: expected 200, got {status} with {worker}"
    );
    string_at(&worker, "status")
}

/// The sentence this service refuses a call the resource's status does not permit with, and
/// the members that refusal carries beside it.
///
/// One place: every row below holds a refusal to this shape, so the fixed text is stated once
/// and only the status and the valid-status list vary.
fn assert_status_conflict(
    case: &str,
    body: &Value,
    worker_id: &str,
    status: &str,
    valid_statuses: &[&str],
) {
    let expected = format!(
        "Request could not be completed. Status {status} of resource {worker_id} does not \
         permit the operation. The valid statuses are [{}]",
        valid_statuses.join(", ")
    );
    assert_eq!(
        (
            error_code(body),
            string_at(body, "message"),
            string_at(body, "reason"),
            string_at(body, "resourceType"),
            string_at(body, "resourceId"),
            body.get("context")
                .and_then(|context| context.get("status"))
                .and_then(Value::as_str)
                .map(str::to_string),
        ),
        (
            "ConflictException".to_string(),
            expected,
            "STATUS_CONFLICT".to_string(),
            "worker".to_string(),
            worker_id.to_string(),
            Some(status.to_string()),
        ),
        "case {case:?}: expected the status-conflict refusal of the worker, got {body}"
    );
}

/// The statuses a stop report, a schedule poll and an entity read are valid in, as the
/// handlers decide on them.
fn serving_statuses() -> Vec<&'static str> {
    deadline_state::WORKER_WORKING_STATUSES.to_vec()
}

/// The statuses a start report is valid in, as the handler decides on it.
fn startable_statuses() -> Vec<&'static str> {
    deadline_state::WORKER_STARTABLE_STATUSES.to_vec()
}

#[tokio::test]
async fn a_report_is_accepted_only_from_a_status_that_permits_it() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("worker lifecycle").await;
    // One fleet per row would be cleaner still, but the window is wide enough for every
    // worker the rows register.
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "serialised", 64).await;

    let serving = serving_statuses();
    let startable = startable_statuses();

    // The rows: every modelled `WorkerStatus` crossed with every `UpdatedWorkerStatus`. Each
    // row runs on its own worker, arranged in that status the way the delete suite arranges
    // one, so no row depends on another.
    for (current, _deletable) in WORKER_STATUSES {
        for reported in ["STARTED", "STOPPING", "STOPPED"] {
            let case = format!("{current} reporting {reported}");
            let worker_id = worker_in_status(&emulator, &farm_id, &fleet_id, current).await;
            let mut request = json!({"status": reported});
            if reported == "STARTED" {
                request["capabilities"] = worker_capabilities();
            }
            let (status, body) =
                update_worker(&emulator, &farm_id, &fleet_id, &worker_id, request).await;

            let valid = if reported == "STARTED" {
                &startable
            } else {
                &serving
            };
            if valid.contains(current) {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the report to be accepted, got {status} with {body}"
                );
                assert_eq!(
                    worker_status(&emulator, &farm_id, &fleet_id, &worker_id).await,
                    reported,
                    "case {case:?}: expected the worker to carry the status just reported"
                );
            } else {
                assert_eq!(
                    status, 409,
                    "case {case:?}: expected the report to be refused, got {status} with {body}"
                );
                assert_status_conflict(&case, &body, &worker_id, current, valid);
                assert_eq!(
                    worker_status(&emulator, &farm_id, &fleet_id, &worker_id).await,
                    *current,
                    "case {case:?}: expected the refused report to leave the status alone"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_start_report_has_to_advertise_the_hosts_capabilities() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("capabilities").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "advertising", 16).await;

    // The rule: `capabilities` is required of a START report and of no other, whatever status
    // the worker is in. The rows differ along the status the worker is in — every status a
    // start report is valid in, so the refusal is the missing member and not the status — and
    // along whether the report carries the member.
    for current in startable_statuses() {
        let case = format!("{current} starting with no capabilities");
        let worker_id = worker_in_status(&emulator, &farm_id, &fleet_id, current).await;
        let (status, body) = update_worker(
            &emulator,
            &farm_id,
            &fleet_id,
            &worker_id,
            json!({"status": "STARTED"}),
        )
        .await;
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
                "Required parameter capabilities is missing from the request".to_string(),
                "FIELD_VALIDATION_FAILED".to_string(),
            ),
            "case {case:?}: expected the missing-member refusal, got {status} with {body}"
        );
        assert_eq!(
            worker_status(&emulator, &farm_id, &fleet_id, &worker_id).await,
            current,
            "case {case:?}: expected the refused report to leave the status alone"
        );

        // The same report WITH the member is accepted, so the member is what was refused.
        let (status, body) = update_worker(
            &emulator,
            &farm_id,
            &fleet_id,
            &worker_id,
            json!({"status": "STARTED", "capabilities": worker_capabilities()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the same report with capabilities to be accepted, got \
             {status} with {body}"
        );
    }

    // A stop report needs no capabilities: the member is required of a start report only.
    let worker_id = worker_in_status(&emulator, &farm_id, &fleet_id, "STARTED").await;
    for reported in ["STOPPING", "STOPPED"] {
        let (status, body) = update_worker(
            &emulator,
            &farm_id,
            &fleet_id,
            &worker_id,
            json!({"status": reported}),
        )
        .await;
        assert_eq!(
            status, 200,
            "a stop report of {reported} with no capabilities: expected 200, got {status} with \
             {body}"
        );
    }
}

#[tokio::test]
async fn the_worker_data_plane_answers_only_a_worker_serving_its_fleet() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("data plane").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "serving", 64).await;
    let serving = serving_statuses();

    // The rows: each of the two data-plane calls a worker makes while it runs work, read in
    // every modelled `WorkerStatus`. A job id no job carries is enough for the entity read —
    // the status is checked before any identifier is resolved, which is what the refused rows
    // assert, and the served rows answer the identifier as the job it cannot see.
    let unknown_job = format!("job-{}", "0".repeat(32));
    for (current, _deletable) in WORKER_STATUSES {
        let worker_id = worker_in_status(&emulator, &farm_id, &fleet_id, current).await;
        let calls: Vec<(&str, String, Option<Value>)> = vec![
            (
                "UpdateWorkerSchedule",
                format!("/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{worker_id}/schedule"),
                Some(json!({})),
            ),
            (
                "BatchGetJobEntity",
                format!(
                    "/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{worker_id}/batchGetJobEntity"
                ),
                Some(json!({"identifiers": [{"jobDetails": {"jobId": unknown_job}}]})),
            ),
        ];
        for (operation, path, body) in calls {
            let case = format!("{operation} on a {current} worker");
            let method = if operation == "UpdateWorkerSchedule" {
                "PATCH"
            } else {
                "POST"
            };
            let (status, answer) = emulator.call(method, &path, body, None).await;
            if serving.contains(current) {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the call to be served, got {status} with {answer}"
                );
            } else {
                assert_eq!(
                    status, 409,
                    "case {case:?}: expected the call to be refused, got {status} with {answer}"
                );
                assert_status_conflict(&case, &answer, &worker_id, current, &serving);
            }
            assert_eq!(
                worker_status(&emulator, &farm_id, &fleet_id, &worker_id).await,
                *current,
                "case {case:?}: expected the call to leave the worker's status alone"
            );
        }
    }
}
