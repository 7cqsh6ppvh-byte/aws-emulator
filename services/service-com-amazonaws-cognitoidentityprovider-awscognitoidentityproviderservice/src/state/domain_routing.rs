// SPDX-License-Identifier: CC0-1.0

//! WHERE a user pool's hosted domain may send its traffic: the Regions a
//! `Routing` configuration may name, and the one sentence a configuration naming
//! another Region is refused with.
//!
//! `RoutingType` "specifies routing configuration for user pool domains. Contains
//! failover settings for multi-region deployments", and its `Failover` names "the
//! secondary Amazon Web Services Region to use for failover when the primary
//! region becomes unavailable" (`FailoverType.SecondaryRegion` in this service's
//! model). A Region can only take that traffic while the pool is SERVING requests
//! there, which is a Region the pool reports a replica `ACTIVE` in — "`ACTIVE`:
//! The replica is available for both end-user and administrator operations"
//! (`UserPoolReplicaType.Status`) — so a configuration naming any other Region
//! asks for a failover nothing could answer: it is refused as a bad parameter
//! ([`region_not_active_message`]) and nothing of the request is applied.
//!
//! The Regions a pool is active in are read through the same reader
//! `ListUserPoolReplicas` renders ([`UserPool::to_replica_in`]), so the Region a
//! refusal reports as inactive is exactly the Region that listing does not report
//! as `ACTIVE`.
//!
//! A child module of [`super`] rather than more of `state.rs`: which Regions a
//! domain may route to is one concern, asked by every operation that writes a
//! domain's `Routing`.

use super::*;

/// The sentence a `Routing` naming a Region the pool is not active in is refused
/// with. Its one variable part is that Region — the value the request carried in
/// `Routing.Failover.SecondaryRegion` — and nothing else of the request, the pool
/// or its replicas is quoted into it.
#[must_use]
pub fn region_not_active_message(region: &str) -> String {
    format!("Region {region} is not active for the user pool")
}

impl UserPool {
    /// Whether this pool is ACTIVE in `region` as of `now`: the status the pool's
    /// replica there reports is [`REPLICA_STATUS_ACTIVE`].
    ///
    /// Read through [`UserPool::to_replica_in`], the one reader
    /// `ListUserPoolReplicas` renders a Region's entry from, so this question and
    /// that listing cannot disagree: the pool's OWN Region holds the primary
    /// replica, which "supports all end user and administrator operations" and so
    /// is always active; a Region holding a secondary replica is active once a
    /// caller has activated it ("you can modify the status to activate or
    /// deactivate the replica", `UpdateUserPoolReplica`) and not while it is
    /// coming up, deactivated or on its way out; and a Region the pool holds no
    /// replica in is not active at all.
    ///
    /// A pure read: a replica whose removal the clock has already made due is
    /// computed as gone rather than written away, so asking this changes nothing
    /// a later caller sees.
    #[must_use]
    pub fn active_in_region(&self, region: &str, now: SystemTime) -> bool {
        self.to_replica_in(region, now)
            .and_then(|replica| replica.status)
            .is_some_and(|status| status == REPLICA_STATUS_ACTIVE)
    }

    /// The refusal the `routing` a request submits for one of this pool's domains
    /// earns, or `None` when the Region it names is one this pool is active in as
    /// of `now`.
    ///
    /// A `Routing` carrying no `Failover` names no Region, so it asks for nothing
    /// this rule is about.
    #[must_use]
    pub fn domain_routing_defect(&self, routing: &RoutingType, now: SystemTime) -> Option<String> {
        let failover = routing.failover.as_ref()?;
        let region = failover.secondary_region.as_str();
        (!self.active_in_region(region, now)).then(|| region_not_active_message(region))
    }
}
