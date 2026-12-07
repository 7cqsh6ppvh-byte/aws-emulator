// SPDX-License-Identifier: CC0-1.0

//! The identity and metadata a published control is served with.
//!
//! The rules under test, read off the modeled `ControlSummary` / `GetControlResponse`
//! (`smithy_query(query="operation", operation="ListControls,GetControl")`) and the
//! documentation of their members:
//!
//! 1. The catalog is an Amazon Web Services-published, account-independent read-only
//!    dataset — its ARNs carry neither account nor Region — so every control is served
//!    with the catalog's OWN published identity and metadata: the opaque identifier its
//!    published ARN carries, the designators it is published under, its name, its
//!    severity and the resource types it governs ("If GovernedResources cannot be
//!    represented by available resource types, it's returned as an empty list").
//! 2. `Implementation` does not identify a control: the catalog publishes a SEPARATE
//!    control for every surface and scope it governs, so two controls may report one
//!    implementation type and identifier — an account-wide control and a log-archive
//!    one over the same AWS Config managed rule — each under its own ARN and its own
//!    designator, and neither may be dropped or merged into the other.
//! 3. `ParameterRequirementSummary` summarises the parameters a caller supplies when it
//!    enables the control, which are the parameters of the surface implementing it: a
//!    control over an AWS Config managed rule that takes input parameters accepts them
//!    (`OPTIONAL`), one over a rule that takes none supports none (`NONE`), and a
//!    control deployed as a policy or a hook summarises its exemption parameters.
//! 4. `CreateTime` is the instant the catalog publishes as the control's release time, so
//!    a control the catalog records one for is served with THAT instant. The whole of a
//!    control's published text and dating is `all/published_control_release_record.rs`;
//!    here it is asserted for the identity this suite records.
//! 5. That identity is what `GetControl` RESOLVES: the ARN carrying a published opaque
//!    identifier reads back with the control's whole record — `GetControl` "[r]eturns
//!    details about a specific control" and `ResourceNotFoundException` means "[t]he
//!    requested resource does not exist" — and the control's `Scope` decides whether
//!    `DeployableRegions` applies to it, because "controls that have the value GLOBAL in
//!    the Scope field do not show the DeployableRegions field".
//! 6. Rule 5 holds for a control of EVERY behaviour class the catalog publishes — the
//!    checks a detective control reports, the policy a preventive control is deployed as
//!    and the CloudFormation hook a proactive control is — because which class a control
//!    belongs to is content the catalog publishes about it, not a condition on being in
//!    the catalog at all.
//! 7. `Name` and `Description` are published CONTENT: the catalog is account-independent,
//!    so the text it publishes for a control ARN is fixed, and every reader of the
//!    control — the listing, a resumed walk of it and the `GetControl` read — serves that
//!    text character for character rather than a summary, an expansion or a paraphrase of
//!    it.
//!
//! Each test is a TABLE spanning the class rather than one control picked by hand: the
//! rows differ in designator family (`CONFIG.…`, `AWS-GR_…`, `CT.…`, `SH.…`),
//! implementation surface, severity, parameter summary, governed-resource shape and
//! whether the implementation is shared with another control.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::control_catalog::{catalog_arn, drain, error_code, strings, Emulator};

/// One published control, as the catalog publishes it.
///
/// Source: the Control Catalog's own published control list — each control's ARN
/// (`arn:{PARTITION}:controlcatalog:::control/{identifier}`), the designators it is
/// published under, its name, its severity and its governed resource types — together
/// with the input parameters of the AWS Config managed rule named in `implementation`,
/// which is what its `ParameterRequirementSummary` summarises.
struct PublishedControl {
    /// A designator the control is published under, which identifies it catalog-wide.
    alias: &'static str,
    /// The opaque identifier the control's published catalog ARN carries.
    identifier: &'static str,
    name: &'static str,
    severity: &'static str,
    parameter_requirement_summary: &'static str,
    governed_resources: &'static [&'static str],
    /// `(ImplementationType, ImplementationIdentifier)`.
    implementation: (&'static str, &'static str),
}

/// The AWS Config implementation type, as the catalog spells it.
const CONFIG_RULE: &str = "AWS::Config::ConfigRule";

/// The Security Hub implementation type, as the catalog spells it.
const SECURITY_HUB_CONTROL: &str = "AWS::SecurityHub::SecurityControl";

/// Controls whose published catalog identity the catalog records, spanning the
/// designator families the catalog publishes controls under (`CONFIG.…`, `AWS-GR_…` and
/// `SH.…`), both implementation surfaces behind them, every severity the rows carry,
/// both parameter summaries an AWS Config-implemented control can have, an empty and a
/// non-empty governed-resource list, and both members of each pair of controls that
/// share one Config rule.
const PUBLISHED_CONTROLS: &[PublishedControl] = &[
    PublishedControl {
        alias: "CONFIG.CLOUDTRAIL.DT.10",
        identifier: "d5kdbugbadk3r481vtwnvoynv",
        name: "Checks that there is at least one multi-region AWS CloudTrail",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::CloudTrail::Trail"],
        implementation: (CONFIG_RULE, "MULTI_REGION_CLOUD_TRAIL_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.S3.DT.8",
        identifier: "d4wgeffz6izrb627c2yb8nq8d",
        name: "Checks if S3 buckets have default encryption enabled or have bucket \
               policies that explicitly deny put-object requests without server side \
               encryption using AES-256 or AWS KMS",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_SERVER_SIDE_ENCRYPTION_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.S3.DT.15",
        identifier: "e5efjudq0b347dgxn86o8fg2o",
        name: "Checks if S3 buckets have policies that require requests to use SSL/TLS",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_SSL_REQUESTS_ONLY"),
    },
    PublishedControl {
        alias: "CONFIG.EC2.DT.48",
        identifier: "22484xhzccf9twis5gmdt7uic",
        name: "Checks if Amazon Virtual Private Cloud (Amazon VPC) flow logs are found \
               and enabled for all Amazon VPCs",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::EC2::VPC"],
        implementation: (CONFIG_RULE, "VPC_FLOW_LOGS_ENABLED"),
    },
    PublishedControl {
        alias: "AWS-GR_S3_BUCKET_PUBLIC_READ_PROHIBITED",
        identifier: "8sw3pbid15t9cbww8d2w2qwgf",
        name: "Disallow public read access to S3 buckets",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_PUBLIC_READ_PROHIBITED"),
    },
    PublishedControl {
        alias: "AWS-GR_AUDIT_BUCKET_PUBLIC_READ_PROHIBITED",
        identifier: "9jzlkwys54gzgsx3pmkqnx8l1",
        name: "Disallow public read access to log archive",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_PUBLIC_READ_PROHIBITED"),
    },
    PublishedControl {
        alias: "AWS-GR_S3_BUCKET_PUBLIC_WRITE_PROHIBITED",
        identifier: "9j9nwxj789d82sypnukhyyowy",
        name: "Disallow public write access to S3 buckets",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_PUBLIC_WRITE_PROHIBITED"),
    },
    PublishedControl {
        alias: "AWS-GR_AUDIT_BUCKET_PUBLIC_WRITE_PROHIBITED",
        identifier: "ci9ov6vzjoi6vzkajgademvvo",
        name: "Disallow public write access to log archive",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_PUBLIC_WRITE_PROHIBITED"),
    },
    PublishedControl {
        alias: "AWS-GR_RDS_SNAPSHOTS_PUBLIC_PROHIBITED",
        identifier: "1h4eyqyyonp19dlrreqf1i3w0",
        name: "Disallow public access to RDS database snapshots",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        // The catalog publishes no available resource type for what this control
        // governs, so the list is served empty.
        governed_resources: &[],
        implementation: (CONFIG_RULE, "RDS_SNAPSHOTS_PUBLIC_PROHIBITED"),
    },
    PublishedControl {
        alias: "AWS-GR_RDS_STORAGE_ENCRYPTED",
        identifier: "e34kieahgkm0lggs5g0s412jt",
        name: "Disallow RDS database instances without storage encryption",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::RDS::DBInstance"],
        implementation: (CONFIG_RULE, "RDS_STORAGE_ENCRYPTED"),
    },
    PublishedControl {
        alias: "SH.CloudTrail.1",
        identifier: "435u8u4w5bsf02tkxga5jisbc",
        name: "CloudTrail should be enabled and configured with at least one multi-Region \
               trail that includes read and write management events",
        severity: "HIGH",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::CloudTrail::Trail"],
        implementation: (SECURITY_HUB_CONTROL, "CloudTrail.1"),
    },
    PublishedControl {
        alias: "SH.IAM.4",
        identifier: "ezfflnh8xgshxb78grtt5sjc5",
        name: "IAM root user access key should not exist",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        // What this control governs — the account's own root user credentials — no
        // available resource type represents, so the catalog publishes the list empty.
        governed_resources: &[],
        implementation: (SECURITY_HUB_CONTROL, "IAM.4"),
    },
    PublishedControl {
        alias: "SH.IAM.5",
        identifier: "6g3gbim493yofkc9eg6vvnahm",
        name: "MFA should be enabled for all IAM users that have a console password",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::IAM::User"],
        implementation: (SECURITY_HUB_CONTROL, "IAM.5"),
    },
    // The AWS Config-implemented controls the catalog publishes under a `CONFIG.…`
    // designator, and the Control Tower controls an AWS Config managed rule implements.
    // They span both designator families over one implementing surface, a control whose
    // governed-resource list the catalog publishes empty because no available resource
    // type represents what it governs, every severity the catalog ranks them at, and the
    // TWO controls published over one Config rule (`CLOUD_TRAIL_ENABLED`), one per
    // governed scope.
    PublishedControl {
        alias: "CONFIG.ACCOUNT.DT.1",
        identifier: "4x11tie7h25sws4g7ilakhcb7",
        name: "Rule checks whether AWS account is part of AWS Organizations",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        // An account's membership of an organization has no resource type of its own.
        governed_resources: &[],
        implementation: (CONFIG_RULE, "ACCOUNT_PART_OF_ORGANIZATIONS"),
    },
    PublishedControl {
        alias: "CONFIG.EC2.DT.1",
        identifier: "27lgd3oknluio5kzcl324kr0d",
        name: "Checks whether detailed monitoring is enabled for EC2 instances",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::EC2::Instance"],
        implementation: (CONFIG_RULE, "EC2_INSTANCE_DETAILED_MONITORING_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.LOGS.DT.1",
        identifier: "497wrm2xnk1wxlf4obrdo7mej",
        name: "Checks if Amazon CloudWatch Log Groups are encrypted with any AWS KMS key \
               or a specified AWS KMS key Id",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::Logs::LogGroup"],
        implementation: (CONFIG_RULE, "CLOUDWATCH_LOG_GROUP_ENCRYPTED"),
    },
    PublishedControl {
        alias: "AWS-GR_DETECT_CLOUDTRAIL_ENABLED_ON_MEMBER_ACCOUNTS",
        identifier: "8sdhbqfe2fsmh3b1i2b24xaic",
        name: "Detect whether an AWS account has at least one AWS CloudTrail trail enabled \
               for a governed AWS Region.",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::CloudTrail::Trail"],
        implementation: (CONFIG_RULE, "CLOUD_TRAIL_ENABLED"),
    },
    PublishedControl {
        alias: "AWS-GR_DETECT_CLOUDTRAIL_ENABLED_ON_SHARED_ACCOUNTS",
        identifier: "1ln29qglgkigm9ajfka6u2p2u",
        name: "Detect whether a shared AWS account in the Security organizational unit has \
               at least one AWS CloudTrail trail enabled for a governed AWS Region.",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::CloudTrail::Trail"],
        implementation: (CONFIG_RULE, "CLOUD_TRAIL_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.CLOUDTRAIL.DT.9",
        identifier: "85z4kpyxbo5nepzfwbfwwxjx7",
        name: "Checks if AWS CloudTrail creates a signed digest file with logs",
        severity: "HIGH",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::CloudTrail::Trail"],
        implementation: (CONFIG_RULE, "CLOUD_TRAIL_LOG_FILE_VALIDATION_ENABLED"),
    },
    PublishedControl {
        alias: "AWS-GR_ENCRYPTED_VOLUMES",
        identifier: "503uicglhjkokaajywfpt6ros",
        name: "Enable encryption for EBS volumes attached to EC2 instances",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::EC2::Volume"],
        implementation: (CONFIG_RULE, "ENCRYPTED_VOLUMES"),
    },
    PublishedControl {
        alias: "CONFIG.GUARDDUTY.DT.9",
        identifier: "9xv17a25orapqa36e19o5b8lp",
        name: "Checks if Amazon GuardDuty is enabled in your AWS account and AWS Region",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::GuardDuty::Detector"],
        implementation: (CONFIG_RULE, "GUARDDUTY_ENABLED_CENTRALIZED"),
    },
    PublishedControl {
        alias: "CONFIG.IAM.DT.1",
        identifier: "dmb52g7tw004w9iede1pgb1fj",
        name: "Checks if the account password policy for AWS Identity and Access \
               Management (IAM) users meets the specified requirements indicated in the \
               parameters",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        // The account's own password policy, which no available resource type represents.
        governed_resources: &[],
        implementation: (CONFIG_RULE, "IAM_PASSWORD_POLICY"),
    },
    PublishedControl {
        alias: "CONFIG.IAM.DT.13",
        identifier: "9utgo6tl86bg3e9jaq073vmqw",
        name: "Checks if the root user access key is available",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        // The account's own root-user credentials, which no available resource type
        // represents.
        governed_resources: &[],
        implementation: (CONFIG_RULE, "IAM_ROOT_ACCESS_KEY_CHECK"),
    },
    PublishedControl {
        alias: "AWS-GR_IAM_USER_MFA_ENABLED",
        identifier: "7z1uzm6s8qk7ym7m0sm56cq0u",
        name: "Disallow access to IAM users without MFA",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::IAM::User"],
        implementation: (CONFIG_RULE, "IAM_USER_MFA_ENABLED"),
    },
    PublishedControl {
        alias: "AWS-GR_RESTRICTED_SSH",
        identifier: "6rilu41n0gb9w6mxrkyewoer4",
        name: "Disallow Internet connection via SSH",
        severity: "HIGH",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::EC2::SecurityGroup"],
        implementation: (CONFIG_RULE, "INCOMING_SSH_DISABLED"),
    },
    // The rest of the AWS Config-implemented surface this catalog records a published
    // identity for: controls published under a `CONFIG.…` designator beside Control Tower
    // controls published under their `AWS-GR_…` identifier, spanning both parameter
    // summaries, every severity the catalog ranks them at and both control scopes (an
    // account-wide check over IAM users and Regional checks over Regional resources).
    PublishedControl {
        alias: "CONFIG.APIGATEWAY.DT.10",
        identifier: "aayte0p9vah5rp97z6yfbytl2",
        name: "Checks if all methods in Amazon API Gateway stages have logging enabled",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::ApiGateway::Stage", "AWS::ApiGatewayV2::Stage"],
        implementation: (CONFIG_RULE, "API_GW_EXECUTION_LOGGING_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.KMS.DT.3",
        identifier: "7305ygy72ra2amwqjl1bqrmrw",
        name: "Checks if automatic key rotation is enabled for each key and matches to \
               the key ID of the customer created AWS KMS key",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::KMS::Key"],
        implementation: (CONFIG_RULE, "CMK_BACKING_KEY_ROTATION_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.DYNAMODB.DT.4",
        identifier: "a0ufrfbomg90qbskltuop262u",
        name: "Checks whether Amazon DynamoDB table is encrypted with AWS Key Management \
               Service (KMS)",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::DynamoDB::Table"],
        implementation: (CONFIG_RULE, "DYNAMODB_TABLE_ENCRYPTED_KMS"),
    },
    PublishedControl {
        alias: "CONFIG.ELASTICFILESYSTEM.DT.8",
        identifier: "8qmzz7l2841u6bvwpkiug38ta",
        name: "Checks whether Amazon EFS are configured to encrypt file data using AWS \
               KMS",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::EFS::FileSystem"],
        implementation: (CONFIG_RULE, "EFS_ENCRYPTED_CHECK"),
    },
    PublishedControl {
        alias: "CONFIG.OPENSEARCH.DT.9",
        identifier: "70u9gks728rcr33237rckvzbo",
        name: "Checks if Amazon OpenSearch Service domains have encryption at rest \
               configuration enabled",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::OpenSearchService::Domain"],
        implementation: (CONFIG_RULE, "OPENSEARCH_ENCRYPTED_AT_REST"),
    },
    PublishedControl {
        alias: "AWS-GR_EC2_INSTANCE_NO_PUBLIC_IP",
        identifier: "4v7xtm83uvvyulk1wwpm4qm3s",
        name: "Detect whether any Amazon EC2 instance has an associated public IPv4 \
               address",
        severity: "HIGH",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::EC2::Instance"],
        implementation: (CONFIG_RULE, "EC2_INSTANCE_NO_PUBLIC_IP"),
    },
    PublishedControl {
        alias: "AWS-GR_EKS_ENDPOINT_NO_PUBLIC_ACCESS",
        identifier: "aeellyghb27pbehyzua1nyena",
        name: "Detect whether an Amazon EKS endpoint is blocked from public access",
        severity: "HIGH",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::EKS::Cluster"],
        implementation: (CONFIG_RULE, "EKS_ENDPOINT_NO_PUBLIC_ACCESS"),
    },
    PublishedControl {
        alias: "AWS-GR_LAMBDA_FUNCTION_PUBLIC_ACCESS_PROHIBITED",
        identifier: "b2gzofz99eb7nsuj5g8wcimse",
        name: "Detect whether the AWS Lambda function policy attached to the Lambda \
               resource blocks public access",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::Lambda::Function"],
        implementation: (CONFIG_RULE, "LAMBDA_FUNCTION_PUBLIC_ACCESS_PROHIBITED"),
    },
    PublishedControl {
        alias: "AWS-GR_MFA_ENABLED_FOR_IAM_CONSOLE_ACCESS",
        identifier: "1fvktjhpo9wdpt3pjb2wsz7nt",
        name: "Disallow console access to IAM users without MFA",
        severity: "MEDIUM",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::IAM::User"],
        implementation: (CONFIG_RULE, "MFA_ENABLED_FOR_IAM_CONSOLE_ACCESS"),
    },
    PublishedControl {
        alias: "AWS-GR_RDS_INSTANCE_PUBLIC_ACCESS_CHECK",
        identifier: "4jc77cq1lcr7g64xywwypykv8",
        name: "Disallow public access to RDS database instances",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &["AWS::RDS::DBInstance"],
        implementation: (CONFIG_RULE, "RDS_INSTANCE_PUBLIC_ACCESS_CHECK"),
    },
    // Controls the catalog publishes over further AWS Config managed rules, each under the
    // designator and the opaque identifier the catalog publishes for it: the designator a
    // client joins the control to its rule by, and the ARN it enables or re-reads the
    // control by, are catalog content, so neither may be minted locally.
    PublishedControl {
        alias: "CONFIG.OPENSEARCH.DT.10",
        identifier: "busl8v9ammpova2fu55ho38xr",
        name: "Checks if Amazon OpenSearch Service domains are configured to send logs to \
               Amazon CloudWatch Logs",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::OpenSearchService::Domain"],
        implementation: (CONFIG_RULE, "OPENSEARCH_LOGS_TO_CLOUDWATCH"),
    },
    PublishedControl {
        alias: "CONFIG.RDS.DT.49",
        identifier: "do409wxz0xclk1rdfnmfnvshi",
        name: "Checks if enhanced monitoring is enabled for Amazon RDS instances",
        severity: "LOW",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::RDS::DBInstance"],
        implementation: (CONFIG_RULE, "RDS_ENHANCED_MONITORING_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.REDSHIFT.DT.8",
        identifier: "7a1sn8cow33mgz8w5pp5hoyqr",
        name: "Checks if Amazon Redshift clusters are encrypted",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::Redshift::Cluster"],
        implementation: (CONFIG_RULE, "REDSHIFT_CLUSTER_KMS_ENABLED"),
    },
    // The root-user MFA guardrail: Control Tower publishes this control, so the catalog
    // publishes it under Control Tower's own designator and with Control Tower's own
    // control name, not the implementing rule's wording. The root user's own credentials
    // are represented by no available resource type, so its governed-resource list is
    // empty.
    PublishedControl {
        alias: "AWS-GR_ROOT_ACCOUNT_MFA_ENABLED",
        identifier: "24izmu4k16gv9tvd7sexnyrfy",
        name: "Enable MFA for the root user",
        severity: "CRITICAL",
        parameter_requirement_summary: "NONE",
        governed_resources: &[],
        implementation: (CONFIG_RULE, "ROOT_ACCOUNT_MFA_ENABLED"),
    },
    PublishedControl {
        alias: "CONFIG.S3.DT.13",
        identifier: "2i4ram4ies12xq8qqfu4sj959",
        name: "Checks if S3 buckets are publicly accessible",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_BUCKET_LEVEL_PUBLIC_ACCESS_PROHIBITED"),
    },
    PublishedControl {
        alias: "CONFIG.S3.DT.19",
        identifier: "733aqnvt31s52f1avti1exmx2",
        name: "Checks if the S3 buckets are encrypted with AWS Key Management Service \
               (AWS KMS)",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::S3::Bucket"],
        implementation: (CONFIG_RULE, "S3_DEFAULT_ENCRYPTION_KMS"),
    },
    PublishedControl {
        alias: "CONFIG.SAGEMAKER.DT.3",
        identifier: "3b7ib9mi87kcw90atgx2nboax",
        name: "Checks if an AWS Key Management Service (AWS KMS) key is configured for an \
               Amazon SageMaker notebook instance",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::SageMaker::NotebookInstance"],
        implementation: (
            CONFIG_RULE,
            "SAGEMAKER_NOTEBOOK_INSTANCE_KMS_KEY_CONFIGURED",
        ),
    },
    PublishedControl {
        alias: "CONFIG.EC2.DT.50",
        identifier: "csnvrw7mgr6rhsxaubf2tjvor",
        name: "Checks if security groups allowing unrestricted incoming traffic \
               ('0.0.0.0/0' or '::/0') only allow inbound TCP or UDP connections on \
               authorized ports",
        severity: "HIGH",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::EC2::SecurityGroup"],
        implementation: (CONFIG_RULE, "VPC_SG_OPEN_ONLY_TO_AUTHORIZED_PORTS"),
    },
    // The first of the catalog's detective controls over Secrets Manager secrets: it
    // governs one resource type, and the implementing rule's own KMS key parameter makes
    // its parameter summary OPTIONAL.
    PublishedControl {
        alias: "CONFIG.SECRETSMANAGER.DT.1",
        identifier: "cvyb00yl82opa9octif63s9b1",
        name: "Checks if all secrets in AWS Secrets Manager are encrypted using an AWS Key \
               Management Service (AWS KMS) customer master key (CMK)",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::SecretsManager::Secret"],
        implementation: (CONFIG_RULE, "SECRETSMANAGER_USING_CMK"),
    },
    PublishedControl {
        alias: "CONFIG.WAFV2.DT.1",
        identifier: "e2295tj5r7h3b8s220ma33bxd",
        name: "Checks if logging is enabled on AWS WAFv2 regional and global web access \
               control lists (web ACLs)",
        severity: "MEDIUM",
        parameter_requirement_summary: "OPTIONAL",
        governed_resources: &["AWS::WAFv2::WebACL"],
        implementation: (CONFIG_RULE, "WAFV2_LOGGING_ENABLED"),
    },
];

/// The instant the catalog publishes as a control's release time (`CreateTime`), in
/// seconds since the Unix epoch, for each control this suite's table records one for:
/// `(identifier, release instant)`.
///
/// Source: the Control Catalog's own published control list, which dates each control it
/// publishes with the instant that control was released as a governance capability. The
/// wider rule — every control's published text and instant, and controls released
/// together carrying ONE instant — is owned by `all/published_control_release_record.rs`;
/// this row is here because the identity it belongs to is this suite's subject.
const PUBLISHED_RELEASE_INSTANTS: &[(&str, i64)] = &[
    ("4x11tie7h25sws4g7ilakhcb7", 1_594_166_400),
    ("aayte0p9vah5rp97z6yfbytl2", 1_779_840_000),
    ("7305ygy72ra2amwqjl1bqrmrw", 1_540_339_200),
    ("a0ufrfbomg90qbskltuop262u", 1_590_364_800),
    ("8qmzz7l2841u6bvwpkiug38ta", 1_563_408_000),
    ("70u9gks728rcr33237rckvzbo", 1_637_193_600),
    // The root-user MFA guardrail, released with the controls over public S3 access and
    // the two over remote console ports, so it carries the instant they carry.
    ("24izmu4k16gv9tvd7sexnyrfy", 1_542_240_000),
    // The proactive control published under the `CT.EC2.PR.4` designator.
    ("39o509cq5imkyls30q7qc6ynd", 1_669_593_600),
    // The detective control over Secrets Manager secrets encrypted with a customer master
    // key, released with the control over API Gateway stage SSL certificates.
    ("cvyb00yl82opa9octif63s9b1", 1_594_771_200),
];

/// Page sizes the filtered walks below are driven with: the service's own default, one
/// control per page, a partial page and the modeled maximum of `MaxListControlsResults`
/// (`@range 1..100`).
const PAGE_SIZES: [Option<u32>; 4] = [None, Some(1), Some(7), Some(100)];

/// What a control's parameter summary must be, for controls beyond the identity table
/// above: `(designator, ParameterRequirementSummary)`.
///
/// Source: the input parameters of the surface that implements each control — the named
/// AWS Config managed rule's own input parameters, which it gives defaults for, and the
/// exemption parameters of a control deployed as a policy or a hook.
const PUBLISHED_PARAMETER_SUMMARIES: &[(&str, &str)] = &[
    // ACCOUNT_PART_OF_ORGANIZATIONS takes an input parameter.
    ("CONFIG.ACCOUNT.DT.1", "OPTIONAL"),
    // ENCRYPTED_VOLUMES takes the KMS key to check volumes against.
    ("AWS-GR_ENCRYPTED_VOLUMES", "OPTIONAL"),
    // CLOUD_TRAIL_ENABLED, behind the Control Tower member-account control, takes the
    // trail destination to check against.
    (
        "AWS-GR_DETECT_CLOUDTRAIL_ENABLED_ON_MEMBER_ACCOUNTS",
        "OPTIONAL",
    ),
    // INCOMING_SSH_DISABLED takes no input parameter.
    ("AWS-GR_RESTRICTED_SSH", "NONE"),
    // A Security Hub control is not parameterised through the catalog.
    ("SH.S3.4", "NONE"),
    // A control deployed as a service control policy, exempting principals.
    ("CT.IAM.PV.1", "OPTIONAL"),
];

/// The `Aliases` of a served control summary.
fn aliases(control: &Value) -> Vec<String> {
    strings(control, "Aliases")
}

/// Every control the catalog serves, keyed by each designator it is published under.
async fn by_alias(emulator: &Emulator) -> BTreeMap<String, Value> {
    let controls = drain(emulator, "/list-controls", "Controls", None, "{}").await;
    assert!(
        !controls.is_empty(),
        "case catalog: ListControls must publish the catalog's controls"
    );
    let mut indexed: BTreeMap<String, Value> = BTreeMap::new();
    for control in controls {
        for alias in aliases(&control) {
            assert!(
                indexed.insert(alias.clone(), control.clone()).is_none(),
                "case alias {alias}: expected one control to carry it, got a second: \
                 {control:?}"
            );
        }
    }
    indexed
}

/// Every published control is served under its own catalog ARN, with the catalog's own
/// metadata, and reads back the same way through `GetControl`.
#[tokio::test]
async fn every_published_control_is_served_with_the_catalogs_own_identity() {
    let emulator = Emulator::new();
    let indexed = by_alias(&emulator).await;

    for row in PUBLISHED_CONTROLS {
        let case = row.alias;
        let summary = indexed
            .get(row.alias)
            .unwrap_or_else(|| panic!("case {case}: the catalog must publish this control"));
        let expected_arn = catalog_arn(row.identifier);

        assert_eq!(
            summary["Arn"].as_str(),
            Some(expected_arn.as_str()),
            "case {case}: expected the catalog's ARN {expected_arn}, got {:?}",
            summary["Arn"]
        );
        assert_eq!(
            summary["Name"].as_str(),
            Some(row.name),
            "case {case}: expected the catalog's name, got {:?}",
            summary["Name"]
        );
        assert_eq!(
            summary["Severity"].as_str(),
            Some(row.severity),
            "case {case}: expected severity {}, got {:?}",
            row.severity,
            summary["Severity"]
        );
        assert_eq!(
            summary["ParameterRequirementSummary"].as_str(),
            Some(row.parameter_requirement_summary),
            "case {case}: expected ParameterRequirementSummary {}, got {:?}",
            row.parameter_requirement_summary,
            summary["ParameterRequirementSummary"]
        );
        assert_eq!(
            strings(summary, "GovernedResources"),
            row.governed_resources,
            "case {case}: expected the governed resource types the catalog publishes, \
             got {:?}",
            summary["GovernedResources"]
        );
        let (implementation_type, implementation_identifier) = row.implementation;
        assert_eq!(
            (
                summary["Implementation"]["Type"].as_str(),
                summary["Implementation"]["Identifier"].as_str(),
            ),
            (Some(implementation_type), Some(implementation_identifier)),
            "case {case}: expected the implementing surface \
             {implementation_type}/{implementation_identifier}, got {:?}",
            summary["Implementation"]
        );
        // A client that harvests the ARN reads the same control back by it.
        let read_back = emulator
            .ok(
                "/get-control",
                &format!(r#"{{"ControlArn":"{expected_arn}"}}"#),
            )
            .await;
        assert_eq!(
            read_back["Arn"].as_str(),
            Some(expected_arn.as_str()),
            "case {case}: GetControl must resolve the catalog's ARN, got {read_back:?}"
        );
        assert_eq!(
            read_back["Name"].as_str(),
            summary["Name"].as_str(),
            "case {case}: GetControl and ListControls must report one name, got \
             {read_back:?}"
        );
        assert!(
            aliases(&read_back).contains(&row.alias.to_string()),
            "case {case}: GetControl must report the designator the control is published \
             under, got {:?}",
            aliases(&read_back)
        );
    }
}

/// `(designator, published identifier, ControlScope)` for controls whose published scope
/// this crate records, spanning both values the modeled `ControlScope` enum admits over
/// both implementing surfaces.
///
/// Source: the Control Catalog's own published record for each control — the scope it
/// reports, which decides whether `DeployableRegions` applies to it at all.
const PUBLISHED_SCOPES: &[(&str, &str, &str)] = &[
    ("CONFIG.EC2.DT.1", "27lgd3oknluio5kzcl324kr0d", "REGIONAL"),
    (
        "SH.REDSHIFT-SERVERLESS.DT.3",
        "1ks6hwrtiiia8t2djn1iys62x",
        "REGIONAL",
    ),
    ("CONFIG.ACCOUNT.DT.2", "227ph3vim64tdwv5mfagjd22r", "GLOBAL"),
    ("CONFIG.IAM.DT.7", "byrg7iwyl4azhecyhqtq8ocw1", "GLOBAL"),
];

/// Every designator and published identifier the two tables above record, as the ARN a
/// client harvests and reads the control back by.
fn published_identifiers() -> Vec<(&'static str, &'static str)> {
    PUBLISHED_CONTROLS
        .iter()
        .map(|row| (row.alias, row.identifier))
        .chain(
            PUBLISHED_SCOPES
                .iter()
                .map(|(alias, identifier, _)| (*alias, *identifier)),
        )
        .collect()
}

/// Every ARN carrying a published opaque identifier RESOLVES through `GetControl`, with
/// the record the listing summarises — it is never answered with
/// `ResourceNotFoundException`, and the listing hands out that same ARN.
#[tokio::test]
async fn every_published_control_identifier_resolves_through_get_control() {
    let emulator = Emulator::new();
    let listed: BTreeSet<String> = drain(&emulator, "/list-controls", "Controls", None, "{}")
        .await
        .iter()
        .filter_map(|control| control["Arn"].as_str().map(str::to_string))
        .collect();

    let identifiers = published_identifiers();
    assert!(
        identifiers.len() > 1,
        "case table: the rule is about a SET of published identifiers, got {identifiers:?}"
    );

    for (alias, identifier) in identifiers {
        let arn = catalog_arn(identifier);
        let case = format!("{alias} {arn}");
        let (status, body) = emulator
            .post("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: a published control ARN resolves, got {status} {:?}",
            error_code(&body)
        );
        // The @required members of `GetControlResponse`: a resolved control carries every
        // one of them.
        for member in ["Arn", "Name", "Description", "Behavior"] {
            assert!(
                body[member].as_str().is_some_and(|text| !text.is_empty()),
                "case {case}: expected the required member {member}, got {:?}",
                body[member]
            );
        }
        assert_eq!(
            body["Arn"].as_str(),
            Some(arn.as_str()),
            "case {case}: expected the catalog ARN asked for, got {:?}",
            body["Arn"]
        );
        assert!(
            body["RegionConfiguration"]["Scope"].as_str().is_some(),
            "case {case}: expected the required RegionConfiguration, got {:?}",
            body["RegionConfiguration"]
        );
        assert!(
            listed.contains(&arn),
            "case {case}: the listing must hand out the ARN GetControl resolves, got {:?}",
            body["Arn"]
        );
    }
}

/// A control's published `Scope` decides whether it reports `DeployableRegions`: a
/// REGIONAL control reports the Regions it deploys to, a GLOBAL one does not show the
/// member at all.
#[tokio::test]
async fn the_published_scope_decides_whether_deployable_regions_applies() {
    let emulator = Emulator::new();

    let scopes: BTreeSet<&str> = PUBLISHED_SCOPES.iter().map(|(_, _, scope)| *scope).collect();
    assert_eq!(
        scopes,
        BTreeSet::from(["GLOBAL", "REGIONAL"]),
        "case table: the rows must span both modeled scopes, got {scopes:?}"
    );

    for (alias, identifier, scope) in PUBLISHED_SCOPES {
        let arn = catalog_arn(identifier);
        let case = format!("{alias} {arn}");
        let control = emulator
            .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        let configuration = &control["RegionConfiguration"];
        assert_eq!(
            configuration["Scope"].as_str(),
            Some(*scope),
            "case {case}: expected the published scope {scope}, got {configuration:?}"
        );
        let served = strings(configuration, "DeployableRegions");
        if *scope == "REGIONAL" {
            assert!(
                !served.is_empty(),
                "case {case}: a REGIONAL control reports where it deploys, got \
                 {configuration:?}"
            );
        } else {
            assert!(
                configuration.get("DeployableRegions").is_none(),
                "case {case}: a GLOBAL control does not show DeployableRegions, got \
                 {configuration:?}"
            );
        }
    }
}

/// A shared implementation publishes every control over it: both controls are served,
/// each under its own ARN and designator, and the `Identifiers` filter answers with all
/// of them whatever the page size.
#[tokio::test]
async fn a_shared_implementation_publishes_each_control_over_it() {
    let emulator = Emulator::new();
    let indexed = by_alias(&emulator).await;

    // The implementations this table publishes more than one control over, each with
    // the designators of the controls that share it.
    let mut shared: BTreeMap<&str, Vec<&PublishedControl>> = BTreeMap::new();
    for row in PUBLISHED_CONTROLS {
        shared.entry(row.implementation.1).or_default().push(row);
    }
    let shared: Vec<(&str, Vec<&PublishedControl>)> = shared
        .into_iter()
        .filter(|(_, rows)| rows.len() > 1)
        .collect();
    assert!(
        shared.len() >= 2,
        "case catalog: the table must span more than one shared implementation for the \
         rule to be tested, got {}",
        shared.len()
    );

    for (identifier, rows) in shared {
        let expected_arns: BTreeSet<String> = rows
            .iter()
            .map(|row| catalog_arn(row.identifier))
            .collect();
        assert_eq!(
            expected_arns.len(),
            rows.len(),
            "case identifier {identifier}: each control over one implementation has its \
             own ARN, got {expected_arns:?}"
        );

        let body = format!(r#"{{"Filter":{{"Implementations":{{"Identifiers":["{identifier}"]}}}}}}"#);
        // Page size 1 as well, so a shared implementation is walked across pages.
        for page_size in [None, Some(1u32)] {
            let filtered = drain(&emulator, "/list-controls", "Controls", page_size, &body).await;
            let served: BTreeSet<String> = filtered
                .iter()
                .filter_map(|control| control["Arn"].as_str().map(str::to_string))
                .collect();
            assert_eq!(
                served, expected_arns,
                "case identifier {identifier} maxResults={page_size:?}: expected every \
                 control published over this implementation, got {served:?}"
            );
        }

        // Each side keeps its own designator and its own name, so a client can tell the
        // account-wide control from the log-archive one.
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for row in &rows {
            let summary = indexed.get(row.alias).unwrap_or_else(|| {
                panic!("case identifier {identifier}: {} must be published", row.alias)
            });
            assert_eq!(
                summary["Arn"].as_str(),
                Some(catalog_arn(row.identifier).as_str()),
                "case {}: expected its own catalog ARN, got {:?}",
                row.alias,
                summary["Arn"]
            );
            assert!(
                names.insert(row.name),
                "case identifier {identifier}: the controls over it must be named \
                 distinctly, got {} twice",
                row.name
            );
        }
    }
}

/// The parameter summary follows the surface that implements the control, across the
/// designator families and implementation surfaces the catalog publishes.
#[tokio::test]
async fn the_parameter_summary_follows_the_implementing_surface() {
    let emulator = Emulator::new();
    let indexed = by_alias(&emulator).await;
    let mut summaries_seen: BTreeSet<&str> = BTreeSet::new();

    let rows = PUBLISHED_PARAMETER_SUMMARIES.iter().copied().chain(
        PUBLISHED_CONTROLS
            .iter()
            .map(|row| (row.alias, row.parameter_requirement_summary)),
    );
    for (alias, expected) in rows {
        let summary = indexed
            .get(alias)
            .unwrap_or_else(|| panic!("case {alias}: the catalog must publish this control"));
        assert_eq!(
            summary["ParameterRequirementSummary"].as_str(),
            Some(expected),
            "case {alias}: expected ParameterRequirementSummary {expected}, got {:?}",
            summary["ParameterRequirementSummary"]
        );
        summaries_seen.insert(expected);
    }

    for value in ["NONE", "OPTIONAL"] {
        assert!(
            summaries_seen.contains(value),
            "case {value}: the table must span this summary for the rule to be tested, \
             saw {summaries_seen:?}"
        );
    }
}

/// Every control the catalog serves — not only the rows above — is served under a
/// well-formed catalog ARN of its own.
#[tokio::test]
async fn every_served_control_carries_its_own_catalog_identifier() {
    let emulator = Emulator::new();
    let controls = drain(&emulator, "/list-controls", "Controls", None, "{}").await;
    assert!(
        !controls.is_empty(),
        "case catalog: ListControls must publish the catalog's controls"
    );

    // The global `controlcatalog` form the modeled `ControlArn` pattern admits, which
    // carries neither account nor Region: `arn:{PARTITION}:controlcatalog:::control/
    // {CONTROL_CATALOG_OPAQUE_ID}` (`smithy_query(query="shape", shape="ControlArn")`).
    const PREFIX: &str = "arn:aws:controlcatalog:::control/";

    let mut identifiers: BTreeSet<String> = BTreeSet::new();
    for control in &controls {
        let arn = control["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {control:?}: a control carries its ARN"));
        let identifier = arn
            .strip_prefix(PREFIX)
            .unwrap_or_else(|| panic!("case {arn}: expected the global form {PREFIX}…"));
        // The identifier is opaque published content, and the modeled `ControlArn` pattern
        // bounds its character class (`[0-9a-zA-Z_\-]+`) without fixing a length — the
        // catalog's own published identifiers are not all one length — so what is
        // asserted is that one is served, not how long it is.
        assert!(
            !identifier.is_empty(),
            "case {arn}: expected the catalog's opaque identifier after {PREFIX}"
        );
        assert!(
            identifier
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit()),
            "case {arn}: a catalog identifier is lower-case alphanumeric, got {identifier}"
        );
        assert!(
            identifiers.insert(identifier.to_string()),
            "case {arn}: two controls must not share one catalog identifier"
        );
    }
}

/// An `Implementations.Identifiers` filter — the request a client makes when it walks the
/// catalog one implementing rule at a time — serves EXACTLY the controls the catalog
/// publishes over that implementation, each under the catalog's own ARN: no control the
/// catalog publishes is dropped and none the catalog does not publish is added, whatever
/// page size walks the filtered set.
#[tokio::test]
async fn an_implementation_filter_serves_exactly_the_catalogs_controls_over_it() {
    let emulator = Emulator::new();

    // The table's controls grouped by the implementation they are published over, which
    // is the whole set the catalog publishes over each of these implementations.
    let mut per_implementation: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for row in PUBLISHED_CONTROLS {
        per_implementation
            .entry(row.implementation.1)
            .or_default()
            .insert(catalog_arn(row.identifier));
    }
    let shared = per_implementation
        .values()
        .filter(|arns| arns.len() > 1)
        .count();
    assert!(
        shared >= 2,
        "case catalog: the table must span more than one implementation published under \
         several controls for that half of the rule to be tested, got {shared}"
    );

    for (identifier, expected) in &per_implementation {
        let body = format!(r#"{{"Filter":{{"Implementations":{{"Identifiers":["{identifier}"]}}}}}}"#);
        for page_size in PAGE_SIZES {
            let case = format!("{identifier} maxResults={page_size:?}");
            let selected = drain(&emulator, "/list-controls", "Controls", page_size, &body).await;
            let served: BTreeSet<String> = selected
                .iter()
                .map(|control| {
                    control["Arn"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {case}: a served control carries its ARN, got {control:?}")
                        })
                        .to_string()
                })
                .collect();
            assert_eq!(
                &served, expected,
                "case {case}: expected exactly the catalog's controls over this \
                 implementation, got {served:?}"
            );

            // Each ARN the page carries resolves to the same control, so a client that
            // harvested it from the filtered page can read the control back by it.
            for arn in &served {
                let read_back = emulator
                    .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                    .await;
                assert_eq!(
                    read_back["Arn"].as_str(),
                    Some(arn.as_str()),
                    "case {case}: GetControl must resolve {arn}, got {read_back:?}"
                );
                assert_eq!(
                    read_back["Implementation"]["Identifier"].as_str(),
                    Some(*identifier),
                    "case {case}: GetControl must report the implementing surface the \
                     filter selected, got {read_back:?}"
                );
            }
        }
    }
}

/// A control the catalog records a release instant for is served with THAT instant, by
/// `ListControls` whatever the page size and by `GetControl`: `CreateTime` is the
/// published instant the control was released, not a value minted per read.
#[tokio::test]
async fn a_published_control_is_dated_with_the_catalogs_release_instant() {
    let emulator = Emulator::new();

    /// The `CreateTime` of a served control, in whole seconds since the Unix epoch.
    fn create_time(case: &str, control: &Value) -> i64 {
        let seconds = control["CreateTime"].as_f64().unwrap_or_else(|| {
            panic!(
                "case {case}: CreateTime must be a timestamp, got {:?}",
                control["CreateTime"]
            )
        });
        assert!(
            seconds > 0.0 && seconds.fract() == 0.0,
            "case {case}: CreateTime must be a whole-second instant after the epoch, got \
             {seconds}"
        );
        seconds as i64
    }

    for page_size in PAGE_SIZES {
        let controls = drain(&emulator, "/list-controls", "Controls", page_size, "{}").await;
        let indexed: BTreeMap<String, Value> = controls
            .into_iter()
            .map(|control| {
                let arn = control["Arn"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {control:?}: a control carries its ARN"))
                    .to_string();
                (arn, control)
            })
            .collect();

        for (identifier, release_time) in PUBLISHED_RELEASE_INSTANTS {
            let arn = catalog_arn(identifier);
            let case = format!("{identifier} maxResults={page_size:?}");
            let summary = indexed
                .get(&arn)
                .unwrap_or_else(|| panic!("case {case}: the catalog must publish {arn}"));
            assert_eq!(
                create_time(&case, summary),
                *release_time,
                "case {case}: expected the control's published release instant \
                 {release_time}, got {:?}",
                summary["CreateTime"]
            );

            let read_back = emulator
                .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                .await;
            assert_eq!(
                create_time(&case, &read_back),
                *release_time,
                "case {case}: GetControl must report the same release instant, got \
                 {read_back:?}"
            );
        }
    }
}

/// A control the catalog publishes under a designator is served under its OWN published
/// ARN carrying that designator — never under an identity derived from the row behind it,
/// which no client could resolve and no alias lookup could find.
///
/// Driven through the `Implementations.Types` filter a client walks one implementing
/// surface with, at every page size, because the identity has to hold on the filtered page
/// as much as on the unfiltered walk; and the ARN each page carries is read back through
/// `GetControl`, which is the only thing a harvested ARN is good for.
///
/// `all/published_controls.rs` owns the catalog-wide designator rules — that a designator
/// belongs to the surface that issues it and names one control — so what is asserted here
/// is narrower and per row: the published ARN and name behind each designator of this
/// suite's identity table, and that no control over one of those implementing rules is
/// served without the designators the catalog publishes it under.
#[tokio::test]
async fn a_designated_control_is_served_under_its_published_arn_and_designator() {
    /// The filter a client walking the AWS Config-implemented surface sends, as the
    /// `ControlFilter` documentation spells it ("you can filter for controls implemented
    /// as Amazon Web Services Config Rules by specifying AWS::Config::ConfigRule as a
    /// type").
    const CONFIG_RULE_FILTER: &str =
        r#"{"Filter":{"Implementations":{"Types":["AWS::Config::ConfigRule"]}}}"#;

    let emulator = Emulator::new();

    // The rows of the identity table this rule holds for: every control published over
    // an AWS Config managed rule, under either designator family.
    let rows: Vec<&PublishedControl> = PUBLISHED_CONTROLS
        .iter()
        .filter(|row| row.implementation.0 == CONFIG_RULE)
        .collect();
    for prefix in ["CONFIG.", "AWS-GR_"] {
        assert!(
            rows.iter().any(|row| row.alias.starts_with(prefix)),
            "case {prefix}: the table must span this designator family for the rule to be \
             tested"
        );
    }

    for page_size in PAGE_SIZES {
        let served = drain(
            &emulator,
            "/list-controls",
            "Controls",
            page_size,
            CONFIG_RULE_FILTER,
        )
        .await;

        // The controls the filtered page carries, grouped by the rule behind them: a
        // designator names a control, so which control carries it is what is asserted,
        // not which row of this crate produced it.
        let mut per_rule: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
        for control in &served {
            if let Some(identifier) = control["Implementation"]["Identifier"].as_str() {
                per_rule.entry(identifier).or_default().push(control);
            }
        }

        for row in &rows {
            let rule = row.implementation.1;
            let case = format!("{} maxResults={page_size:?}", row.alias);
            let over_rule = per_rule.get(rule).unwrap_or_else(|| {
                panic!("case {case}: the catalog publishes a control over {rule}, got none")
            });
            // Every control published over the rule carries the designators it is
            // published under: an emptied list leaves the alias-to-control lookup
            // unanswerable.
            for control in over_rule {
                assert!(
                    !aliases(control).is_empty(),
                    "case {case}: every control over {rule} is published under a \
                     designator, got {control:?}"
                );
            }
            let designated: Vec<&&Value> = over_rule
                .iter()
                .filter(|control| aliases(control).contains(&row.alias.to_string()))
                .collect();
            assert_eq!(
                designated.len(),
                1,
                "case {case}: expected exactly one control published under this \
                 designator, got {designated:?}"
            );
            let expected_arn = catalog_arn(row.identifier);
            assert_eq!(
                designated[0]["Arn"].as_str(),
                Some(expected_arn.as_str()),
                "case {case}: expected the catalog's own ARN {expected_arn}, got {:?}",
                designated[0]["Arn"]
            );
            assert_eq!(
                designated[0]["Name"].as_str(),
                Some(row.name),
                "case {case}: expected the catalog's published name, got {:?}",
                designated[0]["Name"]
            );

            let read_back = emulator
                .ok(
                    "/get-control",
                    &format!(r#"{{"ControlArn":"{expected_arn}"}}"#),
                )
                .await;
            assert!(
                aliases(&read_back).contains(&row.alias.to_string()),
                "case {case}: GetControl must resolve the published ARN to the control \
                 published under this designator, got {read_back:?}"
            );
        }
    }
}

/// The CloudFormation implementation type a proactive control is deployed as, as the
/// catalog spells it.
const CLOUDFORMATION_HOOK: &str = "AWS::CloudFormation::Type::HOOK";

/// The Organizations implementation type a preventive control is deployed as, as the
/// catalog spells it.
const SERVICE_CONTROL_POLICY: &str = "AWS::Organizations::Policy::SERVICE_CONTROL_POLICY";

/// One published control of a behaviour class the catalog publishes controls in.
///
/// The members are only what this rule is about — the class, the surface it is deployed
/// as and the published ARN it resolves under. A control's severity, parameter summary
/// and governed resources are the subject of [`PUBLISHED_CONTROLS`] and the tests above,
/// so they are not restated here.
struct PublishedBehavior {
    /// A designator the control is published under.
    alias: &'static str,
    /// The opaque identifier the control's published catalog ARN carries, where the
    /// catalog's published record for the control is recorded; `None` for a control whose
    /// published identifier this crate does not hold, which is served under one derived
    /// from its row and so can only be read back by the ARN the listing hands out.
    identifier: Option<&'static str>,
    /// `ControlBehavior`.
    behavior: &'static str,
    /// `ImplementationType`.
    implementation_type: &'static str,
}

/// One published control per behaviour class the catalog publishes, with the surface each
/// class is deployed as.
///
/// Source: the Control Catalog's own published record for each of these controls. The
/// rows span every value the modeled `ControlBehavior` enum admits (`smithy_query(
/// query="shape", shape="ControlBehavior")` — DETECTIVE, PREVENTIVE, PROACTIVE) crossed
/// with the surface that implements each: a check an AWS Config managed rule or a
/// Security Hub control reports (which issues an identifier of its own), a policy
/// Organizations deploys and the CloudFormation hook a proactive control IS (neither of
/// which has one).
const PUBLISHED_BEHAVIORS: &[PublishedBehavior] = &[
    PublishedBehavior {
        alias: "CT.EC2.PR.4",
        identifier: Some("39o509cq5imkyls30q7qc6ynd"),
        behavior: "PROACTIVE",
        implementation_type: CLOUDFORMATION_HOOK,
    },
    PublishedBehavior {
        alias: "CT.IAM.PV.1",
        identifier: None,
        behavior: "PREVENTIVE",
        implementation_type: SERVICE_CONTROL_POLICY,
    },
    PublishedBehavior {
        alias: "CONFIG.EC2.DT.1",
        identifier: Some("27lgd3oknluio5kzcl324kr0d"),
        behavior: "DETECTIVE",
        implementation_type: CONFIG_RULE,
    },
    PublishedBehavior {
        alias: "SH.REDSHIFT-SERVERLESS.DT.3",
        identifier: Some("1ks6hwrtiiia8t2djn1iys62x"),
        behavior: "DETECTIVE",
        implementation_type: SECURITY_HUB_CONTROL,
    },
];

/// A control of ANY behaviour class the catalog publishes is in the catalog `GetControl`
/// reads: the ARN carrying its published identifier resolves with 200 rather than
/// `ResourceNotFoundException`, and reports the class and the implementing surface the
/// catalog publishes for it.
///
/// The surface a class is deployed as decides one more thing: a control deployed AS the
/// artefact that enforces it — an Organizations policy, or the CloudFormation hook a
/// proactive control is — has no per-control identifier, so its `Implementation` carries
/// the type alone, while a control over a check an implementing service identifies
/// carries that service's identifier too.
///
/// What a resolved document carries beyond those members — its required members, its
/// `RegionConfiguration`, its severity, its parameter summary and its governed resources
/// — is asserted by the tests above, so this one does not restate them.
#[tokio::test]
async fn a_published_control_of_any_behavior_resolves_through_get_control() {
    let emulator = Emulator::new();
    let indexed = by_alias(&emulator).await;

    // The modeled `ControlBehavior` values, every one of which the catalog publishes
    // controls in; a table missing one would leave that class untested.
    let behaviors: BTreeSet<&str> = PUBLISHED_BEHAVIORS.iter().map(|row| row.behavior).collect();
    assert_eq!(
        behaviors,
        BTreeSet::from(["DETECTIVE", "PREVENTIVE", "PROACTIVE"]),
        "case table: the rows must span every modeled ControlBehavior, got {behaviors:?}"
    );

    for row in PUBLISHED_BEHAVIORS {
        let case = row.alias;
        let summary = indexed
            .get(row.alias)
            .unwrap_or_else(|| panic!("case {case}: the catalog must publish this control"));
        let arn = summary["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: a published control carries its ARN"))
            .to_string();
        if let Some(identifier) = row.identifier {
            assert_eq!(
                arn,
                catalog_arn(identifier),
                "case {case}: expected the catalog's own published ARN, got {arn}"
            );
        }

        // The ARN a client harvests reads the control back, whole: the refusal
        // `ResourceNotFoundException` is reserved for an ARN the catalog publishes no
        // control under.
        let (status, control) = emulator
            .post("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: a published control ARN resolves, got {status} {:?}",
            error_code(&control)
        );
        assert_eq!(
            control["Behavior"].as_str(),
            Some(row.behavior),
            "case {case}: expected the published Behavior {}, got {:?}",
            row.behavior,
            control["Behavior"]
        );
        assert_eq!(
            control["Implementation"]["Type"].as_str(),
            Some(row.implementation_type),
            "case {case}: expected the implementing surface {}, got {:?}",
            row.implementation_type,
            control["Implementation"]
        );
        // A control deployed AS the artefact that enforces it publishes no identifier of
        // its own; one over a check the implementing service identifies publishes that
        // service's identifier.
        let deployed_artifact =
            [CLOUDFORMATION_HOOK, SERVICE_CONTROL_POLICY].contains(&row.implementation_type);
        assert_eq!(
            control["Implementation"]["Identifier"].as_str().is_none(),
            deployed_artifact,
            "case {case}: a control deployed as {} publishes no identifier of its own, \
             got {:?}",
            row.implementation_type,
            control["Implementation"]
        );
        assert!(
            aliases(&control).contains(&row.alias.to_string()),
            "case {case}: GetControl must report the designator the control is published \
             under, got {:?}",
            aliases(&control)
        );
    }
}

/// Every reader of a published control reports the SAME designators, and they are the ones
/// the catalog publishes the control under: the unfiltered listing, the
/// `Implementations.Identifiers` page a client walks one implementing surface with, and
/// the `GetControl` read of the published ARN.
///
/// `Aliases` is "[a] list of alternative identifiers for the control ... human-readable
/// designators" (`smithy_query(query="shape", shape="ControlSummary")`), so it is the key
/// a client joins a designator onto a control by. A control served under its published ARN
/// with that list emptied leaves the join unanswerable, and one whose designators appear on
/// a single reader leaves a client that harvested the ARN from a filtered page unable to
/// re-read them — which is why the agreement BETWEEN the readers is asserted here and not
/// only the per-reader content.
///
/// The rows are the identity table, so they span every designator family the catalog
/// publishes controls under (`CONFIG.…`, `AWS-GR_…`, `SH.…`), both implementing surfaces,
/// and both members of each pair of controls that share one implementation.
#[tokio::test]
async fn every_reader_of_a_published_control_reports_the_same_designators() {
    let emulator = Emulator::new();
    let listed: BTreeMap<String, Value> =
        drain(&emulator, "/list-controls", "Controls", None, "{}")
            .await
            .into_iter()
            .filter_map(|control| {
                control["Arn"]
                    .as_str()
                    .map(|arn| (arn.to_string(), control.clone()))
            })
            .collect();
    assert!(
        !listed.is_empty(),
        "case catalog: ListControls must publish the catalog's controls"
    );

    for row in PUBLISHED_CONTROLS {
        let arn = catalog_arn(row.identifier);
        let summary = listed
            .get(&arn)
            .unwrap_or_else(|| panic!("case {}: the catalog must publish {arn}", row.alias));
        let published = aliases(summary);
        assert!(
            published.contains(&row.alias.to_string()),
            "case {}: expected the listing to report the designator the catalog publishes \
             this control under, got {published:?}",
            row.alias
        );

        // The filtered page a client walks the implementing surface with, over the whole
        // selection and then one control per page.
        let body = format!(
            r#"{{"Filter":{{"Implementations":{{"Identifiers":["{}"]}}}}}}"#,
            row.implementation.1
        );
        for page_size in [None, Some(1u32)] {
            let case = format!("{} maxResults={page_size:?}", row.alias);
            let selected =
                drain(&emulator, "/list-controls", "Controls", page_size, &body).await;
            let filtered = selected
                .iter()
                .find(|control| control["Arn"].as_str() == Some(arn.as_str()))
                .unwrap_or_else(|| panic!("case {case}: the filter must select {arn}"));
            assert_eq!(
                aliases(filtered),
                published,
                "case {case}: the filtered page must report the designators the listing \
                 reports, got {:?}",
                aliases(filtered)
            );
        }

        let read_back = emulator
            .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        assert_eq!(
            aliases(&read_back),
            published,
            "case {}: GetControl must report the designators the listing reports, got {:?}",
            row.alias,
            aliases(&read_back)
        );
    }
}

/// One published control whose catalog TEXT — the name and the description the catalog
/// publishes for it — this crate records.
///
/// Source: the Control Catalog's own published control record for the ARN
/// `arn:{PARTITION}:controlcatalog:::control/{identifier}`. For a control the catalog
/// publishes over an AWS Config managed rule, that text is the implementing rule's own
/// published title and compliance criterion; for a Security Hub-implemented control, the
/// control's published title and sentence; for a control Amazon Web Services Control
/// Tower publishes, Control Tower's own name and description of the control. `Name` and
/// `Description` are both `@required` members of `ControlSummary` and
/// `GetControlResponse` (`smithy_query(query="operation", operation="GetControl")`), and
/// the model places no constraint on either, so what is required of them is the published
/// record itself.
struct PublishedText {
    /// The opaque identifier the control's published catalog ARN carries.
    identifier: &'static str,
    name: &'static str,
    description: &'static str,
}

/// Controls whose published name and description the catalog records, spanning what the
/// rule generalises over: all three publishing surfaces (an AWS Config managed rule, a
/// Security Hub control and a Control Tower CloudFormation hook), descriptions of one and
/// of two sentences, text that quotes a parameter name, a quoted member name and a list of
/// ports, and controls whose published text abbreviates where the abbreviation is what the
/// catalog publishes. The last two rows are controls no recorded step this suite was
/// written for named, so the rule is asserted beyond the cited records.
const PUBLISHED_TEXTS: &[PublishedText] = &[
    PublishedText {
        identifier: "39o509cq5imkyls30q7qc6ynd",
        name: "Require that any Amazon EC2 security group rule does not use the source \
               IP range 0.0.0.0/0 or ::/0 for specific high-risk ports",
        description: "This control checks whether an Amazon EC2 security group rule that \
                      contains the strings '0.0.0.0/0' or '::/0' as a source IP range \
                      does not allow incoming TCP, UDP, ICMP, ICMPv6 traffic to the \
                      following ports: '3389', '20', '23', '110', '143', '3306', '8080', \
                      '1433', '9200', '9300', '25', '445', '135', '21', '1434', '4333', \
                      '5432', '5500', '5601', '22', '3000', '5000', '8088', '8888'.",
    },
    PublishedText {
        identifier: "elhhqhejew66ubuqpf8ankj1n",
        name: "Checks if a REST API stage uses an SSL certificate",
        description: "Checks if a REST API stage uses an SSL certificate. The rule is \
                      NON_COMPLIANT if the REST API stage does not have an associated \
                      SSL certificate.",
    },
    PublishedText {
        identifier: "e7iqv7b0qx6hcpw912qqrmadf",
        name: "Checks if Amazon CloudFront distributions are configured to deliver access \
               logs to an Amazon S3 bucket using standard logging (legacy)",
        description: "Checks if Amazon CloudFront distributions are configured to deliver \
                      access logs to an Amazon S3 bucket using standard logging (legacy). \
                      The rule is NON_COMPLIANT if a CloudFront distribution does not have \
                      legacy logging configured.",
    },
    PublishedText {
        identifier: "br8f3rbgtez3tn85jjem3nom",
        name: "Checks if an Amazon CloudWatch LogGroup retention period is set to greater \
               than 365 days or else a specified retention period",
        description: "Checks if an Amazon CloudWatch LogGroup retention period is set to \
                      greater than 365 days or else a specified retention period. The rule \
                      is NON_COMPLIANT if the retention period is less than \
                      MinRetentionTime, if specified, or else 365 days.",
    },
    PublishedText {
        identifier: "4umpryrg5l61yhv1ixcdou0ma",
        name: "Checks if your Amazon EC2 instances are managed by AWS Systems Manager \
               (SSM Agent)",
        description: "Checks if your Amazon EC2 instances are managed by AWS Systems \
                      Manager (SSM Agent). The rule is NON_COMPLIANT if the EC2 instance \
                      previously associated with an SSM Agent instance inventory becomes \
                      unreachable or is not managed by SSM Agent.",
    },
    PublishedText {
        identifier: "91sn66egshnk7jeyn0k6p5z8q",
        name: "Checks if all Elastic IP addresses that are allocated to an AWS account are \
               attached to EC2 instances or in-use elastic network interfaces",
        description: "Checks if all Elastic IP addresses that are allocated to an AWS \
                      account are attached to EC2 instances or in-use elastic network \
                      interfaces. The rule is NON_COMPLIANT if the 'AssociationId' is \
                      null for the Elastic IP address.",
    },
    PublishedText {
        identifier: "d5kdbugbadk3r481vtwnvoynv",
        name: "Checks that there is at least one multi-region AWS CloudTrail",
        description: "Checks that there is at least one multi-region AWS CloudTrail. The \
                      rule is non-compliant if the trails do not match input parameters",
    },
    PublishedText {
        identifier: "ezfflnh8xgshxb78grtt5sjc5",
        name: "IAM root user access key should not exist",
        description: "This AWS control checks whether the root user access key is \
                      available.",
    },
];

/// Every reader of a published control serves the catalog's own published `Name` and
/// `Description`, character for character: the unfiltered `ListControls` page, a page
/// resumed one control at a time, and the `GetControl` read of the published ARN.
///
/// The catalog is an Amazon Web Services-published, account-independent data set, so the
/// text it publishes for a control ARN is fixed content rather than a summary to be
/// composed: a paraphrase, an expanded abbreviation, a dropped qualifier or a dropped
/// parameter name is a different record to a client that selects, displays or diffs
/// controls by their published text. That is what this test refuses, on both members and
/// on every reader of the control.
#[tokio::test]
async fn every_reader_of_a_published_control_serves_its_published_name_and_description() {
    let emulator = Emulator::new();
    let mut listings: Vec<(Option<u32>, BTreeMap<String, Value>)> = Vec::new();
    for page_size in [None, Some(1u32)] {
        let listed: BTreeMap<String, Value> =
            drain(&emulator, "/list-controls", "Controls", page_size, "{}")
                .await
                .into_iter()
                .filter_map(|control| {
                    control["Arn"]
                        .as_str()
                        .map(|arn| (arn.to_string(), control.clone()))
                })
                .collect();
        assert!(
            !listed.is_empty(),
            "case maxResults={page_size:?}: ListControls must publish the catalog's controls"
        );
        listings.push((page_size, listed));
    }

    for row in PUBLISHED_TEXTS {
        let arn = catalog_arn(row.identifier);

        for (page_size, listed) in &listings {
            let case = format!("{} maxResults={page_size:?}", row.identifier);
            let summary = listed
                .get(&arn)
                .unwrap_or_else(|| panic!("case {case}: the catalog must publish {arn}"));
            let name = summary["Name"].as_str();
            assert_eq!(
                name,
                Some(row.name),
                "case {case}: expected the listing to serve the published Name {:?}, got \
                 {name:?}",
                row.name
            );
            let description = summary["Description"].as_str();
            assert_eq!(
                description,
                Some(row.description),
                "case {case}: expected the listing to serve the published Description \
                 {:?}, got {description:?}",
                row.description
            );
        }

        let read_back = emulator
            .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        let name = read_back["Name"].as_str();
        assert_eq!(
            name,
            Some(row.name),
            "case {}: expected GetControl to serve the published Name {:?}, got {name:?}",
            row.identifier,
            row.name
        );
        let description = read_back["Description"].as_str();
        assert_eq!(
            description,
            Some(row.description),
            "case {}: expected GetControl to serve the published Description {:?}, got \
             {description:?}",
            row.identifier,
            row.description
        );
    }
}

