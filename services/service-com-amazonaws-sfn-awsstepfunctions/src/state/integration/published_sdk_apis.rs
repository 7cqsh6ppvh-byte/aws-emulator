// SPDX-License-Identifier: CC0-1.0

//! Whether a `Resource` of the AWS SDK integration family names an API Amazon Web
//! Services publishes that integration for.
//!
//! One concern, held in one file, and a CREATE-time question rather than a data-plane
//! one: [`super::read`] answers which call this emulator MAKES for a `Resource` and
//! declines everything else with a cause an execution fails under, while this answers
//! whether the pair the `Resource` writes names an API of that service at all. The two
//! are different questions, and the answers differ: an operation of a real service that
//! this emulator binds no request for is created and reported at the state its execution
//! reaches ([`super::resource_form`] states why the catalogue is not the language), while
//! a pair that names no API — a service no AWS SDK gives that name, an action spelled as
//! no SDK spells one, or an action the named service's model does not declare — is a
//! defect of the DEFINITION, which the service refuses where the document is submitted
//! ([`super::super::asl::diagnose`] reports it under `SCHEMA_VALIDATION_FAILED`).
//!
//! WHICH operations a service has is that service's own model's fact, which no crate here
//! can read at runtime, so it is read from the tree's single statement of the APIs a
//! target naming an API operation may name
//! ([`::service_common::universal_target_apis`]) — the same statement the other services
//! whose target is written `aws-sdk:<service>:<action>` read it from. A service that
//! statement holds no APIs for is NOT judged on its actions: AWS's AWS SDK integrations
//! span far more services than any list of operations here, so refusing a definition for
//! an unlisted service's action would refuse one the service accepts. WHICH SERVICES the
//! family names at all is the other half, and is stated here ([`SDK_SERVICE_IDS`]).

use super::*;

/// The `(service, action)` an AWS SDK integration's `Resource` names, with the
/// integration PATTERN written after the action dropped; `None` for text that is not a
/// `Resource` of that family at all.
///
/// The form is the family's own — `arn:<partition>:states:::aws-sdk:<service>:<action>`,
/// with no Region and no account, which is what [`super::read`] reads it as — so an
/// optimized integration, an activity, a function and anything that is not an ARN answer
/// `None` and are judged by the rules that are about them.
#[must_use]
pub fn aws_sdk_pair(resource: &str) -> Option<(&str, &str)> {
    let fields: Vec<&str> = resource.splitn(6, ':').collect();
    let ["arn", partition, namespace, region, account, rest] = fields.as_slice() else {
        return None;
    };
    if partition.is_empty()
        || *namespace != STATES_NAMESPACE
        || !region.is_empty()
        || !account.is_empty()
    {
        return None;
    }
    let (family, tail) = rest.split_once(':')?;
    if family != AWS_SDK_SEGMENT {
        return None;
    }
    let (service, action) = tail.split_once(':')?;
    // "<action>.sync" and "<action>.waitForTaskToken" name a PATTERN after the action,
    // which is what finishes the task rather than part of what is called. Text carrying a
    // `.` followed by none of the patterns the language defines names no action at all,
    // which is the FORM rule's answer ([`super::names_a_task`]) and not this one's.
    let action = match action.split_once('.') {
        Some((action, pattern)) => pattern_after_a_dot(pattern).map(|_| action)?,
        None => action,
    };
    (!service.is_empty() && !action.is_empty()).then_some((service, action))
}

/// Whether `service` and `api` name an API of the AWS SDK integration family: a service
/// spelled the way an AWS SDK names one and known to be a service at all, an action
/// spelled the way an SDK names one, and — for a service whose APIs the tree states — an
/// action that service's model declares.
#[must_use]
pub fn names_a_published_sdk_api(service: &str, api: &str) -> bool {
    is_sdk_service_id(service)
        && SDK_SERVICE_IDS.contains(&service)
        && !names_a_service_by_another_name(service)
        && is_sdk_api_name(api)
        && ::service_common::universal_target_apis::apis_of(service)
            .is_none_or(|apis| apis.names(api))
}

/// Whether `service` is written the way an SDK service id is when this family names a
/// service by it: that id lower-cased with its spaces dropped ([`Api::sdk_token`]), so
/// lower-case letters and digits and nothing else.
fn is_sdk_service_id(service: &str) -> bool {
    !service.is_empty()
        && service
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

/// Whether `service` names a service this emulator holds the SDK service id of by
/// ANOTHER of that service's names — its endpoint prefix or its ARN namespace — which is
/// a name no AWS SDK gives it, so it names no API of this family.
///
/// Both names come from the same statement of those services' wire facts the call itself
/// is resolved from ([`APIS`]), so the two cannot disagree about which name is which.
fn names_a_service_by_another_name(service: &str) -> bool {
    APIS.iter()
        .any(|api| (api.endpoint_prefix == service || api.namespace == service) && api.sdk_token() != service)
}

/// Whether `api` is written in the lowerCamelCase an SDK names an operation in: a
/// lower-case letter and then letters and digits, so the capitalised form of the same
/// name is not one.
fn is_sdk_api_name(api: &str) -> bool {
    let mut characters = api.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && characters.all(|character| character.is_ascii_alphanumeric())
}

/// Every SDK service id this family's `Resource` may name a service by.
///
/// Source: the AWS SDK service ids Amazon Web Services PUBLISHES — the
/// `com.amazonaws.<id>` namespace each service's own Smithy model carries, which is that
/// service's SDK id lower-cased with its spaces dropped ([`Api::sdk_token`]). The
/// entries are those ids: the services this tree carries a model for and, beside them,
/// the AWS SDK services it carries no model for — AWS publishes an integration for those
/// just the same, so a definition naming one is created exactly as before, and nothing
/// about whether this emulator can CALL a service is read from this list.
///
/// It is a LIST rather than a rule for the reason the tree's statement of those services'
/// APIs is one ([`::service_common::universal_target_apis`]): which names Amazon Web
/// Services publishes an AWS SDK integration under is not a fact of this service's model,
/// and no crate here can read another service's at runtime. A name outside it is no AWS
/// SDK service name, which is what makes a `Resource` naming one a defect of the
/// definition rather than work to report at the state; the list is checked against this
/// crate's own integration tables by the test below, so a service this emulator calls can
/// never be missing from it.
const SDK_SERVICE_IDS: &[&str] = &[
    "abusesignal",
    "accessanalyzer",
    "account",
    "accountaccess",
    "accountaccessruntime",
    "acm",
    "acmpca",
    "agentdiscovery",
    "agentregistry",
    "agentregistrycontrol",
    "aiops",
    "amp",
    "amplify",
    "amplifybackend",
    "amplifygen3",
    "amplifyuibuilder",
    "apigateway",
    "apigatewaymanagementapi",
    "apigatewayv2",
    "apiportal",
    "appconfig",
    "appconfigcloudextension",
    "appconfigdata",
    "appfabric",
    "appflow",
    "appintegrations",
    "applicationautoscaling",
    "applicationcostprofiler",
    "applicationdiscoveryservice",
    "applicationinsights",
    "applicationsignals",
    "appmesh",
    "appmonetization",
    "apprunner",
    "appstream",
    "appsync",
    "arcregionswitch",
    "arczonalshift",
    "artifact",
    "athena",
    "auditmanager",
    "autoscaling",
    "autoscalingplans",
    "b2bi",
    "backup",
    "backupexternal",
    "backupgateway",
    "backupsearch",
    "batch",
    "bcmdashboards",
    "bcmdataexports",
    "bcmpricingcalculator",
    "bcmrecommendedactions",
    "bedrock",
    "bedrockagent",
    "bedrockagentcore",
    "bedrockagentcorecontrol",
    "bedrockagentruntime",
    "bedrockdataautomation",
    "bedrockdataautomationruntime",
    "bedrockruntime",
    "billing",
    "billingconductor",
    "braket",
    "budgets",
    "chatbot",
    "chime",
    "chimesdkidentity",
    "chimesdkmediapipelines",
    "chimesdkmeetings",
    "chimesdkmessaging",
    "chimesdkvoice",
    "cleanrooms",
    "cleanroomsml",
    "cloud9",
    "cloudcontrol",
    "clouddirectory",
    "cloudextensions",
    "cloudformation",
    "cloudfront",
    "cloudfrontkeyvaluestore",
    "cloudhsm",
    "cloudhsmv2",
    "cloudsearch",
    "cloudsearchdomain",
    "cloudtrail",
    "cloudtraildata",
    "cloudwatch",
    "cloudwatchevents",
    "cloudwatchlogs",
    "cloudwatchomni",
    "codeartifact",
    "codebuild",
    "codecatalyst",
    "codecommit",
    "codeconnections",
    "codedeploy",
    "codeguruprofiler",
    "codegurureviewer",
    "codegurusecurity",
    "codepipeline",
    "codestar",
    "codestarconnections",
    "codestarnotifications",
    "cognitoidentity",
    "cognitoidentityprovider",
    "cognitosync",
    "comprehend",
    "comprehendmedical",
    "computeoptimizer",
    "computeoptimizerautomation",
    "configservice",
    "connect",
    "connectcampaigns",
    "connectcampaignsv2",
    "connectcases",
    "connectcontactlens",
    "connecthealth",
    "connectparticipant",
    "connectscheduling",
    "continuum",
    "controlcatalog",
    "controltower",
    "costandusagereportservice",
    "costexplorer",
    "costoptimizationhub",
    "credentialbroker",
    "credentialbrokercontrol",
    "customerprofiles",
    "databasemigrationservice",
    "databrew",
    "dataexchange",
    "datapipeline",
    "datasync",
    "datazone",
    "dax",
    "deadline",
    "detective",
    "devicefarm",
    "devopsagent",
    "devopsguru",
    "directconnect",
    "directoryservice",
    "directoryservicedata",
    "dlm",
    "docdb",
    "docdbelastic",
    "drs",
    "dsql",
    "dynamodb",
    "dynamodbstreams",
    "ebs",
    "ec2",
    "ec2instanceconnect",
    "ecr",
    "ecrpublic",
    "ecs",
    "efs",
    "eks",
    "eksauth",
    "elasticache",
    "elasticbeanstalk",
    "elasticinference",
    "elasticloadbalancing",
    "elasticloadbalancingv2",
    "elasticsearchservice",
    "elastictranscoder",
    "elbproxy",
    "elementalinference",
    "emr",
    "emrcontainers",
    "emrserverless",
    "endusermessaging",
    "entityresolution",
    "eventbridge",
    "eventbridgev2",
    "evidently",
    "evs",
    "finspace",
    "finspacedata",
    "firehose",
    "fis",
    "fms",
    "forecast",
    "forecastquery",
    "frauddetector",
    "freetier",
    "fsx",
    "gamelift",
    "gameliftstreams",
    "geomaps",
    "geoplaces",
    "georoutes",
    "glacier",
    "globalaccelerator",
    "glue",
    "grafana",
    "greengrass",
    "greengrassv2",
    "groundstation",
    "guardduty",
    "health",
    "healthlake",
    "honeycode",
    "iam",
    "iamtoolbox",
    "identitystore",
    "imagebuilder",
    "inspector",
    "inspector2",
    "inspectorscan",
    "interconnect",
    "internetmonitor",
    "invoicing",
    "iot",
    "iotanalytics",
    "iotdataplane",
    "iotdeviceadvisor",
    "iotevents",
    "ioteventsdata",
    "iotfleethub",
    "iotfleetwise",
    "iotjobsdataplane",
    "iotmanagedintegrations",
    "iotsecuretunneling",
    "iotsitewise",
    "iotthingsgraph",
    "iottwinmaker",
    "iotwireless",
    "ivs",
    "ivschat",
    "ivsrealtime",
    "kafka",
    "kafkaconnect",
    "kendra",
    "kendraranking",
    "keyspaces",
    "keyspacesstreams",
    "kinesis",
    "kinesisanalytics",
    "kinesisanalyticsv2",
    "kinesisvideo",
    "kinesisvideoarchivedmedia",
    "kinesisvideomedia",
    "kinesisvideosignaling",
    "kinesisvideowebrtcstorage",
    "kms",
    "lakeformation",
    "lambda",
    "lambdacore",
    "lambdamicrovms",
    "lambdaweb",
    "launchwizard",
    "lexmodelbuildingservice",
    "lexmodelsv2",
    "lexruntimeservice",
    "lexruntimev2",
    "licensemanager",
    "licensemanagerlinuxsubscriptions",
    "licensemanagerusersubscriptions",
    "lightsail",
    "location",
    "lookoutequipment",
    "lookoutmetrics",
    "lookoutvision",
    "m2",
    "machinelearning",
    "macie",
    "macie2",
    "mailmanager",
    "managedblockchain",
    "managedblockchainquery",
    "marketplaceagreement",
    "marketplacecatalog",
    "marketplacecommerceanalytics",
    "marketplacedeployment",
    "marketplacediscovery",
    "marketplaceentitlementservice",
    "marketplacemetering",
    "marketplacereporting",
    "mediaconnect",
    "mediaconvert",
    "medialive",
    "mediapackage",
    "mediapackagev2",
    "mediapackagevod",
    "mediastore",
    "mediastoredata",
    "mediatailor",
    "medicalimaging",
    "memorydb",
    "mgn",
    "migrationhub",
    "migrationhubconfig",
    "migrationhuborchestrator",
    "migrationhubrefactorspaces",
    "migrationhubstrategy",
    "mpa",
    "mq",
    "mturk",
    "mwaa",
    "mwaaserverless",
    "neptune",
    "neptunedata",
    "neptunegraph",
    "networkfirewall",
    "networkflowmonitor",
    "networkmanager",
    "networkmonitor",
    "networksecuritymanager",
    "nimble",
    "notifications",
    "notificationscontacts",
    "novaact",
    "oam",
    "observabilityadmin",
    "odb",
    "omics",
    "opensearch",
    "opensearchmemory",
    "opensearchserverless",
    "opsworks",
    "opsworkscm",
    "organizations",
    "osis",
    "outposts",
    "panorama",
    "partnercentralaccount",
    "partnercentralbenefits",
    "partnercentralchannel",
    "partnercentralmarketing",
    "partnercentralrevenuemeasurement",
    "partnercentralselling",
    "paymentcryptography",
    "paymentcryptographydata",
    "payments",
    "pcaconnectorad",
    "pcaconnectorscep",
    "pcs",
    "personalize",
    "personalizeevents",
    "personalizeruntime",
    "pi",
    "pinpoint",
    "pinpointemail",
    "pinpointsmsvoice",
    "pinpointsmsvoicev2",
    "pipes",
    "polly",
    "pricing",
    "pricingplanmanager",
    "privatenetworks",
    "proton",
    "qapps",
    "qbusiness",
    "qconnect",
    "qldb",
    "qldbsession",
    "quicksight",
    "ram",
    "rbin",
    "rds",
    "rdsdata",
    "redshift",
    "redshiftdata",
    "redshiftserverless",
    "rekognition",
    "repostspace",
    "resiliencehub",
    "resiliencehubv2",
    "resourceexplorer2",
    "resourcegroups",
    "resourcegroupstaggingapi",
    "robomaker",
    "rolesanywhere",
    "route53",
    "route53domains",
    "route53globalresolver",
    "route53profiles",
    "route53recoverycluster",
    "route53recoverycontrolconfig",
    "route53recoveryreadiness",
    "route53resolver",
    "rtbfabric",
    "rum",
    "s3",
    "s3control",
    "s3files",
    "s3outposts",
    "s3tables",
    "s3vectors",
    "sagemaker",
    "sagemakera2iruntime",
    "sagemakeredge",
    "sagemakerfeaturestoreruntime",
    "sagemakergatewayruntime",
    "sagemakergeospatial",
    "sagemakerinferencerouterruntime",
    "sagemakerjobruntime",
    "sagemakermetrics",
    "sagemakerruntime",
    "sagemakerruntimehttp2",
    "sagemakertrainingsessionruntime",
    "savingsplans",
    "scheduler",
    "schemas",
    "secretsmanager",
    "securityagent",
    "securityhub",
    "securityir",
    "securitylake",
    "serverlessapplicationrepository",
    "servicecatalog",
    "servicecatalogappregistry",
    "servicediscovery",
    "servicequotas",
    "ses",
    "sesv2",
    "sfn",
    "shield",
    "signer",
    "signerdata",
    "signin",
    "simpledb",
    "simpledbv2",
    "simspaceweaver",
    "sms",
    "snowball",
    "snowdevicemanagement",
    "sns",
    "socialmessaging",
    "sqs",
    "ssm",
    "ssmcontacts",
    "ssmguiconnect",
    "ssmincidents",
    "ssmquicksetup",
    "ssmsap",
    "sso",
    "ssoadmin",
    "ssooidc",
    "storagegateway",
    "sts",
    "supplychain",
    "support",
    "supportapp",
    "supportauthz",
    "sustainability",
    "swf",
    "synthetics",
    "taxsettings",
    "textract",
    "timestreaminfluxdb",
    "timestreamquery",
    "timestreamwrite",
    "tnb",
    "transcribe",
    "transcribestreaming",
    "transfer",
    "translate",
    "trustedadvisor",
    "uxc",
    "verifiedpermissions",
    "voiceid",
    "vpclattice",
    "waf",
    "wafregional",
    "wafv2",
    "wellarchitected",
    "wickr",
    "wisdom",
    "workdocs",
    "worklink",
    "workmail",
    "workmailmessageflow",
    "workspaces",
    "workspacesinstances",
    "workspacesthinclient",
    "workspacesweb",
    "xray",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every service this emulator makes an AWS SDK integration call to is a
    /// service [`SDK_SERVICE_IDS`] names, under the token that family names it by — so a
    /// definition can never be refused for naming a service this emulator itself calls.
    #[test]
    fn every_called_service_is_one_the_family_may_name() {
        for api in APIS.iter().chain(AWS_SDK_APIS.iter().copied()) {
            let token = api.sdk_token();
            assert!(
                SDK_SERVICE_IDS.contains(&token.as_str()),
                "case {:?}: the SDK token {token:?} of a called service must be a named \
                 service id",
                api.sdk_id
            );
        }
    }

    /// RULE: the list is sorted and holds no name twice, and every entry is spelled the
    /// way this family names a service — which is what makes a lookup in it a lookup of
    /// the token a `Resource` writes.
    #[test]
    fn the_list_is_a_sorted_set_of_sdk_service_ids() {
        let mut sorted = SDK_SERVICE_IDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            SDK_SERVICE_IDS.len(),
            "the list must hold no service twice"
        );
        assert_eq!(
            sorted, SDK_SERVICE_IDS,
            "the list must be sorted, so a reader can find a name in it"
        );
        for service in SDK_SERVICE_IDS {
            assert!(
                is_sdk_service_id(service),
                "case {service:?}: every entry is spelled as an SDK service id"
            );
        }
    }

    /// RULE: a pair names an API of this family when the service is one of its services,
    /// the action is spelled as an SDK operation, and — where the tree states that
    /// service's APIs — the action is one of them.
    ///
    /// The rows span what the rule generalises over: a service whose APIs are stated and
    /// an action of it, the same service and an action it does not declare, a service
    /// whose APIs are not stated (so nothing is claimed about its actions), a service no
    /// SDK names, a service named by its ARN namespace instead of its SDK id, and an
    /// action in the model's own upper camel case.
    #[test]
    fn a_pair_names_an_api_when_both_halves_do() {
        // (case, service, action, whether the pair names an API of this family)
        for (case, service, api, expected) in [
            ("an action of a service whose APIs are stated", "sqs", "sendMessage", true),
            ("an action that service does not declare", "sqs", "noSuchOperation", false),
            ("another stated service's action", "sqs", "putItem", false),
            ("an action of a service whose APIs are not stated", "ecr", "describeImages", true),
            ("an action of a service this tree carries no model for", "qldb", "listLedgers", true),
            ("another such service", "robomaker", "listRobots", true),
            ("an action this emulator binds no request for", "s3", "getObjectTorrent", true),
            ("a service no SDK names", "bogusservice", "someAction", false),
            ("a service named by its ARN namespace", "states", "listStateMachines", false),
            ("an action in the model's upper camel case", "dynamodb", "PutItem", false),
            ("an empty action", "dynamodb", "", false),
            ("an empty service", "", "putItem", false),
        ] {
            let read = names_a_published_sdk_api(service, api);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected} for {service}:{api}, got {read}"
            );
        }
    }

    /// RULE: only a `Resource` of the AWS SDK family states a pair, and the integration
    /// PATTERN written after an action is not part of the action.
    #[test]
    fn only_an_aws_sdk_resource_states_a_pair() {
        // (case, the Resource, the pair it states)
        for (case, resource, expected) in [
            (
                "the family's own form",
                "arn:aws:states:::aws-sdk:sqs:sendMessage",
                Some(("sqs", "sendMessage")),
            ),
            (
                "a pattern after the action",
                "arn:aws:states:::aws-sdk:lambda:invoke.waitForTaskToken",
                Some(("lambda", "invoke")),
            ),
            (
                "text after a dot that names no pattern",
                "arn:aws:states:::aws-sdk:lambda:invoke.nonsense",
                None,
            ),
            (
                "the optimized family",
                "arn:aws:states:::dynamodb:putItem",
                None,
            ),
            (
                "an activity of this service",
                "arn:aws:states:us-west-2:000000000000:activity:worker",
                None,
            ),
            ("text that is not an ARN", "aws-sdk:sqs:sendMessage", None),
            (
                "the family's form with a region and an account",
                "arn:aws:states:us-west-2:000000000000:aws-sdk:sqs:sendMessage",
                None,
            ),
            (
                "no action after the service",
                "arn:aws:states:::aws-sdk:sqs",
                None,
            ),
        ] {
            let read = aws_sdk_pair(resource);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?} for {resource}, got {read:?}"
            );
        }
    }
}
