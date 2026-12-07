// SPDX-License-Identifier: CC0-1.0

//! The tag set an `AWS::AppConfig::*` resource that ALREADY EXISTS is to end up carrying,
//! reconciled onto the live resource through AWS AppConfig's own tagging surface.
//!
//! Every `Tags` member AppConfig takes is on a CREATE: `CreateApplication`,
//! `CreateEnvironment`, `CreateConfigurationProfile`, `CreateDeploymentStrategy`,
//! `CreateExtension`, `CreateExtensionAssociation` and `StartDeployment` each carry one. No call
//! that CHANGES one of those resources carries a tag at all — `UpdateApplication`,
//! `UpdateEnvironment`, `UpdateConfigurationProfile`, `UpdateDeploymentStrategy`,
//! `UpdateExtension` and `UpdateExtensionAssociation` take the resource's configuration and
//! nothing else
//! (`smithy_query(query="operation",operation="UpdateApplication,UpdateEnvironment,UpdateConfigurationProfile,UpdateDeploymentStrategy,UpdateExtension,UpdateExtensionAssociation")`)
//! — so the set a later deployment states is reconciled through the three operations that
//! service publishes for exactly this: `TagResource` (`POST /tags/{ResourceArn}`, whose `Tags`
//! map is MERGED into the set the resource carries), `UntagResource`
//! (`DELETE /tags/{ResourceArn}`, its `TagKeys` an `@httpQuery("tagKeys")` list) and
//! `ListTagsForResource` (`GET /tags/{ResourceArn}` -> `Tags`).
//!
//! That reconciliation is the ONE this crate makes for every such service
//! ([`super::rest_tag_reconciliation`]); what lives here is AppConfig's own surface, and the ARN
//! each type is addressed by is built where that type is provisioned
//! ([`super::appconfig_resources::tag_arn`], [`super::appconfig_rollout::retag`]).

use std::collections::BTreeSet;

use serde_json::Value;

use super::rest_tag_reconciliation::{self, Surface};
use super::Refusal;

/// AWS AppConfig's tagging surface, as its own model binds the three operations.
pub(super) const SURFACE: Surface = Surface {
    signing_name: "appconfig",
    tags_uri: "/tags",
    tags_member: "Tags",
    tag_keys_query: "tagKeys",
    // The modelled refusal of all three operations, which is what says there is no tag set left
    // to reconcile.
    not_found: "ResourceNotFoundException",
};

/// Bring the tags of the AppConfig resource `resource_arn` names to the set this deployment
/// gives it — see [`rest_tag_reconciliation::reconcile`], which is what this is.
pub(super) async fn reconcile(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
    declared: &Value,
    propagated: &[(String, String)],
    applied_before: &BTreeSet<String>,
) -> Result<(), Refusal> {
    rest_tag_reconciliation::reconcile(
        ctx,
        SURFACE,
        region,
        resource_arn,
        declared,
        propagated,
        applied_before,
    )
    .await
}
