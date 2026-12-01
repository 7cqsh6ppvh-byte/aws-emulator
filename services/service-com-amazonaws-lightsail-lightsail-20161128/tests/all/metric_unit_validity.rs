// SPDX-License-Identifier: CC0-1.0

//! Which `unit` a Lightsail metric read may ask for, driven over the wire: `POST
//! /` with `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1`
//! body, dispatched by the multi-service router, so the modelled-constraint walk,
//! the handler and the awsJson error envelope are all exercised rather than
//! bypassed. The harness is the sibling suite's (`instance_lifecycle`), so this
//! file stands up no second emulator of its own.
//!
//! The rule under test: the modelled `MetricUnit` enum admits all 27 units to
//! every metric read, so WHICH of them one resource type's metrics may be asked
//! for is the service's own rule — the units those metrics are PUBLISHED in.
//!
//! * a `unit` outside that set describes no series any of those metrics could be
//!   answered in, so the read is refused with the modelled 400
//!   `InvalidInputException`, carrying the exception's own name in the body's
//!   `code` and one fixed sentence that states the WHOLE set, so the caller can
//!   repair the request from the error alone;
//! * a `unit` inside it describes a series the read may ask for, so the read is
//!   SERVED — and a metric answers the read naming the unit it is published in
//!   and no other, because nothing was measured for it in a unit it is not
//!   published in.
//!
//! The rows are driven against the distribution metrics, whose published units
//! are two of the 27 — so the set has a member that is not any one metric's own
//! unit, which is what tells the two halves of the rule apart.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::distribution_cache_reset::{create_distribution, create_origin, OriginKind};
use crate::distribution_certificate_attachment::wait_for_distribution_status;
use crate::instance_lifecycle::{error_code, Emulator};

/// Every metric a distribution publishes and the unit its data is published in.
///
/// Written out here independently of the service's own catalog, so these rows pin
/// the published list rather than restating whatever the code holds.
///
/// SOURCE: the modelled `GetDistributionMetricDataRequest$metricName`
/// documentation ("Valid distribution metric names are listed below, along with
/// the most useful `statistics` to include in your request, and the published
/// `unit` value"). Its two error-rate entries are written `4xxErrorRate` and
/// `5xxErrorRate`, which are the `Http4xxErrorRate` and `Http5xxErrorRate`
/// members of the modelled `DistributionMetricName` enum.
const PUBLISHED_UNITS: &[(&str, &str)] = &[
    ("Requests", "None"),
    ("BytesDownloaded", "None"),
    ("BytesUploaded", "None"),
    ("TotalErrorRate", "Percent"),
    ("Http4xxErrorRate", "Percent"),
    ("Http5xxErrorRate", "Percent"),
];

/// The units the rows above publish in, which is the set a read may choose from,
/// in the order the modelled `MetricUnit` enum declares them
/// (`smithy_query(query="shape",shape="MetricUnit")`: `Percent` is its 14th
/// member and `None` its last).
const VALID_UNITS: &[&str] = &["Percent", "None"];

/// Units a distribution metric read may NOT ask for: members of the modelled
/// `MetricUnit` enum (`smithy_query(query="shape",shape="MetricUnit")`) that no
/// row of [`PUBLISHED_UNITS`] publishes in, so the walk admits them and the
/// handler is what has to refuse them.
///
/// They differ along the dimension each measures — a size, a duration, a plain
/// tally, a rate and a count per second — and `Bytes` is the one the recorded
/// refusal of this class carried.
const UNPUBLISHED_UNITS: &[&str] = &[
    "Bytes",
    "Seconds",
    "Count",
    "Megabits/Second",
    "Count/Second",
];

/// The whole sentence a unit outside the set earns.
///
/// SOURCE: the recorded refusal of a `GetDistributionMetricData` naming a unit no
/// distribution metric is published in. "Invalid unit. Unit must be one of [" and
/// "]." are fixed text; the one variable part is the set
/// ([`VALID_UNITS`]), which is why a metric published in `None` alone is told
/// about `Percent` too.
fn invalid_unit_message() -> String {
    format!("Invalid unit. Unit must be one of [{}].", VALID_UNITS.join(", "))
}

/// The `code` member such a refusal carries: the modelled exception's own name,
/// which is what an SDK client branches on.
const INVALID_INPUT_CODE: &str = "InvalidInputException";

/// The distribution bundle and the origin every case here creates on: neither is
/// what any case is about.
const DISTRIBUTION_BUNDLE: &str = "small_1_0";
const ORIGIN_INSTANCE: &str = "unit-rule-origin";

/// `LightsailDistribution$status` once the clock has deployed the configuration
/// the create stored.
const STATUS_DEPLOYED: &str = "Deployed";

/// How far either side of the distribution's own creation instant a window
/// reaches, in seconds: far enough that the series it covers holds what the
/// distribution has published.
const WINDOW_LEAD: i64 = 600;
/// See [`WINDOW_LEAD`].
const WINDOW_TRAIL: i64 = 600;

/// Every member of the modelled `MetricStatistic` enum
/// (`smithy_query(query="shape",shape="MetricStatistic")`), so a case reads every
/// statistic a datapoint can carry.
const EVERY_STATISTIC: &[&str] = &[
    "Minimum",
    "Maximum",
    "Sum",
    "Average",
    "SampleCount",
];

/// How long a case waits for the series the distribution has published, and how
/// often it looks again. The samples are owed by the clock, not by the poll.
const SERIES_DEADLINE: Duration = Duration::from_secs(10);
/// See [`SERIES_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One `GetDistributionMetricData` request body over the window around `created`.
fn request(
    name: &str,
    metric_name: &str,
    unit: &str,
    period: i64,
    created: i64,
    statistics: &[&str],
) -> Value {
    json!({
        "distributionName": name,
        "metricName": metric_name,
        "unit": unit,
        "period": period,
        "startTime": created - WINDOW_LEAD,
        "endTime": created + WINDOW_TRAIL,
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

/// The instant `record` was created, in whole epoch seconds.
fn created_at_seconds(case: &str, record: &Value) -> i64 {
    record["createdAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case}: expected a createdAt on the record, got {record:?}"))
        as i64
}

/// Stand up one deployed distribution and answer the instant it was created at.
async fn deployed_distribution(emulator: &Emulator, name: &str) -> i64 {
    create_origin(emulator, OriginKind::Instance, ORIGIN_INSTANCE).await;
    create_distribution(emulator, name, DISTRIBUTION_BUNDLE, ORIGIN_INSTANCE).await;
    let record = wait_for_distribution_status(emulator, name, STATUS_DEPLOYED).await;
    created_at_seconds("the distribution", &record)
}

// ---------------------------------------------------------------------------
// A unit the resource type publishes nothing in
// ---------------------------------------------------------------------------

/// RULE: a `unit` no metric of the resource type is published in is refused with
/// the modelled 400 `InvalidInputException`, the exception's own name in `code`,
/// and the one sentence that states the whole set a read may choose from.
#[tokio::test]
async fn a_unit_no_metric_of_the_resource_type_publishes_in_is_refused() {
    let emulator = Emulator::new();
    let name = "unit-refusal-cdn";
    let created = deployed_distribution(&emulator, name).await;
    let want = invalid_unit_message();

    // Every metric of the catalog crossed with every unit outside the set, and
    // the granularity walks the periods as it goes, so no row's outcome can
    // depend on one metric, one unit or one granularity.
    let periods = [60_i64, 300, 3_600, 86_400];
    for (index, (metric_name, _)) in PUBLISHED_UNITS.iter().enumerate() {
        for (offset, unpublished) in UNPUBLISHED_UNITS.iter().enumerate() {
            let period = periods[(index + offset) % periods.len()];
            let case = format!("{metric_name} asked for in {unpublished} at period {period}");
            let (status, refused) = emulator
                .call(
                    "GetDistributionMetricData",
                    request(
                        name,
                        metric_name,
                        unpublished,
                        period,
                        created,
                        &["Sum", "Average"],
                    ),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case}: expected HTTP 400, got {status} {refused:?}"
            );
            assert_eq!(
                error_code(&refused),
                INVALID_INPUT_CODE,
                "case {case}: expected the wire error {INVALID_INPUT_CODE}, got {refused:?}"
            );
            assert_eq!(
                refused["code"].as_str(),
                Some(INVALID_INPUT_CODE),
                "case {case}: expected the discriminator a client branches on, got {refused:?}"
            );
            assert_eq!(
                refused["message"].as_str(),
                Some(want.as_str()),
                "case {case}: expected the sentence stating the whole set, {want:?}, got \
                 {refused:?}"
            );
            // The sentence states the rule, not the request: the rejected value
            // is not in it.
            assert!(
                !want.contains(unpublished),
                "case {case}: the sentence must not repeat the rejected value, got {want:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// A unit the resource type does publish in
// ---------------------------------------------------------------------------

/// RULE: every unit the set holds describes a series a read may ask for, so such
/// a read is SERVED — and a metric answers the one naming the unit it is
/// published in with the datapoints it has, and the one naming another unit of
/// the set with none.
#[tokio::test]
async fn a_unit_the_resource_type_publishes_in_is_served_for_its_own_metric_alone() {
    let emulator = Emulator::new();
    let name = "unit-served-cdn";
    let created = deployed_distribution(&emulator, name).await;

    for (metric_name, published) in PUBLISHED_UNITS {
        assert!(
            VALID_UNITS.contains(published),
            "case the catalog of {metric_name}: expected its published unit to be one the set \
             holds, got {published}"
        );
        // The unit the metric IS published in: the series it has published is
        // what the read is answered with, which the clock owes rather than the
        // poll.
        let case = format!("{metric_name} asked for in its published unit {published}");
        let body = request(name, metric_name, published, 60, created, EVERY_STATISTIC);
        let deadline = Instant::now() + SERIES_DEADLINE;
        let data = loop {
            let answered = emulator.ok("GetDistributionMetricData", body.clone()).await;
            assert_eq!(
                answered["metricName"].as_str(),
                Some(*metric_name),
                "case {case}: expected the answer to report the requested metric, got {answered:?}"
            );
            let data = metric_data(&case, &answered);
            if !data.is_empty() {
                break data;
            }
            assert!(
                Instant::now() < deadline,
                "case {case}: expected a datapoint within {SERIES_DEADLINE:?}, got {answered:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        for datapoint in &data {
            assert_eq!(
                datapoint["unit"].as_str(),
                Some(*published),
                "case {case}: expected every datapoint to carry the published unit, got \
                 {datapoint:?}"
            );
        }

        // Every OTHER unit of the set: the same window, served, and empty —
        // nothing was measured for this metric in a unit it is not published in.
        for other in VALID_UNITS.iter().filter(|unit| *unit != published) {
            let case = format!("{metric_name} asked for in {other}, which it is not published in");
            let (status, answered) = emulator
                .call(
                    "GetDistributionMetricData",
                    request(name, metric_name, other, 60, created, EVERY_STATISTIC),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case}: expected HTTP 200, got {status} {answered:?}"
            );
            assert_eq!(
                answered["metricName"].as_str(),
                Some(*metric_name),
                "case {case}: expected the answer to report the requested metric, got {answered:?}"
            );
            assert!(
                metric_data(&case, &answered).is_empty(),
                "case {case}: no sample was published in that unit, so the series must carry no \
                 datapoints, got {answered:?}"
            );
        }
    }
}
