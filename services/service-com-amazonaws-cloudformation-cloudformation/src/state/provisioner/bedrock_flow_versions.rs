// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the resources OF a flow of Amazon Bedrock Agent's
//! build-time control plane: the immutable VERSION an `AWS::Bedrock::FlowVersion` cuts and the
//! ALIAS an `AWS::Bedrock::FlowAlias` points at one. One file of [`super`]'s per-type arms,
//! dispatched to by its `Provisioner`, beside the flow's own arms ([`super::bedrock_flows`]) and
//! the prompt-library arms of the same owning service ([`super::bedrock_prompts`]).
//!
//! ## Why each resource is really created
//!
//! A flow is invoked through an ALIAS: `InvokeFlow` takes a `flowAliasIdentifier` beside the
//! flow, and what an alias points at is a numbered VERSION — the frozen snapshot a later edit of
//! the draft cannot change. So a stack that deployed a flow and reported a version and an alias
//! created while nothing created them publishes handles that resolve to nothing, and the first
//! invocation a client makes on the deployed stack fails. `GetFlowVersion`,
//! `DeleteFlowVersion`, `GetFlowAlias`, `UpdateFlowAlias`, `DeleteFlowAlias` and
//! `ListFlowAliases` each address one of these resources by the identity its create answered, so
//! creating each where it belongs is what makes the stack's report of it true.
//!
//! ## The identities are the service's
//!
//! `CreateFlowVersion` takes the flow to cut from and NUMBERS the version it cuts (modelled
//! `^[0-9]{1,5}$`), answering the FLOW's own ARN beside that number — a version carries no ARN
//! of its own — and `GetFlowVersion` and `DeleteFlowVersion` address one by the `flowIdentifier`
//! and the `flowVersion` TOGETHER. The type's primary identifier is therefore that PAIR, so this
//! resource's physical id is the two joined ([`template::bedrock_flow_version_identity`]).
//!
//! `CreateFlowAlias` takes the alias's NAME and answers the `id` it minted (modelled
//! `^(TSTALIASID|[0-9a-zA-Z]{10})$`) with the `flow/<flowId>/alias/<id>` ARN built around it, and
//! `GetFlowAlias`, `UpdateFlowAlias` and `DeleteFlowAlias` address one by the `aliasIdentifier`
//! and the `flowIdentifier` TOGETHER. The type's primary identifier is therefore that PAIR too,
//! so this resource's physical id is the alias's ARN and the flow's joined
//! ([`template::bedrock_flow_alias_identity`]).
//!
//! No name CloudFormation decides is either identity, so
//! [`super::super::template::identity_is_service_assigned`] names both types and the stand-ins
//! the naming rules computed are only what a reference was resolved against until the create
//! answered.
//!
//! ## What each declaration is
//!
//! Every property of either type is the member of the same name with a lower-cased initial all
//! the way down (`RoutingConfiguration[].FlowVersion` is `routingConfiguration[].flowVersion`,
//! `ConcurrencyConfiguration.MaxConcurrency` is `concurrencyConfiguration.maxConcurrency`), so
//! the declared document IS the request once its member names are re-cased
//! ([`lower_camel_members`]) — the same relation the flow's own arms beside this one rely on —
//! with the flow the URI carries lifted out of it. An alias's declared `Tags` are a MAP, which
//! is the shape `CreateFlowAlias`'s own `tags` member takes, so they travel beside the ones
//! CloudFormation gives the resource ([`tags_of`]); `UpdateFlowAlias` takes no `tags` member, so
//! a changed `Tags` map is reported as a change this deployment could not apply rather than as a
//! success that dropped it. A flow VERSION publishes no `Tags` property and `CreateFlowVersion`
//! takes no `tags` member, so no tag is propagated to one.
//!
//! No `clientToken` is sent. That member is an `@idempotencyToken`, so a token derived from the
//! resource would make the create of a REPLACEMENT version or alias replay the one the stack
//! already had instead of cutting or minting a new one.

use super::*;

/// The resource-type names of the two, and the property each states the flow it belongs to in,
/// which the registry of recognised types, the return-value catalogue and the
/// primary-identifier table each key an entry by ([`template`] re-exports them), re-exported
/// here so an arm names the type it serves by the same const.
pub(in crate::state) use template::{
    BEDROCK_FLOW_ALIAS, BEDROCK_FLOW_ARN_PROPERTY, BEDROCK_FLOW_VERSION,
};

/// The flow COLLECTION every one of these calls is nested under (`/flows/`, trailing slash
/// included, as `CreateFlow`'s own `@http` binding spells it).
const FLOWS_URI: &str = "/flows/";

/// The segments the VERSION and the ALIAS collections of one flow are bound under
/// (`POST /flows/{flowIdentifier}/versions`, `POST /flows/{flowIdentifier}/aliases`).
const VERSIONS_SEGMENT: &str = "versions";
const ALIASES_SEGMENT: &str = "aliases";

/// The operations these arms call, as Amazon Bedrock Agent's own model names them. The name
/// travels with each call ([`call_rest_json_named`]) because the SDK of a refused one NAMES the
/// service it was made against, and that plane shares its signing name with the rest of the
/// Bedrock family ([`super::provisioning::sdk_diagnostics`]).
const CREATE_FLOW_VERSION: &str = "CreateFlowVersion";
const GET_FLOW_VERSION: &str = "GetFlowVersion";
const DELETE_FLOW_VERSION: &str = "DeleteFlowVersion";
const CREATE_FLOW_ALIAS: &str = "CreateFlowAlias";
const GET_FLOW_ALIAS: &str = "GetFlowAlias";
const UPDATE_FLOW_ALIAS: &str = "UpdateFlowAlias";
const DELETE_FLOW_ALIAS: &str = "DeleteFlowAlias";

/// The member `CreateFlowAlias` and `UpdateFlowAlias` take the alias's name in, which is the one
/// member CloudFormation decides.
const NAME_MEMBER: &str = "name";

/// The member the declared `Tags` map of an ALIAS reaches `CreateFlowAlias` as — its own `tags`,
/// which `UpdateFlowAlias` does not take.
const TAGS_MEMBER: &str = "tags";

/// The member the declared `FlowArn` of either type re-cases to, which both creates take as
/// their URI label rather than as a member of the body.
const FLOW_ARN_MEMBER: &str = "flowArn";

/// The members an answered flow VERSION reports, as (attribute, member): the values that type
/// publishes as return values, read off the answer rather than recomputed here. The answer's own
/// `id` is the FLOW's id, which is what the type publishes as `FlowId`.
///
/// `definition` is not among them — it is a STRUCTURE, and the attribute map is string-valued,
/// so reporting one member of it as the whole would be worse than reporting none.
const FLOW_VERSION_ATTRIBUTES: &[(&str, &str)] = &[
    ("CreatedAt", "createdAt"),
    ("CustomerEncryptionKeyArn", "customerEncryptionKeyArn"),
    ("ExecutionRoleArn", "executionRoleArn"),
    ("FlowId", "id"),
    ("Name", "name"),
    ("Status", "status"),
    ("Version", "version"),
];

/// The members an answered flow ALIAS reports, as (attribute, member).
///
/// `routingConfiguration` and `concurrencyConfiguration` are not among them: both are the
/// declaration's own, and neither is a scalar the attribute map could carry.
const FLOW_ALIAS_ATTRIBUTES: &[(&str, &str)] = &[
    ("Arn", "arn"),
    ("CreatedAt", "createdAt"),
    ("FlowId", "flowId"),
    ("Id", "id"),
    ("UpdatedAt", "updatedAt"),
];

/// The properties a flow version's own read reports back under the same names, for drift
/// detection, as (property, member): the scalars `GetFlowVersion` answers that a declaration
/// also states.
const FLOW_VERSION_REPORTED_PROPERTIES: &[(&str, &str)] = &[("Description", "description")];

/// The properties a flow alias's own read reports back under the same names, for drift detection
/// ([`FLOW_VERSION_REPORTED_PROPERTIES`]).
const FLOW_ALIAS_REPORTED_PROPERTIES: &[(&str, &str)] =
    &[("Name", "name"), ("Description", "description")];

/// Cut the version an `AWS::Bedrock::FlowVersion` declares, through `CreateFlowVersion` — so a
/// client that deployed the stack reads the frozen snapshot back through `GetFlowVersion` by the
/// number the stack published, and an alias can point at the version the stack reported.
///
/// The flow is read off the DECLARATION, not off the identity: the declaration is the resolved
/// request — a reference to a flow of the same stack carries the ARN that service minted by now
/// — while the identity the naming rules computed is only a stand-in until this create answers.
pub(super) async fn create_bedrock_flow_version(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let flow_arn = declared_scalar(&resource.properties, BEDROCK_FLOW_ARN_PROPERTY);
    let request = declared_members_without_flow(&resource.properties)?;
    let answered = call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        CREATE_FLOW_VERSION,
        "POST",
        &format!("{}{VERSIONS_SEGMENT}", flow_uri(&flow_arn)),
        Some(&Value::Object(request)),
    )
    .await
    .map_err(|refusal| referenced_flow_not_found(refusal, &flow_arn))?;
    let attributes = reported_attributes(&answered, FLOW_VERSION_ATTRIBUTES);
    // The identity is the flow the version was cut from and the number that service allocated
    // for it, which are exactly the two labels every later call on the version binds. The flow
    // half is the ARN the answer carried, that service's own value for the flow.
    let Some(version) = attributes.get("Version").cloned() else {
        return Err(no_flow_version_answered());
    };
    let answered_flow_arn = reported_text(&answered, "arn").unwrap_or(flow_arn);
    Ok(Created {
        physical_resource_id: Some(template::bedrock_flow_version_identity(
            &answered_flow_arn,
            &version,
        )),
        attributes,
    })
}

/// Delete the version a stack cut, by the flow and the number it was cut under — the two parts of
/// this resource's physical id. One the service no longer holds (`ResourceNotFoundException`,
/// judged on the CODE and never on a message that carries the request's own values) is already in
/// the state the delete asks for.
///
/// A physical id that is not such a pair is a record nothing cut a version for, so there is
/// nothing to delete.
pub(super) async fn delete_bedrock_flow_version(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let Some(uri) = flow_version_uri(physical_resource_id) else {
        return Ok(());
    };
    deleted(ctx, region, DELETE_FLOW_VERSION, &uri).await
}

/// The version's configuration as Amazon Bedrock Agent reports it, for drift detection:
/// `GetFlowVersion`'s own answer, read by the pair that is this resource's physical id
/// ([`FLOW_VERSION_REPORTED_PROPERTIES`]). One it no longer holds was deleted.
pub(super) async fn describe_bedrock_flow_version(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(uri) = flow_version_uri(physical_resource_id) else {
        return Ok(None);
    };
    Ok(read(ctx, region, GET_FLOW_VERSION, &uri)
        .await?
        .map(|version| reported_as_properties(&version, FLOW_VERSION_REPORTED_PROPERTIES)))
}

/// Create the alias an `AWS::Bedrock::FlowAlias` declares, through `CreateFlowAlias` — so a
/// client that deployed the stack invokes the flow through the alias the stack published, and
/// reads it back through `GetFlowAlias` and `ListFlowAliases`.
///
/// The identity is Amazon Bedrock Agent's: the ARN it minted becomes this resource's physical id
/// — the primary identifier of the type — and the ARN, the id, the flow and the two instants it
/// answered are the resource's attributes.
pub(super) async fn create_bedrock_flow_alias(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let flow_arn = declared_scalar(&resource.properties, BEDROCK_FLOW_ARN_PROPERTY);
    let mut request = declared_alias_members(&resource.properties)?;
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(declared_alias_name_or(&resource.properties, resource)),
    );
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&tags)));
    }
    let answered = call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        CREATE_FLOW_ALIAS,
        "POST",
        &format!("{}{ALIASES_SEGMENT}", flow_uri(&flow_arn)),
        Some(&Value::Object(request)),
    )
    .await
    .map_err(|refusal| referenced_flow_not_found(refusal, &flow_arn))?;
    let attributes = reported_attributes(&answered, FLOW_ALIAS_ATTRIBUTES);
    let Some(arn) = attributes.get("Arn").cloned() else {
        return Err(no_flow_alias_answered());
    };
    // The identity is the alias's own ARN and the flow it is on, which are exactly the two
    // labels every later call on the alias binds. The flow half is the ARN the declaration
    // stated, which is that service's own value for the flow by the time this create is made.
    Ok(Created {
        physical_resource_id: Some(template::bedrock_flow_alias_identity(&arn, &flow_arn)),
        attributes,
    })
}

/// Apply a changed declaration to the alias the stack created, through `UpdateFlowAlias` — the
/// one call that changes an alias that exists.
///
/// It takes the alias's identity together with the whole declared configuration, so a member the
/// declaration no longer states leaves the alias without it rather than keeping the one an
/// earlier deployment gave it. The alias keeps the ARN and the id that service minted, so the
/// handle the stack publishes is unchanged.
///
/// `Ok(None)` is a change that call cannot make, so the deployment reports it as not applied
/// rather than as a success that dropped it: a changed `Tags` map, which `UpdateFlowAlias` does
/// not carry — an alias's tags are that service's own tagging calls — and a physical id that is
/// not an alias ARN, which is a record nothing created an alias for.
pub(super) async fn update_bedrock_flow_alias(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    if declared.get("Tags") != resource.properties.get("Tags") {
        return Ok(None);
    }
    let Some(uri) = flow_alias_uri(&resource.physical_resource_id) else {
        return Ok(None);
    };
    let mut request = declared_alias_members(declared)?;
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(declared_alias_name_or(declared, resource)),
    );
    let answered = call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        UPDATE_FLOW_ALIAS,
        "PUT",
        &uri,
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(Some(Created::attributes(reported_attributes(
        &answered,
        FLOW_ALIAS_ATTRIBUTES,
    ))))
}

/// Delete the alias a stack created, by the ARN it was created under — this resource's physical
/// id, which carries both the flow and the alias `DeleteFlowAlias` binds.
pub(super) async fn delete_bedrock_flow_alias(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let Some(uri) = flow_alias_uri(physical_resource_id) else {
        return Ok(());
    };
    deleted(ctx, region, DELETE_FLOW_ALIAS, &uri).await
}

/// The alias's configuration as Amazon Bedrock Agent reports it, for drift detection:
/// `GetFlowAlias`'s own answer, read by the pair that is this resource's physical id
/// ([`FLOW_ALIAS_REPORTED_PROPERTIES`]). One it no longer holds was deleted.
pub(super) async fn describe_bedrock_flow_alias(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(uri) = flow_alias_uri(physical_resource_id) else {
        return Ok(None);
    };
    Ok(read(ctx, region, GET_FLOW_ALIAS, &uri)
        .await?
        .map(|alias| reported_as_properties(&alias, FLOW_ALIAS_REPORTED_PROPERTIES)))
}

/// One of these resources as Amazon Bedrock Agent reports it, or `None` when it holds none
/// (`ResourceNotFoundException`, judged on the CODE and never on a message). A flow that service
/// no longer holds answers the same code for a version or an alias of it, which is the same
/// answer: there is none there either.
async fn read(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    uri: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        operation,
        "GET",
        uri,
        None,
    )
    .await
    {
        // Both reads answer the resource itself, not a resource inside a member.
        Ok(answer) => Ok(Some(answer)),
        Err(refusal) if refusal.code == BEDROCK_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The delete of one of these resources at its own URI. One the service no longer holds is
/// already in the state the delete asks for.
async fn deleted(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    uri: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        operation,
        "DELETE",
        uri,
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == BEDROCK_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// How either provider reports a create Amazon Bedrock Agent refused because the FLOW the
/// declaration REFERENCES is not there: in the resource-provider plugin's own not-found sentence
/// ([`provider_resource_not_found`]), naming the CloudFormation TYPE of the resource that is
/// missing — the flow's, not the version's or the alias's — and the identifier the declaration
/// stated for it.
///
/// Either create is the one call on its resource whose not-found answer can be about nothing
/// else: the version or the alias does not exist yet, so the only resource the request names is
/// the flow it asks to cut from or to alias. Judged on the CODE that service answered
/// ([`BEDROCK_RESOURCE_NOT_FOUND`]), never on its message, and every other refusal is reported as
/// that service worded it.
fn referenced_flow_not_found(refusal: Refusal, flow_arn: &str) -> Refusal {
    if refusal.code != BEDROCK_RESOURCE_NOT_FOUND {
        return refusal;
    }
    Refusal {
        message: provider_resource_not_found(template::BEDROCK_FLOW, flow_arn),
        code: refusal.code,
    }
}

/// The refusal an answer carrying no numbered version is reported as.
fn no_flow_version_answered() -> Refusal {
    Refusal {
        code: "InternalFailure".to_string(),
        message: "Amazon Bedrock Agent answered a flow version without a version number"
            .to_string(),
    }
}

/// The refusal an answer carrying no identified alias is reported as.
fn no_flow_alias_answered() -> Refusal {
    Refusal {
        code: "InternalFailure".to_string(),
        message: "Amazon Bedrock Agent answered a flow alias without an ARN".to_string(),
    }
}

/// The URI one flow is addressed at: the collection plus the `flowIdentifier` `@httpLabel` and
/// the trailing slash those bindings carry, the identifier escaped as a single path segment
/// ([`percent_encoded`]) so a value carrying URI structure addresses one flow rather than another
/// path.
fn flow_uri(flow_identifier: &str) -> String {
    format!("{FLOWS_URI}{}/", percent_encoded(flow_identifier))
}

/// The URI ONE numbered version of a flow is read and deleted at
/// (`/flows/{flowIdentifier}/versions/{flowVersion}/`, trailing slash included as those bindings
/// spell it), built from the pair that is a version's physical id
/// ([`template::bedrock_flow_version_identity_parts`]).
///
/// `None` for a physical id that is not such a pair, or one of whose halves is empty: that
/// addresses no version, so nothing is called with it.
fn flow_version_uri(physical_resource_id: &str) -> Option<String> {
    let (flow_arn, version) =
        template::bedrock_flow_version_identity_parts(physical_resource_id)?;
    if flow_arn.is_empty() || version.is_empty() {
        return None;
    }
    Some(format!(
        "{}{VERSIONS_SEGMENT}/{}/",
        flow_uri(flow_arn),
        percent_encoded(version)
    ))
}

/// The URI ONE alias of a flow is read, updated and deleted at
/// (`/flows/{flowIdentifier}/aliases/{aliasIdentifier}`, which carries no trailing slash), built
/// from the pair that is an alias's physical id
/// ([`template::bedrock_flow_alias_identity_parts`]): the flow half is the `flowIdentifier`, and
/// the alias's own id — the last segment of its ARN, as `FlowAliasArn` spells it
/// (`…:flow/<flowId>/alias/<aliasId>`) — is the `aliasIdentifier`.
///
/// `None` for a physical id that is not such a pair, or whose alias half carries no such segment:
/// that addresses no alias, which is the stand-in the naming rules computed before the create
/// answered.
fn flow_alias_uri(physical_resource_id: &str) -> Option<String> {
    let (alias_arn, flow_arn) =
        template::bedrock_flow_alias_identity_parts(physical_resource_id)?;
    let (_, alias_id) = alias_arn.rsplit_once('/')?;
    if flow_arn.is_empty() || alias_id.is_empty() {
        return None;
    }
    Some(format!(
        "{}{ALIASES_SEGMENT}/{}",
        flow_uri(flow_arn),
        percent_encoded(alias_id)
    ))
}

/// One declared property document as the request members a call on these types takes: every
/// member name re-cased ([`lower_camel_members`]) with the flow left out — both creates bind it
/// as their URI label, and the calls on an existing version or alias bind it there too.
fn declared_members_without_flow(declared: &Value) -> Result<Map<String, Value>, Refusal> {
    let mut request = match lower_camel_members(declared, 0)? {
        Value::Object(members) => members,
        // A declaration that is not an object declares no member of the request.
        _ => Map::new(),
    };
    request.remove(FLOW_ARN_MEMBER);
    Ok(request)
}

/// The same for an ALIAS, with the tags left out as well: the create adds them as the map that
/// call takes, and the update does not take them at all — so one reader serves both.
fn declared_alias_members(declared: &Value) -> Result<Map<String, Value>, Refusal> {
    let mut request = declared_members_without_flow(declared)?;
    request.remove(TAGS_MEMBER);
    Ok(request)
}

/// The NAME the alias is created under: the `Name` the template asked for, or the
/// `<stack>-<logical id>-<suffix>` name CloudFormation generated for a declaration that states
/// none — which is this resource's physical id until that service assigns one.
///
/// The fallback is the resource's own `Name` attribute where the record carries one, the physical
/// id being the ARN that service minted once the create has answered, and the physical id itself
/// before then.
fn declared_alias_name_or(declared: &Value, resource: &StoredResource) -> String {
    if let Some(name) = declared
        .get("Name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    {
        return name.to_string();
    }
    resource
        .attributes
        .get("Name")
        .cloned()
        .unwrap_or_else(|| resource.physical_resource_id.clone())
}
