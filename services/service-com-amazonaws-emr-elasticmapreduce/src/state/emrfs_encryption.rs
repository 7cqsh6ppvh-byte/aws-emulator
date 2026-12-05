// SPDX-License-Identifier: CC0-1.0

//! The AT-REST ENCRYPTION the EMRFS writes of a cluster apply: what its security configuration
//! selects for Amazon S3.
//!
//! # The rule this module implements
//!
//! A security configuration's encryption section is what a cluster's own filesystem over Amazon
//! S3 writes under: "you can choose a server-side encryption mode — SSE-S3, SSE-KMS or
//! DSSE-KMS — for data that EMRFS writes to Amazon S3" (Amazon EMR Management Guide,
//! encryption options), and the mode it names is the server-side encryption of the objects that
//! filesystem writes, which is what a `HeadObject` of one reports. A configuration that
//! activates no at-rest encryption, or selects a CLIENT-side mode — where the cluster encrypts
//! the bytes itself and the store is handed ciphertext it knows nothing about — leaves the
//! write with no server-side encryption of its own.
//!
//! The AWS CLI's own `aws s3` commands are NOT that filesystem: they are "access to the Amazon
//! S3 API" (AWS CLI reference), so a command line's `aws s3 cp` writes what the request itself
//! asks for, and the cluster's security configuration decides nothing about it.
//!
//! The document is held VERBATIM by `CreateSecurityConfiguration`, so what is read here is
//! exactly what a client stored.

use super::*;

/// The section of a security configuration that carries the cluster's encryption, as the
/// document spells its members.
const ENCRYPTION_CONFIGURATION: &str = "EncryptionConfiguration";
const ENABLE_AT_REST_ENCRYPTION: &str = "EnableAtRestEncryption";
const AT_REST_ENCRYPTION_CONFIGURATION: &str = "AtRestEncryptionConfiguration";
const S3_ENCRYPTION_CONFIGURATION: &str = "S3EncryptionConfiguration";
const ENCRYPTION_MODE: &str = "EncryptionMode";
const AWS_KMS_KEY: &str = "AwsKmsKey";

/// The server-side encryption modes a security configuration selects for Amazon S3, the
/// `x-amz-server-side-encryption` value each one IS, and whether the mode names an AWS KMS key
/// — "allowed if and only if SSEAlgorithm is set to `aws:kms` or `aws:kms:dsse`"
/// (`ApplyServerSideEncryptionByDefault$KMSMasterKeyID`), so a mode that names none carries
/// none whatever the document holds beside it.
///
/// SOURCE: the `EncryptionMode` values the Amazon EMR Management Guide documents for an S3
/// encryption configuration, paired with the algorithm Amazon S3 names that encryption by. The
/// client-side modes (`CSE-KMS`, `CSE-Custom`) are deliberately absent: the cluster encrypts
/// those bytes itself, so the store holds an object with no server-side encryption.
const S3_ENCRYPTION_MODES: [(&str, &str, bool); 3] = [
    ("SSE-S3", "AES256", false),
    ("SSE-KMS", "aws:kms", true),
    ("DSSE-KMS", "aws:kms:dsse", true),
];

/// The server-side encryption ONE write applies: the algorithm, and the AWS KMS key where the
/// mode is one that names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmrfsEncryption {
    /// The `x-amz-server-side-encryption` value, which is what a read of the object reports.
    pub algorithm: String,
    /// The key the mode names, where it names one.
    pub kms_key: Option<String>,
}

impl ComAmazonawsEmrElasticmapreduceState {
    /// The server-side encryption the EMRFS writes of the cluster `cluster_id` apply, and
    /// `None` for a cluster whose security configuration selects none for Amazon S3 — one
    /// naming no configuration, one whose configuration activates no at-rest encryption, one
    /// carrying no Amazon S3 section, and one selecting a mode that is not a server-side one.
    #[must_use]
    pub fn cluster_emrfs_encryption(&self, cluster_id: &str) -> Option<EmrfsEncryption> {
        let document = self.cluster_security_configuration(cluster_id)?;
        let encryption = document.get(ENCRYPTION_CONFIGURATION)?;
        // The section is in force only while the configuration ACTIVATES at-rest encryption:
        // the flag is what a client turns the whole section on with.
        if encryption.get(ENABLE_AT_REST_ENCRYPTION)?.as_bool() != Some(true) {
            return None;
        }
        let s3 = encryption
            .get(AT_REST_ENCRYPTION_CONFIGURATION)?
            .get(S3_ENCRYPTION_CONFIGURATION)?;
        let mode = s3.get(ENCRYPTION_MODE)?.as_str()?;
        let (_mode, algorithm, names_a_key) = S3_ENCRYPTION_MODES
            .iter()
            .find(|(named, _algorithm, _names_a_key)| named.eq_ignore_ascii_case(mode))?;
        Some(EmrfsEncryption {
            algorithm: (*algorithm).to_string(),
            kms_key: names_a_key
                .then(|| s3.get(AWS_KMS_KEY))
                .flatten()
                .and_then(::serde_json::Value::as_str)
                .filter(|key| !key.is_empty())
                .map(str::to_string),
        })
    }
}
