// SPDX-License-Identifier: CC0-1.0

//! Which refusal a worker's own report earns when the report is BOTH addressed to a
//! resource this service holds no record of and inconsistent in its own members.
//!
//! RULE under test: the resource a report is addressed to is resolved before the
//! relations between the report's OWN optional members are judged. A farm, fleet or
//! worker this service holds no record of — including a worker a delete has already
//! taken out — is answered 404 `ResourceNotFoundException` naming the level that is
//! missing, whatever the report's body carries; the handler's own conditional rules
//! (a start report has to advertise `capabilities`, a host property has to carry an
//! address of the family it was sent under) are rules about the addressed worker, so
//! they decide a report only once that worker has been resolved.
//!
//! The rows span the levels of the path (farm, fleet, worker), the two ways a worker
//! is absent (never registered, and deleted), and the body classes that would be
//! refused on a worker that IS there (a start report with no capabilities, a
//! malformed IPv4 address, both at once, and a well-formed report). The same bodies
//! are then sent to a worker that exists, so the conditional rules are still in
//! force and the ordering is what changed.

use serde_json::{json, Value};

use crate::delete_worker::delete_worker;
use crate::farm_queue_job::{absent_id, error_code, string_at, Emulator};
use crate::worker::{create_fleet_with_max, create_worker, get_worker_path, worker_capabilities};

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

/// A report that is inconsistent in its own members in one way or another, beside one
/// that is not: a start report advertising no capabilities, a host property carrying
/// no address of its family, both at once, and a report every rule accepts.
///
/// Each row carries whether the service's own rules ACCEPT it, so a caller judges a
/// row by that rather than by its label.
fn reports() -> Vec<(&'static str, Value, bool)> {
    vec![
        (
            "a start report advertising no capabilities",
            json!({"status": "STARTED"}),
            false,
        ),
        (
            "a host property that is no IPv4 address",
            json!({"hostProperties": {"ipAddresses": {"ipV4Addresses": ["10.0.0.300"]}}}),
            false,
        ),
        (
            "a start report with no capabilities and a malformed address",
            json!({
                "status": "STARTED",
                "hostProperties": {"ipAddresses": {"ipV4Addresses": ["256.256.256.256"]}},
            }),
            false,
        ),
        (
            "a report every rule of the service accepts",
            json!({"status": "STARTED", "capabilities": worker_capabilities()}),
            true,
        ),
    ]
}

#[tokio::test]
async fn a_report_addressed_to_an_absent_resource_is_refused_about_that_resource() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("report addressing").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "addressed", 8).await;
    let absent_farm = absent_id("farm", "00000000000000000000000000000041");
    let absent_fleet = absent_id("fleet", "00000000000000000000000000000042");
    let absent_worker = absent_id("worker", "00000000000000000000000000000043");

    // A worker that was registered and then deleted: absent for the same reason as one
    // that never existed, reached by a path that was valid a moment ago.
    let (status, created) = create_worker(&emulator, &farm_id, &fleet_id, json!({}), None).await;
    assert_eq!(
        status, 200,
        "the registration: expected 200, got {status} with {created}"
    );
    let deleted_worker = string_at(&created, "workerId");
    let (status, removed) = delete_worker(&emulator, &farm_id, &fleet_id, &deleted_worker).await;
    assert_eq!(
        status, 200,
        "the delete: expected 200, got {status} with {removed}"
    );

    // Each row: the path addressed, and the level the refusal must name.
    let addressed: Vec<(&str, String, String, String, &str, String)> = vec![
        (
            "a farm this service holds no record of",
            absent_farm.clone(),
            fleet_id.clone(),
            deleted_worker.clone(),
            "farm",
            absent_farm.clone(),
        ),
        (
            "a fleet this service holds no record of",
            farm_id.clone(),
            absent_fleet.clone(),
            deleted_worker.clone(),
            "fleet",
            absent_fleet.clone(),
        ),
        (
            "a worker that was never registered",
            farm_id.clone(),
            fleet_id.clone(),
            absent_worker.clone(),
            "worker",
            absent_worker.clone(),
        ),
        (
            "a worker a delete has taken out",
            farm_id.clone(),
            fleet_id.clone(),
            deleted_worker.clone(),
            "worker",
            deleted_worker.clone(),
        ),
    ];

    for (case, farm, fleet, worker, level, named) in &addressed {
        for (report, body, _accepted) in reports() {
            let (status, answered) =
                update_worker(&emulator, farm, fleet, worker, body.clone()).await;
            assert_eq!(
                (
                    status,
                    error_code(&answered),
                    string_at(&answered, "resourceType"),
                    string_at(&answered, "resourceId"),
                ),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    (*level).to_string(),
                    named.clone(),
                ),
                "case {case:?} with {report:?}: expected the 404 naming {level}, got {status} \
                 with {answered}"
            );
        }
    }
}

#[tokio::test]
async fn the_same_report_to_a_worker_that_exists_is_judged_on_its_own_members() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("report members").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "judged", 8).await;
    let (status, created) = create_worker(&emulator, &farm_id, &fleet_id, json!({}), None).await;
    assert_eq!(
        status, 200,
        "the registration: expected 200, got {status} with {created}"
    );
    let worker_id = string_at(&created, "workerId");

    // The rows are the same reports, now addressed to a worker that IS there: each one
    // the service's own rules refuse earns the 400, and the one they accept is applied.
    for (report, body, accepted) in reports() {
        let (status, answered) =
            update_worker(&emulator, &farm_id, &fleet_id, &worker_id, body).await;
        if accepted {
            assert_eq!(
                status, 200,
                "case {report:?}: expected the accepted report to be applied, got {status} with \
                 {answered}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered), string_at(&answered, "reason")),
            (
                400,
                "ValidationException".to_string(),
                "FIELD_VALIDATION_FAILED".to_string(),
            ),
            "case {report:?}: expected the member refusal, got {status} with {answered}"
        );
    }
}
