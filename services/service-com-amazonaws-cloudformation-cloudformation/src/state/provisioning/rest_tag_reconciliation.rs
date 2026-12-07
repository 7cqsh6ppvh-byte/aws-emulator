// SPDX-License-Identifier: CC0-1.0

//! The tag set a resource that ALREADY EXISTS is to end up carrying, reconciled onto the live
//! resource through a REST-JSON service's own tagging surface.
//!
//! ## Why this is a step of its own
//!
//! Several services take a tag map only on a CREATE, and the map a create carries applies to
//! the resource that call creates and to no resource that already exists; no call that CHANGES
//! one of those resources carries a tag at all. So an IN-PLACE update that applies a changed
//! declaration leaves the live resource carrying whatever its create wrote, and a deployment
//! that changes only the tags asks no call at all. The tag set a deployment states is therefore
//! brought into step here instead, through the three operations such a service publishes for
//! exactly this: `TagResource` (which MERGES the submitted tag map) for the keys this deployment
//! adds or re-values, `UntagResource` (whose tag-key list is bound to the query string) for the
//! ones it no longer gives the resource, and `ListTagsForResource` for what the resource carries
//! now — which is also what a client asks for them with.
//!
//! The three differ between services only in the signing name, the collection the resource's ARN
//! is addressed under, the member a tag map travels in and the code that service answers for a
//! resource it does not hold. That is what a [`Surface`] carries, so the reconciliation itself —
//! which is the part a defect would have to be fixed in — is written ONCE here and each service's
//! own module states its surface ([`super::appconfig_tags`], [`super::appsync_tags`]).
//!
//! ## What is reconciled
//!
//! The set CLOUDFORMATION is the source of. What the resource is to carry is the declaration's
//! own `Tags` plus the tags the stack propagates ([`tags_of`]), less the reserved namespace the
//! tagging call's own tag-key rule refuses ([`applicable_tags`]), which is the same set the
//! create submitted. What may be taken AWAY is narrower: only a key CloudFormation itself gave
//! the resource before this deployment (`applied_before`, [`super::tag_keys_applied_before`]) —
//! every other key on the live resource was written through that service's own `TagResource` on
//! the resource's ARN and is none of a deployment's to remove.
//!
//! The held set is read from the owning service itself rather than from the stack's record, so
//! the resource ends up with the declared set whatever else touched it, and the arithmetic of the
//! two halves is the one every re-tagging arm asks ([`tag_delta`]) — which is what makes this
//! idempotent, and so safe to ask on every deployment: a resource whose tags already agree has
//! nothing called about it. A resource the owning service no longer holds has no tag set to
//! reconcile at all.

use std::collections::BTreeSet;

use serde_json::Value;

use super::{applicable_tags, call_rest_json, percent_encoded, Refusal};
use crate::state::provisioner::{reported_tag_map, tag_delta, tags_as_map, tags_of};

/// One service's tagging surface: everything the three operations differ in between the services
/// that publish them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Surface {
    /// The SigV4 signing name of the service that owns the resource, which is what routes the
    /// in-process call to its own handlers (that model's `sigv4Name`/`endpointPrefix`).
    pub(super) signing_name: &'static str,
    /// The collection the three operations address a resource under, as their `@http` URIs bind
    /// it (`/tags`, `/v1/tags`).
    pub(super) tags_uri: &'static str,
    /// The member a tag map travels in, on the write and on the read alike, as that model spells
    /// it (`Tags`, `tags`).
    pub(super) tags_member: &'static str,
    /// The query parameter `UntagResource` takes the keys to drop in, as its `@httpQuery` names
    /// it.
    pub(super) tag_keys_query: &'static str,
    /// The error code that service answers for a resource it does not hold, which is what says
    /// there is no tag set left to reconcile.
    pub(super) not_found: &'static str,
}

/// Bring the tags of the resource `resource_arn` names to the set this deployment gives it,
/// through the owning service's own `TagResource` and `UntagResource`.
///
/// `declared` is the resource's declaration as this deployment leaves it and `propagated` the
/// stack's own tags; `applied_before` the keys CloudFormation gave the resource before this
/// deployment, which are the only ones a removal may take away. A resource the owning service no
/// longer holds reports success, having no tag set to reconcile.
pub(super) async fn reconcile(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    surface: Surface,
    region: &str,
    resource_arn: &str,
    declared: &Value,
    propagated: &[(String, String)],
    applied_before: &BTreeSet<String>,
) -> Result<(), Refusal> {
    let desired = tags_of(declared, &applicable_tags(propagated));
    let answered = match call(ctx, surface, region, "GET", &tags_uri(surface, resource_arn), None)
        .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == surface.not_found => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let held = reported_tag_map(&answered, surface.tags_member);
    let (added, removed) = tag_delta(&held, &desired);
    // Only the keys this deployment's own predecessor put there are dropped; the rest were
    // written through that service's own tagging call and stay where they are.
    let removed: Vec<String> = removed
        .into_iter()
        .filter(|key| applied_before.contains(key))
        .collect();
    if !added.is_empty() {
        // `TagResource` MERGES the map it is given, so the keys this deployment adds or
        // re-values are the whole of what it carries; an empty half is not sent at all, there
        // being nothing for such a call to assign.
        let request = Value::Object(
            [(
                surface.tags_member.to_string(),
                Value::Object(tags_as_map(&added)),
            )]
            .into_iter()
            .collect(),
        );
        call(
            ctx,
            surface,
            region,
            "POST",
            &tags_uri(surface, resource_arn),
            Some(&request),
        )
        .await?;
    }
    if !removed.is_empty() {
        call(
            ctx,
            surface,
            region,
            "DELETE",
            &untag_uri(surface, resource_arn, &removed),
            None,
        )
        .await?;
    }
    Ok(())
}

/// The URI the tagging operations address one resource at, with the ARN escaped as a single path
/// segment ([`percent_encoded`]) so its own `:` and `/` reach that operation as ONE label rather
/// than as extra URI structure.
fn tags_uri(surface: Surface, resource_arn: &str) -> String {
    format!("{}/{}", surface.tags_uri, percent_encoded(resource_arn))
}

/// That URI with the keys `UntagResource` is to drop as its query list — one parameter per key,
/// which is how a list bound to a query string travels.
fn untag_uri(surface: Surface, resource_arn: &str, keys: &[String]) -> String {
    let parameters = keys
        .iter()
        .map(|key| format!("{}={}", surface.tag_keys_query, percent_encoded(key)))
        .collect::<Vec<String>>()
        .join("&");
    format!("{}?{parameters}", tags_uri(surface, resource_arn))
}

/// Call one of those operations on the `restJson1` wire the owning model declares, on the URI
/// that operation's own `@http` binding states.
async fn call(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    surface: Surface,
    region: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json(ctx, surface.signing_name, region, method, uri, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two surfaces this crate's own modules state, as the rows below are read against.
    const APPCONFIG: Surface = super::super::appconfig_tags::SURFACE;
    const APPSYNC: Surface = super::super::appsync_tags::SURFACE;

    /// RULE: the keys an untagging call drops travel as one query parameter each — named as that
    /// service's own `@httpQuery` names it — with every value escaped as a single query value.
    #[test]
    fn an_untagging_uri_carries_one_parameter_per_key() {
        const ARN: &str = "arn:aws:appconfig:us-west-2:000000000000:application/abc123";
        for (case, surface, keys, expected) in [
            ("one key", APPCONFIG, vec!["team".to_string()], "tagKeys=team"),
            (
                "two keys",
                APPSYNC,
                vec!["team".to_string(), "cost-centre".to_string()],
                "tagKeys=team&tagKeys=cost-centre",
            ),
            (
                "a key carrying characters a query value escapes",
                APPCONFIG,
                vec!["owner/team name".to_string()],
                "tagKeys=owner%2Fteam%20name",
            ),
        ] {
            let uri = untag_uri(surface, ARN, &keys);
            let expected = format!("{}?{expected}", tags_uri(surface, ARN));
            assert_eq!(uri, expected, "case {case:?}: untagging URI is {uri:?}");
        }
    }

    /// RULE: an ARN reaches the tagging operation as ONE path segment under the collection that
    /// service binds, so its own `:` and `/` are not extra URI structure.
    #[test]
    fn a_tagging_uri_carries_the_arn_as_one_segment_of_its_own_collection() {
        const ARN: &str = "arn:aws:appconfig:us-west-2:000000000000:extension/abc123/1";
        const ESCAPED: &str =
            "arn%3Aaws%3Aappconfig%3Aus-west-2%3A000000000000%3Aextension%2Fabc123%2F1";
        for (case, surface, expected) in [
            ("the collection AppConfig binds", APPCONFIG, "/tags"),
            ("the collection AppSync binds", APPSYNC, "/v1/tags"),
        ] {
            let uri = tags_uri(surface, ARN);
            assert_eq!(
                uri,
                format!("{expected}/{ESCAPED}"),
                "case {case:?}: the ARN is escaped as one segment, got {uri:?}"
            );
        }
    }
}
