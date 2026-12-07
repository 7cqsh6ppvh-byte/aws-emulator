// SPDX-License-Identifier: CC0-1.0

//! The action types this service PROVIDES ITSELF — the catalog no caller created —
//! with the per-provider detail an `ActionType` reports for each one: its artifact
//! counts, the configuration properties an action declaration of it must carry (each
//! with the text a console displays for it), and the deep links the console follows to
//! the resource the action acts on.
//!
//! Split out of [`super::action_types`] so one file holds one concern (and so neither
//! file grows past the project's file-length limit); every name stays re-exported from
//! `crate::state`, which is where the handlers reach it.
//!
//! # Where the entries come from
//!
//! The page `ActionTypeId$provider` and `ActionTypeId$owner` both link to in their model
//! documentation, "Valid action types and providers in CodePipeline"
//! (<https://docs.aws.amazon.com/codepipeline/latest/userguide/reference-pipeline-structure.html#actions-valid-providers>),
//! which lists each category's providers and their owners, together with that page's
//! per-action structure reference, which documents for each provider:
//!
//! * the number of input and output artifacts the action takes and produces
//!   ([`BuiltInActionType::input_artifacts`] / [`BuiltInActionType::output_artifacts`]);
//! * its configuration parameters, which of them are required, and what each one is
//!   ([`BuiltInActionType::configuration_properties`]).
//!
//! # What every entry of this catalog reports
//!
//! Two facts hold for every action type the SERVICE publishes, as against a custom
//! action type, whose every member is whatever the caller registered:
//!
//! * each configuration property carries a `description` — the text
//!   `ActionConfigurationProperty$description` is documented as ("[t]he description of
//!   the action configuration property that is displayed to users"), which for a
//!   provider the service publishes is what that provider's documentation says the
//!   parameter is (see the note below on which rows quote it and which paraphrase it). A
//!   catalog entry without one tells a console nothing to display beside the field it
//!   is asking a user to fill in;
//! * `queryable` is false on every entry, because `ActionConfigurationProperty$queryable`
//!   documents it as the member that "is used with `PollForJobs`" "[w]hen creating a custom
//!   action" — none of these action types is run by a job worker of the caller's account.
//!
//! `key` is NOT one of those facts. `ActionConfigurationProperty$key` ("[w]hether the
//! configuration property is a key") is a `Boolean` with `@default false` that the shape
//! declares `@required`, so it is an attribute of the ONE property it is declared on, and
//! every row of the tables below states its own: [`key_property`] declares a property the
//! provider defines as a key of the action's configuration, [`non_key_property`] one it
//! does not. The entries the service's own catalog is observed to publish report it BOTH
//! ways, and not by owner: `Source/AWS/S3` publishes all four of its properties as keys,
//! `Source/ThirdParty/GitHub` publishes the four that address the repository as keys and
//! the credential it is read with as a non-key, and `Test/ThirdParty/GhostInspector`
//! publishes all four of its as non-keys. No code reads an entry's owner, or any other
//! member around the property, to decide it: the row the property is declared on says
//! which it is.
//!
//! # This table IS the set the service publishes
//!
//! One set of `AWS`-owned action types is published, and this table is it: an entry here
//! is what `ListActionTypes` reports and what a pipeline declaration may name
//! ([`super::action_type_is_published`]). An identity published for a declaration but
//! reported by no listing is one a client cannot discover and can still declare, so a
//! published provider is entered HERE rather than in a second list whenever `ActionType`
//! can carry what its reference page documents.
//!
//! Two modelled bounds decide what "can carry" means, and each is answered differently:
//!
//! * `inputArtifactDetails` and `outputArtifactDetails` are REQUIRED members whose two
//!   counts are modelled `@range(min: 0, max: 5)`, so a provider whose documented count is
//!   above that (the CloudFormation deploy action's ten input artifacts, the `Commands`
//!   action's) could only be entered here under a bound that refuses a declaration the real
//!   service accepts — the bound an action is judged against is this table's
//!   ([`super::validate_action_type`]). Those identities stay OUT of this table and are
//!   published by [`super::AWS_ACTION_TYPES_WITHOUT_DETAIL`] alone, which holds an action
//!   of theirs to no artifact bound of this service's;
//! * `actionConfigurationProperties` is OPTIONAL and modelled `@length(min: 0, max: 10)`,
//!   so a provider whose documented parameter table is longer than ten rows IS entered
//!   here — with its identity and its artifact bounds, and no parameter table. A table cut
//!   to ten of its rows would tell a client the parameters it dropped do not exist, which
//!   is worse than a table it does not claim to carry.
//!
//! # Which rows are the catalog's own words
//!
//! Two kinds of text live in the table below, and a later reader should not have to guess
//! which is which:
//!
//! * the entries whose detail the service's own catalog is observed to publish —
//!   `Source/AWS/S3`, `Invoke/AWS/Lambda`, `Deploy/AWS/Lambda`,
//!   `Source/ThirdParty/GitHub` and `Test/ThirdParty/GhostInspector` — carry that text
//!   verbatim, property descriptions and URL templates alike;
//! * every other entry's descriptions and console templates are this file's own wording of
//!   what the provider's reference page documents for that parameter and that console page.
//!   They state the same facts the reference page states, but they are a paraphrase rather
//!   than a quotation, so a row of that kind is the place to correct first when a provider's
//!   published wording turns out to differ.
//!
//! # The ORDER the entries are published in
//!
//! A listing reports this table as the table holds it ([`super::action_type_catalog`]),
//! so the order below is the order a client reads the catalog in. That order is the
//! CATALOG's, not one derived from the `ActionTypeId` members: `ListActionTypes` is
//! `@paginated` with no sort member and neither the model nor the provider documentation
//! states a sequence, while the service's own catalog is observed to publish one that no
//! ordering of the ids produces — it leads with `Source/AWS/S3`, `Invoke/AWS/Lambda` and
//! `Deploy/AWS/Lambda`, and its `ThirdParty` page with `Test/ThirdParty/GhostInspector`
//! ahead of `Source/ThirdParty/GitHub`. Those entries therefore lead this table, in that
//! order, and the rest follow grouped by `ActionCategory` and then by provider, which is
//! this file's own arrangement for the positions no page publishes: a stable order a
//! listing can page through, not a claim about where the service holds each of them.
//!
//! # A published template keeps every placeholder
//!
//! Each `ActionTypeSettings` member this table fills is a TEMPLATE a console resolves:
//! `ActionTypeSettings$entityUrlTemplate` is "[t]he URL returned to the CodePipeline
//! console that provides a deep link to the resources of the external system", and
//! `CreateCustomActionTypeInput$configurationProperties` documents the `{Config:name}`
//! reference a template names an action's configuration with. So an entry publishes the
//! template TEXT, with every substitution point still in it — the configuration
//! references `{Config:<property>}`, the external system's run of the action
//! (`{ExternalExecutionId}`), the revision the action consumed (`{RevisionId}`), the
//! console a deep link opens in ([`CATALOG_CONSOLE_PLACEHOLDER`]) and the Region that
//! console is read in ([`CATALOG_REGION_PLACEHOLDER`]). Resolving some of them here and
//! not the others would report half a template, in which a reader cannot tell which parts
//! were ever placeholders — and a Region or a console resolved into the published text is
//! a fact about the ONE call that read the catalog rather than about the action type.
//!
//! The place a template IS resolved is the other end of it: the link an action's state
//! reports for the resource that action acts on ([`super::action_urls`]), which is a URL
//! a caller FOLLOWS rather than a template a console renders — so there the console
//! placeholder resolves to the console this deployment serves and the Region placeholder
//! to the Region the state is read for.
//!
//! A partner's own pages name no console and no Region, and a provider whose reference
//! page states no console page for the resource its action acts on carries no template at
//! all: an entry publishes a link its provider publishes or publishes none, never one
//! composed here. Every URL below is a response string, so nothing in this module opens a
//! connection, resolves a name or reads a file.

use super::*;

/// What a published template in this table writes the console a deep link opens in as.
///
/// A console link is a link into ONE console, which the published template names with
/// this placeholder rather than with a host: the template is reported as it stands (see
/// the module note), and only the link RESOLVED from it names a console — the one this
/// deployment serves ([`super::action_urls`]).
pub const CATALOG_CONSOLE_PLACEHOLDER: &str = "{Console}";

/// What a published template in this table writes the Region as.
///
/// It is not a `{Config:<property>}` reference ([`super::action_urls`] is what resolves
/// those, against an action's own configuration), so no action's configuration can be
/// read as a Region and no Region can be read as a configuration value.
pub const CATALOG_REGION_PLACEHOLDER: &str = "{Region}";

/// One configuration property of an action type the service provides: the members
/// `ActionConfigurationProperty` carries that the provider's reference page states.
///
/// `queryable` is not here — it is the same for every entry of this catalog; see this
/// module's note on it.
#[derive(Debug, Clone, Copy)]
pub struct BuiltInConfigurationProperty {
    /// `ActionConfigurationProperty$name`: the parameter's name, as an action's
    /// `configuration` map keys it.
    pub name: &'static str,
    /// `ActionConfigurationProperty$description`: what this parameter is, as the
    /// provider's reference page states it, for a console to display beside the field.
    pub description: &'static str,
    /// Whether the provider's reference page documents the parameter as required.
    pub required: bool,
    /// Whether the value is a secret the API hides from a read of the pipeline — a
    /// credential the caller hands the provider.
    pub secret: bool,
    /// `ActionConfigurationProperty$key`: whether the provider defines this parameter as
    /// a key of the action's configuration. Declared per property
    /// ([`key_property`] / [`non_key_property`]), never derived from the entry around it.
    pub key: bool,
}

/// Declare one configuration property the provider defines as a KEY of the action's
/// configuration (`ActionConfigurationProperty$key` true), in the order
/// `ActionConfigurationProperty`'s members are declared.
const fn key_property(
    name: &'static str,
    description: &'static str,
    required: bool,
    secret: bool,
) -> BuiltInConfigurationProperty {
    BuiltInConfigurationProperty {
        name,
        description,
        required,
        secret,
        key: true,
    }
}

/// Declare one configuration property the provider does NOT define as a key
/// (`ActionConfigurationProperty$key` at the `@default false` the shape declares), in the
/// same member order as [`key_property`].
const fn non_key_property(
    name: &'static str,
    description: &'static str,
    required: bool,
    secret: bool,
) -> BuiltInConfigurationProperty {
    BuiltInConfigurationProperty {
        key: false,
        ..key_property(name, description, required, secret)
    }
}

/// One entry of the catalog of action types this service provides itself: the four
/// `ActionTypeId` members plus everything else `ActionType` reports for it.
#[derive(Debug, Clone, Copy)]
pub struct BuiltInActionType {
    /// An `ActionCategory` value.
    pub category: &'static str,
    /// An `ActionOwner` value — `AWS` for an action the service runs itself,
    /// `ThirdParty` for one a partner integration runs.
    pub owner: &'static str,
    /// The provider of the service the action calls.
    pub provider: &'static str,
    /// The action type's version.
    pub version: &'static str,
    /// `(minimumCount, maximumCount)` of the action's input artifacts.
    pub input_artifacts: (i32, i32),
    /// `(minimumCount, maximumCount)` of the action's output artifacts.
    pub output_artifacts: (i32, i32),
    /// `ActionTypeSettings$entityUrlTemplate`: the deep link to the resource the action
    /// acts on, with `{Config:<property>}` standing for the value the action's
    /// configuration gives that property and [`CATALOG_REGION_PLACEHOLDER`] for the
    /// Region the catalog is read for.
    pub entity_url_template: Option<&'static str>,
    /// `ActionTypeSettings$executionUrlTemplate`: the link to the external system's own
    /// view of the work this action ran.
    pub execution_url_template: Option<&'static str>,
    /// `ActionTypeSettings$revisionUrlTemplate`: the link to the revision the action
    /// consumed.
    pub revision_url_template: Option<&'static str>,
    /// `ActionTypeSettings$thirdPartyConfigurationUrl`: where a user signs up for the
    /// external service and configures it. Only a `ThirdParty` provider has one.
    pub third_party_configuration_url: Option<&'static str>,
    /// The action's documented configuration parameters, in the order its reference page
    /// lists them, bounded by `ActionConfigurationPropertyList`'s `@length(max: 10)`.
    pub configuration_properties: &'static [BuiltInConfigurationProperty],
}

impl BuiltInActionType {
    /// This entry's identity.
    pub fn key(&self) -> ActionTypeKey {
        ActionTypeKey {
            category: self.category.to_string(),
            owner: self.owner.to_string(),
            provider: self.provider.to_string(),
            version: self.version.to_string(),
        }
    }

    /// The URLs this entry publishes, or `None` when it names none at all.
    ///
    /// Reported as the table holds them: a published template keeps every placeholder,
    /// the console and the Region among them (see the module note).
    ///
    /// `None` and an empty `ActionTypeSettings` state the same fact, and the member is
    /// reported either way ([`ActionTypeRecord::to_action_type`] always carries it), so
    /// this is the record's own shape rather than the wire's.
    fn settings(&self) -> Option<ActionTypeSettings> {
        let published = |template: Option<&'static str>| template.map(str::to_string);
        let settings = ActionTypeSettings {
            third_party_configuration_url: published(self.third_party_configuration_url),
            entity_url_template: published(self.entity_url_template),
            execution_url_template: published(self.execution_url_template),
            revision_url_template: published(self.revision_url_template),
        };
        [
            &settings.third_party_configuration_url,
            &settings.entity_url_template,
            &settings.execution_url_template,
            &settings.revision_url_template,
        ]
        .iter()
        .any(|url| url.is_some())
        .then_some(settings)
    }

    /// This entry as a stored record, as every caller reads it: available in every
    /// Region, publishing its provider's templates as templates and the configuration
    /// properties its provider documents, and tagged by nobody.
    pub fn record(&self) -> ActionTypeRecord {
        ActionTypeRecord {
            settings: self.settings(),
            configuration_properties: self
                .configuration_properties
                .iter()
                .map(|property| ActionConfigurationProperty {
                    name: property.name.to_string(),
                    required: property.required,
                    // `key` is this property's own (see the module note); `queryable` is
                    // false for every entry, because none of these action types is run by
                    // a job worker of the caller's account.
                    key: property.key,
                    secret: property.secret,
                    queryable: false,
                    description: Some(property.description.to_string()),
                    r#type: None,
                })
                .collect(),
            input_artifact_details: ArtifactDetails {
                minimum_count: self.input_artifacts.0,
                maximum_count: self.input_artifacts.1,
            },
            output_artifact_details: ArtifactDetails {
                minimum_count: self.output_artifacts.0,
                maximum_count: self.output_artifacts.1,
            },
            region: None,
            // Nobody tagged an action type the service provides itself.
            tags: Vec::new(),
        }
    }
}

/// Declare one catalog entry that names no URL and no configuration property, so an
/// entry below states only what it has.
const fn entry(
    category: &'static str,
    owner: &'static str,
    provider: &'static str,
    version: &'static str,
    input_artifacts: (i32, i32),
    output_artifacts: (i32, i32),
) -> BuiltInActionType {
    BuiltInActionType {
        category,
        owner,
        provider,
        version,
        input_artifacts,
        output_artifacts,
        entity_url_template: None,
        execution_url_template: None,
        revision_url_template: None,
        third_party_configuration_url: None,
        configuration_properties: &[],
    }
}

/// The action types this service provides on its own — the ones no caller created —
/// as `ListActionTypes` ("a summary of all CodePipeline action types associated with
/// your account") reports them beside the account's own registrations.
///
/// See this module's note for where every member of every entry comes from. Every version
/// is `1`, the only version these actions publish.
pub const BUILT_IN_ACTION_TYPES: [BuiltInActionType; 28] = [
    // ---- The positions the published catalog is observed to report ------------------
    BuiltInActionType {
        // The console page for this action's resource is the Region's bucket list: the
        // object the action polls is named by the action's own configuration, which the
        // console reads from the pipeline rather than from the link.
        entity_url_template: Some("{Console}/s3/home?region={Region}#"),
        configuration_properties: &[
            key_property("S3Bucket", "The Amazon S3 Bucket", true, false),
            key_property("S3ObjectKey", "The Amazon S3 object key", true, false),
            key_property(
                "PollForSourceChanges",
                "The option to poll for source repository changes",
                false,
                false,
            ),
            key_property(
                "AllowOverrideForS3ObjectKey",
                "Whether S3 Object Key can be overridden during StartPipelineExecution",
                false,
                false,
            ),
        ],
        ..entry("Source", "AWS", "S3", "1", (0, 0), (1, 1))
    },
    BuiltInActionType {
        // The console page for the action's resource is the function's own, and the
        // execution entity of a Lambda invoke is the function's log group in CloudWatch
        // Logs — the group name is the function's, URL-encoded into the console's log-group
        // fragment, which is why its slashes are written `%252F`.
        entity_url_template: Some(
            "{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}",
        ),
        execution_url_template: Some(
            "{Console}/cloudwatch/home?region={Region}#logStream:group=%252Faws%252Flambda%252F{Config:FunctionName}",
        ),
        configuration_properties: &[
            key_property("FunctionName", "The AWS Lambda function to invoke", true, false),
            key_property(
                "UserParameters",
                "Extra parameters for the AWS Lambda function",
                false,
                false,
            ),
        ],
        ..entry("Invoke", "AWS", "Lambda", "1", (0, 5), (0, 5))
    },
    BuiltInActionType {
        // The Lambda DEPLOY action, which moves a function's alias onto the version the
        // caller published: the resource it acts on and the run it makes are the same
        // page, the function's own, because the deployment IS a change to that function.
        entity_url_template: Some(
            "{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}",
        ),
        execution_url_template: Some(
            "{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}",
        ),
        configuration_properties: &[
            key_property(
                "FunctionName",
                "The AWS Lambda function the deployment updates",
                true,
                false,
            ),
            key_property(
                "FunctionAlias",
                "The function alias the deployment moves to the target version",
                false,
                false,
            ),
            non_key_property(
                "PublishedTargetVersion",
                "The published function version the alias is moved to",
                false,
                false,
            ),
            non_key_property(
                "DeployStrategy",
                "How much traffic the alias shifts to the target version, and how fast",
                false,
                false,
            ),
            non_key_property(
                "Alarms",
                "The CloudWatch alarms whose alarm state rolls the deployment back",
                false,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "Lambda", "1", (0, 1), (0, 0))
    },
    BuiltInActionType {
        // A partner test integration: the account's pipeline calls the partner's service
        // with the caller's own credential for it, which is why the token is secret. The
        // partner's own pages are the deep links, and its sign-up page is where a user
        // configures the integration. None of its parameters is a key: the partner's
        // service, not this one, is addressed by them.
        entity_url_template: Some("https://app.ghostinspector.com/tests/{Config:TestId}"),
        execution_url_template: Some(
            "https://app.ghostinspector.com/results/{ExternalExecutionId}",
        ),
        third_party_configuration_url: Some("https://app.ghostinspector.com/code-pipeline"),
        configuration_properties: &[
            non_key_property("ClientId", "The user client id", true, false),
            non_key_property("ClientToken", "The user client token", true, true),
            non_key_property(
                "TestId",
                "The test id used by the Ghost Inspector tests",
                true,
                false,
            ),
            non_key_property(
                "ExtraParams",
                "A JSON-encoded string of extra parameters to provide to the test or suite at runtime.",
                false,
                false,
            ),
        ],
        ..entry("Test", "ThirdParty", "GhostInspector", "1", (0, 1), (0, 0))
    },
    // ---- Approval -------------------------------------------------------------------
    BuiltInActionType {
        // The manual-approval action takes and produces no artifact, and its three
        // parameters are all optional: it carries the message a reviewer reads.
        configuration_properties: &[
            key_property(
                "NotificationArn",
                "The Amazon SNS topic the approval request is published to",
                false,
                false,
            ),
            key_property(
                "CustomData",
                "The message displayed to the reviewer with the approval request",
                false,
                false,
            ),
            key_property(
                "ExternalEntityLink",
                "The URL of the information the reviewer needs to approve or reject",
                false,
                false,
            ),
        ],
        ..entry("Approval", "AWS", "Manual", "1", (0, 0), (0, 0))
    },
    // ---- Build ----------------------------------------------------------------------
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/codesuite/codebuild/projects/{Config:ProjectName}?region={Region}",
        ),
        execution_url_template: Some(
            "{Console}/codesuite/codebuild/projects/{Config:ProjectName}/history?region={Region}",
        ),
        configuration_properties: CODEBUILD_PROPERTIES,
        ..entry("Build", "AWS", "CodeBuild", "1", (1, 5), (0, 5))
    },
    BuiltInActionType {
        configuration_properties: ECR_BUILD_AND_PUBLISH_PROPERTIES,
        ..entry("Build", "AWS", "ECRBuildAndPublish", "1", (1, 1), (0, 0))
    },
    // ---- Deploy ---------------------------------------------------------------------
    BuiltInActionType {
        // The deployment is made of a configuration the input artifact carries, into the
        // application, environment and configuration profile the parameters name.
        configuration_properties: &[
            key_property(
                "Application",
                "The AppConfig application the configuration is deployed in",
                true,
                false,
            ),
            key_property(
                "Environment",
                "The AppConfig environment the configuration is deployed to",
                true,
                false,
            ),
            key_property(
                "ConfigurationProfile",
                "The AppConfig configuration profile that is deployed",
                true,
                false,
            ),
            key_property(
                "DeploymentStrategy",
                "The AppConfig deployment strategy the deployment follows",
                true,
                false,
            ),
            key_property(
                "InputArtifactConfigurationPath",
                "The path to the configuration inside the input artifact",
                true,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "AppConfig", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        configuration_properties: &[
            key_property(
                "StackSetName",
                "The stack set the stack instances are created in",
                true,
                false,
            ),
            key_property(
                "DeploymentTargets",
                "The accounts or organizational units the instances are created in",
                false,
                false,
            ),
            key_property(
                "Regions",
                "The Regions the stack instances are created in",
                false,
                false,
            ),
            key_property(
                "ParameterOverrides",
                "The stack set parameters overridden for these instances",
                false,
                false,
            ),
            key_property(
                "FailureTolerancePercentage",
                "The percentage of instances that may fail before the operation stops",
                false,
                false,
            ),
            key_property(
                "MaxConcurrentPercentage",
                "The percentage of accounts the operation deploys to at once",
                false,
                false,
            ),
        ],
        ..entry(
            "Deploy",
            "AWS",
            "CloudFormationStackInstances",
            "1",
            (0, 1),
            (0, 0),
        )
    },
    // The stack-set action's documented parameter table is longer than
    // `ActionConfigurationPropertyList`'s `@length(max: 10)` (the stack set's own members,
    // the permission model and its two roles, the deployment targets and Regions, and the
    // concurrency figures), so this entry publishes the identity and the artifact bounds
    // and no table: see this module's note on that bound.
    entry(
        "Deploy",
        "AWS",
        "CloudFormationStackSet",
        "1",
        (0, 1),
        (0, 0),
    ),
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/codesuite/codedeploy/applications/{Config:ApplicationName}/deployment-groups/{Config:DeploymentGroupName}?region={Region}",
        ),
        configuration_properties: &[
            key_property(
                "ApplicationName",
                "The CodeDeploy application the deployment is made with",
                true,
                false,
            ),
            key_property(
                "DeploymentGroupName",
                "The CodeDeploy deployment group the revision is deployed to",
                true,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "CodeDeploy", "1", (1, 1), (0, 0))
    },
    // The ECS blue/green action's documented parameter table is longer than
    // `ActionConfigurationPropertyList`'s `@length(max: 10)` (the CodeDeploy application
    // and deployment group, the task definition and AppSpec artifacts and their paths, and
    // an artifact and container name for each image it replaces), so this entry publishes
    // the identity and the artifact bounds and no table: see this module's note on that
    // bound.
    entry("Deploy", "AWS", "CodeDeployToECS", "1", (1, 5), (0, 0)),
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/ecs/home?region={Region}#/clusters/{Config:ClusterName}/services/{Config:ServiceName}/details",
        ),
        configuration_properties: &[
            key_property(
                "ClusterName",
                "The Amazon ECS cluster the service to update runs in",
                true,
                false,
            ),
            key_property(
                "ServiceName",
                "The Amazon ECS service whose task definition is updated",
                true,
                false,
            ),
            key_property(
                "FileName",
                "The name of the image definitions file in the input artifact",
                false,
                false,
            ),
            key_property(
                "DeploymentTimeout",
                "How many minutes the deployment is given to become stable",
                false,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "ECS", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        // The action applies the Kubernetes manifests, or the Helm chart, that the input
        // artifact carries to a cluster; the network parameters are how it reaches a
        // cluster whose endpoint is private.
        configuration_properties: &[
            key_property(
                "ClusterName",
                "The Amazon EKS cluster the manifests or chart are applied to",
                true,
                false,
            ),
            key_property(
                "Namespace",
                "The Kubernetes namespace the resources are applied in",
                false,
                false,
            ),
            key_property(
                "ManifestFilePaths",
                "The paths to the Kubernetes manifests in the input artifact",
                false,
                false,
            ),
            key_property(
                "HelmChartLocation",
                "The path to the Helm chart in the input artifact",
                false,
                false,
            ),
            key_property(
                "HelmReleaseName",
                "The name of the Helm release the chart is installed as",
                false,
                false,
            ),
            key_property(
                "HelmValuesFiles",
                "The paths to the Helm values files in the input artifact",
                false,
                false,
            ),
            key_property(
                "SubnetIds",
                "The subnets the action reaches a private cluster through",
                false,
                false,
            ),
            key_property(
                "SecurityGroupIds",
                "The security groups the action reaches a private cluster with",
                false,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "EKS", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/elasticbeanstalk/home?region={Region}#/environment/dashboard?applicationName={Config:ApplicationName}&environmentName={Config:EnvironmentName}",
        ),
        configuration_properties: &[
            key_property(
                "ApplicationName",
                "The Elastic Beanstalk application the revision is deployed to",
                true,
                false,
            ),
            key_property(
                "EnvironmentName",
                "The Elastic Beanstalk environment the revision is deployed to",
                true,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "ElasticBeanstalk", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/opsworks/home?region={Region}#/stack/{Config:Stack}",
        ),
        configuration_properties: &[
            key_property(
                "Stack",
                "The OpsWorks Stacks stack the app is deployed in",
                true,
                false,
            ),
            key_property("App", "The OpsWorks Stacks app that is deployed", true, false),
            key_property(
                "Layer",
                "The OpsWorks Stacks layer whose instances the app is deployed to",
                false,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "OpsWorks", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/s3/buckets/{Config:BucketName}?region={Region}",
        ),
        configuration_properties: &[
            key_property(
                "BucketName",
                "The Amazon S3 bucket the input artifact is deployed to",
                true,
                false,
            ),
            key_property(
                "Extract",
                "Whether the input artifact's archive is extracted into the bucket",
                true,
                false,
            ),
            key_property(
                "ObjectKey",
                "The Amazon S3 object key the artifact is deployed under",
                false,
                false,
            ),
            key_property(
                "KMSEncryptionKeyARN",
                "The AWS KMS key the deployed object is encrypted with",
                false,
                false,
            ),
            key_property(
                "CannedACL",
                "The canned ACL applied to the deployed object",
                false,
                false,
            ),
            key_property(
                "CacheControl",
                "The cache control headers the deployed object is served with",
                false,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "S3", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        // The action creates a new version of a Service Catalog product from the template
        // the input artifact carries, described either by the parameters below or by a
        // configuration file inside that artifact.
        configuration_properties: &[
            key_property(
                "ProductId",
                "The Service Catalog product the new version is created for",
                true,
                false,
            ),
            key_property(
                "ProductType",
                "The type of product the new version describes",
                false,
                false,
            ),
            key_property(
                "ProductVersionName",
                "The name the new product version is created under",
                false,
                false,
            ),
            key_property(
                "ProductVersionDescription",
                "The description the new product version carries",
                false,
                false,
            ),
            key_property(
                "TemplateFilePath",
                "The path to the product template in the input artifact",
                false,
                false,
            ),
            key_property(
                "ConfigurationFilePath",
                "The path to the product configuration file in the input artifact",
                false,
                false,
            ),
        ],
        ..entry("Deploy", "AWS", "ServiceCatalog", "1", (1, 1), (0, 0))
    },
    // ---- Invoke ---------------------------------------------------------------------
    BuiltInActionType {
        configuration_properties: ECR_BUILD_AND_PUBLISH_PROPERTIES,
        ..entry("Invoke", "AWS", "ECRBuildAndPublish", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        configuration_properties: INSPECTOR_SCAN_PROPERTIES,
        ..entry("Invoke", "AWS", "InspectorScan", "1", (1, 1), (0, 1))
    },
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/states/home?region={Region}#/statemachines/view/{Config:StateMachineArn}",
        ),
        configuration_properties: &[
            key_property(
                "StateMachineArn",
                "The state machine an execution is started of",
                true,
                false,
            ),
            key_property(
                "ExecutionNamePrefix",
                "The prefix the name of the started execution carries",
                false,
                false,
            ),
            key_property(
                "InputType",
                "Where the execution's input comes from: a literal value or a file",
                false,
                false,
            ),
            key_property(
                "Input",
                "The input the execution is started with",
                false,
                false,
            ),
        ],
        ..entry("Invoke", "AWS", "StepFunctions", "1", (0, 1), (0, 1))
    },
    // ---- Source ---------------------------------------------------------------------
    BuiltInActionType {
        // The console page for a source action's resource is the branch the action detects
        // changes on, named by the action's own `BranchName` configuration: the template
        // takes that name, not a git ref built around it.
        entity_url_template: Some(
            "{Console}/codesuite/codecommit/repositories/{Config:RepositoryName}/browse/{Config:BranchName}?region={Region}",
        ),
        configuration_properties: &[
            key_property(
                "RepositoryName",
                "The CodeCommit repository source changes are detected in",
                true,
                false,
            ),
            key_property(
                "BranchName",
                "The branch source changes are detected on",
                true,
                false,
            ),
            key_property(
                "PollForSourceChanges",
                "The option to poll for source repository changes",
                false,
                false,
            ),
            key_property(
                "OutputArtifactFormat",
                "The output artifact format: the zipped source, or a clone reference",
                false,
                false,
            ),
        ],
        ..entry("Source", "AWS", "CodeCommit", "1", (0, 0), (1, 1))
    },
    BuiltInActionType {
        // The repository lives behind a connection to the external provider, so the
        // console links the connection rather than a resource of this account.
        configuration_properties: &[
            key_property(
                "ConnectionArn",
                "The connection to the external source provider",
                true,
                false,
            ),
            key_property(
                "FullRepositoryId",
                "The owner and name of the repository source changes are detected in",
                true,
                false,
            ),
            key_property(
                "BranchName",
                "The branch source changes are detected on",
                true,
                false,
            ),
            key_property(
                "OutputArtifactFormat",
                "The output artifact format: the zipped source, or a clone reference",
                false,
                false,
            ),
            key_property(
                "DetectChanges",
                "Whether a change to the branch starts the pipeline",
                false,
                false,
            ),
        ],
        ..entry(
            "Source",
            "AWS",
            "CodeStarSourceConnection",
            "1",
            (0, 0),
            (1, 1),
        )
    },
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/ecr/repositories/{Config:RepositoryName}?region={Region}",
        ),
        configuration_properties: &[
            key_property(
                "RepositoryName",
                "The Amazon ECR repository image pushes are detected in",
                true,
                false,
            ),
            key_property(
                "ImageTag",
                "The image tag a push is detected for",
                false,
                false,
            ),
        ],
        ..entry("Source", "AWS", "ECR", "1", (0, 0), (1, 1))
    },
    BuiltInActionType {
        // The GitHub (OAuth) source action: the repository is the external system, so
        // every link is a github.com one and the token the caller hands over is secret.
        // The revision link names the COMMIT the action consumed (`{RevisionId}`) rather
        // than the repository's commit list, because `revisionUrlTemplate` is the link to
        // the revision that ran. The three parameters that address the repository are keys
        // of the action's configuration; the credential it is read with is not.
        entity_url_template: Some("https://github.com/{Config:Owner}/{Config:Repo}/tree/{Config:Branch}"),
        revision_url_template: Some(
            "https://github.com/{Config:Owner}/{Config:Repo}/commit/{RevisionId}",
        ),
        configuration_properties: &[
            key_property(
                "Owner",
                "The GitHub account or organization that owns the repository",
                true,
                false,
            ),
            key_property(
                "Repo",
                "The repository source changes are detected in",
                true,
                false,
            ),
            key_property(
                "Branch",
                "The branch source changes are detected on",
                true,
                false,
            ),
            non_key_property(
                "OAuthToken",
                "The token the pipeline reads the repository with",
                true,
                true,
            ),
            key_property(
                "PollForSourceChanges",
                "The option to poll for source repository changes",
                false,
                false,
            ),
        ],
        ..entry("Source", "ThirdParty", "GitHub", "1", (0, 0), (1, 1))
    },
    // ---- Test -----------------------------------------------------------------------
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/codesuite/codebuild/projects/{Config:ProjectName}?region={Region}",
        ),
        execution_url_template: Some(
            "{Console}/codesuite/codebuild/projects/{Config:ProjectName}/history?region={Region}",
        ),
        configuration_properties: CODEBUILD_PROPERTIES,
        ..entry("Test", "AWS", "CodeBuild", "1", (1, 5), (0, 5))
    },
    BuiltInActionType {
        entity_url_template: Some(
            "{Console}/devicefarm/home?region={Region}#/projects/{Config:ProjectId}/runs",
        ),
        configuration_properties: &[
            key_property(
                "ProjectId",
                "The Device Farm project the test run belongs to",
                true,
                false,
            ),
            key_property(
                "DevicePoolArn",
                "The device pool the test runs on",
                true,
                false,
            ),
            key_property(
                "AppType",
                "The type of application the test runs against",
                true,
                false,
            ),
            key_property(
                "App",
                "The path to the application in the input artifact",
                true,
                false,
            ),
            key_property("TestType", "The type of test that is run", true, false),
            key_property(
                "Test",
                "The path to the test definition in the input artifact",
                false,
                false,
            ),
            key_property(
                "TestSpec",
                "The path to the test spec file in the input artifact",
                false,
                false,
            ),
        ],
        ..entry("Test", "AWS", "DeviceFarm", "1", (1, 1), (0, 0))
    },
    BuiltInActionType {
        configuration_properties: INSPECTOR_SCAN_PROPERTIES,
        ..entry("Test", "AWS", "InspectorScan", "1", (1, 1), (0, 1))
    },
];

/// The CodeBuild action's configuration parameters, shared by the two categories it is
/// published in (`Build` and `Test`): one provider, one documented parameter list.
const CODEBUILD_PROPERTIES: &[BuiltInConfigurationProperty] = &[
    key_property(
        "ProjectName",
        "The CodeBuild build project that runs the action",
        true,
        false,
    ),
    key_property(
        "PrimarySource",
        "The input artifact whose source the build runs against",
        false,
        false,
    ),
    key_property(
        "BatchEnabled",
        "Whether the action runs the project as a batch build",
        false,
        false,
    ),
    key_property(
        "CombineArtifacts",
        "Whether a batch build combines its artifacts into one output artifact",
        false,
        false,
    ),
    key_property(
        "EnvironmentVariables",
        "The environment variables the build runs with, as a JSON array",
        false,
        false,
    ),
];

/// The ECR build-and-publish action's configuration parameters, shared by the two
/// categories it is published in (`Build` and `Invoke`): one provider, one documented
/// parameter list.
const ECR_BUILD_AND_PUBLISH_PROPERTIES: &[BuiltInConfigurationProperty] = &[
    key_property(
        "ECRRepositoryName",
        "The Amazon ECR repository the built image is pushed to",
        true,
        false,
    ),
    key_property(
        "DockerFilePath",
        "The path to the Dockerfile in the input artifact",
        false,
        false,
    ),
    key_property(
        "ImageTags",
        "The tags the pushed image is published under",
        false,
        false,
    ),
    key_property(
        "RegistryType",
        "Whether the repository is a private or a public registry",
        false,
        false,
    ),
];

/// The Amazon Inspector scan action's configuration parameters, shared by the two
/// categories it is published in (`Invoke` and `Test`): one provider, one documented
/// parameter list.
///
/// The run mode decides what the scan reads, and the four thresholds how many findings of
/// each severity fail the action.
const INSPECTOR_SCAN_PROPERTIES: &[BuiltInConfigurationProperty] = &[
    key_property(
        "InspectorRunMode",
        "Whether the scan reads the source in the input artifact or a container image",
        true,
        false,
    ),
    key_property(
        "ECRRepositoryName",
        "The Amazon ECR repository holding the image a container scan reads",
        false,
        false,
    ),
    key_property(
        "ImageTag",
        "The tag of the image a container scan reads",
        false,
        false,
    ),
    key_property(
        "CriticalThreshold",
        "How many critical findings fail the action",
        false,
        false,
    ),
    key_property(
        "HighThreshold",
        "How many high findings fail the action",
        false,
        false,
    ),
    key_property(
        "MediumThreshold",
        "How many medium findings fail the action",
        false,
        false,
    ),
    key_property(
        "LowThreshold",
        "How many low findings fail the action",
        false,
        false,
    ),
];
