// SPDX-License-Identifier: CC0-1.0

//! AWS Elastic Disaster Recovery's published default-quota catalog.

use super::*;

/// One published plane of this service: a count, worded with the published name as its own
/// sentence.
///
/// This service publishes each quota's `Description` as the quota's NAME, verbatim —
/// capitalisation and all — rather than as a sentence of its own, so one constructor fills
/// the whole catalog and a row's sentence cannot drift from the name it belongs to. The
/// class is published as NOT adjustable; a row AWS publishes as adjustable says so itself
/// ([`QuotaRow::adjustable`]).
///
/// SOURCE: the recorded default-quota listing of this service code, which states that same
/// string as the name and as the sentence of the job-concurrency row and of the
/// source-server row of the account.
fn drs_plane(code: &str, name: &'static str, value: f64) -> QuotaRow {
    quota(name, value).code(code).fixed().describe(name)
}

/// AWS Elastic Disaster Recovery's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `drs` service code, which states the
/// `QuotaCode` each quota is published under, the name AWS words it with, the sentence AWS
/// publishes for it, its limit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it, under the name it words
/// the plane with — reproduced with its own capitalisation, since the name is what a
/// client matching on `QuotaName` finds the quota by, and it is this service's published
/// sentence too ([`drs_plane`]). The other quotas that listing carries — the ones under a
/// code whose published name and limit no source available here states — are left to the
/// default-quota-set gap rather than published under a guessed fact.
pub(in crate::state) fn drs_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONCURRENCY plane of the service's jobs, which AWS publishes as NOT
        // adjustable.
        drs_plane("L-D88FAC3A", "Concurrent jobs in progress", 20.0),
        // The SOURCE-SERVER planes: the servers an account may hold, which AWS publishes
        // as adjustable, the replicating subset of them, and the servers all jobs together
        // may carry.
        drs_plane("L-E28BE5E0", "Max Total source servers Per AWS Account", 4_000.0).adjustable(),
        drs_plane(
            "L-C1D14A2B",
            "Max Total replicating source servers Per AWS Account",
            300.0,
        ),
        drs_plane("L-05AFA8C6", "Max source servers in all Jobs", 500.0),
        // The SOURCE-NETWORK plane of the account, which AWS publishes as adjustable, and
        // the launch-configuration-template plane beside it.
        drs_plane(
            "L-4B0323BD",
            "Max number of source networks per AWS account",
            100.0,
        )
        .adjustable(),
        drs_plane(
            "L-1F3FAE4D",
            "Max number of launch configuration templates per AWS account",
            1.0,
        ),
    ]
}
