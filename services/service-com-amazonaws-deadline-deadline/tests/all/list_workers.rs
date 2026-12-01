// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListWorkers`.
//!
//! The rules under test:
//!
//! * `ListWorkers` reports the workers registered with the fleet in its path and nothing
//!   else, each summary carrying exactly what the stored worker carries — the same values
//!   `GetWorker` reports for every member the two shapes share;
//! * paging hands back every worker exactly once in at most `maxResults` per page and
//!   stops handing back a token at the end, in one stable order; an unknown token and a
//!   `maxResults` outside its modeled range are both a 400 `ValidationException`;
//! * a worker hangs off its fleet and a fleet off its farm, so listing under a farm or a
//!   fleet this emulator does not hold at that level is a 404 `ResourceNotFoundException`
//!   naming the level that is missing, and a fleet with no workers lists none;
//! * listing is a read: a second call answers the same, and `GetWorker` after it is
//!   unchanged.
//!
//! The harness (`Emulator`) and the fleet and worker helpers are the ones the `fleet` and
//! `worker` suites drive the service with, so these tests go through routing,
//! deserialization, constraint validation, the handler and serialization, exactly as the
//! router does in production.

use serde_json::{json, Value};

use crate::farm_queue_job::{absent_id, error_code, is_resource_id, string_at, Emulator};
use crate::fleet::create_fleet;
use crate::update_worker::capabilities;
use crate::worker::{
    create_fleet_with_max, create_worker, create_worker_path, expected_worker_log, get_worker_path,
};

/// Modeled `@range` bounds of `MaxResults`, the target of `maxResults` (`range 1..100`,
/// default 100), from `smithy_query(query="operation", operation="ListWorkers")`.
const MIN_MAX_RESULTS: i64 = 1;
const MAX_MAX_RESULTS: i64 = 100;

/// Collection path of the worker resource, from
/// `smithy_query(query="operation", operation="ListWorkers")`:
/// `GET /2023-10-12/farms/{farmId}/fleets/{fleetId}/workers` — the same path `CreateWorker`
/// posts to, which is why the `worker` suite's helper is what builds it.
fn list_workers_path(farm_id: &str, fleet_id: &str) -> String {
    create_worker_path(farm_id, fleet_id)
}

/// Register a worker under `fleet_id` carrying `body` and return its id.
async fn register(emulator: &Emulator, farm_id: &str, fleet_id: &str, body: Value) -> String {
    let (status, created) = create_worker(emulator, farm_id, fleet_id, body, None).await;
    assert_eq!(
        status, 200,
        "CreateWorker: expected 200, got {status} with {created}"
    );
    string_at(&created, "workerId")
}

/// Report `status` for one worker through `UpdateWorker`, a `PATCH` on the worker's own
/// path (`smithy_query(query="operation", operation="UpdateWorker")`). The report carries
/// the capabilities a start report has to carry, which the `update_worker` suite owns.
async fn report_status(
    emulator: &Emulator,
    farm_id: &str,
    fleet_id: &str,
    worker_id: &str,
    status: &str,
) {
    let (code, answer) = emulator
        .call(
            "PATCH",
            &get_worker_path(farm_id, fleet_id, worker_id),
            Some(json!({"status": status, "capabilities": capabilities(8.0)})),
            None,
        )
        .await;
    assert_eq!(
        code, 200,
        "UpdateWorker {worker_id} to {status}: expected 200, got {code} with {answer}"
    );
}

/// The `workers` array of a successful `ListWorkers` answer.
fn workers_of(case: &str, body: &Value) -> Vec<Value> {
    body["workers"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a workers list in {body}"))
        .clone()
}

/// Every member a `WorkerSummary` carries, from
/// `smithy_query(query="shape", shape="WorkerSummary")`, as a comparable value. `GetWorker`
/// answers with the same ten members, so this is also what a summary is compared against.
/// An absent optional member is `Value::Null` here.
fn summary_members(item: &Value) -> Vec<(&'static str, Value)> {
    [
        "farmId",
        "fleetId",
        "workerId",
        "hostProperties",
        "status",
        "log",
        "createdAt",
        "createdBy",
        "updatedAt",
        "updatedBy",
    ]
    .into_iter()
    .map(|member| (member, item.get(member).cloned().unwrap_or(Value::Null)))
    .collect()
}

/// Walk every page of `ListWorkers` for `fleet_id` at `max_results` and return the ids in
/// the order they were handed back.
async fn page_all(
    emulator: &Emulator,
    case: &str,
    farm_id: &str,
    fleet_id: &str,
    max_results: i64,
) -> Vec<String> {
    let mut seen = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let query = match &token {
            Some(token) => format!("?maxResults={max_results}&nextToken={token}"),
            None => format!("?maxResults={max_results}"),
        };
        let (status, body) = emulator
            .get(&format!("{}{query}", list_workers_path(farm_id, fleet_id)))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListWorkers to answer 200, got {status} with {body}"
        );
        let page = workers_of(case, &body);
        assert!(
            page.len() as i64 <= max_results,
            "case {case:?}: expected at most {max_results} workers on a page, got {}",
            page.len()
        );
        for item in &page {
            seen.push(string_at(item, "workerId"));
        }
        pages += 1;
        assert!(
            pages <= seen.len() + 2,
            "case {case:?}: paging did not terminate after {pages} pages"
        );
        match body.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    seen
}

#[tokio::test]
async fn list_workers_reports_every_stored_member_of_each_worker() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("listing workers").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "listed", 8).await;

    // The rule: each summary carries what the fleet's stored worker carries. The rows
    // differ along the host properties the registration carried — none at all, a host name
    // only, one address family, both families with the host name at its published length
    // bound — and along the statuses reported for the worker, which walk every value of
    // `UpdatedWorkerStatus` (`smithy_query(query="shape", shape="UpdatedWorkerStatus")`:
    // STARTED, STOPPING, STOPPED) in the order a worker may report them, leaving the last
    // of each walk as the status the summary must carry; a worker nothing reported on
    // carries the registration's own CREATED.
    let longest_host_name = "w".repeat(255);
    let cases: Vec<(&str, Value, &[&str])> = vec![
        ("no host properties, never reported on", json!({}), &[]),
        (
            "a host name only, reported STARTED",
            json!({"hostProperties": {"hostName": "render-21"}}),
            &["STARTED"],
        ),
        (
            "one IPv4 address, reported up to STOPPING",
            json!({"hostProperties": {"ipAddresses": {"ipV4Addresses": ["10.0.0.21"]}}}),
            &["STARTED", "STOPPING"],
        ),
        (
            "both address families and the longest host name, reported down to STOPPED",
            json!({
                "hostProperties": {
                    "hostName": longest_host_name.clone(),
                    "ipAddresses": {
                        "ipV4Addresses": ["10.0.0.22", "192.168.1.200"],
                        "ipV6Addresses": ["2001:0DB8:0000:0000:0000:0000:0000:0001"],
                    },
                },
                "tags": {"team": "lighting"},
            }),
            &["STARTED", "STOPPING", "STOPPED"],
        ),
    ];

    let mut registered: Vec<(&str, String, &str)> = Vec::new();
    for (case, request, reports) in &cases {
        let worker_id = register(&emulator, &farm_id, &fleet_id, request.clone()).await;
        for status in *reports {
            report_status(&emulator, &farm_id, &fleet_id, &worker_id, status).await;
        }
        registered.push((case, worker_id, reports.last().copied().unwrap_or("CREATED")));
    }

    let (status, listed) = emulator.get(&list_workers_path(&farm_id, &fleet_id)).await;
    assert_eq!(
        status, 200,
        "expected ListWorkers to answer 200, got {status} with {listed}"
    );
    let items = workers_of("every stored worker", &listed);
    assert_eq!(
        items.len(),
        registered.len(),
        "expected every registered worker on the default page, got {listed}"
    );
    assert!(
        listed.get("nextToken").is_none(),
        "expected no nextToken once the list is exhausted, got {listed}"
    );

    for ((case, worker_id, expected_status), request) in
        registered.iter().zip(cases.iter().map(|(_, body, _)| body))
    {
        let item = items
            .iter()
            .find(|item| string_at(item, "workerId") == *worker_id)
            .unwrap_or_else(|| panic!("case {case:?}: expected {worker_id} in {listed}"));
        assert!(
            is_resource_id(worker_id, "worker"),
            "case {case:?}: expected a ^worker-[0-9a-f]{{32}}$ id, got {worker_id:?}"
        );
        assert_eq!(
            (
                string_at(item, "farmId"),
                string_at(item, "fleetId"),
                string_at(item, "status"),
            ),
            (
                farm_id.clone(),
                fleet_id.clone(),
                (*expected_status).to_string(),
            ),
            "case {case:?}: expected the stored values on the summary, got {item}"
        );

        // The host properties come back as registered, with the EC2 members of a host
        // nothing launched left out rather than invented.
        let sent = request.get("hostProperties");
        let read = item.get("hostProperties");
        match sent {
            None => assert!(
                read.is_none(),
                "case {case:?}: expected no hostProperties for a worker registered without any, got {item}"
            ),
            Some(sent) => assert_eq!(
                (
                    read.and_then(|read| read.get("hostName")),
                    read.and_then(|read| read.get("ipAddresses")),
                    read.and_then(|read| read.get("ec2InstanceArn")),
                    read.and_then(|read| read.get("ec2InstanceType")),
                ),
                (sent.get("hostName"), sent.get("ipAddresses"), None, None),
                "case {case:?}: expected the registered host properties, got {item}"
            ),
        }

        assert!(
            // Modelled `@timestampFormat("date-time")`: an RFC 3339 string, never the
            // protocol-default epoch number (`date_time_wire_form` owns that rule).
            item.get("createdAt").and_then(Value::as_str).is_some(),
            "case {case:?}: expected createdAt as an RFC 3339 string, got {item}"
        );
        assert!(
            !string_at(item, "createdBy").is_empty(),
            "case {case:?}: expected a createdBy principal, got {item}"
        );
        assert_eq!(
            item.get("log"),
            Some(&expected_worker_log(&farm_id, &fleet_id, worker_id)),
            "case {case:?}: expected the worker's own log destination on the summary, got {item}"
        );
        // A worker nothing has reported on carries no update; one a report moved carries
        // both members of that update.
        let updated = (item.get("updatedAt").is_some(), item.get("updatedBy").is_some());
        let expect_updated = *expected_status != "CREATED";
        assert_eq!(
            updated,
            (expect_updated, expect_updated),
            "case {case:?}: expected updatedAt/updatedBy present only after a report, got {item}"
        );

        // A summary is the stored worker, so every member it shares with `GetWorker`
        // agrees.
        let (status, got) = emulator
            .get(&get_worker_path(&farm_id, &fleet_id, worker_id))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetWorker to answer 200, got {status} with {got}"
        );
        assert_eq!(
            summary_members(item),
            summary_members(&got),
            "case {case:?}: expected the summary to agree with GetWorker, got {item} against {got}"
        );
    }

    // A read does not change what the next reader sees.
    let (_, again) = emulator.get(&list_workers_path(&farm_id, &fleet_id)).await;
    assert_eq!(
        again, listed,
        "a second ListWorkers answered differently, got {again}"
    );
}

#[tokio::test]
async fn list_workers_pages_over_every_worker_exactly_once() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("paging workers").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "paged", 16).await;

    let mut created: Vec<String> = Vec::new();
    for index in 0..7 {
        created.push(
            register(
                &emulator,
                &farm_id,
                &fleet_id,
                json!({"hostProperties": {"hostName": format!("page-{index}")}}),
            )
            .await,
        );
    }
    let mut want = created.clone();
    want.sort();

    // The rule: paging returns every worker exactly once, in at most `maxResults` per page,
    // and stops handing back a token at the end. The rows are page sizes that divide the
    // set evenly, unevenly and exceed it, plus both published bounds of `maxResults`.
    for max_results in [MIN_MAX_RESULTS, 2, 3, 7, 50, MAX_MAX_RESULTS] {
        let case = format!("maxResults {max_results}");
        let seen = page_all(&emulator, &case, &farm_id, &fleet_id, max_results).await;
        let mut sorted = seen.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(
            sorted, want,
            "case {case:?}: expected every worker exactly once, got {seen:?}"
        );
        // Paging order is stable, so the same walk at the same page size repeats itself.
        let again = page_all(&emulator, &case, &farm_id, &fleet_id, max_results).await;
        assert_eq!(
            again, seen,
            "case {case:?}: expected a stable paging order, got {again:?} after {seen:?}"
        );
    }

    // Every page size walks the set in one order: the order the default page reports.
    let (_, listed) = emulator.get(&list_workers_path(&farm_id, &fleet_id)).await;
    let default_order: Vec<String> = workers_of("default page", &listed)
        .iter()
        .map(|item| string_at(item, "workerId"))
        .collect();
    for max_results in [MIN_MAX_RESULTS, 3, MAX_MAX_RESULTS] {
        let case = format!("order at maxResults {max_results}");
        let seen = page_all(&emulator, &case, &farm_id, &fleet_id, max_results).await;
        assert_eq!(
            seen, default_order,
            "case {case:?}: expected the same order as the unpaged list {default_order:?}, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn a_bad_paging_argument_is_refused() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("bounded paging").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "bounded", 4).await;
    register(&emulator, &farm_id, &fleet_id, json!({})).await;

    // The rule: `maxResults` stays inside its modeled range, so a value outside it is a
    // 400 ValidationException rather than a page. The values AT the published bounds are
    // walked by the paging table above.
    let cases: Vec<(&str, i64)> = vec![
        ("one below the modeled minimum", MIN_MAX_RESULTS - 1),
        ("one above the modeled maximum", MAX_MAX_RESULTS + 1),
    ];
    for (case, max_results) in &cases {
        let (status, body) = emulator
            .get(&format!(
                "{}?maxResults={max_results}",
                list_workers_path(&farm_id, &fleet_id)
            ))
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "ValidationException".to_string()),
            "case {case:?}: expected ListWorkers to answer a 400 ValidationException, got {status} with {body}"
        );
    }

    // An unknown token is a client error, not an empty page.
    let unknown = absent_id("worker", "00000000000000000000000000000041");
    let (status, body) = emulator
        .get(&format!(
            "{}?nextToken={unknown}",
            list_workers_path(&farm_id, &fleet_id)
        ))
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (400, "ValidationException".to_string()),
        "unknown nextToken: expected a 400 ValidationException, got {status} with {body}"
    );
}

#[tokio::test]
async fn list_workers_reports_only_the_workers_of_its_own_fleet() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("owner").await;
    let other_farm_id = emulator.farm("stranger").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "owned", 8).await;
    let sibling_fleet_id = create_fleet(&emulator, &farm_id, "sibling").await;
    let other_fleet_id = create_fleet_with_max(&emulator, &other_farm_id, "elsewhere", 8).await;

    let mut owned = vec![
        register(&emulator, &farm_id, &fleet_id, json!({})).await,
        register(
            &emulator,
            &farm_id,
            &fleet_id,
            json!({"hostProperties": {"hostName": "owned-two"}}),
        )
        .await,
    ];
    owned.sort();
    let elsewhere = vec![register(&emulator, &other_farm_id, &other_fleet_id, json!({})).await];

    // The rule: a worker hangs off its fleet, so a list reports that fleet's workers and no
    // other fleet's — a fleet holding none lists none.
    let cases: Vec<(&str, &String, &String, Vec<String>)> = vec![
        ("the fleet holding two workers", &farm_id, &fleet_id, owned),
        (
            "a sibling fleet of the same farm holding none",
            &farm_id,
            &sibling_fleet_id,
            Vec::new(),
        ),
        (
            "a fleet of another farm",
            &other_farm_id,
            &other_fleet_id,
            elsewhere,
        ),
    ];
    for (case, farm, fleet, expected) in &cases {
        let (status, body) = emulator.get(&list_workers_path(farm, fleet)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListWorkers to answer 200, got {status} with {body}"
        );
        let mut listed: Vec<String> = workers_of(case, &body)
            .iter()
            .map(|item| string_at(item, "workerId"))
            .collect();
        listed.sort();
        let mut want = expected.clone();
        want.sort();
        assert_eq!(
            listed, want,
            "case {case:?}: expected exactly this fleet's workers {want:?}, got {listed:?}"
        );
        assert!(
            body.get("nextToken").is_none(),
            "case {case:?}: expected no nextToken on a complete page, got {body}"
        );
    }

    // A fleet is reached only through its own farm, so a list naming a parent this emulator
    // does not hold at that level is a 404 naming the level that is missing.
    let absent_farm = absent_id("farm", "00000000000000000000000000000042");
    let absent_fleet = absent_id("fleet", "00000000000000000000000000000043");
    let not_found_cases: Vec<(&str, String, String, &str, String)> = vec![
        (
            "an unheld farm",
            absent_farm.clone(),
            fleet_id.clone(),
            "farm",
            absent_farm.clone(),
        ),
        (
            "an unheld fleet",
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
    for (case, farm, fleet, resource_type, resource_id) in not_found_cases {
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
                resource_id.clone(),
            ),
            "case {case:?}: expected ListWorkers to answer a 404 naming what is missing, got {status} with {body}"
        );
    }
}
