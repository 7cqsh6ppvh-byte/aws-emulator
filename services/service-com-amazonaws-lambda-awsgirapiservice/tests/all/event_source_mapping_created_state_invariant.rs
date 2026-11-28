// SPDX-License-Identifier: CC0-1.0

//! What `CreateEventSourceMapping` answers follows the POLLING the request asked for, and
//! nothing else.
//!
//! THE RULE: a create of a mapping that is to POLL is accepted rather than applied — it answers
//! 202 — so the mapping it answers is the one being STOOD UP: `State` is the transitional
//! `Creating`, and the CLOCK then settles it into the `Enabled` its setting asks for ("When
//! true, the event source mapping is active"). A create asked for with polling PAUSED stands no
//! poller up at all ("When false, Lambda pauses polling and invocation. Default: True"), so
//! there is nothing to settle and the create answers the terminal `Disabled` it asked for. A
//! client that creates a mapping and polls it therefore watches an ACTIVE one leave the
//! transitional state, while a PAUSED one is in its terminal state from the create's answer on.
//!
//! Where the suites beside this one assert the rule row by row, this one asserts the
//! invariant over the SETS: the creates that asked to poll answered exactly one state, the
//! creates that asked to be paused answered exactly one state, the two are different, and the
//! paused one is the terminal state — so a create's answer is keyed on the polling it was
//! asked for and on nothing else. Every mapping still ends in the state its own request asked
//! for, read back through `GetEventSourceMapping`.
//!
//! The rows differ along what the rule generalises over: how `Enabled` is stated (omitted,
//! `true`, `false`) and which event source the mapping polls (a queue and a shard source,
//! whose pollers differ).
//!
//! Every row drives real HTTP requests through the router, over the ONE mapping harness this
//! test binary has ([`crate::event_source_mappings`]). Nothing waits for a span of wall clock:
//! the transition each row owes is waited for by looking again until the mapping REPORTS it
//! ([`crate::event_source_mappings::await_mapping_state`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::event_source_mappings::{
    await_mapping_state, create_function, create_mapping, create_request, created_state,
    get_mapping, router_on, settled_state, KINESIS_SOURCE, QUEUE_SOURCE, STATE_CREATING,
    STATE_DISABLED,
};

/// One row: the function and event source to map, and what the request states beside them.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    extras: Value,
}

/// Whether the row's request asked for polling to be PAUSED, which is the one thing the state
/// its create answers may depend on.
fn asks_to_be_paused(extras: &Value) -> bool {
    extras.get("Enabled").and_then(Value::as_bool) == Some(false)
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue mapping stating no polling setting",
            function: "create-answer-queue-default",
            event_source: QUEUE_SOURCE,
            extras: json!({}),
        },
        Row {
            case: "a queue mapping asked to poll",
            function: "create-answer-queue-active",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": true }),
        },
        Row {
            case: "a queue mapping asked to be paused",
            function: "create-answer-queue-paused",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": false }),
        },
        Row {
            case: "a kinesis mapping asked to be paused",
            function: "create-answer-kinesis-paused",
            event_source: KINESIS_SOURCE,
            extras: json!({ "Enabled": false, "StartingPosition": "LATEST" }),
        },
        Row {
            case: "a kinesis mapping asked to poll",
            function: "create-answer-kinesis-active",
            event_source: KINESIS_SOURCE,
            extras: json!({ "Enabled": true, "StartingPosition": "TRIM_HORIZON" }),
        },
    ]
}

#[tokio::test]
async fn the_state_a_create_answers_follows_the_polling_it_was_asked_for() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    let mut polling_states: BTreeSet<String> = BTreeSet::new();
    let mut paused_states: BTreeSet<String> = BTreeSet::new();
    let mut created = Vec::new();
    for row in rows() {
        let case = row.case;
        create_function(&router, row.function).await;
        let answer = create_mapping(
            &router,
            &create_request(row.function, Some(row.event_source), &row.extras),
        )
        .await;
        assert_eq!(
            answer.status,
            202,
            "case {case:?}: the create must answer 202 Accepted, got {} {}",
            answer.status,
            answer.text()
        );
        let state = answer.string("State").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a State, got {}",
                answer.text()
            )
        });
        // The rule, row by row, read off the REQUEST rather than off the answer.
        assert_eq!(
            state,
            created_state(&row.extras),
            "case {case:?}: expected the create to answer State {}, got {state:?}",
            created_state(&row.extras)
        );
        if asks_to_be_paused(&row.extras) {
            paused_states.insert(state);
        } else {
            polling_states.insert(state);
        }
        let uuid = answer.string("UUID").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a UUID, got {}",
                answer.text()
            )
        });
        created.push((case, uuid, settled_state(&row.extras)));
    }

    // The invariant: ONE state for every create that asked to poll — the transitional one —
    // and ONE for every create that asked to be paused — the terminal `Disabled` — so the
    // answer is keyed on the polling asked for and on nothing else.
    assert_eq!(
        polling_states
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec![STATE_CREATING],
        "case a create that asked to poll: expected the one transitional state, got \
         {polling_states:?}"
    );
    assert_eq!(
        paused_states.iter().map(String::as_str).collect::<Vec<_>>(),
        vec![STATE_DISABLED],
        "case a create that asked to be paused: expected the one terminal state, got \
         {paused_states:?}"
    );

    // And every mapping still ends in the state its own request asked for, out of the store.
    for (case, uuid, settles_into) in created {
        await_mapping_state(&router, case, &uuid, settles_into).await;
        let settled = get_mapping(&router, &uuid).await;
        assert_eq!(
            (settled.status, settled.string("State")),
            (200, Some(settles_into.to_string())),
            "case {case:?}: expected the stored {settles_into} once the transition was due, got \
             {} {}",
            settled.status,
            settled.text()
        );
    }
}
