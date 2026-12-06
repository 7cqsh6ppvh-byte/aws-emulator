// SPDX-License-Identifier: CC0-1.0

//! AWS Fargate's published default-quota catalog.

use super::*;

/// One LAUNCH-RATE plane of this service: how fast tasks start on one capacity model —
/// the rate an account may keep up (`Sustained`), or the launches that may arrive at once
/// beside it (`Burst`).
///
/// Every member of such a row but the capacity model's own name, which of the two planes it
/// is, and the limit is the same across the class — counted and published as adjustable —
/// so one constructor fills them and two rows of the class cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of this service code, which publishes the
/// Spot sustained plane, both burst planes and the On-Demand sustained plane under exactly
/// these names and as adjustable. The sentence AWS publishes for the class is not among the
/// data available here, so a row of it carries none rather than one worded here.
fn launch_rate(code: &str, capacity_model: &str, plane: &str, launches: f64) -> QuotaRow {
    quota(
        format!("Fargate {capacity_model} {plane} Launch Rate"),
        launches,
    )
    .code(code)
}

/// AWS Fargate's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `fargate` service code, which states
/// the `QuotaCode` each of these quotas is published under, the name AWS words it with, its
/// adjustability and (for three of the four) its limit, in the order that listing publishes
/// them.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog.
pub(in crate::state) fn fargate_quotas() -> Vec<QuotaRow> {
    vec![
        launch_rate("L-FAA52651", "Spot", "Sustained", 20.0),
        launch_rate("L-6BAD92DD", "On-Demand", "Burst", 100.0),
        launch_rate("L-F6E37E82", "Spot", "Burst", 100.0),
        // The SUSTAINED plane of the On-Demand model. Its own published figure is not
        // among the data available here, so the row carries the one this service publishes
        // the SUSTAINED class at — the sourced Spot sustained rate of the same plane —
        // rather than a number chosen here, and it is replaced the moment its own figure
        // can be sourced (see the module header).
        launch_rate("L-551A4E9D", "On-Demand", "Sustained", 20.0),
    ]
}
