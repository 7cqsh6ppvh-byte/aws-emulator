// SPDX-License-Identifier: CC0-1.0

//! Deleting an IPAM resource discovery: which discovery a delete may be asked of at all, the
//! move a delete leaves it in, and the terminal state the clock owes it.
//!
//! "Deletes an IPAM resource discovery. A resource discovery is an IPAM component that enables
//! IPAM to manage and monitor resources that belong to the owning account"
//! (`DeleteIpamResourceDiscovery`). The DEFAULT discovery of an IPAM is not one of those: "the
//! default resource discovery is the resource discovery automatically created when you create
//! an IPAM" ([`IpamResourceDiscovery`]`$IsDefault`), so it lives and goes with that IPAM
//! ([`ComAmazonawsEc2Amazonec2State::remove_ipam`]) rather than on its own.
//!
//! The record is left in the transient `delete-in-progress` state the
//! `IpamResourceDiscoveryState` catalog carries and the clock owes it `delete-complete` one
//! [`TRANSITION_DELAY`] later
//! ([`ComAmazonawsEc2Amazonec2State::ipam_resource_discovery_delete_complete_at`]) — the same
//! arrangement, on the same clock, as the IPAM POOL's two delete states
//! ([`ComAmazonawsEc2Amazonec2State::begin_ipam_pool_deletion`]), because this resource's
//! state catalog carries that same pair and so a deleted discovery still has a state to
//! report.
//!
//! An association made against the discovery STAYS: "`not-found` - Connection or permissions
//! required to read the results of the resource discovery are broken. This may happen if the
//! owner of the resource discovery stopped sharing it or deleted the resource discovery"
//! (`IpamResourceDiscoveryAssociation$ResourceDiscoveryStatus`) is what an association of a
//! deleted discovery reports, which the describe derives from the discovery's own state — so
//! deleting a discovery is not a disassociation and does not change what an IPAM is
//! associated with.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there.

use super::*;

/// A resource discovery whose deletion has been asked for and has not settled yet: the
/// `IpamResourceDiscoveryState` enum's `delete-in-progress` member
/// (`smithy_query(query="shape",shape="IpamResourceDiscoveryState")`), which is what
/// `DeleteIpamResourceDiscovery` answers with.
pub const IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS: &str = "delete-in-progress";

/// The state that enum reaches once the deletion has settled: `delete-complete`, which the
/// clock owes a [`IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS`] discovery one
/// [`TRANSITION_DELAY`] after the call that deleted it.
pub const IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE: &str = "delete-complete";

/// Whether `discovery` has had its deletion asked for already — either delete state counts, so
/// no path restarts the clock on a discovery that is on its way out or already gone.
///
/// The one definition of "this resource discovery is being deleted", read by the delete that
/// refuses a second one.
pub fn ipam_resource_discovery_is_deleting(discovery: &IpamResourceDiscovery) -> bool {
    matches!(
        discovery.state.as_deref(),
        Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS)
            | Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE)
    )
}

/// Whether `discovery` is the one an IPAM came up with: "defines if the resource discovery is
/// the default. The default resource discovery is the resource discovery automatically created
/// when you create an IPAM" (`IpamResourceDiscovery$IsDefault`).
///
/// The one definition of that question, so the delete that refuses a default discovery and the
/// writers that mark one ([`ComAmazonawsEc2Amazonec2State::insert_ipam`] for the default,
/// [`ComAmazonawsEc2Amazonec2State::insert_ipam_resource_discovery`] for a caller's) cannot
/// disagree about which discoveries are default — the same contract
/// [`ipam_scope_is_default`] has for an IPAM's default scopes.
pub fn ipam_resource_discovery_is_default(discovery: &IpamResourceDiscovery) -> bool {
    discovery.is_default.unwrap_or(false)
}

impl ComAmazonawsEc2Amazonec2State {
    /// Start deleting the IPAM resource discovery `discovery_id` names, and answer it as the
    /// store then holds it — `None` when the account holds no such discovery.
    ///
    /// The discovery is left in the TRANSIENT
    /// [`IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS`] state with the clock owing it
    /// [`IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE`] one [`TRANSITION_DELAY`] later
    /// ([`Self::ipam_resource_discovery_delete_complete_at`], applied by
    /// [`Self::materialize_due_transitions`]) — the same arrangement, on the same clock, as the
    /// `create-in-progress` the discovery started in, so a caller reading straight back still
    /// sees the delete under way. The span is never zero and nothing is slept for.
    ///
    /// Any move the clock still owed this discovery is superseded: a discovery on its way out
    /// is not going to land in the state its creation or a modification of it was moving it to.
    ///
    /// The record STAYS in the store, because a discovery in either delete state still has a
    /// state to report — so its caller-chosen bytes stay charged to the store's budget, which
    /// still holds them, exactly as [`Self::begin_ipam_pool_deletion`] keeps a deleted pool's.
    pub fn begin_ipam_resource_discovery_deletion(
        &mut self,
        discovery_id: &str,
    ) -> Option<IpamResourceDiscovery> {
        let discovery = self.ipam_resource_discoveries.get_mut(discovery_id)?;
        discovery.state = Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS.to_string());
        let view = discovery.clone();
        self.ipam_resource_discovery_create_complete_at
            .remove(discovery_id);
        self.ipam_resource_discovery_modify_complete_at
            .remove(discovery_id);
        self.ipam_resource_discovery_delete_complete_at
            .insert(discovery_id.to_string(), Instant::now() + TRANSITION_DELAY);
        Some(view)
    }

    /// Apply the terminal state the clock owes a deleted IPAM resource discovery, as of `now`.
    ///
    /// A discovery a `DeleteIpamResourceDiscovery` left `delete-in-progress` had reached
    /// [`IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE`] at the instant that call recorded for
    /// it, whether or not anybody called again — so the move is applied from
    /// [`Self::materialize_due_transitions`], its one caller, before anything reads the store,
    /// exactly as the pool's and the prefix list resolver's delete moves are.
    pub(super) fn materialize_due_ipam_resource_discovery_deletions(&mut self, now: Instant) {
        let discoveries = &mut self.ipam_resource_discoveries;
        self.ipam_resource_discovery_delete_complete_at
            .retain(|discovery_id, due_at| {
                if now < *due_at {
                    return true;
                }
                if let Some(discovery) = discoveries.get_mut(discovery_id) {
                    if discovery.state.as_deref()
                        == Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS)
                    {
                        discovery.state =
                            Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE.to_string());
                    }
                }
                // The transition is applied once; nothing is owed on this discovery any more.
                false
            });
    }
}
