// SPDX-License-Identifier: CC0-1.0

//! Which refusal a worker-facing call earns when it is BOTH addressed to a resource this
//! service holds no record of and refused by the handler's own rules about the request's
//! optional members.
//!
//! RULE under test: the resource a request's path names is resolved before any relation
//! between the request's own optional members is judged, so a farm, fleet or worker this
//! service holds no record of is answered 404 `ResourceNotFoundException` naming the level
//! that is missing — with `resourceType` and `resourceId` for that level — whatever the
//! body carries, and nothing is written either way. The handler's own conditional rules (a
//! start report has to advertise `capabilities`; a host property has to carry an address of
//! the family it was sent under) are rules about the ADDRESSED resource, so they decide a
//! request only once that resource has been resolved.
//!
//! The model's own constraints belong to the request envelope and still refuse a malformed
//! body before any of this, so every body below is one the model admits: `IpV4Address`
//! declares `@pattern ^(?:[0-9]{1,3}\.){3}[0-9]{1,3}$` (`smithy_query(query="shape",
//! shape="IpV4Address")`), which admits a dotted quad whose octets are out of range, and
//! `capabilities` is modeled OPTIONAL on `UpdateWorker`
//! (`smithy_query(query="operation", operation="UpdateWorker")`).
//!
//! The rows span the two worker operations that take both a path and a body their handler
//! refuses (`CreateWorker`, `UpdateWorker`), every level of each path, the two ways a
//! resource is absent (never registered, and of another parent), and the body classes those
//! handlers refuse — each octet bound of a dotted quad included. The same bodies are then
//! sent to a path the service does hold, so the member rules are shown still in force and
//! the ordering is what the rule decides; the report every rule accepts is answered with the
//! worker's own log destination, which is what a started worker needs out of that answer.

use serde_json::{json, Value};

use crate::farm_queue_job::{absent_id, error_code, string_at, Emulator};
use crate::fleet::create_fleet;
use crate::worker::{
    create_fleet_with_max, create_worker, expected_worker_log, fleet_worker_count,
    get_worker_path, worker_capabilities,
};

/// `UpdateWorker` is a `PATCH` on the worker's own path
/// (`smithy_query(query="operation", operation="UpdateWorker")`).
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

/// The sentence the service refuses a dotted quad that is no address with: the address is
/// the one variable part, read back from the request.
fn malformed_address_message(address: &str) -> String {
    format!(
        "The IP address: {address} does not appear to be formatted correctly. Please use \
         standard format for IPv4."
    )
}

/// Host-property bodies every operation that takes a `HostPropertiesRequest` carries, beside
/// bodies whose addresses the model's pattern admits and the service refuses.
///
/// Each row carries the refusal it earns on a resource that EXISTS, or `None` when every rule
/// of the service accepts it, so a caller judges a row by that rather than by its label. The
/// rows walk the octet bound an address is refused at — `255` is the greatest value an octet
/// holds, so `255.255.255.255` is an address and `10.0.0.256` is not — and one row hides the
/// offending address among addresses that are addresses.
fn host_property_bodies() -> Vec<(&'static str, Value, Option<String>)> {
    vec![
        ("no host properties at all", json!({}), None),
        (
            "a host name and addresses of both families",
            json!({
                "hostProperties": {
                    "hostName": "render-11",
                    "ipAddresses": {
                        "ipV4Addresses": ["10.0.0.11", "192.168.1.200"],
                        "ipV6Addresses": ["FE80:0000:0000:0000:0202:B3FF:FE1E:8329"],
                    },
                },
            }),
            None,
        ),
        (
            "every octet at the greatest value an octet holds",
            json!({"hostProperties": {"ipAddresses": {"ipV4Addresses": ["255.255.255.255"]}}}),
            None,
        ),
        (
            "one octet past the greatest value an octet holds",
            json!({"hostProperties": {"ipAddresses": {"ipV4Addresses": ["10.0.0.256"]}}}),
            Some(malformed_address_message("10.0.0.256")),
        ),
        (
            "every octet past it",
            json!({"hostProperties": {"ipAddresses": {"ipV4Addresses": ["256.256.256.256"]}}}),
            Some(malformed_address_message("256.256.256.256")),
        ),
        (
            "one address that is no address among addresses that are",
            json!({
                "hostProperties": {
                    "hostName": "render-12",
                    "ipAddresses": {"ipV4Addresses": ["10.0.0.12", "999.1.1.1"]},
                },
            }),
            Some(malformed_address_message("999.1.1.1")),
        ),
    ]
}

/// The reports a worker's own agent sends `UpdateWorker`: the host-property rows plus the
/// `capabilities` a start report is conditionally required to advertise.
///
/// The start report carrying no capabilities earns the refusal that names the member the way
/// the API spells it; the one that is also malformed in its addresses earns the address
/// refusal, which the handler reaches first; and the start report that advertises what the
/// host can run is accepted.
fn report_bodies() -> Vec<(&'static str, Value, Option<String>)> {
    let mut reports = host_property_bodies();
    reports.push((
        "a start report advertising no capabilities",
        json!({"status": "STARTED"}),
        Some("Required parameter capabilities is missing from the request".to_string()),
    ));
    reports.push((
        "a start report with no capabilities and an address that is no address",
        json!({
            "status": "STARTED",
            "hostProperties": {"ipAddresses": {"ipV4Addresses": ["256.1.1.1"]}},
        }),
        Some(malformed_address_message("256.1.1.1")),
    ));
    reports.push((
        "a start report advertising what the host can run",
        json!({"status": "STARTED", "capabilities": worker_capabilities()}),
        None,
    ));
    reports
}

#[tokio::test]
async fn a_worker_call_addressed_to_an_absent_resource_is_refused_about_that_resource() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("worker addressing").await;
    let other_farm_id = emulator.farm("another farm").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "addressed", 8).await;
    let sibling_fleet_id = create_fleet(&emulator, &farm_id, "sibling").await;
    let other_fleet_id = create_fleet(&emulator, &other_farm_id, "elsewhere").await;
    let absent_farm = absent_id("farm", "00000000000000000000000000000051");
    let absent_fleet = absent_id("fleet", "00000000000000000000000000000052");
    let absent_worker = absent_id("worker", "00000000000000000000000000000053");

    let (status, created) = create_worker(&emulator, &farm_id, &fleet_id, json!({}), None).await;
    assert_eq!(
        status, 200,
        "the registration: expected 200, got {status} with {created}"
    );
    let worker_id = string_at(&created, "workerId");

    // `CreateWorker`'s path names the farm and the fleet the worker joins.
    let create_paths: Vec<(&str, String, String, &str, String)> = vec![
        (
            "a farm this service holds no record of",
            absent_farm.clone(),
            fleet_id.clone(),
            "farm",
            absent_farm.clone(),
        ),
        (
            "a fleet this service holds no record of",
            farm_id.clone(),
            absent_fleet.clone(),
            "fleet",
            absent_fleet.clone(),
        ),
        (
            "a fleet of another farm",
            farm_id.clone(),
            other_fleet_id.clone(),
            "fleet",
            other_fleet_id.clone(),
        ),
    ];
    for (case, farm, fleet, level, named) in &create_paths {
        for (body_case, body, _refusal) in host_property_bodies() {
            let (status, answered) = create_worker(&emulator, farm, fleet, body, None).await;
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
                "CreateWorker on {case:?} with {body_case:?}: expected the 404 naming \
                 {level}, got {status} with {answered}"
            );
        }
    }

    // `UpdateWorker`'s path names one level deeper, so a worker of another fleet is as
    // absent as one that was never registered.
    let update_paths: Vec<(&str, String, String, String, &str, String)> = vec![
        (
            "a farm this service holds no record of",
            absent_farm.clone(),
            fleet_id.clone(),
            worker_id.clone(),
            "farm",
            absent_farm.clone(),
        ),
        (
            "a fleet this service holds no record of",
            farm_id.clone(),
            absent_fleet.clone(),
            worker_id.clone(),
            "fleet",
            absent_fleet.clone(),
        ),
        (
            "a fleet of another farm",
            farm_id.clone(),
            other_fleet_id.clone(),
            worker_id.clone(),
            "fleet",
            other_fleet_id.clone(),
        ),
        (
            "another fleet of the worker's own farm",
            farm_id.clone(),
            sibling_fleet_id.clone(),
            worker_id.clone(),
            "worker",
            worker_id.clone(),
        ),
        (
            "a worker that was never registered",
            farm_id.clone(),
            fleet_id.clone(),
            absent_worker.clone(),
            "worker",
            absent_worker.clone(),
        ),
    ];
    for (case, farm, fleet, worker, level, named) in &update_paths {
        for (body_case, body, _refusal) in report_bodies() {
            let (status, answered) = update_worker(&emulator, farm, fleet, worker, body).await;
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
                "UpdateWorker on {case:?} with {body_case:?}: expected the 404 naming \
                 {level}, got {status} with {answered}"
            );
        }
    }

    // None of those refusals registered or changed anything: the one worker of the run is
    // still as it was registered, and the fleets the calls named wrongly hold nothing.
    let count = fleet_worker_count(&emulator, &farm_id, &fleet_id).await;
    assert_eq!(
        count, 1,
        "after the refusals: expected the fleet to hold the one registered worker, got {count}"
    );
    for (farm, fleet) in [
        (&farm_id, &sibling_fleet_id),
        (&other_farm_id, &other_fleet_id),
    ] {
        let count = fleet_worker_count(&emulator, farm, fleet).await;
        assert_eq!(
            count, 0,
            "after the refusals: expected fleet {fleet} to hold no worker, got {count}"
        );
    }
    let (status, worker) = emulator
        .get(&get_worker_path(&farm_id, &fleet_id, &worker_id))
        .await;
    assert_eq!(
        (
            status,
            string_at(&worker, "status"),
            worker.get("hostProperties").cloned(),
            worker.get("updatedAt").cloned(),
        ),
        (200, "CREATED".to_string(), None, None),
        "after the refusals: expected the worker exactly as registered, got {status} with \
         {worker}"
    );
}

#[tokio::test]
async fn the_same_worker_call_on_a_held_path_is_judged_on_its_own_members() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("worker members").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "judged", 16).await;

    // The same bodies on a fleet this service DOES hold: each one the handler's own rules
    // refuse earns the 400 that names the offending value, and each one they accept
    // registers a worker — so the fleet's worker count is the number of accepted rows.
    let mut registered: i64 = 0;
    for (case, body, refusal) in host_property_bodies() {
        let (status, answered) = create_worker(&emulator, &farm_id, &fleet_id, body, None).await;
        match refusal.as_deref() {
            None => {
                assert_eq!(
                    status, 200,
                    "CreateWorker with {case:?}: expected the accepted body to register a \
                     worker, got {status} with {answered}"
                );
                registered += 1;
            }
            Some(message) => assert_eq!(
                (
                    status,
                    error_code(&answered),
                    string_at(&answered, "message"),
                    string_at(&answered, "reason"),
                ),
                (
                    400,
                    "ValidationException".to_string(),
                    message.to_string(),
                    "FIELD_VALIDATION_FAILED".to_string(),
                ),
                "CreateWorker with {case:?}: expected the member refusal, got {status} with \
                 {answered}"
            ),
        }
        let count = fleet_worker_count(&emulator, &farm_id, &fleet_id).await;
        assert_eq!(
            count, registered,
            "CreateWorker with {case:?}: expected the fleet to hold {registered} workers, got \
             {count}"
        );
    }

    // The same rule on the report: a worker that exists judges each report on its own
    // members, and the report every rule accepts is answered with where that worker writes
    // its logs.
    let (status, created) = create_worker(&emulator, &farm_id, &fleet_id, json!({}), None).await;
    assert_eq!(
        status, 200,
        "the reported worker's registration: expected 200, got {status} with {created}"
    );
    let worker_id = string_at(&created, "workerId");

    for (case, body, refusal) in report_bodies() {
        let (status, answered) = update_worker(&emulator, &farm_id, &fleet_id, &worker_id, body).await;
        match refusal.as_deref() {
            None => {
                assert_eq!(
                    status, 200,
                    "UpdateWorker with {case:?}: expected the accepted report to be applied, \
                     got {status} with {answered}"
                );
                assert_eq!(
                    answered.get("log"),
                    Some(&expected_worker_log(&farm_id, &fleet_id, &worker_id)),
                    "UpdateWorker with {case:?}: expected the answer to tell the worker where \
                     to write its logs, got {answered}"
                );
                assert!(
                    answered
                        .get("log")
                        .and_then(|log| log.get("error"))
                        .is_none(),
                    "UpdateWorker with {case:?}: expected no error member on a destination \
                     that resolved, got {answered}"
                );
            }
            Some(message) => assert_eq!(
                (
                    status,
                    error_code(&answered),
                    string_at(&answered, "message"),
                    string_at(&answered, "reason"),
                ),
                (
                    400,
                    "ValidationException".to_string(),
                    message.to_string(),
                    "FIELD_VALIDATION_FAILED".to_string(),
                ),
                "UpdateWorker with {case:?}: expected the member refusal, got {status} with \
                 {answered}"
            ),
        }
    }

    // Read the worker back: the accepted reports are what it carries — the status of the last
    // accepted report, the addresses of the last accepted host property, and the same log
    // destination the report was answered with — and the refused ones left nothing behind.
    let (status, worker) = emulator
        .get(&get_worker_path(&farm_id, &fleet_id, &worker_id))
        .await;
    assert_eq!(
        (
            status,
            string_at(&worker, "status"),
            worker
                .get("hostProperties")
                .and_then(|properties| properties.get("ipAddresses"))
                .cloned(),
            worker.get("log").cloned(),
        ),
        (
            200,
            "STARTED".to_string(),
            Some(json!({"ipV4Addresses": ["255.255.255.255"]})),
            Some(expected_worker_log(&farm_id, &fleet_id, &worker_id)),
        ),
        "after the reports: expected the worker to carry what the accepted reports applied, \
         got {status} with {worker}"
    );
}
