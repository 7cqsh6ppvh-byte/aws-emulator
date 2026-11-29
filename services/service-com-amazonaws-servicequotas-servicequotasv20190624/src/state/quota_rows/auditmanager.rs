// SPDX-License-Identifier: CC0-1.0

//! AWS Audit Manager's published default-quota catalog.

use super::*;

/// One PLANE of this service's account-and-Region catalog: how many of a thing the
/// account may hold in one Region.
///
/// Every member of such a row but the plane's own name and the limit is the same across
/// the class — a plain count, published as adjustable, and worded with the one sentence
/// this service publishes for the class, which names what is counted and states the
/// account-and-Region plane it is counted on — so one constructor fills it and two rows
/// of the class cannot drift apart. The sentence is the one the recorded listing states
/// for this service's custom-control and running-assessment rows; only the counted plane
/// differs between the rows, and it is the row's own published name.
fn auditmanager_plane(code: &str, quota_name: &str, limit: f64) -> QuotaRow {
    quota(quota_name, limit).code(code).describe(&format!(
        "The maximum number of {} per account per region",
        quota_name.to_lowercase()
    ))
}

/// AWS Audit Manager's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `auditmanager` service code, which
/// states which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order.
pub(in crate::state) fn auditmanager_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONTROL planes: the account's own controls, and how many of them one
        // framework may hold.
        auditmanager_plane("L-0255B75F", "Custom controls", 500.0),
        auditmanager_plane("L-724DD74D", "Controls per framework", 1400.0),
        // The FRAMEWORK plane of the account.
        auditmanager_plane("L-8935A6F1", "Custom frameworks", 100.0),
        // The assessment planes: how many assessments may be RUNNING at once, and the
        // accounts in scope counted across every assessment of the account rather than
        // per assessment.
        auditmanager_plane("L-92B50F18", "Running assessments", 100.0),
        // The in-scope account plane, counted across every assessment of the account
        // rather than per assessment. The sentence the recorded listing states for it is
        // NOT the class sentence above: this plane is counted across the Region's
        // assessments rather than per account per Region, and the sentence states that
        // Region plane alone, so the row carries its own.
        quota("Accounts in scope across all assessments", 250.0)
            .code("L-BEA222D4")
            .describe(
                "The maximum number of accounts in scope across all assessments per region",
            ),
    ]
}
