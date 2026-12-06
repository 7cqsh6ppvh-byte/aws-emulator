// SPDX-License-Identifier: CC0-1.0

//! The METERING of an event-ingestion CALL: how many calls this account made to
//! the publication API, how many entries those calls carried, and how many of
//! those entries the service refused.
//!
//! These are not a rule's counters. A rule's counters say what the ROUTING TABLE
//! of a bus did with an event, so each one is published per rule
//! ([`crate::state::count_rule_match`]); the three here say what the API ITSELF
//! was asked to do, so they belong to the account and the Region and to no bus,
//! no rule and no event source — which is why each is published under the EMPTY
//! dimension set. "CloudWatch treats each unique combination of dimensions as a
//! separate metric" (`GetMetricStatistics$Dimensions`), so a reader naming any
//! dimension at all finds no datapoint for them, exactly as a reader of a rule's
//! counters naming none finds none of those.
//!
//! Each counter is an OCCURRENCE count, like every other count this service
//! publishes: one occurrence per call, one per entry the call carried and one per
//! entry it refused, so a `Sum` over a window is how many of that thing the window
//! held, a `SampleCount` is the same number and an `Average` is 1. A counter with
//! nothing to count in a call — the refused entries of a call that refused none —
//! has no occurrence, so nothing is appended to it: a series this emulator holds
//! no datapoint for is "nothing of the kind happened", which is what a client
//! watching a failure counter reads, while a zero-valued datapoint would be a
//! measurement of an event that did not occur.
//!
//! Metered where the call is ANSWERED, from what the answer reports: a call is one
//! call however many entries it carried, the entries are the rows the answer
//! carries (one per entry, "the index of the response element is the same as the
//! index in the request array") and the failed ones are what it reports as
//! `FailedEntryCount`. A request refused as a WHOLE — one over the published
//! request-size bound, one no policy permits — ingests nothing and reports no
//! entry, so there is no entry and no refused entry to count for it.
//!
//! The datapoints are appended to the CloudWatch store directly, for the reason
//! [`crate::state::count_rule_metric`] gives: CloudWatch reserves the `AWS/`
//! namespaces for the services that own them ("you should not specify a namespace
//! that begins with `AWS/`", `PutMetricData$Namespace`), so a service's own metric
//! never travels over that API. It goes into the very store `ListMetrics`,
//! `GetMetricStatistics` and `GetMetricData` read, through CloudWatch's own
//! bounded append, so a meter and its reader cannot disagree.
//!
//! Nothing here fails the call it meters: a store this engine does not hold, and
//! one already at its ceiling of series, leaves the metering unpublished and the
//! publication answered as it was.

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as metrics;

use crate::state::{
    CloudWatchState, MetricSeriesKey, METRIC_NAMESPACE, METRIC_UNIT_COUNT,
    STANDARD_STORAGE_RESOLUTION_SECONDS,
};

/// The three counters ONE ingestion API meters its own calls on.
///
/// A family per API, because each API is metered separately: a publication a
/// client made and one a SaaS partner made are different asks of the service, so
/// the counts of one are no part of the other's series.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeteredApi {
    /// The counter of the CALLS made to it.
    pub(crate) calls: &'static str,
    /// The counter of the ENTRIES those calls carried.
    pub(crate) entries: &'static str,
    /// The counter of the entries it REFUSED.
    pub(crate) failed_entries: &'static str,
}

/// The metering family of `PutEvents`, named as the EventBridge monitoring
/// documentation publishes them: `PutEventsApproximateCallCount` for the calls,
/// `PutEventsEntriesCount` for the entries they carry and
/// `PutEventsFailedEntriesCount` for the entries that were not ingested.
///
/// Documented metrics rather than Smithy shapes, so there is no model member to
/// read the names off: they are stated here once and the series are published
/// under nothing else.
pub(crate) const PUT_EVENTS: MeteredApi = MeteredApi {
    calls: "PutEventsApproximateCallCount",
    entries: "PutEventsEntriesCount",
    failed_entries: "PutEventsFailedEntriesCount",
};

/// The metering family of `PutPartnerEvents`, the same three counters of that
/// API's own name: `PutPartnerEventsApproximateCallCount`,
/// `PutPartnerEventsEntriesCount` and `PutPartnerEventsFailedEntriesCount`.
pub(crate) const PUT_PARTNER_EVENTS: MeteredApi = MeteredApi {
    calls: "PutPartnerEventsApproximateCallCount",
    entries: "PutPartnerEventsEntriesCount",
    failed_entries: "PutPartnerEventsFailedEntriesCount",
};

/// The series one metering counter is published under: `metric` in this service's
/// namespace, carrying NO dimension at all.
pub(crate) fn series(metric: &str) -> MetricSeriesKey {
    MetricSeriesKey {
        namespace: METRIC_NAMESPACE.to_string(),
        metric_name: metric.to_string(),
        dimensions: metrics::DimensionSet::new(),
    }
}

/// Meter ONE answered call of `api`: one occurrence on its call counter, `entries`
/// on its entry counter and `failed_entries` on its refused-entry counter.
///
/// `None` is a deployment with no CloudWatch mounted, which is nothing to meter
/// on. The alarms watching what was appended are made due in one pass at the end,
/// as a datapoint a client published makes them: an alarm cannot tell a service's
/// own metric from an ingested one, so a publisher that started failing entries is
/// what takes an alarm on the failure counter out of `INSUFFICIENT_DATA`.
pub(crate) fn meter_call(
    cloudwatch: Option<&::engine::ServiceState<CloudWatchState>>,
    api: MeteredApi,
    entries: usize,
    failed_entries: usize,
) {
    let Some(cloudwatch) = cloudwatch else {
        return;
    };
    let at_secs = metrics::now_secs();
    let mut written: Vec<metrics::WrittenSeries> = Vec::new();
    {
        let mut store = cloudwatch.lock();
        // The call itself is one occurrence; the other two are as many as the
        // answer accounted for.
        for (metric, occurrences) in [
            (api.calls, 1_usize),
            (api.entries, entries),
            (api.failed_entries, failed_entries),
        ] {
            if occurrences == 0 {
                continue;
            }
            let key = series(metric);
            #[allow(clippy::cast_precision_loss)]
            let counted = occurrences as f64;
            let datum = metrics::StoredDatum {
                timestamp_secs: at_secs,
                sample_count: counted,
                sum: counted,
                minimum: 1.0,
                maximum: 1.0,
                unit: Some(METRIC_UNIT_COUNT.to_string()),
                storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
            };
            if store.append_datapoints(key.clone(), vec![datum]).is_err() {
                ::tracing::warn!(
                    %metric,
                    "the CloudWatch store is at capacity; this call could not be metered"
                );
                continue;
            }
            written.push(metrics::WrittenSeries {
                key,
                units: vec![METRIC_UNIT_COUNT.to_string()],
            });
        }
    }
    if written.is_empty() {
        return;
    }
    cloudwatch.lock().make_alarms_due(&written, at_secs);
}
