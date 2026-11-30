// SPDX-License-Identifier: CC0-1.0

//! AWS Cloud Map's published default-quota catalog.

use super::*;

/// AWS Cloud Map's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `AWSCloudMap` service code, which
/// states which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order, and the
/// whole set that listing carries is served: the instance planes of a service and of a
/// namespace (`L-2DA90E5C`, `L-D95E8A57`) and the attribute plane of ONE instance
/// (`L-D589BB26`) are published beside the discovery rates, each with the limit AWS
/// publishes for that plane rather than one borrowed from a neighbour. The per-service
/// instance plane and the per-instance attribute plane are the two rows this service
/// publishes as NOT adjustable; the rest take the adjustable shape most published quotas
/// have.
///
/// The discovery rows are RATES, and the window and `AWS/Usage` dimensions AWS meters
/// them with are not among the data available here, so they publish neither a `Period`
/// nor a `UsageMetric` rather than members this catalog would be guessing at — the same
/// reason [`super::aws_mcp_quotas`] leaves its own rate rows unmetered. The sentences
/// this service publishes for its rows are not among that data either, so every row
/// publishes none rather than wording of this catalog's own.
pub(in crate::state) fn aws_cloud_map_quotas() -> Vec<QuotaRow> {
    vec![
        // The revision-aware discovery call has a rate of its own, beside the two planes
        // of the plain discovery call below.
        quota("DiscoverInstancesRevision operation per account rate", 3000.0)
            .code("L-0BA10AAE"),
        // The namespace plane of a Region: a plain count rather than a rate.
        quota("Namespaces per Region", 50.0).code("L-0FE3F50E"),
        // The instance planes of this service: counted per SERVICE and, further down,
        // per NAMESPACE, which is why the two carry their own limits. AWS publishes the
        // per-service plane as fixed, so no client is told an increase may be asked for.
        quota("Instances per service", 1000.0)
            .code("L-2DA90E5C")
            .fixed(),
        // Discovery is published as two planes of one call: the rate an account may KEEP
        // UP, and the burst allowance of requests that may arrive at once above it, which
        // is why the burst value is the larger of the two.
        quota("DiscoverInstances operation per account steady rate", 1000.0)
            .code("L-514A639A"),
        quota("DiscoverInstances operation per account burst rate", 2000.0)
            .code("L-76CF203B"),
        // The ATTRIBUTE plane of one registered instance, which is a count of the
        // instance's own custom attributes rather than of instances. AWS publishes it as
        // fixed, the way it publishes the per-service instance plane above.
        quota("Custom attributes per instance", 30.0)
            .code("L-D589BB26")
            .fixed(),
        quota("Instances per namespace", 2000.0).code("L-D95E8A57"),
    ]
}
