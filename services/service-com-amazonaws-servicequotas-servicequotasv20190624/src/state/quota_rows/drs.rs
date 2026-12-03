// SPDX-License-Identifier: CC0-1.0

//! AWS Elastic Disaster Recovery's published default-quota catalog.

use super::*;

/// AWS Elastic Disaster Recovery's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `drs` service code, which states the
/// `QuotaCode` each quota is published under, the name AWS words it with, its limit and
/// its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact.
pub(in crate::state) fn drs_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONCURRENCY plane of the service's jobs, which AWS publishes as NOT
        // adjustable.
        quota("Concurrent jobs in progress", 20.0)
            .code("L-D88FAC3A")
            .fixed(),
        // The SOURCE-SERVER plane of the account, which AWS publishes as adjustable, under
        // the name it words the plane with — reproduced with its own capitalisation, since
        // the name is what a client matching on `QuotaName` finds the quota by.
        quota("Max Total source servers Per AWS Account", 4_000.0).code("L-E28BE5E0"),
    ]
}
