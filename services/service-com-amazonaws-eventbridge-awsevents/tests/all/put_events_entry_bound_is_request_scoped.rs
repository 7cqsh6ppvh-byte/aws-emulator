// SPDX-License-Identifier: CC0-1.0

//! WHICH channel answers a `PutEvents` request — the request's own refusal or the per-entry
//! result rows — end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`, with Amazon
//! SQS mounted beside EventBridge on one engine so a publication is asserted where a client
//! observes one: on the queues the matching rules target.
//!
//! The RULE asserted here: `PutEvents.Entries` is `@required` and modelled
//! `@length(min: 1, max: 10)` (`smithy_query(query="operation", operation="PutEvents")`), and
//! that bound is decided on the REQUEST's list alone — on how many entries it carries, before
//! any entry is read — so a longer list is refused as a WHOLE with one `ValidationException`
//! (HTTP 400) naming the list member, quoting every entry the request carried and publishing
//! onto NO bus, whatever those entries name and however many buses they span; while a list
//! inside the bound is judged entry by entry, each entry routed on the bus it names and an
//! entry that names no event failing on its own row ("if you include event entries in a
//! request that do not include each of those properties, EventBridge fails that entry",
//! `PutEventsRequestEntry`) with the rest of the batch delivered.
//!
//! What this adds to the suites that already pin the bound itself —
//! `tests/all/put_events_entry_count_limit.rs` (the counts admitted and the clause a refused
//! request answers with), `tests/all/put_events_entry_count.rs` (a batch inside the bound
//! judged per row) and `tests/all/client_error_wording.rs` (that clause byte for byte) — is
//! that the bound is a property of the LIST and of nothing else: the same entries that fail
//! on their own rows inside the bound are quoted in a whole-request refusal one entry past
//! it, and entries addressed to several buses are refused or published together rather than
//! bus by bus.
//!
//! The rows span the class rather than one case: they differ along how many buses one
//! request's entries name (one, two, and one the account does not hold), along whether the
//! entries are individually publishable, and along how far the list is from the bound (at it,
//! one past it, twice it).
//!
//! The harness (the router with EventBridge, Amazon SQS and the services a target lives in on
//! one engine) is `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};

// The poll-until helper and the cadence the suites of this crate look at a queue on are the
// ones they already share: `received` polls for a CONDITION with a generous deadline, and
// `POLL_INTERVAL` is the harness's own pause between two looks.
use crate::put_events_entry_count_limit::received;
use crate::target_dispatch::{
    drain, emulator, events, given_queue, Emulator, DETAIL_TYPE, POLL_INTERVAL, SOURCE,
};

/// `PutEventsRequestEntryList`'s modelled `@length` maximum, written out here rather than
/// imported so a wrong constant in the implementation cannot make a row pass.
const MAX_ENTRIES: usize = 10;

/// The two buses whose rules can reach a queue, and a third no `CreateEventBus` ever made —
/// an entry naming it is still accepted and routed nowhere, because "this operation models no
/// error for a missing one".
const BUS_ONE: &str = "request-scoped-bus-one";
const BUS_TWO: &str = "request-scoped-bus-two";
const ABSENT_BUS: &str = "request-scoped-bus-nobody-made";

/// The error code a refused input member of this service answers under, and the one an entry
/// that names no event carries on its own row.
const VALIDATION_EXCEPTION: &str = "ValidationException";
const INVALID_ARGUMENT: &str = "InvalidArgument";

/// The opening and closing text of the clause a refused `Entries` list answers with: fixed
/// text of the message, with the bound read off the model.
const CLAUSE_HEAD: &str = "1 validation error detected: Value '[";
/// How the validation layer in front of this service opens each entry it quotes, which is
/// what makes "every entry the request carried" countable in the message.
const PRINTED_ENTRY_HEAD: &str = "PutEventsRequestEntry(";

/// How long a row keeps watching a queue to conclude that nothing more is published onto it.
/// A bound on an ABSENCE, so it is the one span a slow host may spend without changing the
/// verdict: every row first proves this very wiring delivers — it publishes one entry inside
/// the bound onto each bus and takes it off that bus's target — in a fraction of it.
const ABSENCE_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

/// One entry onto `bus`, carrying the three members an event needs and a `Detail` naming which
/// entry it is.
fn entry(bus: &str, marker: &str) -> Value {
    json!({
        "Source": SOURCE,
        "DetailType": DETAIL_TYPE,
        "Detail": json!({ "marker": marker }).to_string(),
        "EventBusName": bus,
    })
}

/// [`entry`] with `member` left out, which is an entry that names no event.
fn entry_without(bus: &str, marker: &str, member: &str) -> Value {
    let mut entry = entry(bus, marker);
    entry
        .as_object_mut()
        .expect("an entry is an object")
        .remove(member);
    entry
}

/// The members a row leaves out of one of its entries, in the order
/// `PutEventsRequestEntry` documents them — each of them required "for EventBridge to
/// successfully send an event to an event bus".
const REQUIRED_MEMBERS: [&str; 3] = ["Source", "DetailType", "Detail"];

/// `(the entries one request carries, the markers each bus is owed)`: `per_bus` entries onto
/// each of the two buses that have a rule, `absent` onto the bus the account does not hold,
/// and one entry per member of [`REQUIRED_MEMBERS`] onto the first bus with that member left
/// out when `bad` is set.
fn request(per_bus: usize, absent: usize, bad: bool) -> (Vec<Value>, Vec<String>, Vec<String>) {
    let mut entries: Vec<Value> = Vec::new();
    let mut owed_one: Vec<String> = Vec::new();
    let mut owed_two: Vec<String> = Vec::new();
    for at in 0..per_bus {
        let marker = format!("one-{at}");
        entries.push(entry(BUS_ONE, &marker));
        owed_one.push(marker);
        let marker = format!("two-{at}");
        entries.push(entry(BUS_TWO, &marker));
        owed_two.push(marker);
    }
    for at in 0..absent {
        entries.push(entry(ABSENT_BUS, &format!("nowhere-{at}")));
    }
    if bad {
        for member in REQUIRED_MEMBERS {
            entries.push(entry_without(BUS_ONE, &format!("bad-{member}"), member));
        }
    }
    owed_one.sort();
    owed_two.sort();
    (entries, owed_one, owed_two)
}

/// The bus `bus`, a rule on it matching the published source, and the queue that rule's one
/// target names — with the policy EventBridge needs to send to it. Answers the queue's url.
async fn given_bus_rule_and_queue(emulator: &Emulator, bus: &str, queue: &str) -> String {
    let (status, body) = events(emulator, "CreateEventBus", &json!({ "Name": bus })).await;
    assert_eq!(status, 200, "CreateEventBus {bus} answered {status} {body}");
    let (url, arn) = given_queue(emulator, queue).await;
    let rule = format!("{bus}-rule");
    let (status, body) = events(
        emulator,
        "PutRule",
        &json!({
            "Name": &rule,
            "EventBusName": bus,
            "EventPattern": json!({ "source": [SOURCE] }).to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    assert_eq!(status, 200, "PutRule {rule} answered {status} {body}");
    let (status, body) = events(
        emulator,
        "PutTargets",
        &json!({
            "Rule": &rule,
            "EventBusName": bus,
            "Targets": [{ "Id": "queue", "Arn": arn }],
        }),
    )
    .await;
    assert_eq!(status, 200, "PutTargets on {rule} answered {status} {body}");
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "PutTargets on {rule} reported a failed entry: {body}"
    );
    url
}

/// The marker each delivered envelope carries, in ascending order.
fn markers(messages: &[Value]) -> Vec<String> {
    let mut found: Vec<String> = messages
        .iter()
        .filter_map(|message| {
            let body = message["Body"].as_str()?;
            let envelope: Value = serde_json::from_str(body).ok()?;
            Some(envelope.pointer("/detail/marker")?.as_str()?.to_string())
        })
        .collect();
    found.sort();
    found
}

/// Take everything the queue at `url` is handed, deleting each message under the receipt handle
/// it was handed over with, and answer the markers taken.
async fn taken(emulator: &Emulator, case: &str, url: &str, wanted: usize) -> Vec<String> {
    let messages = received(emulator, url, wanted).await;
    for message in &messages {
        let handle = message["ReceiptHandle"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ReceiptHandle in {message}"));
        let (status, deleted) = crate::target_dispatch::sqs(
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
    markers(&messages)
}

/// The wiring every row rests on, proved on that row's own emulator before the request it
/// grades: one entry inside the bound onto each live bus reaches that bus's target, and is
/// taken off it — so an ABSENCE asserted afterwards is an absence of publications rather than
/// of routing.
async fn routing_is_live(emulator: &Emulator, case: &str, urls: [&str; 2]) {
    for (bus, url) in [(BUS_ONE, urls[0]), (BUS_TWO, urls[1])] {
        let marker = format!("live-{bus}");
        let (status, answered) = events(
            emulator,
            "PutEvents",
            &json!({ "Entries": [entry(bus, &marker)] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the liveness publication onto {bus} answered {status} {answered}"
        );
        assert_eq!(
            answered["FailedEntryCount"],
            json!(0),
            "case {case:?}: the liveness entry onto {bus} must be accepted, got {answered}"
        );
        assert_eq!(
            taken(emulator, case, url, 1).await,
            vec![marker.clone()],
            "case {case:?}: {bus}'s rule must reach its target before anything is graded"
        );
    }
}

/// Everything either queue is handed inside [`ABSENCE_WINDOW`], which for a request that was
/// refused as a whole, and for the entries of an accepted one that match no rule, must be
/// nothing at all.
async fn nothing_arrives_on(emulator: &Emulator, case: &str, urls: [&str; 2]) {
    let watching = std::time::Instant::now();
    while watching.elapsed() < ABSENCE_WINDOW {
        for url in urls {
            let arrived = drain(emulator, url).await;
            assert!(
                arrived.is_empty(),
                "case {case:?}: nothing more may be published onto {url}, got {:?}",
                markers(&arrived)
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A request whose `Entries` list is past the modelled bound is refused as a whole — one
/// clause quoting every entry it carried — and publishes onto no bus, whatever those entries
/// name.
#[tokio::test]
async fn a_request_past_the_entry_bound_publishes_onto_no_bus() {
    // (case, entries onto each of the two live buses, entries onto the bus nobody made,
    //  whether entries that name no event are in the list too)
    let rows = [
        (
            "one past the bound, spread over two buses and one the account does not hold",
            4usize,
            3usize,
            false,
        ),
        (
            "one past the bound, three of its entries naming no event",
            4,
            0,
            true,
        ),
        ("twice the bound, all onto one pair of buses", MAX_ENTRIES, 0, false),
    ];

    for (case, per_bus, absent, bad) in rows {
        let (submitted, _, _) = request(per_bus, absent, bad);
        assert!(
            submitted.len() > MAX_ENTRIES,
            "case {case:?}: this row is about a list past the bound, which {} entries is not",
            submitted.len()
        );

        let emulator = emulator();
        let one = given_bus_rule_and_queue(&emulator, BUS_ONE, "request-scoped-queue-one").await;
        let two = given_bus_rule_and_queue(&emulator, BUS_TWO, "request-scoped-queue-two").await;
        routing_is_live(&emulator, case, [&one, &two]).await;

        let (status, refused) =
            events(&emulator, "PutEvents", &json!({ "Entries": &submitted })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {refused}"
        );
        let code = refused["__type"]
            .as_str()
            .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
            .unwrap_or_default();
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: answered {refused}"
        );
        let message = refused["message"].as_str().unwrap_or_default();
        assert!(
            message.starts_with(CLAUSE_HEAD)
                && message.ends_with(
                    "' at 'entries' failed to satisfy constraint: Member must have length \
                     less than or equal to 10"
                ),
            "case {case:?}: expected one clause about the entries list, got {message:?}"
        );
        // ONE clause, quoting EVERY entry the request carried — the entries that name no
        // event included, because the list's own length is what was refused.
        assert_eq!(
            message.matches(PRINTED_ENTRY_HEAD).count(),
            submitted.len(),
            "case {case:?}: the clause quotes every submitted entry, got {message:?}"
        );
        assert_eq!(
            message.matches(CLAUSE_HEAD).count(),
            1,
            "case {case:?}: the list is refused once, not entry by entry, got {message:?}"
        );
        assert!(
            refused["Entries"].is_null() && refused["FailedEntryCount"].is_null(),
            "case {case:?}: a refused request carries no per-entry rows, got {refused}"
        );

        // Nothing of it was published: neither bus's rule hands anything to its target,
        // however long the queues are watched.
        nothing_arrives_on(&emulator, case, [&one, &two]).await;
    }
}

/// A request whose `Entries` list is inside the bound is judged entry by entry: each entry is
/// routed on the bus IT names, an entry that names no event fails on its own row, and the rest
/// of the batch is delivered.
#[tokio::test]
async fn a_request_inside_the_entry_bound_is_judged_entry_by_entry() {
    // (case, entries onto each of the two live buses, entries onto the bus nobody made,
    //  whether entries that name no event are in the list too)
    let rows = [
        (
            "the bound itself, spread over two buses and one the account does not hold",
            3usize,
            4usize,
            false,
        ),
        (
            "the bound itself, three of its entries naming no event",
            3,
            1,
            true,
        ),
    ];

    for (case, per_bus, absent, bad) in rows {
        let (submitted, owed_one, owed_two) = request(per_bus, absent, bad);
        assert_eq!(
            submitted.len(),
            MAX_ENTRIES,
            "case {case:?}: this row is about a list at the bound"
        );

        let emulator = emulator();
        let one = given_bus_rule_and_queue(&emulator, BUS_ONE, "request-scoped-queue-one").await;
        let two = given_bus_rule_and_queue(&emulator, BUS_TWO, "request-scoped-queue-two").await;
        routing_is_live(&emulator, case, [&one, &two]).await;

        let (status, answer) =
            events(&emulator, "PutEvents", &json!({ "Entries": &submitted })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a list inside the bound is answered, got {status} {answer}"
        );
        let rows_answered = answer["Entries"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            rows_answered.len(),
            submitted.len(),
            "case {case:?}: one result row per submitted entry, got {answer}"
        );
        // The rows the entries that name no event sit on are the LAST ones, in the order
        // `request` appends them; every other row carries an event id of its own.
        let failed = if bad { REQUIRED_MEMBERS.len() } else { 0 };
        assert_eq!(
            answer["FailedEntryCount"],
            json!(failed),
            "case {case:?}: exactly the entries naming no event fail, got {answer}"
        );
        let published = submitted.len() - failed;
        for (index, row) in rows_answered.iter().enumerate() {
            if index >= published {
                assert_eq!(
                    row["ErrorCode"].as_str(),
                    Some(INVALID_ARGUMENT),
                    "case {case:?}: row {index} names no event, got {row}"
                );
                assert!(
                    row["EventId"].is_null(),
                    "case {case:?}: a failed entry is given no event id, got {row}"
                );
            } else {
                assert!(
                    row["ErrorCode"].is_null() && row["EventId"].as_str().is_some(),
                    "case {case:?}: row {index} is a published entry, got {row}"
                );
            }
        }
        let ids: std::collections::BTreeSet<&str> = rows_answered
            .iter()
            .take(published)
            .filter_map(|row| row["EventId"].as_str())
            .collect();
        assert_eq!(
            ids.len(),
            published,
            "case {case:?}: every published entry's event id is its own, got {answer}"
        );

        // Each live bus's rule hands its target exactly the entries addressed to THAT bus —
        // and the entries naming the bus nobody made reach nobody.
        for (bus, url, owed) in [(BUS_ONE, &one, &owed_one), (BUS_TWO, &two, &owed_two)] {
            let delivered = taken(&emulator, case, url, owed.len()).await;
            assert_eq!(
                &delivered, owed,
                "case {case:?}: expected {bus}'s own entries on its target, got {delivered:?}"
            );
        }
        nothing_arrives_on(&emulator, case, [&one, &two]).await;
    }
}
