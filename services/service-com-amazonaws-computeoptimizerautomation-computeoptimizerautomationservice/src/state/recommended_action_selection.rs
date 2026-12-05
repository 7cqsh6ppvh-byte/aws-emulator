// SPDX-License-Identifier: CC0-1.0

//! The SELECTION over the recommended-ACTION store one request names, and what
//! makes such a selection refusable.
//!
//! The two operations that report over the recommended-action store —
//! `ListRecommendedActions`, which reports the selected actions one by one, and
//! `ListRecommendedActionSummaries`, which totals the very same set into the
//! account-wide aggregate row — select by the same three things: the retrieval
//! scope the caller's standing gives it
//! ([`ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::retrievable_actions`]),
//! the `filters` and the `organizationalUnitIds` restriction. So the selection
//! lives here once, exactly as the event selection both event operations read
//! lives in [`super::event_selection`] and the preview selection both preview
//! operations read lives in [`super::previewed_actions`], and what makes a
//! selection refusable is judged here once as well
//! ([`RecommendedActionSelection::resolve`]): a request one of the two cannot
//! evaluate is one the other cannot evaluate either, and the two cannot drift
//! apart over which actions they report, which requests they refuse or how they
//! word the refusal.

use super::{
    canonical_filters, canonical_membership, filters_violation, page_fingerprint,
    recommended_action_matches_filters, row_is_in_organizational_units,
    ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
    OrganizationHierarchy,
};
use crate::ops::types::{RecommendedAction, RecommendedActionFilter};

/// What ONE recommended-action query selects by: the request's `filters` and its
/// `organizationalUnitIds` restriction, read as the membership set the selection
/// tests against.
///
/// The filters are borrowed from the request the handler was handed, so building
/// one copies no filter and a handler keeps naming its own input members; the
/// selection is what reads them.
#[derive(Debug, Clone)]
pub struct RecommendedActionSelection<'req> {
    /// The filters every selected action must satisfy
    /// ([`recommended_action_matches_filters`]).
    filters: &'req [RecommendedActionFilter],
    /// The OUs and organization roots the request restricts the selection to, as
    /// the SET it is read by ([`canonical_membership`]), or `None` when it
    /// restricts nothing.
    organizational_unit_ids: Option<Vec<String>>,
}

impl<'req> RecommendedActionSelection<'req> {
    /// The selection a request names, or the service's report of why it cannot
    /// be evaluated — the ONE judgement both operations that report over the
    /// recommended-action store make about a request, so neither can refuse what
    /// the other serves or word one refusal differently.
    ///
    /// * a filter carrying no value states a condition nothing satisfies, and
    ///   the protocol boundary admits one ([`filters_violation`]).
    ///
    /// A request naming no filter narrows nothing and one naming no OU restricts
    /// nothing, so neither is refusable. The OU restriction is read by
    /// MEMBERSHIP — an action survives when its account sits in one of the named
    /// nodes or in a child OU of one — so it is kept as the set it names and two
    /// spellings of one restriction continue ONE page walk
    /// ([`Self::page_fingerprint`]).
    pub fn resolve(
        filters: &'req [RecommendedActionFilter],
        organizational_unit_ids: Option<&[String]>,
    ) -> Result<Self, String> {
        if let Some(report) = filters_violation(filters) {
            return Err(report);
        }
        Ok(Self {
            filters,
            organizational_unit_ids: organizational_unit_ids.map(canonical_membership),
        })
    }

    /// The fingerprint a page token of `operation` carries over this selection:
    /// the operation that issued the token and the whole query the walk was
    /// taken for — the filters AND the OU restriction, since both define the
    /// sequence a page is a window onto.
    ///
    /// What it digests is the selection as [`Self::actions`] PERFORMS it: the
    /// filters as the selection they perform ([`canonical_filters`] — every
    /// filter's values as that filter COMPARES them and as the set it tests
    /// membership of, the filters in one order, a filter spelled twice once) and
    /// the OU restriction as the membership set it is read by, so another
    /// spelling of one selection continues ONE walk, while a selection that
    /// really is different digests differently. Both operations select over the
    /// same actions by the same members, so the operation name is what keeps
    /// their walks apart ([`page_fingerprint`]).
    pub fn page_fingerprint(&self, operation: &str) -> String {
        page_fingerprint(
            operation,
            &(
                canonical_filters(self.filters),
                self.organizational_unit_ids.clone(),
            ),
        )
    }

    /// The recommended actions this selection holds, in the order the store
    /// holds them: out of the actions the caller may RETRIEVE, those belonging
    /// to an account the OU restriction covers and matching every filter.
    ///
    /// A READ throughout: it writes nothing, here or in the store it selects
    /// over.
    pub fn actions<'store>(
        &'store self,
        state: &'store ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
        hierarchy: &'store OrganizationHierarchy,
    ) -> impl Iterator<Item = &'store RecommendedAction> + 'store {
        self.actions_positioned(state, hierarchy)
            .map(|(_, action)| action)
    }

    /// As [`Self::actions`], each action with the position the store gave it, for
    /// the listing that PAGES this selection: an action that leaves the selection
    /// between two pages of one walk — in an account the caller no longer
    /// reaches, or dropped by a filter — leaves the actions after it where the
    /// walk's token already names them ([`super::resume_positioned_page`]).
    pub fn actions_positioned<'store>(
        &'store self,
        state: &'store ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
        hierarchy: &'store OrganizationHierarchy,
    ) -> impl Iterator<Item = (usize, &'store RecommendedAction)> + 'store {
        state
            .retrievable_actions_positioned(hierarchy)
            // "The response includes recommended actions for accounts in the
            // specified OUs and their child OUs": the restriction is resolved
            // through the organization, the one place this service resolves an
            // OU to the accounts beneath it.
            .filter(move |(_, action)| {
                row_is_in_organizational_units(
                    hierarchy,
                    action.account_id.as_deref(),
                    self.organizational_unit_ids.as_deref(),
                )
            })
            .filter(move |(_, action)| recommended_action_matches_filters(action, self.filters))
    }
}
