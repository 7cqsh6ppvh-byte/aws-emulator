// SPDX-License-Identifier: CC0-1.0

//! WHICH objects one SimpleDBv2 domain export leaves in the caller's bucket — the whole
//! artifact set of the layout, and nothing outside it.
//!
//! RULE: an export writes, inside its own key space (the caller's `s3KeyPrefix` verbatim,
//! the service-fixed `AWSSimpleDB` segment, the export's own id and the exported domain
//! name), exactly these artifacts: the marker `_started` at the head of that space; one data
//! file per data object inside the space's `data/` segment, named `dataFile_<number>_<how
//! many>.json`; the manifest file and the manifest summary beside that segment; and, beside
//! each of those two manifests, a checksum object of the same name under the `.md5`
//! extension carrying the MD5 digest of that manifest's own bytes. Nothing else of the
//! export reaches the bucket.
//!
//! The SET is the rule, not only the reading of it: a client removes an export's artifacts
//! by the keys of this layout, so an object written at a name outside the layout survives
//! that cleanup and leaves the bucket holding an object forever — "All objects (including
//! all object versions and delete markers) in the bucket must be deleted before the bucket
//! itself can be deleted" (Amazon S3's `DeleteBucket`), which is then refused for good. The
//! model states no layout for these keys (`exportManifest` is only documented as "The name
//! of the manifest summary file for the export",
//! `smithy_query(query="doc",shape="GetExportResponse",member="exportManifest")`), so the
//! set and the names are spelled out here rather than taken from the service's own
//! constants: a change to either is a failing assertion rather than a silently agreeing one.
//!
//! The rows differ along what the rule generalises over: the form of the `s3KeyPrefix` (a
//! trailing separator, none, nested elements, a space and dots, the modelled 850-character
//! maximum, no prefix at all), the form of the exported domain name, and how many items the
//! domain holds — including none at all, because the export of an empty domain is still an
//! export that ran.
//!
//! What the artifacts mean once they are IN a bucket, and that removing them all lets the
//! bucket be deleted, is pinned end-to-end over the assembled emulator by
//! `core/router/tests/all/simpledb_export_artifacts_delete_then_the_bucket.rs`. What is
//! asserted here is the set the export composes for the record the operation really stored.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::json;

use service_com_amazonaws_simpledbv2_simpledbv2::state::domain_export_run::{
    export_objects, ExportObject,
};
use service_com_amazonaws_simpledbv2_simpledbv2::state::ComAmazonawsSimpledbv2Simpledbv2State;

use crate::domain_export_lifecycle::{emulator_over, member, ok_call, LONGEST_KEY_PREFIX};
use crate::simpledb_query_api::{create_domain, put_attribute};

/// The fixed text of the layout: the service segment every export's objects sit under, the
/// segment its DATA objects sit inside, the marker at the head of the space, the two
/// manifests and the extension their checksum objects carry.
const SERVICE_SEGMENT: &str = "AWSSimpleDB";
const DATA_SEGMENT: &str = "data";
const STARTED_MARKER: &str = "_started";
const MANIFEST_SUMMARY: &str = "manifest-summary.json";
const MANIFEST_FILE: &str = "manifest-file.json";
const CHECKSUM_EXTENSION: &str = "md5";

/// The fixed stem and extension of a data file's name, completed by its own number among the
/// export's data files and the total of them.
const DATA_FILE_STEM: &str = "dataFile";
const JSON_EXTENSION: &str = "json";

/// The bucket every export below is pointed at — a name the modelled `S3BucketName` pattern
/// admits, so no row is refused on it.
const BUCKET: &str = "artifact-set-bucket";

/// One row: the case, the `s3KeyPrefix` the start names (`None` names none at all), the
/// domain exported, and the attribute pairs written into it as `(item, name, value)`.
type Row = (
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static [(&'static str, &'static str, &'static str)],
);

fn rows() -> Vec<Row> {
    vec![
        (
            "two items under a prefix ending in a separator",
            Some("exports/"),
            "artifact-set-two-items",
            &[
                ("item-widget", "color", "blue"),
                ("item-gadget", "size", "large"),
            ],
        ),
        (
            "one item under a prefix with no trailing separator",
            Some("tokens"),
            "artifact-set-one-item",
            &[("only-item", "owner", "accounting")],
        ),
        (
            "a multi-valued item under a nested prefix",
            Some("dumps/2026/q1/"),
            "artifact-set-nested",
            &[
                ("row-1", "colour", "blue"),
                ("row-1", "colour", "green"),
                ("row-2", "size", "large"),
            ],
        ),
        (
            "one item with no key prefix at all",
            None,
            "artifact-set-unprefixed",
            &[("row-1", "owner", "a")],
        ),
        (
            "a prefix carrying a space and dots, and a domain name carrying dots, hyphens \
             and underscores",
            Some("my dumps/v1.2/"),
            "artifact.set-domain_9",
            &[("row-1", "owner", "a")],
        ),
        (
            "a prefix at the modelled 850-character maximum",
            Some(LONGEST_KEY_PREFIX),
            "artifact-set-bulk",
            &[("row-1", "owner", "a"), ("row-2", "owner", "b")],
        ),
        (
            "a domain nothing was ever written to",
            Some("exports/"),
            "artifact-set-empty",
            &[],
        ),
    ]
}

/// The key space an export of `domain` with id `export_id` under `prefix` writes under, as
/// the rule composes it; the caller's prefix travels verbatim, joined to the fixed segment
/// with one separator of the layout's own.
fn key_space(prefix: Option<&str>, export_id: &str, domain: &str) -> String {
    match prefix {
        Some(prefix) => format!("{prefix}/{SERVICE_SEGMENT}/{export_id}/{domain}/"),
        None => format!("{SERVICE_SEGMENT}/{export_id}/{domain}/"),
    }
}

/// The export id of a minted ARN: its last segment, which is the part of the key space
/// neither the request nor the exported domain supplies.
fn export_id_of(arn: &str) -> String {
    arn.rsplit('/').next().unwrap_or_default().to_string()
}

/// The MD5 digest of `body`, lowercase hexadecimal — computed here by the maintained digest
/// implementation, so what is compared is the digest of the manifest's own bytes rather than
/// a value read back out of the service.
fn md5_of(body: &str) -> String {
    use md5::Digest;

    hex::encode(md5::Md5::digest(body.as_bytes()))
}

/// The object written at `key`, or a panic naming everything the export really wrote.
fn written<'a>(case: &str, objects: &'a [ExportObject], key: &str) -> &'a ExportObject {
    objects
        .iter()
        .find(|object| object.key == key)
        .unwrap_or_else(|| {
            let keys: Vec<&String> = objects.iter().map(|object| &object.key).collect();
            panic!("case {case:?}: the object {key:?} must be written, got {keys:?}")
        })
}

#[tokio::test]
async fn an_export_writes_the_layouts_whole_artifact_set_and_nothing_outside_it() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_over(Arc::clone(&engine));

    for (round, (case, prefix, domain, pairs)) in rows().into_iter().enumerate() {
        // The domain and its items are written over the API that owns them: the Amazon
        // SimpleDB 2009-04-15 `CreateDomain` and `PutAttributes` this endpoint serves.
        create_domain(&router, domain).await;
        for (item, name, value) in pairs {
            put_attribute(&router, domain, item, name, value, false).await;
        }

        let mut request = json!({
            "domainName": domain,
            "s3Bucket": BUCKET,
            // A token of this row's own, so no start is the idempotent repeat of another.
            "clientToken": format!("artifact-set-token-{round}"),
        });
        if let Some(prefix) = prefix {
            request["s3KeyPrefix"] = json!(prefix);
        }
        let accepted = ok_call(&router, "StartDomainExport", &request).await;
        let arn = member(&accepted, "exportArn").unwrap_or_else(|| {
            panic!("case {case:?}: the start answers an exportArn, got {accepted:?}")
        });

        // The object set this export composes, read off the record the handler stored and
        // the domain the store really holds — never a record this test invented.
        let objects: Vec<ExportObject> = {
            let state = engine.state::<ComAmazonawsSimpledbv2Simpledbv2State>();
            let store = state.lock();
            let stored = store
                .export(&arn)
                .unwrap_or_else(|| panic!("case {case:?}: the start stored the export {arn:?}"));
            let held = store
                .domain(domain)
                .unwrap_or_else(|| panic!("case {case:?}: the account holds {domain:?}"));
            export_objects(stored, held)
        };
        let keys: Vec<String> = objects.iter().map(|object| object.key.clone()).collect();
        let space = key_space(prefix, &export_id_of(&arn), domain);
        assert!(
            keys.iter().all(|key| key.starts_with(&space)),
            "case {case:?}: every artifact sits in the export's own key space {space:?}, got \
             {keys:?}"
        );

        // The DATA files, inside the data segment: each named by its own number among them
        // and how many there are, so a key alone says which of how many data files it is.
        let data_space = format!("{space}{DATA_SEGMENT}/");
        let data: Vec<&ExportObject> = objects
            .iter()
            .filter(|object| object.key.starts_with(&data_space))
            .collect();
        assert!(
            !data.is_empty(),
            "case {case:?}: the export writes at least one data file inside {data_space:?}, \
             got {keys:?}"
        );
        let named: BTreeSet<String> = data
            .iter()
            .map(|object| object.key[data_space.len()..].to_string())
            .collect();
        let numbered: BTreeSet<String> = (1..=data.len())
            .map(|number| {
                format!("{DATA_FILE_STEM}_{number}_{}.{JSON_EXTENSION}", data.len())
            })
            .collect();
        assert_eq!(
            named, numbered,
            "case {case:?}: the export's {} data file(s) are named by their own number and \
             how many there are, got {named:?}",
            data.len()
        );

        // Everything BESIDE that segment is what describes the export: the marker, the two
        // manifests and one checksum object per manifest. Exactly these, so an artifact a
        // client's cleanup would not know to remove cannot be written.
        let beside: BTreeSet<String> = objects
            .iter()
            .filter(|object| !object.key.starts_with(&data_space))
            .map(|object| object.key[space.len()..].to_string())
            .collect();
        let expected: BTreeSet<String> = [
            STARTED_MARKER.to_string(),
            MANIFEST_FILE.to_string(),
            MANIFEST_SUMMARY.to_string(),
            checksum_name(MANIFEST_FILE),
            checksum_name(MANIFEST_SUMMARY),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            beside, expected,
            "case {case:?}: the artifacts beside the data segment are the layout's own, got \
             {keys:?}"
        );

        // The marker says the run began and carries nothing else.
        let marker = written(case, &objects, &format!("{space}{STARTED_MARKER}"));
        assert!(
            marker.body.is_empty(),
            "case {case:?}: the marker carries no body, got {:?}",
            marker.body
        );

        // And each checksum object carries the digest of the manifest it accompanies, so a
        // client that fetched a manifest can tell it read the document this export wrote.
        for manifest in [MANIFEST_FILE, MANIFEST_SUMMARY] {
            let document = written(case, &objects, &format!("{space}{manifest}"));
            let checksum = written(
                case,
                &objects,
                &format!("{space}{}", checksum_name(manifest)),
            );
            let expected = md5_of(&document.body);
            assert_eq!(
                checksum.body, expected,
                "case {case:?}: the checksum of {manifest:?} is the digest of its own bytes, \
                 expected {expected:?}, got {:?}",
                checksum.body
            );
        }
    }
}

/// The name of the checksum object that accompanies the document `manifest`: the same name
/// under the digest's own extension.
fn checksum_name(manifest: &str) -> String {
    format!(
        "{stem}.{CHECKSUM_EXTENSION}",
        stem = manifest
            .strip_suffix(&format!(".{JSON_EXTENSION}"))
            .unwrap_or(manifest)
    )
}
