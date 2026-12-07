// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHEN an event source mapping is available to be updated:
//! `UpdateEventSourceMapping` "updates an event source mapping. You can change the function
//! that Lambda invokes, or pause invocation and resume later from the same location."
//!
//! RULE: the ONE state a mapping this account holds is not available to take an update in is
//! the state its own create answered with while it stands the mapping's poller up. That is the
//! state the modelled refusal pairs with this call: `ResourceInUseException` is "The operation
//! conflicts with the resource's availability. For example, you tried to update an event source
//! mapping in the CREATING state, or you tried to delete an event source mapping currently
//! UPDATING." An update arriving there is refused with that error (HTTP 400) carrying the fixed
//! sentence `Cannot update the event source mapping because it is in use.`, nothing is changed,
//! and the IDENTICAL update is accepted once the clock has closed that window. In every OTHER
//! state the mapping has been stood up — including the ones it reports while applying a change
//! it already accepted — so the update is taken and supersedes that change.
//!
//! The scaling configuration is the member these rows state, because its own documentation
//! gives both a value and the ABSENCE of one a meaning: `ScalingConfig$MaximumConcurrency`
//! "limits the number of concurrent instances that the Amazon SQS event source can invoke"
//! inside the range it publishes, and `ScalingConfig` is "(Amazon SQS only) The scaling
//! configuration for the event source. To remove the configuration, pass an empty value" —
//! so an update may raise it, lower it, or remove it altogether.
//!
//! Every row drives real HTTP requests through the router — over the ONE mapping harness this
//! binary has, [`crate::event_source_mappings`] — and reads the mapping back through
//! `GetEventSourceMapping`, so a change that was answered but never persisted, or one a
//! refusal left behind, fails here.
//! The rows differ along what the rule generalises over: WHICH state the mapping is in when
//! the update arrives (each of the model's seven, bar the one a delete owns), whether the
//! mapping was created polling or paused, how many updates follow one another, and which
//! value the scaling configuration is moved to — each end of its published range, a value
//! inside it, and no value at all.
//!
//! Nothing here sleeps: a window the CLOCK closes is opened and closed by moving the stored
//! due instant, which is what the clock itself would do.
//!
//! What the neighbouring suites already cover, so the overlap here is deliberate:
//! [`crate::event_source_mapping_created_polling_window`] takes an update after waiting the
//! create's own window out and [`crate::event_source_mapping_reconfiguration`] drives runs of
//! updates over a mapping that was created POLLING and then settled, while
//! [`crate::event_source_mapping_update_after_create`] meets the refusal inside that window
//! over the real clock. What is pinned only here is the SCOPE of the rule — every state the
//! model enumerates, bar the one a delete owns — and a run of updates over a mapping created
//! PAUSED.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ComAmazonawsLambdaAwsgirapiserviceState;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, refusal_message, router_on, Answer, MAPPINGS_URI, QUEUE_SOURCE, STATE_CREATING,
    STATE_DISABLED, STATE_ENABLED,
};

/// The modelled error a write of a mapping that has not settled is refused with, at HTTP 400,
/// and the whole FIXED sentence it carries for an update
/// (`state::EVENT_SOURCE_MAPPING_UPDATE_IN_USE_MESSAGE`) — written out here so a change to
/// that constant fails this suite.
const RESOURCE_IN_USE: &str = "ResourceInUseException";
/// See [`RESOURCE_IN_USE`].
const UPDATE_IN_USE_MESSAGE: &str = "Cannot update the event source mapping because it is in use.";

/// The states `EventSourceMappingConfiguration$State` enumerates beside the three the
/// harness already names: "It can be one of the following: Creating, Enabling, Enabled,
/// Disabling, Disabled, Updating, or Deleting."
const STATE_UPDATING: &str = "Updating";
/// See [`STATE_UPDATING`].
const STATE_ENABLING: &str = "Enabling";
/// See [`STATE_UPDATING`].
const STATE_DISABLING: &str = "Disabling";

/// The ends of the range `ScalingConfig$MaximumConcurrency` publishes
/// (`smithy_query(query="shape", shape="ScalingConfig")`: `@range(min: 2, max: 1000)`),
/// written as the published numbers rather than as a crate constant so a wrong bound fails
/// here.
const CONCURRENCY_FLOOR: i64 = 2;
/// See [`CONCURRENCY_FLOOR`].
const CONCURRENCY_CEILING: i64 = 1000;

/// How far ahead of a request the instant a held transitional window closes at is put, so
/// the window is open for every call a row makes without the row waiting for anything.
const HELD_WINDOW: Duration = Duration::from_secs(600);

/// `UpdateEventSourceMapping` on the mapping `uuid` names.
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// The `UUID` an answer that created a mapping carries.
fn uuid_of(case: &str, answer: &Answer) -> String {
    answer
        .string("UUID")
        .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", answer.text()))
}

/// The `ScalingConfig` a reading reports, as the document carries it — `Value::Null` stands
/// for the member being absent, which is what a removed configuration must report.
fn scaling_config(answer: &Answer) -> Value {
    answer
        .json()
        .get("ScalingConfig")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Put the stored mapping `uuid` names into `state`, with its polling as `enabled` says, and
/// hold it there: the instant the clock would close a transitional window at is put
/// [`HELD_WINDOW`] ahead, so the state under test is the one every request of the row reaches.
///
/// This is the one place these rows reach the store directly. A mapping only ever reports
/// `Creating`, `Enabling`, `Disabling` or `Updating` for the fraction of a second its own
/// create or update leaves it in, so a row that asserted on that window by racing it would
/// assert on how fast the host runs; writing the state and its due instant is what the clock
/// does, and leaves the request path untouched.
fn hold_mapping_in(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    uuid: &str,
    state: &str,
    enabled: bool,
) {
    let held = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = held.lock();
    let record = store
        .event_source_mappings
        .get_mut(uuid)
        .unwrap_or_else(|| panic!("case {case:?}: the mapping {uuid} must be stored"));
    record.state = state.to_string();
    record.enabled = enabled;
    record.settled_due = SystemTime::now() + HELD_WINDOW;
}

/// Make the move out of the mapping's transitional state DUE, so the next call materialises
/// it exactly as it would once the clock had reached the stored instant.
fn close_the_window(engine: &Arc<engine::InMemoryEngine>, case: &str, uuid: &str) {
    let held = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = held.lock();
    let record = store
        .event_source_mappings
        .get_mut(uuid)
        .unwrap_or_else(|| panic!("case {case:?}: the mapping {uuid} must be stored"));
    record.settled_due = SystemTime::now() - Duration::from_secs(1);
}

/// One row of [`an_update_is_refused_only_in_the_state_the_create_stands_the_mapping_up_in`]: a
/// state the mapping is held in when the identical update arrives.
struct StateCase {
    name: &'static str,
    function: &'static str,
    /// The `State` the mapping is held in.
    held_in: &'static str,
    /// Whether polling is on while it is held there, which is what the state it settles into
    /// follows from.
    enabled: bool,
    /// Whether that state is the one the mapping's poller is still being STOOD UP in, which is
    /// the one state that withholds an update.
    withholds_update: bool,
}

/// The rows: every state the model enumerates except `Deleting`, which is a mapping on its
/// way out and answers the not-found of a mapping this account no longer holds.
fn state_cases() -> Vec<StateCase> {
    vec![
        StateCase {
            name: "a mapping still being stood up by its own create",
            function: "esm-avail-creating",
            held_in: STATE_CREATING,
            enabled: true,
            withholds_update: true,
        },
        StateCase {
            name: "a mapping that is polling",
            function: "esm-avail-enabled",
            held_in: STATE_ENABLED,
            enabled: true,
            withholds_update: false,
        },
        StateCase {
            name: "a mapping whose polling is paused",
            function: "esm-avail-disabled",
            held_in: STATE_DISABLED,
            enabled: false,
            withholds_update: false,
        },
        StateCase {
            name: "a mapping still applying a configuration change it accepted",
            function: "esm-avail-updating",
            held_in: STATE_UPDATING,
            enabled: true,
            withholds_update: false,
        },
        StateCase {
            name: "a mapping still being resumed",
            function: "esm-avail-enabling",
            held_in: STATE_ENABLING,
            enabled: true,
            withholds_update: false,
        },
        StateCase {
            name: "a mapping still being paused",
            function: "esm-avail-disabling",
            held_in: STATE_DISABLING,
            enabled: false,
            withholds_update: false,
        },
    ]
}

/// The update every row of that table sends: one value of the scaling configuration, inside
/// the range the member publishes, so the only thing that differs between the rows is the
/// state the mapping is in.
fn raise_to_the_ceiling() -> Value {
    json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_CEILING } })
}

/// RULE: a mapping still being stood up by its own create refuses the update with the modelled
/// `ResourceInUseException` and keeps every member it had, while one in any other state — the
/// two terminal ones and the three a change it already accepted is being applied in — takes the
/// identical update, persists it and answers 202 — and the refused update is taken as soon as
/// the clock has closed the create's window.
#[tokio::test]
async fn an_update_is_refused_only_in_the_state_the_create_stands_the_mapping_up_in() {
    for case in state_cases() {
        let label = case.name;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, case.function).await;

        let created = create_mapping(
            &router,
            &create_request(
                case.function,
                Some(QUEUE_SOURCE),
                &json!({
                    "BatchSize": 4,
                    "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_FLOOR },
                }),
            ),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {label:?}: the mapping under test must be created, got {} {}",
            created.status,
            created.text()
        );
        let uuid = uuid_of(label, &created);
        hold_mapping_in(&engine, label, &uuid, case.held_in, case.enabled);

        let answer = update_mapping(&router, &uuid, &raise_to_the_ceiling()).await;
        if case.withholds_update {
            assert_eq!(
                (answer.status, answer.error_code().contains(RESOURCE_IN_USE)),
                (400, true),
                "case {label:?}: an update in {} must be refused with {RESOURCE_IN_USE}, got \
                 {} {}",
                case.held_in,
                answer.status,
                answer.text()
            );
            assert_eq!(
                refusal_message(&answer),
                Some(UPDATE_IN_USE_MESSAGE.to_string()),
                "case {label:?}: expected {UPDATE_IN_USE_MESSAGE:?}, got {}",
                answer.text()
            );
            // A refused update changes nothing: an independent read still reports the
            // configuration the create stated.
            let untouched = get_mapping(&router, &uuid).await;
            assert_eq!(
                (untouched.status, scaling_config(&untouched)),
                (200, json!({ "MaximumConcurrency": CONCURRENCY_FLOOR })),
                "case {label:?}: the refused update must leave the stored configuration \
                 alone, got {} {}",
                untouched.status,
                untouched.text()
            );
        } else {
            assert_eq!(
                answer.status,
                202,
                "case {label:?}: an update in {} must be accepted, got {} {}",
                case.held_in,
                answer.status,
                answer.text()
            );
            assert_eq!(
                scaling_config(&answer),
                json!({ "MaximumConcurrency": CONCURRENCY_CEILING }),
                "case {label:?}: the accepted update must answer the raised configuration, got \
                 {} in {}",
                scaling_config(&answer),
                answer.text()
            );
        }

        // Once the move the clock owes is due, the mapping is in the state its own polling
        // setting asks for — and the IDENTICAL update is taken there, whichever state the row
        // held it in.
        close_the_window(&engine, label, &uuid);
        let settled_into = if case.enabled {
            STATE_ENABLED
        } else {
            STATE_DISABLED
        };
        let settled = get_mapping(&router, &uuid).await;
        assert_eq!(
            (settled.status, settled.string("State")),
            (200, Some(settled_into.to_string())),
            "case {label:?}: expected {settled_into} once the move was due, got {} {}",
            settled.status,
            settled.text()
        );
        let accepted = update_mapping(&router, &uuid, &raise_to_the_ceiling()).await;
        assert_eq!(
            accepted.status,
            202,
            "case {label:?}: the identical update must be accepted once the mapping settled, \
             got {} {}",
            accepted.status,
            accepted.text()
        );

        // The round trip: the value the mapping ends up with came out of the store, and the
        // one its create stated is gone.
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            (reading.status, scaling_config(&reading)),
            (200, json!({ "MaximumConcurrency": CONCURRENCY_CEILING })),
            "case {label:?}: the mapping must read back with the raised configuration, got {} {}",
            reading.status,
            reading.text()
        );
        assert_ne!(
            scaling_config(&reading),
            json!({ "MaximumConcurrency": CONCURRENCY_FLOOR }),
            "case {label:?}: the configuration the create stated may not survive the update, \
             got {}",
            reading.text()
        );
    }
}

/// One row of [`a_mapping_created_paused_takes_its_scaling_updates_straight_away`]: what the
/// create states, the updates that follow it with no wait in between, and the scaling
/// configuration the mapping must end up reporting.
struct PausedCase {
    name: &'static str,
    function: &'static str,
    /// The scaling configuration the create states, or `None` for a create that states none.
    created_with: Option<i64>,
    /// The updates of the run, in order: each body, and the `ScalingConfig` the mapping must
    /// report once that step has been accepted — `Value::Null` for the member being ABSENT.
    /// Every step is asserted, so a handler that dropped one of a pair fails here.
    steps: Vec<(Value, Value)>,
}

/// The rows: a scaling configuration set from nothing, raised, lowered, set at each end of
/// its published range, and removed — including a removal of a configuration there never was.
fn paused_cases() -> Vec<PausedCase> {
    vec![
        PausedCase {
            name: "a configuration at the floor of its range raised to a value inside it",
            function: "esm-paused-raise",
            created_with: Some(CONCURRENCY_FLOOR),
            steps: vec![(
                json!({ "ScalingConfig": { "MaximumConcurrency": 777 } }),
                json!({ "MaximumConcurrency": 777 }),
            )],
        },
        PausedCase {
            name: "a configuration the create stated none of, set to the floor of its range",
            function: "esm-paused-set",
            created_with: None,
            steps: vec![(
                json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_FLOOR } }),
                json!({ "MaximumConcurrency": CONCURRENCY_FLOOR }),
            )],
        },
        PausedCase {
            name: "a configuration raised to the ceiling of its range and then lowered again",
            function: "esm-paused-ceiling",
            created_with: Some(CONCURRENCY_FLOOR),
            steps: vec![
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_CEILING } }),
                    json!({ "MaximumConcurrency": CONCURRENCY_CEILING }),
                ),
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": 50 } }),
                    json!({ "MaximumConcurrency": 50 }),
                ),
            ],
        },
        PausedCase {
            name: "a configuration raised and then removed, which is the empty value",
            function: "esm-paused-clear",
            created_with: Some(CONCURRENCY_FLOOR),
            steps: vec![
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": 777 } }),
                    json!({ "MaximumConcurrency": 777 }),
                ),
                // "To remove the configuration, pass an empty value": the mapping then has no
                // scaling configuration at all, exactly as one created without one.
                (json!({ "ScalingConfig": {} }), Value::Null),
            ],
        },
        PausedCase {
            name: "a removal of a configuration the mapping never carried",
            function: "esm-paused-clear-none",
            created_with: None,
            steps: vec![(json!({ "ScalingConfig": {} }), Value::Null)],
        },
    ]
}

/// RULE: a create that asks for polling to be PAUSED stands no poller up, so the mapping it
/// answers is already in the paused state its setting asks for — "when false, Lambda pauses
/// polling and invocation" — from which every
/// update of it is accepted; and the value each update states is what every later reader
/// reports, the empty scaling configuration removing the member altogether.
#[tokio::test]
async fn a_mapping_created_paused_takes_its_scaling_updates_straight_away() {
    for case in paused_cases() {
        let label = case.name;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, case.function).await;

        let mut extras = json!({ "Enabled": false, "BatchSize": 4 });
        if let Some(concurrency) = case.created_with {
            extras["ScalingConfig"] = json!({ "MaximumConcurrency": concurrency });
        }
        let created = create_mapping(
            &router,
            &create_request(case.function, Some(QUEUE_SOURCE), &extras),
        )
        .await;
        // A create answers the state its polling setting asks for, read
        // off the one statement of that rule these suites share ([`created_state`]) rather
        // than off the answer being checked.
        let answered_state = created_state(&extras);
        assert_eq!(
            answered_state, STATE_DISABLED,
            "case {label:?}: a create with polling off answers {STATE_DISABLED}"
        );
        assert_eq!(
            (created.status, created.string("State")),
            (202, Some(answered_state.to_string())),
            "case {label:?}: a paused create must answer 202 and {answered_state}, got {} {}",
            created.status,
            created.text()
        );
        let uuid = uuid_of(label, &created);
        // The paused state the create answered is the one the store holds, and it is the one
        // every later reader reports: the run looks again until the mapping reports it
        // ([`await_mapping_state`]) rather than sleeping for any span.
        await_mapping_state(&router, label, &uuid, STATE_DISABLED).await;

        // Each update follows the settled mapping, so each one must be accepted on the spot,
        // and EVERY step's answer is asserted — the answer
        // is read back out of what was stored, so a step whose value never landed fails here.
        assert!(
            !case.steps.is_empty(),
            "case {label:?}: a row states at least one update"
        );
        for (step, (body, wanted)) in case.steps.iter().enumerate() {
            // Each step is sent once the mapping has settled, so what each one meets is the
            // paused state alone. The state is waited for by LOOKING for it. Steps that follow
            // one another with NO wait, meeting the window the step before opened, are
            // [`crate::event_source_mapping_update_supersedes_a_change_in_flight`].
            await_mapping_state(&router, label, &uuid, STATE_DISABLED).await;
            let answer = update_mapping(&router, &uuid, body).await;
            assert_eq!(
                answer.status,
                202,
                "case {label:?}: step {step} ({body}) must be accepted, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                &scaling_config(&answer),
                wanted,
                "case {label:?}: step {step} ({body}) must answer ScalingConfig as {wanted}, \
                 got {} in {}",
                scaling_config(&answer),
                answer.text()
            );
        }

        // The round trip: what the run left the mapping with came out of the store.
        let expected = case
            .steps
            .last()
            .map(|(_, wanted)| wanted.clone())
            .unwrap_or(Value::Null);
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            (reading.status, scaling_config(&reading)),
            (200, expected.clone()),
            "case {label:?}: expected ScalingConfig to report {expected}, got {} in {}",
            scaling_config(&reading),
            reading.text()
        );
        // And the rest of the mapping is where the create left it: an update states the
        // members it changes and no other.
        assert_eq!(
            reading.json().get("BatchSize").cloned(),
            Some(json!(4)),
            "case {label:?}: the batch size the create stated must stand, got {}",
            reading.text()
        );
    }
}
