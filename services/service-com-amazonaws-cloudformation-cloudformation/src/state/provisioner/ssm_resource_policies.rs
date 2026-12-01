// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arm of an AWS Systems Manager RESOURCE POLICY: the policy an
//! `AWS::SSM::ResourcePolicy` attaches to a Systems Manager resource. One file of [`super`]'s
//! per-type arms, dispatched to by its `Provisioner`.
//!
//! ## What the type is
//!
//! A resource policy is not a NAMED resource of that service: `PutResourcePolicy` takes the
//! ARN of the resource the policy is ON and the policy document, and answers the `PolicyId` it
//! MINTED beside the `PolicyHash` of the version it stored — "ID of the current policy
//! version. The hash helps to prevent a situation where multiple users attempt to overwrite a
//! policy. You must provide this hash when updating or deleting a policy". So:
//!
//! * the resource is known by the COMPOSITE identifier its primary identifier states —
//!   `<PolicyId>|<ResourceArn>`, which is what this type's `Ref` returns — because neither half
//!   addresses the policy on its own: every call on one carries the resource it is on AND the
//!   id that service minted. The create replaces the stand-in the naming rules computed with
//!   it, which is why `template::identity_is_service_assigned` names the type;
//! * every later call on the policy — the put that changes it, the delete that removes it —
//!   carries the hash IN FORCE, which is read off that service rather than remembered here
//!   ([`policy_hash_in_force`]), so a policy another client has overwritten in the meantime is
//!   changed through the hash it really carries instead of being refused a stale one.
//!
//! (`smithy_query(operation="PutResourcePolicy,DeleteResourcePolicy,GetResourcePolicies",
//! model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/\
//! com-amazonaws-ssm-amazonssm.json")`.)

use super::*;

/// The resource type this module provisions.
pub(in crate::state) const SSM_RESOURCE_POLICY: &str = "AWS::SSM::ResourcePolicy";

/// The Systems Manager operations this module asks for, by name: the one that puts a policy on
/// a resource, the one that removes it and the one that reads the policies a resource carries.
///
/// Named rather than spelled at each call because the provider REPORTS which of them was
/// refused ([`handler_refusal`]), so the name in the report and the name in the
/// `X-Amz-Target` cannot drift apart.
const PUT_RESOURCE_POLICY: &str = "PutResourcePolicy";
const DELETE_RESOURCE_POLICY: &str = "DeleteResourcePolicy";
const GET_RESOURCE_POLICIES: &str = "GetResourcePolicies";

/// The error codes Systems Manager answers for a resource, or a policy, it does not hold —
/// each the modelled refusal of the calls above.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const RESOURCE_POLICY_NOT_FOUND: &str = "ResourcePolicyNotFoundException";

/// The members these calls carry: the resource the policy is on, the document itself, the id
/// that service minted for the policy and the hash of the version in force.
const RESOURCE_ARN: &str = "ResourceArn";
const POLICY: &str = "Policy";
const POLICY_ID: &str = "PolicyId";
const POLICY_HASH: &str = "PolicyHash";

/// The attributes this type publishes, which are the two values only that service can produce:
/// the id it minted for the policy and the hash of the version in force — the properties its
/// schema marks read-only.
pub(in crate::state) const SSM_RESOURCE_POLICY_ATTRIBUTES: &[&str] = &[POLICY_HASH, POLICY_ID];

/// The separator the type's COMPOSITE primary identifier joins its two halves with: the policy
/// id that service minted and the ARN of the resource the policy is on, which is the identifier
/// this type's `Ref` returns (`<PolicyId>|<ResourceArn>`).
///
/// Neither half identifies the policy on its own — a policy is addressed by the resource it is
/// on AND its own id, which is what `PutResourcePolicy` and `DeleteResourcePolicy` each take —
/// so both travel as the resource's physical id and are read back out of it
/// ([`addressed_policy`]).
const IDENTIFIER_SEPARATOR: char = '|';

/// The composite identifier a stored policy is known by, from the id that service minted and
/// the resource the policy is on.
fn composite_identifier(policy_id: &str, resource_arn: &str) -> String {
    format!("{policy_id}{IDENTIFIER_SEPARATOR}{resource_arn}")
}

/// The two halves of such an identifier as `(policy id, resource ARN)`.
///
/// An identifier carrying no separator is the policy id alone, and the resource the policy is
/// on is then the one the record's own declaration names — which is where every caller here
/// falls back to, so a record from before the composite identifier was published is still
/// addressable.
fn addressed_policy(resource: &StoredResource) -> (String, String) {
    let declared_arn = reported_text(&resource.properties, RESOURCE_ARN).unwrap_or_default();
    match resource
        .physical_resource_id
        .split_once(IDENTIFIER_SEPARATOR)
    {
        Some((policy_id, resource_arn)) => (policy_id.to_string(), resource_arn.to_string()),
        None => (resource.physical_resource_id.clone(), declared_arn),
    }
}

/// Put the policy an `AWS::SSM::ResourcePolicy` declares on the resource its `ResourceArn`
/// names, so a client that deployed the stack and then calls `ssm get-resource-policies` for
/// that resource reads the policy back.
///
/// The identifier the resource is known by is the COMPOSITE one the type's primary identifier
/// states — the id Systems Manager minted and the resource the policy is on
/// ([`composite_identifier`]) — which REPLACES the stand-in the naming rules computed: it is
/// what `Ref` resolves to, and it carries both halves every later call on the policy takes.
/// The id and the hash of the version that service stored are published beside it
/// ([`SSM_RESOURCE_POLICY_ATTRIBUTES`]).
pub(super) async fn create_ssm_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let request = policy_request(&resource.properties);
    let resource_arn = reported_text(&resource.properties, RESOURCE_ARN).unwrap_or_default();
    let answered = call_ssm(ctx, region, PUT_RESOURCE_POLICY, &Value::Object(request))
        .await
        .map_err(|refusal| handler_refusal(PUT_RESOURCE_POLICY, refusal))?;
    // The id that service minted is half of the identifier the resource is known by, so an
    // answer carrying none is the failed create [`answered_id`] reports it as.
    let policy_id = answered_id(&answered, POLICY_ID, "resource policy")?;
    Ok(Created {
        physical_resource_id: Some(composite_identifier(&policy_id, &resource_arn)),
        attributes: published_attributes(&policy_id, reported_text(&answered, POLICY_HASH)),
    })
}

/// Apply a CHANGED declaration to the policy the stack stored, through the same
/// `PutResourcePolicy` — the call that stores a new version of the policy the id already
/// names, under the hash of the version in force, so the policy keeps its identity.
pub(super) async fn update_ssm_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let mut request = policy_request(declared);
    let (policy_id, held_on) = addressed_policy(resource);
    let resource_arn = reported_text(declared, RESOURCE_ARN).unwrap_or(held_on);
    let Some(hash) = policy_hash_in_force(ctx, region, &resource_arn, &policy_id).await? else {
        // That service holds no such policy any more, so there is no version to overwrite:
        // the put below would be refused the id, and what the declaration asks for is a
        // policy on the resource — which is the create.
        return create_ssm_resource_policy(
            ctx,
            region,
            &StoredResource {
                properties: declared.clone(),
                ..resource.clone()
            },
        )
        .await;
    };
    request.insert(POLICY_ID.to_string(), Value::String(policy_id.clone()));
    request.insert(POLICY_HASH.to_string(), Value::String(hash));
    let answered = call_ssm(ctx, region, PUT_RESOURCE_POLICY, &Value::Object(request))
        .await
        .map_err(|refusal| handler_refusal(PUT_RESOURCE_POLICY, refusal))?;
    let stored_id = reported_text(&answered, POLICY_ID).unwrap_or(policy_id);
    Ok(Created {
        physical_resource_id: Some(composite_identifier(&stored_id, &resource_arn)),
        attributes: published_attributes(&stored_id, reported_text(&answered, POLICY_HASH)),
    })
}

/// Remove the policy a stack stored, addressed the way that service addresses one: by the
/// resource it is on, the id the put minted for it and the hash of the version in force. Only
/// the resource's own record carries the first two — the physical id is the policy id — so the
/// delete takes the record.
///
/// A policy that service no longer holds, and a resource it no longer holds, are each already
/// in the state the delete asks for.
pub(super) async fn delete_ssm_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let (policy_id, resource_arn) = addressed_policy(resource);
    if resource_arn.is_empty() {
        // The resource the policy is on is the one its own identifier carries, and a record
        // carrying none names no policy to remove either.
        return Ok(());
    }
    let Some(hash) = policy_hash_in_force(ctx, region, &resource_arn, &policy_id).await? else {
        return Ok(());
    };
    let request = serde_json::json!({
        RESOURCE_ARN: resource_arn,
        POLICY_ID: policy_id,
        POLICY_HASH: hash,
    });
    match call_ssm(ctx, region, DELETE_RESOURCE_POLICY, &request).await {
        Ok(_) => Ok(()),
        Err(refusal)
            if refusal.code == RESOURCE_POLICY_NOT_FOUND || refusal.code == RESOURCE_NOT_FOUND =>
        {
            Ok(())
        }
        Err(refusal) => Err(handler_refusal(DELETE_RESOURCE_POLICY, refusal)),
    }
}

/// The policy's configuration as Systems Manager reports it, for drift detection: the document
/// that service holds under this resource's policy id, on the resource the record names, under
/// the property names the type declares. One it no longer holds was deleted, which is what
/// `None` reports.
pub(super) async fn describe_ssm_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let (policy_id, resource_arn) = addressed_policy(resource);
    if resource_arn.is_empty() {
        return Ok(None);
    }
    let Some(held) = held_policy(ctx, region, &resource_arn, &policy_id).await? else {
        return Ok(None);
    };
    let mut reported = Map::new();
    reported.insert(RESOURCE_ARN.to_string(), Value::String(resource_arn));
    if let Some(policy) = reported_text(&held, POLICY) {
        reported.insert(POLICY.to_string(), Value::String(policy));
    }
    Ok(Some(Value::Object(reported)))
}

/// The hash of the policy version IN FORCE for `policy_id` on `resource_arn`, or `None` where
/// that service holds no such policy.
///
/// Read off Systems Manager rather than remembered here, because the hash is a property of the
/// VERSION rather than of the resource: every put stores a new version and answers a new hash,
/// and the call that changes or removes a policy must carry the one in force.
async fn policy_hash_in_force(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
    policy_id: &str,
) -> Result<Option<String>, Refusal> {
    Ok(held_policy(ctx, region, resource_arn, policy_id)
        .await?
        .and_then(|held| reported_text(&held, POLICY_HASH))
        .filter(|hash| !hash.is_empty()))
}

/// The entry Systems Manager reports for `policy_id` among the policies `resource_arn`
/// carries, or `None` where it reports none.
///
/// That service publishes no read of ONE policy, so the policy is read out of the resource's
/// own listing by the id the put minted — the same position a maintenance window's target is
/// in ([`super::ssm_maintenance_windows`]). A resource that service no longer holds reports no
/// policy either.
async fn held_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
    policy_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ RESOURCE_ARN: resource_arn });
    let answered = match call_ssm(ctx, region, GET_RESOURCE_POLICIES, &request).await {
        Ok(answer) => answer,
        Err(refusal)
            if refusal.code == RESOURCE_NOT_FOUND || refusal.code == RESOURCE_POLICY_NOT_FOUND =>
        {
            return Ok(None)
        }
        Err(refusal) => return Err(refusal),
    };
    Ok(answered
        .get("Policies")
        .and_then(Value::as_array)
        .and_then(|policies| {
            policies
                .iter()
                .find(|held| reported_text(held, POLICY_ID).as_deref() == Some(policy_id))
        })
        .cloned())
}

/// The attributes the type publishes for a policy that was just stored: the id in force and
/// the hash of the version behind it, each left out where that service answered none.
fn published_attributes(policy_id: &str, policy_hash: Option<String>) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert(POLICY_ID.to_string(), policy_id.to_string());
    if let Some(hash) = policy_hash.filter(|hash| !hash.is_empty()) {
        attributes.insert(POLICY_HASH.to_string(), hash);
    }
    attributes
}

/// The request one declaration describes: the resource the policy is on and the document
/// itself, each exactly as the declaration resolved it.
///
/// `Policy` is the one property the template states as a DOCUMENT and the API takes as TEXT
/// ("a resource policy helps you to define the IAM entity … that can manage your Systems
/// Manager resources", `PutResourcePolicy$Policy`), so it is rendered with the one
/// JSON-to-text rule this catalogue has ([`document_text`]).
fn policy_request(properties: &Value) -> Map<String, Value> {
    let mut request = Map::new();
    if let Some(declared) = properties.as_object() {
        if let Some(arn) = declared.get(RESOURCE_ARN).filter(|arn| !arn.is_null()) {
            request.insert(RESOURCE_ARN.to_string(), arn.clone());
        }
        if let Some(policy) = declared.get(POLICY).filter(|policy| !policy.is_null()) {
            request.insert(
                POLICY.to_string(),
                document_text(policy)
                    .map(Value::String)
                    .unwrap_or_else(|| policy.clone()),
            );
        }
    }
    request
}
