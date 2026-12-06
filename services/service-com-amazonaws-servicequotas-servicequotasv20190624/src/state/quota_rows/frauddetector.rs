// SPDX-License-Identifier: CC0-1.0

//! Amazon Fraud Detector's published default-quota catalog.

use super::*;

/// Amazon Fraud Detector's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `frauddetector` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and its adjustability, in the order that listing publishes them. This service
/// publishes every one of these planes as a quota that cannot be raised.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all. The sentence AWS publishes for each row
/// below is not among the data available here either, so each carries none rather than one
/// worded here.
pub(in crate::state) fn frauddetector_quotas() -> Vec<QuotaRow> {
    // Every plane this service publishes below is published as one that cannot be raised,
    // so the one builder of the class fills that member for all of them.
    let fixed_plane = |code: &str, name: &str, limit: f64| quota(name, limit).code(code).fixed();
    vec![
        // The account's rule-engine planes: the outcomes a rule may return, the detectors
        // that hold the rules, and the rules themselves.
        fixed_plane("L-A8E1A12A", "Outcomes per account", 5000.0),
        fixed_plane("L-EB925C6F", "Detectors per account", 100.0),
        // The VERSIONS of ONE model, counted on the model rather than on the account.
        fixed_plane("L-17F80A78", "Versions per model", 200.0),
        fixed_plane("L-4CB84A5D", "Rules per account", 5000.0),
        // The TRAINING plane: how many model trainings run at once.
        fixed_plane("L-9729D5BB", "Total concurrent training jobs", 3.0),
    ]
}
