// SPDX-License-Identifier: CC0-1.0

//! AWS DataSync's published default-quota catalog.

use super::*;

/// AWS DataSync's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `datasync` service code, which states
/// the `QuotaCode` each quota is published under, the name AWS words it with, its limit,
/// its unit and the window a rate is measured over.
///
/// Every row is published under the `L-` code AWS mints for it, which is why the
/// descriptive stand-in this catalog once carried for the task plane is gone: the plane is
/// published under AWS's own code here instead (see `src/state.rs::descriptive_quota_code`
/// for the rule, and `seed_quota_catalog` for the evidence that the stand-in is a surplus
/// entry). The other quotas that listing carries — the ones under a code whose published
/// name and limit no source available here states — are left to the default-quota-set gap
/// rather than published under a guessed fact.
pub(in crate::state) fn datasync_quotas() -> Vec<QuotaRow> {
    vec![
        // The one RATE this service publishes: the throughput one task may transfer at,
        // measured in gigabits over a one-second window rather than counted.
        quota("Throughput per task", 10.0)
            .code("L-1FEC79AD")
            .unit("Gigabits")
            .period(1, "SECOND"),
        // The TASK plane of the account, and the file plane of ONE task: plain counts,
        // each published as adjustable the way this service publishes its throughput
        // plane.
        quota("Tasks", 100.0).code("L-74E04279"),
        quota("Files per task", 25_000_000.0).code("L-DF42D66D"),
    ]
}
