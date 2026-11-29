// SPDX-License-Identifier: CC0-1.0

//! What the cause the SERVICE generates for a failed nested-execution child carries,
//! driven over each service's own wire protocol through the production
//! `MultiServiceRouter` with Step Functions and CloudWatch Logs mounted on ONE engine —
//! so the cause asserted here is the one a reader of the delivered log stream parses.
//!
//! The rule under test: a `Task` state whose `Resource` asks for the nested-execution
//! run-a-job pattern fails with the child's own execution report as its `cause`, and the
//! child's execution DATA is part of that report exactly where the state machine's
//! `loggingConfiguration` asks for it — "determines whether execution data is included
//! in your log". Under `includeExecutionData` the cause carries the child's `Input`
//! beside `InputDetails` saying the data was included; without it the two are absent.
//! Everything that says what the child ENDED as — its `Status`, its `Error` and its
//! `Cause` — is carried either way, and the cause the log delivers is the cause the
//! history reports, because there is one cause.
//!
//! The rows differ along what the rule generalises over: `includeExecutionData` true and
//! false, and the REVISION of the pattern the `Resource` asks for (`.sync` and
//! `.sync:2`) — the data is the configuration's to decide, not the revision's.
//!
//! The harness (`Observed`, `create`, `logging`) is the one `execution_observability`
//! builds for the same two services, and the delivered events are read through
//! `vended_log_event_members`' own reader; `tests/all/main.rs` is this binary's crate
//! root, so both are reached through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::observability;

use crate::execution_observability::{create, logging, Observed};
use crate::state_machine_lifecycle::string;
use crate::vended_log_event_members::delivered;

/// A child definition that FAILS, so the parent's task fails with the child's report.
const CHILD_FAILS: &str = r#"{"StartAt":"Nope","States":{
    "Nope":{"Type":"Fail","Error":"ChildBoom","Cause":"the child fails on purpose"}}}"#;

/// The event a parent whose nested child failed records for the task.
const TASK_FAILED: &str = "TaskFailed";

/// How long a poll below waits for an outcome the clock owes: generous beside the spans
/// this service settles an execution and a delivery in, because what each poll waits for
/// is the CONDITION and not an elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll waits between two looks.
const INTERVAL: Duration = Duration::from_millis(250);

/// A parent whose single `Task` state runs `child` through `resource`, handing it
/// `input`.
fn parent_definition(resource: &str, child: &str, input: &Value) -> String {
    json!({
        "StartAt": "CallChild",
        "States": {
            "CallChild": {
                "Type": "Task",
                "Resource": resource,
                "Parameters": { "StateMachineArn": child, "Input": input },
                "End": true,
            },
        },
    })
    .to_string()
}

/// Poll `DescribeExecution` until `execution` leaves `RUNNING`, answering that record.
async fn settled(observed: &Observed, case: &str, execution: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = observed
            .ok("DescribeExecution", &json!({ "executionArn": execution }))
            .await;
        if string(&described, "status") != "RUNNING" {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the parent to reach a terminal status, got {described:?}"
        );
        std::thread::sleep(INTERVAL);
    }
}

/// Poll the log group until it holds an event of type `kind`, answering that event.
///
/// Each pass reads the execution first: a delivery is handed over by whichever call
/// materialises what the execution owes, so the poll drives that hand-over rather than
/// waiting for another caller to make it.
async fn delivered_event(
    observed: &Observed,
    case: &str,
    execution: &str,
    group: &str,
    kind: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        observed
            .ok("DescribeExecution", &json!({ "executionArn": execution }))
            .await;
        let events = delivered(observed, case, group).await;
        let found = events
            .iter()
            .find(|event| event.get("type").and_then(Value::as_str) == Some(kind))
            .cloned();
        if let Some(found) = found {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a delivered {kind} event, got {events:?}"
        );
        std::thread::sleep(INTERVAL);
    }
}

/// The `cause` of an event's own detail object, parsed as the JSON document the service
/// generated.
fn cause_of(event: &Value, case: &str) -> Value {
    let cause = event
        .get("details")
        .and_then(|details| details.get("cause"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected the event's cause, got {event:?}"));
    serde_json::from_str(cause).unwrap_or_else(|error| {
        panic!("case {case:?}: the generated cause is a JSON document, got {error} for {cause:?}")
    })
}

/// The generated cause carries the child's execution data exactly where the state
/// machine's logging configuration asks for it, and what the child ended as either way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_failed_childs_cause_carries_its_data_only_where_the_configuration_asks() {
    let observed = Observed::new();
    let child = create(&observed, "data-in-cause-child", CHILD_FAILS, "STANDARD", None).await;

    // The rows differ along the configuration's `includeExecutionData` and along the
    // revision of the pattern the parent's `Resource` asks for.
    let rows: [(&str, &str, bool); 4] = [
        (
            "the second revision with the data included",
            "arn:aws:states:::states:startExecution.sync:2",
            true,
        ),
        (
            "the second revision with the data excluded",
            "arn:aws:states:::states:startExecution.sync:2",
            false,
        ),
        (
            "the first revision with the data included",
            "arn:aws:states:::states:startExecution.sync",
            true,
        ),
        (
            "the first revision with the data excluded",
            "arn:aws:states:::states:startExecution.sync",
            false,
        ),
    ];

    for (index, (case, resource, include)) in rows.into_iter().enumerate() {
        // The child's input carries a marker, so what the cause reports about the data
        // is the document the child was really handed.
        let handed = json!({ "marker": format!("marker-{index}"), "mode": "fail" });
        let group = format!("/aws/vendedlogs/states/data-in-cause-{index}");
        let parent = create(
            &observed,
            &format!("data-in-cause-parent-{index}"),
            &parent_definition(resource, &child, &handed),
            "STANDARD",
            Some(logging(observability::LOG_LEVEL_ALL, &group, include)),
        )
        .await;
        let started = observed
            .ok(
                "StartExecution",
                &json!({ "stateMachineArn": parent, "name": "run", "input": "{}" }),
            )
            .await;
        let execution = string(&started, "executionArn");
        let described = settled(&observed, case, &execution).await;
        assert_eq!(
            string(&described, "status"),
            "FAILED",
            "case {case:?}: expected the parent to fail with its child, got {described:?}"
        );

        let event = delivered_event(&observed, case, &execution, &group, TASK_FAILED).await;
        let cause = cause_of(&event, case);

        // What the child ENDED as is carried either way: that is the half of the report
        // the data rule says nothing about.
        assert_eq!(
            cause.get("Status").and_then(Value::as_str),
            Some("FAILED"),
            "case {case:?}: expected the child's own status in the cause, got {cause}"
        );
        for member in ["Error", "Cause", "ExecutionArn", "Name", "StateMachineArn"] {
            assert!(
                cause.get(member).is_some(),
                "case {case:?}: expected the cause to carry {member:?}, got {cause}"
            );
        }

        if include {
            // The child's own input, as the JSON string the service answered it with,
            // beside the detail that says the data was included —
            // `CloudWatchEventsExecutionDataDetails` has exactly one member
            // (`smithy_query(query="shape",
            // shape="CloudWatchEventsExecutionDataDetails")`), so that one member in the
            // integration's convention is the whole structure.
            let reported = cause
                .get("Input")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected the child's Input, got {cause}"));
            let parsed: Value = serde_json::from_str(reported).unwrap_or_else(|error| {
                panic!("case {case:?}: Input is the child's own document, got {error} for {reported:?}")
            });
            assert_eq!(
                parsed, handed,
                "case {case:?}: expected the document the child was handed, got {parsed}"
            );
            assert_eq!(
                cause.get("InputDetails"),
                Some(&json!({ "Included": true })),
                "case {case:?}: expected InputDetails to report the data as included, got {cause}"
            );
        } else {
            for withheld in ["Input", "InputDetails"] {
                assert_eq!(
                    cause.get(withheld),
                    None,
                    "case {case:?}: a configuration excluding execution data carries no \
                     {withheld:?}, got {cause}"
                );
            }
            assert!(
                !cause.to_string().contains(&format!("marker-{index}")),
                "case {case:?}: the child's data must not reach the cause, got {cause}"
            );
        }

        // One cause, two reports: the history's own `TaskFailed` carries the same
        // document the log delivered.
        let history = observed
            .ok(
                "GetExecutionHistory",
                &json!({ "executionArn": &execution, "includeExecutionData": true }),
            )
            .await;
        let recorded = history
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .find(|event| event.get("type").and_then(Value::as_str) == Some(TASK_FAILED))
            .and_then(|event| event.get("taskFailedEventDetails").cloned())
            .and_then(|details| {
                details
                    .get("cause")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| panic!("case {case:?}: expected a {TASK_FAILED} in the history"));
        let recorded: Value = serde_json::from_str(&recorded).unwrap_or_else(|error| {
            panic!("case {case:?}: the history's cause is the same document, got {error}")
        });
        assert_eq!(
            recorded, cause,
            "case {case:?}: expected the history and the log to report one cause, got {recorded}"
        );
    }
}
