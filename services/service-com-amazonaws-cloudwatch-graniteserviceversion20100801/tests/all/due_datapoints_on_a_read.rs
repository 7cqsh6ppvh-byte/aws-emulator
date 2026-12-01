// SPDX-License-Identifier: CC0-1.0

//! What a client READS of a series includes the datapoints the clock had already made DUE.
//!
//! THE RULE: a resource of another service that measures itself publishes one reading per period
//! of its own cadence, and the reading of a period that has CLOSED is owed by the clock whether
//! or not anybody called. The client that reads such a series calls THIS service and nothing
//! else, so every publisher the engine holds is asked for what it owes before a read of the
//! metric data plane is answered ([`service_common::due_metric_publishers`]) — otherwise the
//! series a client reads would stop wherever the OWNING service's own traffic stopped, and a
//! cadence that service had just changed would never become observable.
//!
//! The rows span what the rule generalises over: WHICH read the client makes, since each of the
//! three readers of the metric data plane answers from the same store — the aggregation of one
//! metric into period windows (`GetMetricStatistics`), the query array (`GetMetricData`) and the
//! catalogue of what exists at all (`ListMetrics`). The negative row is an engine with no
//! publisher recorded, which must read exactly as it did before any register existed.
//!
//! Nothing here reads the store directly: the owed datapoint is written by a publisher recorded
//! the way a mounted service records its own, and asserted where a client sees it.

use serde_json::{json, Value};
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch;
use service_common::due_metric_publishers::DueMetricPublishers;

use crate::harness::{build_router, build_router_with_engine, now_secs, ok};

/// The owner the publisher below is recorded under, as a mounted service records its own.
const OWNER: &str = "the owed reading of this suite";

/// The namespace the owed reading is published into: this suite's own, so no other series can
/// answer for it.
const NAMESPACE: &str = "Suite/DueDatapoints";

/// The metric it is published under.
const METRIC: &str = "OwedReading";

/// The dimension set it carries, so a read names the same metric identity.
const DIMENSION: (&str, &str) = ("Resource", "the-measured-one");

/// What the owed reading measured.
const VALUE: f64 = 7.0;

/// The unit it is published in.
const UNIT: &str = "Count";

/// One minute, the period the window the reading falls in is read at.
const MINUTE: f64 = 60.0;

/// The identity of the series the publisher below owes a reading of.
fn key() -> cloudwatch::state::MetricKey {
    cloudwatch::state::MetricKey {
        namespace: NAMESPACE.to_string(),
        metric_name: METRIC.to_string(),
        dimensions: [(DIMENSION.0.to_string(), DIMENSION.1.to_string())]
            .into_iter()
            .collect(),
    }
}

/// The instant the owed reading is stamped with: the start of the whole minute that has CLOSED,
/// which is the window a reading is owed for.
fn owed_stamp() -> f64 {
    (now_secs() / MINUTE).floor() * MINUTE - MINUTE
}

/// The publisher a mounted service records: it appends the reading its own clock has already made
/// due, and nothing else.
///
/// Idempotent for the window it owes, so being asked twice leaves ONE reading of that window —
/// which is what a publisher driven by its own stored due instants does.
fn publish_the_owed_reading(engine: &engine::InMemoryEngine) {
    let Some(state) = cloudwatch::state::service_state(engine) else {
        return;
    };
    let stamp = owed_stamp();
    let mut store = state.lock();
    if store
        .metrics
        .get(&key())
        .is_some_and(|series| series.iter().any(|datum| datum.timestamp_secs == stamp))
    {
        return;
    }
    let _ = store.append_datapoints(
        key(),
        vec![cloudwatch::state::StoredDatum {
            timestamp_secs: stamp,
            sample_count: 1.0,
            sum: VALUE,
            minimum: VALUE,
            maximum: VALUE,
            unit: Some(UNIT.to_string()),
            storage_resolution: 60,
        }],
    );
}

/// A `GetMetricStatistics` request over the series, covering the window the reading is owed for.
fn statistics_request() -> Value {
    json!({
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [{"Name": DIMENSION.0, "Value": DIMENSION.1}],
        "StartTime": now_secs() - 10.0 * MINUTE,
        "EndTime": now_secs() + MINUTE,
        "Period": MINUTE,
        "Statistics": ["Maximum", "SampleCount"],
    })
}

/// A `GetMetricData` request over the same series.
fn data_request() -> Value {
    json!({
        "MetricDataQueries": [{
            "Id": "owed",
            "MetricStat": {
                "Metric": {
                    "Namespace": NAMESPACE,
                    "MetricName": METRIC,
                    "Dimensions": [{"Name": DIMENSION.0, "Value": DIMENSION.1}],
                },
                "Period": MINUTE,
                "Stat": "Maximum",
            },
        }],
        "StartTime": now_secs() - 10.0 * MINUTE,
        "EndTime": now_secs() + MINUTE,
    })
}

/// A `ListMetrics` request over the namespace the series belongs to.
fn catalogue_request() -> Value {
    json!({"Namespace": NAMESPACE})
}

/// The `Maximum` of every datapoint a `GetMetricStatistics` answer carries.
fn maxima(body: &Value) -> Vec<f64> {
    body["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| point["Maximum"].as_f64().unwrap_or_default())
        .collect()
}

/// The values the first result of a `GetMetricData` answer carries.
fn values(body: &Value) -> Vec<f64> {
    body["MetricDataResults"][0]["Values"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|value| value.as_f64().unwrap_or_default())
        .collect()
}

/// The `(namespace, metric)` pairs a `ListMetrics` answer carries.
fn catalogued(body: &Value) -> Vec<(String, String)> {
    body["Metrics"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|metric| {
            (
                metric["Namespace"].as_str().unwrap_or_default().to_string(),
                metric["MetricName"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Rule: every reader of the metric data plane answers from the datapoints the recorded
/// publishers owed at the instant of the read — the client makes no call to the service that
/// owes them.
#[tokio::test]
async fn each_read_serves_the_datapoint_the_clock_owed() {
    for case in ["GetMetricStatistics", "GetMetricData", "ListMetrics"] {
        // A fresh emulator per row, so the only thing that could have stored the reading is the
        // publisher being asked while THIS row's read was served.
        let (router, engine) = build_router_with_engine();
        DueMetricPublishers::of(&*engine)
            .expect("the engine vends the register")
            .registering(OWNER, publish_the_owed_reading);

        match case {
            "GetMetricStatistics" => {
                let answer = ok(&router, case, &statistics_request()).await;
                assert_eq!(
                    maxima(&answer),
                    vec![VALUE],
                    "case {case:?}: expected the owed reading {VALUE} in the answer, got {answer}"
                );
            }
            "GetMetricData" => {
                let answer = ok(&router, case, &data_request()).await;
                assert_eq!(
                    values(&answer),
                    vec![VALUE],
                    "case {case:?}: expected the owed reading {VALUE} in the answer, got {answer}"
                );
            }
            _ => {
                let answer = ok(&router, case, &catalogue_request()).await;
                assert_eq!(
                    catalogued(&answer),
                    vec![(NAMESPACE.to_string(), METRIC.to_string())],
                    "case {case:?}: expected the owed series in the catalogue, got {answer}"
                );
            }
        }
    }
}

/// Rule: asking the publishers adds only what they owe — a second read of the same window
/// answers the same one reading, so a client polling a series does not watch it grow.
#[tokio::test]
async fn polling_a_series_does_not_multiply_the_owed_reading() {
    let case = "two reads of one owed window";
    let (router, engine) = build_router_with_engine();
    DueMetricPublishers::of(&*engine)
        .expect("the engine vends the register")
        .registering(OWNER, publish_the_owed_reading);

    let first = ok(&router, "GetMetricStatistics", &statistics_request()).await;
    let second = ok(&router, "GetMetricStatistics", &statistics_request()).await;
    for (which, answer) in [("the first read", &first), ("the second read", &second)] {
        assert_eq!(
            maxima(answer),
            vec![VALUE],
            "case {case:?}: expected one owed reading on {which}, got {answer}"
        );
        assert_eq!(
            answer["Datapoints"][0]["SampleCount"].as_f64(),
            Some(1.0),
            "case {case:?}: expected the window to hold ONE observation on {which}, got {answer}"
        );
    }
}

/// Rule: an engine with no publisher recorded is read exactly as it was before any register
/// existed — nothing is materialised and nothing is invented.
#[tokio::test]
async fn a_read_on_an_engine_with_no_publisher_answers_from_what_was_published() {
    let case = "no publisher recorded";
    let router = build_router();
    let answer = ok(&router, "GetMetricStatistics", &statistics_request()).await;
    assert_eq!(
        maxima(&answer),
        Vec::<f64>::new(),
        "case {case:?}: expected an empty series, got {answer}"
    );
    let catalogue = ok(&router, "ListMetrics", &catalogue_request()).await;
    assert_eq!(
        catalogued(&catalogue),
        Vec::<(String, String)>::new(),
        "case {case:?}: expected an empty catalogue, got {catalogue}"
    );
}
