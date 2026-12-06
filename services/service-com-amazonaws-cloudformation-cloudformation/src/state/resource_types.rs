// SPDX-License-Identifier: CC0-1.0

//! Which resource TYPES a template may declare.
//!
//! ## The rule this module implements
//!
//! CloudFormation deploys only the resource types it KNOWS. A template whose `Resources`
//! section declares a type that is neither one of the resource types Amazon Web Services
//! publishes, nor a custom resource, nor an extension this account activated or
//! registered, is refused when the template is submitted — HTTP 400 with the wire error
//! code `ValidationError` and the recorded message `Template format error: Unrecognized
//! resource types: [<types>]` ([`unrecognized_message`]) — and nothing is created: the
//! stack never reaches `CREATE_IN_PROGRESS`, let alone `CREATE_COMPLETE`.
//!
//! That refusal is the whole point of the check. The dangerous direction for an emulator
//! is the permissive one: a template declaring a type that does not exist (a service's
//! resource CloudFormation has no resource type for at all, a misspelled type, a
//! third-party extension nobody activated) must not deploy here and then be refused in a
//! real account, and a stack that "succeeded" here must not report outputs for a resource
//! no service was ever asked to create.
//!
//! ## What the recognised set is
//!
//! Four disjoint cases, in the order [`is_recognized`] decides them:
//!
//! 1. **A type CloudFormation itself serves** — [`BUILT_IN_RESOURCE_TYPES`]: a type whose
//!    deployment calls no owning service at all, because CloudFormation is the service that
//!    owns it. Such a type is recognised without being registered or activated and without
//!    being published in the resource reference, so it is decided before the catalogue is
//!    consulted.
//! 2. **`AWS::<Namespace>::<Resource>`** — a resource type Amazon Web Services publishes,
//!    which is [`AWS_RESOURCE_TYPES`] below: the catalogue of type names, taken from the
//!    "AWS resource and property types reference" of the CloudFormation User Guide, which
//!    is where the set of types a template may declare is published (the service's Smithy
//!    model enumerates no resource types at all — `smithy_query(query="shape",
//!    shape="ResourceTypes")` is a list of plain `ResourceType` strings). A namespace a
//!    template spells here but that publishes no resource types — Amazon Simple Workflow
//!    Service creates its domains only through its own `RegisterDomain` API — simply has
//!    no entry, which is what makes every type under it unrecognised.
//! 3. **A custom resource** — `Custom::<Name>` ("Custom::*String*. The resource type name
//!    can be up to 60 characters and can include alphanumeric characters and these
//!    characters: `_@-`") or the generic `AWS::CloudFormation::CustomResource`. A custom
//!    resource names no registered type: it is backed by the `ServiceToken` its own
//!    properties carry, so CloudFormation accepts any such name.
//! 4. **Anything else** — `<Org>::<Service>::<Resource>`, a third-party public extension
//!    or a private one — is recognised only once this account's registry holds it, and no
//!    registry WRITER exists yet: `RegisterType`, `ActivateType` and
//!    `PublishType` are all still scaffold stubs with their own issues
//!    (`src/ops/register_type.rs`, `src/ops/activate_type.rs`), so nothing can put such an
//!    extension in [`super::registry`] and a template declaring one is refused. When those
//!    writers land, this is the one place that has to consult the stored registry.
//!
//! The catalogue is NOT the list of types this emulator deploys. A catalogued type with no
//! provisioner is still declared-only (see [`super::provisioning`]), and a catalogued type
//! whose published return values this emulator carries is in
//! [`super::template::IMPLEMENTED_RESOURCE_TYPES`] — a subset of this catalogue. What this
//! module answers is only whether a template may declare the type at all.
//!
//! ## Which operations are held to it
//!
//! The ones that submit a template for DEPLOYMENT: `CreateStack`, `UpdateStack` and
//! `CreateChangeSet`. `ValidateTemplate` is NOT one of them — its documented scope is the
//! body's form ("CloudFormation first checks if the template is valid JSON. If it isn't,
//! CloudFormation checks if the template is valid YAML. If both these checks fail,
//! CloudFormation returns a template validation error"), and a template declaring a type
//! CloudFormation does not recognise is still well-formed JSON or YAML.
//!
//! ## What is NOT held to the catalogue
//!
//! A template that declares a `Transform` this emulator does not process. "CloudFormation
//! processes the template fragments" a macro is given and validates the PROCESSED template,
//! so the types such a template spells may be a macro's input rather than what
//! CloudFormation ends up validating. The familiar case — `AWS::Serverless::*` under the
//! `AWS::Serverless-2016-10-31` transform — IS processed ([`super::sam`] expands it before
//! [`super::template`] reads a resource, so what reaches this catalogue is the concrete
//! types that expansion produced), but every other macro is still unexpanded and
//! [`super::template`] leaves a `Fn::Transform` unevaluated, so holding a transformed
//! template to this catalogue would refuse types the expansion would have produced. Such a
//! template is admitted, and its resources are recorded as declared.

use super::provisioner::appflow_connector_profiles::APPFLOW_CONNECTOR_PROFILE;
use super::provisioner::apigatewayv2_managed_overrides::APIGATEWAYV2_MANAGED_OVERRIDES;
use super::provisioner::apigatewayv2_portal_products::APIGATEWAYV2_PORTAL_PRODUCT;
use super::provisioner::appflow_flows::APPFLOW_FLOW;
use super::provisioner::appintegrations_data_integrations::APPINTEGRATIONS_DATA_INTEGRATION;
use super::provisioner::arc_zonal_shift::{
    ARC_ZONAL_SHIFT_AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS,
    ARC_ZONAL_SHIFT_ZONAL_AUTOSHIFT_CONFIGURATION,
};
use super::provisioner::access_analyzer::{
    ACCESSANALYZER_ANALYZER, ACCESSANALYZER_ARCHIVE_RULE,
};
use super::provisioner::client_vpn::{
    EC2_CLIENT_VPN_AUTHORIZATION_RULE, EC2_CLIENT_VPN_ENDPOINT,
};
use super::provisioner::neptune_relational::{
    NEPTUNE_DB_CLUSTER, NEPTUNE_DB_CLUSTER_PARAMETER_GROUP, NEPTUNE_DB_PARAMETER_GROUP,
    NEPTUNE_DB_SUBNET_GROUP, NEPTUNE_GLOBAL_CLUSTER,
};
use super::provisioner::lake_formation_data_cells_filters::LAKEFORMATION_DATA_CELLS_FILTER;
use super::provisioner::appstream_resources::{
    APPSTREAM_FLEET, APPSTREAM_IMAGE_BUILDER, APPSTREAM_STACK,
    APPSTREAM_STACK_FLEET_ASSOCIATION,
};
use super::provisioner::redshift_event_subscriptions::REDSHIFT_EVENT_SUBSCRIPTION;
use super::provisioner::redshift_snapshot_copy_grants::REDSHIFT_SNAPSHOT_COPY_GRANT;
use super::provisioner::redshift_serverless::{
    REDSHIFT_SERVERLESS_NAMESPACE, REDSHIFT_SERVERLESS_SNAPSHOT, REDSHIFT_SERVERLESS_WORKGROUP,
};
use super::provisioner::ssm_maintenance_windows::{
    SSM_MAINTENANCE_WINDOW_TARGET, SSM_MAINTENANCE_WINDOW_TASK,
};
use super::provisioner::ssm_ops_items::SSM_OPS_ITEM;
use super::provisioner::ssm_resource_policies::SSM_RESOURCE_POLICY;
use super::provisioner::ssm_service_settings::SSM_SERVICE_SETTING;
use super::provisioner::ses_v2_resources::{
    SES_CONFIGURATION_SET_EVENT_DESTINATION, SES_CONTACT_LIST, SES_DEDICATED_IP_POOL,
    SES_MULTI_REGION_ENDPOINT, SES_TENANT, SES_VDM_ATTRIBUTES,
};
use super::provisioner::synthetics_resources::{SYNTHETICS_CANARY, SYNTHETICS_GROUP};
use super::provisioning::sagemaker_studio::SAGEMAKER_SPACE;
use super::provisioning::ec2_ipam::{EC2_IPAM, EC2_IPAM_POOL, EC2_IPAM_SCOPE};
use super::provisioning::s3files_resources::{
    S3FILES_ACCESS_POINT, S3FILES_FILE_SYSTEM, S3FILES_FILE_SYSTEM_POLICY, S3FILES_MOUNT_TARGET,
};
use super::template::{
    DeclaredResource, Template, ACMPCA_CERTIFICATE, ACMPCA_CERTIFICATE_AUTHORITY,
    ACMPCA_CERTIFICATE_AUTHORITY_ACTIVATION, ACMPCA_PERMISSION, AIOPS_INVESTIGATION_GROUP,
    AMPLIFYUIBUILDER_COMPONENT,
    AMPLIFYUIBUILDER_FORM, AMPLIFYUIBUILDER_THEME, AMPLIFY_APP, AMPLIFY_BRANCH,
    APIGATEWAY_ACCOUNT,
    APIGATEWAY_BASE_PATH_MAPPING, APIGATEWAY_DOCUMENTATION_PART,
    APIGATEWAY_DOCUMENTATION_VERSION, APIGATEWAY_DOMAIN_NAME, APIGATEWAY_GATEWAY_RESPONSE,
    APIGATEWAYV2_ROUTING_RULE,
    APPLICATION_SIGNALS_GROUPING_CONFIGURATION, APPLICATION_SIGNALS_INSTRUMENTATION_CONFIG,
    APPLICATION_SIGNALS_SERVICE_LEVEL_OBJECTIVE, BACKUP_GATEWAY_HYPERVISOR,
    BCM_DASHBOARD, BCM_SCHEDULED_REPORT,
    BEDROCK_SESSION,
    BEDROCK_PROMPT, BEDROCK_PROMPT_VERSION, BEDROCK_FLOW_ALIAS, BEDROCK_FLOW_VERSION,
    BEDROCK_APPLICATION_INFERENCE_PROFILE,
    BEDROCK_BLUEPRINT, BEDROCK_DATA_AUTOMATION_LIBRARY, BEDROCK_DATA_AUTOMATION_PROJECT,
    BRAKET_SPENDING_LIMIT,
    CLEANROOMSML_TRAINING_DATASET,
    CLOUDFRONT_CONNECTION_FUNCTION, CLOUDFRONT_CONNECTION_GROUP, CLOUDFRONT_FUNCTION,
    CLOUDFRONT_KEY_VALUE_STORE, CLOUDFRONT_MONITORING_SUBSCRIPTION,
    CLOUDFRONT_REALTIME_LOG_CONFIG, CLOUDFRONT_TRUST_STORE, CLOUDFRONT_VPC_ORIGIN,
    CLOUDHSM_CLUSTER,
    CUSTOMER_PROFILES_DOMAIN, DETECTIVE_GRAPH,
    DIRECT_CONNECT_GATEWAY, DIRECT_CONNECT_RESILIENCY_GROUP,
    DIRECTORY_SERVICE_MICROSOFT_AD, DIRECTORY_SERVICE_SIMPLE_AD,
    DLM_LIFECYCLE_POLICY, ECR_PULL_TIME_UPDATE_EXCLUSION, ECR_SIGNING_CONFIGURATION,
    GAMELIFT_ALIAS, GAMELIFT_BUILD, GAMELIFT_FLEET, GAMELIFT_GAME_SESSION_QUEUE,
    GAMELIFT_LOCATION, GAMELIFT_MATCHMAKING_CONFIGURATION, GAMELIFT_MATCHMAKING_RULE_SET,
    GAMELIFT_SCRIPT,
    GLUE_TABLE_OPTIMIZER,
    HEALTHLAKE_DATA_TRANSFORMATION_PROFILE, HEALTHLAKE_FHIR_DATASTORE,
    IOT_CORE_DEVICE_ADVISOR_SUITE_DEFINITION, MEDIACONVERT_CERTIFICATE_ASSOCIATION,
    IOTSITEWISE_ASSET_MODEL,
    IVS_ENCODER_CONFIGURATION, IVS_INGEST_CONFIGURATION, IVS_PUBLIC_KEY, IVS_STAGE,
    IVS_STORAGE_CONFIGURATION,
    KINESIS_CHANNEL, KINESIS_RESOURCE_POLICY, KINESIS_STREAM_CONSUMER,
    KINESISVIDEO_SIGNALING_CHANNEL, KINESISVIDEO_STREAM,
    LOCATION_API_KEY, LOCATION_GEOFENCE_COLLECTION, LOCATION_MAP, LOCATION_PLACE_INDEX,
    LOCATION_ROUTE_CALCULATOR, LOCATION_TRACKER, LOCATION_TRACKER_CONSUMER,
    MEDIAPACKAGEV2_CHANNEL, MEDIAPACKAGEV2_CHANNEL_GROUP, MEDIAPACKAGEV2_CHANNEL_POLICY,
    MEDIAPACKAGEV2_ORIGIN_ENDPOINT, MEDIAPACKAGEV2_ORIGIN_ENDPOINT_POLICY,
    MSK_CLUSTER_POLICY,
    MWAA_ENVIRONMENT, NEPTUNE_GRAPH_GRAPH,
    NEPTUNE_GRAPH_GRAPH_SNAPSHOT,
    NETWORK_SECURITY_MANAGER_POLICY, NETWORK_SECURITY_MANAGER_RULE,
    NETWORK_SECURITY_MANAGER_SCOPE, NETWORK_SECURITY_MANAGER_TEMPLATE,
    OMICS_RUN_GROUP,
    POLLY_LEXICON,
    RBIN_RULE, SES_EMAIL_IDENTITY, SSM_QUICKSETUP_CONFIGURATION_MANAGER,
    SES_MAILMANAGER_ADDRESS_LIST, SES_MAILMANAGER_ARCHIVE, SES_MAILMANAGER_RELAY,
    SES_MAILMANAGER_RULE_SET, SES_MAILMANAGER_TRAFFIC_POLICY,
    SMSVOICE_CONFIGURATION_SET, SMSVOICE_OPT_OUT_LIST, SMSVOICE_PROTECT_CONFIGURATION,
    SMSVOICE_RCS_AGENT, SMSVOICE_REGISTRATION, SMSVOICE_REGISTRATION_ATTACHMENT,
    SMSVOICE_RESOURCE_POLICY,
    VPCLATTICE_ACCESS_LOG_SUBSCRIPTION, VPCLATTICE_RESOURCE_CONFIGURATION,
    VPCLATTICE_RESOURCE_GATEWAY, VPCLATTICE_SERVICE_NETWORK,
    VPCLATTICE_SERVICE_NETWORK_RESOURCE_ASSOCIATION,
    VPCLATTICE_SERVICE_NETWORK_VPC_ASSOCIATION,
};

/// The namespace Amazon Web Services' own resource types live under: a type spelled with
/// it is recognised exactly when [`AWS_RESOURCE_TYPES`] carries it.
const AWS_NAMESPACE_PREFIX: &str = "AWS::";

/// The namespace of a custom resource: "Custom::*String*", where the name is the author's
/// own.
const CUSTOM_NAMESPACE_PREFIX: &str = "Custom::";

/// The inert record the AWS Cloud Development Kit writes a synthesized stack's version
/// report into: "the CDK collects…the versions of…libraries used…by adding a resource of
/// type `AWS::CDK::Metadata` to the stack" (AWS CDK Developer Guide, "Version reporting"),
/// whose only property is the `Analytics` string that report is encoded into.
pub const CDK_METADATA: &str = "AWS::CDK::Metadata";

/// The resource types CloudFormation SERVES ITSELF: a deployment of one calls no owning
/// service, so there is nothing to register or activate and the resource reference does not
/// publish it among a service's types.
///
/// `AWS::CDK::Metadata` is one: the CDK adds it to every stack it synthesizes unless version
/// reporting is turned off, and CloudFormation accepts and deploys it in any account, which
/// is what lets a stack the CDK produced deploy at all. There is no resource outside the
/// stack for it to be — the version report IS the resource — so it is left declared-only
/// like a catalogued type this emulator provisions nothing for
/// ([`super::provisioning`]): it is recorded under the type the template declared, reaches
/// the deployment's own terminal resource status, takes an `Analytics` change in place and
/// is removed with the stack.
///
/// A LIST, so a further type CloudFormation serves itself is one entry rather than another
/// branch, and [`is_recognized`] is the one place the case is decided.
pub const BUILT_IN_RESOURCE_TYPES: &[&str] = &[CDK_METADATA];

/// The generic spelling of a custom resource, documented beside `Custom::String`: "The
/// resource type name you specify … `AWS::CloudFormation::CustomResource`".
const CLOUDFORMATION_CUSTOM_RESOURCE: &str = "AWS::CloudFormation::CustomResource";

/// How long a custom resource's own name may be: "The resource type name can be up to 60
/// characters" (custom resource reference, `Custom::String`).
const MAX_CUSTOM_RESOURCE_NAME_CHARS: usize = 60;

/// The non-alphanumeric characters a custom resource's name admits: "can include
/// alphanumeric characters and these characters: `_@-`".
const CUSTOM_RESOURCE_NAME_PUNCTUATION: [char; 3] = ['_', '@', '-'];

/// What CloudFormation prefixes a refusal of the template BODY with, as recorded:
/// `Template format error: Unrecognized resource types: [AWS::SWF::Domain]`.
const TEMPLATE_FORMAT_ERROR_PREFIX: &str = "Template format error: ";

/// The resource types a template may declare under the `AWS::` namespace.
///
/// Source: the "AWS resource and property types reference" in the CloudFormation User
/// Guide, which publishes one page per type under its service's namespace; the entries are
/// grouped by that namespace below and spelled exactly as that reference spells them (an
/// `AWS::ECR::PublicRepository` lives in the `ECR` namespace rather than under the ECR
/// Public model's own `cloudFormationName`, because the type is what a template spells —
/// see [`super::template::ECR_PUBLIC_REPOSITORY`]).
///
/// Lookup is a linear scan over `&'static str`s ([`is_published`]), which is what a
/// template's declarations can afford: a template declares at most
/// [`super::template::MAX_RESOURCES_PER_TEMPLATE`] resources, each checked once per
/// submitted body.
///
/// A namespace with no entry here, and an entry this list does not carry, are both
/// unrecognised — the refusal, not the silence, is the point. Adding a type is a one-line
/// change, and a type this emulator grows a provisioner for must be here before a template
/// can declare it.
///
/// The catalogue is a LIST, so it is only as complete as its entries: a type the reference
/// publishes and this list does not carry is refused, which is the restrictive direction of
/// the same rule. That is the deliberate trade — the permissive direction deploys resources
/// real CloudFormation refuses outright — and the remedy for a missing published type is to
/// add it here, in its namespace's group, rather than to weaken the check to a shape test
/// (`AWS::<anything>::<anything>`), which would admit `AWS::SWF::Domain` again.
pub const AWS_RESOURCE_TYPES: &[&str] = &[
    // IAM Access Analyzer. The analyzer the account or the organization is monitored with and
    // the archive rule of one are both created in the owning service (`super::provisioner`):
    // `CreateAnalyzer` and `CreateArchiveRule`.
    ACCESSANALYZER_ANALYZER,
    ACCESSANALYZER_ARCHIVE_RULE,
    // Amazon Web Services Private CA. The certificate authority itself, a certificate one
    // of its CAs issues, the activation of a CA with such a certificate and the permission a
    // CA grants to a service principal are all created in the owning service
    // (`super::provisioner`).
    ACMPCA_CERTIFICATE,
    ACMPCA_CERTIFICATE_AUTHORITY,
    ACMPCA_CERTIFICATE_AUTHORITY_ACTIVATION,
    ACMPCA_PERMISSION,
    // Amazon CloudWatch investigations. An investigation group is the per-Region group that
    // service's own `CreateInvestigationGroup` makes, which `super::provisioner` creates
    // there.
    AIOPS_INVESTIGATION_GROUP,
    // Amazon MQ
    "AWS::AmazonMQ::Broker",
    "AWS::AmazonMQ::Configuration",
    "AWS::AmazonMQ::ConfigurationAssociation",
    // AWS Amplify
    AMPLIFY_APP,
    AMPLIFY_BRANCH,
    "AWS::Amplify::Domain",
    // Amplify UI Builder. The three UI entities of an Amplify app environment are each
    // created in that service (`super::provisioner`), which is also where the middle segment
    // of the type name comes from: its model's own `awsService.cloudFormationName`
    // (`AmplifyUIBuilder`), with the resource segment each entity's own `@cfnResource` name.
    AMPLIFYUIBUILDER_COMPONENT,
    AMPLIFYUIBUILDER_FORM,
    AMPLIFYUIBUILDER_THEME,
    // Amazon API Gateway
    APIGATEWAY_ACCOUNT,
    "AWS::ApiGateway::ApiKey",
    "AWS::ApiGateway::Authorizer",
    APIGATEWAY_BASE_PATH_MAPPING,
    "AWS::ApiGateway::ClientCertificate",
    "AWS::ApiGateway::Deployment",
    APIGATEWAY_DOCUMENTATION_PART,
    APIGATEWAY_DOCUMENTATION_VERSION,
    APIGATEWAY_DOMAIN_NAME,
    APIGATEWAY_GATEWAY_RESPONSE,
    "AWS::ApiGateway::Method",
    "AWS::ApiGateway::Model",
    "AWS::ApiGateway::RequestValidator",
    "AWS::ApiGateway::Resource",
    "AWS::ApiGateway::RestApi",
    "AWS::ApiGateway::Stage",
    "AWS::ApiGateway::UsagePlan",
    "AWS::ApiGateway::UsagePlanKey",
    "AWS::ApiGateway::VpcLink",
    // Amazon API Gateway V2
    "AWS::ApiGatewayV2::Api",
    // The overrides a template states for the stage, route and integration API Gateway
    // MANAGES for such an api, applied to each of them in the owning service
    // (`super::provisioner`) through that resource's own patch.
    APIGATEWAYV2_MANAGED_OVERRIDES,
    "AWS::ApiGatewayV2::ApiMapping",
    "AWS::ApiGatewayV2::Authorizer",
    "AWS::ApiGatewayV2::Deployment",
    "AWS::ApiGatewayV2::DomainName",
    "AWS::ApiGatewayV2::Integration",
    "AWS::ApiGatewayV2::IntegrationResponse",
    "AWS::ApiGatewayV2::Model",
    // The PRODUCT a published developer portal of that control plane presents, created in the
    // owning service (`super::provisioner`) like every other resource of it.
    APIGATEWAYV2_PORTAL_PRODUCT,
    "AWS::ApiGatewayV2::Route",
    "AWS::ApiGatewayV2::RouteResponse",
    // The routing rule of a custom domain name of that control plane, created in the owning
    // service (`super::provisioner`) like the api and the domain name it sits between.
    APIGATEWAYV2_ROUTING_RULE,
    "AWS::ApiGatewayV2::Stage",
    "AWS::ApiGatewayV2::VpcLink",
    // AWS AppConfig
    "AWS::AppConfig::Application",
    "AWS::AppConfig::ConfigurationProfile",
    "AWS::AppConfig::Deployment",
    "AWS::AppConfig::DeploymentStrategy",
    "AWS::AppConfig::Environment",
    "AWS::AppConfig::ExperimentDefinition",
    "AWS::AppConfig::Extension",
    "AWS::AppConfig::ExtensionAssociation",
    "AWS::AppConfig::HostedConfigurationVersion",
    // Amazon AppFlow. The CONNECTOR PROFILE is the instance of a connector a flow reads from
    // or writes to, and the FLOW is the transfer itself; both are created in the owning service
    // (`super::provisioner`): `CreateConnectorProfile` POST /create-connector-profile and
    // `CreateFlow` POST /create-flow.
    APPFLOW_CONNECTOR_PROFILE, // CreateConnectorProfile
    APPFLOW_FLOW,              // CreateFlow
    // Amazon AppIntegrations. The DATA INTEGRATION is the record of a source an application
    // pulls data from, and it is created in the owning service (`super::provisioner`):
    // `CreateDataIntegration` POST /dataIntegrations. The namespace's other published types
    // have no entry yet — a catalogued type with no provisioner deploys as declared-only,
    // which would report a stack resource nothing created.
    APPINTEGRATIONS_DATA_INTEGRATION, // CreateDataIntegration
    // Amazon AppStream 2.0. The four types this emulator creates in that service itself
    // (`super::provisioner::appstream_resources`): the streaming FLEET its `CreateFleet`
    // makes, the STACK users connect through its `CreateStack` makes, the ASSOCIATION between
    // the two its `AssociateFleet` records, and the IMAGE BUILDER its `CreateImageBuilder`
    // launches. The namespace's other published types have no entry yet — a catalogued type
    // with no provisioner deploys as declared-only, which would report a stack resource
    // nothing created.
    APPSTREAM_FLEET,
    APPSTREAM_IMAGE_BUILDER,
    APPSTREAM_STACK,
    APPSTREAM_STACK_FLEET_ASSOCIATION,
    // AWS App Mesh
    "AWS::AppMesh::GatewayRoute",
    "AWS::AppMesh::Mesh",
    "AWS::AppMesh::Route",
    "AWS::AppMesh::VirtualGateway",
    "AWS::AppMesh::VirtualNode",
    "AWS::AppMesh::VirtualRouter",
    "AWS::AppMesh::VirtualService",
    // AWS App Runner
    "AWS::AppRunner::AutoScalingConfiguration",
    "AWS::AppRunner::ObservabilityConfiguration",
    "AWS::AppRunner::Service",
    "AWS::AppRunner::VpcConnector",
    // Application Auto Scaling
    "AWS::ApplicationAutoScaling::ScalableTarget",
    "AWS::ApplicationAutoScaling::ScalingPolicy",
    // Amazon CloudWatch Application Insights: the APPLICATION this emulator creates in that
    // service itself (`super::provisioner`), over the resource group the declaration names.
    crate::state::template::APPLICATION_INSIGHTS_APPLICATION,
    // Amazon CloudWatch Application Signals. The three types this emulator creates in that
    // service itself (`super::provisioner`): the service level objective its
    // `CreateServiceLevelObjective` makes, the one grouping configuration per account its
    // `PutGroupingConfiguration` keeps, and the dynamic instrumentation point its
    // `CreateInstrumentationConfiguration` records. The namespace's other published types have
    // no entry yet — a catalogued type with no provisioner deploys as declared-only, which
    // would report a stack resource nothing created.
    APPLICATION_SIGNALS_SERVICE_LEVEL_OBJECTIVE,
    APPLICATION_SIGNALS_GROUPING_CONFIGURATION,
    APPLICATION_SIGNALS_INSTRUMENTATION_CONFIG,
    // AWS AppSync
    crate::state::template::APPSYNC_API,
    crate::state::template::APPSYNC_API_CACHE,
    "AWS::AppSync::ApiKey",
    crate::state::template::APPSYNC_CHANNEL_NAMESPACE,
    "AWS::AppSync::DataSource",
    crate::state::provisioning::appsync_domain_names::APPSYNC_DOMAIN_NAME,
    crate::state::provisioning::appsync_domain_names::APPSYNC_DOMAIN_NAME_API_ASSOCIATION,
    "AWS::AppSync::FunctionConfiguration",
    "AWS::AppSync::GraphQLApi",
    "AWS::AppSync::GraphQLSchema",
    "AWS::AppSync::Resolver",
    crate::state::template::APPSYNC_SOURCE_API_ASSOCIATION,
    crate::state::template::APPSYNC_TYPE,
    // Amazon Application Recovery Controller's ZONAL SHIFT plane. Both types this emulator
    // applies through that service itself (`super::provisioner`): the practice run
    // configuration and zonal autoshift status it holds for one managed resource, and the one
    // autoshift observer notification setting an account and Region hold.
    ARC_ZONAL_SHIFT_ZONAL_AUTOSHIFT_CONFIGURATION,
    ARC_ZONAL_SHIFT_AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS,
    // Amazon Athena
    crate::state::provisioning::athena_resources::ATHENA_CAPACITY_RESERVATION,
    "AWS::Athena::DataCatalog",
    "AWS::Athena::NamedQuery",
    // The statement a stack prepares for the queries of one workgroup, created in Amazon
    // Athena itself (`crate::state::provisioning::athena_resources`):
    // `CreatePreparedStatement`.
    crate::state::provisioning::athena_resources::ATHENA_PREPARED_STATEMENT,
    "AWS::Athena::WorkGroup",
    // Amazon EC2 Auto Scaling
    "AWS::AutoScaling::AutoScalingGroup",
    "AWS::AutoScaling::LaunchConfiguration",
    "AWS::AutoScaling::LifecycleHook",
    "AWS::AutoScaling::ScalingPolicy",
    "AWS::AutoScaling::ScheduledAction",
    "AWS::AutoScaling::WarmPool",
    // AWS Backup
    "AWS::Backup::BackupPlan",
    "AWS::Backup::BackupSelection",
    "AWS::Backup::BackupVault",
    // AWS Backup Gateway. A hypervisor is the on-premises host that service's own
    // `ImportHypervisorConfiguration` connects to, which `super::provisioner` imports there.
    BACKUP_GATEWAY_HYPERVISOR,
    // AWS Batch
    "AWS::Batch::ComputeEnvironment",
    "AWS::Batch::ConsumableResource",
    "AWS::Batch::JobDefinition",
    "AWS::Batch::JobQueue",
    "AWS::Batch::QuotaShare",
    "AWS::Batch::SchedulingPolicy",
    "AWS::Batch::ServiceEnvironment",
    // Billing and Cost Management Dashboards. The dashboard and the scheduled report on one
    // are both created in the owning service (`super::provisioner`): `CreateDashboard` and
    // `CreateScheduledReport`.
    BCM_DASHBOARD,
    BCM_SCHEDULED_REPORT,
    // Amazon Bedrock
    "AWS::Bedrock::Agent",
    "AWS::Bedrock::AgentAlias",
    "AWS::Bedrock::DataSource",
    "AWS::Bedrock::Flow",
    "AWS::Bedrock::Guardrail",
    "AWS::Bedrock::KnowledgeBase",
    // The rest of Amazon Bedrock Agent's AUTHORING surface, each created in that build-time
    // control plane by its own API (`super::provisioner`): the prompt of the prompt library
    // (`CreatePrompt`), an immutable version of one (`CreatePromptVersion`), a version of a flow
    // (`CreateFlowVersion`) and the alias that points at one (`CreateFlowAlias`).
    BEDROCK_PROMPT,
    BEDROCK_PROMPT_VERSION,
    BEDROCK_FLOW_VERSION,
    BEDROCK_FLOW_ALIAS,
    // The three resources of Amazon Bedrock DATA AUTOMATION's build-time control plane, each
    // created there by its own API (`super::provisioner`): `CreateBlueprint`,
    // `CreateDataAutomationProject` and `CreateDataAutomationLibrary`.
    BEDROCK_BLUEPRINT,
    BEDROCK_DATA_AUTOMATION_LIBRARY,
    BEDROCK_DATA_AUTOMATION_PROJECT,
    // The SESSION of the Bedrock Agent RUNTIME plane, whose `CreateSession` a stack's
    // deployment mints one through (`super::provisioner`).
    BEDROCK_SESSION,
    // The APPLICATION INFERENCE PROFILE of Amazon Bedrock's own control plane, which a
    // stack's deployment creates there through that service's own `CreateInferenceProfile`
    // (`super::provisioner`).
    BEDROCK_APPLICATION_INFERENCE_PROFILE,
    // Amazon Bedrock AgentCore — every type that control plane's own CloudFormation registry
    // publishes, each really created there by its own API (`super::provisioner`), and each
    // carrying the published return values this emulator computes
    // (`super::template::IMPLEMENTED_RESOURCE_TYPES`) bar the RESOURCE POLICY, which is a
    // document attached to another resource and publishes none.
    "AWS::BedrockAgentCore::Browser",
    crate::state::provisioner::BEDROCK_AGENTCORE_BROWSER_CUSTOM,
    crate::state::provisioner::BEDROCK_AGENTCORE_BROWSER_PROFILE,
    "AWS::BedrockAgentCore::CodeInterpreter",
    crate::state::provisioner::BEDROCK_AGENTCORE_CONFIGURATION_BUNDLE,
    crate::state::provisioner::BEDROCK_AGENTCORE_CONSENT_PORTAL,
    crate::state::provisioner::BEDROCK_AGENTCORE_DATASET,
    crate::state::provisioner::BEDROCK_AGENTCORE_EVALUATOR,
    "AWS::BedrockAgentCore::Gateway",
    crate::state::provisioner::BEDROCK_AGENTCORE_GATEWAY_RATE_LIMIT,
    crate::state::provisioner::BEDROCK_AGENTCORE_GATEWAY_RULE,
    crate::state::provisioner::BEDROCK_AGENTCORE_GATEWAY_TARGET,
    "AWS::BedrockAgentCore::Memory",
    crate::state::provisioner::BEDROCK_AGENTCORE_OAUTH2_CREDENTIAL_PROVIDER,
    crate::state::provisioner::BEDROCK_AGENTCORE_ONLINE_EVALUATION_CONFIG,
    crate::state::provisioner::BEDROCK_AGENTCORE_POLICY,
    crate::state::provisioner::BEDROCK_AGENTCORE_POLICY_ENGINE,
    crate::state::provisioner::BEDROCK_AGENTCORE_RESOURCE_POLICY,
    "AWS::BedrockAgentCore::Runtime",
    crate::state::provisioner::BEDROCK_AGENTCORE_RUNTIME_ENDPOINT,
    "AWS::BedrockAgentCore::WorkloadIdentity",
    // Amazon Braket. A spending limit is the cost control that service's own
    // `CreateSpendingLimit` makes for a quantum device, which `super::provisioner` creates
    // there.
    BRAKET_SPENDING_LIMIT,
    // AWS Budgets
    "AWS::Budgets::Budget",
    // Amazon Keyspaces (for Apache Cassandra)
    "AWS::Cassandra::Keyspace",
    "AWS::Cassandra::Table",
    // AWS Cost Explorer
    "AWS::CE::AnomalyMonitor",
    "AWS::CE::AnomalySubscription",
    // AWS Certificate Manager
    "AWS::CertificateManager::Account",
    "AWS::CertificateManager::AcmeEndpoint",
    "AWS::CertificateManager::Certificate",
    // Clean Rooms ML. A training dataset is the metadata record that service's own
    // `CreateTrainingDataset` makes for a Glue table, which `super::provisioner` creates
    // there; a configured model algorithm is the container configuration a custom model is
    // trained with, and its ASSOCIATION makes one available inside a collaboration through a
    // membership — both created in that service by `super::provisioner` too.
    CLEANROOMSML_TRAINING_DATASET,
    crate::state::provisioner::cleanrooms_estate::CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM,
    crate::state::provisioner::cleanrooms_estate::CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION,
    // AWS Clean Rooms. A collaboration is "the multi-party data share environment" that
    // service's own `CreateCollaboration` makes, and a MEMBERSHIP is one account's
    // participation in one; `super::provisioner` creates each there. (The other published
    // types of this namespace are not here yet: a catalogued type with no provisioner would
    // deploy as declared-only, and a client that deployed one would read nothing back from
    // the service that is supposed to own it.)
    crate::state::provisioner::cleanrooms_estate::CLEANROOMS_COLLABORATION,
    crate::state::provisioner::cleanrooms_estate::CLEANROOMS_MEMBERSHIP,
    // AWS CloudFormation's own types, including the generic custom resource and the
    // registry's own records.
    CLOUDFORMATION_CUSTOM_RESOURCE,
    // The two Hook types a template may declare a Hook itself with, beside the registry
    // records below: a Guard Hook, which evaluates CloudFormation Guard rules against a
    // stack operation's targets, and a Lambda Hook, which hands those targets to a function
    // (the two Hook kinds the CloudFormation Hooks documentation publishes, and the two this
    // registry's own public catalogue holds —
    // [`crate::state::registry::PUBLIC_EXTENSION_CATALOG`]).
    "AWS::CloudFormation::GuardHook",
    "AWS::CloudFormation::HookDefaultVersion",
    "AWS::CloudFormation::HookTypeConfig",
    "AWS::CloudFormation::HookVersion",
    "AWS::CloudFormation::LambdaHook",
    "AWS::CloudFormation::Macro",
    "AWS::CloudFormation::ModuleDefaultVersion",
    "AWS::CloudFormation::ModuleVersion",
    "AWS::CloudFormation::PublicTypeVersion",
    "AWS::CloudFormation::Publisher",
    "AWS::CloudFormation::ResourceDefaultVersion",
    "AWS::CloudFormation::ResourceVersion",
    "AWS::CloudFormation::Stack",
    "AWS::CloudFormation::StackSet",
    "AWS::CloudFormation::TypeActivation",
    "AWS::CloudFormation::WaitCondition",
    "AWS::CloudFormation::WaitConditionHandle",
    // Amazon CloudFront
    "AWS::CloudFront::CachePolicy",
    "AWS::CloudFront::CloudFrontOriginAccessIdentity",
    CLOUDFRONT_CONNECTION_FUNCTION,
    CLOUDFRONT_CONNECTION_GROUP,
    "AWS::CloudFront::Distribution",
    CLOUDFRONT_FUNCTION,
    "AWS::CloudFront::KeyGroup",
    CLOUDFRONT_KEY_VALUE_STORE,
    CLOUDFRONT_MONITORING_SUBSCRIPTION,
    "AWS::CloudFront::OriginAccessControl",
    "AWS::CloudFront::OriginRequestPolicy",
    "AWS::CloudFront::PublicKey",
    CLOUDFRONT_REALTIME_LOG_CONFIG,
    "AWS::CloudFront::ResponseHeadersPolicy",
    CLOUDFRONT_TRUST_STORE,
    CLOUDFRONT_VPC_ORIGIN,
    // AWS CloudHSM
    CLOUDHSM_CLUSTER,
    // AWS CloudTrail
    "AWS::CloudTrail::EventDataStore",
    "AWS::CloudTrail::Trail",
    // Amazon CloudWatch
    "AWS::CloudWatch::Alarm",
    "AWS::CloudWatch::AnomalyDetector",
    "AWS::CloudWatch::CompositeAlarm",
    "AWS::CloudWatch::Dashboard",
    "AWS::CloudWatch::MetricStream",
    // AWS CodeArtifact
    "AWS::CodeArtifact::Domain",
    crate::state::provisioner::codeartifact_package_groups::CODEARTIFACT_PACKAGE_GROUP,
    "AWS::CodeArtifact::Repository",
    // AWS CodeBuild
    "AWS::CodeBuild::Fleet",
    "AWS::CodeBuild::Project",
    "AWS::CodeBuild::ReportGroup",
    "AWS::CodeBuild::SourceCredential",
    // AWS CodeCommit
    "AWS::CodeCommit::Repository",
    // AWS CodeDeploy
    "AWS::CodeDeploy::Application",
    "AWS::CodeDeploy::DeploymentConfig",
    "AWS::CodeDeploy::DeploymentGroup",
    // AWS CodePipeline
    "AWS::CodePipeline::CustomActionType",
    "AWS::CodePipeline::Pipeline",
    "AWS::CodePipeline::Webhook",
    // Amazon Cognito: the whole published group. Each entry is followed by the operation
    // of the owning service's own model in this checkout that deploying it calls — the
    // cross-check that the type names a resource one of the two Amazon Cognito APIs really
    // creates (`cognito-identity` for the three identity-pool types, `cognito-idp` for the
    // user-pool ones).
    "AWS::Cognito::IdentityPool", // CreateIdentityPool
    "AWS::Cognito::IdentityPoolPrincipalTag", // SetPrincipalTagAttributeMap
    "AWS::Cognito::IdentityPoolRoleAttachment", // SetIdentityPoolRoles
    "AWS::Cognito::LogDeliveryConfiguration", // SetLogDeliveryConfiguration
    "AWS::Cognito::ManagedLoginBranding", // CreateManagedLoginBranding
    "AWS::Cognito::UserPool",       // CreateUserPool
    "AWS::Cognito::UserPoolClient", // CreateUserPoolClient
    "AWS::Cognito::UserPoolDomain", // CreateUserPoolDomain
    "AWS::Cognito::UserPoolGroup",  // CreateGroup
    "AWS::Cognito::UserPoolIdentityProvider", // CreateIdentityProvider
    "AWS::Cognito::UserPoolResourceServer", // CreateResourceServer
    "AWS::Cognito::UserPoolRiskConfigurationAttachment", // SetRiskConfiguration
    "AWS::Cognito::UserPoolUICustomizationAttachment", // SetUICustomization
    "AWS::Cognito::UserPoolUser",   // AdminCreateUser
    "AWS::Cognito::UserPoolUserToGroupAttachment", // AdminAddUserToGroup
    // Amazon Connect
    "AWS::Connect::ContactFlow",
    "AWS::Connect::HoursOfOperation",
    "AWS::Connect::Instance",
    "AWS::Connect::Queue",
    "AWS::Connect::QuickConnect",
    "AWS::Connect::RoutingProfile",
    "AWS::Connect::User",
    "AWS::Connect::UserHierarchyGroup",
    // AWS Config
    "AWS::Config::AggregationAuthorization",
    "AWS::Config::ConfigRule",
    "AWS::Config::ConfigurationAggregator",
    "AWS::Config::ConfigurationRecorder",
    "AWS::Config::ConformancePack",
    "AWS::Config::DeliveryChannel",
    // Amazon Connect Customer Profiles. The DOMAIN is the container every other resource of
    // that service hangs off, and it is created in the owning service
    // (`super::provisioner`): `CreateDomain` POST /domains/{DomainName}. The namespace's
    // other published types have no entry yet — a catalogued type with no provisioner deploys
    // as declared-only, which would report a stack resource nothing created.
    CUSTOMER_PROFILES_DOMAIN, // CreateDomain
    // AWS Glue DataBrew
    "AWS::DataBrew::Dataset",
    "AWS::DataBrew::Job",
    "AWS::DataBrew::Project",
    "AWS::DataBrew::Recipe",
    "AWS::DataBrew::Ruleset",
    "AWS::DataBrew::Schedule",
    // AWS DataSync
    "AWS::DataSync::Agent",
    "AWS::DataSync::LocationEFS",
    "AWS::DataSync::LocationFSxWindows",
    "AWS::DataSync::LocationNFS",
    "AWS::DataSync::LocationS3",
    "AWS::DataSync::LocationSMB",
    "AWS::DataSync::Task",
    // Amazon DynamoDB Accelerator
    "AWS::DAX::Cluster",
    "AWS::DAX::ParameterGroup",
    "AWS::DAX::SubnetGroup",
    // Amazon Detective. The behavior graph itself is created in the owning service
    // (`super::provisioner::detective_graphs`): Detective's own `CreateGraph` makes it and
    // draws the ARN the stack publishes.
    DETECTIVE_GRAPH,
    "AWS::Detective::MemberInvitation",
    // AWS Direct Connect. The gateway that connects a set of virtual interfaces to virtual
    // private gateways, and the resiliency group that manages a set of connections as one
    // unit, are both created in the owning service (`super::provisioner`).
    DIRECT_CONNECT_GATEWAY,
    DIRECT_CONNECT_RESILIENCY_GROUP,
    // AWS Directory Service. Both directory types are created in the owning service
    // (`super::provisioner`): `CreateMicrosoftAD` makes an AWS Managed Microsoft AD directory
    // and `CreateDirectory` a Simple AD one.
    DIRECTORY_SERVICE_MICROSOFT_AD,
    DIRECTORY_SERVICE_SIMPLE_AD,
    // Amazon Data Lifecycle Manager. The lifecycle policy itself is created in the owning
    // service (`super::provisioner::dlm_lifecycle_policies`).
    DLM_LIFECYCLE_POLICY,
    // AWS Database Migration Service
    "AWS::DMS::Certificate",
    "AWS::DMS::Endpoint",
    "AWS::DMS::EventSubscription",
    "AWS::DMS::ReplicationInstance",
    "AWS::DMS::ReplicationSubnetGroup",
    "AWS::DMS::ReplicationTask",
    // Amazon DocumentDB
    "AWS::DocDB::DBCluster",
    "AWS::DocDB::DBClusterParameterGroup",
    "AWS::DocDB::DBInstance",
    "AWS::DocDB::DBSubnetGroup",
    // Amazon DynamoDB
    "AWS::DynamoDB::GlobalTable",
    "AWS::DynamoDB::Table",
    // Amazon EC2
    // The two Client VPN types are the endpoint AWS Client VPN terminates sessions at and an
    // ingress authorization rule of one, both created in that service
    // (`super::provisioner::client_vpn`).
    EC2_CLIENT_VPN_AUTHORIZATION_RULE,
    EC2_CLIENT_VPN_ENDPOINT,
    "AWS::EC2::CustomerGateway",
    "AWS::EC2::DHCPOptions",
    "AWS::EC2::EC2Fleet",
    "AWS::EC2::EIP",
    "AWS::EC2::EIPAssociation",
    "AWS::EC2::EgressOnlyInternetGateway",
    "AWS::EC2::FlowLog",
    "AWS::EC2::Host",
    // Amazon VPC IPAM: the IPAM, a scope of one and a pool in a scope, all three created in
    // Amazon EC2 itself (`super::provisioning::ec2_ipam`).
    EC2_IPAM,
    EC2_IPAM_POOL,
    EC2_IPAM_SCOPE,
    "AWS::EC2::Instance",
    "AWS::EC2::InternetGateway",
    "AWS::EC2::KeyPair",
    "AWS::EC2::LaunchTemplate",
    "AWS::EC2::NatGateway",
    "AWS::EC2::NetworkAcl",
    "AWS::EC2::NetworkAclEntry",
    "AWS::EC2::NetworkInterface",
    "AWS::EC2::NetworkInterfaceAttachment",
    "AWS::EC2::PlacementGroup",
    "AWS::EC2::PrefixList",
    "AWS::EC2::Route",
    "AWS::EC2::RouteTable",
    "AWS::EC2::SecurityGroup",
    "AWS::EC2::SecurityGroupEgress",
    "AWS::EC2::SecurityGroupIngress",
    "AWS::EC2::SpotFleet",
    "AWS::EC2::Subnet",
    "AWS::EC2::SubnetNetworkAclAssociation",
    "AWS::EC2::SubnetRouteTableAssociation",
    "AWS::EC2::TransitGateway",
    "AWS::EC2::TransitGatewayAttachment",
    "AWS::EC2::TransitGatewayConnect",
    "AWS::EC2::TransitGatewayMulticastDomain",
    "AWS::EC2::TransitGatewayMulticastDomainAssociation",
    "AWS::EC2::TransitGatewayMulticastGroupMember",
    "AWS::EC2::TransitGatewayMulticastGroupSource",
    "AWS::EC2::TransitGatewayPeeringAttachment",
    "AWS::EC2::TransitGatewayRoute",
    "AWS::EC2::TransitGatewayRouteTable",
    "AWS::EC2::TransitGatewayRouteTableAssociation",
    "AWS::EC2::TransitGatewayRouteTablePropagation",
    "AWS::EC2::TransitGatewayVpcAttachment",
    "AWS::EC2::VPC",
    "AWS::EC2::VPCCidrBlock",
    "AWS::EC2::VPCDHCPOptionsAssociation",
    "AWS::EC2::VPCEndpoint",
    "AWS::EC2::VPCEndpointService",
    "AWS::EC2::VPCGatewayAttachment",
    "AWS::EC2::VPCPeeringConnection",
    "AWS::EC2::VPNConnection",
    "AWS::EC2::VPNGateway",
    "AWS::EC2::Volume",
    "AWS::EC2::VolumeAttachment",
    // Amazon ECR, private registry and public gallery
    "AWS::ECR::PublicRepository",
    "AWS::ECR::PullThroughCacheRule",
    // ONE entry of the private registry's pull-time-update exclusion list: the IAM principal
    // Amazon ECR records no image pull time for, registered in that registry itself
    // (`super::provisioner`).
    ECR_PULL_TIME_UPDATE_EXCLUSION,
    "AWS::ECR::RegistryPolicy",
    "AWS::ECR::ReplicationConfiguration",
    "AWS::ECR::Repository",
    // The signing configuration of that private registry, which this emulator creates in
    // Amazon ECR itself (`super::provisioner`) through the call documented to create or update
    // it.
    ECR_SIGNING_CONFIGURATION,
    // Amazon ECS
    "AWS::ECS::CapacityProvider",
    "AWS::ECS::Cluster",
    "AWS::ECS::ClusterCapacityProviderAssociations",
    "AWS::ECS::PrimaryTaskSet",
    "AWS::ECS::Service",
    "AWS::ECS::TaskDefinition",
    "AWS::ECS::TaskSet",
    // Amazon EFS
    "AWS::EFS::AccessPoint",
    "AWS::EFS::FileSystem",
    "AWS::EFS::MountTarget",
    // Amazon EKS
    "AWS::EKS::AccessEntry",
    "AWS::EKS::Addon",
    "AWS::EKS::Cluster",
    "AWS::EKS::FargateProfile",
    "AWS::EKS::IdentityProviderConfig",
    "AWS::EKS::Nodegroup",
    "AWS::EKS::PodIdentityAssociation",
    // Amazon EMR
    "AWS::EMR::Cluster",
    "AWS::EMR::InstanceFleetConfig",
    "AWS::EMR::InstanceGroupConfig",
    "AWS::EMR::SecurityConfiguration",
    "AWS::EMR::Step",
    "AWS::EMR::Studio",
    "AWS::EMR::StudioSessionMapping",
    // Amazon EMR Serverless
    "AWS::EMRServerless::Application",
    // Amazon ElastiCache
    "AWS::ElastiCache::CacheCluster",
    "AWS::ElastiCache::ParameterGroup",
    "AWS::ElastiCache::ReplicationGroup",
    "AWS::ElastiCache::SecurityGroup",
    "AWS::ElastiCache::ServerlessCache",
    "AWS::ElastiCache::SubnetGroup",
    "AWS::ElastiCache::User",
    "AWS::ElastiCache::UserGroup",
    // AWS Elastic Beanstalk
    "AWS::ElasticBeanstalk::Application",
    "AWS::ElasticBeanstalk::ApplicationVersion",
    "AWS::ElasticBeanstalk::ConfigurationTemplate",
    "AWS::ElasticBeanstalk::Environment",
    // Elastic Load Balancing, classic and v2
    "AWS::ElasticLoadBalancing::LoadBalancer",
    "AWS::ElasticLoadBalancingV2::Listener",
    "AWS::ElasticLoadBalancingV2::ListenerCertificate",
    "AWS::ElasticLoadBalancingV2::ListenerRule",
    "AWS::ElasticLoadBalancingV2::LoadBalancer",
    "AWS::ElasticLoadBalancingV2::TargetGroup",
    "AWS::ElasticLoadBalancingV2::TrustStore",
    // Amazon OpenSearch Service's predecessor
    "AWS::Elasticsearch::Domain",
    // Amazon EventBridge
    "AWS::Events::ApiDestination",
    "AWS::Events::Archive",
    "AWS::Events::Connection",
    // The GLOBAL ENDPOINT a pair of event buses is published behind, created in EventBridge
    // itself (`super::provisioner`): `CreateEndpoint` makes it, and `Fn::GetAtt` reads the
    // address and the state that service reports for it.
    "AWS::Events::Endpoint",
    "AWS::Events::EventBus",
    "AWS::Events::EventBusPolicy",
    "AWS::Events::Rule",
    // AWS Fault Injection Service
    "AWS::FIS::ExperimentTemplate",
    // Amazon FSx
    "AWS::FSx::FileSystem",
    // Amazon GameLift Servers. The custom game server BUILD and the Realtime SCRIPT a
    // template ships game code as are both created in the owning service
    // (`super::provisioner`), from the Amazon S3 storage location the declaration names; the
    // six game-hosting ESTATE types beside them — the routing ALIAS, a custom LOCATION, a
    // hosting FLEET, a game session QUEUE, a matchmaking RULE SET and a matchmaking
    // CONFIGURATION — are created there too (`super::provisioner::gamelift_estate`).
    GAMELIFT_ALIAS,
    GAMELIFT_BUILD,
    GAMELIFT_FLEET,
    GAMELIFT_GAME_SESSION_QUEUE,
    GAMELIFT_LOCATION,
    GAMELIFT_MATCHMAKING_CONFIGURATION,
    GAMELIFT_MATCHMAKING_RULE_SET,
    GAMELIFT_SCRIPT,
    // AWS Global Accelerator
    "AWS::GlobalAccelerator::Accelerator",
    "AWS::GlobalAccelerator::EndpointGroup",
    "AWS::GlobalAccelerator::Listener",
    // AWS Glue
    "AWS::Glue::Classifier",
    "AWS::Glue::Connection",
    "AWS::Glue::Crawler",
    "AWS::Glue::Database",
    "AWS::Glue::Job",
    "AWS::Glue::Partition",
    "AWS::Glue::Registry",
    "AWS::Glue::Schema",
    "AWS::Glue::SecurityConfiguration",
    "AWS::Glue::Table",
    // The optimizer of one of those tables, created in AWS Glue itself
    // (`super::provisioner`): the compaction, retention or orphan-file-deletion optimizer a
    // template declares on an open-table-format table.
    GLUE_TABLE_OPTIMIZER,
    "AWS::Glue::Trigger",
    "AWS::Glue::Workflow",
    // Amazon Managed Grafana — the type a workspace is declared as
    // (`super::provisioner` creates it in that service).
    "AWS::Grafana::Workspace",
    // Amazon GuardDuty
    "AWS::GuardDuty::Detector",
    "AWS::GuardDuty::Filter",
    "AWS::GuardDuty::IPSet",
    "AWS::GuardDuty::Master",
    "AWS::GuardDuty::Member",
    "AWS::GuardDuty::ThreatIntelSet",
    // AWS HealthLake. The FHIR data store and the data transformation profile are both
    // created in the owning service (`super::provisioner::healthlake_resources`), which mints
    // each resource's own identifier.
    HEALTHLAKE_DATA_TRANSFORMATION_PROFILE,
    HEALTHLAKE_FHIR_DATASTORE,
    // AWS IAM — the catalogue the capability rule draws on too
    // (`super::template::required_capabilities`).
    "AWS::IAM::AccessKey",
    "AWS::IAM::Group",
    "AWS::IAM::GroupPolicy",
    "AWS::IAM::InstanceProfile",
    "AWS::IAM::ManagedPolicy",
    "AWS::IAM::OIDCProvider",
    "AWS::IAM::Policy",
    "AWS::IAM::Role",
    "AWS::IAM::RolePolicy",
    "AWS::IAM::SAMLProvider",
    "AWS::IAM::ServerCertificate",
    "AWS::IAM::ServiceLinkedRole",
    "AWS::IAM::User",
    "AWS::IAM::UserPolicy",
    "AWS::IAM::UserToGroupAddition",
    "AWS::IAM::VirtualMFADevice",
    // AWS IoT
    "AWS::IoT::Authorizer",
    "AWS::IoT::Certificate",
    "AWS::IoT::Policy",
    "AWS::IoT::PolicyPrincipalAttachment",
    "AWS::IoT::ProvisioningTemplate",
    "AWS::IoT::RoleAlias",
    "AWS::IoT::Thing",
    "AWS::IoT::ThingPrincipalAttachment",
    "AWS::IoT::TopicRule",
    // AWS IoT Core Device Advisor. A suite definition is the test suite that service's own
    // `CreateSuiteDefinition` records, which `super::provisioner` creates there.
    IOT_CORE_DEVICE_ADVISOR_SUITE_DEFINITION,
    // AWS IoT SiteWise. An asset model is the standardized definition every asset of a kind is
    // created from, which `super::provisioner` creates in that service itself through its own
    // `CreateAssetModel`. The namespace's other published types have no entry yet — a
    // catalogued type with no provisioner deploys as declared-only, which would report a stack
    // resource nothing created.
    IOTSITEWISE_ASSET_MODEL,
    // AWS Key Management Service
    "AWS::KMS::Alias",
    "AWS::KMS::Key",
    "AWS::KMS::ReplicaKey",
    // Amazon Interactive Video Service
    "AWS::IVS::Channel",
    "AWS::IVS::PlaybackKeyPair",
    "AWS::IVS::RecordingConfiguration",
    "AWS::IVS::StreamKey",
    // Amazon IVS real-time streaming (stages). The encoder configuration, the public key, the
    // stage, the ingest configuration and the storage configuration are each created in the
    // owning service (`super::provisioner`), which is the real-time control plane that
    // publishes resource types under this same `IVS` namespace (its model's own
    // `awsService.cloudFormationName`).
    IVS_ENCODER_CONFIGURATION,
    IVS_PUBLIC_KEY,
    IVS_STAGE,
    IVS_INGEST_CONFIGURATION,
    IVS_STORAGE_CONFIGURATION,
    // Amazon Kendra
    "AWS::Kendra::DataSource",
    "AWS::Kendra::Faq",
    "AWS::Kendra::Index",
    // Amazon Kinesis Data Streams and Managed Service for Apache Flink. The data stream, the
    // delivery channel, the enhanced-fan-out consumer and the resource-based policy are each
    // created in the owning service (`super::provisioner`), which publishes resource types
    // under this namespace.
    "AWS::Kinesis::Stream",
    KINESIS_CHANNEL,
    KINESIS_RESOURCE_POLICY,
    KINESIS_STREAM_CONSUMER,
    "AWS::KinesisAnalyticsV2::Application",
    // Amazon Kinesis Video Streams. The video stream and the WebRTC signaling channel are both
    // created in the owning service (`super::provisioner`), which is what that namespace
    // publishes resource types for.
    KINESISVIDEO_STREAM,
    KINESISVIDEO_SIGNALING_CHANNEL,
    // Amazon Data Firehose
    "AWS::KinesisFirehose::DeliveryStream",
    // AWS Lake Formation
    "AWS::LakeFormation::DataLakeSettings",
    // The cell-level filter on a Data Catalog table, created in the owning service
    // (`super::provisioner`), which keys one by the catalog, the database, the table and the
    // filter's own name.
    LAKEFORMATION_DATA_CELLS_FILTER,
    "AWS::LakeFormation::Permissions",
    "AWS::LakeFormation::PrincipalPermissions",
    "AWS::LakeFormation::Resource",
    // AWS Lambda
    "AWS::Lambda::Alias",
    "AWS::Lambda::CodeSigningConfig",
    "AWS::Lambda::EventInvokeConfig",
    "AWS::Lambda::EventSourceMapping",
    "AWS::Lambda::Function",
    "AWS::Lambda::LayerVersion",
    "AWS::Lambda::LayerVersionPermission",
    "AWS::Lambda::Permission",
    "AWS::Lambda::Url",
    "AWS::Lambda::Version",
    // Amazon Lex
    "AWS::Lex::Bot",
    "AWS::Lex::BotAlias",
    "AWS::Lex::BotVersion",
    "AWS::Lex::ResourcePolicy",
    // Amazon Location Service. Every one of these is created in the owning service
    // (`super::provisioner::location_resources`), which keys a resource by the name its
    // declaration states; the API KEY is the credential a browser client presents instead of
    // signing its calls, and the TRACKER CONSUMER is the association between a tracker and the
    // geofence collection that evaluates the positions written to it.
    LOCATION_API_KEY,
    LOCATION_GEOFENCE_COLLECTION,
    LOCATION_MAP,
    LOCATION_PLACE_INDEX,
    LOCATION_ROUTE_CALCULATOR,
    LOCATION_TRACKER,
    LOCATION_TRACKER_CONSUMER,
    // Amazon CloudWatch Logs
    "AWS::Logs::Destination",
    "AWS::Logs::LogGroup",
    "AWS::Logs::LogStream",
    "AWS::Logs::MetricFilter",
    "AWS::Logs::QueryDefinition",
    "AWS::Logs::ResourcePolicy",
    "AWS::Logs::SubscriptionFilter",
    // Amazon MSK
    "AWS::MSK::BatchScramSecret",
    "AWS::MSK::Cluster",
    // The resource-based policy on such a cluster, attached in the owning service
    // (`super::provisioner`), which keys it by the cluster its declaration names.
    MSK_CLUSTER_POLICY,
    "AWS::MSK::Configuration",
    "AWS::MSK::Replicator",
    "AWS::MSK::ServerlessCluster",
    "AWS::MSK::VpcConnection",
    // Amazon Managed Workflows for Apache Airflow. The environment itself is created in the
    // owning service (`super::provisioner`), which is the one resource type that namespace
    // publishes.
    MWAA_ENVIRONMENT,
    // Amazon Macie
    "AWS::Macie::AllowList",
    "AWS::Macie::CustomDataIdentifier",
    "AWS::Macie::FindingsFilter",
    "AWS::Macie::Session",
    // AWS Elemental MediaConvert, MediaLive and MediaPackage. The certificate association
    // is the trust between an ACM certificate and the account's MediaConvert service, made
    // in the owning service (`super::provisioner`).
    MEDIACONVERT_CERTIFICATE_ASSOCIATION,
    "AWS::MediaConvert::JobTemplate",
    "AWS::MediaConvert::Preset",
    "AWS::MediaConvert::Queue",
    "AWS::MediaLive::Channel",
    "AWS::MediaLive::Input",
    "AWS::MediaLive::InputSecurityGroup",
    "AWS::MediaPackage::Channel",
    "AWS::MediaPackage::OriginEndpoint",
    // AWS Elemental MediaPackage v2. All five are created in the owning service
    // (`super::provisioner`): `CreateChannelGroup`, `CreateChannel`, `PutChannelPolicy`,
    // `CreateOriginEndpoint` and `PutOriginEndpointPolicy`.
    MEDIAPACKAGEV2_CHANNEL_GROUP,
    MEDIAPACKAGEV2_CHANNEL,
    MEDIAPACKAGEV2_CHANNEL_POLICY,
    MEDIAPACKAGEV2_ORIGIN_ENDPOINT,
    MEDIAPACKAGEV2_ORIGIN_ENDPOINT_POLICY,
    // Amazon MemoryDB
    "AWS::MemoryDB::ACL",
    "AWS::MemoryDB::Cluster",
    "AWS::MemoryDB::ParameterGroup",
    "AWS::MemoryDB::SubnetGroup",
    "AWS::MemoryDB::User",
    // Amazon Neptune. The DB CLUSTER, the parameter groups of either level, the subnet group
    // and the global database are created in the owning control plane (`super::provisioner`),
    // which is served by the one relational front door this emulator mounts for the `rds`
    // signing name: `CreateDBCluster`, `CreateDBClusterParameterGroup`,
    // `CreateDBParameterGroup`, `CreateDBSubnetGroup` and `CreateGlobalCluster`.
    NEPTUNE_DB_CLUSTER,
    NEPTUNE_DB_CLUSTER_PARAMETER_GROUP,
    "AWS::Neptune::DBInstance",
    NEPTUNE_DB_PARAMETER_GROUP,
    NEPTUNE_DB_SUBNET_GROUP,
    NEPTUNE_GLOBAL_CLUSTER,
    // Neptune Analytics — a different service from Amazon Neptune above, reached by the
    // `neptune-graph` signing name. Both types are created in the owning service
    // (`super::provisioner`): `CreateGraph` POST /graphs and `CreateGraphSnapshot` POST
    // /snapshots.
    NEPTUNE_GRAPH_GRAPH,          // CreateGraph
    NEPTUNE_GRAPH_GRAPH_SNAPSHOT, // CreateGraphSnapshot
    // AWS Network Firewall
    "AWS::NetworkFirewall::Firewall",
    "AWS::NetworkFirewall::FirewallPolicy",
    "AWS::NetworkFirewall::LoggingConfiguration",
    "AWS::NetworkFirewall::RuleGroup",
    // AWS Network Manager
    "AWS::NetworkManager::Device",
    "AWS::NetworkManager::GlobalNetwork",
    "AWS::NetworkManager::Link",
    "AWS::NetworkManager::Site",
    // AWS Network Security Manager. All four entities are created in the owning service
    // (`super::provisioner`): `CreateRule` POST /rules, `CreateTemplate` POST /templates,
    // `CreatePolicy` POST /policies and `CreateScope` POST /scopes.
    NETWORK_SECURITY_MANAGER_RULE,
    NETWORK_SECURITY_MANAGER_TEMPLATE,
    NETWORK_SECURITY_MANAGER_POLICY,
    NETWORK_SECURITY_MANAGER_SCOPE,
    // AWS HealthOmics. The RUN GROUP is the quota a set of workflow runs shares, and it is
    // created in the owning service (`super::provisioner`): `CreateRunGroup` POST /runGroup. The
    // namespace's other published types have no entry yet — a catalogued type with no
    // provisioner deploys as declared-only, which would report a stack resource nothing created.
    OMICS_RUN_GROUP, // CreateRunGroup
    // Amazon OpenSearch Serverless
    "AWS::OpenSearchServerless::AccessPolicy",
    "AWS::OpenSearchServerless::Collection",
    "AWS::OpenSearchServerless::SecurityConfig",
    "AWS::OpenSearchServerless::SecurityPolicy",
    "AWS::OpenSearchServerless::VpcEndpoint",
    // Amazon OpenSearch Service
    "AWS::OpenSearchService::Domain",
    // AWS Organizations
    "AWS::Organizations::Account",
    "AWS::Organizations::Organization",
    "AWS::Organizations::OrganizationalUnit",
    "AWS::Organizations::Policy",
    // Amazon Personalize. The dataset group, the schema, the dataset and the event tracker are
    // created in the owning service (`super::provisioner::personalize_resources`) through that
    // service's own `CreateDatasetGroup`, `CreateSchema`, `CreateDataset` and
    // `CreateEventTracker`; a SOLUTION is catalogued but left declared-only, that service's own
    // `DeleteSolution` being a scaffold stub, so a stack that created one could not take it
    // down again.
    crate::state::provisioner::personalize_resources::PERSONALIZE_DATASET,
    crate::state::provisioner::personalize_resources::PERSONALIZE_DATASET_GROUP,
    crate::state::provisioner::personalize_resources::PERSONALIZE_EVENT_TRACKER,
    crate::state::provisioner::personalize_resources::PERSONALIZE_SCHEMA,
    "AWS::Personalize::Solution",
    // Amazon Pinpoint
    "AWS::Pinpoint::App",
    "AWS::Pinpoint::Campaign",
    "AWS::Pinpoint::Segment",
    // Amazon EventBridge Pipes
    "AWS::Pipes::Pipe",
    // Amazon Polly. A lexicon is the PLS pronunciation document that service's own
    // `PutLexicon` stores under a name, which `super::provisioner` stores there.
    POLLY_LEXICON,
    // Amazon QLDB
    "AWS::QLDB::Ledger",
    "AWS::QLDB::Stream",
    // Amazon QuickSight
    "AWS::QuickSight::Analysis",
    "AWS::QuickSight::Dashboard",
    "AWS::QuickSight::DataSet",
    "AWS::QuickSight::DataSource",
    "AWS::QuickSight::Template",
    "AWS::QuickSight::Theme",
    // AWS Resource Access Manager. The resource share, the customer managed permission and
    // the attachment of one to the other are all created in the owning service
    // (`super::provisioner`), through that service's own `CreateResourceShare`,
    // `CreatePermission` and `AssociateResourceSharePermission`.
    crate::state::provisioner::ram_resource_sharing::RAM_RESOURCE_SHARE,
    crate::state::provisioner::ram_resource_sharing::RAM_PERMISSION,
    crate::state::provisioner::ram_resource_sharing::RAM_PERMISSION_ASSOCIATION,
    // Amazon RDS
    "AWS::RDS::ClusterSnapshot",
    "AWS::RDS::DBCluster",
    "AWS::RDS::DBClusterEndpoint",
    "AWS::RDS::DBClusterParameterGroup",
    "AWS::RDS::DBInstance",
    "AWS::RDS::DBParameterGroup",
    "AWS::RDS::DBProxy",
    "AWS::RDS::DBProxyTargetGroup",
    "AWS::RDS::DBSecurityGroup",
    "AWS::RDS::DBSnapshot",
    "AWS::RDS::DBSubnetGroup",
    // The event notification subscription is created in the owning service
    // (`super::provisioner`), through that service's own `CreateEventSubscription`.
    crate::state::provisioner::rds_event_subscriptions::RDS_EVENT_SUBSCRIPTION,
    "AWS::RDS::GlobalCluster",
    "AWS::RDS::OptionGroup",
    // Amazon CloudWatch RUM
    "AWS::RUM::AppMonitor",
    // Recycle Bin. The retention rule is created in the owning service
    // (`super::provisioner`), through that service's own `CreateRule`.
    RBIN_RULE,
    // Amazon Redshift. The snapshot copy grant and the event notification subscription are
    // created in the owning service (`super::provisioner`), through that service's own
    // `CreateSnapshotCopyGrant` and `CreateEventSubscription`.
    "AWS::Redshift::Cluster",
    "AWS::Redshift::ClusterParameterGroup",
    "AWS::Redshift::ClusterSecurityGroup",
    "AWS::Redshift::ClusterSubnetGroup",
    REDSHIFT_EVENT_SUBSCRIPTION,
    REDSHIFT_SNAPSHOT_COPY_GRANT,
    // Amazon Redshift Serverless — a different service from Amazon Redshift above, reached by
    // the `redshift-serverless` signing name. All three types are created in the owning
    // service (`super::provisioner`), through that service's own `CreateNamespace`,
    // `CreateWorkgroup` and `CreateSnapshot`.
    REDSHIFT_SERVERLESS_NAMESPACE,
    REDSHIFT_SERVERLESS_WORKGROUP,
    REDSHIFT_SERVERLESS_SNAPSHOT,
    // Amazon Rekognition
    "AWS::Rekognition::Collection",
    crate::state::provisioner::rekognition_resources::REKOGNITION_DATASET,
    "AWS::Rekognition::Project",
    "AWS::Rekognition::StreamProcessor",
    // AWS Resource Groups
    "AWS::ResourceGroups::Group",
    // Amazon Route 53 and Route 53 Resolver
    "AWS::Route53::CidrCollection",
    "AWS::Route53::DelegationSet",
    "AWS::Route53::HealthCheck",
    "AWS::Route53::HostedZone",
    "AWS::Route53::KeySigningKey",
    "AWS::Route53::RecordSet",
    "AWS::Route53::RecordSetGroup",
    "AWS::Route53::TrafficPolicy",
    "AWS::Route53Resolver::FirewallDomainList",
    "AWS::Route53Resolver::FirewallRuleGroup",
    "AWS::Route53Resolver::FirewallRuleGroupAssociation",
    "AWS::Route53Resolver::ResolverEndpoint",
    "AWS::Route53Resolver::ResolverRule",
    "AWS::Route53Resolver::ResolverRuleAssociation",
    // Amazon S3
    "AWS::S3::AccessPoint",
    "AWS::S3::Bucket",
    "AWS::S3::BucketPolicy",
    "AWS::S3::MultiRegionAccessPoint",
    "AWS::S3::StorageLens",
    // Amazon S3 Files, whose namespace segment is that model's own sdk identity
    // (`smithy_query(query="service_info",
    // model_path="services/service-com-amazonaws-s3files-s3files/smithy-model/\
    // com-amazonaws-s3files-s3files.json")`: `sdkId: S3Files`, `arnNamespace: s3files`). All
    // four are created in the owning control plane
    // (`super::provisioning::s3files_resources`), through that service's own
    // `CreateFileSystem`, `CreateAccessPoint`, `PutFileSystemPolicy` and
    // `CreateMountTarget`.
    S3FILES_ACCESS_POINT,
    S3FILES_FILE_SYSTEM,
    S3FILES_FILE_SYSTEM_POLICY,
    S3FILES_MOUNT_TARGET,
    // Amazon S3 Tables
    "AWS::S3Tables::Namespace",
    "AWS::S3Tables::Table",
    "AWS::S3Tables::TableBucket",
    "AWS::S3Tables::TableBucketPolicy",
    "AWS::S3Tables::TablePolicy",
    // Amazon S3 Vectors, whose namespace segment is that model's own sdk identity
    // (`smithy_query(query="service_info",
    // model_path="services/service-com-amazonaws-s3vectors-s3vectors/smithy-model/\
    // com-amazonaws-s3vectors-s3vectors.json")`: `sdkId: S3Vectors`,
    // `arnNamespace: s3vectors`), beside the sibling bucket variants above.
    "AWS::S3Vectors::Index",
    "AWS::S3Vectors::VectorBucket",
    // Amazon SES
    "AWS::SES::ConfigurationSet",
    // The six resources of that service's API v2 a template declares, each created in the
    // control plane that owns it (`super::provisioner::ses_v2_resources`):
    // `CreateConfigurationSetEventDestination` on the set that holds the destination,
    // `CreateContactList`, `CreateDedicatedIpPool`, `CreateMultiRegionEndpoint`,
    // `CreateTenant`, and the `PutAccountVdmAttributes` that writes the account's own VDM
    // configuration.
    SES_CONFIGURATION_SET_EVENT_DESTINATION,
    SES_CONTACT_LIST,
    SES_DEDICATED_IP_POOL,
    // The email identity is created in the owning service (`super::provisioner`), through
    // that service's own `CreateEmailIdentity`.
    SES_EMAIL_IDENTITY,
    // The five MAIL MANAGER resources of that service, each created in the control plane
    // that owns it (`super::provisioner::ses_mail_manager`): `CreateAddressList`,
    // `CreateArchive`, `CreateRelay`, `CreateRuleSet` and `CreateTrafficPolicy`.
    SES_MAILMANAGER_ADDRESS_LIST,
    SES_MAILMANAGER_ARCHIVE,
    SES_MAILMANAGER_RELAY,
    SES_MAILMANAGER_RULE_SET,
    SES_MAILMANAGER_TRAFFIC_POLICY,
    SES_MULTI_REGION_ENDPOINT,
    "AWS::SES::ReceiptRule",
    "AWS::SES::ReceiptRuleSet",
    "AWS::SES::Template",
    SES_TENANT,
    SES_VDM_ATTRIBUTES,
    // Amazon SNS
    "AWS::SNS::Subscription",
    "AWS::SNS::Topic",
    // The two types that carry a topic's access policy: the one that applies a document to
    // a list of topics, and the one that belongs to a single topic (`TopicArn` plus
    // `PolicyDocument`), which the resource reference publishes beside it.
    "AWS::SNS::TopicInlinePolicy",
    "AWS::SNS::TopicPolicy",
    // Amazon SQS
    "AWS::SQS::Queue",
    // The two types that carry a queue's access policy: the one that applies a document to
    // a list of queues, and the one that belongs to a single queue (`Queue` plus
    // `PolicyDocument`), which the resource reference publishes beside it.
    "AWS::SQS::QueueInlinePolicy",
    "AWS::SQS::QueuePolicy",
    // AWS Systems Manager
    "AWS::SSM::Association",
    "AWS::SSM::Document",
    "AWS::SSM::MaintenanceWindow",
    // The target a maintenance window's tasks run against, which the resource reference
    // publishes beside the window itself and which this emulator registers in that service
    // (`super::provisioner::ssm_maintenance_windows`).
    SSM_MAINTENANCE_WINDOW_TARGET,
    // ...and the task such a window runs, which the resource reference publishes beside them
    // and which this emulator registers in that service too.
    SSM_MAINTENANCE_WINDOW_TASK,
    // The operational work item of OpsCenter, created in that service
    // (`super::provisioner::ssm_ops_items`).
    SSM_OPS_ITEM,
    "AWS::SSM::Parameter",
    "AWS::SSM::PatchBaseline",
    "AWS::SSM::ResourceDataSync",
    // The resource-based policy a Systems Manager resource carries, stored in that service
    // (`super::provisioner::ssm_resource_policies`), and the account-level setting an `Id`
    // names, put in force there (`super::provisioner::ssm_service_settings`).
    SSM_RESOURCE_POLICY,
    SSM_SERVICE_SETTING,
    // AWS Systems Manager Quick Setup. The configuration manager a template declares is
    // created in that service (`super::provisioner::ssm_quicksetup_configuration_managers`),
    // which is where its definitions are deployed from.
    SSM_QUICKSETUP_CONFIGURATION_MANAGER,
    // Amazon SageMaker AI
    "AWS::SageMaker::Domain",
    "AWS::SageMaker::Endpoint",
    "AWS::SageMaker::EndpointConfig",
    "AWS::SageMaker::Model",
    "AWS::SageMaker::ModelPackageGroup",
    "AWS::SageMaker::NotebookInstance",
    // The `OnCreate`/`OnStart` shell scripts a notebook instance's `LifecycleConfigName`
    // names, which the resource reference publishes beside the instance itself.
    "AWS::SageMaker::NotebookInstanceLifecycleConfig",
    "AWS::SageMaker::Pipeline",
    // The Studio estate: the domain, a user profile of one and a shared space in one, each
    // created in that control plane (`super::provisioning::sagemaker_studio`).
    SAGEMAKER_SPACE,
    "AWS::SageMaker::UserProfile",
    // Amazon EventBridge Scheduler
    "AWS::Scheduler::Schedule",
    "AWS::Scheduler::ScheduleGroup",
    // AWS Secrets Manager
    "AWS::SecretsManager::ResourcePolicy",
    "AWS::SecretsManager::RotationSchedule",
    "AWS::SecretsManager::Secret",
    "AWS::SecretsManager::SecretTargetAttachment",
    // AWS Security Hub
    "AWS::SecurityHub::Hub",
    // AWS Serverless Application Model: the types the `AWS::Serverless-2016-10-31`
    // transform expands. Catalogued because a SAM template declares them directly.
    "AWS::Serverless::Api",
    "AWS::Serverless::Application",
    "AWS::Serverless::Function",
    "AWS::Serverless::HttpApi",
    "AWS::Serverless::LayerVersion",
    "AWS::Serverless::SimpleTable",
    "AWS::Serverless::StateMachine",
    "AWS::Serverless::WebSocketApi",
    // AWS Service Catalog
    "AWS::ServiceCatalog::CloudFormationProduct",
    "AWS::ServiceCatalog::Portfolio",
    "AWS::ServiceCatalog::PortfolioProductAssociation",
    // AWS Service Catalog AppRegistry
    "AWS::ServiceCatalogAppRegistry::Application",
    "AWS::ServiceCatalogAppRegistry::AttributeGroup",
    // AWS Cloud Map
    "AWS::ServiceDiscovery::HttpNamespace",
    "AWS::ServiceDiscovery::Instance",
    "AWS::ServiceDiscovery::PrivateDnsNamespace",
    "AWS::ServiceDiscovery::PublicDnsNamespace",
    "AWS::ServiceDiscovery::Service",
    // AWS Shield Advanced
    "AWS::Shield::Protection",
    "AWS::Shield::ProtectionGroup",
    // AWS End User Messaging SMS and Voice. All seven are created in the owning service
    // (`super::provisioner::sms_voice`), through that service's own `CreateConfigurationSet`,
    // `CreateOptOutList`, `CreateProtectConfiguration`, `PutResourcePolicy`,
    // `CreateRcsAgent`, `CreateRegistration` and `CreateRegistrationAttachment`.
    SMSVOICE_CONFIGURATION_SET,
    SMSVOICE_OPT_OUT_LIST,
    SMSVOICE_PROTECT_CONFIGURATION,
    SMSVOICE_RCS_AGENT,
    SMSVOICE_REGISTRATION,
    SMSVOICE_REGISTRATION_ATTACHMENT,
    SMSVOICE_RESOURCE_POLICY,
    // AWS Signer
    "AWS::Signer::ProfilePermission",
    "AWS::Signer::SigningProfile",
    // AWS IAM Identity Center
    "AWS::SSO::Assignment",
    "AWS::SSO::InstanceAccessControlAttributeConfiguration",
    "AWS::SSO::PermissionSet",
    // AWS Step Functions
    "AWS::StepFunctions::Activity",
    "AWS::StepFunctions::StateMachine",
    "AWS::StepFunctions::StateMachineAlias",
    "AWS::StepFunctions::StateMachineVersion",
    // Amazon CloudWatch Synthetics. The canary and the group are each created in that
    // service (`super::provisioner::synthetics_resources`), so both type names live beside
    // those arms.
    SYNTHETICS_CANARY,
    SYNTHETICS_GROUP,
    // Amazon Timestream
    "AWS::Timestream::Database",
    "AWS::Timestream::Table",
    // AWS Transfer Family
    "AWS::Transfer::Agreement",
    "AWS::Transfer::Certificate",
    "AWS::Transfer::Connector",
    "AWS::Transfer::Profile",
    "AWS::Transfer::Server",
    "AWS::Transfer::User",
    "AWS::Transfer::Workflow",
    // Amazon VPC Lattice. The service network and the access-log subscription of one are each
    // created in that service (`super::provisioner::vpc_lattice`), and the four
    // RESOURCE-ACCESS types beside them in `super::provisioner::vpc_lattice_resources`; the
    // namespace segment is that model's own `awsService.cloudFormationName` (`VpcLattice`).
    VPCLATTICE_ACCESS_LOG_SUBSCRIPTION,
    "AWS::VpcLattice::Listener",
    VPCLATTICE_RESOURCE_CONFIGURATION,
    VPCLATTICE_RESOURCE_GATEWAY,
    "AWS::VpcLattice::Service",
    VPCLATTICE_SERVICE_NETWORK,
    VPCLATTICE_SERVICE_NETWORK_RESOURCE_ASSOCIATION,
    VPCLATTICE_SERVICE_NETWORK_VPC_ASSOCIATION,
    "AWS::VpcLattice::TargetGroup",
    // AWS WAF classic (global)
    "AWS::WAF::ByteMatchSet",
    "AWS::WAF::IPSet",
    "AWS::WAF::Rule",
    "AWS::WAF::SizeConstraintSet",
    "AWS::WAF::SqlInjectionMatchSet",
    "AWS::WAF::WebACL",
    "AWS::WAF::XssMatchSet",
    // AWS WAF classic for regional resources, whose own model carries
    // `cloudFormationName: WAFRegional` (`smithy_query(query="service_info",
    // model_path="services/service-com-amazonaws-wafregional-awswaf-regional-20161128/\
    // smithy-model/com-amazonaws-wafregional-awswaf-regional-20161128.json")`). The
    // regional service publishes the four types the global one does not: a geo match set,
    // a rate-based rule, a regex pattern set and the association of a web ACL with a
    // regional resource.
    "AWS::WAFRegional::ByteMatchSet",
    "AWS::WAFRegional::GeoMatchSet",
    "AWS::WAFRegional::IPSet",
    "AWS::WAFRegional::RateBasedRule",
    "AWS::WAFRegional::RegexPatternSet",
    "AWS::WAFRegional::Rule",
    "AWS::WAFRegional::SizeConstraintSet",
    "AWS::WAFRegional::SqlInjectionMatchSet",
    "AWS::WAFRegional::WebACL",
    "AWS::WAFRegional::WebACLAssociation",
    "AWS::WAFRegional::XssMatchSet",
    // AWS WAF v2
    "AWS::WAFv2::IPSet",
    "AWS::WAFv2::RegexPatternSet",
    "AWS::WAFv2::RuleGroup",
    "AWS::WAFv2::WebACL",
    "AWS::WAFv2::WebACLAssociation",
    // Amazon WorkSpaces
    "AWS::WorkSpaces::ConnectionAlias",
    "AWS::WorkSpaces::Workspace",
    // AWS X-Ray
    "AWS::XRay::Group",
    "AWS::XRay::SamplingRule",
];

/// Whether [`AWS_RESOURCE_TYPES`] publishes `resource_type`.
///
/// Compared byte for byte: a type name is case SENSITIVE, so `aws::s3::bucket` is not
/// `AWS::S3::Bucket`.
pub fn is_published(resource_type: &str) -> bool {
    AWS_RESOURCE_TYPES.contains(&resource_type)
}

/// Whether `resource_type` names a custom resource: `Custom::<Name>` within the documented
/// name alphabet and length, or the generic `AWS::CloudFormation::CustomResource`.
pub fn is_custom_resource(resource_type: &str) -> bool {
    if resource_type == CLOUDFORMATION_CUSTOM_RESOURCE {
        return true;
    }
    let Some(name) = resource_type.strip_prefix(CUSTOM_NAMESPACE_PREFIX) else {
        return false;
    };
    !name.is_empty()
        && name.chars().count() <= MAX_CUSTOM_RESOURCE_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || CUSTOM_RESOURCE_NAME_PUNCTUATION.contains(&c))
}

/// Whether `resource_type` is one CloudFormation serves itself
/// ([`BUILT_IN_RESOURCE_TYPES`]).
///
/// Compared byte for byte, like every other case: a resource type is case SENSITIVE.
fn is_built_in(resource_type: &str) -> bool {
    BUILT_IN_RESOURCE_TYPES.contains(&resource_type)
}

/// Whether a template may declare a resource of type `resource_type`.
///
/// The four cases of the module documentation: a type CloudFormation serves itself, a
/// published `AWS::` type, a custom resource, or an extension this account's registry holds
/// — and no registry WRITER exists yet, so the last case is empty and a third-party or
/// private type is refused until one does.
pub fn is_recognized(resource_type: &str) -> bool {
    if is_built_in(resource_type) || is_custom_resource(resource_type) {
        return true;
    }
    // `AWS::` is Amazon Web Services' own namespace, and the catalogue is what it holds.
    // Any other namespace is a third-party or a private extension, which this account's
    // registry would have to hold first.
    resource_type.starts_with(AWS_NAMESPACE_PREFIX) && is_published(resource_type)
}

/// The types `declared` names that [`is_recognized`] does not, in the order of the
/// declarations given and without repetition.
///
/// A resource the template declares under a `Condition` counts: the type has to be
/// recognised for CloudFormation to read the template at all, which happens before any
/// condition is evaluated — the same way an IAM resource under a condition still requires
/// its capability (`super::template::required_capabilities`).
pub fn unrecognized<'a>(
    declared: impl IntoIterator<Item = &'a DeclaredResource>,
) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for resource in declared {
        if is_recognized(&resource.resource_type) || found.contains(&resource.resource_type) {
            continue;
        }
        found.push(resource.resource_type.clone());
    }
    found
}

/// The `ValidationError` message naming the types a template declared that CloudFormation
/// does not recognise, as the service words it: `Template format error: Unrecognized
/// resource types: [<type>, <type>]`.
///
/// Both halves are the recorded wording. The `Template format error: ` prefix is what
/// CloudFormation puts on a refusal of the template BODY (the same prefix the
/// no-resources and over-long-description refusals carry in
/// `crate::ops::validate_template`), and the list is the types, in the order they were
/// found and separated by `, `.
pub fn unrecognized_message(types: &[String]) -> String {
    format!(
        "{TEMPLATE_FORMAT_ERROR_PREFIX}Unrecognized resource types: [{}]",
        types.join(", ")
    )
}

/// The types `template` declares that [`is_recognized`] does not, with the TRANSFORM rule
/// already applied: a template declaring a `Transform` names none, because a macro's
/// expansion is what CloudFormation validates (see the module docs) and the only macro this
/// emulator expands has already been expanded by the time a template reaches here.
///
/// The types are listed in the order the BODY declares the resources that have them
/// ([`super::declaration_order`]), which is the order the refusal names them in and the order
/// they are reported as warnings in.
///
/// The ONE place that rule lives: [`refuse_unrecognized`] is this list refused, and an
/// operation that REPORTS the types instead (`GetTemplateSummary`'s
/// `Warnings$UnrecognizedResourceTypes`, where the request asks for warnings rather than an
/// error) reports this same list.
pub fn unrecognized_in(body: &str, template: &Template) -> Vec<String> {
    if !template.transforms.is_empty() {
        return Vec::new();
    }
    let declared = super::declaration_order::as_declared(
        body,
        super::declaration_order::RESOURCES,
        &template.resources,
        |resource| resource.logical_id.as_str(),
    );
    unrecognized(declared)
}

/// `Err(message)` for a template declaring a resource type CloudFormation does not
/// recognise — the refusal a submitted template is held to before anything is created.
///
/// `Ok(())` for a template that declares a `Transform`, which [`unrecognized_in`] is what
/// decides.
pub fn refuse_unrecognized(body: &str, template: &Template) -> Result<(), String> {
    let unrecognized = unrecognized_in(body, template);
    if unrecognized.is_empty() {
        return Ok(());
    }
    Err(unrecognized_message(&unrecognized))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every catalogue entry is spelled as a resource type: the `AWS::` namespace, a
    /// service namespace and a resource name, with no repetition.
    #[test]
    fn the_catalogue_is_well_formed() {
        for (index, entry) in AWS_RESOURCE_TYPES.iter().enumerate() {
            let segments: Vec<&str> = entry.split("::").collect();
            assert_eq!(
                segments.len(),
                3,
                "entry {entry:?}: expected three `::`-separated segments, got {segments:?}"
            );
            assert_eq!(
                segments[0], "AWS",
                "entry {entry:?}: expected the AWS namespace, got {:?}",
                segments[0]
            );
            assert!(
                segments[1..].iter().all(|segment| !segment.is_empty()),
                "entry {entry:?}: expected non-empty segments, got {segments:?}"
            );
            assert!(
                !AWS_RESOURCE_TYPES[index + 1..].contains(entry),
                "entry {entry:?}: expected one occurrence in the catalogue, found more"
            );
        }
    }

    /// A custom resource's name is held to its documented alphabet and length.
    #[test]
    fn custom_resource_names_follow_the_documented_rule() {
        let longest = format!(
            "{CUSTOM_NAMESPACE_PREFIX}{}",
            "a".repeat(MAX_CUSTOM_RESOURCE_NAME_CHARS)
        );
        let too_long = format!(
            "{CUSTOM_NAMESPACE_PREFIX}{}",
            "a".repeat(MAX_CUSTOM_RESOURCE_NAME_CHARS + 1)
        );
        let cases: &[(&str, bool)] = &[
            ("Custom::Provisioner", true),
            ("Custom::my_resource@v-1", true),
            (longest.as_str(), true),
            (too_long.as_str(), false),
            ("Custom::", false),
            ("Custom::has space", false),
            ("Custom::has/slash", false),
            (CLOUDFORMATION_CUSTOM_RESOURCE, true),
        ];
        for (spelled, expected) in cases {
            assert_eq!(
                is_recognized(spelled),
                *expected,
                "case {spelled:?}: expected recognized={expected}, got {}",
                is_recognized(spelled)
            );
        }
    }

    /// The refusal's wording, as recorded: the template-format prefix, then the types it
    /// did not recognise in brackets, separated by `, `.
    #[test]
    fn the_refusal_names_every_type_it_did_not_recognize() {
        let cases: &[(&[&str], &str)] = &[
            (
                &["AWS::SWF::Domain"],
                "Template format error: Unrecognized resource types: [AWS::SWF::Domain]",
            ),
            (
                &["AWS::SWF::Domain", "MyOrg::Analytics::Pipeline"],
                "Template format error: Unrecognized resource types: \
                 [AWS::SWF::Domain, MyOrg::Analytics::Pipeline]",
            ),
        ];
        for (types, expected) in cases {
            let types: Vec<String> = types.iter().map(|entry| (*entry).to_string()).collect();
            let message = unrecognized_message(&types);
            assert_eq!(
                message, *expected,
                "case {types:?}: expected {expected:?}, got {message:?}"
            );
        }
    }

    /// A type CloudFormation serves itself is recognised without the catalogue carrying it,
    /// and a near miss of one is not.
    #[test]
    fn a_built_in_type_is_recognized_and_a_near_miss_is_not() {
        for resource_type in BUILT_IN_RESOURCE_TYPES {
            assert!(
                is_recognized(resource_type),
                "type {resource_type:?}: expected a type CloudFormation serves itself to be \
                 recognized, it is not"
            );
            assert!(
                !is_published(resource_type),
                "type {resource_type:?}: expected the published catalogue not to carry a type \
                 CloudFormation serves itself, it does"
            );
            for near_miss in [
                format!("{resource_type}Nope"),
                resource_type.to_ascii_lowercase(),
                format!("{resource_type}s"),
            ] {
                assert!(
                    !is_recognized(&near_miss),
                    "type {near_miss:?}: expected a near miss of a built-in type to be \
                     unrecognized, it is recognized"
                );
            }
        }
    }

    /// The types this emulator carries published return values for are types a template
    /// may declare: the implemented set is a SUBSET of the catalogue.
    #[test]
    fn every_implemented_type_is_catalogued() {
        for resource_type in super::super::template::IMPLEMENTED_RESOURCE_TYPES {
            assert!(
                is_recognized(resource_type),
                "type {resource_type:?}: expected the catalogue to carry an implemented \
                 resource type, it does not"
            );
        }
    }
}
