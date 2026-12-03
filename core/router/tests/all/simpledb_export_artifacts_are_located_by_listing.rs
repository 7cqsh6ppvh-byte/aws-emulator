// SPDX-License-Identifier: CC0-1.0

//! How a client finds a finished SimpleDBv2 domain export's artifacts in its own bucket.
//!
//! RULE: a domain export writes its artifacts into the caller's bucket under a
//! service-fixed layout rooted at the caller's `s3KeyPrefix` — that prefix verbatim, the
//! fixed segment `AWSSimpleDB`, the export's own id and the exported domain name — holding
//! the manifest summary (which carries the exported `domainName` and the `itemsCount` the
//! export really carried), the manifest file (a list with one entry per data object, each
//! naming it under `dataFileS3Key`) and those data objects. The `exportManifest` the API publishes for a
//! finished export is "the name of the manifest summary file for the export"
//! (`smithy_query(query="doc",shape="GetExportResponse",member="exportManifest")`) rendered
//! the way this API renders it, NOT an address of that object: a fetch of it is answered as
//! the absent key it is, so the artifacts are located by LISTING the prefix the export was
//! asked to write under.
//!
//! The rows span what the rule generalises over: the form of the key prefix (a trailing
//! separator, no separator, a nested prefix, none at all) and how many items the exported
//! domain holds, including a domain holding one and a domain holding several.
//!
//! The write goes through the in-process callback into this emulator's own object store, so
//! these assertions need the assembled emulator: that is why this suite lives here rather
//! than in the service's own crate. The wire helpers are the ones
//! `all/simpledb_domain_export_writes_its_items_to_s3.rs` already owns.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::simpledb_domain_export_writes_its_items_to_s3::{
    emulator, given_bucket, listed_keys, poll_until_terminal, s3, sdb, simpledbv2, BUCKET,
};

/// The fixed text of the write layout: the service segment the artifacts sit under and the
/// two manifest file names, spelled out here rather than taken from the service's own
/// constants, so a change to any of them is a failing assertion rather than a silently
/// agreeing one.
const WRITE_SERVICE_SEGMENT: &str = "AWSSimpleDB";
const MANIFEST_SUMMARY: &str = "manifest-summary.json";
const MANIFEST_FILE: &str = "manifest-file.json";

/// One row: the case, the domain to populate and export, the items it holds and the
/// `s3KeyPrefix` the start names (`None` names none at all).
struct Row {
    case: &'static str,
    domain: &'static str,
    items: &'static [(&'static str, &'static str, &'static str)],
    prefix: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two items under a prefix ending in a separator",
            domain: "listed-export-domain",
            items: &[("widget-1", "color", "red"), ("widget-2", "color", "blue")],
            prefix: Some("exports/"),
        },
        Row {
            case: "one item under a prefix with no trailing separator",
            domain: "listed-single-item-domain",
            items: &[("only-item", "owner", "accounting")],
            prefix: Some("tokens"),
        },
        Row {
            case: "three items under a nested prefix",
            domain: "listed-nested-domain",
            items: &[
                ("row-1", "owner", "a"),
                ("row-2", "owner", "b"),
                ("row-3", "owner", "c"),
            ],
            prefix: Some("dumps/2026/q1/"),
        },
        Row {
            case: "one item with no key prefix at all",
            domain: "listed-unprefixed-domain",
            items: &[("row-1", "owner", "a")],
            prefix: None,
        },
    ]
}

/// Create `domain` and write its items over the 2009-04-15 API that owns them.
async fn given_domain(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let (status, body) = sdb(
        router,
        &[("Action", "CreateDomain"), ("DomainName", row.domain)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the domain must be created, got {status} with {body}"
    );
    for (item, name, value) in row.items {
        let (status, body) = sdb(
            router,
            &[
                ("Action", "PutAttributes"),
                ("DomainName", row.domain),
                ("ItemName", item),
                ("Attribute.0.Name", name),
                ("Attribute.0.Value", value),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the item {item:?} must be written, got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn a_finished_exports_artifacts_sit_at_the_service_layout_the_published_key_misses() {
    let router = emulator();
    given_bucket(&router).await;

    for row in rows() {
        let case = row.case;
        given_domain(&router, &row).await;

        let mut start = json!({"domainName": row.domain, "s3Bucket": BUCKET});
        if let Some(prefix) = row.prefix {
            start["s3KeyPrefix"] = json!(prefix);
        }
        let (status, accepted) = simpledbv2(&router, "StartDomainExport", &start).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the export must be accepted, got {status} with {accepted:?}"
        );
        let arn = accepted
            .get("exportArn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let export_id = arn.rsplit('/').next().unwrap_or_default().to_string();

        let settled = poll_until_terminal(&router, case, &arn).await;
        assert_eq!(
            settled.get("exportStatus").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: an export whose data was written reaches SUCCEEDED, got \
             {settled:?}"
        );

        // What a client calibrated against the service does NOT do: fetch the published
        // value. It names no object, so the object store answers it as an absent key.
        let published = settled
            .get("exportManifest")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !published.is_empty(),
            "case {case:?}: a finished export publishes a manifest name, got {settled:?}"
        );
        for method in ["HEAD", "GET"] {
            let (status, body) = s3(&router, method, &format!("/{BUCKET}/{published}"), &[]).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a {method} of the published key {published:?} must be \
                 answered 404, got {status} with {body:?}"
            );
        }

        // What it DOES do: list the prefix it asked the export to write under, and read
        // the artifacts it finds there.
        let prefix = row.prefix.unwrap_or("");
        let keys = listed_keys(&router, case, prefix).await;
        let space = match row.prefix {
            Some(prefix) => format!("{prefix}/{WRITE_SERVICE_SEGMENT}/{export_id}/{}/", row.domain),
            None => format!("{WRITE_SERVICE_SEGMENT}/{export_id}/{}/", row.domain),
        };
        let held: Vec<&String> = keys.iter().filter(|key| key.starts_with(&space)).collect();
        let summary_key = format!("{space}{MANIFEST_SUMMARY}");
        let manifest_file_key = format!("{space}{MANIFEST_FILE}");
        assert_eq!(
            held.iter()
                .filter(|key| key.ends_with(&format!("/{MANIFEST_SUMMARY}")))
                .count(),
            1,
            "case {case:?}: the export writes exactly one {MANIFEST_SUMMARY} under \
             {space:?}, got {held:?}"
        );
        assert!(
            held.contains(&&summary_key) && held.contains(&&manifest_file_key),
            "case {case:?}: the export writes {summary_key:?} and {manifest_file_key:?}, \
             got {held:?}"
        );

        let (status, summary) = s3(&router, "GET", &format!("/{BUCKET}/{summary_key}"), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the manifest summary must be readable, got {status} with \
             {summary:?}"
        );
        let summary: Value = serde_json::from_str(&summary).unwrap_or_else(|error| {
            panic!("case {case:?}: the manifest summary is not JSON: {error}")
        });
        assert_eq!(
            summary["domainName"],
            json!(row.domain),
            "case {case:?}: the summary names the domain it is an export of, got {summary}"
        );
        assert_eq!(
            summary["itemsCount"],
            json!(row.items.len()),
            "case {case:?}: the summary counts the items the export carried, got {summary}"
        );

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
                panic!(
                    "case {case:?}: the manifest file must be a list of entries: {error}: \
                     {listing}"
                )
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
        assert!(
            !named.is_empty(),
            "case {case:?}: the manifest file enumerates the export's data objects, got \
             {listing:?}"
        );
        // Every data object the manifest file names is an object a client can read, and
        // together they carry one record per item of the exported domain.
        let mut exported: Vec<Value> = Vec::new();
        for key in &named {
            assert!(
                key.starts_with(&space),
                "case {case:?}: the data object {key:?} sits in the export's own key space \
                 {space:?}"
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
                "case {case:?}: the pair {name:?}={value:?} of {item:?} must be exported, \
                 got {record}"
            );
        }
    }
}
