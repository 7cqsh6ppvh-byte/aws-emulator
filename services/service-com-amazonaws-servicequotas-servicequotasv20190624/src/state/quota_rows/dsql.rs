// SPDX-License-Identifier: CC0-1.0

//! Amazon Aurora DSQL's published default-quota catalog.

use super::*;

/// The resource type Amazon Aurora DSQL's per-resource quota plane applies to: the
/// cluster, as the published `QuotaContextInfo$ContextScopeType` of this service's
/// per-cluster rows names it.
const DSQL_CLUSTER_SCOPE_TYPE: &str = "AWS::DSQL::Cluster";

/// The `AWS/Usage` display name Amazon Aurora DSQL publishes its usage under, which is the
/// `Service` dimension of every metered quota of this service.
///
/// SOURCE: the `MetricDimensions` of the `UsageMetric` the recorded default-quota listing
/// of this service code carries, which name the service without the `Amazon` prefix and
/// without a space. It is the dimension VALUE a client puts in the `GetMetricData` query
/// that reads the usage, so it is this string rather than the display name the
/// integrated-service inventory reports for the code.
const DSQL_USAGE_SERVICE: &str = "AuroraDSQL";

/// The `UsageMetric` of one counted plane of this service: the `AWS/Usage`
/// `ResourceCount` series CloudWatch publishes that plane's count under.
///
/// `resource` is the series the count is published under, which is the one dimension that
/// differs between this service's metered rows; every other dimension is the class's own,
/// so one constructor fills them and two metered rows cannot drift apart.
fn dsql_resource_count(resource: &str) -> MetricInfo {
    usage_metric(
        DSQL_USAGE_SERVICE,
        &[
            ("Class", "None"),
            ("Resource", resource),
            ("Type", "Resource"),
        ],
    )
}

/// Amazon Aurora DSQL's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `dsql` service code, which states the
/// `QuotaCode` each quota is published under, the name AWS words it with, the sentence AWS
/// publishes for it, its limit, its unit, the resource plane it is counted on, the window
/// it publishes and the `AWS/Usage` series its usage is read from.
///
/// Every row is published under the `L-` code AWS mints for it, with the whole member set
/// that listing states for it — `Description`, `Period`, `QuotaContext` and `UsageMetric`
/// included, since a client that wires up a usage alarm resolves the quota to its
/// CloudWatch series and to the resource scope it applies at. The other quotas that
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
        // level. Its usage is published as a CloudWatch resource count, read over the
        // window those counts are published over (the five minutes
        // [`QuotaRow::metric`] fills in as the row's `Period`).
        quota("Connections per cluster", 10_000.0)
            .code("L-AA07A0EE")
            .adjustable_at(LEVEL_ALL, DSQL_CLUSTER_SCOPE_TYPE)
            .counted_per_resource()
            .metric(dsql_resource_count("ClusterConnectionCount"))
            .describe(
                "The maximum number of active connections per cluster that you can have \
                 in this account in the current Region.",
            ),
        // The STORAGE plane of a cluster, measured in gigabytes rather than counted: the
        // same per-cluster plane as the connection row above, so it reports the same
        // resource scope, and its own `AWS/Usage` series publishes the stored size.
        quota("Cluster size", 10_000.0)
            .code("L-9A50E9F1")
            .unit("Gigabytes")
            .adjustable_at(LEVEL_ALL, DSQL_CLUSTER_SCOPE_TYPE)
            .counted_per_resource()
            .metric(dsql_resource_count("ClusterStorageSize"))
            .describe(
                "The maximum capacity (in GB) for an Aurora DSQL cluster. This quota \
                 applies to both single-Region and multi-Region clusters.",
            ),
        // The MULTI-REGION CLUSTER plane of the account: counted account-wide per Region
        // rather than on one cluster, so it publishes no resource context, and metered by
        // its own `AWS/Usage` series. Its own published sentence is not among the data
        // available here, so the row carries none rather than one worded here.
        quota("Multi-Region clusters", 5.0)
            .code("L-DCF93F11")
            .metric(dsql_resource_count("MultiRegionClusterCount")),
    ]
}
