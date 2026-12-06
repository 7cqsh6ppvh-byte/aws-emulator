// SPDX-License-Identifier: CC0-1.0

//! The subscription differential as a POLLING client reads it: reads whose window ENDS at the
//! instant of the read, while the period the traffic fell in is still running.
//!
//! RULE: **an answer the edge serves for a distribution is in that distribution's own
//! `AWS/CloudFront` series — dimensioned by its `DistributionId` beside `Region=Global` — from the
//! moment it is served, so a read whose `EndTime` is the instant of the read answers from it
//! without waiting for the period it falls in to close: the DEFAULT series (`Requests`, the byte
//! counters and the class error rates) for every distribution whatever its monitoring
//! subscription says, and the ADDITIONAL series (`CacheHitRate`, `OriginLatency` and the
//! per-status-code rates) only while that distribution's own subscription carries
//! `RealtimeMetricsSubscriptionConfig$RealtimeMetricsSubscriptionStatus` `Enabled`.**
//!
//! Every sibling suite over these series reads a window that reaches PAST the instant of the read
//! — a margin into the future — so none of them can say that a client polling the series it has
//! just driven finds them: `EndTime` is "the time stamp that determines the last data point to
//! return", and a client watching live has no instant to name but the one it is reading at. A
//! client that has to wait for a period to close before an opt-in becomes observable cannot tell
//! an enabled subscription from a withheld series at all, which is the comparison every dashboard
//! and alarm over the gated series is built on; `additional_metrics_shared_minute_differential`
//! pins which MINUTE each datapoint lands in, and this suite pins that the minute still running
//! answers while it runs.
//!
//! The rows span the two things the rule generalises over: the FORM of the live read — how far
//! back of the clock it looks and the granularity it folds at, each one ending at the instant of
//! the read — crossed with the OPT-IN, a distribution carrying no monitoring subscription at all
//! beside one carrying a subscription for each value the modelled enumerated type takes
//! (`REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES`, which is where the rows' flags come from rather
//! than from a list restated here). Every distribution fronts the same bucket under the same cache
//! policy and is driven with the same requests, so the only thing that can differ between what two
//! of them report is the opt-in.
//!
//! No row states a hit, a sample count or a rate of its own: every expectation is derived from the
//! status and the `X-Cache` the edge answered each of that distribution's viewer requests with.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::ops::types::REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::service::edge_metrics;
use smithy_server_runtime::MultiServiceRouter;

// The readers, the viewer harness, the subscription call and the object-store origin the sibling
// suites already own: one definition of the `ListMetrics` filter, of the statistics a series is
// read with, of what the edge answered one viewer request with, and of the bucket a distribution
// fronts — so the suites over these series cannot drift apart.
use crate::additional_metrics_gating::{basic_statistics, listed};
use crate::additional_metrics_opt_in_boundary::subscribe;
use crate::distribution_lifecycle::{awaited_deployment, call, API_VERSION};
use crate::edge_additional_metric_reconciliation::{viewed, Outcome};
use crate::edge_additional_metrics_over_an_s3_origin::{
    created, given_origin_access_control, given_origin_bucket, mounted, ABSENT_KEY, PRESENT_KEY,
};
use crate::edge_request_metrics::{cloudwatch, dimensions, now_secs, Held, PERIOD};

/// The `RealtimeMetricsSubscriptionStatus` value that BUYS the additional series — "a flag that
/// indicates whether additional CloudWatch metrics are enabled for a given CloudFront
/// distribution". Asserted below to be one of the modelled values, so this suite cannot drive a
/// flag the model does not have.
const ENABLED: &str = "Enabled";

/// The percentile a dashboard watches a latency series at, named as `ExtendedStatistics` spells
/// one: the statistic form a client reads `OriginLatency` with, which is not one of the basic five.
const PERCENTILE: &str = "p90";

/// The message `NoSuchMonitoringSubscription` carries for a distribution carrying none: fixed
/// service text with no variable part.
const NO_SUCH_SUBSCRIPTION_MESSAGE: &str = "The monitoring subscription does not exist.";

/// How close a folded percentage has to be to the share it is a percentage of: both sides are
/// computed in floating point out of the same whole counts, so the slack only absorbs the last bit
/// of a division.
const TOLERANCE: f64 = 1e-9;

/// One minute of the clock, in seconds: the span a look-back is measured in.
const MINUTE: f64 = PERIOD as f64;

/// What one distribution reads for its monitoring subscription while its traffic is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptIn {
    /// It carries no monitoring subscription at all.
    Unsubscribed,
    /// It carries one whose `RealtimeMetricsSubscriptionStatus` reads this value.
    Subscribed(&'static str),
}

impl OptIn {
    /// Whether the additional series are bought while the opt-in reads this.
    fn publishes_additional(self) -> bool {
        self == OptIn::Subscribed(ENABLED)
    }

    /// A caller reference and a case name that say which distribution this is.
    fn slug(self) -> String {
        match self {
            OptIn::Unsubscribed => "unsubscribed".to_string(),
            OptIn::Subscribed(flag) => flag.to_ascii_lowercase(),
        }
    }
}

/// The distributions: one carrying no subscription at all, beside one carrying each value the
/// modelled enumerated type takes.
fn opt_ins() -> Vec<OptIn> {
    let mut table = vec![OptIn::Unsubscribed];
    table.extend(
        REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES
            .iter()
            .copied()
            .map(OptIn::Subscribed),
    );
    table
}

/// One form of the LIVE read a polling client makes: the span it looks back over and the
/// granularity it folds at. Its `EndTime` is not written here — it is the instant the read is
/// made, so no form of it names a future instant.
#[derive(Debug, Clone, Copy)]
struct Live {
    case: &'static str,
    /// How far back of the instant of the read the window opens.
    lookback_secs: f64,
    /// The `Period` the window is folded at, in seconds.
    period: i64,
}

/// The read forms, differing in the look-back and the granularity — the two things a client
/// polling a series chooses. Each looks back at least a whole minute, so the minute the traffic
/// was served in is inside the window whichever second of a minute this suite runs in, and each
/// ends at the instant of the read, so what it answers from has to already be there.
fn reads() -> [Live; 5] {
    [
        Live {
            case: "the minute in progress and the one before it",
            lookback_secs: 2.0 * MINUTE,
            period: PERIOD,
        },
        Live {
            case: "a quarter of an hour at one-minute granularity",
            lookback_secs: 15.0 * MINUTE,
            period: PERIOD,
        },
        Live {
            case: "that same span folded at five-minute granularity",
            lookback_secs: 15.0 * MINUTE,
            period: 5 * PERIOD,
        },
        Live {
            case: "an hour folded at hourly granularity",
            lookback_secs: 60.0 * MINUTE,
            period: 60 * PERIOD,
        },
        Live {
            case: "a look-back of a minute and a half, whose start the service rounds down",
            lookback_secs: 1.5 * MINUTE,
            period: PERIOD,
        },
    ]
}

/// One `GetMetricStatistics` read of one of a distribution's series over a LIVE window: one that
/// opens `read.lookback_secs` before the instant of the read and ENDS at that instant. Answers the
/// raw `Datapoints` list — what a client sees, emptiness included.
async fn live_datapoints(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    metric: &str,
    read: Live,
    statistics: Value,
) -> Vec<Value> {
    // The instant of the read, taken here: the window ends at it, so nothing it answers from lies
    // in a period the clock has left.
    let end = now_secs();
    let mut request = json!({
        "Namespace": edge_metrics::NAMESPACE,
        "MetricName": metric,
        "Dimensions": dimensions(id),
        "StartTime": end - read.lookback_secs,
        "EndTime": end,
        "Period": read.period,
    });
    let (member, value) = match statistics {
        Value::String(percentile) => ("ExtendedStatistics", json!([percentile])),
        other => ("Statistics", other),
    };
    request[member] = value;
    let answered = cloudwatch(router, case, "GetMetricStatistics", &request).await;
    answered["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// What a read holds across every window it answered: the observations, their sum and the units
/// they were published under — folded the way the sibling suites fold one series
/// ([`Held`]), so the answer does not depend on which period boundary the traffic straddled.
fn folded(points: &[Value]) -> Held {
    let mut held = Held::default();
    for point in points {
        held.samples += point["SampleCount"].as_f64().unwrap_or_default();
        held.sum += point["Sum"].as_f64().unwrap_or_default();
        if let Some(unit) = point["Unit"].as_str() {
            if !held.units.iter().any(|seen| seen == unit) {
                held.units.push(unit.to_string());
            }
        }
    }
    held
}

/// One viewer request every distribution is driven with, and the status the ORIGIN (or CloudFront)
/// answers it with — a check that the traffic drove what it meant to, never where an expectation
/// comes from.
struct Step {
    method: &'static str,
    key: &'static str,
    status: u16,
}

/// The traffic every distribution is driven with: a read the origin bucket answers, the same read
/// again (which the edge cache holds, so the hit rate has a hit), a read of a key the bucket does
/// not hold (answered by the ORIGIN itself), and a method the cache behaviour does not allow,
/// which CloudFront refuses itself with no origin request at all.
fn traffic() -> [Step; 4] {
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
            key: ABSENT_KEY,
            status: 404,
        },
        Step {
            method: "DELETE",
            key: PRESENT_KEY,
            status: 403,
        },
    ]
}

/// What the control plane reports the opt-in of one distribution as, which is the only difference
/// between the distributions of this suite.
async fn assert_opt_in_reads(router: &MultiServiceRouter, case: &str, id: &str, opt_in: OptIn) {
    let read = call(
        router,
        "GET",
        &format!("/{API_VERSION}/distributions/{id}/monitoring-subscription"),
        None,
        None,
    )
    .await;
    match opt_in {
        OptIn::Subscribed(flag) => {
            assert_eq!(
                read.status, 200,
                "case {case:?}: expected HTTP 200 from GetMonitoringSubscription, got {}: {}",
                read.status, read.raw
            );
            assert_eq!(
                read.root().find_text("RealtimeMetricsSubscriptionStatus"),
                Some(flag),
                "case {case:?}: expected the opt-in to read {flag:?}, got {}",
                read.raw
            );
        }
        OptIn::Unsubscribed => {
            assert_eq!(
                read.status, 404,
                "case {case:?}: a distribution carrying no subscription is refused, got {}: {}",
                read.status, read.raw
            );
            assert_eq!(
                read.error_code(),
                "NoSuchMonitoringSubscription",
                "case {case:?}: expected NoSuchMonitoringSubscription, got {}",
                read.raw
            );
            assert_eq!(
                read.root().find_text("Message"),
                Some(NO_SUCH_SUBSCRIPTION_MESSAGE),
                "case {case:?}: expected the refusal to carry {NO_SUCH_SUBSCRIPTION_MESSAGE:?}, \
                 got {}",
                read.raw
            );
        }
    }
}

/// Assert that `metric` holds NOTHING for `id` in this form of live read: no datapoint at the
/// basic statistics and none at the percentile a dashboard reads a latency at.
async fn assert_withheld(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    metric: &str,
    read: Live,
) {
    let basic = live_datapoints(router, case, id, metric, read, basic_statistics()).await;
    assert!(
        basic.is_empty(),
        "case {case:?} ({metric}): a distribution whose opt-in does not enable the additional \
         series publishes this one in no period, got {basic:?}"
    );
    let percentile = live_datapoints(
        router,
        case,
        id,
        metric,
        read,
        Value::String(PERCENTILE.to_string()),
    )
    .await;
    assert!(
        percentile.is_empty(),
        "case {case:?} ({metric}): a withheld series answers no {PERCENTILE} either, got \
         {percentile:?}"
    );
}

/// One distribution of this suite, as the client that created it knows it, beside what its edge
/// answered the traffic with.
struct Subject {
    opt_in: OptIn,
    case: String,
    id: String,
    outcomes: Vec<Outcome>,
}

#[tokio::test]
async fn a_read_that_ends_at_the_instant_of_the_read_already_answers_from_the_gated_series() {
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
    let control = given_origin_access_control(&setup, "live-poll-differential").await;

    // Every distribution is created first and then awaited, so the suite waits for the CONDITION
    // each record reaches rather than for a span of the host's clock.
    let mut subjects: Vec<Subject> = Vec::new();
    for opt_in in opt_ins() {
        let case = opt_in.slug();
        // The address is read back from the control plane below, so what the create answers with
        // is only the id this suite drives.
        let (id, _domain) = created(
            &setup,
            &case,
            &format!("live-poll-differential-{case}"),
            &control,
        )
        .await;
        subjects.push(Subject {
            opt_in,
            case,
            id,
            outcomes: Vec::new(),
        });
    }

    for subject in &mut subjects {
        let case = subject.case.clone();
        awaited_deployment(&setup, &case, &subject.id).await;
        if let OptIn::Subscribed(flag) = subject.opt_in {
            subscribe(&setup, &case, &subject.id, flag).await;
        }
        assert_opt_in_reads(&setup, &case, &subject.id, subject.opt_in).await;
    }

    // Drive the same traffic through every distribution's own published domain name, recording
    // what its edge answered each request with.
    for subject in &mut subjects {
        let case = subject.case.clone();
        let domain = published_domain(&setup, &case, &subject.id).await;
        for step in traffic() {
            let outcome = viewed(&viewers, step.method, &domain, &format!("/{}", step.key)).await;
            assert_eq!(
                outcome.status, step.status,
                "case {case:?}: expected the edge to answer {} /{} with {}, got {outcome:?}",
                step.method, step.key, step.status
            );
            subject.outcomes.push(outcome);
        }
    }

    for subject in &subjects {
        let case = subject.case.as_str();
        let outcomes = &subject.outcomes;

        // What that traffic says every series must hold, in the terms each series is defined in —
        // derived from the answers the edge reported, not from any one recorded run.
        let answers = outcomes.len() as f64;
        let client_errors = outcomes
            .iter()
            .filter(|outcome| (400..500).contains(&outcome.status))
            .count() as f64;
        let cacheable = outcomes
            .iter()
            .filter(|outcome| outcome.cacheable())
            .count() as f64;
        let hits = outcomes
            .iter()
            .filter(|outcome| outcome.served_by_cache())
            .count() as f64;
        let origin_answered = outcomes
            .iter()
            .filter(|outcome| outcome.served_by_origin())
            .count() as f64;

        // The traffic really exercised the classes the gated series measure: the object store
        // answered a read, the edge cache answered its repeat, and an answer of an error class
        // came back.
        assert!(
            hits > 0.0 && origin_answered > 0.0 && client_errors > 0.0,
            "case {case:?}: this traffic must span a cache hit, an origin answer and an error, \
             got {outcomes:?}"
        );

        for read in reads() {
            let form = format!("{case}: {}", read.case);
            let form = form.as_str();

            // The DEFAULT series answer a live read whatever the opt-in says: this is what tells
            // a client the traffic was served at all.
            let counted = folded(
                &live_datapoints(
                    &setup,
                    form,
                    &subject.id,
                    edge_metrics::REQUESTS_METRIC,
                    read,
                    basic_statistics(),
                )
                .await,
            );
            assert_eq!(
                counted.sum, answers,
                "case {form:?}: every answer the edge served is counted once ({answers}) in a \
                 read that ends at the instant of the read, got {counted:?}"
            );
            let four_xx = folded(
                &live_datapoints(
                    &setup,
                    form,
                    &subject.id,
                    edge_metrics::FOUR_XX_ERROR_RATE_METRIC,
                    read,
                    basic_statistics(),
                )
                .await,
            );
            let expected_four_xx = 100.0 * client_errors / answers;
            assert!(
                (four_xx.average() - expected_four_xx).abs() < TOLERANCE,
                "case {form:?}: the default 4xx rate is the share of this traffic answered 4xx \
                 ({expected_four_xx}), got {four_xx:?}"
            );

            // The ADDITIONAL series: nothing at all, in any form of the read, for a distribution
            // whose opt-in does not enable them.
            if !subject.opt_in.publishes_additional() {
                for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
                    assert_withheld(&setup, form, &subject.id, metric, read).await;
                }
                continue;
            }

            // `CacheHitRate`: the share of this traffic's CACHEABLE answers the edge cache
            // produced, readable while the period it was served in is still running.
            let hit_rate = folded(
                &live_datapoints(
                    &setup,
                    form,
                    &subject.id,
                    edge_metrics::CACHE_HIT_RATE_METRIC,
                    read,
                    basic_statistics(),
                )
                .await,
            );
            assert_eq!(
                hit_rate.samples, cacheable,
                "case {form:?}: the hit rate is observed by the {cacheable} cacheable answers of \
                 these {answers}, got {hit_rate:?}"
            );
            let expected_hit_rate = 100.0 * hits / cacheable;
            assert!(
                (hit_rate.average() - expected_hit_rate).abs() < TOLERANCE,
                "case {form:?}: the edge cache produced {hits} of the {cacheable} cacheable \
                 answers, so the rate is {expected_hit_rate}, got {hit_rate:?}"
            );

            // `OriginLatency`: one measured span per answer an ORIGIN produced, in milliseconds,
            // and a percentile over them — the statistic form a dashboard reads a latency at.
            let latency = folded(
                &live_datapoints(
                    &setup,
                    form,
                    &subject.id,
                    edge_metrics::ORIGIN_LATENCY_METRIC,
                    read,
                    basic_statistics(),
                )
                .await,
            );
            assert_eq!(
                latency.samples, origin_answered,
                "case {form:?}: an origin produced {origin_answered} of these {answers} answers, \
                 so that many spans are published, got {latency:?}"
            );
            assert_eq!(
                latency.units,
                vec![edge_metrics::MILLISECONDS_UNIT.to_string()],
                "case {form:?}: an origin latency is a span of time, got {latency:?}"
            );
            let percentile = live_datapoints(
                &setup,
                form,
                &subject.id,
                edge_metrics::ORIGIN_LATENCY_METRIC,
                read,
                Value::String(PERCENTILE.to_string()),
            )
            .await;
            assert!(
                !percentile.is_empty(),
                "case {form:?}: the spans the origin answers produced have a {PERCENTILE} in a \
                 read that ends at the instant of the read, got {percentile:?}"
            );
            for point in &percentile {
                let measured = point["ExtendedStatistics"][PERCENTILE].as_f64();
                assert!(
                    measured.is_some_and(|span| span >= 0.0 && span.is_finite()),
                    "case {form:?}: expected a measured {PERCENTILE} span, got {point:?}"
                );
                assert_eq!(
                    point["Unit"].as_str(),
                    Some(edge_metrics::MILLISECONDS_UNIT),
                    "case {form:?}: an origin latency is a span of time, got {point:?}"
                );
            }

            // One series per status code CloudFront reports a rate of its own for, each the share
            // of this traffic's answers that carried that status.
            for (code, metric) in edge_metrics::STATUS_ERROR_RATE_METRICS {
                let answered_with = outcomes
                    .iter()
                    .filter(|outcome| outcome.status == code)
                    .count() as f64;
                let expected = 100.0 * answered_with / answers;
                let rate = folded(
                    &live_datapoints(
                        &setup,
                        form,
                        &subject.id,
                        metric,
                        read,
                        basic_statistics(),
                    )
                    .await,
                );
                assert_eq!(
                    rate.samples, answers,
                    "case {form:?} ({metric}): every answer observes a per-status rate, got \
                     {rate:?}"
                );
                assert!(
                    (rate.average() - expected).abs() < TOLERANCE,
                    "case {form:?} ({metric}): {answered_with} of the {answers} answers carried \
                     {code}, so the rate is {expected}, got {rate:?}"
                );
            }
        }

        // What a client can LIST agrees with the gate: the default series are listed for every
        // distribution, the additional ones exactly for the one whose opt-in enables them.
        for metric in edge_metrics::DISTRIBUTION_METRICS {
            let series = listed(&setup, case, &subject.id, metric).await;
            assert_eq!(
                series.len(),
                1,
                "case {case:?} ({metric}): a default series is listed under this distribution and \
                 the Region it is reported for whatever the opt-in says, got {series:?}"
            );
        }
        for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
            let series = listed(&setup, case, &subject.id, metric).await;
            assert_eq!(
                series.len(),
                usize::from(subject.opt_in.publishes_additional()),
                "case {case:?} ({metric}): an additional series is listed exactly while the \
                 opt-in enables it, got {series:?}"
            );
        }
    }
}

/// The `DomainName` `GetDistribution` reports for `id`: the address a viewer dials, read back from
/// the control plane rather than remembered, so the traffic is driven at the name the distribution
/// publishes.
async fn published_domain(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let read = call(
        router,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}"),
        None,
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected HTTP 200 from GetDistribution, got {}: {}",
        read.status, read.raw
    );
    read.root()
        .find_text("DomainName")
        .unwrap_or_else(|| panic!("case {case:?}: the distribution reports no DomainName"))
        .to_string()
}
