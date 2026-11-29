// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what the history event that CLOSED an attempt reports about
//! the failure that closed it, driven over this service's own wire protocol
//! (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`) through
//! the production `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. the event that closes an activity attempt carries the WHOLE of what closed it:
//!    `SendTaskFailure`'s `error` and its `cause` both land on that attempt's
//!    `ActivityFailed` event, whether the reply ended the execution or a `Retry` of the
//!    scheduling state queued another attempt after it
//!    (`smithy_query(query="shape",shape="ActivityFailedEventDetails")`);
//! 2. a cause that names a resource names it by its WHOLE ARN: an ARN is bounded by the
//!    modelled `Arn` (len 1..256), so every ARN this service can hold is quoted in full
//!    and a reader can tell which resource the diagnosis is about;
//! 3. an execution that ran past the `TimeoutSeconds` its definition declares records
//!    `ExecutionTimedOut` carrying the error name the language gives that closure
//!    (`States.Timeout`) — the name a `Catch` or a `Retry` of it would have to name —
//!    however the execution reached the bound.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`)
//! is the one `state_machine_lifecycle` builds, the activity helpers are
//! `activity_tasks`' and the history reader is `execution_history`'s; `tests/all/main.rs`
//! is this binary's crate root, so each is reached through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::{RUNTIME_ERROR, TIMEOUT_ERROR};
use service_com_amazonaws_sfn_awsstepfunctions::state::MAX_ARN_BYTES;

use crate::activity_tasks::{activity_definition, claimed, create_activity};
use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, Emulator,
};

/// How long a poll waits for a status the clock owes before giving up, and how long it
/// pauses between looks.
///
/// Every wait here is for the CONDITION — an execution leaving `RUNNING`, an event
/// reaching the history — so a host that gets there quickly spends none of the deadline
/// and nothing below measures how fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);
/// See [`SETTLE_DEADLINE`].
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The longest a `Name` may be (the modelled `Name`, len 1..80), which is the longest
/// activity name an ARN below can carry.
const MAX_NAME_CHARS: usize = 80;

/// Describe `execution_arn` until it reports something other than `RUNNING`, and answer
/// what it then said.
async fn settled(emulator: &Emulator, case: &str, execution_arn: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = describe_execution(emulator, execution_arn).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {execution_arn} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The events of `execution_arn` of type `event_type`, waiting until at least one is
/// there.
async fn events_of_type(
    emulator: &Emulator,
    case: &str,
    execution_arn: &str,
    event_type: &str,
) -> Vec<Value> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let events = history(emulator, execution_arn, json!({})).await;
        let matching: Vec<Value> = events
            .iter()
            .filter(|event| event.get("type").and_then(Value::as_str) == Some(event_type))
            .cloned()
            .collect();
        if !matching.is_empty() {
            return matching;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a {event_type} event of {execution_arn}, got {:?}",
            events
                .iter()
                .filter_map(|event| event.get("type").and_then(Value::as_str))
                .collect::<Vec<&str>>()
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

// ---------------------------------------------------------------------------
// Rule 1: the error AND the cause a worker reported
// ---------------------------------------------------------------------------

/// One row of the reported-failure table.
struct ReplyCase {
    case: &'static str,
    /// What `SendTaskFailure` carries, and what the closed attempt's event must report.
    error: &'static str,
    cause: Option<String>,
    /// Whether the scheduling state declares a `Retry` that names the error, so the
    /// reply CLOSES one attempt and queues another instead of ending the execution.
    retried: bool,
}

/// Every `ActivityFailed` event of `execution_arn`, as `{error, cause}` pairs.
async fn failed_attempts(
    emulator: &Emulator,
    case: &str,
    execution_arn: &str,
) -> Vec<(Option<String>, Option<String>)> {
    events_of_type(emulator, case, execution_arn, "ActivityFailed")
        .await
        .iter()
        .map(|event| {
            let details = event
                .get("activityFailedEventDetails")
                .unwrap_or_else(|| panic!("case {case:?}: expected details on {event:?}"));
            let text = |member: &str| {
                details
                    .get(member)
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            (text("error"), text("cause"))
        })
        .collect()
}

/// A worker's reported failure lands on the attempt's own `ActivityFailed` event —
/// error AND cause — whether a retrier of the scheduling state took the closure over or
/// the execution failed on it.
///
/// Rows differ along whether the state retries the error, whether the reply carries a
/// cause at all, and what the cause is made of (a sentence, a JSON document, text past
/// the longest a name may be).
#[tokio::test]
async fn a_closed_activity_attempt_reports_the_error_and_the_cause_the_worker_sent() {
    let rows = [
        ReplyCase {
            case: "a retried attempt's cause",
            error: "Lambda.Unknown",
            cause: Some("the worker could not reach the function".to_string()),
            retried: true,
        },
        ReplyCase {
            case: "a retried attempt whose cause is a JSON document",
            error: "States.Permissions",
            cause: Some(json!({ "why": "no grant", "attempt": 1 }).to_string()),
            retried: true,
        },
        ReplyCase {
            case: "a retried attempt whose cause is longer than a name may be",
            error: "Worker.Flaky",
            cause: Some("x".repeat(MAX_NAME_CHARS * 3)),
            retried: true,
        },
        ReplyCase {
            case: "a retried attempt that reported no cause at all",
            error: "Gateway.Busy",
            cause: None,
            retried: true,
        },
        ReplyCase {
            case: "a reply no retrier answers for ends the execution",
            error: "Worker.Fatal",
            cause: Some("nothing left to try".to_string()),
            retried: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let activity = create_activity(&emulator, &format!("closed-attempt-{index}")).await;
        // A retrier that names the row's error, with one attempt, so the reply closes
        // THIS attempt and queues one more; the rows that are not retried declare one
        // for an error the worker never reports.
        let retried_error = match row.retried {
            true => row.error.to_string(),
            false => "Never.Reported".to_string(),
        };
        let definition = activity_definition(
            &activity,
            json!({
                "Retry": [{
                    "ErrorEquals": [retried_error],
                    "MaxAttempts": 1,
                    "IntervalSeconds": 1,
                }],
            }),
        );
        let machine =
            create_machine(&emulator, &format!("closed-attempt-{index}"), &definition).await;
        let execution = start_execution(&emulator, &machine, "only", r#"{"go":true}"#).await;
        let (token, _) = claimed(&emulator, case, &activity, Some("worker")).await;

        let mut reply = json!({ "taskToken": token, "error": row.error });
        let members = reply.as_object_mut().expect("the reply is an object");
        if let Some(cause) = &row.cause {
            members.insert("cause".to_string(), json!(cause));
        }
        emulator.ok("SendTaskFailure", &reply).await;

        let reported = failed_attempts(&emulator, case, &execution).await;
        let expected = vec![(Some(row.error.to_string()), row.cause.clone())];
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the failed attempt to report {expected:?}, got {reported:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: a cause names the resource it is about by its whole ARN
// ---------------------------------------------------------------------------

/// The cause an execution whose `Task` state names a DELETED activity fails with names
/// that activity by its whole ARN.
///
/// Rows differ along how long the activity's name is — and so how long its ARN is:
/// shorter than the bound a quoted name is held to, past it, and at the longest name the
/// modelled `Name` (len 1..80) carries.
#[tokio::test]
async fn the_cause_for_a_missing_activity_names_its_whole_arn() {
    let names = [
        ("a short name", "gone".to_string()),
        ("a name past the bound a quoted value is clipped at", "g".repeat(MAX_NAME_CHARS - 10)),
        ("the longest name the model carries", "n".repeat(MAX_NAME_CHARS)),
    ];

    for (case, name) in names {
        let emulator = Emulator::new();
        let activity = create_activity(&emulator, &name).await;
        assert!(
            activity.len() <= MAX_ARN_BYTES,
            "case {case:?}: an activity ARN is within the modelled {MAX_ARN_BYTES}, got \
             {activity:?}"
        );
        let definition = activity_definition(&activity, json!({}));
        let machine = create_machine(&emulator, &format!("missing-{}", name.len()), &definition)
            .await;
        // The activity goes away BEFORE the execution reaches the state that names it,
        // so the state is scheduled for a queue nothing can be polled from.
        emulator
            .ok("DeleteActivity", &json!({ "activityArn": activity }))
            .await;
        let execution = start_execution(&emulator, &machine, "only", r#"{"go":true}"#).await;

        let described = settled(&emulator, case, &execution).await;
        let cause = described
            .get("cause")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a cause, got {described:?}"));
        assert_eq!(
            described.get("error").and_then(Value::as_str),
            Some(RUNTIME_ERROR),
            "case {case:?}: expected {RUNTIME_ERROR}, got {described:?}"
        );
        assert!(
            cause.contains(&activity),
            "case {case:?}: expected the cause to name {activity:?} in full, got {cause:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: the error an execution-level timeout records
// ---------------------------------------------------------------------------

/// An execution that ran past its definition's `TimeoutSeconds` records
/// `ExecutionTimedOut` naming the language's own error for that closure.
///
/// Rows differ along HOW the execution reached the bound: a walk that computed past it
/// at a `Wait` state, and a run that spent the span waiting for a worker that never came
/// — the two paths that close an execution on its own allowance.
#[tokio::test]
async fn an_execution_timed_out_event_reports_the_timeout_error() {
    let emulator = Emulator::new();
    let activity = create_activity(&emulator, "never-answered").await;
    let waiting = activity_definition(&activity, json!({}));
    let rows = [
        (
            "a walk that computed past the bound",
            r#"{"StartAt":"Hold","TimeoutSeconds":1,"States":{"Hold":{"Type":"Wait","Seconds":30,"End":true}}}"#
                .to_string(),
        ),
        ("a run that waited for a worker", {
            let mut definition: Value =
                serde_json::from_str(&waiting).expect("the definition is JSON");
            definition["TimeoutSeconds"] = json!(1);
            definition.to_string()
        }),
    ];

    for (index, (case, definition)) in rows.iter().enumerate() {
        let machine = create_machine(&emulator, &format!("timed-out-{index}"), definition).await;
        let execution = start_execution(&emulator, &machine, "only", r#"{"go":true}"#).await;
        let described = settled(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("TIMED_OUT"),
            "case {case:?}: expected the execution to time out, got {described:?}"
        );

        let events = events_of_type(&emulator, case, &execution, "ExecutionTimedOut").await;
        assert_eq!(
            events.len(),
            1,
            "case {case:?}: expected one ExecutionTimedOut event, got {events:?}"
        );
        let details = events[0]
            .get("executionTimedOutEventDetails")
            .unwrap_or_else(|| panic!("case {case:?}: expected details on {:?}", events[0]));
        assert_eq!(
            details.get("error").and_then(Value::as_str),
            Some(TIMEOUT_ERROR),
            "case {case:?}: expected the event to report {TIMEOUT_ERROR}, got {details:?}"
        );
    }
}
