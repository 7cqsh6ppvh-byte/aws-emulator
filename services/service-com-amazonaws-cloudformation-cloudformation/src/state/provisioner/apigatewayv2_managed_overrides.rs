// SPDX-License-Identifier: CC0-1.0

//! The Amazon API Gateway v2 MANAGED-OVERRIDE arms: the overrides an
//! `AWS::ApiGatewayV2::ApiGatewayManagedOverrides` declares, applied in that service to the
//! resources API Gateway itself manages for an api. One file of [`super`]'s per-type arms,
//! dispatched to by its `Provisioner`.
//!
//! ## What the resource IS
//!
//! Quick create makes an api together with the three resources that serve it — "if you
//! created an API using quick create, the resulting integration/route/stage is managed by
//! API Gateway" (`Integration$ApiGatewayManaged`, `Route$ApiGatewayManaged`,
//! `Stage$ApiGatewayManaged`) — and none of them is declared by a template, so a client has
//! no `AWS::ApiGatewayV2::Stage` or `::Route` of their own to configure them through. This
//! type is how a template reaches them: its `Stage`, `Route` and `Integration` properties
//! carry the members of each one's own PATCH, applied to whichever resource of that kind the
//! api reports as API Gateway-managed.
//!
//! So the resource owns no resource of its own. It is a set of values written ONTO resources
//! API Gateway made, and that is what each arm here does:
//!
//! * CREATE applies every override the declaration states, through that resource's own
//!   `UpdateStage` / `UpdateRoute` / `UpdateIntegration`;
//! * UPDATE applies the CHANGED declaration the same way, so an edited override reaches the
//!   managed resource rather than being dropped;
//! * DELETE applies nothing. The values live on resources this resource never created and
//!   that outlive it — API Gateway publishes no call that restores a managed resource's
//!   default — so removing the override resource leaves the api serving exactly what the
//!   override put there, which is the contract a client that removes one gets.
//!
//! An api that reports NO managed resource of the kind an override names is refused rather
//! than reported configured: there is nothing the override could have been applied to, and a
//! client reading the stack as complete would find the api serving its own defaults.

use super::*;

/// The resource type these arms serve.
///
/// Visible to the rest of this service's state because the catalogue of declarable types,
/// the naming rules and the return-value catalogue each key their entry for it by this name.
pub(in crate::state) const APIGATEWAYV2_MANAGED_OVERRIDES: &str =
    "AWS::ApiGatewayV2::ApiGatewayManagedOverrides";

/// The property naming the api whose managed resources the overrides are written onto, which
/// is what every call this module makes is bound under.
pub(in crate::state) const MANAGED_OVERRIDES_API_ID: &str = "ApiId";

/// The one value this type publishes: the resource's own id, which no service assigns — the
/// overrides are not a resource of API Gateway v2 — so it is the identifier the naming rules
/// computed, exactly as the singleton settings of the REST control plane publish theirs.
///
/// Visible to the rest of this service's state because the return-value catalogue names the
/// attribute it computes that identifier for by it.
pub(in crate::state) const MANAGED_OVERRIDES_ID_ATTRIBUTE: &str = "Id";

/// ONE kind of API Gateway-managed resource an override can be written onto.
struct ManagedResource {
    /// The property of the type that carries that resource's overrides.
    property: &'static str,
    /// The last segment of the collection it lives in under the api, as the `@http` uri of
    /// every operation on one spells it.
    collection: &'static str,
    /// The member a read of that collection reports the resource's own identifier in, which
    /// is the `@httpLabel` its PATCH takes beside the api.
    identified_by: &'static str,
    /// The members of that PATCH whose value is a MAP of the caller's own keys, which keep
    /// them ([`lower_camel_members_except_data_keys`]), named as the model spells them.
    data_keys: &'static [&'static str],
    /// What the refusal calls the resource, for an api that reports none it manages.
    describes: &'static str,
}

/// The three kinds, in the order the type publishes their properties.
///
/// Source: the type's own property set — `Integration`, `Route` and `Stage`, each an
/// overrides structure whose members are the ones that resource's own patch takes
/// (`UpdateIntegration`, `UpdateRoute`, `UpdateStage`) — beside the `ApiId` that addresses
/// them.
const MANAGED_RESOURCES: &[ManagedResource] = &[
    ManagedResource {
        property: "Integration",
        collection: "integrations",
        identified_by: "integrationId",
        data_keys: &[],
        describes: "integration",
    },
    ManagedResource {
        property: "Route",
        collection: "routes",
        identified_by: "routeId",
        data_keys: &[],
        describes: "route",
    },
    ManagedResource {
        property: "Stage",
        collection: "stages",
        // `UpdateStage` takes the route settings keyed by route key and the stage variables
        // keyed by variable name: both are maps of the caller's own keys, so the keys travel
        // as the declaration spells them.
        identified_by: "stageName",
        data_keys: &["routeSettings", "stageVariables"],
        describes: "stage",
    },
];

/// The member every read of one of those collections reports the API Gateway-managed flag in.
const API_GATEWAY_MANAGED_MEMBER: &str = "apiGatewayManaged";

/// The member a collection read answers its records under.
const ITEMS_MEMBER: &str = "items";

/// Write the overrides an `AWS::ApiGatewayV2::ApiGatewayManagedOverrides` declares onto the
/// api's API Gateway-managed resources, so a client that deployed the stack reads them back
/// through that service's own `GetStage`, `GetRoute` and `GetIntegration` — and the api
/// really serves what the template configured — rather than a stack reporting a resource
/// that changed nothing.
pub(in crate::state) async fn create_apigatewayv2_managed_overrides(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    apply_apigatewayv2_managed_overrides(ctx, region, resource, &resource.properties).await?;
    managed_overrides_created(resource)
}

/// Apply a CHANGED declaration, through the same patches the create makes: the override a
/// client edited reaches the managed resource it was declared for, under the same api.
pub(in crate::state) async fn update_apigatewayv2_managed_overrides(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    apply_apigatewayv2_managed_overrides(ctx, region, resource, declared).await?;
    managed_overrides_created(resource)
}

/// The identity this resource carries: the api whose managed resources the overrides are
/// written onto, which is what its `Ref` resolves to and the one identifier every patch it
/// makes takes. The overrides are no resource of API Gateway v2, so there is no id that
/// service could have minted for them.
fn managed_overrides_created(resource: &StoredResource) -> Result<Created, Refusal> {
    let api_id = required_property(resource, MANAGED_OVERRIDES_API_ID)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(MANAGED_OVERRIDES_ID_ATTRIBUTE.to_string(), api_id.clone());
    Ok(Created {
        physical_resource_id: Some(api_id),
        attributes,
    })
}

/// Removing the overrides asks nothing of API Gateway v2.
///
/// What this resource ever was is values written onto a stage, a route and an integration
/// that service manages for the api and that this resource did not create: they are still
/// the api's own configuration once the override resource is gone, and that service publishes
/// no call that puts a managed resource back to the default it had before. So the effect
/// PERSISTS, which is what a client who removes the resource from a template is left with.
pub(in crate::state) fn delete_apigatewayv2_managed_overrides() -> Result<(), Refusal> {
    Ok(())
}

/// What API Gateway v2 reports about this resource, for drift detection: whether the api
/// whose managed resources carry the overrides is still there.
///
/// The overrides are no resource of that service, so there is no record of them to read and
/// nothing of the declaration to compare — the type's three properties are each a STRUCTURE,
/// which takes no part in the comparison anyway, the position every arm whose property is not
/// a scalar is in (see `super::drift`). An api that service no longer holds carries no managed
/// resource either, so the overrides are gone with it.
pub(in crate::state) async fn describe_apigatewayv2_managed_overrides(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let api_id = required_property(resource, MANAGED_OVERRIDES_API_ID)?;
    let uri = format!(
        "{APIGATEWAYV2_URI_PREFIX}/apis/{}",
        percent_encoded(&api_id)
    );
    match call_rest_json(ctx, API_GATEWAY_SIGNING_NAME, region, "GET", &uri, None).await {
        Ok(_) => Ok(Some(Value::Object(Map::new()))),
        Err(refusal) if refusal.code == API_GATEWAY_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The ONE write this module makes, shared by the create and the update so neither can apply
/// an override the other would not: every kind the declaration states overrides for, patched
/// onto the resource of that kind the api reports as API Gateway-managed.
async fn apply_apigatewayv2_managed_overrides(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<(), Refusal> {
    let api_id = required_property(resource, MANAGED_OVERRIDES_API_ID)?;
    for managed in MANAGED_RESOURCES {
        let Some(overrides) = stated_overrides(declared, managed) else {
            continue;
        };
        let collection = managed_collection_uri(&api_id, managed);
        let identifier = managed_identifier(ctx, region, &collection, managed, &resource.resource_type).await?;
        let request = lower_camel_members_except_data_keys(&overrides, 0, managed.data_keys)?;
        call_rest_json(
            ctx,
            API_GATEWAY_SIGNING_NAME,
            region,
            "PATCH",
            &format!("{collection}/{}", percent_encoded(&identifier)),
            Some(&request),
        )
        .await?;
    }
    Ok(())
}

/// The overrides one declaration states for one kind of managed resource, or `None` where it
/// states none — a property declared `null`, and one stating an EMPTY set of overrides, each
/// ask for nothing to be written.
fn stated_overrides(declared: &Value, managed: &ManagedResource) -> Option<Value> {
    declared
        .get(managed.property)
        .filter(|value| value.as_object().is_some_and(|stated| !stated.is_empty()))
        .cloned()
}

/// The URI of the collection one kind of managed resource lives in under its api.
fn managed_collection_uri(api_id: &str, managed: &ManagedResource) -> String {
    format!(
        "{APIGATEWAYV2_URI_PREFIX}/apis/{}/{}",
        percent_encoded(api_id),
        managed.collection
    )
}

/// The identifier of the resource of one kind that API Gateway MANAGES for the api, read off
/// that service's own report of the collection: a managed resource is the one it reports
/// `apiGatewayManaged` for, which is what distinguishes the stage, route and integration
/// quick create made from ones a client declared beside them.
///
/// An api reporting none is a REFUSAL: there is nothing the declared override could be
/// written onto, so the resource fails rather than being reported configured while the api
/// serves its own defaults.
async fn managed_identifier(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    collection: &str,
    managed: &ManagedResource,
    resource_type: &str,
) -> Result<String, Refusal> {
    let answered =
        call_rest_json(ctx, API_GATEWAY_SIGNING_NAME, region, "GET", collection, None).await?;
    answered
        .get(ITEMS_MEMBER)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| {
            item.get(API_GATEWAY_MANAGED_MEMBER)
                .and_then(Value::as_bool)
                .unwrap_or_default()
        })
        .and_then(|item| item.get(managed.identified_by))
        .and_then(Value::as_str)
        .filter(|identifier| !identifier.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| Refusal {
            code: MISSING_PROPERTY_CODE.to_string(),
            message: format!(
                "the api this {resource_type} declares overrides for has no API \
                 Gateway-managed {}; the resource was not created.",
                managed.describes
            ),
        })
}

#[cfg(test)]
mod tests {
    //! The pure half of this module: which URI a kind of managed resource is addressed at,
    //! and which declarations ask for a write at all. What the stack really writes, and what
    //! the owning service then answers for the managed stage and route, is pinned over both
    //! services in `core/router/tests/all/cloudformation_apigatewayv2_managed_overrides.rs`.

    use super::*;

    /// RULE: each kind of managed resource is addressed in its own collection under the api
    /// the declaration names, percent-encoded as a path segment.
    #[test]
    fn each_kind_is_addressed_in_its_collection_under_the_api() {
        let rows: &[(&str, &str, &str)] = &[
            ("Integration", "a1b2c3", "/v2/apis/a1b2c3/integrations"),
            ("Route", "a1b2c3", "/v2/apis/a1b2c3/routes"),
            ("Stage", "a1b2c3", "/v2/apis/a1b2c3/stages"),
            ("Stage", "a/b", "/v2/apis/a%2Fb/stages"),
        ];
        for (property, api_id, expected) in rows {
            let managed = MANAGED_RESOURCES
                .iter()
                .find(|managed| managed.property == *property)
                .expect("the type publishes this property");
            let uri = managed_collection_uri(api_id, managed);
            assert_eq!(
                &uri, expected,
                "case {property:?} of {api_id:?}: expected the uri {expected:?}, got {uri:?}"
            );
        }
    }

    /// RULE: a declaration asks for a write only where it states overrides — a property it
    /// does not state, states `null` or states empty asks for nothing.
    #[test]
    fn only_a_stated_override_asks_for_a_write() {
        let stage = MANAGED_RESOURCES
            .iter()
            .find(|managed| managed.property == "Stage")
            .expect("the type publishes a Stage property");
        let rows: &[(&str, Value, bool)] = &[
            (
                "a stated override",
                ::serde_json::json!({ "Stage": { "Description": "set" } }),
                true,
            ),
            ("no property at all", ::serde_json::json!({}), false),
            (
                "a property declared null",
                ::serde_json::json!({ "Stage": Value::Null }),
                false,
            ),
            (
                "an empty override set",
                ::serde_json::json!({ "Stage": {} }),
                false,
            ),
            (
                "another kind's override",
                ::serde_json::json!({ "Route": { "OperationName": "op" } }),
                false,
            ),
        ];
        for (case, declared, writes) in rows {
            let stated = stated_overrides(declared, stage);
            assert_eq!(
                stated.is_some(),
                *writes,
                "case {case:?}: expected a write={writes:?}, got {stated:?}"
            );
        }
    }

    /// RULE: the overrides reach the managed resource's own patch as its members — the
    /// property with its initial letter lower-cased all the way down, with the maps whose
    /// keys are the caller's own keeping them.
    #[test]
    fn the_overrides_are_the_members_of_the_managed_resources_patch() {
        let stage = MANAGED_RESOURCES
            .iter()
            .find(|managed| managed.property == "Stage")
            .expect("the type publishes a Stage property");
        let declared = ::serde_json::json!({
            "Stage": {
                "Description": "the managed stage",
                "AutoDeploy": true,
                "DefaultRouteSettings": { "ThrottlingBurstLimit": 10 },
                "RouteSettings": { "GET /items": { "ThrottlingRateLimit": 2.5 } },
                "StageVariables": { "Name": "value" }
            }
        });
        let overrides = stated_overrides(&declared, stage).expect("a stated override");
        let request = lower_camel_members_except_data_keys(&overrides, 0, stage.data_keys)
            .expect("a request");
        assert_eq!(
            request,
            ::serde_json::json!({
                "description": "the managed stage",
                "autoDeploy": true,
                "defaultRouteSettings": { "throttlingBurstLimit": 10 },
                "routeSettings": { "GET /items": { "throttlingRateLimit": 2.5 } },
                "stageVariables": { "Name": "value" }
            }),
            "case \"a declared stage override\": expected the members UpdateStage takes, got \
             {request}"
        );
    }
}
