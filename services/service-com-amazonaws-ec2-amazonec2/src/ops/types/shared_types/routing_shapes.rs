// SPDX-License-Identifier: CC0-1.0

//! The shapes of VPC routing: route tables, their associations, the routes in them,
//! the route servers that advertise them and the gateway firewall on a route.
//!
//! A part of [`super`], which holds the shapes more than one operation reaches: the
//! parent re-exports everything declared here, so every path that named one of these
//! still resolves. Split off so no file in this crate runs past the project's length
//! limit.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteServer")]
#[derive(Debug, Clone, Default)]
pub struct RouteServer {
    pub route_server_id: Option<String>,
    pub amazon_side_asn: Option<i64>,
    pub state: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub persist_routes_state: Option<String>,
    pub persist_routes_duration: Option<i64>,
    pub sns_notifications_enabled: Option<bool>,
    pub sns_topic_arn: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteServerEndpoint")]
#[derive(Debug, Clone, Default)]
pub struct RouteServerEndpoint {
    pub route_server_id: Option<String>,
    pub route_server_endpoint_id: Option<String>,
    pub vpc_id: Option<String>,
    pub subnet_id: Option<String>,
    pub eni_id: Option<String>,
    pub eni_address: Option<String>,
    pub state: Option<String>,
    pub failure_reason: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteServerPeer")]
#[derive(Debug, Clone, Default)]
pub struct RouteServerPeer {
    pub route_server_peer_id: Option<String>,
    pub route_server_endpoint_id: Option<String>,
    pub route_server_id: Option<String>,
    pub vpc_id: Option<String>,
    pub subnet_id: Option<String>,
    pub state: Option<String>,
    pub failure_reason: Option<String>,
    pub endpoint_eni_id: Option<String>,
    pub endpoint_eni_address: Option<String>,
    pub peer_address: Option<String>,
    pub bgp_options: Option<RouteServerBgpOptions>,
    pub bgp_status: Option<RouteServerBgpStatus>,
    pub bfd_status: Option<RouteServerBfdStatus>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteServerBgpOptions")]
#[derive(Debug, Clone, Default)]
pub struct RouteServerBgpOptions {
    pub peer_asn: Option<i64>,
    pub peer_liveness_detection: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteServerBgpStatus")]
#[derive(Debug, Clone, Default)]
pub struct RouteServerBgpStatus {
    pub status: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteServerBfdStatus")]
#[derive(Debug, Clone, Default)]
pub struct RouteServerBfdStatus {
    pub status: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteTable")]
#[derive(Debug, Clone, Default)]
pub struct RouteTable {
    pub associations: Option<Vec<RouteTableAssociation>>,
    pub propagating_vgws: Option<Vec<PropagatingVgw>>,
    pub route_table_id: Option<String>,
    pub routes: Option<Vec<Route>>,
    pub tags: Option<Vec<Tag>>,
    pub vpc_id: Option<String>,
    pub owner_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#RouteTableAssociation")]
#[derive(Debug, Clone, Default)]
pub struct RouteTableAssociation {
    pub main: Option<bool>,
    pub route_table_association_id: Option<String>,
    pub route_table_id: Option<String>,
    pub subnet_id: Option<String>,
    pub gateway_id: Option<String>,
    pub public_ipv4_pool: Option<String>,
    pub association_state: Option<RouteTableAssociationState>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#PropagatingVgw")]
#[derive(Debug, Clone, Default)]
pub struct PropagatingVgw {
    pub gateway_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Route")]
#[derive(Debug, Clone, Default)]
pub struct Route {
    pub destination_cidr_block: Option<String>,
    pub destination_ipv6_cidr_block: Option<String>,
    pub destination_prefix_list_id: Option<String>,
    pub egress_only_internet_gateway_id: Option<String>,
    pub gateway_id: Option<String>,
    pub instance_id: Option<String>,
    pub instance_owner_id: Option<String>,
    pub nat_gateway_id: Option<String>,
    pub transit_gateway_id: Option<String>,
    pub local_gateway_id: Option<String>,
    pub carrier_gateway_id: Option<String>,
    pub network_interface_id: Option<String>,
    pub origin: Option<String>,
    pub state: Option<String>,
    pub vpc_peering_connection_id: Option<String>,
    pub core_network_arn: Option<String>,
    pub odb_network_arn: Option<String>,
    pub ip_address: Option<String>,
    pub igw_firewall: Option<IgwFirewall>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#IgwFirewall")]
#[derive(Debug, Clone, Default)]
pub struct IgwFirewall {
    pub firewall_arn: Option<String>,
    pub status: Option<String>,
}
