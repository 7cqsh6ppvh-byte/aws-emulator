// SPDX-License-Identifier: CC0-1.0

//! An ingestion CALL meters itself on EventBridge's account-level `AWS/Events`
//! series, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) with CloudWatch mounted beside
//! EventBridge on one engine — so the counts are read where a client reads them:
//! through `GetMetricData`, `GetMetricStatistics` and `ListMetrics`.
//!
//! The RULE asserted here: every ingestion call this service ANSWERS publishes the
//! metering counters of that API — one occurrence per call, one per entry the call
//! carried and one per entry it refused — into the `AWS/Events` namespace under
//! the EMPTY dimension set, because what they count is an ask of the API itself
//! rather than anything a bus, a rule or an event did. A counter with nothing to
//! count in a call gets no occurrence, so a series with no datapoint is "nothing
//! of the kind happened" ("If a specific combination of dimensions was not
//! published, you can't retrieve statistics for it",
//! `GetMetricStatisticsInput$Dimensions`), and because "CloudWatch treats each
//! unique combination of dimensions as a separate metric"
//! (`GetMetricStatistics$Dimensions`) a read naming ANY dimension finds none of
//! them.
//!
//! The rows span the class rather than one recorded call: they differ along the API
//! metered (`PutEvents` and `PutPartnerEvents`, each with its own family of the
//! three counters), along HOW MANY entries a call carries (one, several, and the
//! modelled maximum of ten), along how many of them the service refuses (none,
//! one, and every one of them) and along WHY it refuses one (a `Detail` that is not
//! a JSON object, the reserved source namespace, an entry naming no event at all),
//! and along the destination (the default bus, a custom bus, and a bus the account
//! does not hold — all three ingest the entry, so all three are metered). A second
//! test takes several calls on one emulator, so a counter that reported one call's
//! ask rather than the account's total fails it.
//!
//! The metric NAMES are written out here rather than read from the service: they
//! are the names the EventBridge monitoring documentation publishes these series
//! under (there is no Smithy member carrying them), so an expectation taken from
//! the implementation would move with a regression instead of catching it.
//!
//! The harness (the router with EventBridge, CloudWatch and the target services on
//! one engine) is the one `target_dispatch` owns.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{
    DEFAULT_EVENT_BUS_NAME, EVENT_BUS_NAME_DIMENSION, METRIC_NAMESPACE, METRIC_UNIT_COUNT,
};

use crate::target_dispatch::{cloudwatch, emulator, events, Emulator, DETAIL_TYPE, SOURCE};

/// How long a counter is looked for before its absence is taken as an answer, and
/// how long one wait between two looks is. Generous: the deadline is only there so
/// a counter that never arrives fails an assertion instead of hanging, and nothing
/// below asserts on how long anything took.
const READ_BUDGET: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How far back and ahead of now a read's window reaches, in seconds: wide enough
/// that a just-published datapoint is inside it whichever minute it landed in, and
/// reaching past now the way a client watching a live counter reads it.
const WINDOW_BEFORE_SECS: f64 = 1_200.0;
const WINDOW_AFTER_SECS: f64 = 300.0;

/// The three counters ONE ingestion API meters its own calls on.
#[derive(Debug, Clone, Copy)]
struct Metering {
    /// The counter of the calls made to that API.
    calls: &'static str,
    /// The counter of the entries those calls carried.
    entries: &'static str,
    /// The counter of the entries it refused.
    failed: &'static str,
}

/// What `PutEvents` meters its calls on, as the EventBridge monitoring
/// documentation names the series.
const PUT_EVENTS: Metering = Metering {
    calls: "PutEventsApproximateCallCount",
    entries: "PutEventsEntriesCount",
    failed: "PutEventsFailedEntriesCount",
};

/// What `PutPartnerEvents` meters its calls on: the same three counters of that
/// API's own name.
const PUT_PARTNER_EVENTS: Metering = Metering {
    calls: "PutPartnerEventsApproximateCallCount",
    entries: "PutPartnerEventsEntriesCount",
    failed: "PutPartnerEventsFailedEntriesCount",
};

/// A bus the account does not hold, which an entry is still INGESTED onto.
const UNHELD_BUS: &str = "no-such-bus";

/// A custom bus one row creates and publishes onto.
const CUSTOM_BUS: &str = "metered-bus";

/// A `Source` in the namespace Amazon Web Services reserves for its own services,
/// which no client may publish under: such an entry fails on its own row.
const RESERVED_SOURCE: &str = "aws.ec2";

/// A `Source` in the partner namespace this account holds no registration for:
/// a `PutPartnerEvents` entry naming it fails on its own row.
const UNREGISTERED_PARTNER_SOURCE: &str = "aws.partner/example.com/orders";

/// One entry that names an event: the source and detail type the harness
/// publishes, a `Detail` that is a JSON object, and the bus when the row names one.
fn published_entry(bus: Option<&str>, nonce: &str) -> Value {
    let mut entry = json!({
        "Source": SOURCE,
        "DetailType": DETAIL_TYPE,
        "Detail": json!({ "nonce": nonce }).to_string(),
    });
    if let (Some(bus), Value::Object(members)) = (bus, &mut entry) {
        members.insert("EventBusName".to_string(), json!(bus));
    }
    entry
}

/// An entry whose `Detail` is a JSON string rather than an object, which is not a
/// document a pattern can descend into: refused on its own row.
fn malformed_detail_entry() -> Value {
    json!({
        "Source": SOURCE,
        "DetailType": DETAIL_TYPE,
        "Detail": "\"not an object\"",
    })
}

/// An entry claiming the reserved source namespace: refused on its own row.
fn reserved_source_entry() -> Value {
    json!({
        "Source": RESERVED_SOURCE,
        "DetailType": DETAIL_TYPE,
        "Detail": "{}",
    })
}

/// An entry naming no event at all — it carries a source and nothing else — which
/// is refused on its own row.
fn incomplete_entry() -> Value {
    json!({ "Source": SOURCE })
}

/// A partner entry under a namespace this account is not the registered partner of.
fn unregistered_partner_entry() -> Value {
    json!({
        "Source": UNREGISTERED_PARTNER_SOURCE,
        "DetailType": DETAIL_TYPE,
        "Detail": "{}",
    })
}

/// One row: the call to make, and what its answer must account for.
struct Row {
    case: &'static str,
    /// The ingestion operation the row calls.
    operation: &'static str,
    /// The counters that operation meters itself on.
    metering: Metering,
    /// Whether the row creates [`CUSTOM_BUS`] before publishing.
    custom_bus: bool,
    /// The entries the call carries.
    entries: Vec<Value>,
    /// How many of them the answer refuses.
    failed: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "PutEvents, one entry onto the default bus, none refused",
            operation: "PutEvents",
            metering: PUT_EVENTS,
            custom_bus: false,
            entries: vec![published_entry(None, "a")],
            failed: 0,
        },
        Row {
            case: "PutEvents, three entries onto a custom bus, none refused",
            operation: "PutEvents",
            metering: PUT_EVENTS,
            custom_bus: true,
            entries: (0..3)
                .map(|index| published_entry(Some(CUSTOM_BUS), &format!("b-{index}")))
                .collect(),
            failed: 0,
        },
        Row {
            case: "PutEvents, one entry onto a bus the account does not hold",
            operation: "PutEvents",
            metering: PUT_EVENTS,
            custom_bus: false,
            entries: vec![published_entry(Some(UNHELD_BUS), "c")],
            failed: 0,
        },
        Row {
            case: "PutEvents, two entries, one with a Detail that is not a JSON object",
            operation: "PutEvents",
            metering: PUT_EVENTS,
            custom_bus: false,
            entries: vec![published_entry(None, "d"), malformed_detail_entry()],
            failed: 1,
        },
        Row {
            case: "PutEvents, three entries, every one of them refused",
            operation: "PutEvents",
            metering: PUT_EVENTS,
            custom_bus: false,
            entries: vec![
                malformed_detail_entry(),
                reserved_source_entry(),
                incomplete_entry(),
            ],
            failed: 3,
        },
        Row {
            case: "PutEvents, ten entries — the modelled maximum — one of them refused",
            operation: "PutEvents",
            metering: PUT_EVENTS,
            custom_bus: false,
            entries: (0..9)
                .map(|index| published_entry(None, &format!("e-{index}")))
                .chain(std::iter::once(reserved_source_entry()))
                .collect(),
            failed: 1,
        },
        Row {
            case: "PutPartnerEvents, two entries under a namespace this account is not the \
                   partner of",
            operation: "PutPartnerEvents",
            metering: PUT_PARTNER_EVENTS,
            custom_bus: false,
            entries: vec![
                unregistered_partner_entry(),
                unregistered_partner_entry(),
            ],
            failed: 2,
        },
    ]
}

/// Seconds since the epoch, as a read's `StartTime` / `EndTime` carry it.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Create [`CUSTOM_BUS`].
async fn given_bus(emulator: &Emulator, case: &str) {
    let (status, created) = events(
        emulator,
        "CreateEventBus",
        &json!({ "Name": CUSTOM_BUS }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateEventBus answered {status} {created}"
    );
}

/// Make one ingestion call, asserting it was ANSWERED and that its answer accounts
/// for the entries the row expects: one row per entry and `FailedEntryCount`
/// reporting the refused ones.
async fn ingest(emulator: &Emulator, case: &str, row: &Row, entries: &[Value]) {
    let (status, body) = events(
        emulator,
        row.operation,
        &json!({ "Entries": entries }),
    )
    .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: {} answered {status} {body}",
        row.operation
    );
    let answered = body["Entries"].as_array().map_or(0, Vec::len);
    assert_eq!(
        answered,
        entries.len(),
        "case {case:?}: expected one answered row per entry, got {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(row.failed),
        "case {case:?}: expected {} refused entr(ies), got {body}",
        row.failed
    );
}

/// The `Sum` of each of `metrics` over the series the EMPTY dimension set names,
/// read the way the issue's client reads them: ONE `GetMetricData` call carrying
/// one `MetricStat` query per counter, with the sum and the result's `StatusCode`.
async fn metered_sums(
    emulator: &Emulator,
    case: &str,
    metrics: &[&str],
    dimensions: &Value,
) -> Vec<(f64, String)> {
    let now = epoch_seconds();
    let queries: Vec<Value> = metrics
        .iter()
        .enumerate()
        .map(|(index, metric)| {
            json!({
                "Id": format!("m{index}"),
                "MetricStat": {
                    "Metric": {
                        "Namespace": METRIC_NAMESPACE,
                        "MetricName": metric,
                        "Dimensions": dimensions,
                    },
                    "Period": 60,
                    "Stat": "Sum",
                },
                "ReturnData": true,
            })
        })
        .collect();
    let (status, answer) = cloudwatch(
        emulator,
        "GetMetricData",
        &json!({
            "MetricDataQueries": queries,
            "StartTime": now - WINDOW_BEFORE_SECS,
            "EndTime": now + WINDOW_AFTER_SECS,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricData answered {status} {answer}"
    );
    let results = answer["MetricDataResults"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        results.len(),
        metrics.len(),
        "case {case:?}: expected one result per query, got {answer}"
    );
    results
        .iter()
        .map(|result| {
            let sum = result["Values"]
                .as_array()
                .map(|values| values.iter().filter_map(Value::as_f64).sum::<f64>())
                .unwrap_or_default();
            let code = result["StatusCode"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (sum, code)
        })
        .collect()
}

/// The datapoints of `metric` over the empty dimension set, read the other way a
/// client reads a live counter: a wide window folded into the minute the counter is
/// published at, asking for the two statistics a count is read by.
async fn minute_datapoints(emulator: &Emulator, case: &str, metric: &str) -> Vec<Value> {
    let now = epoch_seconds();
    let (status, stats) = cloudwatch(
        emulator,
        "GetMetricStatistics",
        &json!({
            "Namespace": METRIC_NAMESPACE,
            "MetricName": metric,
            "Dimensions": [],
            "StartTime": now - WINDOW_BEFORE_SECS,
            "EndTime": now + WINDOW_AFTER_SECS,
            "Period": 60,
            "Statistics": ["Sum", "SampleCount"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricStatistics answered {status} {stats}"
    );
    stats["Datapoints"].as_array().cloned().unwrap_or_default()
}

/// Look for the call counter until it accounts for `calls` calls, so a count still
/// being written is looked for again rather than read as missing.
async fn settled_calls(emulator: &Emulator, case: &str, metering: Metering, calls: f64) {
    let deadline = Instant::now() + READ_BUDGET;
    loop {
        let read = metered_sums(emulator, case, &[metering.calls], &json!([])).await;
        let (summed, _) = read.first().cloned().unwrap_or_default();
        if summed >= calls || Instant::now() >= deadline {
            assert_eq!(
                summed, calls,
                "case {case:?}: expected {} to account for {calls} call(s), got {summed}",
                metering.calls
            );
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every series CloudWatch holds in EventBridge's namespace under NO dimension at
/// all, by metric name.
async fn undimensioned_series(emulator: &Emulator, case: &str) -> Vec<String> {
    let (status, listed) = cloudwatch(
        emulator,
        "ListMetrics",
        &json!({ "Namespace": METRIC_NAMESPACE }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListMetrics answered {status} {listed}"
    );
    let mut names: Vec<String> = listed["Metrics"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|series| {
            series["Dimensions"]
                .as_array()
                .is_none_or(|dimensions| dimensions.is_empty())
        })
        .map(|series| {
            series["MetricName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// Assert the three counters of `metering` account for `calls` calls carrying
/// `entries` entries of which `failed` were refused, and for nothing else.
async fn assert_metered(
    emulator: &Emulator,
    case: &str,
    metering: Metering,
    calls: f64,
    entries: f64,
    failed: f64,
) {
    let counted = [
        (metering.calls, calls),
        (metering.entries, entries),
        (metering.failed, failed),
    ];

    // Read as one `GetMetricData` call over the empty dimension set: every counter
    // reports a complete result, and the ones with something to count report it.
    let metrics: Vec<&str> = counted.iter().map(|(metric, _)| *metric).collect();
    let read = metered_sums(emulator, case, &metrics, &json!([])).await;
    for ((metric, want), (got, code)) in counted.iter().zip(read) {
        assert_eq!(
            got, *want,
            "case {case:?}: expected GetMetricData to answer {want} for {metric} under no \
             dimensions, got {got}"
        );
        assert_eq!(
            code, "Complete",
            "case {case:?}: expected a complete {metric} result, got {code:?}"
        );
    }

    // And read the other way, at the granularity the counters are published at:
    // one occurrence per counted thing, in `Count` — and NO datapoint at all for a
    // counter with nothing to count.
    for (metric, want) in counted {
        let points = minute_datapoints(emulator, case, metric).await;
        if want == 0.0 {
            assert!(
                points.is_empty(),
                "case {case:?}: expected {metric} to hold no datapoint at all, got {points:?}"
            );
            continue;
        }
        let summed: f64 = points
            .iter()
            .filter_map(|point| point["Sum"].as_f64())
            .sum();
        let occurrences: f64 = points
            .iter()
            .filter_map(|point| point["SampleCount"].as_f64())
            .sum();
        assert_eq!(
            (summed, occurrences),
            (want, want),
            "case {case:?}: expected {metric} to hold {want} occurrence(s) summing to {want}, \
             got {points:?}"
        );
        for point in &points {
            assert_eq!(
                point["Unit"],
                json!(METRIC_UNIT_COUNT),
                "case {case:?}: expected every {metric} datapoint in {METRIC_UNIT_COUNT}, \
                 got {point}"
            );
        }
    }

    // The counters are the ACCOUNT's, so they carry no dimension: a read naming
    // one finds no datapoint for them at all.
    let dimensioned =
        json!([{ "Name": EVENT_BUS_NAME_DIMENSION, "Value": DEFAULT_EVENT_BUS_NAME }]);
    let read = metered_sums(emulator, case, &metrics, &dimensioned).await;
    for ((metric, _), (got, _)) in counted.iter().zip(read) {
        assert_eq!(
            got, 0.0,
            "case {case:?}: expected {metric} read under a dimension to answer nothing, \
             got {got}"
        );
    }

    // And the namespace holds exactly the undimensioned series something was
    // counted on: a counter with nothing to count is no series at all.
    let mut expected: Vec<String> = counted
        .iter()
        .filter(|(_, want)| *want > 0.0)
        .map(|(metric, _)| (*metric).to_string())
        .collect();
    expected.sort();
    let listed = undimensioned_series(emulator, case).await;
    assert_eq!(
        listed, expected,
        "case {case:?}: expected the undimensioned series of this namespace to be the metered \
         counters that counted something, got {listed:?}"
    );
}

#[tokio::test]
async fn an_answered_ingestion_call_meters_its_calls_entries_and_refused_entries() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        if row.custom_bus {
            given_bus(&emulator, case).await;
        }
        ingest(&emulator, case, &row, &row.entries).await;

        let entries = f64::from(u32::try_from(row.entries.len()).unwrap_or(u32::MAX));
        let failed = f64::from(u32::try_from(row.failed).unwrap_or(u32::MAX));
        settled_calls(&emulator, case, row.metering, 1.0).await;
        assert_metered(&emulator, case, row.metering, 1.0, entries, failed).await;
    }
}

/// How many calls the accumulation test makes.
const REPEATED_CALLS: usize = 4;

#[tokio::test]
async fn the_counters_accumulate_over_every_call_of_the_account() {
    let case = "four PutEvents calls, two entries each, one refused in each";
    let emulator = emulator();
    let row = Row {
        case,
        operation: "PutEvents",
        metering: PUT_EVENTS,
        custom_bus: false,
        entries: Vec::new(),
        failed: 1,
    };
    for round in 0..REPEATED_CALLS {
        let entries = vec![
            published_entry(None, &format!("r-{round}")),
            malformed_detail_entry(),
        ];
        ingest(&emulator, case, &row, &entries).await;
    }

    let calls = f64::from(u32::try_from(REPEATED_CALLS).unwrap_or(u32::MAX));
    settled_calls(&emulator, case, PUT_EVENTS, calls).await;
    // Two entries per call, one of them refused in each.
    assert_metered(&emulator, case, PUT_EVENTS, calls, calls * 2.0, calls).await;
}
