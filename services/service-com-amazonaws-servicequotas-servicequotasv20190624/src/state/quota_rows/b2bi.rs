// SPDX-License-Identifier: CC0-1.0

//! B2B Data Interchange's published default-quota catalog.

use super::*;

/// One resource plane of this service: how many of one of its resources the account may
/// hold.
///
/// Every member of such a row but the resource's own name and the limit is the same
/// across the class — a plain count, published as adjustable, and worded with the one
/// sentence this service publishes for the class, which names the resource the way the
/// row's own name does — so one constructor fills it and two rows of the class cannot
/// drift apart. The sentence is the one the recorded listing states for each of this
/// service's four rows.
fn b2bi_resource_plane(code: &str, quota_name: &str, limit: f64) -> QuotaRow {
    quota(quota_name, limit)
        .code(code)
        .describe(&format!("Maximum number of {quota_name}."))
}

/// B2B Data Interchange's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `b2bi` service code, which states
/// which quota each `QuotaCode` names and the default published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order — case 1
/// of the rule [`crate::state::descriptive_quota_code`] states. The profile row this
/// catalog used to publish under the code the service's OWN
/// `ServiceQuotaExceededException` reports (`ProfilesPerAccount`, case 2 of that rule) is
/// reported by that listing as a surplus entry: AWS publishes that quota under
/// `L-05F6A9EF`, so the account's profile limit is published under that code here and
/// the service-cited stand-in is not published at all.
///
/// The profile limit is also documented: `CreateProfile` in the b2bi model states "You
/// can have up to five customer profiles, each representing a distinct private network",
/// and the b2bi emulator enforces exactly this number. No cross-crate dependency links
/// the two, so keep it in step with `MAX_PROFILES_PER_ACCOUNT` in
/// `services/service-com-amazonaws-b2bi-b2bi/src/state.rs` (each side has a test pinning
/// it).
pub(in crate::state) fn b2bi_quotas() -> Vec<QuotaRow> {
    vec![
        // The account's own resource planes, one row per resource the service creates,
        // each with the sentence the recorded listing states for it: this service words
        // a resource plane as the maximum number of that resource, named as the row
        // names it.
        b2bi_resource_plane("L-05F6A9EF", "Profiles", 5.0),
        b2bi_resource_plane("L-19B5E505", "Capabilities", 100.0),
        b2bi_resource_plane("L-CD5D2786", "Partnerships", 700.0),
        b2bi_resource_plane("L-E15C983E", "Transformers", 500.0),
    ]
}
