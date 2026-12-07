// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the update of a mapping that is still APPLYING a change it already
//! accepted: `UpdateEventSourceMapping` "updates an event source mapping. You can change the
//! function that Lambda invokes, or pause invocation and resume later from the same location."
//!
//! RULE: the one phase a mapping is unavailable to an update in is the phase the modelled
//! refusal pairs with that call — the mapping still being STOOD UP by its own create.
//! `ResourceInUseException` is "The operation conflicts with the resource's availability. For
//! example, you tried to update an event source mapping in the CREATING state, or you tried to
//! delete an event source mapping currently UPDATING"
//! (`smithy_query(query="shape", shape="ResourceInUseException")`, `httpError` 400): the update
//! half of that sentence names `Creating`, where the poller the mapping's settings describe is
//! not standing yet. A mapping that has been stood up and is applying a change it accepted is
//! NOT in that phase, so every further update of it is accepted with 202, stores the members it
//! states and supersedes the change still in flight — a client may therefore tune a mapping
//! over consecutive calls, with no wait of its own between them, and the mapping ends up
//! carrying what the LAST accepted update stated.
//!
//! `ScalingConfig` is the member these rows lean on, because its own documentation gives both a
//! value and the ABSENCE of one a meaning: "(Amazon SQS only) The scaling configuration for the
//! event source. To remove the configuration, pass an empty value"
//! (`smithy_query(query="doc", shape="UpdateEventSourceMappingRequest",
//! member="ScalingConfig")`), with `MaximumConcurrency` `@range(min: 2, max: 1000)`.
//!
//! The rows differ along what the rule generalises over: HOW MANY updates follow one another
//! with no wait (two and three), WHICH members they state (the scaling configuration raised to
//! each end of its published range and then removed, a batch size, a batching window, filter
//! criteria, a pause followed by a reconfiguration), WHICH event source the mapping polls (a
//! queue and both shard sources, whose pollers differ) and whether the create asked for polling
//! or for a pause.
//!
//! Every row drives real HTTP requests through the router — over the ONE mapping harness this
//! binary has, [`crate::event_source_mappings`] — and reads the mapping back through
//! `GetEventSourceMapping` and `ListEventSourceMappings`, so a change that was answered but
//! never persisted fails here. Nothing sleeps for a span of its own: a state a row waits for is
//! waited for by LOOKING until the mapping reports it
//! ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, list_mappings, refusal_message, router_on, settled_state, Answer, DYNAMODB_SOURCE,
    KINESIS_SOURCE, MAPPINGS_URI, QUEUE_SOURCE, STATE_CREATING, STATE_DISABLED, STATE_ENABLED,
};

/// The modelled error a mapping that is being stood up refuses an update with, at HTTP 400,
/// and the whole FIXED sentence it carries
/// (`state::EVENT_SOURCE_MAPPING_UPDATE_IN_USE_MESSAGE`) — written out here so a change to that
/// constant fails this suite.
const RESOURCE_IN_USE: &str = "ResourceInUseException";
/// See [`RESOURCE_IN_USE`].
const UPDATE_IN_USE_MESSAGE: &str = "Cannot update the event source mapping because it is in use.";

/// The ends of the range `ScalingConfig$MaximumConcurrency` publishes
/// (`smithy_query(query="shape", shape="ScalingConfig")`: `@range(min: 2, max: 1000)`), written
/// as the published numbers so a wrong bound fails here.
const CONCURRENCY_FLOOR: i64 = 2;
/// See [`CONCURRENCY_FLOOR`].
const CONCURRENCY_CEILING: i64 = 1000;

/// The states an ACCEPTED update answers until the move the clock owes falls due, from
/// `EventSourceMappingConfiguration$State`: "It can be one of the following: Creating, Enabling,
/// Enabled, Disabling, Disabled, Updating, or Deleting." Which one it is follows from whether
/// the update turned polling on, off, or left it where it was — and none of them withholds the
/// NEXT update, which is what this suite pins.
const ACCEPTED_STATES: [&str; 3] = ["Updating", "Enabling", "Disabling"];

/// `UpdateEventSourceMapping` on the mapping `uuid` names
/// (`PUT /2015-03-31/event-source-mappings/{UUID}`).
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// The member `member` of a reported mapping, as the document carries it — `Value::Null` stands
/// for the member being ABSENT, which is what a removed configuration must report.
fn reported(document: &Value, member: &str) -> Value {
    document.get(member).cloned().unwrap_or(Value::Null)
}

/// One row: a mapping to create, and the updates that follow one another with NO wait in
/// between.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    /// What the create states beside the function and the event source.
    create_extras: Value,
    /// The updates of the row, in order: each body, and the members the mapping must report
    /// once that step has been accepted — `Value::Null` for a member that must be ABSENT.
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
                   and cleared in the next call",
            function: "esm-inflight-clear",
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
                // "To remove the configuration, pass an empty value": the member is gone from
                // the answer and from every later reader.
                (
                    json!({ "ScalingConfig": {} }),
                    vec![("ScalingConfig", Value::Null)],
                ),
            ],
            ends_as: STATE_DISABLED,
        },
        Row {
            case: "a polling queue mapping walked across the published range and then cleared, \
                   three updates deep",
            function: "esm-inflight-range",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "BatchSize": 5 }),
            steps: vec![
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_FLOOR } }),
                    vec![(
                        "ScalingConfig",
                        json!({ "MaximumConcurrency": CONCURRENCY_FLOOR }),
                    )],
                ),
                (
                    json!({ "ScalingConfig": { "MaximumConcurrency": CONCURRENCY_CEILING } }),
                    vec![(
                        "ScalingConfig",
                        json!({ "MaximumConcurrency": CONCURRENCY_CEILING }),
                    )],
                ),
                (
                    json!({ "ScalingConfig": {}, "BatchSize": 9 }),
                    vec![("ScalingConfig", Value::Null), ("BatchSize", json!(9))],
                ),
            ],
            ends_as: STATE_ENABLED,
        },
        Row {
            case: "a polling queue mapping paused and then re-batched in the next call",
            function: "esm-inflight-pause",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "BatchSize": 3 }),
            steps: vec![
                (json!({ "Enabled": false }), vec![("BatchSize", json!(3))]),
                (
                    json!({ "BatchSize": 7, "MaximumBatchingWindowInSeconds": 2 }),
                    vec![
                        ("BatchSize", json!(7)),
                        ("MaximumBatchingWindowInSeconds", json!(2)),
                    ],
                ),
            ],
            ends_as: STATE_DISABLED,
        },
        Row {
            case: "a paused kinesis mapping filtered and then re-batched in the next call",
            function: "esm-inflight-kinesis",
            event_source: KINESIS_SOURCE,
            create_extras: json!({ "Enabled": false, "StartingPosition": "LATEST" }),
            steps: vec![
                (
                    json!({
                        "FilterCriteria": {
                            "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }]
                        },
                    }),
                    vec![(
                        "FilterCriteria",
                        json!({ "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] }),
                    )],
                ),
                (
                    json!({ "BatchSize": 20 }),
                    vec![
                        ("BatchSize", json!(20)),
                        (
                            "FilterCriteria",
                            json!({ "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] }),
                        ),
                    ],
                ),
            ],
            ends_as: STATE_DISABLED,
        },
        Row {
            case: "a polling dynamodb stream mapping given its error handling settings and then \
                   resumed-in-place",
            function: "esm-inflight-dynamodb",
            event_source: DYNAMODB_SOURCE,
            create_extras: json!({ "StartingPosition": "TRIM_HORIZON", "BatchSize": 7 }),
            steps: vec![
                (
                    json!({ "MaximumRetryAttempts": 4, "BisectBatchOnFunctionError": true }),
                    vec![
                        ("MaximumRetryAttempts", json!(4)),
                        ("BisectBatchOnFunctionError", json!(true)),
                    ],
                ),
                (
                    json!({ "Enabled": true, "MaximumRecordAgeInSeconds": 3600 }),
                    vec![
                        ("MaximumRecordAgeInSeconds", json!(3600)),
                        ("MaximumRetryAttempts", json!(4)),
                    ],
                ),
            ],
            ends_as: STATE_ENABLED,
        },
    ]
}

/// Create the row's mapping and answer its UUID, with the window its own create may have
/// opened already waited out: what the updates below meet is the window an ACCEPTED UPDATE
/// opens and nothing else.
async fn given_settled_mapping(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    create_function(router, row.function).await;
    let created = create_mapping(
        router,
        &create_request(row.function, Some(row.event_source), &row.create_extras),
    )
    .await;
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
    await_mapping_state(router, case, &uuid, settled_state(&row.create_extras)).await;
    uuid
}

/// RULE: a mapping that has been stood up takes every further update on the spot — each one is
/// accepted with 202 while the change before it is still being applied, each one's members are
/// what every reader then reports, and an empty `ScalingConfig` removes the member rather than
/// storing a configuration that limits nothing.
#[tokio::test]
async fn consecutive_updates_are_each_taken_without_waiting_for_the_one_before() {
    for row in rows() {
        let case = row.case;
        // One store per row, so the only window these calls can meet is this mapping's own.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let uuid = given_settled_mapping(&router, &row).await;

        assert!(
            row.steps.len() > 1,
            "case {case:?}: a row states at least two consecutive updates"
        );
        for (step, (body, wanted)) in row.steps.iter().enumerate() {
            // No wait of any kind between the steps: the change the step before it accepted is
            // still being applied, which withholds nothing.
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
                    "case {case:?}: step {step} ({body}) must answer {member} as {value}, got {} \
                     in {}",
                    reported(&answer.json(), member),
                    answer.text()
                );
                // And the accepted change is the one an independent read reports straight away,
                // while the move the clock owes is still outstanding.
                let reading = get_mapping(&router, &uuid).await;
                assert_eq!(
                    &reported(&reading.json(), member),
                    value,
                    "case {case:?}: step {step} must leave {member} at {value} for every reader, \
                     got {} in {}",
                    reported(&reading.json(), member),
                    reading.text()
                );
            }
        }

        // The round trip: what the LAST accepted update left the mapping with came out of the
        // store, and the listing reports exactly the same mapping.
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
                "case {case:?}: GetEventSourceMapping must report {member} as {value}, got {} in \
                 {}",
                reported(&reading.json(), member),
                reading.text()
            );
            assert_eq!(
                &reported(&listing, member),
                value,
                "case {case:?}: ListEventSourceMappings must report {member} as {value}, got {} \
                 in {listing}",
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
                "case {case:?}: the settled mapping must still report {member} as {value}, got {} \
                 in {}",
                reported(&settled.json(), member),
                settled.text()
            );
        }
    }
}

/// RULE (the other side of it): the phase the modelled sentence pairs with an update is the
/// mapping being STOOD UP by its own create, so an update inside THAT window is refused with
/// the modelled `ResourceInUseException` and changes nothing — and once the clock has closed it
/// the consecutive updates above are all accepted.
#[tokio::test]
async fn an_update_is_refused_only_while_the_create_is_still_standing_the_mapping_up() {
    for row in rows()
        .into_iter()
        .filter(|row| created_state(&row.create_extras) == STATE_CREATING)
    {
        let case = row.case;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, row.function).await;
        let created = create_mapping(
            &router,
            &create_request(row.function, Some(row.event_source), &row.create_extras),
        )
        .await;
        assert_eq!(
            (created.status, created.string("State")),
            (202, Some(STATE_CREATING.to_string())),
            "case {case:?}: a create that stands a poller up answers {STATE_CREATING}, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created.string("UUID").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create answers a UUID, got {}",
                created.text()
            )
        });

        let (first_body, _) = &row.steps[0];
        let refused = update_mapping(&router, &uuid, first_body).await;
        assert_eq!(
            (refused.status, refused.error_code().contains(RESOURCE_IN_USE)),
            (400, true),
            "case {case:?}: an update inside the create's own window must be refused with \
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

        // Once the mapping reports the state its own setting asked for, the identical update is
        // accepted — and so is the one that follows it with no wait at all.
        await_mapping_state(&router, case, &uuid, settled_state(&row.create_extras)).await;
        for (step, (body, _)) in row.steps.iter().enumerate() {
            let accepted = update_mapping(&router, &uuid, body).await;
            assert_eq!(
                accepted.status,
                202,
                "case {case:?}: step {step} ({body}) must be accepted once the create settled, \
                 got {} {}",
                accepted.status,
                accepted.text()
            );
        }
    }
}
