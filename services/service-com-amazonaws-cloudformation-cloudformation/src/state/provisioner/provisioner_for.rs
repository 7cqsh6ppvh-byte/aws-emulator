// SPDX-License-Identifier: CC0-1.0

//! WHICH provisioner owns a template resource type: the one catalogue mapping a declared
//! `AWS::<Namespace>::<Resource>` onto the arm of [`super::Provisioner`] that creates, changes
//! and deletes it in the service that owns it. A type with no entry here is left
//! declared-only.
//!
//! One file of [`super`]'s, because the mapping is one concern beside the arms themselves: a
//! type gains an entry here the moment its arms exist, and nothing else in the module has to
//! be read to add one.

use super::*;

/// The provisioner that owns a template resource type, or `None` for a type this emulator
/// leaves declared-only.
pub(in crate::state) fn provisioner_for(resource_type: &str) -> Option<Provisioner> {
    match resource_type {
        ram_resource_sharing::RAM_RESOURCE_SHARE => Some(Provisioner::RamResourceShare),
        ram_resource_sharing::RAM_PERMISSION => Some(Provisioner::RamPermission),
        ram_resource_sharing::RAM_PERMISSION_ASSOCIATION => {
            Some(Provisioner::RamPermissionAssociation)
        }
        FIREHOSE_DELIVERY_STREAM => Some(Provisioner::FirehoseDeliveryStream),
        KINESIS_STREAM => Some(Provisioner::KinesisStream),
        KINESIS_CHANNEL => Some(Provisioner::KinesisChannel),
        KINESIS_STREAM_CONSUMER => Some(Provisioner::KinesisStreamConsumer),
        KINESIS_RESOURCE_POLICY => Some(Provisioner::KinesisResourcePolicy),
        CLOUDWATCH_METRIC_STREAM => Some(Provisioner::CloudWatchMetricStream),
        cloudwatch_alarms::CLOUDWATCH_ALARM => Some(Provisioner::CloudWatchAlarm),
        cloudwatch_composite_alarms::CLOUDWATCH_COMPOSITE_ALARM => {
            Some(Provisioner::CloudWatchCompositeAlarm)
        }
        CLOUDWATCH_DASHBOARD => Some(Provisioner::CloudWatchDashboard),
        ECR_PUBLIC_REPOSITORY => Some(Provisioner::EcrPublicRepository),
        ECR_REPOSITORY => Some(Provisioner::EcrRepository),
        ECR_PULL_TIME_UPDATE_EXCLUSION => Some(Provisioner::EcrPullTimeUpdateExclusion),
        ECR_SIGNING_CONFIGURATION => Some(Provisioner::EcrSigningConfiguration),
        EC2_VPC => Some(Provisioner::Ec2Vpc),
        EC2_SUBNET => Some(Provisioner::Ec2Subnet),
        EC2_SECURITY_GROUP => Some(Provisioner::Ec2SecurityGroup),
        EC2_VOLUME => Some(Provisioner::Ec2Volume),
        EC2_LAUNCH_TEMPLATE => Some(Provisioner::Ec2LaunchTemplate),
        AUTOSCALING_GROUP => Some(Provisioner::AutoScalingGroup),
        auto_scaling_policies::AUTOSCALING_SCALING_POLICY => {
            Some(Provisioner::AutoScalingScalingPolicy)
        }
        auto_scaling_group_children::AUTOSCALING_LIFECYCLE_HOOK => {
            Some(Provisioner::AutoScalingLifecycleHook)
        }
        auto_scaling_group_children::AUTOSCALING_SCHEDULED_ACTION => {
            Some(Provisioner::AutoScalingScheduledAction)
        }
        auto_scaling_group_children::AUTOSCALING_WARM_POOL => {
            Some(Provisioner::AutoScalingWarmPool)
        }
        AOSS_COLLECTION => Some(Provisioner::OpenSearchServerlessCollection),
        AOSS_SECURITY_POLICY => Some(Provisioner::OpenSearchServerlessSecurityPolicy),
        AOSS_VPC_ENDPOINT => Some(Provisioner::OpenSearchServerlessVpcEndpoint),
        OPENSEARCH_DOMAIN => Some(Provisioner::OpenSearchServiceDomain),
        S3_BUCKET => Some(Provisioner::S3Bucket),
        S3_BUCKET_POLICY => Some(Provisioner::S3BucketPolicy),
        S3TABLES_TABLE_BUCKET => Some(Provisioner::S3TablesTableBucket),
        S3TABLES_NAMESPACE => Some(Provisioner::S3TablesNamespace),
        S3TABLES_TABLE => Some(Provisioner::S3TablesTable),
        S3TABLES_TABLE_BUCKET_POLICY => Some(Provisioner::S3TablesTableBucketPolicy),
        S3TABLES_TABLE_POLICY => Some(Provisioner::S3TablesTablePolicy),
        S3VECTORS_VECTOR_BUCKET => Some(Provisioner::S3VectorsVectorBucket),
        S3VECTORS_INDEX => Some(Provisioner::S3VectorsIndex),
        EMR_CLUSTER => Some(Provisioner::EmrCluster),
        emr_resources::EMR_SECURITY_CONFIGURATION => Some(Provisioner::EmrSecurityConfiguration),
        emr_resources::EMR_STUDIO => Some(Provisioner::EmrStudio),
        emr_resources::EMR_STUDIO_SESSION_MAPPING => Some(Provisioner::EmrStudioSessionMapping),
        IAM_ROLE => Some(Provisioner::IamRole),
        IAM_INSTANCE_PROFILE => Some(Provisioner::IamInstanceProfile),
        IAM_USER => Some(Provisioner::IamUser),
        IAM_ACCESS_KEY => Some(Provisioner::IamAccessKey),
        IAM_MANAGED_POLICY => Some(Provisioner::IamManagedPolicy),
        CODEPIPELINE_PIPELINE => Some(Provisioner::CodePipelinePipeline),
        CODEPIPELINE_CUSTOM_ACTION_TYPE => Some(Provisioner::CodePipelineCustomActionType),
        CODEPIPELINE_WEBHOOK => Some(Provisioner::CodePipelineWebhook),
        CODEBUILD_REPORT_GROUP => Some(Provisioner::CodeBuildReportGroup),
        CODEBUILD_PROJECT => Some(Provisioner::CodeBuildProject),
        codebuild_fleets::CODEBUILD_FLEET => Some(Provisioner::CodeBuildFleet),
        ECS_CLUSTER => Some(Provisioner::EcsCluster),
        ECS_SERVICE => Some(Provisioner::EcsService),
        ecs_capacity_providers::ECS_CAPACITY_PROVIDER => Some(Provisioner::EcsCapacityProvider),
        ecs_cluster_capacity_providers::ECS_CLUSTER_CAPACITY_PROVIDER_ASSOCIATIONS => {
            Some(Provisioner::EcsClusterCapacityProviderAssociations)
        }
        ecs_task_sets::ECS_TASK_SET => Some(Provisioner::EcsTaskSet),
        ecs_task_sets::ECS_PRIMARY_TASK_SET => Some(Provisioner::EcsPrimaryTaskSet),
        SQS_QUEUE => Some(Provisioner::SqsQueue),
        SQS_QUEUE_POLICY | SQS_QUEUE_INLINE_POLICY => Some(Provisioner::SqsQueuePolicy),
        SAGEMAKER_MODEL_PACKAGE_GROUP => Some(Provisioner::SageMakerModelPackageGroup),
        SAGEMAKER_MODEL => Some(Provisioner::SageMakerModel),
        SAGEMAKER_ENDPOINT_CONFIG => Some(Provisioner::SageMakerEndpointConfig),
        SAGEMAKER_ENDPOINT => Some(Provisioner::SageMakerEndpoint),
        SAGEMAKER_NOTEBOOK_INSTANCE => Some(Provisioner::SageMakerNotebookInstance),
        SAGEMAKER_NOTEBOOK_INSTANCE_LIFECYCLE_CONFIG => {
            Some(Provisioner::SageMakerNotebookInstanceLifecycleConfig)
        }
        SNS_TOPIC => Some(Provisioner::SnsTopic),
        SNS_TOPIC_POLICY | SNS_TOPIC_INLINE_POLICY => Some(Provisioner::SnsTopicPolicy),
        SNS_SUBSCRIPTION => Some(Provisioner::SnsSubscription),
        FIS_EXPERIMENT_TEMPLATE => Some(Provisioner::FisExperimentTemplate),
        WAF_REGIONAL_IP_SET => Some(Provisioner::WafRegionalIpSet),
        WAFV2_WEB_ACL => Some(Provisioner::Wafv2WebAcl),
        WAFV2_RULE_GROUP => Some(Provisioner::Wafv2RuleGroup),
        WAFV2_IP_SET => Some(Provisioner::Wafv2IpSet),
        WAFV2_REGEX_PATTERN_SET => Some(Provisioner::Wafv2RegexPatternSet),
        WAFV2_WEB_ACL_ASSOCIATION => Some(Provisioner::Wafv2WebAclAssociation),
        GLUE_JOB => Some(Provisioner::GlueJob),
        GLUE_TRIGGER => Some(Provisioner::GlueTrigger),
        GLUE_DATABASE => Some(Provisioner::GlueDatabase),
        GLUE_TABLE => Some(Provisioner::GlueTable),
        GLUE_CRAWLER => Some(Provisioner::GlueCrawler),
        GLUE_TABLE_OPTIMIZER => Some(Provisioner::GlueTableOptimizer),
        GRAFANA_WORKSPACE => Some(Provisioner::GrafanaWorkspace),
        GUARDDUTY_DETECTOR => Some(Provisioner::GuardDutyDetector),
        GUARDDUTY_IP_SET => Some(Provisioner::GuardDutyIpSet),
        KMS_KEY => Some(Provisioner::KmsKey),
        KMS_ALIAS => Some(Provisioner::KmsAlias),
        MSK_CLUSTER => Some(Provisioner::MskCluster),
        MSK_SERVERLESS_CLUSTER => Some(Provisioner::MskServerlessCluster),
        MSK_CONFIGURATION => Some(Provisioner::MskConfiguration),
        MSK_CLUSTER_POLICY => Some(Provisioner::MskClusterPolicy),
        MQ_BROKER => Some(Provisioner::MqBroker),
        MQ_CONFIGURATION => Some(Provisioner::MqConfiguration),
        RDS_DB_INSTANCE => Some(Provisioner::RdsDbInstance),
        RDS_DB_CLUSTER => Some(Provisioner::RdsDbCluster),
        ELASTICACHE_CACHE_CLUSTER => Some(Provisioner::ElastiCacheCacheCluster),
        ELASTICACHE_SERVERLESS_CACHE => Some(Provisioner::ElastiCacheServerlessCache),
        ELASTICACHE_REPLICATION_GROUP => Some(Provisioner::ElastiCacheReplicationGroup),
        ELASTICACHE_SUBNET_GROUP => Some(Provisioner::ElastiCacheSubnetGroup),
        RDS_DB_SUBNET_GROUP => Some(Provisioner::RdsDbSubnetGroup),
        rds_option_groups::RDS_OPTION_GROUP => Some(Provisioner::RdsOptionGroup),
        RDS_DB_PARAMETER_GROUP => Some(Provisioner::RdsDbParameterGroup),
        RDS_DB_CLUSTER_PARAMETER_GROUP => Some(Provisioner::RdsDbClusterParameterGroup),
        rds_snapshots::RDS_DB_SNAPSHOT => Some(Provisioner::RdsDbSnapshot),
        rds_snapshots::RDS_CLUSTER_SNAPSHOT => Some(Provisioner::RdsClusterSnapshot),
        rds_cluster_endpoints::RDS_DB_CLUSTER_ENDPOINT => {
            Some(Provisioner::RdsDbClusterEndpoint)
        }
        rds_global_clusters::RDS_GLOBAL_CLUSTER => Some(Provisioner::RdsGlobalCluster),
        rds_event_subscriptions::RDS_EVENT_SUBSCRIPTION => {
            Some(Provisioner::RdsEventSubscription)
        }
        neptune_relational::NEPTUNE_DB_CLUSTER => Some(Provisioner::NeptuneDbCluster),
        neptune_relational::NEPTUNE_DB_PARAMETER_GROUP => {
            Some(Provisioner::NeptuneDbParameterGroup)
        }
        neptune_relational::NEPTUNE_DB_CLUSTER_PARAMETER_GROUP => {
            Some(Provisioner::NeptuneDbClusterParameterGroup)
        }
        neptune_relational::NEPTUNE_DB_SUBNET_GROUP => Some(Provisioner::NeptuneDbSubnetGroup),
        neptune_relational::NEPTUNE_GLOBAL_CLUSTER => Some(Provisioner::NeptuneGlobalCluster),
        docdb_resources::DOCDB_DB_CLUSTER => Some(Provisioner::DocdbDbCluster),
        docdb_resources::DOCDB_DB_INSTANCE => Some(Provisioner::DocdbDbInstance),
        docdb_resources::DOCDB_DB_SUBNET_GROUP => Some(Provisioner::DocdbDbSubnetGroup),
        docdb_resources::DOCDB_DB_CLUSTER_PARAMETER_GROUP => {
            Some(Provisioner::DocdbDbClusterParameterGroup)
        }
        RDS_DB_PROXY => Some(Provisioner::RdsDbProxy),
        RDS_DB_PROXY_TARGET_GROUP => Some(Provisioner::RdsDbProxyTargetGroup),
        REDSHIFT_CLUSTER => Some(Provisioner::RedshiftCluster),
        REDSHIFT_CLUSTER_SUBNET_GROUP => Some(Provisioner::RedshiftClusterSubnetGroup),
        REDSHIFT_CLUSTER_PARAMETER_GROUP => Some(Provisioner::RedshiftClusterParameterGroup),
        REDSHIFT_SNAPSHOT_COPY_GRANT => Some(Provisioner::RedshiftSnapshotCopyGrant),
        redshift_event_subscriptions::REDSHIFT_EVENT_SUBSCRIPTION => {
            Some(Provisioner::RedshiftEventSubscription)
        }
        EVENTS_RULE => Some(Provisioner::EventsRule),
        EVENTS_EVENT_BUS => Some(Provisioner::EventsEventBus),
        EVENTS_EVENT_BUS_POLICY => Some(Provisioner::EventsEventBusPolicy),
        EVENTS_ARCHIVE => Some(Provisioner::EventsArchive),
        EVENTS_CONNECTION => Some(Provisioner::EventsConnection),
        EVENTS_API_DESTINATION => Some(Provisioner::EventsApiDestination),
        EVENTS_ENDPOINT => Some(Provisioner::EventsEndpoint),
        PIPES_PIPE => Some(Provisioner::PipesPipe),
        POLLY_LEXICON => Some(Provisioner::PollyLexicon),
        RESOURCE_GROUPS_GROUP => Some(Provisioner::ResourceGroupsGroup),
        APPLICATION_INSIGHTS_APPLICATION => Some(Provisioner::ApplicationInsightsApplication),
        SSM_PARAMETER => Some(Provisioner::SsmParameter),
        SSM_ASSOCIATION => Some(Provisioner::SsmAssociation),
        ssm_maintenance_windows::SSM_MAINTENANCE_WINDOW => Some(Provisioner::SsmMaintenanceWindow),
        ssm_maintenance_windows::SSM_MAINTENANCE_WINDOW_TARGET => {
            Some(Provisioner::SsmMaintenanceWindowTarget)
        }
        ssm_maintenance_windows::SSM_MAINTENANCE_WINDOW_TASK => {
            Some(Provisioner::SsmMaintenanceWindowTask)
        }
        ssm_ops_items::SSM_OPS_ITEM => Some(Provisioner::SsmOpsItem),
        ssm_resource_policies::SSM_RESOURCE_POLICY => Some(Provisioner::SsmResourcePolicy),
        ssm_service_settings::SSM_SERVICE_SETTING => Some(Provisioner::SsmServiceSetting),
        ssm_documents::SSM_DOCUMENT => Some(Provisioner::SsmDocument),
        // The two Amazon Application Recovery Controller ZONAL SHIFT types, each a
        // configuration ARC holds about something that already exists
        // ([`arc_zonal_shift`]).
        arc_zonal_shift::ARC_ZONAL_SHIFT_ZONAL_AUTOSHIFT_CONFIGURATION => {
            Some(Provisioner::ArcZonalShiftZonalAutoshiftConfiguration)
        }
        arc_zonal_shift::ARC_ZONAL_SHIFT_AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS => {
            Some(Provisioner::ArcZonalShiftAutoshiftObserverNotificationStatus)
        }
        STEP_FUNCTIONS_ACTIVITY => Some(Provisioner::StepFunctionsActivity),
        SCHEDULER_SCHEDULE_GROUP => Some(Provisioner::SchedulerScheduleGroup),
        SCHEDULER_SCHEDULE => Some(Provisioner::SchedulerSchedule),
        COGNITO_USER_POOL_GROUP => Some(Provisioner::CognitoUserPoolGroup),
        ACM_ACME_ENDPOINT => Some(Provisioner::AcmAcmeEndpoint),
        ACM_CERTIFICATE => Some(Provisioner::AcmCertificate),
        ACMPCA_CERTIFICATE_AUTHORITY => Some(Provisioner::AcmPcaCertificateAuthority),
        ACMPCA_CERTIFICATE => Some(Provisioner::AcmPcaCertificate),
        ACMPCA_CERTIFICATE_AUTHORITY_ACTIVATION => {
            Some(Provisioner::AcmPcaCertificateAuthorityActivation)
        }
        ACMPCA_PERMISSION => Some(Provisioner::AcmPcaPermission),
        ROUTE53RESOLVER_ENDPOINT => Some(Provisioner::Route53ResolverEndpoint),
        ROUTE53RESOLVER_RULE => Some(Provisioner::Route53ResolverRule),
        ROUTE53RESOLVER_RULE_ASSOCIATION => Some(Provisioner::Route53ResolverRuleAssociation),
        ROUTE53RESOLVER_FIREWALL_DOMAIN_LIST => {
            Some(Provisioner::Route53ResolverFirewallDomainList)
        }
        ROUTE53RESOLVER_FIREWALL_RULE_GROUP => Some(Provisioner::Route53ResolverFirewallRuleGroup),
        ROUTE53RESOLVER_FIREWALL_RULE_GROUP_ASSOCIATION => {
            Some(Provisioner::Route53ResolverFirewallRuleGroupAssociation)
        }
        ROUTE53_HOSTED_ZONE => Some(Provisioner::Route53HostedZone),
        ROUTE53_RECORD_SET => Some(Provisioner::Route53RecordSet),
        ROUTE53_RECORD_SET_GROUP => Some(Provisioner::Route53RecordSetGroup),
        ROUTE53_HEALTH_CHECK => Some(Provisioner::Route53HealthCheck),
        ROUTE53_CIDR_COLLECTION => Some(Provisioner::Route53CidrCollection),
        ROUTE53_DELEGATION_SET => Some(Provisioner::Route53DelegationSet),
        ROUTE53_TRAFFIC_POLICY => Some(Provisioner::Route53TrafficPolicy),
        ELASTIC_BEANSTALK_APPLICATION => Some(Provisioner::ElasticBeanstalkApplication),
        ELASTIC_BEANSTALK_APPLICATION_VERSION => {
            Some(Provisioner::ElasticBeanstalkApplicationVersion)
        }
        ELASTIC_BEANSTALK_CONFIGURATION_TEMPLATE => {
            Some(Provisioner::ElasticBeanstalkConfigurationTemplate)
        }
        ELASTIC_BEANSTALK_ENVIRONMENT => Some(Provisioner::ElasticBeanstalkEnvironment),
        TRANSFER_SERVER => Some(Provisioner::TransferServer),
        CODEDEPLOY_APPLICATION => Some(Provisioner::CodeDeployApplication),
        CODEDEPLOY_DEPLOYMENT_GROUP => Some(Provisioner::CodeDeployDeploymentGroup),
        CODEDEPLOY_DEPLOYMENT_CONFIG => Some(Provisioner::CodeDeployDeploymentConfig),
        BATCH_COMPUTE_ENVIRONMENT => Some(Provisioner::BatchComputeEnvironment),
        BATCH_JOB_QUEUE => Some(Provisioner::BatchJobQueue),
        BATCH_JOB_DEFINITION => Some(Provisioner::BatchJobDefinition),
        BATCH_SERVICE_ENVIRONMENT => Some(Provisioner::BatchServiceEnvironment),
        BATCH_SCHEDULING_POLICY => Some(Provisioner::BatchSchedulingPolicy),
        BATCH_QUOTA_SHARE => Some(Provisioner::BatchQuotaShare),
        BATCH_CONSUMABLE_RESOURCE => Some(Provisioner::BatchConsumableResource),
        EKS_ACCESS_ENTRY => Some(Provisioner::EksAccessEntry),
        EKS_CLUSTER => Some(Provisioner::EksCluster),
        EKS_ADDON => Some(Provisioner::EksAddon),
        EKS_NODEGROUP => Some(Provisioner::EksNodegroup),
        EKS_POD_IDENTITY_ASSOCIATION => Some(Provisioner::EksPodIdentityAssociation),
        APIGATEWAY_DOMAIN_NAME => Some(Provisioner::ApiGatewayDomainName),
        APIGATEWAY_BASE_PATH_MAPPING => Some(Provisioner::ApiGatewayBasePathMapping),
        APIGATEWAYV2_API => Some(Provisioner::ApiGatewayV2Api),
        APIGATEWAYV2_DOMAIN_NAME => Some(Provisioner::ApiGatewayV2DomainName),
        APIGATEWAYV2_API_MAPPING => Some(Provisioner::ApiGatewayV2ApiMapping),
        APIGATEWAYV2_INTEGRATION => Some(Provisioner::ApiGatewayV2Integration),
        APIGATEWAYV2_ROUTE => Some(Provisioner::ApiGatewayV2Route),
        APIGATEWAYV2_STAGE => Some(Provisioner::ApiGatewayV2Stage),
        APIGATEWAYV2_DEPLOYMENT => Some(Provisioner::ApiGatewayV2Deployment),
        APIGATEWAYV2_AUTHORIZER => Some(Provisioner::ApiGatewayV2Authorizer),
        APIGATEWAYV2_INTEGRATION_RESPONSE => Some(Provisioner::ApiGatewayV2IntegrationResponse),
        APIGATEWAYV2_ROUTE_RESPONSE => Some(Provisioner::ApiGatewayV2RouteResponse),
        APIGATEWAYV2_MODEL => Some(Provisioner::ApiGatewayV2Model),
        APIGATEWAYV2_ROUTING_RULE => Some(Provisioner::ApiGatewayV2RoutingRule),
        APIGATEWAYV2_VPC_LINK => Some(Provisioner::ApiGatewayV2VpcLink),
        apigatewayv2_portal_products::APIGATEWAYV2_PORTAL_PRODUCT => {
            Some(Provisioner::ApiGatewayV2PortalProduct)
        }
        apigatewayv2_managed_overrides::APIGATEWAYV2_MANAGED_OVERRIDES => {
            Some(Provisioner::ApiGatewayV2ManagedOverrides)
        }
        CODECOMMIT_REPOSITORY => Some(Provisioner::CodeCommitRepository),
        CODEARTIFACT_DOMAIN => Some(Provisioner::CodeArtifactDomain),
        CODEARTIFACT_REPOSITORY => Some(Provisioner::CodeArtifactRepository),
        codeartifact_package_groups::CODEARTIFACT_PACKAGE_GROUP => {
            Some(Provisioner::CodeArtifactPackageGroup)
        }
        SES_CONFIGURATION_SET => Some(Provisioner::SesConfigurationSet),
        SES_EMAIL_IDENTITY => Some(Provisioner::SesEmailIdentity),
        SES_RECEIPT_RULE_SET => Some(Provisioner::SesReceiptRuleSet),
        SES_RECEIPT_RULE => Some(Provisioner::SesReceiptRule),
        BACKUP_VAULT => Some(Provisioner::BackupVault),
        BACKUP_PLAN => Some(Provisioner::BackupPlan),
        BACKUP_SELECTION => Some(Provisioner::BackupSelection),
        BEDROCK_GUARDRAIL => Some(Provisioner::BedrockGuardrail),
        BEDROCK_KNOWLEDGE_BASE => Some(Provisioner::BedrockKnowledgeBase),
        BEDROCK_DATA_SOURCE => Some(Provisioner::BedrockDataSource),
        BEDROCK_FLOW => Some(Provisioner::BedrockFlow),
        BEDROCK_PROMPT => Some(Provisioner::BedrockPrompt),
        BEDROCK_PROMPT_VERSION => Some(Provisioner::BedrockPromptVersion),
        BEDROCK_FLOW_VERSION => Some(Provisioner::BedrockFlowVersion),
        BEDROCK_FLOW_ALIAS => Some(Provisioner::BedrockFlowAlias),
        BEDROCK_SESSION => Some(Provisioner::BedrockSession),
        BEDROCK_APPLICATION_INFERENCE_PROFILE => {
            Some(Provisioner::BedrockApplicationInferenceProfile)
        }
        BEDROCK_AGENTCORE_WORKLOAD_IDENTITY => {
            Some(Provisioner::BedrockAgentCoreWorkloadIdentity)
        }
        BRAKET_SPENDING_LIMIT => Some(Provisioner::BraketSpendingLimit),
        AIOPS_INVESTIGATION_GROUP => Some(Provisioner::AiOpsInvestigationGroup),
        GAMELIFT_BUILD => Some(Provisioner::GameLiftBuild),
        GAMELIFT_SCRIPT => Some(Provisioner::GameLiftScript),
        HEALTHLAKE_FHIR_DATASTORE => Some(Provisioner::HealthLakeFhirDatastore),
        HEALTHLAKE_DATA_TRANSFORMATION_PROFILE => {
            Some(Provisioner::HealthLakeDataTransformationProfile)
        }
        SSM_QUICKSETUP_CONFIGURATION_MANAGER => {
            Some(Provisioner::SsmQuickSetupConfigurationManager)
        }
        DIRECT_CONNECT_GATEWAY => Some(Provisioner::DirectConnectGateway),
        DIRECT_CONNECT_RESILIENCY_GROUP => Some(Provisioner::DirectConnectResiliencyGroup),
        IOT_CORE_DEVICE_ADVISOR_SUITE_DEFINITION => {
            Some(Provisioner::IotCoreDeviceAdvisorSuiteDefinition)
        }
        IOTSITEWISE_ASSET_MODEL => Some(Provisioner::IotSiteWiseAssetModel),
        BCM_DASHBOARD => Some(Provisioner::BcmDashboard),
        BCM_SCHEDULED_REPORT => Some(Provisioner::BcmScheduledReport),
        APPLICATION_SIGNALS_SERVICE_LEVEL_OBJECTIVE => {
            Some(Provisioner::ApplicationSignalsServiceLevelObjective)
        }
        APPLICATION_SIGNALS_GROUPING_CONFIGURATION => {
            Some(Provisioner::ApplicationSignalsGroupingConfiguration)
        }
        APPLICATION_SIGNALS_INSTRUMENTATION_CONFIG => {
            Some(Provisioner::ApplicationSignalsInstrumentationConfig)
        }
        CLEANROOMSML_TRAINING_DATASET => Some(Provisioner::CleanRoomsMlTrainingDataset),
        cleanrooms_estate::CLEANROOMS_COLLABORATION => Some(Provisioner::CleanRoomsCollaboration),
        cleanrooms_estate::CLEANROOMS_MEMBERSHIP => Some(Provisioner::CleanRoomsMembership),
        cleanrooms_estate::CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM => {
            Some(Provisioner::CleanRoomsMlConfiguredModelAlgorithm)
        }
        cleanrooms_estate::CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION => {
            Some(Provisioner::CleanRoomsMlConfiguredModelAlgorithmAssociation)
        }
        CLOUDHSM_CLUSTER => Some(Provisioner::CloudHsmCluster),
        AMPLIFYUIBUILDER_COMPONENT => Some(Provisioner::AmplifyUiBuilderComponent),
        AMPLIFYUIBUILDER_FORM => Some(Provisioner::AmplifyUiBuilderForm),
        AMPLIFYUIBUILDER_THEME => Some(Provisioner::AmplifyUiBuilderTheme),
        AMPLIFY_APP => Some(Provisioner::AmplifyApp),
        AMPLIFY_BRANCH => Some(Provisioner::AmplifyBranch),
        MWAA_ENVIRONMENT => Some(Provisioner::MwaaEnvironment),
        DIRECTORY_SERVICE_MICROSOFT_AD => Some(Provisioner::DirectoryServiceDirectory(
            directory_service_directories::DirectoryKind::MicrosoftAd,
        )),
        DIRECTORY_SERVICE_SIMPLE_AD => Some(Provisioner::DirectoryServiceDirectory(
            directory_service_directories::DirectoryKind::SimpleAd,
        )),

        XRAY_SAMPLING_RULE => Some(Provisioner::XraySamplingRule),
        XRAY_GROUP => Some(Provisioner::XrayGroup),
        SYNTHETICS_CANARY => Some(Provisioner::SyntheticsCanary),
        SYNTHETICS_GROUP => Some(Provisioner::SyntheticsGroup),
        DETECTIVE_GRAPH => Some(Provisioner::DetectiveGraph),
        CONFIG_CONFIGURATION_RECORDER => Some(Provisioner::ConfigConfigurationRecorder),
        CONFIG_DELIVERY_CHANNEL => Some(Provisioner::ConfigDeliveryChannel),
        CONFIG_CONFIG_RULE => Some(Provisioner::ConfigConfigRule),
        // Each MemoryDB group names which of the two it is, so the one pair of arms serves
        // both types; the catalogue still lists every provisioned type here.
        MEMORYDB_PARAMETER_GROUP => {
            Some(Provisioner::MemoryDbGroup(memorydb_groups::Group::Parameter))
        }
        MEMORYDB_SUBNET_GROUP => Some(Provisioner::MemoryDbGroup(memorydb_groups::Group::Subnet)),
        CUSTOMER_PROFILES_DOMAIN => Some(Provisioner::CustomerProfilesDomain),
        NEPTUNE_GRAPH_GRAPH => Some(Provisioner::NeptuneGraphGraph),
        NEPTUNE_GRAPH_GRAPH_SNAPSHOT => Some(Provisioner::NeptuneGraphGraphSnapshot),
        REDSHIFT_SERVERLESS_NAMESPACE => Some(Provisioner::RedshiftServerlessNamespace),
        REDSHIFT_SERVERLESS_WORKGROUP => Some(Provisioner::RedshiftServerlessWorkgroup),
        REDSHIFT_SERVERLESS_SNAPSHOT => Some(Provisioner::RedshiftServerlessSnapshot),
        APPFLOW_CONNECTOR_PROFILE => Some(Provisioner::AppFlowConnectorProfile),
        APPFLOW_FLOW => Some(Provisioner::AppFlowFlow),
        APPINTEGRATIONS_DATA_INTEGRATION => Some(Provisioner::AppIntegrationsDataIntegration),
        RBIN_RULE => Some(Provisioner::RbinRule),
        // Each Kinesis Video Streams resource names which of the two it is, so the one set of
        // arms serves both types; the catalogue still lists every provisioned type here.
        KINESISVIDEO_STREAM => Some(Provisioner::KinesisVideoResource(
            kinesis_video::Resource::Stream,
        )),
        KINESISVIDEO_SIGNALING_CHANNEL => Some(Provisioner::KinesisVideoResource(
            kinesis_video::Resource::SignalingChannel,
        )),
        DLM_LIFECYCLE_POLICY => Some(Provisioner::DlmLifecyclePolicy),
        OMICS_RUN_GROUP => Some(Provisioner::OmicsRunGroup),
        // Each AWS Network Security Manager entity names which of the four it is, so the one
        // set of arms serves every type; the catalogue still lists every provisioned type here.
        NETWORK_SECURITY_MANAGER_RULE => Some(Provisioner::NetworkSecurityManagerEntity(
            network_security_manager::Entity::Rule,
        )),
        NETWORK_SECURITY_MANAGER_TEMPLATE => Some(Provisioner::NetworkSecurityManagerEntity(
            network_security_manager::Entity::Template,
        )),
        NETWORK_SECURITY_MANAGER_POLICY => Some(Provisioner::NetworkSecurityManagerEntity(
            network_security_manager::Entity::Policy,
        )),
        NETWORK_SECURITY_MANAGER_SCOPE => Some(Provisioner::NetworkSecurityManagerEntity(
            network_security_manager::Entity::Scope,
        )),
        BACKUP_GATEWAY_HYPERVISOR => Some(Provisioner::BackupGatewayHypervisor),
        access_analyzer::ACCESSANALYZER_ANALYZER | access_analyzer::ACCESSANALYZER_ARCHIVE_RULE => {
            access_analyzer_provisioner_for(resource_type).map(Provisioner::AccessAnalyzerResource)
        }
        MEDIACONVERT_CERTIFICATE_ASSOCIATION => {
            Some(Provisioner::MediaConvertCertificateAssociation)
        }
        // Each Lake Formation grant names which of the two types it is, so the one set of
        // arms serves both; the catalogue still lists every provisioned type here.
        LAKEFORMATION_PERMISSIONS => Some(Provisioner::LakeFormationPermissions(
            lake_formation_permissions::Grant::Legacy,
        )),
        LAKEFORMATION_PRINCIPAL_PERMISSIONS => Some(Provisioner::LakeFormationPermissions(
            lake_formation_permissions::Grant::Principal,
        )),
        LAKEFORMATION_DATA_CELLS_FILTER => Some(Provisioner::LakeFormationDataCellsFilter),
        EC2_CLIENT_VPN_ENDPOINT => Some(Provisioner::Ec2ClientVpnEndpoint),
        EC2_CLIENT_VPN_AUTHORIZATION_RULE => Some(Provisioner::Ec2ClientVpnAuthorizationRule),
        REKOGNITION_COLLECTION => Some(Provisioner::RekognitionCollection),
        REKOGNITION_PROJECT => Some(Provisioner::RekognitionProject),
        REKOGNITION_DATASET => Some(Provisioner::RekognitionDataset),
        VPCLATTICE_SERVICE_NETWORK => Some(Provisioner::VpcLatticeServiceNetwork),
        VPCLATTICE_ACCESS_LOG_SUBSCRIPTION => {
            Some(Provisioner::VpcLatticeAccessLogSubscription)
        }
        // The one Amazon Location type that declares no resource of its own: the association
        // between a tracker and a geofence collection, whose arms are the two calls that make
        // and remove it ([`location_resources`]).
        LOCATION_TRACKER_CONSUMER => Some(Provisioner::LocationTrackerConsumer),
        // The Amazon Bedrock AgentCore family's entries are catalogued beside that family's
        // own type names and arms ([`type_registry`]), so adding one of its types is a change
        // to that file alone; the Amazon VPC Lattice family's are catalogued beside its own
        // arms the same way ([`vpc_lattice_resources`]); every other type answers `None` and
        // is left declared-only.
        _ => agentcore_provisioner_for(resource_type)
            .or_else(|| {
                personalize_provisioner_for(resource_type).map(Provisioner::PersonalizeResource)
            })
            .or_else(|| {
                sms_voice_provisioner_for(resource_type).map(Provisioner::SmsVoiceResource)
            })
            .or_else(|| {
                mail_manager_provisioner_for(resource_type)
                    .map(Provisioner::MailManagerResource)
            })
            // The six Amazon SES API v2 types are catalogued beside their own arms the same
            // way ([`ses_v2_resources`]).
            .or_else(|| {
                ses_v2_provisioner_for(resource_type).map(Provisioner::SesV2Resource)
            })
            .or_else(|| {
                ivs_realtime_provisioner_for(resource_type)
                    .map(Provisioner::IvsRealTimeResource)
            })
            .or_else(|| {
                mediapackagev2_provisioner_for(resource_type)
                    .map(Provisioner::MediaPackageV2Resource)
            })
            .or_else(|| {
                vpc_lattice_provisioner_for(resource_type)
                    .map(Provisioner::VpcLatticeResource)
                    .or_else(|| lex_bots::kind_of(resource_type).map(Provisioner::LexBot))
            })
            .or_else(|| {
                bedrock_data_automation_provisioner_for(resource_type)
                    .map(Provisioner::BedrockDataAutomation)
            })
            // The six NAMED Amazon Location types are catalogued beside their own arms
            // ([`location_resources`]), so adding one of them is a change to that file alone.
            .or_else(|| {
                location_resources::resource_of(resource_type)
                    .map(Provisioner::LocationResource)
            })
            // The six Amazon GameLift Servers game-hosting ESTATE types are catalogued beside
            // their own arms the same way ([`gamelift_estate`]).
            .or_else(|| {
                gamelift_estate::resource_of(resource_type).map(Provisioner::GameLiftEstate)
            })
            // The four Amazon AppStream 2.0 types are catalogued beside their own arms the
            // same way ([`appstream_resources`]).
            .or_else(|| {
                appstream_resources::resource_of(resource_type)
                    .map(Provisioner::AppStreamResource)
            }),
    }
}
