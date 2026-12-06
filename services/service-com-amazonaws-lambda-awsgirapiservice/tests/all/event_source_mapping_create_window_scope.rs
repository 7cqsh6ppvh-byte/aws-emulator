// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the window a `CreateEventSourceMapping` opens, and for what that
//! window does and does not decide.
//!
//! THE RULE: what a create stands up is the POLLER that reads the event source, and `Enabled`
//! is what asks for that reading ("When true, the event
//! source mapping is active. When false, Lambda pauses polling and invocation. Default:
//! True", `smithy_query(query="doc", shape="CreateEventSourceMappingRequest",
//! member="Enabled")`), so a create that asked to poll answers the transitional `Creating` of
//! the poller being stood up and the CLOCK settles it into `Enabled`, while a create that asked
//! to be paused answers the terminal `Disabled` it asked for. The CONSEQUENCE pinned here is
//! what the window the first kind opens decides: the mapping is not AVAILABLE to be written
//! while it is open, so an update arriving inside it is refused with the modelled
//! `ResourceInUseException` (HTTP 400) and changes nothing, while the identical update is
//! accepted once the mapping reports the state its setting asked for — and a create that
//! opened no window at all, because it asked to be paused, takes that update at once.
//!
//! The rows differ along what the rule generalises over: how `Enabled` is stated (omitted,
//! `true`, `false`) crossed with the event source the mapping polls (a queue and both shard
//! sources, whose pollers differ), and therefore along whether a window is opened at all and
//! which terminal state the clock owes.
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
    get_mapping, refusal_message, router_on, DYNAMODB_SOURCE, KINESIS_SOURCE, MAPPINGS_URI,
    QUEUE_SOURCE, STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

/// The modelled error a write of a mapping that has not settled is refused with, at HTTP 400.
const RESOURCE_IN_USE: &str = "ResourceInUseException";

/// The whole sentence that refusal carries for an UPDATE — entirely fixed text
/// (`state::EVENT_SOURCE_MAPPING_UPDATE_IN_USE_MESSAGE`), written out here so a change to
/// that constant fails this suite.
const UPDATE_IN_USE_MESSAGE: &str = "Cannot update the event source mapping because it is in use.";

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

/// RULE: a create answers the state its polling setting asks for — transitional where it asked
/// to poll, terminal where it asked to be paused — the clock settles the mapping into the state
/// its setting asks for, and the mapping is available to be written exactly outside the
/// transitional window: an update inside it is refused with the modelled
/// `ResourceInUseException` and changes nothing, and the identical one is accepted after it.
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

        // Inside the window the create opened, the mapping is NOT available to be written:
        // the move out of `Creating` is still owed by the clock, which is the conflict with
        // "the resource's availability" `ResourceInUseException` states. A create that opened
        // no window — one that asked to be paused — has nothing outstanding, so the same
        // update is accepted straight away.
        let straight_away = call(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &json!({ "BatchSize": 7 }),
        )
        .await;
        if row.created_as == STATE_CREATING {
            assert_eq!(
                (
                    straight_away.status,
                    straight_away.error_code().contains(RESOURCE_IN_USE)
                ),
                (400, true),
                "case {case:?}: an update inside the create's own window is refused with \
                 {RESOURCE_IN_USE}, got {} {}",
                straight_away.status,
                straight_away.text()
            );
            assert_eq!(
                refusal_message(&straight_away),
                Some(UPDATE_IN_USE_MESSAGE.to_string()),
                "case {case:?}: expected {UPDATE_IN_USE_MESSAGE:?}, got {}",
                straight_away.text()
            );
            // A refused update changes nothing: the batch size it stated is nowhere in the
            // mapping an independent read reports.
            let untouched = get_mapping(&router, &uuid).await;
            assert_ne!(
                untouched.json().get("BatchSize").cloned(),
                Some(json!(7)),
                "case {case:?}: the refused update may not have been applied, got {}",
                untouched.text()
            );
        } else {
            assert_eq!(
                straight_away.status,
                202,
                "case {case:?}: a create that opened no window takes the update at once, got \
                 {} {}",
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
                "case {case:?}: the accepted change came out of the store, got {} {}",
                inside.status,
                inside.text()
            );
        }

        // And once the clock has settled the mapping into the state its own setting asked
        // for, the update is taken — nothing about the request changed.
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
