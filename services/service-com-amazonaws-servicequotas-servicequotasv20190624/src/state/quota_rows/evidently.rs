// SPDX-License-Identifier: CC0-1.0

//! Amazon CloudWatch Evidently's published default-quota catalog.

use super::*;

/// Amazon CloudWatch Evidently's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `evidently` service code, which states
/// the `QuotaCode` each quota is published under, the name AWS words it with and its limit,
/// in the order that listing publishes them.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all. The sentence AWS publishes for each row
/// below, and the window its event rate is measured over, are not among the data available
/// here either, so no row carries a sentence or a window worded or chosen here.
pub(in crate::state) fn evidently_quotas() -> Vec<QuotaRow> {
    vec![
        // The EVENT-INGESTION rate of the account: the requests this service takes a
        // project's events on.
        quota("Rate of PostProjectEvents requests", 1000.0).code("L-2992F357"),
        // The per-PROJECT planes: the launches and the experiments one project may hold.
        quota("Total launches per project", 500.0).code("L-63083ACB"),
        quota("Total experiments per project", 500.0).code("L-E477E349"),
        // The account's PROJECT plane.
        quota("Projects per AWS account", 50.0).code("L-B63A538F"),
    ]
}
