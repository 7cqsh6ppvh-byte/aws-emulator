// SPDX-License-Identifier: CC0-1.0

//! The shapes of an elastic network interface: its attachment, its addresses, its
//! groups and the permissions to attach it.
//!
//! A part of [`super`], which holds the shapes more than one operation reaches: the
//! parent re-exports everything declared here, so every path that named one of these
//! still resolves. Split off so no file in this crate runs past the project's length
//! limit.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterface")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterface {
    pub association: Option<NetworkInterfaceAssociation>,
    pub attachment: Option<NetworkInterfaceAttachment>,
    pub availability_zone: Option<String>,
    pub connection_tracking_configuration: Option<ConnectionTrackingConfiguration>,
    pub description: Option<String>,
    pub groups: Option<Vec<GroupIdentifier>>,
    pub interface_type: Option<String>,
    pub ipv6_addresses: Option<Vec<NetworkInterfaceIpv6Address>>,
    pub mac_address: Option<String>,
    pub network_interface_id: Option<String>,
    pub outpost_arn: Option<String>,
    pub owner_id: Option<String>,
    pub private_dns_name: Option<String>,
    pub public_dns_name: Option<String>,
    pub public_ip_dns_name_options: Option<PublicIpDnsNameOptions>,
    pub private_ip_address: Option<String>,
    pub private_ip_addresses: Option<Vec<NetworkInterfacePrivateIpAddress>>,
    pub ipv4_prefixes: Option<Vec<Ipv4PrefixSpecification>>,
    pub ipv6_prefixes: Option<Vec<Ipv6PrefixSpecification>>,
    pub requester_id: Option<String>,
    pub requester_managed: Option<bool>,
    pub source_dest_check: Option<bool>,
    pub status: Option<String>,
    pub subnet_id: Option<String>,
    pub tag_set: Option<Vec<Tag>>,
    pub vpc_id: Option<String>,
    pub deny_all_igw_traffic: Option<bool>,
    pub ipv6_native: Option<bool>,
    pub ipv6_address: Option<String>,
    pub operator: Option<OperatorResponse>,
    pub associated_subnets: Option<Vec<String>>,
    pub availability_zone_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterfaceAssociation")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterfaceAssociation {
    pub allocation_id: Option<String>,
    pub association_id: Option<String>,
    pub ip_owner_id: Option<String>,
    pub public_dns_name: Option<String>,
    pub public_ip: Option<String>,
    pub customer_owned_ip: Option<String>,
    pub carrier_ip: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterfaceAttachment")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterfaceAttachment {
    pub attach_time: Option<::aws_smithy_types::DateTime>,
    pub attachment_id: Option<String>,
    pub delete_on_termination: Option<bool>,
    pub device_index: Option<i32>,
    pub network_card_index: Option<i32>,
    pub instance_id: Option<String>,
    pub instance_owner_id: Option<String>,
    pub status: Option<String>,
    pub ena_srd_specification: Option<AttachmentEnaSrdSpecification>,
    pub ena_queue_count: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#AttachmentEnaSrdSpecification")]
#[derive(Debug, Clone, Default)]
pub struct AttachmentEnaSrdSpecification {
    pub ena_srd_enabled: Option<bool>,
    pub ena_srd_udp_specification: Option<AttachmentEnaSrdUdpSpecification>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#AttachmentEnaSrdUdpSpecification")]
#[derive(Debug, Clone, Default)]
pub struct AttachmentEnaSrdUdpSpecification {
    pub ena_srd_udp_enabled: Option<bool>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#ConnectionTrackingConfiguration")]
#[derive(Debug, Clone, Default)]
pub struct ConnectionTrackingConfiguration {
    pub tcp_established_timeout: Option<i32>,
    pub udp_stream_timeout: Option<i32>,
    pub udp_timeout: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#GroupIdentifier")]
#[derive(Debug, Clone, Default)]
pub struct GroupIdentifier {
    pub group_id: Option<String>,
    pub group_name: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterfaceIpv6Address")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterfaceIpv6Address {
    pub ipv6_address: Option<String>,
    pub public_ipv6_dns_name: Option<String>,
    pub is_primary_ipv6: Option<bool>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#PublicIpDnsNameOptions")]
#[derive(Debug, Clone, Default)]
pub struct PublicIpDnsNameOptions {
    pub dns_hostname_type: Option<String>,
    pub public_ipv4_dns_name: Option<String>,
    pub public_ipv6_dns_name: Option<String>,
    pub public_dual_stack_dns_name: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterfacePrivateIpAddress")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterfacePrivateIpAddress {
    pub association: Option<NetworkInterfaceAssociation>,
    pub primary: Option<bool>,
    pub private_dns_name: Option<String>,
    pub private_ip_address: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Ipv6PrefixSpecification")]
#[derive(Debug, Clone, Default)]
pub struct Ipv6PrefixSpecification {
    pub ipv6_prefix: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterfacePermission")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterfacePermission {
    pub network_interface_permission_id: Option<String>,
    pub network_interface_id: Option<String>,
    pub aws_account_id: Option<String>,
    pub aws_service: Option<String>,
    pub permission: Option<String>,
    pub permission_state: Option<NetworkInterfacePermissionState>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInterfacePermissionState")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInterfacePermissionState {
    pub state: Option<String>,
    pub status_message: Option<String>,
}
