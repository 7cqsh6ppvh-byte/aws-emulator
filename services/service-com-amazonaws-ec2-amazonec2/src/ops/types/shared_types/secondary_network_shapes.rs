// SPDX-License-Identifier: CC0-1.0

//! The shapes of a secondary network: its CIDR associations, its network ACLs and
//! their entries, and its subnets.
//!
//! A part of [`super`], which holds the shapes more than one operation reaches: the
//! parent re-exports everything declared here, so every path that named one of these
//! still resolves. Split off so no file in this crate runs past the project's length
//! limit.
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
