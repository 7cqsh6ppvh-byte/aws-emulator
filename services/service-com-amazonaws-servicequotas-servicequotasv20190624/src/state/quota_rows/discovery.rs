// SPDX-License-Identifier: CC0-1.0

//! AWS Application Discovery Service's published default-quota catalog.

use super::*;

/// AWS Application Discovery Service's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `discovery` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, the
/// sentence AWS publishes for it where that listing states one, its limit, its unit and
/// its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it, with the members that
/// listing states for it. The other quotas that listing carries — the ones under a code
/// whose published name and limit no source available here states — are left to the
/// default-quota-set gap rather than published under a guessed fact.
pub(in crate::state) fn discovery_quotas() -> Vec<QuotaRow> {
    vec![
        // The IMPORTED-SERVER plane of the account, which AWS publishes as adjustable,
        // beside the application plane it publishes as fixed: one service's rows differ in
        // adjustability, so each carries its own published flag. The application plane's
        // sentence states what a client can do when it reaches the quota, which is the
        // service's own published text rather than the counted phrase of the other row.
        quota("Imported servers per account", 10_000.0)
            .code("L-E92F1B88")
            .describe("The maximum number of imported servers per account."),
        quota("Applications per account", 1_000.0)
            .code("L-F2981287")
            .fixed()
            .describe(
                "The maximum number of applications per account. If you reach this quota, \
                 and want to import new applications, you can delete existing \
                 applications in the Migration Hub console or by using the \
                 DeleteApplications API action.",
            ),
        // The AGENT fleet planes of the account — the agents collecting data and the ones
        // that only heartbeat — and the server plane of ONE application: plain counts,
        // each published as NOT adjustable, which is how this service's listing publishes
        // these rows. None of their own published sentences is among the data available
        // here, so each carries none rather than one worded here.
        quota("Active agents sending data to the service", 1_000.0)
            .code("L-AD9963F2")
            .fixed(),
        quota("Inactive agents heartbeating but not collecting data", 10_000.0)
            .code("L-5BC4442B")
            .fixed(),
        quota("Servers per application", 400.0)
            .code("L-B88D303A")
            .fixed(),
    ]
}
