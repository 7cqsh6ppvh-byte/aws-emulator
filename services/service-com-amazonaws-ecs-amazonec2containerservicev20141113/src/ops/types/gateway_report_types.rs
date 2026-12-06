// SPDX-License-Identifier: CC0-1.0

//! `Gateway`: the shape every gateway READ answers with.
//!
//! This is the ONE `Gateway` type of this crate — the shape `DescribeGateway` reports a
//! gateway through — so what it declares is what that read answers with.
//!
//! It is declared here rather than beside the other `describe_gateway` shapes because Amazon
//! ECS answers with one member the published model snapshot does not declare, and that
//! snapshot is kept as shipped (see `smithy-model/LOCAL-ADDITIONS.md`):
//! `Gateway$resourceManagementType`, which says whether the gateway is the customer's or
//! Amazon ECS's own. The snapshot declares the `ResourceManagementType` enum — `Service`
//! carries a member of it — and not this member on this shape.
//!
//! So the type is generated, like every other modelled shape, from a model file — the small
//! overlay `smithy-model/local-additions.json`, which restates the members the snapshot
//! declares, with their own targets, and adds that one. Nothing about the wire is
//! hand-written: the member names, the shape ids and the traits all come from that file.
//!
//! The value comes from the one projection every gateway read runs
//! (`crate::state::GatewayRecord::view`), so a gateway cannot be reported two ways.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ecs#Gateway")]
#[derive(Debug, Clone, Default)]
pub struct Gateway {
    pub gateway_arn: Option<String>,
    pub name: Option<String>,
    pub status: Option<String>,
    pub status_reason: Option<String>,
    pub failures: Option<Vec<GatewayResourceFailure>>,
    pub infrastructure_role_arn: Option<String>,
    pub deletion_protection: Option<bool>,
    pub configuration: Option<DescribeGatewayConfiguration>,
    pub access_type: Option<String>,
    pub propagate_tags: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub updated_at: Option<::aws_smithy_types::DateTime>,
    /// Who manages the gateway (`crate::state::GatewayRecord::resource_management_type`).
    pub resource_management_type: Option<String>,
}
