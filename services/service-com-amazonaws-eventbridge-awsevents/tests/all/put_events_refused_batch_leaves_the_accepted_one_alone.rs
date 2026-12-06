// SPDX-License-Identifier: CC0-1.0

//! What a request REFUSED on its entry count leaves behind for the next request on the same
//! wiring — end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`, with Amazon
//! SQS mounted beside EventBridge on one engine so a publication is asserted where a client
//! observes one: on the queue the matching rule targets.
//!
//! The RULE asserted here: `PutEvents.Entries` is `@required` and modelled
//! `@length(min: 1, max: 10)` (`smithy_query(query="operation", operation="PutEvents")`), so a
//! request past that bound is refused at the request boundary — HTTP 400 `ValidationException`
//! quoting the entries it carried — and NOTHING of it is published: not then, and not later
//! under cover of a request that IS accepted. So the consumer of the rule's target receives
//! exactly the entries of the accepted requests, and a refused request is told apart from a
//! delayed one by what reaches the queue rather than only by the answer the publisher got.
//!
//! What this adds to the suites that already pin the bound —
//! `tests/all/put_events_entry_count_limit.rs` (the counts admitted, the clause a refused
//! request answers with, and the queue watched after one), `tests/all/client_error_wording.rs`
//! (that clause byte for byte), `tests/all/put_events_entry_bound_is_request_scoped.rs` (the
//! bound as a property of the list alone) and this crate's
//! `core/router/tests/all/events_custom_bus_delivery_for_a_long_polling_consumer.rs` (both
//! halves on a started emulator, each on wiring of its own) — is the ATTRIBUTION the halves
//! cannot show apart: one bus, one rule and one queue see a refused request AND an accepted one
//! in the same exchange, so an entry of the refused request surfacing among the accepted
//! deliveries, or after them, is a failure this suite reports.
//!
//! The rows span the class rather than one case: they differ along how far past the bound the
//! refused request is (one, two, twice it) and along how many entries the accepted request that
//! follows it carries (the bound itself, half of it, a single entry).
//!
//! The harness (the router with EventBridge, Amazon SQS and the services a target lives in on
//! one engine) is `tests/all/target_dispatch.rs`'s, and the bus, rule and granting queue are
//! `tests/all/put_events_entry_count_limit.rs`'s, which is also where the poll-until helper
//! lives.

use serde_json::{json, Value};

use crate::put_events_entry_count_limit::{given_bus_rule_and_queue, received, BUS};
use crate::target_dispatch::{
    drain, emulator, events, sqs, Emulator, DETAIL_TYPE, POLL_INTERVAL, SOURCE,
};

/// `PutEventsRequestEntryList`'s modelled `@length` maximum, written out here rather than
/// imported so a wrong constant in the implementation cannot make a row pass.
const MAX_ENTRIES: usize = 10;

/// The error code a refused input member of this service answers under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How long the queue is watched after the accepted batch has been taken off it, to conclude
/// that nothing of the refused request arrives late. A bound on an ABSENCE, so it is the one
/// span a slow host may spend without changing the verdict: the accepted batch above proves the
/// same wiring delivers in a fraction of it.
const WITHHELD_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

/// `count` entries onto the suite's bus, each carrying the three properties an event needs to
/// be published and a marker that says which request it belongs to.
fn entries(tag: &str, count: usize) -> Vec<Value> {
    (0..count)
        .map(|index| {
            json!({
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "m": marker(tag, index) }).to_string(),
                "EventBusName": BUS,
            })
        })
        .collect()
}

/// The marker the `index`th entry of the request `tag` carries.
fn marker(tag: &str, index: usize) -> String {
    format!("{tag}-{index}")
}

/// The markers the delivered envelopes carry, in ascending order.
fn markers(messages: &[Value]) -> Vec<String> {
    let mut found: Vec<String> = messages
        .iter()
        .filter_map(|message| {
            let body = message["Body"].as_str()?;
            let envelope: Value = serde_json::from_str(body).ok()?;
            Some(envelope.pointer("/detail/m")?.as_str()?.to_string())
        })
        .collect();
    found.sort();
    found
}

/// Take `messages` off the queue at `url` under the receipt handles they were handed over with.
async fn take(emulator: &Emulator, case: &str, url: &str, messages: &[Value]) {
    for message in messages {
        let handle = message["ReceiptHandle"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ReceiptHandle in {message}"));
        let (status, deleted) = sqs(
            emulator,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteMessage answered {status} {deleted}"
        );
    }
}

/// What the queue at `url` reports is waiting on it and in flight from it.
async fn waiting_and_in_flight(emulator: &Emulator, case: &str, url: &str) -> Vec<(String, String)> {
    let names = [
        "ApproximateNumberOfMessages",
        "ApproximateNumberOfMessagesNotVisible",
    ];
    let (status, attributes) = sqs(
        emulator,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": names }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {attributes}"
    );
    names
        .iter()
        .map(|name| {
            (
                (*name).to_string(),
                attributes["Attributes"][name]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// RULE: a request past the entry bound publishes none of its entries, so the consumer of the
/// rule's target sees exactly the entries of the accepted request that follows it — and nothing
/// of the refused one afterwards.
#[tokio::test]
async fn a_refused_request_publishes_nothing_the_accepted_one_then_delivers() {
    // (case, how many entries the refused request carries, how many the accepted one carries)
    let rows = [
        (
            "one past the bound, then the bound itself",
            MAX_ENTRIES + 1,
            MAX_ENTRIES,
        ),
        ("twice the bound, then half of it", MAX_ENTRIES * 2, MAX_ENTRIES / 2),
        ("two past the bound, then one entry", MAX_ENTRIES + 2, 1),
    ];

    for (case, refused_count, accepted_count) in rows {
        let emulator = emulator();
        let url = given_bus_rule_and_queue(
            &emulator,
            &format!("refused-then-accepted-{refused_count}-{accepted_count}"),
        )
        .await;

        // The refused request: past the bound, so it is answered on the REQUEST rather than on
        // its entries' own rows, and it quotes every entry it carried.
        let submitted = entries("refused", refused_count);
        let (status, refused) = events(
            &emulator,
            "PutEvents",
            &json!({ "Entries": &submitted }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a request of {refused_count} entries is past the bound, got {status} \
             {refused}"
        );
        let code = refused["__type"]
            .as_str()
            .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
            .unwrap_or_default();
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: the refusal names the constraint that failed, got {refused}"
        );
        let stated = refused["message"].as_str().unwrap_or_default();
        for index in 0..refused_count {
            let quoted = format!("detail={{\"m\":\"{}\"}}", marker("refused", index));
            assert!(
                stated.contains(&quoted),
                "case {case:?}: the clause quotes every submitted entry, so {quoted:?} must be \
                 in {stated:?}"
            );
        }

        // The accepted request on the SAME bus, rule and queue: inside the bound, so every
        // entry is published and answered with its own id.
        let (status, accepted) = events(
            &emulator,
            "PutEvents",
            &json!({ "Entries": entries("accepted", accepted_count) }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a request of {accepted_count} entries is inside the bound, got \
             {status} {accepted}"
        );
        assert_eq!(
            accepted["FailedEntryCount"],
            json!(0),
            "case {case:?}: every entry of the accepted request is published, got {accepted}"
        );
        let ids: std::collections::BTreeSet<String> = accepted["Entries"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| entry["EventId"].as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();
        assert_eq!(
            ids.len(),
            accepted_count,
            "case {case:?}: expected {accepted_count} distinct non-empty event ids, got \
             {accepted}"
        );

        // What the consumer receives is the accepted request's entries and nothing else: an
        // entry of the refused request reaching the queue would be a request published in part.
        let delivered = received(&emulator, &url, accepted_count).await;
        let expected: Vec<String> = {
            let mut markers: Vec<String> = (0..accepted_count)
                .map(|index| marker("accepted", index))
                .collect();
            markers.sort();
            markers
        };
        let seen = markers(&delivered);
        assert_eq!(
            seen, expected,
            "case {case:?}: expected the accepted request's entries alone on the queue, got \
             {seen:?} from {delivered:?}"
        );

        // Taken off the queue, nothing is left waiting or in flight — a refused entry held back
        // for later would be counted in one of the two.
        take(&emulator, case, &url, &delivered).await;
        let counted = waiting_and_in_flight(&emulator, case, &url).await;
        for (name, value) in &counted {
            assert_eq!(
                value, "0",
                "case {case:?}: the accepted request's entries were all taken, so {name} must be \
                 zero, got {counted:?}"
            );
        }

        // And nothing of the refused request arrives late, however long the queue is watched
        // after the accepted batch has been taken.
        let watching = std::time::Instant::now();
        while watching.elapsed() < WITHHELD_WINDOW {
            let late = drain(&emulator, &url).await;
            assert!(
                late.is_empty(),
                "case {case:?}: a request refused whole publishes nothing, then or later, got \
                 {late:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}
