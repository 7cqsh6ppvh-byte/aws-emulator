// SPDX-License-Identifier: CC0-1.0

//! The `AWS/Events` telemetry a client reads WITHOUT naming a rule, and the
//! LATENCY a delivery reports — end to end over the wire with CloudWatch and
//! Amazon SQS mounted beside EventBridge on one engine.
//!
//! The RULE asserted here: every observation EventBridge publishes about a rule
//! into `AWS/Events` is published under each of the three dimension sets that
//! namespace reports at — no dimension at all (the account level), the rule's
//! name on its own, and the rule's whole identity (`EventBusName` together with
//! `RuleName`) — because "CloudWatch treats each unique combination of dimensions
//! as a separate metric" (`GetMetricStatistics$Dimensions`), so a set nothing is
//! published under answers with no datapoint at all. The account-level series is
//! therefore the ACCOUNT's total: an observation of every rule lands in it, while
//! the two dimensioned sets hold only the rule they name. And a handover the
//! target accepted publishes two more observations, in `Milliseconds`: how long
//! its event waited between being ingested and that invocation being made, and
//! between being ingested and that invocation being finished with.
//!
//! The table spans the class rather than one case: its rows differ along the BUS
//! the rules live on (the default one, a custom one, and a custom one whose name
//! carries a dot), along HOW MANY rules of that bus the published events match
//! (one, and two — so an account-level total is a total rather than a copy of one
//! rule's count), along HOW MANY events the round publishes (so a count is a count
//! rather than a flag), and along whether the matching rules carry a TARGET at all
//! (which is what tells a MATCH apart from a DELIVERY).
//!
//! Nothing here asserts on how long anything took: a latency's VALUE is only
//! required to be a finite, non-negative number of milliseconds, which is what
//! makes it a span rather than a tally, and the deliveries are waited for by
//! polling the queue for the CONDITION.
//!
//! The harness (the router with EventBridge, Amazon SQS and CloudWatch on one
//! engine) is the one `target_dispatch` owns.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{
    DEFAULT_EVENT_BUS_NAME, INVOCATIONS_CREATED_METRIC, INVOCATIONS_METRIC,
    INVOCATION_ATTEMPTS_METRIC, MATCHED_EVENTS_METRIC, METRIC_NAMESPACE, METRIC_UNIT_COUNT,
    METRIC_UNIT_MILLISECONDS, SUCCESSFUL_INVOCATION_ATTEMPTS_METRIC, TRIGGERED_RULES_METRIC,
};

use crate::target_dispatch::{
    account_dimensions, cloudwatch, drain, emulator, events, given_queue, ordered, ordered_set,
    published_series, rule_dimensions, rule_name_dimensions, rule_series, Emulator,
    DELIVERY_LATENCY_METRICS, DETAIL_TYPE, SOURCE,
};

/// The rules the published events match — the second one only in the rows that
/// ask for two — and the one on the same bus they never match.
const MATCHING_RULES: [&str; 2] = ["watching-one", "watching-two"];
const SIBLING_RULE: &str = "watching-nothing";

/// The source the sibling rule pins, which nothing published below carries.
const OTHER_SOURCE: &str = "com.demo.unmatched";

/// How long a delivery is polled for before its absence is taken as an answer,
/// and how long one wait between two polls is. Generous: the deadline is only
/// there so a delivery that never arrives fails an assertion instead of hanging,
/// and nothing below asserts on how long anything took.
const DELIVERY_BUDGET: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How far back and ahead of now a read's window reaches, in seconds: wide enough
/// that a just-published datapoint is inside it whichever minute it landed in, and
/// reaching past now the way a client watching a live series reads it.
const WINDOW_BEFORE_SECS: f64 = 1_200.0;
const WINDOW_AFTER_SECS: f64 = 300.0;

/// The counters a MATCH is reported on, whatever became of the match.
const MATCH_METRICS: [&str; 2] = [MATCHED_EVENTS_METRIC, TRIGGERED_RULES_METRIC];

/// The counters an ACCEPTED handover is reported on.
const DELIVERY_METRICS: [&str; 4] = [
    INVOCATIONS_CREATED_METRIC,
    INVOCATIONS_METRIC,
    INVOCATION_ATTEMPTS_METRIC,
    SUCCESSFUL_INVOCATION_ATTEMPTS_METRIC,
];

/// Seconds since the epoch, as a read's `StartTime` / `EndTime` carry it.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// One row: the bus, how many of its rules the events match, how many events the
/// round publishes, and whether the matching rules carry a queue target.
struct Row {
    case: &'static str,
    bus: &'static str,
    matching: usize,
    events: usize,
    targeted: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the default bus, one matching rule, one event, a queue target",
            bus: DEFAULT_EVENT_BUS_NAME,
            matching: 1,
            events: 1,
            targeted: true,
        },
        Row {
            case: "a custom bus, two matching rules, three events, a queue target each",
            bus: "ledger-bus",
            matching: 2,
            events: 3,
            targeted: true,
        },
        Row {
            case: "a custom bus whose name carries a dot, two matching rules, two events, \
                   no target at all",
            bus: "ledger.bus-2",
            matching: 2,
            events: 2,
            targeted: false,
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

/// An ENABLED rule called `name` on `bus` pinning `source`, carrying `target_arn`
/// as its one target when the row asks for one.
async fn given_rule(
    emulator: &Emulator,
    case: &str,
    bus: &str,
    name: &str,
    source: &str,
    target_arn: Option<&str>,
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
    let Some(target_arn) = target_arn else {
        return;
    };
    let (status, body) = events(
        emulator,
        "PutTargets",
        &json!({
            "Rule": name,
            "EventBusName": bus,
            "Targets": [{ "Id": "t1", "Arn": target_arn }],
        }),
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
/// delivery still in flight is polled for again rather than read as missing.
async fn drained_until(emulator: &Emulator, url: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut held = Vec::new();
    loop {
        held.extend(drain(emulator, url).await);
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What one read of a series answers, reduced to the facts a reader acts on.
#[derive(Debug, Default)]
struct Reading {
    /// The total of the `Sum` statistic over every window of the read.
    sum: f64,
    /// The total of the `SampleCount` statistic: how many observations the series
    /// holds over the window.
    observations: f64,
    /// The smallest `Minimum` and the largest `Maximum` any window reported.
    smallest: Option<f64>,
    largest: Option<f64>,
    /// The units the datapoints carry, in name order and each named once.
    units: Vec<String>,
}

/// Read the series `(metric, dimensions)` of EventBridge's own namespace the way a
/// client watching a live series reads it.
async fn read_series(
    emulator: &Emulator,
    case: &str,
    metric: &str,
    dimensions: &Value,
) -> Reading {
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
    let mut reading = Reading::default();
    for point in &points {
        reading.sum += point["Sum"].as_f64().unwrap_or_default();
        reading.observations += point["SampleCount"].as_f64().unwrap_or_default();
        if let Some(smallest) = point["Minimum"].as_f64() {
            reading.smallest = Some(reading.smallest.map_or(smallest, |held: f64| held.min(smallest)));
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
/// observations: a count still being written is read again rather than asserted
/// on.
async fn settled_series(
    emulator: &Emulator,
    case: &str,
    metric: &str,
    dimensions: &Value,
    want: f64,
) -> Reading {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let reading = read_series(emulator, case, metric, dimensions).await;
        if reading.observations >= want || Instant::now() >= deadline {
            return reading;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn every_series_is_published_at_the_account_level_and_per_rule() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        given_bus(&emulator, case, row.bus).await;
        let target = if row.targeted {
            Some(given_queue(&emulator, "deliveries").await)
        } else {
            None
        };
        let target_arn = target.as_ref().map(|(_, arn)| arn.as_str());
        let matching = &MATCHING_RULES[..row.matching];
        for rule in matching {
            given_rule(&emulator, case, row.bus, rule, SOURCE, target_arn).await;
        }
        given_rule(
            &emulator,
            case,
            row.bus,
            SIBLING_RULE,
            OTHER_SOURCE,
            target_arn,
        )
        .await;

        for round in 0..row.events {
            publish_onto(&emulator, case, row.bus, &format!("n-{round}")).await;
        }

        // Per rule: one event, one match, and — where the rule carries a target —
        // one accepted handover.
        let per_rule = f64::from(u32::try_from(row.events).unwrap_or(u32::MAX));
        // Across the account: every matching rule's observations land in the one
        // dimensionless series.
        let rules = f64::from(u32::try_from(row.matching).unwrap_or(u32::MAX));
        let account_wide = per_rule * rules;

        // The deliveries themselves, so what the counters count is observable
        // beside them: one message per event per rule that carried a target.
        if let Some((url, _)) = &target {
            let want = row.events * row.matching;
            let delivered = drained_until(&emulator, url, want).await;
            assert_eq!(
                delivered.len(),
                want,
                "case {case:?}: expected one delivery per event per matching rule, \
                 got {delivered:?}"
            );
        }

        // Every counter, at the account level and under each rule.
        let counters: Vec<&str> = if row.targeted {
            MATCH_METRICS.iter().chain(&DELIVERY_METRICS).copied().collect()
        } else {
            MATCH_METRICS.to_vec()
        };
        for metric in counters {
            // The ACCOUNT-level series: the total of every matching rule's
            // observations, in `Count`.
            let account =
                settled_series(&emulator, case, metric, &account_dimensions(), account_wide).await;
            assert_eq!(
                (account.sum, account.observations),
                (account_wide, account_wide),
                "case {case:?}: expected the dimensionless {metric} series to hold \
                 {account_wide} observation(s) summing to {account_wide}, got {account:?}"
            );
            assert_eq!(
                account.units,
                vec![METRIC_UNIT_COUNT.to_string()],
                "case {case:?}: expected the dimensionless {metric} series in \
                 {METRIC_UNIT_COUNT}, got {account:?}"
            );
            // And the two dimensioned sets: each holds the one rule it names.
            for rule in matching {
                for (dimensioned, dimensions) in [
                    ("the rule name alone", rule_name_dimensions(rule)),
                    ("the bus and the rule", rule_dimensions(row.bus, rule)),
                ] {
                    let reading =
                        settled_series(&emulator, case, metric, &dimensions, per_rule).await;
                    assert_eq!(
                        (reading.sum, reading.observations),
                        (per_rule, per_rule),
                        "case {case:?}: expected {metric} for rule {rule} under \
                         {dimensioned} to hold {per_rule} observation(s) summing to \
                         {per_rule}, got {reading:?}"
                    );
                }
            }
            // The rule nothing matched has no series of its own at all, which is
            // what tells "no datapoint" from a zero one.
            let idle = read_series(&emulator, case, metric, &rule_name_dimensions(SIBLING_RULE))
                .await;
            assert_eq!(
                (idle.sum, idle.observations),
                (0.0, 0.0),
                "case {case:?}: expected no {metric} datapoint for the rule nothing \
                 matched, got {idle:?}"
            );
        }

        // The LATENCIES: one observation of each per accepted handover, in
        // `Milliseconds`, on each of the three sets — and none at all where
        // nothing was delivered.
        let delivered_handovers = if row.targeted { per_rule } else { 0.0 };
        for latency in DELIVERY_LATENCY_METRICS {
            for (dimensioned, dimensions, want) in [
                (
                    "no dimension at all",
                    account_dimensions(),
                    if row.targeted { account_wide } else { 0.0 },
                ),
                (
                    "the rule name alone",
                    rule_name_dimensions(matching[0]),
                    delivered_handovers,
                ),
                (
                    "the bus and the rule",
                    rule_dimensions(row.bus, matching[0]),
                    delivered_handovers,
                ),
            ] {
                let reading = settled_series(&emulator, case, latency, &dimensions, want).await;
                assert_eq!(
                    reading.observations, want,
                    "case {case:?}: expected the {latency} series under {dimensioned} to hold \
                     {want} observation(s), got {reading:?}"
                );
                if want == 0.0 {
                    continue;
                }
                assert_eq!(
                    reading.units,
                    vec![METRIC_UNIT_MILLISECONDS.to_string()],
                    "case {case:?}: expected the {latency} series under {dimensioned} in \
                     {METRIC_UNIT_MILLISECONDS}, got {reading:?}"
                );
                // A SPAN rather than a tally: a measured number of milliseconds,
                // so every observation is a finite figure that is not negative.
                // How long it is is the host's business and is not asserted on.
                let smallest = reading.smallest.unwrap_or_else(|| {
                    panic!("case {case:?}: the {latency} series reported no Minimum")
                });
                let largest = reading.largest.unwrap_or_else(|| {
                    panic!("case {case:?}: the {latency} series reported no Maximum")
                });
                assert!(
                    smallest.is_finite()
                        && smallest >= 0.0
                        && largest.is_finite()
                        && largest >= 0.0,
                    "case {case:?}: expected every {latency} observation under {dimensioned} \
                     to be a finite, non-negative number of milliseconds, got {reading:?}"
                );
                assert!(
                    reading.sum.is_finite() && reading.sum >= smallest,
                    "case {case:?}: expected the {latency} total under {dimensioned} to be \
                     the sum of its observations, got {reading:?}"
                );
            }
        }

        // And the series CloudWatch holds in the namespace: each series of each
        // matching rule under each of the three dimension sets, and nothing for
        // the rule that matched nothing.
        let mut expected: Vec<Value> = Vec::new();
        for rule in matching {
            let mut metrics = MATCH_METRICS.to_vec();
            if row.targeted {
                metrics.extend(DELIVERY_METRICS);
                metrics.extend(DELIVERY_LATENCY_METRICS);
            }
            expected.extend(rule_series(row.bus, rule, &metrics));
        }
        let series = published_series(&emulator).await;
        assert_eq!(
            ordered(&series),
            ordered_set(&expected),
            "case {case:?}: expected one series per dimension set of each series the \
             matching rules report, got {series:?}"
        );
    }
}
