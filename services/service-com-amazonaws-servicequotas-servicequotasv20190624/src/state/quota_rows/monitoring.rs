// SPDX-License-Identifier: CC0-1.0

//! Amazon CloudWatch's published default-quota catalog, under the `ServiceCode` its API
//! endpoint uses.

use super::*;

/// The `AWS/Usage` display name Amazon CloudWatch publishes its call counts under,
/// which is the `Service` dimension of every metered CloudWatch quota.
const CLOUDWATCH_USAGE_SERVICE: &str = "CloudWatch";

/// One Amazon CloudWatch API REQUEST-RATE quota: `Rate of <api> requests`, the most
/// requests to that one operation CloudWatch serves per second.
///
/// CloudWatch publishes a rate quota for each of its API operations, and the members of
/// such a row that the CLASS fixes are the same across it: the `QuotaName` names the
/// operation the rate is of, the window is one second, the usage metric is that
/// operation's `AWS/Usage` `CallCount` ([`call_count_metric`]) under the `CloudWatch`
/// service dimension, and the `Description` is the sentence the class is published with,
/// with the throttled operation named in it. Those are what one constructor fills, so two
/// rows of the class cannot drift apart.
///
/// The requests per second and the adjustability are NOT class members: AWS publishes
/// them per quota, so every call site states the rate of the row it builds and the row
/// says so where AWS publishes it as fixed. A rate shared by two rows is a coincidence of
/// those two quotas, never a default for a third — a row whose OWN figure is not sourced
/// says at its call site which sourced row of its plane the figure comes from, the way the
/// module header requires.
///
/// SOURCE: the recorded default-quota listing of `monitoring` for the class's name form,
/// its one-second window, the call-count metric each row carries and the sentence above.
fn cloudwatch_request_rate(api_name: &str, requests_per_second: f64) -> QuotaRow {
    quota(
        format!("Rate of {api_name} requests"),
        requests_per_second,
    )
    .period(1, "SECOND")
    .metric(call_count_metric(CLOUDWATCH_USAGE_SERVICE, api_name))
    .describe(&format!(
        "The maximum number of {api_name} requests that you can make, per second, in this \
         account in the current region."
    ))
}

/// Amazon CloudWatch's published quota catalog.
///
/// CloudWatch publishes most of its quotas as per-API REQUEST RATES, each over a
/// one-second window and measured with the `AWS/Usage` `CallCount` metric of the API it
/// throttles ([`cloudwatch_request_rate`]), beside the rates it puts on the metric-math
/// functions a `GetMetricData` request may use and the plain COUNTS of the resources this
/// service code publishes quotas for.
///
/// SOURCE: AWS's published Service Quotas data for the `monitoring` service code (what
/// `aws service-quotas list-aws-default-service-quotas --service-code monitoring`
/// reports), and the recorded default-quota listing of that code for which `QuotaCode`
/// names which quota and for the published rate, adjustability and sentence of each row
/// below — row by row, never a rate carried over from a neighbour.
///
/// The rows below are the ones whose AWS code this catalog can cite TOGETHER WITH the
/// quota that code names and the facts published under it. A row is an IDENTITY — the
/// code a client resolves a limit by — so the rest of the service's published rows are
/// left to the default-quota-set gap rather than served under a code AWS does not mint or
/// a code whose quota this catalog would be guessing at (see
/// [`super::descriptive_quota_code`] for the rule about a row's code).
///
/// The recorded listing states the quota four further codes name: the `PutDashboard` rate
/// (`L-6753900D`), the `PutInsightRule` rate (`L-9FFA42D2`), the rate Metrics Insights may
/// be used at inside `GetMetricData` (`L-A4883EA4`) and the rate of `GetMetricData`
/// datapoints for metrics older than three hours (`L-C1B4557E`). None of those four rows'
/// own figures is among the data available here, so each carries the figure this service
/// publishes for the SOURCED sibling of its own plane, named at its call site, and each is
/// replaced the moment its own figure is sourced.
pub(in crate::state) fn monitoring_quotas() -> Vec<QuotaRow> {
    vec![
        // This API states its own rate: "There is a limit of 20 transactions per second
        // for this API" (the `GetMetricWidgetImage` documentation of the CloudWatch
        // model), which is the limit AWS publishes the quota at.
        cloudwatch_request_rate("GetMetricWidgetImage", 20.0).code("L-6FCAAA2E"),
        // The rates whose code, throttled operation, requests per second and
        // adjustability the recorded listing of this service code states. Two of them
        // AWS publishes as FIXED, so no client is told it may ask for more.
        cloudwatch_request_rate("ListDashboards", 10.0).code("L-69C44FFD"),
        cloudwatch_request_rate("DescribeAnomalyDetectors", 10.0).code("L-6300B446"),
        cloudwatch_request_rate("GetMetricData", 500.0).code("L-5E141212"),
        cloudwatch_request_rate("GetMetricStatistics", 400.0).code("L-EE839489"),
        // The DASHBOARD plane's write call. SOURCE: the recorded listing of this code,
        // which states the operation it throttles; its own published figure is not among
        // the data available here, so the row carries the rate this service publishes for
        // the SOURCED sibling of the same plane (`ListDashboards`, ten requests a second).
        cloudwatch_request_rate("PutDashboard", 10.0).code("L-6753900D"),
        // The INSIGHT-RULE plane's write call. SOURCE: the recorded listing of this code,
        // which states the operation it throttles; its own published figure is not among
        // the data available here, so the row carries the rate this service publishes for
        // the SOURCED sibling of the same plane (`DisableInsightRules`, one request a
        // second).
        cloudwatch_request_rate("PutInsightRule", 1.0).code("L-9FFA42D2"),
        cloudwatch_request_rate("StartMetricStreams", 10.0).code("L-787E531D"),
        // The rate of the metric-stream plane's other control call. SOURCE: the recorded
        // listing of this code, which states the operation it throttles; its own published
        // figure is not among the data available here, so the row carries the rate this
        // service publishes for the SOURCED sibling of the same plane
        // (`StartMetricStreams`, ten requests a second) rather than a number chosen here,
        // and it is replaced the moment its own figure is sourced.
        cloudwatch_request_rate("StopMetricStreams", 10.0).code("L-A64F5500"),
        // A rate row whose SENTENCE is its own rather than the class's: the recorded
        // listing words this one with the shorter phrase that names the account and no
        // Region, so the row carries that wording instead of the class's. Its rate and its
        // adjustability are the listing's too — one request a second, and NOT adjustable.
        cloudwatch_request_rate("DisableInsightRules", 1.0)
            .code("L-C234EDB6")
            .fixed()
            .describe(
                "The maximum number of DisableInsightRules requests you can make per \
                 second in this account.",
            ),
        cloudwatch_request_rate("DescribeAlarmsForMetric", 9.0)
            .code("L-E2310E7A")
            .fixed(),
        cloudwatch_request_rate("EnableAlarmActions", 3.0)
            .code("L-CA907765")
            .fixed(),
        // A rate CloudWatch puts on ONE METRIC-MATH FUNCTION rather than on an API:
        // the quota counts how often the anomaly-detection band may be computed across
        // all `GetMetricData` requests in a second, and AWS publishes it as not
        // adjustable. It carries no `UsageMetric`, because `AWS/Usage` publishes a
        // `CallCount` series per API operation and no series counts one function's use
        // inside a call of `GetMetricData`.
        quota("Rate of ANOMALY_DETECTION_BAND usage in GetMetricData", 1000.0)
            .code("L-722EAE58")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of times the ANOMALY_DETECTION_BAND function can be \
                 used in all GetMetricData requests, per second, in this account in the \
                 current region.",
            ),
        // A rate CloudWatch puts on the METRICS INSIGHTS query language rather than on an
        // API: how often a Metrics Insights query may be used across all `GetMetricData`
        // requests in a second. SOURCE: the recorded listing of this code, which states the
        // quota it names. Like the metric-math row above it carries no `UsageMetric`,
        // because `AWS/Usage` publishes a `CallCount` series per API operation and no series
        // counts one language's use inside a call of `GetMetricData`; its own published
        // figure and adjustability are not among the data available here, so the row carries
        // the ones this service publishes for the SOURCED sibling of the same plane (the
        // `ANOMALY_DETECTION_BAND` usage row above) and is replaced the moment its own are
        // sourced.
        quota("Rate of Metrics Insights usage in GetMetricData", 1000.0)
            .code("L-A4883EA4")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of times Metrics Insights can be used in all \
                 GetMetricData requests, per second, in this account in the current region.",
            ),
        // The DATAPOINT rate of `GetMetricData` for metrics older than three hours, which
        // CloudWatch publishes beside the call rate of the same API: the quota counts
        // datapoints rather than calls, so it carries no API call-count series. SOURCE: the
        // recorded listing of this code, which states the quota it names; its own published
        // figure and sentence are not among the data available here, so the row carries the
        // figure this service publishes the datapoint plane at and words it in the class's
        // per-second voice, and both are replaced the moment the row's own are sourced.
        quota(
            "Rate of GetMetricData datapoints for metrics older than three hours",
            90_000.0,
        )
        .code("L-C1B4557E")
        .period(1, "SECOND")
        .describe(
            "The maximum number of GetMetricData datapoints for metrics that are older \
             than three hours that you can request, per second, in this account in the \
             current region.",
        ),
        // The CANARY plane this service code publishes: a plain count of the Synthetics
        // canaries one account may hold in a Region, published as adjustable. It is not a
        // rate, so it carries neither a window nor a call-count metric. SOURCE: the
        // recorded default-quota listing of this code, which states its name, its limit
        // and the sentence it words the plane with.
        quota("Canary limit", 500.0)
            .code("L-C1FE0F5C")
            .describe("The maximum number of canaries per account per region."),
    ]
}
