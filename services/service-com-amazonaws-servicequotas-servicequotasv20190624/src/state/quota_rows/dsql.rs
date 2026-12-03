// SPDX-License-Identifier: CC0-1.0

//! Amazon Aurora DSQL's published default-quota catalog.

use super::*;

/// The resource type Amazon Aurora DSQL's per-resource quota plane applies to: the
/// cluster, as the published `QuotaContextInfo$ContextScopeType` of this service's
/// per-cluster row names it.
const DSQL_CLUSTER_SCOPE_TYPE: &str = "AWS::DSQL::Cluster";

/// Amazon Aurora DSQL's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `dsql` service code, which states the
/// `QuotaCode` each quota is published under, the name AWS words it with, its limit, its
/// unit, the resource plane it is counted on and the window it publishes.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all.
pub(in crate::state) fn dsql_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONNECTION plane of ONE cluster: a quota of a resource, so every record of
        // it — the account-wide one included — reports the `RESOURCE` context scope and
        // names the cluster resource type the plane applies to
        // ([`QuotaRow::counted_per_resource`]), and an increase may be asked for at either
        // level.
        //
        // Its usage is published as a CloudWatch resource count, read over the window
        // those counts are published over ([`RESOURCE_COUNT_PERIOD_MINUTES`], which the
        // row states as its `Period`). The row publishes NO `UsageMetric`: no source
        // available here states the dimension values that series is published under, a
        // dimension is the key a client puts in the `GetMetricData` query that reads the
        // usage, and a metric naming the wrong dimensions — or missing one of the
        // dimensions the series is published with — selects no data at all. So the member
        // is left out rather than published with a dimension set this catalog would be
        // guessing at (the same call `seed_quota_catalog` makes for the metered
        // `resource-groups` quota), and it is filled in the moment those dimensions can be
        // sourced. The quota's own published facts — its name, its limit, the plane it is
        // counted on and its window — are sourced, which is why the ROW is published.
        quota("Connections per cluster", 10_000.0)
            .code("L-AA07A0EE")
            .adjustable_at(LEVEL_ALL, DSQL_CLUSTER_SCOPE_TYPE)
            .counted_per_resource()
            .period(RESOURCE_COUNT_PERIOD_MINUTES, "MINUTE"),
        // The STORAGE plane of a cluster, measured in gigabytes rather than counted.
        quota("Cluster size", 10_000.0)
            .code("L-9A50E9F1")
            .unit("Gigabytes"),
    ]
}
