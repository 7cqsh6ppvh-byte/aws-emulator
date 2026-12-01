// SPDX-License-Identifier: CC0-1.0

//! The shapes of a network access-scope analysis and of a network insights path: the
//! statements a scope is built from and the filters a path is matched by.
//!
//! A part of [`super`], which holds the shapes more than one operation reaches: the
//! parent re-exports everything declared here, so every path that named one of these
//! still resolves. Split off so no file in this crate runs past the project's length
//! limit.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInsightsAccessScope")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInsightsAccessScope {
    pub network_insights_access_scope_id: Option<String>,
    pub network_insights_access_scope_arn: Option<String>,
    pub created_date: Option<::aws_smithy_types::DateTime>,
    pub updated_date: Option<::aws_smithy_types::DateTime>,
    pub tags: Option<Vec<Tag>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInsightsAccessScopeContent")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInsightsAccessScopeContent {
    pub network_insights_access_scope_id: Option<String>,
    pub match_paths: Option<Vec<AccessScopePath>>,
    pub exclude_paths: Option<Vec<AccessScopePath>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#AccessScopePath")]
#[derive(Debug, Clone, Default)]
pub struct AccessScopePath {
    pub source: Option<PathStatement>,
    pub destination: Option<PathStatement>,
    pub through_resources: Option<Vec<ThroughResourcesStatement>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#PathStatement")]
#[derive(Debug, Clone, Default)]
pub struct PathStatement {
    pub packet_header_statement: Option<PacketHeaderStatement>,
    pub resource_statement: Option<ResourceStatement>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#PacketHeaderStatement")]
#[derive(Debug, Clone, Default)]
pub struct PacketHeaderStatement {
    pub source_addresses: Option<Vec<String>>,
    pub destination_addresses: Option<Vec<String>>,
    pub source_ports: Option<Vec<String>>,
    pub destination_ports: Option<Vec<String>>,
    pub source_prefix_lists: Option<Vec<String>>,
    pub destination_prefix_lists: Option<Vec<String>>,
    pub protocols: Option<Vec<String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#ResourceStatement")]
#[derive(Debug, Clone, Default)]
pub struct ResourceStatement {
    pub resources: Option<Vec<String>>,
    pub resource_types: Option<Vec<String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#ThroughResourcesStatement")]
#[derive(Debug, Clone, Default)]
pub struct ThroughResourcesStatement {
    pub resource_statement: Option<ResourceStatement>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#NetworkInsightsPath")]
#[derive(Debug, Clone, Default)]
pub struct NetworkInsightsPath {
    pub network_insights_path_id: Option<String>,
    pub network_insights_path_arn: Option<String>,
    pub created_date: Option<::aws_smithy_types::DateTime>,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub source_arn: Option<String>,
    pub destination_arn: Option<String>,
    pub source_ip: Option<String>,
    pub destination_ip: Option<String>,
    pub protocol: Option<String>,
    pub destination_port: Option<i32>,
    pub tags: Option<Vec<Tag>>,
    pub filter_at_source: Option<PathFilter>,
    pub filter_at_destination: Option<PathFilter>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#PathFilter")]
#[derive(Debug, Clone, Default)]
pub struct PathFilter {
    pub source_address: Option<String>,
    pub source_port_range: Option<FilterPortRange>,
    pub destination_address: Option<String>,
    pub destination_port_range: Option<FilterPortRange>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ec2#FilterPortRange")]
#[derive(Debug, Clone, Default)]
pub struct FilterPortRange {
    pub from_port: Option<i32>,
    pub to_port: Option<i32>,
}
