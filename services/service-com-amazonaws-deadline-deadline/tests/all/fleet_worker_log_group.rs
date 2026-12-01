// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the CloudWatch Logs log group a FLEET's workers write their own
//! agent logs to.
//!
//! The rule under test: this service OWNS the log destination it advertises for a worker,
//! so creating a fleet creates that destination — the log group
//! `/aws/deadline/<farmId>/<fleetId>` — in CloudWatch Logs, and every read of a worker
//! reports that group with a stream named for the worker itself. A destination a service
//! reports and the owning service does not hold is two answers contradicting each other:
//! a worker agent handed a name nothing answers for gets `ResourceNotFoundException` at
//! the first step of the documented path.
//!
//! The tables below drive that rule over a SET of inputs rather than one request: the
//! number of fleets under one farm and the number of farms holding them, a fleet created
//! twice under one `clientToken` (one fleet, so one group), the reads a caller takes the
//! destination from, and the batch sizes a client then writes a worker's logs under. Every
//! log group is read back through CloudWatch Logs' OWN API — this suite mounts that
//! service beside this one on the shared engine and writes nothing into its store by hand.

use serde_json::{json, Value};

use service_com_amazonaws_deadline_deadline::state as deadline_state;

use crate::farm_queue_job::{string_at, Emulator};
use crate::fleet::{create_fleet_path, customer_managed, get_fleet_path, ROLE_ARN};
use crate::queue_session_log_group::{
    group_names, logs_ok, now_ms, only_group, DEADLINE_LOG_GROUP_PREFIX,
};
use crate::update_worker::capabilities;
use crate::worker::{create_worker, create_worker_path, expected_worker_log, get_worker_path};

/// Assert that the group the workers of the fleet `fleet_id` of the farm `farm_id` publish
/// to is the one CloudWatch Logs holds, and report its name.
async fn assert_fleet_group(
    emulator: &Emulator,
    case: &str,
    farm_id: &str,
    fleet_id: &str,
) -> String {
    // Both readings of the name: the form Deadline Cloud publishes for a fleet's workers,
    // and the one function every reporting path of this service derives it from (a
    // worker's `log.options.logGroupName`).
    let expected = format!("/aws/deadline/{farm_id}/{fleet_id}");
    assert_eq!(
        deadline_state::worker_log_group_name(farm_id, fleet_id),
        expected,
        "case {case:?}: the name this service advertises must be the published form"
    );

    let group = only_group(emulator, case, &expected).await;
    assert_eq!(
        group["logGroupName"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected the fleet's own log group, got {group}"
    );
    assert!(
        group["creationTime"].as_i64().unwrap_or_default() > 0,
        "case {case:?}: expected a creation instant on the group, got {group}"
    );
    expected
}

/// Create a fleet under `farm_id` carrying `token` as its `clientToken`, and report the
/// `fleetId` the service answers with.
async fn fleet_with_token(
    emulator: &Emulator,
    case: &str,
    farm_id: &str,
    token: Option<&str>,
) -> String {
    let (status, body) = emulator
        .call(
            "POST",
            &create_fleet_path(farm_id),
            Some(json!({
                "displayName": "logged",
                "roleArn": ROLE_ARN,
                "minWorkerCount": 0,
                "maxWorkerCount": 4,
                "configuration": customer_managed("LINUX", "x86_64", json!({})),
            })),
            token,
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateFleet expected 200, got {status} with {body}"
    );
    string_at(&body, "fleetId")
}

/// Every fleet created gets its OWN worker log group, whatever shape the farm/fleet tree it
/// was created in has — and nothing else is created under the prefix.
#[tokio::test]
async fn creating_a_fleet_opens_its_worker_log_group() {
    // Rows differ along how many farms hold fleets and how many fleets each farm holds,
    // which is what the group's name is keyed by (one group per farm/fleet PAIR).
    let cases: [(&str, &[usize]); 4] = [
        ("one farm, one fleet", &[1]),
        ("one farm, three fleets", &[3]),
        ("two farms, one fleet each", &[1, 1]),
        ("three farms, uneven fleet counts", &[2, 1, 3]),
    ];

    for (case, fleets_per_farm) in cases {
        let emulator = Emulator::with_cloud_watch_logs();
        assert!(
            group_names(&emulator, case, DEADLINE_LOG_GROUP_PREFIX)
                .await
                .is_empty(),
            "case {case:?}: a fresh emulator holds no worker log group"
        );

        let mut expected: Vec<String> = Vec::new();
        for (farm_index, count) in fleets_per_farm.iter().enumerate() {
            let farm_id = emulator.farm(&format!("farm-{farm_index}")).await;
            for _ in 0..*count {
                let fleet_id = fleet_with_token(&emulator, case, &farm_id, None).await;
                expected.push(assert_fleet_group(&emulator, case, &farm_id, &fleet_id).await);
            }
        }

        let mut held = group_names(&emulator, case, DEADLINE_LOG_GROUP_PREFIX).await;
        held.sort();
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected one group per created fleet and no other"
        );
    }
}

/// A retry of one create under the same `clientToken` answers with the fleet the first call
/// made, so the account holds ONE group for it; a second, distinct fleet gets its own.
#[tokio::test]
async fn an_idempotent_fleet_retry_opens_no_second_group() {
    // Rows differ along the token's text, which is all that distinguishes one retried
    // create from another.
    for case in ["fleet-token-a", "a-much-longer-idempotency-token-0002"] {
        let emulator = Emulator::with_cloud_watch_logs();
        let farm_id = emulator.farm("retry-farm").await;

        let first = fleet_with_token(&emulator, case, &farm_id, Some(case)).await;
        let second = fleet_with_token(&emulator, case, &farm_id, Some(case)).await;
        assert_eq!(
            second, first,
            "case {case:?}: a retry under one token answers with the first fleet"
        );

        let group = assert_fleet_group(&emulator, case, &farm_id, &first).await;
        let other_id = fleet_with_token(&emulator, case, &farm_id, None).await;
        let other = assert_fleet_group(&emulator, case, &farm_id, &other_id).await;
        assert_ne!(
            other, group,
            "case {case:?}: a second fleet's workers publish to a group of its own"
        );

        let mut held = group_names(&emulator, case, DEADLINE_LOG_GROUP_PREFIX).await;
        held.sort();
        let mut expected = vec![group, other];
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected exactly the two fleets' groups"
        );
    }
}

/// Every read of a worker names the same destination — the group of its fleet and a stream
/// of its own — and that destination serves the documented client path for its logs.
#[tokio::test]
async fn every_read_of_a_worker_names_the_group_its_fleet_opened() {
    // Rows differ along how many events the worker's agent writes into its stream, which is
    // what a reader of a worker's logs varies.
    let cases: [(&str, &[&str]); 3] = [
        ("one event", &["worker agent starting"]),
        (
            "several events",
            &["starting", "joined the fleet", "waiting for work"],
        ),
        (
            "a structured event",
            &["{\"level\":\"INFO\",\"message\":\"idle\"}"],
        ),
    ];

    for (case, messages) in cases {
        let emulator = Emulator::with_cloud_watch_logs();
        let farm_id = emulator.farm("worker-log-farm").await;
        let fleet_id = fleet_with_token(&emulator, case, &farm_id, None).await;
        let group = assert_fleet_group(&emulator, case, &farm_id, &fleet_id).await;

        let (status, created) = create_worker(&emulator, &farm_id, &fleet_id, json!({}), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateWorker expected 200, got {status} with {created}"
        );
        let worker_id = string_at(&created, "workerId");
        let want = expected_worker_log(&farm_id, &fleet_id, &worker_id);

        // The destination the worker is handed is the same one from the read of one worker,
        // the listing of the fleet's workers, and the answer to the worker's own report.
        let (status, got) = emulator
            .get(&get_worker_path(&farm_id, &fleet_id, &worker_id))
            .await;
        assert_eq!(
            (status, got.get("log")),
            (200, Some(&want)),
            "case {case:?}: expected GetWorker to name the fleet's group, got {got}"
        );

        let (status, listed) = emulator
            .get(&create_worker_path(&farm_id, &fleet_id))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListWorkers expected 200, got {status} with {listed}"
        );
        assert_eq!(
            listed["workers"][0].get("log"),
            Some(&want),
            "case {case:?}: expected ListWorkers to name the fleet's group, got {listed}"
        );

        let (status, reported) = emulator
            .call(
                "PATCH",
                &get_worker_path(&farm_id, &fleet_id, &worker_id),
                // The capabilities a start report has to carry, from the `update_worker`
                // suite that owns that rule.
                Some(json!({"status": "STARTED", "capabilities": capabilities(8.0)})),
                None,
            )
            .await;
        assert_eq!(
            (status, reported.get("log")),
            (200, Some(&want)),
            "case {case:?}: expected UpdateWorker to tell the worker where to log, got {reported}"
        );

        // The group this service advertises serves the client path for those logs: create
        // the stream the destination names, write the agent's events, read them back.
        let stream = want["options"]["logStreamName"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the destination must name a stream"))
            .to_string();
        assert_eq!(
            stream, worker_id,
            "case {case:?}: expected the stream to be named for the worker"
        );
        logs_ok(
            &emulator,
            case,
            "CreateLogStream",
            &json!({"logGroupName": group, "logStreamName": stream}),
        )
        .await;
        let base = now_ms();
        let events: Vec<Value> = messages
            .iter()
            .enumerate()
            .map(|(index, message)| {
                json!({"timestamp": base + i64::try_from(index).unwrap_or_default(), "message": message})
            })
            .collect();
        logs_ok(
            &emulator,
            case,
            "PutLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": stream,
                "logEvents": events,
            }),
        )
        .await;
        let page = logs_ok(
            &emulator,
            case,
            "GetLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": stream,
                "startFromHead": true,
            }),
        )
        .await;
        let read: Vec<String> = page["events"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected an events list, got {page}"))
            .iter()
            .map(|event| event["message"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            read,
            messages
                .iter()
                .map(|message| (*message).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected the written worker logs back from {group}, got {page}"
        );

        // The fleet's own read is untouched by any of it: the group is CloudWatch Logs'
        // record, not a member of the fleet.
        let (status, fleet) = emulator.get(&get_fleet_path(&farm_id, &fleet_id)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetFleet expected 200, got {status} with {fleet}"
        );
    }
}
