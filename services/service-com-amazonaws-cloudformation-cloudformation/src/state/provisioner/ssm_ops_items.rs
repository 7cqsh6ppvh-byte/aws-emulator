// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arm of AWS Systems Manager OpsCenter: the OpsItem an
//! `AWS::SSM::OpsItem` declares. One file of [`super`]'s per-type arms, dispatched to by its
//! `Provisioner`.
//!
//! ## What the type is
//!
//! An OpsItem is not a NAMED resource of that service: `CreateOpsItem` takes the operational
//! issue's own `Title`, `Description` and `Source` and answers the `OpsItemId` it MINTED —
//! the `oi-…` value every Systems Manager call on one takes (`GetOpsItem$OpsItemId`,
//! `UpdateOpsItem$OpsItemId`) — beside the `OpsItemArn` it built around that id, which is what
//! this type's `Ref` returns. So the create replaces the stand-in the naming rules computed
//! with the identifier that service answered, which is why
//! `template::identity_is_service_assigned` names the type
//! (`smithy_query(operation="CreateOpsItem,GetOpsItem,UpdateOpsItem",
//! model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/\
//! com-amazonaws-ssm-amazonssm.json")`).
//!
//! ## What the delete is
//!
//! `DeleteOpsItem` removes the item the id names, which is what deleting this resource means:
//! after the stack's deletion `GetOpsItem` answers for no such item. An item that service
//! already holds none of is in the state the delete asks for.

use super::*;

/// The resource type this module provisions.
pub(in crate::state) const SSM_OPS_ITEM: &str = "AWS::SSM::OpsItem";

/// The Systems Manager operations this module asks for, by name: the one that creates an
/// OpsItem, the one that changes one and the one that reads one back.
///
/// Named rather than spelled at each call because the provider REPORTS which of them was
/// refused ([`handler_refusal`]), so the name in the report and the name in the
/// `X-Amz-Target` cannot drift apart.
const CREATE_OPS_ITEM: &str = "CreateOpsItem";
const UPDATE_OPS_ITEM: &str = "UpdateOpsItem";
const GET_OPS_ITEM: &str = "GetOpsItem";
const DELETE_OPS_ITEM: &str = "DeleteOpsItem";

/// The error code Systems Manager answers for an OpsItem it does not hold
/// (`OpsItemNotFoundException`: the modelled refusal of its read and its update).
const OPS_ITEM_NOT_FOUND: &str = "OpsItemNotFoundException";

/// The member that carries the id Systems Manager minted, the one that carries the ARN it
/// built around it, and the one the read answers the item itself under.
const OPS_ITEM_ID: &str = "OpsItemId";
const OPS_ITEM_ARN: &str = "OpsItemArn";
const OPS_ITEM: &str = "OpsItem";

/// The `AWS::SSM::OpsItem` properties `CreateOpsItem` takes under the SAME member name.
///
/// Source: `smithy_query(operation="CreateOpsItem")` — every property of the type is a member
/// of that request, spelled identically, except `Tags`, which reaches the request as the
/// `[{Key, Value}]` list that model's own `Tag` shape spells ([`tags_as_list`]).
const OPS_ITEM_MEMBERS: &[&str] = &[
    "ActualEndTime",
    "ActualStartTime",
    "Category",
    "Description",
    "Notifications",
    "OperationalData",
    "OpsItemType",
    "PlannedEndTime",
    "PlannedStartTime",
    "Priority",
    "RelatedOpsItems",
    "Severity",
    "Source",
    "Title",
];

/// The same properties `UpdateOpsItem` takes, which is every one of the create's but two:
/// `Source` is a member of the create alone — no call of that service moves an OpsItem to
/// another source, which is why `template::replacement_properties` names the property for this
/// type — and `Tags` is applied by that service's own tagging calls rather than by the update.
const UPDATED_OPS_ITEM_MEMBERS: &[&str] = &[
    "ActualEndTime",
    "ActualStartTime",
    "Category",
    "Description",
    "Notifications",
    "OperationalData",
    "PlannedEndTime",
    "PlannedStartTime",
    "Priority",
    "RelatedOpsItems",
    "Severity",
    "Title",
];

/// The members `GetOpsItem` reports an OpsItem's own properties under, as
/// `(property, member)`: that read answers an `OpsItem` structure whose members carry the very
/// names the type declares its properties by.
const REPORTED_OPS_ITEM_MEMBERS: &[(&str, &str)] = &[
    ("Category", "Category"),
    ("Description", "Description"),
    ("Notifications", "Notifications"),
    ("OperationalData", "OperationalData"),
    ("OpsItemType", "OpsItemType"),
    ("Priority", "Priority"),
    ("RelatedOpsItems", "RelatedOpsItems"),
    ("Severity", "Severity"),
    ("Source", "Source"),
    ("Title", "Title"),
];

/// Create the OpsItem an `AWS::SSM::OpsItem` declares, so a client that deployed the stack and
/// then calls `ssm get-ops-item` with the identifier the stack published reads the item back
/// rather than being refused the value as no OpsItem at all.
///
/// "Ref returns the OpsItem ARN", which is the identifier Systems Manager built around the id
/// it minted (`CreateOpsItem` answers both) and which `GetOpsItem` addresses an item by
/// (`GetOpsItem$OpsItemArn`) — so the ARN REPLACES the stand-in the naming rules computed, and
/// the `oi-…` id the calls that take one need is the last segment of it ([`minted_id`]).
pub(super) async fn create_ssm_ops_item(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_request(&resource.properties, OPS_ITEM_MEMBERS);
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert("Tags".to_string(), tags_as_list(&tags, UPPER_CASED_TAG));
    }
    let answered = call_ssm(ctx, region, CREATE_OPS_ITEM, &Value::Object(request))
        .await
        .map_err(|refusal| handler_refusal(CREATE_OPS_ITEM, refusal))?;
    // "Ref returns the OpsItem ARN", so the identifier the stack publishes is the one that
    // service built around the id it minted ([`answered_id`] reports an answer carrying none as
    // the failed create it is).
    let ops_item_arn = answered_id(&answered, OPS_ITEM_ARN, "OpsItem")?;
    Ok(Created {
        physical_resource_id: Some(ops_item_arn),
        attributes: BTreeMap::new(),
    })
}

/// The `oi-…` id inside an OpsItem's ARN: the last segment of its resource path
/// (`arn:…:ssm:<region>:<account>:opsitem/<id>`), which is the member every call that takes an
/// id carries (`UpdateOpsItem$OpsItemId`, `GetOpsItem$OpsItemId`).
///
/// Read off the identifier the stack published rather than remembered beside it, so the id the
/// calls use and the identifier `Ref` returns cannot drift apart. An identifier carrying no
/// path is passed through: it is the id itself, which is what a record from before the ARN was
/// published carries.
fn minted_id(physical_resource_id: &str) -> &str {
    physical_resource_id
        .rsplit_once('/')
        .map_or(physical_resource_id, |(_, id)| id)
}

/// Apply a CHANGED declaration to the OpsItem the stack created, through `UpdateOpsItem` —
/// the one call that changes an OpsItem that exists, addressed by the id the create minted, so
/// the item keeps its identity.
pub(super) async fn update_ssm_ops_item(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let mut request = declared_request(declared, UPDATED_OPS_ITEM_MEMBERS);
    request.insert(
        OPS_ITEM_ID.to_string(),
        Value::String(minted_id(&resource.physical_resource_id).to_string()),
    );
    call_ssm(ctx, region, UPDATE_OPS_ITEM, &Value::Object(request))
        .await
        .map_err(|refusal| handler_refusal(UPDATE_OPS_ITEM, refusal))?;
    Ok(Created::default())
}

/// Delete the OpsItem a stack created, by the id it carries — the `oi-…` value inside the
/// identifier the stack published ([`minted_id`]), which is the member `DeleteOpsItem` takes.
///
/// An item Systems Manager no longer holds (`OPS_ITEM_NOT_FOUND`, judged on the CODE and never
/// on a message that carries the request's own values) is already in the state the delete asks
/// for.
pub(super) async fn delete_ssm_ops_item(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ OPS_ITEM_ID: minted_id(physical_resource_id) });
    match call_ssm(ctx, region, DELETE_OPS_ITEM, &request).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == OPS_ITEM_NOT_FOUND => Ok(()),
        Err(refusal) => Err(handler_refusal(DELETE_OPS_ITEM, refusal)),
    }
}

/// The OpsItem's configuration as Systems Manager reports it, for drift detection: the members
/// `GetOpsItem` answers for the id that is this resource's physical id, under the property
/// names the type declares. One that service no longer holds
/// (`OPS_ITEM_NOT_FOUND`, judged on the CODE and never on a message that carries the request's
/// own values) was deleted, which is what `None` reports.
pub(super) async fn describe_ssm_ops_item(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ OPS_ITEM_ID: minted_id(physical_resource_id) });
    match call_ssm(ctx, region, GET_OPS_ITEM, &request).await {
        Ok(answer) => Ok(Some(reported_as_properties(
            &reported_member(&answer, OPS_ITEM),
            REPORTED_OPS_ITEM_MEMBERS,
        ))),
        Err(refusal) if refusal.code == OPS_ITEM_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}
