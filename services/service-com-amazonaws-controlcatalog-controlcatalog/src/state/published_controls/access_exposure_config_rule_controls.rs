// SPDX-License-Identifier: CC0-1.0

//! The controls the catalog publishes over the AWS Config managed rules that govern who
//! can REACH a resource: whether it is reachable from the internet, which administrative
//! ports it exposes, how a human proves who they are, and how wide a permission grant may
//! be.
//!
//! One concern, one file: these rows are the access-exposure half of the catalog's AWS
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
//! * `name` and `description` are the control's PUBLISHED text: the implementing managed
//!   rule's own published title and description for a control the catalog publishes under
//!   a `CONFIG.…` designator — the first sentence is the control's published name,
//!   followed by the rule's own compliance criterion — and Amazon Web Services Control
//!   Tower's own control name and description for a control Control Tower publishes (a row
//!   carrying a `control_tower_identifier`). Either way they are reproduced and never
//!   re-worded.
//! * `designators` is empty on a row whose published `CONFIG.…` designator this crate
//!   does not record, because a designator is catalog content and a lookup key a client
//!   joins on, so one the catalog publishes but this crate does not record is left ABSENT
//!   rather than invented.
//! * `parameters` is empty on every row, because the parameters of a control an AWS Config
//!   managed rule implements are the RULE's input parameters, read through
//!   [`super::CONFIG_RULE_PARAMETERS`].
//! * `scope` is `GLOBAL`, with no deployable Regions, for a control over a rule that
//!   evaluates a global service's configuration — an IAM policy, an IAM principal, the
//!   account's root user — because such a control is effective in every Region at once.
//! * `implements` names the common control in `super::super::published_ontology` the
//!   control implements, which is the COMMON_CONTROL mapping the catalog publishes for it
//!   and the objective whose framework cross-walk it inherits
//!   (`super::OBJECTIVE_FRAMEWORKS`).
//!
//! A control whose published catalog record — the opaque identifier its ARN carries and
//! the instant the catalog publishes as its release time — this crate records is listed in
//! [`PUBLISHED_ACCESS_EXPOSURE_CATALOG_RECORDS`], read beside the parent table's records;
//! one it does not is served under an identifier minted from its slug and dated from that
//! same slug, which is all a control whose published record this crate does not hold can
//! be served under.

use super::*;

/// The controls the catalog publishes over the access-exposure AWS Config managed rules
/// named here.
pub(super) const PUBLISHED_ACCESS_EXPOSURE_CONTROLS: &[ControlSeed] = &[
    // --- reachable from the internet -----------------------------------------
    ControlSeed {
        slug: "s3-bucket-level-public-access-prohibited",
        name: "Checks if S3 buckets are publicly accessible",
        description: "Checks if S3 buckets are publicly accessible. The rule is \
                      NON_COMPLIANT if an S3 bucket is not listed in the \
                      excludedPublicBuckets parameter and bucket level settings are \
                      public.",
        behavior: DETECTIVE,
        severity: HIGH,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("S3_BUCKET_LEVEL_PUBLIC_ACCESS_PROHIBITED"),
        control_tower_identifier: None,
        // The catalog publishes this control as the thirteenth of its detective controls
        // over Amazon S3.
        designators: &["CONFIG.S3.DT.13"],
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::S3::Bucket"],
        governed_providers: AWS,
        implements: "restrict-public-access",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "emr-master-no-public-ip",
        name: "Checks if Amazon Elastic MapReduce (EMR) clusters' master nodes have public \
               IPs",
        description: "Checks if Amazon Elastic MapReduce (EMR) clusters' master nodes have \
                      public IPs. The rule is NON_COMPLIANT if the master node has a \
                      public IP.",
        behavior: DETECTIVE,
        severity: HIGH,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("EMR_MASTER_NO_PUBLIC_IP"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::EMR::Cluster"],
        governed_providers: AWS,
        implements: "restrict-public-access",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "dms-replication-not-public",
        name: "Checks whether AWS Database Migration Service replication instances are \
               public",
        description: "Checks whether AWS Database Migration Service replication instances \
                      are public. The rule is NON_COMPLIANT if PubliclyAccessible field is \
                      set to true.",
        behavior: DETECTIVE,
        severity: HIGH,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("DMS_REPLICATION_NOT_PUBLIC"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::DMS::ReplicationInstance"],
        governed_providers: AWS,
        implements: "restrict-public-access",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "ssm-document-not-public",
        name: "Checks if AWS Systems Manager documents owned by the account are public",
        description: "Checks if AWS Systems Manager documents owned by the account are \
                      public. The rule is NON_COMPLIANT if Systems Manager documents with \
                      the owner 'Self' are public.",
        behavior: DETECTIVE,
        severity: HIGH,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("SSM_DOCUMENT_NOT_PUBLIC"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::SSM::Document"],
        governed_providers: AWS,
        implements: "restrict-public-access",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    // --- the ports a security group leaves open ------------------------------
    ControlSeed {
        slug: "vpc-sg-open-only-to-authorized-ports",
        name: "Checks if security groups allowing unrestricted incoming traffic \
               ('0.0.0.0/0' or '::/0') only allow inbound TCP or UDP connections on \
               authorized ports",
        description: "Checks if security groups allowing unrestricted incoming traffic \
                      ('0.0.0.0/0' or '::/0') only allow inbound TCP or UDP connections on \
                      authorized ports. The rule is NON_COMPLIANT if such security groups \
                      do not have ports specified in the rule parameters.",
        behavior: DETECTIVE,
        severity: HIGH,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("VPC_SG_OPEN_ONLY_TO_AUTHORIZED_PORTS"),
        control_tower_identifier: None,
        // The catalog publishes this control as the fiftieth of its detective controls
        // over Amazon EC2.
        designators: &["CONFIG.EC2.DT.50"],
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::EC2::SecurityGroup"],
        governed_providers: AWS,
        implements: "restrict-administrative-port-exposure",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    // --- how an identity proves itself, and how much it may do ---------------
    ControlSeed {
        slug: "root-account-mfa-enabled",
        // Control Tower's own published control name and description, which is what the
        // catalog publishes for the control it publishes under an `AWS-GR_…` designator —
        // not the implementing AWS Config managed rule's wording.
        name: "Enable MFA for the root user",
        description: "Reduce vulnerability from weak authentication by using Multi-Factor \
                      Authentication (MFA), which adds an extra authentication code on top \
                      of a user name and password.",
        behavior: DETECTIVE,
        severity: CRITICAL,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("ROOT_ACCOUNT_MFA_ENABLED"),
        control_tower_identifier: Some("AWS-GR_ROOT_ACCOUNT_MFA_ENABLED"),
        designators: NO_DESIGNATORS,
        scope: GLOBAL,
        deployable_regions: NO_REGIONS,
        parameters: NO_PARAMETERS,
        // The root user's own credentials, which no available resource type represents.
        governed_resources: NO_GOVERNED_RESOURCES,
        governed_providers: AWS,
        implements: "require-multi-factor-authentication",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "iam-no-inline-policy-check",
        name: "Checks if the inline policy feature is not in use",
        description: "Checks if the inline policy feature is not in use. The rule is \
                      NON_COMPLIANT if an AWS Identity and Access Management (IAM) user, \
                      IAM role or IAM group has any inline policy.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("IAM_NO_INLINE_POLICY_CHECK"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: GLOBAL,
        deployable_regions: NO_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::IAM::User", "AWS::IAM::Role", "AWS::IAM::Group"],
        governed_providers: AWS,
        implements: "privileged-access-approval",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "iam-policy-no-statements-with-full-access",
        name: "Checks if AWS Identity and Access Management (IAM) policies that you create \
               grant permissions to all actions on individual AWS resources",
        description: "Checks if AWS Identity and Access Management (IAM) policies that you \
                      create grant permissions to all actions on individual AWS resources. \
                      The rule is NON_COMPLIANT if the created customer managed IAM policy \
                      allows full access to at least 1 AWS service.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("IAM_POLICY_NO_STATEMENTS_WITH_FULL_ACCESS"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: GLOBAL,
        deployable_regions: NO_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::IAM::Policy"],
        governed_providers: AWS,
        implements: "privileged-access-approval",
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
pub(super) const PUBLISHED_ACCESS_EXPOSURE_CATALOG_RECORDS: &[PublishedCatalogRecord] = &[
    PublishedCatalogRecord {
        slug: "s3-bucket-level-public-access-prohibited",
        identifier: "2i4ram4ies12xq8qqfu4sj959",
        release_time: None,
    },
    PublishedCatalogRecord {
        slug: "vpc-sg-open-only-to-authorized-ports",
        identifier: "csnvrw7mgr6rhsxaubf2tjvor",
        release_time: None,
    },
    PublishedCatalogRecord {
        slug: "root-account-mfa-enabled",
        identifier: "24izmu4k16gv9tvd7sexnyrfy",
        // The instant the catalog dates this Control Tower control with, which is the one
        // it also dates the controls over public S3 access and the two over remote console
        // ports with (see `super::PUBLISHED_CATALOG_RECORDS`): one instant for one release.
        release_time: Some(1_542_240_000),
    },
];
