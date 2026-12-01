// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the CloudWatch Logs log group a QUEUE's sessions write their
//! logs to.
//!
//! The rule under test: this service OWNS the log destination it advertises for a queue's
//! sessions, so creating a queue creates that destination — the log group
//! `/aws/deadline/<farmId>/<queueId>` — in CloudWatch Logs, where the client path for a
//! job's logs runs (describe the group, create a stream in it, write and read events).
//! A destination a service reports and the owning service does not hold is two answers
//! contradicting each other: this service already names that group as a job's
//! `jobDetails.logGroupName` (`BatchGetJobEntity`) and as a session's
//! `logConfiguration.options.logGroupName` (`UpdateWorkerSchedule`), and a reader of a
//! name nothing answers for gets `ResourceNotFoundException` at the first step.
//!
//! So the tables below drive that rule over a SET of inputs rather than one request: the
//! number of queues under one farm, the number of farms holding them, a queue created
//! twice under one `clientToken` (one queue, so one group), and the stream names and
//! batch sizes a client then writes its session logs under. Every log group is read back
//! through CloudWatch Logs' OWN API — this suite mounts that service beside this one on
//! the shared engine and writes nothing into its store by hand — and every expected name
//! is checked both against the literal `/aws/deadline/<farmId>/<queueId>` form and
//! against the one function both of this service's reporting paths derive it from.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use service_com_amazonaws_deadline_deadline::state as deadline_state;

use crate::farm_queue_job::{id_of, Emulator};

/// The Region every request of this suite is signed for, which is therefore the Region the
/// log group ARNs it reads back carry.
const REGION: &str = "us-east-1";

/// The CloudWatch Logs operation prefix the `x-amz-target` header names, from that
/// service's own model (`Logs_20140328`).
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The prefix every queue's session log group is named under.
pub(crate) const DEADLINE_LOG_GROUP_PREFIX: &str = "/aws/deadline/";

/// One CloudWatch Logs call through the same router, the way a client makes it: awsJson1_1
/// over `POST /` with the operation in `x-amz-target`, routed by the `logs` signing name
/// in the SigV4 credential scope.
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
pub(crate) async fn logs_ok(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = logs_call(emulator, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} expected 200, got {status} with {answer}"
    );
    answer
}

/// The log groups CloudWatch Logs reports under `prefix`, by name.
pub(crate) async fn group_names(emulator: &Emulator, case: &str, prefix: &str) -> Vec<String> {
    let answer = logs_ok(
        emulator,
        case,
        "DescribeLogGroups",
        &json!({"logGroupNamePrefix": prefix}),
    )
    .await;
    answer["logGroups"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a logGroups list, got {answer}"))
        .iter()
        .map(|group| {
            group["logGroupName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a group must be named, got {group}"))
                .to_string()
        })
        .collect()
}

/// The one group CloudWatch Logs reports under `prefix`, failing the case when the prefix
/// matches anything else.
pub(crate) async fn only_group(emulator: &Emulator, case: &str, prefix: &str) -> Value {
    let answer = logs_ok(
        emulator,
        case,
        "DescribeLogGroups",
        &json!({"logGroupNamePrefix": prefix}),
    )
    .await;
    let groups = answer["logGroups"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a logGroups list, got {answer}"));
    assert_eq!(
        groups.len(),
        1,
        "case {case:?}: expected exactly the one group under {prefix:?}, got {answer}"
    );
    groups[0].clone()
}

/// Wall-clock milliseconds since the Unix epoch — the stamp a log event carries, and the
/// instant that keeps a written batch inside `PutLogEvents`' ingestion window.
pub(crate) fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is past the Unix epoch")
            .as_millis(),
    )
    .expect("the epoch milliseconds fit an i64")
}

/// Assert that the group the queue `queue_id` of the farm `farm_id` publishes to is the one
/// CloudWatch Logs holds, and report its name.
async fn assert_queue_group(
    emulator: &Emulator,
    case: &str,
    farm_id: &str,
    queue_id: &str,
) -> String {
    // Both readings of the name: the form Deadline Cloud publishes for a queue's sessions,
    // and the one function every reporting path of this service derives it from
    // (`jobDetails.logGroupName`, `logConfiguration.options.logGroupName`).
    let expected = format!("/aws/deadline/{farm_id}/{queue_id}");
    assert_eq!(
        deadline_state::session_log_group_name(farm_id, queue_id),
        expected,
        "case {case:?}: the name this service advertises must be the published form"
    );

    let group = only_group(emulator, case, &expected).await;
    assert_eq!(
        group["logGroupName"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected the queue's own log group, got {group}"
    );
    // The group is the OWNING service's record: its own ARN forms, in the Region the
    // request that created the queue was signed for, and a creation instant.
    let plain = group["logGroupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the group must carry logGroupArn, got {group}"))
        .to_string();
    assert_eq!(
        group["arn"].as_str(),
        Some(format!("{plain}:*").as_str()),
        "case {case:?}: expected the group-with-streams ARN form, got {group}"
    );
    assert!(
        plain.contains(&format!(":logs:{REGION}:")),
        "case {case:?}: expected a {REGION} log group ARN, got {group}"
    );
    assert!(
        plain.ends_with(&format!(":log-group:{expected}")),
        "case {case:?}: expected the ARN to name the group, got {group}"
    );
    assert!(
        group["creationTime"].as_i64().unwrap_or_default() > 0,
        "case {case:?}: expected a creation instant on the group, got {group}"
    );
    expected
}

/// Create a queue under `farm_id` carrying `token` as its `clientToken`, and report the
/// `queueId` the service answers with.
async fn queue_with_token(emulator: &Emulator, case: &str, farm_id: &str, token: &str) -> String {
    let (status, body) = emulator
        .call(
            "POST",
            &format!("/2023-10-12/farms/{farm_id}/queues"),
            Some(json!({"displayName": "retried"})),
            Some(token),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateQueue expected 200, got {status} with {body}"
    );
    id_of(&body, "queueId")
}

/// Every queue created gets its OWN session log group, whatever shape the farm/queue tree
/// it was created in has — and nothing else is created under the prefix.
#[tokio::test]
async fn creating_a_queue_opens_its_session_log_group() {
    // Rows differ along how many farms hold queues and how many queues each farm holds,
    // which is what the group's name is keyed by (one group per farm/queue PAIR).
    let cases: [(&str, &[usize]); 4] = [
        ("one farm, one queue", &[1]),
        ("one farm, three queues", &[3]),
        ("two farms, one queue each", &[1, 1]),
        ("three farms, uneven queue counts", &[2, 1, 3]),
    ];

    for (case, queues_per_farm) in cases {
        let emulator = Emulator::with_cloud_watch_logs();
        assert!(
            group_names(&emulator, case, DEADLINE_LOG_GROUP_PREFIX)
                .await
                .is_empty(),
            "case {case:?}: a fresh emulator holds no session log group"
        );

        let mut expected: Vec<String> = Vec::new();
        for (farm_index, count) in queues_per_farm.iter().enumerate() {
            let farm_id = emulator.farm(&format!("farm-{farm_index}")).await;
            for queue_index in 0..*count {
                let queue_id = emulator
                    .queue(&farm_id, &format!("queue-{farm_index}-{queue_index}"))
                    .await;
                expected.push(assert_queue_group(&emulator, case, &farm_id, &queue_id).await);
            }
        }

        let mut held = group_names(&emulator, case, DEADLINE_LOG_GROUP_PREFIX).await;
        held.sort();
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected one group per created queue and no other"
        );
    }
}

/// A retry of one create under the same `clientToken` answers with the queue the first call
/// made, so the account holds ONE group for it; a second, distinct queue gets its own.
#[tokio::test]
async fn an_idempotent_retry_opens_no_second_group() {
    // Rows differ along the token's text, which is all that distinguishes one retried
    // create from another.
    for case in ["token-a", "a-much-longer-idempotency-token-0001"] {
        let emulator = Emulator::with_cloud_watch_logs();
        let farm_id = emulator.farm("retry-farm").await;

        let first = queue_with_token(&emulator, case, &farm_id, case).await;
        let second = queue_with_token(&emulator, case, &farm_id, case).await;
        assert_eq!(
            second, first,
            "case {case:?}: a retry under one token answers with the first queue"
        );

        let group = assert_queue_group(&emulator, case, &farm_id, &first).await;
        let other_id = emulator.queue(&farm_id, "another").await;
        let other = assert_queue_group(&emulator, case, &farm_id, &other_id).await;
        assert_ne!(
            other, group,
            "case {case:?}: a second queue publishes to a group of its own"
        );

        let mut held = group_names(&emulator, case, DEADLINE_LOG_GROUP_PREFIX).await;
        held.sort();
        let mut expected = vec![group, other];
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected exactly the two queues' groups"
        );
    }
}

/// The group a queue publishes to serves the documented client path for a job's logs:
/// create a stream in it, write the session's log events, read them back.
#[tokio::test]
async fn the_queues_log_group_serves_the_session_log_path() {
    // Rows differ along the stream name a session writes under and how many events it
    // writes, which is what a reader of a job's logs varies.
    let cases: [(&str, &str, &[&str]); 3] = [
        (
            "one event",
            "session-0123456789abcdef0123456789abcdef",
            &["starting the session"],
        ),
        (
            "several events",
            "session-ffffffffffffffffffffffffffffffff",
            &["entering environment", "running task", "exiting"],
        ),
        (
            "a stream named by its action",
            "session-0123456789abcdef0123456789abcdef-1",
            &["{\"level\":\"INFO\",\"message\":\"rendering\"}"],
        ),
    ];

    for (case, stream, messages) in cases {
        let emulator = Emulator::with_cloud_watch_logs();
        let farm_id = emulator.farm("log-path-farm").await;
        let queue_id = emulator.queue(&farm_id, "log-path-queue").await;
        let group = assert_queue_group(&emulator, case, &farm_id, &queue_id).await;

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
            "case {case:?}: expected the written session logs back from {group}, got {page}"
        );
    }
}

/// Deleting the queue leaves its session logs where they are: the events already in the
/// group belong to the account, so a client still reads a finished job's logs after the
/// queue that ran it is gone.
#[tokio::test]
async fn deleting_the_queue_leaves_its_session_logs_readable() {
    // Rows differ along whether anything was ever written into the group before the
    // queue went away.
    for (case, written) in [("an empty group", false), ("a group holding logs", true)] {
        let emulator = Emulator::with_cloud_watch_logs();
        let farm_id = emulator.farm("delete-farm").await;
        let queue_id = emulator.queue(&farm_id, "delete-queue").await;
        let group = assert_queue_group(&emulator, case, &farm_id, &queue_id).await;
        let stream = "session-00000000000000000000000000000000";

        if written {
            logs_ok(
                &emulator,
                case,
                "CreateLogStream",
                &json!({"logGroupName": group, "logStreamName": stream}),
            )
            .await;
            logs_ok(
                &emulator,
                case,
                "PutLogEvents",
                &json!({
                    "logGroupName": group,
                    "logStreamName": stream,
                    "logEvents": [{"timestamp": now_ms(), "message": "the session ran"}],
                }),
            )
            .await;
        }

        let (status, body) = emulator
            .call(
                "DELETE",
                &format!("/2023-10-12/farms/{farm_id}/queues/{queue_id}"),
                None,
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteQueue expected 200, got {status} with {body}"
        );

        assert_eq!(
            group_names(&emulator, case, &group).await,
            vec![group.clone()],
            "case {case:?}: the queue's log group outlives the queue"
        );
        if written {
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
            assert_eq!(
                page["events"].as_array().map(Vec::len),
                Some(1),
                "case {case:?}: expected the session's logs still readable, got {page}"
            );
        }
    }
}
