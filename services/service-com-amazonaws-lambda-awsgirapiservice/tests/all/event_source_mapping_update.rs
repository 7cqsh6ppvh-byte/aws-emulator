// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `UpdateEventSourceMapping`: "Updates an event source mapping. You
//! can change the function that Lambda invokes, or pause invocation and resume later from
//! the same location."
//!
//! The rule under test: an update of a mapping this account holds replaces exactly the
//! members the request states, leaves every member it omits at the value the store holds,
//! and is ACCEPTED rather than applied — the operation answers 202 with the mapping in
//! `Updating`, and the move to the state its `Enabled` setting asks for is owed by the
//! clock. While that move is outstanding the mapping is not available to be written, so of
//! two writers racing one mapping exactly ONE is admitted: the second is refused with the
//! modelled `ResourceInUseException` (HTTP 400), the FIRST writer's change is the one that
//! stands, and the second writer's identical update is accepted once the clock has settled
//! the mapping. A UUID no mapping is held under, and a
//! `FunctionName` that names no function, are refused with the modelled
//! `ResourceNotFoundException` without changing anything.
//!
//! Every row drives real HTTP requests through the router — over the ONE mapping harness
//! this test binary has, [`crate::event_source_mappings`] — and reads the mapping back
//! through `GetEventSourceMapping`, so an update that answered 202 without persisting the
//! change fails here. The rows differ along what the rule generalises over: WHICH members
//! the update states (a batch size, a pause, a filter, a destination, a re-target onto
//! another function, and nothing at all), which event source the mapping polls, and the
//! settings its create stated.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ComAmazonawsLambdaAwsgirapiserviceState;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, created_state,
    get_mapping, router_on, Answer, DYNAMODB_SOURCE, KINESIS_SOURCE, MAPPINGS_URI, QUEUE_SOURCE,
};

/// The `State` a mapping whose accepted update changed its CONFIGURATION carries, from
/// `EventSourceMappingConfiguration$State`: "It can be one of the following: Creating,
/// Enabling, Enabled, Disabling, Disabled, Updating, or Deleting."
const STATE_UPDATING: &str = "Updating";

/// See [`STATE_UPDATING`]: the `State` a mapping whose accepted update RESUMES polling
/// carries until that resume is in force, and the one an accepted PAUSE carries. The call is
/// the one that can "pause invocation and resume later" (`UpdateEventSourceMapping`), so the
/// window each of those changes is applied in is its own and not the configuration one.
const STATE_ENABLING: &str = "Enabling";

/// See [`STATE_ENABLING`].
const STATE_DISABLING: &str = "Disabling";

/// See [`STATE_UPDATING`].
const STATE_ENABLED: &str = "Enabled";

/// See [`STATE_UPDATING`].
const STATE_DISABLED: &str = "Disabled";

/// The terminal `State` the clock settles a mapping created with `extras` into, from the
/// polling setting the request stated: "When true, the event source mapping is active. When
/// false, Lambda pauses polling and invocation. Default: True".
///
/// Stated here from the REQUEST, independently of the store's own resolution of the same
/// rule, so that these assertions check the emulator rather than restate it.
fn created_settles_into(extras: &Value) -> &'static str {
    if extras.get("Enabled").and_then(Value::as_bool) == Some(false) {
        STATE_DISABLED
    } else {
        STATE_ENABLED
    }
}

/// The modelled error a write of a mapping that has not settled is refused with, at HTTP 400,
/// and the whole FIXED sentence it carries for an update
/// (`state::EVENT_SOURCE_MAPPING_UPDATE_IN_USE_MESSAGE`), written out here so a change to
/// that constant fails this suite.
const RESOURCE_IN_USE: &str = "ResourceInUseException";
/// See [`RESOURCE_IN_USE`].
const UPDATE_IN_USE_MESSAGE: &str = "Cannot update the event source mapping because it is in use.";

/// A UUID of the length `UUIDString` requires (`@length(min: 36, max: 36)`) that no mapping
/// is held under.
const UNHELD_UUID: &str = "11111111-2222-3333-4444-555555555555";

/// `UpdateEventSourceMapping` on the mapping `uuid` names.
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// `DeleteEventSourceMapping` on the mapping `uuid` names.
async fn delete_mapping(router: &MultiServiceRouter, uuid: &str) -> Answer {
    call(
        router,
        "DELETE",
        &format!("{MAPPINGS_URI}/{uuid}"),
        &Value::Null,
    )
    .await
}

/// The stored `(batch size, function arn)` of the mapping `uuid` names.
///
/// The STATE is deliberately not among them: it is owed by the clock, so a read of the
/// raw record reports whatever the last API call materialised, which is not what an
/// unchanged mapping means. The state is asserted through the API, which materialises
/// first.
fn stored(engine: &Arc<engine::InMemoryEngine>, uuid: &str) -> Option<(i32, String)> {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let store = state.lock();
    store
        .event_source_mappings
        .get(uuid)
        .map(|mapping| (mapping.batch_size, mapping.function_arn.clone()))
}

/// One update row: what the mapping was created with, what the update states, and which
/// members must have changed afterwards.
struct UpdateCase {
    name: &'static str,
    function: &'static str,
    event_source: &'static str,
    create_extras: Value,
    update: Value,
    /// The members the mapping must report afterwards, each as `(member, value)`.
    expected: Vec<(&'static str, Value)>,
    /// The transitional state the accepted update reports until the clock makes the move
    /// out of it due: the pause's and the resume's own, or the configuration one.
    accepted_as: &'static str,
    /// The state the mapping settles into once the clock makes the move due.
    settles_into: &'static str,
}

/// The rows. Each states a different subset of the updatable members over a different
/// starting mapping, on a different event source.
fn update_cases() -> Vec<UpdateCase> {
    vec![
        UpdateCase {
            name: "the batch size alone, on a queue mapping",
            function: "esm-up-batch",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "BatchSize": 5 }),
            update: json!({ "BatchSize": 9 }),
            expected: vec![("BatchSize", json!(9))],
            accepted_as: STATE_UPDATING,
            settles_into: STATE_ENABLED,
        },
        UpdateCase {
            name: "a pause, which the mapping settles into",
            function: "esm-up-pause",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "BatchSize": 5 }),
            update: json!({ "Enabled": false }),
            expected: vec![("BatchSize", json!(5))],
            accepted_as: STATE_DISABLING,
            settles_into: STATE_DISABLED,
        },
        UpdateCase {
            name: "a resume of a mapping created paused",
            function: "esm-up-resume",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "Enabled": false, "BatchSize": 3 }),
            update: json!({ "Enabled": true }),
            expected: vec![("BatchSize", json!(3))],
            accepted_as: STATE_ENABLING,
            settles_into: STATE_ENABLED,
        },
        UpdateCase {
            name: "filter criteria and a batching window, on a kinesis mapping",
            function: "esm-up-filter",
            event_source: KINESIS_SOURCE,
            create_extras: json!({ "StartingPosition": "LATEST", "BatchSize": 100 }),
            update: json!({
                "FilterCriteria": { "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] },
                "MaximumBatchingWindowInSeconds": 30,
            }),
            expected: vec![
                ("MaximumBatchingWindowInSeconds", json!(30)),
                (
                    "FilterCriteria",
                    json!({ "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] }),
                ),
            ],
            accepted_as: STATE_UPDATING,
            settles_into: STATE_ENABLED,
        },
        UpdateCase {
            name: "the stream error-handling settings, on a dynamodb mapping",
            function: "esm-up-stream",
            event_source: DYNAMODB_SOURCE,
            create_extras: json!({ "StartingPosition": "TRIM_HORIZON" }),
            update: json!({
                "MaximumRetryAttempts": 4,
                "MaximumRecordAgeInSeconds": 3600,
                "BisectBatchOnFunctionError": true,
                "ParallelizationFactor": 3,
            }),
            expected: vec![
                ("MaximumRetryAttempts", json!(4)),
                ("MaximumRecordAgeInSeconds", json!(3600)),
                ("BisectBatchOnFunctionError", json!(true)),
                ("ParallelizationFactor", json!(3)),
            ],
            accepted_as: STATE_UPDATING,
            settles_into: STATE_ENABLED,
        },
        UpdateCase {
            name: "no updatable member at all, which only re-accepts the mapping",
            function: "esm-up-nothing",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "BatchSize": 7 }),
            update: json!({}),
            expected: vec![("BatchSize", json!(7))],
            accepted_as: STATE_UPDATING,
            settles_into: STATE_ENABLED,
        },
    ]
}

#[tokio::test]
async fn an_update_replaces_the_members_it_states_and_settles_by_the_clock() {
    for case in update_cases() {
        let label = case.name;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, case.function).await;

        let created = create_mapping(
            &router,
            &create_request(case.function, Some(case.event_source), &case.create_extras),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {label:?}: the mapping under test must be created, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {label:?}: the create answers a UUID"));
        let arn = created
            .string("EventSourceMappingArn")
            .unwrap_or_else(|| panic!("case {label:?}: the create answers an ARN"));

        // A create is accepted rather than applied, so what it answers is the transitional
        // state where it has a poller to stand up, and the state its setting asks for where it
        // has none. What this row then drives is the update of the mapping once the clock has
        // settled it, so the state the settled mapping reports is waited for rather than raced.
        let created_as = created_state(&case.create_extras);
        assert_eq!(
            created.string("State"),
            Some(created_as.to_string()),
            "case {label:?}: the create must answer {created_as}, got {}",
            created.text()
        );

        // The settle out of the create window is owed by the CLOCK, so this waits for the
        // mapping to REPORT the state its create asked for rather than for a span of its own.
        await_mapping_state(
            &router,
            label,
            &uuid,
            created_settles_into(&case.create_extras),
        )
        .await;
        let updated = update_mapping(&router, &uuid, &case.update).await;
        assert_eq!(
            updated.status,
            202,
            "case {label:?}: expected the modelled 202 from UpdateEventSourceMapping, got {} {}",
            updated.status,
            updated.text()
        );
        assert_eq!(
            (
                updated.string("State"),
                updated.string("UUID"),
                updated.string("EventSourceMappingArn"),
                updated.string("EventSourceArn"),
            ),
            (
                Some(case.accepted_as.to_string()),
                Some(uuid.clone()),
                Some(arn.clone()),
                Some(case.event_source.to_string()),
            ),
            "case {label:?}: the update must answer the stored mapping as {}, got {}",
            case.accepted_as,
            updated.text()
        );
        for (member, value) in &case.expected {
            assert_eq!(
                updated.json().get(*member),
                Some(value),
                "case {label:?}: expected {member} to report {value}, got {}",
                updated.text()
            );
        }

        // Read back: the update persisted what it answered, still in the transitional state
        // of the change it accepted until the clock makes the move due.
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            (reading.status, reading.string("State")),
            (200, Some(case.accepted_as.to_string())),
            "case {label:?}: the mapping must read back as {} before the settle is due, got {} {}",
            case.accepted_as,
            reading.status,
            reading.text()
        );
        for (member, value) in &case.expected {
            assert_eq!(
                reading.json().get(*member),
                Some(value),
                "case {label:?}: GetEventSourceMapping must report the stored {member}, got {}",
                reading.text()
            );
        }

        // And once it is due, the mapping is in the state its `Enabled` setting asks for.
        await_mapping_state(&router, label, &uuid, case.settles_into).await;
    }
}

/// RULE: of two writers racing one mapping exactly one is admitted — the first update is
/// accepted and the second, arriving while that change is still being applied, is refused
/// with the modelled `ResourceInUseException` and changes nothing — and the refused writer's
/// identical update is accepted once the clock has settled the mapping.
#[tokio::test]
async fn of_two_writers_racing_one_mapping_exactly_one_is_admitted() {
    // Each row sends two updates of one mapping with no settle in between. They differ in
    // what the two writers ask for, so which change stands is observable in the stored
    // mapping rather than only in the status codes.
    for (label, function, first, second) in [
        (
            "two writers setting different batch sizes",
            "esm-race-batch",
            json!({ "BatchSize": 2 }),
            json!({ "BatchSize": 8 }),
        ),
        (
            "one writer pausing, one re-batching",
            "esm-race-mixed",
            json!({ "Enabled": false }),
            json!({ "BatchSize": 6 }),
        ),
    ] {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, function).await;
        let created = create_mapping(
            &router,
            &create_request(function, Some(QUEUE_SOURCE), &json!({ "BatchSize": 4 })),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {label:?}: the mapping under test must be created, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {label:?}: the create answers a UUID"));
        await_mapping_state(&router, label, &uuid, STATE_ENABLED).await;

        // The first writer is admitted; what it asked for is in the answer and in the store.
        let admitted = update_mapping(&router, &uuid, &first).await;
        assert_eq!(
            admitted.status,
            202,
            "case {label:?}: the first writer of a settled mapping is admitted, got {} {}",
            admitted.status,
            admitted.text()
        );
        let after_first = stored(&engine, &uuid)
            .unwrap_or_else(|| panic!("case {label:?}: the mapping must still be held"));

        // The second writer arrives while that change is still being applied, so it is
        // refused — and the first writer's mapping is left exactly as it was.
        let refused = update_mapping(&router, &uuid, &second).await;
        assert_eq!(
            (refused.status, refused.error_code().contains(RESOURCE_IN_USE)),
            (400, true),
            "case {label:?}: the second writer must be refused with {RESOURCE_IN_USE}, got {} {}",
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused
                .string("message")
                .or_else(|| refused.string("Message")),
            Some(UPDATE_IN_USE_MESSAGE.to_string()),
            "case {label:?}: expected {UPDATE_IN_USE_MESSAGE:?}, got {}",
            refused.text()
        );
        assert_eq!(
            stored(&engine, &uuid),
            Some(after_first.clone()),
            "case {label:?}: the refused update must change nothing, expected {after_first:?}"
        );
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            reading.json().get("BatchSize").and_then(Value::as_i64),
            Some(i64::from(after_first.0)),
            "case {label:?}: an independent read must still report the first writer's batch \
             size {}, got {}",
            after_first.0,
            reading.text()
        );

        // And once the clock has settled the mapping, the refused writer's IDENTICAL update is
        // accepted and stands — nothing about the request changed.
        await_mapping_state(
            &router,
            label,
            &uuid,
            created_settles_into(&first),
        )
        .await;
        let accepted = update_mapping(&router, &uuid, &second).await;
        assert_eq!(
            accepted.status,
            202,
            "case {label:?}: the identical update must be accepted once the mapping settled, \
             got {} {}",
            accepted.status,
            accepted.text()
        );
        let last_batch_size = i32::try_from(
            accepted
                .json()
                .get("BatchSize")
                .and_then(Value::as_i64)
                .unwrap_or_default(),
        )
        .unwrap_or_default();
        let held = stored(&engine, &uuid)
            .unwrap_or_else(|| panic!("case {label:?}: the mapping must still be held"));
        assert_eq!(
            held.0, last_batch_size,
            "case {label:?}: the stored mapping must be the admitted writer's, got {held:?}"
        );
    }
}

#[tokio::test]
async fn an_update_of_a_mapping_that_cannot_take_one_is_refused() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, "esm-up-refusals").await;
    create_function(&router, "esm-up-target").await;
    let created = create_mapping(
        &router,
        &create_request(
            "esm-up-refusals",
            Some(QUEUE_SOURCE),
            &json!({ "BatchSize": 4 }),
        ),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "the mapping under test must be created, got {} {}",
        created.status,
        created.text()
    );
    let uuid = created
        .string("UUID")
        .unwrap_or_else(|| panic!("the create answers a UUID"));
    // The settle out of `Creating` is owed by the CLOCK, so the suite waits for the mapping to
    // REPORT it rather than for a span of its own: what the rows below exercise is the refusal
    // of a settled mapping.
    await_mapping_state(
        &router,
        "a queue mapping settling out of its create",
        &uuid,
        STATE_ENABLED,
    )
    .await;
    let before = stored(&engine, &uuid).expect("the mapping is held");

    // A UUID nothing is held under, and a re-target onto a function that does not exist.
    // A mapping is addressed by its own identifier, so the refusal for a UUID that names
    // none is the fixed `ResourceNotFoundException` sentence rather than the resource
    // named back; a `FunctionName` the caller chose IS named back.
    for (label, target_uuid, body, code, expected_message) in [
        (
            "a uuid no mapping is held under",
            UNHELD_UUID.to_string(),
            json!({ "BatchSize": 2 }),
            "ResourceNotFoundException",
            "The resource you requested does not exist.".to_string(),
        ),
        (
            "a re-target onto a function that does not exist",
            uuid.clone(),
            json!({ "FunctionName": "esm-up-absent" }),
            "ResourceNotFoundException",
            "Function not found: arn:aws:lambda:us-east-1:000000000000:function:esm-up-absent"
                .to_string(),
        ),
    ] {
        let answer = update_mapping(&router, &target_uuid, &body).await;
        assert_eq!(
            answer.status,
            404,
            "case {label:?}: expected 404 from UpdateEventSourceMapping, got {} {}",
            answer.status,
            answer.text()
        );
        assert!(
            answer.error_code().contains(code),
            "case {label:?}: expected {code}, got {}",
            answer.error_code()
        );
        assert_eq!(
            answer
                .string("message")
                .or_else(|| answer.string("Message")),
            Some(expected_message.clone()),
            "case {label:?}: expected the message {expected_message:?}, got {}",
            answer.text()
        );
    }
    assert_eq!(
        stored(&engine, &uuid),
        Some(before.clone()),
        "a refused update must leave the mapping exactly as it was, got {:?}",
        stored(&engine, &uuid)
    );

    // A re-target that DOES name a function moves the mapping onto it.
    let retargeted = update_mapping(
        &router,
        &uuid,
        &json!({ "FunctionName": "esm-up-target" }),
    )
    .await;
    assert_eq!(
        retargeted.status,
        202,
        "a re-target onto a function that exists must be accepted, got {} {}",
        retargeted.status,
        retargeted.text()
    );
    let after = stored(&engine, &uuid).expect("the mapping is held");
    assert_eq!(
        after.1, "arn:aws:lambda:us-east-1:000000000000:function:esm-up-target",
        "the mapping must report the function it was re-targeted onto, got {after:?}"
    );

    // And a mapping whose deletion has been accepted is no longer a mapping to change: the
    // teardown is under way, so its UUID answers the modelled not-found. The re-target above
    // has to have settled first, which the mapping itself reports.
    await_mapping_state(
        &router,
        "a re-targeted mapping settling out of its update",
        &uuid,
        STATE_ENABLED,
    )
    .await;
    let deleted = delete_mapping(&router, &uuid).await;
    assert_eq!(
        deleted.status,
        202,
        "the delete must be accepted, got {} {}",
        deleted.status,
        deleted.text()
    );
    let while_deleting = update_mapping(&router, &uuid, &json!({ "BatchSize": 3 })).await;
    assert_eq!(
        while_deleting.status,
        404,
        "an update of a mapping being deleted is refused, got {} {}",
        while_deleting.status,
        while_deleting.text()
    );
    assert!(
        while_deleting
            .error_code()
            .contains("ResourceNotFoundException"),
        "expected ResourceNotFoundException, got {}",
        while_deleting.error_code()
    );
}
