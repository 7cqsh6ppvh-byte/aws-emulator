// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how this service words a request a modelled constraint refused.
//!
//! The rule under test: a value outside a constraint the model declares is refused 400
//! `ValidationException`, and this service states that refusal in ITS own format rather than
//! in the `N validation error(s) detected: …` sentence most AWS services use. It validates a
//! request in two places and each states its own findings:
//!
//! * a value the request carries in its URI — a path label, a query-string parameter — is
//!   checked as a REQUEST PARAMETER, and the refusal counts the findings and then names, for
//!   each, the parameter and what its value failed;
//! * a value the request carries in its BODY is checked against the body's own schema, and
//!   the refusal is that validator's own findings, in the bracketed list it renders them in.
//!
//! The rows span the class rather than one request: both layers, each over several
//! operations; the same member name (`queueId`) bound to the URI by one operation and to the
//! body by another, which is what shows the layer is decided by WHERE the value travelled;
//! the two constraint kinds each layer words (a `@pattern` and a list's `@length` maximum);
//! and a list at each published bound of that maximum and one past it. Every expected
//! expression is the one the model declares, read from the model's own shapes rather than
//! written out here.

use serde_json::{json, Value};

use crate::farm_queue_job::{error_code, string_at, Emulator};
use crate::fleet::create_fleet;
use crate::worker::{create_fleet_with_max, create_worker, started_worker};

/// The `@pattern` the model declares for each resource id this suite sends a malformed value
/// for (`smithy_query(query="shape", shape="FarmId,QueueId,WorkerId")`), and for a worker's
/// host name (`shape="HostName"`).
const FARM_ID_PATTERN: &str = "^farm-[0-9a-f]{32}$";
const QUEUE_ID_PATTERN: &str = "^queue-[0-9a-f]{32}$";
const WORKER_ID_PATTERN: &str = "^worker-[0-9a-f]{32}$";
const HOST_NAME_PATTERN: &str = r"^[a-zA-Z0-9_\.\-]{0,255}$";

/// The modelled `@length` maximum of `BatchGetJobEntity.identifiers`
/// (`smithy_query(query="operation", operation="BatchGetJobEntity")`: `length {min 1, max
/// 10}`).
const MAX_JOB_ENTITY_IDENTIFIERS: usize = 10;

/// The refusal the REQUEST-PARAMETER layer states for one finding about `member`.
fn parameter_refusal(member: &str, pattern: &str) -> String {
    format!("Total 1 validation error found\n {member}\n string does not match regex \"{pattern}\"")
}

/// The refusal the BODY-SCHEMA layer states for one `@pattern` finding.
fn body_pattern_refusal(pattern: &str, input: &str) -> String {
    format!("[ECMA 262 regex \"{pattern}\" does not match input string \"{input}\"]")
}

/// The refusal the BODY-SCHEMA layer states for one list-too-long finding.
fn body_array_refusal(max: usize, elements: usize) -> String {
    format!(
        "[array is too long: must have at most {max} elements but instance has {elements} \
         elements]"
    )
}

/// One row: the call to make, and the finding the layer under test states for it.
struct Row {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// The whole message the refusal is held to.
    message: String,
}

/// Hold one answer to being the 400 `ValidationException` carrying `message`.
fn assert_refused(case: &str, status: u16, body: &Value, message: &str) {
    assert_eq!(
        (status, error_code(body), string_at(body, "message")),
        (400, "ValidationException".to_string(), message.to_string()),
        "case {case:?}: expected this service's own constraint refusal, got {status} with {body}"
    );
}

#[tokio::test]
async fn a_value_the_uri_carries_is_refused_as_a_request_parameter() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("parameters").await;
    let fleet_id = create_fleet(&emulator, &farm_id, "parameters").await;
    let worker_id = started_worker(&emulator, &farm_id, &fleet_id).await;

    // The rows: a query-string parameter and path labels at two depths, over three
    // operations, each with a value that satisfies no part of its declared expression and one
    // that is the right shape with a character the expression excludes.
    let cases: Vec<Row> = vec![
        Row {
            case: "a query-string parameter with upper-case hex",
            method: "GET",
            path: format!(
                "/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{worker_id}/queue-roles\
                 ?queueId=queue-D1D187E0F81A20CA437A938D4FA3EC16"
            ),
            body: None,
            message: parameter_refusal("queueId", QUEUE_ID_PATTERN),
        },
        Row {
            case: "a query-string parameter of the wrong form entirely",
            method: "GET",
            path: format!(
                "/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{worker_id}/queue-roles\
                 ?queueId=not-a-queue"
            ),
            body: None,
            message: parameter_refusal("queueId", QUEUE_ID_PATTERN),
        },
        Row {
            case: "a path label naming the farm",
            method: "GET",
            path: "/2023-10-12/farms/farm-NOTHEX".to_string(),
            body: None,
            message: parameter_refusal("farmId", FARM_ID_PATTERN),
        },
        Row {
            case: "a path label naming the worker",
            method: "PATCH",
            path: format!("/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/worker-1"),
            body: Some(json!({"status": "STOPPED"})),
            message: parameter_refusal("workerId", WORKER_ID_PATTERN),
        },
    ];

    for row in cases {
        let (status, answer) = emulator.call(row.method, &row.path, row.body, None).await;
        assert_refused(row.case, status, &answer, &row.message);
    }
}

#[tokio::test]
async fn a_value_the_body_carries_is_refused_by_the_body_schema() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("body").await;
    let fleet_id = create_fleet_with_max(&emulator, &farm_id, "body", 8).await;
    let worker_id = started_worker(&emulator, &farm_id, &fleet_id).await;
    let (status, created) = create_worker(&emulator, &farm_id, &fleet_id, json!({}), None).await;
    assert_eq!(
        status, 200,
        "the second registration: expected 200, got {status} with {created}"
    );
    let other_worker_id = string_at(&created, "workerId");

    // A list of `count` job-entity identifiers, each naming a job this worker cannot see:
    // what is under test is the LENGTH of the list, which is checked before any identifier is
    // resolved.
    let identifiers = |count: usize| -> Value {
        let entries: Vec<Value> = (0..count)
            .map(|index| {
                json!({"jobDetails": {"jobId": format!("job-{:032x}", index)}})
            })
            .collect();
        json!({"identifiers": entries})
    };
    let batch_path = |worker: &str| {
        format!("/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{worker}/batchGetJobEntity")
    };

    // A list at the published maximum is served; one element past it is refused, and so is a
    // much longer one — the finding states the maximum and the number of elements sent.
    let (status, body) = emulator
        .post(
            &batch_path(&worker_id),
            identifiers(MAX_JOB_ENTITY_IDENTIFIERS),
        )
        .await;
    assert_eq!(
        status, 200,
        "a list at the modelled maximum: expected 200, got {status} with {body}"
    );
    for count in [MAX_JOB_ENTITY_IDENTIFIERS + 1, MAX_JOB_ENTITY_IDENTIFIERS + 7] {
        let case = format!("{count} identifiers");
        let (status, body) = emulator
            .post(&batch_path(&worker_id), identifiers(count))
            .await;
        assert_refused(
            &case,
            status,
            &body,
            &body_array_refusal(MAX_JOB_ENTITY_IDENTIFIERS, count),
        );
    }

    // A `@pattern` broken by a body member is stated by the same layer, in the form that
    // layer words an expression and the input it did not match. The rows differ along where
    // in the body the member sits — nested inside a structure, and at the top level — and the
    // second row is the very member name the other test sends in a URI, so the layer is
    // decided by where the value travelled and not by the member's name.
    let cases: Vec<Row> = vec![
        Row {
            case: "a host name with a space, nested in the body",
            method: "POST",
            path: format!("/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers"),
            body: Some(json!({"hostProperties": {"hostName": "render node 01"}})),
            message: body_pattern_refusal(HOST_NAME_PATTERN, "render node 01"),
        },
        Row {
            case: "a host name with a space, on an update",
            method: "PATCH",
            path: format!(
                "/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{other_worker_id}"
            ),
            body: Some(json!({"hostProperties": {"hostName": "render node 01"}})),
            message: body_pattern_refusal(HOST_NAME_PATTERN, "render node 01"),
        },
        Row {
            case: "a queue id at the top level of the body",
            method: "PUT",
            path: format!("/2023-10-12/farms/{farm_id}/queue-fleet-associations"),
            body: Some(json!({"queueId": "queue-NOTHEX", "fleetId": fleet_id})),
            message: body_pattern_refusal(QUEUE_ID_PATTERN, "queue-NOTHEX"),
        },
    ];

    for row in cases {
        let (status, answer) = emulator.call(row.method, &row.path, row.body, None).await;
        assert_refused(row.case, status, &answer, &row.message);
    }
}
