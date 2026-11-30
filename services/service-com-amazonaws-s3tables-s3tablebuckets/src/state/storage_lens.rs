// SPDX-License-Identifier: CC0-1.0

//! The Amazon S3 Storage Lens for Tables configurations of this account, as this
//! emulator stores them.
//!
//! A configuration is a resource of its own: a put creates or replaces one, a
//! read answers with the document that put persisted, a listing summarises every
//! one of them and a delete removes it. It lives in a HOME REGION — "the Amazon
//! Web Services Region that you send the request to becomes the configuration's
//! home Region, and you can't change it later", and every other operation
//! documents "send the request to the configuration's home Region" — so the
//! store is keyed by the ARN this service mints for the configuration, which
//! carries that Region, exactly as the table-bucket store is keyed by an ARN
//! carrying the bucket's.
//!
//! The records below are the configuration's own members, held once so a read
//! reconstructs the document from what the put was given rather than echoing a
//! request or inventing a default: the only member this service settles itself is
//! the configuration's ARN, which it mints.

use super::*;

/// The most Storage Lens configurations this emulator keeps resident for one
/// account and Region.
///
/// CHOSEN, for the same reason as [`TABLE_BUCKETS_PER_ACCOUNT`]: the store is
/// BOUNDED, so a caller cannot grow the process's memory without limit by
/// putting configurations it never deletes, and the refusal is the client-input
/// error the put models.
pub const STORAGE_LENS_CONFIGURATIONS_PER_REGION: usize = 1_000;

/// How this service states a read or a delete of a Storage Lens configuration
/// this account and Region does not hold: the `NotFoundException` (HTTP 404)
/// those operations model, worded as every other not-found sentence of this
/// service is. FIXED text — the id the request named is not echoed.
pub const STORAGE_LENS_CONFIGURATION_NOT_FOUND_MESSAGE: &str =
    "The specified storage lens configuration does not exist.";

/// How this service states a put whose path and whose body name different
/// configurations: the put documents that `storageLensId` "must match the `id` in
/// `storageLensConfiguration`", so a request naming two is the caller's request
/// error. FIXED text — neither id is echoed.
pub const STORAGE_LENS_ID_MISMATCH_MESSAGE: &str =
    "The storageLensId must match the id in the storage lens configuration.";

/// How this service states a put that would take the account past
/// [`STORAGE_LENS_CONFIGURATIONS_PER_REGION`] configurations in one Region: the
/// bound this emulator keeps, stated the way the table-bucket quota is.
pub fn storage_lens_quota_message() -> String {
    format!(
        "This account already holds the maximum of {STORAGE_LENS_CONFIGURATIONS_PER_REGION} \
         storage lens configurations in this Region."
    )
}

/// The ARN of a Storage Lens configuration:
/// `arn:aws:s3tables:<region>:<account>:storage-lens/<id>`.
///
/// `region` is the configuration's home Region, so the ARN carries it and the
/// store keyed by the ARN holds one configuration per id per Region.
pub fn storage_lens_arn(region: &str, storage_lens_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("storage-lens/{storage_lens_id}"),
    )
}

/// `StorageLensMetricsCategoryType` — a category of metrics a configuration
/// reports. Values from `com.amazonaws.s3tables#StorageLensMetricsCategoryType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageLensMetricsCategory {
    ActivityMetrics,
    MaintenanceMetrics,
    StorageMetrics,
}

impl StorageLensMetricsCategory {
    /// Every modeled value, for exhaustiveness checks.
    pub const ALL: &'static [Self] = &[
        Self::ActivityMetrics,
        Self::MaintenanceMetrics,
        Self::StorageMetrics,
    ];

    /// The value as it goes on the wire.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::ActivityMetrics => "ActivityMetrics",
            Self::MaintenanceMetrics => "MaintenanceMetrics",
            Self::StorageMetrics => "StorageMetrics",
        }
    }

    /// Parse a wire value, or `None` when it names no modeled value.
    pub fn from_wire(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.as_wire() == value)
    }
}

/// `StorageLensOutputFormat` — the file format a configuration's metrics export
/// is written in. Values from
/// `com.amazonaws.s3tables#StorageLensOutputFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageLensOutputFormat {
    Csv,
    Parquet,
}

impl StorageLensOutputFormat {
    /// Every modeled value, for exhaustiveness checks.
    pub const ALL: &'static [Self] = &[Self::Csv, Self::Parquet];

    /// The value as it goes on the wire.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Parquet => "Parquet",
        }
    }

    /// Parse a wire value, or `None` when it names no modeled value.
    pub fn from_wire(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.as_wire() == value)
    }
}

/// `StorageLensOutputSchemaVersion` — the schema version a configuration's
/// metrics export is written at. Values from
/// `com.amazonaws.s3tables#StorageLensOutputSchemaVersion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageLensOutputSchemaVersion {
    V1,
}

impl StorageLensOutputSchemaVersion {
    /// Every modeled value, for exhaustiveness checks.
    pub const ALL: &'static [Self] = &[Self::V1];

    /// The value as it goes on the wire.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::V1 => "V_1",
        }
    }

    /// Parse a wire value, or `None` when it names no modeled value.
    pub fn from_wire(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.as_wire() == value)
    }
}

/// Which table buckets a configuration reports on: the ARNs and the Regions a
/// scope names. A member the request left out stays `None`, so a read answers
/// with the scope the put was given rather than an empty list it never named.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StorageLensScopeRecord {
    pub table_buckets: Option<Vec<String>>,
    pub regions: Option<Vec<String>>,
}

/// Where a configuration's metrics are exported to in an Amazon S3 bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3BucketDestinationRecord {
    pub format: StorageLensOutputFormat,
    pub output_schema_version: StorageLensOutputSchemaVersion,
    pub account_id: String,
    pub arn: String,
    pub prefix: Option<String>,
    /// How the exported metrics are encrypted, held in the one form this service
    /// stores an `encryptionConfiguration` in ([`BucketEncryption`]), so the
    /// algorithm and key pairing rule is the same one every other configuration
    /// of this service is judged by.
    pub encryption: Option<BucketEncryption>,
}

/// Where a configuration's metrics are exported to as a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLensTableDestinationRecord {
    pub is_enabled: bool,
    pub encryption: Option<BucketEncryption>,
}

/// Everything a configuration exports its metrics to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StorageLensDataExportRecord {
    /// Whether the metrics go to CloudWatch, and `None` when the put named no
    /// CloudWatch destination at all.
    pub cloud_watch_metrics_enabled: Option<bool>,
    pub s3_bucket_destination: Option<S3BucketDestinationRecord>,
    pub table_destination: Option<StorageLensTableDestinationRecord>,
}

/// One Storage Lens configuration, as this emulator stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLensConfigurationRecord {
    pub id: String,
    /// The Region the configuration lives in — the one its ARN carries. Stored
    /// because a listing answers for the Region it was sent to and reports each
    /// configuration's home Region.
    pub home_region: String,
    pub arn: String,
    pub advanced_metrics_categories: Vec<StorageLensMetricsCategory>,
    pub include: Option<StorageLensScopeRecord>,
    pub exclude: Option<StorageLensScopeRecord>,
    pub data_export: Option<StorageLensDataExportRecord>,
    pub is_enabled: bool,
    /// The organization a configuration reports across, by ARN, and `None` when
    /// the put named none.
    pub aws_org_arn: Option<String>,
    /// The tags the put applied. "If you specify tags for an existing
    /// configuration, they replace all of its tags… If you don't specify tags,
    /// the existing tags don't change", so what is held here is the set in force.
    pub tags: BTreeMap<String, String>,
    pub created_at: SystemTime,
    pub modified_at: SystemTime,
}

impl ComAmazonawsS3tablesS3tablebucketsState {
    /// The configuration `storage_lens_id` names in `region`, and `None` when
    /// this account holds none there.
    pub fn storage_lens_configuration(
        &self,
        region: &str,
        storage_lens_id: &str,
    ) -> Option<&StorageLensConfigurationRecord> {
        self.storage_lens
            .get(&storage_lens_arn(region, storage_lens_id))
    }

    /// Every configuration whose home Region is `region`, in ARN order — the
    /// order the store is keyed in, so a resumed page continues in it.
    pub fn storage_lens_configurations_in<'a>(
        &'a self,
        region: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a StorageLensConfigurationRecord)> {
        self.storage_lens
            .iter()
            .filter(move |(_, configuration)| configuration.home_region == region)
    }

    /// Whether this account already holds
    /// [`STORAGE_LENS_CONFIGURATIONS_PER_REGION`] configurations in `region`, so
    /// a put of a further one must be refused.
    pub fn is_at_storage_lens_quota(&self, region: &str) -> bool {
        self.storage_lens_configurations_in(region).count()
            >= STORAGE_LENS_CONFIGURATIONS_PER_REGION
    }
}
