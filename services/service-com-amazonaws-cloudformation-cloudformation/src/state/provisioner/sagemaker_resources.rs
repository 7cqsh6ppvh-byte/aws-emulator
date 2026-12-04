// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon SageMaker AI's own control plane: the MODEL an
//! `AWS::SageMaker::Model` declares, the ENDPOINT CONFIGURATION an
//! `AWS::SageMaker::EndpointConfig` declares, the ENDPOINT an `AWS::SageMaker::Endpoint`
//! declares, the NOTEBOOK INSTANCE an
//! `AWS::SageMaker::NotebookInstance` declares and the LIFECYCLE CONFIGURATION an
//! `AWS::SageMaker::NotebookInstanceLifecycleConfig` declares. One file of [`super`]'s
//! per-type arms, dispatched to by its `Provisioner`, beside the model-registry arm of the
//! same service ([`super::application_services::create_model_package_group`]).
//!
//! ## Why these resources are really created
//!
//! Each of them is addressed by its NAME in every SageMaker call that reaches it:
//! `DescribeModel`/`DeleteModel` take a `ModelName`,
//! `DescribeNotebookInstance`/`StopNotebookInstance`/`CreatePresignedNotebookInstanceUrl`
//! take a `NotebookInstanceName`, and a notebook instance's own `LifecycleConfigName` names
//! a configuration that service has to HOLD. None of those operations models a not-found
//! error: SageMaker validates the name and answers `ValidationException` for one it holds
//! nothing under. So a stack that reported one of these resources created while nothing
//! created it publishes — through `Fn::GetAtt`, through an output, through another resource's
//! property — a name every SageMaker call refuses, and the first call a client makes with
//! the deployed stack fails for a reason the stack never reported. Creating each resource in
//! the service that owns it is what makes the name the stack publishes one that service
//! answers for.
//!
//! ## What each resource's IDENTITY is
//!
//! The identifier CloudFormation TRACKS one of these resources by — its physical resource id,
//! which is what its `Ref` returns — is the resource's ARN, not that name: each of the five
//! types publishes "Ref returns the Amazon Resource Name (ARN)" of the resource
//! (`arn:aws:sagemaker:<region>:<account>:model/<name>` and the `endpoint-config/`,
//! `endpoint/`, `notebook-instance/` and `notebook-instance-lifecycle-config/` forms beside
//! it) and ONE `Fn::GetAtt` attribute carrying the NAME (`ModelName`, `EndpointConfigName`,
//! `EndpointName`, `NotebookInstanceName`, `NotebookInstanceLifecycleConfigName`). So the ARN
//! is what a `Ref` feeds an IAM policy resource, a tagging call or any cross-service
//! reference, while the name is what the attribute publishes for the properties SageMaker's
//! own calls take. The identity is computed before the create
//! ([`crate::state::template::return_values`]) and is the ARN that service answers the create
//! with ([`created_identity`]); the name these arms address a resource by is read back out of
//! it ([`addressed_name`]).
//!
//! ## What the declarations are
//!
//! Every property these types publish is a member of the owning create under the SAME
//! name, so the resolved property document IS the request with the one member CloudFormation
//! decides — the resource's name — set on the way out. Source: AWS's
//! CloudFormation resource reference for each type, read against that create's own member list
//! (`smithy_query(query="operation",operation="CreateModel,CreateNotebookInstance,\
//! CreateNotebookInstanceLifecycleConfig")` on SageMaker's model). The catalogues below name
//! those properties, and a declared property outside them is REFUSED
//! ([`refuse_unapplied_properties`]) rather than dropped: a resource reported created with
//! less than its declaration asked for is the shallow success these arms exist to avoid.
//!
//! Two members are not carried verbatim, because a template may state either as the TEXT a
//! parameter reference resolves to while the model types them otherwise: `VolumeSizeInGB` is
//! an integer ([`declared_number`]) and `EnableNetworkIsolation` a boolean, read by the one
//! reading this crate gives a template boolean ([`declared_flag`]). `Tags` is the third: each
//! of these creates takes a `Tags` list, so every one of these resources carries the tags
//! CloudFormation gives it beside the declared ones ([`tags_of`]), as the `[{Key, Value}]`
//! list SageMaker's own `Tag` shape spells.
//!
//! ## What the stack waits for, and what it deletes
//!
//! `CreateNotebookInstance` answers the instance `Pending` — "SageMaker AI launches the
//! instance" after the create has answered, and the instance serves no Jupyter session and
//! mints no presigned URL in that status — so the resource's creation is held open until that
//! service reports it `InService`, and an instance it reports `Failed` fails the resource with
//! the `FailureReason` SageMaker gave rather than waiting the window out
//! ([`notebook_instance_readiness`]). A model and a lifecycle configuration exist the moment
//! their own create answers.
//!
//! Deleting a notebook instance is the mirror of that wait: "before you can delete a notebook
//! instance, you must call the StopNotebookInstance API", so the delete STOPS an instance that
//! is still running and the removal is finished once SageMaker no longer holds it
//! ([`notebook_instance_removal`], which carries out the delete the stop made possible — the
//! step a resource provider's own delete handler takes when it is re-invoked).

use super::*;

/// The `AWS::<cloudFormationName>::<Resource>` type of a SageMaker model: the inference model
/// an endpoint configuration points at. The middle segment is the SageMaker model's own
/// `awsService.cloudFormationName` (`smithy_query(query="service_info")` reports `SageMaker`),
/// the same namespace [`super::application_services`]'s model-registry type is spelled with.
pub(crate) const SAGEMAKER_MODEL: &str = "AWS::SageMaker::Model";

/// The type of a SageMaker notebook instance: the managed Jupyter instance
/// `CreateNotebookInstance` launches.
pub(crate) const SAGEMAKER_NOTEBOOK_INSTANCE: &str = "AWS::SageMaker::NotebookInstance";

/// The type of a SageMaker ENDPOINT CONFIGURATION: the production variants
/// `CreateEndpointConfig` registers, which an endpoint is created from.
pub(crate) const SAGEMAKER_ENDPOINT_CONFIG: &str = "AWS::SageMaker::EndpointConfig";

/// The type of a SageMaker ENDPOINT: the hosted endpoint `CreateEndpoint` provisions from one
/// of those configurations, which `InvokeEndpoint` serves inferences from.
pub(crate) const SAGEMAKER_ENDPOINT: &str = "AWS::SageMaker::Endpoint";

/// The type of a notebook instance LIFECYCLE CONFIGURATION: the `OnCreate`/`OnStart` shell
/// scripts a notebook instance's `LifecycleConfigName` names.
pub(crate) const SAGEMAKER_NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG: &str =
    "AWS::SageMaker::NotebookInstanceLifecycleConfig";

/// The ARN namespace Amazon SageMaker AI's own ARNs carry: that model's
/// `awsService.arnNamespace` (`smithy_query(query="service_info")` reports `sagemaker`), which
/// is what the identity of each of these resources is built on.
pub(crate) const SAGEMAKER_ARN_NAMESPACE: &str = "sagemaker";

/// The resource segment each of these types' ARN carries before the resource's own name:
/// `arn:aws:sagemaker:<region>:<account>:<segment><name>`.
///
/// Source: the ARN shape SageMaker's own model types each identifier with —
/// `smithy_query(query="shape",shape="ModelArn,EndpointConfigArn,EndpointArn")` gives the
/// patterns `…:model/`, `…:endpoint-config/` and `…:endpoint/` — and, for the two notebook
/// kinds, whose ARN shapes carry no pattern, the
/// `arn:aws:sagemaker:<region>:<account>:notebook-instance/<name>` form that service's API
/// reference publishes for them. Each is the segment the owning service mints the resource's
/// ARN under, so the identity this crate computes for a resource is the one SageMaker answers
/// for it.
pub(crate) const MODEL_ARN_SEGMENT: &str = "model/";
/// See [`MODEL_ARN_SEGMENT`].
pub(crate) const ENDPOINT_CONFIG_ARN_SEGMENT: &str = "endpoint-config/";
/// See [`MODEL_ARN_SEGMENT`].
pub(crate) const ENDPOINT_ARN_SEGMENT: &str = "endpoint/";
/// See [`MODEL_ARN_SEGMENT`].
pub(crate) const NOTEBOOK_INSTANCE_ARN_SEGMENT: &str = "notebook-instance/";
/// See [`MODEL_ARN_SEGMENT`].
pub(crate) const NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_ARN_SEGMENT: &str =
    "notebook-instance-lifecycle-config/";

/// The ARN of the SageMaker resource `name` of the kind `segment` names, in `region` and under
/// the one account id this emulator mints — the identity each of these types' `Ref` returns.
///
/// The ONE place that ARN is built, read both by the return-value catalogue that computes a
/// resource's identity before its create
/// ([`crate::state::template::return_values`]) and by the arms below, so the identifier a
/// stack publishes and the one its calls are made about cannot drift apart.
pub(crate) fn sagemaker_resource_arn(region: &str, segment: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(
        SAGEMAKER_ARN_NAMESPACE,
        region,
        &format!("{segment}{name}"),
    )
}

/// The NAME the SageMaker resource `physical_resource_id` is addressed by: the segment its own
/// ARN carries past `<kind>/`.
///
/// The read side of [`sagemaker_resource_arn`], and the ONE place these arms turn a resource's
/// identity back into the name SageMaker's own calls take — `DescribeModel` and `DeleteModel`
/// take a `ModelName`, `DescribeEndpoint` an `EndpointName`,
/// `DescribeNotebookInstance`/`StopNotebookInstance` a `NotebookInstanceName` — so no two arms
/// can read one differently.
///
/// An identifier that is NOT such an ARN names itself: a record whose identity the stack holds
/// in another form is still asked about under the name it carries, so what the stack reports is
/// SageMaker's own answer about that name rather than an empty request built here.
fn addressed_name(physical_resource_id: &str, segment: &str) -> String {
    arn_resource(physical_resource_id)
        .and_then(|resource| resource.strip_prefix(segment))
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .unwrap_or(physical_resource_id)
        .to_string()
}

/// What a create answered, as the resource's IDENTITY: the ARN SageMaker minted for it.
///
/// That ARN is this type's physical resource id — "Ref returns the Amazon Resource Name (ARN)"
/// for each of these types — and so also the ARN the uniform convention reports for the
/// resource ([`crate::state::template::arn_attributes`]). `member` is the ARN member of that
/// create's own output (`CreateModel$ModelArn`, `CreateEndpointConfig$EndpointConfigArn`,
/// `CreateEndpoint$EndpointArn`, `CreateNotebookInstance$NotebookInstanceArn`,
/// `CreateNotebookInstanceLifecycleConfig$NotebookInstanceLifecycleConfigArn`).
///
/// A create that answered none leaves the record on the identity the naming rules computed,
/// which is the same ARN: both are built from the one account id this emulator mints and the
/// name the resource was created under.
fn created_identity(resource: &StoredResource, answered: &Value, member: &str) -> Created {
    let Some(arn) = answered
        .get(member)
        .and_then(Value::as_str)
        .filter(|arn| !arn.is_empty())
    else {
        return Created::attributes(BTreeMap::new());
    };
    Created {
        physical_resource_id: Some(arn.to_string()),
        attributes: crate::state::template::arn_attributes(&resource.resource_type, arn)
            .into_iter()
            .collect(),
    }
}

/// Every property `AWS::SageMaker::Model` publishes, each a `CreateModel` member of the same
/// name (its containers, the role the model's containers run as, how the inference pipeline
/// executes, the network-isolation switch, the model's name, its VPC configuration and its
/// tags).
const MODEL_PROPERTIES: &[&str] = &[
    "Containers",
    "EnableNetworkIsolation",
    "ExecutionRoleArn",
    "InferenceExecutionConfig",
    "ModelName",
    "PrimaryContainer",
    "Tags",
    "VpcConfig",
];

/// Every property `AWS::SageMaker::NotebookInstance` publishes, each a
/// `CreateNotebookInstance` member of the same name.
const NOTEBOOK_INSTANCE_PROPERTIES: &[&str] = &[
    "AcceleratorTypes",
    "AdditionalCodeRepositories",
    "DefaultCodeRepository",
    "DirectInternetAccess",
    "InstanceMetadataServiceConfiguration",
    "InstanceType",
    "IpAddressType",
    "KmsKeyId",
    "LifecycleConfigName",
    "NotebookInstanceName",
    "PlatformIdentifier",
    "RoleArn",
    "RootAccess",
    "SecurityGroupIds",
    "SubnetId",
    "Tags",
    "VolumeSizeInGB",
];

/// Every property `AWS::SageMaker::EndpointConfig` publishes, each a `CreateEndpointConfig`
/// member of the same name (the asynchronous-inference and data-capture settings, the
/// network-isolation switch, the configuration's name, the role its containers run as, the
/// explainability settings, the KMS key, its production and shadow variants, its tags and its
/// VPC configuration).
const ENDPOINT_CONFIG_PROPERTIES: &[&str] = &[
    "AsyncInferenceConfig",
    "DataCaptureConfig",
    "EnableNetworkIsolation",
    "EndpointConfigName",
    "ExecutionRoleArn",
    "ExplainerConfig",
    "KmsKeyId",
    "ProductionVariants",
    "ShadowProductionVariants",
    "Tags",
    "VpcConfig",
];

/// Every property `AWS::SageMaker::Endpoint` this arm APPLIES, each a `CreateEndpoint` member
/// of the same name: the configuration the endpoint deploys, the endpoint's own name, the
/// deployment settings and its tags.
///
/// The type also publishes `RetainAllVariantProperties` and
/// `ExcludeRetainedVariantProperties`, which are `UpdateEndpoint` members rather than create
/// members — nothing a create can carry — so a declaration stating one is REFUSED
/// ([`refuse_unapplied_properties`]) rather than passed off as applied.
const ENDPOINT_PROPERTIES: &[&str] = &[
    "DeploymentConfig",
    "EndpointConfigName",
    "EndpointName",
    "Tags",
];

/// Every property `AWS::SageMaker::NotebookInstanceLifecycleConfig` publishes: its name,
/// the two hook lists and its tags, each a `CreateNotebookInstanceLifecycleConfig` member of
/// the same name.
const NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_PROPERTIES: &[&str] = &[
    "NotebookInstanceLifecycleConfigName",
    "OnCreate",
    "OnStart",
    "Tags",
];

/// The member each type is created under, which carries the name CloudFormation decided —
/// the declaration's own, or the generated one — rather than whatever the property document
/// happens to hold.
const MODEL_NAME: &str = "ModelName";
const ENDPOINT_CONFIG_NAME: &str = "EndpointConfigName";
const ENDPOINT_NAME: &str = "EndpointName";
const NOTEBOOK_INSTANCE_NAME: &str = "NotebookInstanceName";
const NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME: &str = "NotebookInstanceLifecycleConfigName";

/// The member a declared tag list reaches each taggable create as.
const TAGS: &str = "Tags";

/// The `NotebookInstanceStatus` an instance serves in: "InService", the status
/// `CreateNotebookInstance` leaves the instance coming up towards and the one a Jupyter
/// session and a presigned URL need (`smithy_query(query="shape",
/// shape="NotebookInstanceStatus")`).
const NOTEBOOK_INSTANCE_IN_SERVICE: &str = "InService";

/// The `NotebookInstanceStatus` a created instance is answered in: "Pending", while SageMaker
/// launches the ML compute instance for it.
const NOTEBOOK_INSTANCE_PENDING: &str = "Pending";

/// The `NotebookInstanceStatus` an instance whose provisioning could not be completed rests
/// in: "Failed", which no wait brings an instance out of.
const NOTEBOOK_INSTANCE_FAILED: &str = "Failed";

/// The `NotebookInstanceStatus` values from which an instance can be DELETED — the ones in
/// which no ML compute instance is running for it — and the one a stop is still in flight in.
const NOTEBOOK_INSTANCE_STOPPED: &str = "Stopped";
const NOTEBOOK_INSTANCE_STOPPING: &str = "Stopping";

/// The code a refusal of this module's own carries for a declaration it cannot act on: a
/// property no call it makes carries. The same code the catalogue's own arms use.
const SAGEMAKER_NOT_IMPLEMENTED: &str = "NotImplemented";

/// The code a refusal carries for a declaration whose property cannot be sent as the member
/// the owning create models.
const SAGEMAKER_INVALID_REQUEST: &str = "InvalidRequest";

/// Call one SageMaker operation on the awsJson1_1 wire its model declares.
async fn call_sagemaker(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    request: &Value,
) -> Result<Value, Refusal> {
    call_json_rpc(
        ctx,
        SAGEMAKER_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{SAGEMAKER_TARGET_PREFIX}.{operation}"),
        request,
    )
    .await
}

/// The member every tag operation of that service addresses a resource by: its ARN, which is
/// one of these resources' physical id (`AddTags`, `ListTags` and `DeleteTags` each take a
/// `ResourceArn`).
const RESOURCE_ARN: &str = "ResourceArn";

/// The member `DeleteTags` takes the keys to drop as.
const TAG_KEYS: &str = "TagKeys";

/// Apply a CHANGED declaration of one of these types to the resource the stack already has.
///
/// SageMaker publishes no call that rewrites a model, an endpoint configuration or a notebook
/// instance lifecycle configuration that exists (`smithy_query(query="list_operations")` on its
/// model lists no `UpdateModel` and no `UpdateEndpointConfig`), so a declaration restating one
/// of those properties asks for a DIFFERENT resource and REPLACES it
/// ([`crate::state::template::replacement_properties`]) rather than reaching here. A changed
/// `Tags` list is the one change that is applied in place, and it is applied through that
/// service's own `AddTags`/`DeleteTags` over the resource's ARN
/// ([`retag_sagemaker_resource`], which every carried-forward resource goes through) — so the
/// resource keeps its ARN, its name and everything its create made it with, which is what the
/// tags being the resource's METADATA rather than part of it means.
///
/// `Ok(None)` is a change no call of that service makes to the resource that exists, which the
/// deployment then reports as NOT APPLIED rather than as a success that dropped the caller's
/// change.
pub(super) fn update_sagemaker_resource(
    resource: &StoredResource,
    declared: &Value,
) -> Option<Created> {
    changed_properties(&resource.properties, declared)
        .iter()
        .all(|property| property == TAGS)
        .then(Created::default)
}

/// Bring the tags of one of these resources to the ones this deployment gives it, through
/// SageMaker's own `AddTags` and `DeleteTags`.
///
/// Each create's `Tags` list applies to the resource that call creates and to no resource that
/// already exists, so this is the one place the set a carried-forward resource must end up
/// carrying is reconciled — for a deployment that changed the resource's own `Tags`
/// ([`update_sagemaker_resource`]) as much as for one that changed only the stack's. The set is
/// the declaration's own `Tags` beside the ones CloudFormation propagates ([`tags_of`]), the
/// same set the create applied, so a key outside it is one this deployment no longer gives the
/// resource and is dropped, and one in it with another value is re-valued. Where the two
/// already agree nothing is called at all, which is what makes this safe to ask on every
/// deployment.
///
/// Every one of those calls addresses the resource by its ARN, which is this resource's
/// physical id, so no read is needed to find it; a record carrying no identity is a resource
/// whose create never answered one. `ListTags` answers at most 50 tags and 50 is also the most
/// one resource carries (`TagList` is `@length(max: 50)`), so one read is the whole set. A
/// resource SageMaker no longer holds has no tags to reconcile, which is the
/// `ValidationException` every tag operation states an ARN it holds nothing under with.
///
/// A key in AWS's own reserved namespace is never WRITTEN here: `AddTags` refuses one, that
/// being this service's rule for a caller's request, while the records CloudFormation keeps
/// about the resource travel on the create's own `Tags` list — so they are already on the
/// resource and in the set, which leaves them out of both halves of the reconciliation.
pub(super) async fn retag_sagemaker_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let arn = resource.physical_resource_id.clone();
    if arn.is_empty() {
        return Ok(());
    }
    let addressed = serde_json::json!({ RESOURCE_ARN: arn });
    let listed = match call_sagemaker(ctx, region, "ListTags", &addressed).await {
        Ok(listed) => listed,
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    // That read answers the `[{Key, Value}]` list a declaration's own `Tags` property is
    // spelled as, so it is read by the ONE reader of that shape this crate has.
    let held = declared_tags(&listed);
    let (mut added, removed) = tag_delta(&held, &tags_of(declared, propagated));
    added.retain(|(key, _)| !is_reserved_tag_key(key));
    if !added.is_empty() {
        let request = serde_json::json!({
            RESOURCE_ARN: arn,
            TAGS: tags_as_list(&added, UPPER_CASED_TAG),
        });
        call_sagemaker(ctx, region, "AddTags", &request).await?;
    }
    if !removed.is_empty() {
        let request = serde_json::json!({
            RESOURCE_ARN: arn,
            TAG_KEYS: tag_keys_as_list(&removed),
        });
        call_sagemaker(ctx, region, "DeleteTags", &request).await?;
    }
    Ok(())
}

/// Create the model an `AWS::SageMaker::Model` declares, so a client that deployed the stack
/// and calls `DescribeModel` with the name the stack published reads the model back — and so
/// every endpoint configuration that names it addresses a model that exists.
///
/// The declared properties ARE `CreateModel`'s own members ([`MODEL_PROPERTIES`]), with the
/// model's NAME — the name inside this resource's identity ([`addressed_name`]) — set on the
/// way out and the tag list carrying the tags CloudFormation gives the resource beside the
/// declared ones.
pub(super) async fn create_sagemaker_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, MODEL_PROPERTIES)?;
    let mut request = declared_document(resource);
    request.insert(
        MODEL_NAME.to_string(),
        Value::String(addressed_name(
            &resource.physical_resource_id,
            MODEL_ARN_SEGMENT,
        )),
    );
    // "If True, no inbound or outbound network calls can be made to or from the model
    // container": the member is a boolean, so a declaration spelling it as text is sent as
    // the boolean it spells, read by the ONE reading this crate gives a template boolean
    // ([`declared_flag`]).
    if let Some(declared) = request.get("EnableNetworkIsolation").cloned() {
        let isolated = declared_flag(&request, "EnableNetworkIsolation")
            .ok_or_else(|| not_a(resource, "EnableNetworkIsolation", "boolean", &declared))?;
        request.insert(
            "EnableNetworkIsolation".to_string(),
            Value::Bool(isolated),
        );
    }
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_sagemaker(ctx, region, "CreateModel", &Value::Object(request)).await?;
    // The model's own name is what `Fn::GetAtt ModelName` reports, and the naming rules already
    // computed it; what this type's `Ref` returns is the model ARN, which is the ARN SageMaker
    // answered the create with ([`created_identity`]).
    Ok(created_identity(resource, &answered, "ModelArn"))
}

/// Delete the model a stack created.
///
/// `DeleteModel` models no not-found error — SageMaker validates the name and answers
/// `ValidationException`, which is also what it answers for a request it refuses for another
/// reason — so "already gone" is decided by READING the model back rather than by matching the
/// refusal's text, exactly as the model-registry arm beside this one decides it.
pub(super) async fn delete_sagemaker_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let request =
        serde_json::json!({ MODEL_NAME: addressed_name(physical_resource_id, MODEL_ARN_SEGMENT) });
    let refusal = match call_sagemaker(ctx, region, "DeleteModel", &request).await {
        Ok(_) => return Ok(()),
        Err(refusal) => refusal,
    };
    if absent(call_sagemaker(ctx, region, "DescribeModel", &request).await) {
        // SageMaker does not have the model, which is the state the delete asked for.
        return Ok(());
    }
    Err(refusal)
}

/// The model's configuration as SageMaker reports it, for drift detection.
///
/// `DescribeModel` answers the declaration's own members under the same names, so the read IS
/// the configuration; a model that service no longer holds answers `ValidationException`,
/// which is the `DELETED` drift status. A property the read does not report is not evidence
/// of drift ([`super::super::drift`]).
pub(super) async fn describe_sagemaker_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request =
        serde_json::json!({ MODEL_NAME: addressed_name(physical_resource_id, MODEL_ARN_SEGMENT) });
    let described = match call_sagemaker(ctx, region, "DescribeModel", &request).await {
        Ok(described) => described,
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(Some(reported_properties(
        &described,
        &[
            ("Containers", "Containers"),
            ("EnableNetworkIsolation", "EnableNetworkIsolation"),
            ("ExecutionRoleArn", "ExecutionRoleArn"),
            ("InferenceExecutionConfig", "InferenceExecutionConfig"),
            (MODEL_NAME, MODEL_NAME),
            ("PrimaryContainer", "PrimaryContainer"),
            ("VpcConfig", "VpcConfig"),
        ],
    )))
}

/// Create the endpoint configuration an `AWS::SageMaker::EndpointConfig` declares, so the
/// `EndpointConfigName` an endpoint of the same stack names is one SageMaker holds — and so
/// the variants it declares are the variants that endpoint deploys.
///
/// The declared properties ARE `CreateEndpointConfig`'s own members
/// ([`ENDPOINT_CONFIG_PROPERTIES`]), with the configuration's NAME — the name inside this
/// resource's identity ([`addressed_name`]) — set on the way out and the tag list carrying the
/// tags CloudFormation gives the resource beside the declared ones.
pub(super) async fn create_sagemaker_endpoint_config(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, ENDPOINT_CONFIG_PROPERTIES)?;
    let mut request = declared_document(resource);
    request.insert(
        ENDPOINT_CONFIG_NAME.to_string(),
        Value::String(addressed_name(
            &resource.physical_resource_id,
            ENDPOINT_CONFIG_ARN_SEGMENT,
        )),
    );
    // "Sets whether all model containers deployed to the endpoint are isolated": the member is
    // a boolean, so a declaration spelling it as text is sent as the boolean it spells, read
    // by the ONE reading this crate gives a template boolean.
    if let Some(declared) = request.get("EnableNetworkIsolation").cloned() {
        let isolated = declared_flag(&request, "EnableNetworkIsolation")
            .ok_or_else(|| not_a(resource, "EnableNetworkIsolation", "boolean", &declared))?;
        request.insert("EnableNetworkIsolation".to_string(), Value::Bool(isolated));
    }
    tagged(&mut request, &resource.properties, propagated);
    let answered =
        call_sagemaker(ctx, region, "CreateEndpointConfig", &Value::Object(request)).await?;
    // The configuration's own name is what `Fn::GetAtt EndpointConfigName` reports, and the
    // naming rules already computed it; what this type's `Ref` returns is the configuration's
    // ARN, which is the ARN SageMaker answered the create with ([`created_identity`]).
    Ok(created_identity(
        resource,
        &answered,
        "EndpointConfigArn",
    ))
}

/// Delete the endpoint configuration a stack created, on the same terms the model's delete is
/// decided on: the operation models no not-found error, so "already gone" is settled by
/// READING the configuration back rather than by matching a refusal's text.
pub(super) async fn delete_sagemaker_endpoint_config(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({
        ENDPOINT_CONFIG_NAME: addressed_name(physical_resource_id, ENDPOINT_CONFIG_ARN_SEGMENT)
    });
    let refusal = match call_sagemaker(ctx, region, "DeleteEndpointConfig", &request).await {
        Ok(_) => return Ok(()),
        Err(refusal) => refusal,
    };
    if absent(call_sagemaker(ctx, region, "DescribeEndpointConfig", &request).await) {
        return Ok(());
    }
    Err(refusal)
}

/// The endpoint configuration as SageMaker reports it, for drift detection.
///
/// `DescribeEndpointConfig` answers the declaration's own members under the same names; a
/// configuration that service no longer holds answers `ValidationException`, which is the
/// `DELETED` drift status.
pub(super) async fn describe_sagemaker_endpoint_config(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({
        ENDPOINT_CONFIG_NAME: addressed_name(physical_resource_id, ENDPOINT_CONFIG_ARN_SEGMENT)
    });
    let described = match call_sagemaker(ctx, region, "DescribeEndpointConfig", &request).await {
        Ok(described) => described,
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(Some(reported_properties(
        &described,
        &[
            ("AsyncInferenceConfig", "AsyncInferenceConfig"),
            ("DataCaptureConfig", "DataCaptureConfig"),
            ("EnableNetworkIsolation", "EnableNetworkIsolation"),
            (ENDPOINT_CONFIG_NAME, ENDPOINT_CONFIG_NAME),
            ("ExecutionRoleArn", "ExecutionRoleArn"),
            ("ExplainerConfig", "ExplainerConfig"),
            ("KmsKeyId", "KmsKeyId"),
            ("ProductionVariants", "ProductionVariants"),
            ("ShadowProductionVariants", "ShadowProductionVariants"),
            ("VpcConfig", "VpcConfig"),
        ],
    )))
}

/// Create the endpoint an `AWS::SageMaker::Endpoint` declares, so a client that deployed the
/// stack reads it back with `DescribeEndpoint`, attaches an inference component to it and
/// invokes it — and so a declaration SageMaker will not accept (an endpoint configuration it
/// holds none of) fails THAT resource with that service's own refusal instead of being
/// reported deployed.
///
/// The declared properties ARE `CreateEndpoint`'s own members ([`ENDPOINT_PROPERTIES`]), with
/// the endpoint's NAME — the name inside this resource's identity ([`addressed_name`]) — set on
/// the way out and the tag list carrying the tags CloudFormation gives the resource beside the
/// declared ones.
pub(super) async fn create_sagemaker_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, ENDPOINT_PROPERTIES)?;
    let mut request = declared_document(resource);
    request.insert(
        ENDPOINT_NAME.to_string(),
        Value::String(addressed_name(
            &resource.physical_resource_id,
            ENDPOINT_ARN_SEGMENT,
        )),
    );
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_sagemaker(ctx, region, "CreateEndpoint", &Value::Object(request)).await?;
    // The endpoint's own name is what `Fn::GetAtt EndpointName` reports, and the naming rules
    // already computed it; what this type's `Ref` returns is the endpoint's ARN, which is the
    // ARN SageMaker answered the create with ([`created_identity`]).
    Ok(created_identity(resource, &answered, "EndpointArn"))
}

/// Whether SageMaker reports the created endpoint ready for a client to use.
///
/// `CreateEndpoint` answers the endpoint [`ENDPOINT_STATUS_CREATING`] — SageMaker launches the
/// ML compute instances of its production variants after the create has answered, and the
/// endpoint serves no inference and takes no inference component until it is
/// [`ENDPOINT_STATUS_IN_SERVICE`] — so the stack holds the resource's creation open until that
/// service reports it there, in whichever non-terminal status it reports on the way. An
/// endpoint it reports `Failed` is one nothing is going to bring up, so the resource fails with
/// the `FailureReason` SageMaker gave; so is an endpoint that service holds none of.
pub(super) async fn sagemaker_endpoint_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let endpoint = addressed_name(physical_resource_id, ENDPOINT_ARN_SEGMENT);
    let Some(described) = read_endpoint(ctx, region, &endpoint).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon SageMaker holds no endpoint {endpoint}"
        )));
    };
    let status = described
        .get("EndpointStatus")
        .and_then(Value::as_str)
        .filter(|status| !status.is_empty());
    match status {
        Some(ENDPOINT_STATUS_IN_SERVICE) => Ok(Readiness::Ready),
        // The statuses a created or re-deployed endpoint is still coming up in: the wait stays
        // open on the status that service reported, not on a constant.
        Some(status @ (ENDPOINT_STATUS_CREATING | ENDPOINT_STATUS_UPDATING)) => {
            Ok(Readiness::Pending(status.to_string()))
        }
        Some(other) => {
            // `DescribeEndpoint$FailureReason` carries "if the status of the endpoint is
            // Failed, the reason why it failed"; the status speaks for itself where that
            // service reported no reason.
            let reason = described.get("FailureReason").and_then(Value::as_str);
            Ok(Readiness::Failed(match reason {
                Some(reason) => {
                    format!("Amazon SageMaker reports endpoint {endpoint} as {other}: {reason}")
                }
                None => format!("Amazon SageMaker reports endpoint {endpoint} as {other}"),
            }))
        }
        None => Ok(Readiness::Failed(format!(
            "Amazon SageMaker reports no status for endpoint {endpoint}"
        ))),
    }
}

/// Delete the endpoint a stack created. `DeleteEndpoint` models no not-found error, so
/// "already gone" is settled by READING the endpoint back.
pub(super) async fn delete_sagemaker_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let endpoint = addressed_name(physical_resource_id, ENDPOINT_ARN_SEGMENT);
    let request = serde_json::json!({ ENDPOINT_NAME: endpoint });
    let refusal = match call_sagemaker(ctx, region, "DeleteEndpoint", &request).await {
        Ok(_) => return Ok(()),
        Err(refusal) => refusal,
    };
    if read_endpoint(ctx, region, &endpoint).await?.is_none() {
        return Ok(());
    }
    Err(refusal)
}

/// Whether SageMaker has finished removing a deleted endpoint.
///
/// "SageMaker frees up all of the resources that were deployed when the endpoint was created"
/// (`DeleteEndpoint`), which it does after the delete has answered, so the endpoint is still
/// described while that runs and the deletion is finished once that service no longer holds
/// it — which is what keeps a stack from deleting the endpoint configuration an endpoint is
/// still deployed from.
pub(super) async fn sagemaker_endpoint_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    let endpoint = addressed_name(physical_resource_id, ENDPOINT_ARN_SEGMENT);
    let Some(described) = read_endpoint(ctx, region, &endpoint).await? else {
        return Ok(Removal::Gone);
    };
    Ok(Removal::Pending(
        described
            .get("EndpointStatus")
            .and_then(Value::as_str)
            .unwrap_or(ENDPOINT_STATUS_DELETING)
            .to_string(),
    ))
}

/// The endpoint as SageMaker reports it, for drift detection: the configuration it is deployed
/// from and its own name, which is the whole of what a declaration states besides its tags and
/// the deployment settings that service does not report back. An endpoint that service no
/// longer holds answers `ValidationException`, which is the `DELETED` drift status.
pub(super) async fn describe_sagemaker_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let endpoint = addressed_name(physical_resource_id, ENDPOINT_ARN_SEGMENT);
    let Some(described) = read_endpoint(ctx, region, &endpoint).await? else {
        return Ok(None);
    };
    Ok(Some(reported_properties(
        &described,
        &[
            (ENDPOINT_CONFIG_NAME, ENDPOINT_CONFIG_NAME),
            (ENDPOINT_NAME, ENDPOINT_NAME),
        ],
    )))
}

/// What SageMaker reports about the endpoint named `endpoint`, or `None` for an endpoint it
/// holds none of.
///
/// The ONE read behind [`sagemaker_endpoint_readiness`], [`delete_sagemaker_endpoint`],
/// [`sagemaker_endpoint_removal`] and [`describe_sagemaker_endpoint`], so all four ask that
/// service the same question and read its answer the same way. `DescribeEndpoint` takes the
/// endpoint's NAME, which each caller reads out of the resource's identity
/// ([`addressed_name`]). It models no not-found error, so absence is its
/// `ValidationException` — judged on the CODE, never on the message, which carries the
/// request's own name.
async fn read_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    endpoint: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ ENDPOINT_NAME: endpoint });
    match call_sagemaker(ctx, region, "DescribeEndpoint", &request).await {
        Ok(described) => Ok(Some(described)),
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The `EndpointStatus` an endpoint serving inferences is in: "InService", the status
/// `CreateEndpoint` leaves the endpoint coming up towards and the one an invocation and an
/// inference component need (`smithy_query(query="shape",shape="EndpointStatus")`).
const ENDPOINT_STATUS_IN_SERVICE: &str = "InService";

/// The `EndpointStatus` a created endpoint is answered in: "Creating", while SageMaker
/// launches the ML compute instances of its production variants.
const ENDPOINT_STATUS_CREATING: &str = "Creating";

/// The `EndpointStatus` of an endpoint a deployment is being applied to, which is equally one
/// a wait is still open on.
const ENDPOINT_STATUS_UPDATING: &str = "Updating";

/// The `EndpointStatus` an endpoint being taken away is in, which is what a removal still in
/// flight reports.
const ENDPOINT_STATUS_DELETING: &str = "Deleting";

/// Create the notebook instance an `AWS::SageMaker::NotebookInstance` declares, so a client
/// that deployed the stack reads it back with `DescribeNotebookInstance` and can mint a
/// presigned URL against it — and so a declaration SageMaker will not accept (a role it
/// cannot assume, a placement it refuses) fails THAT resource with that service's own refusal
/// instead of being reported deployed.
///
/// The declared properties ARE `CreateNotebookInstance`'s own members
/// ([`NOTEBOOK_INSTANCE_PROPERTIES`]), with the instance's NAME — the name inside this
/// resource's identity ([`addressed_name`]) — set on the way out, the volume size sent as the
/// integer the member models, and the tag list carrying the tags CloudFormation gives the
/// resource beside the declared ones.
pub(super) async fn create_sagemaker_notebook_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, NOTEBOOK_INSTANCE_PROPERTIES)?;
    let mut request = declared_document(resource);
    request.insert(
        NOTEBOOK_INSTANCE_NAME.to_string(),
        Value::String(addressed_name(
            &resource.physical_resource_id,
            NOTEBOOK_INSTANCE_ARN_SEGMENT,
        )),
    );
    // "The size, in GB, of the ML storage volume to attach to the notebook instance" is an
    // integer member (`NotebookInstanceVolumeSizeInGB`, range 5..16384), so a declaration
    // spelling it as text is sent as the number it spells.
    if let Some(volume) = request.get("VolumeSizeInGB").cloned() {
        let volume = declared_number(&volume)
            .ok_or_else(|| not_a(resource, "VolumeSizeInGB", "number", &volume))?;
        request.insert("VolumeSizeInGB".to_string(), volume);
    }
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_sagemaker(
        ctx,
        region,
        "CreateNotebookInstance",
        &Value::Object(request),
    )
    .await?;
    // The instance's own name is what `Fn::GetAtt NotebookInstanceName` reports, and the naming
    // rules already computed it; what this type's `Ref` returns is the instance's ARN, which is
    // the ARN SageMaker answered the create with ([`created_identity`]).
    Ok(created_identity(
        resource,
        &answered,
        "NotebookInstanceArn",
    ))
}

/// Whether SageMaker reports the created notebook instance ready for a client to use.
///
/// `CreateNotebookInstance` answers the instance [`NOTEBOOK_INSTANCE_PENDING`] — SageMaker
/// creates the network interface and launches the ML compute instance after it has answered,
/// and the instance serves no Jupyter session and mints no presigned URL until it is
/// [`NOTEBOOK_INSTANCE_IN_SERVICE`] — so the stack holds the resource's creation open until
/// that service reports it there. An instance it reports [`NOTEBOOK_INSTANCE_FAILED`] is one
/// nothing is going to bring up, so the resource fails with the `FailureReason` SageMaker
/// gave; so is any other status a NEW instance does not come up from, and so is an instance
/// that service holds none of.
pub(super) async fn notebook_instance_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let instance = addressed_name(physical_resource_id, NOTEBOOK_INSTANCE_ARN_SEGMENT);
    let Some(described) = read_notebook_instance(ctx, region, &instance).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon SageMaker holds no notebook instance {instance}"
        )));
    };
    let status = notebook_instance_status(&described);
    match status.as_deref() {
        Some(NOTEBOOK_INSTANCE_IN_SERVICE) => Ok(Readiness::Ready),
        Some(NOTEBOOK_INSTANCE_PENDING) => {
            Ok(Readiness::Pending(NOTEBOOK_INSTANCE_PENDING.to_string()))
        }
        Some(other) => {
            // `DescribeNotebookInstance$FailureReason` carries "if status is Failed, the
            // reason it failed"; the status speaks for itself where that service reported no
            // reason.
            let reason = described.get("FailureReason").and_then(Value::as_str);
            Ok(Readiness::Failed(match reason {
                Some(reason) => format!(
                    "Amazon SageMaker reports notebook instance {instance} as {other}: {reason}"
                ),
                None => {
                    format!("Amazon SageMaker reports notebook instance {instance} as {other}")
                }
            }))
        }
        None => Ok(Readiness::Failed(format!(
            "Amazon SageMaker reports no status for notebook instance {instance}"
        ))),
    }
}

/// Delete the notebook instance a stack created.
///
/// "Before you can delete a notebook instance, you must call the StopNotebookInstance API"
/// (`DeleteNotebookInstance`), so an instance that is serving or still coming up is STOPPED
/// here and taken away by [`notebook_instance_removal`] once that service reports it stopped
/// — the step a resource provider's delete handler takes when CloudFormation re-invokes it.
/// An instance in a status with nothing running for it is deleted straight away, and one
/// SageMaker no longer holds is already in the state the delete asks for.
pub(super) async fn delete_sagemaker_notebook_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let instance = addressed_name(physical_resource_id, NOTEBOOK_INSTANCE_ARN_SEGMENT);
    let Some(described) = read_notebook_instance(ctx, region, &instance).await? else {
        return Ok(());
    };
    match notebook_instance_status(&described).as_deref() {
        Some(NOTEBOOK_INSTANCE_IN_SERVICE | NOTEBOOK_INSTANCE_PENDING) => {
            stop_notebook_instance(ctx, region, &instance).await
        }
        Some(NOTEBOOK_INSTANCE_STOPPED | NOTEBOOK_INSTANCE_FAILED) => {
            remove_notebook_instance(ctx, region, &instance).await
        }
        // A stop is already in flight (or SageMaker is already removing the instance):
        // nothing more is asked of that service, and the removal below finishes it.
        _ => Ok(()),
    }
}

/// Whether SageMaker has finished removing a deleted notebook instance.
///
/// An instance that service no longer holds is gone. One it reports stopped — or one whose
/// provisioning failed — is the instance the delete above could not take away yet, so the
/// delete is carried out here, which is what a resource provider's delete handler does when it
/// is re-invoked; any other status means the stop it asked for is still in flight, and the
/// stack's operation stays open on it.
pub(super) async fn notebook_instance_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    let instance = addressed_name(physical_resource_id, NOTEBOOK_INSTANCE_ARN_SEGMENT);
    let Some(described) = read_notebook_instance(ctx, region, &instance).await? else {
        return Ok(Removal::Gone);
    };
    match notebook_instance_status(&described) {
        Some(status)
            if status == NOTEBOOK_INSTANCE_STOPPED || status == NOTEBOOK_INSTANCE_FAILED =>
        {
            remove_notebook_instance(ctx, region, &instance).await?;
            Ok(Removal::Gone)
        }
        Some(status) => Ok(Removal::Pending(status)),
        None => Ok(Removal::Pending(NOTEBOOK_INSTANCE_STOPPING.to_string())),
    }
}

/// The notebook instance's configuration as SageMaker reports it, for drift detection.
///
/// The read answers the declaration's own members under the same names, but for the
/// lifecycle configuration it names — `NotebookInstanceLifecycleConfigName` on the read,
/// `LifecycleConfigName` on the type — so the pairs are mapped one by one. An instance that
/// service no longer holds answers `ValidationException`, which is the `DELETED` drift status.
pub(super) async fn describe_sagemaker_notebook_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let instance = addressed_name(physical_resource_id, NOTEBOOK_INSTANCE_ARN_SEGMENT);
    let Some(described) = read_notebook_instance(ctx, region, &instance).await? else {
        return Ok(None);
    };
    Ok(Some(reported_properties(
        &described,
        &[
            ("DefaultCodeRepository", "DefaultCodeRepository"),
            ("DirectInternetAccess", "DirectInternetAccess"),
            (
                "InstanceMetadataServiceConfiguration",
                "InstanceMetadataServiceConfiguration",
            ),
            ("InstanceType", "InstanceType"),
            ("IpAddressType", "IpAddressType"),
            ("KmsKeyId", "KmsKeyId"),
            ("LifecycleConfigName", NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME),
            (NOTEBOOK_INSTANCE_NAME, NOTEBOOK_INSTANCE_NAME),
            ("PlatformIdentifier", "PlatformIdentifier"),
            ("RoleArn", "RoleArn"),
            ("RootAccess", "RootAccess"),
            ("SubnetId", "SubnetId"),
            ("VolumeSizeInGB", "VolumeSizeInGB"),
        ],
    )))
}

/// Create the lifecycle configuration an `AWS::SageMaker::NotebookInstanceLifecycleConfig`
/// declares, so the `LifecycleConfigName` a notebook instance of the same stack names is one
/// SageMaker holds — and so the hooks it declares really run on that instance.
///
/// The declared properties ARE `CreateNotebookInstanceLifecycleConfig`'s own members
/// ([`NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_PROPERTIES`]), with the configuration's NAME — the
/// name inside this resource's identity ([`addressed_name`]) — set on the way out.
pub(super) async fn create_sagemaker_notebook_instance_lifecycle_config(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        resource,
        NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_PROPERTIES,
    )?;
    let mut request = declared_document(resource);
    request.insert(
        NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME.to_string(),
        Value::String(addressed_name(
            &resource.physical_resource_id,
            NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_ARN_SEGMENT,
        )),
    );
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_sagemaker(
        ctx,
        region,
        "CreateNotebookInstanceLifecycleConfig",
        &Value::Object(request),
    )
    .await?;
    // The configuration's own name is what `Fn::GetAtt NotebookInstanceLifecycleConfigName`
    // reports and what a notebook instance's `LifecycleConfigName` names; what this type's
    // `Ref` returns is the configuration's ARN, which is the ARN SageMaker answered the create
    // with ([`created_identity`]).
    Ok(created_identity(
        resource,
        &answered,
        "NotebookInstanceLifecycleConfigArn",
    ))
}

/// Delete the lifecycle configuration a stack created. Decided the way the model's deletion
/// is: the operation models no not-found error, so "already gone" is settled by READING the
/// configuration back.
pub(super) async fn delete_sagemaker_notebook_instance_lifecycle_config(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({
        NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME:
            addressed_name(physical_resource_id, NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_ARN_SEGMENT)
    });
    let refusal = match call_sagemaker(
        ctx,
        region,
        "DeleteNotebookInstanceLifecycleConfig",
        &request,
    )
    .await
    {
        Ok(_) => return Ok(()),
        Err(refusal) => refusal,
    };
    if absent(
        call_sagemaker(
            ctx,
            region,
            "DescribeNotebookInstanceLifecycleConfig",
            &request,
        )
        .await,
    ) {
        return Ok(());
    }
    Err(refusal)
}

/// The lifecycle configuration as SageMaker reports it, for drift detection: the two hook
/// lists, which are the whole of what a declaration states besides the name. A configuration
/// that service no longer holds answers `ValidationException`, which is the `DELETED` drift
/// status.
pub(super) async fn describe_sagemaker_notebook_instance_lifecycle_config(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({
        NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME:
            addressed_name(physical_resource_id, NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_ARN_SEGMENT)
    });
    let described = match call_sagemaker(
        ctx,
        region,
        "DescribeNotebookInstanceLifecycleConfig",
        &request,
    )
    .await
    {
        Ok(described) => described,
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(Some(reported_properties(
        &described,
        &[
            (
                NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME,
                NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME,
            ),
            ("OnCreate", "OnCreate"),
            ("OnStart", "OnStart"),
        ],
    )))
}

/// What SageMaker reports about the notebook instance named `instance`, or `None` for an
/// instance it holds none of.
///
/// The ONE read behind [`notebook_instance_readiness`],
/// [`delete_sagemaker_notebook_instance`], [`notebook_instance_removal`] and
/// [`describe_sagemaker_notebook_instance`], so all four ask that service the same question
/// and read its answer the same way. `DescribeNotebookInstance` takes the instance's NAME,
/// which each caller reads out of the resource's identity ([`addressed_name`]). It models no
/// not-found error, so absence is its `ValidationException` — judged on the CODE, never on the
/// message, which carries the request's own name.
async fn read_notebook_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    instance: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ NOTEBOOK_INSTANCE_NAME: instance });
    match call_sagemaker(ctx, region, "DescribeNotebookInstance", &request).await {
        Ok(described) => Ok(Some(described)),
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The `NotebookInstanceStatus` a read reports the instance in.
fn notebook_instance_status(described: &Value) -> Option<String> {
    described
        .get("NotebookInstanceStatus")
        .and_then(Value::as_str)
        .filter(|status| !status.is_empty())
        .map(str::to_string)
}

/// Terminate the ML compute instance of a notebook instance a stack is deleting. A stop
/// SageMaker refuses because there is nothing to terminate leaves the instance in the status
/// it is in, which the removal reads: nothing about the deletion is decided from the refusal's
/// text.
async fn stop_notebook_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    instance: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ NOTEBOOK_INSTANCE_NAME: instance });
    match call_sagemaker(ctx, region, "StopNotebookInstance", &request).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Take the notebook instance away, now that nothing is running for it. An instance SageMaker
/// no longer holds is already in the state the delete asks for, settled by READING it back
/// because the operation models no not-found error.
async fn remove_notebook_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    instance: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ NOTEBOOK_INSTANCE_NAME: instance });
    let refusal = match call_sagemaker(ctx, region, "DeleteNotebookInstance", &request).await {
        Ok(_) => return Ok(()),
        Err(refusal) => refusal,
    };
    if matches!(read_notebook_instance(ctx, region, instance).await, Ok(None)) {
        return Ok(());
    }
    Err(refusal)
}

/// Whether a read answered the `ValidationException` SageMaker refuses a name it holds nothing
/// under with, which is what says a resource is ABSENT for a type whose operations model no
/// not-found error. Any other answer — a transport fault, an internal failure — is a read that
/// did not happen and says nothing about the resource.
fn absent(read: Result<Value, Refusal>) -> bool {
    matches!(read, Err(refusal) if refusal.code == SAGEMAKER_VALIDATION_EXCEPTION)
}

/// The resolved property document of one declaration, as the request each create is built on.
fn declared_document(resource: &StoredResource) -> Map<String, Value> {
    match &resource.properties {
        Value::Object(object) => object.clone(),
        _ => Map::new(),
    }
}

/// Put the tags CloudFormation gives the resource on the request, as the `[{Key, Value}]` list
/// SageMaker's own `Tag` shape spells — the declared ones plus the stack's
/// ([`tags_of`]). A resource with no tag at all carries no member, so that service's own
/// validation judges the request it would judge for a client's call.
fn tagged(
    request: &mut Map<String, Value>,
    properties: &Value,
    propagated: &[(String, String)],
) {
    let tags = tags_of(properties, propagated);
    if tags.is_empty() {
        request.remove(TAGS);
    } else {
        request.insert(TAGS.to_string(), tags_as_list(&tags, UPPER_CASED_TAG));
    }
}

/// The members of a read that a declaration also states, under the PROPERTY names the type
/// spells them with, as `(property, member)` pairs. A member the read does not carry is left
/// out rather than reported empty.
fn reported_properties(described: &Value, members: &[(&str, &str)]) -> Value {
    let mut reported = Map::new();
    for (property, member) in members {
        if let Some(value) = described.get(*member).filter(|value| !value.is_null()) {
            reported.insert((*property).to_string(), value.clone());
        }
    }
    Value::Object(reported)
}

/// A declared number in either spelling a template gives one: JSON's own, or the text a
/// template resolves a parameter reference to. An integral value is carried as an integer, so
/// a member modelled as one is not handed a fractional rendering of it.
///
/// Visible to [`super`]'s other per-type arms: a numeric member of ANY owning API's request is
/// read out of a declaration the same way, so the rule is written once
/// ([`super::s3_table_buckets`] reads a maintenance day count with it).
pub(super) fn declared_number(value: &Value) -> Option<Value> {
    match value {
        Value::Number(_) => Some(value.clone()),
        Value::String(text) => {
            let text = text.trim();
            if let Ok(whole) = text.parse::<i64>() {
                return Some(Value::Number(whole.into()));
            }
            text.parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
        }
        _ => None,
    }
}

/// The refusal for a declared property whose value cannot be sent as the member the owning
/// create models, naming the property and what the member is.
fn not_a(resource: &StoredResource, property: &str, kind: &str, value: &Value) -> Refusal {
    Refusal {
        code: SAGEMAKER_INVALID_REQUEST.to_string(),
        message: format!(
            "the {property} property of {} is a {kind}, and {value} is not one",
            resource.resource_type
        ),
    }
}

/// The refusal for a declared property no call this module makes carries, naming which
/// property it was: refusing is what keeps a resource from being reported as created with
/// less than its declaration asked for.
fn refuse_unapplied_properties(
    properties: &Value,
    resource: &StoredResource,
    published: &[&str],
) -> Result<(), Refusal> {
    let Value::Object(properties) = properties else {
        return Ok(());
    };
    for property in properties.keys() {
        if published.contains(&property.as_str()) {
            continue;
        }
        return Err(Refusal {
            code: SAGEMAKER_NOT_IMPLEMENTED.to_string(),
            message: format!(
                "this emulator does not apply the {property} property of {}",
                resource.resource_type
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod sagemaker_resource_tests {
    use super::*;

    /// A `StoredResource` of one of these types, as a deployment hands it to the arms above.
    fn declared(resource_type: &str, properties: Value) -> StoredResource {
        StoredResource {
            logical_id: "Subject".to_string(),
            resource_type: resource_type.to_string(),
            physical_resource_id: "a-name".to_string(),
            attributes: BTreeMap::new(),
            metadata: None,
            properties,
            materialised: false,
            deletion_policy: None,
            update_replace_policy: None,
        }
    }

    /// Every property each type publishes is applied, and one no call here carries is
    /// refused naming it — so a declaration is never reported created with less than it
    /// asked for.
    #[test]
    fn an_unapplied_property_is_refused() {
        // (case, the type, its published properties, a declaration of all of them, a
        // property no call carries).
        let rows: &[(&str, &str, &[&str], Value, &str)] = &[
            (
                "a model",
                SAGEMAKER_MODEL,
                MODEL_PROPERTIES,
                serde_json::json!({
                    "Containers": [],
                    "EnableNetworkIsolation": false,
                    "ExecutionRoleArn": "arn:aws:iam::000000000000:role/a-role",
                    "InferenceExecutionConfig": { "Mode": "Serial" },
                    "ModelName": "a-model",
                    "PrimaryContainer": { "Image": "000000000000.dkr.ecr.us-east-1.amazonaws.com/an-image:1" },
                    "Tags": [],
                    "VpcConfig": { "SecurityGroupIds": [], "Subnets": [] },
                }),
                "ModelPackageName",
            ),
            (
                "a notebook instance",
                SAGEMAKER_NOTEBOOK_INSTANCE,
                NOTEBOOK_INSTANCE_PROPERTIES,
                serde_json::json!({
                    "AcceleratorTypes": [],
                    "AdditionalCodeRepositories": [],
                    "DefaultCodeRepository": "a-repository",
                    "DirectInternetAccess": "Enabled",
                    "InstanceMetadataServiceConfiguration": {
                        "MinimumInstanceMetadataServiceVersion": "2"
                    },
                    "InstanceType": "ml.t3.medium",
                    "IpAddressType": "ipv4",
                    "KmsKeyId": "a-key",
                    "LifecycleConfigName": "a-config",
                    "NotebookInstanceName": "a-notebook",
                    "PlatformIdentifier": "notebook-al2-v2",
                    "RoleArn": "arn:aws:iam::000000000000:role/a-role",
                    "RootAccess": "Enabled",
                    "SecurityGroupIds": [],
                    "SubnetId": "subnet-01234567",
                    "Tags": [],
                    "VolumeSizeInGB": 5,
                }),
                "InstanceMetadataServiceConfigurationVersion",
            ),
            (
                "a lifecycle configuration",
                SAGEMAKER_NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG,
                NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_PROPERTIES,
                serde_json::json!({
                    "NotebookInstanceLifecycleConfigName": "a-config",
                    "OnCreate": [{ "Content": "ZWNobyBoaQ==" }],
                    "OnStart": [{ "Content": "ZWNobyBoaQ==" }],
                    "Tags": [],
                }),
                "OnStop",
            ),
        ];
        for (case, resource_type, published, declaration, unapplied) in rows {
            let resource = declared(resource_type, declaration.clone());
            assert!(
                refuse_unapplied_properties(declaration, &resource, published).is_ok(),
                "case {case:?}: expected every published property to be applied, got a refusal"
            );
            let extra = serde_json::json!({ *unapplied: "a value" });
            let refusal = refuse_unapplied_properties(&extra, &resource, published)
                .expect_err(&format!("case {case:?}: expected a refusal"));
            assert!(
                refusal.message.contains(unapplied) && refusal.message.contains(resource_type),
                "case {case:?}: expected the refusal to name the property and the type, got \
                 {:?}",
                refusal.message
            );
        }
    }

    /// A number a template writes as TEXT is the number its member models, and a value that
    /// is no number at all is none — so a declaration resolved from a parameter reaches
    /// SageMaker as the request its model takes.
    #[test]
    fn a_number_is_read_in_either_spelling() {
        let numbers: &[(&str, Value, Option<Value>)] = &[
            ("a JSON integer", serde_json::json!(5), Some(serde_json::json!(5))),
            ("the text of one", serde_json::json!("16384"), Some(serde_json::json!(16384))),
            ("text with spaces", serde_json::json!(" 5 "), Some(serde_json::json!(5))),
            ("a word", serde_json::json!("five"), None),
            ("a boolean", serde_json::json!(true), None),
        ];
        for (case, value, expected) in numbers {
            let actual = declared_number(value);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected declared_number {expected:?}, got {actual:?}"
            );
        }
    }

    /// The members a read reports reach the configuration under the PROPERTY names the type
    /// spells them with — including the lifecycle configuration, which the read and the type
    /// name differently — and a member the read does not carry is left out.
    #[test]
    fn a_read_is_reported_under_the_types_own_property_names() {
        let described = serde_json::json!({
            "NotebookInstanceName": "a-notebook",
            "InstanceType": "ml.t3.medium",
            "NotebookInstanceLifecycleConfigName": "a-config",
            "RoleArn": "arn:aws:iam::000000000000:role/a-role",
            "VolumeSizeInGB": 5,
            "SubnetId": Value::Null,
        });
        let reported = reported_properties(
            &described,
            &[
                ("InstanceType", "InstanceType"),
                ("LifecycleConfigName", NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG_NAME),
                ("RoleArn", "RoleArn"),
                ("SubnetId", "SubnetId"),
                ("VolumeSizeInGB", "VolumeSizeInGB"),
            ],
        );
        let expected = serde_json::json!({
            "InstanceType": "ml.t3.medium",
            "LifecycleConfigName": "a-config",
            "RoleArn": "arn:aws:iam::000000000000:role/a-role",
            "VolumeSizeInGB": 5,
        });
        assert_eq!(
            reported, expected,
            "case \"a described notebook instance\": expected {expected:?}, got {reported:?}"
        );
    }
}
