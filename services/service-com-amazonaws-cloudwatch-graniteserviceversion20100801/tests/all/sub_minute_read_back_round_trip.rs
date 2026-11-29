// SPDX-License-Identifier: CC0-1.0

//! Reading PUBLISHED data back at a period finer than the one it is stored at, end to end
//! over the wire.
//!
//! ONE rule, asserted over a table: **a `Period` finer than the granularity a series is
//! stored at changes WHERE each datapoint is reported, never whether it is reported at all —
//! "Setting this to 1 specifies this metric as a high-resolution metric, so that CloudWatch
//! stores the metric with sub-minute resolution down to one second. Setting this to 60
//! specifies this metric as regular resolution, which CloudWatch stores at 1-minute
//! resolution. […] This field is optional, if you do not specify it the default of 60 is
//! used."
//! (`smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`). So every
//! period a read may ask for answers over the SAME observations: a regular-resolution series
//! answers with its whole-minute aggregates, stamped on the minute, and a high-resolution one
//! with the sub-minute buckets it keeps, stamped inside the minute it was published in.**
//!
//! The INVARIANT each row asserts is a ROUND TRIP: what a publish put into one minute is what
//! every read of that minute answers over, whatever period it asks for — the `SampleCount`
//! summed over the datapoints answered is the number of observations published and the `Sum`
//! is their total — and the instants answered are decided by the storage class alone (whole
//! minutes for regular resolution, instants inside the published minute for high resolution).
//! A read that dropped a series at a period finer than its storage granularity fails the
//! totals of every row of that class; one that invented sub-minute detail for a
//! regular-resolution series fails its instants.
//!
//! The rows differ along what the rule generalises over: the storage class published (the two
//! values the member documents, and the omitted member documented to read as 60), the period
//! the read asks for (every sub-minute value `MetricStat$Period` admits, the minute itself and
//! two multiples of it), and which reader asks — `GetMetricStatistics` and `GetMetricData`
//! answer from one window fold, so the rule holds for both.
//!
//! Nothing here waits on the clock: every instant asserted is computed from the time stamps
//! the publish carried, so no row's outcome depends on how fast the host runs.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, now_secs, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/SubMinuteRoundTrip";

/// The unit every observation is published with.
const UNIT: &str = "Count";

/// How far back the data is stamped, in minutes: behind the clock and well inside the
/// three-hour tier a sub-minute period is served from ("Data points with a period of less
/// than 60 seconds are available for 3 hours", `GetMetricStatisticsInput$Period`).
const DISPLACEMENT_MINUTES: f64 = 10.0;

/// The widest `Period` any row reads, in seconds: the grid the base instant sits on, so every
/// row's window grid opens exactly at that instant.
const WIDEST_PERIOD: f64 = 300.0;

/// Where inside its minute each observation is published: seconds that are multiples of none
/// of the sub-minute granularities but the finest, so no row passes by assuming a publish
/// instant is a window boundary.
const OFFSETS: [f64; 3] = [7.0, 23.0, 51.0];

/// The `StorageResolution` a row publishes with, and the span that class stores a datapoint
/// in: the two values the member documents, and the omitted member, which "if you do not
/// specify it the default of 60 is used".
const CLASSES: [(&str, Option<i64>, f64); 3] = [
    ("StorageResolution 1", Some(1), 1.0),
    ("StorageResolution 60", Some(60), MINUTE),
    ("an omitted StorageResolution", None, MINUTE),
];

/// Every `Period` a read asks for: the five sub-minute granularities ("the period can be 1, 5,
/// 10, 20, 30, 60, or any multiple of 60", `MetricStat$Period`), the minute itself, and two
/// multiples of it.
const PERIODS: [i64; 8] = [1, 5, 10, 20, 30, 60, 120, 300];

/// The start of the `span`-wide clock window `instant` falls in.
fn window_of(instant: f64, span: f64) -> f64 {
    (instant / span).floor() * span
}

/// The minute-aligned instant every row publishes into and reads over.
fn base_minute() -> f64 {
    window_of(now_secs(), WIDEST_PERIOD) - DISPLACEMENT_MINUTES * MINUTE
}

/// The value the `index`th observation carries, so the total of a row is not its count.
#[allow(clippy::cast_precision_loss)]
fn value_of(index: usize) -> f64 {
    (index + 2) as f64
}

/// Publish one observation per entry of [`OFFSETS`] into the minute `base`, at `resolution`
/// (omitting the member where `resolution` is `None`).
async fn publish(
    router: &MultiServiceRouter,
    metric: &str,
    base: f64,
    resolution: Option<i64>,
) {
    let data: Vec<Value> = OFFSETS
        .iter()
        .enumerate()
        .map(|(index, offset)| {
            let mut datum = json!({
                "MetricName": metric,
                "Dimensions": [{"Name": "Service", "Value": "api"}],
                "Value": value_of(index),
                "Unit": UNIT,
                "Timestamp": base + offset,
            });
            if let Some(resolution) = resolution {
                datum["StorageResolution"] = json!(resolution);
            }
            datum
        })
        .collect();
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;
}

/// One datapoint of a read: the instant it is stamped with, how many observations it stood
/// for and their total.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    at: f64,
    sample_count: f64,
    sum: f64,
}

/// The buckets `GetMetricStatistics` answers for `metric` over `[start, end)` at `period`.
async fn statistics_buckets(
    router: &MultiServiceRouter,
    metric: &str,
    start: f64,
    end: f64,
    period: i64,
) -> Vec<Bucket> {
    let body = ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [{"Name": "Service", "Value": "api"}],
            "StartTime": start,
            "EndTime": end,
            "Period": period,
            "Statistics": ["SampleCount", "Sum"],
        }),
    )
    .await;
    body["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| Bucket {
            at: point["Timestamp"].as_f64().unwrap_or_default(),
            sample_count: point["SampleCount"].as_f64().unwrap_or_default(),
            sum: point["Sum"].as_f64().unwrap_or_default(),
        })
        .collect()
}

/// The same buckets as `GetMetricData` answers with, folded by the two statistics over one
/// request so the pair is read from one answer.
async fn metric_data_buckets(
    router: &MultiServiceRouter,
    metric: &str,
    start: f64,
    end: f64,
    period: i64,
) -> Vec<Bucket> {
    let query = |id: &str, stat: &str| {
        json!({
            "Id": id,
            "MetricStat": {
                "Metric": {
                    "Namespace": NAMESPACE,
                    "MetricName": metric,
                    "Dimensions": [{"Name": "Service", "Value": "api"}],
                },
                "Period": period,
                "Stat": stat,
            },
        })
    };
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [query("counts", "SampleCount"), query("sums", "Sum")],
            "StartTime": start,
            "EndTime": end,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let series = |id: &str| -> (Vec<f64>, Vec<f64>) {
        let result = body["MetricDataResults"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|result| result["Id"].as_str() == Some(id))
            .unwrap_or(Value::Null);
        let numbers = |member: &str| -> Vec<f64> {
            result[member]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_f64)
                .collect()
        };
        (numbers("Timestamps"), numbers("Values"))
    };
    let (stamps, counts) = series("counts");
    let (sum_stamps, sums) = series("sums");
    assert_eq!(
        stamps, sum_stamps,
        "two statistics of one series are answered over the same windows, got {stamps:?} and \
         {sum_stamps:?}"
    );
    stamps
        .into_iter()
        .zip(counts)
        .zip(sums)
        .map(|((at, sample_count), sum)| Bucket {
            at,
            sample_count,
            sum,
        })
        .collect()
}

/// RULE: every period answers over every observation the range holds, and the storage class
/// decides only the instant each datapoint is reported at.
#[tokio::test]
async fn a_publish_reads_back_whole_at_every_period_its_class_places_it_at() {
    let router = build_router();
    let base = base_minute();
    // A range of two whole minutes from the aligned base: every observation is inside it at
    // either storage class, and the base is its own rounded start at every period read.
    let (start, end) = (base, base + 2.0 * MINUTE);

    // What the publish put into the minute, which every read of it must answer over.
    #[allow(clippy::cast_precision_loss)]
    let published_count = OFFSETS.len() as f64;
    let published_sum: f64 = (0..OFFSETS.len()).map(value_of).sum();

    for (class, resolution, storage_span) in CLASSES {
        let metric = format!("RoundTrip{}", resolution.unwrap_or_default());
        publish(&router, &metric, base, resolution).await;

        for period in PERIODS {
            for (reader, got) in [
                (
                    "GetMetricStatistics",
                    statistics_buckets(&router, &metric, start, end, period).await,
                ),
                (
                    "GetMetricData",
                    metric_data_buckets(&router, &metric, start, end, period).await,
                ),
            ] {
                let case = format!("{class} read at Period {period} by {reader}");
                // The round trip: the observations the read answers over are the ones the
                // publish stored, whichever period it asked for.
                let counted: f64 = got.iter().map(|bucket| bucket.sample_count).sum();
                let totalled: f64 = got.iter().map(|bucket| bucket.sum).sum();
                assert_eq!(
                    (counted, totalled),
                    (published_count, published_sum),
                    "case {case:?}: expected the read to answer over the {published_count} \
                     observations published (totalling {published_sum}), got {got:?}"
                );
                // And the instants: each datapoint stands at the start of the span its own
                // storage class aggregates it into, folded into the window of the period
                // asked for — the whole minute for a regular-resolution series, the second
                // it was published at for a high-resolution one.
                #[allow(clippy::cast_precision_loss)]
                let span = period as f64;
                let expected: Vec<f64> = OFFSETS
                    .iter()
                    .map(|offset| {
                        window_of(window_of(base + offset, storage_span) - base, span) + base
                    })
                    .collect();
                for bucket in &got {
                    assert!(
                        expected.contains(&bucket.at),
                        "case {case:?}: expected every instant answered to be a window the \
                         class's own spans fall in ({expected:?}), got {bucket:?}"
                    );
                }
            }
        }
    }
}
