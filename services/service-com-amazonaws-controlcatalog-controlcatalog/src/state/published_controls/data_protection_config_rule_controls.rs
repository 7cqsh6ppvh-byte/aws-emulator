// SPDX-License-Identifier: CC0-1.0

//! The controls the catalog publishes over the AWS Config managed rules that govern how
//! data is protected — encrypted where it rests, encrypted where it moves, and anchored
//! by a certificate authority that is kept out of use when it must be.
//!
//! One concern, one file: these rows are the data-protection half of the catalog's AWS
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
//!   [`super::CONFIG_RULE_PARAMETERS`]; that list is also what each control's
//!   `ParameterRequirementSummary` summarises.
//! * `implements` names the common control in `super::super::published_ontology` the
//!   control implements, which is the COMMON_CONTROL mapping the catalog publishes for it
//!   and the objective whose framework cross-walk it inherits
//!   (`super::OBJECTIVE_FRAMEWORKS`).
//!
//! A control whose published catalog record — the opaque identifier its ARN carries and
//! the instant the catalog publishes as its release time — this crate records is listed in
//! [`PUBLISHED_DATA_PROTECTION_CATALOG_RECORDS`], read beside every other table's records;
//! one it does not is served under an identifier minted from its slug and dated from that
//! same slug.

use super::*;

/// The controls the catalog publishes over the data-protection AWS Config managed rules
/// named here.
pub(super) const PUBLISHED_DATA_PROTECTION_CONTROLS: &[ControlSeed] = &[
    // --- the certificate authority that anchors a private trust store ---------
    ControlSeed {
        slug: "acm-pca-root-ca-disabled",
        name: "Checks if AWS Private Certificate Authority (AWS Private CA) has a root CA \
               that is disabled",
        description: "Checks if AWS Private Certificate Authority (AWS Private CA) has a \
                      root CA that is disabled. The rule is NON_COMPLIANT for root CAs \
                      with status that is not DISABLED.",
        behavior: DETECTIVE,
        severity: LOW,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("ACM_PCA_ROOT_CA_DISABLED"),
        control_tower_identifier: None,
        // The catalog publishes this control as the first of its detective controls over
        // AWS Private CA, beside `CONFIG.ACM-PCA.DT.2` over the tags a CA carries.
        designators: &["CONFIG.ACM-PCA.DT.1"],
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::ACMPCA::CertificateAuthority"],
        governed_providers: AWS,
        implements: "certificate-lifecycle-management",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    // --- encryption at rest, across the services that hold data ---------------
    ControlSeed {
        slug: "athena-workgroup-encrypted-at-rest",
        name: "Checks if an Amazon Athena workgroup is encrypted at rest",
        description: "Checks if an Amazon Athena workgroup is encrypted at rest. The rule \
                      is NON_COMPLIANT if encryption of data at rest is not enabled for an \
                      Athena workgroup.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("ATHENA_WORKGROUP_ENCRYPTED_AT_REST"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::Athena::WorkGroup"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "dax-encryption-enabled",
        name: "Checks that Amazon DynamoDB Accelerator (DAX) clusters are encrypted",
        description: "Checks that Amazon DynamoDB Accelerator (DAX) clusters are \
                      encrypted. The rule is NON_COMPLIANT if a DAX cluster is not \
                      encrypted.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("DAX_ENCRYPTION_ENABLED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::DAX::Cluster"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "kinesis-stream-encrypted",
        name: "Checks if Amazon Kinesis streams are encrypted at rest with server-side \
               encryption",
        description: "Checks if Amazon Kinesis streams are encrypted at rest with \
                      server-side encryption. The rule is NON_COMPLIANT for a Kinesis \
                      stream if 'StreamEncryption' is not present.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("KINESIS_STREAM_ENCRYPTED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::Kinesis::Stream"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "elasticache-repl-grp-encrypted-at-rest",
        name: "Checks if Amazon ElastiCache replication groups have encryption-at-rest \
               enabled",
        description: "Checks if Amazon ElastiCache replication groups have \
                      encryption-at-rest enabled. The rule is NON_COMPLIANT if \
                      'AtRestEncryptionEnabled' is disabled.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("ELASTICACHE_REPL_GRP_ENCRYPTED_AT_REST"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::ElastiCache::ReplicationGroup"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "redshift-cluster-kms-enabled",
        name: "Checks if Amazon Redshift clusters are using a specified AWS Key Management \
               Service (AWS KMS) key for encryption",
        description: "Checks if Amazon Redshift clusters are using a specified AWS Key \
                      Management Service (AWS KMS) key for encryption. The rule is \
                      COMPLIANT if encryption is enabled and the cluster is encrypted with \
                      the key provided in the kmsKeyArn parameter. The rule is \
                      NON_COMPLIANT if the cluster is not encrypted or encrypted with \
                      another key.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("REDSHIFT_CLUSTER_KMS_ENABLED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::Redshift::Cluster"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "s3-default-encryption-kms",
        name: "Checks whether the Amazon S3 buckets are encrypted with AWS Key Management \
               Service (AWS KMS)",
        description: "Checks whether the Amazon S3 buckets are encrypted with AWS Key \
                      Management Service (AWS KMS). The rule is NON_COMPLIANT if the \
                      Amazon S3 bucket is not encrypted with an AWS KMS key.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("S3_DEFAULT_ENCRYPTION_KMS"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::S3::Bucket"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "sagemaker-notebook-instance-kms-key-configured",
        name: "Checks if an AWS Key Management Service (AWS KMS) key is configured for an \
               Amazon SageMaker notebook instance",
        description: "Checks if an AWS Key Management Service (AWS KMS) key is configured \
                      for an Amazon SageMaker notebook instance. The rule is NON_COMPLIANT \
                      if 'KmsKeyId' is not specified for the Amazon SageMaker notebook \
                      instance.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("SAGEMAKER_NOTEBOOK_INSTANCE_KMS_KEY_CONFIGURED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::SageMaker::NotebookInstance"],
        governed_providers: AWS,
        implements: "encrypt-data-at-rest-in-storage-services",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    // --- encryption in transit, between a client and the service --------------
    ControlSeed {
        slug: "elasticache-repl-grp-encrypted-in-transit",
        name: "Checks if Amazon ElastiCache replication groups have encryption-in-transit \
               enabled",
        description: "Checks if Amazon ElastiCache replication groups have \
                      encryption-in-transit enabled. The rule is NON_COMPLIANT if \
                      'TransitEncryptionEnabled' is disabled.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("ELASTICACHE_REPL_GRP_ENCRYPTED_IN_TRANSIT"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::ElastiCache::ReplicationGroup"],
        governed_providers: AWS,
        implements: "enforce-encryption-in-transit",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "msk-in-cluster-node-require-tls",
        name: "Checks if an Amazon MSK cluster enforces encryption in transit using HTTPS \
               (TLS) with the broker nodes of the cluster",
        description: "Checks if an Amazon MSK cluster enforces encryption in transit using \
                      HTTPS (TLS) with the broker nodes of the cluster. The rule is \
                      NON_COMPLIANT if plain text communication is enabled for in-cluster \
                      broker node connections.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("MSK_IN_CLUSTER_NODE_REQUIRE_TLS"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::MSK::Cluster"],
        governed_providers: AWS,
        implements: "enforce-encryption-in-transit",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
    ControlSeed {
        slug: "opensearch-https-required",
        name: "Checks whether connections to OpenSearch domains are using HTTPS",
        description: "Checks whether connections to OpenSearch domains are using HTTPS. \
                      The rule is NON_COMPLIANT if the Amazon OpenSearch domain \
                      'EnforceHTTPS' is not 'true' or is 'true' and 'TLSSecurityPolicy' is \
                      not in 'tlsPolicies'.",
        behavior: DETECTIVE,
        severity: MEDIUM,
        implementation_type: CONFIG_RULE,
        implementation_identifier: Some("OPENSEARCH_HTTPS_REQUIRED"),
        control_tower_identifier: None,
        designators: NO_DESIGNATORS,
        scope: REGIONAL,
        deployable_regions: GENERALLY_AVAILABLE_REGIONS,
        parameters: NO_PARAMETERS,
        governed_resources: &["AWS::OpenSearchService::Domain"],
        governed_providers: AWS,
        implements: "enforce-encryption-in-transit",
        frameworks: NO_FRAMEWORK_ITEMS,
    },
];

/// The published catalog record of every control in this file that this catalog records
/// one for, read together with [`super::PUBLISHED_CATALOG_RECORDS`].
///
/// Source and rule are the parent table's: the opaque identifier the control's published
/// ARN carries and the instant the catalog publishes as its release time are the catalog's
/// own published facts, derivable from neither the request nor the row, and one identifier
/// names the control for every caller, in every partition and on every run. A row this
/// table does not name is served under an identifier minted from its slug.
pub(super) const PUBLISHED_DATA_PROTECTION_CATALOG_RECORDS: &[PublishedCatalogRecord] =
    &[PublishedCatalogRecord {
        slug: "acm-pca-root-ca-disabled",
        identifier: "dko768m656poh0kaq5f16xyzs",
        release_time: Some(1_697_068_800),
    }];
