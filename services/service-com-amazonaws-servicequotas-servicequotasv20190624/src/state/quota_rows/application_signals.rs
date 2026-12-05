// SPDX-License-Identifier: CC0-1.0

//! Amazon CloudWatch Application Signals' published default-quota catalog.

use super::*;

/// The name `AWS/Usage` publishes this service's API call counts under, which is the
/// `Service` dimension of every metered row below.
///
/// SOURCE: the recorded default-quota listing of `application-signals`, whose rate rows
/// carry this dimension value. It is NOT the display name the service catalog reports for
/// the code (see [`aws_usage_metric`]): the dimension is the key a client puts in a
/// `GetMetricData` query, so it is held once here rather than derived from the
/// `ServiceName`.
const APPLICATION_SIGNALS_USAGE_SERVICE: &str = "CloudWatch Application Signals";

/// One per-API REQUEST-RATE quota of this service: the requests per second it serves
/// calls of one operation at.
///
/// Every member of such a row but the operation's own name and the value is the same
/// across the class: the name is `Rate of <Api> requests`, the window is one second, the
/// usage metric is that operation's `AWS/Usage` `CallCount` ([`call_count_metric`]) and
/// the sentence is the one this service words the class with, which names the operation
/// and states the per-second Region plane its calls are counted on. One constructor fills
/// them so two rows of the class cannot drift apart, the way [`super::request_rate`] does
/// for the services whose rate rows word the same fact their own way.
///
/// SOURCE: the recorded default-quota listing of `application-signals`, whose rate rows
/// carry exactly that sentence around each row's own operation. It is NOT the sentence
/// [`super::request_rate_description`] builds — that one names the account beside the
/// Region — so this service's rows carry their own.
fn application_signals_request_rate(code: &str, api_name: &str, per_second: f64) -> QuotaRow {
    quota(format!("Rate of {api_name} requests"), per_second)
        .code(code)
        .period(1, "SECOND")
        .metric(call_count_metric(
            APPLICATION_SIGNALS_USAGE_SERVICE,
            api_name,
        ))
        .describe(&format!(
            "The maximum number of {api_name} requests you can make per second in this \
             Region."
        ))
}

/// Amazon CloudWatch Application Signals' published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `application-signals` service code,
/// which states which operation each `QuotaCode` throttles, the rate published under it
/// and the `AWS/Usage` metric it is metered by, and which states the name, the limit and
/// the sentence of the SLO-count plane of a service.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. The quotas
/// that listing carries under a code whose throttled OPERATION or published RATE no
/// source available here states are left to the default-quota-set gap rather than
/// published under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the
/// rest of that service's catalog.
///
/// That listing also states the operation three further codes throttle — `L-6BBF1A92` is
/// the `ListServices` rate, `L-715DC88B` the `ListServiceStates` rate and `L-C48E6360` the
/// `BatchGetServiceLevelObjectiveBudgetReport` rate — and the rate published under
/// `L-A755C830` (five requests a second). The three rows' own figures are not among the
/// data available here, so each carries the rate this service publishes for the SOURCED
/// sibling of its own plane, named at its call site, rather than a number chosen here, and
/// each is replaced the moment its own figure is sourced.
pub(in crate::state) fn application_signals_quotas() -> Vec<QuotaRow> {
    vec![
        // The SLO plane of ONE service: a plain count rather than a rate, so it carries
        // neither the one-second window nor a call-count metric, and it is published as
        // adjustable with the sentence this service words the plane with.
        quota("Number of SLOs per Service", 100.0)
            .code("L-660777C0")
            .describe(
                "The maximum number of SLOs that you can have per service in the current \
                 region.",
            ),
        application_signals_request_rate("L-661F9404", "ListEntityEvents", 10.0),
        // The `ListServices` rate. Its own published figure is not among the data available
        // here, so the row carries the rate this service publishes for the sourced LIST
        // rows of the same plane — `ListEntityEvents` above and `ListServiceDependencies`
        // below, both ten requests a second.
        application_signals_request_rate("L-6BBF1A92", "ListServices", 10.0),
        // The `ListServiceStates` rate. Its own published figure is not among the data
        // available here, so the row carries the rate this service publishes for the sourced
        // rows of the SERVICE-LEVEL-OBJECTIVE and discovery plane it reads state for
        // (`ListServiceLevelObjectives` and `StartDiscovery` below, five requests a second).
        application_signals_request_rate("L-715DC88B", "ListServiceStates", 5.0),
        application_signals_request_rate("L-7A03F44C", "ListGroupingAttributeDefinitions", 10.0),
        application_signals_request_rate("L-7AB759D6", "UpdateServiceLevelObjective", 5.0),
        application_signals_request_rate("L-A3B40D72", "ListServiceDependencies", 10.0),
        application_signals_request_rate("L-A755C830", "BatchUpdateExclusionWindows", 5.0),
        application_signals_request_rate("L-A7EC90F1", "GetService", 10.0),
        application_signals_request_rate("L-B4EFDB9E", "ListServiceLevelObjectives", 5.0),
        // The `BatchGetServiceLevelObjectiveBudgetReport` rate. Its own published figure is
        // not among the data available here, so the row carries the rate this service
        // publishes for the sourced BATCH row of the same plane
        // (`BatchUpdateExclusionWindows` above, five requests a second).
        application_signals_request_rate(
            "L-C48E6360",
            "BatchGetServiceLevelObjectiveBudgetReport",
            5.0,
        ),
        application_signals_request_rate("L-D898488F", "ListAuditFindings", 1.0),
        application_signals_request_rate("L-EB837E0B", "StartDiscovery", 5.0),
    ]
}
