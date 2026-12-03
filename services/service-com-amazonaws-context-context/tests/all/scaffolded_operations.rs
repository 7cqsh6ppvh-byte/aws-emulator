// SPDX-License-Identifier: CC0-1.0

//! A probe for the operations this slice did NOT implement.
//!
//! The connection -> agent-context lifecycle is the first buildable slice of this
//! service; every other operation is still a scaffold. The contract for those is an
//! honest HTTP 501 `NotImplemented` — never an empty 200 a caller cannot tell from a
//! real implementation — so this suite pins it over the wire for operations outside
//! the slice, and pins that the implemented ones have left the 501 behind.
//!
//! Keep this suite as the slice grows: when an operation here is implemented, move
//! it from the 501 row to the implemented row.

use crate::context_wire::Wire;

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    ListAgentContextsInput, ListConnectionsInput, ListOntologiesInput,
    LIST_AGENT_CONTEXTS_INPUT_SCHEMA, LIST_CONNECTIONS_INPUT_SCHEMA, LIST_ONTOLOGIES_INPUT_SCHEMA,
};

#[tokio::test]
async fn an_operation_outside_this_slice_still_answers_501() {
    let wire = Wire::new();

    // Both rows take an all-optional input, so the request is complete and the only
    // thing that can decide the answer is whether the operation is implemented.
    let (status, body) = wire
        .call(
            "ListConnections",
            LIST_CONNECTIONS_INPUT_SCHEMA,
            &ListConnectionsInput::default(),
        )
        .await;
    assert_eq!(
        status, 501,
        "case \"ListConnections\": a scaffolded operation must answer 501, got {status}: {:?}",
        String::from_utf8_lossy(&body)
    );

    let (status, body) = wire
        .call(
            "ListOntologies",
            LIST_ONTOLOGIES_INPUT_SCHEMA,
            &ListOntologiesInput::default(),
        )
        .await;
    assert_eq!(
        status, 501,
        "case \"ListOntologies\": a scaffolded operation must answer 501, got {status}: {:?}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn an_operation_in_this_slice_no_longer_answers_501() {
    let wire = Wire::new();
    // `ListAgentContexts` is implemented and takes an all-optional input, so the
    // same empty request that proves the rows above are stubs proves this is not.
    let (status, body) = wire
        .call(
            "ListAgentContexts",
            LIST_AGENT_CONTEXTS_INPUT_SCHEMA,
            &ListAgentContextsInput::default(),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"ListAgentContexts\": an implemented operation must serve an empty store, got \
         {status}: {:?}",
        String::from_utf8_lossy(&body)
    );
    assert!(
        !String::from_utf8_lossy(&body).contains("NotImplemented"),
        "case \"ListAgentContexts\": an implemented operation must not answer the scaffold \
         signal, got {:?}",
        String::from_utf8_lossy(&body)
    );
}
