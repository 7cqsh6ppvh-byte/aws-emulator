// SPDX-License-Identifier: CC0-1.0

//! The `AWS/CloudFront` series one distribution's traffic fills, driven through EVERY addressing
//! a viewer reaches that one edge by — CloudFront, the object store its private origin lives in
//! and CloudWatch over the whole mounted service set.
//!
//! RULE: **a distribution that reports itself `Deployed` ANSWERS viewer requests at the very
//! address it publishes as `Distribution$DomainName`, and the `AWS/CloudFront` series a
//! distribution's traffic fills — dimensioned `DistributionId` beside `Region=Global` — are
//! decided by the ANSWERS its edge served and by its own monitoring subscription, never by how
//! the viewer addressed that edge: `Requests` counts every answer for every distribution, and
//! the additional series (`CacheHitRate`, `OriginLatency` and the per-status-code error rates)
//! are published exactly while that distribution's `RealtimeMetricsSubscriptionStatus` reads
//! `Enabled` — so identical traffic through two different addressings of one edge fills the
//! series identically, and a distribution carrying no subscription has no datapoint of an
//! additional series at all.**
//!
//! Only a suite over the mounted service set can state that: the edge's per-request outcome
//! recording publishes into the CloudWatch store (a metric has one home) and fetches the origin
//! out of the object store, while the opt-in that gates half of those series is a CloudFront
//! control-plane call. A client that was handed a domain name has exactly one thing to do with
//! it — open a connection to it — so an address that announces itself and then answers nothing
//! leaves every series permanently empty, and a client that reaches this emulator at its own
//! endpoint instead (carrying in the path what it cannot carry in the host) must be metered into
//! the same series rather than into none.
//!
//! The rows span what the rule generalises over: the ADDRESSING one edge is reached by — the
//! published name DIALLED over a socket on the encrypted half of its address, that same
//! published name stated as the `Host` of a request placed in process, and the reserved
//! data-plane path naming the distribution beneath this service's own host — times whether the
//! distribution's opt-in is on. Every expected value is DERIVED from what the answers carried
//! (their status and the `X-Cache` naming who produced each), so no row states a count or a rate
//! of its own, and the rows are finally held to AGREEING: identical traffic through different
//! addressings leaves the same series holding the same thing.
//!
//! The neighbouring arms of the rule are pinned beside this one rather than restated here:
//! `all/cloudfront_dialled_edge_scheme_publishes_its_series` drives the two SCHEMES of the
//! dialled address (and owns the dial, the opt-in call and the series readers this suite reads),
//! `all/cloudfront_subscribed_minute_of_additional_metrics` reconciles ONE minute-aligned period
//! of these series, and
//! `services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/tests/all/published_domain_name_viewer_traffic.rs`
//! holds the same three addressings to being one edge over one cache.
//!
//! Every viewer request is answered by a router with request authentication ON, which is what
//! makes the origin half real: a viewer presents no credential, so the only thing that can make
//! the object store answer the origin fetch is the signature the edge puts on it for the
//! CloudFront service principal. The setup calls go through a second router over the SAME engine
//! with authentication off, so each carries a credential scope without a computed signature.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::service::edge_metrics;

use crate::cloudfront_dialled_edge_address_over_a_private_s3_origin::is_dialable;
use crate::cloudfront_dialled_edge_scheme_publishes_its_series::{
    datapoints, dial, driven, held, listed, source_arn_condition, subscribe, Served, Tally,
    CACHING_OPTIMIZED, PRESENT_BODY, PRESENT_KEY, TOLERANCE,
};
use crate::cloudfront_edge_metrics_drive_the_alarm_chain::{emulator, now_secs};
use crate::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, create_bucket, create_distribution, create_origin_access_control,
    edge_listener_authority, is_published_edge_address, policy, put_bucket_policy, put_object,
    view, Answer, CLOUDFRONT_HOST, CLOUDFRONT_PRINCIPAL, EDGE_PATH_PREFIX,
};

/// The one private bucket every row's distribution fronts: what differs between rows is the
/// addressing the viewer used and the opt-in, never the origin.
///
/// The object it holds, the key it does not hold and the traffic each row places at its edge are
/// the shared ones ([`PRESENT_KEY`], [`driven`]), so this suite and the sibling it reads them
/// from cannot drift in what a minute of that traffic contains.
const ORIGIN_BUCKET: &str = "edge-addressing-origin";

/// HOW a viewer reaches the one edge of a distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Addressing {
    /// A connection OPENED to the address the published name resolves to, on the encrypted half
    /// of that address — what a client of AWS handed a domain name does with it.
    DialledOverTls,
    /// The published name stated as the `Host` of a request placed in process.
    PublishedNameAsHost,
    /// The reserved data-plane path naming the distribution, beneath this service's own host —
    /// the addressing a client that resolves no published name has.
    ReservedDataPlanePath,
}

impl Addressing {
    /// The row's own name for this addressing, which every assertion names its case by.
    fn case(self) -> &'static str {
        match self {
            Self::DialledOverTls => "dialled over https at the published address",
            Self::PublishedNameAsHost => "the published name stated as the Host",
            Self::ReservedDataPlanePath => "the reserved data-plane path on this service's host",
        }
    }

    /// One viewer request for `key`, placed by this addressing and carrying no credential of any
    /// kind — which is what CloudFront verifies of a viewer.
    async fn fetch(
        self,
        case: &str,
        router: &MultiServiceRouter,
        id: &str,
        address: &str,
        domain: &str,
        key: &str,
    ) -> Served {
        match self {
            Self::DialledOverTls => dial(case, "https", address, domain, key).await,
            Self::PublishedNameAsHost => {
                off_the_router(&view(router, domain, &format!("/{key}")).await)
            }
            Self::ReservedDataPlanePath => off_the_router(
                &view(
                    router,
                    CLOUDFRONT_HOST,
                    &format!("{EDGE_PATH_PREFIX}/{id}/{key}"),
                )
                .await,
            ),
        }
    }
}

/// What the edge answered one in-process viewer request with, in the vocabulary the dialled
/// answers are recorded in — so a row reads every addressing's answers the same way.
fn off_the_router(answered: &Answer) -> Served {
    Served {
        status: answered.status,
        x_cache: answered.header("x-cache"),
        body: answered.text(),
    }
}

/// One row: the addressing the viewer reaches the edge by, and whether that distribution's
/// monitoring subscription is in place while it does.
struct Row {
    case: String,
    addressing: Addressing,
    subscribed: bool,
}

/// The rows: every addressing of one edge, with the opt-in on and off.
fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for addressing in [
        Addressing::DialledOverTls,
        Addressing::PublishedNameAsHost,
        Addressing::ReservedDataPlanePath,
    ] {
        for subscribed in [true, false] {
            let opt_in = if subscribed { "on" } else { "off" };
            rows.push(Row {
                case: format!("{}, with the opt-in {opt_in}", addressing.case()),
                addressing,
                subscribed,
            });
        }
    }
    rows
}

/// What one row's series held once its traffic was served: the counter's total, and the hit rate
/// if that row's distribution published one at all. The rows are held to agreeing on these.
#[derive(Debug)]
struct Observed {
    case: String,
    subscribed: bool,
    requests: f64,
    hit_rate: Option<f64>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_edges_series_hold_whatever_addressing_served_them() {
    let engine = aws_emulator_router::new_engine();
    // The setup plane carries a credential scope without a computed signature; every viewer
    // request below presents no credential at all.
    let setup = emulator(&engine, false);
    // The VIEWER plane is the authenticating one, which is what the binary serves: a viewer
    // presents no credential (CloudFront verifies none), so the only signature behind these rows
    // is the one the edge puts on its own origin request — which is what makes the private origin
    // half real for the addressings that do not dial a socket.
    let viewers = emulator(&engine, true);

    let origin = "the private origin";
    create_bucket(&setup, origin, ORIGIN_BUCKET).await;
    put_object(&setup, origin, ORIGIN_BUCKET, PRESENT_KEY, PRESENT_BODY, &[]).await;
    let control = create_origin_access_control(&setup, origin, "edge-addressing", "always").await;

    // Every row's distribution is created first, so one document can grant the whole set and the
    // deployments the clock owes run together; each row is then awaited on the CONDITION its own
    // record reaches.
    let table = rows();
    let mut subjects: Vec<(String, String, String)> = Vec::new();
    for (index, row) in table.iter().enumerate() {
        subjects.push(
            create_distribution(
                &setup,
                &row.case,
                &format!("edge-addressing-{index}"),
                ORIGIN_BUCKET,
                &control,
                CACHING_OPTIMIZED,
            )
            .await,
        );
    }
    let arns: Vec<String> = subjects.iter().map(|(_, _, arn)| arn.clone()).collect();
    put_bucket_policy(
        &setup,
        origin,
        ORIGIN_BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{ORIGIN_BUCKET}/*"),
            Some(&source_arn_condition(&arns)),
        ),
    )
    .await;

    let mut observed: Vec<Observed> = Vec::new();
    for (row, (id, domain, _arn)) in table.iter().zip(subjects.iter()) {
        let case = row.case.as_str();
        awaited_deployment(&setup, case, id).await;
        assert!(
            is_published_edge_address(domain),
            "case {case:?}: expected an address this emulator answers on (host:port), got \
             {domain:?}"
        );
        let address = edge_listener_authority(&engine, id).unwrap_or_else(|| {
            panic!("case {case:?}: this emulator opened no address for the distribution {id}")
        });
        assert!(
            is_dialable(&address),
            "case {case:?}: expected an address a viewer on this machine can dial for {domain:?}, \
             got {address:?}"
        );
        assert_eq!(
            &address, domain,
            "case {case:?}: the address a viewer is told to use must be the address this emulator \
             opened for the distribution, got {address:?} published as {domain:?}"
        );
        if row.subscribed {
            subscribe(&setup, case, id).await;
        }

        let at = now_secs();
        let mut tally = Tally::default();
        for request in driven() {
            let served = row
                .addressing
                .fetch(case, &viewers, id, &address, domain, request.key)
                .await;
            assert_eq!(
                served.status, request.status,
                "case {case:?} ({}): expected the edge to answer {}, got {served:?}",
                request.case, request.status
            );
            if served.status == 200 {
                assert_eq!(
                    served.body, PRESENT_BODY,
                    "case {case:?} ({}): expected the origin's own bytes, got {served:?}",
                    request.case
                );
            } else {
                assert!(
                    !served.body.contains(PRESENT_BODY),
                    "case {case:?} ({}): a refusal carries none of the object's bytes, got \
                     {served:?}",
                    request.case
                );
            }
            assert!(
                served.names_its_producer(),
                "case {case:?} ({}): every answer reports who produced it, got {served:?}",
                request.case
            );
            tally.record(&served);
        }
        assert!(
            tally.hits > 0.0 && tally.from_origin > 0.0,
            "case {case:?}: the traffic must reach both the cache and the origin for the rates \
             below to mean anything, got {tally:?}"
        );

        // The DEFAULT series: the counter counts every answer the edge served through this
        // addressing, whatever the opt-in reads.
        let counted = held(&setup, case, id, edge_metrics::REQUESTS_METRIC, at).await;
        assert_eq!(
            counted.sum, tally.requests,
            "case {case:?}: expected the counter to count every answer the edge served ({}), got \
             {counted:?}",
            tally.requests
        );

        let hit_rate = if row.subscribed {
            // The ADDITIONAL series, bought by the opt-in: each reconciled against the outcomes
            // the same answers carried.
            let rate = held(&setup, case, id, edge_metrics::CACHE_HIT_RATE_METRIC, at).await;
            assert_eq!(
                rate.samples, tally.cacheable,
                "case {case:?}: the hit rate is a rate of the cacheable answers this addressing \
                 was served ({}), got {rate:?}",
                tally.cacheable
            );
            let expected = 100.0 * tally.hits / tally.cacheable;
            assert!(
                (rate.average() - expected).abs() < TOLERANCE,
                "case {case:?}: expected a hit rate of {expected} ({} of {} cacheable answers \
                 came from the cache), got {rate:?}",
                tally.hits,
                tally.cacheable
            );

            let latency = held(&setup, case, id, edge_metrics::ORIGIN_LATENCY_METRIC, at).await;
            assert_eq!(
                latency.samples, tally.from_origin,
                "case {case:?}: the origin latency is published for the answers an origin \
                 produced ({}), got {latency:?}",
                tally.from_origin
            );
            assert_eq!(
                latency.units,
                vec![edge_metrics::MILLISECONDS_UNIT.to_string()],
                "case {case:?}: an origin latency is a span of time, got {latency:?}"
            );

            for (code, metric) in edge_metrics::STATUS_ERROR_RATE_METRICS {
                let per_status = held(&setup, case, id, metric, at).await;
                assert_eq!(
                    per_status.samples, tally.requests,
                    "case {case:?} ({metric}): every answer served observes a per-status rate \
                     ({}), got {per_status:?}",
                    tally.requests
                );
                let expected = tally.status_percent(code);
                assert!(
                    (per_status.average() - expected).abs() < TOLERANCE,
                    "case {case:?} ({metric}): expected a rate of {expected} over the answers \
                     this addressing drew, got {per_status:?}"
                );
            }
            Some(rate.average())
        } else {
            // No subscription: not one datapoint of an additional series, and no such series
            // listed for a client to find — while the counter the traffic filled is listed all
            // the same.
            for metric in edge_metrics::ADDITIONAL_DISTRIBUTION_METRICS {
                let published = datapoints(&setup, case, id, metric, at).await;
                assert!(
                    published.is_empty(),
                    "case {case:?} ({metric}): a distribution carrying no subscription publishes \
                     no datapoint of this series, got {published:?}"
                );
                let series = listed(&setup, case, id, metric).await;
                assert!(
                    series.is_empty(),
                    "case {case:?} ({metric}): a series nothing published is listed nowhere, got \
                     {series:?}"
                );
            }
            let requests_listed = listed(&setup, case, id, edge_metrics::REQUESTS_METRIC).await;
            assert!(
                !requests_listed.is_empty(),
                "case {case:?}: the default series this addressing's traffic filled is listed all \
                 the same, got {requests_listed:?}"
            );
            None
        };

        observed.push(Observed {
            case: row.case.clone(),
            subscribed: row.subscribed,
            requests: counted.sum,
            hit_rate,
        });
    }

    // What the series hold is what the edge SERVED: every row placed the same three requests, so
    // every row's counter holds the same total and every subscribed row's hit rate the same
    // share, however the viewer addressed the edge.
    let first = observed
        .first()
        .expect("the table drives at least one addressing");
    for seen in &observed {
        assert_eq!(
            seen.requests, first.requests,
            "case {:?}: identical traffic counted {} answers here against {} for case {:?} — the \
             series count what the edge served, not how it was addressed",
            seen.case, seen.requests, first.requests, first.case
        );
    }
    let subscribed: Vec<&Observed> = observed.iter().filter(|seen| seen.subscribed).collect();
    let reference = subscribed
        .first()
        .expect("the table drives at least one subscribed addressing");
    for seen in &subscribed {
        let (rate, expected) = (seen.hit_rate, reference.hit_rate);
        assert!(
            rate.zip(expected)
                .is_some_and(|(rate, expected)| (rate - expected).abs() < TOLERANCE),
            "case {:?}: identical traffic left a hit rate of {rate:?} here against {expected:?} \
             for case {:?}",
            seen.case,
            reference.case
        );
    }
    for seen in observed.iter().filter(|seen| !seen.subscribed) {
        assert!(
            seen.hit_rate.is_none(),
            "case {:?}: a distribution carrying no subscription publishes no hit rate, got {:?}",
            seen.case,
            seen.hit_rate
        );
    }
}
