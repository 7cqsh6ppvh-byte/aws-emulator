// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the calls a client makes right after `CreateEventSourceMapping`:
//! `UpdateEventSourceMapping` "updates an event source mapping. You can change the function
//! that Lambda invokes, or pause invocation and resume later from the same location."
//!
//! RULE: a mapping is available to be updated except while its own create is still STANDING IT
//! UP — an update sent inside that window is refused with the modelled `ResourceInUseException`
//! (HTTP 400) and changes nothing, which is the phase the model's own sentence pairs with this
//! call ("you tried to update an event source mapping in the CREATING state"), while a create
//! that stood no poller up (one that asked for polling to be paused) opens no such window and
//! takes the update in the very next call. Each accepted update stores every member the request
//! states and answers the transitional `State` of the change it accepted. A member whose own
//! documentation gives the EMPTY value a meaning is read that way: `ScalingConfig` is
//! "(Amazon SQS only) The scaling configuration for the event source. To remove the
//! configuration, pass an empty value" (`smithy_query(query="doc",
//! shape="UpdateEventSourceMappingRequest", member="ScalingConfig")`), so an empty one removes
//! the member from the answer and from every later reader.
//!
//! What is pinned here is the pair of answers that window decides, over a run of updates: the
//! refusal inside the window a create opened, and the acceptance of the same request outside
//! it. The rows differ along what the rule generalises over: WHICH members an update
//! states (the Amazon SQS scaling configuration raised, set from none, moved to each end of
//! its published range and removed; a batch size; a resume; a batching window and filter
//! criteria; the stream error-handling settings), WHICH event source the mapping polls (a
//! queue and both shard sources, whose pollers differ), whether the create asked for polling
//! or for a pause, and how many updates follow one another.
//!
//! Every row drives real HTTP requests through the router — over the ONE mapping harness this
//! binary has, [`crate::event_source_mappings`] — and reads the mapping back through
//! `GetEventSourceMapping` and `ListEventSourceMappings`, so a change that was answered but
//! never persisted fails here. Nothing sleeps: every state a row waits for is waited for by
//! LOOKING until the mapping reports it
//! ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, list_mappings, refusal_message, router_on, settled_state, Answer, DYNAMODB_SOURCE,
    KINESIS_SOURCE, MAPPINGS_URI, QUEUE_SOURCE, STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

/// The modelled error a write of a mapping that has not settled is refused with, at HTTP 400,
/// and the whole FIXED sentence it carries for an update
/// (`state::EVENT_SOURCE_MAPPING_UPDATE_IN_USE_MESSAGE`), written out here so a change to that
/// constant fails this suite.
const RESOURCE_IN_USE: &str = "ResourceInUseException";
/// See [`RESOURCE_IN_USE`].
const UPDATE_IN_USE_MESSAGE: &str = "Cannot update the event source mapping because it is in use.";

/// The ends of the range `ScalingConfig$MaximumConcurrency` publishes
/// (`smithy_query(query="shape", shape="MaximumConcurrency")`: `@range(min: 2, max: 1000)`),
/// written as the published numbers so a wrong bound fails here.
const CONCURRENCY_FLOOR: i64 = 2;
/// See [`CONCURRENCY_FLOOR`].
const CONCURRENCY_CEILING: i64 = 1000;

/// The transitional states an ACCEPTED update reports until the move the clock owes falls
/// due, from `EventSourceMappingConfiguration$State`: "It can be one of the following:
/// Creating, Enabling, Enabled, Disabling, Disabled, Updating, or Deleting." Which one it is
/// follows from whether the update turned polling on, off, or left it where it was.
const ACCEPTED_STATES: [&str; 3] = ["Updating", "Enabling", "Disabling"];

/// `UpdateEventSourceMapping` on the mapping `uuid` names.
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// The member `member` of a reported mapping, as the document carries it — `Value::Null`
/// stands for the member being ABSENT, which is what a removed configuration must report.
fn reported(document: &Value, member: &str) -> Value {
    document.get(member).cloned().unwrap_or(Value::Null)
}

/// One row: a mapping to create, the updates that follow it with no wait in between, and the
/// terminal state its polling setting ends up asking for.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    /// What the create states beside the function and the event source.
    create_extras: Value,
    /// The updates of the row, in order: each body, and the members the mapping must report
    /// once that step has been accepted — `Value::Null` for a member that must be absent.
    /// Every step is asserted, so a handler that dropped one of a run fails here.
    steps: Vec<(Value, Vec<(&'static str, Value)>)>,
    /// The `State` the clock owes the mapping once every step has been accepted, read off the
    /// polling setting the LAST call that stated one asked for.
    ends_as: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a paused queue mapping whose scaling configuration is raised off the floor \
                   and then removed",
            function: "esm-after-create-clear",
            event_source: QUEUE_SOURCE,
            create_extras: json!({
                "Enabled": false,
                "BatchSize": 4,
                "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_FLOOR },
            }),
            steps: vec![
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": 777 } }),
                    vec![("ScalingConfig", json!({ "MaximumConcurrency": 777 }))],
                ),
                (
                    json!({ "ScalingConfig": {} }),
                    vec![("ScalingConfig", Value::Null)],
                ),
            ],
            ends_as: STATE_DISABLED,
        },
        Row {
            case: "a polling queue mapping given the scaling configuration its create stated \
                   none of, at the ceiling of its range",
            function: "esm-after-create-ceiling",
            event_source: QUEUE_SOURCE,
            create_extras: json!({}),
            steps: vec![(
                json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_CEILING } }),
                vec![(
                    "ScalingConfig",
                    json!({ "MaximumConcurrency": CONCURRENCY_CEILING }),
                )],
            )],
            ends_as: STATE_ENABLED,
        },
        Row {
            case: "a paused queue mapping moved to the floor of the range and re-batched",
            function: "esm-after-create-floor",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "Enabled": false, "BatchSize": 4 }),
            steps: vec![
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_FLOOR } }),
                    vec![(
                        "ScalingConfig",
                        json!({ "MaximumConcurrency": CONCURRENCY_FLOOR }),
                    )],
                ),
                (
                    json!({ "BatchSize": 9 }),
                    vec![
                        ("BatchSize", json!(9)),
                        (
                            "ScalingConfig",
                            json!({ "MaximumConcurrency": CONCURRENCY_FLOOR }),
                        ),
                    ],
                ),
            ],
            ends_as: STATE_DISABLED,
        },
        Row {
            case: "a queue mapping cleared of a scaling configuration it never carried",
            function: "esm-after-create-clear-none",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "Enabled": false }),
            steps: vec![(
                json!({ "ScalingConfig": {} }),
                vec![("ScalingConfig", Value::Null)],
            )],
            ends_as: STATE_DISABLED,
        },
        Row {
            case: "a paused queue mapping resumed and then re-batched",
            function: "esm-after-create-resume",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "Enabled": false, "BatchSize": 4 }),
            steps: vec![
                (json!({ "Enabled": true }), vec![("BatchSize", json!(4))]),
                (json!({ "BatchSize": 6 }), vec![("BatchSize", json!(6))]),
            ],
            ends_as: STATE_ENABLED,
        },
        Row {
            case: "a kinesis mapping filtered and given a batching window",
            function: "esm-after-create-kinesis",
            event_source: KINESIS_SOURCE,
            create_extras: json!({ "StartingPosition": "LATEST", "BatchSize": 100 }),
            steps: vec![(
                json!({
                    "MaximumBatchingWindowInSeconds": 30,
                    "FilterCriteria": { "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] },
                }),
                vec![
                    ("MaximumBatchingWindowInSeconds", json!(30)),
                    (
                        "FilterCriteria",
                        json!({ "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] }),
                    ),
                ],
            )],
            ends_as: STATE_ENABLED,
        },
        Row {
            case: "a paused dynamodb stream mapping given its error handling settings",
            function: "esm-after-create-dynamodb",
            event_source: DYNAMODB_SOURCE,
            create_extras: json!({ "Enabled": false, "StartingPosition": "TRIM_HORIZON" }),
            steps: vec![(
                json!({
                    "MaximumRetryAttempts": 4,
                    "MaximumRecordAgeInSeconds": 3600,
                    "BisectBatchOnFunctionError": true,
                }),
                vec![
                    ("MaximumRetryAttempts", json!(4)),
                    ("MaximumRecordAgeInSeconds", json!(3600)),
                    ("BisectBatchOnFunctionError", json!(true)),
                ],
            )],
            ends_as: STATE_DISABLED,
        },
    ]
}

/// RULE: the window a create opened is what decides whether the next call may change the
/// mapping — an update inside it is refused and changes nothing, and outside it every update
/// is accepted, persisted and reported by every reader, an empty `ScalingConfig` removing the
/// member rather than storing a configuration that limits nothing.
#[tokio::test]
async fn a_mapping_takes_an_update_in_the_calls_straight_after_its_create() {
    for row in rows() {
        let case = row.case;
        // One store per row, so each row's updates arrive while that mapping's own move out
        // of the state its create answered is still outstanding.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, row.function).await;

        let created = create_mapping(
            &router,
            &create_request(row.function, Some(row.event_source), &row.create_extras),
        )
        .await;
        // The create is accepted rather than applied, so what it answers is the transitional
        // state where it has a poller to stand up and the state its setting asks for where it
        // has none — read off the one statement of that rule these suites share rather than
        // off the answer being checked.
        assert_eq!(
            (created.status, created.string("State")),
            (202, Some(created_state(&row.create_extras).to_string())),
            "case {case:?}: the mapping under test must be created, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created.string("UUID").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a UUID, got {}",
                created.text()
            )
        });

        assert!(
            !row.steps.is_empty(),
            "case {case:?}: a row states at least one update"
        );

        // A create that stood a poller up left a move the clock owes outstanding, so an update
        // sent inside that window is refused and changes nothing — while a create that stood
        // none up has no window at all, so its first step below is taken in the very next
        // call.
        if created_state(&row.create_extras) == STATE_CREATING {
            let refused = update_mapping(&router, &uuid, &row.steps[0].0).await;
            assert_eq!(
                (refused.status, refused.error_code().contains(RESOURCE_IN_USE)),
                (400, true),
                "case {case:?}: an update inside the create's window must be refused with \
                 {RESOURCE_IN_USE}, got {} {}",
                refused.status,
                refused.text()
            );
            assert_eq!(
                refusal_message(&refused),
                Some(UPDATE_IN_USE_MESSAGE.to_string()),
                "case {case:?}: expected {UPDATE_IN_USE_MESSAGE:?}, got {}",
                refused.text()
            );
            let untouched = get_mapping(&router, &uuid).await;
            assert_eq!(
                untouched.string("State"),
                Some(STATE_CREATING.to_string()),
                "case {case:?}: the refused update may not have moved the mapping, got {}",
                untouched.text()
            );
        }

        // Each step follows the settle of the one before it: the state the mapping settles
        // into is waited for by LOOKING for it.
        let mut settled_as = settled_state(&row.create_extras);
        for (step, (body, wanted)) in row.steps.iter().enumerate() {
            await_mapping_state(&router, case, &uuid, settled_as).await;
            let answer = update_mapping(&router, &uuid, body).await;
            assert_eq!(
                answer.status,
                202,
                "case {case:?}: step {step} ({body}) must be accepted with 202, got {} {}",
                answer.status,
                answer.text()
            );
            let answered_state = answer.string("State").unwrap_or_default();
            assert!(
                ACCEPTED_STATES.contains(&answered_state.as_str()),
                "case {case:?}: step {step} must answer one of {ACCEPTED_STATES:?}, got \
                 {answered_state:?} in {}",
                answer.text()
            );
            for (member, value) in wanted {
                assert_eq!(
                    &reported(&answer.json(), member),
                    value,
                    "case {case:?}: step {step} ({body}) must answer {member} as {value}, got \
                     {} in {}",
                    reported(&answer.json(), member),
                    answer.text()
                );
            }
            // A step that states the polling setting decides the state the mapping settles
            // into; every other step leaves it where it found it.
            if let Some(polling) = body.get("Enabled").and_then(Value::as_bool) {
                settled_as = if polling {
                    STATE_ENABLED
                } else {
                    STATE_DISABLED
                };
            }
        }

        // The round trip: what the run left the mapping with came out of the store, and the
        // listing reports exactly the same mapping.
        let wanted = row
            .steps
            .last()
            .map(|(_, wanted)| wanted.clone())
            .unwrap_or_default();
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            reading.status,
            200,
            "case {case:?}: the mapping must read back, got {} {}",
            reading.status,
            reading.text()
        );
        let listed = list_mappings(&router, &format!("FunctionName={}", row.function)).await;
        let listing = listed
            .mappings()
            .into_iter()
            .find(|mapping| mapping.get("UUID").and_then(Value::as_str) == Some(uuid.as_str()))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the listing must report this mapping, got {}",
                    listed.text()
                )
            });
        for (member, value) in &wanted {
            assert_eq!(
                &reported(&reading.json(), member),
                value,
                "case {case:?}: GetEventSourceMapping must report {member} as {value}, got {} \
                 in {}",
                reported(&reading.json(), member),
                reading.text()
            );
            assert_eq!(
                &reported(&listing, member),
                value,
                "case {case:?}: ListEventSourceMappings must report {member} as {value}, got \
                 {} in {listing}",
                reported(&listing, member)
            );
        }

        // And the move the clock owes still falls due: the mapping settles into the state the
        // last polling setting asked for, carrying every change the run made.
        await_mapping_state(&router, case, &uuid, row.ends_as).await;
        let settled = get_mapping(&router, &uuid).await;
        for (member, value) in &wanted {
            assert_eq!(
                &reported(&settled.json(), member),
                value,
                "case {case:?}: the settled mapping must still report {member} as {value}, got \
                 {} in {}",
                reported(&settled.json(), member),
                settled.text()
            );
        }
    }
}
