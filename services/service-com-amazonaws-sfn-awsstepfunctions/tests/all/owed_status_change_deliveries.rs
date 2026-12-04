// SPDX-License-Identifier: CC0-1.0

//! What an execution's transitions owe the queue a consumer watches is RECORDED, so the
//! service that serves that consumer can hand it over.
//!
//! THE RULE: an execution's terminal status falls due after the call that started it has
//! answered, and the client watching the queue an EventBridge rule targets makes no further
//! Step Functions call — so what the transition owes cannot be left to a call to this service.
//! Every call that can move an execution records this store's hand-over in the engine's
//! register of the deliveries one service owes another service's queue
//! ([`service_common::due_queue_deliveries`]), under the one owner this service is known by
//! across a hand-off, and the reader of that queue asks the register for it.
//!
//! The rows span what the rule generalises over: WHICH call the client makes — one that starts
//! an execution, one that reports the account's state machines, one that reports the execution
//! itself — because each of them settles the store and each leaves the same one record. A
//! second call must leave ONE record and not a second copy of it, which is what keeps the
//! register from growing with the number of calls served.
//!
//! What the hand-over then publishes is asserted where a client sees it, over the wire, by
//! `tests/all/execution_status_change_events.rs` and
//! `core/router/tests/all/sfn_status_change_without_a_further_step_functions_call.rs`; this
//! suite is about the record those readers depend on existing.

use serde_json::json;
use service_common::due_queue_deliveries::DueQueueDeliveries;

use crate::state_machine_lifecycle::{Emulator, HELLO_DEFINITION, ROLE_ARN};

/// The owner this service's hand-over is recorded under: the service principal it acts as,
/// spelled out here rather than imported from the implementation so a wrong constant in the
/// service cannot make this suite pass.
const OWNER: &str = "states.amazonaws.com";

/// RULE: a call that can move an execution leaves exactly one hand-over record, under the
/// owner this service is known by — whichever call it is, and however many are served.
#[tokio::test]
async fn a_call_that_can_move_an_execution_records_one_hand_over() {
    let emulator = Emulator::new();
    let register = DueQueueDeliveries::of(&*emulator.engine())
        .expect("the shared engine vends the register");
    assert!(
        register.owners().is_empty(),
        "case \"a fresh store\": expected no record before any call, got {:?}",
        register.owners()
    );

    let created = emulator
        .ok(
            "CreateStateMachine",
            &json!({
                "name": "owed-deliveries",
                "definition": HELLO_DEFINITION,
                "roleArn": ROLE_ARN,
                "type": "STANDARD",
            }),
        )
        .await;
    let machine_arn = created["stateMachineArn"]
        .as_str()
        .expect("the create answers the state machine's ARN")
        .to_string();

    // Each row is a call the client may make; each settles the store, so each leaves the record
    // the reader of a queue depends on.
    let started = emulator
        .ok(
            "StartExecution",
            &json!({"stateMachineArn": &machine_arn, "name": "run", "input": "{}"}),
        )
        .await;
    let execution_arn = started["executionArn"]
        .as_str()
        .expect("the start answers the execution's ARN")
        .to_string();
    assert_eq!(
        register.owners(),
        vec![OWNER],
        "case \"a call that starts an execution\": expected exactly one hand-over recorded, \
         under {OWNER}, got {:?}",
        register.owners()
    );

    let rows: [(&str, &str, serde_json::Value); 2] = [
        (
            "a call that reports the account's state machines",
            "ListStateMachines",
            json!({}),
        ),
        (
            "a call that reports the execution itself",
            "DescribeExecution",
            json!({"executionArn": &execution_arn}),
        ),
    ];
    for (case, operation, body) in rows {
        emulator.ok(operation, &body).await;
        assert_eq!(
            register.owners(),
            vec![OWNER],
            "case {case:?}: expected exactly one hand-over recorded, under {OWNER}, got {:?}",
            register.owners()
        );
    }
}
