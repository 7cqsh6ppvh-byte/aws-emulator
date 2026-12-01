// SPDX-License-Identifier: CC0-1.0

//! A result object a SERVICE writes into a bucket is one Amazon S3 holds like any other:
//! the listing of the address the writing service reported shows it, a read serves it with
//! the facts every written object carries, and the bucket cannot be deleted until it is
//! gone.
//!
//! RULE: an object an emulated service writes on a caller's behalf is recorded in the ONE
//! object index of the bucket, at the address that service reports for it and with the
//! facts a client's own write records — so every reader of the bucket sees the same object.
//! For a Clean Rooms protected query that address is the key prefix of the result
//! configuration in effect, partitioned by the collaboration the query ran in, then the
//! query's own id; the object is NAMED as a part of the write that produced it
//! (`part-<task>-<write id>-c000.<format extension>`, the name a distributed write leaves
//! behind), and it carries the media type the object store records for a write that names
//! none. A client that enumerates that folder therefore finds it (`KeyCount` 1 and one
//! `Contents` entry carrying `Size`, `StorageClass` and the stored full-object checksum), a
//! client that drains the bucket by deleting the keys the listing returned empties it, and
//! `DeleteBucket` answers 204 once it has — while a bucket that still holds the key is
//! refused 409 `BucketNotEmpty` naming that bucket.
//!
//! The table varies the FORM of the configured prefix — the membership's default, a nested
//! per-call one, one carrying a `name=value` segment of its own, and the empty one
//! `KeyPrefix` allows at `length 0..512` — because the rule holds for whatever the
//! configured prefix looks like. For every row the listing prefix and the deletes are built
//! from what the CALL configured and from the ids the services minted, never from the key
//! the emulator happened to write, so an object written one segment away from the address
//! the query reports fails the suite.
//!
//! Clean Rooms writes the object, Glue holds the catalog its relations resolve in and
//! Amazon S3 holds both the queried data and the result object, so the suite lives here,
//! mounted on ONE engine exactly as `core/router/src/lib.rs` mounts them.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cleanrooms_awsbastioncontrolplaneservicelambda::state as cleanrooms_state;
use service_com_amazonaws_s3_amazons3::state as s3_state;

use crate::cleanrooms_protected_query_execution::{
    emulator, given_association, given_bucket, given_membership, given_object, given_table, glue,
    ran_with, s3, Exposed, DATABASE, DATA_BUCKET, RESULTS_BUCKET, RESULT_PREFIX,
};

/// The region every call here is signed for, which is also the routing key — the one the
/// shared harness signs for.
const REGION: &str = "us-west-2";

/// The statement every row submits: a DISTINCT join of the two associated relations, which
/// is what a `list` analysis rule admits.
const JOIN: &str = "SELECT DISTINCT rows_assoc.id, rows_assoc.value, labels_assoc.label \
                    FROM rows_assoc JOIN labels_assoc \
                    ON rows_assoc.joinkey = labels_assoc.joinkey";

/// The `ResultFormat` the rows ask for (shape `ResultFormat`: CSV | PARQUET).
const RESULT_FORMAT_CSV: &str = "CSV";

/// What a listing reports for an object stored with no storage class of its own
/// (`Object$StorageClass`), and the full-object checksum every write of this object store
/// records (`Object$ChecksumAlgorithm` / `$ChecksumType`).
const STANDARD_STORAGE_CLASS: &str = "STANDARD";
const FULL_OBJECT_CHECKSUM_ALGORITHM: &str = "CRC64NVME";
const FULL_OBJECT_CHECKSUM_TYPE: &str = "FULL_OBJECT";

/// The code and the sentence Amazon S3 refuses the delete of a bucket that still holds
/// something with.
const BUCKET_NOT_EMPTY_CODE: &str = "BucketNotEmpty";
const BUCKET_NOT_EMPTY_MESSAGE: &str = "The bucket you tried to delete is not empty";

/// One row: where the result configuration comes from, which bucket and `keyPrefix` it
/// names.
struct Row<'case> {
    case: &'case str,
    /// `true` when the call carries its own `resultConfiguration`; `false` leaves the
    /// membership's stored `defaultResultConfiguration` in effect.
    per_call: bool,
    bucket: &'case str,
    /// The `keyPrefix` that configuration names — the one the client computes the result
    /// address from.
    configured_prefix: &'case str,
}

/// The text of the first `<element>` of `document`, or `None` when it carries none.
fn element(document: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let tail = document.split_once(&open)?.1;
    Some(tail.split_once(&close)?.0.to_string())
}

/// Every `<Contents>` entry of a `ListBucketResult`, as its own XML fragment.
fn contents(document: &str) -> Vec<String> {
    document
        .split("<Contents>")
        .skip(1)
        .filter_map(|tail| {
            tail.split_once("</Contents>")
                .map(|(entry, _)| entry.to_string())
        })
        .collect()
}

/// The folder the results of the query `query_id` go under, as the CLIENT computes it: the
/// prefix its configuration named, partitioned by the collaboration the query ran in, then
/// the query's own id. A configuration naming no folder of its own leaves the partition as
/// the whole prefix.
fn result_folder(configured_prefix: &str, collaboration_id: &str, query_id: &str) -> String {
    let partition = format!(
        "{}={collaboration_id}",
        cleanrooms_state::RESULT_COLLABORATION_PARTITION
    );
    match configured_prefix.trim_end_matches('/') {
        "" => format!("{partition}/{query_id}/"),
        prefix => format!("{prefix}/{partition}/{query_id}/"),
    }
}

/// Whether `name` is the name of one PART of a write: `part-<5 digits>-<36-character write
/// id>-c000.<extension>`.
fn is_part_name(name: &str, extension: &str) -> bool {
    let Some(rest) = name.strip_prefix(cleanrooms_state::RESULT_PART_NAME_PREFIX) else {
        return false;
    };
    let suffix = format!("{}.{extension}", cleanrooms_state::RESULT_PART_NAME_SUFFIX);
    let Some(rest) = rest.strip_suffix(&suffix) else {
        return false;
    };
    let Some((task, write_id)) = rest.split_once('-') else {
        return false;
    };
    task.len() == 5
        && task.chars().all(|digit| digit.is_ascii_digit())
        && write_id.len() == 36
        && write_id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// `GET /{bucket}?list-type=2&prefix=<prefix>` as the document it answered, with the prefix
/// percent-encoded the way a client sends a query value.
async fn listing(router: &MultiServiceRouter, case: &str, bucket: &str, prefix: &str) -> String {
    let encoded = prefix.replace('=', "%3D").replace('/', "%2F");
    let (status, body) = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={encoded}"),
        &[],
    )
    .await;
    let document = String::from_utf8_lossy(&body).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: the listing of {prefix:?} must succeed, got {status} with {document}"
    );
    document
}

/// Every key the listing of `prefix` returned — what a client that drains a bucket deletes.
async fn listed_keys(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> Vec<String> {
    let document = listing(router, case, bucket, prefix).await;
    contents(&document)
        .iter()
        .filter_map(|entry| element(entry, "Key"))
        .collect()
}

/// The buckets, catalog tables, collaboration and associations every row runs over:
/// `(membership id, collaboration id)`.
async fn given_catalog(
    router: &MultiServiceRouter,
    case: &str,
    buckets: &[&str],
) -> (String, String) {
    given_bucket(router, case, DATA_BUCKET).await;
    for bucket in buckets {
        given_bucket(router, case, bucket).await;
    }
    given_object(
        router,
        case,
        DATA_BUCKET,
        "rows/rows.csv",
        "id,value,joinkey\n1,10,A\n2,20,B\n",
    )
    .await;
    given_object(
        router,
        case,
        DATA_BUCKET,
        "labels/labels.csv",
        "joinkey,label\nA,alpha\nB,beta\n",
    )
    .await;
    glue(
        router,
        case,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    given_table(
        router,
        case,
        "rows",
        "rows",
        &[("id", "int"), ("value", "int"), ("joinkey", "string")],
    )
    .await;
    given_table(
        router,
        case,
        "labels",
        "labels",
        &[("joinkey", "string"), ("label", "string")],
    )
    .await;
    let (membership_id, collaboration_id) = given_membership(router, case).await;
    given_association(
        router,
        case,
        &membership_id,
        &Exposed {
            table: "rows",
            alias: "rows_assoc",
            allowed_columns: &["id", "value", "joinkey"],
            join_columns: &["joinkey"],
            list_columns: &["id", "value"],
        },
    )
    .await;
    given_association(
        router,
        case,
        &membership_id,
        &Exposed {
            table: "labels",
            alias: "labels_assoc",
            allowed_columns: &["joinkey", "label"],
            join_columns: &["joinkey"],
            list_columns: &["label"],
        },
    )
    .await;
    (membership_id, collaboration_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_written_result_object_is_listed_drained_and_lets_its_bucket_be_deleted() {
    let router = emulator();
    // One bucket per row, so a row's teardown cannot decide another row's.
    let rows = [
        Row {
            case: "the membership's default configuration and its own prefix",
            per_call: false,
            bucket: RESULTS_BUCKET,
            configured_prefix: RESULT_PREFIX,
        },
        Row {
            case: "a per-call configuration naming a nested prefix",
            per_call: true,
            bucket: "cleanrooms-index-nested",
            configured_prefix: "exports/day=1/",
        },
        Row {
            case: "a per-call configuration whose prefix carries a name=value segment",
            per_call: true,
            bucket: "cleanrooms-index-partitioned",
            configured_prefix: "results/tenant=acme",
        },
        Row {
            // `KeyPrefix` is `length 0..512`, so the empty prefix is one a call may name.
            case: "a per-call configuration whose prefix is the empty one",
            per_call: true,
            bucket: "cleanrooms-index-bare",
            configured_prefix: "",
        },
    ];
    let buckets: Vec<&str> = rows.iter().map(|row| row.bucket).collect();
    let (membership_id, collaboration_id) = given_catalog(&router, "setup", &buckets).await;

    for row in &rows {
        let case = row.case;
        let configuration = row.per_call.then(|| {
            json!({
                "outputConfiguration": {
                    "s3": {
                        "resultFormat": RESULT_FORMAT_CSV,
                        "bucket": row.bucket,
                        "keyPrefix": row.configured_prefix,
                    },
                },
            })
        });
        let query = ran_with(&router, case, &membership_id, JOIN, configuration.as_ref()).await;
        assert_eq!(
            query["status"].as_str(),
            Some("SUCCESS"),
            "case {case:?}: a statement the analysis rules admit succeeds, got {query}"
        );
        let query_id = query["id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no protectedQuery.id in {query}"))
            .to_string();

        // The address the CLIENT computes from what it configured and the ids the services
        // minted, and the one the service reports: the same, or the client cannot find what
        // was written for it.
        let folder = result_folder(row.configured_prefix, &collaboration_id, &query_id);
        let location = format!("s3://{}/{folder}", row.bucket);
        assert_eq!(
            query["result"]["output"]["s3"]["location"].as_str(),
            Some(location.as_str()),
            "case {case:?}: expected the result location {location:?}, got {query}"
        );
        assert_eq!(
            query["resultConfiguration"]["outputConfiguration"]["s3"]["keyPrefix"].as_str(),
            folder.strip_suffix(&format!("{query_id}/")).map(|prefix| {
                prefix.trim_end_matches('/')
            }),
            "case {case:?}: the reported prefix is the one the results went under, got {query}"
        );

        // The bucket's listing under that address holds exactly the one object the run
        // wrote, with the fields a listed object carries.
        let document = listing(&router, case, row.bucket, &folder).await;
        let entries = contents(&document);
        assert_eq!(
            entries.len(),
            1,
            "case {case:?}: the run wrote one object under {folder:?}, got {document}"
        );
        assert_eq!(
            element(&document, "KeyCount"),
            Some("1".to_string()),
            "case {case:?}: the listing counts the keys it returned, got {document}"
        );
        let entry = entries[0].clone();
        let key =
            element(&entry, "Key").unwrap_or_else(|| panic!("case {case:?}: no Key in {entry}"));
        let name = key
            .strip_prefix(&folder)
            .unwrap_or_else(|| panic!("case {case:?}: {key:?} is not under {folder:?}"));
        assert!(
            is_part_name(name, "csv"),
            "case {case:?}: expected a part of the write under {folder:?}, got {name:?}"
        );
        assert_eq!(
            element(&entry, "StorageClass"),
            Some(STANDARD_STORAGE_CLASS.to_string()),
            "case {case:?}: an object stored under no storage class is STANDARD, got {entry}"
        );
        assert_eq!(
            element(&entry, "ChecksumAlgorithm"),
            Some(FULL_OBJECT_CHECKSUM_ALGORITHM.to_string()),
            "case {case:?}: the listing reports the checksum the write recorded, got {entry}"
        );
        assert_eq!(
            element(&entry, "ChecksumType"),
            Some(FULL_OBJECT_CHECKSUM_TYPE.to_string()),
            "case {case:?}: the listing reports the checksum type recorded, got {entry}"
        );
        assert!(
            element(&entry, "ETag").is_some_and(|etag| !etag.is_empty()),
            "case {case:?}: a listed object carries the ETag of its bytes, got {entry}"
        );
        assert!(
            element(&entry, "LastModified").is_some_and(|at| !at.is_empty()),
            "case {case:?}: a listed object carries the instant it was written, got {entry}"
        );

        // The folder is enumerated by the part names too, which is how a client that knows
        // the layout reads the results back.
        let by_part_name = listed_keys(
            &router,
            case,
            row.bucket,
            &format!("{folder}{}", cleanrooms_state::RESULT_PART_NAME_PREFIX),
        )
        .await;
        assert_eq!(
            by_part_name,
            vec![key.clone()],
            "case {case:?}: the parts of the write are listed under their own prefix, got \
             {by_part_name:?}"
        );

        // BACKED: the object store serves those very bytes at the listed key, with the
        // media type it records for a write that named none, and the Size the listing
        // reported is their length.
        let (status, body) = s3(&router, "GET", &format!("/{}/{key}", row.bucket), &[]).await;
        assert_eq!(
            status,
            200,
            "case {case:?}: the result object {key:?} must be served, got {status} with {}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(
            element(&entry, "Size"),
            Some(body.len().to_string()),
            "case {case:?}: the listed size is the length of the bytes served, got {entry}"
        );
        let text = String::from_utf8_lossy(&body).to_string();
        assert!(
            text.starts_with("id,value,label"),
            "case {case:?}: the result names the columns the statement selected, got {text:?}"
        );

        // A bucket that still holds that key is refused, naming the bucket and the
        // condition — the refusal is about what the bucket holds, so the listing above and
        // this delete cannot disagree.
        let (status, refused) = s3(&router, "DELETE", &format!("/{}", row.bucket), &[]).await;
        let refusal = String::from_utf8_lossy(&refused).to_string();
        assert_eq!(
            status, 409,
            "case {case:?}: a bucket still holding the result object is refused, got {status} \
             with {refusal}"
        );
        assert_eq!(
            element(&refusal, "Code"),
            Some(BUCKET_NOT_EMPTY_CODE.to_string()),
            "case {case:?}: unexpected refusal code, got {refusal}"
        );
        assert_eq!(
            element(&refusal, "Message"),
            Some(BUCKET_NOT_EMPTY_MESSAGE.to_string()),
            "case {case:?}: unexpected refusal message, got {refusal}"
        );
        assert_eq!(
            element(&refusal, "BucketName").as_deref(),
            Some(row.bucket),
            "case {case:?}: the refusal names the bucket it is about, got {refusal}"
        );

        // Draining the bucket the way a client does — delete every key the listing of the
        // whole bucket returned — empties it, so the bucket delete goes through with an
        // empty body.
        let held = listed_keys(&router, case, row.bucket, "").await;
        assert_eq!(
            held,
            vec![key.clone()],
            "case {case:?}: the bucket holds the result object and nothing else, got {held:?}"
        );
        for key in held {
            let (status, answered) =
                s3(&router, "DELETE", &format!("/{}/{key}", row.bucket), &[]).await;
            assert_eq!(
                status,
                204,
                "case {case:?}: the delete of {key:?} must be accepted, got {status} with {}",
                String::from_utf8_lossy(&answered)
            );
        }
        let (status, answered) = s3(&router, "DELETE", &format!("/{}", row.bucket), &[]).await;
        assert_eq!(
            status,
            204,
            "case {case:?}: a drained bucket is deleted, got {status} with {}",
            String::from_utf8_lossy(&answered)
        );
        assert!(
            answered.is_empty(),
            "case {case:?}: the delete answers an empty body, got {}",
            String::from_utf8_lossy(&answered)
        );
    }
}

/// An object a SERVICE writes with no media type of its own is read back carrying the one
/// the object store records for such a write — the same default a client's own `PutObject`
/// that names none is stored with — rather than no `Content-Type` at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_written_object_reports_the_media_type_a_write_naming_none_is_stored_with() {
    let router = emulator();
    let (membership_id, collaboration_id) = given_catalog(&router, "setup", &[RESULTS_BUCKET]).await;
    let case = "a protected query's result object, written by the service";

    let query = ran_with(&router, case, &membership_id, JOIN, None).await;
    let query_id = query["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no protectedQuery.id in {query}"))
        .to_string();
    let folder = result_folder(RESULT_PREFIX, &collaboration_id, &query_id);
    let keys = listed_keys(&router, case, RESULTS_BUCKET, &folder).await;
    assert_eq!(
        keys.len(),
        1,
        "case {case:?}: the run wrote one object under {folder:?}, got {keys:?}"
    );
    // A CLIENT's own write that names no media type, as the other row of the comparison.
    let (status, _) = request_without_media_type(
        &router,
        "PUT",
        &format!("/{RESULTS_BUCKET}/written/by-a-client"),
        b"a,b\n",
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the client write must be accepted, got {status}"
    );

    // Each row is an object written with no media type named, read through an operation
    // that reports one: whoever wrote it, the type is the documented default.
    for (row, method, key) in [
        ("the service-written result object, read", "GET", keys[0].as_str()),
        ("the service-written result object, headed", "HEAD", keys[0].as_str()),
        ("a client write that named no type, read", "GET", "written/by-a-client"),
    ] {
        let (status, content_type) =
            read_media_type(&router, method, &format!("/{RESULTS_BUCKET}/{key}")).await;
        assert_eq!(
            status, 200,
            "case {row:?}: the read of {key:?} must succeed, got {status}"
        );
        assert_eq!(
            content_type.as_deref(),
            Some(s3_state::DEFAULT_CONTENT_TYPE),
            "case {row:?}: a write that named no media type is stored with the documented \
             default, got {content_type:?}"
        );
    }
}

/// `(status, content-type)` of one read of `path`, taken off the response headers rather
/// than its body — which is where an object's media type is reported.
async fn read_media_type(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
) -> (u16, Option<String>) {
    request_without_media_type(router, method, path, &[]).await
}

/// One request to the Amazon S3 front door carrying NO `Content-Type` of its own, as
/// `(status, the content-type it answered with)`: the shared harness types every request it
/// sends, and a write that names no media type is exactly what this suite compares against.
async fn request_without_media_type(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &[u8],
) -> (u16, Option<String>) {
    let request = ::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/s3/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(::bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    let answered = router.dispatch(request).await;
    let status = answered.status().as_u16();
    let content_type = answered
        .headers()
        .get("content-type")
        .map(|value| String::from_utf8_lossy(value.as_bytes()).to_string());
    (status, content_type)
}
