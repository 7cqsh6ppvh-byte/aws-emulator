// SPDX-License-Identifier: CC0-1.0

//! What a metric read's OWN parameters have to satisfy, and the single refusal
//! they earn when several of them do not.
//!
//! This module owns the request-level rules of the metric readers that report
//! their findings in one aggregated refusal — `GetInstanceMetricData`,
//! `GetRelationalDatabaseMetricData` and `GetLoadBalancerMetricData`. Two things
//! are true of those rules and neither is expressible in the model, which is why
//! they live here rather than in a handler:
//!
//! * they are about the REQUEST and nothing else — the metric has to be one the
//!   resource publishes, the window has to be a
//!   window, the granularity has to be a whole number of minutes, the window cut
//!   at that granularity has to stay inside the service's datapoint limit, and
//!   at least one statistic OF THE MODELLED SET has to be named — so they are
//!   checked before the resource the request names is resolved. A request that
//!   cannot describe a series describes none whether or not the resource exists,
//!   and the caller is told what is wrong with the request it sent rather than
//!   about a resource that was never looked at;
//! * every rule the request breaks is reported TOGETHER, in one message that
//!   opens with how many were found and then states one fixed sentence per
//!   finding, so a caller repairs the whole request from one answer instead of
//!   discovering the next violation on the next call.
//!
//! The readers whose refusals are recorded carrying a single sentence of their
//! own — the bucket, distribution and container-service metric reads — word
//! their window refusal through [`super::inverted_window_refusal`] instead, and
//! are not aggregated here.

use super::*;

/// The members of the modelled `MetricStatistic` enum, in the order the service's
/// "at least 1 statistic" sentence lists them.
///
/// Source: `smithy_query(query="shape",shape="MetricStatistic")`, the same five
/// members [`MAX_METRIC_STATISTICS`] counts. It is the SET a read's `statistics`
/// has to be drawn from: a request that names none of them asks for no statistic
/// of the metric, and one that names a value the model does not — alone or beside
/// a member of the set — asks for a statistic the metric has none of. Both earn
/// the one sentence that states the set.
///
/// Public because it is the ONE statement of that set: a reader that words its
/// own refusal of a statistic outside it names the same five members.
pub const METRIC_STATISTICS: &[&str] = &[
    STATISTIC_MINIMUM,
    STATISTIC_MAXIMUM,
    STATISTIC_SUM,
    STATISTIC_AVERAGE,
    STATISTIC_SAMPLE_COUNT,
];

/// The granularity, in seconds, every `period` a metric read asks for has to be a
/// whole number of.
///
/// The service's own rule for the granularity is "greater than 0 and a multiple of
/// 60" — the sentence it states a bad one with — and that is NOT the modelled
/// `MetricPeriod` range: the range admits 61 as readily as 60, while a granularity
/// of 61 seconds cuts windows no sample can land in the middle of, and a request
/// whose granularity the range rejects is still answered with this rule and the
/// rest of the findings rather than with a constraint rejection. So the member
/// carries `skip_validation` on the aggregating readers' input shapes (see
/// `crate::ops::types`) and this rule takes its place; the datapoint limit below
/// is what bounds a granularity-and-window pair from the other side.
pub const PERIOD_GRANULARITY_SECONDS: i64 = 60;

/// The most datapoints one metric read may ask for.
///
/// The service's own quota, stated in the sentence a request over it earns, and
/// not a property of any one request: the datapoint count a request asks for is
/// its window cut at its `period`. It is the same number [`MAX_METRIC_DATAPOINTS`]
/// caps the series walk at, for the same reason.
pub const MAX_REQUESTED_DATAPOINTS: i64 = 1_440;

/// The fixed sentence a window whose end does not follow its start earns.
const INVERTED_WINDOW_ISSUE: &str =
    "Start time (in seconds) must be less than end time (in seconds).";

/// The fixed sentence a `period` that is not a whole number of minutes earns.
const PERIOD_GRANULARITY_ISSUE: &str = "Period must be greater than 0 and a multiple of 60.";

/// The fixed sentence a request asking for more than [`MAX_REQUESTED_DATAPOINTS`]
/// datapoints earns, which states the limit and both ways of getting under it.
const DATAPOINT_LIMIT_ISSUE: &str = "Your requested number of datapoints exceeds the limit of \
                                     1,440. Please reduce the datapoints requested by increasing \
                                     Period, or decreasing the time range..";

/// The fixed text the aggregated message opens with, around the number of
/// findings.
const ISSUE_COUNT_PREFIX: &str = "There were ";
/// See [`ISSUE_COUNT_PREFIX`].
const ISSUE_COUNT_SUFFIX: &str = " issues found with your request. ";

/// The fixed sentence a request naming a metric the resource does not publish
/// earns, which lists the whole set it had to choose from.
///
/// SOURCE: the recorded refusal of a `GetLoadBalancerMetricData` naming a metric
/// of another resource kind. The only variable part is that published set, which
/// is the resource's own.
fn metric_name_issue(published_metrics: &[&str]) -> String {
    format!(
        "Metric name must be one of {}.",
        published_metrics.join(", ")
    )
}

/// One metric read's own parameters, as the request carried them.
///
/// One struct because the rules are about the request as a WHOLE: the datapoint
/// count is the window and the granularity together, and the count the message
/// opens with is how many of these members are wrong.
#[derive(Debug, Clone, Copy)]
pub struct MetricRequest<'a> {
    /// `metricName`: the metric the read asks for.
    pub metric_name: &'a str,
    /// Every metric the resource this read is about PUBLISHES, in the order the
    /// finding lists them — the set `metricName` has to name one of.
    pub published_metrics: &'a [&'a str],
    /// `startTime`, as the request carried it.
    pub start: ::aws_smithy_types::DateTime,
    /// `endTime`, as the request carried it.
    pub end: ::aws_smithy_types::DateTime,
    /// `period`: "The granularity, in seconds, of the returned data points".
    pub period_seconds: i64,
    /// The `MetricStatistic` members the request asked for.
    pub statistics: &'a [String],
}

/// The refusal `request` earns, or `None` when every request-level rule holds.
///
/// The one owner of these rules, so every reader that aggregates its findings
/// reports the same count and the same sentences for the same request.
pub fn metric_request_refusal(request: MetricRequest<'_>) -> Option<String> {
    let issues = metric_request_issues(request);
    (!issues.is_empty()).then(|| aggregated_issues_message(&issues))
}

/// Every request-level rule `request` breaks, each as the sentence the service
/// states it with, in the order a message lists them.
fn metric_request_issues(request: MetricRequest<'_>) -> Vec<String> {
    let mut issues = Vec::new();
    // What series the read is about comes first: a metric the resource does not
    // publish names no series, whatever window or granularity is asked of it.
    if !request.published_metrics.contains(&request.metric_name) {
        issues.push(metric_name_issue(request.published_metrics));
    }
    // A pair is a window when the END instant FOLLOWS the start one, sub-second
    // part and sign included — the same reading `super::inverted_window_refusal`
    // takes of the same pair, so a window a fraction of a second wide is still a
    // window.
    let inverted = timestamp_key(request.start) >= timestamp_key(request.end);
    if inverted {
        issues.push(INVERTED_WINDOW_ISSUE.to_string());
    }
    if request.period_seconds <= 0 || request.period_seconds % PERIOD_GRANULARITY_SECONDS != 0 {
        issues.push(PERIOD_GRANULARITY_ISSUE.to_string());
    }
    let span_seconds = if inverted {
        0
    } else {
        requested_span_seconds(request.start, request.end)
    };
    if requested_datapoints(span_seconds, request.period_seconds) > MAX_REQUESTED_DATAPOINTS {
        issues.push(DATAPOINT_LIMIT_ISSUE.to_string());
    }
    // The statistics a read may ask for are the modelled set, and the sentence
    // states that whole set: a list that names none of them asks for no statistic
    // of the metric, and one that names a value outside the set asks for a
    // statistic the metric has none of. Both earn the finding — an entry outside
    // the set is never dropped and the read served as if it had not been sent.
    if request
        .statistics
        .iter()
        .any(|asked| !METRIC_STATISTICS.contains(&asked.as_str()))
        || request.statistics.is_empty()
    {
        issues.push(format!(
            "You must provide at least 1 statistic from the set {}.",
            METRIC_STATISTICS.join(", ")
        ));
    }
    issues
}

/// Every finding in one message: how many there were, then each sentence.
fn aggregated_issues_message(issues: &[String]) -> String {
    format!(
        "{ISSUE_COUNT_PREFIX}{}{ISSUE_COUNT_SUFFIX}{}",
        issues.len(),
        issues.join(" ")
    )
}

/// The whole seconds the requested window spans.
///
/// Whole seconds, because a granularity is stated in them and the datapoint count
/// is the quotient of the two — so a forward window narrower than one second
/// spans none of them and asks for no whole granularity. Whether the pair is a
/// window AT ALL is the order of the two instants, which the caller reads before
/// asking.
fn requested_span_seconds(
    start: ::aws_smithy_types::DateTime,
    end: ::aws_smithy_types::DateTime,
) -> i64 {
    end.secs().saturating_sub(start.secs()).max(0)
}

/// How many datapoints a window of `span_seconds` cut at `period_seconds` asks
/// for: one per window of that granularity the span reaches into, the partly
/// covered last one included.
///
/// A span that is no window asks for none. A granularity of zero or less divides
/// the span into no windows at all, so there is no count under the limit that such
/// a request could be asking for: the limit is exceeded, which is what the service
/// reports beside the granularity finding for a `period` of 0.
fn requested_datapoints(span_seconds: i64, period_seconds: i64) -> i64 {
    if span_seconds <= 0 {
        return 0;
    }
    if period_seconds <= 0 {
        return i64::MAX;
    }
    span_seconds.saturating_add(period_seconds - 1) / period_seconds
}
