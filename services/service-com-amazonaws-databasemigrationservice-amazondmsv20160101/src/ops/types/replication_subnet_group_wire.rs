// SPDX-License-Identifier: CC0-1.0

//! The `ReplicationSubnetGroup` object every answer that carries a replication subnet
//! group reports, as AWS carries it on the wire.
//!
//! Each of those answers carries the group's OWN Amazon Resource Name beside the group
//! (`ReplicationSubnetGroupArn`): a client that tags the group, references it by ARN or
//! stores that ARN in its own state reads it from the answer rather than composing one
//! itself. The published model snapshot in this crate's `smithy-model/` declares the shape
//! without that member, so the shape is declared HERE rather than beside the other shapes
//! several operations reach — generated, like every modelled shape in this crate, from the
//! small overlay model `smithy-model/local-additions.json`, which restates the shape with
//! the member AWS answers with and with every other member against the snapshot's own
//! targets (see `smithy-model/LOCAL-ADDITIONS.md`). Nothing about the wire is
//! hand-written: the member names, the shape ids and the targets all come from that file.
//!
//! What the member CARRIES is not decided here: it is the ARN derived and persisted with
//! the group's own record ([`crate::state::ReplicationSubnetGroupRecord::arn`]) and
//! reported by the one serializer every reading of a group goes through
//! ([`crate::state::ReplicationSubnetGroupRecord::to_shape`]), so the create, a describe
//! and the group a replication instance reports all carry the same value.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// One replication subnet group as DMS reports it: its own handle, the identifier and
/// description it was created with, the VPC and subnets it holds, and what it supports.
#[smithy_macros::smithy(shape = "com.amazonaws.databasemigrationservice#ReplicationSubnetGroup")]
#[derive(Debug, Clone, Default)]
pub struct ReplicationSubnetGroup {
    pub replication_subnet_group_identifier: Option<String>,
    pub replication_subnet_group_description: Option<String>,
    pub vpc_id: Option<String>,
    pub subnet_group_status: Option<String>,
    pub subnets: Option<Vec<Subnet>>,
    pub supported_network_types: Option<Vec<String>>,
    pub is_read_only: Option<bool>,
    pub replication_subnet_group_arn: Option<String>,
}
