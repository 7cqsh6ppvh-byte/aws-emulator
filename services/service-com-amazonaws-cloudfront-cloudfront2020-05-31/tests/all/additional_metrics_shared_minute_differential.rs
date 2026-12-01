// SPDX-License-Identifier: CC0-1.0

//! The subscription differential as a CLIENT compares it: several distributions over one origin,
//! driven with INTERLEAVED traffic inside one minute, read back minute by minute.
//!
//! RULE: **every answer an edge serves for a distribution is published into that distribution's
//! own `AWS/CloudFront` series — dimensioned by its `DistributionId` beside `Region=Global` — for
//! the MINUTE it was served in: the DEFAULT series (`Requests`, the byte counters and the class
//! error rates) for every distribution whatever its monitoring subscription reads, and the
//! ADDITIONAL series (`CacheHitRate`, `OriginLatency`, the per-status-code rates) only while that
//! distribution's own subscription carries
//! `RealtimeMetricsSubscriptionConfig$RealtimeMetricsSubscriptionStatus` `Enabled` — so
//! distributions served in the same minute each report their own traffic, in that one minute, and
//! one distribution's opt-in neither buys nor withholds anything for another.**
//!
//! The sibling suites read these series FOLDED over a window of several minutes, one distribution
//! at a time: `additional_metrics_gating` and `additional_metrics_over_a_read_only_s3_origin` pin
//! the gate itself, and `edge_additional_metrics_over_an_s3_origin` pins the gated series' values
//! against the outcomes an object-store origin produced. None of them can say that the
//! datapoints of two distributions driven TOGETHER land in one and the same minute, which is
//! what a client comparing a subscribed distribution against an unsubscribed control depends on:
//! it reads a period of 60 seconds and has to find, for ONE of those minutes, the subscribed
//! side's gated series and the control's default series at once. A client that cannot is left
//! comparing two minutes that saw different traffic, or waiting for a minute that never
//! completes.
//!
//! So the traffic here is interleaved request by request across every distribution of the table,
//! and every read is a period-60 read grouped by the instant each datapoint is stamped with. The
//! table's rows differ in the only thing the rule gates on — the opt-in: a distribution carrying
//! no monitoring subscription at all, beside one carrying a subscription for each value the
//! modelled enumerated type takes (`REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES`, which is where
//! the rows' flags come from rather than from a list restated here). Every row fronts the same
//! bucket under the same cache policy and is driven with the same requests at the same moments,
//! so the only thing that can differ between what two rows report is the opt-in.
//!
//! No row states a hit, a sample count or a rate of its own: every expectation is derived from
//! the status and the `X-Cache` the edge answered each viewer request with.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::ops::types::REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::service::edge_metrics;
use smithy_server_runtime::MultiServiceRouter;

// The readers, the viewer harness and the object-store origin the sibling suites already own: one
// definition of a `GetMetricStatistics` read, of the `ListMetrics` filter, of what the edge
// answered one viewer request with, and of the bucket a distribution fronts — so the suites over
// these series cannot drift apart.
use crate::additional_metrics_gating::{basic_statistics, datapoints, listed};
use crate::additional_metrics_opt_in_boundary::subscribe;
use crate::distribution_lifecycle::awaited_deployment;
use crate::edge_additional_metric_reconciliation::{
    viewed, Outcome, CACHE_ERROR, CACHE_HIT, CACHE_MISS,
};
use crate::edge_additional_metrics_over_an_s3_origin::{
    created, given_origin_access_control, given_origin_bucket, mounted, ABSENT_KEY, PRESENT_KEY,
};
use crate::edge_request_metrics::{now_secs, PERIOD};

/// The `RealtimeMetricsSubscriptionStatus` value that BUYS the additional series — "a flag that
/// indicates whether additional CloudWatch metrics are enabled for a given CloudFront
/// distribution". Asserted below to be one of the modelled values, so this suite cannot drive a
/// flag the model does not have.
const ENABLED: &str = "Enabled";

/// The percentile a dashboard watches a latency series at, named as `ExtendedStatistics` spells
/// one: the statistic form the differential reads `OriginLatency` with, which is not one of the
/// basic five.
const PERCENTILE: &str = "p90";

/// The status whose own rate the differential reads of the subscribed distribution, and which
/// CloudFront answers a method the cache behaviour does not allow with.
const REFUSED_STATUS: u16 = 403;

/// How close a folded percentage has to be to the share it is a percentage of: both sides are
/// computed in floating point out of the same whole counts, so the slack only absorbs the last
/// bit of a division.
const TOLERANCE: f64 = 1e-9;

/// What one row's distribution reads for its monitoring subscription while the interleaved
/// traffic is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptIn {
    /// The distribution carries no monitoring subscription at all.
    Unsubscribed,
    /// It carries one whose `RealtimeMetricsSubscriptionStatus` reads this value.
    Subscribed(&'static str),
}

impl OptIn {
    /// Whether the additional series are bought while the opt-in reads this.
    fn publishes_additional(self) -> bool {
        self == OptIn::Subscribed(ENABLED)
    }

    /// A caller reference and a case name that say which row this is.
    fn slug(self) -> String {
        match self {
            OptIn::Unsubscribed => "unsubscribed".to_string(),
            OptIn::Subscribed(flag) => flag.to_ascii_lowercase(),
        }
    }
}

/// The rows: no subscription at all, beside one carrying each value the modelled enumerated type
/// takes.
fn rows() -> Vec<OptIn> {
    let mut table = vec![OptIn::Unsubscribed];
    table.extend(
        REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES
            .iter()
            .copied()
            .map(OptIn::Subscribed),
    );
    table
}

/// One row's distribution, as the client that created it knows it.
#[derive(Debug)]
struct Subject {
    opt_in: OptIn,
    case: String,
    id: String,
    domain: String,
}

/// One viewer request every row is driven with, and the status the ORIGIN (or CloudFront) answers
/// it with — a check that the burst drove the traffic it meant to, never where an expectation
/// comes from.
struct Step {
    method: &'static str,
    key: &'static str,
    status: u16,
}

/// The burst every row's distribution is driven with: a read the origin bucket answers, three
/// repeats of it (which the edge cache holds, so the hit rate has hits), two reads of a key the
/// bucket does not hold (answered by the ORIGIN itself), and a method the cache behaviour does not
/// allow, which CloudFront refuses itself with no origin request at all.
fn burst() -> [Step; 7] {
    [
        Step {
            method: "GET",
            key: PRESENT_KEY,
            status: 200,
        },
        Step {
            method: "GET",
            key: PRESENT_KEY,
            status: 200,
        },
        Step {
            method: "GET",
            key: PRESENT_KEY,
            status: 200,
        },
        Step {
            method: "GET",
            key: PRESENT_KEY,
            status: 200,
        },
        Step {
            method: "GET",
            key: ABSENT_KEY,
            status: 404,
        },
        Step {
            method: "GET",
            key: ABSENT_KEY,
            status: 404,
        },
        Step {
            method: "DELETE",
            key: PRESENT_KEY,
            status: REFUSED_STATUS,
        },
    ]
}

/// The series whose rate is the share of a distribution's answers that carried `status`, named by
/// the status rather than by a string written here ([`edge_metrics::STATUS_ERROR_RATE_METRICS`]).
fn status_rate_metric(status: u16) -> &'static str {
    edge_metrics::STATUS_ERROR_RATE_METRICS
        .iter()
        .find(|(code, _)| *code == status)
        .map(|(_, metric)| *metric)
        .unwrap_or_else(|| panic!("{status} is a status CloudFront reports a rate of its own for"))
}

/// What one period-60 read of one series answered, grouped by the MINUTE each datapoint is
/// stamped with: "the time stamp used for the data point" (`Datapoint$Timestamp`), which for a
/// read at this period is the start of the minute the datapoint folds.
///
/// A read at a period of 60 seconds is answered on the minute grid — "start time less than 15
/// days ago - round down to the nearest whole minute" (`GetMetricStatisticsInput$StartTime`), and
/// the windows run in whole periods from there — so each stamp is a whole number of minutes, and
/// a series carrying one unit folds into at most one datapoint per minute.
async fn by_minute(
    router: &MultiServiceRouter,
    case: &str,
    metric: &str,
    id: &str,
    at: f64,
    statistics: Value,
) -> BTreeMap<i64, Value> {
    let answered = datapoints(router, case, id, metric, at, statistics).await;
    let mut held: BTreeMap<i64, Value> = BTreeMap::new();
    for point in answered {
        let stamp = point["Timestamp"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?} ({metric}): every datapoint carries its instant, got {point:?}")
        });
        let period = PERIOD as f64;
        assert!(
            (stamp / period).fract() == 0.0,
            "case {case:?} ({metric}): a period-{PERIOD} read is answered on the minute grid, got \
             a datapoint stamped {stamp}"
        );
        let minute = (stamp / period) as i64;
        let previous = held.insert(minute, point.clone());
        assert!(
            previous.is_none(),
            "case {case:?} ({metric}): a series carrying one unit folds into one datapoint per \
             minute, got {previous:?} and {point:?} for minute {minute}"
        );
    }
    held
}

/// The minutes a read holds a datapoint for.
fn minutes(held: &BTreeMap<i64, Value>) -> BTreeSet<i64> {
    held.keys().copied().collect()
}

/// One statistic of a read, folded across every minute it answered: the sum of that member over
/// the read's datapoints. The traffic's own instants decide which minutes it fell in, so what a
/// row can compare against the requests it drove is the fold, not any one minute.
fn folded(held: &BTreeMap<i64, Value>, member: &str) -> f64 {
    held.values()
        .map(|point| point[member].as_f64().unwrap_or_default())
        .sum()
}

/// The average over every observation a read answered, which is the statistic a rate is read
/// with: the observations' sum over their count, folded across the read's minutes.
fn folded_average(held: &BTreeMap<i64, Value>) -> f64 {
    let samples = folded(held, "SampleCount");
    if samples == 0.0 {
        return f64::NAN;
    }
    folded(held, "Sum") / samples
}

/// Assert that `metric` holds NOTHING for `id`: no datapoint at the basic statistics, none at the
/// percentile a dashboard reads a latency at, and no series listed at all.
async fn assert_withheld(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    metric: &str,
    at: f64,
) {
    let basic = datapoints(router, case, id, metric, at, basic_statistics()).await;
    assert!(
        basic.is_empty(),
        "case {case:?} ({metric}): a distribution whose opt-in does not enable the additional \
         series publishes this one in no minute, got {basic:?}"
    );
    let percentile = datapoints(
        router,
        case,
        id,
        metric,
        at,
        Value::String(PERCENTILE.to_string()),
    )
    .await;
    assert!(
        percentile.is_empty(),
        "case {case:?} ({metric}): a withheld series answers no {PERCENTILE} either, got \
         {percentile:?}"
    );
    let series = listed(router, case, id, metric).await;
    assert!(
        series.is_empty(),
        "case {case:?} ({metric}): a series nothing published is listed nowhere, got {series:?}"
    );
}

#[tokio::test]
async fn interleaved_traffic_fills_each_distribution_s_own_series_for_the_minute_it_served_it_in() {
    // The flag this suite calls the buying one is a value of the modelled enumerated type.
    assert!(
        REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES.contains(&ENABLED),
        "expected {ENABLED:?} to be one of the modelled values, which are {:?}",
        REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES
    );

    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let setup = mounted(&engine, false);
    let viewers = mounted(&engine, true);

    given_origin_bucket(&setup).await;
    let control = given_origin_access_control(&setup, "shared-minute-differential").await;

    // Every row's distribution is created first and then awaited, so the suite waits for the
    // CONDITION each record reaches rather than for a span of the host's clock.
    let mut subjects: Vec<Subject> = Vec::new();
    for opt_in in rows() {
        let case = opt_in.slug();
        let (id, domain) = created(
            &setup,
            &case,
            &format!("shared-minute-differential-{case}"),
            &control,
        )
        .await;
        subjects.push(Subject {
            opt_in,
            case,
            id,
            domain,
        });
    }
    for subject in &subjects {
        awaited_deployment(&setup, &subject.case, &subject.id).await;
        if let OptIn::Subscribed(flag) = subject.opt_in {
            subscribe(&setup, &subject.case, &subject.id, flag).await;
        }
    }

    // ONE burst, INTERLEAVED: every distribution is driven with the same request at the same
    // point of the burst, so no row can be served in a minute another row was not.
    let at = now_secs();
    let mut served: Vec<Vec<Outcome>> = subjects.iter().map(|_| Vec::new()).collect();
    for (index, step) in burst().iter().enumerate() {
        for (subject, outcomes) in subjects.iter().zip(served.iter_mut()) {
            let case = &subject.case;
            let outcome = viewed(
                &viewers,
                step.method,
                &subject.domain,
                &format!("/{}", step.key),
            )
            .await;
            assert_eq!(
                outcome.status, step.status,
                "case {case:?} (request {index}): expected the edge to answer {} /{} with {}, got \
                 {outcome:?}",
                step.method, step.key, step.status
            );
            assert!(
                [CACHE_HIT, CACHE_MISS, CACHE_ERROR].contains(&outcome.x_cache.as_str()),
                "case {case:?} (request {index}): every answer reports who produced it, got \
                 {outcome:?}"
            );
            outcomes.push(outcome);
        }
    }

    // The minutes in which the barrier's own series hold a datapoint, filled as each row is
    // checked: the subscribed row's gated series, and every control row's default ones.
    let mut barrier: Vec<(String, BTreeSet<i64>)> = Vec::new();

    for (subject, outcomes) in subjects.iter().zip(served.iter()) {
        let case = subject.case.as_str();
        let id = subject.id.as_str();

        // What the recorded answers say this row's series must hold.
        let answers = outcomes.len() as f64;
        let cacheable = outcomes.iter().filter(|o| o.cacheable()).count() as f64;
        let hits = outcomes
            .iter()
            .filter(|o| o.cacheable() && o.served_by_cache())
            .count() as f64;
        let origin_answered = outcomes.iter().filter(|o| o.served_by_origin()).count() as f64;
        let client_errors = outcomes
            .iter()
            .filter(|o| (400..500).contains(&o.status))
            .count() as f64;
        let refused = outcomes
            .iter()
            .filter(|o| o.status == REFUSED_STATUS)
            .count() as f64;

        // The burst really exercised the classes the gated series measure: the object store
        // answered a read, the edge cache answered a repeat, and an error class was answered too.
        assert!(
            hits > 0.0 && origin_answered > 0.0 && client_errors > 0.0 && refused > 0.0,
            "case {case:?}: this burst must span a cache hit, an origin answer and a refusal, got \
             {outcomes:?}"
        );

        // The DEFAULT series: published for every row whatever its opt-in reads, observed by every
        // answer — so each of them holds a datapoint in exactly the minutes the counter does.
        let counted = by_minute(
            &setup,
            case,
            edge_metrics::REQUESTS_METRIC,
            id,
            at,
            basic_statistics(),
        )
        .await;
        let traffic_minutes = minutes(&counted);
        assert!(
            !traffic_minutes.is_empty(),
            "case {case:?}: a distribution that served traffic counts it in some minute, got \
             {counted:?}"
        );
        assert_eq!(
            folded(&counted, "Sum"),
            answers,
            "case {case:?}: every answer the edge served is counted once ({answers}), got \
             {counted:?}"
        );
        for minute in &traffic_minutes {
            let sum = counted[minute]["Sum"].as_f64().unwrap_or_default();
            assert!(
                sum > 0.0,
                "case {case:?}: a minute this distribution has a counter datapoint for is one it \
                 served requests in, got {sum} for minute {minute}"
            );
        }
        for metric in edge_metrics::DISTRIBUTION_METRICS {
            let held = by_minute(&setup, case, metric, id, at, basic_statistics()).await;
            assert_eq!(
                minutes(&held),
                traffic_minutes,
                "case {case:?} ({metric}): a default series is observed by every answer, so it \
                 holds a datapoint in each minute this distribution served one, got {held:?}"
            );
            assert_eq!(
                folded(&held, "SampleCount"),
                answers,
                "case {case:?} ({metric}): expected one observation per answer ({answers}), got \
                 {held:?}"
            );
            let series = listed(&setup, case, id, metric).await;
            assert_eq!(
                series.len(),
                1,
                "case {case:?} ({metric}): a default series is listed whatever the opt-in says, \
                 got {series:?}"
            );
        }
        let four_xx = by_minute(
            &setup,
            case,
            edge_metrics::FOUR_XX_ERROR_RATE_METRIC,
            id,
            at,
            basic_statistics(),
        )
        .await;
        let expected_four_xx = 100.0 * client_errors / answers;
        assert!(
            (folded_average(&four_xx) - expected_four_xx).abs() < TOLERANCE,
            "case {case:?}: the default 4xx rate is the share of this row's answers of that class \
             ({expected_four_xx}), got {four_xx:?}"
        );

        // The ADDITIONAL series: nothing at all for a row whose opt-in does not buy them, however
        // many of its siblings bought them.
        if !subject.opt_in.publishes_additional() {
            for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
                assert_withheld(&setup, case, id, metric, at).await;
            }
            // What this control contributes to the differential: its default series, which is
            // what tells a client the control served the traffic at all.
            barrier.push((
                format!("{case}: {}", edge_metrics::REQUESTS_METRIC),
                traffic_minutes.clone(),
            ));
            barrier.push((
                format!("{case}: {}", edge_metrics::FOUR_XX_ERROR_RATE_METRIC),
                minutes(&four_xx),
            ));
            continue;
        }

        // Every gated series the opt-in bought holds datapoints, and holds them only in minutes
        // this distribution served traffic in: a series is a measure of the answers of its own
        // distribution.
        for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
            let held = by_minute(&setup, case, metric, id, at, basic_statistics()).await;
            assert!(
                !held.is_empty(),
                "case {case:?} ({metric}): an enabled opt-in publishes this series for the traffic \
                 it served, got {held:?}"
            );
            assert!(
                minutes(&held).is_subset(&traffic_minutes),
                "case {case:?} ({metric}): a gated series holds a datapoint only in a minute this \
                 distribution served an answer in ({traffic_minutes:?}), got {held:?}"
            );
            let series = listed(&setup, case, id, metric).await;
            assert_eq!(
                series.len(),
                1,
                "case {case:?} ({metric}): a published series is listed once, got {series:?}"
            );
        }

        // `CacheHitRate`: the share of this row's CACHEABLE answers the edge cache produced.
        let hit_rate = by_minute(
            &setup,
            case,
            edge_metrics::CACHE_HIT_RATE_METRIC,
            id,
            at,
            basic_statistics(),
        )
        .await;
        assert_eq!(
            folded(&hit_rate, "SampleCount"),
            cacheable,
            "case {case:?}: the hit rate is observed by the {cacheable} cacheable answers of these \
             {answers}, got {hit_rate:?}"
        );
        let expected_hit_rate = 100.0 * hits / cacheable;
        assert!(
            (folded_average(&hit_rate) - expected_hit_rate).abs() < TOLERANCE,
            "case {case:?}: the edge cache produced {hits} of the {cacheable} cacheable answers, \
             so the rate is {expected_hit_rate}, got {hit_rate:?}"
        );

        // The per-status rate the differential reads: the share of ALL this row's answers that
        // carried that one status.
        let status_metric = status_rate_metric(REFUSED_STATUS);
        let status_rate =
            by_minute(&setup, case, status_metric, id, at, basic_statistics()).await;
        let expected_status_rate = 100.0 * refused / answers;
        assert!(
            (folded_average(&status_rate) - expected_status_rate).abs() < TOLERANCE,
            "case {case:?} ({status_metric}): {refused} of the {answers} answers carried \
             {REFUSED_STATUS}, so the rate is {expected_status_rate}, got {status_rate:?}"
        );

        // `OriginLatency`, read at the percentile a dashboard watches it at: one measured span per
        // answer an ORIGIN produced, published in milliseconds.
        let latency = by_minute(
            &setup,
            case,
            edge_metrics::ORIGIN_LATENCY_METRIC,
            id,
            at,
            basic_statistics(),
        )
        .await;
        assert_eq!(
            folded(&latency, "SampleCount"),
            origin_answered,
            "case {case:?}: an origin produced {origin_answered} of these {answers} answers, so \
             that many spans are published, got {latency:?}"
        );
        let percentile = by_minute(
            &setup,
            case,
            edge_metrics::ORIGIN_LATENCY_METRIC,
            id,
            at,
            Value::String(PERCENTILE.to_string()),
        )
        .await;
        assert_eq!(
            minutes(&percentile),
            minutes(&latency),
            "case {case:?}: the minutes a latency series answers a {PERCENTILE} for are the ones \
             it holds spans for, got {percentile:?} against {latency:?}"
        );
        for (minute, point) in &percentile {
            let measured = point["ExtendedStatistics"][PERCENTILE].as_f64();
            assert!(
                measured.is_some_and(|span| span >= 0.0 && span.is_finite()),
                "case {case:?}: expected a measured {PERCENTILE} span for minute {minute}, got \
                 {point:?}"
            );
            assert_eq!(
                point["Unit"].as_str(),
                Some(edge_metrics::MILLISECONDS_UNIT),
                "case {case:?}: an origin latency is a span of time, got {point:?}"
            );
        }

        // What the subscribed side contributes to the differential: the gated series a client
        // compares a control against.
        barrier.push((
            format!("{case}: {}", edge_metrics::CACHE_HIT_RATE_METRIC),
            minutes(&hit_rate),
        ));
        barrier.push((format!("{case}: {status_metric}"), minutes(&status_rate)));
        barrier.push((
            format!("{case}: {} {PERCENTILE}", edge_metrics::ORIGIN_LATENCY_METRIC),
            minutes(&percentile),
        ));
    }

    // THE DIFFERENTIAL: the traffic was served to every row inside the same burst, so a client
    // comparing them finds ONE minute whose datapoints it can read together — the subscribed
    // row's gated series beside every control's default ones. Without such a minute a client is
    // left comparing minutes that saw different traffic.
    let shared: BTreeSet<i64> = barrier
        .iter()
        .map(|(_, minutes)| minutes.clone())
        .reduce(|left, right| left.intersection(&right).copied().collect())
        .unwrap_or_default();
    assert!(
        !shared.is_empty(),
        "case {:?}: interleaved traffic must leave one minute whose datapoints a client can read \
         together, got {barrier:?}",
        "the subscription differential"
    );

    // And in that shared minute the gate still holds: the controls' gated series are absent
    // there as everywhere, which is the claim the differential exists to make.
    for subject in subjects.iter().filter(|s| !s.opt_in.publishes_additional()) {
        for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
            let held = by_minute(
                &setup,
                &subject.case,
                metric,
                &subject.id,
                at,
                basic_statistics(),
            )
            .await;
            assert!(
                minutes(&held).is_disjoint(&shared),
                "case {:?} ({metric}): the shared minute {shared:?} holds nothing of a control's \
                 gated series, got {held:?}",
                subject.case
            );
        }
    }
}
