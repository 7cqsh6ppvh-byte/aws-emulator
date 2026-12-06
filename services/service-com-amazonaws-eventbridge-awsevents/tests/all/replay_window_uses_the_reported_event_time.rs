// SPDX-License-Identifier: CC0-1.0

//! WHICH archived events a replay re-publishes, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the
//! real `MultiServiceRouter`, with Amazon SQS mounted on the same engine so a
//! redelivery is counted where a consumer counts it: on the queue a rule's target
//! names.
//!
//! The RULE asserted here: an event's own time is the instant the event CARRIES —
//! the whole second its envelope's `time` names, which is the only reading of it a
//! consumer ever gets — so that is the instant the archive holds it at and the
//! instant a replay's window selects it by. "Only events that occurred between the
//! EventStartTime and EventEndTime are replayed" (`StartReplay$EventEndTime`), both
//! bounds included: every archived event whose own time lies in the window is
//! re-published EXACTLY ONCE, stamped with the replay's name, and no event outside
//! it is re-published at all. A client therefore replays the very events it read the
//! times off, whatever sub-second remainder the publication carried.
//!
//! The rows differ along what the rule generalises over: where the window's bounds
//! fall relative to the second an event reports (ending ON it, starting ON it, a
//! second short of it), the sub-second remainder the publication carried (none, a
//! fraction, one at the far end of the second), and how many events the window
//! selects (none, one, two of three) — the recorded case, two events inside a
//! closed window and one after it, being one row.
//!
//! What this adds to `tests/all/archive_replay.rs` (whose rows name their events'
//! times at whole seconds) is the RESOLUTION axis: an event published part way
//! through a second is an event of that second, and a window a client wrote from the
//! `time` it read off the delivery must select it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state;

use crate::bus_forward_authorization::{bus_arn, given_bus, given_rule, rule_arn};
use crate::target_dispatch::{drain, emulator, events, given_queue, sqs, Emulator};

/// The bus, rule, queue, archive and replay every row below is run against. A row
/// runs on an emulator of its own, so one name serves every row.
const BUS: &str = "replay-window-bus";
const RULE: &str = "replay-window-rule";
const ARCHIVE: &str = "replay-window-archive";
const REPLAY: &str = "replay-window";

/// The envelope member a replayed event carries and a live delivery does not.
/// Spelled out here rather than imported, so a wrong constant in the implementation
/// cannot make this suite pass.
const REPLAY_NAME: &str = "replay-name";

/// "The number of days to retain events for" (`CreateArchive$RetentionDays`): the
/// archive of every row keeps its events for a day, which is far longer than the
/// age of any event a row publishes, so no row turns on expiry.
const RETENTION_DAYS: i64 = 1;

/// How long a condition the clock owes — a delivery arriving, a replay settling —
/// is waited for before the row gives up: generous, because what is asserted is the
/// state the emulator converges on and never how fast the host got it there.
const BUDGET: Duration = Duration::from_secs(60);

/// How often that condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One event a row publishes: the whole second its `Time` falls in, as an offset
/// from the row's anchor, the sub-second remainder the publication carries, and the
/// nonce its detail names it by.
struct Published {
    second: i64,
    remainder: f64,
    nonce: &'static str,
}

/// One row: the case, the events it publishes, the replay window as offsets from
/// the anchor, and the nonces the replay must redeliver.
struct Row {
    case: &'static str,
    events: &'static [Published],
    window: (i64, i64),
    expected: &'static [&'static str],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The window ends ON the second the event reports, and the publication
            // happened part way through that second: the event occurred inside the
            // window the client wrote.
            case: "a window ending on the second a part-way publication reports",
            events: &[
                Published {
                    second: -3_600,
                    remainder: 0.725,
                    nonce: "part-way",
                },
                Published {
                    second: -60,
                    remainder: 0.0,
                    nonce: "later",
                },
            ],
            window: (-3_660, -3_600),
            expected: &["part-way"],
        },
        Row {
            // A window one second wide ending ON the second of a publication at the
            // far end of it, beside one that landed in the NEXT second.
            case: "a window ending on the second of a publication at that second's far end",
            events: &[
                Published {
                    second: -1_800,
                    remainder: 0.999_999,
                    nonce: "far-end",
                },
                Published {
                    second: -1_799,
                    remainder: 0.0,
                    nonce: "next-second",
                },
            ],
            window: (-1_801, -1_800),
            expected: &["far-end"],
        },
        Row {
            // The window STARTS on the second one event reports, which leaves out an
            // event of the second before it however late in that second it happened.
            case: "a window starting on the second one publication reports",
            events: &[
                Published {
                    second: -900,
                    remainder: 0.4,
                    nonce: "from-the-bound",
                },
                Published {
                    second: -901,
                    remainder: 0.9,
                    nonce: "the-second-before",
                },
            ],
            window: (-900, -300),
            expected: &["from-the-bound"],
        },
        Row {
            // One second short of the only event: the window selects nothing, and the
            // queue is read all the same.
            case: "a window ending one second before the only publication",
            events: &[Published {
                second: -600,
                remainder: 0.2,
                nonce: "outside",
            }],
            window: (-660, -601),
            expected: &[],
        },
        Row {
            // The recorded shape: two events inside a closed window and one after it.
            case: "two publications inside the window and one after it",
            events: &[
                Published {
                    second: -300,
                    remainder: 0.1,
                    nonce: "in-a",
                },
                Published {
                    second: -290,
                    remainder: 0.5,
                    nonce: "in-b",
                },
                Published {
                    second: -100,
                    remainder: 0.0,
                    nonce: "out",
                },
            ],
            window: (-310, -280),
            expected: &["in-a", "in-b"],
        },
    ]
}

/// Epoch seconds now, which is the whole second every row's offsets are measured
/// from.
fn anchor() -> i64 {
    ::aws_smithy_types::DateTime::from(::std::time::SystemTime::now()).secs()
}

/// `second` as the instant an event envelope's `time` states it in.
fn reported(second: i64) -> String {
    ::aws_smithy_types::DateTime::from_secs(second)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_default()
}

/// Every envelope waiting on the queue at `url`, TAKEN off it: each message is
/// deleted, so what a later read answers is what arrived after this one rather than
/// what this one already counted.
async fn taken(emulator: &Emulator, case: &str, url: &str) -> Vec<Value> {
    let messages = drain(emulator, url).await;
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let handle = message["ReceiptHandle"].as_str().unwrap_or_default();
        let (status, body) = sqs(
            emulator,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteMessage answered {status} {body}"
        );
        let text = message["Body"].as_str().unwrap_or_default().to_string();
        envelopes.push(serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("case {case:?}: a delivered body is not JSON ({error}): {text:?}")
        }));
    }
    envelopes
}

/// Everything that arrives on the queue at `url` until `want` envelopes have, and
/// then ONCE MORE — so an envelope that must NOT be there is read rather than
/// assumed absent, and one arriving after the count was reached is part of what the
/// row compares. A `want` of none reads the queue twice and nothing else.
async fn collected(emulator: &Emulator, case: &str, url: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut held: Vec<Value> = Vec::new();
    loop {
        held.extend(taken(emulator, case, url).await);
        if held.len() >= want || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    held.extend(taken(emulator, case, url).await);
    held
}

/// How many envelopes of `held` carry each nonce.
fn counted(held: &[Value]) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for envelope in held {
        let nonce = envelope["detail"]["nonce"]
            .as_str()
            .unwrap_or("<no nonce>")
            .to_string();
        *counts.entry(nonce).or_default() += 1;
    }
    counts
}

/// What `DescribeArchive` reports for the row's archive.
async fn described_archive(emulator: &Emulator, case: &str) -> Value {
    let (status, body) = events(
        emulator,
        "DescribeArchive",
        &json!({ "ArchiveName": ARCHIVE }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeArchive answered {status} {body}"
    );
    body
}

/// The row's replay, read back once `DescribeReplay` reports it in a terminal state.
async fn settled_replay(emulator: &Emulator, case: &str) -> Value {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, body) = events(
            emulator,
            "DescribeReplay",
            &json!({ "ReplayName": REPLAY }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeReplay answered {status} {body}"
        );
        let reported = body["State"].as_str().unwrap_or_default().to_string();
        if state::is_terminal_replay_state(&reported) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the replay to settle, it is still {reported:?} up to the \
             deadline: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The bus, its rule with one queue target, and the `ENABLED` archive of that bus
/// every row starts from; answers the queue's url and the bus's ARN.
async fn given_scenario(emulator: &Emulator, case: &str) -> (String, String) {
    given_bus(emulator, case, BUS).await;
    let arn = bus_arn(BUS);
    let (url, queue_arn) = given_queue(emulator, "replay-window-sink").await;
    given_rule(
        emulator,
        case,
        BUS,
        RULE,
        json!([{ "Id": "t1", "Arn": queue_arn }]),
    )
    .await;
    let (status, body) = events(
        emulator,
        "CreateArchive",
        &json!({
            "ArchiveName": ARCHIVE,
            "EventSourceArn": &arn,
            "EventPattern": json!({ "source": [crate::target_dispatch::SOURCE] }).to_string(),
            "RetentionDays": RETENTION_DAYS,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateArchive answered {status} {body}"
    );
    let described = described_archive(emulator, case).await;
    assert_eq!(
        described["State"],
        json!(state::ARCHIVE_STATE_ENABLED),
        "case {case:?}: the archive has to be capturing before any event is published: \
         {described}"
    );
    (url, arn)
}

/// RULE: a replay re-publishes exactly the archived events whose OWN reported time
/// lies in its window, each exactly once and each stamped with its name.
#[tokio::test]
async fn a_replay_selects_the_events_by_the_time_they_report() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let at = anchor();
        let (url, bus_arn) = given_scenario(&emulator, case).await;

        // One publication per event of the row, each naming its own `Time` with the
        // sub-second remainder the row states.
        let entries: Vec<Value> = row
            .events
            .iter()
            .map(|event| {
                let at_second = at + event.second;
                json!({
                    "EventBusName": BUS,
                    "Source": crate::target_dispatch::SOURCE,
                    "DetailType": crate::target_dispatch::DETAIL_TYPE,
                    "Detail": json!({ "nonce": event.nonce }).to_string(),
                    "Time": at_second as f64 + event.remainder,
                })
            })
            .collect();
        let (status, body) = events(&emulator, "PutEvents", &json!({ "Entries": entries })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutEvents answered {status} {body}"
        );
        assert_eq!(
            body["FailedEntryCount"],
            json!(0),
            "case {case:?}: every published entry must be accepted, got {body}"
        );

        // The LIVE deliveries, taken off the queue first so what the row reads after
        // the replay is what the REPLAY delivered. Each one is the reading of the
        // event's time a consumer gets — the whole second it was published in — which
        // is what the window below is written from.
        let live = collected(&emulator, case, &url, row.events.len()).await;
        assert_eq!(
            counted(&live),
            row.events
                .iter()
                .map(|event| (event.nonce.to_string(), 1))
                .collect::<BTreeMap<String, usize>>(),
            "case {case:?}: every published event reaches the rule's queue live, got {live:?}"
        );
        for envelope in &live {
            let nonce = envelope["detail"]["nonce"].as_str().unwrap_or_default();
            let published = row
                .events
                .iter()
                .find(|event| event.nonce == nonce)
                .unwrap_or_else(|| panic!("case {case:?}: a stranger arrived: {envelope}"));
            assert_eq!(
                envelope["time"],
                json!(reported(at + published.second)),
                "case {case:?}: the delivered envelope states the second the event was \
                 published in, got {envelope}"
            );
            assert!(
                envelope.get(REPLAY_NAME).is_none(),
                "case {case:?}: a LIVE delivery carries no {REPLAY_NAME}, got {envelope}"
            );
        }

        // What the archive holds, read back the way a client confirms ingestion.
        let described = described_archive(&emulator, case).await;
        assert_eq!(
            described["EventCount"],
            json!(row.events.len()),
            "case {case:?}: the archive has to hold the published events, got {described}"
        );
        assert!(
            described["SizeBytes"].as_i64().unwrap_or_default() > 0,
            "case {case:?}: an archive holding events holds bytes, got {described}"
        );

        // The replay over the row's window, confined to the one rule of the bus.
        let (start, end) = (
            (at + row.window.0) as f64,
            (at + row.window.1) as f64,
        );
        let (status, started) = events(
            &emulator,
            "StartReplay",
            &json!({
                "ReplayName": REPLAY,
                "EventSourceArn": described["ArchiveArn"],
                "EventStartTime": start,
                "EventEndTime": end,
                "Destination": { "Arn": &bus_arn, "FilterArns": [rule_arn(BUS, RULE)] },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: StartReplay answered {status} {started}"
        );

        let settled = settled_replay(&emulator, case).await;
        assert_eq!(
            settled["State"],
            json!(state::REPLAY_STATE_COMPLETED),
            "case {case:?}: a replay nothing cancelled settles completed, got {settled}"
        );

        // What the replay redelivered: exactly the events whose own reported time lies
        // in the window, each ONCE, each carrying the replay's name and the archived
        // source, detail type and detail.
        let redelivered = collected(&emulator, case, &url, row.expected.len()).await;
        assert_eq!(
            counted(&redelivered),
            row.expected
                .iter()
                .map(|nonce| ((*nonce).to_string(), 1))
                .collect::<BTreeMap<String, usize>>(),
            "case {case:?}: expected the window to redeliver {:?} once each, got {redelivered:?}",
            row.expected
        );
        for envelope in &redelivered {
            assert_eq!(
                envelope[REPLAY_NAME],
                json!(REPLAY),
                "case {case:?}: a redelivered envelope carries the replay's name, got {envelope}"
            );
            assert_eq!(
                envelope["source"],
                json!(crate::target_dispatch::SOURCE),
                "case {case:?}: a redelivered envelope carries the archived source, got \
                 {envelope}"
            );
            assert_eq!(
                envelope["detail-type"],
                json!(crate::target_dispatch::DETAIL_TYPE),
                "case {case:?}: a redelivered envelope carries the archived detail type, got \
                 {envelope}"
            );
        }
        // Nothing arrives after the replay has settled: the queue is empty, which is
        // also what its own depth reports.
        let (status, attributes) = sqs(
            &emulator,
            "GetQueueAttributes",
            &json!({
                "QueueUrl": &url,
                "AttributeNames": ["ApproximateNumberOfMessages"],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetQueueAttributes answered {status} {attributes}"
        );
        assert_eq!(
            attributes["Attributes"]["ApproximateNumberOfMessages"],
            json!("0"),
            "case {case:?}: a drained queue the replay has finished with holds nothing, got \
             {attributes}"
        );
    }
}

/// RULE, reached the way a client reaches it: the window is written from the `time`
/// the DELIVERY stated, for an entry that named no `Time` of its own, and the replay
/// redelivers that event.
#[tokio::test]
async fn an_entry_that_named_no_time_is_replayed_by_the_time_it_was_delivered_with() {
    let case = "an entry that names no Time, replayed by the time it was delivered with";
    let emulator = emulator();
    let (url, bus_arn) = given_scenario(&emulator, case).await;

    let (status, body) = events(
        &emulator,
        "PutEvents",
        &json!({
            "Entries": [{
                "EventBusName": BUS,
                "Source": crate::target_dispatch::SOURCE,
                "DetailType": crate::target_dispatch::DETAIL_TYPE,
                "Detail": json!({ "nonce": "ingested" }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutEvents answered {status} {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {case:?}: the entry must be accepted, got {body}"
    );

    let live = collected(&emulator, case, &url, 1).await;
    assert_eq!(
        counted(&live),
        [("ingested".to_string(), 1)].into_iter().collect(),
        "case {case:?}: the published event reaches the rule's queue live, got {live:?}"
    );
    // The only reading of the event's time a consumer has: the instant the delivered
    // envelope states, which is the second the event was ingested in.
    let stated = live[0]["time"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the delivered envelope carries no time: {live:?}"))
        .to_string();
    let at = ::aws_smithy_types::DateTime::from_str(
        &stated,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .unwrap_or_else(|error| panic!("case {case:?}: {stated:?} is no instant ({error})"))
    .secs();

    let described = described_archive(&emulator, case).await;
    assert_eq!(
        described["EventCount"],
        json!(1),
        "case {case:?}: the archive has to hold the published event, got {described}"
    );

    // A window that ENDS at the instant the delivery stated: the event occurred
    // inside it, whatever sub-second remainder the ingestion carried.
    let (start, end) = ((at - 60) as f64, at as f64);
    let (status, started) = events(
        &emulator,
        "StartReplay",
        &json!({
            "ReplayName": REPLAY,
            "EventSourceArn": described["ArchiveArn"],
            "EventStartTime": start,
            "EventEndTime": end,
            "Destination": { "Arn": &bus_arn, "FilterArns": [rule_arn(BUS, RULE)] },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartReplay answered {status} {started}"
    );
    let settled = settled_replay(&emulator, case).await;
    assert_eq!(
        settled["State"],
        json!(state::REPLAY_STATE_COMPLETED),
        "case {case:?}: a replay nothing cancelled settles completed, got {settled}"
    );
    assert_eq!(
        settled["EventLastReplayedTime"].as_f64(),
        Some(at as f64),
        "case {case:?}: the last replayed event's own time is the one it reports, got {settled}"
    );

    let redelivered = collected(&emulator, case, &url, 1).await;
    assert_eq!(
        counted(&redelivered),
        [("ingested".to_string(), 1)].into_iter().collect(),
        "case {case:?}: expected the event to be redelivered once, got {redelivered:?}"
    );
    assert_eq!(
        redelivered[0][REPLAY_NAME],
        json!(REPLAY),
        "case {case:?}: a redelivered envelope carries the replay's name, got {:?}",
        redelivered[0]
    );
    assert_eq!(
        redelivered[0]["time"],
        json!(stated),
        "case {case:?}: a redelivered envelope carries the time the archived event stated, got \
         {:?}",
        redelivered[0]
    );
}
