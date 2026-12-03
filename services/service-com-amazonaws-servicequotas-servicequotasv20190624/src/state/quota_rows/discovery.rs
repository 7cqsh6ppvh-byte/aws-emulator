// SPDX-License-Identifier: CC0-1.0

//! AWS Application Discovery Service's published default-quota catalog.

use super::*;

/// AWS Application Discovery Service's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `discovery` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact.
pub(in crate::state) fn discovery_quotas() -> Vec<QuotaRow> {
    vec![
        // The IMPORTED-SERVER plane of the account, which AWS publishes as adjustable,
        // beside the application plane it publishes as fixed: one service's rows differ in
        // adjustability, so each carries its own published flag.
        quota("Imported servers per account", 10_000.0).code("L-E92F1B88"),
        quota("Applications per account", 1_000.0)
            .code("L-F2981287")
            .fixed(),
    ]
}
