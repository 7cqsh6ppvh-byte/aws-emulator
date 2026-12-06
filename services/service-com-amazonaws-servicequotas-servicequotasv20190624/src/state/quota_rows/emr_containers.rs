// SPDX-License-Identifier: CC0-1.0

//! Amazon EMR on EKS's published default-quota catalog.

use super::*;

/// The `AWS/Usage` display name Amazon EMR on EKS publishes its call counts under, which is
/// the `Service` dimension of every metered quota of this service.
///
/// SOURCE: the `MetricDimensions` of the `UsageMetric` the recorded default-quota listing of
/// this service code carries on its throttle rows, which name the service as its two words
/// without the `Amazon` prefix. It is the dimension VALUE a client puts in the
/// `GetMetricData` query that reads the usage, so it is this string rather than the display
/// name the integrated-service inventory reports for the code.
const EMR_CONTAINERS_USAGE_SERVICE: &str = "EMR Containers";

/// One API-THROTTLE plane of this service: how many calls of ONE operation it serves —
/// the rate a caller may keep up (`API throttle rate quota`), or the calls that may arrive
/// at once beside it (`API throttle burst quota`).
///
/// Every member of such a row but the operation's own name, the limit and which of the two
/// planes it is, is the same across the class — counted, published as adjustable and
/// metered by that operation's `AWS/Usage` `CallCount` under this service's display name,
/// with no window of its own — so one constructor fills them and two rows of the class
/// cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of this service code, which publishes the
/// burst plane of its job-run and security-configuration operations with exactly that
/// metric and those names. The sentence AWS publishes for the class is not among the data
/// available here, so a row of it carries none rather than one worded here.
fn api_throttle(code: &str, api_name: &str, plane: &str, calls: f64) -> QuotaRow {
    quota(format!("{api_name} API throttle {plane} quota"), calls)
        .code(code)
        .metric_without_period(call_count_metric(EMR_CONTAINERS_USAGE_SERVICE, api_name))
}

/// Amazon EMR on EKS's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `emr-containers` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and the `AWS/Usage` series its usage is read from, in the order that listing
/// publishes them.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all.
pub(in crate::state) fn emr_containers_quotas() -> Vec<QuotaRow> {
    vec![
        // The SUSTAINED rate of one control-plane operation, and the BURST allowance of
        // two others: this service publishes both planes of every operation it throttles,
        // each metered by that operation's own call count.
        api_throttle("L-A95AA2BC", "DeleteVirtualCluster", "rate", 1.0),
        api_throttle("L-752AC3ED", "CancelJobRun", "burst", 25.0),
        api_throttle("L-6DDC2BC3", "DescribeSecurityConfiguration", "burst", 25.0),
    ]
}
