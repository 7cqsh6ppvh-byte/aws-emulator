// SPDX-License-Identifier: CC0-1.0

//! AWS Auto Scaling Plans' published default-quota catalog.

use super::*;

/// One PLANE of this service's catalog: how many of a thing the plane it is counted on
/// may hold.
///
/// Every member of such a row but the plane's own name and the limit is the same across
/// the class — a plain count worded with the one sentence this service publishes for the
/// class, which states the maximum number of what the row's own name names — so one
/// constructor fills it and two rows of the class cannot drift apart. The sentence is the
/// one the recorded listing states for this service's scaling-instruction row; only the
/// counted plane differs between the rows, and it is the row's own published name.
fn autoscaling_plans_plane(code: &str, quota_name: &str, limit: f64) -> QuotaRow {
    quota(quota_name, limit).code(code).describe(&format!(
        "The maximum number of {}.",
        quota_name.to_lowercase()
    ))
}

/// AWS Auto Scaling Plans' published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `autoscaling-plans` service code,
/// which states which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. The
/// descriptive stand-in this catalog used to publish the scaling-plan count under
/// (`ScalingPlansPerRegion`) is reported by that listing as a surplus entry, and the
/// quota it names is published here under `L-BD401546` instead — the rule
/// [`crate::state::descriptive_quota_code`] states: a row is published under the code
/// AWS mints for it wherever this catalog can cite that code.
pub(in crate::state) fn autoscaling_plans_quotas() -> Vec<QuotaRow> {
    vec![
        // The nested planes of a scaling plan: the configurations one scaling
        // instruction may track, and the instructions one plan may carry. AWS publishes
        // both as NOT adjustable, where the plan count below is adjustable — so a client
        // that reads adjustability to decide whether an increase can be asked for is
        // told the truth about them.
        autoscaling_plans_plane(
            "L-6538FA5E",
            "Target tracking configurations per scaling instruction",
            10.0,
        )
        .fixed(),
        autoscaling_plans_plane("L-7FAA513E", "Scaling instructions per scaling plan", 500.0)
            .fixed(),
        // The account's scaling plans themselves. The sentence the listing states for
        // this row is NOT the class sentence above: it states the account-and-Region
        // plane the plans are created on and then says what a scaling plan is, so the row
        // carries its own.
        quota("Scaling plans", 100.0)
            .code("L-BD401546")
            .describe(
                "The maximum number of scaling plans that you can create in this account \
                 in the current Region. A scaling plan tells AWS Auto Scaling how to \
                 scale a collection of resources.",
            ),
    ]
}
