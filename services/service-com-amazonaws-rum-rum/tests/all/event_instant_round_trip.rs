// SPDX-License-Identifier: CC0-1.0

//! The INSTANT a delivered `RumEvent` occurred at, as the data plane persists it.
//!
//! The rule under test: a `@required` instant a client delivered is persisted in the unit a
//! RUM event document carries it in — `event_timestamp`, MILLISECONDS since the epoch, the
//! same unit `TimeRange`'s bounds are expressed in — so every event `PutRumEvents`
//! acknowledges is reported by `GetAppMonitorData` for a time range covering it, and only
//! for such a range, and the copy stored in CloudWatch Logs still says when the event
//! occurred. `RumEvent$timestamp` travels as the epoch seconds restJson1 carries a
//! `Timestamp` as and carries no `@range`, so an instant whose millisecond count no `i64`
//! can hold is one a client may send, and it is placed at the nearest instant one can hold
//! rather than wrapping onto the other side of the epoch.
//!
//! The rows span what the rule generalises over — the value of the instant: an ordinary
//! one, the epoch, the second before it, each end of the range RFC 3339 can spell, one
//! second past each end, instants far outside that range in both directions, instants whose
//! millisecond count saturates an `i64` in both directions, and one carrying a subsecond
//! part.
//!
//! The second half of the suite pins the SOURCE of that instant, over events whose
//! occurrence instant is nowhere near the moment their batch is received: every instant the
//! reported document carries — `event_timestamp` and the `log_stream` instant beside it —
//! is the one the delivering client supplied for THAT event, so the receipt clock reaches
//! neither of them. An event whose instant is years before (or after) the moment its batch
//! arrives is therefore reported by a window covering the instant SUPPLIED and by no window
//! that covers only the moment of receipt, and two deliveries of the one event report the
//! same instants.

use serde_json::{json, Value};

use crate::authorization::{Emulator, ACCOUNT_KEY};

/// One instant a batch delivers, and what the stored (and reported, and copied) document
/// must then carry for it.
struct Row {
    case: &'static str,
    /// `RumEvent$timestamp` as the wire carries it: seconds since the epoch, which is the
    /// form restJson1 carries a `Timestamp` in. An unconstrained `@required` timestamp
    /// (`smithy_query(query="shape", shape="RumEvent")` gives its `timestamp` member no
    /// `@range`), so every value below is one a client may send.
    delivered: Value,
    /// The `event_timestamp` the stored document must carry: the delivered instant in
    /// MILLISECONDS since the epoch, saturated at the bound of the type that carries it
    /// where no `i64` holds that many milliseconds.
    stored_millis: i64,
    /// Whether the millisecond count saturated, which is the one case where a window can
    /// no longer be placed one millisecond outside the event: every instant past the
    /// bound lands on the same one.
    saturated: bool,
}

impl Row {
    /// This row's event id.
    fn event_id(&self, index: usize) -> String {
        event_id(index)
    }

    /// This row's event as `PutRumEvents` carries it.
    fn event(&self, index: usize) -> Value {
        event_at(&event_id(index), &self.delivered)
    }
}

/// The event id of the row at `index`: 36 characters matching `RumEvent$id`'s pattern
/// `^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$`. ONE
/// definition, so every table in this suite delivers ids of the one shape.
fn event_id(index: usize) -> String {
    format!("{index:08x}-1234-4234-8234-123456789012")
}

/// One event carrying `id` and the occurrence instant `timestamp`, as `PutRumEvents` carries
/// it: the ONE event builder this suite's tables deliver through, so a row differs from
/// another only in the instant under test.
fn event_at(id: &str, timestamp: &Value) -> Value {
    json!({
        "id": id,
        "timestamp": timestamp.clone(),
        "type": "com.amazon.rum.page_view_event",
        "details": "{\"pageId\":\"/home\"}",
    })
}

/// The instants every case delivers.
///
/// The bounds of the renderable range are the RFC 3339 grammar's own: `date-fullyear =
/// 4DIGIT` over a calendar whose first year is 0001, so the first instant it can spell is
/// `0001-01-01T00:00:00Z` and the last is `9999-12-31T23:59:59Z`. Each bound is a row, and
/// so is the second just outside it; the last rows are instants so far from the epoch that
/// their millisecond count saturates an `i64`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an ordinary instant",
            delivered: json!(1_704_067_200_i64),
            stored_millis: 1_704_067_200_000,
            saturated: false,
        },
        Row {
            case: "the epoch itself",
            delivered: json!(0_i64),
            stored_millis: 0,
            saturated: false,
        },
        Row {
            case: "the second before the epoch",
            delivered: json!(-1_i64),
            stored_millis: -1_000,
            saturated: false,
        },
        Row {
            case: "the first instant RFC 3339 can spell",
            delivered: json!(-62_135_596_800_i64),
            stored_millis: -62_135_596_800_000,
            saturated: false,
        },
        Row {
            case: "one second before the first instant RFC 3339 can spell",
            delivered: json!(-62_135_596_801_i64),
            stored_millis: -62_135_596_801_000,
            saturated: false,
        },
        Row {
            case: "the last instant RFC 3339 can spell",
            delivered: json!(253_402_300_799_i64),
            stored_millis: 253_402_300_799_000,
            saturated: false,
        },
        Row {
            case: "one second past the last instant RFC 3339 can spell",
            delivered: json!(253_402_300_800_i64),
            stored_millis: 253_402_300_800_000,
            saturated: false,
        },
        Row {
            case: "an instant far past every year RFC 3339 can spell",
            delivered: json!(99_999_999_999_999_i64),
            stored_millis: 99_999_999_999_999_000,
            saturated: false,
        },
        Row {
            case: "an instant far before every year RFC 3339 can spell",
            delivered: json!(-99_999_999_999_999_i64),
            stored_millis: -99_999_999_999_999_000,
            saturated: false,
        },
        Row {
            case: "an instant whose millisecond count saturates past the epoch",
            delivered: json!(10_000_000_000_000_000_i64),
            stored_millis: i64::MAX,
            saturated: true,
        },
        Row {
            case: "an instant whose millisecond count saturates before the epoch",
            delivered: json!(-10_000_000_000_000_000_i64),
            stored_millis: i64::MIN,
            saturated: true,
        },
        Row {
            case: "an instant carrying a subsecond part",
            delivered: json!(1_704_067_200.25_f64),
            stored_millis: 1_704_067_200_250,
            saturated: false,
        },
    ]
}

/// One batch carrying `events`, for the monitor whose minted id is `monitor_id`.
fn batch(batch_id: &str, monitor: &str, monitor_id: &str, events: Vec<Value>) -> Value {
    json!({
        "BatchId": batch_id,
        "AppMonitorDetails": {"name": monitor, "id": monitor_id, "version": "1.0.0"},
        "UserDetails": {
            "userId": "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
            "sessionId": SESSION,
        },
        "RumEvents": Value::Array(events),
    })
}

/// The one session every batch below is collected from, which is also the log stream its
/// copies accumulate in.
const SESSION: &str = "ffffffff-eeee-4ddd-8ccc-bbbbbbbbbbbb";

/// Deliver one batch, asserting the data plane accepted it.
async fn deliver(emulator: &Emulator, case: &str, monitor_id: &str, body: Value) {
    let reply = emulator
        .rum(
            ACCOUNT_KEY,
            "POST",
            &format!("/appmonitors/{monitor_id}/"),
            Some(body),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected PutRumEvents to answer 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
}

/// The events `GetAppMonitorData` reports for `monitor` over `time_range`, each as the
/// document it is reported as.
async fn collected(emulator: &Emulator, case: &str, monitor: &str, time_range: Value) -> Vec<Value> {
    let reply = emulator
        .rum(
            ACCOUNT_KEY,
            "POST",
            &format!("/appmonitor/{monitor}/data"),
            Some(json!({"TimeRange": time_range})),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected GetAppMonitorData to answer 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.json(case)["Events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let text = entry.as_str().unwrap_or_else(|| {
                panic!("case {case:?}: a reported event must be a JSON string, got {entry}")
            });
            serde_json::from_str(text).unwrap_or_else(|error| {
                panic!("case {case:?}: a reported event must be a JSON document, got {text:?} ({error})")
            })
        })
        .collect()
}

/// The narrowest window that covers an event at `millis`.
///
/// Both of `TimeRange`'s bounds are inclusive, so a positive instant is asked for by the
/// single millisecond it falls in. `Before` is modelled `@default(0)` and documented "If
/// you omit this, the time range extends to the time that this operation is performed", so
/// an instant at or before the epoch is asked for by its `After` alone: a `Before` of zero
/// is that default, which stands for now.
fn window_covering(millis: i64) -> Value {
    if millis > 0 {
        json!({"After": millis, "Before": millis})
    } else {
        json!({"After": millis})
    }
}

/// A window that starts one millisecond AFTER an event at `millis`, which therefore covers
/// it nowhere.
fn window_after(millis: i64) -> Value {
    json!({"After": millis.saturating_add(1)})
}

#[tokio::test]
async fn every_delivered_instant_is_stored_and_reported_as_the_instant_delivered() {
    let emulator = Emulator::new();
    for (index, row) in rows().iter().enumerate() {
        // One monitor per row, so the window a row asks for selects from its own event
        // only: two rows' instants can be one second apart.
        let monitor = format!("instant-{index}");
        let monitor_id = emulator.create_monitor(&monitor).await;
        deliver(
            &emulator,
            row.case,
            &monitor_id,
            batch(
                "11111111-2222-4333-8444-555555555555",
                &monitor,
                &monitor_id,
                vec![row.event(index)],
            ),
        )
        .await;

        let reported = collected(
            &emulator,
            row.case,
            &monitor,
            window_covering(row.stored_millis),
        )
        .await;
        assert_eq!(
            reported.len(),
            1,
            "case {:?}: the window covering the delivered instant must report the one \
             accepted event, got {reported:?}",
            row.case
        );
        assert_eq!(
            reported[0]["event_id"].as_str(),
            Some(row.event_id(index).as_str()),
            "case {:?}: expected the accepted event to be reported, got {:?}",
            row.case,
            reported[0]
        );
        assert_eq!(
            reported[0]["event_timestamp"].as_i64(),
            Some(row.stored_millis),
            "case {:?}: expected the reported document to carry the delivered instant as {} \
             milliseconds since the epoch, got {:?}",
            row.case,
            row.stored_millis,
            reported[0]["event_timestamp"]
        );

        // A window that starts past the event covers it nowhere — except for an instant
        // whose millisecond count saturated, where there IS no instant past it to ask
        // from.
        if !row.saturated {
            let outside =
                collected(&emulator, row.case, &monitor, window_after(row.stored_millis)).await;
            assert!(
                outside.is_empty(),
                "case {:?}: a window starting after the delivered instant must report \
                 nothing, got {outside:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn every_delivered_instant_reaches_the_cloudwatch_logs_copy() {
    let emulator = Emulator::new();
    let monitor = "instant-copies";
    let created = emulator
        .rum(
            ACCOUNT_KEY,
            "POST",
            "/appmonitor",
            Some(json!({
                "Name": monitor,
                "Domain": "example.com",
                "CwLogEnabled": true,
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case \"setup\": expected CreateAppMonitor to answer 200, got {} {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let monitor_id = created.json("setup")["Id"]
        .as_str()
        .expect("CreateAppMonitor must answer an Id")
        .to_string();

    // One batch carrying every row's instant: the copies are one log event per delivered
    // event, in delivery order.
    let rows = rows();
    let events: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| row.event(index))
        .collect();
    deliver(
        &emulator,
        "the copies",
        &monitor_id,
        batch(
            "22222222-2222-4333-8444-555555555555",
            monitor,
            &monitor_id,
            events,
        ),
    )
    .await;

    // The group the copies land in is the one RUM ADVERTISES for this monitor: part of
    // that name is chosen by the service, so it is read off the response rather than
    // rebuilt from the monitor's name.
    let read = emulator
        .rum(ACCOUNT_KEY, "GET", &format!("/appmonitor/{monitor}"), None)
        .await;
    let advertised = read.json("the copies");
    let log_group = advertised["AppMonitor"]["DataStorage"]["CwLog"]["CwLogGroup"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case \"the copies\": expected GetAppMonitor to advertise a CwLogGroup, got \
                 {advertised}"
            )
        })
        .to_string();

    let (status, body) = emulator
        .logs(
            "GetLogEvents",
            &json!({
                "logGroupName": log_group,
                "logStreamName": SESSION,
                "startFromHead": true,
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the copies\": expected GetLogEvents to answer 200, got {status} {body}"
    );
    let copies: Vec<Value> = body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| {
            let message = event["message"].as_str().unwrap_or_else(|| {
                panic!("case \"the copies\": a log event must carry a message, got {event}")
            });
            serde_json::from_str(message).unwrap_or_else(|error| {
                panic!("case \"the copies\": a copy must be a JSON document, got {message:?} ({error})")
            })
        })
        .collect();
    assert_eq!(
        copies.len(),
        rows.len(),
        "case \"the copies\": expected one copy per delivered event, got {copies:?}"
    );
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(
            copies[index]["event_id"].as_str(),
            Some(row.event_id(index).as_str()),
            "case {:?}: expected the copies in delivery order, got {:?}",
            row.case,
            copies[index]
        );
        assert_eq!(
            copies[index]["event_timestamp"].as_i64(),
            Some(row.stored_millis),
            "case {:?}: expected the copy to carry the delivered instant as {} milliseconds \
             since the epoch, got {:?}",
            row.case,
            row.stored_millis,
            copies[index]["event_timestamp"]
        );
    }
}

/// How many milliseconds one second is: the scale `event_timestamp` is on, while the
/// `log_stream` instant beside it carries whole seconds.
const MILLIS_PER_SECOND: i64 = 1_000;

/// How many nanoseconds one millisecond is: the scale the subsecond half of that
/// `log_stream` instant is on.
const NANOS_PER_MILLI: i64 = 1_000_000;

/// One event whose occurrence instant sits far from the moment its batch is received, and
/// every instant the reported document must then carry for it.
///
/// Its own table rather than more columns on [`Row`]: that one varies the VALUE of the
/// instant (the unit it is carried in and the bounds it saturates at), while these rows vary
/// the DIRECTION and distance from the moment of receipt, which is what tells the instant the
/// client supplied apart from the one the service received the batch at — and a saturated
/// instant, which `Row` needs, has no window past it to ask the exclusion question with.
struct BackDated {
    case: &'static str,
    /// `RumEvent$timestamp` as the wire carries it: the epoch seconds restJson1 carries a
    /// `Timestamp` as.
    delivered: Value,
    /// The document's `event_timestamp`: that instant in epoch milliseconds.
    millis: i64,
    /// The whole seconds the document's `log_stream` instant carries...
    seconds: i64,
    /// ...and the nanoseconds within that second.
    nanos: i64,
    /// Whether the instant is BEFORE the moment the batch is received. Every row below sits
    /// decades from any run's clock, so this is a property of the row rather than of when
    /// the suite runs.
    before_receipt: bool,
}

/// The occurrence instants the rows deliver: a decade before the batch is received, the
/// epoch, a day before it, one carrying a subsecond part, and one far after the batch is
/// received — so the rows span both directions away from the receipt moment, both sides of
/// the epoch, and both halves of the `log_stream` instant.
fn back_dated() -> Vec<BackDated> {
    vec![
        BackDated {
            // 2015-01-01T00:00:00Z.
            case: "a decade before the batch is received",
            delivered: json!(1_420_070_400_i64),
            millis: 1_420_070_400_000,
            seconds: 1_420_070_400,
            nanos: 0,
            before_receipt: true,
        },
        BackDated {
            case: "the epoch itself",
            delivered: json!(0_i64),
            millis: 0,
            seconds: 0,
            nanos: 0,
            before_receipt: true,
        },
        BackDated {
            case: "a day before the epoch",
            delivered: json!(-86_400_i64),
            millis: -86_400_000,
            seconds: -86_400,
            nanos: 0,
            before_receipt: true,
        },
        BackDated {
            case: "an instant carrying a subsecond part",
            delivered: json!(1_420_070_400.5_f64),
            millis: 1_420_070_400_500,
            seconds: 1_420_070_400,
            nanos: 500_000_000,
            before_receipt: true,
        },
        BackDated {
            // 2100-01-01T00:00:00Z: a client whose own clock runs ahead of the service's.
            case: "an instant far after the batch is received",
            delivered: json!(4_102_444_800_i64),
            millis: 4_102_444_800_000,
            seconds: 4_102_444_800,
            nanos: 0,
            before_receipt: false,
        },
    ]
}

/// A window that covers the moment the batch was received but NOT the instant the client
/// supplied for the event.
///
/// For an instant before that moment it is the window that starts one millisecond after the
/// event and extends to the instant the query runs at ([`window_after`]); for one after it,
/// it starts at the epoch and ends at that same instant, which is still before the event.
fn window_excluding(millis: i64, before_receipt: bool) -> Value {
    if before_receipt {
        window_after(millis)
    } else {
        json!({"After": 0})
    }
}

/// The one instant a document carries, read off its `log_stream` member and put on the
/// millisecond scale `event_timestamp` is expressed on. A member the document does not
/// carry as an integer is no instant at all, so it fails the case rather than reading as
/// zero.
fn log_stream_millis(case: &str, document: &Value) -> i64 {
    let half = |member: &str| {
        document["log_stream"][member].as_i64().unwrap_or_else(|| {
            panic!(
                "case {case:?}: the log_stream instant must carry {member} as an integer, got \
                 {}",
                document["log_stream"]
            )
        })
    };
    half("seconds")
        .saturating_mul(MILLIS_PER_SECOND)
        .saturating_add(half("nanos") / NANOS_PER_MILLI)
}

#[tokio::test]
async fn the_reported_instants_are_the_supplied_occurrence_instant_not_the_receipt_clock() {
    let emulator = Emulator::new();
    for (index, row) in back_dated().iter().enumerate() {
        // One monitor per row, so each window selects from that row's event alone.
        let monitor = format!("occurrence-{index}");
        let monitor_id = emulator.create_monitor(&monitor).await;
        let event_id = event_id(index);
        deliver(
            &emulator,
            row.case,
            &monitor_id,
            batch(
                "33333333-2222-4333-8444-555555555555",
                &monitor,
                &monitor_id,
                vec![event_at(&event_id, &row.delivered)],
            ),
        )
        .await;

        // The window covering the instant the CLIENT supplied reports the event, and the
        // document places it at that instant on both of the scales it carries it on.
        let reported = collected(&emulator, row.case, &monitor, window_covering(row.millis)).await;
        assert_eq!(
            reported.len(),
            1,
            "case {:?}: the window covering the supplied instant must report the one \
             accepted event, got {reported:?}",
            row.case
        );
        let document = &reported[0];
        assert_eq!(
            document["event_id"].as_str(),
            Some(event_id.as_str()),
            "case {:?}: expected the accepted event to be reported, got {document}",
            row.case
        );
        assert_eq!(
            document["event_timestamp"].as_i64(),
            Some(row.millis),
            "case {:?}: expected event_timestamp to be the supplied instant as {} \
             milliseconds since the epoch, got {:?}",
            row.case,
            row.millis,
            document["event_timestamp"]
        );
        assert_eq!(
            document["log_stream"]["seconds"].as_i64(),
            Some(row.seconds),
            "case {:?}: expected the log_stream instant to carry the supplied instant's {} \
             whole seconds, got {}",
            row.case,
            row.seconds,
            document["log_stream"]
        );
        assert_eq!(
            document["log_stream"]["nanos"].as_i64(),
            Some(row.nanos),
            "case {:?}: expected the log_stream instant to carry the supplied instant's {} \
             nanoseconds within that second, got {}",
            row.case,
            row.nanos,
            document["log_stream"]
        );
        assert_eq!(
            log_stream_millis(row.case, document),
            document["event_timestamp"].as_i64().unwrap_or_default(),
            "case {:?}: the document's two instants are the ONE supplied instant on two \
             scales, got {document}",
            row.case
        );

        // And a window that covers the moment the batch was RECEIVED, but not the instant
        // the client supplied, reports nothing: the receipt clock stamped neither member.
        let outside = collected(
            &emulator,
            row.case,
            &monitor,
            window_excluding(row.millis, row.before_receipt),
        )
        .await;
        assert!(
            outside.is_empty(),
            "case {:?}: a window covering the moment of receipt but not the supplied \
             instant must report nothing, got {outside:?}",
            row.case
        );

        // Reading it again reports the same document: a read replays what was stored
        // instead of re-deriving any instant at the moment it runs.
        let again = collected(&emulator, row.case, &monitor, window_covering(row.millis)).await;
        assert_eq!(
            again, reported,
            "case {:?}: expected a second read to report the same document, got {again:?} \
             after {reported:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn two_deliveries_of_one_event_report_the_one_supplied_instant() {
    let emulator = Emulator::new();
    // 2015-01-01T00:00:00Z: decades from any run's clock, so neither delivery can be
    // mistaken for it.
    let supplied_seconds = 1_420_070_400_i64;
    let supplied = json!(supplied_seconds);
    let supplied_millis = supplied_seconds * MILLIS_PER_SECOND;
    let event_id = "0000beef-2234-4234-8234-123456789012";

    // The SAME event — one id, one instant — delivered twice: in a batch of its own to a
    // monitor of its own, created and written one after the other, so the two deliveries
    // are received at different moments.
    let mut reported: Vec<(&str, Value, Value)> = Vec::new();
    for (case, monitor, batch_id) in [
        (
            "the first delivery",
            "repeated-first",
            "44444444-2222-4333-8444-555555555555",
        ),
        (
            "the second delivery",
            "repeated-second",
            "55555555-2222-4333-8444-555555555555",
        ),
    ] {
        let monitor_id = emulator.create_monitor(monitor).await;
        deliver(
            &emulator,
            case,
            &monitor_id,
            batch(
                batch_id,
                monitor,
                &monitor_id,
                vec![event_at(event_id, &supplied)],
            ),
        )
        .await;
        let documents = collected(&emulator, case, monitor, window_covering(supplied_millis)).await;
        assert_eq!(
            documents.len(),
            1,
            "case {case:?}: the window covering the supplied instant must report the one \
             accepted event, got {documents:?}"
        );
        assert_eq!(
            documents[0]["event_timestamp"].as_i64(),
            Some(supplied_millis),
            "case {case:?}: expected event_timestamp to be the supplied instant as \
             {supplied_millis} milliseconds since the epoch, got {:?}",
            documents[0]["event_timestamp"]
        );
        reported.push((
            case,
            documents[0]["event_timestamp"].clone(),
            documents[0]["log_stream"].clone(),
        ));
    }

    let (first_case, first_millis, first_log_stream) = &reported[0];
    let (second_case, second_millis, second_log_stream) = &reported[1];
    assert_eq!(
        first_millis, second_millis,
        "case {first_case:?} vs {second_case:?}: the instant is the event's, so two \
         deliveries of it must report one event_timestamp, got {first_millis} and \
         {second_millis}"
    );
    assert_eq!(
        first_log_stream, second_log_stream,
        "case {first_case:?} vs {second_case:?}: the instant is the event's, so two \
         deliveries of it must report one log_stream instant, got {first_log_stream} and \
         {second_log_stream}"
    );
}
