// SPDX-License-Identifier: CC0-1.0

//! The status transition an agent context's asynchronous creation owes.
//!
//! The rule, from `CreateAgentContext`'s own doc: "Creation is asynchronous.
//! GetAgentContext returns its status." So the create answers CREATING, and the
//! status a later read reports is the STORED one, which becomes ACTIVE once the
//! transition the create recorded falls due — whether or not anybody called in
//! between.
//!
//! The wait is a poll for the CONDITION, not for a duration: the suite looks again
//! until the stored status reads ACTIVE or a generous deadline passes, and asserts
//! nothing about how long it took.

use std::time::{Duration, Instant};

use crate::context_wire::{mapping, Wire};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateAgentContextInput, CreateAgentContextOutput, UpdateAgentContextInput,
    CREATE_AGENT_CONTEXT_INPUT_SCHEMA, UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
};

/// How long the poll loop keeps looking before it calls the transition lost. Far
/// above the span the service records, so a loaded or slow host still passes.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long the loop waits between looks.
const BETWEEN_LOOKS: Duration = Duration::from_millis(25);

#[tokio::test]
async fn a_created_agent_context_settles_to_active() {
    let wire = Wire::new();
    let connection = wire.create_connection("source", "my-source").await;
    let case = "a freshly created agent context";

    let created: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                ..Default::default()
            },
            201,
        )
        .await;
    assert_eq!(
        created.status, "CREATING",
        "case {case:?}: the create answers the transient status, got {:?}",
        created.status
    );
    // A caller acting straight after the create still sees it.
    assert_eq!(
        wire.get_agent_context(case, &created.id).await.status,
        "CREATING",
        "case {case:?}: the read taken straight away reports the stored transient status"
    );

    let settled = poll_until_active(&wire, case, &created.id).await;
    assert_eq!(
        settled, "ACTIVE",
        "case {case:?}: the transition the create recorded must fall due, got {settled:?}"
    );
}

#[tokio::test]
async fn an_update_of_a_settled_agent_context_settles_again() {
    let wire = Wire::new();
    let connection = wire.create_connection("source", "my-source").await;
    let case = "an update of a settled agent context";

    let created: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                ..Default::default()
            },
            201,
        )
        .await;
    poll_until_active(&wire, case, &created.id).await;

    // `AgentContextStatus.UPDATING`: "The agent context is being updated."
    let updated: context::ops::types::UpdateAgentContextOutput = wire
        .served(
            case,
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: created.id.clone(),
                description: Some("updated".to_string()),
                ..Default::default()
            },
            200,
        )
        .await;
    assert_eq!(
        updated.status, "UPDATING",
        "case {case:?}: an update of an ACTIVE agent context reports UPDATING, got {:?}",
        updated.status
    );

    let settled = poll_until_active(&wire, case, &created.id).await;
    assert_eq!(
        settled, "ACTIVE",
        "case {case:?}: the update's own transition must fall due too, got {settled:?}"
    );
    // The mutation survived the transition.
    assert_eq!(
        wire.get_agent_context(case, &created.id).await.description,
        Some("updated".to_string()),
        "case {case:?}: settling must not undo what the update wrote"
    );
}

/// Read the agent context until its stored status reads ACTIVE, or the deadline
/// passes. Returns the last status seen.
async fn poll_until_active(wire: &Wire, case: &str, id: &str) -> String {
    let started = Instant::now();
    let mut status = String::new();
    while started.elapsed() < DEADLINE {
        status = wire.get_agent_context(case, id).await.status;
        if status == "ACTIVE" {
            return status;
        }
        ::tokio::time::sleep(BETWEEN_LOOKS).await;
    }
    status
}
