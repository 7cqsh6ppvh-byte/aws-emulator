// SPDX-License-Identifier: CC0-1.0

//! Removing a finished SimpleDBv2 domain export's artifacts lets the bucket it was exported
//! into be DELETED.
//!
//! RULE: a domain export leaves in the caller's bucket exactly the artifact set of its own
//! layout — inside the export's key space (the caller's `s3KeyPrefix` verbatim, the fixed
//! `AWSSimpleDB` segment, the export's own id and the exported domain name): the `_started`
//! marker, one data file per data object inside that space's `data/` segment, the manifest
//! file and the manifest summary, and a `.md5` checksum object beside each of those two
//! manifests. Nothing else of the export reaches the bucket, so a client that removes those
//! keys — the ones it composed from the layout, or the ones a listing of the prefix answered
//! — leaves the bucket holding nothing, and Amazon S3's `DeleteBucket` then answers the
//! modelled 204 No Content with an empty body. 409 `BucketNotEmpty` is reserved for a bucket
//! that really still holds an object: "All objects (including all object versions and delete
//! markers) in the bucket must be deleted before the bucket itself can be deleted"
//! (`smithy_query(query="operation",operation="DeleteBucket")`, whose model declares a 204
//! response and no error shape at all).
//!
//! That is the whole point of the artifact set being the layout's: an object an export wrote
//! at a name outside it survives the documented cleanup, and the bucket can then NEVER be
//! deleted — 409 is not a retryable condition, so teardown code, test harnesses and
//! stack deletes that remove an export bucket wedge for good.
//!
//! The rows span what the rule generalises over: the form of the `s3KeyPrefix` (a trailing
//! separator, none, a nested prefix, no prefix at all), how many items the exported domain
//! holds — including none, because the export of an empty domain still writes its artifacts
//! — how many exports one bucket received, and HOW the client found the artifacts it removed
//! (by composing the layout's keys, or by listing the bucket).
//!
//! The export's write goes through the in-process callback into this emulator's own object
//! store, so these assertions need the assembled emulator: that is why this suite lives here
//! rather than in the service's own crate, whose `all/export_artifact_set.rs` pins the set
//! the export composes. The wire helpers are the ones
//! `all/simpledb_domain_export_writes_its_items_to_s3.rs` already owns.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::simpledb_domain_export_writes_its_items_to_s3::{
    emulator, poll_until_terminal, s3, sdb, simpledbv2, REGION,
};
use crate::simpledb_export_artifacts_are_located_by_listing::{export_id_of, key_space};

/// The artifacts of the layout that sit at the head of an export's key space, BESIDE its
/// data segment: the marker that says the run began, the two manifests, and the checksum
/// object of each manifest. Spelled out here rather than taken from the service's own
/// constants, so a change to the set or to a name is a failing assertion rather than a
/// silently agreeing one.
pub(crate) const METADATA_ARTIFACTS: [&str; 5] = [
    "_started",
    "manifest-file.json",
    "manifest-file.md5",
    "manifest-summary.json",
    "manifest-summary.md5",
];

/// The error code Amazon S3 publishes for the delete of a bucket that still holds something.
const BUCKET_NOT_EMPTY: &str = "BucketNotEmpty";

/// How the client under test found the artifacts it removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Removal {
    /// It composed the layout's keys itself, reading the data objects out of the manifest
    /// file the export wrote.
    ByLayout,
    /// It listed the bucket and removed every key the listing answered.
    ByListing,
}

/// One row: the case, the bucket it exports into and then deletes, the domain and the items
/// written into it, the `s3KeyPrefix` the start names (`None` names none at all), how many
/// exports the bucket receives, and how the client finds what to remove.
struct Row {
    case: &'static str,
    bucket: &'static str,
    domain: &'static str,
    items: &'static [(&'static str, &'static str, &'static str)],
    prefix: Option<&'static str>,
    exports: usize,
    removal: Removal,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one export under a prefix ending in a separator, removed by the layout",
            bucket: "export-cleanup-prefixed",
            domain: "cleanup-two-items",
            items: &[("widget-1", "color", "red"), ("widget-2", "color", "blue")],
            prefix: Some("exports/"),
            exports: 1,
            removal: Removal::ByLayout,
        },
        Row {
            case: "one export under a prefix with no trailing separator, removed by listing",
            bucket: "export-cleanup-unseparated",
            domain: "cleanup-one-item",
            items: &[("only-item", "owner", "accounting")],
            prefix: Some("tokens"),
            exports: 1,
            removal: Removal::ByListing,
        },
        Row {
            case: "one export of an empty domain under a nested prefix, removed by the layout",
            bucket: "export-cleanup-nested",
            domain: "cleanup-empty",
            items: &[],
            prefix: Some("dumps/2026/q1/"),
            exports: 1,
            removal: Removal::ByLayout,
        },
        Row {
            case: "one export naming no key prefix at all, removed by listing",
            bucket: "export-cleanup-unprefixed",
            domain: "cleanup-unprefixed",
            items: &[("row-1", "owner", "a")],
            prefix: None,
            exports: 1,
            removal: Removal::ByListing,
        },
        Row {
            case: "two exports of one domain into one bucket and prefix, removed by listing",
            bucket: "export-cleanup-two-exports",
            domain: "cleanup-twice",
            items: &[("row-1", "owner", "a"), ("row-2", "owner", "b")],
            prefix: Some("exports/"),
            exports: 2,
            removal: Removal::ByListing,
        },
    ]
}

#[tokio::test]
async fn removing_an_exports_artifacts_lets_the_bucket_be_deleted() {
    let router = emulator();

    for (round, row) in rows().into_iter().enumerate() {
        let case = row.case;
        given_bucket(&router, case, row.bucket).await;
        given_domain(&router, case, row.domain, row.items).await;

        // Every export this bucket receives, each writing into a key space of its own.
        let mut spaces: Vec<String> = Vec::new();
        for export in 0..row.exports {
            let arn = started_export(&router, &row, &format!("cleanup-{round}-{export}")).await;
            let settled = poll_until_terminal(&router, case, &arn).await;
            assert_eq!(
                settled.get("exportStatus").and_then(Value::as_str),
                Some("SUCCEEDED"),
                "case {case:?}: an export whose data was written reaches SUCCEEDED, got \
                 {settled:?}"
            );
            spaces.push(key_space(row.prefix, &export_id_of(&arn), row.domain));
        }

        // What the bucket really holds, and what a client that follows the layout would go
        // and remove: the two have to be the same set, or the cleanup leaves something.
        let held: BTreeSet<String> = listed_keys(&router, case, row.bucket)
            .await
            .into_iter()
            .collect();
        let mut composed: BTreeSet<String> = BTreeSet::new();
        for space in &spaces {
            for artifact in METADATA_ARTIFACTS {
                composed.insert(format!("{space}{artifact}"));
            }
            for data in data_objects(&router, case, row.bucket, space).await {
                assert!(
                    data.starts_with(&format!("{space}data/")),
                    "case {case:?}: the data object {data:?} is keyed inside the data \
                     segment of {space:?}"
                );
                composed.insert(data);
            }
        }
        assert_eq!(
            held, composed,
            "case {case:?}: the objects the bucket holds are exactly the artifacts of the \
             layout, got {held:?}"
        );

        let removing: Vec<String> = match row.removal {
            Removal::ByLayout => composed.iter().cloned().collect(),
            Removal::ByListing => held.iter().cloned().collect(),
        };
        assert!(
            !removing.is_empty(),
            "case {case:?}: the export left artifacts to remove"
        );

        // While the bucket still holds an artifact the delete is REFUSED — and it is still
        // refused with one single artifact left, which is what reserves that refusal for a
        // bucket that really holds an object.
        refused_while_not_empty(&router, case, row.bucket).await;
        let (last, first) = removing
            .split_last()
            .expect("the artifacts the export wrote");
        for key in first {
            let (status, body) = s3(&router, "DELETE", &format!("/{}/{key}", row.bucket), &[]).await;
            assert_eq!(
                status, 204,
                "case {case:?}: the artifact {key:?} must be deletable, got {status} with \
                 {body:?}"
            );
        }
        refused_while_not_empty(&router, case, row.bucket).await;
        let (status, body) = s3(&router, "DELETE", &format!("/{}/{last}", row.bucket), &[]).await;
        assert_eq!(
            status, 204,
            "case {case:?}: the artifact {last:?} must be deletable, got {status} with {body:?}"
        );

        // Nothing is left, so the bucket's own delete is the modelled 204 with no body.
        let (status, body) = s3(&router, "DELETE", &format!("/{}", row.bucket), &[]).await;
        assert_eq!(
            status, 204,
            "case {case:?}: a bucket whose artifacts have all been deleted must be deleted, \
             got {status} with {body:?}"
        );
        assert!(
            body.is_empty(),
            "case {case:?}: the delete of a bucket answers no body, got {body:?}"
        );

        // And it is really gone: a read of it is answered as the bucket it no longer is.
        let (status, body) = s3(
            &router,
            "GET",
            &format!("/{}?list-type=2", row.bucket),
            &[],
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: the deleted bucket must be gone, got {status} with {body:?}"
        );
        assert!(
            body.contains("NoSuchBucket"),
            "case {case:?}: a read of the deleted bucket names NoSuchBucket, got {body:?}"
        );
    }
}

/// `PUT /<bucket>` with the location constraint a bucket outside `us-east-1` carries.
async fn given_bucket(router: &MultiServiceRouter, case: &str, bucket: &str) {
    let configuration = format!(
        "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
    );
    let (status, body) = s3(router, "PUT", &format!("/{bucket}"), configuration.as_bytes()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the export bucket must be created, got {status} with {body:?}"
    );
}

/// Create `domain` and write `items` into it over the 2009-04-15 API that owns them.
async fn given_domain(
    router: &MultiServiceRouter,
    case: &str,
    domain: &str,
    items: &[(&str, &str, &str)],
) {
    let (status, body) = sdb(router, &[("Action", "CreateDomain"), ("DomainName", domain)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the domain must be created, got {status} with {body}"
    );
    for (item, name, value) in items {
        let (status, body) = sdb(
            router,
            &[
                ("Action", "PutAttributes"),
                ("DomainName", domain),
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

/// Start an export of `row`'s domain into its bucket under its prefix with `client_token`,
/// and hand back the `exportArn` the service minted.
async fn started_export(router: &MultiServiceRouter, row: &Row, client_token: &str) -> String {
    let case = row.case;
    let mut request = json!({
        "domainName": row.domain,
        "s3Bucket": row.bucket,
        "clientToken": client_token,
    });
    if let Some(prefix) = row.prefix {
        request["s3KeyPrefix"] = json!(prefix);
    }
    let (status, accepted) = simpledbv2(router, "StartDomainExport", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the export must be accepted, got {status} with {accepted:?}"
    );
    accepted
        .get("exportArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the start answers an exportArn, got {accepted:?}"))
        .to_string()
}

/// Every key `bucket` holds, as `ListObjectsV2` reports them.
async fn listed_keys(router: &MultiServiceRouter, case: &str, bucket: &str) -> Vec<String> {
    let (status, body) = s3(router, "GET", &format!("/{bucket}?list-type=2"), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the export bucket must be listable, got {status} with {body:?}"
    );
    body.split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split("</Key>").next())
        .map(str::to_string)
        .collect()
}

/// The data objects of the export whose key space is `space`, as the manifest file that
/// export wrote names them — which is how a client learns which objects carry the items.
async fn data_objects(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    space: &str,
) -> Vec<String> {
    let key = format!("{space}manifest-file.json");
    let (status, listing) = s3(router, "GET", &format!("/{bucket}/{key}"), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the manifest file {key:?} must be readable, got {status} with \
         {listing:?}"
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
    assert!(
        !named.is_empty(),
        "case {case:?}: the manifest file enumerates the export's data objects, got {listing:?}"
    );
    named
}

/// The delete of `bucket` while it still holds an artifact: refused 409, with the code
/// Amazon S3 publishes for that condition, and the bucket left where it is.
async fn refused_while_not_empty(router: &MultiServiceRouter, case: &str, bucket: &str) {
    let (status, body) = s3(router, "DELETE", &format!("/{bucket}"), &[]).await;
    assert_eq!(
        status, 409,
        "case {case:?}: a bucket that still holds an artifact must not be deleted, got \
         {status} with {body:?}"
    );
    assert!(
        body.contains(BUCKET_NOT_EMPTY),
        "case {case:?}: the refusal names {BUCKET_NOT_EMPTY}, got {body:?}"
    );
    let (status, listing) = s3(router, "GET", &format!("/{bucket}?list-type=2"), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the refused delete leaves the bucket in place, got {status} with \
         {listing:?}"
    );
}
