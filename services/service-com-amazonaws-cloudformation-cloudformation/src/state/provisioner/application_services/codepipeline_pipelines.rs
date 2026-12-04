// SPDX-License-Identifier: CC0-1.0

//! The AWS CodePipeline PIPELINE a stack declares: `AWS::CodePipeline::Pipeline`, created in
//! CodePipeline itself through that service's own `CreatePipeline`, changed where it stands
//! through `UpdatePipeline`, read back through `GetPipeline` and removed through
//! `DeletePipeline`. One file of [`super::super`]'s per-type arms, dispatched to by its
//! `Provisioner`, carried beside the CUSTOM ACTION TYPE and WEBHOOK arms of the same owning
//! service.

use super::*;

// ---------------------------------------------------------------------------
// CodePipeline: AWS::CodePipeline::Pipeline
// ---------------------------------------------------------------------------
/// CodePipeline's signing name and `X-Amz-Target` prefix, from its model
/// (`sigv4Name: codepipeline`, service shape `CodePipeline_20150709`).
pub(crate) const CODEPIPELINE_SIGNING_NAME: &str = "codepipeline";
pub(crate) const CODEPIPELINE_TARGET_PREFIX: &str = "CodePipeline_20150709";

/// The error code CodePipeline answers for a declaration it will not run a pipeline from —
/// among them one naming a service role it cannot assume, which is the refusal a stack's own
/// event reports ([`super::Provisioner::handler_error_class`]).
pub(crate) const CODEPIPELINE_INVALID_STRUCTURE: &str = "InvalidStructureException";

/// The error code CodePipeline answers when a pipeline of that name already exists, which
/// is the resource this deployment wanted.
pub(crate) const PIPELINE_NAME_IN_USE: &str = "PipelineNameInUseException";

/// The error code CodePipeline answers for a pipeline it does not hold.
pub(crate) const PIPELINE_NOT_FOUND: &str = "PipelineNotFoundException";

/// The error code CodePipeline's TAGGING calls answer for a resource it does not hold
/// (`TagResource`, `UntagResource` and `ListTagsForResource` each model
/// `ResourceNotFoundException` rather than the pipeline-specific one above).
pub(crate) const CODEPIPELINE_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// Create the pipeline an `AWS::CodePipeline::Pipeline` declares.
///
/// This type's CloudFormation properties ARE `CreatePipeline`'s `PipelineDeclaration`,
/// member for member — `RoleArn`/`roleArn`, `ArtifactStore`/`artifactStore`,
/// `Stages`/`stages`, `ActionTypeId`/`actionTypeId` and the rest
/// (`smithy_query query="shape" shape="PipelineDeclaration"`) — differing only in the case
/// of each member's initial letter, so the evaluated property document is carried through
/// with that one transformation ([`camel_cased`]) rather than mapped member by member.
///
/// Three properties are not members of the declaration and are taken out of it: `Tags` is
/// a member of the `CreatePipeline` REQUEST beside the pipeline, and
/// `DisableInboundStageTransitions` and `RestartExecutionOnUpdate` are CloudFormation's
/// own (a held transition is `DisableStageTransition`'s business, and restart-on-update is
/// a deployment instruction) — so the request carries only what the model declares.
///
/// The pipeline carries the tags the declaration asks for plus the ones CloudFormation
/// gives the resource ([`tags_of`]), as the list CodePipeline's own `Tag` shape spells in
/// lower camel case.
pub(crate) async fn create_pipeline(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let declaration =
        pipeline_declaration(&resource.properties, &resource.physical_resource_id)?;
    let mut request = Map::new();
    request.insert("pipeline".to_string(), Value::Object(declaration));
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert("tags".to_string(), tags_as_list(&tags, LOWER_CASED_TAG));
    }
    match call_json_rpc(
        ctx,
        CODEPIPELINE_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{CODEPIPELINE_TARGET_PREFIX}.CreatePipeline"),
        &Value::Object(request),
    )
    .await
    {
        Ok(answer) => Ok(Created::attributes(pipeline_version(&reported_member(
            &answer, "pipeline",
        )))),
        // CodePipeline already holds a pipeline of that name, which is the resource this
        // deployment wanted: the version it publishes is read back from that service, since
        // this call got no declaration of its own to read it off.
        Err(refusal) if refusal.code == PIPELINE_NAME_IN_USE => {
            let held = describe_pipeline(ctx, region, &resource.physical_resource_id)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| Value::Object(Map::new()));
            Ok(Created::attributes(pipeline_version(&held)))
        }
        Err(refusal) => Err(refusal),
    }
}

/// Apply a CHANGED declaration to the pipeline a stack already has, through CodePipeline's
/// own `UpdatePipeline`.
///
/// "Updates a specified pipeline with edits or changes to its structure": the call takes the
/// WHOLE `PipelineDeclaration` and no identifier beside it, so the changed declaration is
/// sent exactly as the create's was ([`pipeline_declaration`]) under the name the pipeline
/// already carries — which is this resource's physical id, the one value every CodePipeline
/// operation on a pipeline takes. The pipeline therefore keeps that name, and with it the
/// ARN the stack published for it.
///
/// What this re-publishes is the pipeline's `Version`: "A new pipeline always has a version
/// number of 1. This number is incremented when a pipeline is updated"
/// (`PipelineDeclaration$version`), so the number the update answers with is the version the
/// pipeline now carries and the value `Fn::GetAtt <Pipeline>.Version` has to resolve to from
/// this deployment on — read off that answer by the same reader the create reports it
/// through ([`pipeline_version`]).
///
/// The declaration's `Tags` are no member of this call at all; the tag set the pipeline is
/// to end up carrying is reconciled in [`retag_pipeline`], as it is for every other type
/// whose owning service tags a resource through calls of its own.
pub(crate) async fn update_pipeline(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let declaration = pipeline_declaration(declared, &resource.physical_resource_id)?;
    let mut request = Map::new();
    request.insert("pipeline".to_string(), Value::Object(declaration));
    let answer = call_json_rpc(
        ctx,
        CODEPIPELINE_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{CODEPIPELINE_TARGET_PREFIX}.UpdatePipeline"),
        &Value::Object(request),
    )
    .await?;
    Ok(Created::attributes(pipeline_version(&reported_member(
        &answer, "pipeline",
    ))))
}

/// Bring the tags of the pipeline a resource record names to the ones this deployment gives
/// it, through CodePipeline's own `TagResource` and `UntagResource`.
///
/// `CreatePipeline`'s `tags` member applies to the pipeline that call creates and to no
/// pipeline that already exists, and `UpdatePipeline` carries no tag member at all — so this
/// is the one place the set a pipeline is to end up carrying, the tags CloudFormation gives
/// the resource included ([`tags_of`]), is reconciled. A key outside that set is one this
/// deployment no longer gives the resource and is dropped, and one in it with another value
/// is re-valued; where the two sets already agree nothing is called at all, which is what
/// makes this safe to ask on every deployment.
///
/// Every tagging call of that service addresses the resource by its ARN, which for a
/// pipeline is built around the name it is keyed by — this resource's physical id. A record
/// carrying no identity is a resource whose create never answered one, and a pipeline
/// CodePipeline no longer holds has no tags to reconcile either.
pub(crate) async fn retag_pipeline(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    if resource.physical_resource_id.is_empty() {
        return Ok(());
    }
    let arn = ::emulator_server::emulator_arn(
        crate::state::template::CODEPIPELINE_ARN_NAMESPACE,
        region,
        &resource.physical_resource_id,
    );
    let listed = match call_json_rpc(
        ctx,
        CODEPIPELINE_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{CODEPIPELINE_TARGET_PREFIX}.ListTagsForResource"),
        &serde_json::json!({ "resourceArn": arn }),
    )
    .await
    {
        Ok(answer) => answer,
        Err(refusal) if refusal.code == CODEPIPELINE_RESOURCE_NOT_FOUND => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let held: Vec<(String, String)> = listed
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    Some((
                        tag.get(LOWER_CASED_TAG.0).and_then(scalar_text)?,
                        tag.get(LOWER_CASED_TAG.1).and_then(scalar_text)?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let (added, removed) = tag_delta(&held, &tags_of(declared, propagated));
    if !added.is_empty() {
        call_json_rpc(
            ctx,
            CODEPIPELINE_SIGNING_NAME,
            region,
            AWS_JSON_1_1,
            &format!("{CODEPIPELINE_TARGET_PREFIX}.TagResource"),
            &serde_json::json!({
                "resourceArn": arn,
                "tags": tags_as_list(&added, LOWER_CASED_TAG),
            }),
        )
        .await?;
    }
    if !removed.is_empty() {
        call_json_rpc(
            ctx,
            CODEPIPELINE_SIGNING_NAME,
            region,
            AWS_JSON_1_1,
            &format!("{CODEPIPELINE_TARGET_PREFIX}.UntagResource"),
            &serde_json::json!({
                "resourceArn": arn,
                "tagKeys": tag_keys_as_list(&removed),
            }),
        )
        .await?;
    }
    Ok(())
}

/// The `PipelineDeclaration` an evaluated property document describes, as the one member
/// `CreatePipeline` and `UpdatePipeline` each take.
///
/// The ONE reading of that document, so the create and the update cannot build the pipeline
/// differently: the type's properties ARE the declaration's members, differing only in the
/// case of each member's initial letter ([`camel_cased`]), with `name` the one member
/// CloudFormation itself decides — the physical id the resource is keyed by — and the three
/// properties that are no member of the declaration taken out of it (see
/// [`create_pipeline`]).
fn pipeline_declaration(properties: &Value, name: &str) -> Result<Map<String, Value>, Refusal> {
    let mut declaration = match camel_cased(properties, 0)? {
        Value::Object(object) => object,
        _ => Map::new(),
    };
    // The one member CloudFormation itself decides.
    declaration.insert("name".to_string(), Value::String(name.to_string()));
    // `Tags` is the request's own member, not the declaration's, so it comes out of the
    // document the pipeline is.
    declaration.remove("tags");
    declaration.remove("disableInboundStageTransitions");
    declaration.remove("restartExecutionOnUpdate");
    // `ArtifactStores` is a LIST of `{Region, ArtifactStore}` in a template and
    // `ArtifactStoreMap`, keyed by Region, in the model: the same information either way.
    if let Some(stores) = declaration.remove("artifactStores") {
        let rewritten = match stores.as_array() {
            Some(entries) => {
                let mut by_region = Map::new();
                for entry in entries {
                    let (Some(entry_region), Some(store)) = (
                        entry.get("region").and_then(Value::as_str),
                        entry.get("artifactStore"),
                    ) else {
                        continue;
                    };
                    by_region.insert(entry_region.to_string(), store.clone());
                }
                Value::Object(by_region)
            }
            None => stores,
        };
        declaration.insert("artifactStores".to_string(), rewritten);
    }
    // Every value the declaration states for a member CodePipeline models as TEXT is handed
    // over as that text, whichever scalar spelling the template chose for it.
    action_values_as_text(&mut declaration);
    Ok(declaration)
}

/// The `Version` attribute a pipeline publishes, read off the declaration CodePipeline
/// answered with.
///
/// "The version number of the pipeline. A new pipeline always has a version number of 1.
/// This number is incremented when a pipeline is updated" (`PipelineDeclaration$version`),
/// so the version is that service's to allocate and never a number computed here: this is
/// what re-points the stand-in the return-value catalogue gave the resource
/// (`super::super::template::CODEPIPELINE_FIRST_PIPELINE_VERSION`) at the version the
/// pipeline really carries.
///
/// An answer carrying no version leaves the attribute as the catalogue computed it, rather
/// than publishing an empty value for it ([`reported_attributes`]).
pub(super) fn pipeline_version(declaration: &Value) -> BTreeMap<String, String> {
    reported_attributes(declaration, &[(PIPELINE_VERSION_ATTRIBUTE, "version")])
}

/// The `Fn::GetAtt` attribute an `AWS::CodePipeline::Pipeline` publishes its version under,
/// as the type's "Return values" section spells it.
pub(super) const PIPELINE_VERSION_ATTRIBUTE: &str = "Version";

/// Every value an action's declaration states for a member CodePipeline models as TEXT, as
/// that text.
///
/// `ActionConfigurationMap` is a map of string to string and every member of `ActionTypeId`
/// (`category`, `owner`, `provider`, `version`) is a string, while a template may spell such
/// a value as a BARE scalar (`PollForSourceChanges: false`, `Version: 1`) — a spelling
/// CloudFormation accepts and hands the owning API as that scalar's own single text
/// ([`scalar_text`]). So the declaration carries the text for those members rather than the
/// JSON type the author happened to write, which the service that owns the pipeline models no
/// member as and would refuse the whole create for.
///
/// A composite value is left as it stands: it is no scalar, so it has no text, and what the
/// owning service makes of it is its own to report.
pub(super) fn action_values_as_text(declaration: &mut Map<String, Value>) {
    /// The members of an action declaration whose every value the model states as text.
    const TEXTUAL_MEMBERS: [&str; 2] = ["configuration", "actionTypeId"];

    let Some(stages) = declaration.get_mut("stages").and_then(Value::as_array_mut) else {
        return;
    };
    for stage in stages {
        let Some(actions) = stage.get_mut("actions").and_then(Value::as_array_mut) else {
            continue;
        };
        for action in actions {
            for member in TEXTUAL_MEMBERS {
                let Some(values) = action.get_mut(member).and_then(Value::as_object_mut) else {
                    continue;
                };
                for value in values.values_mut() {
                    if value.is_string() {
                        continue;
                    }
                    if let Some(text) = scalar_text(value) {
                        *value = Value::String(text);
                    }
                }
            }
        }
    }
}

/// Delete the pipeline a stack created. One CodePipeline no longer has is already in the
/// state the delete asks for.
pub(crate) async fn delete_pipeline(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_json_rpc(
        ctx,
        CODEPIPELINE_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{CODEPIPELINE_TARGET_PREFIX}.DeletePipeline"),
        &serde_json::json!({ "name": physical_resource_id }),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == PIPELINE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The pipeline's declaration as CodePipeline reports it, for drift detection. One it no
/// longer holds (`PipelineNotFoundException`) was deleted.
pub(crate) async fn describe_pipeline(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    match call_json_rpc(
        ctx,
        CODEPIPELINE_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{CODEPIPELINE_TARGET_PREFIX}.GetPipeline"),
        &serde_json::json!({ "name": physical_resource_id }),
    )
    .await
    {
        Ok(answer) => Ok(Some(reported_member(&answer, "pipeline"))),
        Err(refusal) if refusal.code == PIPELINE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}
