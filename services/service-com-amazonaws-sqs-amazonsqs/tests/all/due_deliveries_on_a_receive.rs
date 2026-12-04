// SPDX-License-Identifier: CC0-1.0

//! What a consumer RECEIVES from a queue includes the delivery another service's clock had
//! already made DUE.
//!
//! THE RULE: a resource of another service that moves on its own hands what that transition
//! owes to a queue — an event published onto the account's bus, which a rule delivers to its
//! target. The consumer that waits for it calls THIS service and nothing else, so every owner
//! the engine holds is asked for what it owes before a receive decides what there is to
//! deliver ([`service_common::due_queue_deliveries`]) — otherwise what a consumer sees would
//! stop wherever the OWNING service's own traffic stopped, and a transition nobody calls that
//! service about again would never arrive.
//!
//! The rows span what the rule generalises over: whether an owner is recorded at all, and
//! whether what it owes has already been handed over. The negative row is an engine with no
//! owner recorded, which must receive exactly as it did before any register existed; the third
//! row is the second poll of a queue whose owner owes nothing further, which must not keep
//! producing messages.
//!
//! Nothing here plants a message in the store: the owed delivery is sent by an owner recorded
//! the way a mounted service records its own, over the same in-process hop a real one takes
//! ([`service_common::sqs_client`]), and asserted where a consumer sees it.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;
use service_common::due_queue_deliveries::{DueQueueDeliveries, OwedDeliveries};

use crate::support::{emulator, emulator_over_engine, ok, REGION};

/// The owner the hand-over below is recorded under, as a mounted service records its own.
const OWNER: &str = "the owed delivery of this suite";

/// The body the owed delivery carries, so no other message could answer for it.
const OWED_BODY: &str = "the delivery the clock already owed this queue";

/// An owner that owes ONE delivery: the first time it is asked it sends that message, and every
/// later ask hands over nothing, which is what an owner driven by its own stored due instants
/// does once the transition has been published.
struct OwesOneDelivery {
    queue_url: String,
    /// How many times this owner has been ASKED, which is what tells the suite the reader asked
    /// at all.
    asked: Arc<AtomicUsize>,
}

impl OwedDeliveries for OwesOneDelivery {
    fn hand_over<'a>(
        &'a self,
        callback: &'a smithy_server_runtime::EmbeddedEmulator,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if self.asked.fetch_add(1, Ordering::SeqCst) > 0 {
                return;
            }
            // The same in-process hop a service delivering to a queue takes: the AWS SDK over
            // the emulator's own transport, through the callback the reader handed over.
            let client = service_common::sqs_client::sqs_client_over_callback(callback, REGION);
            let _ = client
                .send_message()
                .queue_url(&self.queue_url)
                .message_body(OWED_BODY)
                .send()
                .await;
        })
    }
}

/// RULE: the receive that asks the register serves the delivery the owner owed — the consumer
/// makes no call to the service that owes it.
#[tokio::test]
async fn a_receive_serves_the_delivery_the_clock_owed() {
    let case = "an owner that owes this queue one message";
    let (router, engine) = emulator_over_engine();
    let created = ok(&router, "CreateQueue", json!({"QueueName": "owed-delivery"})).await;
    let queue_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();

    let asked = Arc::new(AtomicUsize::new(0));
    DueQueueDeliveries::of(&*engine)
        .expect("the shared engine vends the register")
        .owing(
            OWNER,
            Arc::new(OwesOneDelivery {
                queue_url: queue_url.clone(),
                asked: Arc::clone(&asked),
            }),
        );

    // ONE receive, with no wait at all: what it answers is what the register handed over while
    // it was being served.
    let received = ok(
        &router,
        "ReceiveMessage",
        json!({"QueueUrl": &queue_url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let bodies: Vec<String> = received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        bodies,
        vec![OWED_BODY.to_string()],
        "case {case:?}: expected the owed delivery on the receive that asked for it, got \
         {received}"
    );
    assert!(
        asked.load(Ordering::SeqCst) >= 1,
        "case {case:?}: expected the receive to ask the register, got {} asks",
        asked.load(Ordering::SeqCst)
    );
}

/// RULE: asking the owners adds only what they owe — a second poll of the same queue, with the
/// one delivery already handed over, answers nothing, so a consumer polling a queue does not
/// watch it fill.
#[tokio::test]
async fn polling_a_queue_does_not_multiply_the_owed_delivery() {
    let case = "two polls of one owed delivery";
    let (router, engine) = emulator_over_engine();
    let created = ok(&router, "CreateQueue", json!({"QueueName": "owed-once"})).await;
    let queue_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let asked = Arc::new(AtomicUsize::new(0));
    DueQueueDeliveries::of(&*engine)
        .expect("the shared engine vends the register")
        .owing(
            OWNER,
            Arc::new(OwesOneDelivery {
                queue_url: queue_url.clone(),
                asked: Arc::clone(&asked),
            }),
        );

    let first = ok(
        &router,
        "ReceiveMessage",
        json!({"QueueUrl": &queue_url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let handle = first["Messages"][0]["ReceiptHandle"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no message on the first poll: {first}"))
        .to_string();
    ok(
        &router,
        "DeleteMessage",
        json!({"QueueUrl": &queue_url, "ReceiptHandle": handle}),
    )
    .await;

    let second = ok(
        &router,
        "ReceiveMessage",
        json!({"QueueUrl": &queue_url, "MaxNumberOfMessages": 10}),
    )
    .await;
    assert!(
        second["Messages"].as_array().is_none_or(Vec::is_empty),
        "case {case:?}: expected the owner to owe nothing further, got {second}"
    );
    assert!(
        asked.load(Ordering::SeqCst) >= 2,
        "case {case:?}: expected every poll to ask the register, got {} asks",
        asked.load(Ordering::SeqCst)
    );
}

/// RULE: an engine with no owner recorded is received from exactly as it was before any
/// register existed — nothing is materialised and nothing is invented.
#[tokio::test]
async fn a_receive_on_an_engine_with_no_owner_answers_from_what_was_sent() {
    let case = "no owner recorded";
    let router = emulator();
    let created = ok(&router, "CreateQueue", json!({"QueueName": "nothing-owed"})).await;
    let queue_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let received = ok(
        &router,
        "ReceiveMessage",
        json!({"QueueUrl": &queue_url, "MaxNumberOfMessages": 10}),
    )
    .await;
    assert!(
        received["Messages"].as_array().is_none_or(Vec::is_empty),
        "case {case:?}: expected an empty queue, got {received}"
    );
}
