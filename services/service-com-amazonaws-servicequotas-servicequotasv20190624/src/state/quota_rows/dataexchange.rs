// SPDX-License-Identifier: CC0-1.0

//! AWS Data Exchange's published default-quota catalog.

use super::*;

/// AWS Data Exchange's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `dataexchange` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all.
pub(in crate::state) fn dataexchange_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONCURRENCY plane of the data-grant job kind: how many jobs of that kind may
        // be in progress at once. AWS publishes it as NOT adjustable.
        quota("Concurrent in progress jobs to create data grants", 5.0)
            .code("L-F1756D86")
            .fixed(),
        // The REVISION plane of one data set, on the S3 data-access data-set kind, which
        // AWS publishes as adjustable.
        quota("Revisions per Amazon S3 data access data set", 5.0).code("L-70B0F91E"),
    ]
}
