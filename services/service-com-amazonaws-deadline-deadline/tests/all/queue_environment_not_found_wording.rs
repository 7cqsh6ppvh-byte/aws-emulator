// SPDX-License-Identifier: CC0-1.0

//! How this service words a queue environment it does not hold.
//!
//! RULE: a queue environment is not reachable by an id of its own — the model reaches it
//! only through its queue
//! (`smithy_query(query="operation", operation="GetQueueEnvironment")`: `GET
//! /2023-10-12/farms/{farmId}/queues/{queueId}/environments/{queueEnvironmentId}`) — so this
//! service names it as a COMPOSITE resource: the refusal reports the kind `queue-env` and
//! identifies the resource by the queue id and the environment id OF THE REQUEST PATH, each
//! single-quoted and joined by ` / `, inside the one missing-resource sentence this service
//! words every refusal with:
//!
//! ```text
//! Resource of type queue-env with id '<queueId>' / '<queueEnvironmentId>' does not exist.
//! ```
//!
//! The only variable parts are the two ids, both taken from the request; the kind is not the
//! `/environments/` segment of the path, and the id is not the environment's alone. The model
//! documents `resourceType` only as "The type of the resource that couldn't be found" and
//! enumerates no values (`smithy_query(query="shape", shape="ResourceNotFoundException")`:
//! `httpError` 404 with `message`, `resourceId` and `resourceType` all `@required`), so the
//! token and the sentence the service answers with are the contract a client matches on.
//!
//! The rows span what the rule generalises over: the id values (three hex suffixes), how the
//! environment came to be absent (never created, and created then deleted), which queue of
//! the path is addressed (the queue that holds it, a sibling queue of the same farm, another
//! farm's queue), and which farm. The last rows are what shows the ids come from the REQUEST:
//! a stored environment addressed through a queue that does not hold it is named by the queue
//! the caller asked about, not by its owner.
//!
//! The harness (`Emulator`) is the one every other suite in this target drives the service
//! with, so every call goes through routing, deserialization, constraint validation, the
//! handler and serialization, exactly as the router does in production.

use std::collections::BTreeSet;

use serde_json::json;

use crate::farm_queue_job::{absent_id, error_code, string_at, Emulator};
use crate::resource_not_found_wording::not_found_message;

/// `resourceType` this service reports for a queue environment: its own token for the kind,
/// as the responses recorded from it spell it.
pub(crate) const RESOURCE_TYPE_QUEUE_ENVIRONMENT: &str = "queue-env";

/// `resourceId` this service reports for a queue environment: the two ids of its path that
/// identify it, each single-quoted and joined by ` / `.
///
/// `pub(crate)` so every suite in this test target names the composite resource from the one
/// place rather than spelling the join out again.
pub(crate) fn queue_environment_resource_id(queue_id: &str, queue_environment_id: &str) -> String {
    format!("'{queue_id}' / '{queue_environment_id}'")
}

fn environments_path(farm_id: &str, queue_id: &str) -> String {
    format!("/2023-10-12/farms/{farm_id}/queues/{queue_id}/environments")
}

fn environment_path(farm_id: &str, queue_id: &str, queue_environment_id: &str) -> String {
    format!(
        "{}/{queue_environment_id}",
        environments_path(farm_id, queue_id)
    )
}

/// An Open Job Description environment template naming the environment it describes.
fn json_template(name: &str) -> String {
    json!({
        "specificationVersion": "environment-2023-09",
        "environment": {"name": name, "variables": {"SEAT": "1"}},
    })
    .to_string()
}

/// Create one environment under `farm_id`/`queue_id` and return the id it minted.
async fn create_environment(emulator: &Emulator, farm_id: &str, queue_id: &str, name: &str) -> String {
    let (status, body) = emulator
        .post(
            &environments_path(farm_id, queue_id),
            json!({
                "priority": 5,
                "templateType": "JSON",
                "template": json_template(name),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "CreateQueueEnvironment ({name}): expected 200, got {status} with {body}"
    );
    string_at(&body, "queueEnvironmentId")
}

/// One row: the farm, queue and environment the request addresses.
struct Row {
    case: &'static str,
    farm_id: String,
    queue_id: String,
    queue_environment_id: String,
}

#[tokio::test]
async fn a_missing_queue_environment_is_named_by_its_queue_and_its_own_id() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("Queue-env farm").await;
    let queue_id = emulator.queue(&farm_id, "holding queue").await;
    let sibling_queue_id = emulator.queue(&farm_id, "sibling queue").await;
    let other_farm_id = emulator.farm("Other queue-env farm").await;
    let other_farms_queue_id = emulator.queue(&other_farm_id, "elsewhere").await;

    let held = create_environment(&emulator, &farm_id, &queue_id, "Held").await;
    let deleted = create_environment(&emulator, &farm_id, &queue_id, "Deleted").await;
    let (status, body) = emulator
        .call(
            "DELETE",
            &environment_path(&farm_id, &queue_id, &deleted),
            None,
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "DeleteQueueEnvironment: expected 200, got {status} with {body}"
    );

    // Every id is well formed for its modelled `^queueenv-[0-9a-f]{32}$` label pattern, so
    // the boundary validator passes the request and the handler is what decides the outcome.
    let zeroes = absent_id("queueenv", &"0".repeat(32));
    let effs = absent_id("queueenv", &"f".repeat(32));
    let mixed = absent_id("queueenv", "0123456789abcdef0123456789abcdef");

    let rows = vec![
        Row {
            case: "an environment id nothing ever held, all-zero suffix",
            farm_id: farm_id.clone(),
            queue_id: queue_id.clone(),
            queue_environment_id: zeroes,
        },
        Row {
            case: "an environment id nothing ever held, all-f suffix",
            farm_id: farm_id.clone(),
            queue_id: queue_id.clone(),
            queue_environment_id: effs,
        },
        Row {
            case: "an environment id nothing ever held, a mixed-hex suffix",
            farm_id: farm_id.clone(),
            queue_id: sibling_queue_id.clone(),
            queue_environment_id: mixed,
        },
        Row {
            case: "an environment that was held and has been deleted",
            farm_id: farm_id.clone(),
            queue_id: queue_id.clone(),
            queue_environment_id: deleted.clone(),
        },
        Row {
            case: "a stored environment addressed through a sibling queue of the same farm",
            farm_id: farm_id.clone(),
            queue_id: sibling_queue_id.clone(),
            queue_environment_id: held.clone(),
        },
        Row {
            case: "a stored environment addressed through another farm's queue",
            farm_id: other_farm_id.clone(),
            queue_id: other_farms_queue_id.clone(),
            queue_environment_id: held.clone(),
        },
    ];

    // The sentence with each row's own two ids blanked out. One distinct entry means every
    // row left the same fixed text with only those ids varying.
    let mut skeletons: BTreeSet<String> = BTreeSet::new();

    for row in &rows {
        let resource_id = queue_environment_resource_id(&row.queue_id, &row.queue_environment_id);
        let (status, body) = emulator
            .get(&environment_path(
                &row.farm_id,
                &row.queue_id,
                &row.queue_environment_id,
            ))
            .await;
        assert_eq!(
            status, 404,
            "case {:?}: expected 404, got {status} with {body}",
            row.case
        );
        assert_eq!(
            (
                error_code(&body),
                string_at(&body, "resourceType"),
                string_at(&body, "resourceId"),
                string_at(&body, "message"),
            ),
            (
                "ResourceNotFoundException".to_string(),
                RESOURCE_TYPE_QUEUE_ENVIRONMENT.to_string(),
                resource_id.clone(),
                not_found_message(RESOURCE_TYPE_QUEUE_ENVIRONMENT, &resource_id),
            ),
            "case {:?}: expected the 404 to name the queue-env of the request's queue and \
             environment ids, got {body}",
            row.case
        );

        // The sentence is rendered from the very members the response reports, so a client
        // that reads `resourceType`/`resourceId` and a client that matches the sentence see
        // the same thing.
        let message = string_at(&body, "message");
        assert_eq!(
            message,
            not_found_message(
                &string_at(&body, "resourceType"),
                &string_at(&body, "resourceId")
            ),
            "case {:?}: expected the sentence to be rendered from the reported members, got \
             {message:?}",
            row.case
        );

        skeletons.insert(
            message
                .replace(&row.queue_environment_id, "<queueEnvironmentId>")
                .replace(&row.queue_id, "<queueId>"),
        );
    }

    assert_eq!(
        skeletons.iter().cloned().collect::<Vec<String>>(),
        vec![
            "Resource of type queue-env with id '<queueId>' / '<queueEnvironmentId>' does not \
             exist."
                .to_string()
        ],
        "expected one fixed text across every refusal, got {skeletons:?}"
    );

    // None of those refusals disturbed the environment the holding queue does hold.
    let (status, read) = emulator
        .get(&environment_path(&farm_id, &queue_id, &held))
        .await;
    assert_eq!(
        status, 200,
        "after the refusals: expected the held environment to stay readable, got {status} \
         with {read}"
    );
    assert_eq!(
        string_at(&read, "name"),
        "Held",
        "after the refusals: expected the held environment to be untouched, got {read}"
    );
}

/// The queue the refusal names is the one the REQUEST addressed, never the one that stores
/// the environment: the same environment id read through three different queues is reported
/// under three different composite ids.
#[tokio::test]
async fn the_queue_the_refusal_names_is_the_one_the_request_addressed() {
    let emulator = Emulator::new();
    let farm_id = emulator.farm("Addressed-queue farm").await;
    let owning_queue_id = emulator.queue(&farm_id, "owner").await;
    let held = create_environment(&emulator, &farm_id, &owning_queue_id, "Owned").await;

    // The rows differ along the queue the path addresses: two sibling queues of the same farm
    // that hold no environment at all.
    let mut reported: Vec<(String, String)> = Vec::new();
    for name in ["first stranger", "second stranger"] {
        let stranger_queue_id = emulator.queue(&farm_id, name).await;
        let (status, body) = emulator
            .get(&environment_path(&farm_id, &stranger_queue_id, &held))
            .await;
        assert_eq!(
            status, 404,
            "case {name:?}: expected 404, got {status} with {body}"
        );
        let resource_id = string_at(&body, "resourceId");
        assert_eq!(
            resource_id,
            queue_environment_resource_id(&stranger_queue_id, &held),
            "case {name:?}: expected the addressed queue in the composite id, got {body}"
        );
        assert!(
            !resource_id.contains(&owning_queue_id),
            "case {name:?}: expected the owning queue NOT to be named, got {resource_id:?}"
        );
        reported.push((stranger_queue_id, resource_id));
    }

    assert_ne!(
        reported[0].1, reported[1].1,
        "expected each addressed queue to be named in its own refusal, got {reported:?}"
    );
}
