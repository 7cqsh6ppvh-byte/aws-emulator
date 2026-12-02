// SPDX-License-Identifier: CC0-1.0

//! What `ApproximateNumberOfMessages` counts: the messages the queue ITSELF holds available
//! right now, read off its stored message set.
//!
//! RULE: `GetQueueAttributes` reports `ApproximateNumberOfMessages` as the number of messages
//! currently available on that queue, derived from the messages the queue holds — whatever
//! call put them there, and counting each stored message in exactly one of the three
//! `ApproximateNumberOfMessages*` attributes by where it stands (delayed while its
//! `DelaySeconds` has not elapsed, not visible while it is in flight with a consumer, and
//! available otherwise). So the attribute rises as messages are enqueued and falls as they
//! leave, and it is never a constant.
//!
//! The rows span that class rather than one recorded case. They differ along:
//!
//! * HOW the messages were enqueued — a client's own `SendMessage`, one `SendMessageBatch`
//!   carrying the lot, and the hand-over another service makes into a queue as its own
//!   service principal on behalf of a resource of its own (the fan-out path an event
//!   delivered to a queue travels, which is marked by the credential the call presents and
//!   nothing a client can set: `service_common::service_principal_calls`);
//! * HOW MANY messages the queue holds — none, one, a few, and the ten entries one batch
//!   carries;
//! * WHERE each stored message stands: available, inside its delay, in flight, or deleted.
//!
//! Nothing here waits on the wall clock. A send is complete when it answers, so the depth it
//! produced is readable at once; the one wait is for the messages a receive hands over, which
//! is polled for the CONDITION under a generous deadline. The delayed row names the published
//! maximum `DelaySeconds`, so that message stays inside its delay for the whole suite instead
//! of the suite waiting for it.
//!
//! `message_lifecycle.rs` drives the message plane itself and `queue_depth_metrics.rs` the
//! `AWS/SQS` series sampled from the same split; this suite is about the ATTRIBUTE a client
//! polls to learn whether work reached a queue, and about its independence from which caller
//! enqueued the work.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sqs_amazonsqs::state::{
    integer_bounds, DELAY_SECONDS, MAX_BATCH_ENTRIES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::support::{create_ok, emulator_over_engine, message_counts, messages, ok};

/// The access key id every request of this suite presents, as the shared harness signs them:
/// the id a service-principal record is written under, so the record answers for these calls.
const PRESENTED_KEY_ID: &str = "AKIDTEST";

/// The service principal a notification fan-out into a queue is made as — the principal a
/// queue policy names to let a published message be delivered to it.
const NOTIFICATION_PRINCIPAL: &str = "sns.amazonaws.com";

/// The service principal an event delivered from an event bus to a queue target is made as:
/// the other hand-over a queue is handed work by, and a different principal from the one
/// above, so no row's result can rest on which service made the call.
const EVENT_DELIVERY_PRINCIPAL: &str = "events.amazonaws.com";

/// How long the record of one in-flight service call stays readable — well past one
/// in-process call, as the calling service's own slack is.
const IN_FLIGHT_SLACK: Duration = Duration::from_secs(60);

/// How long a poll waits for a condition the emulator owes. Generous: nothing here is a
/// measurement of how fast the host runs.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long one receive may long-poll for a message, in seconds — inside the documented
/// `ReceiveMessageRequest$WaitTimeSeconds` range ("an integer from 0 to 20"), so a poll
/// blocks on the queue instead of spinning on it.
const RECEIVE_WAIT_SECONDS: u64 = 1;

/// How the messages of one row reach the queue.
#[derive(Debug, Clone, Copy)]
enum Enqueued {
    /// One `SendMessage` per message: the call a client makes itself.
    ClientSends,
    /// One `SendMessageBatch` carrying every message of the row.
    OneClientBatch,
    /// One send per message, made as this service principal's own call on behalf of a
    /// resource of its own: the hand-over another service makes into a queue.
    HandedOverBy(&'static str),
}

/// Record that the requests signed with [`PRESENTED_KEY_ID`] are `principal`'s own calls on
/// behalf of `source_arn` — exactly what a calling service records for a call it makes
/// itself, under the credential the emulator minted for it.
fn delivering_as(engine: &Arc<engine::InMemoryEngine>, principal: &str, source_arn: &str) {
    let now = SystemTime::now();
    let remembered = engine
        .state::<service_common::service_principal_calls::ServicePrincipalCalls>()
        .lock()
        .remember(
            PRESENTED_KEY_ID,
            service_common::service_principal_calls::ServicePrincipalCall {
                principal: principal.to_string(),
                source_arn: source_arn.to_string(),
                source_account: engine::emulator_account_id().to_string(),
                expires_at: now + IN_FLIGHT_SLACK,
            },
            now,
        );
    // The directory is bounded, and a record it did not take would leave the rows below
    // sending as an ordinary client rather than as the service they mean to be.
    assert!(
        remembered,
        "case {principal:?}: the hand-over's own record must be held"
    );
}

/// Forget that record, as the calling service does as soon as its call returns.
fn done_delivering(engine: &Arc<engine::InMemoryEngine>) {
    engine
        .state::<service_common::service_principal_calls::ServicePrincipalCalls>()
        .lock()
        .forget(PRESENTED_KEY_ID);
}

/// The ARN of the resource a hand-over is made on behalf of, in the Region these calls are
/// made in: a topic a message was published to, or an event bus an event was published onto.
fn source_arn(principal: &str) -> String {
    let (vendor, resource) = if principal == NOTIFICATION_PRINCIPAL {
        ("sns", "orders".to_string())
    } else {
        ("events", "event-bus/orders".to_string())
    };
    format!(
        "arn:aws:{vendor}:{}:{}:{resource}",
        crate::support::REGION,
        crate::support::account()
    )
}

/// Put `count` messages on the queue at `url` the way `how` says, each carrying its own body.
async fn enqueue(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    url: &str,
    how: Enqueued,
    count: usize,
) {
    let bodies: Vec<String> = (0..count).map(|index| format!("event-{index}")).collect();
    match how {
        Enqueued::ClientSends => send_one_by_one(router, url, &bodies).await,
        Enqueued::OneClientBatch => {
            if bodies.is_empty() {
                return;
            }
            let entries: Vec<Value> = bodies
                .iter()
                .enumerate()
                .map(|(index, body)| json!({ "Id": format!("e{index}"), "MessageBody": body }))
                .collect();
            ok(
                router,
                "SendMessageBatch",
                json!({ "QueueUrl": url, "Entries": entries }),
            )
            .await;
        }
        Enqueued::HandedOverBy(principal) => {
            delivering_as(engine, principal, &source_arn(principal));
            send_one_by_one(router, url, &bodies).await;
            done_delivering(engine);
        }
    }
}

/// One `SendMessage` per body.
async fn send_one_by_one(router: &MultiServiceRouter, url: &str, bodies: &[String]) {
    for body in bodies {
        ok(
            router,
            "SendMessage",
            json!({ "QueueUrl": url, "MessageBody": body }),
        )
        .await;
    }
}

/// The messages the queue at `url` hands over, polled until `wanted` of them have come over
/// or a generous deadline passes. Each one is left in flight, which is where a received
/// message stands until it is deleted.
async fn received(router: &MultiServiceRouter, case: &str, url: &str, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + PATIENCE;
    let mut held: Vec<Value> = Vec::new();
    while held.len() < wanted && Instant::now() < deadline {
        let reply = ok(
            router,
            "ReceiveMessage",
            json!({
                "QueueUrl": url,
                "MaxNumberOfMessages": 10,
                "WaitTimeSeconds": RECEIVE_WAIT_SECONDS,
            }),
        )
        .await;
        held.extend(messages(&reply));
    }
    assert_eq!(
        held.len(),
        wanted,
        "case {case:?}: expected {wanted} message(s) to be handed over, got {}",
        held.len()
    );
    held
}

/// The reported depth is the number of messages the queue holds available, whatever call
/// enqueued them and however many there are — and reading it leaves it alone.
#[tokio::test]
async fn the_reported_depth_is_the_number_of_available_stored_messages() {
    // (case, how the messages were enqueued, how many)
    let rows: [(&str, Enqueued, usize); 8] = [
        ("a queue nothing was sent to", Enqueued::ClientSends, 0),
        ("one client send", Enqueued::ClientSends, 1),
        ("three client sends", Enqueued::ClientSends, 3),
        ("a batch of two entries", Enqueued::OneClientBatch, 2),
        (
            "a batch of the entries one call carries",
            Enqueued::OneClientBatch,
            MAX_BATCH_ENTRIES,
        ),
        (
            "one event handed over by the notification principal",
            Enqueued::HandedOverBy(NOTIFICATION_PRINCIPAL),
            1,
        ),
        (
            "one event handed over by an event bus's own principal",
            Enqueued::HandedOverBy(EVENT_DELIVERY_PRINCIPAL),
            1,
        ),
        (
            "four events handed over by an event bus's own principal",
            Enqueued::HandedOverBy(EVENT_DELIVERY_PRINCIPAL),
            4,
        ),
    ];

    for (index, (case, how, count)) in rows.into_iter().enumerate() {
        let (router, engine) = emulator_over_engine();
        let url = create_ok(&router, &format!("depth-{index}"), &json!({})).await;

        let empty = message_counts(&router, &url).await;
        assert_eq!(
            empty,
            (0, 0, 0),
            "case {case:?}: a queue holding nothing must report no message at all, got \
             {empty:?}"
        );

        enqueue(&router, &engine, &url, how, count).await;

        let held = i64::try_from(count).expect("a row's message count fits an i64");
        let reported = message_counts(&router, &url).await;
        assert_eq!(
            reported,
            (held, 0, 0),
            "case {case:?}: expected {held} available message(s) and nothing delayed or in \
             flight, got {reported:?}"
        );

        // The attribute REPORTS the queue; it does not consume it. A client polling the
        // depth — which is how it learns whether work reached the queue — must read the same
        // number every time until the message set itself changes.
        for attempt in 1..=3 {
            let again = message_counts(&router, &url).await;
            assert_eq!(
                again,
                (held, 0, 0),
                "case {case:?}: read {attempt} of the depth must report the same queue, got \
                 {again:?}"
            );
        }

        // And the number tracks the set: once every message is in flight with a consumer,
        // none of them is available any more. A row that enqueued nothing has nothing to
        // hand over, so there is no receive to make.
        if count > 0 {
            received(&router, case, &url, count).await;
            let drained = message_counts(&router, &url).await;
            assert_eq!(
                drained,
                (0, 0, held),
                "case {case:?}: expected every message counted in flight once received, got \
                 {drained:?}"
            );
        }
    }
}

/// Where a stored message STANDS decides which of the three counters it is counted in: one
/// message, in each of the places it can be.
#[tokio::test]
async fn each_stored_message_is_counted_by_where_it_stands() {
    /// What the row does to its message after sending it.
    #[derive(Debug, Clone, Copy)]
    enum Stands {
        /// Sent and left alone.
        Available,
        /// Sent with the published maximum `DelaySeconds`, so it is still inside its delay.
        Delayed,
        /// Received and held by its consumer.
        InFlight,
        /// Received and deleted by its consumer.
        Deleted,
    }

    // The published ceiling of the attribute, read from the one place this crate keeps the
    // documented bounds: the message is inside its delay for as long as this suite runs, so
    // nothing waits for it.
    let (_, longest_delay) = integer_bounds(DELAY_SECONDS);

    // (case, where the message stands, the (available, delayed, in flight) split it owes)
    let rows: [(&str, Stands, (i64, i64, i64)); 4] = [
        ("a message sent and left alone", Stands::Available, (1, 0, 0)),
        (
            "a message still inside its DelaySeconds",
            Stands::Delayed,
            (0, 1, 0),
        ),
        (
            "a message in flight with its consumer",
            Stands::InFlight,
            (0, 0, 1),
        ),
        (
            "a message its consumer deleted",
            Stands::Deleted,
            (0, 0, 0),
        ),
    ];

    for (index, (case, stands, expected)) in rows.into_iter().enumerate() {
        let (router, _engine) = emulator_over_engine();
        let url = create_ok(&router, &format!("standing-{index}"), &json!({})).await;

        let mut send = json!({ "QueueUrl": url, "MessageBody": "one event" });
        if matches!(stands, Stands::Delayed) {
            send["DelaySeconds"] = json!(longest_delay);
        }
        ok(&router, "SendMessage", send).await;

        if matches!(stands, Stands::InFlight | Stands::Deleted) {
            let handed = received(&router, case, &url, 1).await;
            if matches!(stands, Stands::Deleted) {
                let handle = handed[0]["ReceiptHandle"].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: a received message must carry a ReceiptHandle")
                });
                ok(
                    &router,
                    "DeleteMessage",
                    json!({ "QueueUrl": url, "ReceiptHandle": handle }),
                )
                .await;
            }
        }

        let reported = message_counts(&router, &url).await;
        assert_eq!(
            reported,
            expected,
            "case {case:?}: expected the split {expected:?} of (available, delayed, in \
             flight), got {reported:?}"
        );
    }
}
