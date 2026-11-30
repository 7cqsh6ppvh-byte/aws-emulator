// SPDX-License-Identifier: CC0-1.0

//! The SITE-TO-SITE VPN shapes of this service: a VPN connection and its gateways, the
//! options and the tunnel options a connection is brought up with (as a request states them
//! and as a response reports them), the per-phase algorithm and key-exchange lists a tunnel
//! negotiates over, and the telemetry and static routes it reports.
//!
//! Split out of `super` (the shapes more than one operation reaches) so that one file holds
//! one concern; every name is re-exported from there, so nothing about how they are reached
//! changes.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnConcentrator")]
#[derive(Debug, Clone, Default)]
pub struct VpnConcentrator {
    pub vpn_concentrator_id: Option<String>,
    pub state: Option<String>,
    pub transit_gateway_id: Option<String>,
    pub transit_gateway_attachment_id: Option<String>,
    pub r#type: Option<String>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase1EncryptionAlgorithmsRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase1EncryptionAlgorithmsRequestListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase2EncryptionAlgorithmsRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase2EncryptionAlgorithmsRequestListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase1IntegrityAlgorithmsRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase1IntegrityAlgorithmsRequestListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase2IntegrityAlgorithmsRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase2IntegrityAlgorithmsRequestListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase1DHGroupNumbersRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase1DHGroupNumbersRequestListValue {
    pub value: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase2DHGroupNumbersRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase2DHGroupNumbersRequestListValue {
    pub value: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#IKEVersionsRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct IKEVersionsRequestListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnTunnelLogOptionsSpecification")]
#[derive(Debug, Clone, Default)]
pub struct VpnTunnelLogOptionsSpecification {
    pub cloud_watch_log_options: Option<CloudWatchLogOptionsSpecification>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#CloudWatchLogOptionsSpecification")]
#[derive(Debug, Clone, Default)]
pub struct CloudWatchLogOptionsSpecification {
    pub log_enabled: Option<bool>,
    pub log_group_arn: Option<String>,
    pub log_output_format: Option<String>,
    pub bgp_log_enabled: Option<bool>,
    pub bgp_log_group_arn: Option<String>,
    pub bgp_log_output_format: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnAdditionalKeyExchangeRequest")]
#[derive(Debug, Clone, Default)]
pub struct VpnAdditionalKeyExchangeRequest {
    pub additional_key_exchange_round: i32,
    pub key_exchange_methods: Option<Vec<AdditionalKeyExchangeMethodsRequestListValue>>,
    pub requirement: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#AdditionalKeyExchangeMethodsRequestListValue")]
#[derive(Debug, Clone, Default)]
pub struct AdditionalKeyExchangeMethodsRequestListValue {
    pub value: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnConnection")]
#[derive(Debug, Clone, Default)]
pub struct VpnConnection {
    pub category: Option<String>,
    pub transit_gateway_id: Option<String>,
    pub vpn_concentrator_id: Option<String>,
    pub core_network_arn: Option<String>,
    pub core_network_attachment_arn: Option<String>,
    pub gateway_association_state: Option<String>,
    pub options: Option<VpnConnectionOptions>,
    pub routes: Option<Vec<VpnStaticRoute>>,
    pub tags: Option<Vec<Tag>>,
    pub vgw_telemetry: Option<Vec<VgwTelemetry>>,
    pub pre_shared_key_arn: Option<String>,
    pub vpn_connection_id: Option<String>,
    pub state: Option<String>,
    pub customer_gateway_configuration: Option<String>,
    pub r#type: Option<String>,
    pub customer_gateway_id: Option<String>,
    pub vpn_gateway_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnConnectionOptions")]
#[derive(Debug, Clone, Default)]
pub struct VpnConnectionOptions {
    pub enable_acceleration: Option<bool>,
    pub static_routes_only: Option<bool>,
    pub local_ipv4_network_cidr: Option<String>,
    pub remote_ipv4_network_cidr: Option<String>,
    pub local_ipv6_network_cidr: Option<String>,
    pub remote_ipv6_network_cidr: Option<String>,
    pub outside_ip_address_type: Option<String>,
    pub transport_transit_gateway_attachment_id: Option<String>,
    pub tunnel_inside_ip_version: Option<String>,
    pub tunnel_options: Option<Vec<TunnelOption>>,
    pub tunnel_bandwidth: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#TunnelOption")]
#[derive(Debug, Clone, Default)]
pub struct TunnelOption {
    pub outside_ip_address: Option<String>,
    pub tunnel_inside_cidr: Option<String>,
    pub tunnel_inside_ipv6_cidr: Option<String>,
    pub pre_shared_key: Option<String>,
    pub phase1_lifetime_seconds: Option<i32>,
    pub phase2_lifetime_seconds: Option<i32>,
    pub rekey_margin_time_seconds: Option<i32>,
    pub rekey_fuzz_percentage: Option<i32>,
    pub replay_window_size: Option<i32>,
    pub dpd_timeout_seconds: Option<i32>,
    pub dpd_timeout_action: Option<String>,
    pub phase1_encryption_algorithms: Option<Vec<Phase1EncryptionAlgorithmsListValue>>,
    pub phase2_encryption_algorithms: Option<Vec<Phase2EncryptionAlgorithmsListValue>>,
    pub phase1_integrity_algorithms: Option<Vec<Phase1IntegrityAlgorithmsListValue>>,
    pub phase2_integrity_algorithms: Option<Vec<Phase2IntegrityAlgorithmsListValue>>,
    pub phase1_dh_group_numbers: Option<Vec<Phase1DHGroupNumbersListValue>>,
    pub phase2_dh_group_numbers: Option<Vec<Phase2DHGroupNumbersListValue>>,
    pub ike_versions: Option<Vec<IKEVersionsListValue>>,
    pub startup_action: Option<String>,
    pub log_options: Option<VpnTunnelLogOptions>,
    pub enable_tunnel_lifecycle_control: Option<bool>,
    pub phase1_additional_key_exchanges: Option<Vec<VpnAdditionalKeyExchange>>,
    pub phase2_additional_key_exchanges: Option<Vec<VpnAdditionalKeyExchange>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase1EncryptionAlgorithmsListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase1EncryptionAlgorithmsListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase2EncryptionAlgorithmsListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase2EncryptionAlgorithmsListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase1IntegrityAlgorithmsListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase1IntegrityAlgorithmsListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase2IntegrityAlgorithmsListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase2IntegrityAlgorithmsListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase1DHGroupNumbersListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase1DHGroupNumbersListValue {
    pub value: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#Phase2DHGroupNumbersListValue")]
#[derive(Debug, Clone, Default)]
pub struct Phase2DHGroupNumbersListValue {
    pub value: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#IKEVersionsListValue")]
#[derive(Debug, Clone, Default)]
pub struct IKEVersionsListValue {
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnTunnelLogOptions")]
#[derive(Debug, Clone, Default)]
pub struct VpnTunnelLogOptions {
    pub cloud_watch_log_options: Option<CloudWatchLogOptions>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#CloudWatchLogOptions")]
#[derive(Debug, Clone, Default)]
pub struct CloudWatchLogOptions {
    pub log_enabled: Option<bool>,
    pub log_group_arn: Option<String>,
    pub log_output_format: Option<String>,
    pub bgp_log_enabled: Option<bool>,
    pub bgp_log_group_arn: Option<String>,
    pub bgp_log_output_format: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnAdditionalKeyExchange")]
#[derive(Debug, Clone, Default)]
pub struct VpnAdditionalKeyExchange {
    pub additional_key_exchange_round: Option<i32>,
    pub key_exchange_methods: Option<Vec<AdditionalKeyExchangeMethodsListValue>>,
    pub requirement: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#AdditionalKeyExchangeMethodsListValue")]
#[derive(Debug, Clone, Default)]
pub struct AdditionalKeyExchangeMethodsListValue {
    pub value: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnStaticRoute")]
#[derive(Debug, Clone, Default)]
pub struct VpnStaticRoute {
    pub destination_cidr_block: Option<String>,
    pub source: Option<String>,
    pub state: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VgwTelemetry")]
#[derive(Debug, Clone, Default)]
pub struct VgwTelemetry {
    pub accepted_route_count: Option<i32>,
    pub last_status_change: Option<::aws_smithy_types::DateTime>,
    pub outside_ip_address: Option<String>,
    pub status: Option<String>,
    pub status_message: Option<String>,
    pub certificate_arn: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#VpnGateway")]
#[derive(Debug, Clone, Default)]
pub struct VpnGateway {
    pub amazon_side_asn: Option<i64>,
    pub tags: Option<Vec<Tag>>,
    pub vpn_gateway_id: Option<String>,
    pub state: Option<String>,
    pub r#type: Option<String>,
    pub availability_zone: Option<String>,
    pub vpc_attachments: Option<Vec<VpcAttachment>>,
}
