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
//! The set CLOUDFORMATION is the source of. What the resource is to carry is the declaration's
//! own `Tags` plus the tags the stack propagates ([`tags_of`]), less the reserved namespace the
//! tagging call's own `TagKey` rule refuses ([`applicable_tags`]), which is the same set the
//! create submitted. What may be taken AWAY is narrower: only a key CloudFormation itself gave
//! the resource before this deployment (`applied_before`,
//! [`super::tag_keys_applied_before`]) — every other key on the live resource was written
//! through that service's own `TagResource` on the resource's ARN and is none of a deployment's
//! to remove.
//!
//! The held set is read from AppSync itself rather than from the stack's record, so the
//! resource ends up with the declared set whatever else touched it, and the arithmetic of the
//! two halves is the one every re-tagging arm asks ([`tag_delta`]) — which is what makes this
//! idempotent, and so safe to ask on every deployment: a resource whose tags already agree has
//! nothing called about it.
//!
//! ## The ARN
//!
//! All three operations address the resource by the ARN AppSync ISSUED for it — an API's of
//! either family, or a channel namespace's, which is that API's ARN followed by the namespace
//! path — so the caller passes the ARN the resource's own record carries rather than a value
//! built here. A resource that service no longer holds has no tag set to reconcile at all.

use std::collections::BTreeSet;

use serde_json::Value;

use super::{applicable_tags, call_rest_json, percent_encoded, Refusal};
use crate::state::provisioner::{reported_tag_map, tag_delta, tags_as_map, tags_of};

/// The SigV4 signing name of the service that owns these resources, which is what routes the
/// in-process call to AWS AppSync's own handlers (that model's `sigv4Name`/`endpointPrefix`).
const APPSYNC_SIGNING_NAME: &str = "appsync";

/// The error code AppSync answers for a resource it does not hold (`NotFoundException`, the
/// modelled refusal of all three tagging operations), which is what says there is no tag set
/// left to reconcile.
const NOT_FOUND: &str = "NotFoundException";

/// The member a tag set travels in, on the write and on the read alike (`TagResource$tags` and
/// `ListTagsForResourceResponse$tags`, each a `TagMap` of key to value).
const TAGS_MEMBER: &str = "tags";

/// The parameter `UntagResource` takes the keys to drop in: a list bound to the query string
/// (`tagKeys`, an `@httpQuery`), so it travels as one parameter per key.
const TAG_KEYS_QUERY: &str = "tagKeys";

/// The collection the three tagging operations address a resource under
/// (`/v1/tags/{resourceArn}`).
const TAGS_URI: &str = "/v1/tags";

/// Bring the tags of the AppSync resource `resource_arn` names to the set this deployment gives
/// it, through that service's own `TagResource` and `UntagResource`.
///
/// `declared` is the resource's declaration as this deployment leaves it and `propagated` the
/// stack's own tags; `applied_before` the keys CloudFormation gave the resource before this
/// deployment, which are the only ones a removal may take away. A resource AppSync no longer
/// holds reports success, having no tag set to reconcile.
pub(super) async fn reconcile(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
    declared: &Value,
    propagated: &[(String, String)],
    applied_before: &BTreeSet<String>,
) -> Result<(), Refusal> {
    let desired = tags_of(declared, &applicable_tags(propagated));
    let answered = match call_appsync(ctx, region, "GET", &tags_uri(resource_arn), None).await {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == NOT_FOUND => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let held = reported_tag_map(&answered, TAGS_MEMBER);
    let (added, removed) = tag_delta(&held, &desired);
    // Only the keys this deployment's own predecessor put there are dropped; the rest were
    // written through that service's own tagging call and stay where they are.
    let removed: Vec<String> = removed
        .into_iter()
        .filter(|key| applied_before.contains(key))
        .collect();
    if !added.is_empty() {
        // `TagResource` MERGES the map it is given, so the keys this deployment adds or
        // re-values are the whole of what it carries; the member's own `@length(min: 1)` is
        // why an empty half is not sent at all.
        let request = Value::Object(
            [(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&added)))]
                .into_iter()
                .collect(),
        );
        call_appsync(
            ctx,
            region,
            "POST",
            &tags_uri(resource_arn),
            Some(&request),
        )
        .await?;
    }
    if !removed.is_empty() {
        call_appsync(
            ctx,
            region,
            "DELETE",
            &untag_uri(resource_arn, &removed),
            None,
        )
        .await?;
    }
    Ok(())
}

/// The URI the tagging operations address one resource at, with the ARN escaped as a single
/// path segment ([`percent_encoded`]) so its own `:` and `/` reach that operation as ONE label
/// rather than as extra URI structure.
fn tags_uri(resource_arn: &str) -> String {
    format!("{TAGS_URI}/{}", percent_encoded(resource_arn))
}

/// That URI with the keys `UntagResource` is to drop as its `tagKeys` query list — one
/// parameter per key, which is how a list bound to a query string travels.
fn untag_uri(resource_arn: &str, keys: &[String]) -> String {
    let parameters = keys
        .iter()
        .map(|key| format!("{TAG_KEYS_QUERY}={}", percent_encoded(key)))
        .collect::<Vec<String>>()
        .join("&");
    format!("{}?{parameters}", tags_uri(resource_arn))
}

/// Call one AWS AppSync operation on the `restJson1` wire its model declares, on the URI that
/// operation's own `@http` binding states.
async fn call_appsync(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json(ctx, APPSYNC_SIGNING_NAME, region, method, uri, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the keys an untagging call drops travel as one `tagKeys` parameter each, every
    /// value escaped as a single query value.
    #[test]
    fn an_untagging_uri_carries_one_parameter_per_key() {
        const ARN: &str = "arn:aws:appsync:us-west-2:000000000000:apis/abcdefghijklmnopqrstuvwxyz";
        for (case, keys, expected) in [
            ("one key", vec!["team".to_string()], "tagKeys=team"),
            (
                "two keys",
                vec!["team".to_string(), "cost-centre".to_string()],
                "tagKeys=team&tagKeys=cost-centre",
            ),
            (
                "a key carrying characters a query value escapes",
                vec!["owner/team name".to_string()],
                "tagKeys=owner%2Fteam%20name",
            ),
        ] {
            let uri = untag_uri(ARN, &keys);
            let expected = format!("{}?{expected}", tags_uri(ARN));
            assert_eq!(uri, expected, "case {case:?}: expected {expected}, got {uri}");
        }
    }
}
