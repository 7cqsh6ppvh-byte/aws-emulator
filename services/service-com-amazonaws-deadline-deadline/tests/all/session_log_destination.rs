// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the log destination this service reports for a SESSION.
//!
//! The rules under test:
//!
//! * a session's `logConfiguration` always states `parameters`: the member is the log
//!   driver's own parameters (`smithy_query(query="shape", shape="LogConfiguration")`), this
//!   service's driver takes none, and a client reading them gets the empty map rather than an
//!   absent member;
//! * the destination it names is one a client can read: assigning a session OPENS that
//!   session's log stream in the queue's log group, where CloudWatch Logs holds it, exactly as
//!   creating the queue opens the group (`crate::queue_session_log_group`);
//! * a destination the owning service does not hold is reported as the failure a reader of it
//!   would meet: the options name the group and no stream, and `error` carries
//!   `ResourceNotFoundException`. Deleting the group through CloudWatch Logs and creating it
//!   again moves the report both ways, because the question is put to that service on every
//!   read rather than remembered here.
//!
//! The rows span the class: the configuration is read on a fresh session, after the group is
//! deleted, after it is created again, and through the OTHER reader of a session's log
//! destination (`GetSession`) as well as through `UpdateWorkerSchedule`.

use std::time::Duration;

use serde_json::{json, Map, Value};

use service_com_amazonaws_deadline_deadline::state as deadline_state;

use crate::farm_queue_job::{string_at, Emulator};
use crate::fleet::create_fleet;
use crate::get_session_action::template;
use crate::worker::started_worker;

/// How long a test waits for a condition the clock owes before it gives up.
///
/// Generous on purpose: every wait polls for the CONDITION and returns as soon as it holds,
/// so this bounds only a run in which the emulator never gets there.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop waits between looks.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// The Region every request of this suite is signed for.
const REGION: &str = "us-east-1";

/// The CloudWatch Logs operation prefix the `x-amz-target` header names, from that service's
/// own model (`Logs_20140328`).
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// One CloudWatch Logs call through the same router, the way a client makes it: awsJson1_1
/// over `POST /` with the operation in `x-amz-target`.
async fn logs_call(emulator: &Emulator, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header(http::header::HOST, format!("logs.{REGION}.amazonaws.com"))
        .header(http::header::CONTENT_TYPE, "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
        .header(
            http::header::AUTHORIZATION,
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20231012/{REGION}/logs/\
                 aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the log request serializes"),
        ))
        .expect("the test request must build");
    emulator.send(request).await
}

/// [`logs_call`] for a call that must succeed.
async fn logs_ok(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = logs_call(emulator, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} expected 200, got {status} with {answer}"
    );
    answer
}

/// The names of the streams CloudWatch Logs holds in `group`.
async fn stream_names(emulator: &Emulator, case: &str, group: &str) -> Vec<String> {
    let answer = logs_ok(
        emulator,
        case,
        "DescribeLogStreams",
        &json!({"logGroupName": group}),
    )
    .await;
    answer["logStreams"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a logStreams list, got {answer}"))
        .iter()
        .map(|stream| {
            stream["logStreamName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a stream must be named, got {stream}"))
                .to_string()
        })
        .collect()
}

/// One worker of one fleet, on a queue whose work that fleet schedules, with CloudWatch Logs
/// mounted beside this service on the shared engine.
struct Scheduled {
    emulator: Emulator,
    farm_id: String,
    queue_id: String,
    fleet_id: String,
    worker_id: String,
}

impl Scheduled {
    async fn new(name: &str) -> Self {
        let emulator = Emulator::with_cloud_watch_logs();
        let farm_id = emulator.farm(name).await;
        let queue_id = emulator.queue(&farm_id, name).await;
        let fleet_id = create_fleet(&emulator, &farm_id, name).await;
        let worker_id = started_worker(&emulator, &farm_id, &fleet_id).await;
        let scheduled = Self {
            emulator,
            farm_id,
            queue_id,
            fleet_id,
            worker_id,
        };
        let (status, body) = scheduled
            .emulator
            .call(
                "PUT",
                &format!(
                    "/2023-10-12/farms/{}/queue-fleet-associations",
                    scheduled.farm_id
                ),
                Some(json!({"queueId": scheduled.queue_id, "fleetId": scheduled.fleet_id})),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateQueueFleetAssociation: expected 200, got {status} with {body}"
        );
        scheduled
    }

    /// The log group this fixture's queue publishes its sessions' logs to, as the one
    /// derivation every reporting path of this service uses.
    fn log_group(&self) -> String {
        deadline_state::session_log_group_name(&self.farm_id, &self.queue_id)
    }

    /// Create a job of one step with `tasks` tasks under this fixture's queue.
    async fn job(&self, name: &str, tasks: i64) -> String {
        let (status, created) = self
            .emulator
            .post(
                &format!(
                    "/2023-10-12/farms/{}/queues/{}/jobs",
                    self.farm_id, self.queue_id
                ),
                json!({
                    "template": template(name, tasks),
                    "templateType": "JSON",
                    "priority": 50,
                }),
            )
            .await;
        assert_eq!(
            status, 201,
            "CreateJob {name}: expected 201, got {status} with {created}"
        );
        string_at(&created, "jobId")
    }

    /// One `UpdateWorkerSchedule` poll, which must succeed.
    async fn schedule(&self, case: &str) -> Value {
        let (status, response) = self
            .emulator
            .call(
                "PATCH",
                &format!(
                    "/2023-10-12/farms/{}/fleets/{}/workers/{}/schedule",
                    self.farm_id, self.fleet_id, self.worker_id
                ),
                Some(json!({})),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected UpdateWorkerSchedule to answer 200, got {status} with \
             {response}"
        );
        response
    }

    /// Poll the schedule until it assigns a session, and answer `(sessionId, session)`.
    ///
    /// The job's creation and its first assignment are owed by the clock, so this waits for
    /// the CONDITION — a session in the answer — and never for a fixed time.
    async fn assigned_session(&self, case: &str) -> (String, Value) {
        let deadline = ::std::time::Instant::now() + CONDITION_DEADLINE;
        loop {
            let response = self.schedule(case).await;
            if let Some(assigned) = response
                .get("assignedSessions")
                .and_then(Value::as_object)
                .and_then(|sessions| sessions.iter().next())
                .map(|(id, session)| (id.clone(), session.clone()))
            {
                return assigned;
            }
            assert!(
                ::std::time::Instant::now() < deadline,
                "case {case:?}: no session was assigned before the deadline"
            );
            ::tokio::time::sleep(POLL_PAUSE).await;
        }
    }

    /// The `logConfiguration` of the session the next poll reports for `session_id`.
    async fn reported_log_configuration(&self, case: &str, session_id: &str) -> Value {
        let response = self.schedule(case).await;
        response
            .get("assignedSessions")
            .and_then(|sessions| sessions.get(session_id))
            .and_then(|session| session.get("logConfiguration"))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected {session_id}'s log configuration in {response}")
            })
    }
}

#[tokio::test]
async fn a_session_reports_the_destination_cloud_watch_logs_holds_for_it() {
    let scheduled = Scheduled::new("session-logs").await;
    let job_id = scheduled.job("session-logs", 1).await;
    let group = scheduled.log_group();
    let (session_id, session) = scheduled.assigned_session("assigned").await;
    assert_eq!(
        string_at(&session, "jobId"),
        job_id,
        "expected the session to name the job it runs, got {session}"
    );

    // The destination the configuration names is one a client can read: the group the queue
    // opened, and the stream this session's assignment opened in it.
    assert_eq!(
        stream_names(&scheduled.emulator, "assigned", &group).await,
        vec![session_id.clone()],
        "expected the session's own log stream in {group}"
    );

    // The rows: the configuration as it stands, then with the destination taken away, then
    // with it put back — each read through the poll that reports it.
    let served = json!({
        "logDriver": "awslogs",
        "options": {"logGroupName": group, "logStreamName": session_id},
        "parameters": {},
    });
    assert_eq!(
        scheduled
            .reported_log_configuration("the destination is there", &session_id)
            .await,
        served,
        "expected the session's log configuration to name the group and its own stream, with \
         the empty parameters map AWS always sends"
    );

    // The same destination through the OTHER reader of it, which reports the session itself.
    let (status, read_back) = scheduled
        .emulator
        .get(&format!(
            "/2023-10-12/farms/{}/queues/{}/jobs/{job_id}/sessions/{session_id}",
            scheduled.farm_id, scheduled.queue_id
        ))
        .await;
    assert_eq!(
        status, 200,
        "GetSession: expected 200, got {status} with {read_back}"
    );
    assert_eq!(
        read_back.get("log").cloned(),
        Some(served.clone()),
        "expected GetSession to report the same destination, got {read_back}"
    );

    // A group a client deletes is reported as the failure a reader of it meets: the options
    // name the group and no stream, because no stream can be opened in a group that is not
    // there.
    logs_ok(
        &scheduled.emulator,
        "the destination is gone",
        "DeleteLogGroup",
        &json!({"logGroupName": group}),
    )
    .await;
    let missing = json!({
        "logDriver": "awslogs",
        "options": {"logGroupName": group},
        "parameters": {},
        "error": "ResourceNotFoundException",
    });
    assert_eq!(
        scheduled
            .reported_log_configuration("the destination is gone", &session_id)
            .await,
        missing,
        "expected the missing destination to be reported as its error"
    );

    // Created again, the destination is reported as it was — and the session's stream is
    // opened in the new group, so the report stays one a client can act on.
    logs_ok(
        &scheduled.emulator,
        "the destination is back",
        "CreateLogGroup",
        &json!({"logGroupName": group}),
    )
    .await;
    assert_eq!(
        scheduled
            .reported_log_configuration("the destination is back", &session_id)
            .await,
        served,
        "expected the restored destination to be reported as it was"
    );
    assert_eq!(
        stream_names(&scheduled.emulator, "the destination is back", &group).await,
        vec![session_id.clone()],
        "expected the session's stream to be opened again in the restored group"
    );
}

#[tokio::test]
async fn every_session_of_a_queue_gets_its_own_stream_in_the_queues_group() {
    let scheduled = Scheduled::new("streams").await;
    // Two jobs, so the worker is handed one session after another and each names a stream of
    // its own in the one group the queue publishes to.
    scheduled.job("first", 1).await;
    scheduled.job("second", 1).await;
    let group = scheduled.log_group();

    let mut sessions: Vec<String> = Vec::new();
    for case in ["the first session", "the second session"] {
        let (session_id, session) = scheduled.assigned_session(case).await;
        if !sessions.contains(&session_id) {
            sessions.push(session_id.clone());
        }
        assert_eq!(
            session
                .get("logConfiguration")
                .and_then(|log| log.get("options"))
                .and_then(|options| options.get("logStreamName"))
                .and_then(Value::as_str),
            Some(session_id.as_str()),
            "case {case:?}: expected the session's own stream in its configuration, got {session}"
        );
        assert_eq!(
            session
                .get("logConfiguration")
                .and_then(|log| log.get("parameters"))
                .cloned(),
            Some(Value::Object(Map::new())),
            "case {case:?}: expected the empty parameters map, got {session}"
        );
        // Finish the session's work so the next poll can hand out another one.
        let actions: Vec<String> = session
            .get("sessionActions")
            .and_then(Value::as_array)
            .map(|held| {
                held.iter()
                    .map(|action| string_at(action, "sessionActionId"))
                    .collect()
            })
            .unwrap_or_default();
        let mut reported = Map::new();
        for action in actions {
            reported.insert(
                action,
                json!({"completedStatus": "SUCCEEDED", "startedAt": "2026-01-01T00:00:00Z", "endedAt": "2026-01-01T00:01:00Z"}),
            );
        }
        if !reported.is_empty() {
            let (status, body) = scheduled
                .emulator
                .call(
                    "PATCH",
                    &format!(
                        "/2023-10-12/farms/{}/fleets/{}/workers/{}/schedule",
                        scheduled.farm_id, scheduled.fleet_id, scheduled.worker_id
                    ),
                    Some(json!({"updatedSessionActions": Value::Object(reported)})),
                    None,
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the report to be accepted, got {status} with {body}"
            );
        }
    }

    let held = stream_names(&scheduled.emulator, "every session", &group).await;
    for session_id in &sessions {
        assert!(
            held.contains(session_id),
            "expected {group} to hold a stream for {session_id}, got {held:?}"
        );
    }
}
