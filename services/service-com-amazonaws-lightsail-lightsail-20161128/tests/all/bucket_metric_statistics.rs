// SPDX-License-Identifier: CC0-1.0

//! The statistics a bucket metric read can be SERVED for, driven over the wire
//! through the same front door a client uses.
//!
//! The rule under test: a metric is published with a set of statistics, and a
//! read can only be answered for the statistics the metric it names publishes —
//! a bucket's two metrics are the daily storage metrics of the object store that
//! serves the bucket ("These bucket metrics are reported once per day", the
//! modelled `GetBucketMetricDataRequest$metricName`), and that store publishes
//! them with `Average` alone. So a read naming any other statistic is refused
//! with the modelled 400 `InvalidInputException`, whose body `code` is the
//! exception's own name and whose message states the statistics the metric IS
//! published with, and refusing it changes nothing; a read naming only published
//! statistics is served.
//!
//! The modelled `MetricStatisticList` admits every member of `MetricStatistic`,
//! so nothing in the model expresses this narrowing: the boundary walk passes
//! each of the five members through to the handler, which is why every row below
//! reaches it.
//!
//! Each case is a TABLE whose rows differ along what the rule generalises over:
//! the metric read, the statistic named, how many statistics the request carries,
//! where the unpublished one sits in the list, and the order of the list.
//!
//! The harness is the sibling suite's (`bucket_metric_data.rs`), so this file
//! stands up no second emulator of its own: Lightsail and Amazon S3 on ONE shared
//! engine, the way the router mounts them.

use serde_json::Value;

use crate::bucket_metric_data::{
    datapoints, error_code, request, Emulator, MAX_PERIOD, MIN_PERIOD, PUBLISHED_METRICS,
};

/// Every member of the modelled `MetricStatistic` enum
/// (`smithy_query(query="shape",shape="MetricStatistic")`), which are the
/// statistics a request may name and the walk admits.
///
/// Written out here independently of the service's own code, so these rows pin
/// the enum rather than restating what the handler holds.
const EVERY_STATISTIC: &[&str] = &["Minimum", "Maximum", "Sum", "Average", "SampleCount"];

/// The statistics a bucket metric is PUBLISHED with, and so the only ones a read
/// of one can be answered for.
///
/// SOURCE: the bucket metrics are the object store's daily storage metrics — the
/// size of a bucket's contents and the number of objects in it, "reported once
/// per day" (the modelled `GetBucketMetricDataRequest$metricName`) — and the
/// object store publishes those with the `Average` statistic alone.
const PUBLISHED_STATISTICS: &[&str] = &["Average"];

/// The refusal AWS answers a read naming a statistic the metric is not published
/// with: fixed text around the set the metric IS published with.
fn refusal_message(published: &[&str]) -> String {
    format!(
        "Invalid statistics. Statistics can only be [{}].",
        published.join(", ")
    )
}

/// The wire error and the body `code` such a refusal carries.
const INVALID_INPUT: &str = "InvalidInputException";

/// One `statistics` list a read may carry.
#[derive(Debug)]
struct Row {
    case: &'static str,
    statistics: &'static [&'static str],
}

/// Lists naming at least one statistic the metric is not published with. The
/// rows differ along the statistic, the count, the position of the unpublished
/// entry and the order — every one of them a list the modelled walk admits.
const UNPUBLISHED: &[Row] = &[
    Row {
        case: "the lowest value observed",
        statistics: &["Minimum"],
    },
    Row {
        case: "the highest value observed",
        statistics: &["Maximum"],
    },
    Row {
        case: "the total of the values",
        statistics: &["Sum"],
    },
    Row {
        case: "the number of observations",
        statistics: &["SampleCount"],
    },
    Row {
        case: "the published statistic first, an unpublished one after it",
        statistics: &["Average", "Sum"],
    },
    Row {
        case: "an unpublished statistic first, the published one after it",
        statistics: &["Sum", "Average"],
    },
    Row {
        case: "every member of the modelled enum",
        statistics: &["Minimum", "Maximum", "Sum", "Average", "SampleCount"],
    },
    Row {
        case: "every member of the modelled enum, reversed",
        statistics: &["SampleCount", "Average", "Sum", "Maximum", "Minimum"],
    },
    Row {
        case: "one unpublished statistic named twice",
        statistics: &["Maximum", "Maximum"],
    },
];

/// Lists naming nothing but published statistics: one entry, and the same entry
/// twice, which selects it no more than once.
const SERVED: &[Row] = &[
    Row {
        case: "the one published statistic",
        statistics: &["Average"],
    },
    Row {
        case: "the published statistic named twice",
        statistics: &["Average", "Average"],
    },
];

/// The region every bucket in this suite lives in; which region a bucket is held
/// in is not what any case here is about.
const REGION: &str = "us-east-1";

/// Stand up one bucket holding one object, so a served read has a measurement to
/// report and a refused one has something it could have reported.
async fn bucket(emulator: &Emulator, name: &str) {
    emulator.create_bucket(REGION, name, false).await;
    emulator.put_object(name, "probe.txt", b"probe").await;
}

/// RULE: a read naming a statistic the metric is not published with is refused
/// with the modelled 400 `InvalidInputException`, carrying the exception's own
/// name in the body `code` and a message stating the statistics the metric is
/// published with.
#[tokio::test]
async fn a_statistic_the_metric_is_not_published_with_is_refused() {
    let emulator = Emulator::new();
    let name = "metrics-statistics-store";
    bucket(&emulator, name).await;
    let before = emulator.read_bucket(REGION, name).await;
    let want_message = refusal_message(PUBLISHED_STATISTICS);

    for (index, row) in UNPUBLISHED.iter().enumerate() {
        // The rows differ along the metric and the granularity as well as the
        // statistics: the narrowing is about what the metric publishes, not about
        // what else the request carries.
        let (metric_name, unit) = PUBLISHED_METRICS[index % PUBLISHED_METRICS.len()];
        let period = if index % 2 == 0 { MIN_PERIOD } else { MAX_PERIOD };
        let case = format!("{} — {metric_name} at period {period}", row.case);
        let now = crate::bucket_metric_data::now_secs();
        let (status, body) = emulator
            .metric_data(
                REGION,
                request(
                    name,
                    metric_name,
                    unit,
                    period,
                    now - MAX_PERIOD,
                    now + MAX_PERIOD,
                    row.statistics,
                ),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_INPUT,
            "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
        );
        assert_eq!(
            body["code"].as_str(),
            Some(INVALID_INPUT),
            "case {case}: expected the body code {INVALID_INPUT}, got {body:?}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(want_message.as_str()),
            "case {case}: expected the message {want_message:?}, got {body:?}"
        );
        assert!(
            body.get("metricData").is_none_or(Value::is_null),
            "case {case}: a refused read reports no series, got {body:?}"
        );
    }

    // A refused read is still a read: it changed nothing a later caller sees.
    let after = emulator.read_bucket(REGION, name).await;
    assert_eq!(
        before, after,
        "case the bucket record after every refusal: expected {before:?}, got {after:?}"
    );
}

/// RULE: a read naming only statistics the metric is published with is served —
/// HTTP 200 with the measurement under exactly those members, whichever metric
/// and granularity it asks for.
#[tokio::test]
async fn a_published_statistic_is_served_for_every_metric() {
    let emulator = Emulator::new();
    let name = "metrics-published-statistics";
    bucket(&emulator, name).await;

    for row in SERVED {
        for (metric_name, unit) in PUBLISHED_METRICS {
            for period in [MIN_PERIOD, MAX_PERIOD] {
                let case = format!("{} — {metric_name} at period {period}", row.case);
                let now = crate::bucket_metric_data::now_secs();
                let (status, body) = emulator
                    .metric_data(
                        REGION,
                        request(
                            name,
                            metric_name,
                            unit,
                            period,
                            now - MAX_PERIOD,
                            now + MAX_PERIOD,
                            row.statistics,
                        ),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case}: expected HTTP 200, got {status} {body:?}"
                );
                let data = datapoints(&case, &body);
                assert_eq!(
                    data.len(),
                    1,
                    "case {case}: expected the one measurement this store can take, got {data:?}"
                );
                // The one object of five bytes this suite wrote, under the
                // statistics the request named and no others.
                let expected = if *metric_name == "BucketSizeBytes" {
                    5.0
                } else {
                    1.0
                };
                assert_eq!(
                    data[0]["average"].as_f64(),
                    Some(expected),
                    "case {case}: expected the measurement {expected} under the published \
                     statistic, got {:?}",
                    data[0]
                );
                for statistic in EVERY_STATISTIC {
                    if PUBLISHED_STATISTICS.contains(statistic) {
                        continue;
                    }
                    let member = match *statistic {
                        "Minimum" => "minimum",
                        "Maximum" => "maximum",
                        "Sum" => "sum",
                        _ => "sampleCount",
                    };
                    assert!(
                        data[0].get(member).is_none_or(Value::is_null),
                        "case {case}: the statistic {statistic} was not asked for, so it must \
                         be left out, got {:?}",
                        data[0]
                    );
                }
            }
        }
    }
}

/// RULE: the refusal states the statistics the metric IS published with, so the
/// service builds the sentence from that set rather than from the one set the
/// bucket metrics happen to publish — and a list naming only published
/// statistics, or naming none at all, is no refusal.
///
/// This drives the service's own owner of that pair
/// (`crate::ops::get_bucket_metric_data`) directly, so the rule is pinned for a
/// published set this catalog does not hold as well as for the one it does.
#[test]
fn the_refusal_states_the_published_set_whatever_it_holds() {
    use service_com_amazonaws_lightsail_lightsail_20161128::ops::get_bucket_metric_data::{
        unpublished_statistics_refusal, BUCKET_METRIC_STATISTICS,
    };

    assert_eq!(
        BUCKET_METRIC_STATISTICS, PUBLISHED_STATISTICS,
        "case the published catalog: expected {PUBLISHED_STATISTICS:?}, got \
         {BUCKET_METRIC_STATISTICS:?}"
    );

    // (the published set, the statistics a request names, the refusal it earns)
    let cases: &[(&[&str], &[&str], Option<&str>)] = &[
        (&["Average"], &["Average"], None),
        (&["Average"], &["Average", "Average"], None),
        (&["Average"], &[], None),
        (
            &["Average"],
            &["Sum"],
            Some("Invalid statistics. Statistics can only be [Average]."),
        ),
        (
            &["Average"],
            &["Average", "Minimum"],
            Some("Invalid statistics. Statistics can only be [Average]."),
        ),
        (
            &["Maximum"],
            &["Average"],
            Some("Invalid statistics. Statistics can only be [Maximum]."),
        ),
        (&["Average", "Maximum"], &["Maximum", "Average"], None),
        (
            &["Average", "Maximum"],
            &["SampleCount"],
            Some("Invalid statistics. Statistics can only be [Average, Maximum]."),
        ),
        (EVERY_STATISTIC, EVERY_STATISTIC, None),
    ];
    for (published, asked, want) in cases {
        let named: Vec<String> = asked.iter().map(|statistic| (*statistic).to_string()).collect();
        let got = unpublished_statistics_refusal(&named, published);
        assert_eq!(
            got.as_deref(),
            *want,
            "case published {published:?} asked {asked:?}: expected {want:?}, got {got:?}"
        );
    }
}
