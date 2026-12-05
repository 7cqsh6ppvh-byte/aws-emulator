// SPDX-License-Identifier: CC0-1.0

//! The CLUSTER ASSOCIATIONS a gateway holds: the record `AssociateGatewayWithCluster` wrote,
//! what `DisassociateGatewayFromCluster` has left of it, and the one projection every read of
//! an association reports it through.
//!
//! An association is a relation between ONE gateway and ONE cluster — "Associates a gateway
//! with an Amazon ECS cluster" — so it is held on the gateway's own record, keyed by the
//! cluster's ARN: the ARN carries the Region as well as the name, and Amazon ECS clusters are
//! Region specific, so one cluster name in two Regions is two clusters and two associations.
//!
//! The lifecycle, as the two operations document it:
//!
//! * an association that is there is [`GATEWAY_ASSOCIATION_ACTIVE`]
//!   (`AssociateGatewayWithClusterResponse$status`: "A new association is ACTIVE"), and a
//!   cluster may hold at most [`MAX_GATEWAYS_PER_CLUSTER`] of them ("A single cluster can be
//!   associated with up to 5 gateways");
//! * a disassociation removes it once the GATEWAY ROUTES of the cluster are gone, and reports
//!   [`GATEWAY_ASSOCIATION_INACTIVE`] when that has been carried out —
//!   `DisassociateGatewayFromCluster`: "The association remains in the DISASSOCIATING state
//!   until you remove all of the gateway routes for the cluster by updating the associated
//!   services ... after which the association is deleted". No service of this store holds a
//!   gateway route for any cluster — a route exists only once a service of an associated
//!   cluster is updated to use the gateway — so there is none to remove and the disassociation
//!   is carried out by the call itself, exactly as a gateway's own delete is. The removal is
//!   therefore not owed to the clock, and nothing of the association is left for a later read
//!   to report: the status is the DELETE's own answer, as `DeleteGateway` answers `DELETED` for
//!   the gateway it removed.

use ::std::collections::BTreeMap;

use crate::ops::types::GatewayClusterAssociationSummary;

use super::{gateway_name_from_reference, ComAmazonawsEcsAmazonec2containerservicev20141113State};

/// `GatewayClusterAssociationStatus` of an association that is there and serving —
/// `GatewayClusterAssociationStatus$ACTIVE`: "The association is active", and
/// `AssociateGatewayWithClusterResponse$status`: "A new association is ACTIVE."
pub const GATEWAY_ASSOCIATION_ACTIVE: &str = "ACTIVE";

/// `GatewayClusterAssociationStatus` an association whose removal has been CARRIED OUT is
/// reported in: the disassociation of a gateway the cluster holds no gateway route for
/// completes at once, and the association it removed is reported in this status. RECORDED
/// behaviour of this surface, and what the enum's third value is for.
pub const GATEWAY_ASSOCIATION_INACTIVE: &str = "INACTIVE";

/// How many gateways ONE cluster may be associated with — `AssociateGatewayWithCluster`: "A
/// single cluster can be associated with up to 5 gateways."
pub const MAX_GATEWAYS_PER_CLUSTER: usize = 5;

/// `ResourceNotFoundException$message` for a disassociation of a gateway and a cluster this
/// account holds no association between: the fixed sentence of the class, worded about the
/// resource this call acts on as every other missing resource of this service is ("Cluster not
/// found.", "Gateway not found.").
pub const GATEWAY_ASSOCIATION_NOT_FOUND_MESSAGE: &str = "Gateway cluster association not found.";

/// `ClientException$message` for a `DeleteGateway` of a gateway that still holds cluster
/// associations.
///
/// The model states the precondition and what to do about it on the operation itself ("the
/// gateway must not have any cluster associations that are in the ACTIVE or DISASSOCIATING
/// state. If associations exist, the operation fails; disassociate all clusters first"), so the
/// refusal is that rule: fixed text naming nothing the request carried, as the other
/// precondition of that delete is worded ([`super::GATEWAY_DELETION_PROTECTED_MESSAGE`]).
pub const GATEWAY_HAS_CLUSTER_ASSOCIATIONS_MESSAGE: &str =
    "Gateway has cluster associations. Disassociate all clusters first.";

/// `ClientException$message` for an association a cluster has no room for: the limit as the
/// operation's own doc states it, with the limit itself read off [`MAX_GATEWAYS_PER_CLUSTER`]
/// so the sentence and the rule cannot drift apart.
pub fn gateway_cluster_limit_message() -> String {
    format!("A single cluster can be associated with up to {MAX_GATEWAYS_PER_CLUSTER} gateways.")
}

/// ONE association between a gateway and a cluster.
#[derive(Debug, Clone)]
pub struct GatewayClusterAssociationRecord {
    /// The ARN of the cluster the gateway is associated with, which is also the key the
    /// gateway holds this association under.
    pub cluster_arn: String,
    /// `GatewayClusterAssociationStatus` the association is in. An association this store
    /// HOLDS is [`GATEWAY_ASSOCIATION_ACTIVE`]: the other statuses of the enum belong to a
    /// removal, which takes the record away.
    pub status: String,
}

impl GatewayClusterAssociationRecord {
    /// The `GatewayClusterAssociationSummary` every read of this association reports it
    /// through — "a summary of an association between a gateway and a cluster": the pair it
    /// relates and the status it is in, read off the stored record, so the answer an associate,
    /// a disassociate and a listing give about one association can never disagree.
    pub fn summary(&self, gateway_arn: &str) -> GatewayClusterAssociationSummary {
        GatewayClusterAssociationSummary {
            gateway_arn: Some(gateway_arn.to_string()),
            cluster_arn: Some(self.cluster_arn.clone()),
            status: Some(self.status.clone()),
        }
    }
}

/// Why an association of a gateway with a cluster is refused, with nothing written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayAssociationRefusal {
    /// The `gateway` reference resolves to no gateway this account holds.
    UnresolvableGateway,
    /// The cluster is already associated with as many gateways as it may be
    /// ([`MAX_GATEWAYS_PER_CLUSTER`]).
    ClusterLimitReached,
}

/// Why a disassociation is refused, with nothing removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayDisassociationRefusal {
    /// The `gateway` reference resolves to no gateway this account holds.
    UnresolvableGateway,
    /// Both references resolve, and this account holds no association between them.
    NoAssociation,
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// How many gateways the cluster `cluster_arn` names is associated with — the count the
    /// documented per-cluster limit is measured against, taken over every gateway of the
    /// account, since the limit is the CLUSTER's and the associations are held per gateway.
    pub fn cluster_gateway_association_count(&self, cluster_arn: &str) -> usize {
        self.gateways
            .values()
            .filter(|gateway| gateway.cluster_associations.contains_key(cluster_arn))
            .count()
    }

    /// Associate the gateway `gateway` names with the cluster `cluster_arn` names, handing back
    /// the association as this call left it.
    ///
    /// The CALLER resolves the cluster first — a reference that names no cluster of the
    /// request's Region is that operation's own refusal — so `cluster_arn` is the ARN of a
    /// cluster this store holds.
    ///
    /// Idempotent in the state it leaves: a gateway already associated with the cluster is
    /// associated with it after this call too — "After a cluster is associated with a gateway,
    /// services in that cluster can use the gateway for ingress" is the state this call
    /// establishes — so a repeat is not a second association and does not count against the
    /// cluster's limit.
    pub fn associate_gateway_with_cluster(
        &mut self,
        gateway: &str,
        cluster_arn: &str,
    ) -> Result<GatewayClusterAssociationSummary, GatewayAssociationRefusal> {
        let name = gateway_name_from_reference(gateway).to_string();
        let Some(held) = self.gateways.get(&name) else {
            return Err(GatewayAssociationRefusal::UnresolvableGateway);
        };
        // The limit is the cluster's, so it is asked about the OTHER gateways: this one being
        // associated already is this same association, not a new one.
        if !held.cluster_associations.contains_key(cluster_arn)
            && self.cluster_gateway_association_count(cluster_arn) >= MAX_GATEWAYS_PER_CLUSTER
        {
            return Err(GatewayAssociationRefusal::ClusterLimitReached);
        }
        let Some(gateway) = self.gateways.get_mut(&name) else {
            return Err(GatewayAssociationRefusal::UnresolvableGateway);
        };
        let association = gateway
            .cluster_associations
            .entry(cluster_arn.to_string())
            .or_insert_with(|| GatewayClusterAssociationRecord {
                cluster_arn: cluster_arn.to_string(),
                status: GATEWAY_ASSOCIATION_ACTIVE.to_string(),
            });
        Ok(association.summary(&gateway.arn))
    }

    /// Carry out the removal of the association between the gateway `gateway` names and the
    /// cluster `cluster_arn` names, handing back the association it removed — in the status a
    /// carried-out removal leaves it in ([`GATEWAY_ASSOCIATION_INACTIVE`]) — or the reason the
    /// disassociation is refused with nothing removed.
    ///
    /// The removal waits on the cluster's GATEWAY ROUTES ("until you remove all of the gateway
    /// routes for the cluster ... after which the association is deleted") and this store holds
    /// none for any cluster, so the record GOES in this call: that is what makes every later
    /// read of the pair report no association and what takes it out of every listing.
    pub fn disassociate_gateway_from_cluster(
        &mut self,
        gateway: &str,
        cluster_arn: &str,
    ) -> Result<GatewayClusterAssociationSummary, GatewayDisassociationRefusal> {
        let name = gateway_name_from_reference(gateway).to_string();
        let Some(gateway) = self.gateways.get_mut(&name) else {
            return Err(GatewayDisassociationRefusal::UnresolvableGateway);
        };
        let Some(mut removed) = gateway.cluster_associations.remove(cluster_arn) else {
            return Err(GatewayDisassociationRefusal::NoAssociation);
        };
        removed.status = GATEWAY_ASSOCIATION_INACTIVE.to_string();
        Ok(removed.summary(&gateway.arn))
    }
}

/// The associations ONE gateway holds, keyed by the ARN of the cluster each is with — the map
/// [`super::GatewayRecord`] carries, named here beside the record it holds.
pub type GatewayClusterAssociations = BTreeMap<String, GatewayClusterAssociationRecord>;
