// SPDX-License-Identifier: CC0-1.0

//! What a metric math expression answers at a time stamp one of its inputs has NO datapoint
//! at, and which queries `METRICS()` selects.
//!
//! The suite drives the service over the wire it speaks (`awsJson1_0`, `POST /` with
//! `X-Amz-Target`), so every value asserted here is computed from datapoints `PutMetricData`
//! stored.
//!
//! The RULES asserted:
//!
//! * an aggregate over an ARRAY of series is answered at every time stamp any member of the
//!   array carries a datapoint at, and every member contributes a number there — a member with
//!   no datapoint at that time stamp contributes 0, to the statistic and to the count it is
//!   divided by;
//! * `IF` is decided over the union of the time stamps its condition and its branches carry: the
//!   branch the condition selects contributes 0 where it has no datapoint, so the time stamp is
//!   still answered, and a call carrying no value for the outcome the condition does NOT take
//!   leaves those time stamps out;
//! * `FILL`'s second argument is a number, the keyword `REPEAT` or `LINEAR`, or another series,
//!   in which case each empty period takes that series' value at the same time stamp;
//! * `METRICS("string")` selects the retrieving queries whose own `Id` contains the string.
//!
//! The rows differ along what each rule generalises over: which statistic the aggregate is,
//! how many of the array's members are absent, whether the condition holds, whether the call
//! names a value for both outcomes, what the fill is given, and which part of an id a filter
//! names.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router, call, error_code, ok};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// How close two computed values have to be to count as the same number.
const TOLERANCE: f64 = 1e-9;

/// A minute-aligned instant ten minutes in the past: inside CloudWatch's own retention, and
/// aligned so that `GetMetricDataInput$StartTime`'s documented rounding leaves it where the
/// request put it.
fn base_time() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 10.0 * MINUTE
}

/// Publish `(minute from `base`, value)` datapoints into one series of `namespace`.
async fn publish(
    router: &smithy_server_runtime::MultiServiceRouter,
    namespace: &str,
    metric: &str,
    base: f64,
    points: &[(f64, f64)],
) {
    let data: Vec<Value> = points
        .iter()
        .map(|(minute, value)| {
            json!({
                "MetricName": metric,
                "Value": value,
                "Unit": "Count",
                "Timestamp": base + minute * MINUTE,
            })
        })
        .collect();
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": namespace, "MetricData": data}),
    )
    .await;
}

/// One `MetricStat` query under `id` whose own data is not returned.
fn retrieving_query(id: &str, namespace: &str, metric: &str) -> Value {
    json!({
        "Id": id,
        "ReturnData": false,
        "MetricStat": {
            "Metric": {"Namespace": namespace, "MetricName": metric},
            "Period": 60,
            "Stat": "Sum",
        },
    })
}

/// Read `expression` over `sources` across `minutes` minutes from `base`, oldest point first.
async fn evaluate(
    router: &smithy_server_runtime::MultiServiceRouter,
    sources: &[Value],
    base: f64,
    minutes: f64,
    expression: &str,
) -> Value {
    let mut queries = sources.to_vec();
    queries.push(json!({"Id": "e1", "Expression": expression, "Period": 60}));
    ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": queries,
            "StartTime": base,
            "EndTime": base + minutes * MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await
}

/// The values of the one result a response that returns a single query carries.
fn single_values(body: &Value) -> Vec<f64> {
    let results = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("GetMetricData returns MetricDataResults, got {body}"));
    assert_eq!(
        results.len(),
        1,
        "one returned query answers one result, got {body}"
    );
    results[0]
        .get("Values")
        .and_then(Value::as_array)
        .map(|listed| listed.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// Assert two value lists are the same numbers, naming the case and what was computed.
fn assert_values(case: &str, computed: &[f64], expected: &[f64]) {
    assert_eq!(
        computed.len(),
        expected.len(),
        "case {case:?}: expected {expected:?}, got {computed:?}"
    );
    for (index, (found, want)) in computed.iter().zip(expected).enumerate() {
        assert!(
            (found - want).abs() <= TOLERANCE,
            "case {case:?}: expected {want} at position {index}, got {found} \
             (whole series {computed:?} against {expected:?})"
        );
    }
}

/// RULE: an aggregate over an array of series is answered at every time stamp ANY member
/// carries a datapoint at, with a member that carries none there counting as 0 — in the
/// statistic and in the count it is divided by.
#[tokio::test]
async fn an_aggregate_over_an_array_counts_an_absent_member_as_zero() {
    let namespace = "MyApp/AbsentArrayMember";
    let router = build_router();
    let base = base_time();
    // `full` carries both minutes, `gapped` only the first, and `silent` nothing at all.
    publish(&router, namespace, "Full", base, &[(0.0, 30.0), (1.0, 20.0)]).await;
    publish(&router, namespace, "Gapped", base, &[(0.0, 20.0)]).await;

    let sources = vec![
        retrieving_query("m1", namespace, "Full"),
        retrieving_query("m2", namespace, "Gapped"),
        retrieving_query("m3", namespace, "Silent"),
    ];
    for (expression, expected) in [
        // (30+20)/2 then (20+0)/2 — the absent member is counted, so the divisor is 2 at both.
        ("AVG([m1,m2])", vec![25.0, 10.0]),
        ("SUM([m1,m2])", vec![50.0, 20.0]),
        ("MIN([m1,m2])", vec![20.0, 0.0]),
        ("MAX([m1,m2])", vec![30.0, 20.0]),
        // A member nothing has ever published is still a member: three series, the two
        // published values and a zero.
        ("SUM([m1,m2,m3])", vec![50.0, 20.0]),
        ("AVG([m1,m2,m3])", vec![50.0 / 3.0, 20.0 / 3.0]),
        ("MIN([m1,m2,m3])", vec![0.0, 0.0]),
        // One array holding ONE series is that series' own values at its own time stamps.
        ("AVG([m1])", vec![30.0, 20.0]),
        // `DATAPOINT_COUNT` counts the datapoints there ARE, which is what tells the two
        // readings of an absent point apart.
        ("DATAPOINT_COUNT([m1,m2])", vec![2.0, 1.0]),
    ] {
        let body = evaluate(&router, &sources, base, 2.0, expression).await;
        assert_values(expression, &single_values(&body), &expected);
    }
}

/// RULE: `IF` is decided over the union of the time stamps its condition and branches carry, a
/// selected branch with no datapoint contributing 0 — and a call naming no value for the other
/// outcome leaves those time stamps out.
#[tokio::test]
async fn a_conditional_answers_every_time_stamp_of_its_inputs() {
    let namespace = "MyApp/ConditionalGaps";
    let router = build_router();
    let base = base_time();
    // The condition's series holds three minutes; the branch series holds only the first.
    publish(
        &router,
        namespace,
        "Latency",
        base,
        &[(0.0, 20.0), (1.0, 15.0), (2.0, 5.0)],
    )
    .await;
    publish(&router, namespace, "Chosen", base, &[(0.0, 20.0)]).await;

    let sources = vec![
        retrieving_query("m1", namespace, "Latency"),
        retrieving_query("m2", namespace, "Chosen"),
    ];
    for (expression, expected) in [
        // The middle minute selects a series that has no datapoint there, so it is answered
        // with 0 rather than dropped; the last minute takes the false value.
        ("IF(m1 > 10, m2, 5)", vec![20.0, 0.0, 5.0]),
        // With no false value the minutes the condition does not hold are filtered out.
        ("IF(m1 > 10, m2)", vec![20.0, 0.0]),
        ("IF(m1 > 10, m1)", vec![20.0, 15.0]),
        ("IF(m1 < 10, m1)", vec![5.0]),
        // Both outcomes named: every minute of the condition is answered.
        ("IF(m1 > 10, m1, 0)", vec![20.0, 15.0, 0.0]),
        ("IF(m1 > 10, 1, -1)", vec![1.0, 1.0, -1.0]),
        // A condition that is one NUMBER picks one of the two whole values, and with no false
        // value a condition that never holds selects nothing at all.
        ("IF(1, m1)", vec![20.0, 15.0, 5.0]),
        ("IF(0, m1)", vec![]),
        ("IF(0, m1, m2)", vec![20.0]),
    ] {
        let body = evaluate(&router, &sources, base, 3.0, expression).await;
        assert_values(expression, &single_values(&body), &expected);
    }
}

/// RULE: `FILL`'s second argument is a number, `REPEAT`, `LINEAR` or another series, whose
/// value at the same time stamp fills each empty period.
#[tokio::test]
async fn fill_fills_from_a_number_a_mode_or_another_series() {
    let namespace = "MyApp/FillSources";
    let router = build_router();
    let base = base_time();
    // The primary series holds the first minute only; the fallback holds both; a third series
    // holds neither of the primary's empty periods.
    publish(&router, namespace, "Primary", base, &[(0.0, 1.0)]).await;
    publish(&router, namespace, "Fallback", base, &[(0.0, 5.0), (1.0, 8.0)]).await;
    publish(&router, namespace, "Sparse", base, &[(0.0, 4.0)]).await;

    let sources = vec![
        retrieving_query("m1", namespace, "Primary"),
        retrieving_query("m2", namespace, "Fallback"),
        retrieving_query("m3", namespace, "Sparse"),
    ];
    for (expression, expected) in [
        // The gap takes the fallback's value at that same minute.
        ("FILL(m1, m2)", vec![1.0, 8.0]),
        ("FILL(m1, 0)", vec![1.0, 0.0]),
        ("FILL(m1, REPEAT)", vec![1.0, 1.0]),
        ("FILL(m1, LINEAR)", vec![1.0]),
        // A series that has no datapoint at the empty period fills nothing there, exactly as
        // LINEAR with no later point does.
        ("FILL(m1, m3)", vec![1.0]),
        // A series with nothing to fill is itself.
        ("FILL(m2, m1)", vec![5.0, 8.0]),
        // The filled series is a series, so it stands wherever one does.
        ("FILL(m1, m2) + 1", vec![2.0, 9.0]),
        ("MAX([FILL(m1, m2), m3])", vec![4.0, 8.0]),
    ] {
        let body = evaluate(&router, &sources, base, 2.0, expression).await;
        assert_values(expression, &single_values(&body), &expected);
    }

    // A fill from something that is neither a value nor a series — an ARRAY of them — names no
    // filler at all, and is refused rather than answered.
    let mut queries = sources.clone();
    queries.push(json!({"Id": "e1", "Expression": "FILL(m1, [m2,m3])", "Period": 60}));
    let (status, body) = call(
        &router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": queries,
            "StartTime": base,
            "EndTime": base + 2.0 * MINUTE,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"FILL(m1, [m2,m3])\": expected HTTP 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case \"FILL(m1, [m2,m3])\": expected the request-validation class, got {body}"
    );
}

/// RULE: `METRICS("string")` selects the retrieving queries whose own `Id` contains the string
/// — the metric each query names is not what the filter matches.
#[tokio::test]
async fn metrics_selects_the_queries_whose_id_contains_the_filter() {
    let namespace = "MyApp/MetricsFilter";
    let router = build_router();
    let base = base_time();
    publish(&router, namespace, "Throttles", base, &[(0.0, 1.0)]).await;
    publish(&router, namespace, "Faults", base, &[(0.0, 2.0)]).await;
    publish(&router, namespace, "Requests", base, &[(0.0, 4.0)]).await;

    // The ids share the prefix a roll-up names them by, and each names a DIFFERENT metric, so
    // nothing here can be selected by a metric's name.
    let sources = vec![
        retrieving_query("errors_throttle", namespace, "Throttles"),
        retrieving_query("errors_fault", namespace, "Faults"),
        retrieving_query("req", namespace, "Requests"),
    ];
    for (expression, expected) in [
        ("SUM(METRICS(\"errors\"))", vec![3.0]),
        ("MAX(METRICS(\"errors\"))", vec![2.0]),
        ("SUM(METRICS(\"errors_fault\"))", vec![2.0]),
        ("SUM(METRICS(\"req\"))", vec![4.0]),
        ("SUM(METRICS())", vec![7.0]),
        // A metric's own name selects nothing: no query's id contains it.
        ("SUM(METRICS(\"Requests\"))", vec![]),
        ("SUM(METRICS(\"Faults\"))", vec![]),
        // An id no query carries selects nothing either.
        ("SUM(METRICS(\"warnings\"))", vec![]),
        // How MANY queries the filter selected, as a series over the range.
        ("TIME_SERIES(METRIC_COUNT(METRICS(\"errors\")))", vec![2.0]),
    ] {
        let body = evaluate(&router, &sources, base, 1.0, expression).await;
        assert_values(expression, &single_values(&body), &expected);
    }
}
