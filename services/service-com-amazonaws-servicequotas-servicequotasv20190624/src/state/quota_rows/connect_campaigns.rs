// SPDX-License-Identifier: CC0-1.0

//! Amazon Connect outbound campaigns' published default-quota catalog.

use super::*;

/// Amazon Connect outbound campaigns' published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `connect-campaigns` service code,
/// which states which quota each `QuotaCode` names, the limit published under it and the
/// sentence it is worded with.
///
/// Both rows are published under the `L-` code AWS mints for them, in code order: the
/// campaigns of an instance that may be ACTIVE at once, and the total an instance may
/// hold — two planes of one instance, each with its own published limit, so neither is
/// read off the other. Both sentences name the plane and then the instance the campaigns
/// are configured on ([`campaigns_per_instance_sentence`]), and this service publishes
/// them without a closing period.
pub(in crate::state) fn connect_campaigns_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Total campaigns per instance", 500.0)
            .code("L-31C1321D")
            .describe(&campaigns_per_instance_sentence("total number of campaigns")),
        quota("Active campaigns per instance", 50.0)
            .code("L-7F7B4C39")
            .describe(&campaigns_per_instance_sentence("number of active campaigns")),
    ]
}

/// The sentence this service publishes for one of its campaign planes: the plane counted,
/// and the Amazon Connect instance an account configures those campaigns on.
///
/// Both planes are worded alike, so the shared half is stated here once and neither row's
/// sentence can drift from the other's.
fn campaigns_per_instance_sentence(plane: &str) -> String {
    format!("The maximum {plane} that an AWS account can configure per Connect instance")
}
