// SPDX-License-Identifier: CC0-1.0

//! What a distribution metric read answers for a name nothing has published
//! under, driven over the wire through the same front door a client uses.
//!
//! The rule under test: reading a distribution metric is a read of the SERIES
//! published under the name the request carries, not an assertion that the name
//! resolves to a distribution the account holds. So a request the contract
//! admits is SERVED — HTTP 200, with `metricData` ("An array of objects that
//! describe the metric data returned") the empty list it is when nothing was
//! published in the window, and `metricName` ("The name of the metric returned")
//! present only where a series was read at all, which is for a distribution the
//! account holds. A refusal belongs to the values of the request — a window whose
//! end does not follow its start, a unit the metric is not published in, a Region
//! the distribution API is not served from — never to the name itself.
//!
//! Each case is a TABLE whose rows differ along what the rule generalises over:
//! the metric read, the unit it is published in, the granularity, the window, the
//! statistics asked for and the form of the name — none of which turns a read of
//! an unpublished name into a refusal.
//!
//! The harness is `instance_lifecycle.rs`'s, and a distribution is created
//! through `CreateDistribution` by `distribution_cache_reset.rs`'s helper, so the
//! held row is a distribution the control plane really holds.

use serde_json::{json, Value};

use crate::distribution_cache_reset::{create_distribution, create_origin, OriginKind};
use crate::distribution_certificate_attachment::wait_for_distribution_status;
use crate::instance_lifecycle::Emulator;

/// Every metric a content delivery network distribution publishes and the unit
/// its data is published in.
///
/// Written out here independently of the service's own catalog, so these rows pin
/// the published list rather than restating what the code holds.
///
/// SOURCE: the modelled `GetDistributionMetricDataRequest$metricName`
/// documentation ("Valid distribution metric names are listed below, along with
/// the most useful `statistics` to include in your request, and the published
/// `unit` value"), which covers every member of the modelled
/// `DistributionMetricName` enum. That text writes the two error-rate entries as
/// `4xxErrorRate` and `5xxErrorRate`; the enum members a request carries are
/// `Http4xxErrorRate` and `Http5xxErrorRate`.
const PUBLISHED_UNITS: &[(&str, &str)] = &[
    ("Requests", "None"),
    ("BytesDownloaded", "None"),
    ("BytesUploaded", "None"),
    ("TotalErrorRate", "Percent"),
    ("Http4xxErrorRate", "Percent"),
    ("Http5xxErrorRate", "Percent"),
];

/// The bounds of the modelled `MetricPeriod` range (`@range(min: 60, max:
/// 86400)`), and two granularities between them.
const PERIODS: &[i64] = &[60, 300, 3_600, 86_400];

/// Statistic sets a request may ask for, differing along the count, the members
/// and the order.
const STATISTIC_SETS: &[&[&str]] = &[
    &["Sum"],
    &["Average"],
    &["Maximum", "Minimum"],
    &["Minimum", "Maximum", "Sum", "Average", "SampleCount"],
];

/// The instant the windows here start at, in epoch seconds — an arbitrary fixed
/// point, so a case's window is the same on every run.
const WINDOW_START: i64 = 1_760_000_000;

/// The one Region Lightsail serves the distribution API from, from the modelled
/// `InvalidInputException` documentation: "Domain and distribution APIs are only
/// available in the N. Virginia (us-east-1) Amazon Web Services Region."
const REGION: &str = "us-east-1";

/// The distribution bundle and the origin the held distribution uses: neither is
/// what any case here is about.
const DISTRIBUTION_BUNDLE: &str = "small_1_0";
const ORIGIN_INSTANCE: &str = "unpublished-series-origin";

/// One `GetDistributionMetricData` request body.
fn request(
    name: &str,
    metric_name: &str,
    unit: &str,
    period: i64,
    start_time: i64,
    end_time: i64,
    statistics: &[&str],
) -> Value {
    json!({
        "distributionName": name,
        "metricName": metric_name,
        "unit": unit,
        "period": period,
        "startTime": start_time,
        "endTime": end_time,
        "statistics": statistics,
    })
}

/// The datapoints an answer carries, or a panic naming `case`.
fn metric_data(case: &str, body: &Value) -> Vec<Value> {
    body["metricData"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a metricData array, got {body:?}"))
        .clone()
}

/// RULE: a name no distribution record answers to is served the empty series
/// published under it — HTTP 200, `metricData` empty and no `metricName` — for
/// every metric, unit, granularity, window and statistic set the contract
/// admits.
#[tokio::test]
async fn an_unpublished_name_is_served_an_empty_series_for_every_metric() {
    let emulator = Emulator::new();

    // Names differing along length, case, digits and separators, every one
    // admitted by the modelled `ResourceName` pattern (`^\w[\w\-]*\w$`) and none
    // of them held by this account.
    let names = ["ab", "no-such-cdn", "Probe_7", "cdn-0123456789"];

    for (index, (metric_name, unit)) in PUBLISHED_UNITS.iter().enumerate() {
        let name = names[index % names.len()];
        let period = PERIODS[index % PERIODS.len()];
        let statistics = STATISTIC_SETS[index % STATISTIC_SETS.len()];
        // Windows differing along length and position: one before the emulator
        // ran, one around the fixed point, and one that has not happened.
        let windows: &[(&str, i64, i64)] = &[
            ("a window years before now", 1_000_000_000, 1_000_086_400),
            ("a window of one granularity", WINDOW_START, WINDOW_START + period),
            ("a window of a day", WINDOW_START, WINDOW_START + 86_400),
            (
                "a window far in the future",
                WINDOW_START + 10 * 86_400,
                WINDOW_START + 11 * 86_400,
            ),
        ];
        for (window_case, start_time, end_time) in windows {
            let case = format!(
                "{metric_name} in {unit} at period {period} for {statistics:?} on {name:?} \
                 over {window_case}"
            );
            let (status, body) = emulator
                .call_in(
                    Some(REGION),
                    "GetDistributionMetricData",
                    request(
                        name,
                        metric_name,
                        unit,
                        period,
                        *start_time,
                        *end_time,
                        statistics,
                    ),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case}: expected HTTP 200, got {status} {body:?}"
            );
            assert!(
                metric_data(&case, &body).is_empty(),
                "case {case}: nothing has published under that name, so the series is empty, \
                 got {body:?}"
            );
            assert!(
                body.get("metricName").is_none_or(Value::is_null),
                "case {case}: no series was read, so no metric is named, got {body:?}"
            );
        }
    }
}

/// RULE: a read of a name the account DOES hold a distribution under answers the
/// series of that distribution and names the metric it is the series of — so the
/// rows above differ from this one in nothing but the name being unpublished.
#[tokio::test]
async fn a_held_distribution_is_answered_with_the_metric_its_series_is_of() {
    let emulator = Emulator::new();
    let name = "unpublished-series-cdn";
    create_origin(&emulator, OriginKind::Instance, ORIGIN_INSTANCE).await;
    create_distribution(&emulator, name, DISTRIBUTION_BUNDLE, ORIGIN_INSTANCE).await;
    wait_for_distribution_status(&emulator, name, "Deployed").await;

    for (index, (metric_name, unit)) in PUBLISHED_UNITS.iter().enumerate() {
        let period = PERIODS[index % PERIODS.len()];
        let statistics = STATISTIC_SETS[index % STATISTIC_SETS.len()];
        let case = format!("{metric_name} in {unit} at period {period} for {statistics:?}");
        // A window that ended before the distribution existed: the series is
        // empty for the same reason an unpublished name's is, which is what makes
        // `metricName` the only difference between the two answers.
        let (status, body) = emulator
            .call_in(
                Some(REGION),
                "GetDistributionMetricData",
                request(
                    name,
                    metric_name,
                    unit,
                    period,
                    WINDOW_START,
                    WINDOW_START + period,
                    statistics,
                ),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected HTTP 200, got {status} {body:?}"
        );
        assert!(
            metric_data(&case, &body).is_empty(),
            "case {case}: the distribution published nothing in that window, got {body:?}"
        );
        assert_eq!(
            body["metricName"].as_str(),
            Some(*metric_name),
            "case {case}: expected the metric the series is of, got {body:?}"
        );
    }
}
