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
/// off the other. The same holds of the JOB planes: the jobs an account may define and the
/// jobs it may have running at once are separate quotas under separate codes.
pub(in crate::state) fn databrew_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Jobs per AWS account", 100.0).code("L-0D2C4DFC"),
        quota("Rulesets per dataset", 10.0).code("L-131D2768"),
        // The PROJECTS an account may have open at once, under the code the recorded
        // listing binds that plane to. That listing does not state the plane's limit, so
        // the row carries the limit this service publishes for the CLASS — a concurrency
        // plane of the account, as the concurrent-jobs plane (`L-935D4120`) carries it —
        // rather than a figure chosen here, and is replaced the moment its own figure can
        // be sourced.
        quota("Open projects per AWS account", 10.0).code("L-5748848E"),
        // The RULES one ruleset may hold, under the code the recorded listing binds that
        // plane to, at the limit and with the adjustability it states for it.
        quota("Rules per ruleset", 100.0).code("L-640ABD4F"),
        // The jobs an account may have RUNNING AT ONCE, beside the jobs it may define
        // (`L-0D2C4DFC`): a concurrency plane of its own, under the code the recorded
        // listing binds it to and at the limit it states for it.
        quota("Concurrent jobs per AWS account", 10.0).code("L-935D4120"),
        quota("Rulesets per AWS account", 100.0).code("L-955A1FA6"),
        quota("Schedules per AWS account", 10.0).code("L-BF3E0A94"),
        quota("Recipes per AWS account", 500.0).code("L-EE2782A4"),
    ]
}
