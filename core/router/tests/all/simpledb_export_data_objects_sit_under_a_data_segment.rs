// SPDX-License-Identifier: CC0-1.0

//! Where inside its own key space a finished SimpleDBv2 domain export keys the objects that
//! CARRY the exported items, as against the objects that DESCRIBE the export.
//!
//! RULE: an export's DATA objects are keyed inside a `data` segment of the export's own key
//! space — `<s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/data/<data file>` — while the
//! manifest summary and the manifest file sit BESIDE that segment rather than inside it, and
//! the manifest file's `dataFileS3Key` entries name the data objects as written. That is what
//! lets a client that lists the prefix it asked for select the export's items by the segment
//! and read everything outside it as the export's metadata, and what makes a prefix-scoped
//! bucket policy, lifecycle rule or notification filter over the data sub-space match the
//! objects it is meant to.
//!
//! The rows differ along what the rule generalises over: the form of the caller's
//! `s3KeyPrefix` (a trailing separator, none, nested elements, no prefix at all), the form of
//! the exported domain name, and how many items the domain holds — including none at all,
//! because the export of an empty domain is still an export that ran and still writes its
//! data object.
//!
//! The write goes through the in-process callback into this emulator's own object store, so
//! these assertions need the assembled emulator: that is why this suite lives here rather
//! than in the service's own crate. The harness is the listing suite's, reused rather than
//! copied.

use serde_json::{json, Value};

use crate::simpledb_domain_export_writes_its_items_to_s3::{
    emulator, given_bucket, listed_keys, s3, BUCKET,
};
use crate::simpledb_export_artifacts_are_located_by_listing::{
    exported_key_space, Row, MANIFEST_FILE, MANIFEST_SUMMARY,
};
use crate::simpledb_export_artifacts_delete_then_the_bucket::METADATA_ARTIFACTS;

/// The fixed segment the export's data objects are keyed inside, spelled out here rather than
/// taken from the service's own constant, so a changed layout fails this suite.
const DATA_SEGMENT: &str = "data";

/// The rows, spanning the prefix forms, the domain-name forms and the domain sizes the rule
/// generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two items under a prefix ending in a separator",
            domain: "data-segment-two-items",
            items: &[("widget-1", "color", "red"), ("widget-2", "color", "blue")],
            prefix: Some("exports/"),
        },
        Row {
            case: "one item under a prefix with no trailing separator",
            domain: "data-segment-one-item",
            items: &[("only-item", "owner", "accounting")],
            prefix: Some("tokens"),
        },
        Row {
            case: "three items under a nested prefix",
            domain: "data-segment-nested",
            items: &[
                ("row-1", "owner", "a"),
                ("row-2", "owner", "b"),
                ("row-3", "owner", "c"),
            ],
            prefix: Some("dumps/2026/q1/"),
        },
        Row {
            case: "one item with no key prefix at all",
            domain: "data-segment-unprefixed",
            items: &[("row-1", "owner", "a")],
            prefix: None,
        },
        Row {
            case: "a domain nothing was ever written to",
            domain: "data-segment-empty",
            items: &[],
            prefix: Some("exports/"),
        },
        Row {
            case: "a domain name carrying dots, hyphens and underscores",
            domain: "data.segment-domain_9",
            items: &[("row-1", "owner", "a"), ("row-2", "owner", "b")],
            prefix: Some("exports/v1.2"),
        },
    ]
}

#[tokio::test]
async fn an_exports_data_objects_sit_inside_its_data_segment_and_its_manifests_beside_it() {
    let router = emulator();
    given_bucket(&router).await;

    for (round, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let space = exported_key_space(&router, &row, &format!("data-segment-token-{round}")).await;
        let data_space = format!("{space}{DATA_SEGMENT}/");

        // What the client does: list the prefix it asked the export to write under, then split
        // what it finds by the data segment.
        let keys = listed_keys(&router, case, row.prefix.unwrap_or("")).await;
        let held: Vec<&String> = keys.iter().filter(|key| key.starts_with(&space)).collect();
        let data_keys: Vec<&&String> = held
            .iter()
            .filter(|key| key.starts_with(&data_space))
            .collect();
        assert!(
            !data_keys.is_empty(),
            "case {case:?}: the export writes at least one data object under {data_space:?}, \
             got {held:?}"
        );

        // The two manifests sit BESIDE the segment, so the split above is a real selection
        // rather than everything the export wrote.
        for artifact in [MANIFEST_SUMMARY, MANIFEST_FILE] {
            let beside = format!("{space}{artifact}");
            assert!(
                held.contains(&&beside),
                "case {case:?}: {beside:?} must be an object of the bucket, got {held:?}"
            );
            assert!(
                !beside.contains(&format!("/{DATA_SEGMENT}/")),
                "case {case:?}: the manifest {beside:?} sits beside the data segment"
            );
        }
        // Everything outside the data segment is what DESCRIBES the export — the marker at
        // the head of its key space, the two manifests and one checksum object per manifest
        // — the set `all/simpledb_export_artifacts_delete_then_the_bucket.rs` names.
        let metadata: Vec<String> = METADATA_ARTIFACTS
            .iter()
            .map(|artifact| format!("{space}{artifact}"))
            .collect();
        let outside: Vec<&&String> = held
            .iter()
            .filter(|key| !key.starts_with(&data_space))
            .collect();
        assert!(
            outside.len() == metadata.len()
                && metadata.iter().all(|key| held.contains(&key)),
            "case {case:?}: everything outside the data segment is the export's metadata \
             {metadata:?}, got {outside:?}"
        );

        // The manifest file names the data objects AS WRITTEN, so a client that parses the
        // manifest and a client that lists the prefix agree on which keys hold the items.
        let manifest_file_key = format!("{space}{MANIFEST_FILE}");
        let (status, listing) = s3(
            &router,
            "GET",
            &format!("/{BUCKET}/{manifest_file_key}"),
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the manifest file must be readable, got {status} with {listing:?}"
        );
        let named: Vec<String> = serde_json::from_str::<Vec<Value>>(&listing)
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the manifest file must be a list: {error}: {listing}")
            })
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
        let mut listed: Vec<String> = data_keys.iter().map(|key| (**key).clone()).collect();
        let mut enumerated = named.clone();
        listed.sort();
        enumerated.sort();
        assert_eq!(
            enumerated, listed,
            "case {case:?}: the manifest file names exactly the objects under \
             {data_space:?}, got {listing:?}"
        );

        // And those objects really carry the exported items.
        let mut exported: Vec<Value> = Vec::new();
        for key in &named {
            assert!(
                key.starts_with(&data_space),
                "case {case:?}: the data object {key:?} is keyed inside {data_space:?}"
            );
            let (status, body) = s3(&router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the data object {key:?} must be readable, got {status} with \
                 {body:?}"
            );
            let records: Vec<Value> = serde_json::from_str(&body).unwrap_or_else(|error| {
                panic!("case {case:?}: the data object {key:?} is not JSON: {error}: {body}")
            });
            exported.extend(records);
        }
        assert_eq!(
            exported.len(),
            row.items.len(),
            "case {case:?}: the data objects carry one record per item of the domain, got \
             {exported:?}"
        );
        for (item, name, value) in row.items {
            let record = exported
                .iter()
                .find(|record| record["itemName"] == json!(item))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the item {item:?} must be exported, got {exported:?}")
                });
            assert!(
                record["attributes"].as_array().is_some_and(|written| written
                    .iter()
                    .any(|attribute| attribute["name"] == json!(name)
                        && attribute["values"]
                            .as_array()
                            .is_some_and(|values| values.contains(&json!(value))))),
                "case {case:?}: the pair {name:?}={value:?} of {item:?} must be exported, got \
                 {record}"
            );
        }
    }
}
