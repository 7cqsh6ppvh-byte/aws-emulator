// SPDX-License-Identifier: CC0-1.0

//! The Amazon API Gateway v2 PORTAL PRODUCT arms: the product an
//! `AWS::ApiGatewayV2::PortalProduct` declares, created in the service that owns it so a
//! client's own `GetPortalProduct` and `ListPortalProducts` resolve what the stack
//! publishes. One file of [`super`]'s per-type arms, dispatched to by its `Provisioner`.
//!
//! ## Why it is really created
//!
//! A portal product is what a published developer portal presents: its pages and its REST
//! endpoint pages hang off it, and every one of those calls takes the `portalProductId` API
//! Gateway v2 MINTED — `CreatePortalProduct` takes the product's display name, its
//! description and its tags and no identifier at all, and answers the id together with the
//! ARN it built around it. So a stack whose product exists nowhere publishes an id no page
//! can be created under and no read resolves: `GetPortalProduct` answers its modelled
//! `NotFoundException` for it and nothing can be deleted through that service either.
//!
//! The product's identity is that service's. `CreatePortalProduct` takes no identifier for
//! the product at all — the declaration states its display name, its description and its tags
//! — and answers the `portalProductId` that service minted together with the
//! `portalProductArn` it built around it. That ARN is the type's primary identifier, so it is
//! this resource's physical id and what `Ref` resolves to, and the id travels beside it as the
//! type's other published return value; every call on the product is addressed by that id,
//! which is read back out of the ARN ([`portal_product_id`]).
//!
//! ## The calls
//!
//! Each is the one call that service publishes, on the URI that operation's own `@http`
//! binding declares: `CreatePortalProduct` (`POST /v2/portalproducts`),
//! `UpdatePortalProduct` (`PATCH /v2/portalproducts/{PortalProductId}`),
//! `DeletePortalProduct` (`DELETE /v2/portalproducts/{PortalProductId}`) and
//! `GetPortalProduct` (`GET /v2/portalproducts/{PortalProductId}`) for the drift read.
//!
//! The DISPLAY ORDER is the one property no create takes: `CreatePortalProduct` has no
//! `displayOrder` member — the order is over pages that do not exist until the product
//! does — while `UpdatePortalProduct` does, so a declaration stating one is applied by that
//! patch right after the create rather than dropped.
//!
//! The product's TAGS are the create's own `tags` map; a changed declaration's reach them
//! through that service's `TagResource` and `UntagResource`, which is what
//! [`retag_apigatewayv2_portal_product`] is, because the patch takes no tag member.

use super::*;

/// The resource type these arms serve.
///
/// Visible to the rest of this service's state because the catalogue of declarable types,
/// the naming rules and the return-value catalogue each key their entry for it by this name.
pub(in crate::state) const APIGATEWAYV2_PORTAL_PRODUCT: &str = "AWS::ApiGatewayV2::PortalProduct";

/// The values this type publishes through `Fn::GetAtt`: the id API Gateway v2 minted for the
/// product — the type's primary identifier, which is what its `Ref` returns — the ARN it built
/// around that id, and the instant that service records the product was last changed at.
///
/// Visible to the rest of this service's state because the return-value catalogue names the
/// attributes it computes a stand-in for by them.
pub(in crate::state) const PORTAL_PRODUCT_ID_ATTRIBUTE: &str = "PortalProductId";
pub(in crate::state) const PORTAL_PRODUCT_ARN_ATTRIBUTE: &str = "PortalProductArn";
pub(in crate::state) const PORTAL_PRODUCT_LAST_MODIFIED_ATTRIBUTE: &str = "LastModified";

/// The members every call on a product answers those values in.
const PORTAL_PRODUCT_ID_MEMBER: &str = "portalProductId";
const PORTAL_PRODUCT_ARN_MEMBER: &str = "portalProductArn";
const PORTAL_PRODUCT_LAST_MODIFIED_MEMBER: &str = "lastModified";

/// The collection every portal product of the account lives in, which is what
/// `CreatePortalProduct` is bound to and what one product hangs off as
/// `/v2/portalproducts/{PortalProductId}`.
const APIGATEWAYV2_PORTAL_PRODUCTS_URI: &str = "/v2/portalproducts";

/// The collection a resource of this control plane's TAGS are addressed in:
/// `/v2/tags/{ResourceArn}`, which `TagResource`, `UntagResource` and `GetTags` each bind.
const APIGATEWAYV2_TAGS_URI: &str = "/v2/tags";

/// The member the tagging calls of this control plane carry a tag MAP in.
const TAGS_MEMBER: &str = "tags";

/// The query parameter `UntagResource` takes the keys to drop in, repeated per key.
const TAG_KEYS_PARAMETER: &str = "tagKeys";

/// The property stating the ORDER the product presents its pages in, the one property the
/// create takes no member for ([`create_apigatewayv2_portal_product`] applies it by patch).
const PORTAL_PRODUCT_DISPLAY_ORDER: &str = "DisplayOrder";

/// The properties the create's own members are, in the order the type publishes them: the
/// name the product appears under in a published portal and the description beside it. The
/// tags travel as the create's tag map ([`api_gateway_request`]).
const PORTAL_PRODUCT_CREATE_PROPERTIES: &[&str] = &["Description", "DisplayName"];

/// The one call that MINTS a product, named so the refusal a failed resource reports carries
/// the diagnostic that provider's own SDK client words
/// ([`crate::state::provisioning::sdk_diagnostics`] keys the shape by the called operation).
const CREATE_PORTAL_PRODUCT_OPERATION: &str = "CreatePortalProduct";

/// The URI that addresses ONE product: the `@httpLabel` the read, the patch and the delete
/// each bind, over the id API Gateway v2 minted.
fn portal_product_uri(portal_product_id: &str) -> String {
    format!(
        "{APIGATEWAYV2_PORTAL_PRODUCTS_URI}/{}",
        percent_encoded(portal_product_id)
    )
}

/// The product's own id a portal-product ARN carries: the text after `/portalproducts/`,
/// which is the last segment of that resource path.
///
/// The ONE reading of that ARN in this module, so the read, the patch, the delete and the
/// re-tagging cannot address different products: this resource's physical id is the ARN — the
/// type's primary identifier — while every call on a product takes the id inside it.
fn portal_product_id(arn: &str) -> &str {
    arn.split_once(PORTAL_PRODUCTS_ARN_SEGMENT)
        .map_or("", |(_, id)| id)
}

/// Where a product's own id sits in the resource path of an ARN of this control plane:
/// API Gateway's resource portion for a portal product is `/portalproducts/{id}`, the
/// `GetPortalProduct` URI without its version prefix.
const PORTAL_PRODUCTS_ARN_SEGMENT: &str = "/portalproducts/";

/// The id a resource record addresses its product by: the one inside the ARN it carries as
/// its physical id.
///
/// An identity carrying no such resource path is REFUSED rather than sent as a URI that
/// addresses something else: nothing identifies the product to read, change or delete, so the
/// resource's operation fails instead of reporting a success about another resource.
fn addressed_portal_product(resource: &StoredResource) -> Result<String, Refusal> {
    let id = portal_product_id(&resource.physical_resource_id);
    if id.is_empty() {
        return Err(Refusal {
            code: MISSING_PROPERTY_CODE.to_string(),
            message: format!(
                "the identity recorded for this {} names no portal product",
                resource.resource_type
            ),
        });
    }
    Ok(id.to_string())
}

/// What an answered create or patch reports about the product: the ARN API Gateway v2 built
/// for it — this resource's identity, which is what the type's `Ref` returns — the id it
/// minted, and the instant it records the product was last changed at.
///
/// A call that answered 2xx without the id or the ARN leaves nothing that addresses the
/// product, so it is reported as a failed resource rather than recorded under an identity
/// nothing minted ([`api_gateway_answered`]). The INSTANT is that service's own report and no
/// identity, so a call that answered none leaves the stand-in the naming rules computed in
/// place rather than failing the resource.
fn portal_product_created(answered: &Value, operation: &str) -> Result<Created, Refusal> {
    let portal_product_id = api_gateway_answered(answered, PORTAL_PRODUCT_ID_MEMBER, operation)?;
    let portal_product_arn = api_gateway_answered(answered, PORTAL_PRODUCT_ARN_MEMBER, operation)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(PORTAL_PRODUCT_ID_ATTRIBUTE.to_string(), portal_product_id);
    attributes.insert(
        PORTAL_PRODUCT_ARN_ATTRIBUTE.to_string(),
        portal_product_arn.clone(),
    );
    if let Some(last_modified) = answered
        .get(PORTAL_PRODUCT_LAST_MODIFIED_MEMBER)
        .map(attribute_text)
        .filter(|reported| !reported.is_empty())
    {
        attributes.insert(
            PORTAL_PRODUCT_LAST_MODIFIED_ATTRIBUTE.to_string(),
            last_modified,
        );
    }
    Ok(Created {
        physical_resource_id: Some(portal_product_arn),
        attributes,
    })
}

/// Create the portal product an `AWS::ApiGatewayV2::PortalProduct` declares, so a client that
/// deployed the stack reads it back through `apigatewayv2 GetPortalProduct` on the id the
/// stack published — and can create the pages a published portal presents under it — rather
/// than an identifier that resolves to nothing.
///
/// Every property the create takes a member for IS that member under the same name with its
/// initial letter lower-cased, so the evaluated property document is the request once its
/// member names are re-cased, with the declared tags carried beside the ones CloudFormation
/// gives the resource as the tag map that create takes ([`api_gateway_request`]). A declared
/// DISPLAY ORDER is applied by the patch the create cannot carry it in.
pub(in crate::state) async fn create_apigatewayv2_portal_product(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let request = api_gateway_request(resource, propagated, &[], &[])?;
    let created = call_rest_json_named(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        CREATE_PORTAL_PRODUCT_OPERATION,
        "POST",
        APIGATEWAYV2_PORTAL_PRODUCTS_URI,
        Some(&without_members(&request, PORTAL_PRODUCT_CREATE_PROPERTIES)),
    )
    .await?;
    let created = portal_product_created(&created, CREATE_PORTAL_PRODUCT_OPERATION)?;
    let Some(display_order) = stated_display_order(&resource.properties)? else {
        return Ok(created);
    };
    let addressed = created
        .attributes
        .get(PORTAL_PRODUCT_ID_ATTRIBUTE)
        .cloned()
        .unwrap_or_default();
    if addressed.is_empty() {
        return Ok(created);
    }
    let mut patch = Map::new();
    patch.insert(lower_initial(PORTAL_PRODUCT_DISPLAY_ORDER), display_order);
    let answered = call_rest_json(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "PATCH",
        &portal_product_uri(&addressed),
        Some(&Value::Object(patch)),
    )
    .await?;
    portal_product_created(&answered, "UpdatePortalProduct")
}

/// Apply a changed declaration to the portal product the stack created, so a client that
/// renames a product, re-describes it or re-orders its pages through CloudFormation gets the
/// product it already has changed — under the same id and ARN API Gateway v2 minted for it —
/// rather than a deployment that refuses the change.
///
/// `UpdatePortalProduct` (`PATCH /v2/portalproducts/{PortalProductId}`) is the one call that
/// changes a product that exists, and it takes every property of the type but the tags, which
/// travel through that service's tagging calls ([`retag_apigatewayv2_portal_product`]). A
/// declaration stating none of them asks for nothing this call can apply, so no patch is made
/// and the product stays as it is.
pub(in crate::state) async fn update_apigatewayv2_portal_product(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let mut request = Map::new();
    for property in PORTAL_PRODUCT_CREATE_PROPERTIES {
        if let Some(value) = declared.get(*property).filter(|value| !value.is_null()) {
            request.insert(lower_initial(property), value.clone());
        }
    }
    if let Some(display_order) = stated_display_order(declared)? {
        request.insert(lower_initial(PORTAL_PRODUCT_DISPLAY_ORDER), display_order);
    }
    if request.is_empty() {
        return Ok(Created::attributes(portal_product_attributes(resource)));
    }
    let answered = call_rest_json(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "PATCH",
        &portal_product_uri(&addressed_portal_product(resource)?),
        Some(&Value::Object(request)),
    )
    .await?;
    portal_product_created(&answered, "UpdatePortalProduct")
}

/// Delete the portal product a stack created, addressed by the id inside the ARN it was
/// recorded under. One API Gateway v2 no longer holds (`NotFoundException`, judged on the
/// CODE) is already in the state the delete asks for.
pub(in crate::state) async fn delete_apigatewayv2_portal_product(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let addressed = addressed_portal_product(resource)?;
    api_gateway_deleted(ctx, region, &portal_product_uri(&addressed)).await
}

/// The product's configuration as API Gateway v2 reports it, for drift detection:
/// `GetPortalProduct`'s own record, read by the same id the delete addresses it by. One that
/// service no longer holds (`NotFoundException`) was deleted.
///
/// The properties it reports as SCALARS are the product's display name and its description;
/// its display order is a STRUCTURE on the wire, so it takes no part in the comparison — the
/// position every arm whose property is not a scalar is in, and what `super::drift`
/// documents.
pub(in crate::state) async fn describe_apigatewayv2_portal_product(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let addressed = addressed_portal_product(resource)?;
    match read_apigatewayv2_portal_product(ctx, region, &addressed).await? {
        Some(product) => Ok(Some(reported_as_properties(
            &product,
            &[
                ("Description", "description"),
                ("DisplayName", "displayName"),
            ],
        ))),
        None => Ok(None),
    }
}

/// Bring the tags of the portal product a resource record names to the ones this deployment
/// gives it, through API Gateway v2's own `TagResource` and `UntagResource`.
///
/// `CreatePortalProduct`'s `tags` map applies to the product that call creates and to no
/// product that already exists, and `UpdatePortalProduct` carries no tag member at all — so
/// this is the one place the set a product is to end up carrying, the stack's own tags
/// included, is reconciled. The set is the declaration's own `Tags` beside the ones
/// CloudFormation propagates ([`tags_of`]), the same set the create applied, so a key outside
/// it is one this deployment no longer gives the resource and is removed, and one in it with
/// another value is re-valued. Where the two sets already agree nothing is called at all,
/// which is what makes this safe to ask on every deployment.
///
/// Every one of those calls names the resource by its ARN, which is this resource's physical
/// id; a record carrying no identity is a resource whose create never answered one, so there
/// is nothing to reconcile. A product API Gateway v2 no longer holds has no tags to reconcile
/// either.
pub(in crate::state) async fn retag_apigatewayv2_portal_product(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let arn = resource.physical_resource_id.clone();
    let id = portal_product_id(&arn).to_string();
    if id.is_empty() {
        return Ok(());
    }
    let Some(product) = read_apigatewayv2_portal_product(ctx, region, &id).await? else {
        return Ok(());
    };
    let held: Vec<(String, String)> = product
        .get(TAGS_MEMBER)
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .filter_map(|(key, value)| Some((key.clone(), scalar_text(value)?)))
                .collect()
        })
        .unwrap_or_default();
    let (added, removed) = tag_delta(&held, &tags_of(declared, propagated));
    let addressed = format!("{APIGATEWAYV2_TAGS_URI}/{}", percent_encoded(&arn));
    if !added.is_empty() {
        let mut request = Map::new();
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&added)));
        call_rest_json(
            ctx,
            API_GATEWAY_SIGNING_NAME,
            region,
            "POST",
            &addressed,
            Some(&Value::Object(request)),
        )
        .await?;
    }
    if !removed.is_empty() {
        let keys: Vec<String> = removed
            .iter()
            .map(|key| format!("{TAG_KEYS_PARAMETER}={}", percent_encoded(key)))
            .collect();
        call_rest_json(
            ctx,
            API_GATEWAY_SIGNING_NAME,
            region,
            "DELETE",
            &format!("{addressed}?{}", keys.join("&")),
            None,
        )
        .await?;
    }
    Ok(())
}

/// What API Gateway v2 answers about one product, or `None` for one it does not hold — the
/// one read this module makes, shared by the drift report and the re-tagging so both judge
/// the same record.
async fn read_apigatewayv2_portal_product(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let uri = portal_product_uri(physical_resource_id);
    match call_rest_json(ctx, API_GATEWAY_SIGNING_NAME, region, "GET", &uri, None).await {
        Ok(answer) => Ok(Some(answer)),
        Err(refusal) if refusal.code == API_GATEWAY_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The DISPLAY ORDER one declaration states, as the member the patch carries it in, or `None`
/// where it states none.
fn stated_display_order(declared: &Value) -> Result<Option<Value>, Refusal> {
    match declared
        .get(PORTAL_PRODUCT_DISPLAY_ORDER)
        .filter(|value| !value.is_null())
    {
        Some(stated) => Ok(Some(lower_camel_members(stated, 0)?)),
        None => Ok(None),
    }
}

/// The request with only the members the call takes kept: the properties named, under the
/// member each is ([`lower_initial`]), beside the tag map every create of this control plane
/// carries.
///
/// What this leaves out is a property that is no member of the create — the display order,
/// and a read-only value a declaration carried — so the create is never sent a member the
/// operation does not model.
fn without_members(request: &Value, properties: &[&str]) -> Value {
    let members: Vec<String> = properties.iter().map(|name| lower_initial(name)).collect();
    let mut kept = Map::new();
    if let Some(stated) = request.as_object() {
        for (member, value) in stated {
            if members.contains(member) || member == TAGS_MEMBER {
                kept.insert(member.clone(), value.clone());
            }
        }
    }
    Value::Object(kept)
}

/// The attributes this type publishes, for an update that asked the owning service for
/// nothing: the ones the resource already carries, so a `Fn::GetAtt` on any of them resolves
/// to the same value as before.
fn portal_product_attributes(resource: &StoredResource) -> BTreeMap<String, String> {
    [
        PORTAL_PRODUCT_ID_ATTRIBUTE,
        PORTAL_PRODUCT_ARN_ATTRIBUTE,
        PORTAL_PRODUCT_LAST_MODIFIED_ATTRIBUTE,
    ]
    .into_iter()
    .filter_map(|attribute| {
        resource
            .attributes
            .get(attribute)
            .map(|held| (attribute.to_string(), held.clone()))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    //! The pure half of this module: which URI addresses one product, and which members each
    //! call carries. What the stack really creates, and what the owning service then answers
    //! for it, is pinned over both services in
    //! `core/router/tests/all/cloudformation_apigatewayv2_portal_product.rs`.

    use super::*;

    /// RULE: a product is addressed at its own collection's URI under the id API Gateway v2
    /// minted, percent-encoded as a path segment.
    #[test]
    fn a_product_is_addressed_by_the_id_the_service_minted() {
        let rows: &[(&str, &str, &str)] = &[
            ("a minted id", "abc1234567", "/v2/portalproducts/abc1234567"),
            ("an id with a reserved character", "a/b", "/v2/portalproducts/a%2Fb"),
            ("no id at all", "", "/v2/portalproducts/"),
        ];
        for (case, id, expected) in rows {
            let uri = portal_product_uri(id);
            assert_eq!(
                &uri, expected,
                "case {case:?}: expected the uri {expected:?}, got {uri:?}"
            );
        }
    }

    /// RULE: a product is addressed by the id inside the ARN the resource carries as its
    /// identity — the text after the resource path's own segment — and an identity carrying
    /// no such path names no product.
    #[test]
    fn the_addressed_id_is_the_one_inside_the_recorded_arn() {
        let rows: &[(&str, &str)] = &[
            (
                "arn:aws:apigateway:us-east-1:000000000000:/portalproducts/abc1234567",
                "abc1234567",
            ),
            (
                "arn:aws:apigateway:eu-west-2:000000000000:/portalproducts/zz9999zzzz",
                "zz9999zzzz",
            ),
            ("arn:aws:apigateway:us-east-1::/apis/a1b2c3", ""),
            ("abc1234567", ""),
            ("", ""),
        ];
        for (identity, expected) in rows {
            let read = portal_product_id(identity);
            assert_eq!(
                read, *expected,
                "case {identity:?}: expected the product id {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: the create carries only the members `CreatePortalProduct` models — the display
    /// name, the description and the tag map — so a property that is no member of it (the
    /// display order, a read-only value a declaration carried) is left for the patch or
    /// dropped.
    #[test]
    fn the_create_carries_only_its_own_members() {
        let request = ::serde_json::json!({
            "displayName": "Orders",
            "description": "the orders product",
            "displayOrder": { "overviewPageArn": "arn:aws:apigateway:us-east-1::/x" },
            "portalProductId": "abc1234567",
            "tags": { "Team": "payments" }
        });
        let carried = without_members(&request, PORTAL_PRODUCT_CREATE_PROPERTIES);
        assert_eq!(
            carried,
            ::serde_json::json!({
                "displayName": "Orders",
                "description": "the orders product",
                "tags": { "Team": "payments" }
            }),
            "case \"a declared product\": expected the members CreatePortalProduct takes, got \
             {carried}"
        );
    }

    /// RULE: the display order a declaration states reaches the patch as that call's own
    /// member, re-cased all the way down; a declaration stating none asks for no patch.
    #[test]
    fn the_display_order_is_the_patchs_own_member() {
        let rows: &[(&str, Value, Option<Value>)] = &[
            ("no property at all", ::serde_json::json!({}), None),
            (
                "a property declared null",
                ::serde_json::json!({ "DisplayOrder": Value::Null }),
                None,
            ),
            (
                "a stated order",
                ::serde_json::json!({
                    "DisplayOrder": { "ProductPageArns": ["arn:aws:apigateway:us-east-1::/p"] }
                }),
                Some(::serde_json::json!({
                    "productPageArns": ["arn:aws:apigateway:us-east-1::/p"]
                })),
            ),
        ];
        for (case, declared, expected) in rows {
            let stated = stated_display_order(declared).expect("a readable declaration");
            assert_eq!(
                stated.as_ref(),
                expected.as_ref(),
                "case {case:?}: expected the patch to carry {expected:?}, got {stated:?}"
            );
        }
    }
}
