// SPDX-License-Identifier: CC0-1.0

//! AWS Entity Resolution's published default-quota catalog.

use super::*;

/// AWS Entity Resolution's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `entityresolution` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and its adjustability, in the order that listing publishes them.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all. The sentence AWS publishes for each of the
/// rows below is not among the data available here either, so each carries none rather than
/// one worded here.
pub(in crate::state) fn entityresolution_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONCURRENCY planes of this service's two kinds of job, both published as
        // quotas that cannot be raised: one job of each kind runs at a time.
        quota("Concurrent matching jobs", 1.0)
            .code("L-6FC8FD6D")
            .fixed(),
        quota("Concurrent ID mapping jobs", 1.0)
            .code("L-0A2F654F")
            .fixed(),
        // The account's SCHEMA MAPPINGS, and the records ONE rule-based matching workflow
        // may take in: both published as adjustable.
        quota("Schema mappings", 50.0).code("L-00E43259"),
        quota("Records per rule-based matching workflow", 100_000_000.0).code("L-C5007B10"),
    ]
}
