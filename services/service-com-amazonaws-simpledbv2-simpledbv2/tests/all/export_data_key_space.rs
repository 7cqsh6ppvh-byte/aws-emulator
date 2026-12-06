// SPDX-License-Identifier: CC0-1.0

//! Where inside its own key space a domain export keys the objects that CARRY the exported
//! items, as against the objects that DESCRIBE the export.
//!
//! RULE: an export's DATA objects are keyed inside a `data` segment of the export's own key
//! space — the caller's `s3KeyPrefix` verbatim, the service-fixed `AWSSimpleDB` segment, the
//! export's own id, the exported domain name, then `data/` and the data file — while the
//! manifest summary and the manifest file sit BESIDE that segment rather than inside it, and
//! the manifest file's `dataFileS3Key` entries name the data objects as written. That is what
//! lets a client that lists the prefix it asked for select the export's items by the segment
//! and read everything outside it as the export's metadata.
//!
//! `StartDomainExport` "initiates the export of a SimpleDB domain to an S3 bucket" whose
//! `s3KeyPrefix` is "the prefix string to be used to generate the S3 object keys for export
//! artifacts" (`smithy_query(query="operation",operation="StartDomainExport")`), so the key
//! space is composed from the request's own prefix and domain and from the export this
//! service minted — which is the record read back here, the one the handler really stored.
//!
//! The rows differ along what the rule generalises over: the form of the `s3KeyPrefix` (a
//! trailing separator, none, nested elements, a space and dots, the modelled 850-character
//! maximum, no prefix at all), the form of the exported domain name, and how many items the
//! domain holds — none at all, one, several, and one whose attribute is multi-valued.
//!
//! The write itself goes through this emulator's own Amazon S3, which a single-service router
//! has none of: that half of the rule is pinned end-to-end by
//! `core/router/tests/all/simpledb_export_data_objects_sit_under_a_data_segment.rs`. What is
//! asserted here is the object SET the export composes for the record the operation stored.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};

use service_com_amazonaws_simpledbv2_simpledbv2::state::domain_export_run::{
    export_objects, ExportObject,
};
use service_com_amazonaws_simpledbv2_simpledbv2::state::ComAmazonawsSimpledbv2Simpledbv2State;

use crate::domain_export_lifecycle::{emulator_over, member, ok_call, LONGEST_KEY_PREFIX};
use crate::simpledb_query_api::{create_domain, put_attribute};

/// The fixed text of the write layout — the service segment every export's objects sit
/// under, the segment its DATA objects sit inside, and the two manifest file names — spelled
/// out here rather than taken from the service's own constants, so a changed layout is a
/// failing assertion rather than a silently agreeing one.
const SERVICE_SEGMENT: &str = "AWSSimpleDB";
const DATA_SEGMENT: &str = "data";
const MANIFEST_SUMMARY: &str = "manifest-summary.json";
const MANIFEST_FILE: &str = "manifest-file.json";

/// How many artifacts of the layout sit OUTSIDE the data segment: the `_started` marker, the
/// two manifests and one checksum object per manifest, each named in
/// `all/export_artifact_set.rs`.
const METADATA_ARTIFACTS: usize = 5;

/// The bucket every export below is pointed at — a name the modelled `S3BucketName` pattern
/// admits, so no row is refused on it.
const BUCKET: &str = "data-key-space-bucket";

/// One row: the case, the `s3KeyPrefix` the start names (`None` names none at all), the
/// domain exported, and the attribute pairs written into it as `(item, name, value)` — two
/// pairs naming one item and one attribute are that attribute's two values.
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
            "key-space-two-items",
            &[
                ("item-widget", "color", "blue"),
                ("item-gadget", "size", "large"),
            ],
        ),
        (
            "one item under a prefix with no trailing separator",
            Some("tokens"),
            "key-space-one-item",
            &[("only-item", "owner", "accounting")],
        ),
        (
            "a multi-valued item under a nested prefix",
            Some("dumps/2026/q1/"),
            "key-space-nested",
            &[
                ("row-1", "colour", "blue"),
                ("row-1", "colour", "green"),
                ("row-2", "size", "large"),
            ],
        ),
        (
            "one item with no key prefix at all",
            None,
            "key-space-unprefixed",
            &[("row-1", "owner", "a")],
        ),
        (
            "a prefix carrying a space and dots, and a domain name carrying dots, hyphens \
             and underscores",
            Some("my dumps/v1.2/"),
            "key.space-domain_9",
            &[("row-1", "owner", "a")],
        ),
        (
            "a prefix at the modelled 850-character maximum",
            Some(LONGEST_KEY_PREFIX),
            "key-space-bulk",
            &[("row-1", "owner", "a"), ("row-2", "owner", "b")],
        ),
        (
            "a domain nothing was ever written to",
            Some("exports/"),
            "key-space-empty",
            &[],
        ),
    ]
}

/// The key space an export of `domain` with id `export_id` under `prefix` writes its objects
/// under, as the rule composes it; the caller's prefix travels verbatim and is joined to the
/// fixed segment with one separator of the layout's own.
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

/// The body of the object `key`, or a panic naming what the export really wrote.
fn body_of(case: &str, objects: &[ExportObject], key: &str) -> String {
    objects
        .iter()
        .find(|object| object.key == key)
        .map(|object| object.body.clone())
        .unwrap_or_else(|| {
            let keys: Vec<&String> = objects.iter().map(|object| &object.key).collect();
            panic!("case {case:?}: the object {key:?} must be written, got {keys:?}")
        })
}

/// `body` parsed as the JSON list every object of this layout carries.
fn list_of(case: &str, what: &str, body: &str) -> Vec<Value> {
    serde_json::from_str(body)
        .unwrap_or_else(|error| panic!("case {case:?}: the {what} must be a JSON list: {error}: {body}"))
}

#[tokio::test]
async fn an_exports_data_objects_are_keyed_inside_its_data_segment() {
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
            "clientToken": format!("data-key-space-token-{round}"),
        });
        if let Some(prefix) = prefix {
            request["s3KeyPrefix"] = json!(prefix);
        }
        let accepted = ok_call(&router, "StartDomainExport", &request).await;
        let arn = member(&accepted, "exportArn")
            .unwrap_or_else(|| panic!("case {case:?}: the start answers an exportArn, got {accepted:?}"));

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
        let keys: Vec<&String> = objects.iter().map(|object| &object.key).collect();

        let space = key_space(prefix, &export_id_of(&arn), domain);
        let data_space = format!("{space}{DATA_SEGMENT}/");
        let data: Vec<&ExportObject> = objects
            .iter()
            .filter(|object| object.key.starts_with(&data_space))
            .collect();
        assert!(
            !data.is_empty(),
            "case {case:?}: the export writes at least one data object inside \
             {data_space:?}, got {keys:?}"
        );
        for object in &data {
            let file = &object.key[data_space.len()..];
            assert!(
                !file.is_empty() && !file.contains('/'),
                "case {case:?}: the data object {:?} names a file directly inside \
                 {data_space:?}, got {file:?}",
                object.key
            );
        }
        if let Some(prefix) = prefix {
            assert!(
                keys.iter().all(|key| key.starts_with(prefix)),
                "case {case:?}: the caller's prefix {prefix:?} travels verbatim at the head \
                 of every key, got {keys:?}"
            );
        }

        // The two manifests sit BESIDE the segment, so selecting by it is a real selection
        // rather than everything the export wrote.
        let inside = format!("/{DATA_SEGMENT}/");
        for name in [MANIFEST_SUMMARY, MANIFEST_FILE] {
            let beside = format!("{space}{name}");
            assert!(
                keys.contains(&&beside),
                "case {case:?}: the export writes {beside:?}, got {keys:?}"
            );
            assert!(
                !beside.contains(&inside),
                "case {case:?}: the manifest {beside:?} sits beside {inside:?}"
            );
        }
        // Everything outside the data segment is the export's metadata: the marker at the
        // head of its key space, the two manifests and one checksum object per manifest —
        // the set `all/export_artifact_set.rs` pins name by name.
        assert_eq!(
            objects.len(),
            data.len() + METADATA_ARTIFACTS,
            "case {case:?}: everything outside the data segment is the export's metadata, \
             got {keys:?}"
        );

        // The manifest file names the data objects AS WRITTEN, so a client that parses the
        // manifest and a client that lists the prefix agree on which keys hold the items.
        let listing = body_of(case, &objects, &format!("{space}{MANIFEST_FILE}"));
        let mut enumerated: Vec<String> = list_of(case, "manifest file", &listing)
            .iter()
            .map(|entry| {
                entry
                    .get("dataFileS3Key")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: every entry names its data object, got {entry}")
                    })
                    .to_string()
            })
            .collect();
        let mut written: Vec<String> = data.iter().map(|object| object.key.clone()).collect();
        enumerated.sort();
        written.sort();
        assert_eq!(
            enumerated, written,
            "case {case:?}: the manifest file enumerates exactly the objects inside \
             {data_space:?}, got {listing:?}"
        );

        // And those objects carry the items the client wrote into the exported domain.
        let items: BTreeSet<&str> = pairs.iter().map(|(item, _, _)| *item).collect();
        let mut exported: Vec<Value> = Vec::new();
        for object in &data {
            exported.extend(list_of(case, "data object", &object.body));
        }
        assert_eq!(
            exported.len(),
            items.len(),
            "case {case:?}: the data objects carry one record per item of the domain, got \
             {exported:?}"
        );
        for (item, name, value) in pairs {
            let record = exported
                .iter()
                .find(|record| record["itemName"] == json!(item))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the item {item:?} must be exported, got {exported:?}")
                });
            assert!(
                record["attributes"].as_array().is_some_and(|attributes| attributes
                    .iter()
                    .any(|attribute| attribute["name"] == json!(name)
                        && attribute["values"]
                            .as_array()
                            .is_some_and(|values| values.contains(&json!(value))))),
                "case {case:?}: the pair {name:?}={value:?} of {item:?} must be exported, \
                 got {record}"
            );
        }

        // The manifest summary describes the export, beside the data it describes.
        let summary = body_of(case, &objects, &format!("{space}{MANIFEST_SUMMARY}"));
        let summary: Value = serde_json::from_str(&summary)
            .unwrap_or_else(|error| panic!("case {case:?}: the summary is not JSON: {error}"));
        assert_eq!(
            summary["domainName"],
            json!(domain),
            "case {case:?}: the summary names the domain it is an export of, got {summary}"
        );
        assert_eq!(
            summary["itemsCount"],
            json!(items.len()),
            "case {case:?}: the summary counts the items the export carried, got {summary}"
        );
    }
}
