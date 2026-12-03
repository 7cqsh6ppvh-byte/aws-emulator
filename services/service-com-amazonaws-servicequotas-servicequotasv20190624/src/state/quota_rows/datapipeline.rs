// SPDX-License-Identifier: CC0-1.0

//! AWS Data Pipeline's published default-quota catalog.

use super::*;

/// AWS Data Pipeline's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `datapipeline` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog.
pub(in crate::state) fn datapipeline_quotas() -> Vec<QuotaRow> {
    vec![
        // The FIELD-size plane of a pipeline definition, counted in UTF-8 bytes and
        // published as NOT adjustable. The row carries the unit this service publishes the
        // plane with: the measure is stated in the quota's own name, so the listing reports
        // the count as unitless rather than under a byte unit.
        quota("Number of UTF8 bytes per field", 10_240.0)
            .code("L-F1DEF7D4")
            .fixed(),
        // The ACTIVE-INSTANCE plane of one pipeline object, which AWS publishes as
        // adjustable.
        quota("Number of active instances per object", 5.0).code("L-38666D85"),
    ]
}
