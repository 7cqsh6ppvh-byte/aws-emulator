// SPDX-License-Identifier: CC0-1.0

//! The controls the catalog publishes over the AWS Config managed rules that govern what
//! an account can SEE: the records a service delivers for review, the monitoring that
//! reports how a resource behaves, the threat detection that reads those records, and the
//! inventory that says what is deployed at all.
//!
//! One concern, one file: these rows are the observability half of the catalog's AWS
//! Config surface, in the same [`super::ControlSeed`] form as every other table of rows
//! and read through the same [`super::published_controls`] iterator, so the published
//! table grows by concern rather than by growing one file without bound. Nothing here is
//! a special case — the handler and the seeder treat these rows exactly like the rows
//! beside them.
//!
//! Where the values come from, as the parent module's header states for every row:
//!
//! * `implementation_identifier` is the AWS Config managed rule identifier that
//!   implements the control, which is also the value an `Implementations.Identifiers`
//!   filter selects the control by.
//! * `name` and `description` are the implementing managed rule's own published title and
//!   description, reproduced and never re-worded: the first sentence is the control's
//!   published name, followed by the rule's own compliance criterion.
//! * `designators` is empty on a row whose published `CONFIG.…` designator this crate
//!   does not record, because a designator is catalog content and a lookup key a client
//!   joins on, so one the catalog publishes but this crate does not record is left ABSENT
//!   rather than invented.
//! * `parameters` is empty on every row, because the parameters of a control an AWS Config
//!   managed rule implements are the RULE's input parameters, read through
//!   [`super::CONFIG_RULE_PARAMETERS`].
//! * `governed_resources` is empty where the rule evaluates an account-wide service
//!   setting that no available resource type represents: "If GovernedResources cannot be
//!   represented by available resource types, it's returned as an empty list."
//! * `implements` names the common control in `super::super::published_ontology` the
//!   control implements, which is the COMMON_CONTROL mapping the catalog publishes for it
//!   and the objective whose framework cross-walk it inherits
//!   (`super::OBJECTIVE_FRAMEWORKS`).
//!
//! A control whose published catalog record — the opaque identifier its ARN carries and
//! the instant the catalog publishes as its release time — this crate records is listed in
//! [`PUBLISHED_OBSERVABILITY_CATALOG_RECORDS`], read beside the parent table's records; one
//! it does not is served under an identifier minted from its slug and dated from that same
//! slug, which is all a control whose published record this crate does not hold can be
//! served under.

use super::*;

/// The controls the catalog publishes over the observability AWS Config managed rules
/// named here.
pub(super) const PUBLISHED_OBSERVABILITY_CONTROLS: &[ControlSeed] = &[
    // --- the records a service delivers for review ---------------------------
    ControlSeed {
        slug: "cloudtrail-s3-dataevents-enabled",
        name: "Checks if at least one AWS CloudTrail trail is logging Amazon Simple \
               Storage Service (Amazon S3) data events for all S3 buckets",
        description: "Checks if at least one AWS CloudTrail trail is logging Amazon Simple \
                      Storage Service (Amazon S3) data events for all S3 buckets. The rule \
                      is NON_COMPLIANT if trails that log data events for S3 buckets are \
                      not configured.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("CLOUDTRAIL_S3_DATAEVENTS_ENABLED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::CloudTrail::Trail"],
        governed_providers: AWS,
        implements: "enable-centralized-logging",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "redshift-cluster-audit-logging-enabled",
        name: "Checks if Amazon Redshift clusters are logging audits to a specific bucket",
        description: "Checks if Amazon Redshift clusters are logging audits to a specific \
                      bucket. The rule is NON_COMPLIANT if audit logging is not enabled \
                      for a Redshift cluster or if the 'bucketNames' parameter is provided \
                      but audit logging destination does not match.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("REDSHIFT_CLUSTER_AUDIT_LOGGING_ENABLED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::Redshift::Cluster"],
        governed_providers: AWS,
        implements: "enable-centralized-logging",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "opensearch-logs-to-cloudwatch",
        name: "Checks if Amazon OpenSearch Service domains are configured to send logs to \
               Amazon CloudWatch Logs",
        description: "Checks if Amazon OpenSearch Service domains are configured to send \
                      logs to Amazon CloudWatch Logs. This rule is NON_COMPLIANT if \
                      logging is not configured.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("OPENSEARCH_LOGS_TO_CLOUDWATCH"),
        control_tower_identifier: None,
        // The catalog publishes this control as the tenth of its detective controls over
        // Amazon OpenSearch Service.
        designators: &["CONFIG.OPENSEARCH.DT.10"],
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::OpenSearchService::Domain"],
        governed_providers: AWS,
        implements: "enable-centralized-logging",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "wafv2-logging-enabled",
        name: "Checks if logging is enabled on AWS WAFv2 regional and global web access \
               control lists (web ACLs)",
        description: "Checks if logging is enabled on AWS WAFv2 regional and global web \
                      access control lists (web ACLs). The rule is NON_COMPLIANT if the \
                      logging is enabled but the logging destination does not match the \
                      value of the parameter.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("WAFV2_LOGGING_ENABLED"),
        control_tower_identifier: None,
        // The catalog publishes this control as the first of its detective controls over
        // AWS WAFv2.
        designators: &["CONFIG.WAFV2.DT.1"],
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::WAFv2::WebACL"],
        governed_providers: AWS,
        implements: "enable-centralized-logging",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "eks-cluster-logging-enabled",
        name: "Checks if an Amazon Elastic Kubernetes Service (Amazon EKS) cluster is \
               configured with logging enabled",
        description: "Checks if an Amazon Elastic Kubernetes Service (Amazon EKS) cluster \
                      is configured with logging enabled. The rule is NON_COMPLIANT if \
                      logging for Amazon EKS clusters is not enabled for all log types.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("EKS_CLUSTER_LOGGING_ENABLED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::EKS::Cluster"],
        governed_providers: AWS,
        implements: "enable-centralized-logging",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    // --- the detection that reads those records ------------------------------
    ControlSeed {
        slug: "security-hub-enabled",
        name: "Checks if AWS Security Hub is enabled for an AWS account",
        description: "Checks if AWS Security Hub is enabled for an AWS account. The rule \
                      is NON_COMPLIANT if AWS Security Hub is not enabled.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("SECURITYHUB_ENABLED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        // Whether the account has Security Hub enabled, which no available resource type
        // represents.
        governed_resources: NO_GOVERNED_RESOURCES,
        governed_providers: AWS,
        implements: "intrusion-detection-deployment",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "guardduty-non-archived-findings",
        name: "Checks whether Amazon GuardDuty has findings that are non-archived",
        description: "Checks whether Amazon GuardDuty has findings that are non-archived. \
                      The rule is NON_COMPLIANT if Amazon GuardDuty has non-archived low, \
                      medium or high severity findings older than the specified number in \
                      the daysLowSev, daysMediumSev or daysHighSev parameter.",
        behavior: DETECTIVE,
        severity: HIGH,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("GUARDDUTY_NON_ARCHIVED_FINDINGS"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        // The account's own GuardDuty findings, which no available resource type
        // represents.
        governed_resources: NO_GOVERNED_RESOURCES,
        governed_providers: AWS,
        implements: "intrusion-detection-deployment",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    // --- what is deployed, and how it is behaving ----------------------------
    ControlSeed {
        slug: "ec2-volume-inuse-check",
        name: "Checks if EBS volumes are attached to EC2 instances",
        description: "Checks if EBS volumes are attached to EC2 instances. Optionally \
                      checks if EBS volumes are marked for deletion when an instance is \
                      terminated.",
        behavior: DETECTIVE,
        severity: LOW,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("EC2_VOLUME_INUSE_CHECK"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::EC2::Volume"],
        governed_providers: AWS,
        implements: "maintain-an-asset-inventory",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "rds-enhanced-monitoring-enabled",
        name: "Checks if enhanced monitoring is enabled for Amazon RDS instances",
        description: "Checks if enhanced monitoring is enabled for Amazon RDS instances. \
                      The rule is NON_COMPLIANT if 'monitoringInterval' is '0' in the \
                      configuration item of the RDS instance or if 'monitoringInterval' \
                      does not match the rule parameter value.",
        behavior: DETECTIVE,
        severity: LOW,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("RDS_ENHANCED_MONITORING_ENABLED"),
        control_tower_identifier: None,
        // The catalog publishes this control as the forty-ninth of its detective controls
        // over Amazon RDS.
        designators: &["CONFIG.RDS.DT.49"],
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::RDS::DBInstance"],
        governed_providers: AWS,
        implements: "asset-performance-management",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
];

/// The published catalog record of every control in this file that this catalog records
/// one for, read together with [`super::PUBLISHED_CATALOG_RECORDS`].
///
/// Source and rule are the parent table's: the opaque identifier the control's published
/// ARN carries and the instant the catalog publishes as its release time are the catalog's
/// own published facts, derivable from neither the request nor the row, and one identifier
/// names the control for every caller, in every partition and on every run. The identifier
/// and the instant are SEPARATE published facts, so a row records the identifier whether or
/// not this crate holds the instant; a row this table does not name at all is served under
/// an identifier minted from its slug.
pub(super) const PUBLISHED_OBSERVABILITY_CATALOG_RECORDS: &[PublishedCatalogRecord] = &[
    PublishedCatalogRecord {
        slug: "opensearch-logs-to-cloudwatch",
        identifier: "busl8v9ammpova2fu55ho38xr",
        release_time: None,
    },
    PublishedCatalogRecord {
        slug: "wafv2-logging-enabled",
        identifier: "e2295tj5r7h3b8s220ma33bxd",
        release_time: None,
    },
    PublishedCatalogRecord {
        slug: "rds-enhanced-monitoring-enabled",
        identifier: "do409wxz0xclk1rdfnmfnvshi",
        release_time: None,
    },
];
