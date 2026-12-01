// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the host properties a worker is registered and updated with,
//! and for the enumeration that reads the registrations back.
//!
//! The rules under test:
//!
//! * a host address whose declared pattern admits it but which is no address of its family is
//!   refused 400 `ValidationException` / `FIELD_VALIDATION_FAILED`, naming the address the
//!   request sent, and nothing is written. `IpV4Address` declares
//!   `@pattern ^(?:[0-9]{1,3}\.){3}[0-9]{1,3}$` (`smithy_query(query="shape",
//!   shape="IpV4Address")`), which admits a dotted quad whose octets are out of range, so
//!   whether each octet is a byte is the service's own check — and it holds wherever host
//!   properties arrive, which is `CreateWorker` and `UpdateWorker`;
//! * `ListWorkers` reports the workers the fleet its path names holds, in one order, paged by
//!   the shared token — which is what makes "nothing was written" an assertion rather than an
//!   absence.
//!
//! The rows span the class: each published bound of an octet and one past it, a quad whose
//! last octet is out of range and one whose first is, several addresses with only one bad,
//! and the address families crossed over both operations.

use serde_json::{json, Value};

use crate::farm_queue_job::{error_code, string_at, Emulator};
use crate::worker::{create_fleet_with_max, create_worker, get_worker_path, start_worker};

/// `GET /2023-10-12/farms/{farmId}/fleets/{fleetId}/workers`, from
/// `smithy_query(query="operation", operation="ListWorkers")`.
fn list_workers_path(farm_id: &str, fleet_id: &str) -> String {
    format!("/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers")
}

/// The ids `ListWorkers` reports for `fleet_id`, in the order it reports them.
async fn listed_worker_ids(emulator: &Emulator, farm_id: &str, fleet_id: &str) -> Vec<String> {
    let (status, body) = emulator.get(&list_workers_path(farm_id, fleet_id)).await;
    assert_eq!(
        status, 200,
        "ListWorkers {fleet_id}: expected 200, got {status} with {body}"
    );
    body.get("workers")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a workers list in {body}"))
        .iter()
        .map(|worker| string_at(worker, "workerId"))
        .collect()
}

/// Host properties carrying `addresses` as the host's IPv4 addresses.
fn ip_v4(addresses: &[&str]) -> Value {
    json!({"hostProperties": {"ipAddresses": {"ipV4Addresses": addresses}}})
}

/// The sentence this service refuses an address that is no IPv4 address with.
fn malformed_ip_v4_message(address: &str) -> String {
    format!(
        "The IP address: {address} does not appear to be formatted correctly. Please use \
         standard format for IPv4."
    )
}

#[tokio::test]
async fn an_address_that_is_no_address_is_refused_wherever_it_arrives() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("host properties").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "addressing", 16).await;

    // One worker to update, left with host properties a later refusal must not disturb.
    let (status, created) = create_worker(
        &emulator,
        &farm_id,
        &fleet_id,
        ip_v4(&["10.0.0.7"]),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the registration: expected 200, got {status} with {created}"
    );
    let worker_id = string_at(&created, "workerId");
    let registered = listed_worker_ids(&emulator, &farm_id, &fleet_id).await;

    // The rows: the octet range at each published bound and past it, each position of the
    // quad, and a list where only one address is wrong.
    let refused: Vec<(&str, Vec<&str>, &str)> = vec![
        ("one past the top of the range", vec!["192.0.2.256"], "192.0.2.256"),
        ("far past the range", vec!["999.1.1.1"], "999.1.1.1"),
        ("the first octet out of range", vec!["300.0.0.1"], "300.0.0.1"),
        ("every octet out of range", vec!["256.256.256.256"], "256.256.256.256"),
        (
            "the second address of a list",
            vec!["10.0.0.1", "10.0.0.300"],
            "10.0.0.300",
        ),
    ];
    let accepted: Vec<(&str, Vec<&str>)> = vec![
        ("the bottom of the range", vec!["0.0.0.0"]),
        ("the top of the range", vec!["255.255.255.255"]),
        ("a routable address", vec!["192.0.2.1"]),
        ("several addresses", vec!["10.0.0.1", "127.0.0.1", "192.168.1.200"]),
    ];

    for (case, addresses, rejected) in refused {
        for (operation, method, path) in [
            ("CreateWorker", "POST", list_workers_path(&farm_id, &fleet_id)),
            (
                "UpdateWorker",
                "PATCH",
                get_worker_path(&farm_id, &fleet_id, &worker_id),
            ),
        ] {
            let case = format!("{operation}: {case}");
            let (status, body) = emulator
                .call(method, &path, Some(ip_v4(&addresses)), None)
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
                    malformed_ip_v4_message(rejected),
                    "FIELD_VALIDATION_FAILED".to_string(),
                ),
                "case {case:?}: expected the malformed-address refusal, got {status} with {body}"
            );
        }
        // Nothing was written by either refusal: no worker was registered, and the one being
        // updated still carries the address its registration gave it.
        assert_eq!(
            listed_worker_ids(&emulator, &farm_id, &fleet_id).await,
            registered,
            "case {case:?}: expected the refusals to register nothing"
        );
        let (status, worker) = emulator
            .get(&get_worker_path(&farm_id, &fleet_id, &worker_id))
            .await;
        assert_eq!(
            (status, worker.get("hostProperties").cloned()),
            (
                200,
                Some(json!({"ipAddresses": {"ipV4Addresses": ["10.0.0.7"]}}))
            ),
            "case {case:?}: expected the worker's host properties untouched, got {worker}"
        );
    }

    for (case, addresses) in accepted {
        let (status, body) = emulator
            .call(
                "PATCH",
                &get_worker_path(&farm_id, &fleet_id, &worker_id),
                Some(ip_v4(&addresses)),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the address to be accepted, got {status} with {body}"
        );
        let (status, worker) = emulator
            .get(&get_worker_path(&farm_id, &fleet_id, &worker_id))
            .await;
        assert_eq!(
            (
                status,
                worker
                    .get("hostProperties")
                    .and_then(|properties| properties.get("ipAddresses"))
                    .cloned(),
            ),
            (200, Some(json!({"ipV4Addresses": addresses}))),
            "case {case:?}: expected the accepted addresses to be persisted, got {worker}"
        );
    }

    // Put the worker back where the refusal rows found it, so this test leaves the fleet as
    // it described it.
    let (status, body) = emulator
        .call(
            "PATCH",
            &get_worker_path(&farm_id, &fleet_id, &worker_id),
            Some(ip_v4(&["10.0.0.7"])),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "restoring the worker: expected 200, got {status} with {body}"
    );
}

#[tokio::test]
async fn list_workers_reports_the_registrations_of_its_own_fleet() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("listing workers").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "listed", 8).await;
    let other_fleet_id = create_fleet_with_max(&emulator, &farm_id, "elsewhere", 8).await;

    assert!(
        listed_worker_ids(&emulator, &farm_id, &fleet_id)
            .await
            .is_empty(),
        "a fleet with no registration holds no worker"
    );

    // The rows differ along the worker count, so the enumeration is read over an empty fleet,
    // one holding a single worker, and one holding several.
    let mut registered: Vec<String> = Vec::new();
    for index in 0..3 {
        let (status, created) = create_worker(
            &emulator,
            &farm_id,
            &fleet_id,
            json!({"hostProperties": {"hostName": format!("render-{index}")}}),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "registration {index}: expected 200, got {status} with {created}"
        );
        registered.push(string_at(&created, "workerId"));
        let listed = listed_worker_ids(&emulator, &farm_id, &fleet_id).await;
        let mut expected = registered.clone();
        expected.sort();
        let mut seen = listed.clone();
        seen.sort();
        assert_eq!(
            seen, expected,
            "registration {index}: expected every worker registered so far, got {listed:?}"
        );
    }

    // The summary is the worker's own stored state, which `GetWorker` reports for the same
    // worker — including the status a report moves it to.
    let worker_id = registered[0].clone();
    start_worker(&emulator, &farm_id, &fleet_id, &worker_id).await;
    let (status, body) = emulator.get(&list_workers_path(&farm_id, &fleet_id)).await;
    assert_eq!(status, 200, "ListWorkers: expected 200, got {status} with {body}");
    let summary = body
        .get("workers")
        .and_then(Value::as_array)
        .and_then(|workers| {
            workers
                .iter()
                .find(|worker| string_at(worker, "workerId") == worker_id)
                .cloned()
        })
        .unwrap_or_else(|| panic!("expected the started worker in {body}"));
    let (status, read) = emulator
        .get(&get_worker_path(&farm_id, &fleet_id, &worker_id))
        .await;
    assert_eq!(status, 200, "GetWorker: expected 200, got {status} with {read}");
    assert_eq!(
        (
            string_at(&summary, "status"),
            string_at(&summary, "farmId"),
            string_at(&summary, "fleetId"),
            summary.get("hostProperties").cloned(),
            summary.get("createdBy").cloned(),
        ),
        (
            "STARTED".to_string(),
            farm_id.clone(),
            fleet_id.clone(),
            read.get("hostProperties").cloned(),
            read.get("createdBy").cloned(),
        ),
        "expected the summary to report what GetWorker reports, got {summary} beside {read}"
    );

    // A worker belongs to ONE fleet: the other fleet of the same farm reports none of them.
    assert!(
        listed_worker_ids(&emulator, &farm_id, &other_fleet_id)
            .await
            .is_empty(),
        "expected the other fleet of the same farm to hold no worker"
    );

    // Paging walks the same order: one page of one, then the token, until the last page hands
    // back none.
    let ordered = listed_worker_ids(&emulator, &farm_id, &fleet_id).await;
    let mut paged: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut path = format!("{}?maxResults=1", list_workers_path(&farm_id, &fleet_id));
        if let Some(token) = token.as_deref() {
            path.push_str(&format!("&nextToken={token}"));
        }
        let (status, body) = emulator.get(&path).await;
        assert_eq!(
            status, 200,
            "a page of ListWorkers: expected 200, got {status} with {body}"
        );
        let page: Vec<String> = body
            .get("workers")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("expected a workers list in {body}"))
            .iter()
            .map(|worker| string_at(worker, "workerId"))
            .collect();
        assert_eq!(
            page.len(),
            1,
            "a page of ListWorkers: expected one worker per page, got {body}"
        );
        paged.extend(page);
        token = body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        paged, ordered,
        "expected the pages to walk the order the unpaged answer reports"
    );

    // An unheld farm, an unheld fleet and a fleet of another farm each name the level that is
    // missing.
    let other_farm_id = emulator.farm("stranger").await;
    for (case, farm, fleet, resource_type, resource_id) in [
        (
            "an unheld farm",
            crate::farm_queue_job::absent_id("farm", &"a".repeat(32)),
            fleet_id.clone(),
            "farm",
            crate::farm_queue_job::absent_id("farm", &"a".repeat(32)),
        ),
        (
            "an unheld fleet",
            farm_id.clone(),
            crate::farm_queue_job::absent_id("fleet", &"b".repeat(32)),
            "fleet",
            crate::farm_queue_job::absent_id("fleet", &"b".repeat(32)),
        ),
        (
            "a fleet of another farm",
            other_farm_id.clone(),
            fleet_id.clone(),
            "fleet",
            fleet_id.clone(),
        ),
    ] {
        let (status, body) = emulator.get(&list_workers_path(&farm, &fleet)).await;
        assert_eq!(
            (
                status,
                error_code(&body),
                string_at(&body, "resourceType"),
                string_at(&body, "resourceId"),
            ),
            (
                404,
                "ResourceNotFoundException".to_string(),
                resource_type.to_string(),
                resource_id,
            ),
            "case {case:?}: expected a 404 naming what is missing, got {status} with {body}"
        );
    }

    // The capabilities a start report carried are not a member any read of a worker reports,
    // so the summary carries none of them — asserted here so the row above cannot pass by
    // reporting a member the model does not declare.
    assert!(
        summary.get("capabilities").is_none(),
        "expected no capabilities member on a worker summary, got {summary}"
    );
}
