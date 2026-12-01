// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the window a `CreateEventSourceMapping` opens when it has a poller to
//! stand up, and for the absence of that window when it has none.
//!
//! THE RULE: the create is ACCEPTED rather than applied — it answers 202 — so a mapping asked
//! to POLL is the one being STOOD UP: `State` is the transitional `Creating`, and the CLOCK
//! then settles it into the `Enabled` its setting asks for ("When true, the event
//! source mapping is active. When false, Lambda pauses polling and invocation. Default:
//! True", `smithy_query(query="doc", shape="CreateEventSourceMappingRequest",
//! member="Enabled")`), while a mapping asked to be PAUSED has no poller to stand up and is
//! created in the terminal `Disabled` its setting asks for. The CONSEQUENCE pinned here is what
//! that window does and does not
//! decide: it decides what the mapping REPORTS, and not whether the mapping takes a change —
//! an update arriving inside it is applied and answered 202, and so is the one that follows
//! once the mapping reports the state it asked for.
//!
//! The rows differ along what the rule generalises over: how `Enabled` is stated (omitted,
//! `true`, `false`) crossed with the event source the mapping polls (a queue and both shard
//! sources, whose pollers differ), and therefore along which terminal state the clock owes and
//! whether a window is opened at all.
//!
//! Every row drives real HTTP requests through the router, over the ONE mapping harness this
//! test binary has ([`crate::event_source_mappings`]), and reads the mapping back through
//! `GetEventSourceMapping`, so a state that was answered but never stored fails here. Nothing
//! waits for a span of wall clock: the transition each row owes is waited for by looking again
//! until the mapping REPORTS it ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, router_on, DYNAMODB_SOURCE, KINESIS_SOURCE, MAPPINGS_URI, QUEUE_SOURCE,
    STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

/// One row: the mapping to create, and the terminal state its polling setting asks for.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    /// What the create states beside the function and the event source.
    extras: Value,
    /// The `State` the create itself answers.
    created_as: &'static str,
    /// The `State` the clock owes this mapping.
    settles_into: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue mapping stating no polling setting",
            function: "esm-window-any-queue-default",
            event_source: QUEUE_SOURCE,
            extras: json!({}),
            created_as: STATE_CREATING,
            settles_into: STATE_ENABLED,
        },
        Row {
            case: "a queue mapping asked to be paused",
            function: "esm-window-any-queue-paused",
            event_source: QUEUE_SOURCE,
            extras: json!({ "Enabled": false }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
        Row {
            case: "a kinesis mapping asked to poll",
            function: "esm-window-any-kinesis-active",
            event_source: KINESIS_SOURCE,
            extras: json!({ "Enabled": true, "StartingPosition": "LATEST" }),
            created_as: STATE_CREATING,
            settles_into: STATE_ENABLED,
        },
        Row {
            case: "a dynamodb stream mapping asked to be paused",
            function: "esm-window-any-dynamodb-paused",
            event_source: DYNAMODB_SOURCE,
            extras: json!({ "Enabled": false, "StartingPosition": "TRIM_HORIZON" }),
            created_as: STATE_DISABLED,
            settles_into: STATE_DISABLED,
        },
    ]
}

/// RULE: a create answers the transitional state where it has a poller to stand up and the
/// terminal state its setting asks for where it has none, and either way the mapping it
/// answers is already there to be changed.
#[tokio::test]
async fn a_create_answers_the_state_its_polling_asks_for_and_withholds_nothing() {
    for row in rows() {
        let case = row.case;
        // One store per row, so each row's update arrives inside that mapping's own window
        // and nothing else has run the clock down for it.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, row.function).await;

        let created = create_mapping(
            &router,
            &create_request(row.function, Some(row.event_source), &row.extras),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: the create must answer 202 Accepted, got {} {}",
            created.status,
            created.text()
        );
        assert_eq!(
            created.string("State"),
            Some(row.created_as.to_string()),
            "case {case:?}: expected the create to answer State {}, got {}",
            row.created_as,
            created.text()
        );
        // The state a create answers is the one these suites state once, read off the
        // request rather than off the answer being checked.
        assert_eq!(
            created_state(&row.extras),
            row.created_as,
            "case {case:?}: the row's created state is the one the rule reads off the request"
        );
        let uuid = created.string("UUID").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a UUID, got {}",
                created.text()
            )
        });

        // Inside the window the create opened, the mapping is already there to be changed:
        // the move out of `Creating` is owed by the clock and withholds nothing from the
        // caller that created it.
        let straight_away = call(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &json!({ "BatchSize": 7 }),
        )
        .await;
        assert_eq!(
            straight_away.status,
            202,
            "case {case:?}: an update inside the create's own window is accepted, got {} {}",
            straight_away.status,
            straight_away.text()
        );
        assert_eq!(
            straight_away.json().get("BatchSize").cloned(),
            Some(json!(7)),
            "case {case:?}: that update must answer the value it stated, got {}",
            straight_away.text()
        );
        let inside = get_mapping(&router, &uuid).await;
        assert_eq!(
            (inside.status, inside.json().get("BatchSize").cloned()),
            (200, Some(json!(7))),
            "case {case:?}: the change made inside the window came out of the store, got {} {}",
            inside.status,
            inside.text()
        );

        // And once the clock has settled the mapping into the state its own setting asked
        // for, a further update is taken just the same.
        await_mapping_state(&router, case, &uuid, row.settles_into).await;
        let accepted = call(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &json!({ "BatchSize": 4 }),
        )
        .await;
        assert_eq!(
            accepted.status,
            202,
            "case {case:?}: a settled mapping takes the update, got {} {}",
            accepted.status,
            accepted.text()
        );
        let read = get_mapping(&router, &uuid).await;
        assert_eq!(
            (read.status, read.json().get("BatchSize").cloned()),
            (200, Some(json!(4))),
            "case {case:?}: the accepted change came out of the store, got {} {}",
            read.status,
            read.text()
        );
    }
}
