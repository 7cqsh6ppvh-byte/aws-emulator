// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for which metrics `ListMetrics` reports as RECENTLY ACTIVE.
//!
//! RULE: "To filter the results to show only metrics that have had data points published in
//! the past three hours, specify this parameter with a value of PT3H."
//! (`ListMetricsInput$RecentlyActive`) — the window is measured from the instant the publish
//! HAPPENED, not from the instant its datapoints are stamped with, so a metric filling in
//! back-dated history is recently active and a metric nothing has published into for longer
//! than the window is not, whatever its datapoints say.
//!
//! The rows span what the rule generalises over: the stamp a publish carries (now, hours back,
//! days back) and how long ago the publish itself happened.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router_with_engine, ok};

use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;

/// One hour, in the epoch seconds every published time stamp carries.
const HOUR: f64 = 60.0 * 60.0;

/// The namespace this suite publishes into.
const NAMESPACE: &str = "Metrics/Discovery";

/// The window `RecentlyActive` names, as the member documents its only value: `PT3H`.
const WINDOW: f64 = 3.0 * HOUR;

/// Now, in epoch seconds.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
}

/// The metric names a listing reports, in a stable order.
fn listed_names(body: &Value) -> Vec<String> {
    let mut names: Vec<String> = body
        .get("Metrics")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("ListMetrics returns Metrics, got {body}"))
        .iter()
        .filter_map(|metric| metric.get("MetricName").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect();
    names.sort();
    names
}

/// RULE: every metric a publish just created is recently active, whatever its datapoints are
/// stamped with — and a metric whose last publish is older than the window is not.
#[tokio::test]
async fn recently_active_is_measured_from_the_publication() {
    let (router, engine) = build_router_with_engine();
    let now = now_secs();

    // (the metric, the stamp its one datapoint carries) — every one of them published NOW, in
    // one call, so what tells them apart is only the stamp.
    let published: [(&str, f64); 3] = [
        ("Live", now - 60.0),
        ("Backfilled", now - 6.0 * HOUR),
        ("Historical", now - 6.0 * 24.0 * HOUR),
    ];
    let data: Vec<Value> = published
        .iter()
        .map(|(metric, at)| json!({"MetricName": metric, "Value": 1.0, "Timestamp": at}))
        .collect();
    ok(
        &router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;

    let every = ok(&router, "ListMetrics", &json!({"Namespace": NAMESPACE})).await;
    assert_eq!(
        listed_names(&every),
        vec!["Backfilled", "Historical", "Live"],
        "case no filter: expected every published metric, got {every}"
    );

    let recent = ok(
        &router,
        "ListMetrics",
        &json!({"Namespace": NAMESPACE, "RecentlyActive": "PT3H"}),
    )
    .await;
    assert_eq!(
        listed_names(&recent),
        vec!["Backfilled", "Historical", "Live"],
        "case RecentlyActive=PT3H just after the publish: every one of them was published \
         moments ago, so every one is recently active, got {recent}"
    );

    // The window is measured from the publication, so a series whose last publish fell outside
    // it drops out — while the one still inside it stays, datapoint stamps unchanged. The
    // publication instants are moved back in the store rather than waited for: what the rule
    // is about is the instant, not how long a test is willing to sit there.
    let key = |metric: &str| cloudwatch::MetricKey {
        namespace: NAMESPACE.to_string(),
        metric_name: metric.to_string(),
        dimensions: cloudwatch::DimensionSet::new(),
    };
    {
        let state = engine
            .state::<cloudwatch::ComAmazonawsCloudwatchGraniteserviceversion20100801State>();
        let mut store = state.lock();
        // Just outside the window for two of them, and just inside it for the third.
        store
            .metric_publications
            .insert(key("Backfilled"), now - WINDOW - 60.0);
        store
            .metric_publications
            .insert(key("Historical"), now - 2.0 * WINDOW);
        store
            .metric_publications
            .insert(key("Live"), now - WINDOW + 60.0);
    }

    let recent = ok(
        &router,
        "ListMetrics",
        &json!({"Namespace": NAMESPACE, "RecentlyActive": "PT3H"}),
    )
    .await;
    assert_eq!(
        listed_names(&recent),
        vec!["Live"],
        "case RecentlyActive=PT3H with the older publications moved out of the window: \
         expected only the series published inside it, got {recent}"
    );

    // Unfiltered discovery is unchanged by any of that: the series are all still there.
    let every = ok(&router, "ListMetrics", &json!({"Namespace": NAMESPACE})).await;
    assert_eq!(
        listed_names(&every),
        vec!["Backfilled", "Historical", "Live"],
        "case no filter after the publications moved: expected every series, got {every}"
    );

    // A metric published into AGAIN is recently active once more, which is what makes the
    // filter follow the publishing rather than the stamps.
    ok(
        &router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": "Backfilled",
                "Value": 2.0,
                "Timestamp": now - 6.0 * HOUR,
            }],
        }),
    )
    .await;
    let recent = ok(
        &router,
        "ListMetrics",
        &json!({"Namespace": NAMESPACE, "RecentlyActive": "PT3H"}),
    )
    .await;
    assert_eq!(
        listed_names(&recent),
        vec!["Backfilled", "Live"],
        "case RecentlyActive=PT3H after a fresh publish of the back-dated series: expected it \
         to be recently active again, got {recent}"
    );
}
