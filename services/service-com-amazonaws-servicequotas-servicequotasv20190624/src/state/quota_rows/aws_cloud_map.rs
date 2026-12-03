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
/// reason [`super::aws_mcp_quotas`] leaves its own rate rows unmetered.
///
/// Each row publishes the sentence this service words that quota with: the three
/// discovery rates are worded as the rate one account may call that operation at, so one
/// constructor words them ([`discovery_rate_sentence`]), and the counted planes are
/// worded per plane — the per-NAMESPACE plane by the SERVICE INSTANCES it may hold, the
/// per-service plane by the instances registered under one service, each as the recorded
/// listing words that plane.
pub(in crate::state) fn aws_cloud_map_quotas() -> Vec<QuotaRow> {
    vec![
        // The revision-aware discovery call has a rate of its own, beside the two planes
        // of the plain discovery call below. Its name states no steady/burst plane, so its
        // sentence words the rate without one.
        quota("DiscoverInstancesRevision operation per account rate", 3000.0)
            .code("L-0BA10AAE")
            .describe(&discovery_rate_sentence("", "DiscoverInstancesRevision")),
        // The namespace plane of a Region: a plain count rather than a rate.
        quota("Namespaces per Region", 50.0)
            .code("L-0FE3F50E")
            .describe("The maximum number of namespaces that you can create per Region."),
        // The instance planes of this service: counted per SERVICE and, further down,
        // per NAMESPACE, which is why the two carry their own limits. AWS publishes the
        // per-service plane as fixed, so no client is told an increase may be asked for.
        quota("Instances per service", 1000.0)
            .code("L-2DA90E5C")
            .fixed()
            .describe(
                "The maximum number of instances that you can register in a Region using \
                 the same service.",
            ),
        // Discovery is published as two planes of one call: the rate an account may KEEP
        // UP, and the burst allowance of requests that may arrive at once above it, which
        // is why the burst value is the larger of the two.
        quota("DiscoverInstances operation per account steady rate", 1000.0)
            .code("L-514A639A")
            .describe(&discovery_rate_sentence("steady ", "DiscoverInstances")),
        quota("DiscoverInstances operation per account burst rate", 2000.0)
            .code("L-76CF203B")
            .describe(&discovery_rate_sentence("burst ", "DiscoverInstances")),
        // The ATTRIBUTE plane of one registered instance, which is a count of the
        // instance's own custom attributes rather than of instances. AWS publishes it as
        // fixed, the way it publishes the per-service instance plane above, and words it
        // by what may be specified when the instance is registered.
        quota("Custom attributes per instance", 30.0)
            .code("L-D589BB26")
            .fixed()
            .describe(
                "The maximum number of custom attributes that you can specify when you \
                 register an instance.",
            ),
        // The per-NAMESPACE instance plane, at the limit AWS publishes for it, worded by
        // the SERVICE INSTANCES one namespace may hold — its own sentence rather than the
        // per-service plane's, which names the service instead of the namespace.
        quota("Instances per namespace", 2000.0)
            .code("L-D95E8A57")
            .describe(
                "The maximum number of service instances that you can register using the \
                 same namespace.",
            ),
    ]
}

/// The sentence this service publishes for a DISCOVERY-call rate: how fast one account
/// may call that operation, on the plane (`steady `, `burst ` or none) the row names.
///
/// The rate rows of this service are one class worded one way, so the sentence is built
/// here once rather than restated per row, and `plane` carries its own trailing space so
/// a row that publishes no plane of its own reads as the plain rate.
fn discovery_rate_sentence(plane: &str, operation: &str) -> String {
    format!("The maximum {plane}rate to call {operation} operation from a single account.")
}
