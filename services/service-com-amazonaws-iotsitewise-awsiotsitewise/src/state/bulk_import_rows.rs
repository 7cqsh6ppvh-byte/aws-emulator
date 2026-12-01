// SPDX-License-Identifier: CC0-1.0

//! The ROWS a bulk import brings in: what the `csv` files of an accepted job
//! really ingest into the time series they name.
//!
//! A bulk import names "the files in the specified Amazon S3 bucket that contain
//! your data", and a `csv` file's `columnNames` say what each field of a row is
//! (`smithy_query(query="shape", shape="Csv,ColumnName")`). Each row therefore
//! describes ONE sample of ONE data stream: which stream (its alias, or the
//! `(assetId, propertyId)` pair of the asset property that owns it), the data
//! type of the value, the instant it was taken at, the value itself and
//! optionally its quality.
//!
//! The bytes come from the object each file names, read from the emulator's OWN
//! Amazon S3 through the one shared object read every service makes that hop with
//! ([`::service_common::s3_object_read::read_object`]), so a file no object store
//! serves brings in nothing and NO sample is invented. The rows are parsed by the
//! maintained CSV reader this crate depends on rather than by a split written
//! here, so quoting and embedded separators are read as the format defines them.
//!
//! A row the import could not land — one whose fields do not describe a sample,
//! or one naming a stream this account does not hold — is a FAILED row, which is
//! what takes an otherwise complete job to `COMPLETED_WITH_FAILURES`
//! ([`BulkImportJobRecord::status`]).

use super::*;

// The two shapes a bulk import's files are described by, and the `Quality` value
// set a row's quality has to be one of: `crate::state` imports the shapes its own
// records hold, and these are this module's own.
use crate::ops::types::{Csv, QUALITY_VALUES};

/// The `ColumnName` values a row is described by. Source:
/// `smithy_query(query="shape", shape="ColumnName")` — ALIAS, ASSET_ID,
/// PROPERTY_ID, DATA_TYPE, TIMESTAMP_SECONDS, TIMESTAMP_NANO_OFFSET, QUALITY,
/// VALUE — grouped here by the part of a sample each names.
///
/// The IDENTIFIER says which stream the row belongs to, and a stream is named the
/// two ways every data-plane operation of this service names one: by its alias,
/// or by the `(assetId, propertyId)` pair of the property it is associated with.
/// `TIMESTAMP_NANO_OFFSET` and `QUALITY` REFINE a sample the other columns
/// already describe — an offset within the second, and the quality a value
/// carries — so neither is part of what makes a row usable.
pub const COLUMN_ALIAS: &str = "ALIAS";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_ASSET_ID: &str = "ASSET_ID";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_PROPERTY_ID: &str = "PROPERTY_ID";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_DATA_TYPE: &str = "DATA_TYPE";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_TIMESTAMP_SECONDS: &str = "TIMESTAMP_SECONDS";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_TIMESTAMP_NANO_OFFSET: &str = "TIMESTAMP_NANO_OFFSET";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_QUALITY: &str = "QUALITY";
/// See [`COLUMN_ALIAS`].
pub const COLUMN_VALUE: &str = "VALUE";

/// How many `csv` files ONE import reads.
///
/// A memory bound, not an AWS quota: every file read is buffered in this process
/// while its rows are parsed, so without a cap one request could grow the
/// emulator without limit. Together with [`MAX_IMPORT_FILE_BYTES`] and
/// [`MAX_IMPORTED_ROWS`] it bounds what ONE import can bring in at all.
pub const MAX_IMPORTED_ROW_FILES: usize = 8;

/// How many bytes of ONE `csv` file an import reads. The read is RANGED to it, so
/// a larger object is reported as unreadable rather than buffered whole.
pub const MAX_IMPORT_FILE_BYTES: usize = 1024 * 1024;

/// How many rows ONE import brings in, across every file it names.
pub const MAX_IMPORTED_ROWS: usize = 20_000;

/// What one import's rows did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportedRows {
    /// How many rows landed as a sample of a stream this account holds.
    pub stored: usize,
    /// How many rows could not: their fields describe no sample, or the stream
    /// they name is not one this account holds.
    pub failed: usize,
}

/// One `csv` file an import read: the column list that says what its fields are,
/// and the text the object carried.
#[derive(Debug, Clone)]
pub struct ImportFile {
    /// The `columnNames` in force for this file, in the order the fields of a row
    /// follow.
    pub columns: Vec<String>,
    /// The object's bytes, as the text the rows are read out of.
    pub text: String,
}

/// Whether `csv`'s column list describes a usable row: an identifier for the
/// stream (an alias, or both halves of the asset-property pair), the data type of
/// the value, the timestamp it was taken at, and the value itself.
#[must_use]
pub fn csv_describes_a_row(csv: &Csv) -> bool {
    let names = |column: &str| csv.column_names.iter().any(|named| named == column);
    let identifier = names(COLUMN_ALIAS) || (names(COLUMN_ASSET_ID) && names(COLUMN_PROPERTY_ID));
    identifier
        && names(COLUMN_DATA_TYPE)
        && names(COLUMN_TIMESTAMP_SECONDS)
        && names(COLUMN_VALUE)
}

/// The `csv` column list in force for `file`: the one the FILE states, or the one
/// the JOB states for every file that states none of its own ("contains the
/// configuration information of a job, such as the file format used to save data
/// in Amazon S3").
#[must_use]
pub fn csv_format_of<'a>(file: &'a File, job_format: Option<&'a FileFormat>) -> Option<&'a Csv> {
    match &file.file_format {
        Some(format) => format.csv.as_ref(),
        None => job_format.and_then(|format| format.csv.as_ref()),
    }
}

/// The `csv` files of `files` the object store really served, in the order the
/// request listed them.
///
/// A file contributes nothing — and is passed over rather than refused, exactly
/// as one naming a stream this store does not hold is — when it states no `csv`
/// format, the object store serves no such object or serves one past
/// [`MAX_IMPORT_FILE_BYTES`], or the bytes are not text. Nothing is ingested for
/// a file that was not really read.
pub async fn read_import_files(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    files: &[File],
    job_format: Option<&FileFormat>,
) -> Vec<ImportFile> {
    let mut read = Vec::new();
    for file in files.iter().take(MAX_IMPORTED_ROW_FILES) {
        let Some(csv) = csv_format_of(file, job_format) else {
            continue;
        };
        // The ONE read of an object a service was pointed at: the AWS SDK over
        // this emulator's in-process transport, ranged to the ceiling above.
        // Every answer other than the bytes themselves establishes no data, so
        // the file brings in none.
        let ::service_common::s3_object_read::ObjectRead::Served(data) =
            ::service_common::s3_object_read::read_object(
                ctx.callback(),
                region,
                &file.bucket,
                &file.key,
                file.version_id.as_deref(),
                MAX_IMPORT_FILE_BYTES,
            )
            .await
        else {
            continue;
        };
        let Ok(text) = String::from_utf8(data) else {
            continue;
        };
        read.push(ImportFile {
            columns: csv.column_names.clone(),
            text,
        });
    }
    read
}

/// One row's fields, addressed by the column each of them is under.
struct Fields<'a> {
    columns: &'a [String],
    fields: &'a ::csv::StringRecord,
}

impl Fields<'_> {
    /// The field the column `column` names, or `None` when the row carries none
    /// under it or carries it empty — an empty field states no value, which is
    /// how a row leaves an optional column unsaid.
    fn field(&self, column: &str) -> Option<&str> {
        let at = self.columns.iter().position(|named| named == column)?;
        self.fields.get(at).map(str::trim).filter(|field| !field.is_empty())
    }

    /// The row these fields describe, or `None` when they describe none.
    fn row(&self) -> Option<ImportRow> {
        let data_type = self.field(COLUMN_DATA_TYPE)?;
        let value = typed_variant(data_type, self.field(COLUMN_VALUE)?)?;
        let timestamp = TimeInNanos {
            time_in_seconds: self.field(COLUMN_TIMESTAMP_SECONDS)?.parse().ok()?,
            offset_in_nanos: match self.field(COLUMN_TIMESTAMP_NANO_OFFSET) {
                Some(offset) => Some(offset.parse().ok()?),
                None => None,
            },
        };
        // A row naming no quality carries the one a reading written without one
        // carries ([`DEFAULT_QUALITY`]); a row naming one outside the modelled
        // `Quality` set describes no sample at all.
        let quality = match self.field(COLUMN_QUALITY) {
            Some(quality) if QUALITY_VALUES.contains(&quality) => quality.to_string(),
            Some(_) => return None,
            None => DEFAULT_QUALITY.to_string(),
        };
        // The two identifier forms are alternatives, and a row that names neither
        // says which stream it belongs to in no way at all.
        let alias = self.field(COLUMN_ALIAS).map(str::to_string);
        let pair = self
            .field(COLUMN_ASSET_ID)
            .zip(self.field(COLUMN_PROPERTY_ID))
            .map(|(asset, property)| (asset.to_string(), property.to_string()));
        if alias.is_none() && pair.is_none() {
            return None;
        }
        Some(ImportRow {
            alias,
            pair,
            data_type: data_type.to_string(),
            sample: AssetPropertyValue {
                value,
                timestamp,
                quality: Some(quality),
            },
        })
    }
}

/// One row of an imported file, as its fields describe it: which stream it names
/// and the sample it carries.
#[derive(Debug, Clone)]
pub struct ImportRow {
    /// The alias the row names, when it names one.
    pub alias: Option<String>,
    /// The `(assetId, propertyId)` pair it names, when it names that instead.
    pub pair: Option<(String, String)>,
    /// The `PropertyDataType` the row stated, which a stream the row CREATES
    /// carries.
    pub data_type: String,
    /// The sample itself, ready for the one write path a time series has.
    pub sample: AssetPropertyValue,
}

/// The rows the files of `read` hold: the ones whose fields describe a sample,
/// and HOW MANY did not.
///
/// Parsed away from the store — nothing here looks anything up — so the state
/// lock is held only for the writes the rows make
/// ([`ComAmazonawsIotsitewiseAwsiotsitewiseState::ingest_import_rows`]) and not
/// for the reading of a caller's files. Bounded at [`MAX_IMPORTED_ROWS`] rows
/// across every file, so one import cannot grow this process further than the
/// files it was allowed to read.
#[must_use]
pub fn import_rows(read: &[ImportFile]) -> (Vec<ImportRow>, usize) {
    let mut rows = Vec::new();
    let mut malformed = 0usize;
    for file in read {
        let mut reader = ::csv::ReaderBuilder::new()
            // The column list is the job's, so the file itself carries no header
            // line, and a row short of a column is read as the row it is rather
            // than failing the whole file.
            .has_headers(false)
            .flexible(true)
            .from_reader(file.text.as_bytes());
        for record in reader.records() {
            if rows.len() + malformed >= MAX_IMPORTED_ROWS {
                return (rows, malformed);
            }
            let Ok(fields) = record else {
                malformed += 1;
                continue;
            };
            // A line holding nothing at all is no row: a trailing newline ends the
            // last row rather than starting an empty one.
            if fields.iter().all(|field| field.trim().is_empty()) {
                continue;
            }
            let fields = Fields {
                columns: &file.columns,
                fields: &fields,
            };
            match fields.row() {
                Some(row) => rows.push(row),
                None => malformed += 1,
            }
        }
    }
    (rows, malformed)
}

impl ComAmazonawsIotsitewiseAwsiotsitewiseState {
    /// Land `rows` in the streams they name, as of `now`, answering how many
    /// landed and how many could not.
    ///
    /// Every row goes through the ONE write path a time series of this store has
    /// ([`Self::record_stream_value`]), so an imported sample is stored on exactly
    /// the terms an ingested one is — the quality-aware single-value-per-timestamp
    /// rule and the [`MAX_SAMPLES_PER_SERIES`] bound — and is read back by every
    /// data-plane read of the stream. The stream itself is resolved by the shared
    /// resolvers, so a row names one the way every other operation of this service
    /// names one.
    ///
    /// An ALIAS no stream answers to yet is created exactly as an alias-addressed
    /// ingest creates one ([`Self::create_disassociated_time_series`]), carrying
    /// the data type of the row that created it — so a row and a
    /// `BatchPutAssetPropertyValue` entry naming the same new alias leave the same
    /// stream behind. It is created on the same terms, too: while the account's
    /// configuration does not accept data streams no asset property owns, and past
    /// the bound on how many of them this store holds, nothing is created and the
    /// row is a FAILED row. A row naming an `(assetId, propertyId)` pair this
    /// account holds no property for creates nothing either — there is no property
    /// for a stream to belong to — so it is a failed row as well.
    pub fn ingest_import_rows(&mut self, rows: &[ImportRow], now: SystemTime) -> ImportedRows {
        // The account-wide rule over data streams no asset property is associated
        // with, read through the same helper every other write of this service
        // reads it through: "DISABLED – IoT SiteWise doesn't accept time series
        // (data streams) that aren't associated with asset properties".
        let disassociated_disabled = self
            .storage_configuration(now)
            .selection
            .disassociated_data_storage
            .as_deref()
            == Some(STORAGE_STATE_DISABLED);
        let mut outcome = ImportedRows::default();
        for row in rows {
            let stream = match (row.alias.as_deref(), row.pair.as_ref()) {
                (Some(alias), _) => self.imported_alias_series(
                    alias,
                    &row.data_type,
                    disassociated_disabled,
                    now,
                ),
                (None, Some((asset_label, property_label))) => self
                    .resolve_asset_id(asset_label)
                    .and_then(|asset_id| {
                        let property = self.resolve_asset_property(&asset_id, property_label)?;
                        Some(SeriesKey::Property(asset_id, property.id))
                    }),
                // `import_rows` keeps no row that names neither form.
                (None, None) => None,
            };
            match stream.filter(|stream| self.record_stream_value(stream, row.sample.clone())) {
                Some(_) => outcome.stored += 1,
                None => outcome.failed += 1,
            }
        }
        outcome
    }

    /// The stream an imported row's `alias` names, CREATING the disassociated one
    /// it stands for when no stream answers to it yet.
    ///
    /// `None` — so the row is a failed one — when the account's configuration does
    /// not accept a data stream no asset property owns, when this store already
    /// holds as many of them as it may ([`MAX_DISASSOCIATED_TIME_SERIES`]), or
    /// when the row's data type is none a stream can carry.
    fn imported_alias_series(
        &mut self,
        alias: &str,
        data_type: &str,
        disassociated_disabled: bool,
        now: SystemTime,
    ) -> Option<SeriesKey> {
        if let Some(stream) = self.resolve_alias_series(alias) {
            // A stream an asset property owns is unaffected by the account's rule
            // over the ones none does, exactly as an ingest addressed by that
            // property's alias is.
            if disassociated_disabled && matches!(stream, SeriesKey::Disassociated(_)) {
                return None;
            }
            return Some(stream);
        }
        if disassociated_disabled
            || self.disassociated_time_series.len() >= MAX_DISASSOCIATED_TIME_SERIES
        {
            return None;
        }
        self.create_disassociated_time_series(alias, data_type, now)
            .then(|| SeriesKey::Disassociated(alias.to_string()))
    }
}
