// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the call a client makes IMMEDIATELY after `CreateEventSourceMapping`:
//! `UpdateEventSourceMapping` "updates an event source mapping. You can change the function
//! that Lambda invokes, or pause invocation and resume later from the same location."
//!
//! RULE: a mapping whose create has been acknowledged is one the service holds, so the very
//! next call may change it — an update of it is accepted (202), stores every member the
//! request states and supersedes whatever move the clock still owes the mapping, whichever
//! transitional `State` it is reporting while that move is outstanding. A member whose own
//! documentation gives the EMPTY value a meaning is read that way: `ScalingConfig` is
//! "(Amazon SQS only) The scaling configuration for the event source. To remove the
//! configuration, pass an empty value" (`smithy_query(query="doc",
//! shape="UpdateEventSourceMappingRequest", member="ScalingConfig")`), so an empty one removes
//! the member from the answer and from every later reader.
//!
//! What is pinned here, and nowhere else, is that NO WAIT sits between the create and the
//! update: every row sends its updates in the calls straight after the create, so a mapping
//! that withheld itself from its own caller while a move the clock owed was outstanding fails
//! this suite. The rows differ along what the rule generalises over: WHICH members an update
//! states (the Amazon SQS scaling configuration raised, set from none, moved to each end of
//! its published range and removed; a batch size; a resume; a batching window and filter
//! criteria; the stream error-handling settings), WHICH event source the mapping polls (a
//! queue and both shard sources, whose pollers differ), whether the create asked for polling
//! or for a pause, and how many updates follow one another with nothing in between.
//!
//! Every row drives real HTTP requests through the router — over the ONE mapping harness this
//! binary has, [`crate::event_source_mappings`] — and reads the mapping back through
//! `GetEventSourceMapping` and `ListEventSourceMappings`, so a change that was answered but
//! never persisted fails here. Nothing sleeps: the terminal state each row ends on is waited
//! for by LOOKING until the mapping reports it
//! ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, list_mappings, router_on, Answer, DYNAMODB_SOURCE, KINESIS_SOURCE, MAPPINGS_URI,
    QUEUE_SOURCE, STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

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

/// RULE: the call straight after a create reaches a mapping the service holds, so every
/// update of it is accepted, persisted and reported by every reader — and an empty
/// `ScalingConfig` removes the member rather than storing a configuration that limits
/// nothing.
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
        // state — read off the one statement of that rule these suites share rather than off
        // the answer being checked.
        assert_eq!(
            created_state(),
            STATE_CREATING,
            "case {case:?}: a create answers the transitional state"
        );
        assert_eq!(
            (created.status, created.string("State")),
            (202, Some(created_state().to_string())),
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

        // Every step is sent in the call straight after the one before it: nothing waits for
        // the mapping to settle, which is the whole point of this suite.
        assert!(
            !row.steps.is_empty(),
            "case {case:?}: a row states at least one update"
        );
        for (step, (body, wanted)) in row.steps.iter().enumerate() {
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
