// SPDX-License-Identifier: CC0-1.0

//! The network configuration an identity store is under: the record it persists as, how a
//! request's configuration becomes one, and how a read reports it.
//!
//! A submodule because this is a property of the identity STORE itself rather than of the
//! users, groups and memberships it holds, and because a write and a read name it with two
//! different modelled structures over the same four values — `NetworkConfiguration` and
//! `NetworkConfigurationDetails`
//! (`smithy_query(query="shape",shape="NetworkConfiguration,NetworkConfigurationDetails")`).
//! The record is what joins them, so what a write stored and what a read reports cannot
//! drift apart.

use super::modeled_list;
use crate::ops::types::{NetworkConfiguration, NetworkConfigurationDetails};

/// One identity store's network configuration, as the store holds it.
///
/// The four values are the members both modelled structures declare. Each list is held in
/// the order the request sent it and reported back in that order, so a read gives back
/// what was configured rather than a re-ordering of it; an EMPTY list is one that is not
/// configured at all, which is why it is reported as an absent member — both shapes
/// declare every list `length 1..`, so an empty one is not a value the model carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkConfigurationRecord {
    /// Whether the store is reachable only through a VPC endpoint.
    ///
    /// `false` in this type's `Default`, which is the UNRESTRICTED configuration: a store
    /// nothing has configured requires no VPC endpoint and allows every source.
    pub vpce_access_required: bool,
    /// The VPCs allowed to reach the store's API operations; empty allows every VPC.
    pub api_restrict_source_vpcs: Vec<String>,
    /// The IP ranges allowed to reach the store's API operations whatever the other
    /// controls say; empty grants no such exception.
    pub api_allow_source_ips: Vec<String>,
    /// The IP ranges allowed to reach the store over SCIM; empty leaves SCIM to the
    /// store's other controls.
    pub scim_allow_source_ips: Vec<String>,
}

impl NetworkConfigurationRecord {
    /// The record a request's `NetworkConfiguration` asks the store to be under.
    ///
    /// Built from the REQUEST alone and never merged with what the store already held:
    /// providing the member "performs a full replacement of the identity store's current
    /// network configuration with the values you specify. Any values that you omit are
    /// cleared"
    /// (`smithy_query(query="doc",shape="UpdateIdentityStoreRequest",member="NetworkConfiguration")`),
    /// so a list the request leaves out comes out of this empty — cleared — rather than
    /// carried over.
    pub fn from_requested(requested: NetworkConfiguration) -> Self {
        Self {
            vpce_access_required: requested.vpce_access_required,
            api_restrict_source_vpcs: requested.api_restrict_source_vpcs.unwrap_or_default(),
            api_allow_source_ips: requested.api_allow_source_ips.unwrap_or_default(),
            scim_allow_source_ips: requested.scim_allow_source_ips.unwrap_or_default(),
        }
    }

    /// This record as the modelled `NetworkConfigurationDetails` a read of the store
    /// reports: the stored values, with a list nobody configured reported as the absent
    /// member it is ([`modeled_list`]).
    pub fn to_details(&self) -> NetworkConfigurationDetails {
        NetworkConfigurationDetails {
            vpce_access_required: self.vpce_access_required,
            api_restrict_source_vpcs: modeled_list(&self.api_restrict_source_vpcs),
            api_allow_source_ips: modeled_list(&self.api_allow_source_ips),
            scim_allow_source_ips: modeled_list(&self.scim_allow_source_ips),
        }
    }
}
