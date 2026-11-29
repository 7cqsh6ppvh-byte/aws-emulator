// SPDX-License-Identifier: CC0-1.0

//! WHEN the additional `AWS/CloudFront` series are published: the gate followed over the
//! LIFETIME of one distribution's monitoring subscription, rather than over a flag set once
//! before any traffic was served.
//!
//! RULE: **the additional per-distribution series a monitoring subscription buys — the cache
//! hit rate, the origin latency and the per-status-code error rates — are published for a
//! viewer request exactly when, at the moment that request is served, the distribution it was
//! addressed to carries a monitoring subscription whose
//! `RealtimeMetricsSubscriptionConfig$RealtimeMetricsSubscriptionStatus` reads `Enabled`; so
//! associating one makes later traffic fill them, releasing one or replacing it with a
//! subscription that does not enable them makes later traffic fill none of them, and neither
//! transition touches what earlier traffic already published — while the DEFAULT series the
//! same traffic fills are published for every distribution throughout, whatever its
//! subscription says at any point.**
//!
//! The sibling suites hold the opt-in CONSTANT: `additional_metrics_gating`,
//! `additional_metrics_gating_over_an_s3_origin`, `edge_additional_metrics` and
//! `dialled_edge_address_metrics` each set a distribution's subscription once, before driving
//! any traffic, and then compare distributions — so each of them pins the gate's VALUE for a
//! fixed flag and none of them can say when the flag is read. A client that buys the
//! subscription for a running distribution, or releases it to stop paying for it, depends on
//! that: the series have to start filling from the traffic served after the create and stop
//! filling from the traffic served after the release, or the opt-in is not a boundary a client
//! can move.
//!
//! The rows span the ORDERINGS that gate generalises over — the dimension the sibling suites
//! hold fixed — as sequences of opt-in states one distribution passes through, each state
//! driven with the same traffic: bought then released then bought again, bought then replaced
//! by a subscription that does not enable them then bought again, withheld before it was ever
//! bought, and not enabled before it was enabled and then not enabled again. The values the
//! states are spelled with come from the model's own enumerated type
//! (`REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES`), which is asserted below to hold them.
//!
//! No row states a datapoint count of its own: each phase is checked against what the SAME
//! series held one phase earlier, so what is asserted is the transition rather than any one
//! run's numbers.

use std::collections::BTreeMap;

use serde_json::json;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::ops::types::REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::service::edge_metrics;
use smithy_server_runtime::MultiServiceRouter;

// The create, the subscription call, the release, the viewer, the readers and the emulator the
// sibling suites already own: one definition of each, so the suites over these series cannot
// drift apart.
use crate::additional_metrics_gating::listed;
use crate::distribution_lifecycle::{awaited_deployment, call, API_VERSION};
use crate::edge_additional_metrics::{created, subscribe};
use crate::edge_request_metrics::{
    cloudwatch, dimensions, emulator, now_secs, view, Held, PERIOD,
};
use crate::monitoring_subscription::delete_subscription;

/// The `RealtimeMetricsSubscriptionStatus` value that BUYS the additional series — "a flag that
/// indicates whether additional CloudWatch metrics are enabled for a given CloudFront
/// distribution" — as the enumerated type spells it.
const ENABLED: &str = "Enabled";

/// The other value that type takes: a subscription a distribution carries which enables none of
/// the additional series.
const DISABLED: &str = "Disabled";

/// How far beyond the span a phase's traffic was served in a cumulative read reaches, in
/// seconds. A phase asks what a series holds for EVERY request served so far, so the read has
/// to cover all of them however many minute boundaries the suite's traffic straddled on this
/// host — generous, because what a phase asserts is the transition and never how fast the host
/// ran.
const READ_MARGIN_SECS: f64 = 3600.0;

/// One viewer request a phase drives, and the status the edge is expected to answer it with.
struct Driven {
    case: &'static str,
    method: &'static str,
    /// The viewer path, which a phase fills in: a phase reads an object this emulator's own
    /// control plane answers, and one it answers with its own not-found.
    path: String,
    status: u16,
}

/// The traffic every phase drives, spanning what the gated series measure: a read an origin
/// answers, the same read again, a read of an object no origin holds — addressed to a path of
/// this phase's own, so an ORIGIN answers it rather than an error the edge cached in an earlier
/// phase — and a method the cache behaviour does not allow, which CloudFront refuses itself.
fn driven(phase: usize) -> [Driven; 4] {
    let present = "/2020-05-31/distribution".to_string();
    // The origin's own API: an id it holds no distribution for is answered with its not-found.
    let absent = format!("/2020-05-31/distribution/E0NOSUCHDIST{phase:03}");
    [
        Driven {
            case: "a read an origin answers",
            method: "GET",
            path: present.clone(),
            status: 200,
        },
        Driven {
            case: "the same read again",
            method: "GET",
            path: present,
            status: 200,
        },
        Driven {
            case: "a read of an object no origin holds",
            method: "GET",
            path: absent,
            status: 404,
        },
        Driven {
            case: "a method the cache behaviour does not allow",
            method: "DELETE",
            path: "/2020-05-31/distribution".to_string(),
            status: 403,
        },
    ]
}

/// What one of a distribution's series holds for EVERY request served since `since`, folded
/// across every minute the traffic fell in.
///
/// The fold is [`crate::edge_request_metrics::held`]'s, read over a span of this suite's own
/// choosing instead of the one minute either side a single burst needs: a phase compares what a
/// series holds now against what it held one phase earlier, so both reads have to cover all the
/// traffic served up to them.
async fn cumulative(
    router: &MultiServiceRouter,
    case: &str,
    distribution_id: &str,
    metric: &str,
    since: f64,
) -> Held {
    let answered = cloudwatch(
        router,
        case,
        "GetMetricStatistics",
        &json!({
            "Namespace": edge_metrics::NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions(distribution_id),
            "StartTime": since - READ_MARGIN_SECS,
            "EndTime": now_secs() + READ_MARGIN_SECS,
            "Period": PERIOD,
            "Statistics": ["SampleCount", "Sum", "Average"],
        }),
    )
    .await;
    let mut folded = Held::default();
    for datapoint in answered["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        folded.samples += datapoint["SampleCount"].as_f64().unwrap_or_default();
        folded.sum += datapoint["Sum"].as_f64().unwrap_or_default();
        if let Some(unit) = datapoint["Unit"].as_str() {
            if !folded.units.iter().any(|held| held == unit) {
                folded.units.push(unit.to_string());
            }
        }
    }
    folded
}

/// What a distribution's monitoring subscription reads while a phase's traffic is served:
/// `None` for one carrying none at all, `Some(flag)` for one carrying a subscription whose
/// status reads `flag`.
type OptIn = Option<&'static str>;

/// Move the distribution `id` to the opt-in `target`, from the opt-in `current` it carries now,
/// through the operations the monitoring-subscription sub-resource has: a subscription is
/// released before another is associated, because a distribution carries at most one.
async fn move_opt_in(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    current: OptIn,
    target: OptIn,
) {
    if current.is_some() {
        let released = delete_subscription(router, id).await;
        assert_eq!(
            released.status, 200,
            "case {case:?}: expected HTTP 200 from DeleteMonitoringSubscription, got {}: {}",
            released.status, released.raw
        );
    }
    if let Some(flag) = target {
        subscribe(router, case, id, Some(flag)).await;
    }
}

/// Assert through `GetMonitoringSubscription` that `id`'s opt-in reads `expected` — the state
/// the phase's traffic is then served under.
async fn assert_opt_in_reads(router: &MultiServiceRouter, case: &str, id: &str, expected: OptIn) {
    let read = call(
        router,
        "GET",
        &format!("/{API_VERSION}/distributions/{id}/monitoring-subscription"),
        None,
        None,
    )
    .await;
    match expected {
        Some(flag) => {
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
        None => {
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
        }
    }
}

/// One row: the opt-in states one distribution passes through, in order.
struct Row {
    case: &'static str,
    phases: Vec<OptIn>,
}

/// The rows: the orderings the gate generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "bought, released, bought again",
            phases: vec![Some(ENABLED), None, Some(ENABLED)],
        },
        Row {
            case: "bought, replaced by one that enables nothing, bought again",
            phases: vec![Some(ENABLED), Some(DISABLED), Some(ENABLED)],
        },
        Row {
            case: "withheld before it was ever bought",
            phases: vec![None, Some(ENABLED)],
        },
        Row {
            case: "not enabled, then enabled, then not enabled again",
            phases: vec![Some(DISABLED), Some(ENABLED), Some(DISABLED)],
        },
    ]
}

#[tokio::test]
async fn the_additional_series_are_published_for_the_traffic_served_while_the_opt_in_is_enabled() {
    // Both values the rows are spelled with are values of the modelled enumerated type, so no
    // row can drive a flag the model does not have.
    for flag in [ENABLED, DISABLED] {
        assert!(
            REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES.contains(&flag),
            "expected {flag:?} to be one of the modelled values, which are {:?}",
            REALTIME_METRICS_SUBSCRIPTION_STATUS_VALUES
        );
    }

    let router = emulator();
    let table = rows();

    // Every row's distribution is created first and then awaited, so the propagation the clock
    // owes them is waited out once for all of them, by looking for the CONDITION each record
    // reaches rather than for a span of the host's clock.
    let mut subjects: Vec<(String, String)> = Vec::new();
    for (index, _) in table.iter().enumerate() {
        subjects.push(created(&router, &format!("subscription-lifecycle-{index}")).await);
    }
    for (row, (id, _)) in table.iter().zip(subjects.iter()) {
        awaited_deployment(&router, row.case, id).await;
    }

    for (row, (id, domain)) in table.iter().zip(subjects.iter()) {
        // The instant this row's first request is served at: every read below covers from here
        // to now, so each one answers for all of the row's traffic so far.
        let since = now_secs();
        let mut current: OptIn = None;
        // How many viewer requests this row has driven, which the default counter counts, and
        // what each ADDITIONAL series held at the end of the previous phase.
        let mut served = 0.0_f64;
        let mut previously: BTreeMap<&str, f64> = edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS
            .iter()
            .map(|metric| (*metric, 0.0))
            .collect();

        for (phase, target) in row.phases.iter().enumerate() {
            let case = format!("{} ({target:?}, phase {phase})", row.case);
            let case = case.as_str();
            move_opt_in(&router, case, id, current, *target).await;
            current = *target;
            assert_opt_in_reads(&router, case, id, current).await;

            // The traffic, addressed to the name the distribution published, served while the
            // opt-in reads what this phase put it at.
            for request in driven(phase) {
                let (status, _bytes) = view(&router, request.method, domain, &request.path).await;
                assert_eq!(
                    status, request.status,
                    "case {case:?} ({}): expected the edge to answer {} {} with {}, got {status}",
                    request.case, request.method, request.path, request.status
                );
                served += 1.0;
            }

            // The DEFAULT series are filled by every request this distribution served, in every
            // phase, whatever its opt-in read while that request was served.
            let counted = cumulative(
                &router,
                case,
                id,
                edge_metrics::REQUESTS_METRIC,
                since,
            )
            .await;
            assert_eq!(
                counted.sum, served,
                "case {case:?}: every answer this distribution served is counted once \
                 ({served} so far), got {counted:?}"
            );
            for metric in edge_metrics::DISTRIBUTION_METRICS {
                let series = listed(&router, case, id, metric).await;
                assert_eq!(
                    series.len(),
                    1,
                    "case {case:?} ({metric}): a default series is listed whatever the opt-in \
                     says, got {series:?}"
                );
            }

            // The ADDITIONAL series: this phase's traffic observed each of them if and only if
            // the opt-in enabled them while it was served, and what the EARLIER phases
            // published is still there either way.
            let enabled = *target == Some(ENABLED);
            for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
                let holding = cumulative(&router, case, id, metric, since).await;
                let before = previously[metric];
                if enabled {
                    assert!(
                        holding.samples > before,
                        "case {case:?} ({metric}): traffic served while the opt-in enables the \
                         additional series observes this one, so it must hold more than the \
                         {before} it held before this phase, got {holding:?}"
                    );
                } else {
                    assert_eq!(
                        holding.samples, before,
                        "case {case:?} ({metric}): traffic served while the opt-in does not \
                         enable the additional series observes none of them, so this one must \
                         still hold exactly the {before} it held before this phase, got \
                         {holding:?}"
                    );
                }
                // What a client can LIST agrees with what it can read, phase by phase: a series
                // an earlier phase filled stays listed after the opt-in is released, and one
                // nothing has filled yet is listed nowhere.
                let series = listed(&router, case, id, metric).await;
                assert_eq!(
                    series.is_empty(),
                    holding.samples == 0.0,
                    "case {case:?} ({metric}): what a client lists must agree with what it can \
                     read, got listed {series:?} holding {holding:?}"
                );
                previously.insert(metric, holding.samples);
            }
        }
    }
}
