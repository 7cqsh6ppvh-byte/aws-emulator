// SPDX-License-Identifier: CC0-1.0

//! What a domain export RUNS: the objects it writes into the bucket its start named.
//!
//! `StartDomainExport` "initiates the export of a SimpleDB domain to an S3 bucket"
//! (`smithy_query(query="operation",operation="StartDomainExport")`), so the export IS the
//! write: the items the exported domain holds are serialized into data objects inside this
//! one export's key space under the `s3KeyPrefix` the request named
//! ([`super::StoredExport::export_key_prefix`]), beside a manifest file enumerating those
//! data objects and a manifest summary describing the export. A client LISTS the prefix it
//! asked for to find them, because they are objects this emulator's own Amazon S3 holds —
//! written through the in-process transport every emulated service reaches another over
//! ([`::service_common::s3_client`]), which opens no socket and reaches nothing outside
//! this process. The value `GetExport` publishes for `exportManifest` is a different
//! rendering of the summary's name and addresses none of these objects
//! ([`super::StoredExport::reported_manifest_key`]), which is why the listing is the way
//! in.
//!
//! The run is performed by the start itself, with the serialized items read off the domain
//! while the store is locked and the write made after the guard is dropped. What the run
//! leaves behind is a fact about the object store, so the status the clock then owes the
//! export is read off it: an export whose data was written reaches `SUCCEEDED`, and one the
//! object store refused reaches `FAILED` carrying that refusal
//! ([`super::StoredExport::settle`]).
//!
//! # The serialized form
//!
//! The repo carries no model for the export's file format, so the form here is the API's
//! OWN vocabulary and nothing invented beside it: one document carrying the exported items,
//! each naming the item and carrying one entry per attribute NAME with the values stored
//! under it — an attribute is multi-valued, so a name holds a set of values
//! ([`super::simpledb_domains`]). Beside it the export writes the two manifests of the
//! layout: the summary describing the export as a whole, and the manifest naming the data
//! objects it wrote.
//!
//! # The artifact set
//!
//! What ONE export leaves in the bucket is the whole set [`export_objects`] composes — the
//! marker that says its run began, its data files under their own names inside the data
//! segment, the two manifests, and one checksum object per manifest — and nothing else. The
//! set matters beyond the reading of it: a client that removes an export's artifacts removes
//! exactly the keys of this layout, and an object an export writes at a name outside it
//! survives that cleanup, so the bucket it was exported into can never be deleted ("All
//! objects … in the bucket must be deleted before the bucket itself can be deleted",
//! Amazon S3's `DeleteBucket`).

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
use smithy_server_runtime::OperationContext;

use super::simpledb_domains::{Domain, ItemAttributes};
use super::StoredExport;

/// The media type the export's JSON documents are stored under — its data files and its
/// two manifests.
const JSON_MEDIA_TYPE: &str = "application/json";

/// The media type the export's NON-document artifacts are stored under: the marker object
/// that carries no body at all, and the checksum objects, which carry one line of text.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// The name of the marker object an export writes at the head of its own key space, BESIDE
/// the data segment, when its run begins.
///
/// It carries no body: what it says is that this export's run started writing into this key
/// space, which is what lets a client (and the cleanup that removes an export's artifacts)
/// find an export's space even before a manifest is in it.
const STARTED_MARKER_FILE: &str = "_started";

/// The fixed stem of every data file an export writes, inside the DATA key space of the
/// export ([`StoredExport::export_data_key_prefix`]) — the segment that separates what the
/// export carries from the manifests that describe it.
///
/// The name is completed by [`data_file_name`]: the stem, this file's own number among the
/// export's data files and the total number of them.
const DATA_FILE_STEM: &str = "dataFile";

/// The extension every JSON document of the layout carries, data files included.
const JSON_EXTENSION: &str = "json";

/// The extension of the CHECKSUM object that accompanies each of the export's manifests
/// ([`checksum_key`]), naming the digest its single line carries.
const CHECKSUM_EXTENSION: &str = "md5";

/// The version the manifest states for the form its data file is written in: the version
/// of the Amazon SimpleDB API whose items that file carries.
const EXPORT_FORMAT_VERSION: &str = crate::service::sdb_query_api::API_VERSION;

/// The `ServerSideEncryption` an `s3SseAlgorithm` of `KMS` asks Amazon S3 for, as S3's own
/// member spells it (the modelled values are `AES256` and `KMS`; S3's are `AES256` and
/// `aws:kms`).
const S3_SSE_KMS: &str = "aws:kms";

/// The modelled `s3SseAlgorithm` value that names AWS KMS.
const SSE_ALGORITHM_KMS: &str = "KMS";

/// One object an export writes: the key it is written to, the document it carries and the
/// media type it is stored under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportObject {
    pub key: String,
    pub body: String,
    /// What the object IS, as Amazon S3 stores and serves it: a JSON document, or the one
    /// line of text a checksum carries (and the empty marker).
    pub media_type: &'static str,
}

/// Why an export could not write its data: the Amazon S3 answer the write was refused
/// with, as the export's own `failureCode` and `failureMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFailure {
    pub code: String,
    pub message: String,
}

impl ExportFailure {
    /// The failure for a bucket the object store answered that it does not hold.
    fn no_such_bucket(bucket: &str) -> Self {
        Self {
            code: "NoSuchBucket".to_string(),
            message: format!(
                "The export could not be written: the specified bucket {bucket} does not \
                 exist."
            ),
        }
    }

    /// The failure for a write the object store REFUSED, or `None` when the refusal was
    /// not an answer about the write at all.
    ///
    /// Which is which is the one reading of an object store's answer this tree has
    /// ([`::service_common::s3_object_read::answered_refusal`]): the store saying it holds
    /// no such bucket, and the store saying the write is not permitted, are each a fact
    /// about the address the export was pointed at, so the export failed on it. Anything
    /// else — including a failure carrying no code, which is an emulator assembled with no
    /// Amazon S3 to write into — establishes nothing about that address, so no failure is
    /// recorded against the caller's export and the gap is warned about instead.
    fn refusing<E: ProvideErrorMetadata + ::std::fmt::Debug>(
        error: &E,
        bucket: &str,
        key: &str,
    ) -> Option<Self> {
        use ::service_common::s3_object_read::ObjectRead;

        let message = |answer: &str| format!("The export could not be written: {answer}");
        match ::service_common::s3_object_read::answered_refusal(error) {
            ObjectRead::Absent => Some(Self::no_such_bucket(bucket)),
            ObjectRead::Denied => Some(Self {
                code: "AccessDenied".to_string(),
                message: message(&format!(
                    "access to the object {key} of bucket {bucket} is denied."
                )),
            }),
            ObjectRead::Served(_) | ObjectRead::Unreadable | ObjectRead::Unanswered => {
                ::tracing::warn!(
                    bucket = %bucket,
                    key = %key,
                    error = ?error,
                    "this emulator's Amazon S3 answered an export's write with nothing \
                     about the address it named, so no object was written"
                );
                None
            }
        }
    }
}

/// Where one export writes, as its own record states it: the bucket, the account that must
/// own it, and the server-side encryption its objects are stored under.
#[derive(Debug, Clone)]
pub struct ExportDestination {
    bucket: String,
    bucket_owner: Option<String>,
    sse_algorithm: Option<String>,
    sse_kms_key_id: Option<String>,
}

impl ExportDestination {
    /// The destination `export` was started for.
    pub fn of(export: &StoredExport) -> Self {
        Self {
            bucket: export.s3_bucket.clone(),
            bucket_owner: export.s3_bucket_owner.clone(),
            sse_algorithm: export.s3_sse_algorithm.clone(),
            sse_kms_key_id: export.s3_sse_kms_key_id.clone(),
        }
    }
}

/// The objects the export `export` writes for `domain` — the WHOLE artifact set of the
/// layout, which is what a client that removes an export's artifacts has to remove:
///
/// * the marker object [`STARTED_MARKER_FILE`], at the head of the export's own key space;
/// * one data file per data object, inside the DATA segment of that space, each named by
///   [`data_file_name`];
/// * the manifest file enumerating those data objects, and the manifest summary describing
///   the export, beside that segment;
/// * for each of those two manifests, the checksum object [`checksum_key`] names, carrying
///   the digest of the manifest's own bytes.
///
/// Every key sits inside the export's own written key space
/// ([`StoredExport::export_key_prefix`]), which carries the export's own id, so two
/// exports of one domain into one prefix never overwrite each other. The DATA objects are
/// keyed one segment deeper ([`StoredExport::export_data_key_prefix`]) while everything that
/// DESCRIBES the export sits beside that segment, so a client that lists the prefix it asked
/// for selects the export's items by that segment and reads everything outside it as
/// metadata. The summary carries the exported domain and the total of items this export
/// really carried, and the manifest file names each data object under `dataFileS3Key` — as
/// written, so a client that parses the manifest and a client that lists the prefix agree.
pub fn export_objects(export: &StoredExport, domain: &Domain) -> Vec<ExportObject> {
    let items: Vec<::serde_json::Value> = domain
        .items()
        .map(|(name, attributes)| item_document(name, attributes))
        .collect();
    let item_count = items.len();
    // ONE document carrying the exported items in order, so a reader parses the data file
    // whole and walks the items it holds; a domain holding none is an empty list rather
    // than no file, because the export of an empty domain is still an export that ran.
    let bodies: Vec<String> = vec![::serde_json::Value::Array(items).to_string()];
    let written = bodies.len();
    let data: Vec<ExportObject> = bodies
        .into_iter()
        .enumerate()
        .map(|(index, body)| ExportObject {
            key: format!(
                "{prefix}{file}",
                prefix = export.export_data_key_prefix(),
                file = data_file_name(index + 1, written),
            ),
            body,
            media_type: JSON_MEDIA_TYPE,
        })
        .collect();
    // One entry per data object this export wrote, each naming the object's own key and
    // how many items travel in it — the list a reader parses whole and walks, however many
    // data objects an export writes.
    let data_files: Vec<(String, usize)> = data
        .iter()
        .map(|object| (object.key.clone(), item_count))
        .collect();
    let manifest_file = data_file_entries(&data_files);
    let summary = ::serde_json::json!({
        "version": EXPORT_FORMAT_VERSION,
        "exportArn": export.export_arn,
        "exportId": export.export_id,
        "domainName": export.domain_name,
        "s3Bucket": export.s3_bucket,
        "s3KeyPrefix": export.s3_key_prefix,
        "itemsCount": item_count,
    });
    // The marker first: it says this export's run started writing into this key space, so
    // it is there from the first object onwards rather than after the data.
    let mut objects = vec![ExportObject {
        key: format!(
            "{prefix}{STARTED_MARKER_FILE}",
            prefix = export.export_key_prefix()
        ),
        body: String::new(),
        media_type: TEXT_MEDIA_TYPE,
    }];
    objects.extend(data);
    // Each manifest is followed by the checksum object of its own bytes, so a client that
    // fetched a manifest can tell it read the document this export wrote.
    for (key, body) in [
        (export.manifest_file_key(), manifest_file),
        (export.manifest_key(), summary.to_string()),
    ] {
        let digest = checksum_of(&body);
        let checksum = checksum_key(&key);
        objects.push(ExportObject {
            key,
            body,
            media_type: JSON_MEDIA_TYPE,
        });
        objects.push(ExportObject {
            key: checksum,
            body: digest,
            media_type: TEXT_MEDIA_TYPE,
        });
    }
    objects
}

/// The name of the data file that is number `number` of the `written` data files this one
/// export wrote: the layout's fixed stem, this file's own 1-based number among them and how
/// many there are, then the document's extension — so a reader of a key alone knows which
/// of how many data files it holds.
fn data_file_name(number: usize, written: usize) -> String {
    format!("{DATA_FILE_STEM}_{number}_{written}.{JSON_EXTENSION}")
}

/// The key of the checksum object that accompanies the document at `key`: the same name
/// with the digest's own extension ([`CHECKSUM_EXTENSION`]) in place of the document's, so
/// the two sit beside each other under one name.
fn checksum_key(key: &str) -> String {
    let stem = key
        .strip_suffix(&format!(".{JSON_EXTENSION}"))
        .unwrap_or(key);
    format!("{stem}.{CHECKSUM_EXTENSION}")
}

/// The digest a checksum object of this layout carries for `body`: its MD5, lowercase
/// hexadecimal, computed by the maintained implementation of that digest rather than by
/// anything written here.
fn checksum_of(body: &str) -> String {
    use ::md5::Digest;

    ::hex::encode(::md5::Md5::digest(body.as_bytes()))
}

/// The body of an export's manifest file: one document per data object, each naming that
/// object's key under `dataFileS3Key` and the number of items it carries, carried as a
/// list so a reader walks the entries the export wrote.
fn data_file_entries(data_files: &[(String, usize)]) -> String {
    let entries: Vec<::serde_json::Value> = data_files
        .iter()
        .map(|(key, item_count)| {
            ::serde_json::json!({ "dataFileS3Key": key, "itemCount": item_count })
        })
        .collect();
    ::serde_json::Value::Array(entries).to_string()
}

/// One item of the export's data: the item's own name, and one entry per attribute NAME
/// carrying the values stored under it.
///
/// An attribute is multi-valued — one name holds a set of values
/// ([`super::simpledb_domains`]) — so the values of one name travel together under that
/// name rather than as repeated single-valued entries.
fn item_document(item_name: &str, attributes: &ItemAttributes) -> ::serde_json::Value {
    let attributes: Vec<::serde_json::Value> = attributes
        .iter()
        .map(|(name, values)| {
            ::serde_json::json!({
                "name": name,
                "values": values.iter().collect::<Vec<&String>>(),
            })
        })
        .collect();
    ::serde_json::json!({ "itemName": item_name, "attributes": attributes })
}

/// Write `objects` into `destination` through this emulator's own Amazon S3, answering the
/// failure the export carries when the store refused the write and `None` when the data is
/// in the bucket.
///
/// The bucket is RESOLVED first, with the operation Amazon S3 documents for exactly that
/// question ([`::service_common::s3_client::bucket_is_absent`]): an export pointed at a
/// bucket the store does not hold has nowhere to write, and reporting its data written
/// would leave a caller believing in objects nothing ever wrote.
///
/// Call it with NO state guard held — it awaits.
pub async fn run_export(
    ctx: &OperationContext<'_>,
    region: &str,
    destination: &ExportDestination,
    objects: &[ExportObject],
) -> Option<ExportFailure> {
    if ::service_common::s3_client::bucket_is_absent(ctx, region, &destination.bucket).await {
        return Some(ExportFailure::no_such_bucket(&destination.bucket));
    }
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    for object in objects {
        let mut write = client
            .put_object()
            .bucket(&destination.bucket)
            .key(&object.key)
            .content_type(object.media_type)
            .body(::aws_sdk_s3::primitives::ByteStream::from(
                object.body.clone().into_bytes(),
            ));
        // Every one of these is a parameter of the export's OWN record, so the objects are
        // stored under the encryption the start asked for, in the bucket the account the
        // start named owns — and a store that refuses any of that refuses the write, which
        // is the export's failure rather than a silent change of what it was asked for.
        if let Some(owner) = &destination.bucket_owner {
            write = write.expected_bucket_owner(owner);
        }
        if let Some(algorithm) = &destination.sse_algorithm {
            write = write.server_side_encryption(::aws_sdk_s3::types::ServerSideEncryption::from(
                s3_sse_algorithm(algorithm),
            ));
        }
        if let Some(key_id) = &destination.sse_kms_key_id {
            write = write.ssekms_key_id(key_id);
        }
        if let Err(error) = write.send().await {
            return ExportFailure::refusing(&error, &destination.bucket, &object.key);
        }
    }
    ::tracing::debug!(
        bucket = %destination.bucket,
        objects = objects.len(),
        "a domain export wrote its objects into the bucket it was started for"
    );
    None
}

/// The `ServerSideEncryption` Amazon S3 names for a modelled `s3SseAlgorithm` value.
fn s3_sse_algorithm(modelled: &str) -> &str {
    match modelled {
        SSE_ALGORITHM_KMS => S3_SSE_KMS,
        stated => stated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    /// A record as `StartDomainExport` stores one, for the prefix `prefix`.
    fn stored(prefix: Option<&str>) -> StoredExport {
        let now = SystemTime::now();
        StoredExport {
            export_arn: "arn:aws:sdb:us-west-2:000000000000:domain/orders/export/e-1".to_string(),
            export_id: "e-1".to_string(),
            client_token: "token".to_string(),
            domain_name: "orders".to_string(),
            export_status: super::super::STATUS_PENDING.to_string(),
            requested_at: now,
            s3_bucket: "exports-bucket".to_string(),
            s3_key_prefix: prefix.map(str::to_string),
            s3_sse_algorithm: None,
            s3_sse_kms_key_id: None,
            s3_bucket_owner: None,
            export_manifest: None,
            export_data_cutoff_time: None,
            data_snapshot_at: now,
            failure_code: None,
            failure_message: None,
            in_progress_due_at: now + Duration::from_millis(1),
            succeeded_due_at: now + Duration::from_millis(2),
        }
    }

    /// A domain holding `items`, each with its own pairs, written the way `PutAttributes`
    /// writes them.
    fn domain_holding(items: &[(&str, &[(&str, &str)])]) -> super::super::ComAmazonawsSimpledbv2Simpledbv2State {
        use super::super::simpledb_domains::AttributeWrite;

        let mut store = super::super::ComAmazonawsSimpledbv2Simpledbv2State::default();
        store.create_domain("orders");
        for (item, pairs) in items {
            let writes: Vec<AttributeWrite> = pairs
                .iter()
                .map(|(name, value)| AttributeWrite {
                    name: (*name).to_string(),
                    value: (*value).to_string(),
                    replace: false,
                })
                .collect();
            store
                .put_item_attributes("orders", item, &writes, SystemTime::now())
                .expect("the seeded write is inside every bound");
        }
        store
    }

    /// One row of the table below: the case, the `s3KeyPrefix` the export names, and the
    /// items the exported domain holds, each with its own attribute pairs.
    type ObjectsRow<'a> = (
        &'a str,
        Option<&'a str>,
        &'a [(&'a str, &'a [(&'a str, &'a str)])],
    );

    /// RULE: the objects an export writes are its data file, the manifest file naming that
    /// data file and the manifest summary, all keyed under the prefix the start named, the
    /// service-fixed segment, the export's own id and the exported domain; the DATA file is
    /// keyed one segment deeper, inside the export's data key space, while the two manifests
    /// sit beside that segment; the data file carries one record per item of the domain with
    /// that item's own attributes, and the summary counts those items. The whole artifact
    /// SET of the layout — the marker and the manifests' checksums beside these three — is
    /// asserted over the assembled emulator by
    /// `tests/all/export_artifact_set.rs`.
    #[test]
    fn the_written_objects_are_the_domains_items_and_the_manifests() {
        let rows: &[ObjectsRow<'_>] = &[
            (
                "one item with one pair, under a prefix",
                Some("exports/"),
                &[("item-widget", &[("color", "blue")])],
            ),
            (
                "two items, one of them multi-valued, under no prefix at all",
                None,
                &[
                    ("item-a", &[("colour", "blue"), ("colour", "green")]),
                    ("item-b", &[("size", "large")]),
                ],
            ),
            ("a domain holding no items", Some("nested/prefix/"), &[]),
        ];
        for (case, prefix, items) in rows {
            let export = stored(*prefix);
            let store = domain_holding(items);
            let domain = store.domain("orders").expect("the seeded domain");
            let objects = export_objects(&export, domain);
            let keyed = |key: &str| objects.iter().find(|object| object.key == key).cloned();
            let data_key = format!(
                "{}{}",
                export.export_data_key_prefix(),
                data_file_name(1, 1)
            );
            let data = keyed(&data_key).unwrap_or_else(|| {
                panic!("case {case:?}: the data object {data_key:?} must be written, got {objects:?}")
            });
            // The data object is keyed INSIDE the data segment and the manifests beside it,
            // which is the selection a client that lists the prefix makes.
            let inside = format!("/{}/", super::super::EXPORT_DATA_KEY_SEGMENT);
            assert!(
                data.key.contains(&inside),
                "case {case:?}: the data object is keyed inside {inside:?}, got {:?}",
                data.key
            );
            for manifest in [export.manifest_key(), export.manifest_file_key()] {
                assert!(
                    !manifest.contains(&inside),
                    "case {case:?}: the manifest {manifest:?} sits beside {inside:?}"
                );
            }
            let lines: Vec<::serde_json::Value> = ::serde_json::from_str(&data.body)
                .unwrap_or_else(|error| panic!("case {case:?}: {:?}: {error}", data.body));
            assert_eq!(
                lines.len(),
                items.len(),
                "case {case:?}: one record per item of the domain, got {:?}",
                data.body
            );
            for (item, pairs) in *items {
                let document = lines
                    .iter()
                    .find(|document| document["itemName"] == *item)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the item {item:?} must be exported, got {lines:?}")
                    });
                for (name, value) in *pairs {
                    assert!(
                        document["attributes"].as_array().is_some_and(|written| written
                            .iter()
                            .any(|attribute| attribute["name"] == *name
                                && attribute["values"]
                                    .as_array()
                                    .is_some_and(|values| values.iter().any(|held| held == value)))),
                        "case {case:?}: the pair {name:?}={value:?} of {item:?} must be \
                         exported, got {document}"
                    );
                }
            }
            let summary_object = keyed(&export.manifest_key()).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the manifest summary {:?} must be written, got {objects:?}",
                    export.manifest_key()
                )
            });
            let summary: ::serde_json::Value = ::serde_json::from_str(&summary_object.body)
                .unwrap_or_else(|error| panic!("case {case:?}: {:?}: {error}", summary_object.body));
            assert_eq!(
                summary["itemsCount"],
                ::serde_json::json!(items.len()),
                "case {case:?}: the summary counts the exported items, got {summary}"
            );
            assert_eq!(
                summary["domainName"],
                ::serde_json::json!(export.domain_name),
                "case {case:?}: the summary names the domain it is an export of, got {summary}"
            );
            let listing = keyed(&export.manifest_file_key()).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the manifest file {:?} must be written, got {objects:?}",
                    export.manifest_file_key()
                )
            });
            let named: Vec<String> = ::serde_json::from_str::<Vec<::serde_json::Value>>(
                &listing.body,
            )
            .unwrap_or_else(|error| panic!("case {case:?}: {:?}: {error}", listing.body))
            .iter()
            .map(|entry| {
                entry["dataFileS3Key"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: every entry names its data file, got {entry}")
                    })
                    .to_string()
            })
            .collect();
            assert_eq!(
                named,
                vec![data_key.clone()],
                "case {case:?}: the manifest file enumerates the data objects written, got \
                 {:?}",
                listing.body
            );
            // The key the API PUBLISHES is a rendering, not an address: none of the objects
            // the run wrote is keyed at it.
            assert!(
                objects
                    .iter()
                    .all(|object| object.key != export.reported_manifest_key()),
                "case {case:?}: no object may be written at the published rendering {:?}, \
                 got {objects:?}",
                export.reported_manifest_key()
            );
        }
    }

    /// RULE: the encryption Amazon S3 is asked for is the one the modelled value names.
    #[test]
    fn the_requested_encryption_is_the_object_stores_own_spelling() {
        let rows: &[(&str, &str, &str)] = &[
            ("SSE-S3", "AES256", "AES256"),
            ("SSE-KMS", SSE_ALGORITHM_KMS, S3_SSE_KMS),
        ];
        for (case, modelled, expected) in rows {
            let actual = s3_sse_algorithm(modelled);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
