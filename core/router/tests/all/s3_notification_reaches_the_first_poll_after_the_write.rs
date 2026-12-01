// SPDX-License-Identifier: CC0-1.0

//! WHEN a bucket's Amazon SQS notification destinations are handed what an object mutation owes
//! them, as the consumer shape of a standard S3 -> SQS worker sees it: the write is answered
//! first, and the consumer's NEXT `ReceiveMessage` is the poll that has to be handed the record.
//!
//! The RULE under test: **Amazon S3 publishes an object event's `Records` message on a task that
//! outlives the write it came of and publishes it AT ONCE, so a consumer that issues ONE
//! `ReceiveMessage` after that write was answered is handed the mutation's record inside that
//! single poll's own `WaitTimeSeconds` window — "the duration (in seconds) for which the call
//! waits for a message to arrive in the queue before returning"
//! (`ReceiveMessageRequest$WaitTimeSeconds`) — on each entry of the bucket's container whose
//! `Events` cover the mutation, and nothing at all on the entries whose `Events` do not. The
//! validation handshake a newly attached destination is published is on it by that destination's
//! first poll in the same way.**
//!
//! What only this suite reaches: the two suites that pin WHICH entry a mutation is published to
//! ([`crate::s3_notification_routes_each_event_type_to_its_own_queue`]) and that a publication
//! made while a poll waits reaches THAT poll
//! ([`crate::s3_notification_reaches_a_waiting_long_poll`]) both look again until a generous
//! deadline passes, so a delivery that took tens of seconds would satisfy either. The consumers
//! of such a destination poll with a wait of their own and then act on what came back, so a
//! publication that is merely EVENTUAL — one that lands after the poll a worker makes next — is
//! a delivery no such consumer sees. This suite pins the delivery inside ONE poll of the wait
//! those consumers use, which is the bound that makes an S3 -> SQS fan-out usable.
//!
//! The rows differ along what the rule generalises over: which mutation publishes
//! (`PutObject`, `CopyObject`, `PutObjectTagging`, `DeleteObjectTagging`, `DeleteObject`), which
//! event class the entry it is owed to is scoped to, how long that one poll is willing to wait
//! and how many messages it asks for.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The harness this suite shares with the other S3-notification suites of this target, so none of
// them can drift onto a different emulator, a different wiring or a thread the delivery chain
// does not fit on: the sized thread the deliveries are made on and the assembled router they are
// dispatched back into, and — from the suite that pins WHICH entry a record belongs to — the
// request helpers, the container entry and the mutations themselves.
use crate::s3_notification_invokes_its_lambda_target::{build_router, driven};
use crate::s3_notification_routes_each_event_type_to_its_own_queue::{
    given_queue, put_notification, s3_ok, sqs, Entry, Mutation, TEST_EVENT,
};

/// The bucket this suite wires, and the stem of the three queues its container fans out to —
/// one entry per event class, so every row's mutation has exactly one entry it is owed to and
/// two it is not.
const BUCKET: &str = "first-poll-after-the-write";

/// How long the ONE poll a row makes on a destination its mutation is NOT owed to waits for
/// something that must not be there.
///
/// This is the only budget in this suite that is not generous, and it is generous for what it
/// bounds: it is spent in full on every row, and what it has to outlast is a publication made
/// from this same process before the write was even answered.
const ABSENCE_WAIT_SECONDS: u32 = 1;

/// How long the handshake leg is willing to wait for the one message a newly attached
/// destination is published, and how often it looks. Generous on purpose: nothing here tests how
/// fast the host runs, and the rows below are what pins the delivery's promptness.
const HANDSHAKE_BUDGET: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The container this suite installs: one entry per event class, each on its own queue, so a
/// mutation of one class is owed a record by exactly one of them.
///
/// The `Event` values are the published ones (`smithy_query(query="shape",shape="Event")`): a
/// class's `s3:<Type>:*` form "stands for every event of that type".
const ENTRIES: &[Entry] = &[
    Entry {
        id: "created",
        events: &["s3:ObjectCreated:*"],
    },
    Entry {
        id: "removed",
        events: &["s3:ObjectRemoved:*"],
    },
    Entry {
        id: "tagged",
        events: &["s3:ObjectTagging:*"],
    },
];

/// One row of the table: a mutation, the entry whose `Events` cover it, and the shape of the one
/// poll the consumer makes for it.
struct Row {
    case: &'static str,
    mutation: Mutation,
    /// The position in [`ENTRIES`] of the entry the record is owed to, and the `eventName` that
    /// record carries.
    expected: (usize, &'static str),
    /// "The duration (in seconds) for which the call waits for a message to arrive in the queue
    /// before returning" (`ReceiveMessageRequest$WaitTimeSeconds`) — the whole budget the
    /// delivery has, because the row makes exactly one poll with it.
    wait_time_seconds: u32,
    /// "The maximum number of messages to return" (`$MaxNumberOfMessages`).
    max_number_of_messages: u32,
}

/// The table: one row per mutation class, each with its own one-poll shape.
///
/// The rows run in order against ONE bucket and ONE container, so each row's mutation is made on
/// the state the rows before it left: the copy reads the key the put wrote, the tag rows annotate
/// it, and the delete removes it.
const ROWS: &[Row] = &[
    Row {
        case: "a put's record is on its destination by the consumer's next poll",
        mutation: Mutation::Put("route-me.txt"),
        expected: (0, "ObjectCreated:Put"),
        wait_time_seconds: 5,
        max_number_of_messages: 10,
    },
    Row {
        case: "a copy's record is handed to a poll asking for one message at a time",
        mutation: Mutation::Copy("route-me.txt", "copied.txt"),
        expected: (0, "ObjectCreated:Copy"),
        wait_time_seconds: 2,
        max_number_of_messages: 1,
    },
    Row {
        case: "a tag write's record is on the tagging destination by the next poll",
        mutation: Mutation::TagPut("route-me.txt"),
        expected: (2, "ObjectTagging:Put"),
        wait_time_seconds: 5,
        max_number_of_messages: 10,
    },
    Row {
        case: "a tag removal's record is on the tagging destination by the next poll",
        mutation: Mutation::TagDelete("route-me.txt"),
        expected: (2, "ObjectTagging:Delete"),
        wait_time_seconds: 3,
        max_number_of_messages: 2,
    },
    Row {
        case: "a delete's record is on the removed destination by the next poll",
        mutation: Mutation::Delete("route-me.txt"),
        expected: (1, "ObjectRemoved:Delete"),
        wait_time_seconds: 5,
        max_number_of_messages: 10,
    },
];

/// What one poll was handed, classified: the `(eventName, configurationId, key)` of every record
/// and how many validation handshakes came with them.
#[derive(Debug, Default)]
struct Handed {
    records: Vec<(String, String, String)>,
    handshakes: usize,
}

/// Poll `url` ONCE, taking every message off the queue as it is handed over so one delivery is
/// read once, and classify everything it carried.
async fn polled(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait_time_seconds: u32,
    max_number_of_messages: u32,
) -> Handed {
    let answered = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": max_number_of_messages,
            "WaitTimeSeconds": wait_time_seconds,
        }),
    )
    .await;
    let mut handed = Handed::default();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        let text = message["Body"].as_str().unwrap_or_default();
        let body: Value = serde_json::from_str(text).unwrap_or_else(|error| {
            panic!("case {case:?}: a delivered body is not JSON ({error}): {text}")
        });
        if body["Event"].as_str() == Some(TEST_EVENT) && body.get("Records").is_none() {
            handed.handshakes += 1;
        }
        for record in body["Records"].as_array().cloned().unwrap_or_default() {
            handed.records.push((
                record["eventName"].as_str().unwrap_or_default().to_string(),
                record["s3"]["configurationId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                record["s3"]["object"]["key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            ));
        }
        if let Some(receipt) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
            )
            .await;
        }
    }
    handed
}

/// Take the validation handshake of a newly attached destination off `url`, and require that
/// what the destination's FIRST poll finds is that handshake and nothing else: it is published
/// when the container is installed, before any object changes.
async fn given_handshake(router: &MultiServiceRouter, case: &str, id: &str, url: &str) {
    let deadline = Instant::now() + HANDSHAKE_BUDGET;
    let mut handshakes = 0_usize;
    loop {
        let handed = polled(router, case, url, ABSENCE_WAIT_SECONDS, 10).await;
        assert!(
            handed.records.is_empty(),
            "case {case:?}: the first message the queue of entry {id:?} receives must be the \
             {TEST_EVENT} handshake, which carries no Records, got {:?}",
            handed.records
        );
        handshakes += handed.handshakes;
        // Read AFTER the look, so a look that finally finds the handshake is not reported as a
        // missing one because the clock passed the deadline during it.
        if handshakes > 0 {
            assert_eq!(
                handshakes, 1,
                "case {case:?}: attaching the queue of entry {id:?} once must publish exactly \
                 one {TEST_EVENT} to it"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: attaching the queue of entry {id:?} must publish one {TEST_EVENT} \
             to it, got nothing inside {HANDSHAKE_BUDGET:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// RULE: an object mutation's record is on the destination of every entry whose `Events` cover
/// it by the time the consumer's next `ReceiveMessage` finishes waiting, and on no other
/// destination at all.
#[test]
fn an_object_events_record_is_handed_to_the_consumers_next_poll() {
    driven("s3-notification-first-poll", || {
        Box::pin(async {
            let router = build_router();
            let case = "the container every row publishes through";
            s3_ok(&router, case, "PUT", &format!("/{BUCKET}"), &[], "", 200).await;

            let mut urls = Vec::new();
            let mut arns = Vec::new();
            for entry in ENTRIES {
                let (url, arn) =
                    given_queue(&router, case, &format!("{BUCKET}-{}", entry.id), BUCKET).await;
                urls.push(url);
                arns.push(arn);
            }
            put_notification(&router, case, BUCKET, ENTRIES, &arns).await;

            // The one-off handshake each newly attached destination is published, taken off
            // first so what a row's poll finds is what that row's mutation published.
            for (entry, url) in ENTRIES.iter().zip(&urls) {
                given_handshake(&router, case, entry.id, url).await;
            }

            for row in ROWS {
                let case = row.case;
                let (position, event_name) = row.expected;
                row.mutation.perform(&router, case, BUCKET).await;

                // The ONE poll the consumer of the entry this record is owed to makes.
                let handed = polled(
                    &router,
                    case,
                    &urls[position],
                    row.wait_time_seconds,
                    row.max_number_of_messages,
                )
                .await;
                assert_eq!(
                    handed.records,
                    vec![(
                        event_name.to_string(),
                        ENTRIES[position].id.to_string(),
                        row.mutation.key().to_string(),
                    )],
                    "case {case:?}: one poll of {}s on the queue of entry {:?} must be handed \
                     exactly the record this mutation owes it, got {:?}",
                    row.wait_time_seconds,
                    ENTRIES[position].id,
                    handed.records
                );
                assert_eq!(
                    handed.handshakes, 0,
                    "case {case:?}: no further {TEST_EVENT} is published for a container that \
                     was installed once, got {}",
                    handed.handshakes
                );

                // And nothing on the entries whose `Events` do not cover this mutation, read on
                // a poll of their own that waits for something that must not be there.
                for (other, url) in urls
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| *other != position)
                {
                    let handed = polled(&router, case, url, ABSENCE_WAIT_SECONDS, 10).await;
                    assert!(
                        handed.records.is_empty() && handed.handshakes == 0,
                        "case {case:?}: the queue of entry {:?} is notified of no event of this \
                         mutation's class and must be handed nothing, got {handed:?}",
                        ENTRIES[other].id
                    );
                }
            }
        })
    });
}
