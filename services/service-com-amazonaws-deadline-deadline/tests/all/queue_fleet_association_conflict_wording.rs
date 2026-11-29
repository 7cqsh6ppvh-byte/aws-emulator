// SPDX-License-Identifier: CC0-1.0

//! How this service words the refusal of a queue-fleet association's delete.
//!
//! RULE: when `DeleteQueueFleetAssociation` is refused because the association has not
//! stopped, the 409 `ConflictException` states the association's KIND — spelled as the
//! model spells the shape, `QueueFleetAssociation` — and the status the STORED association
//! is in, as the one sentence `QueueFleetAssociation is in <status> status and cannot be
//! deleted.`; the sentence names neither the three ids its path reaches the association by
//! nor the statuses the delete would be accepted in, so nothing in it comes from the
//! request. The model spells the shape but no text
//! (`smithy_query(query="shape", shape="ConflictException")`: `httpError` 409, with
//! `message`, `reason`, `resourceId` and `resourceType` `@required`), so `reason`
//! (`STATUS_CONFLICT`) and the `resourceId`/`resourceType` pair naming the association are
//! asserted here beside the sentence.
//!
//! The rows span the class rather than the one status a divergence was observed in: they are
//! taken from the modelled `QueueFleetAssociationStatus` catalog the crate exports
//! (`QUEUE_FLEET_ASSOCIATION_STATUS_VALUES`, i.e.
//! `smithy_query(query="shape", shape="QueueFleetAssociationStatus")`) minus the one status
//! that holds none of the queue's work, so a value added to the model is covered without
//! this suite being edited. `tests/all/queue_fleet_association.rs` spans what the refusal
//! LEAVES BEHIND and the delete of a stopped association;
//! `tests/all/status_conflict_wording.rs` spans the generic status-conflict sentence this
//! operation does NOT share. What is pinned here is the sentence itself: that it holds for
//! every refused status, that it is identical for two associations of different farms,
//! queues and fleets in the same status, and that a second refused delete answers the very
//! same thing.
//!
//! The harness (`Emulator`) and the fleet and association helpers are the ones the other
//! suites drive the service with, so every call goes through routing, deserialization,
//! constraint validation, the handler and serialization, exactly as the router does in
//! production.

use service_com_amazonaws_deadline_deadline::ops::types::{
    QUEUE_FLEET_ASSOCIATION_STATUS_VALUES, UPDATE_QUEUE_FLEET_ASSOCIATION_STATUS_VALUES,
};

use crate::farm_queue_job::{error_code, string_at, Emulator};
use crate::fleet::create_fleet;
use crate::queue_fleet_association::{
    associate, ask_for_status, association_id, association_path, not_deletable_message,
};

/// The one `QueueFleetAssociationStatus` in which the association holds none of the queue's
/// work on the fleet, and so the one its delete is accepted in
/// (`smithy_query(query="shape", shape="QueueFleetAssociationStatus")`: ACTIVE,
/// STOP_SCHEDULING_AND_COMPLETE_TASKS, STOP_SCHEDULING_AND_CANCEL_TASKS, STOPPED — this is
/// the one `UpdateQueueFleetAssociationStatus` cannot be asked for, because the service
/// reaches it on its own once the drain is done).
const STOPPED: &str = "STOPPED";

/// The statuses a refused delete is asked for in: every modelled `QueueFleetAssociationStatus`
/// other than [`STOPPED`], so the rows follow the model rather than a list kept here.
fn refused_statuses() -> Vec<&'static str> {
    assert!(
        QUEUE_FLEET_ASSOCIATION_STATUS_VALUES.contains(&STOPPED)
            && !UPDATE_QUEUE_FLEET_ASSOCIATION_STATUS_VALUES.contains(&STOPPED),
        "expected {STOPPED:?} to be the modelled status an association is not asked for"
    );
    QUEUE_FLEET_ASSOCIATION_STATUS_VALUES
        .iter()
        .copied()
        .filter(|status| *status != STOPPED)
        .collect()
}

/// The status a read of the association reports, failing the test if it can't be read.
async fn read_status(emulator: &Emulator, farm_id: &str, queue_id: &str, fleet_id: &str) -> String {
    let (got, body) = emulator
        .get(&association_path(farm_id, queue_id, fleet_id))
        .await;
    assert_eq!(
        got, 200,
        "GetQueueFleetAssociation {queue_id}/{fleet_id}: expected 200, got {got} with {body}"
    );
    string_at(&body, "status")
}

/// Stand an association up under `farm_id` and leave it in `status`, returning its queue and
/// fleet ids.
///
/// A created association schedules the queue's work, so the status it is left in is the
/// created one or the one an `UpdateQueueFleetAssociation` asks for; the status is then read
/// back through `GetQueueFleetAssociation`, since the sentence under test quotes the STORED
/// status and not the one this test asked for.
async fn association_in_status(
    emulator: &Emulator,
    farm_id: &str,
    status: &str,
) -> (String, String) {
    let queue_id = emulator.queue(farm_id, status).await;
    let fleet_id = create_fleet(emulator, farm_id, status).await;
    associate(emulator, farm_id, &queue_id, &fleet_id).await;

    if status != "ACTIVE" {
        assert!(
            UPDATE_QUEUE_FLEET_ASSOCIATION_STATUS_VALUES.contains(&status),
            "case {status:?}: expected a modelled status an association can be driven into, \
             got one UpdateQueueFleetAssociation does not accept"
        );
        let (got, body) = ask_for_status(emulator, farm_id, &queue_id, &fleet_id, status).await;
        assert_eq!(
            got, 200,
            "case {status:?}: expected UpdateQueueFleetAssociation to answer 200, got {got} \
             with {body}"
        );
    }

    assert_eq!(
        read_status(emulator, farm_id, &queue_id, &fleet_id).await,
        status,
        "case {status:?}: expected the stored association to be read in this status"
    );
    (queue_id, fleet_id)
}

/// `DELETE` the association of `queue_id` and `fleet_id` under `farm_id`.
async fn delete_association(
    emulator: &Emulator,
    farm_id: &str,
    queue_id: &str,
    fleet_id: &str,
) -> (u16, serde_json::Value) {
    emulator
        .call(
            "DELETE",
            &association_path(farm_id, queue_id, fleet_id),
            None,
            None,
        )
        .await
}

#[tokio::test]
async fn the_refusal_states_the_association_kind_and_the_stored_status() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("conflict wording").await;

    let cases = refused_statuses();
    assert!(
        cases.len() > 1,
        "expected more than one modelled status a delete is refused in, got {cases:?}"
    );

    for case in cases {
        let (queue_id, fleet_id) = association_in_status(&emulator, &farm_id, case).await;

        let (got, body) = delete_association(&emulator, &farm_id, &queue_id, &fleet_id).await;
        assert_eq!(
            (
                got,
                error_code(&body),
                string_at(&body, "message"),
                string_at(&body, "reason"),
                string_at(&body, "resourceType"),
                string_at(&body, "resourceId"),
            ),
            (
                409,
                "ConflictException".to_string(),
                not_deletable_message(case),
                "STATUS_CONFLICT".to_string(),
                "queue-fleet-association".to_string(),
                association_id(&farm_id, &queue_id, &fleet_id),
            ),
            "case {case:?}: expected the association's own refusal sentence beside the \
             modelled conflict members, got {got} with {body}"
        );

        // Nothing in the sentence comes from the request: it names none of the three ids the
        // path reaches the association by, and it lists no status the delete would be
        // accepted in.
        let message = string_at(&body, "message");
        for (level, id) in [
            ("farmId", farm_id.as_str()),
            ("queueId", queue_id.as_str()),
            ("fleetId", fleet_id.as_str()),
        ] {
            assert!(
                !message.contains(id),
                "case {case:?}: expected the sentence not to name the {level} {id}, got \
                 {message:?}"
            );
        }
        assert!(
            !message.contains(STOPPED),
            "case {case:?}: expected the sentence to list no valid status, got {message:?}"
        );

        // A refused delete is not a state change, so asking again answers the very same
        // thing and the association is still readable in the status it was refused in.
        let (again, repeated) = delete_association(&emulator, &farm_id, &queue_id, &fleet_id).await;
        assert_eq!(
            (again, string_at(&repeated, "message")),
            (409, not_deletable_message(case)),
            "case {case:?}: expected a second delete to be refused the same way, got {again} \
             with {repeated}"
        );
        assert_eq!(
            read_status(&emulator, &farm_id, &queue_id, &fleet_id).await,
            case,
            "case {case:?}: expected the refused association to be left in its status"
        );
    }
}

#[tokio::test]
async fn the_refusal_is_worded_the_same_for_every_association_in_a_status() {
    let emulator = Emulator::new();

    // The sentence's one variable part is the status, so two associations of different
    // farms, queues and fleets, refused in the same status, get the SAME message while their
    // `resourceId`s differ: a sentence built from the request's ids could not do this.
    let first_farm = emulator.farm("one farm").await;
    let second_farm = emulator.farm("another farm").await;
    let (first_queue, first_fleet) = association_in_status(&emulator, &first_farm, "ACTIVE").await;
    let (second_queue, second_fleet) =
        association_in_status(&emulator, &second_farm, "ACTIVE").await;
    assert_ne!(
        (&first_farm, &first_queue, &first_fleet),
        (&second_farm, &second_queue, &second_fleet),
        "expected two distinct associations"
    );

    let (first_status, first_body) =
        delete_association(&emulator, &first_farm, &first_queue, &first_fleet).await;
    let (second_status, second_body) =
        delete_association(&emulator, &second_farm, &second_queue, &second_fleet).await;
    assert_eq!(
        (first_status, second_status),
        (409, 409),
        "expected both deletes to be refused, got {first_status} with {first_body} and \
         {second_status} with {second_body}"
    );
    assert_eq!(
        (
            string_at(&first_body, "message"),
            string_at(&second_body, "message")
        ),
        (
            not_deletable_message("ACTIVE"),
            not_deletable_message("ACTIVE")
        ),
        "expected the one sentence for both associations, got {first_body} and {second_body}"
    );
    assert_ne!(
        string_at(&first_body, "resourceId"),
        string_at(&second_body, "resourceId"),
        "expected each refusal to name its own association, got {first_body} and {second_body}"
    );
}
