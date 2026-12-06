// SPDX-License-Identifier: CC0-1.0

//! The Data Catalog's EXPORT configuration: the record a
//! `PutDataCatalogExportConfiguration` writes for one catalog and
//! `GetDataCatalogExportConfiguration` reports, with the status the clock owes it while a
//! change it asked for is still being applied.
//!
//! ONE record per catalog, exactly as the catalog's security configuration is
//! ([`Catalog::encryption_settings`]): neither operation that addresses the export
//! configuration carries a `CatalogId`, so the account's own Data Catalog
//! ([`resolve_catalog_id`]) is the whole address and a write REPLACES the record rather
//! than adding to it.
//!
//! The SETTING is what a write asked for and the STATUS is how far the service has got with
//! it: each of the three exports a configuration carries (`Assets`, `Lineage`, `DataQuality`)
//! is turned on or off on its own, against a status of "ENABLING, ENABLED, DISABLING,
//! DISABLED, and FAILED" that "Glue sets". So a write that changes one export's setting
//! leaves it in the transitional status of that direction, and the clock owes it the settled
//! one ([`EXPORT_CONFIGURATION_SETTLES_AFTER`]); the status is DERIVED from the stored due
//! instant whenever the record is read, so nothing sleeps and no read has to write.

use super::*;

/// `ExportSetting` for a catalog that exports its metadata to S3 Tables: one of the two
/// values the modelled enum carries ([`crate::ops::types::EXPORT_SETTING_VALUES`]).
pub const EXPORT_SETTING_ENABLED: &str = "ENABLED";

/// `ExportSetting` for a catalog that does not export its metadata: the other value of
/// [`crate::ops::types::EXPORT_SETTING_VALUES`], and the setting a catalog no write has
/// configured carries, since nothing has asked for its metadata to be exported.
pub const EXPORT_SETTING_DISABLED: &str = "DISABLED";

/// The `ExportStatus` of a catalog whose export is being turned on — "The export
/// configuration controls whether catalog metadata is exported to S3 Tables" and this is the
/// status while that is still being set up. One of
/// [`crate::ops::types::EXPORT_STATUS_VALUES`].
pub const EXPORT_STATUS_ENABLING: &str = "ENABLING";

/// The `ExportStatus` the clock owes a catalog whose export has finished being turned on.
pub const EXPORT_STATUS_ENABLED: &str = "ENABLED";

/// The `ExportStatus` of a catalog whose export is being turned off.
pub const EXPORT_STATUS_DISABLING: &str = "DISABLING";

/// The `ExportStatus` the clock owes a catalog whose export has finished being turned off,
/// and the status of a catalog no write has configured.
pub const EXPORT_STATUS_DISABLED: &str = "DISABLED";

/// The server-side encryption algorithms an export may be configured with: "The server-side
/// encryption algorithm used for the exported data. Valid values are `AES256` and `aws:kms`"
/// (`ExportEncryptionConfiguration$SseAlgorithm`).
///
/// The member is a plain string rather than a modelled enum, so the walk that validates a
/// request cannot refuse a value outside this pair; the write does
/// ([`messages::unsupported_export_sse_algorithm`]), because an algorithm the service does
/// not implement would otherwise read back out of the configuration as if the exported data
/// were encrypted with it.
pub const EXPORT_SSE_ALGORITHMS: &[&str] = &["AES256", "aws:kms"];

/// How long a catalog stays in the transitional export status a write put it in
/// ([`EXPORT_STATUS_ENABLING`], [`EXPORT_STATUS_DISABLING`]) before the clock owes it the
/// settled one.
///
/// CHOSEN, not documented: Glue publishes no duration for setting a catalog's export up or
/// tearing it down, so this is the emulator's own span — the one this crate already gives a
/// resource whose provisioning a caller can watch ([`BLUEPRINT_SETTLES_AFTER`]) and
/// deliberately not zero, so a caller that reads the configuration straight after a write
/// still observes the change being applied, and the refusal a second write earns while it
/// is. The due instant is stored on the record and compared with the instant of the call
/// that reads it; nothing sleeps.
pub const EXPORT_CONFIGURATION_SETTLES_AFTER: Duration = BLUEPRINT_SETTLES_AFTER;

/// The `ExportSetting` and the `ExportStatus` of ONE of the three exports a catalog's export
/// configuration carries (`Assets`, `Lineage`, `DataQuality`), each of which a write turns on
/// or off on its own and each of which has its own state ("Glue sets this state",
/// `S3TablesExportState`).
#[derive(Debug, Clone)]
pub struct CatalogExport {
    /// `S3TablesExport` as the last write that named this export sent it:
    /// [`EXPORT_SETTING_ENABLED`] or [`EXPORT_SETTING_DISABLED`], the direction the status
    /// below is moving in.
    pub setting: String,
    /// The instant from which the clock owes this export the settled status of
    /// [`Self::setting`]; before it, the export is in that setting's transitional status.
    pub settled_at: SystemTime,
}

impl CatalogExport {
    /// The export a catalog nothing has configured is in: off, and settled there, because
    /// nothing has asked for it and there is no change for the clock to finish.
    pub fn unexported(now: SystemTime) -> Self {
        Self {
            setting: EXPORT_SETTING_DISABLED.to_string(),
            settled_at: now,
        }
    }

    /// Apply the setting `requested` asks for, as served at `now`.
    ///
    /// The transition is re-armed only where the write CHANGES the setting: that is the
    /// change the service has to carry out, while a write that asks for the setting already
    /// in effect leaves the export where it already is. `settles_immediately` is for an
    /// export with no transitional state of its own (see [`Self::status`]).
    pub fn apply(&mut self, requested: &str, now: SystemTime, settles_immediately: bool) {
        if self.setting == requested {
            return;
        }
        self.setting = requested.to_string();
        self.settled_at = if settles_immediately {
            now
        } else {
            now.checked_add(EXPORT_CONFIGURATION_SETTLES_AFTER)
                .unwrap_or(now)
        };
    }

    /// The `ExportStatus` this export is in at `at`: the transitional status of its setting
    /// while the due instant is still ahead, the settled one from the instant it is reached.
    pub fn status(&self, at: SystemTime) -> &'static str {
        match (self.exports(), at < self.settled_at) {
            (true, true) => EXPORT_STATUS_ENABLING,
            (true, false) => EXPORT_STATUS_ENABLED,
            (false, true) => EXPORT_STATUS_DISABLING,
            (false, false) => EXPORT_STATUS_DISABLED,
        }
    }

    /// Whether the stored setting asks for this export to run.
    pub fn exports(&self) -> bool {
        self.setting == EXPORT_SETTING_ENABLED
    }
}

/// ONE catalog's export configuration: what each of its three exports is set to, how the
/// exported data is encrypted, and when the configuration was first written and last changed.
#[derive(Debug, Clone)]
pub struct DataCatalogExportConfigurationEntry {
    /// `ExportEncryptionConfiguration` as the last write that named one sent it, or `None`
    /// where no write has — "It applies only when Glue creates the table bucket", so it is
    /// what the configuration ASKED for and the bucket's own encryption is the bucket's.
    pub encryption_configuration: Option<ExportEncryptionConfiguration>,
    /// The export of the catalog's ASSET metadata (`Assets$S3TablesExport`).
    pub assets: CatalogExport,
    /// The export of the catalog's LINEAGE events (`Lineage$S3TablesExport`).
    pub lineage: CatalogExport,
    /// The export of the catalog's DATA QUALITY results (`DataQuality$S3TablesExport`).
    pub data_quality: CatalogExport,
    /// `CreatedAt`: "The timestamp at which the export configuration was created" — the
    /// instant of the FIRST write to this catalog's configuration, which a later write does
    /// not move.
    pub created_at: SystemTime,
    /// `UpdatedAt`: "The timestamp at which the export configuration was last updated" — the
    /// instant of the write that left the record as it stands.
    pub updated_at: SystemTime,
    /// The `ClientToken` of the write that left this record, or `None` where it carried
    /// none: "A unique, case-sensitive identifier that you provide to ensure the idempotency
    /// of the request", so a retry carrying the same token is answered with this record
    /// rather than treated as a second change.
    pub client_token: Option<String>,
}

impl DataCatalogExportConfigurationEntry {
    /// The record a FIRST `PutDataCatalogExportConfiguration` on a catalog writes at `now`:
    /// a catalog with no record of its own exports nothing, so every export starts off
    /// ([`CatalogExport::unexported`]) and the write below turns on the ones it names.
    pub fn from_put(
        input: &crate::ops::types::PutDataCatalogExportConfigurationInput,
        now: SystemTime,
    ) -> Self {
        let mut fresh = Self {
            encryption_configuration: None,
            assets: CatalogExport::unexported(now),
            lineage: CatalogExport::unexported(now),
            data_quality: CatalogExport::unexported(now),
            created_at: now,
            updated_at: now,
            client_token: None,
        };
        fresh.apply_put(input, now);
        fresh
    }

    /// Apply the write `input` asks for to the record already stored, as served at `now`.
    ///
    /// Each of the three exports is turned on or off ONLY where the request names it: the
    /// members are the three the model binds, each optional, so a write that names one export
    /// changes that export and leaves the other two as they stand. The same holds for the S3
    /// Tables configuration. [`Self::created_at`] stays where it is — the configuration was
    /// created by the first write, not by this one.
    pub fn apply_put(
        &mut self,
        input: &crate::ops::types::PutDataCatalogExportConfigurationInput,
        now: SystemTime,
    ) {
        if let Some(requested) = input
            .assets
            .as_ref()
            .and_then(|assets| assets.s3_tables_export.as_deref())
        {
            self.assets.apply(requested, now, false);
        }
        if let Some(requested) = input
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.s3_tables_export.as_deref())
        {
            self.lineage.apply(requested, now, false);
        }
        if let Some(requested) = input
            .data_quality
            .as_ref()
            .and_then(|data_quality| data_quality.s3_tables_export.as_deref())
        {
            // "Data quality results are exported as they are produced, so this export has no
            // ENABLING state" (`DataQualityExportResult$S3TablesExportState`): there is
            // nothing to set up, so the status the clock owes it is settled at once.
            self.data_quality.apply(requested, now, true);
        }
        if let Some(configuration) = input.s3_tables_configuration.as_ref() {
            self.encryption_configuration = configuration.encryption_configuration.clone();
        }
        self.client_token = input.client_token.clone();
        self.updated_at = now;
    }

    /// Whether any of this configuration's exports asks for the catalog to be exported, which
    /// is what the table bucket the exports write into has to exist for.
    pub fn exports_anything(&self) -> bool {
        self.assets.exports() || self.lineage.exports() || self.data_quality.exports()
    }

    /// Whether this record was left by a write carrying `client_token`, which is what makes
    /// a request carrying that token a RETRY of it rather than a new change.
    pub fn was_written_with(&self, client_token: &str) -> bool {
        self.client_token.as_deref() == Some(client_token)
    }

    /// This configuration as the WRITE of it reports it: the three settings now stored and
    /// the S3 Tables configuration they are stored under — the members the put's own response
    /// binds, which carry no state and no instant.
    pub fn to_put_output(&self) -> crate::ops::types::PutDataCatalogExportConfigurationOutput {
        crate::ops::types::PutDataCatalogExportConfigurationOutput {
            s3_tables_configuration: Some(crate::ops::types::S3TablesConfiguration {
                encryption_configuration: self.encryption_configuration.clone(),
            }),
            assets: Some(crate::ops::types::AssetsExport {
                s3_tables_export: Some(self.assets.setting.clone()),
            }),
            lineage: Some(crate::ops::types::LineageExport {
                s3_tables_export: Some(self.lineage.setting.clone()),
            }),
            data_quality: Some(crate::ops::types::DataQualityExport {
                s3_tables_export: Some(self.data_quality.setting.clone()),
            }),
        }
    }

    /// This configuration as `GetDataCatalogExportConfiguration` reports it at `at`.
    ///
    /// `s3_table_bucket_arn` — "The ARN of the S3 table bucket that holds the exported
    /// catalog metadata" — is the bucket S3 TABLES holds for this account
    /// ([`export_table_bucket_arn`]), so the read names a bucket only while the service that
    /// owns it answers for one, and `None` where it holds none.
    ///
    /// Each export family is reported TWICE from the one record: as the nested structure the
    /// model declares, and as the flat setting and status member the service answers beside
    /// it ([`crate::ops::types::GetDataCatalogExportConfigurationOutput`]). Both come from the
    /// same stored setting and the same derived status, so they cannot disagree.
    pub fn to_output(
        &self,
        at: SystemTime,
        s3_table_bucket_arn: Option<String>,
    ) -> crate::ops::types::GetDataCatalogExportConfigurationOutput {
        crate::ops::types::GetDataCatalogExportConfigurationOutput {
            created_at: Some(to_date_time(self.created_at)),
            updated_at: Some(to_date_time(self.updated_at)),
            s3_tables_configuration: Some(crate::ops::types::S3TablesConfigurationResult {
                table_bucket_arn: s3_table_bucket_arn,
                encryption_configuration: self.encryption_configuration.clone(),
            }),
            assets: Some(crate::ops::types::AssetsExportResult {
                s3_tables_export: Some(self.assets.setting.clone()),
                s3_tables_export_state: Some(crate::ops::types::S3TablesExportState {
                    status: Some(self.assets.status(at).to_string()),
                }),
            }),
            lineage: Some(crate::ops::types::LineageExportResult {
                s3_tables_export: Some(self.lineage.setting.clone()),
                s3_tables_export_state: Some(crate::ops::types::S3TablesExportState {
                    status: Some(self.lineage.status(at).to_string()),
                }),
            }),
            data_quality: Some(crate::ops::types::DataQualityExportResult {
                s3_tables_export: Some(self.data_quality.setting.clone()),
                s3_tables_export_state: Some(crate::ops::types::S3TablesExportState {
                    status: Some(self.data_quality.status(at).to_string()),
                }),
            }),
            export_setting: self.assets.setting.clone(),
            status: self.assets.status(at).to_string(),
            lineage_export_setting: self.lineage.setting.clone(),
            lineage_export_status: self.lineage.status(at).to_string(),
            data_quality_export_setting: self.data_quality.setting.clone(),
            data_quality_export_status: self.data_quality.status(at).to_string(),
        }
    }
}

/// The export configuration a catalog NOTHING has configured reports.
///
/// Every account HAS a Data Catalog ([`account_data_catalog`]), so a read of its export
/// configuration reports the configuration that catalog is in rather than missing an entity:
/// nothing has asked for any of its three exports, so each is off
/// ([`EXPORT_SETTING_DISABLED`]) and settled there ([`EXPORT_STATUS_DISABLED`]) — the same way
/// a catalog no write has configured reports each of its encryption settings' defaults
/// ([`ComAmazonawsGlueAwsglueState::data_catalog_encryption_settings`]).
///
/// It carries NO instants: `CreatedAt` and `UpdatedAt` are the instants of the writes to the
/// configuration, and there has been no write to timestamp — exactly as the account's own
/// Data Catalog carries no create instant because no create wrote it. Nor an encryption
/// configuration, since nothing is being exported to encrypt; the table bucket is reported
/// where S3 Tables holds one, because whether it exists is that service's answer and not this
/// configuration's.
pub fn unconfigured_data_catalog_export(
    s3_table_bucket_arn: Option<String>,
) -> crate::ops::types::GetDataCatalogExportConfigurationOutput {
    let setting = Some(EXPORT_SETTING_DISABLED.to_string());
    let state = Some(crate::ops::types::S3TablesExportState {
        status: Some(EXPORT_STATUS_DISABLED.to_string()),
    });
    crate::ops::types::GetDataCatalogExportConfigurationOutput {
        created_at: None,
        updated_at: None,
        s3_tables_configuration: Some(crate::ops::types::S3TablesConfigurationResult {
            table_bucket_arn: s3_table_bucket_arn,
            encryption_configuration: None,
        }),
        assets: Some(crate::ops::types::AssetsExportResult {
            s3_tables_export: setting.clone(),
            s3_tables_export_state: state.clone(),
        }),
        lineage: Some(crate::ops::types::LineageExportResult {
            s3_tables_export: setting.clone(),
            s3_tables_export_state: state.clone(),
        }),
        data_quality: Some(crate::ops::types::DataQualityExportResult {
            s3_tables_export: setting,
            s3_tables_export_state: state,
        }),
        // The flat setting and status of every family, reported here as they are reported
        // for a configured catalog: off, and settled there, because nothing has asked for
        // any of these exports.
        export_setting: EXPORT_SETTING_DISABLED.to_string(),
        status: EXPORT_STATUS_DISABLED.to_string(),
        lineage_export_setting: EXPORT_SETTING_DISABLED.to_string(),
        lineage_export_status: EXPORT_STATUS_DISABLED.to_string(),
        data_quality_export_setting: EXPORT_SETTING_DISABLED.to_string(),
        data_quality_export_status: EXPORT_STATUS_DISABLED.to_string(),
    }
}

/// The S3 TABLES store the account's table buckets live in.
///
/// It is the S3 Tables service's OWN state struct, reached through the SAME shared engine
/// this service's store lives in — exactly as the account's Identity Center instances are
/// ([`IdentityCenterState`]) — so the bucket the catalog export writes into is the very
/// bucket `ListTableBuckets` reports and `GetTableBucketEncryption` answers for, and not a
/// second copy of it kept here.
pub type S3TablesState =
    ::service_com_amazonaws_s3tables_s3tablebuckets::state::ComAmazonawsS3tablesS3tablebucketsState;

/// The name of the table bucket the Data Catalog exports its metadata into.
///
/// The SERVICE's own name for that bucket, not a value from any request: neither operation
/// that addresses the export configuration carries a bucket, so the export has one bucket per
/// account and Region and this is what it is called — the name the refusal of an export
/// configuration that disagrees with the bucket already there states
/// ([`messages::export_table_bucket_encryption_conflict`]).
pub const EXPORT_TABLE_BUCKET_NAME: &str = "aws-catalog";

/// The ARN of the table bucket the catalog export writes into IN `region`, as S3 Tables holds
/// it, or `None` when that service holds no such bucket for this account — including an
/// emulator with no S3 Tables mounted to ask.
///
/// A READ of the owning service's store: the bucket is an S3 Tables resource, so whether one
/// exists is answered by the service that owns it rather than claimed here.
pub fn export_table_bucket_arn<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
) -> Option<String> {
    use ::service_com_amazonaws_s3tables_s3tablebuckets::state as s3tables;

    let arn = s3tables::table_bucket_arn(region, EXPORT_TABLE_BUCKET_NAME);
    let state = s3tables::service_state(engine)?;
    let held = state.lock().table_buckets.contains_key(&arn);
    held.then_some(arn)
}

/// The encryption the table bucket of [`EXPORT_TABLE_BUCKET_NAME`] in `region` is protected
/// by, as its own service reports it — the configuration set on it, else that service's
/// default for a bucket nothing configured — or `None` when there is no such bucket.
///
/// The pair is `(SseAlgorithm, KmsKeyArn)`, in the spelling both services put those values on
/// the wire in (`AES256` / `aws:kms`), which is what makes the comparison with a request's
/// `ExportEncryptionConfiguration` a comparison of like with like.
pub fn export_table_bucket_encryption<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
) -> Option<(String, Option<String>)> {
    use ::service_com_amazonaws_s3tables_s3tablebuckets::state as s3tables;

    let arn = s3tables::table_bucket_arn(region, EXPORT_TABLE_BUCKET_NAME);
    let state = s3tables::service_state(engine)?;
    let store = state.lock();
    let bucket = store.table_buckets.get(&arn)?;
    let encryption = s3tables::effective_bucket_encryption(bucket.encryption.as_ref());
    Some((
        encryption.sse_algorithm.as_wire().to_string(),
        encryption.kms_key_arn.clone(),
    ))
}

/// Whether `requested` asks for an encryption the bucket already there does not use.
///
/// Only the members the request NAMES are compared: a write that names an algorithm or a key
/// is asking for that one, while a member it leaves unset asks for nothing — "If not
/// specified, the default encryption settings are used" — and so disagrees with nothing the
/// bucket holds.
pub fn export_encryption_differs(
    requested: &ExportEncryptionConfiguration,
    bucket_sse_algorithm: &str,
    bucket_kms_key_arn: Option<&str>,
) -> bool {
    let algorithm_differs = requested
        .sse_algorithm
        .as_deref()
        .is_some_and(|algorithm| algorithm != bucket_sse_algorithm);
    let key_differs = requested
        .kms_key_arn
        .as_deref()
        .is_some_and(|key| Some(key) != bucket_kms_key_arn);
    algorithm_differs || key_differs
}

/// Create the table bucket the catalog export writes into, in `region` and under
/// `encryption_configuration`, unless S3 Tables already holds it; answer its ARN, or `None`
/// when that service cannot take the bucket — an emulator with no S3 Tables mounted, or an
/// account already at that service's own bucket ceiling.
///
/// The bucket is created in the SERVICE THAT OWNS IT, so the ARN this answers is one
/// `GetTableBucket` resolves and `ListTableBuckets` reports. It is created as a bucket Amazon
/// Web Services made on the account's behalf
/// (`TableBucketType::Aws`), because no caller asked for it: enabling the catalog export is
/// what brings it into existence. An existing bucket is LEFT as it is — its encryption is the
/// bucket's own and is not re-set by an export configuration, which is what makes a write
/// naming a different one a conflict ([`export_encryption_differs`]).
pub fn create_export_table_bucket<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    encryption_configuration: Option<&ExportEncryptionConfiguration>,
) -> Option<String> {
    use ::service_com_amazonaws_s3tables_s3tablebuckets::state as s3tables;

    let arn = s3tables::table_bucket_arn(region, EXPORT_TABLE_BUCKET_NAME);
    let state = s3tables::service_state(engine)?;
    let mut store = state.lock();
    if store.table_buckets.contains_key(&arn) {
        return Some(arn);
    }
    if store.is_at_bucket_quota() {
        return None;
    }
    let encryption = encryption_configuration
        .and_then(|configuration| configuration.sse_algorithm.as_deref())
        .and_then(s3tables::SseAlgorithm::from_wire)
        .map(|sse_algorithm| s3tables::BucketEncryption {
            sse_algorithm,
            kms_key_arn: encryption_configuration
                .and_then(|configuration| configuration.kms_key_arn.clone()),
        });
    let bucket_id = store.mint_bucket_id();
    let now = SystemTime::now();
    store.table_buckets.insert(
        arn.clone(),
        s3tables::TableBucket {
            name: EXPORT_TABLE_BUCKET_NAME.to_string(),
            arn: arn.clone(),
            region: region.to_string(),
            owner_account_id: ::engine::emulator_account_id().to_string(),
            bucket_id,
            bucket_type: s3tables::TableBucketType::Aws,
            created_at: now,
            encryption,
            // The export asks for no storage class, no metrics, no replication, no policy,
            // no maintenance configuration and no tags, so the bucket carries none of them:
            // each is reported from what a caller of that service asked for, and this
            // bucket's caller asked for nothing but its encryption.
            storage_class: None,
            metrics: None,
            replication: None,
            policy: None,
            maintenance: BTreeMap::new(),
            // Nor any maintenance schedule of its own: every task has been
            // eligible to run on the bucket since it was created, under its
            // default status.
            maintenance_schedules: BTreeMap::new(),
            tags: BTreeMap::new(),
            // A bucket S3 Tables has just taken holds no namespaces: what a namespace or a
            // table in it is created by is that service's own writes.
            namespaces: BTreeMap::new(),
            // Nor does it deliver any server access logs: a put on that service's own
            // logging surface is what turns them on.
            logging: None,
        },
    );
    Some(arn)
}

