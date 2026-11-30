// SPDX-License-Identifier: CC0-1.0

//! Amazon Connect outbound campaigns' published default-quota catalog.

use super::*;

/// Amazon Connect outbound campaigns' published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `connect-campaigns` service code,
/// which states which quota each `QuotaCode` names and the limit published under it.
///
/// Both rows are published under the `L-` code AWS mints for them, in code order: the
/// campaigns of an instance that may be ACTIVE at once, and the total an instance may
/// hold — two planes of one instance, each with its own published limit, so neither is
/// read off the other.
///
/// The sentences this service publishes for its rows are not among the data available
/// here, so the rows publish none rather than wording of this catalog's own.
pub(in crate::state) fn connect_campaigns_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Total campaigns per instance", 500.0).code("L-31C1321D"),
        quota("Active campaigns per instance", 50.0).code("L-7F7B4C39"),
    ]
}
