// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon Bedrock Agent's PROMPT LIBRARY: the prompt an
//! `AWS::Bedrock::Prompt` declares and the immutable VERSION of one an
//! `AWS::Bedrock::PromptVersion` declares. One file of [`super`]'s per-type arms, dispatched to
//! by its `Provisioner`, beside the flow arms of the same owning service
//! ([`super::bedrock_flows`], [`super::bedrock_flow_versions`]).
//!
//! ## Why each resource is really created
//!
//! A prompt is what a flow's prompt node and the runtime plane's own invocation address by
//! `promptIdentifier`, and a cut VERSION of one is the immutable snapshot an invocation pins
//! to so a later edit of the draft cannot change what runs. The handle every later call takes
//! is the ARN that service minted: `GetPrompt`, `UpdatePrompt`, `CreatePromptVersion`,
//! `DeletePrompt` and `ListPrompts` all address a prompt or one of its versions by it. A stack
//! that reported either created while nothing created it publishes an ARN that resolves to
//! nothing, so the first call a client makes on the deployed stack fails. Creating each
//! resource where it belongs is what makes the identity the stack publishes one the owning
//! service answers for.
//!
//! ## The identifier is the service's
//!
//! `CreatePrompt` takes the prompt's NAME and answers the `id` it minted (modelled
//! `^[0-9a-zA-Z]{10}$`) with the `prompt/<id>` ARN built around it, and
//! `CreatePromptVersion` NUMBERS the cut it takes and answers that same ARN with the number
//! after it (`PromptArn`: `prompt/<id>(:<version>)?`). No name CloudFormation decides is
//! either, so the identity in force is the one that service assigned: each ARN IS its
//! resource's physical id — the type's primary identifier, which its `Ref` returns — and the
//! stand-in the naming rules computed is only what a reference was resolved against until the
//! create answered.
//!
//! ## What the declaration is
//!
//! Every property of either type is the member of the same name with a lower-cased initial all
//! the way down (`DefaultVariant` is `defaultVariant`, `Variants[].TemplateConfiguration` is
//! `variants[].templateConfiguration`), so the declared document IS the request once its member
//! names are re-cased ([`lower_camel_members`]) — the same relation the flow arms beside this
//! one rely on. One member is not that relation: a variant's `AdditionalModelRequestFields` is
//! a `Document` of MODEL-SPECIFIC inference parameters, so its keys are the caller's own data
//! and it travels exactly as the declaration wrote it ([`restored_documents`]).
//!
//! The declared `Tags` are a MAP for both types, which is the shape each create's own `tags`
//! member takes, so they travel beside the ones CloudFormation gives the resource
//! ([`tags_of`]). `UpdatePrompt` takes no `tags` member at all, so a changed `Tags` map is
//! reported as a change this deployment could not apply rather than as a success that dropped
//! it.
//!
//! No `clientToken` is sent. That member is an `@idempotencyToken`, so a token derived from
//! the resource would make the create of a REPLACEMENT prompt replay the one the stack already
//! had instead of minting a new one.

use super::*;

/// The resource-type names of the two, and the property a version states the prompt it is cut
/// from in, which the registry of recognised types, the return-value catalogue and the
/// primary-identifier table each key an entry by ([`template`] re-exports them), re-exported
/// here so an arm names the type it serves by the same const.
pub(in crate::state) use template::{
    BEDROCK_PROMPT, BEDROCK_PROMPT_ARN_PROPERTY, BEDROCK_PROMPT_VERSION,
    BEDROCK_PROMPT_VERSION_SEPARATOR,
};

/// The prompt COLLECTION `CreatePrompt` is bound to (`POST /prompts/`, trailing slash included,
/// as that operation's own `@http` binding spells it); one prompt is addressed under it by its
/// `promptIdentifier` (`GET`/`PUT`/`DELETE /prompts/{promptIdentifier}/`).
const PROMPTS_URI: &str = "/prompts/";

/// The segment the VERSION collection of one prompt is bound under
/// (`POST /prompts/{promptIdentifier}/versions`, which carries no trailing slash).
const VERSIONS_SEGMENT: &str = "versions";

/// The query parameter a read or a delete of ONE numbered version carries, from `GetPrompt`'s
/// and `DeletePrompt`'s own `@httpQuery` bindings.
const PROMPT_VERSION_QUERY: &str = "promptVersion";

/// The member the declared `PromptArn` of a VERSION re-cases to, which `CreatePromptVersion`
/// takes as its URI label rather than as a member of its body.
const PROMPT_ARN_MEMBER: &str = "promptArn";

/// The operations these arms call, as Amazon Bedrock Agent's own model names them. The name
/// travels with each call ([`call_rest_json_named`]) because the SDK of a refused one NAMES the
/// service it was made against, and that plane shares its signing name with the rest of the
/// Bedrock family ([`super::provisioning::sdk_diagnostics`]).
const CREATE_PROMPT: &str = "CreatePrompt";
const GET_PROMPT: &str = "GetPrompt";
const UPDATE_PROMPT: &str = "UpdatePrompt";
const DELETE_PROMPT: &str = "DeletePrompt";
const CREATE_PROMPT_VERSION: &str = "CreatePromptVersion";

/// The member `CreatePrompt` and `UpdatePrompt` take the prompt's name in, which is the one
/// member CloudFormation decides.
const NAME_MEMBER: &str = "name";

/// The member the declared `Tags` map reaches either create as — its own `tags`, which
/// `UpdatePrompt` does not take.
const TAGS_MEMBER: &str = "tags";

/// The member and the property a prompt's VARIANTS are stated in, and the member of one variant
/// that carries a free-form document of the CALLER's own: `additionalModelRequestFields` targets
/// a `Document` of "model-specific inference configurations", so its keys are inference
/// parameter names that model fixes rather than modelled members and the re-casing walk must not
/// touch them.
const VARIANTS_PROPERTY: &str = "Variants";
const VARIANTS_MEMBER: &str = "variants";
const ADDITIONAL_FIELDS_PROPERTY: &str = "AdditionalModelRequestFields";
const ADDITIONAL_FIELDS_MEMBER: &str = "additionalModelRequestFields";

/// The members an answered prompt — or an answered version of one — reports, as
/// (member, attribute): the values either type publishes as return values, read off the answer
/// rather than recomputed here.
const PROMPT_ATTRIBUTES: &[(&str, &str)] = &[
    ("Arn", "arn"),
    ("Id", "id"),
    ("Version", "version"),
    ("CreatedAt", "createdAt"),
    ("UpdatedAt", "updatedAt"),
];

/// The properties a prompt's own read reports back under the same names, for drift detection,
/// as (property, member): the scalars `GetPrompt` answers that a declaration also states.
///
/// The variants are left out: they are a LIST of structures, and a property the read does not
/// report as a comparable scalar is not evidence of anything ([`super::drift`]).
const PROMPT_REPORTED_PROPERTIES: &[(&str, &str)] = &[
    ("Name", "name"),
    ("Description", "description"),
    ("CustomerEncryptionKeyArn", "customerEncryptionKeyArn"),
    ("DefaultVariant", "defaultVariant"),
];

/// Create the prompt an `AWS::Bedrock::Prompt` declares, so a client that deployed the stack and
/// calls `GetPrompt` with the identity the stack publishes reads the prompt back — and so every
/// hop off it (cutting a version, pointing a flow's prompt node at it, invoking it through the
/// runtime plane) addresses a prompt that exists.
///
/// The identity is Amazon Bedrock Agent's: the ARN it minted becomes this resource's physical id
/// — the primary identifier of the type — and the ARN, the id, the DRAFT version and the two
/// instants it answered are the resource's attributes.
pub(super) async fn create_bedrock_prompt(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_prompt_members(&resource.properties)?;
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(declared_prompt_name_or(&resource.properties, resource)),
    );
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&tags)));
    }
    let answered = call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        CREATE_PROMPT,
        "POST",
        PROMPTS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    created_prompt(&answered)
}

/// Apply a changed declaration to the prompt the stack created, through `UpdatePrompt` — the one
/// call that changes a prompt that exists.
///
/// It takes the prompt's identity together with the whole declared configuration, so a member
/// the declaration no longer states leaves the prompt without it rather than keeping the one an
/// earlier deployment gave it. The prompt keeps the ARN and the id that service minted, so the
/// handle the stack publishes is unchanged.
///
/// `Ok(None)` is a change that call cannot make, so the deployment reports it as not applied
/// rather than as a success that dropped it: a changed `Tags` map, which `UpdatePrompt` does not
/// carry — a prompt's tags are that service's own tagging calls.
pub(super) async fn update_bedrock_prompt(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    if declared.get("Tags") != resource.properties.get("Tags") {
        return Ok(None);
    }
    let mut request = declared_prompt_members(declared)?;
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(declared_prompt_name_or(declared, resource)),
    );
    let answered = call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        UPDATE_PROMPT,
        "PUT",
        &prompt_uri(&resource.physical_resource_id),
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(Some(Created::attributes(reported_attributes(
        &answered,
        PROMPT_ATTRIBUTES,
    ))))
}

/// Delete the prompt a stack created, by the identity it was created under — this resource's
/// physical id. One the service no longer holds (`ResourceNotFoundException`, judged on the CODE
/// and never on a message that carries the request's own values) is already in the state the
/// delete asks for.
pub(super) async fn delete_bedrock_prompt(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    delete_prompt_at(ctx, region, &prompt_uri(physical_resource_id)).await
}

/// The prompt's configuration as Amazon Bedrock Agent reports it, for drift detection:
/// `GetPrompt`'s own answer, read by the identity that is this resource's physical id
/// ([`PROMPT_REPORTED_PROPERTIES`]). One it no longer holds was deleted.
pub(super) async fn describe_bedrock_prompt(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_prompt(ctx, region, &prompt_uri(physical_resource_id))
        .await?
        .map(|prompt| reported_as_properties(&prompt, PROMPT_REPORTED_PROPERTIES)))
}

/// Cut the version an `AWS::Bedrock::PromptVersion` declares, through `CreatePromptVersion` — so
/// a client that deployed the stack reads the frozen snapshot back through `GetPrompt` by the
/// qualified ARN the stack publishes, and an invocation can pin to the version the stack
/// reported.
///
/// The prompt is read off the DECLARATION, not off the identity: the declaration is the resolved
/// request — a reference to a prompt of the same stack carries the ARN that service minted by
/// now — while the identity the naming rules computed is only a stand-in until this create
/// answers.
pub(super) async fn create_bedrock_prompt_version(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let prompt_arn = declared_scalar(&resource.properties, BEDROCK_PROMPT_ARN_PROPERTY);
    let mut request = match lower_camel_members(&resource.properties, 0)? {
        Value::Object(members) => members,
        _ => Map::new(),
    };
    // The prompt is the URI's own label on this call, and the tags reach it as the map its
    // `tags` member takes, so neither travels in the body as the declaration spells it.
    request.remove(PROMPT_ARN_MEMBER);
    request.remove(TAGS_MEMBER);
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&tags)));
    }
    let answered = call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        CREATE_PROMPT_VERSION,
        "POST",
        &prompt_versions_uri(&prompt_arn),
        Some(&Value::Object(request)),
    )
    .await
    .map_err(|refusal| referenced_prompt_not_found(refusal, &prompt_arn))?;
    created_prompt(&answered)
}

/// Delete the version a stack cut, by the prompt and the number it was cut under — the two parts
/// the qualified ARN that is this resource's physical id carries, which is what `DeletePrompt`
/// addresses ONE version by (`promptIdentifier` with its `promptVersion`).
///
/// A physical id that is not such a qualified ARN is a record nothing cut a version for, so
/// there is nothing to delete.
pub(super) async fn delete_bedrock_prompt_version(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let Some((prompt_arn, version)) = prompt_version_parts(physical_resource_id) else {
        return Ok(());
    };
    delete_prompt_at(ctx, region, &prompt_version_uri(prompt_arn, version)).await
}

/// The version's configuration as Amazon Bedrock Agent reports it, for drift detection:
/// `GetPrompt`'s own answer for that numbered version ([`PROMPT_REPORTED_PROPERTIES`]). One it
/// no longer holds was deleted.
pub(super) async fn describe_bedrock_prompt_version(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some((prompt_arn, version)) = prompt_version_parts(physical_resource_id) else {
        return Ok(None);
    };
    Ok(
        read_prompt(ctx, region, &prompt_version_uri(prompt_arn, version))
            .await?
            .map(|version| reported_as_properties(&version, PROMPT_REPORTED_PROPERTIES)),
    )
}

/// What a create of either type answered, as the resource the deployment records: the ARN that
/// service minted is the physical id, and the members it reported are the attributes.
///
/// An answer carrying no ARN is reported as a refusal rather than recorded as a created
/// resource: there would be no handle a client could call Amazon Bedrock Agent with.
fn created_prompt(answered: &Value) -> Result<Created, Refusal> {
    let attributes = reported_attributes(answered, PROMPT_ATTRIBUTES);
    let Some(arn) = attributes.get("Arn").cloned() else {
        return Err(no_prompt_answered());
    };
    Ok(Created {
        physical_resource_id: Some(arn),
        attributes,
    })
}

/// The refusal an answer carrying no identified prompt is reported as.
fn no_prompt_answered() -> Refusal {
    Refusal {
        code: "InternalFailure".to_string(),
        message: "Amazon Bedrock Agent answered a prompt without an ARN".to_string(),
    }
}

/// How this type's provider reports a cut Amazon Bedrock Agent refused because the PROMPT the
/// declaration REFERENCES is not there: in the resource-provider plugin's own not-found sentence
/// ([`provider_resource_not_found`]), naming the CloudFormation TYPE of the resource that is
/// missing — the prompt's, not the version's — and the identifier the declaration stated for it.
///
/// The cut is the one call on a version whose not-found answer can be about nothing else: the
/// version does not exist yet, so the only resource the request names is the prompt it asks to
/// cut from. Judged on the CODE that service answered ([`BEDROCK_RESOURCE_NOT_FOUND`]), never on
/// its message, and every other refusal is reported as that service worded it.
fn referenced_prompt_not_found(refusal: Refusal, prompt_arn: &str) -> Refusal {
    if refusal.code != BEDROCK_RESOURCE_NOT_FOUND {
        return refusal;
    }
    Refusal {
        message: provider_resource_not_found(BEDROCK_PROMPT, prompt_arn),
        code: refusal.code,
    }
}

/// One prompt — or one numbered version of one — as Amazon Bedrock Agent reports it, or `None`
/// when it holds none (`ResourceNotFoundException`, judged on the CODE and never on a message).
async fn read_prompt(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    uri: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        GET_PROMPT,
        "GET",
        uri,
        None,
    )
    .await
    {
        // `GetPrompt` answers the prompt itself, not a prompt inside a member.
        Ok(answer) => Ok(Some(answer)),
        Err(refusal) if refusal.code == BEDROCK_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// `DeletePrompt` at one URI — the whole prompt's, or one numbered version's. A prompt that
/// service no longer holds is already in the state the delete asks for.
async fn delete_prompt_at(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    uri: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        BEDROCK_SIGNING_NAME,
        region,
        DELETE_PROMPT,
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

/// The URI one prompt is addressed at: the collection plus the `promptIdentifier` `@httpLabel`
/// and the trailing slash those bindings carry, the identifier escaped as a single path segment
/// ([`percent_encoded`]) so a value carrying URI structure addresses one prompt rather than
/// another path.
fn prompt_uri(prompt_identifier: &str) -> String {
    format!("{PROMPTS_URI}{}/", percent_encoded(prompt_identifier))
}

/// The URI the VERSION collection of one prompt is bound at
/// (`POST /prompts/{promptIdentifier}/versions`), the prompt escaped the same way.
fn prompt_versions_uri(prompt_identifier: &str) -> String {
    format!("{}{VERSIONS_SEGMENT}", prompt_uri(prompt_identifier))
}

/// The URI ONE numbered version of a prompt is read and deleted at: the prompt's own URI with
/// the `promptVersion` those operations bind as a query parameter.
fn prompt_version_uri(prompt_identifier: &str, version: &str) -> String {
    format!(
        "{}?{PROMPT_VERSION_QUERY}={}",
        prompt_uri(prompt_identifier),
        percent_encoded(version)
    )
}

/// The prompt and the number one QUALIFIED prompt ARN carries, as `(prompt ARN, version)`:
/// `PromptArn` admits `…:prompt/<promptId>` optionally followed by `:<version>`, so the number
/// is what follows the last colon and the prompt's own ARN is everything before it.
///
/// `None` for a value that carries no such suffix, which is a record nothing cut a version for —
/// the stand-in the naming rules computed before the create answered.
fn prompt_version_parts(physical_resource_id: &str) -> Option<(&str, &str)> {
    let (prompt_arn, version) =
        physical_resource_id.rsplit_once(BEDROCK_PROMPT_VERSION_SEPARATOR)?;
    let numbered = !version.is_empty() && version.chars().all(|digit| digit.is_ascii_digit());
    (numbered && !prompt_arn.is_empty()).then_some((prompt_arn, version))
}

/// One declared property document as the request members `CreatePrompt` and `UpdatePrompt` take:
/// every member name re-cased ([`lower_camel_members`]) with each variant's free-form document
/// put back as the declaration wrote it ([`restored_documents`]), and the tags left out — the
/// create adds them as the map that call takes, and the update does not take them at all — so
/// one reader serves both.
fn declared_prompt_members(declared: &Value) -> Result<Map<String, Value>, Refusal> {
    let mut request = match lower_camel_members(declared, 0)? {
        Value::Object(members) => members,
        // A declaration that is not an object declares no member of the request.
        _ => Map::new(),
    };
    request.remove(TAGS_MEMBER);
    restored_documents(&mut request, declared);
    Ok(request)
}

/// Put each variant's `additionalModelRequestFields` back as the declaration wrote it.
///
/// That member targets a `Document` of model-specific inference parameters, so its keys are the
/// CALLER's own data: re-casing them would send a document the declaration does not describe,
/// and the model whose parameters they are would not recognise the result. The variants are
/// walked by POSITION, which is the order both the declaration and the request hold them in.
fn restored_documents(request: &mut Map<String, Value>, declared: &Value) {
    let Some(Value::Array(stated)) = declared.get(VARIANTS_PROPERTY) else {
        return;
    };
    let Some(Value::Array(variants)) = request.get_mut(VARIANTS_MEMBER) else {
        return;
    };
    for (variant, stated) in variants.iter_mut().zip(stated) {
        let Some(document) = stated.get(ADDITIONAL_FIELDS_PROPERTY) else {
            continue;
        };
        if let Value::Object(members) = variant {
            members.insert(ADDITIONAL_FIELDS_MEMBER.to_string(), document.clone());
        }
    }
}

/// The NAME the prompt is created under: the `Name` the template asked for, or the
/// `<stack>-<logical id>-<suffix>` name CloudFormation generated for a declaration that states
/// none — which is this resource's physical id until that service assigns one.
///
/// The fallback is the resource's own `Name` attribute where the record carries one, the physical
/// id being the ARN that service minted once the create has answered, and the physical id itself
/// before then.
fn declared_prompt_name_or(declared: &Value, resource: &StoredResource) -> String {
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
