// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `CreateEventSourceMapping` asked for with polling OFF leaves to the
//! clock, which is NOTHING.
//!
//! THE RULE: what a create stands up is the POLLER that reads the event source — "Lambda reads
//! items from the event source and invokes the function" — and `Enabled` is what asks for that
//! reading: "when true, the event source mapping is active. When false, Lambda pauses polling and
//! invocation. Default: True" (`smithy_query(query="doc",
//! shape="CreateEventSourceMappingRequest", member="Enabled")`). A mapping asked for with polling
//! OFF therefore has no poller being stood up for it: it is created in the terminal `Disabled` its
//! setting asks for, which is the state its create answers and the state every read of it reports
//! from that instant on — the transitional `Creating` never appears for it, because there is no
//! move for the clock to owe. A mapping asked for with polling ON is the one being stood up, so it
//! does report `Creating` and the clock settles it into `Enabled`.
//!
//! The rows differ along what the rule generalises over: WHICH event source the mapping polls (a
//! queue, both shard sources and an MSK cluster, whose pollers and defaults differ), what else the
//! create states beside the polling setting (nothing, a batch size, a reading position, a topic,
//! a scaling limit), and the polling setting itself — stated `false`, stated `true` and left out
//! altogether, the last two being the contrast that shows the transitional state is really there
//! for a mapping that has a poller to stand up.
//!
//! Every row drives real HTTP requests through the router, over the ONE mapping harness this test
//! binary has ([`crate::event_source_mappings`]), and reads each mapping back through
//! `GetEventSourceMapping` and `ListEventSourceMappings` straight away, so a state that was
//! answered but never stored fails here. Nothing waits for a span of wall clock: the one
//! transition the contrast rows owe is waited for by looking again until the mapping REPORTS it
//! ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};

use crate::event_source_mappings::{
    await_mapping_state, create_function, create_mapping, create_request, created_state,
    get_mapping, list_mappings, router_on, settled_state, DYNAMODB_SOURCE, KINESIS_SOURCE,
    MSK_SOURCE, QUEUE_SOURCE, STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

/// One row: the mapping to create, and whether its request asked for polling at all.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    /// What the create states beside the function and the event source.
    extras: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue mapping asked for with polling off",
            function: "esm-no-window-queue",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": false }),
        },
        Row {
            case: "a paused queue mapping stating a batch size and a scaling limit",
            function: "esm-no-window-queue-sized",
            event_source: QUEUE_SOURCE,
            extras: json!({
                "Enabled": false,
                "BatchSize": 7,
                "ScalingConfig": { "MaximumConcurrency": 4 },
            }),
        },
        Row {
            case: "a paused kinesis mapping reading from the latest position",
            function: "esm-no-window-kinesis",
            event_source: KINESIS_SOURCE,
            extras: json!({ "Enabled": false, "StartingPosition": "LATEST" }),
        },
        Row {
            case: "a paused dynamodb stream mapping reading from the trim horizon",
            function: "esm-no-window-dynamodb",
            event_source: DYNAMODB_SOURCE,
            extras: json!({ "Enabled": false, "StartingPosition": "TRIM_HORIZON" }),
        },
        Row {
            case: "a paused msk mapping naming one topic",
            function: "esm-no-window-msk",
            event_source: MSK_SOURCE,
            extras: json!({ "Enabled": false, "Topics": ["orders"] }),
        },
        Row {
            case: "a queue mapping asked to poll, which has a poller to stand up",
            function: "esm-no-window-polling",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": true }),
        },
        Row {
            case: "a queue mapping stating no polling setting, which defaults to polling",
            function: "esm-no-window-default",
            event_source: QUEUE_SOURCE,
            extras: json!({}),
        },
    ]
}

/// The `State` the listing of this mapping's function reports for it.
async fn listed_state(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    function: &str,
    uuid: &str,
) -> Option<String> {
    let listed = list_mappings(router, &format!("FunctionName={function}")).await;
    listed
        .mappings()
        .into_iter()
        .find(|mapping| mapping.get("UUID").and_then(Value::as_str) == Some(uuid))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the listing must report this mapping, got {}",
                listed.text()
            )
        })
        .get("State")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// RULE: a create asked for with polling OFF answers the terminal `Disabled` and leaves the clock
/// nothing to do, so every reader reports that state straight away and none of them ever reports
/// the transitional `Creating`; a create that has a poller to stand up answers `Creating` and is
/// settled into `Enabled` by the clock.
#[tokio::test]
async fn a_paused_create_answers_its_terminal_state_and_owes_the_clock_no_move() {
    for row in rows() {
        let case = row.case;
        // One store per row, so no other row's clock has run down for this one.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, row.function).await;

        let paused = row.extras.get("Enabled").and_then(Value::as_bool) == Some(false);
        let created = create_mapping(
            &router,
            &create_request(row.function, Some(row.event_source), &row.extras),
        )
        .await;
        // The expectation is read off the one statement of this rule these suites share rather
        // than off the answer being checked.
        let expected = created_state(&row.extras);
        assert_eq!(
            expected,
            if paused { STATE_DISABLED } else { STATE_CREATING },
            "case {case:?}: the state a create answers follows the polling it asked for"
        );
        assert_eq!(
            (created.status, created.string("State")),
            (202, Some(expected.to_string())),
            "case {case:?}: expected 202 and State {expected}, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created.string("UUID").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a UUID, got {}",
                created.text()
            )
        });

        // Read back at once, through both readers: a paused mapping is already in its terminal
        // state, and a polling one is either still being stood up or already standing — never
        // the state the other asked for.
        let read = get_mapping(&router, &uuid).await;
        let listed = listed_state(&router, case, row.function, &uuid).await;
        for (reader, reported) in [("GetEventSourceMapping", read.string("State")), ("ListEventSourceMappings", listed)] {
            let reported = reported.unwrap_or_else(|| {
                panic!("case {case:?}: {reader} reports a State, got {}", read.text())
            });
            let admissible: Vec<&str> = if paused {
                vec![STATE_DISABLED]
            } else {
                // The move out of `Creating` may already have become due by the time this read
                // reached the store, so both ends of that one window are admissible.
                vec![STATE_CREATING, STATE_ENABLED]
            };
            assert!(
                admissible.contains(&reported.as_str()),
                "case {case:?}: {reader} must report one of {admissible:?} straight after the \
                 create, got {reported:?} in {}",
                read.text()
            );
        }

        // And the state the mapping ends in is the one its setting asked for, waited for by
        // looking again rather than by sleeping: for a paused mapping that is the state its
        // create already answered.
        let terminal = settled_state(&row.extras);
        assert_eq!(
            terminal,
            if paused { STATE_DISABLED } else { STATE_ENABLED },
            "case {case:?}: the terminal state follows the polling the request asked for"
        );
        await_mapping_state(&router, case, &uuid, terminal).await;
        let settled = get_mapping(&router, &uuid).await;
        assert_eq!(
            (settled.status, settled.string("State")),
            (200, Some(terminal.to_string())),
            "case {case:?}: the stored state must be {terminal}, got {} {}",
            settled.status,
            settled.text()
        );
    }
}
