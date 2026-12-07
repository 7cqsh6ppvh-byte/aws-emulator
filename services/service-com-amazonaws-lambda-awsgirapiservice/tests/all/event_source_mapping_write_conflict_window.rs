// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CONFLICT WINDOW a write of an event source mapping meets.
//!
//! RULE: the phase a mapping is not available to a write in is the phase the modelled refusal
//! pairs with THAT write. `ResourceInUseException` is "The operation conflicts with the
//! resource's availability. For example, you tried to update an event source mapping in the
//! CREATING state, or you tried to delete an event source mapping currently UPDATING"
//! (`smithy_query(query="operation", operation="UpdateEventSourceMapping,\
//! DeleteEventSourceMapping")` binds it to both, at `httpError` 400): an UPDATE conflicts with
//! the mapping still being STOOD UP by its create, and a DELETE with a mapping still applying a
//! change it accepted. So inside the window its own create opened both writes are refused (HTTP
//! 400) and change nothing, and the identical call is accepted once the clock has closed that
//! window — while inside the window an ACCEPTED UPDATE opened the mapping has been stood up, so
//! a further update is TAKEN and supersedes the change in flight and only the delete is
//! refused. Each of the two refusals carries its own FIXED sentence, naming neither the mapping
//! nor the state it is in.
//!
//! Two further halves of the rule are pinned here, because a refusal that is not one is worse
//! than no refusal: the refused update leaves the mapping's stored configuration untouched (an
//! independent `GetEventSourceMapping` still reports the batch size it had), and the refused
//! delete leaves the mapping there to be read.
//!
//! The rows differ along what the rule generalises over: WHICH call opens the window (the
//! create, and an accepted update of a settled mapping), WHICH event source the mapping polls
//! (a queue and both shard sources, whose pollers differ), WHICH member the refused update
//! states (a batch size, a batching window, filter criteria), and WHICH of the two writes
//! arrives inside the window.
//!
//! Every row drives real HTTP requests through the router, over the ONE mapping harness this
//! binary has ([`crate::event_source_mappings`]). Nothing sleeps for a span of its own: every
//! window this suite waits out is waited for by LOOKING until the mapping reports the state the
//! clock owed it ([`crate::event_source_mappings::await_mapping_state`]).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, get_mapping,
    refusal_message, router_on, Answer, DYNAMODB_SOURCE, KINESIS_SOURCE, MAPPINGS_URI,
    QUEUE_SOURCE, STATE_ENABLED,
};

/// The modelled error a write of a mapping that has not settled is refused with
/// (`ResourceInUseException`, `httpError` 400).
const RESOURCE_IN_USE: &str = "ResourceInUseException";

/// The whole sentence an `UpdateEventSourceMapping` refused that way carries — entirely FIXED
/// text (`state::EVENT_SOURCE_MAPPING_UPDATE_IN_USE_MESSAGE`), written out here so a change to
/// that constant fails this suite.
const UPDATE_IN_USE_MESSAGE: &str = "Cannot update the event source mapping because it is in use.";

/// See [`UPDATE_IN_USE_MESSAGE`]: the same, worded for the delete.
const DELETE_IN_USE_MESSAGE: &str = "Cannot delete the event source mapping because it is in use.";

/// The `State` a mapping whose delete was accepted reports, from
/// `EventSourceMappingConfiguration$State`: "It can be one of the following: Creating,
/// Enabling, Enabled, Disabling, Disabled, Updating, or Deleting."
const STATE_DELETING: &str = "Deleting";

/// `UpdateEventSourceMapping` on the mapping `uuid` names
/// (`PUT /2015-03-31/event-source-mappings/{UUID}`).
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// `DeleteEventSourceMapping` on the mapping `uuid` names
/// (`DELETE /2015-03-31/event-source-mappings/{UUID}`).
async fn delete_mapping(router: &MultiServiceRouter, uuid: &str) -> Answer {
    call(
        router,
        "DELETE",
        &format!("{MAPPINGS_URI}/{uuid}"),
        &Value::Null,
    )
    .await
}

/// The `BatchSize` a reading reports, which is the member a refused update may not have
/// moved.
fn batch_size(answer: &Answer) -> Option<i64> {
    answer.json().get("BatchSize").and_then(Value::as_i64)
}

/// Assert `answered` is the modelled in-use refusal carrying `sentence`.
fn assert_in_use(case: &str, what: &str, sentence: &str, answered: &Answer) {
    assert_eq!(
        (answered.status, answered.error_code().contains(RESOURCE_IN_USE)),
        (400, true),
        "case {case:?}: {what} inside the window must be 400 {RESOURCE_IN_USE}, got {} {}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        refusal_message(answered),
        Some(sentence.to_string()),
        "case {case:?}: {what} must carry {sentence:?}, got {}",
        answered.text()
    );
}

/// One row: a mapping on one event source, the update whose values the row writes, and which
/// of the two writes is the one issued inside the window.
struct Row {
    case: &'static str,
    function: &'static str,
    event_source: &'static str,
    /// What the create states beside the function and the event source, so the source's own
    /// required members are stated. Every row states a batch size, which is the member a
    /// refused update may not have moved.
    create_extras: Value,
    /// The batch size the create stated, which every reader must report until an update is
    /// ACCEPTED.
    created_batch_size: i64,
    /// The update the row issues: refused inside the window, accepted outside it.
    update: Value,
    /// The batch size the mapping reports once that update has been accepted.
    updated_batch_size: i64,
}

/// The rows: one per event source, each updating a different member beside the batch size.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue mapping whose batch size an update states",
            function: "esm-window-queue",
            event_source: QUEUE_SOURCE,
            create_extras: json!({ "BatchSize": 3 }),
            created_batch_size: 3,
            update: json!({ "BatchSize": 5 }),
            updated_batch_size: 5,
        },
        Row {
            case: "a kinesis mapping whose batch size and filter criteria an update states",
            function: "esm-window-kinesis",
            event_source: KINESIS_SOURCE,
            create_extras: json!({ "StartingPosition": "LATEST", "BatchSize": 100 }),
            created_batch_size: 100,
            update: json!({
                "BatchSize": 20,
                "FilterCriteria": { "Filters": [{ "Pattern": "{\"eventName\":[\"INSERT\"]}" }] },
            }),
            updated_batch_size: 20,
        },
        Row {
            case: "a dynamodb stream mapping whose batch size and batching window an update \
                   states",
            function: "esm-window-dynamodb",
            event_source: DYNAMODB_SOURCE,
            create_extras: json!({ "StartingPosition": "TRIM_HORIZON", "BatchSize": 7 }),
            created_batch_size: 7,
            update: json!({ "BatchSize": 9, "MaximumBatchingWindowInSeconds": 4 }),
            updated_batch_size: 9,
        },
    ]
}

/// Create the row's mapping and answer its UUID.
async fn given_mapping(router: &MultiServiceRouter, row: &Row) -> String {
    create_function(router, row.function).await;
    let created = create_mapping(
        router,
        &create_request(row.function, Some(row.event_source), &row.create_extras),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "case {:?}: the mapping under test must be created, got {} {}",
        row.case,
        created.status,
        created.text()
    );
    created.string("UUID").unwrap_or_else(|| {
        panic!(
            "case {:?}: the create answers a UUID, got {}",
            row.case,
            created.text()
        )
    })
}

/// RULE: inside the window its own create opened, both writes of a mapping are refused with
/// the modelled in-use error and change nothing — and once the clock has closed that window
/// the identical update is accepted and takes effect, and the identical delete is accepted
/// too.
#[tokio::test]
async fn both_writes_are_refused_inside_the_window_a_create_opened() {
    for row in rows() {
        let case = row.case;
        // One store per row, so the window under test is this mapping's own and nothing else
        // has run the clock down for it.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let uuid = given_mapping(&router, &row).await;

        // The update that arrives before the create has settled is refused, and the mapping's
        // stored configuration is exactly what the create left: the batch size it stated.
        let refused_update = update_mapping(&router, &uuid, &row.update).await;
        assert_in_use(
            case,
            "UpdateEventSourceMapping",
            UPDATE_IN_USE_MESSAGE,
            &refused_update,
        );
        let untouched = get_mapping(&router, &uuid).await;
        assert_eq!(
            (untouched.status, batch_size(&untouched)),
            (200, Some(row.created_batch_size)),
            "case {case:?}: the refused update must leave BatchSize at {}, got {} {}",
            row.created_batch_size,
            untouched.status,
            untouched.text()
        );

        // So is the delete, with its own sentence — and the mapping is still there to read.
        let refused_delete = delete_mapping(&router, &uuid).await;
        assert_in_use(
            case,
            "DeleteEventSourceMapping",
            DELETE_IN_USE_MESSAGE,
            &refused_delete,
        );
        let still_there = get_mapping(&router, &uuid).await;
        assert_eq!(
            (still_there.status, batch_size(&still_there)),
            (200, Some(row.created_batch_size)),
            "case {case:?}: the refused delete must leave the mapping where it was, got {} {}",
            still_there.status,
            still_there.text()
        );

        // Once the mapping reports the state its own polling setting asked for, the identical
        // update is accepted and takes effect.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
        let accepted = update_mapping(&router, &uuid, &row.update).await;
        assert_eq!(
            (accepted.status, batch_size(&accepted)),
            (202, Some(row.updated_batch_size)),
            "case {case:?}: the identical update must be accepted once the mapping settled, \
             got {} {}",
            accepted.status,
            accepted.text()
        );
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            (reading.status, batch_size(&reading)),
            (200, Some(row.updated_batch_size)),
            "case {case:?}: the accepted update must be the one every reader reports, got {} {}",
            reading.status,
            reading.text()
        );

        // And once the window that accepted update opened has closed too, the identical delete
        // is accepted.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
        let deleted = delete_mapping(&router, &uuid).await;
        assert_eq!(
            (deleted.status, deleted.string("State")),
            (202, Some(STATE_DELETING.to_string())),
            "case {case:?}: the identical delete must be accepted once the mapping settled, \
             got {} {}",
            deleted.status,
            deleted.text()
        );
    }
}

/// RULE: the window an ACCEPTED UPDATE opens withholds only the TEARDOWN — the mapping has
/// been stood up, so a second update arriving inside it is taken and supersedes the change
/// still being applied, while the delete is refused with its own sentence and is accepted once
/// the clock has closed the window.
#[tokio::test]
async fn an_accepted_updates_window_withholds_the_delete_and_takes_a_further_update() {
    for row in rows() {
        let case = row.case;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let uuid = given_mapping(&router, &row).await;

        // The window the create opened is waited out, so what the writes below meet is the
        // window the accepted update opens.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
        let admitted = update_mapping(&router, &uuid, &row.update).await;
        assert_eq!(
            admitted.status,
            202,
            "case {case:?}: the update of a settled mapping must be accepted, got {} {}",
            admitted.status,
            admitted.text()
        );

        // A second update inside that window is taken too, and ITS value is the one the
        // mapping carries from then on: the change still being applied is superseded.
        let superseding = update_mapping(
            &router,
            &uuid,
            &json!({ "BatchSize": row.created_batch_size }),
        )
        .await;
        assert_eq!(
            (superseding.status, batch_size(&superseding)),
            (202, Some(row.created_batch_size)),
            "case {case:?}: an update inside the window an accepted update opened must be \
             accepted with the batch size it states, got {} {}",
            superseding.status,
            superseding.text()
        );
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            (reading.status, batch_size(&reading)),
            (200, Some(row.created_batch_size)),
            "case {case:?}: the superseding update must be the one every reader reports, got {} \
             {}",
            reading.status,
            reading.text()
        );

        // The delete, whose own conflict IS that window, is refused with its own sentence.
        let refused_delete = delete_mapping(&router, &uuid).await;
        assert_in_use(
            case,
            "DeleteEventSourceMapping",
            DELETE_IN_USE_MESSAGE,
            &refused_delete,
        );
        let still_there = get_mapping(&router, &uuid).await;
        assert_eq!(
            (still_there.status, batch_size(&still_there)),
            (200, Some(row.created_batch_size)),
            "case {case:?}: the refused delete must leave the mapping where it was, got {} {}",
            still_there.status,
            still_there.text()
        );

        // And once the clock has closed that window the identical delete is accepted.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
        let deleted = delete_mapping(&router, &uuid).await;
        assert_eq!(
            (deleted.status, deleted.string("State")),
            (202, Some(STATE_DELETING.to_string())),
            "case {case:?}: the identical delete must be accepted once the mapping settled, \
             got {} {}",
            deleted.status,
            deleted.text()
        );
    }
}
