// SPDX-License-Identifier: CC0-1.0

//! The four `AWS::ApiGateway::*` types that govern ACCESS to a REST API — the authorizer
//! that decides a request, the api key a caller presents, the usage plan that meters a key
//! and the association that puts a key in a plan — created in Amazon API Gateway itself.
//!
//! A child module of [`super`], which owns the api and the resources it is built out of: the
//! same seam, the same calls, the same helpers (a declared property is read with
//! [`super::stated`], a property a call cannot be addressed without with [`super::required`],
//! and a property no call here carries is refused with [`super::refuse_unpublished`]), so the
//! two halves of this control plane cannot word a refusal or place a member differently.
//!
//! ## Why they are really created
//!
//! Each of these resources is what DECIDES whether a caller reaches a deployed stage at all:
//! API Gateway refuses an invoke that presents a key no usage plan meters, or one whose
//! method is authorized by an authorizer the api does not hold, and it answers every read of
//! one by the identifier that service assigned. A stack whose key, plan or authorizer exists
//! nowhere therefore publishes an identifier that resolves to nothing — `GetApiKey` and
//! `GetAuthorizer` answer `NotFoundException` for it — and the stage it deployed enforces
//! none of the access control the template declared, however complete the stack's own
//! records look.
//!
//! The identifier is also that service's to assign: `CreateApiKey`, `CreateAuthorizer` and
//! `CreateUsagePlan` each take no identifier and answer the `id` they chose, and a
//! `UsagePlanKey`'s own id is the id of the key it associates. So the only way a stack can
//! publish a value a client can call API Gateway with is for the resource to exist there and
//! for that create's own answer to be the resource's physical id
//! ([`crate::state::template::identity_is_service_assigned`] names the types whose identity
//! that is).
//!
//! ## The calls
//!
//! Each type is the call that owning service publishes for it, on the URI that operation's
//! own `@http` binding declares:
//!
//! * `AWS::ApiGateway::ApiKey` is `CreateApiKey` (`POST /apikeys`);
//! * `AWS::ApiGateway::Authorizer` is `CreateAuthorizer`
//!   (`POST /restapis/{restApiId}/authorizers`);
//! * `AWS::ApiGateway::UsagePlan` is `CreateUsagePlan` (`POST /usageplans`);
//! * `AWS::ApiGateway::UsagePlanKey` is `CreateUsagePlanKey`
//!   (`POST /usageplans/{usagePlanId}/keys`).

use super::*;

use crate::state::template::{
    apigateway_usage_plan_key_identity, APIGATEWAY_API_KEY, APIGATEWAY_AUTHORIZER,
    APIGATEWAY_USAGE_PLAN, APIGATEWAY_USAGE_PLAN_KEY,
};

/// Which of these four types one resource is.
///
/// Visible to the whole of this service's state module, because it travels with
/// [`super::Kind`], which travels with [`super::super::Owner`]: the algorithm resolves a
/// type's owner once and passes it back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::ApiGateway::ApiKey`.
    ApiKey,
    /// `AWS::ApiGateway::Authorizer`.
    Authorizer,
    /// `AWS::ApiGateway::UsagePlan`.
    UsagePlan,
    /// `AWS::ApiGateway::UsagePlanKey`.
    UsagePlanKey,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        APIGATEWAY_API_KEY => Some(Kind::ApiKey),
        APIGATEWAY_AUTHORIZER => Some(Kind::Authorizer),
        APIGATEWAY_USAGE_PLAN => Some(Kind::UsagePlan),
        APIGATEWAY_USAGE_PLAN_KEY => Some(Kind::UsagePlanKey),
        _ => None,
    }
}

/// The property naming the usage plan a `UsagePlanKey` belongs to, which addresses the call
/// rather than travelling in its body.
///
/// The one spelling of it this crate has: the naming rules read the same property off a
/// declaration to compute the identifier the association is published under
/// ([`apigateway_usage_plan_key_identity`]).
const USAGE_PLAN_ID: &str = crate::state::template::APIGATEWAY_USAGE_PLAN_ID_PROPERTY;

/// The property an api key states its own name in, which is `CreateApiKey`'s `name` member.
/// The type publishes it as OPTIONAL — "if you don't specify a name, CloudFormation generates
/// a unique physical ID and uses that ID for the API key name" — so a declaration stating none
/// is created under the name CloudFormation generated ([`super::created_name`]).
const API_KEY_NAME: &str = "Name";

/// The collection every API key of the account lives in, which is what `CreateApiKey` is
/// bound to.
const API_KEYS_URI: &str = "/apikeys";

/// The collection every usage plan of the account lives in, which is what `CreateUsagePlan`
/// is bound to.
const USAGE_PLANS_URI: &str = "/usageplans";

/// The members of one of these creates the model declares `@required`, as `(property, member)`
/// pairs: a declaration stating none of one asks for a resource that call will not make, so it
/// is refused here naming the PROPERTY — in the one wording of that refusal this control plane
/// has ([`super::missing_property`]) — rather than relaying the request for the owning service
/// to refuse by its own member name.
fn refuse_missing(
    resource: &StoredResource,
    request: &Map<String, Value>,
    members: &[(&str, &str)],
) -> Result<(), Refusal> {
    for (property, member) in members {
        if !request.contains_key(*member) {
            return Err(missing_property(resource, property));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// AWS::ApiGateway::ApiKey
// ---------------------------------------------------------------------------

/// Every property `AWS::ApiGateway::ApiKey` publishes. A declared property this list does
/// not carry is refused rather than dropped.
///
/// Source: the type's own property set, against `CreateApiKey`'s members
/// (`smithy_query(query="operation",operation="CreateApiKey")`).
///
/// Visible to this module's siblings because the arm that applies a CHANGED declaration of a
/// key judges the document a stack update states against the same set ([`super::in_place`]).
pub(super) const API_KEY_PROPERTIES: &[&str] = &[
    "CustomerId",
    "Description",
    "Enabled",
    "GenerateDistinctId",
    API_KEY_NAME,
    "StageKeys",
    "Tags",
    "Value",
];

/// The properties that ARE `CreateApiKey`'s own body members, as `(property, member)` pairs:
/// every one of them is the property with a lower-cased initial, and a `StageKeys` entry's
/// own members (`RestApiId`, `StageName`) re-case the same way into `StageKey`'s.
const API_KEY_MEMBERS: &[(&str, &str)] = &[
    ("CustomerId", "customerId"),
    ("Description", "description"),
    ("Enabled", "enabled"),
    ("GenerateDistinctId", "generateDistinctId"),
    (API_KEY_NAME, "name"),
    ("StageKeys", "stageKeys"),
    ("Value", "value"),
];

/// The properties API Gateway's own read of a key reports, as `(property, member)` pairs.
///
/// The SCALAR configuration alone, for the reason [`super::REST_API_REPORTED`] records: the
/// tags a key carries change independently of its declaration, the read reports a key's
/// stage keys as `{restApiId}/{stageName}` TEXT while a declaration states them as objects,
/// and neither the key's `Value` (which the read withholds unless asked for it) nor
/// `GenerateDistinctId` (an instruction to the create, not a property of the key) is a
/// value a later read could find changed.
const API_KEY_REPORTED: &[(&str, &str)] = &[
    ("CustomerId", "customerId"),
    ("Description", "description"),
    ("Enabled", "enabled"),
    (API_KEY_NAME, "name"),
];

/// Create the key an `AWS::ApiGateway::ApiKey` declares, so a client that deployed the stack
/// and then calls `apigateway GetApiKey` with the id the stack publishes reads the key back
/// — and so a usage plan can meter it and an invoke presenting it is admitted — rather than
/// a `NotFoundException` for a key nothing created.
///
/// "Ref returns the API key ID", which only that service produces, so the `id` it answers
/// replaces the stand-in the naming rules computed and is also the `APIKeyId` attribute the
/// type publishes.
async fn create_api_key(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unpublished(resource, API_KEY_PROPERTIES)?;
    let mut request = Map::new();
    for (property, member) in API_KEY_MEMBERS {
        if let Some(value) = stated(resource, property) {
            request.insert((*member).to_string(), member_value(property, value)?);
        }
    }
    // A key the declaration did not name is created under the name CloudFormation generated
    // for it, which is the name that service then reports for the key.
    request.insert(
        "name".to_string(),
        Value::String(created_name(resource, API_KEY_NAME, every_character)?),
    );
    let tags = gateway_tags(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert("tags".to_string(), Value::Object(tags));
    }
    let answered = call_rest_json(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "POST",
        API_KEYS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let id = api_gateway_answered(&answered, "id", "CreateApiKey")?;
    let mut attributes = BTreeMap::new();
    attributes.insert("APIKeyId".to_string(), id.clone());
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// The URI that addresses ONE api key: the `@httpLabel` every call on it binds.
///
/// Visible to this module's siblings because the patch that applies a changed declaration of a
/// key is addressed by the same label ([`super::in_place`]).
pub(super) fn api_key_uri(api_key_id: &str) -> String {
    format!("{API_KEYS_URI}/{}", percent_encoded(api_key_id))
}

// ---------------------------------------------------------------------------
// AWS::ApiGateway::Authorizer
// ---------------------------------------------------------------------------

/// Every property `AWS::ApiGateway::Authorizer` publishes.
///
/// Source: the type's own property set, against `CreateAuthorizer`'s members
/// (`smithy_query(query="operation",operation="CreateAuthorizer")`).
///
/// Visible to this module's siblings because the arm that applies a CHANGED declaration of an
/// authorizer judges the document a stack update states against the same set
/// ([`super::in_place`]): one list, so a property this provider does not apply cannot be
/// refused by the create and dropped by the update.
pub(super) const AUTHORIZER_PROPERTIES: &[&str] = &[
    "AuthType",
    "AuthorizerCredentials",
    "AuthorizerResultTtlInSeconds",
    "AuthorizerUri",
    "IdentitySource",
    "IdentityValidationExpression",
    "Name",
    "ProviderARNs",
    REST_API_ID,
    "Type",
];

/// The properties that ARE `CreateAuthorizer`'s own body members, as `(property, member)`
/// pairs: every one of them is the property with a lower-cased initial, the api it belongs to
/// addressing the call instead.
const AUTHORIZER_MEMBERS: &[(&str, &str)] = &[
    ("AuthType", "authType"),
    ("AuthorizerCredentials", "authorizerCredentials"),
    ("AuthorizerResultTtlInSeconds", "authorizerResultTtlInSeconds"),
    ("AuthorizerUri", "authorizerUri"),
    ("IdentitySource", "identitySource"),
    ("IdentityValidationExpression", "identityValidationExpression"),
    ("Name", "name"),
    ("ProviderARNs", "providerARNs"),
    ("Type", "type"),
];

/// The properties an authorizer's own read reports: every member of it, each under this
/// type's property name — an authorizer has no structured property and carries no tags, so
/// there is none left out.
const AUTHORIZER_REPORTED: &[(&str, &str)] = AUTHORIZER_MEMBERS;

/// The members `CreateAuthorizer` declares `@required`: "the authorizer's name" and "the
/// authorizer type", neither of which anything but the declaration can supply.
///
/// Both are REQUIRED of this type too, so a declaration stating neither is refused rather than
/// named by CloudFormation — unlike a key's or a plan's name, which the type publishes as
/// optional and which [`super::created_name`] therefore generates.
const AUTHORIZER_REQUIRED: &[(&str, &str)] = &[("Name", "name"), ("Type", "type")];

/// Create the authorizer an `AWS::ApiGateway::Authorizer` declares on the api it names, so a
/// client that deployed the stack reads it back through `GetAuthorizer` — and so a method
/// authorized by it really has its identity source enforced on the data plane — rather than
/// an api that holds no authorizer at all.
///
/// "Ref returns the authorizer ID", which API Gateway assigns: `CreateAuthorizer` takes no
/// identifier and answers the `id` it chose, so that id is this resource's physical id and
/// the `AuthorizerId` attribute the type publishes.
async fn create_authorizer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unpublished(resource, AUTHORIZER_PROPERTIES)?;
    let mut request = Map::new();
    for (property, member) in AUTHORIZER_MEMBERS {
        if let Some(value) = stated(resource, property) {
            request.insert((*member).to_string(), member_value(property, value)?);
        }
    }
    refuse_missing(resource, &request, AUTHORIZER_REQUIRED)?;
    // The OPERATION is stated, because this provider's own SDK generation words a diagnostic
    // its service's other providers do not ([`sdk_diagnostics::SDK_PROVIDER_SHAPES`]): a
    // refusal API Gateway answers this create with is reported in the shape that provider's
    // exception carries.
    let answered = call_rest_json_named(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "CreateAuthorizer",
        "POST",
        &authorizers_uri(&required(resource, REST_API_ID)?),
        Some(&Value::Object(request)),
    )
    .await?;
    let id = api_gateway_answered(&answered, "id", "CreateAuthorizer")?;
    let mut attributes = BTreeMap::new();
    attributes.insert("AuthorizerId".to_string(), id.clone());
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// The collection the authorizers of ONE api live in, which is what `CreateAuthorizer` is
/// bound to.
fn authorizers_uri(api_id: &str) -> String {
    format!("{}/authorizers", rest_api_uri(api_id))
}

/// The URI that addresses ONE authorizer: the api that holds it and its own id.
///
/// Visible to this module's siblings for the reason [`AUTHORIZER_PROPERTIES`] records: the
/// patch that applies a changed declaration addresses the authorizer exactly as its own read
/// does ([`super::in_place`]).
pub(super) fn authorizer_uri(api_id: &str, authorizer_id: &str) -> String {
    format!(
        "{}/{}",
        authorizers_uri(api_id),
        percent_encoded(authorizer_id)
    )
}

// ---------------------------------------------------------------------------
// AWS::ApiGateway::UsagePlan
// ---------------------------------------------------------------------------

/// Every property `AWS::ApiGateway::UsagePlan` publishes.
///
/// Source: the type's own property set, against `CreateUsagePlan`'s members
/// (`smithy_query(query="operation",operation="CreateUsagePlan")`).
const USAGE_PLAN_PROPERTIES: &[&str] = &[
    USAGE_PLAN_API_STAGES,
    "Description",
    "Quota",
    "Tags",
    "Throttle",
    USAGE_PLAN_NAME,
];

/// The property carrying the api stages the plan's limits apply to, whose entries are mapped
/// member by member ([`api_stages`]) because one of their members is a map the caller keys.
const USAGE_PLAN_API_STAGES: &str = "ApiStages";

/// The property carrying the plan's name, which `CreateUsagePlan` takes as its `@required`
/// `name` — the one member of these types that is not the property with a lower-cased
/// initial.
///
/// The type publishes it as OPTIONAL, so a declaration stating none is created under the name
/// CloudFormation generated for it ([`super::created_name`]).
const USAGE_PLAN_NAME: &str = "UsagePlanName";

/// The properties that ARE `CreateUsagePlan`'s own body members, as `(property, member)`
/// pairs. The quota and the throttle re-case member for member (`Limit`/`Offset`/`Period`
/// and `BurstLimit`/`RateLimit`), and the api stages are mapped by [`api_stages`].
const USAGE_PLAN_MEMBERS: &[(&str, &str)] = &[
    ("Description", "description"),
    ("Quota", "quota"),
    ("Throttle", "throttle"),
    (USAGE_PLAN_NAME, "name"),
];

/// The properties a plan's own read reports, under this type's property names: its scalar
/// configuration alone, for the reason [`API_KEY_REPORTED`] records — the quota, the
/// throttle and the api stages are reported in the model's own case while a declaration
/// spells them in CloudFormation's, and the tags change independently of the declaration.
const USAGE_PLAN_REPORTED: &[(&str, &str)] =
    &[("Description", "description"), (USAGE_PLAN_NAME, "name")];

/// The members an entry of `ApiStages` travels as.
///
/// Source: `ApiStage`'s own members (`smithy_query(query="shape",shape="ApiStage")`:
/// `apiId`, `stage`, `throttle`), each the property with a lower-cased initial.
const API_STAGE_MEMBERS: &[(&str, &str)] = &[("ApiId", "apiId"), ("Stage", "stage")];

/// The member of an `ApiStage` that is a MAP THE CALLER KEYS: "Map containing method level
/// throttling information for API stage in a usage plan", whose keys are one method's
/// `{resource_path}/{http_method}` rather than modelled member names. Re-casing such a key
/// would change the method the declaration asked to throttle, so each key travels as
/// written and only the `ThrottleSettings` behind it is re-cased.
const API_STAGE_THROTTLE: &str = "Throttle";

/// Create the plan an `AWS::ApiGateway::UsagePlan` declares, so a client that deployed the
/// stack reads it back through `GetUsagePlan` — and so the throttle and quota it declared
/// are the ones API Gateway meters a key's calls against — rather than a plan that exists
/// nowhere.
///
/// "Ref returns the usage plan ID", which API Gateway assigns: `CreateUsagePlan` takes no
/// identifier and answers the `id` it chose, so that id is this resource's physical id and
/// the `Id` attribute the type publishes.
async fn create_usage_plan(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unpublished(resource, USAGE_PLAN_PROPERTIES)?;
    let mut request = Map::new();
    for (property, member) in USAGE_PLAN_MEMBERS {
        if let Some(value) = stated(resource, property) {
            request.insert((*member).to_string(), member_value(property, value)?);
        }
    }
    if let Some(declared) = stated(resource, USAGE_PLAN_API_STAGES) {
        request.insert(
            "apiStages".to_string(),
            api_stages(&resource.resource_type, declared)?,
        );
    }
    // `CreateUsagePlanRequest$name` is required while the type publishes `UsagePlanName` as
    // optional, so a plan the declaration did not name is created under the name
    // CloudFormation generated for it ([`super::created_name`]) rather than refused.
    request.insert(
        "name".to_string(),
        Value::String(created_name(resource, USAGE_PLAN_NAME, every_character)?),
    );
    let tags = gateway_tags(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert("tags".to_string(), Value::Object(tags));
    }
    let answered = call_rest_json(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "POST",
        USAGE_PLANS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let id = api_gateway_answered(&answered, "id", "CreateUsagePlan")?;
    let mut attributes = BTreeMap::new();
    attributes.insert("Id".to_string(), id.clone());
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// The declared `ApiStages` as the `apiStages` list `CreateUsagePlan` takes, mapped entry by
/// entry: the api and the stage re-case, and the per-method throttle map keeps the keys the
/// declaration wrote ([`API_STAGE_THROTTLE`]).
fn api_stages(resource_type: &str, declared: &Value) -> Result<Value, Refusal> {
    let mut stages = Vec::new();
    for entry in entries(Some(declared)) {
        refuse_unpublished_members(
            resource_type,
            USAGE_PLAN_API_STAGES,
            entry,
            API_STAGE_MEMBERS,
            &[API_STAGE_THROTTLE],
        )?;
        let mut mapped = Map::new();
        for (property, member) in API_STAGE_MEMBERS {
            if let Some(value) = entry.get(*property).filter(|value| !value.is_null()) {
                mapped.insert((*member).to_string(), lower_camel_members(value, 0)?);
            }
        }
        if let Some(stated) = entry.get(API_STAGE_THROTTLE).filter(|value| !value.is_null()) {
            // The MAP's keys travel as written; a declaration whose throttle is no map at all
            // has no keys to re-case and travels as it stands, for that call's own validation
            // of the member to refuse — never dropped, which would create a plan that meters
            // calls against nothing the declaration asked for.
            let throttle = match stated {
                Value::Object(per_method) => {
                    let mut throttles = Map::new();
                    for (method, settings) in per_method {
                        throttles.insert(method.clone(), lower_camel_members(settings, 0)?);
                    }
                    Value::Object(throttles)
                }
                malformed => malformed.clone(),
            };
            mapped.insert("throttle".to_string(), throttle);
        }
        stages.push(Value::Object(mapped));
    }
    Ok(Value::Array(stages))
}

/// The URI that addresses ONE usage plan: the `@httpLabel` every call on it binds.
fn usage_plan_uri(usage_plan_id: &str) -> String {
    format!("{USAGE_PLANS_URI}/{}", percent_encoded(usage_plan_id))
}

// ---------------------------------------------------------------------------
// AWS::ApiGateway::UsagePlanKey
// ---------------------------------------------------------------------------

/// Every property `AWS::ApiGateway::UsagePlanKey` publishes: the key, the kind of key it is
/// and the plan that meters it.
const USAGE_PLAN_KEY_PROPERTIES: &[&str] =
    &[USAGE_PLAN_KEY_ID, USAGE_PLAN_KEY_TYPE, USAGE_PLAN_ID];

/// The property naming the API key the association puts in the plan, which is
/// `CreateUsagePlanKey`'s `@required` `keyId`.
const USAGE_PLAN_KEY_ID: &str = "KeyId";

/// The property naming the kind of key the association is of, which is that call's
/// `@required` `keyType`.
const USAGE_PLAN_KEY_TYPE: &str = "KeyType";

/// The properties a `UsagePlanKey`'s own read reports, under this type's property names: the
/// `UsagePlanKey` body reports the key's own id and type beside the key's name and value, so
/// those two are what a declaration can be compared against. The plan is not among them: it
/// addresses the read rather than being reported by it.
const USAGE_PLAN_KEY_REPORTED: &[(&str, &str)] =
    &[(USAGE_PLAN_KEY_ID, "id"), (USAGE_PLAN_KEY_TYPE, "type")];

/// Associate the key an `AWS::ApiGateway::UsagePlanKey` declares with the plan it names, so
/// the plan really meters that key — which is what makes API Gateway admit an invoke
/// presenting it and refuse one presenting a key no plan holds.
///
/// "Ref returns the usage plan key ID": `CreateUsagePlanKey` answers the `id` of the
/// association, which is the id of the key it put in the plan. The IDENTIFIER the resource is
/// published under — what `Ref` resolves to, and the `Id` attribute the type publishes — carries
/// the whole pair every call on an association takes, that key id and the plan that holds it
/// ([`apigateway_usage_plan_key_identity`]), because neither half alone names one association:
/// `GetUsagePlanKey` and `DeleteUsagePlanKey` each take both.
async fn create_usage_plan_key(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unpublished(resource, USAGE_PLAN_KEY_PROPERTIES)?;
    let mut request = Map::new();
    request.insert(
        "keyId".to_string(),
        Value::String(required(resource, USAGE_PLAN_KEY_ID)?),
    );
    request.insert(
        "keyType".to_string(),
        Value::String(required(resource, USAGE_PLAN_KEY_TYPE)?),
    );
    let answered = call_rest_json(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "POST",
        &usage_plan_keys_uri(&required(resource, USAGE_PLAN_ID)?),
        Some(&Value::Object(request)),
    )
    .await?;
    let key_id = api_gateway_answered(&answered, "id", "CreateUsagePlanKey")?;
    let identity = apigateway_usage_plan_key_identity(&key_id, &required(resource, USAGE_PLAN_ID)?);
    let mut attributes = BTreeMap::new();
    attributes.insert("Id".to_string(), identity.clone());
    Ok(Created {
        physical_resource_id: Some(identity),
        attributes,
    })
}

/// The collection the keys of ONE usage plan live in, which is what `CreateUsagePlanKey` is
/// bound to.
fn usage_plan_keys_uri(usage_plan_id: &str) -> String {
    format!("{}/keys", usage_plan_uri(usage_plan_id))
}

/// The URI that addresses ONE association: the plan that holds it and the key's own id.
fn usage_plan_key_uri(usage_plan_id: &str, key_id: &str) -> String {
    format!(
        "{}/{}",
        usage_plan_keys_uri(usage_plan_id),
        percent_encoded(key_id)
    )
}

// ---------------------------------------------------------------------------
// The seam [`super`] reaches these arms through
// ---------------------------------------------------------------------------

/// Create one of these resources in API Gateway; see [`super::create`].
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    match kind {
        Kind::ApiKey => create_api_key(ctx, region, resource, propagated).await,
        // An authorizer and an association publish no `Tags` property, so CloudFormation
        // propagates no tag to either: there is no call that could carry one.
        Kind::Authorizer => create_authorizer(ctx, region, resource).await,
        Kind::UsagePlan => create_usage_plan(ctx, region, resource, propagated).await,
        Kind::UsagePlanKey => create_usage_plan_key(ctx, region, resource).await,
    }
}

/// The URI that addresses one of these resources, which is the one its own read and its own
/// delete share — built from this resource's physical id and the properties that name the
/// resource holding it.
///
/// An ASSOCIATION is addressed by the pair its identifier carries ([`usage_plan_key_id`]
/// reads the key's own id out of it), since the plan half of that identifier is what the URI
/// the association hangs off is built from.
fn addressed(kind: Kind, resource: &StoredResource) -> Result<String, Refusal> {
    let id = own_id(resource)?;
    Ok(match kind {
        Kind::ApiKey => api_key_uri(id),
        Kind::Authorizer => authorizer_uri(&required(resource, REST_API_ID)?, id),
        Kind::UsagePlan => usage_plan_uri(id),
        Kind::UsagePlanKey => usage_plan_key_uri(
            &required(resource, USAGE_PLAN_ID)?,
            usage_plan_key_id(id),
        ),
    })
}

/// The KEY half of an association's identifier: the `keyId` every call on one takes.
///
/// The identifier is the pair the resource is published under
/// ([`apigateway_usage_plan_key_identity`]), and an api key's own id carries no separator, so
/// the half before the first one is that id — read through the one reading of such an
/// identifier this crate has ([`crate::state::template::apigateway_identity_part`]).
fn usage_plan_key_id(identifier: &str) -> &str {
    crate::state::template::apigateway_identity_part(
        identifier,
        crate::state::template::APIGATEWAY_USAGE_PLAN_KEY_SEPARATOR,
    )
}

/// Delete one of these resources from API Gateway; see [`super::delete`].
///
/// A USAGE PLAN takes the API STAGE ASSOCIATIONS it still meters with it
/// ([`metered_api_stages`]): API Gateway will not let a plan go while a stage is associated
/// with it — that delete is refused "Cannot delete Usage Plan `<id>` because there are API
/// Stages associated with it, including `<api>:<stage>`" — so clearing those associations is
/// part of deleting the plan, exactly as clearing a stage's pointer at a deployment is part of
/// deleting that deployment ([`super::delete`]). It is what a stack's own TEARDOWN depends on:
/// the plan and the stage it meters are both the deployment's, so the walk that takes the stack
/// down (a delete, or the rollback of a deployment a later resource failed) has to be able to
/// take the plan away — a plan nothing can delete leaves the stack in a failed teardown that
/// every later operation is blocked by.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let uri = addressed(kind, resource)?;
    if kind == Kind::UsagePlan {
        let metered = metered_api_stages(ctx, region, &uri).await?;
        if !metered.is_empty() {
            let patches: Vec<Value> = metered
                .iter()
                .map(|association| patch(REMOVE, API_STAGES_POINTER, association))
                .collect();
            let mut request = Map::new();
            request.insert("patchOperations".to_string(), Value::Array(patches));
            call_rest_json_named(
                ctx,
                API_GATEWAY_SIGNING_NAME,
                region,
                UPDATE_USAGE_PLAN,
                "PATCH",
                &uri,
                Some(&Value::Object(request)),
            )
            .await?;
        }
    }
    api_gateway_deleted(ctx, region, &uri).await
}

/// The `op` that takes one entry off a collection of a plan, and the pointer its api stages
/// are that collection on: `UpdateUsagePlan` takes an association off with
/// `remove /apiStages`, whose value is the entry's own `{apiId}:{stage}` key.
const REMOVE: &str = "remove";
const API_STAGES_POINTER: &str = "/apiStages";

/// The operation that patch IS, stated for the reason [`super::CREATE_REST_API`] states one:
/// the name is what says which call a refusal API Gateway answers came from.
const UPDATE_USAGE_PLAN: &str = "UpdateUsagePlan";

/// The `{apiId}:{stage}` associations the plan `uri` addresses still METERS, read off API
/// Gateway's own account of the plan rather than assumed from the declaration — the stage the
/// declaration named, one an earlier revision of it named and one anything else put there
/// alike.
///
/// `GetUsagePlan` reports them as its `apiStages`, each entry carrying the api and the stage
/// (`ApiStage$apiId`, `ApiStage$stage`) that make up the key one patch of that collection names
/// an entry by. A plan API Gateway no longer holds (`NotFoundException`, judged on the CODE
/// alone) meters nothing and is already in the state the delete asks for, which is also what
/// deleting the api that held the stage leaves behind.
async fn metered_api_stages(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    uri: &str,
) -> Result<Vec<String>, Refusal> {
    match call_rest_json(ctx, API_GATEWAY_SIGNING_NAME, region, "GET", uri, None).await {
        Ok(answered) => Ok(entries(answered.get(REPORTED_API_STAGES))
            .iter()
            .filter_map(|entry| {
                let api_id = entry.get("apiId").and_then(Value::as_str)?;
                let stage = entry.get("stage").and_then(Value::as_str)?;
                Some(format!("{api_id}{API_STAGE_KEY_SEPARATOR}{stage}"))
            })
            .collect()),
        Err(refusal) if refusal.code == API_GATEWAY_NOT_FOUND => Ok(Vec::new()),
        Err(refusal) => Err(refusal),
    }
}

/// The member a plan's own read reports its api stages under (`UsagePlan$apiStages`), and the
/// separator between the api and the stage of one entry's key — the spelling API Gateway's own
/// refusal of a plan that still meters a stage names it in, and the one a patch of `/apiStages`
/// addresses an entry by.
const REPORTED_API_STAGES: &str = "apiStages";
const API_STAGE_KEY_SEPARATOR: char = ':';

/// The configuration one of these resources has as API Gateway reports it, for drift
/// detection; see [`super::actual_configuration`].
pub(super) async fn actual_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let reported = match kind {
        Kind::ApiKey => API_KEY_REPORTED,
        Kind::Authorizer => AUTHORIZER_REPORTED,
        Kind::UsagePlan => USAGE_PLAN_REPORTED,
        Kind::UsagePlanKey => USAGE_PLAN_KEY_REPORTED,
    };
    let uri = addressed(kind, resource)?;
    match call_rest_json(ctx, API_GATEWAY_SIGNING_NAME, region, "GET", &uri, None).await {
        Ok(answered) => {
            let mut held = Map::new();
            for (property, member) in reported {
                if let Some(value) = answered.get(*member) {
                    held.insert((*property).to_string(), value.clone());
                }
            }
            Ok(Some(Value::Object(held)))
        }
        Err(refusal) if refusal.code == API_GATEWAY_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The error code API Gateway refuses a request it found a fault IN THE REQUEST with: its
/// `BadRequestException`, "the submitted request is not valid, for example, the input is
/// incomplete or incorrect"
/// (`smithy_query(query="operation",operation="CreateAuthorizer")` declares it at httpError
/// 400).
const API_GATEWAY_BAD_REQUEST: &str = "BadRequestException";

/// Which `HandlerErrorCode` class the provider of one of these types puts a refusal carrying
/// `code` in; see [`super::handler_error_class`].
///
/// The AUTHORIZER's provider reports a refusal of its create under the plugin's ALREADY-EXISTS
/// class rather than under the class the owning service's code falls in: it maps that service's
/// `BadRequestException` onto that class, as the recorded `ResourceStatusReason` of an
/// `AWS::ApiGateway::Authorizer` whose `ProviderARNs` entry names no Amazon Cognito user pool
/// carries (in the behavioral corpus `simparity-behavioral-aws-v1`, check `apigateway__\
/// cloudformation__cognito-idp.deploy-apigateway-cognito-authorizer-invalid-provider-arn-\
/// rejected`, whose reason closes `HandlerErrorCode: AlreadyExists`). A mapping is the
/// provider's own artifact and is not derivable from the code, which is why it is recorded
/// here beside the calls that provider makes; the other three types' providers report the
/// class their service's code falls in.
pub(super) fn handler_error_class(
    kind: Kind,
    code: &str,
    classified: &'static str,
) -> &'static str {
    match kind {
        Kind::Authorizer if code == API_GATEWAY_BAD_REQUEST => {
            crate::state::provisioning::HANDLER_ERROR_ALREADY_EXISTS
        }
        _ => classified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    /// A resource record as a deployment hands one to these arms.
    fn declared(resource_type: &str, physical: &str, properties: Value) -> StoredResource {
        StoredResource {
            logical_id: "Declared".to_string(),
            resource_type: resource_type.to_string(),
            physical_resource_id: physical.to_string(),
            attributes: BTreeMap::new(),
            metadata: None,
            properties,
            materialised: false,
            deletion_policy: None,
            update_replace_policy: None,
        }
    }

    /// Every member one of these arms sends is a published property of its type, and every
    /// published property is placed somewhere: in the create's body, on the call's URI or as
    /// the resource's tags.
    #[test]
    fn every_published_property_is_placed() {
        let rows: &[(&str, &[&str], Vec<&str>)] = &[
            (
                "AWS::ApiGateway::ApiKey",
                API_KEY_PROPERTIES,
                API_KEY_MEMBERS
                    .iter()
                    .map(|(property, _)| *property)
                    .chain(["Tags"])
                    .collect(),
            ),
            (
                "AWS::ApiGateway::Authorizer",
                AUTHORIZER_PROPERTIES,
                AUTHORIZER_MEMBERS
                    .iter()
                    .map(|(property, _)| *property)
                    .chain([REST_API_ID])
                    .collect(),
            ),
            (
                "AWS::ApiGateway::UsagePlan",
                USAGE_PLAN_PROPERTIES,
                USAGE_PLAN_MEMBERS
                    .iter()
                    .map(|(property, _)| *property)
                    .chain([USAGE_PLAN_API_STAGES, "Tags"])
                    .collect(),
            ),
            (
                "AWS::ApiGateway::UsagePlanKey",
                USAGE_PLAN_KEY_PROPERTIES,
                vec![USAGE_PLAN_KEY_ID, USAGE_PLAN_KEY_TYPE, USAGE_PLAN_ID],
            ),
        ];
        for (case, published, placed) in rows {
            for property in *published {
                assert!(
                    placed.contains(property),
                    "case {case:?}: expected the property {property:?} to be placed by some \
                     arm, got {placed:?}"
                );
            }
        }
    }

    /// Each type's resource is addressed by the URI its own operations bind, built from this
    /// resource's id and the properties that name the resource holding it.
    #[test]
    fn a_resource_is_addressed_by_the_uri_its_operations_bind() {
        let rows: &[(&str, Kind, &str, &str, Value, &str)] = &[
            (
                "an api key",
                Kind::ApiKey,
                "AWS::ApiGateway::ApiKey",
                "k1234abcde",
                json!({ "Name": "key" }),
                "/apikeys/k1234abcde",
            ),
            (
                "an authorizer of an api",
                Kind::Authorizer,
                "AWS::ApiGateway::Authorizer",
                "au12345678",
                json!({ "RestApiId": "a1b2c3d4e5" }),
                "/restapis/a1b2c3d4e5/authorizers/au12345678",
            ),
            (
                "a usage plan",
                Kind::UsagePlan,
                "AWS::ApiGateway::UsagePlan",
                "up12345678",
                json!({ "UsagePlanName": "plan" }),
                "/usageplans/up12345678",
            ),
            (
                "a key in a usage plan",
                Kind::UsagePlanKey,
                "AWS::ApiGateway::UsagePlanKey",
                "k1234abcde",
                json!({ "UsagePlanId": "up12345678", "KeyId": "k1234abcde", "KeyType": "API_KEY" }),
                "/usageplans/up12345678/keys/k1234abcde",
            ),
        ];
        for (case, kind, resource_type, physical, properties, expected) in rows {
            let resource = declared(resource_type, physical, properties.clone());
            let uri = addressed(*kind, &resource).expect("a resource naming what holds it");
            assert_eq!(
                uri, *expected,
                "case {case:?}: expected the URI {expected:?}, got {uri:?}"
            );
        }
    }

    /// A declaration that states none of a property a call cannot be addressed without is
    /// refused, rather than a resource being created somewhere else — and so is a record that
    /// carries no identifier of its own, which would address the account's own collection.
    #[test]
    fn a_declaration_naming_no_holder_is_refused() {
        let rows: &[(&str, Kind, &str, &str, Value)] = &[
            (
                "an authorizer naming no api",
                Kind::Authorizer,
                "AWS::ApiGateway::Authorizer",
                "au12345678",
                json!({ "Name": "auth" }),
            ),
            (
                "an authorizer whose api is empty",
                Kind::Authorizer,
                "AWS::ApiGateway::Authorizer",
                "au12345678",
                json!({ "RestApiId": "" }),
            ),
            (
                "an association naming no plan",
                Kind::UsagePlanKey,
                "AWS::ApiGateway::UsagePlanKey",
                "k1234abcde",
                json!({ "KeyId": "k1234abcde", "KeyType": "API_KEY" }),
            ),
            (
                "a key with no identifier of its own",
                Kind::ApiKey,
                "AWS::ApiGateway::ApiKey",
                "",
                json!({ "Name": "key" }),
            ),
            (
                "a plan with no identifier of its own",
                Kind::UsagePlan,
                "AWS::ApiGateway::UsagePlan",
                "",
                json!({ "UsagePlanName": "plan" }),
            ),
        ];
        for (case, kind, resource_type, physical, properties) in rows {
            let resource = declared(resource_type, physical, properties.clone());
            let refused = addressed(*kind, &resource);
            assert!(
                refused.is_err(),
                "case {case:?}: expected a refusal naming the required property, got \
                 {refused:?}"
            );
        }
    }

    /// One row of [`a_declaration_missing_a_required_member_is_refused`]: the case, the type
    /// declared, the required members of its create, and the request body built so far.
    type MissingMemberRow = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
        Value,
    );

    /// A declaration stating none of a member its create declares `@required` is refused
    /// naming that PROPERTY, rather than sent for the owning service to refuse by member.
    #[test]
    fn a_declaration_missing_a_required_member_is_refused() {
        let rows: Vec<MissingMemberRow> = vec![
            (
                "an authorizer stating neither name nor type",
                "AWS::ApiGateway::Authorizer",
                AUTHORIZER_REQUIRED,
                json!({}),
            ),
            (
                "an authorizer stating a name and no type",
                "AWS::ApiGateway::Authorizer",
                AUTHORIZER_REQUIRED,
                json!({ "name": "auth" }),
            ),
        ];
        for (case, resource_type, members, request) in &rows {
            let resource = declared(resource_type, "physical", Value::Null);
            let built = request.as_object().cloned().unwrap_or_default();
            let refused = refuse_missing(&resource, &built, members);
            assert!(
                refused.is_err(),
                "case {case:?}: expected a refusal naming the required property, got \
                 {refused:?}"
            );
        }
    }

    /// An api stage's own members re-case, and its per-method throttle map keeps the method
    /// paths the declaration wrote — re-casing one of those keys would throttle a different
    /// method. A throttle that is no map at all travels as written, so the call that takes it
    /// refuses the declaration rather than this arm dropping it and making an unthrottled plan.
    #[test]
    fn an_api_stage_keeps_the_method_paths_it_throttles() {
        let declared = json!([
            { "ApiId": "a1b2c3d4e5", "Stage": "prod" },
            {
                "ApiId": "a1b2c3d4e5",
                "Stage": "beta",
                "Throttle": { "/items/GET": { "BurstLimit": 5, "RateLimit": 1.0 } }
            },
            { "ApiId": "a1b2c3d4e5", "Stage": "gamma", "Throttle": "not a map" },
        ]);
        let mapped = api_stages("AWS::ApiGateway::UsagePlan", &declared)
            .expect("a declaration of three api stages");
        assert_eq!(
            mapped,
            json!([
                { "apiId": "a1b2c3d4e5", "stage": "prod" },
                {
                    "apiId": "a1b2c3d4e5",
                    "stage": "beta",
                    "throttle": { "/items/GET": { "burstLimit": 5, "rateLimit": 1.0 } }
                },
                { "apiId": "a1b2c3d4e5", "stage": "gamma", "throttle": "not a map" },
            ]),
            "case \"three api stages\": expected the members CreateUsagePlan takes, got \
             {mapped:?}"
        );
    }
}
