// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHAT a `Task` state whose `Resource` names an S3 operation
//! through the AWS SDK integration family reports as its result, driven over both
//! services' own wire protocols through the production `MultiServiceRouter` with Step
//! Functions, S3 and IAM mounted on ONE engine.
//!
//! The rule under test: the result of an `arn:aws:states:::aws-sdk:<service>:<action>`
//! task is the invoked operation's OWN output members, read off the answer that
//! service's handler gave — wherever the operation binds each of them (the body, whether
//! that body is the output's own document, a payload member or the object's bytes, and
//! each header) — and each member is reported as the value the invoked model TYPES it
//! as: a count and a size as numbers, a flag as a boolean, a list as a list however many
//! entries the answer carried, an instant as the date-time it names.
//!
//! The rows span what the rule generalises over: how many entries the answer carries
//! (none, one, several — the shapes an XML document's list takes, wrapped and
//! flattened), whether the page stopped short, which parameters narrowed the call, how
//! large the object is, and what the key looks like.
//!
//! The harness is `crate::map_result_writer`'s `Chain`, as
//! `crate::s3_sdk_task_integration` uses it: `tests/all/main.rs` is this binary's crate
//! root, so this suite drives the same three services through it.

use serde_json::{json, Value};

use crate::map_result_writer::{every_action, Chain, BUCKET};

/// A definition whose one `Task` state makes `resource`'s call with `parameters` and
/// ends with whatever it answered.
fn calling(resource: &str, parameters: Value) -> Value {
    json!({
        "StartAt": "Call",
        "States": {
            "Call": {
                "Type": "Task",
                "Resource": resource,
                "Parameters": parameters,
                "End": true,
            },
        },
    })
}

/// Run one `aws-sdk:s3:<action>` task with `parameters` and report the document its
/// result carries, requiring the execution to have SUCCEEDED.
async fn answered(chain: &Chain, named: &str, action: &str, parameters: Value, case: &str) -> Value {
    let role_arn = chain.role(&format!("{named}Role"), &every_action()).await;
    let definition = calling(&format!("arn:aws:states:::aws-sdk:s3:{action}"), parameters);
    let machine = chain.machine(named, &definition, &role_arn).await;
    let (_execution, described) = chain.ran(&machine, &json!({}), case).await;
    assert_eq!(
        described.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected the '{action}' call to be made and SUCCEED, got {described:?}"
    );
    described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| {
            serde_json::from_str(text)
                .unwrap_or_else(|error| panic!("case {case:?}: the output is JSON: {error}"))
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected an output in {described:?}"))
}

/// The entries one listing's result carries under `Contents`, as the list that member is:
/// a listing that carried none carries no member at all, which is the empty list of
/// entries.
fn entries(listing: &Value, case: &str) -> Vec<Value> {
    match listing.get("Contents") {
        None => Vec::new(),
        Some(Value::Array(entries)) => entries.clone(),
        Some(other) => panic!(
            "case {case:?}: expected 'Contents' to be the list the model types it as, got {other}"
        ),
    }
}

/// One row of the listing table: how many objects the bucket holds, the parameters the
/// task narrows the listing with, and what the page must then report.
struct ListingRow {
    case: &'static str,
    /// The objects stored before the call, as (key, what it holds).
    stored: &'static [(&'static str, &'static str)],
    /// The members the task's `Parameters` carry beside the bucket.
    narrowed: fn() -> Value,
    /// The keys the page must list, in the order it lists them.
    keys: &'static [&'static str],
    /// Whether the page must report itself truncated.
    truncated: bool,
    /// The prefixes the page must roll up.
    prefixes: &'static [&'static str],
}

/// A `listObjectsV2` task reports the LISTING's own output members: `Contents` as the
/// list of the entries the page carried, each entry's `Size` as the number of bytes the
/// object holds, `KeyCount` as the number of entries, `IsTruncated` as the flag it is,
/// `Name` as the bucket and `CommonPrefixes` as the list of what the delimiter rolled up.
///
/// The rows differ along what the rule generalises over: a bucket holding nothing, one
/// object (the shape an XML flattened list takes for ONE entry), several objects, a page
/// bounded short of them, a prefix that selects some of them, and a delimiter that rolls
/// keys up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listing_task_answers_the_listings_own_output_members() {
    let rows: &[ListingRow] = &[
        ListingRow {
            case: "a bucket holding nothing",
            stored: &[],
            narrowed: || json!({}),
            keys: &[],
            truncated: false,
            prefixes: &[],
        },
        ListingRow {
            case: "one object, whose document carries one entry element",
            stored: &[("only.txt", "one")],
            narrowed: || json!({}),
            keys: &["only.txt"],
            truncated: false,
            prefixes: &[],
        },
        ListingRow {
            case: "three objects, in ascending byte order",
            stored: &[("a.txt", "a"), ("b.txt", "bb"), ("c.txt", "ccc")],
            narrowed: || json!({}),
            keys: &["a.txt", "b.txt", "c.txt"],
            truncated: false,
            prefixes: &[],
        },
        ListingRow {
            case: "a page bounded short of what the bucket holds",
            stored: &[("a.txt", "a"), ("b.txt", "bb")],
            narrowed: || json!({ "MaxKeys": 1 }),
            keys: &["a.txt"],
            truncated: true,
            prefixes: &[],
        },
        ListingRow {
            case: "a prefix that selects some of the keys",
            stored: &[("logs/one", "1"), ("logs/two", "22"), ("other", "o")],
            narrowed: || json!({ "Prefix": "logs/" }),
            keys: &["logs/one", "logs/two"],
            truncated: false,
            prefixes: &[],
        },
        ListingRow {
            case: "a delimiter that rolls one prefix up",
            stored: &[("folder/one", "1"), ("folder/two", "22"), ("top", "t")],
            narrowed: || json!({ "Delimiter": "/" }),
            keys: &["top"],
            truncated: false,
            prefixes: &["folder/"],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let chain = Chain::new();
        chain.bucket(BUCKET).await;
        for (key, held) in row.stored {
            chain.object(key, held).await;
        }
        let mut parameters = json!({ "Bucket": BUCKET });
        let Value::Object(narrowed) = (row.narrowed)() else {
            panic!("case {case:?}: the narrowing members are an object")
        };
        for (member, value) in narrowed {
            parameters[member] = value;
        }
        let listing = answered(
            &chain,
            &format!("sdk-listing-{index}"),
            "listObjectsV2",
            parameters,
            case,
        )
        .await;

        let carried = entries(&listing, case);
        let keys: Vec<&str> = carried
            .iter()
            .map(|entry| {
                entry
                    .get("Key")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("case {case:?}: an entry carries its Key, got {entry}"))
            })
            .collect();
        assert_eq!(
            keys, row.keys,
            "case {case:?}: expected the page to list {:?}, got {keys:?} out of {listing}",
            row.keys
        );
        // `KeyCount` is "the number of keys returned with this request", a count the model
        // types as a number: it counts each entry and each rolled-up prefix once.
        assert_eq!(
            listing.get("KeyCount").and_then(Value::as_u64),
            Some((row.keys.len() + row.prefixes.len()) as u64),
            "case {case:?}: expected KeyCount as the number it is, got {:?} out of {listing}",
            listing.get("KeyCount")
        );
        assert_eq!(
            listing.get("IsTruncated").and_then(Value::as_bool),
            Some(row.truncated),
            "case {case:?}: expected IsTruncated as the flag it is, got {:?} out of {listing}",
            listing.get("IsTruncated")
        );
        assert_eq!(
            listing.get("Name").and_then(Value::as_str),
            Some(BUCKET),
            "case {case:?}: Name is the bucket the call was made on, got {listing}"
        );
        // A truncated page owes the token that resumes it; an untruncated one owes none.
        let next = listing
            .get("NextContinuationToken")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            !next.is_empty(),
            row.truncated,
            "case {case:?}: a truncated page carries the token that resumes it, got {listing}"
        );
        // Every entry's own members are the listing's: the size of the object stored at
        // that key, as the number of bytes it holds, and the entity tag beside it.
        for entry in &carried {
            let key = entry.get("Key").and_then(Value::as_str).unwrap_or_default();
            let held = row
                .stored
                .iter()
                .find(|(stored, _)| *stored == key)
                .map(|(_, held)| *held)
                .unwrap_or_else(|| panic!("case {case:?}: the page listed an unwritten key {key:?}"));
            assert_eq!(
                entry.get("Size").and_then(Value::as_u64),
                Some(held.len() as u64),
                "case {case:?}, key {key:?}: expected Size as the number of bytes stored, got \
                 {entry}"
            );
            assert!(
                entry
                    .get("ETag")
                    .and_then(Value::as_str)
                    .is_some_and(|tag| !tag.is_empty()),
                "case {case:?}, key {key:?}: the entry carries the object's entity tag, got {entry}"
            );
            assert!(
                entry
                    .get("LastModified")
                    .and_then(Value::as_str)
                    .is_some_and(instant),
                "case {case:?}, key {key:?}: the entry carries when the object was last \
                 modified, got {entry}"
            );
        }
        // What the delimiter rolled up is the list of prefixes, each under its own member.
        let rolled: Vec<&str> = listing
            .get("CommonPrefixes")
            .and_then(Value::as_array)
            .map(|prefixes| {
                prefixes
                    .iter()
                    .filter_map(|prefix| prefix.get("Prefix").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            rolled, row.prefixes,
            "case {case:?}: expected the rolled-up prefixes {:?}, got {rolled:?} out of {listing}",
            row.prefixes
        );
    }
}

/// Whether `text` is an instant written in the date-time form, which is how a result
/// carries one.
fn instant(text: &str) -> bool {
    ::aws_smithy_types::DateTime::from_str(text, ::aws_smithy_types::date_time::Format::DateTime)
        .is_ok()
}

/// A `listBuckets` task reports that listing's own output members, whose `Buckets` is a
/// WRAPPED list — its entries sit under the element the list's member names — so the
/// result carries the list of the account's buckets however many of them there are, each
/// entry the bucket's own members.
///
/// The rows differ along how many buckets the account holds when the call is made: one
/// (the shape a wrapped list takes for a single entry) and several.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bucket_listing_task_answers_the_wrapped_list_of_buckets() {
    // (case, the buckets the account holds)
    let rows: &[(&str, &[&str])] = &[
        ("one bucket", &[BUCKET]),
        ("three buckets", &[BUCKET, "listed-second", "listed-third"]),
    ];

    for (index, (case, buckets)) in rows.iter().enumerate() {
        let chain = Chain::new();
        for bucket in *buckets {
            chain.bucket(bucket).await;
        }
        let listing = answered(
            &chain,
            &format!("sdk-buckets-{index}"),
            "listBuckets",
            json!({}),
            case,
        )
        .await;
        let carried = listing
            .get("Buckets")
            .and_then(Value::as_array)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected 'Buckets' to be the list it is, got {listing}")
            });
        let mut named: Vec<&str> = carried
            .iter()
            .filter_map(|bucket| bucket.get("Name").and_then(Value::as_str))
            .collect();
        named.sort_unstable();
        let mut expected: Vec<&str> = buckets.to_vec();
        expected.sort_unstable();
        assert_eq!(
            named, expected,
            "case {case:?}: expected the buckets the account holds, got {listing}"
        );
        for bucket in carried {
            assert!(
                bucket
                    .get("CreationDate")
                    .and_then(Value::as_str)
                    .is_some_and(instant),
                "case {case:?}: an entry carries when the bucket was created, got {bucket}"
            );
        }
    }
}

/// A `headObject` task reports the object's METADATA members: `ContentLength` as the
/// number of bytes the object holds, `ETag` as the entity tag the store computed,
/// `LastModified` as the instant it names, and `AcceptRanges` as the text it is — and the
/// entity tag it reports is the one the same bucket's listing reports for that key, so
/// both reads answer the one stored object.
///
/// The rows differ along how large the object is (empty, one byte, a few kilobytes) and
/// what its key looks like (a plain name, a nested one, one carrying punctuation).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_head_object_task_answers_the_objects_metadata_members() {
    let large = "p".repeat(4096);
    // (case, the key, what the object holds)
    let rows: &[(&str, &str, &str)] = &[
        ("an empty object", "head/empty", ""),
        ("one byte", "head/one", "x"),
        ("a nested key", "head/nested/deeper/object.json", "{\"id\":7}"),
        ("a key carrying punctuation", "head/dotted.name-v2", "punctuated"),
        ("a few kilobytes", "head/large", large.as_str()),
    ];

    let chain = Chain::new();
    chain.bucket(BUCKET).await;
    for (_, key, held) in rows {
        chain.object(key, held).await;
    }
    let listing = answered(
        &chain,
        "sdk-head-listing",
        "listObjectsV2",
        json!({ "Bucket": BUCKET }),
        "the bucket the heads are taken of",
    )
    .await;
    let listed = entries(&listing, "the bucket the heads are taken of");

    for (index, (case, key, held)) in rows.iter().enumerate() {
        let metadata = answered(
            &chain,
            &format!("sdk-head-{index}"),
            "headObject",
            json!({ "Bucket": BUCKET, "Key": key }),
            case,
        )
        .await;
        assert_eq!(
            metadata.get("ContentLength").and_then(Value::as_u64),
            Some(held.len() as u64),
            "case {case:?}: expected ContentLength as the number of bytes the object holds, got \
             {metadata}"
        );
        assert!(
            metadata
                .get("LastModified")
                .and_then(Value::as_str)
                .is_some_and(instant),
            "case {case:?}: expected LastModified as the instant it names, got {metadata}"
        );
        assert_eq!(
            metadata.get("AcceptRanges").and_then(Value::as_str),
            Some("bytes"),
            "case {case:?}: expected the text the answer's header carried, got {metadata}"
        );
        // A HEAD answers no body at all: its output is the headers alone, so no member of
        // a read's payload is reported for it.
        assert!(
            metadata.get("Body").is_none(),
            "case {case:?}: a HEAD carries no body, got {metadata}"
        );
        // The entity tag the HEAD reports is the one the listing reports for the same
        // key: two operations reading the one stored object.
        let tag = metadata.get("ETag").and_then(Value::as_str);
        let listed_tag = listed
            .iter()
            .find(|entry| entry.get("Key").and_then(Value::as_str) == Some(*key))
            .and_then(|entry| entry.get("ETag").and_then(Value::as_str));
        assert_eq!(
            tag, listed_tag,
            "case {case:?}: expected the entity tag the listing reports for {key:?}, got {tag:?} \
             beside {listed_tag:?}"
        );
    }
}

/// A `copyObject` task really copies the object and reports the COPY's own output
/// members: `CopyObjectResult` is the document the answer's body carries, with the new
/// object's `ETag` and the instant it was last modified in it.
///
/// Proved by reading the copy back: through S3's own `GetObject`, so the bytes are the
/// ones S3 holds, and through a `headObject` task, so the copy is an object the API
/// reports — the entity tag that HEAD answers being the one the copy's own result
/// carried.
///
/// The rows differ along what the source holds and what the two keys look like: a plain
/// name, a nested one, and a copy made within one prefix.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_object_task_copies_the_object_and_answers_its_result() {
    // (case, the source key, what it holds, the key the copy is written to)
    let rows: &[(&str, &str, &str, &str)] = &[
        ("a plain name", "copy/source", "the source bytes", "copy/made"),
        (
            "a document under a nested key",
            "copy/nested/source.json",
            "{\"id\":7,\"ok\":true}",
            "copy/elsewhere/made.json",
        ),
        (
            "a copy within one prefix",
            "copy/same-prefix/a",
            "a",
            "copy/same-prefix/b",
        ),
        ("an empty object", "copy/empty", "", "copy/empty-made"),
    ];

    let chain = Chain::new();
    chain.bucket(BUCKET).await;
    for (index, (case, source, held, destination)) in rows.iter().enumerate() {
        chain.object(source, held).await;
        let copied = answered(
            &chain,
            &format!("sdk-copy-{index}"),
            "copyObject",
            json!({
                "Bucket": BUCKET,
                "Key": destination,
                "CopySource": format!("{BUCKET}/{source}"),
            }),
            case,
        )
        .await;
        let result = copied
            .get("CopyObjectResult")
            .unwrap_or_else(|| panic!("case {case:?}: expected a CopyObjectResult in {copied}"));
        let tag = result.get("ETag").and_then(Value::as_str);
        assert!(
            tag.is_some_and(|tag| !tag.is_empty()),
            "case {case:?}: the result carries the copy's entity tag, got {result}"
        );
        assert!(
            result
                .get("LastModified")
                .and_then(Value::as_str)
                .is_some_and(instant),
            "case {case:?}: the result carries when the copy was last modified, got {result}"
        );
        // The copy is an object S3 really holds, with the source's own bytes...
        assert_eq!(
            chain.stored(destination).await.as_deref(),
            Some(*held),
            "case {case:?}: expected the copy to hold the source's bytes"
        );
        // ...and the source is still there, a copy being no move.
        assert_eq!(
            chain.stored(source).await.as_deref(),
            Some(*held),
            "case {case:?}: expected the source to be left as it was"
        );
        // ...and a HEAD of the copy answers the entity tag the copy's result carried.
        let metadata = answered(
            &chain,
            &format!("sdk-copy-head-{index}"),
            "headObject",
            json!({ "Bucket": BUCKET, "Key": destination }),
            case,
        )
        .await;
        assert_eq!(
            (
                metadata.get("ETag").and_then(Value::as_str),
                metadata.get("ContentLength").and_then(Value::as_u64),
            ),
            (tag, Some(held.len() as u64)),
            "case {case:?}: expected the copy's own tag and length, got {metadata}"
        );
    }
}

/// One state machine lists a bucket, heads the object its listing named and copies it,
/// each state reading the member the state before it reported: the listing's count is
/// compared as the NUMBER it is, the key it carried addresses the HEAD, and the copy's
/// own result is read back by a listing that then names both objects.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workflow_reads_the_members_each_s3_task_reported() {
    let chain = Chain::new();
    chain.bucket(BUCKET).await;
    let role_arn = chain.role("SdkChainRole", &every_action()).await;
    chain.object("chain/source", "{\"id\":7}").await;
    let definition = json!({
        "StartAt": "List",
        "States": {
            "List": {
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:listObjectsV2",
                "Parameters": { "Bucket": BUCKET, "Prefix": "chain/" },
                "ResultPath": "$.listed",
                "Next": "One",
            },
            // The count is compared as a number, which is what reporting `KeyCount` as
            // the figure the model types it as is for.
            "One": {
                "Type": "Choice",
                "Choices": [{
                    "Variable": "$.listed.KeyCount",
                    "NumericEquals": 1,
                    "Next": "Head",
                }],
                "Default": "Unexpected",
            },
            "Head": {
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:headObject",
                "Parameters": { "Bucket": BUCKET, "Key.$": "$.listed.Contents[0].Key" },
                "ResultPath": "$.head",
                "Next": "Copy",
            },
            "Copy": {
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:copyObject",
                "Parameters": {
                    "Bucket": BUCKET,
                    "Key": "chain/copy",
                    // The bucket and the key the LISTING reported, which is what names
                    // the object this copy is made from.
                    "CopySource.$":
                        "States.Format('{}/{}', $.listed.Name, $.listed.Contents[0].Key)",
                },
                "ResultPath": "$.copied",
                "Next": "Again",
            },
            "Again": {
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:listObjectsV2",
                "Parameters": { "Bucket": BUCKET, "Prefix": "chain/" },
                "ResultPath": "$.again",
                "End": true,
            },
            "Unexpected": {
                "Type": "Fail",
                "Error": "ListingNotRead",
                "Cause": "the listing's own count was not read as a number",
            },
        },
    });
    let machine = chain.machine("sdk-chain", &definition, &role_arn).await;
    let case = "a listing, a head of what it named, a copy and a listing again";
    let (_execution, described) = chain.ran(&machine, &json!({}), case).await;
    assert_eq!(
        described.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected SUCCEEDED, got {described:?}"
    );
    let output: Value = described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).expect("the output is JSON"))
        .unwrap_or_else(|| panic!("case {case:?}: expected an output in {described:?}"));
    assert_eq!(
        output.pointer("/head/ContentLength").and_then(Value::as_u64),
        Some(8),
        "case {case:?}: the HEAD was taken of the key the listing named, got {output}"
    );
    assert!(
        output.pointer("/copied/CopyObjectResult/ETag").is_some(),
        "case {case:?}: the copy reported its own result, got {output}"
    );
    assert_eq!(
        output.pointer("/again/KeyCount").and_then(Value::as_u64),
        Some(2),
        "case {case:?}: the listing after the copy counts both objects, got {output}"
    );
}
