// SPDX-License-Identifier: CC0-1.0

//! `AWS::AppConfig::Application`, `AWS::AppConfig::Environment`,
//! `AWS::AppConfig::ConfigurationProfile`, `AWS::AppConfig::DeploymentStrategy`,
//! `AWS::AppConfig::ExperimentDefinition`, `AWS::AppConfig::Extension` and
//! `AWS::AppConfig::ExtensionAssociation`: the AppConfig estate a stack declares, created in
//! AWS AppConfig itself.
//!
//! This is the per-type half of provisioning for those resource types, the half
//! [`super::super::provisioner`] holds for every other type this emulator creates; it lives
//! in its own module beside [`super::logs_resources`] for the reason that module records —
//! the catalogue file is far past the length a change to this repository may touch — and is
//! reached through the same seam ([`super::Owner`]).
//!
//! ## Why the resources are really created
//!
//! AppConfig identifies an application, an environment, a configuration profile, a
//! deployment strategy, an experiment definition, an extension and an association of one by
//! an id IT mints, modelled `Id` with
//! pattern `^[a-z0-9]{4,7}$`
//! (`smithy_query(query="operation",operation="CreateApplication")` on that service's model).
//! Every later call addresses the resource by that id: `CreateHostedConfigurationVersion` and
//! `StartDeployment` take an `ApplicationId`, a `ConfigurationProfileId`, an `EnvironmentId`
//! and a `DeploymentStrategyId`, `GetExperimentDefinition` and `StartExperimentRun` take an
//! `ExperimentDefinitionIdentifier`, `GetExtension` and `CreateExtensionAssociation` take an
//! `ExtensionIdentifier`, `GetExtensionAssociation` takes an `ExtensionAssociationId`, and
//! each answers `ResourceNotFoundException` for an
//! identifier that service holds nothing under. So a stack that reported an AppConfig
//! application created while nothing created it publishes, through `Ref` and its outputs, a
//! value no AppConfig call resolves — and every follow-on call a client makes with it is
//! refused even though the stack reported success. All of these types are therefore
//! provisioned
//! here rather than left declared-only, and the id each create answers with becomes the
//! resource's physical id ([`crate::state::template::identity_is_service_assigned`] names
//! them), which is what `Ref` returns and what `Fn::GetAtt ApplicationId` /
//! `EnvironmentId` / `ConfigurationProfileId` / `Id` report.
//!
//! ## The properties
//!
//! Every property these types publish is a member of the owning create under the SAME
//! name: AppConfig's model spells its members in upper camel exactly as the resource types
//! spell their properties (`CreateConfigurationProfileRequest$LocationUri` against
//! `AWS::AppConfig::ConfigurationProfile`'s `LocationUri`, `CreateDeploymentStrategyRequest$
//! GrowthFactor` against that type's `GrowthFactor`,
//! `CreateExperimentDefinitionRequest$FlagKey` against
//! `AWS::AppConfig::ExperimentDefinition`'s `FlagKey`), so a declared property travels
//! verbatim. Three are not carried that way:
//!
//! * `Name` is the name CloudFormation decided for the resource — the one the declaration
//!   asked for, or the one the naming rules generated — so the create is made under it
//!   rather than under whatever the property document happens to hold;
//! * the identifier of the APPLICATION the resource lives in ADDRESSES the call rather than
//!   travelling in it: it is the `@httpLabel` of `CreateEnvironment`,
//!   `CreateConfigurationProfile` and `CreateExperimentDefinition`;
//! * a declared TREATMENT may state the flag value it serves INLINE — the members of that
//!   value stand beside the treatment's own `Weight` — while the create takes them nested
//!   under `TreatmentInput$FlagValue`, so they are carried there ([`treatment_as_taken`]);
//! * `Tags` is the `[{Key, Value}]` list a template writes against the `TagMap` AppConfig's
//!   creates take, so it is rendered as that map ([`appconfig_tags`]);
//! * an EXTENSION's `LatestVersionNumber` is the one member of a create here that travels in a
//!   HEADER rather than in the document — `CreateExtension` binds it
//!   `@httpHeader("Latest-Version-Number")` — so it is carried there
//!   ([`latest_version_carried`]).
//!
//! A declared property none of those calls carries is REFUSED rather than dropped
//! ([`refuse_unapplied_properties`]): a resource reported created with less than its
//! declaration asked for is the shallow success these arms exist to avoid.
//!
//! ## The tags of a resource that already exists
//!
//! Every `Tags` member AppConfig takes is on a CREATE, so the tag set a LATER deployment
//! states is reconciled onto the live resource through that service's own tagging surface
//! ([`super::appconfig_tags`]), against the ARN each type is addressed by ([`tag_arn`]) — the
//! same reconciliation every other re-tagging arm of this crate makes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::{
    applicable_tags, call_rest_json, call_rest_json_carrying, percent_encoded, Created, Readiness,
    Refusal, Removal,
};
use crate::state::provisioner::{attribute_text, tags_as_map, tags_of};
use crate::state::template::{
    APPCONFIG_APPLICATION, APPCONFIG_CONFIGURATION_PROFILE, APPCONFIG_DEPLOYMENT_STRATEGY,
    APPCONFIG_ENVIRONMENT, APPCONFIG_EXPERIMENT_DEFINITION, APPCONFIG_EXTENSION,
    APPCONFIG_EXTENSION_ASSOCIATION,
};
use crate::state::StoredResource;

/// The SigV4 signing name of the service that owns these types, which is what routes the
/// in-process call to AWS AppConfig's own handlers (that model's `sigv4Name`/
/// `endpointPrefix`, `smithy_query(query="service_info")`). It speaks `restJson1`, so every
/// call below rides [`call_rest_json`] on the URI its own operation's `@http` binding
/// declares.
const APPCONFIG_SIGNING_NAME: &str = "appconfig";

/// The error code AppConfig answers for a resource it does not hold
/// (`ResourceNotFoundException`, the modelled refusal of its reads, writes and deletes),
/// which is what says a delete has nothing left to remove and a read has nothing to report.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The code a refusal of this module's own carries for a declaration it cannot act on: the
/// same one the catalogue's arms use for a property this emulator does not apply.
const NOT_IMPLEMENTED: &str = "NotImplemented";

/// The code a refusal carries for a declaration that states none of a required property, or
/// states one as something the member cannot carry.
const MISSING_PROPERTY: &str = "InvalidRequest";

/// The code a create that answered 2xx without the identifier it assigns is reported under.
const UNIDENTIFIED_FAILURE: &str = "InternalFailure";

/// Which of the owned types one resource is.
///
/// Visible to the whole of this service's state module, because it travels with
/// [`super::Owner`]: the algorithm resolves a type's owner once and passes it back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::AppConfig::Application`.
    Application,
    /// `AWS::AppConfig::Environment`.
    Environment,
    /// `AWS::AppConfig::ConfigurationProfile`.
    ConfigurationProfile,
    /// `AWS::AppConfig::ExperimentDefinition`.
    ExperimentDefinition,
    /// `AWS::AppConfig::DeploymentStrategy`.
    DeploymentStrategy,
    /// `AWS::AppConfig::Extension`.
    Extension,
    /// `AWS::AppConfig::ExtensionAssociation`.
    ExtensionAssociation,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        APPCONFIG_APPLICATION => Some(Kind::Application),
        APPCONFIG_ENVIRONMENT => Some(Kind::Environment),
        APPCONFIG_CONFIGURATION_PROFILE => Some(Kind::ConfigurationProfile),
        APPCONFIG_DEPLOYMENT_STRATEGY => Some(Kind::DeploymentStrategy),
        APPCONFIG_EXPERIMENT_DEFINITION => Some(Kind::ExperimentDefinition),
        APPCONFIG_EXTENSION => Some(Kind::Extension),
        APPCONFIG_EXTENSION_ASSOCIATION => Some(Kind::ExtensionAssociation),
        _ => None,
    }
}

/// The property naming the application an environment and a configuration profile belong to,
/// which addresses the call rather than travelling in its body.
const APPLICATION_ID: &str = "ApplicationId";

/// The property every one of these types is created under, which carries the name
/// CloudFormation decided rather than the declaration's own text.
const NAME: &str = "Name";

/// The property carrying a resource's tags, which reaches each create as a map.
const TAGS: &str = "Tags";

/// Every property `AWS::AppConfig::Application` publishes.
const APPLICATION_PROPERTIES: &[&str] = &["Description", NAME, TAGS];

/// Every property `AWS::AppConfig::Environment` publishes.
const ENVIRONMENT_PROPERTIES: &[&str] = &[APPLICATION_ID, "Description", "Monitors", NAME, TAGS];

/// Every property `AWS::AppConfig::ConfigurationProfile` publishes.
const CONFIGURATION_PROFILE_PROPERTIES: &[&str] = &[
    APPLICATION_ID,
    "Description",
    "KmsKeyIdentifier",
    "LocationUri",
    NAME,
    "RetrievalRoleArn",
    TAGS,
    "Type",
    "Validators",
];

/// Every property `AWS::AppConfig::DeploymentStrategy` publishes.
const DEPLOYMENT_STRATEGY_PROPERTIES: &[&str] = &[
    "DeploymentDurationInMinutes",
    "Description",
    "FinalBakeTimeInMinutes",
    "GrowthFactor",
    "GrowthType",
    NAME,
    "ReplicateTo",
    TAGS,
];

/// The members of a deployment strategy AppConfig models as a NUMBER rather than as text:
/// `DeploymentDurationInMinutes` and `FinalBakeTimeInMinutes` are integers and
/// `GrowthFactor` a float (that model's `MinutesBetween0And24Hours` and `GrowthFactor`), so a
/// declaration that writes one as the text a parameter reference resolves to is sent as the
/// number it spells.
const DEPLOYMENT_STRATEGY_NUMBERS: &[&str] = &[
    "DeploymentDurationInMinutes",
    "FinalBakeTimeInMinutes",
    "GrowthFactor",
];

/// The property naming the application an experiment definition belongs to, which addresses
/// the call rather than travelling in its body: `CreateExperimentDefinition` spells that
/// member `ApplicationIdentifier`, as every call on a definition does, rather than
/// `ApplicationId`.
const APPLICATION_IDENTIFIER: &str = "ApplicationIdentifier";

/// Every property `AWS::AppConfig::ExperimentDefinition` publishes, each a member of
/// `CreateExperimentDefinition` under the same name
/// (`smithy_query(query="operation",operation="CreateExperimentDefinition")`). Two of them —
/// the control treatment and the treatments compared against it — state the flag value a
/// treatment serves in a shape of their own, which [`treatments_as_taken`] carries into the
/// one that member takes.
const EXPERIMENT_DEFINITION_PROPERTIES: &[&str] = &[
    APPLICATION_IDENTIFIER,
    "AudienceDescription",
    "AudienceRule",
    "ConfigurationProfileIdentifier",
    CONTROL,
    "EnvironmentIdentifier",
    "FlagKey",
    "Hypothesis",
    "LaunchCriteria",
    NAME,
    TAGS,
    TREATMENTS,
];

/// The members `CreateExperimentDefinition` declares required that a declaration states as
/// TEXT, so a declaration stating none of one describes no definition that could be made.
/// (The definition's own `Name` is the name CloudFormation decided, and the application is
/// what addresses the call.)
const EXPERIMENT_DEFINITION_REQUIRED_TEXT: &[&str] = &[
    "ConfigurationProfileIdentifier",
    "EnvironmentIdentifier",
    "FlagKey",
    "AudienceRule",
];

/// The members `CreateExperimentDefinition` declares required that a declaration states as a
/// STRUCTURE: the control treatment and the treatments compared against it, each carried as
/// the member of the same name ([`treatments_as_taken`] is the shape that member takes them
/// in).
const CONTROL: &str = "Control";
const TREATMENTS: &str = "Treatments";
const EXPERIMENT_DEFINITION_REQUIRED_STRUCTURES: &[&str] = &[CONTROL, TREATMENTS];

/// The members of an experiment definition `UpdateExperimentDefinition` takes, which are the
/// ones that CAN change on the definition that exists
/// (`smithy_query(query="operation",operation="UpdateExperimentDefinition")`).
const EXPERIMENT_DEFINITION_CHANGEABLE: &[&str] = &[
    "AudienceDescription",
    "AudienceRule",
    CONTROL,
    "Hypothesis",
    "LaunchCriteria",
    TREATMENTS,
];

/// The member each of those two properties carries the treatment's flag VALUE in:
/// `TreatmentInput$FlagValue`, "the feature flag value to serve to users assigned to this
/// treatment".
const FLAG_VALUE: &str = "FlagValue";

/// The members of a declared treatment that belong to that flag value rather than to the
/// treatment itself: `FlagValue`'s own members, `Enabled` (required, "whether the feature flag
/// is enabled for this treatment") and the `AttributeValues` beside it
/// (`smithy_query(query="shape",shape="FlagValue")`).
const FLAG_VALUE_MEMBERS: &[&str] = &["AttributeValues", "Enabled"];

/// The members of a declared treatment that `TreatmentInput` takes as its OWN, under the same
/// names: the traffic allocation weight and the treatment's description.
const TREATMENT_OWN_MEMBERS: &[&str] = &["Description", "Weight"];

/// The member of a treatment AppConfig models as a NUMBER rather than as text:
/// `TreatmentInput$Weight` is a float (`Weight`), so a declaration that writes it as the text a
/// parameter reference resolves to is sent as the number it spells.
const TREATMENT_NUMBERS: &[&str] = &["Weight"];

/// The property carrying the ACTIONS an extension performs at AppConfig's action points, and
/// the one carrying the PARAMETERS a resource declares: each a member of its own create under
/// the same name (`CreateExtension$Actions`, `CreateExtension$Parameters` and
/// `CreateExtensionAssociation$Parameters`), so a declared value travels verbatim.
const ACTIONS: &str = "Actions";
const PARAMETERS: &str = "Parameters";

/// The property carrying the version an extension's history must already stand at for the
/// create to add to it: `CreateExtension` binds it `@httpHeader("Latest-Version-Number")`
/// (`smithy_query(query="operation",operation="CreateExtension")`), the one member of a create
/// here that travels outside the document ([`latest_version_carried`]).
const LATEST_VERSION_NUMBER: &str = "LatestVersionNumber";

/// Every property `AWS::AppConfig::Extension` publishes, each a member of `CreateExtension`
/// under the same name.
const EXTENSION_PROPERTIES: &[&str] = &[
    ACTIONS,
    "Description",
    LATEST_VERSION_NUMBER,
    NAME,
    PARAMETERS,
    TAGS,
];

/// The properties naming what an extension association BINDS: the extension, the version of it
/// the association uses, and the AppConfig resource the extension is attached to. Each is a
/// member of `CreateExtensionAssociation` under the same name
/// (`smithy_query(query="operation",operation="CreateExtensionAssociation")`), and the first
/// and the last are the two that call declares required.
const EXTENSION_IDENTIFIER: &str = "ExtensionIdentifier";
const EXTENSION_VERSION_NUMBER: &str = "ExtensionVersionNumber";
const RESOURCE_IDENTIFIER: &str = "ResourceIdentifier";

/// Every property `AWS::AppConfig::ExtensionAssociation` publishes. The type declares no name
/// at all: an association is identified only by the id AppConfig mints for it, so no name
/// reaches its create.
const EXTENSION_ASSOCIATION_PROPERTIES: &[&str] = &[
    EXTENSION_IDENTIFIER,
    EXTENSION_VERSION_NUMBER,
    PARAMETERS,
    RESOURCE_IDENTIFIER,
    TAGS,
];

/// Create the resource one of these types declares, in AWS AppConfig itself — so a client
/// that deployed the stack can pass the stack's own `ApplicationId` output straight to
/// `CreateHostedConfigurationVersion` and read every resource back with that service's own
/// reads.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut created = match kind {
        Kind::Application => create_application(ctx, region, resource, propagated).await,
        Kind::Environment => create_environment(ctx, region, resource, propagated).await,
        Kind::ConfigurationProfile => {
            create_configuration_profile(ctx, region, resource, propagated).await
        }
        Kind::DeploymentStrategy => {
            create_deployment_strategy(ctx, region, resource, propagated).await
        }
        Kind::ExperimentDefinition => {
            create_experiment_definition(ctx, region, resource, propagated).await
        }
        Kind::Extension => create_extension(ctx, region, resource, propagated).await,
        Kind::ExtensionAssociation => {
            create_extension_association(ctx, region, resource, propagated).await
        }
    }?;
    arn_of_created(kind, region, resource, &mut created);
    Ok(created)
}

/// Report the ARN AppConfig minted for the resource a create just made, under every name the
/// type publishes its ARN by ([`crate::state::template::arn_attributes`]).
///
/// Only two of these creates ANSWER an ARN, and for the resource those answer for it is already
/// recorded ([`reported_arn`]) — that value wins here, being the one the owning service
/// reported. The other five publish no call that answers one at all, while the resource still
/// HAS an ARN in that service's own world: its tagging operations resolve a resource by the
/// `/`-separated portion built from the ids that service assigned, and refuse one they hold
/// nothing under. So the ARN reported for those is that same portion ([`appconfig_arn`]), built
/// from the id the create just answered — which is what makes `Fn::GetAtt Arn` over one of
/// these resources, and an `Fn::Sub` another declaration builds around it, carry an ARN
/// AppConfig resolves, rather than the stand-in the naming rules computed from the resource's
/// NAME, which addresses nothing that service holds.
fn arn_of_created(kind: Kind, region: &str, resource: &StoredResource, created: &mut Created) {
    if created.attributes.contains_key("Arn") {
        return;
    }
    let id = created
        .physical_resource_id
        .clone()
        .unwrap_or_else(|| resource.physical_resource_id.clone());
    let Some(arn) = appconfig_arn(
        kind,
        region,
        &id,
        &resource.properties,
        created.attributes.get(VERSION_NUMBER),
    ) else {
        return;
    };
    for (attribute, value) in crate::state::template::arn_attributes(&resource.resource_type, &arn)
    {
        created.attributes.insert(attribute, value);
    }
}

/// Create the application an `AWS::AppConfig::Application` declares.
///
/// "Ref returns the application ID", which AppConfig assigns: `CreateApplication` takes no
/// identifier — only the name — and answers the `Id` it minted, so that id is this
/// resource's physical id.
async fn create_application(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, APPLICATION_PROPERTIES)?;
    let mut request = Map::new();
    named(&mut request, resource);
    carry(&mut request, &resource.properties, &["Description"]);
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_appconfig(
        ctx,
        region,
        "POST",
        APPLICATIONS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    minted(&answered, "CreateApplication")
}

/// Create the environment an `AWS::AppConfig::Environment` declares, under the application
/// its `ApplicationId` names — so a deployment into the environment the template declared
/// really has one to address.
///
/// `Fn::GetAtt EnvironmentId` is the id AppConfig assigned, which `CreateEnvironment` answers
/// under `Id`: the create takes the application in its URI and no identifier for the
/// environment itself.
async fn create_environment(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, ENVIRONMENT_PROPERTIES)?;
    let mut request = Map::new();
    named(&mut request, resource);
    carry(&mut request, &resource.properties, &["Description", "Monitors"]);
    tagged(&mut request, &resource.properties, propagated);
    let uri = format!(
        "{}/environments",
        application_uri(&required(resource, &resource.properties, APPLICATION_ID)?)
    );
    let answered =
        call_appconfig(ctx, region, "POST", &uri, Some(&Value::Object(request))).await?;
    minted(&answered, "CreateEnvironment")
}

/// Create the configuration profile an `AWS::AppConfig::ConfigurationProfile` declares, under
/// the application its `ApplicationId` names — so a hosted configuration version of the
/// profile the template declared really has one to address.
///
/// `Fn::GetAtt ConfigurationProfileId` is the id AppConfig assigned, answered under `Id`, and
/// `Fn::GetAtt KmsKeyArn` is the ARN that service reports for the key the profile encrypts
/// with, which only the create answers.
async fn create_configuration_profile(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        resource,
        CONFIGURATION_PROFILE_PROPERTIES,
    )?;
    let mut request = Map::new();
    named(&mut request, resource);
    request.insert(
        "LocationUri".to_string(),
        Value::String(required(resource, &resource.properties, "LocationUri")?),
    );
    carry(
        &mut request,
        &resource.properties,
        &[
            "Description",
            "KmsKeyIdentifier",
            "RetrievalRoleArn",
            "Type",
            "Validators",
        ],
    );
    tagged(&mut request, &resource.properties, propagated);
    let uri = format!(
        "{}/configurationprofiles",
        application_uri(&required(resource, &resource.properties, APPLICATION_ID)?)
    );
    let answered =
        call_appconfig(ctx, region, "POST", &uri, Some(&Value::Object(request))).await?;
    let mut created = minted(&answered, "CreateConfigurationProfile")?;
    if let Some(key_arn) = answered.get("KmsKeyArn").and_then(Value::as_str) {
        created
            .attributes
            .insert("KmsKeyArn".to_string(), key_arn.to_string());
    }
    Ok(created)
}

/// Create the deployment strategy an `AWS::AppConfig::DeploymentStrategy` declares.
///
/// "Ref returns the deployment strategy ID": `CreateDeploymentStrategy` takes no identifier
/// and answers the `Id` AppConfig minted, which is also the `DeploymentStrategyId` every
/// `StartDeployment` takes.
async fn create_deployment_strategy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        resource,
        DEPLOYMENT_STRATEGY_PROPERTIES,
    )?;
    let mut request = Map::new();
    named(&mut request, resource);
    // Both are required members of the create, so a declaration stating neither describes no
    // strategy that could be made: it is refused here, naming the property, rather than sent
    // as a request the owning service would reject.
    for property in ["DeploymentDurationInMinutes", "GrowthFactor"] {
        if resource
            .properties
            .get(property)
            .is_none_or(Value::is_null)
        {
            return Err(missing(resource, property));
        }
    }
    carry(
        &mut request,
        &resource.properties,
        &["Description", "GrowthType", "ReplicateTo"],
    );
    carry_numbers(
        &mut request,
        &resource.properties,
        resource,
        DEPLOYMENT_STRATEGY_NUMBERS,
    )?;
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_appconfig(
        ctx,
        region,
        "POST",
        DEPLOYMENT_STRATEGIES_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    minted(&answered, "CreateDeploymentStrategy")
}

/// Create the experiment definition an `AWS::AppConfig::ExperimentDefinition` declares, under
/// the application its `ApplicationIdentifier` names — so a client that deployed the stack can
/// read the definition back with `GetExperimentDefinition` and start a run on it.
///
/// `CreateExperimentDefinition` takes no identifier for the definition — only its name, the
/// environment and configuration profile it runs over, the feature flag it varies and the
/// treatments it compares — and answers the `Id` AppConfig minted, so that id is this
/// resource's physical id and what `Ref` and `Fn::GetAtt Id` resolve to.
async fn create_experiment_definition(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        resource,
        EXPERIMENT_DEFINITION_PROPERTIES,
    )?;
    let mut request = Map::new();
    named(&mut request, resource);
    // Each is a required member of the create, so a declaration stating none of one describes
    // no definition that could be made: it is refused here, naming the property, rather than
    // sent as a request the owning service would reject.
    for property in EXPERIMENT_DEFINITION_REQUIRED_TEXT {
        request.insert(
            (*property).to_string(),
            Value::String(required(resource, &resource.properties, property)?),
        );
    }
    for property in EXPERIMENT_DEFINITION_REQUIRED_STRUCTURES {
        match resource.properties.get(*property) {
            Some(value) if !value.is_null() => {
                request.insert((*property).to_string(), value.clone());
            }
            _ => return Err(missing(resource, property)),
        }
    }
    treatments_as_taken(&mut request, resource)?;
    carry(
        &mut request,
        &resource.properties,
        &["AudienceDescription", "Hypothesis", "LaunchCriteria"],
    );
    tagged(&mut request, &resource.properties, propagated);
    let uri = format!(
        "{}/experimentdefinitions",
        application_uri(&required(
            resource,
            &resource.properties,
            APPLICATION_IDENTIFIER
        )?)
    );
    let answered =
        call_appconfig(ctx, region, "POST", &uri, Some(&Value::Object(request))).await?;
    minted(&answered, "CreateExperimentDefinition")
}

/// Create the extension an `AWS::AppConfig::Extension` declares — so a client that deployed
/// the stack can read it back with `GetExtension`, change it with `UpdateExtension` and
/// associate it to a resource of the estate with `CreateExtensionAssociation`.
///
/// "Ref returns the extension ID": `CreateExtension` takes the extension's `Name` and no
/// identifier for it, and answers the `Id` AppConfig minted, so that id is this resource's
/// physical id — and the `Arn` and the `VersionNumber` the create reports are the ones that
/// service built for the version it opened, which nothing here could compute.
async fn create_extension(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, resource, EXTENSION_PROPERTIES)?;
    let mut request = Map::new();
    named(&mut request, resource);
    // `Actions` is a required member of the create — an extension that performs nothing at any
    // action point is no extension — so a declaration stating none describes no extension that
    // could be made and is refused here, naming the property, rather than sent as a request the
    // owning service would reject.
    match resource.properties.get(ACTIONS) {
        Some(value) if !value.is_null() => {
            request.insert(ACTIONS.to_string(), value.clone());
        }
        _ => return Err(missing(resource, ACTIONS)),
    }
    carry(&mut request, &resource.properties, &["Description", PARAMETERS]);
    tagged(&mut request, &resource.properties, propagated);
    let carried = latest_version_carried(&resource.properties, resource)?;
    let answered = call_appconfig_carrying(
        ctx,
        region,
        "POST",
        EXTENSIONS_URI,
        Some(&Value::Object(request)),
        carried,
    )
    .await?;
    let mut created = minted(&answered, "CreateExtension")?;
    created
        .attributes
        .extend(reported_arn(&resource.resource_type, &answered, "Arn"));
    if let Some(version) = answered.get(VERSION_NUMBER).map(attribute_text) {
        created
            .attributes
            .insert(VERSION_NUMBER.to_string(), version);
    }
    Ok(created)
}

/// Create the association an `AWS::AppConfig::ExtensionAssociation` declares between one
/// extension and one resource of the estate — so the extension the template declared really
/// acts at the action points of the application, environment or configuration profile it was
/// attached to.
///
/// "Ref returns the extension association ID": `CreateExtensionAssociation` takes no identifier
/// for the association — only the extension, the resource and the parameter values the
/// extension is invoked with — and answers the `Id` AppConfig minted, which is the
/// `ExtensionAssociationId` every later call on the association takes. The `Arn`, the
/// `ExtensionArn` and the `ResourceArn` it reports are that service's own and are published as
/// this resource's attributes.
async fn create_extension_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        resource,
        EXTENSION_ASSOCIATION_PROPERTIES,
    )?;
    let mut request = Map::new();
    // Each is a required member of the create: an association names the extension it attaches
    // and the resource it attaches it to, so a declaration stating none of one describes no
    // association that could be made.
    for property in [EXTENSION_IDENTIFIER, RESOURCE_IDENTIFIER] {
        request.insert(
            property.to_string(),
            Value::String(required(resource, &resource.properties, property)?),
        );
    }
    carry(&mut request, &resource.properties, &[PARAMETERS]);
    carry_numbers(
        &mut request,
        &resource.properties,
        resource,
        &[EXTENSION_VERSION_NUMBER],
    )?;
    tagged(&mut request, &resource.properties, propagated);
    let answered = call_appconfig(
        ctx,
        region,
        "POST",
        EXTENSION_ASSOCIATIONS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let mut created = minted(&answered, "CreateExtensionAssociation")?;
    created
        .attributes
        .extend(reported_arn(&resource.resource_type, &answered, "Arn"));
    for member in ["ExtensionArn", "ResourceArn"] {
        if let Some(arn) = answered.get(member).and_then(Value::as_str) {
            created
                .attributes
                .insert(member.to_string(), arn.to_string());
        }
    }
    Ok(created)
}

/// The attribute `AWS::AppConfig::Extension` publishes for the version its create opened, which
/// is also the member `GetExtension` reports it under.
const VERSION_NUMBER: &str = "VersionNumber";

/// The ARN the owning service reported for the resource, under each of the four spellings a
/// type's return values may read one off
/// ([`crate::state::template::arn_attributes`], the one place that set is built) — so the ARN
/// a `Fn::GetAtt` resolves is the one AppConfig really built rather than a value computed from
/// the name.
///
/// Nothing is published for an answer that carried no ARN: the uniform convention's own value
/// then stands, exactly as it does for every type whose create reports none.
fn reported_arn(resource_type: &str, answered: &Value, member: &str) -> Vec<(String, String)> {
    answered
        .get(member)
        .and_then(Value::as_str)
        .map(|arn| crate::state::template::arn_attributes(resource_type, arn))
        .unwrap_or_default()
}

/// The headers an extension's create carries beside the ones the wire needs: the version its
/// history must already stand at, where the declaration states one.
///
/// `CreateExtension$LatestVersionNumber` is bound `@httpHeader("Latest-Version-Number")`, so
/// the value travels as that header — written into the document it would reach the operation
/// nowhere. It is a number, so a declaration that writes it as the text a parameter reference
/// resolves to is carried as the number it spells, and a value that is no number at all is
/// refused here naming the property.
fn latest_version_carried(
    properties: &Value,
    resource: &StoredResource,
) -> Result<Vec<(&'static str, String)>, Refusal> {
    let mut carried = Vec::new();
    let mut header = Map::new();
    carry_numbers(
        &mut header,
        properties,
        resource,
        &[LATEST_VERSION_NUMBER],
    )?;
    if let Some(number) = header.get(LATEST_VERSION_NUMBER) {
        carried.push((LATEST_VERSION_HEADER, number.to_string()));
    }
    Ok(carried)
}

/// The header `CreateExtension` binds its `LatestVersionNumber` to.
const LATEST_VERSION_HEADER: &str = "Latest-Version-Number";

/// Whether the owning service reports the created resource ready.
///
/// Nothing is asked, and nothing waits: each of these resources EXISTS from the moment its
/// create answers — an application can be given environments and profiles, a profile can take
/// a hosted configuration version, a strategy can be deployed with, an experiment definition
/// can be run, an extension can be associated to a resource of the estate — and a brand-new
/// environment is answered in the only state AppConfig reports
/// one ready for deployment in. None of these creates reports a non-terminal state for the
/// resource to settle out of: a definition nothing has run yet is answered `IDLE`, which is
/// the state `StartExperimentRun` acts on rather than one it waits out, and an extension and an
/// association each exist from the moment their create answers — the extension can be
/// associated, and an action of an associated extension runs on the next call it is bound to.
pub(super) fn ready() -> Readiness {
    Readiness::Ready
}

/// Whether the owning service has finished removing a deleted resource.
///
/// Nothing is asked: each of `DeleteApplication`, `DeleteEnvironment`,
/// `DeleteConfigurationProfile`, `DeleteDeploymentStrategy`, `DeleteExperimentDefinition`,
/// `DeleteExtension` and `DeleteExtensionAssociation`
/// takes the resource away as it answers, and AppConfig reports no state a removed one is
/// still being deleted in.
pub(super) fn removal() -> Removal {
    Removal::Gone
}

/// Apply a CHANGED declaration to the resource the stack already has, through the owning
/// service's own update call.
///
/// AppConfig publishes one per type, each addressing the resource by the id it minted and
/// taking the members that CAN change on the resource that exists — so the resource keeps its
/// identity and the declaration is applied to it. A member the declaration no longer states is
/// carried as the value the API takes to mean none ([`cleared_member`]), which is what takes a
/// description, a monitor list or a validator list away.
///
/// `Ok(None)` is a change no update call can make ([`create_only`]): such a deployment
/// reports the change as not applied rather than as a success that dropped the caller's
/// change. Those properties are the ones CloudFormation REPLACES a resource over
/// ([`crate::state::template::replacement_properties`] names them, and the name a resource is
/// created under is in that position for every type here), so a deployment that restates one
/// replaces the resource rather than reaching this arm at all.
pub(super) async fn update(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    refuse_unapplied_properties(declared, resource, properties_of(kind))?;
    for property in create_only(kind) {
        if declared.get(*property) != resource.properties.get(*property) {
            return Ok(None);
        }
    }
    // The update of each of these types is bound to the SAME URI its own read is, so the
    // resource it changes is the one a drift read reports on ([`addressed`]).
    let uri = addressed(kind, resource, false)?;
    let (changeable, numbers) = match kind {
        Kind::Application => (&["Description"][..], &[][..]),
        Kind::Environment => (&["Description", "Monitors"][..], &[][..]),
        Kind::ConfigurationProfile => (
            &[
                "Description",
                "KmsKeyIdentifier",
                "RetrievalRoleArn",
                "Validators",
            ][..],
            &[][..],
        ),
        Kind::DeploymentStrategy => (
            &["Description", "GrowthType"][..],
            DEPLOYMENT_STRATEGY_NUMBERS,
        ),
        Kind::ExperimentDefinition => (EXPERIMENT_DEFINITION_CHANGEABLE, &[][..]),
        // `UpdateExtension` takes the description, the actions and the parameters of the
        // extension that exists and no name
        // (`smithy_query(query="operation",operation="UpdateExtension")`).
        Kind::Extension => (&["Description", ACTIONS, PARAMETERS][..], &[][..]),
        // `UpdateExtensionAssociation` takes the association's parameter VALUES and nothing
        // else: what it binds is fixed when it is made.
        Kind::ExtensionAssociation => (&[PARAMETERS][..], &[][..]),
    };
    let mut request = Map::new();
    for property in changeable {
        match declared.get(*property) {
            Some(value) if !value.is_null() => {
                request.insert((*property).to_string(), value.clone());
            }
            // Stated before and no longer: the member carries the value the API takes to mean
            // none, so what the resource holds matches the declaration in force.
            _ if resource
                .properties
                .get(*property)
                .is_some_and(|held| !held.is_null()) =>
            {
                if let Some(empty) = cleared_member(kind, property) {
                    request.insert((*property).to_string(), empty);
                }
            }
            _ => {}
        }
    }
    carry_numbers(&mut request, declared, resource, numbers)?;
    // A treatment the update carries is taken in the same shape the create takes one
    // ([`treatments_as_taken`]), so a definition is changed into the state a declaration
    // describes rather than into one the call cannot carry.
    if kind == Kind::ExperimentDefinition {
        treatments_as_taken(&mut request, resource)?;
    }
    if request.is_empty() {
        // Nothing this call carries is stated differently, so the resource is already as the
        // declaration asks: it keeps its identity and no call is made about it.
        return Ok(Some(Created::attributes(BTreeMap::new())));
    }
    let answered =
        call_appconfig(ctx, region, "PATCH", &uri, Some(&Value::Object(request))).await?;
    let mut attributes = BTreeMap::new();
    if let Some(key_arn) = answered.get("KmsKeyArn").and_then(Value::as_str) {
        attributes.insert("KmsKeyArn".to_string(), key_arn.to_string());
    }
    Ok(Some(Created::attributes(attributes)))
}

/// Delete the resource a stack created.
///
/// Each delete addresses the resource by the id the create answered with, as that type's own
/// read does — an environment and a profile by their application and themselves, an
/// application, a strategy, an extension and an association by themselves. A resource the
/// owning service no longer holds is
/// already in the state the delete asks for, judged on the CODE and never on a message —
/// which is also what makes deleting an environment or a profile whose APPLICATION has
/// already gone a completed deletion rather than a failure.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    // `DeleteDeploymentStrategy` binds a URI of its own, so the delete is addressed as that
    // operation binds it rather than as the read is.
    let uri = addressed(kind, resource, true)?;
    match call_appconfig(ctx, region, "DELETE", &uri, None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as the owning service reports it, for drift detection: that
/// resource's own read, under this type's property names ([`reported_properties`]).
///
/// `None` is a resource the owning service no longer holds, which is a deleted one.
pub(super) async fn actual_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let uri = addressed(kind, resource, false)?;
    let answered = match call_appconfig(ctx, region, "GET", &uri, None).await {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let mut held = Map::new();
    for property in reported_properties(kind) {
        if let Some(value) = answered.get(*property) {
            held.insert((*property).to_string(), value.clone());
        }
    }
    Ok(Some(Value::Object(held)))
}

/// Bring the tags of the resource the stack already has to the set this deployment gives it.
///
/// Every `Tags` member AppConfig takes is on a CREATE, and none of the update calls above
/// carries a tag at all, so the set a resource is to end up carrying is reconciled through that
/// service's own `TagResource` and `UntagResource` ([`super::appconfig_tags`]) — which is also
/// what tags a resource this deployment ADOPTED, nothing having created it under this stack.
/// The call is idempotent: a resource whose tags already agree has nothing asked about it.
///
/// A resource whose tags that service's tagging calls address by no ARN has none reconciled
/// ([`tag_arn`]).
pub(super) async fn retag(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
    applied_before: &BTreeSet<String>,
) -> Result<(), Refusal> {
    let Some(resource_arn) = tag_arn(kind, region, resource) else {
        return Ok(());
    };
    super::appconfig_tags::reconcile(
        ctx,
        region,
        &resource_arn,
        declared,
        propagated,
        applied_before,
    )
    .await
}

/// The ARN AppConfig's own tagging calls address the resource by, for the resource a stack
/// RECORD describes ([`appconfig_arn`]).
fn tag_arn(kind: Kind, region: &str, resource: &StoredResource) -> Option<String> {
    appconfig_arn(
        kind,
        region,
        &resource.physical_resource_id,
        &resource.properties,
        resource.attributes.get(VERSION_NUMBER),
    )
}

/// The ARN AppConfig minted for the resource: that service's own ARN for it, built from the
/// identifiers it assigned.
///
/// An AppConfig ARN's resource portion is the `/`-separated type and id pairs rooted at the
/// owning application (`application/<id>`, `application/<id>/environment/<id>`,
/// `application/<id>/configurationprofile/<id>`) or, for a resource that has no owning
/// application, at the resource type itself (`deploymentstrategy/<id>`,
/// `extension/<id>/<version>`, `extensionassociation/<id>`) — the ARNs `CreateExtension` and
/// `CreateExtensionAssociation` answer with being of exactly that form. `properties` is the
/// resource's own declaration, which names the application a child belongs to, and `version`
/// the version number an extension's create answered.
///
/// It is what the resource's ARN attributes report once the create has answered
/// ([`arn_of_created`]) and what its tags are reconciled against ([`retag`]).
///
/// `None` for an EXPERIMENT DEFINITION: the ARNs AppConfig's tagging operations resolve name
/// the resources above and a definition is not one of them, so the tags of one are the ones its
/// own create wrote. `None` too for an extension whose create reported no version number, there
/// being no version for its ARN to name.
fn appconfig_arn(
    kind: Kind,
    region: &str,
    id: &str,
    properties: &Value,
    version: Option<&String>,
) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    let portion = match kind {
        Kind::Application => format!("application/{id}"),
        Kind::Environment => format!(
            "application/{}/environment/{id}",
            stated(properties, APPLICATION_ID)?
        ),
        Kind::ConfigurationProfile => format!(
            "application/{}/configurationprofile/{id}",
            stated(properties, APPLICATION_ID)?
        ),
        Kind::DeploymentStrategy => format!("deploymentstrategy/{id}"),
        Kind::Extension => format!("extension/{id}/{}", version?),
        Kind::ExtensionAssociation => format!("extensionassociation/{id}"),
        Kind::ExperimentDefinition => return None,
    };
    Some(::emulator_server::emulator_arn(
        APPCONFIG_ARN_NAMESPACE,
        region,
        &portion,
    ))
}

/// The ARN namespace AWS AppConfig mints its resources under, which is that model's own
/// `awsService.arnNamespace` and its signing name alike.
const APPCONFIG_ARN_NAMESPACE: &str = APPCONFIG_SIGNING_NAME;

/// The collection every application of the account lives in, which `CreateApplication` is
/// bound to.
const APPLICATIONS_URI: &str = "/applications";

/// The collection every deployment strategy of the account lives in, which
/// `CreateDeploymentStrategy` is bound to.
const DEPLOYMENT_STRATEGIES_URI: &str = "/deploymentstrategies";

/// The collection every extension of the account lives in, which `CreateExtension` is bound
/// to, and the collection its associations live in, which `CreateExtensionAssociation` is
/// bound to. Each type's read, update and delete address ONE resource of that collection by
/// the `@httpLabel` it binds (`/extensions/{ExtensionIdentifier}`,
/// `/extensionassociations/{ExtensionAssociationId}`).
const EXTENSIONS_URI: &str = "/extensions";
const EXTENSION_ASSOCIATIONS_URI: &str = "/extensionassociations";

/// The URI that addresses ONE application: the `@httpLabel` every call on it binds.
fn application_uri(application_id: &str) -> String {
    format!("{APPLICATIONS_URI}/{}", percent_encoded(application_id))
}

/// The URI that addresses ONE deployment strategy for a READ or an UPDATE
/// (`GetDeploymentStrategy`, `UpdateDeploymentStrategy`: `/deploymentstrategies/{Id}`).
fn deployment_strategy_uri(strategy_id: &str) -> String {
    format!(
        "{DEPLOYMENT_STRATEGIES_URI}/{}",
        percent_encoded(strategy_id)
    )
}

/// The URI `DeleteDeploymentStrategy` is bound to, which is NOT the one its read and its
/// update are: that operation's `@http` URI is `/deployementstrategies/{DeploymentStrategyId}`
/// in AppConfig's own model, so a delete written on the collection above addresses nothing.
const DELETE_DEPLOYMENT_STRATEGY_URI: &str = "/deployementstrategies";

/// The `DeleteType` a deleted experiment definition is removed under: `DeleteExperimentDefinition`
/// offers `ARCHIVE | DESTROY` and takes it as the `delete_type` query parameter
/// (`smithy_query(query="operation",operation="DeleteExperimentDefinition")`), and only the
/// second one removes the definition. A stack's deletion has to remove what its creation
/// made: an archived definition is still a definition AppConfig holds — its read answers it,
/// its name is still taken, and the delete of the application it lives in is still refused
/// for it — so a resource deleted that way is one the stack did not take away.
const DESTROY_DELETE_TYPE: &str = "delete_type=DESTROY";

/// The URI that addresses ONE resource of `kind`, for the calls that read, change or delete
/// it — the one place each type's addressing is written, so a delete and a drift read cannot
/// come to address different resources.
///
/// `for_delete` is the one difference between them: `DeleteDeploymentStrategy` binds a URI of
/// its own ([`DELETE_DEPLOYMENT_STRATEGY_URI`]), and a definition's delete asks for the
/// deletion that REMOVES it ([`DESTROY_DELETE_TYPE`]).
fn addressed(kind: Kind, resource: &StoredResource, for_delete: bool) -> Result<String, Refusal> {
    let id = &resource.physical_resource_id;
    let uri = match kind {
        Kind::Application => application_uri(id),
        Kind::Environment => format!(
            "{}/environments/{}",
            application_uri(&required(resource, &resource.properties, APPLICATION_ID)?),
            percent_encoded(id)
        ),
        Kind::ConfigurationProfile => format!(
            "{}/configurationprofiles/{}",
            application_uri(&required(resource, &resource.properties, APPLICATION_ID)?),
            percent_encoded(id)
        ),
        Kind::DeploymentStrategy if for_delete => {
            format!(
                "{DELETE_DEPLOYMENT_STRATEGY_URI}/{}",
                percent_encoded(id)
            )
        }
        Kind::DeploymentStrategy => deployment_strategy_uri(id),
        // `GetExperimentDefinition`, `UpdateExperimentDefinition` and
        // `DeleteExperimentDefinition` are all bound to
        // `/applications/{ApplicationIdentifier}/experimentdefinitions/{ExperimentDefinitionIdentifier}`,
        // so one URI addresses the definition for every call made on it.
        Kind::ExperimentDefinition => format!(
            "{}/experimentdefinitions/{}{}",
            application_uri(&required(
                resource,
                &resource.properties,
                APPLICATION_IDENTIFIER
            )?),
            percent_encoded(id),
            if for_delete {
                format!("?{DESTROY_DELETE_TYPE}")
            } else {
                String::new()
            }
        ),
        // `GetExtension`, `UpdateExtension` and `DeleteExtension` are all bound to
        // `/extensions/{ExtensionIdentifier}`, and the association's three calls to
        // `/extensionassociations/{ExtensionAssociationId}`, so one URI addresses each resource
        // for every call made on it. (A delete of either takes no version: `DeleteExtension`'s
        // optional `version` query parameter removes ONE version of an extension, and a stack's
        // deletion has to remove the whole extension its creation made.)
        Kind::Extension => format!("{EXTENSIONS_URI}/{}", percent_encoded(id)),
        Kind::ExtensionAssociation => {
            format!("{EXTENSION_ASSOCIATIONS_URI}/{}", percent_encoded(id))
        }
    };
    Ok(uri)
}

/// Every property the type of `kind` publishes, for the one check that refuses a declared
/// property no call this module makes carries.
fn properties_of(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Application => APPLICATION_PROPERTIES,
        Kind::Environment => ENVIRONMENT_PROPERTIES,
        Kind::ConfigurationProfile => CONFIGURATION_PROFILE_PROPERTIES,
        Kind::DeploymentStrategy => DEPLOYMENT_STRATEGY_PROPERTIES,
        Kind::ExperimentDefinition => EXPERIMENT_DEFINITION_PROPERTIES,
        Kind::Extension => EXTENSION_PROPERTIES,
        Kind::ExtensionAssociation => EXTENSION_ASSOCIATION_PROPERTIES,
    }
}

/// The properties of `kind` no update call carries, so a declaration restating one asks for a
/// resource this arm cannot produce.
///
/// Each is a member of the type's create and of none of its update: AppConfig identifies an
/// environment and a profile by the application they belong to, fixes where a profile reads
/// its configuration from (`CreateConfigurationProfile`'s `LocationUri` and `Type`, neither a
/// member of `UpdateConfigurationProfile`) and fixes where a strategy replicates to
/// (`ReplicateTo`, no member of `UpdateDeploymentStrategy`). The NAME a resource is created
/// under is in that position for every type here, as it is for every type whose name
/// CloudFormation treats as create-only
/// ([`crate::state::template::replacing_properties`] is the one reading of that).
fn create_only(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Application => &[NAME],
        Kind::Environment => &[APPLICATION_ID, NAME],
        Kind::ConfigurationProfile => &[APPLICATION_ID, "LocationUri", NAME, "Type"],
        Kind::DeploymentStrategy => &[NAME, "ReplicateTo"],
        // An experiment definition is scoped to the application, the environment and the
        // profile its identifiers name and varies the one flag its `FlagKey` names: each is a
        // member of `CreateExperimentDefinition` and of no member of
        // `UpdateExperimentDefinition`.
        Kind::ExperimentDefinition => &[
            APPLICATION_IDENTIFIER,
            "ConfigurationProfileIdentifier",
            "EnvironmentIdentifier",
            "FlagKey",
            NAME,
        ],
        // An extension was created against the version its history stood at, which is the
        // optimistic lock `CreateExtension` takes and no member of `UpdateExtension`.
        Kind::Extension => &[LATEST_VERSION_NUMBER, NAME],
        // An association binds ONE version of ONE extension to ONE resource:
        // `UpdateExtensionAssociation` takes the association's parameter values and none of
        // those three.
        Kind::ExtensionAssociation => &[
            EXTENSION_IDENTIFIER,
            EXTENSION_VERSION_NUMBER,
            RESOURCE_IDENTIFIER,
        ],
    }
}

/// The members of a resource's own read that are COMPARED against its declaration, each named
/// identically on both sides. A member that is part of the resource's identity — the ids the
/// read answers — is left out: it is not something a declaration states.
fn reported_properties(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Application => &[NAME, "Description"],
        Kind::Environment => &[NAME, "Description", "Monitors"],
        Kind::ConfigurationProfile => &[
            NAME,
            "Description",
            "LocationUri",
            "RetrievalRoleArn",
            "Type",
            "KmsKeyIdentifier",
            "Validators",
        ],
        Kind::DeploymentStrategy => &[
            NAME,
            "Description",
            "DeploymentDurationInMinutes",
            "FinalBakeTimeInMinutes",
            "GrowthFactor",
            "GrowthType",
            "ReplicateTo",
        ],
        // An experiment definition's `Treatments` and `Control` are left out: the read
        // answers each as a `Treatment`, which carries the `Key` AppConfig minted for it,
        // while a declaration states a `TreatmentInput`, which has no key at all — so the two
        // are not the same document and comparing them would report drift on every definition.
        Kind::ExperimentDefinition => &[
            NAME,
            "FlagKey",
            "AudienceRule",
            "AudienceDescription",
            "Hypothesis",
            "LaunchCriteria",
        ],
        // `GetExtension` reports the extension's name, description, actions and parameters,
        // each of which a declaration states under that same name.
        Kind::Extension => &[NAME, "Description", ACTIONS, PARAMETERS],
        // `GetExtensionAssociation` reports the association's parameter values and the version
        // of the extension it uses under the names a declaration states them; what it binds it
        // reports as the ARNs that service built (`ExtensionArn`, `ResourceArn`), which are not
        // what a declaration states, so neither is compared.
        Kind::ExtensionAssociation => &[PARAMETERS, EXTENSION_VERSION_NUMBER],
    }
}

/// What a member carries for a declaration that no longer states its property: the value the
/// owning API takes to mean NONE.
///
/// A description and a KMS key identifier are cleared with the empty string — `Description` is
/// `@length(min: 0, …)` and `UpdateConfigurationProfile$KmsKeyIdentifier` targets
/// `KmsKeyIdentifierOrEmpty`, which that minimum is there for — and a monitor or validator
/// list with the empty list. An experiment definition's three free-text members target that
/// same `Description`, so each is cleared the same way. A member with no such value is left
/// out rather than sent, since omitting it is what leaves the resource as it is.
///
/// `Parameters` is the one property whose empty value depends on the TYPE: an association's
/// parameter values target `ParameterValueMap`, `@length(min: 0, max: 10)`, so the empty map
/// takes them away, while an extension's own `Parameters` target `ParameterMap`,
/// `@length(min: 1, max: 10)` — a map the owning service would refuse — so an extension's
/// parameters are left as they are rather than cleared with a value that call cannot carry.
fn cleared_member(kind: Kind, property: &str) -> Option<Value> {
    match property {
        "Description" | "KmsKeyIdentifier" | "AudienceDescription" | "Hypothesis"
        | "LaunchCriteria" => Some(Value::String(String::new())),
        "Monitors" | "Validators" => Some(Value::Array(Vec::new())),
        PARAMETERS if kind == Kind::ExtensionAssociation => Some(Value::Object(Map::new())),
        _ => None,
    }
}

/// Put the name CloudFormation decided for the resource on the request, which is the name the
/// create is made under.
fn named(request: &mut Map<String, Value>, resource: &StoredResource) {
    request.insert(
        NAME.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
}

/// Copy the declared properties `carried` onto the request under the member names the owning
/// create spells them with — the SAME names, since AppConfig's model spells every one of them
/// exactly as the resource type spells its property. A property the declaration does not
/// state is left out rather than sent empty, so that service's own validation judges the
/// request it would judge for a client's own call.
fn carry(request: &mut Map<String, Value>, properties: &Value, carried: &[&str]) {
    for property in carried {
        match properties.get(*property) {
            Some(Value::Null) | None => {}
            Some(value) => {
                request.insert((*property).to_string(), value.clone());
            }
        }
    }
}

/// [`carry`] for the members AppConfig models as a NUMBER: a declaration that writes one as
/// the text a parameter reference resolves to is sent as the number it spells, and a value
/// that is no number at all is refused here — naming the property — rather than sent as a
/// request that member cannot carry.
fn carry_numbers(
    request: &mut Map<String, Value>,
    properties: &Value,
    resource: &StoredResource,
    members: &[&str],
) -> Result<(), Refusal> {
    for property in members {
        match properties.get(*property) {
            Some(Value::Null) | None => {}
            Some(value) => {
                let number = declared_number(value).ok_or_else(|| Refusal {
                    code: MISSING_PROPERTY.to_string(),
                    message: format!(
                        "the {property} property of {} is a number, and {value} is not one",
                        resource.resource_type
                    ),
                })?;
                request.insert((*property).to_string(), number);
            }
        }
    }
    Ok(())
}

/// A declared number in either spelling a template gives one: JSON's own, or the text a
/// template spells one as. An integral value is carried as an integer, so a member modelled as
/// one is not handed a fractional rendering of it.
fn declared_number(value: &Value) -> Option<Value> {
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

/// Each declared TREATMENT of the request, as `CreateExperimentDefinition` and
/// `UpdateExperimentDefinition` take one.
///
/// A declaration states a treatment's flag VALUE inline — the members of that value stand
/// beside the treatment's own `Weight` — while `TreatmentInput` takes them nested under
/// [`FLAG_VALUE`], so each one is carried there and the treatment's own members are carried as
/// they stand. `Weight` travels as the number it spells in either spelling a template gives
/// one ([`carry_numbers`]).
///
/// A member of a declared treatment neither position carries is REFUSED rather than dropped,
/// for the reason [`refuse_unapplied_properties`] refuses a property: a definition reported
/// created with less than its declaration asked for is a shallow success. `Treatments` that is
/// no list, and a treatment that is no object, describe no treatment at all and are refused
/// the same way.
fn treatments_as_taken(
    request: &mut Map<String, Value>,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    if let Some(control) = request.get(CONTROL).cloned() {
        let taken = treatment_as_taken(&control, resource, CONTROL)?;
        request.insert(CONTROL.to_string(), taken);
    }
    if let Some(declared) = request.get(TREATMENTS).cloned() {
        let Value::Array(declared) = declared else {
            return Err(malformed(resource, TREATMENTS));
        };
        let mut taken = Vec::with_capacity(declared.len());
        for treatment in &declared {
            taken.push(treatment_as_taken(treatment, resource, TREATMENTS)?);
        }
        request.insert(TREATMENTS.to_string(), Value::Array(taken));
    }
    Ok(())
}

/// One declared treatment as `TreatmentInput` takes it ([`treatments_as_taken`]).
///
/// A declaration that states the flag value as the member it travels in — the spelling
/// `TreatmentInput` itself has — states those members in the position they are carried in
/// already, so such a document is carried through rather than refused: both spellings describe
/// the same treatment.
fn treatment_as_taken(
    declared: &Value,
    resource: &StoredResource,
    property: &str,
) -> Result<Value, Refusal> {
    let Value::Object(declared_members) = declared else {
        return Err(malformed(resource, property));
    };
    let mut taken = Map::new();
    let mut flag_value = Map::new();
    for (member, value) in declared_members {
        if value.is_null() {
            continue;
        }
        if member == FLAG_VALUE {
            let Value::Object(stated) = value else {
                return Err(malformed(resource, property));
            };
            for (inner, value) in stated {
                if !FLAG_VALUE_MEMBERS.contains(&inner.as_str()) {
                    return Err(unapplied_treatment_member(resource, property, inner));
                }
                flag_value.insert(inner.clone(), value.clone());
            }
        } else if FLAG_VALUE_MEMBERS.contains(&member.as_str()) {
            flag_value.insert(member.clone(), value.clone());
        } else if TREATMENT_OWN_MEMBERS.contains(&member.as_str()) {
            taken.insert(member.clone(), value.clone());
        } else {
            return Err(unapplied_treatment_member(resource, property, member));
        }
    }
    carry_numbers(&mut taken, declared, resource, TREATMENT_NUMBERS)?;
    if !flag_value.is_empty() {
        taken.insert(FLAG_VALUE.to_string(), Value::Object(flag_value));
    }
    Ok(Value::Object(taken))
}

/// The refusal for a member of a declared treatment neither position carries, naming it — the
/// one-level-down reading of [`refuse_unapplied_properties`]'s rule.
fn unapplied_treatment_member(
    resource: &StoredResource,
    property: &str,
    member: &str,
) -> Refusal {
    Refusal {
        code: NOT_IMPLEMENTED.to_string(),
        message: format!(
            "this emulator does not apply the {member} member of the {property} property of {}",
            resource.resource_type
        ),
    }
}

/// The refusal for a declared property whose VALUE is not the shape the type states for it, so
/// nothing could be built from it.
fn malformed(resource: &StoredResource, property: &str) -> Refusal {
    Refusal {
        code: MISSING_PROPERTY.to_string(),
        message: format!(
            "the {property} property of {} does not describe a treatment",
            resource.resource_type
        ),
    }
}

/// Put the tags CloudFormation gives the resource on the request, as the `TagMap` each of
/// these creates takes.
///
/// The resource carries the tags its declaration asks for plus the ones CloudFormation gives
/// it, less the keys in AWS's reserved namespace: AppConfig refuses such a key on every call
/// that takes a caller's tag set, and the three tags CloudFormation records of its own accord
/// have no public call to set them through — so they are left off rather than sent to be
/// refused, since a deployment must not fail over tags CloudFormation adds
/// ([`applicable_tags`], the one place that rule is written).
fn tagged(request: &mut Map<String, Value>, properties: &Value, propagated: &[(String, String)]) {
    let tags = appconfig_tags(properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS.to_string(), Value::Object(tags));
    }
}

/// Those of the tags CloudFormation gives one of these resources that AppConfig's own creates
/// will TAKE, as the map they take them in.
fn appconfig_tags(properties: &Value, propagated: &[(String, String)]) -> Map<String, Value> {
    tags_as_map(&tags_of(properties, &applicable_tags(propagated)))
}

/// What a create answered: the identifier AppConfig minted for the resource, as the physical
/// id that replaces the name CloudFormation computed.
///
/// A create that answered 2xx WITHOUT an `Id` identifies no resource, so the resource is
/// reported as failed rather than recorded under an id nothing answers to.
fn minted(answered: &Value, operation: &str) -> Result<Created, Refusal> {
    let id = answered
        .get("Id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!("AppConfig answered {operation} without an Id"),
        })?;
    Ok(Created {
        physical_resource_id: Some(id.to_string()),
        attributes: BTreeMap::new(),
    })
}

/// One property a call cannot be addressed without, as the text it carries, or the refusal for
/// a declaration that states none.
fn required(
    resource: &StoredResource,
    properties: &Value,
    property: &str,
) -> Result<String, Refusal> {
    stated(properties, property).ok_or_else(|| missing(resource, property))
}

/// One property the declaration STATES, as the text the member it travels in carries; `None`
/// for a property the declaration leaves out, which is left off the request rather than sent
/// empty — so AppConfig's own validation judges the request it would judge for a client's own
/// call.
fn stated(properties: &Value, property: &str) -> Option<String> {
    properties
        .get(property)
        .filter(|value| !value.is_null())
        .map(attribute_text)
        .filter(|value| !value.is_empty())
}

/// The refusal for a declaration that states none of a property its type requires.
fn missing(resource: &StoredResource, property: &str) -> Refusal {
    Refusal {
        code: MISSING_PROPERTY.to_string(),
        message: format!("{} requires the {property} property", resource.resource_type),
    }
}

/// The refusal for a declared property no call this module makes carries, naming which
/// property it was: refusing is what keeps a resource from being reported as created — or as
/// updated — with less than its declaration asked for. `properties` is the document the
/// deployment DECLARES, which on an update is not the one the record carries.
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
            code: NOT_IMPLEMENTED.to_string(),
            message: format!(
                "this emulator does not apply the {property} property of {}",
                resource.resource_type
            ),
        });
    }
    Ok(())
}

/// Call one AWS AppConfig operation on the `restJson1` wire its model declares, on the URI
/// that operation's own `@http` binding states.
async fn call_appconfig(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json(ctx, APPCONFIG_SIGNING_NAME, region, method, uri, body).await
}

/// [`call_appconfig`] for the one operation here with a member bound to a HEADER rather than
/// into its document ([`latest_version_carried`]).
async fn call_appconfig_carrying(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
    carried: Vec<(&'static str, String)>,
) -> Result<Value, Refusal> {
    call_rest_json_carrying(
        ctx,
        APPCONFIG_SIGNING_NAME,
        region,
        method,
        uri,
        body,
        carried,
    )
    .await
}

#[cfg(test)]
mod tests {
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

    /// The type names this module owns are exactly the ones it claims, and nothing else:
    /// a near miss of one is another type's, which this module must not answer for.
    #[test]
    fn the_owned_types_are_the_appconfig_types_this_module_creates() {
        let cases: &[(&str, Option<Kind>)] = &[
            (APPCONFIG_APPLICATION, Some(Kind::Application)),
            (APPCONFIG_ENVIRONMENT, Some(Kind::Environment)),
            (
                APPCONFIG_CONFIGURATION_PROFILE,
                Some(Kind::ConfigurationProfile),
            ),
            (
                APPCONFIG_DEPLOYMENT_STRATEGY,
                Some(Kind::DeploymentStrategy),
            ),
            (
                APPCONFIG_EXPERIMENT_DEFINITION,
                Some(Kind::ExperimentDefinition),
            ),
            (APPCONFIG_EXTENSION, Some(Kind::Extension)),
            (
                APPCONFIG_EXTENSION_ASSOCIATION,
                Some(Kind::ExtensionAssociation),
            ),
            ("AWS::AppConfig::HostedConfigurationVersion", None),
            ("AWS::AppConfig::Deployment", None),
            ("AWS::AppConfig::Extensions", None),
            ("AWS::AppConfig::ExperimentDefinitions", None),
            ("AWS::SQS::Queue", None),
            ("", None),
        ];
        for (resource_type, expected) in cases {
            let actual = kind_of(resource_type);
            assert_eq!(
                actual, *expected,
                "case {resource_type:?}: expected kind_of {expected:?}, got {actual:?}"
            );
        }
    }

    /// Each type's delete and drift read address the resource exactly as its own operation's
    /// `@http` binding does — including `DeleteDeploymentStrategy`, whose URI segment is NOT
    /// the one its read binds.
    #[test]
    fn a_resource_is_addressed_as_its_own_operation_binds_it() {
        let cases: &[(&str, Kind, Value, bool, &str)] = &[
            (
                "an application",
                Kind::Application,
                serde_json::json!({}),
                false,
                "/applications/a-name",
            ),
            (
                "an environment",
                Kind::Environment,
                serde_json::json!({ "ApplicationId": "abc1234" }),
                false,
                "/applications/abc1234/environments/a-name",
            ),
            (
                "a configuration profile",
                Kind::ConfigurationProfile,
                serde_json::json!({ "ApplicationId": "abc1234" }),
                false,
                "/applications/abc1234/configurationprofiles/a-name",
            ),
            (
                "a deployment strategy read",
                Kind::DeploymentStrategy,
                serde_json::json!({}),
                false,
                "/deploymentstrategies/a-name",
            ),
            (
                "a deployment strategy delete",
                Kind::DeploymentStrategy,
                serde_json::json!({}),
                true,
                "/deployementstrategies/a-name",
            ),
            (
                "an experiment definition",
                Kind::ExperimentDefinition,
                serde_json::json!({ "ApplicationIdentifier": "abc1234" }),
                false,
                "/applications/abc1234/experimentdefinitions/a-name",
            ),
            (
                "an experiment definition delete",
                Kind::ExperimentDefinition,
                serde_json::json!({ "ApplicationIdentifier": "abc1234" }),
                true,
                "/applications/abc1234/experimentdefinitions/a-name?delete_type=DESTROY",
            ),
            (
                "an extension",
                Kind::Extension,
                serde_json::json!({}),
                false,
                "/extensions/a-name",
            ),
            (
                "an extension delete, which takes no version",
                Kind::Extension,
                serde_json::json!({}),
                true,
                "/extensions/a-name",
            ),
            (
                "an extension association",
                Kind::ExtensionAssociation,
                serde_json::json!({}),
                false,
                "/extensionassociations/a-name",
            ),
        ];
        for (case, kind, properties, for_delete, expected) in cases {
            let resource = declared(APPCONFIG_APPLICATION, properties.clone());
            let actual = addressed(*kind, &resource, *for_delete)
                .unwrap_or_else(|refusal| panic!("case {case:?}: expected a URI, got {refusal}"));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected the URI {expected:?}, got {actual:?}"
            );
        }
    }

    /// A child whose declaration names no application describes no resource that could be
    /// created, so it is refused here naming that property rather than sent as a request the
    /// owning service would reject.
    #[test]
    fn a_child_without_an_application_is_refused() {
        for (case, kind, resource_type, property) in [
            (
                "an environment",
                Kind::Environment,
                APPCONFIG_ENVIRONMENT,
                APPLICATION_ID,
            ),
            (
                "a configuration profile",
                Kind::ConfigurationProfile,
                APPCONFIG_CONFIGURATION_PROFILE,
                APPLICATION_ID,
            ),
            (
                "an experiment definition",
                Kind::ExperimentDefinition,
                APPCONFIG_EXPERIMENT_DEFINITION,
                APPLICATION_IDENTIFIER,
            ),
        ] {
            let resource = declared(resource_type, serde_json::json!({ "Name": "a-name" }));
            let refusal = addressed(kind, &resource, false)
                .expect_err(&format!("case {case:?}: expected a refusal"));
            assert!(
                refusal.message.contains(property) && refusal.message.contains(resource_type),
                "case {case:?}: expected the refusal to name the property and the type, got \
                 {:?}",
                refusal.message
            );
        }
    }

    /// A number a template writes as text is the same number as one written as JSON's own, an
    /// integral value stays an integer, and a value that is no number at all is none.
    #[test]
    fn a_number_is_read_in_either_spelling() {
        let cases: &[(&str, Value, Option<Value>)] = &[
            (
                "a JSON integer",
                serde_json::json!(100),
                Some(serde_json::json!(100)),
            ),
            (
                "the text of one",
                serde_json::json!("100"),
                Some(serde_json::json!(100)),
            ),
            (
                "text with spaces",
                serde_json::json!(" 0 "),
                Some(serde_json::json!(0)),
            ),
            (
                "a fractional growth factor",
                serde_json::json!("12.5"),
                Some(serde_json::json!(12.5)),
            ),
            ("a word", serde_json::json!("linear"), None),
            ("a boolean", serde_json::json!(true), None),
        ];
        for (case, value, expected) in cases {
            let actual = declared_number(value);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected declared_number {expected:?}, got {actual:?}"
            );
        }
    }

    /// A property no call this module makes carries is refused, naming it, so nothing is
    /// reported created with less than the declaration asked for — and every property each
    /// type publishes is accepted.
    #[test]
    fn an_unapplied_property_is_refused() {
        let resource = declared(APPCONFIG_CONFIGURATION_PROFILE, Value::Null);
        let published = serde_json::json!({
            "ApplicationId": "abc1234",
            "Name": "a-profile",
            "Description": "the profile",
            "LocationUri": "hosted",
            "RetrievalRoleArn": "arn:aws:iam::000000000000:role/a-role",
            "Type": "AWS.Freeform",
            "KmsKeyIdentifier": "a-key",
            "Validators": [],
            "Tags": []
        });
        assert!(
            refuse_unapplied_properties(&published, &resource, CONFIGURATION_PROFILE_PROPERTIES)
                .is_ok(),
            "case \"every published property\": expected it to be applied, got a refusal"
        );
        let unknown = serde_json::json!({ "Name": "a-profile", "DeletionProtectionCheck": "APPLY" });
        let refusal =
            refuse_unapplied_properties(&unknown, &resource, CONFIGURATION_PROFILE_PROPERTIES)
                .expect_err("case \"a property no call carries\": expected a refusal");
        assert!(
            refusal.message.contains("DeletionProtectionCheck"),
            "case \"a property no call carries\": expected the refusal to name it, got {:?}",
            refusal.message
        );
    }

    /// Every property an experiment definition publishes is a member
    /// `CreateExperimentDefinition` carries, so a declaration stating all of them is applied
    /// whole — and one stating a property no call of this module carries is refused naming it.
    #[test]
    fn an_experiment_definitions_published_properties_are_applied() {
        let resource = declared(APPCONFIG_EXPERIMENT_DEFINITION, Value::Null);
        let published = serde_json::json!({
            "ApplicationIdentifier": "abc1234",
            "Name": "an-experiment",
            "ConfigurationProfileIdentifier": "def5678",
            "EnvironmentIdentifier": "ghi9012",
            "FlagKey": "checkoutflag",
            "AudienceRule": "true",
            "AudienceDescription": "everyone",
            "Hypothesis": "the flag lifts checkout",
            "LaunchCriteria": "a lift of one point",
            "Control": { "Weight": 50, "FlagValue": { "Enabled": false } },
            "Treatments": [{ "Weight": 50, "FlagValue": { "Enabled": true } }],
            "Tags": []
        });
        assert!(
            refuse_unapplied_properties(&published, &resource, EXPERIMENT_DEFINITION_PROPERTIES)
                .is_ok(),
            "case \"every published property\": expected it to be applied, got a refusal"
        );
        let unknown = serde_json::json!({ "Name": "an-experiment", "RunLimit": 3 });
        let refusal =
            refuse_unapplied_properties(&unknown, &resource, EXPERIMENT_DEFINITION_PROPERTIES)
                .expect_err("case \"a property no call carries\": expected a refusal");
        assert!(
            refusal.message.contains("RunLimit"),
            "case \"a property no call carries\": expected the refusal to name it, got {:?}",
            refusal.message
        );
    }

    /// A declared treatment is carried as `TreatmentInput` takes one: the treatment's own
    /// members as its own, the members of the flag value it serves nested under `FlagValue`
    /// whether the declaration states them inline or in that member already, and the weight as
    /// the number it spells in either spelling a template gives one. A member no position
    /// carries is refused naming it, and a value that describes no treatment at all is refused
    /// naming the property.
    #[test]
    fn a_declared_treatment_is_carried_as_the_create_takes_one() {
        let resource = declared(APPCONFIG_EXPERIMENT_DEFINITION, Value::Null);
        let cases: &[(&str, Value, Value)] = &[
            (
                "a weight and the flag value stated inline",
                serde_json::json!({ "Weight": 50, "Enabled": true }),
                serde_json::json!({ "Weight": 50, "FlagValue": { "Enabled": true } }),
            ),
            (
                "the weight as the text a parameter resolves to",
                serde_json::json!({ "Weight": "12.5", "Enabled": false }),
                serde_json::json!({ "Weight": 12.5, "FlagValue": { "Enabled": false } }),
            ),
            (
                "a description beside the flag value's attribute values",
                serde_json::json!({
                    "Weight": 0,
                    "Description": "the control",
                    "Enabled": false,
                    "AttributeValues": { "tier": { "StringValue": "gold" } }
                }),
                serde_json::json!({
                    "Weight": 0,
                    "Description": "the control",
                    "FlagValue": {
                        "Enabled": false,
                        "AttributeValues": { "tier": { "StringValue": "gold" } }
                    }
                }),
            ),
            (
                "the flag value stated as the member it travels in",
                serde_json::json!({ "Weight": 50, "FlagValue": { "Enabled": true } }),
                serde_json::json!({ "Weight": 50, "FlagValue": { "Enabled": true } }),
            ),
        ];
        for (case, declaration, expected) in cases {
            let mut request = Map::new();
            request.insert(CONTROL.to_string(), declaration.clone());
            request.insert(
                TREATMENTS.to_string(),
                Value::Array(vec![declaration.clone()]),
            );
            treatments_as_taken(&mut request, &resource)
                .unwrap_or_else(|refusal| panic!("case {case:?}: expected it taken, got {refusal}"));
            assert_eq!(
                request.get(CONTROL),
                Some(expected),
                "case {case:?}: expected the control {expected}, got {:?}",
                request.get(CONTROL)
            );
            assert_eq!(
                request.get(TREATMENTS),
                Some(&Value::Array(vec![expected.clone()])),
                "case {case:?}: expected one treatment {expected}, got {:?}",
                request.get(TREATMENTS)
            );
        }

        let mut unapplied = Map::new();
        unapplied.insert(
            TREATMENTS.to_string(),
            serde_json::json!([{ "Weight": 50, "Enabled": true, "Variant": "b" }]),
        );
        let refusal = treatments_as_taken(&mut unapplied, &resource)
            .expect_err("case \"a member no call carries\": expected a refusal");
        assert!(
            refusal.message.contains("Variant") && refusal.message.contains(TREATMENTS),
            "case \"a member no call carries\": expected the refusal to name the member and \
             the property, got {:?}",
            refusal.message
        );

        let mut malformed = Map::new();
        malformed.insert(TREATMENTS.to_string(), serde_json::json!("a-treatment"));
        let refusal = treatments_as_taken(&mut malformed, &resource)
            .expect_err("case \"no treatment at all\": expected a refusal");
        assert!(
            refusal.message.contains(TREATMENTS),
            "case \"no treatment at all\": expected the refusal to name the property, got {:?}",
            refusal.message
        );
    }

    /// Every property an extension and an association of one publish is a member of its own
    /// create, so a declaration stating all of them is applied whole — and one stating a
    /// property no call of this module carries is refused naming it.
    #[test]
    fn the_extension_types_published_properties_are_applied() {
        let cases: &[(&str, &str, &[&str], Value, &str)] = &[
            (
                "an extension",
                APPCONFIG_EXTENSION,
                EXTENSION_PROPERTIES,
                serde_json::json!({
                    "Name": "an-extension",
                    "Description": "the extension",
                    "Actions": {
                        "ON_DEPLOYMENT_START": [{
                            "Name": "a-notification",
                            "Uri": "arn:aws:events:us-east-1:000000000000:event-bus/default",
                            "RoleArn": "arn:aws:iam::000000000000:role/a-role"
                        }]
                    },
                    "Parameters": { "topic": { "Required": false } },
                    "LatestVersionNumber": 1,
                    "Tags": []
                }),
                "VersionLabel",
            ),
            (
                "an extension association",
                APPCONFIG_EXTENSION_ASSOCIATION,
                EXTENSION_ASSOCIATION_PROPERTIES,
                serde_json::json!({
                    "ExtensionIdentifier": "abc1234",
                    "ExtensionVersionNumber": 1,
                    "ResourceIdentifier": "def5678",
                    "Parameters": { "topic": "a-value" },
                    "Tags": []
                }),
                "DeletionProtectionCheck",
            ),
        ];
        for (case, resource_type, published, declaration, unapplied) in cases {
            let resource = declared(resource_type, Value::Null);
            assert!(
                refuse_unapplied_properties(declaration, &resource, published).is_ok(),
                "case {case:?}: expected every published property to be applied, got a refusal"
            );
            let unknown = serde_json::json!({ *unapplied: "a-value" });
            let refusal = refuse_unapplied_properties(&unknown, &resource, published)
                .expect_err(&format!("case {case:?}: expected a refusal"));
            assert!(
                refusal.message.contains(unapplied),
                "case {case:?}: expected the refusal to name {unapplied:?}, got {:?}",
                refusal.message
            );
        }
    }

    /// One row of the table below: the properties a declaration states, and the headers the
    /// create must carry for them.
    type HeaderCase = (&'static str, Value, Vec<(&'static str, String)>);

    /// An extension's `LatestVersionNumber` travels as the header `CreateExtension` binds it
    /// to, as the number it spells in either spelling a template gives one — and a value that
    /// is no number at all is refused naming the property, rather than sent as a header that
    /// member cannot carry.
    #[test]
    fn an_extensions_version_lock_travels_as_the_header_the_create_binds() {
        let resource = declared(APPCONFIG_EXTENSION, Value::Null);
        let cases: &[HeaderCase] = &[
            (
                "no lock stated",
                serde_json::json!({ "Name": "an-extension" }),
                Vec::new(),
            ),
            (
                "the number JSON's own way",
                serde_json::json!({ "LatestVersionNumber": 2 }),
                vec![(LATEST_VERSION_HEADER, "2".to_string())],
            ),
            (
                "the text a parameter resolves to",
                serde_json::json!({ "LatestVersionNumber": "3" }),
                vec![(LATEST_VERSION_HEADER, "3".to_string())],
            ),
            (
                "the first version, which is zero",
                serde_json::json!({ "LatestVersionNumber": 0 }),
                vec![(LATEST_VERSION_HEADER, "0".to_string())],
            ),
        ];
        for (case, properties, expected) in cases {
            let actual = latest_version_carried(properties, &resource)
                .unwrap_or_else(|refusal| panic!("case {case:?}: expected it carried, got {refusal}"));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected the headers {expected:?}, got {actual:?}"
            );
        }
        let refusal = latest_version_carried(
            &serde_json::json!({ "LatestVersionNumber": "latest" }),
            &resource,
        )
        .expect_err("case \"no number at all\": expected a refusal");
        assert!(
            refusal.message.contains(LATEST_VERSION_NUMBER),
            "case \"no number at all\": expected the refusal to name the property, got {:?}",
            refusal.message
        );
    }

    /// A member is cleared with the value its OWN API takes to mean none: an association's
    /// parameter values with the empty map `ParameterValueMap` admits, while an extension's own
    /// `Parameters` have no such value at all and are left as they are.
    #[test]
    fn a_cleared_member_carries_the_value_its_own_api_takes_for_none() {
        let cases: &[(&str, Kind, &str, Option<Value>)] = &[
            (
                "an association's parameter values",
                Kind::ExtensionAssociation,
                PARAMETERS,
                Some(serde_json::json!({})),
            ),
            (
                "an extension's own parameters",
                Kind::Extension,
                PARAMETERS,
                None,
            ),
            (
                "an extension's actions",
                Kind::Extension,
                ACTIONS,
                None,
            ),
            (
                "a description",
                Kind::Extension,
                "Description",
                Some(serde_json::json!("")),
            ),
        ];
        for (case, kind, property, expected) in cases {
            let actual = cleared_member(*kind, property);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected cleared_member {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the ARN a tag call addresses one of these resources by is AppConfig's own for it —
    /// the resource portion that service's ARNs name, built out of the identifiers it assigned,
    /// rooted at the owning application for a child and at the type itself for a resource that
    /// has none.
    #[test]
    fn a_resource_is_tagged_by_the_arn_appconfig_mints_for_it() {
        const REGION: &str = "us-west-2";
        // `(case, kind, properties, the version its create reported, the ARN's resource
        // portion)`, where an empty version is a create that reported none and an empty portion
        // a resource that tagging surface addresses by no ARN.
        let cases: &[(&str, Kind, Value, &str, &str)] = &[
            (
                "an application",
                Kind::Application,
                serde_json::json!({}),
                "",
                "application/a-name",
            ),
            (
                "an environment, under its application",
                Kind::Environment,
                serde_json::json!({ "ApplicationId": "abc1234" }),
                "",
                "application/abc1234/environment/a-name",
            ),
            (
                "a configuration profile, under its application",
                Kind::ConfigurationProfile,
                serde_json::json!({ "ApplicationId": "abc1234" }),
                "",
                "application/abc1234/configurationprofile/a-name",
            ),
            (
                "a deployment strategy, which has no application",
                Kind::DeploymentStrategy,
                serde_json::json!({}),
                "",
                "deploymentstrategy/a-name",
            ),
            (
                "an extension, whose ARN names the version its create stored",
                Kind::Extension,
                serde_json::json!({}),
                "3",
                "extension/a-name/3",
            ),
            (
                "an extension whose create reported no version",
                Kind::Extension,
                serde_json::json!({}),
                "",
                "",
            ),
            (
                "an extension association",
                Kind::ExtensionAssociation,
                serde_json::json!({}),
                "",
                "extensionassociation/a-name",
            ),
            (
                "an experiment definition, which that surface addresses by no ARN",
                Kind::ExperimentDefinition,
                serde_json::json!({ "ApplicationIdentifier": "abc1234" }),
                "",
                "",
            ),
        ];
        for (case, kind, properties, version, portion) in cases {
            let mut resource = declared(APPCONFIG_APPLICATION, properties.clone());
            if !version.is_empty() {
                resource
                    .attributes
                    .insert(VERSION_NUMBER.to_string(), (*version).to_string());
            }
            let actual = tag_arn(*kind, REGION, &resource);
            let expected = (!portion.is_empty()).then(|| {
                ::emulator_server::emulator_arn(APPCONFIG_ARN_NAMESPACE, REGION, portion)
            });
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the ARN {expected:?}, got {actual:?}"
            );
        }
    }
}
