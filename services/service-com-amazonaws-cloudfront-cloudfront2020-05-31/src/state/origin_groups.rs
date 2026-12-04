// SPDX-License-Identifier: CC0-1.0

//! The ORIGIN GROUPS a distribution's configuration states: the members the service supplies
//! on one, which is what a create echoes and every later read reports.
//!
//! The same rule [`super::resolve_distribution_config`] states for the configuration as a
//! whole, over the one list it reaches that resolved nothing of its own: a member a request
//! leaves out is not unset on the stored group — it takes the value the service applies, and
//! the distribution then runs under, and reports, the resolved group.

use super::*;

/// Resolve the members the service supplies on a distribution's `OriginGroups` wrapper: the
/// wrapper's own `Items`, each group walked through [`resolve_origin_group`].
///
/// The wrapper itself is supplied by [`super::resolve_distribution_config`] — an absent one
/// is a configuration stating no origin group, which is the wrapper stating `Quantity` 0 —
/// and an absent `Items` stays absent for the same reason a listing that selects nothing
/// reports no `Items`.
pub fn resolve_origin_groups(mut groups: OriginGroups) -> OriginGroups {
    if let Some(items) = groups.items.take() {
        groups.items = Some(items.into_iter().map(resolve_origin_group).collect());
    }
    groups
}

/// Resolve the members the service supplies on ONE origin group.
///
/// `SelectionCriteria` is "the selection criteria for the origin group", and every origin
/// group is selected under one of the two the `OriginGroupSelectionCriteria` enum admits
/// (`smithy_query(query="shape",shape="OriginGroupSelectionCriteria")`): a group that names
/// none does plain failover selection, which is the value named for it
/// ([`DEFAULT_ORIGIN_GROUP_SELECTION_CRITERIA`]). `Id`, `FailoverCriteria` and `Members` are
/// required, so nothing is supplied for them.
pub fn resolve_origin_group(mut group: OriginGroup) -> OriginGroup {
    group.selection_criteria = Some(
        group
            .selection_criteria
            .unwrap_or_else(|| DEFAULT_ORIGIN_GROUP_SELECTION_CRITERIA.to_string()),
    );
    group
}

/// `OriginGroup$SelectionCriteria` for an origin group that names none: the criteria whose
/// name says it is the one a group is selected under unless the configuration chooses the
/// other, and the first value the model's `OriginGroupSelectionCriteria` enum declares —
/// plain failover from the primary origin to the secondary one, which is what an origin group
/// stating only its failover criteria describes. Recorded behaviour: the member is reported
/// on a group created without it.
pub const DEFAULT_ORIGIN_GROUP_SELECTION_CRITERIA: &str = "default";
