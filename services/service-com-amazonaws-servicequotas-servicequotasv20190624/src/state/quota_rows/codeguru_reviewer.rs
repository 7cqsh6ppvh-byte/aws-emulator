// SPDX-License-Identifier: CC0-1.0

//! Amazon CodeGuru Reviewer's published default-quota catalog.

use super::*;

/// Amazon CodeGuru Reviewer's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `codeguru-reviewer` service code,
/// which states the `QuotaCode` the code-review plane is published under, the name AWS
/// words it with, its limit, its unit, its adjustability and the sentence AWS publishes
/// for it.
///
/// The row is published under the `L-` code AWS mints for it. A quota of this service
/// whose own published facts no source available here states is left to the
/// default-quota-set gap rather than published under a guessed fact, the way
/// [`super::access_analyzer_quotas`] leaves the rest of that service's catalog: a code
/// identifies ONE quota, so a row this catalog cannot cite is not published at all.
pub(in crate::state) fn codeguru_reviewer_quotas() -> Vec<QuotaRow> {
    vec![
        // The CODE-REVIEW plane of the account: the reviews this service runs for an
        // account in a Region over one month, counted rather than measured, published as
        // adjustable and not counted account-wide. The window the sentence names is part
        // of the quota's own published text rather than a `Period`: the listing publishes
        // this row with no window of its own.
        quota("Allowed Code Reviews", 5000.0)
            .code("L-F5129FC6")
            .describe(
                "The maximum number of code reviews per account per month in the current \
                 region.",
            ),
    ]
}
