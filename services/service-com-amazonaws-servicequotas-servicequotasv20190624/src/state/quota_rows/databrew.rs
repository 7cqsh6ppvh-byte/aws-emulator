// SPDX-License-Identifier: CC0-1.0

//! AWS Glue DataBrew's published default-quota catalog.

use super::*;

/// AWS Glue DataBrew's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `databrew` service code, which
/// states which quota each `QuotaCode` names and the limit published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. The rest
/// of that listing's codes — the ones whose published quota name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of
/// that service's catalog, and the sentences this service words its rows with are not
/// available here either, so the rows publish none.
///
/// The RULESET planes are two: the rulesets of ONE dataset and the rulesets of the whole
/// account, published under codes of their own with their own limits, so neither is read
/// off the other.
pub(in crate::state) fn databrew_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Jobs per AWS account", 100.0).code("L-0D2C4DFC"),
        quota("Rulesets per dataset", 10.0).code("L-131D2768"),
        quota("Rulesets per AWS account", 100.0).code("L-955A1FA6"),
        quota("Schedules per AWS account", 10.0).code("L-BF3E0A94"),
        quota("Recipes per AWS account", 500.0).code("L-EE2782A4"),
    ]
}
