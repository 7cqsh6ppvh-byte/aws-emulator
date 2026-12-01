// SPDX-License-Identifier: CC0-1.0

//! An end-to-end test for WHOSE words a `CreateCrawler` refusal about a store the crawl reads
//! a target through carries.
//!
//! The rule under test has two halves, one per store a target is read through, and they differ
//! because what the create DOES for each of them differs.
//!
//! For the Amazon SQS queue an S3 target is crawled from, Glue refuses the create with its OWN
//! sentence for that store — fixed text whose variable part is the target the request carried,
//! exactly as sent — and never with the authorization decision it reached internally. That
//! decision is a reading of the role's identity policies, so its answer (the acting principal,
//! the call it asked about, the policy class the grant was withheld by) is exactly what that
//! refusal may not relay: a client, a log rule or a deployment tool keyed on Glue's wording
//! matches the sentence and not that answer.
//!
//! For the Amazon DynamoDB table a `DynamoDBTarget` names it is the other way round, because
//! the create resolves that target by READING the table as a session of the crawler's role: the
//! refusal is the answer that read came back with, carried through verbatim — the table
//! service's own authorization sentence inside the clause naming THAT service, the status and
//! the code it answered under and the id of its own request — and Glue stamps none of its own
//! name, code or id into it.
//!
//! The tables that span the other ways that reading can come out against the role (no document
//! at all, a grant pointing at another queue, another account or another service, an explicit
//! `Deny`, every call the queue's service publishes granted one at a time) live in
//! [`crate::crawler_event_queue`] — so this suite adds each half's statement for the recorded
//! request's own shape and copies none of those rows.

use std::sync::Arc;

use serde_json::json;
use service_com_amazonaws_glue_awsglue::state::EVENT_QUEUE_ACTIONS;

use crate::crawler_event_queue::{
    assert_discloses_no_decision, data_read_grant, dynamodb_crawler, event_mode_crawler,
    expected_inaccessible, expected_table_denial, no_policy_allows, queue_arn, seed_role,
    without_request_id, TARGET_BUCKET,
};
use crate::wire::{call, emulator_on, error_code, error_message};

/// Glue's refusal of a crawler whose role cannot read the store one of its targets names
/// carries, per store, the words of whoever answered: Glue's own sentence about the queue it
/// could not read, and the table service's own answer to the read it made.
#[tokio::test]
async fn a_target_store_refusal_states_the_answering_services_words() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(engine.clone());
    let queue = queue_arn("own-sentence-events");
    let table = "own-sentence-items";
    // The role both creates below run as: it may read the data behind the target, and its
    // documents say nothing whatever about the store that target is reached through.
    let role_name = "own-sentence-role";
    let role = seed_role(&engine, role_name, &[data_read_grant(TARGET_BUCKET)]);

    // The S3 target crawled from a queue the role cannot consume.
    let case = "an event queue the role is shown nothing about";
    let (status, body) = call(
        &router,
        "CreateCrawler",
        &event_mode_crawler("own-sentence-queue-crawler", &role, &queue),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} with {body}"
    );
    assert!(
        error_code(&body).contains("InvalidInputException"),
        "case {case:?}: expected InvalidInputException, got {}",
        error_code(&body)
    );
    let message = error_message(&body);
    assert_discloses_no_decision(case, &message, &role, role_name);
    // This refusal asks for no grant either: it names no queue call, because there is none to
    // ask for on a queue whose existence this role cannot establish.
    for action in EVENT_QUEUE_ACTIONS {
        assert!(
            !message.contains(action),
            "case {case:?}: this refusal must ask for no grant, but it names {action:?}: got \
             {message:?}"
        );
    }
    assert_eq!(
        message,
        expected_inaccessible(&queue),
        "case {case:?}: expected Glue's own sentence naming the queue the target carried, got \
         {message:?}"
    );

    // And the DynamoDB target whose table the same role cannot read.
    let case = "a DynamoDB table the role may not read";
    let (status, body) = call(
        &router,
        "CreateCrawler",
        &dynamodb_crawler("own-sentence-table-crawler", &role, table),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} with {body}"
    );
    assert!(
        error_code(&body).contains("InvalidInputException"),
        "case {case:?}: expected InvalidInputException, got {}",
        error_code(&body)
    );
    let message = error_message(&body);
    assert_eq!(
        without_request_id(case, &message),
        expected_table_denial(
            role_name,
            "dynamodb:DescribeTable",
            table,
            &no_policy_allows("dynamodb:DescribeTable")
        ),
        "case {case:?}: expected the table service's own answer to the read the crawl makes as \
         the role's session, got {message:?}"
    );

    // Neither refused create left a crawler behind.
    for crawler in ["own-sentence-queue-crawler", "own-sentence-table-crawler"] {
        let (status, body) = call(&router, "GetCrawler", &json!({ "Name": crawler })).await;
        assert_eq!(
            status, 400,
            "case {crawler:?}: a refused create must store no crawler, got {status} with {body}"
        );
        assert!(
            error_code(&body).contains("EntityNotFoundException"),
            "case {crawler:?}: expected EntityNotFoundException, got {}",
            error_code(&body)
        );
    }
}
