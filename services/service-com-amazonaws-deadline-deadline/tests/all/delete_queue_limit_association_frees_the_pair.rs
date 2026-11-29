// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for WHAT `DeleteQueueLimitAssociation` takes out of this service's
//! store: the record of the one pair its path names, and with it every consequence of that
//! pair being held.
//!
//! The rules under test:
//!
//! * a delete removes the association's stored record, so the pair is free again: a later
//!   `CreateQueueLimitAssociation` of the same queue and limit is accepted and reports a
//!   fresh association — `ACTIVE`, with no `updatedAt`/`updatedBy` left over from the stop
//!   that preceded the delete — and so is an association of a DIFFERENT limit carrying the
//!   same `amountRequirementName`, which is refused while the pair is still held;
//! * a delete takes only the pair its path names: every other association of the same queue,
//!   and the same limit's associations with other queues, are left exactly as they were, so
//!   the limit stays undeletable while any of them is held.
//!
//! The harness (`Emulator`), the association, limit, delete and poll helpers are the ones the
//! other suites drive the service with, so every call goes through routing, deserialization,
//! constraint validation, the handler and serialization, exactly as the router does in
//! production.

use crate::delete_queue_limit_association::{delete_association, delete_limit};
use crate::farm_queue_job::{caller, error_code, string_at, Emulator};
use crate::limit::create_limit;
use crate::queue_limit_association::{
    associate, associate_ok, association_path, limit_body, read_association,
};
use crate::update_queue_limit_association::{
    instant_at, poll_until_status, update, ACTIVE, STOPPED,
};

/// Stop the association of `queue_id` and `limit_id` the documented way — ask for `stop`
/// through `UpdateQueueLimitAssociation`, poll the read until it reports `STOPPED` — and then
/// delete it, failing the test unless the delete is accepted with the modelled empty response.
async fn stop_then_delete(
    emulator: &Emulator,
    case: &str,
    farm_id: &str,
    queue_id: &str,
    limit_id: &str,
    stop: &str,
) {
    update(emulator, case, farm_id, queue_id, limit_id, stop).await;
    poll_until_status(emulator, case, farm_id, queue_id, limit_id, STOPPED).await;
    let (got, body) = delete_association(emulator, farm_id, queue_id, limit_id).await;
    assert_eq!(
        got, 200,
        "case {case:?}: expected the stopped association to be deleted, got {got} with {body}"
    );
    assert!(
        body.is_null() || body.as_object().is_some_and(|members| members.is_empty()),
        "case {case:?}: expected an empty DeleteQueueLimitAssociation response, got {body}"
    );
}

/// Assert the read of the three ids is the 404 this service gives for an association it does
/// not hold.
async fn assert_unheld(emulator: &Emulator, case: &str, farm_id: &str, queue: &str, limit: &str) {
    let (got, body) = emulator
        .get(&association_path(farm_id, queue, limit))
        .await;
    assert_eq!(
        (got, error_code(&body)),
        (404, "ResourceNotFoundException".to_string()),
        "case {case:?}: expected the deleted pair to be unheld, got {got} with {body}"
    );
}

#[tokio::test]
async fn deleting_an_association_frees_the_pair_it_named() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("freed by the delete").await;

    // The rule: the delete removes the stored record, so what the held pair ruled out is
    // possible again. The rows differ along which stop took the association to `STOPPED`,
    // along the `amountRequirementName` the limits declare (an ordinary one, the empty name
    // and one at the modelled `AmountRequirementName, len ..1024` maximum) and along what is
    // associated once the delete has landed: the very same limit, or a different limit whose
    // requirement name clashes with the deleted one's.
    let cases: Vec<(&str, &str, String, bool)> = vec![
        (
            "the same limit again, after a complete-tasks stop",
            "STOP_LIMIT_USAGE_AND_COMPLETE_TASKS",
            "amount.maya".to_string(),
            true,
        ),
        (
            "the same limit again, after a cancel-tasks stop",
            "STOP_LIMIT_USAGE_AND_CANCEL_TASKS",
            String::new(),
            true,
        ),
        (
            "another limit of the same requirement name, after a complete-tasks stop",
            "STOP_LIMIT_USAGE_AND_COMPLETE_TASKS",
            "amount.nuke".to_string(),
            false,
        ),
        (
            "another limit of a maximum-length requirement name, after a cancel-tasks stop",
            "STOP_LIMIT_USAGE_AND_CANCEL_TASKS",
            "r".repeat(1024),
            false,
        ),
    ];

    for (case, stop, requirement_name, the_same_limit) in &cases {
        let queue_id = emulator.queue(&farm_id, case).await;
        let held = create_limit(&emulator, &farm_id, limit_body("Held", requirement_name)).await;
        let clashing =
            create_limit(&emulator, &farm_id, limit_body("Clashing", requirement_name)).await;
        associate_ok(&emulator, &farm_id, &queue_id, &held).await;
        let before = read_association(&emulator, &farm_id, &queue_id, &held).await;

        // While the pair is held the queue takes no second association for the same
        // requirement name: that refusal is what the delete has to free.
        let (got, body) = associate(&emulator, &farm_id, &queue_id, &clashing).await;
        assert_eq!(
            (got, error_code(&body)),
            (400, "ValidationException".to_string()),
            "case {case:?}: expected a clashing requirement name to be refused while the pair \
             is held, got {got} with {body}"
        );

        stop_then_delete(&emulator, case, &farm_id, &queue_id, &held, stop).await;
        assert_unheld(&emulator, case, &farm_id, &queue_id, &held).await;

        // The pair is free: the association this row asks for is accepted now.
        let wanted = if *the_same_limit { &held } else { &clashing };
        associate_ok(&emulator, &farm_id, &queue_id, wanted).await;

        // And it is a FRESH association, carrying nothing of the one that was deleted: the
        // stop that preceded the delete left no update members behind.
        let after = read_association(&emulator, &farm_id, &queue_id, wanted).await;
        assert_eq!(
            (
                string_at(&after, "queueId"),
                string_at(&after, "limitId"),
                string_at(&after, "status"),
                string_at(&after, "createdBy"),
                after.get("updatedAt").cloned(),
                after.get("updatedBy").cloned(),
            ),
            (
                queue_id.clone(),
                wanted.clone(),
                ACTIVE.to_string(),
                caller(),
                None,
                None,
            ),
            "case {case:?}: expected a fresh association with no trace of the deleted one, got \
             {after}"
        );
        let created_before = instant_at(case, &before, "createdAt");
        let created_after = instant_at(case, &after, "createdAt");
        assert!(
            created_after.as_secs_f64() >= created_before.as_secs_f64(),
            "case {case:?}: expected the fresh association's createdAt at or after the deleted \
             one's, got {:?} then {:?}",
            string_at(&before, "createdAt"),
            string_at(&after, "createdAt")
        );

        // Associating the clashing limit did not bring the deleted pair back.
        if !*the_same_limit {
            assert_unheld(&emulator, case, &farm_id, &queue_id, &held).await;
        }
    }
}

#[tokio::test]
async fn a_delete_takes_only_the_pair_its_path_names() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("one pair only").await;
    let queue_id = emulator.queue(&farm_id, "the queue deleted from").await;
    let other_queue = emulator.queue(&farm_id, "another holder").await;

    // The limits one queue holds at once, each declaring its own requirement name; every one
    // of them is also associated with a second queue, so the rows span both ways a pair can
    // sit beside the deleted one: same queue/other limit, and same limit/other queue.
    let limits: Vec<(&str, String)> = vec![
        (
            "the limit associated first",
            create_limit(&emulator, &farm_id, limit_body("First", "amount.maya")).await,
        ),
        (
            "the limit whose association is deleted",
            create_limit(&emulator, &farm_id, limit_body("Deleted", "amount.nuke")).await,
        ),
        (
            "the limit associated last",
            create_limit(&emulator, &farm_id, limit_body("Last", "amount.houdini")).await,
        ),
    ];
    for (_, limit_id) in &limits {
        associate_ok(&emulator, &farm_id, &queue_id, limit_id).await;
        associate_ok(&emulator, &farm_id, &other_queue, limit_id).await;
    }
    let (deleted_case, deleted) = &limits[1];

    stop_then_delete(
        &emulator,
        deleted_case,
        &farm_id,
        &queue_id,
        deleted,
        "STOP_LIMIT_USAGE_AND_COMPLETE_TASKS",
    )
    .await;
    assert_unheld(&emulator, deleted_case, &farm_id, &queue_id, deleted).await;

    for (case, limit_id) in &limits {
        if limit_id != deleted {
            let held = read_association(&emulator, &farm_id, &queue_id, limit_id).await;
            assert_eq!(
                (
                    string_at(&held, "status"),
                    held.get("updatedAt").cloned(),
                    held.get("updatedBy").cloned(),
                ),
                (ACTIVE.to_string(), None, None),
                "case {case:?}: expected the queue's other association to be untouched, got \
                 {held}"
            );
        }
        let elsewhere = read_association(&emulator, &farm_id, &other_queue, limit_id).await;
        assert_eq!(
            (
                string_at(&elsewhere, "status"),
                elsewhere.get("updatedAt").cloned(),
                elsewhere.get("updatedBy").cloned(),
            ),
            (ACTIVE.to_string(), None, None),
            "case {case:?}: expected the other queue's association to be untouched, got \
             {elsewhere}"
        );
    }

    // The other queue still references the deleted pair's limit, so the limit itself cannot
    // go yet: the delete removed one reference, not the limit's associations as a whole.
    let (got, body) = delete_limit(&emulator, &farm_id, deleted).await;
    assert_eq!(
        got, 409,
        "expected the limit to stay blocked while another queue is associated with it, got \
         {got} with {body}"
    );
}
