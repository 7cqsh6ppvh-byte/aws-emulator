// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the AWS Batch CONSUMABLE RESOURCE: the resource an
//! `AWS::Batch::ConsumableResource` declares, created in AWS Batch itself. One file of
//! [`super`]'s per-type arms, dispatched to by its `Provisioner`, beside the compute
//! environment, job queue and service environment arms the same owning service has
//! ([`super::network_and_delivery`]), the job-definition arms
//! ([`super::batch_job_definitions`]) and the sharing-plane arms
//! ([`super::batch_share_policies`]).
//!
//! ## Why it is really created, and what the stack publishes for it
//!
//! A consumable resource is what a job's `consumableResourceProperties` CLAIMS quantity of:
//! a job definition's `consumableResourceList` names one by "the name or ARN of the
//! consumable resource", and AWS Batch resolves that against the resources it holds — so a
//! stack that recorded a resource row without asking that service for one publishes an
//! identifier nothing answers to, and a client cannot read, update or submit against the
//! resource the template declared.
//!
//! "Ref returns the consumable resource ARN", which is also what the type's
//! `ConsumableResourceArn` attribute publishes: the one handle `DescribeConsumableResource`,
//! `UpdateConsumableResource` and `DeleteConsumableResource` take. That ARN is built from the
//! Region, the account and the resource's name (`consumable_resource_arn` in AWS Batch's own
//! state module), so CloudFormation computes the same value that service mints and the create
//! confirms it.
//!
//! ## The properties
//!
//! The type's properties are `CreateConsumableResource`'s own members spelled with an
//! upper-case initial, with two exceptions this module carries: the resource's own NAME
//! addresses the create rather than travelling beside the others — it is the name
//! CloudFormation decided, read back off the ARN that is the resource's physical id — and
//! `Tags` is rebuilt, so the resource carries the tags CloudFormation gives it beside the
//! declared ones, as the tag MAP that create takes.
//!
//! A declared property these arms do not carry is REFUSED rather than dropped
//! ([`refuse_unmapped_properties`]): a resource created with less than its declaration asked
//! for is the shallow success these arms exist to avoid.

use super::*;

/// The URIs the calls this type needs are bound to, from the AWS Batch model's own `@http`
/// traits (`smithy_query(query="operation", operation="CreateConsumableResource,\
/// DeleteConsumableResource,ListConsumableResources,UpdateConsumableResource")`: each is a
/// `POST`).
const BATCH_CREATE_CONSUMABLE_RESOURCE_URI: &str = "/v1/createconsumableresource";
const BATCH_DELETE_CONSUMABLE_RESOURCE_URI: &str = "/v1/deleteconsumableresource";
const BATCH_LIST_CONSUMABLE_RESOURCES_URI: &str = "/v1/listconsumableresources";
const BATCH_UPDATE_CONSUMABLE_RESOURCE_URI: &str = "/v1/updateconsumableresource";

/// The members `CreateConsumableResource` names a resource's own name and ARN by, and the
/// ATTRIBUTE `AWS::Batch::ConsumableResource` publishes that ARN through `Fn::GetAtt`.
const CONSUMABLE_RESOURCE_NAME_MEMBER: &str = "consumableResourceName";
const CONSUMABLE_RESOURCE_ARN_MEMBER: &str = "consumableResourceArn";
pub(crate) const CONSUMABLE_RESOURCE_ARN_ATTRIBUTE: &str = "ConsumableResourceArn";

/// The member `DeleteConsumableResource` and `UpdateConsumableResource` address one by
/// ("the name or ARN of the consumable resource"), and the member `ListConsumableResources`
/// answers its summaries under.
const CONSUMABLE_RESOURCE_MEMBER: &str = "consumableResource";
const CONSUMABLE_RESOURCES_MEMBER: &str = "consumableResources";

/// The property the type takes its own NAME from, which addresses the create rather than
/// travelling beside the other members, and the one carrying the resource's tags, which is
/// rebuilt rather than carried.
const CONSUMABLE_RESOURCE_NAME_PROPERTY: &str = "ConsumableResourceName";
const TAGS_PROPERTY: &str = "Tags";

/// The property stating how much of the resource exists, which is the one an update can
/// change on the resource that already exists.
const TOTAL_QUANTITY_PROPERTY: &str = "TotalQuantity";

/// Every property `AWS::Batch::ConsumableResource` publishes.
///
/// Source: AWS's CloudFormation resource reference for the type against
/// `CreateConsumableResource`'s own members (`smithy_query(query="operation",
/// operation="CreateConsumableResource")`: `consumableResourceName`, `totalQuantity`,
/// `resourceType` and `tags`), which are these with a lower-case initial.
const CONSUMABLE_RESOURCE_PROPERTIES: &[&str] = &[
    CONSUMABLE_RESOURCE_NAME_PROPERTY,
    "ResourceType",
    TAGS_PROPERTY,
    TOTAL_QUANTITY_PROPERTY,
];

/// The properties whose value goes through unchanged under its lower-camel member name:
/// whether the resource is replenished after a job completes, and how much of it exists.
const CONSUMABLE_RESOURCE_MEMBERS: &[(&str, &str)] = &[
    ("ResourceType", "resourceType"),
    (TOTAL_QUANTITY_PROPERTY, "totalQuantity"),
];

/// The `operation` `UpdateConsumableResource` applies when the quantity the request carries
/// IS the resource's new total: "SET … sets the quantity of the resource to the value
/// specified by the quantity parameter". A declaration states the total the resource is to
/// have, not an increment, so this is the arithmetic a changed `TotalQuantity` asks for
/// (`smithy_query(query="doc", shape="UpdateConsumableResourceRequest",
/// member="operation")`).
const CONSUMABLE_RESOURCE_UPDATE_SET: &str = "SET";

/// How many pages of consumable resources to walk while looking for one.
///
/// `ListConsumableResources` is paginated ("returns up to 100 results and a `nextToken`"),
/// and the answer to "does this resource still exist" is only final once the pages are
/// exhausted — so the walk follows the token rather than reading the first page, bounded by
/// this constant because the pages come from another service and a caller's question may not
/// depend on that service answering a terminating token.
const BATCH_CONSUMABLE_RESOURCE_PAGES: usize = 20;

/// The filter `ListConsumableResources` narrows its listing by a resource's NAME with, and
/// the members a filter entry carries (`smithy_query(query="shape",
/// shape="ListConsumableResourcesFilter")`: `name` and `values`). The documented filter name
/// is `CONSUMABLE_RESOURCE_NAME`.
const CONSUMABLE_RESOURCE_NAME_FILTER: &str = "CONSUMABLE_RESOURCE_NAME";

/// Create the consumable resource an `AWS::Batch::ConsumableResource` declares, in AWS Batch
/// itself — so the ARN the stack publishes is one `batch describe-consumable-resource`
/// resolves, and one the `ConsumableResourceList` of a job definition in the same stack can
/// name.
///
/// `consumableResourceName` is the name CloudFormation decided — the declared
/// `ConsumableResourceName`, or the generated one — read back off the ARN that is this
/// resource's physical id, exactly as the sibling Batch arms read theirs.
///
/// `Err` is that service's own refusal of the resource — a negative `totalQuantity`, a
/// `resourceType` outside its documented set, a name already taken — which is what the
/// resource fails with, because a create that did not answer 2xx created nothing.
pub(super) async fn create_batch_consumable_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, CONSUMABLE_RESOURCE_PROPERTIES)?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    request.insert(
        CONSUMABLE_RESOURCE_NAME_MEMBER.to_string(),
        Value::String(batch_resource_name(&resource.physical_resource_id).to_string()),
    );
    copy_members(&properties, CONSUMABLE_RESOURCE_MEMBERS, &mut request);
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert("tags".to_string(), Value::Object(tags));
    }
    let answered = call_rest_json(
        ctx,
        BATCH_SIGNING_NAME,
        region,
        "POST",
        BATCH_CREATE_CONSUMABLE_RESOURCE_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let arn = consumable_resource_identifier(&answered, resource)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(CONSUMABLE_RESOURCE_ARN_ATTRIBUTE.to_string(), arn.clone());
    Ok(Created {
        physical_resource_id: Some(arn),
        attributes,
    })
}

/// Apply a changed declaration to the consumable resource the stack created, through
/// `UpdateConsumableResource` — the one call AWS Batch publishes for changing one that
/// exists, which takes the total quantity it now holds.
///
/// The resource keeps the ARN the create confirmed, which is what a job definition's
/// `ConsumableResourceList` names it by, so raising or lowering the quantity behind it
/// invalidates no reference of the stack. The two properties that call has no member for —
/// the resource's own name and its `ResourceType` — replace the resource instead
/// ([`super::super::template::replacement_properties`],
/// [`super::super::template::name_is_create_only`]).
pub(super) async fn update_batch_consumable_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let mut attributes = BTreeMap::new();
    attributes.insert(
        CONSUMABLE_RESOURCE_ARN_ATTRIBUTE.to_string(),
        resource.physical_resource_id.clone(),
    );
    // A declaration that states no total asks for no change to one: `quantity` is the only
    // member of that call beyond the resource it addresses, and sending a value invented
    // here would be a change the template never asked for.
    let Some(total) = declared
        .get(TOTAL_QUANTITY_PROPERTY)
        .filter(|value| !value.is_null())
        .cloned()
    else {
        return Ok(Some(Created::attributes(attributes)));
    };
    let mut request = Map::new();
    request.insert(
        CONSUMABLE_RESOURCE_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    request.insert(
        "operation".to_string(),
        Value::String(CONSUMABLE_RESOURCE_UPDATE_SET.to_string()),
    );
    request.insert("quantity".to_string(), total);
    call_rest_json(
        ctx,
        BATCH_SIGNING_NAME,
        region,
        "POST",
        BATCH_UPDATE_CONSUMABLE_RESOURCE_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(Some(Created::attributes(attributes)))
}

/// Delete the consumable resource a stack created, addressed by the ARN AWS Batch knows it
/// by — this resource's physical id, which is what `Ref` returns for the type.
///
/// A resource that service no longer holds is already in the state this asks for, and its
/// own delete answers that as the success it is, so there is nothing to check first. A
/// resource jobs still hold quantity of is that service's refusal to give, and the stack
/// reports it.
pub(super) async fn delete_batch_consumable_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    call_rest_json(
        ctx,
        BATCH_SIGNING_NAME,
        region,
        "POST",
        BATCH_DELETE_CONSUMABLE_RESOURCE_URI,
        Some(&serde_json::json!({ CONSUMABLE_RESOURCE_MEMBER: physical_resource_id })),
    )
    .await
    .map(|_answered| ())
}

/// The resource as AWS Batch reports it, read by the ARN that is this resource's physical id
/// — the summary `ListConsumableResources` carries for it, or `None` where that service
/// holds none.
///
/// `DescribeConsumableResource` is not the reader here: it REFUSES an identifier it holds no
/// resource for, so a caller could tell "no longer there" from any other refusal only by
/// reading a message. The listing answers a LIST instead, so a resource that is gone is
/// simply absent from it — the same reading every other AWS Batch type's drift read makes
/// ([`batch_described`]).
pub(super) async fn describe_batch_consumable_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let name = batch_resource_name(physical_resource_id).to_string();
    let mut token: Option<String> = None;
    for _ in 0..BATCH_CONSUMABLE_RESOURCE_PAGES {
        let mut request = Map::new();
        request.insert(
            "filters".to_string(),
            serde_json::json!([{
                "name": CONSUMABLE_RESOURCE_NAME_FILTER,
                "values": [name],
            }]),
        );
        if let Some(token) = &token {
            request.insert("nextToken".to_string(), Value::String(token.clone()));
        }
        let answered = call_rest_json(
            ctx,
            BATCH_SIGNING_NAME,
            region,
            "POST",
            BATCH_LIST_CONSUMABLE_RESOURCES_URI,
            Some(&Value::Object(request)),
        )
        .await?;
        let found = answered
            .get(CONSUMABLE_RESOURCES_MEMBER)
            .and_then(Value::as_array)
            .and_then(|summaries| {
                summaries
                    .iter()
                    .find(|summary| {
                        summary
                            .get(CONSUMABLE_RESOURCE_ARN_MEMBER)
                            .and_then(Value::as_str)
                            == Some(physical_resource_id)
                    })
                    .cloned()
            });
        if found.is_some() {
            return Ok(found);
        }
        token = answered
            .get("nextToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(ToString::to_string);
        if token.is_none() {
            return Ok(None);
        }
    }
    Err(Refusal {
        code: "ClientException".to_string(),
        message: format!(
            "AWS Batch reported more than {BATCH_CONSUMABLE_RESOURCE_PAGES} pages of \
             consumable resources, so whether it still holds {physical_resource_id} is not \
             known"
        ),
    })
}

/// The ARN AWS Batch answered the create with.
///
/// A create that identified nothing is no created resource: the resource FAILS rather than
/// the stack publishing an identifier no call of that service takes — the same reading the
/// sibling Batch arms make of their own answers.
fn consumable_resource_identifier(
    answered: &Value,
    resource: &StoredResource,
) -> Result<String, Refusal> {
    answered
        .get(CONSUMABLE_RESOURCE_ARN_MEMBER)
        .and_then(Value::as_str)
        .filter(|identifier| !identifier.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "AWS Batch reported no {CONSUMABLE_RESOURCE_ARN_MEMBER} for the {} it created",
                resource.resource_type
            ),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::template::BATCH_CONSUMABLE_RESOURCE;

    /// One declared resource of the type, for the tables below.
    fn declared(physical: &str, properties: Value) -> StoredResource {
        StoredResource {
            logical_id: "Subject".to_string(),
            resource_type: BATCH_CONSUMABLE_RESOURCE.to_string(),
            physical_resource_id: physical.to_string(),
            attributes: BTreeMap::new(),
            metadata: None,
            properties,
            materialised: false,
            deletion_policy: None,
            update_replace_policy: None,
        }
    }

    /// The declared properties reach `CreateConsumableResource` under that call's own member
    /// names, and the name the create is addressed by is the one the resource's identifier
    /// carries — whether the template declared it or CloudFormation generated it.
    #[test]
    fn the_declared_properties_are_carried_under_the_api_member_names() {
        for (case, physical, properties, expected) in [
            (
                "a declared name and both members",
                "arn:aws:batch:us-east-1:000000000000:consumable-resource/declared",
                serde_json::json!({
                    "ConsumableResourceName": "declared",
                    "ResourceType": "NON_REPLENISHABLE",
                    "TotalQuantity": 7,
                }),
                serde_json::json!({
                    "consumableResourceName": "declared",
                    "resourceType": "NON_REPLENISHABLE",
                    "totalQuantity": 7,
                }),
            ),
            (
                "a generated name and no members",
                "arn:aws:batch:us-east-1:000000000000:consumable-resource/Stack-Subject-abc",
                serde_json::json!({}),
                serde_json::json!({"consumableResourceName": "Stack-Subject-abc"}),
            ),
            (
                "an identifier that is no consumable-resource ARN",
                "plain-name",
                serde_json::json!({"TotalQuantity": 0}),
                serde_json::json!({"consumableResourceName": "plain-name", "totalQuantity": 0}),
            ),
        ] {
            let resource = declared(physical, properties);
            let declaration = resource
                .properties
                .as_object()
                .cloned()
                .unwrap_or_else(Map::new);
            let mut request = Map::new();
            request.insert(
                CONSUMABLE_RESOURCE_NAME_MEMBER.to_string(),
                Value::String(batch_resource_name(&resource.physical_resource_id).to_string()),
            );
            copy_members(&declaration, CONSUMABLE_RESOURCE_MEMBERS, &mut request);
            let carried = Value::Object(request);
            assert_eq!(
                carried, expected,
                "case {case:?}: expected {expected:?}, got {carried:?}"
            );
        }
    }

    /// A create AWS Batch answered with no ARN created nothing a client could address, so
    /// the resource fails rather than publishing an identifier that resolves to nothing.
    #[test]
    fn a_create_that_identified_nothing_is_refused() {
        for (case, answered, expected) in [
            (
                "an ARN",
                serde_json::json!({
                    "consumableResourceArn":
                        "arn:aws:batch:us-east-1:000000000000:consumable-resource/one",
                }),
                Some("arn:aws:batch:us-east-1:000000000000:consumable-resource/one"),
            ),
            ("no ARN at all", serde_json::json!({}), None),
            (
                "an empty ARN",
                serde_json::json!({"consumableResourceArn": ""}),
                None,
            ),
        ] {
            let resource = declared("plain-name", serde_json::json!({}));
            let identified = consumable_resource_identifier(&answered, &resource);
            let actual = identified.as_deref().ok();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
