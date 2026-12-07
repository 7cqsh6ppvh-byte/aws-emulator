// SPDX-License-Identifier: CC0-1.0

//! The tag set an `AWS::AppSync::*` resource that ALREADY EXISTS is to end up carrying,
//! reconciled onto the live resource through AWS AppSync's own tagging surface.
//!
//! ## Why this is a step of its own
//!
//! Every `tags` member AppSync takes is on a CREATE: `CreateApi`, `CreateGraphqlApi` and
//! `CreateChannelNamespace` each carry one, and the map a create carries applies to the
//! resource that call creates and to no resource that already exists. No call that CHANGES one
//! of those resources carries a tag at all — `UpdateApi` takes `apiId`, `name`, `ownerContact`
//! and `eventConfig`, `UpdateChannelNamespace` the handlers and the authorization modes,
//! `UpdateGraphqlApi` the API's configuration
//! (`smithy_query(query="operation",operation="UpdateApi,UpdateChannelNamespace,UpdateGraphqlApi")`)
//! — so an IN-PLACE update that applies a changed declaration through one of them leaves the
//! live resource carrying whatever its create wrote. The tag set a deployment states is
//! therefore brought into step here instead, through the surface that service publishes for
//! exactly this: `TagResource` (`POST /v1/tags/{resourceArn}`, which MERGES the submitted
//! `TagMap`) for the keys this deployment adds or re-values, and `UntagResource`
//! (`DELETE /v1/tags/{resourceArn}`, its `tagKeys` an `@httpQuery` list) for the ones it no
//! longer gives the resource — read back by `ListTagsForResource`
//! (`GET /v1/tags/{resourceArn}` -> `tags`), which is what a client asks for them with.
//!
//! ## What is reconciled
//!
//! The set CLOUDFORMATION is the source of, which is the one reconciliation this crate makes for
//! every service whose tags are applied that way ([`super::rest_tag_reconciliation`], where what
//! is computed and what may be taken away are written): what lives here is AppSync's own
//! surface. The held set is read from AppSync itself rather than from the stack's record, so the
//! resource ends up with the declared set whatever else touched it, and a resource whose tags
//! already agree has nothing called about it.
//!
//! ## The ARN
//!
//! All three operations address the resource by the ARN AppSync ISSUED for it — an API's of
//! either family, or a channel namespace's, which is that API's ARN followed by the namespace
//! path — so the caller passes the ARN the resource's own record carries rather than a value
//! built here. A resource that service no longer holds has no tag set to reconcile at all.

use std::collections::BTreeSet;

use serde_json::Value;

use super::rest_tag_reconciliation::{self, Surface};
use super::Refusal;

/// AWS AppSync's tagging surface, as its own model binds the three operations.
pub(super) const SURFACE: Surface = Surface {
    signing_name: "appsync",
    tags_uri: "/v1/tags",
    tags_member: "tags",
    tag_keys_query: "tagKeys",
    // The modelled refusal of all three operations, which is what says there is no tag set left
    // to reconcile.
    not_found: "NotFoundException",
};

/// Bring the tags of the AppSync resource `resource_arn` names to the set this deployment gives
/// it — see [`rest_tag_reconciliation::reconcile`], which is what this is.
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
