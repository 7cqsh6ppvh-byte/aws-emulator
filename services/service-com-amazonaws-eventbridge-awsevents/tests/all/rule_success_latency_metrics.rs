// SPDX-License-Identifier: CC0-1.0

//! What a SUCCEEDED target invocation reports about how long it waited, on the
//! matched rule's own `AWS/Events` `IngestionToInvocationSuccessLatency`, end to
//! end over the wire with CloudWatch and SQS mounted beside EventBridge on one
//! engine.
//!
//! The RULE asserted here: for every handover whose target ACCEPTED the event,
//! EventBridge publishes one `IngestionToInvocationSuccessLatency` observation —
//! the span from the instant it received the event to the instant that
//! invocation succeeded, in `Milliseconds`, a finite number that is not negative
//! — under each of the three dimension sets an `AWS/Events` per-rule series is
//! published under; a handover whose invocation was MADE AND REFUSED reports
//! nothing into that series at all, while still reporting the spans its
//! invocation took to start and to finish
//! (`IngestionToInvocationStartLatency`, `IngestionToInvocationCompleteLatency`),
//! which are facts about an invocation rather than about its outcome. A dimension
//! set nothing was published under answers with no datapoint at all rather than
//! with a zero one ("CloudWatch treats each unique combination of dimensions as a
//! separate metric", `GetMetricStatistics$Dimensions`).
//!
//! That is what a client monitoring rule health reads: a dashboard tracking how
//! long successful deliveries are taking, beside the `Invocations` count of how
//! many there were, and an alarm that must leave `INSUFFICIENT_DATA` once a rule
//! starts delivering.
//!
//! The table spans the class rather than one case: its rows differ along the BUS
//! the rule lives on (the default one, a custom one, and one whose name carries a
//! dot), along HOW MANY matching events the round publishes (so an observation
//! count is a count rather than a flag), and along what the target's own policy
//! does with the delivery — admits it, so every handover succeeded, or admits
//! nothing, so every handover was refused and parked.
//!
//! The metric and dimension names are this crate's own constants
//! (`service_com_amazonaws_eventbridge_awsevents::state`); the harness (the
//! router with EventBridge, SQS and CloudWatch on one engine) is the one
//! `target_dispatch` owns.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{
    DEFAULT_EVENT_BUS_NAME, INGESTION_TO_INVOCATION_COMPLETE_LATENCY_METRIC,
    INGESTION_TO_INVOCATION_START_LATENCY_METRIC,
    INGESTION_TO_INVOCATION_SUCCESS_LATENCY_METRIC, INVOCATIONS_METRIC, METRIC_NAMESPACE,
    METRIC_UNIT_MILLISECONDS,
};

use crate::target_dispatch::{
    account_dimensions, bus_dimensions, cloudwatch, drain, emulator, events, given_queue,
    given_queue_with_policy, metric_sum_over, rule_dimensions, rule_name_dimensions, Emulator,
    DETAIL_TYPE, SOURCE,
};

/// The rule every event below matches, and the one on the same bus that nothing
/// published here matches.
const MATCHING_RULE: &str = "delivering";
const SIBLING_RULE: &str = "idle";

/// The source the sibling rule pins, which nothing published below carries.
const OTHER_SOURCE: &str = "com.demo.unmatched";

/// The id of the one target each rule carries.
const TARGET_ID: &str = "t1";

/// How long a delivery or an observation is looked for before its absence is
/// taken as the answer, and how long one wait between two looks is. Generous: the
/// deadline is only there so something that never arrives fails an assertion
/// instead of hanging, and nothing below asserts on how long anything took.
const BUDGET: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How far back and ahead of now a read's window reaches, in seconds: wide enough
/// that a just-published observation is inside it whichever minute it landed in,
/// and reaching past now the way a client watching a live series reads it.
const WINDOW_BEFORE_SECS: f64 = 1_200.0;
const WINDOW_AFTER_SECS: f64 = 300.0;

/// The two latencies every MADE invocation reports, whichever way it then went:
/// the span until the invocation was made and the span until it was finished
/// with. Named from this crate's own constants, and asserted beside the success
/// latency so "the success series is empty" is told from "no latency was reported
/// at all".
const MADE_INVOCATION_LATENCIES: [&str; 2] = [
    INGESTION_TO_INVOCATION_START_LATENCY_METRIC,
    INGESTION_TO_INVOCATION_COMPLETE_LATENCY_METRIC,
];

/// Seconds since the epoch, as a read's `StartTime` / `EndTime` carry it.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// One row: the bus, how many matching events the round publishes, and whether
/// the target queue's own policy admits the delivery.
struct Row {
    case: &'static str,
    bus: &'static str,
    events: usize,
    admitted: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the default bus, one event the target admits",
            bus: DEFAULT_EVENT_BUS_NAME,
            events: 1,
            admitted: true,
        },
        Row {
            case: "a custom bus, three events the target admits",
            bus: "orders-bus",
            events: 3,
            admitted: true,
        },
        Row {
            case: "a custom bus whose name carries a dot, two events the target's policy refuses",
            bus: "payments.bus-2",
            events: 2,
            admitted: false,
        },
    ]
}

/// Create `bus` unless it is the one every account already holds.
async fn given_bus(emulator: &Emulator, case: &str, bus: &str) {
    if bus == DEFAULT_EVENT_BUS_NAME {
        return;
    }
    let (status, created) = events(emulator, "CreateEventBus", &json!({ "Name": bus })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateEventBus answered {status} {created}"
    );
}

/// An ENABLED rule called `name` on `bus` pinning `source`, carrying `target` as
/// its one target.
async fn given_rule(
    emulator: &Emulator,
    case: &str,
    bus: &str,
    name: &str,
    source: &str,
    target: Value,
) {
    let pattern = json!({ "source": [source], "detail-type": [DETAIL_TYPE] }).to_string();
    let (status, body) = events(
        emulator,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": bus,
            "EventPattern": pattern,
            "State": "ENABLED",
        }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: PutRule answered {status} {body}");
    let (status, body) = events(
        emulator,
        "PutTargets",
        &json!({ "Rule": name, "EventBusName": bus, "Targets": [target] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutTargets answered {status} {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {body}"
    );
}

/// Publish one matching event onto `bus`, carrying `nonce` in its detail.
async fn publish_onto(emulator: &Emulator, case: &str, bus: &str, nonce: &str) {
    let (status, body) = events(
        emulator,
        "PutEvents",
        &json!({
            "Entries": [{
                "EventBusName": bus,
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "nonce": nonce }).to_string(),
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
        "case {case:?}: PutEvents reported a failed entry: {body}"
    );
}

/// Everything the queue at `url` holds once it holds `want` messages, so a
/// delivery still in flight is looked for again rather than read as missing.
async fn drained_until(emulator: &Emulator, url: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut held = Vec::new();
    loop {
        held.extend(drain(emulator, url).await);
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What one read of a latency series answers, reduced to the facts a reader acts
/// on.
#[derive(Debug, Default)]
struct Reading {
    /// How many datapoints the read answered at all.
    datapoints: usize,
    /// The total of the `SampleCount` statistic: how many observations the series
    /// holds over the window.
    observations: f64,
    /// The total of the `Sum` statistic, and the smallest `Minimum` and largest
    /// `Maximum` any window reported.
    sum: f64,
    smallest: Option<f64>,
    largest: Option<f64>,
    /// The units the datapoints carry, each named once.
    units: Vec<String>,
}

/// Read the series `(metric, dimensions)` of EventBridge's own namespace the way a
/// client watching a live series reads it: a wide window whose end is ahead of
/// now, folded into the 60-second periods the series is published at.
async fn read_series(emulator: &Emulator, case: &str, metric: &str, dimensions: &Value) -> Reading {
    let now = epoch_seconds();
    let (status, stats) = cloudwatch(
        emulator,
        "GetMetricStatistics",
        &json!({
            "Namespace": METRIC_NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": now - WINDOW_BEFORE_SECS,
            "EndTime": now + WINDOW_AFTER_SECS,
            "Period": 60,
            "Statistics": ["Sum", "SampleCount", "Minimum", "Maximum"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricStatistics answered {status} {stats}"
    );
    let points = stats["Datapoints"].as_array().cloned().unwrap_or_default();
    let mut reading = Reading {
        datapoints: points.len(),
        ..Reading::default()
    };
    for point in &points {
        reading.sum += point["Sum"].as_f64().unwrap_or_default();
        reading.observations += point["SampleCount"].as_f64().unwrap_or_default();
        if let Some(smallest) = point["Minimum"].as_f64() {
            reading.smallest = Some(
                reading
                    .smallest
                    .map_or(smallest, |held: f64| held.min(smallest)),
            );
        }
        if let Some(largest) = point["Maximum"].as_f64() {
            reading.largest = Some(reading.largest.map_or(largest, |held: f64| held.max(largest)));
        }
        if let Some(unit) = point["Unit"].as_str() {
            reading.units.push(unit.to_string());
        }
    }
    reading.units.sort();
    reading.units.dedup();
    reading
}

/// The same read, taken again until the series accounts for at least `want`
/// observations: a series still being written is read again rather than asserted
/// on. A `want` of none is answered by the first read, because an empty series is
/// what it expects.
async fn settled_series(
    emulator: &Emulator,
    case: &str,
    metric: &str,
    dimensions: &Value,
    want: f64,
) -> Reading {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reading = read_series(emulator, case, metric, dimensions).await;
        if reading.observations >= want || Instant::now() >= deadline {
            return reading;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert the latency series `metric` holds `want` observations under
/// `dimensions`, and — where it holds any — that each of them is a number of
/// milliseconds a span can be.
async fn assert_latency(
    emulator: &Emulator,
    case: &str,
    metric: &str,
    dimensioned: &str,
    dimensions: &Value,
    want: f64,
) {
    let reading = settled_series(emulator, case, metric, dimensions, want).await;
    if want == 0.0 {
        // A series nothing was published into answers with NO datapoint at all,
        // which is what a client tells from a zero one.
        assert_eq!(
            reading.datapoints, 0,
            "case {case:?}: expected {metric} read under {dimensioned} to answer with no \
             datapoint at all, got {reading:?}"
        );
        return;
    }
    assert_eq!(
        reading.observations, want,
        "case {case:?}: expected the {metric} series under {dimensioned} to hold {want} \
         observation(s), got {reading:?}"
    );
    assert_eq!(
        reading.units,
        vec![METRIC_UNIT_MILLISECONDS.to_string()],
        "case {case:?}: expected the {metric} series under {dimensioned} in \
         {METRIC_UNIT_MILLISECONDS}, got {reading:?}"
    );
    // A SPAN rather than a tally: a measured number of milliseconds, so every
    // observation is a finite figure that is not negative. How long it is is the
    // host's business and is not asserted on.
    let smallest = reading
        .smallest
        .unwrap_or_else(|| panic!("case {case:?}: the {metric} series reported no Minimum"));
    let largest = reading
        .largest
        .unwrap_or_else(|| panic!("case {case:?}: the {metric} series reported no Maximum"));
    assert!(
        smallest.is_finite() && smallest >= 0.0 && largest.is_finite() && largest >= smallest,
        "case {case:?}: expected every {metric} observation under {dimensioned} to be a finite, \
         non-negative number of milliseconds, got {reading:?}"
    );
    assert!(
        reading.sum.is_finite() && reading.sum >= smallest,
        "case {case:?}: expected the {metric} total under {dimensioned} to be the sum of its \
         observations, got {reading:?}"
    );
}

/// The narrow read a client polling for "has a delivery succeeded yet" takes: the
/// two statistics it acts on, at the period the series is published at. Answers
/// the datapoints it reported.
async fn polled_probe(emulator: &Emulator, case: &str, metric: &str, dimensions: &Value) -> Vec<Value> {
    let now = epoch_seconds();
    let (status, stats) = cloudwatch(
        emulator,
        "GetMetricStatistics",
        &json!({
            "Namespace": METRIC_NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": now - 300.0,
            "EndTime": now + 300.0,
            "Period": 60,
            "Statistics": ["SampleCount", "Minimum"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricStatistics answered {status} {stats}"
    );
    stats["Datapoints"].as_array().cloned().unwrap_or_default()
}

#[tokio::test]
async fn a_succeeded_delivery_reports_its_ingestion_to_success_span() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        given_bus(&emulator, case, row.bus).await;
        // The target queue: one whose policy grants this service the send, and one
        // that has granted nothing — the second refuses the delivery the invocation
        // was made for.
        let (target_url, target_arn) = if row.admitted {
            given_queue(&emulator, "deliveries").await
        } else {
            given_queue_with_policy(&emulator, "deliveries", None).await
        };
        let (dead_letter_url, dead_letter_arn) = given_queue(&emulator, "dead-letters").await;
        given_rule(
            &emulator,
            case,
            row.bus,
            MATCHING_RULE,
            SOURCE,
            json!({
                "Id": TARGET_ID,
                "Arn": target_arn,
                // No retry at all, so each handover is exactly one invocation.
                "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 },
                "DeadLetterConfig": { "Arn": dead_letter_arn },
            }),
        )
        .await;
        given_rule(
            &emulator,
            case,
            row.bus,
            SIBLING_RULE,
            OTHER_SOURCE,
            json!({ "Id": TARGET_ID, "Arn": dead_letter_arn }),
        )
        .await;

        for round in 0..row.events {
            publish_onto(&emulator, case, row.bus, &format!("n-{round}")).await;
        }

        // What the invocations came to, observed where a client observes it: the
        // messages the target holds, and the dead letters a refusal parked. The
        // latency series below are about THESE deliveries.
        let (want_delivered, want_parked) = if row.admitted {
            (row.events, 0)
        } else {
            (0, row.events)
        };
        let delivered = drained_until(&emulator, &target_url, want_delivered).await;
        let parked = drained_until(&emulator, &dead_letter_url, want_parked).await;
        assert_eq!(
            delivered.len(),
            want_delivered,
            "case {case:?}: expected the target to hold {want_delivered} event(s), got \
             {delivered:?}"
        );
        assert_eq!(
            parked.len(),
            want_parked,
            "case {case:?}: expected {want_parked} dead letter(s), got {parked:?}"
        );

        let succeeded = if row.admitted {
            f64::from(u32::try_from(row.events).unwrap_or(u32::MAX))
        } else {
            0.0
        };
        let made = f64::from(u32::try_from(row.events).unwrap_or(u32::MAX));

        // The success span, under each of the three dimension sets an
        // `AWS/Events` per-rule series is published under: one observation per
        // handover the target ACCEPTED, and no datapoint at all where none did.
        let published: [(&str, Value); 3] = [
            ("no dimension at all", account_dimensions()),
            ("the rule name alone", rule_name_dimensions(MATCHING_RULE)),
            ("the bus and the rule", rule_dimensions(row.bus, MATCHING_RULE)),
        ];
        for (dimensioned, dimensions) in &published {
            assert_latency(
                &emulator,
                case,
                INGESTION_TO_INVOCATION_SUCCESS_LATENCY_METRIC,
                dimensioned,
                dimensions,
                succeeded,
            )
            .await;
            // Beside it, the two spans EVERY made invocation reports, whichever
            // way it went: they are facts about the invocation rather than about
            // its outcome, so a refused round holds them and holds no success
            // span.
            for metric in MADE_INVOCATION_LATENCIES {
                assert_latency(&emulator, case, metric, dimensioned, dimensions, made).await;
            }
        }

        // And the dimension sets nothing is published under: the bus with no rule,
        // and the rule the events never matched.
        for (dimensioned, dimensions) in [
            ("the bus with no rule", bus_dimensions(row.bus)),
            (
                "the sibling rule's name alone",
                rule_name_dimensions(SIBLING_RULE),
            ),
            (
                "the sibling rule's whole identity",
                rule_dimensions(row.bus, SIBLING_RULE),
            ),
        ] {
            for metric in [
                INGESTION_TO_INVOCATION_SUCCESS_LATENCY_METRIC,
                MADE_INVOCATION_LATENCIES[0],
                MADE_INVOCATION_LATENCIES[1],
            ] {
                assert_latency(&emulator, case, metric, dimensioned, &dimensions, 0.0).await;
            }
        }

        // The count beside the span: a client reads how many deliveries succeeded
        // off `Invocations` and how long they took off the success latency, so the
        // two agree about the same round.
        for (dimensioned, dimensions) in &published {
            let counted = metric_sum_over(&emulator, INVOCATIONS_METRIC, dimensions).await;
            assert_eq!(
                counted, succeeded,
                "case {case:?}: expected {INVOCATIONS_METRIC} under {dimensioned} to sum to \
                 {succeeded}, got {counted}"
            );
        }

        // Read the way a client POLLING for a successful delivery reads it —
        // naming only the two statistics it acts on — the series answers the same
        // way: a datapoint carrying a non-negative minimum in milliseconds where a
        // delivery succeeded, and nothing at all where none did.
        let probed = polled_probe(
            &emulator,
            case,
            INGESTION_TO_INVOCATION_SUCCESS_LATENCY_METRIC,
            &rule_name_dimensions(MATCHING_RULE),
        )
        .await;
        if row.admitted {
            assert!(
                !probed.is_empty(),
                "case {case:?}: expected the success latency poll to answer at least one \
                 datapoint, got {probed:?}"
            );
            let observations: f64 = probed
                .iter()
                .filter_map(|point| point["SampleCount"].as_f64())
                .sum();
            assert_eq!(
                observations, succeeded,
                "case {case:?}: expected the success latency poll to account for {succeeded} \
                 observation(s), got {probed:?}"
            );
            for point in &probed {
                assert_eq!(
                    point["Unit"],
                    json!(METRIC_UNIT_MILLISECONDS),
                    "case {case:?}: expected every polled datapoint in \
                     {METRIC_UNIT_MILLISECONDS}, got {point}"
                );
                let smallest = point["Minimum"].as_f64().unwrap_or_else(|| {
                    panic!("case {case:?}: a polled datapoint carries no Minimum: {point}")
                });
                assert!(
                    smallest.is_finite() && smallest >= 0.0,
                    "case {case:?}: expected the polled minimum to be a finite, non-negative \
                     number of milliseconds, got {smallest}"
                );
            }
        } else {
            assert!(
                probed.is_empty(),
                "case {case:?}: expected the success latency poll to answer nothing for a round \
                 whose every delivery was refused, got {probed:?}"
            );
        }
    }
}
