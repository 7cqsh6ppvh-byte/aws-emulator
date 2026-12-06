// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a `CreateEventSourceMapping` that asks for polling to be PAUSED: the
//! state its create answers, and that the mapping is available to be changed at once.
//!
//! THE RULE: what a create stands up is the POLLER that reads the event source, and `Enabled`
//! is what asks for that reading ("when true, the event source mapping is active. When false,
//! Lambda pauses polling and invocation. Default: True",
//! `smithy_query(query="doc", shape="CreateEventSourceMappingRequest", member="Enabled")`). So a
//! mapping asked for with polling OFF has no poller being stood up for it and is created in the
//! terminal `Disabled` its setting asks for — the state its create answers and every reader then
//! reports — while one asked for with polling ON is the mapping being stood up, answers the
//! transitional `Creating` and is settled into `Enabled` by the CLOCK. A create that stood no
//! poller up leaves nothing outstanding, so the mapping it answers is available to be changed
//! at once — which a create that is still standing one up is not until the clock settles it.
//!
//! The rows differ along what the rule generalises over: WHICH event source the mapping polls
//! (a queue, both shard sources and an MSK cluster, whose pollers and defaults differ), what
//! else the create states beside the polling setting (nothing, a batch size, a scaling limit,
//! a reading position), and the polling setting ASKED FOR, which decides the state the mapping
//! SETTLES in.
//!
//! Every row drives real HTTP requests through the router, over the ONE mapping harness this
//! test binary has ([`crate::event_source_mappings`]), and reads each mapping back through
//! `GetEventSourceMapping` and `ListEventSourceMappings`, so a state that was answered but
//! never stored fails here. Nothing waits for a span of wall clock: the transition the
//! contrast row owes is waited for by looking again until the mapping REPORTS it
//! ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, list_mappings, router_on, settled_state, DYNAMODB_SOURCE, KINESIS_SOURCE,
    MAPPINGS_URI, MSK_SOURCE, QUEUE_SOURCE, STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

/// One row: the mapping to create, and what its create must answer.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    /// What the create states beside the function and the event source.
    extras: Value,
    /// The `State` the create itself must answer.
    created_as: &'static str,
    /// The `State` the mapping settles in once the move its create owed is due.
    settles_into: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue mapping asked for with polling paused",
            function: "esm-paused-terminal-queue",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": false }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
        Row {
            case: "a paused queue mapping stating a batch size and a scaling limit",
            function: "esm-paused-terminal-queue-sized",
            event_source: QUEUE_SOURCE,
            extras: json!({
                "Enabled": false,
                "BatchSize": 6,
                "ScalingConfig": { "MaximumConcurrency": 3 },
            }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
        Row {
            case: "a paused kinesis mapping reading from the latest position",
            function: "esm-paused-terminal-kinesis",
            event_source: KINESIS_SOURCE,
            extras: json!({ "Enabled": false, "StartingPosition": "LATEST" }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
        Row {
            case: "a paused dynamodb stream mapping reading from the trim horizon",
            function: "esm-paused-terminal-dynamodb",
            event_source: DYNAMODB_SOURCE,
            extras: json!({ "Enabled": false, "StartingPosition": "TRIM_HORIZON" }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
        Row {
            case: "a paused msk mapping naming one topic",
            function: "esm-paused-terminal-msk",
            event_source: MSK_SOURCE,
            extras: json!({ "Enabled": false, "Topics": ["orders"] }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
        Row {
            case: "a queue mapping asked to poll, which is being stood up",
            function: "esm-paused-terminal-contrast",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": true }),
            created_as: STATE_CREATING,
            settles_into: STATE_ENABLED,
        },
    ]
}

/// RULE: a create that asks for polling to be paused answers the terminal `Disabled` its
/// setting asks for and the mapping it answers is available to be changed at once, while a
/// create that asks to poll answers the transitional state the clock settles into `Enabled`
/// and takes the same change once it has.
#[tokio::test]
async fn a_create_with_polling_off_answers_the_terminal_state_and_takes_a_change_at_once() {
    for row in rows() {
        let case = row.case;
        // One store per row, so a change that must be refused arrives inside this mapping's
        // own window and nothing else has run the clock down for it.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, row.function).await;

        let created = create_mapping(
            &router,
            &create_request(row.function, Some(row.event_source), &row.extras),
        )
        .await;
        // The expectation is read off the one statement of this rule these suites share
        // rather than off the answer being checked.
        assert_eq!(
            created_state(&row.extras),
            row.created_as,
            "case {case:?}: the row's created state is the one the rule reads off the request"
        );
        assert_eq!(
            (created.status, created.string("State")),
            (202, Some(row.created_as.to_string())),
            "case {case:?}: expected 202 and State {}, got {} {}",
            row.created_as,
            created.status,
            created.text()
        );
        let uuid = created.string("UUID").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a UUID, got {}",
                created.text()
            )
        });

        // A create that asked to be PAUSED stood no poller up, so nothing is outstanding and
        // the change arriving at once is taken. A create that asked to POLL is still standing
        // that poller up, which is a window the mapping is not available to be written in (see
        // [`crate::event_source_mapping_create_window_scope`]), so that row waits for the
        // state its setting asks for — by LOOKING for it — before making the same change.
        if row.created_as != STATE_DISABLED {
            await_mapping_state(&router, case, &uuid, row.settles_into).await;
        }
        let at_once = call(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &json!({ "BatchSize": 9 }),
        )
        .await;
        assert_eq!(
            at_once.status,
            202,
            "case {case:?}: the mapping takes the change, got {} {}",
            at_once.status,
            at_once.text()
        );

        // Whatever the change did to the mapping's own state, the setting it was created
        // with is what it ends in, and every reader reports that one state.
        let terminal = settled_state(&row.extras);
        await_mapping_state(&router, case, &uuid, terminal).await;
        let read = get_mapping(&router, &uuid).await;
        assert_eq!(
            (read.status, read.string("State"), read.json().get("BatchSize").cloned()),
            (200, Some(terminal.to_string()), Some(json!(9))),
            "case {case:?}: the read must report the stored state and the accepted change, \
             got {} {}",
            read.status,
            read.text()
        );
        let listed = list_mappings(&router, &format!("FunctionName={}", row.function)).await;
        let states: Vec<Value> = listed
            .mappings()
            .iter()
            .filter(|mapping| mapping.get("UUID").and_then(Value::as_str) == Some(uuid.as_str()))
            .map(|mapping| mapping.get("State").cloned().unwrap_or(Value::Null))
            .collect();
        assert_eq!(
            states,
            vec![json!(terminal)],
            "case {case:?}: the listing must report the same state, got {}",
            listed.text()
        );
        assert_eq!(
            terminal, row.settles_into,
            "case {case:?}: the terminal state follows the polling the request asked for"
        );
    }
}
