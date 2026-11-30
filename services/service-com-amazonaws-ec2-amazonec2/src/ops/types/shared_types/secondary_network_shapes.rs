// SPDX-License-Identifier: CC0-1.0

//! The SECONDARY NETWORK shapes of this service: a secondary network, the ACLs, subnets and
//! CIDR associations it holds, and the virtual edge network gateways, route tables and route
//! server peers a `virtual-edge` secondary network is built out of.
//!
//! Split out of `super` (the shapes more than one operation reaches) so that one file holds
//! one concern; every name is re-exported from there, so nothing about how they are reached
//! changes.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetwork")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetwork {
    pub secondary_network_id: Option<String>,
    pub secondary_network_arn: Option<String>,
    pub owner_id: Option<String>,
    pub r#type: Option<String>,
    pub vlan_mode: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub ipv4_cidr_block_associations: Option<Vec<SecondaryNetworkIpv4CidrBlockAssociation>>,
    pub tags: Option<Vec<Tag>>,
    pub availability_zone: Option<String>,
    pub availability_zone_id: Option<String>,
    pub default_native_vlan: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetworkIpv4CidrBlockAssociation")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetworkIpv4CidrBlockAssociation {
    pub association_id: Option<String>,
    pub cidr_block: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetworkAcl")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetworkAcl {
    pub secondary_network_acl_id: Option<String>,
    pub secondary_network_acl_arn: Option<String>,
    pub secondary_network_id: Option<String>,
    pub owner_id: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub address_type: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetworkAclAssociation")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetworkAclAssociation {
    pub secondary_network_acl_association_id: Option<String>,
    pub secondary_network_acl_association_arn: Option<String>,
    pub secondary_network_acl_id: Option<String>,
    pub secondary_subnet_id: Option<String>,
    pub owner_id: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetworkAclEntry")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetworkAclEntry {
    pub secondary_network_acl_id: Option<String>,
    pub rule_number: Option<i32>,
    pub protocol: Option<i32>,
    pub port_range: Option<SecondaryNetworkAclEntryPortRange>,
    pub icmp_type_code: Option<SecondaryNetworkAclEntryIcmpTypeCode>,
    pub ipv4_cidr_block: Option<String>,
    pub ipv6_cidr_block: Option<String>,
    pub direction: Option<String>,
    pub action: Option<String>,
    pub owner_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetworkAclEntryPortRange")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetworkAclEntryPortRange {
    pub from: Option<i32>,
    pub to: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondaryNetworkAclEntryIcmpTypeCode")]
#[derive(Debug, Clone, Default)]
pub struct SecondaryNetworkAclEntryIcmpTypeCode {
    pub code: Option<i32>,
    pub r#type: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondarySubnet")]
#[derive(Debug, Clone, Default)]
pub struct SecondarySubnet {
    pub secondary_subnet_id: Option<String>,
    pub secondary_subnet_arn: Option<String>,
    pub secondary_network_id: Option<String>,
    pub secondary_network_type: Option<String>,
    pub owner_id: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub ipv4_cidr_block_associations: Option<Vec<SecondarySubnetIpv4CidrBlockAssociation>>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub ipv6_cidr_block_associations: Option<Vec<SecondarySubnetIpv6CidrBlockAssociation>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondarySubnetIpv4CidrBlockAssociation")]
#[derive(Debug, Clone, Default)]
pub struct SecondarySubnetIpv4CidrBlockAssociation {
    pub association_id: Option<String>,
    pub cidr_block: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#SecondarySubnetIpv6CidrBlockAssociation")]
#[derive(Debug, Clone, Default)]
pub struct SecondarySubnetIpv6CidrBlockAssociation {
    pub association_id: Option<String>,
    pub ipv6_cidr_block: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGateway")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGateway {
    pub virtual_edge_network_gateway_id: Option<String>,
    pub virtual_edge_network_gateway_arn: Option<String>,
    pub owner_id: Option<String>,
    pub secondary_network_id: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayAllowedAdvertisement")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayAllowedAdvertisement {
    pub virtual_edge_network_gateway_id: Option<String>,
    pub ipam_pool_id: Option<String>,
    pub ipv4_cidr_block: Option<String>,
    pub ipv6_cidr_block: Option<String>,
    pub owner_id: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub types: Option<Vec<String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayRoute")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayRoute {
    pub virtual_edge_network_gateway_route_table_id: Option<String>,
    pub ipv4_destination_cidr_block: Option<String>,
    pub ipv6_destination_cidr_block: Option<String>,
    pub target_type: Option<String>,
    pub targets: Option<Vec<VirtualEdgeNetworkGatewayRouteTarget>>,
    pub reachability_scopes: Option<Vec<String>>,
    pub route_preference: Option<i32>,
    pub mtu: Option<i32>,
    pub owner_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayRouteTarget")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayRouteTarget {
    pub secondary_subnet_id: Option<String>,
    pub secondary_interface_id: Option<String>,
    pub ipv4_address: Option<String>,
    pub ipv6_address: Option<String>,
    pub weight: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayRouteTable")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayRouteTable {
    pub virtual_edge_network_gateway_route_table_id: Option<String>,
    pub virtual_edge_network_gateway_route_table_arn: Option<String>,
    pub virtual_edge_network_gateway_id: Option<String>,
    pub owner_id: Option<String>,
    pub address_type: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayRouteTableAssociation")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayRouteTableAssociation {
    pub virtual_edge_network_gateway_route_table_association_id: Option<String>,
    pub virtual_edge_network_gateway_route_table_association_arn: Option<String>,
    pub virtual_edge_network_gateway_route_table_id: Option<String>,
    pub secondary_subnet_id: Option<String>,
    pub owner_id: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub bgp_options: Option<VirtualEdgeNetworkGatewayRouteTableAssociationBgpOptions>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayRouteTableAssociationBgpOptions")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayRouteTableAssociationBgpOptions {
    pub route_propagation_enabled: Option<bool>,
    pub route_filter: Option<VirtualEdgeNetworkGatewayRouteTableAssociationRouteFilter>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkGatewayRouteTableAssociationRouteFilter")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkGatewayRouteTableAssociationRouteFilter {
    pub max_prefix_length: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkRouteServerPeer")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkRouteServerPeer {
    pub virtual_edge_network_route_server_peer_id: Option<String>,
    pub virtual_edge_network_route_server_peer_arn: Option<String>,
    pub secondary_subnet_id: Option<String>,
    pub owner_id: Option<String>,
    pub availability_zone_id: Option<String>,
    pub availability_zone: Option<String>,
    pub amazon_side_asn: Option<i64>,
    pub ipv4_peer_address_range: Option<String>,
    pub ipv6_peer_address_range: Option<String>,
    pub bgp_options: Option<VirtualEdgeNetworkRouteServerPeerBgpOptions>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub route_server_endpoint: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkRouteServerPeerBgpOptions")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkRouteServerPeerBgpOptions {
    pub peer_asn: Option<i64>,
    pub peer_liveness_detection: Option<String>,
    pub bfd_configuration: Option<VirtualEdgeNetworkRouteServerPeerBfdConfiguration>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VirtualEdgeNetworkRouteServerPeerBfdConfiguration")]
#[derive(Debug, Clone, Default)]
pub struct VirtualEdgeNetworkRouteServerPeerBfdConfiguration {
    pub duration: Option<i32>,
    pub multiplier: Option<i32>,
}
