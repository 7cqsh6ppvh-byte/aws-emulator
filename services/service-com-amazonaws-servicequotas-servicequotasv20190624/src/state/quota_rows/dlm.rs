// SPDX-License-Identifier: CC0-1.0

//! Amazon Data Lifecycle Manager's published default-quota catalog.

use super::*;

/// Amazon Data Lifecycle Manager's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `dlm` service code, which states the
/// `QuotaCode` each quota is published under, the name AWS words it with, its limit, its
/// unit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. A quota of this service
/// whose published name or limit no source available here states is left to the
/// default-quota-set gap rather than published under a guessed fact.
pub(in crate::state) fn dlm_quotas() -> Vec<QuotaRow> {
    vec![
        // The POLICY plane of a Region, and the account plane of one sharing rule inside a
        // policy: plain counts, both published as adjustable.
        quota("Policies per Region", 100.0).code("L-5407D8DA"),
        quota("Target accounts per sharing rule", 50.0).code("L-DCA05F2F"),
    ]
}
