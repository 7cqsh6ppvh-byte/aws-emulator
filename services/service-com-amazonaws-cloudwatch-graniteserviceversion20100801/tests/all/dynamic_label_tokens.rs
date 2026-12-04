// SPDX-License-Identifier: CC0-1.0

//! The DYNAMIC LABEL a `MetricDataQuery$Label` may be: a template the caller submits and the
//! SERVICE fills in per returned series, so what a client reads back carries numbers and names
//! and never the `${…}` token.
//!
//! The suite drives the service over the wire it speaks (`awsJson1_0`, `POST /` with
//! `X-Amz-Target`), so every token asserted here is resolved from the datapoints
//! `PutMetricData` stored and from the request that read them.
//!
//! The RULE asserted: every token of the published dynamic-label set (AWS CloudWatch's "Using
//! dynamic labels") is substituted before the label is serialized — the numeric span between
//! two of the series' own values, the instants its datapoints occurred at and how long ago or
//! how far apart they are, and a `PROP('…')` property of the SERIES being returned, which for a
//! search is each discovered series' own. Fixed text is kept verbatim, and a token this service
//! does not resolve is left exactly as the request wrote it.
//!
//! The rows differ along what the rule generalises over: which token family the label names,
//! how many tokens one label carries, and whether the property is one of the request (the
//! Region and the account) or one of the series (its dimension values, one per searched
//! series).

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router, call_in_region, ok};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace this suite publishes into.
const NAMESPACE: &str = "MyApp/DynamicLabels";

/// The Region the rows sign their reads for, which `PROP('Region')` states back.
const REGION: &str = "us-west-2";

/// A minute-aligned instant ten minutes in the past, which the documented `StartTime` rounding
/// leaves where the request puts it.
fn base_time() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 10.0 * MINUTE
}

/// Publish `(minute from `base`, value)` datapoints into one series, dimensioned by `host` when
/// one is named.
async fn publish(
    router: &smithy_server_runtime::MultiServiceRouter,
    metric: &str,
    host: Option<&str>,
    base: f64,
    points: &[(f64, f64)],
) {
    let dimensions: Vec<Value> = host
        .map(|host| vec![json!({"Name": "Host", "Value": host})])
        .unwrap_or_default();
    let data: Vec<Value> = points
        .iter()
        .map(|(minute, value)| {
            json!({
                "MetricName": metric,
                "Dimensions": dimensions,
                "Value": value,
                "Unit": "Count",
                "Timestamp": base + minute * MINUTE,
            })
        })
        .collect();
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;
}

/// Read one query carrying `label` and answer the labels of every result, in the order the
/// response listed them, beside each result's first value.
async fn labels_of(
    router: &smithy_server_runtime::MultiServiceRouter,
    base: f64,
    query: Value,
) -> Vec<(String, Option<f64>)> {
    let (status, body) = call_in_region(
        router,
        REGION,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [query],
            "StartTime": base,
            "EndTime": base + 3.0 * MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetMetricData: expected HTTP 200, got {status} with {body}"
    );
    body.get("MetricDataResults")
        .and_then(Value::as_array)
        .map(|results| {
            results
                .iter()
                .map(|result| {
                    (
                        result
                            .get("Label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        result
                            .get("Values")
                            .and_then(Value::as_array)
                            .and_then(|values| values.first())
                            .and_then(Value::as_f64),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A `MetricStat` query over the one dimensionless series, carrying `label`.
fn labelled_query(label: &str) -> Value {
    json!({
        "Id": "m1",
        "Label": label,
        "MetricStat": {
            "Metric": {"Namespace": NAMESPACE, "MetricName": "Latency"},
            "Period": 60,
            "Stat": "Sum",
        },
    })
}

/// Whether `text` is a span of time as a label states one: a whole number of one unit, the
/// unit named in the singular for exactly one of it.
///
/// The ONE form this service writes a span in, asserted by its shape rather than by a number of
/// seconds: how long ago a datapoint was is measured from the instant the read is answered at,
/// so the COUNT is whatever the clock makes it while the form never changes.
fn reads_as_a_span(text: &str) -> bool {
    let Some((count, unit)) = text.split_once(' ') else {
        return false;
    };
    let Ok(count) = count.parse::<u64>() else {
        return false;
    };
    ["second", "minute", "hour", "day"].iter().any(|named| {
        let named = if count == 1 {
            (*named).to_string()
        } else {
            format!("{named}s")
        };
        unit == named
    })
}

/// RULE: every token of a dynamic label is substituted from the series being returned and the
/// request that read it; fixed text and an unknown token are kept verbatim.
#[tokio::test]
async fn a_dynamic_label_is_resolved_from_the_series_and_the_request() {
    let router = build_router();
    let base = base_time();
    // Three minutes: 2, 8 then 5 — so the minimum and the maximum are 6 apart and the first
    // and the last are 3 apart, and the series spans two minutes.
    publish(
        &router,
        "Latency",
        None,
        base,
        &[(0.0, 2.0), (1.0, 8.0), (2.0, 5.0)],
    )
    .await;
    let account = ::emulator_server::emulator_account_id().to_string();

    for (case, label, expected) in [
        ("the span between the extremes", "spread ${MIN_MAX_RANGE}", "spread 6".to_string()),
        ("the span between the ends", "drift ${FIRST_LAST_RANGE}", "drift 3".to_string()),
        (
            "the span the datapoints cover",
            "over ${FIRST_LAST_TIME_RANGE}",
            "over 2 minutes".to_string(),
        ),
        (
            "the Region and the account the data belongs to",
            "${PROP('Region')}:${PROP('AccountId')}",
            format!("{REGION}:{account}"),
        ),
        (
            "the properties of the metric the series was retrieved for",
            "${PROP('Namespace')}/${PROP('MetricName')} by ${PROP('Stat')} over \
             ${PROP('Period')}s",
            format!("{NAMESPACE}/Latency by Sum over 60s"),
        ),
        (
            "several token families in one label",
            "${LABEL}: ${MIN}..${MAX} (${MIN_MAX_RANGE}) over ${FIRST_LAST_TIME_RANGE}",
            "Latency: 2..8 (6) over 2 minutes".to_string(),
        ),
        (
            "a token this service does not resolve",
            "spread ${MIN_MAX_RANGE} of ${NOT_A_TOKEN}",
            "spread 6 of ${NOT_A_TOKEN}".to_string(),
        ),
        (
            "fixed text with no token at all",
            "a plain label",
            "a plain label".to_string(),
        ),
    ] {
        let answered = labels_of(&router, base, labelled_query(label)).await;
        let found = answered
            .first()
            .map(|(label, _value)| label.clone())
            .unwrap_or_default();
        assert_eq!(
            found, expected,
            "case {case:?} (label {label:?}): expected {expected:?}, got {found:?}"
        );
    }

    // The RELATIVE tokens are measured from the instant the read is answered at, so each is
    // asserted by the form it states a span in rather than by a number the clock decides.
    for (case, label) in [
        ("how long ago the series opened", "${FIRST_TIME_RELATIVE}"),
        ("how long ago it closed", "${LAST_TIME_RELATIVE}"),
        ("how long ago its smallest value was", "${MIN_TIME_RELATIVE}"),
        ("how long ago its largest value was", "${MAX_TIME_RELATIVE}"),
    ] {
        let answered = labels_of(&router, base, labelled_query(label)).await;
        let found = answered
            .first()
            .map(|(label, _value)| label.clone())
            .unwrap_or_default();
        let span = found.strip_suffix(" ago").unwrap_or_default();
        assert!(
            reads_as_a_span(span),
            "case {case:?} (label {label:?}): expected a span of time followed by \" ago\", \
             got {found:?}"
        );
    }
}

/// RULE: a `PROP('Dim.<name>')` token states THAT series' value for the dimension, so a search
/// returning several series carries a different label on each.
#[tokio::test]
async fn a_dimension_token_names_each_searched_series() {
    let router = build_router();
    let base = base_time();
    // One series per host, each with its own single value, so a label can be tied back to the
    // series it was rendered for.
    for (host, value) in [("web-1", 1.0), ("web-2", 2.0), ("web-3", 3.0)] {
        publish(&router, "Latency", Some(host), base, &[(0.0, value)]).await;
    }

    let answered = labels_of(
        &router,
        base,
        json!({
            "Id": "s1",
            "Label": "latency on ${PROP('Dim.Host')}",
            "Expression": format!(
                "SEARCH('{{{NAMESPACE},Host}} MetricName=\"Latency\"', 'Sum', 60)"
            ),
            "Period": 60,
        }),
    )
    .await;
    let mut by_value: Vec<(f64, String)> = answered
        .iter()
        .map(|(label, value)| {
            (
                value.unwrap_or_else(|| {
                    panic!("each searched series answers with its own value, got {answered:?}")
                }),
                label.clone(),
            )
        })
        .collect();
    by_value.sort_by(|left, right| left.0.total_cmp(&right.0));
    let expected: Vec<(f64, String)> = vec![
        (1.0, "latency on web-1".to_string()),
        (2.0, "latency on web-2".to_string()),
        (3.0, "latency on web-3".to_string()),
    ];
    assert_eq!(
        by_value, expected,
        "case \"a search labelled by its dimension\": expected each series to carry its own \
         Host in the label, expected {expected:?}, got {by_value:?}"
    );

    // A dimension the discovered series does NOT carry is a property it has no value for, so
    // the token is left as the request wrote it rather than filled with another series' value.
    let answered = labels_of(
        &router,
        base,
        json!({
            "Id": "s1",
            "Label": "zone ${PROP('Dim.Zone')}",
            "Expression": format!(
                "SEARCH('{{{NAMESPACE},Host}} MetricName=\"Latency\"', 'Sum', 60)"
            ),
            "Period": 60,
        }),
    )
    .await;
    for (label, value) in &answered {
        assert_eq!(
            label, "zone ${PROP('Dim.Zone')}",
            "case \"a dimension no series carries\": expected the token to be kept verbatim, \
             got {label:?} for the series answering {value:?}"
        );
    }
}
