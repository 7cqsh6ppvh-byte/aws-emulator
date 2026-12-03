// SPDX-License-Identifier: CC0-1.0

//! When a started `DeleteStateMachine` GOES THROUGH while the machine still runs an
//! execution, driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! RULE: `DeleteStateMachine` "is an asynchronous operation. It sets the state machine's
//! status to DELETING and begins the deletion process. A state machine is deleted only
//! when all its executions are completed. On the next state transition, the state
//! machine's executions are terminated" — so a run that has not finished by the time the
//! deletion comes due is TERMINATED, and the record then goes: the deletion takes the span
//! its workflow type takes and never the longest wait one of the machine's runs happens to
//! declare.
//!
//! The rows differ along WHAT the unfinished run is waiting for — a `Wait` state of its
//! own, the interval between two retry attempts (at the ceiling the language publishes for
//! one, which is years away), and a task token nobody will ever send — and along how many
//! runs are waiting, because the rule is about the deletion rather than about one kind of
//! wait.
//!
//! Nothing here is asserted against the clock: each loop reads until the record ANSWERS
//! that it is gone, under a bound generous enough to fail only a store that never removes
//! it.
//!
//! The harness (`Emulator`, `create_machine`, `error_code`, `string`) is the one
//! `state_machine_lifecycle` builds; `tests/all/main.rs` is this binary's crate root, so it
//! is reached through `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{create_machine, error_code, string, Emulator};

/// How many times a loop looks again for the record to be gone: a bound on the LOOKS and
/// not on the clock, generous enough that only a store that never removes the record fails
/// it.
const LOOKS: usize = 10_000;

/// A definition whose one state never finishes by itself: the row's state, under the row's
/// name.
fn never_finishing(state: Value) -> String {
    json!({ "StartAt": "S", "States": { "S": state } }).to_string()
}

/// The states a run can be left waiting at, each with the wait it declares.
fn waiting_states() -> Vec<(&'static str, Value)> {
    vec![
        (
            // A `Wait` at the maximum the language publishes for a window of seconds.
            "a Wait of its own, far beyond the deletion",
            json!({ "Type": "Wait", "Seconds": 99_999_999_u64, "End": true }),
        ),
        (
            // The interval between two retry attempts, at the ceiling the language
            // publishes for it: the run is RUNNING and its own next transition is years
            // away.
            "the interval between two retry attempts, at its published ceiling",
            json!({
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:sfn:describeExecution",
                "Parameters": {
                    "ExecutionArn": "arn:aws:states:us-west-2:000000000000:execution:none:none",
                },
                "Retry": [{
                    "ErrorEquals": ["States.ALL"],
                    "IntervalSeconds": 99_999_999_u64,
                    "MaxAttempts": 3,
                }],
                "End": true,
            }),
        ),
        (
            // A task token nobody will send: the run is owed no outcome of its own at
            // all.
            "a task token nobody will send",
            json!({
                "Type": "Task",
                "Resource": "arn:aws:states:::sqs:sendMessage.waitForTaskToken",
                "Parameters": {
                    "QueueUrl": "https://example.invalid/queue",
                    "MessageBody": { "token.$": "$$.Task.Token" },
                },
                "End": true,
            }),
        ),
    ]
}

/// The deletion goes through whatever one of its runs is waiting for, and the run goes
/// with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deletion_goes_through_while_a_run_is_still_waiting() {
    let emulator = Emulator::new();

    for (index, (case, state)) in waiting_states().into_iter().enumerate() {
        let definition = never_finishing(state);
        let machine = create_machine(&emulator, &format!("delete-waiting-{index}"), &definition)
            .await;
        // TWO runs of the same machine, so the deletion is not held by whichever of them
        // the store happens to visit first.
        let mut executions = Vec::new();
        for run in ["first", "second"] {
            let started = emulator
                .ok(
                    "StartExecution",
                    &json!({ "stateMachineArn": &machine, "name": run, "input": "{}" }),
                )
                .await;
            executions.push(string(&started, "executionArn"));
        }
        emulator
            .ok("DeleteStateMachine", &json!({ "stateMachineArn": &machine }))
            .await;

        let mut gone = None;
        for _ in 0..LOOKS {
            let (status, body) = emulator
                .call("DescribeStateMachine", &json!({ "stateMachineArn": &machine }))
                .await;
            if status != 200 {
                gone = Some((status, error_code(&body)));
                break;
            }
            // While the deletion is in progress the record reports that state, which is
            // what a client polling it reads before it goes.
            assert_eq!(
                body.get("status").and_then(Value::as_str),
                Some("DELETING"),
                "case {case:?}: expected the in-progress status while the record is there, \
                 got {body:?}"
            );
        }
        assert_eq!(
            gone.as_ref().map(|(status, code)| (*status, code.as_str())),
            Some((400, "StateMachineDoesNotExist")),
            "case {case:?}: expected the deletion to go through, got {gone:?}"
        );

        // The runs went with it: no execution ARN is left naming a state machine that is
        // gone.
        for execution in executions {
            let (status, body) = emulator
                .call("DescribeExecution", &json!({ "executionArn": &execution }))
                .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ExecutionDoesNotExist"),
                "case {case:?}: expected the terminated run to go with the record, got {status} \
                 with {body:?}"
            );
        }
    }
}

/// The control: a run that FINISHES by itself is still what the deletion waits for — the
/// record goes once it has, and the run's own outcome is the one it reached rather than a
/// termination.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_finishes_by_itself_keeps_its_own_outcome() {
    let emulator = Emulator::new();
    let machine = create_machine(
        &emulator,
        "delete-finishing",
        &never_finishing(json!({ "Type": "Pass", "Result": { "done": true }, "End": true })),
    )
    .await;
    let started = emulator
        .ok(
            "StartExecution",
            &json!({ "stateMachineArn": &machine, "name": "quick", "input": "{}" }),
        )
        .await;
    let execution = string(&started, "executionArn");

    // The run's own outcome is read BEFORE the deletion is asked for, so what is asserted
    // is the outcome it reached and not what the deletion did to it.
    let mut settled = None;
    for _ in 0..LOOKS {
        let described = emulator
            .ok("DescribeExecution", &json!({ "executionArn": &execution }))
            .await;
        let status = string(&described, "status");
        if status != "RUNNING" {
            settled = Some(status);
            break;
        }
    }
    assert_eq!(
        settled.as_deref(),
        Some("SUCCEEDED"),
        "expected the run to succeed by itself, got {settled:?}"
    );

    emulator
        .ok("DeleteStateMachine", &json!({ "stateMachineArn": &machine }))
        .await;
    let mut gone = None;
    for _ in 0..LOOKS {
        let (status, body) = emulator
            .call("DescribeStateMachine", &json!({ "stateMachineArn": &machine }))
            .await;
        if status != 200 {
            gone = Some((status, error_code(&body)));
            break;
        }
    }
    assert_eq!(
        gone.as_ref().map(|(status, code)| (*status, code.as_str())),
        Some((400, "StateMachineDoesNotExist")),
        "expected the deletion to go through, got {gone:?}"
    );
}
