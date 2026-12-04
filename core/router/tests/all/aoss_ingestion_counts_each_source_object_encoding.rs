// SPDX-License-Identifier: CC0-1.0

//! What ONE source object of an OpenSearch Serverless ingestion holds, and what the
//! ingestion's statistics then count — on the assembled emulator, where the source is the
//! Amazon S3 and the notification queue the Amazon SQS this emulator serves.
//!
//! RULE: an ingestion decodes a source object's bytes into the sequence of JSON documents they
//! hold — a body that is ONE JSON value holds that one document, and a newline-delimited body
//! holds one document per non-empty line — and the OBJECT is the unit the statistics count:
//! `objectsDiscovered` is the keys the source listing answered, an object whose documents the
//! collection's index took is one `objectsIngested` whatever encoding it was written in and
//! however many documents it held, and `objectsFailed` is reserved for an object that could
//! not be read, parsed or indexed. Every document a count claims is a document a client reads
//! back out of the collection: the one document of a single-document object under the object's
//! own key, and the n-th document of a multi-document object under `<key>:<n>`, counted
//! from 1.
//!
//! The sibling suite `aoss_ingestion_from_amazon_s3` pins the ingestion's source handling
//! around that — a key prefix, an undeclared index, a source nothing holds, a stream's
//! notifications — and is not repeated here. Here the rows differ along the ENCODING of one
//! object, which is what the rule generalises over: one document on a single line, one
//! document pretty-printed across several lines, newline-delimited bodies holding one, two,
//! three and five records, newline-terminated and not, blank lines around and between the
//! records, CRLF line endings, and the two objects that hold no document an index takes at
//! all. The same decoding serves a stream's initial scan, so one case drives it through
//! `CreateIngestionStream` as well.
//!
//! Every wait is a poll for the CONDITION, bounded by how many times it LOOKS; nothing here
//! asserts how long a step took.

use serde_json::{json, Value};

use crate::aoss_ingestion_from_amazon_s3::{
    active_collection, admit_network_access, aoss_ok, at, await_job_status,
    await_stream_ingested, build_router, counters, encrypt_collections, given_bucket,
    given_index, put_object, read_document, sqs, text, ACCOUNT, REGION,
};

/// One source object of the table: the case it stands for, the key it is staged under, the
/// bytes staged there, and the documents the object HOLDS as JSON text in the order the body
/// writes them — an empty list meaning the object holds no document an index takes, so the
/// ingestion accounts for it as failed.
struct Row {
    case: &'static str,
    key: &'static str,
    body: String,
    documents: Vec<String>,
}

/// `count` documents of one case, each a JSON object of the two fields the index maps.
fn records(prefix: &str, count: usize) -> Vec<String> {
    (1..=count)
        .map(|position| format!(r#"{{"sku":"{prefix}-{position}","quantity":{position}}}"#))
        .collect()
}

/// A document of the table, parsed, which is what the index's own read reports it as.
fn parsed(document: &str) -> Value {
    serde_json::from_str(document).expect("every document of the table is a JSON document")
}

/// The objects one bulk source holds, one per encoding the rule covers.
fn source_objects() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();

    // ONE JSON document, on a single line and not newline-terminated.
    let single = records("single", 1);
    rows.push(Row {
        case: "one JSON document on a single line",
        key: "single.json",
        body: single[0].clone(),
        documents: single,
    });

    // ... and one PRETTY-PRINTED, so the document itself spans lines: a body that is one JSON
    // value holds one document however it is laid out.
    let pretty = records("pretty", 1);
    let laid_out = serde_json::to_string_pretty(&parsed(&pretty[0]))
        .expect("a parsed document serializes");
    rows.push(Row {
        case: "one JSON document pretty-printed across several lines",
        key: "pretty.json",
        body: format!("{laid_out}\n"),
        documents: pretty,
    });

    // The newline-delimited bodies, differing in how many records they hold and how the lines
    // are written.
    let one_line = records("one-line", 1);
    rows.push(Row {
        case: "newline-delimited, one record, newline-terminated",
        key: "one-line.ndjson",
        body: format!("{}\n", one_line.join("\n")),
        documents: one_line,
    });

    let two = records("two", 2);
    rows.push(Row {
        case: "newline-delimited, two records, newline-terminated",
        key: "two.ndjson",
        body: format!("{}\n", two.join("\n")),
        documents: two,
    });

    let three = records("three", 3);
    rows.push(Row {
        case: "newline-delimited, three records, not newline-terminated",
        key: "three.ndjson",
        body: three.join("\n"),
        documents: three,
    });

    let five = records("five", 5);
    rows.push(Row {
        case: "newline-delimited, five records",
        key: "five.ndjson",
        body: format!("{}\n", five.join("\n")),
        documents: five,
    });

    let spaced = records("spaced", 2);
    rows.push(Row {
        case: "newline-delimited with blank lines around and between the records",
        key: "spaced.ndjson",
        body: format!("\n{}\n\n\n{}\n\n", spaced[0], spaced[1]),
        documents: spaced,
    });

    let crlf = records("crlf", 2);
    rows.push(Row {
        case: "newline-delimited written with CRLF line endings",
        key: "crlf.ndjson",
        body: format!("{}\r\n", crlf.join("\r\n")),
        documents: crlf,
    });

    // The objects that hold no document an index takes, which are what `objectsFailed` is
    // for: a newline-delimited body one of whose lines is no JSON object, and a body that is
    // no JSON at all.
    let mixed = records("mixed", 2);
    rows.push(Row {
        case: "newline-delimited, one line of which is no JSON object",
        key: "mixed.ndjson",
        body: format!("{}\n7\n{}\n", mixed[0], mixed[1]),
        documents: Vec::new(),
    });

    rows.push(Row {
        case: "an object that holds no JSON at all",
        key: "note.txt",
        body: "this object holds no JSON document".to_string(),
        documents: Vec::new(),
    });

    rows
}

#[tokio::test]
async fn a_bulk_ingestion_job_counts_each_source_object_by_the_documents_it_holds() {
    let router = build_router();
    encrypt_collections(&router).await;
    admit_network_access(&router).await;
    let (collection, endpoint) = active_collection(&router, "object-encodings").await;
    given_index(&router, &collection, "catalog").await;

    let bucket = "aoss-object-encodings";
    given_bucket(&router, bucket).await;
    let rows = source_objects();
    for row in &rows {
        put_object(&router, bucket, row.key, &row.body).await;
    }

    let created = aoss_ok(
        &router,
        "the job over the encoding table",
        "CreateIngestionJob",
        json!({
            "collectionId": &collection,
            "ingestionJobName": "object-encodings",
            "indexName": "catalog",
            "failureIndexName": "catalog-failures",
            "source": {
                "s3": {
                    "bucket": format!("arn:aws:s3:::{bucket}"),
                    "bucketOwnerAccountId": ACCOUNT,
                    "keyPrefix": "",
                },
            },
        }),
    )
    .await;
    let id = text(&created, "ingestionJobDetail.ingestionJobId");

    let detail = await_job_status(&router, &collection, &id, &["COMPLETED", "FAILED"]).await;
    assert_eq!(
        (text(&detail, "status"), text(&detail, "state")),
        ("COMPLETED".to_string(), "INGESTION_COMPLETE".to_string()),
        "case the encoding table: a job that read its source completes, got {detail}"
    );

    // Every object the listing answered is counted once, and an object is ingested exactly
    // when the documents it held were taken — never because of how its body was encoded.
    let discovered = i64::try_from(rows.len()).expect("the table holds few objects");
    let ingested = i64::try_from(
        rows.iter()
            .filter(|row| !row.documents.is_empty())
            .count(),
    )
    .expect("the table holds few objects");
    assert_eq!(
        counters(&detail),
        (discovered, ingested, discovered - ingested),
        "case the encoding table: expected the {discovered} objects it listed accounted for \
         as {ingested} ingested and {} failed, got {detail}",
        discovered - ingested
    );
    assert!(
        at(&detail, "failureReasons").is_null(),
        "case the encoding table: an object it could not ingest is not a failure of the job, \
         got {detail}"
    );

    for row in &rows {
        let case = row.case;
        match row.documents.len() {
            // An object holding no document is indexed nowhere, and is the one the failure
            // index records, under its own key.
            0 => {
                let (status, answer) = read_document(&router, &endpoint, "catalog", row.key).await;
                assert_eq!(
                    status, 404,
                    "case {case}: an object holding no document is indexed nowhere, got \
                     {status} with {answer}"
                );
                let (status, answer) =
                    read_document(&router, &endpoint, "catalog-failures", row.key).await;
                assert_eq!(
                    status, 200,
                    "case {case}: the failure index must record the object that failed, got \
                     {status} with {answer}"
                );
                assert_eq!(
                    at(&answer, "_source.objectKey"),
                    json!(row.key),
                    "case {case}: the failure record must name the object it is about, got \
                     {answer}"
                );
            }
            // An object holding ONE document is indexed under the object's own key.
            1 => {
                let (status, answer) = read_document(&router, &endpoint, "catalog", row.key).await;
                assert_eq!(
                    status, 200,
                    "case {case}: expected the collection to serve the object's document, got \
                     {status} with {answer}"
                );
                assert_eq!(
                    at(&answer, "_source"),
                    parsed(&row.documents[0]),
                    "case {case}: the document's source must be the object's own bytes, got \
                     {answer}"
                );
                let (status, answer) =
                    read_document(&router, &endpoint, "catalog-failures", row.key).await;
                assert_eq!(
                    status, 404,
                    "case {case}: an ingested object is recorded in no failure index, got \
                     {status} with {answer}"
                );
            }
            // ... and one holding SEVERAL indexes its n-th document under `<key>:<n>`.
            held => {
                for (position, document) in row.documents.iter().enumerate() {
                    let document_id = format!("{}:{}", row.key, position + 1);
                    let (status, answer) =
                        read_document(&router, &endpoint, "catalog", &document_id).await;
                    assert_eq!(
                        status, 200,
                        "case {case}: expected the collection to serve {document_id}, got \
                         {status} with {answer}"
                    );
                    assert_eq!(
                        at(&answer, "_source"),
                        parsed(document),
                        "case {case}: the source of {document_id} must be its own line's \
                         bytes, got {answer}"
                    );
                }
                // Nothing past the records the body held, and the object's own key holds the
                // documents of the object rather than a document of its own.
                for absent in [row.key.to_string(), format!("{}:{}", row.key, held + 1)] {
                    let (status, answer) =
                        read_document(&router, &endpoint, "catalog", &absent).await;
                    assert_eq!(
                        status, 404,
                        "case {case}: nothing is indexed under {absent}, got {status} with \
                         {answer}"
                    );
                }
                let (status, answer) =
                    read_document(&router, &endpoint, "catalog-failures", row.key).await;
                assert_eq!(
                    status, 404,
                    "case {case}: an ingested object is recorded in no failure index, got \
                     {status} with {answer}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_ingestion_stream_counts_a_newline_delimited_object_as_the_one_object_it_is() {
    let router = build_router();
    encrypt_collections(&router).await;
    admit_network_access(&router).await;
    let (collection, endpoint) = active_collection(&router, "stream-encodings").await;
    given_index(&router, &collection, "events").await;

    let bucket = "aoss-stream-encodings";
    given_bucket(&router, bucket).await;
    let staged = records("event", 3);
    let key = "events.ndjson";
    put_object(&router, bucket, key, &format!("{}\n", staged.join("\n"))).await;
    put_object(&router, bucket, "events.txt", "this object holds no JSON document").await;

    let (status, created) = sqs(
        &router,
        "CreateQueue",
        json!({ "QueueName": "aoss-stream-encodings" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateQueue: expected 200, got {status} with {created}"
    );
    let queue_arn = format!("arn:aws:sqs:{REGION}:{ACCOUNT}:aoss-stream-encodings");

    let created = aoss_ok(
        &router,
        "the stream over encoded objects",
        "CreateIngestionStream",
        json!({
            "collectionId": &collection,
            "ingestionStreamName": "encoded-events",
            "indexName": "events",
            "roleArn": format!("arn:aws:iam::{ACCOUNT}:role/OpenSearchIngestionRole"),
            "source": {
                "s3": {
                    "sqsArn": &queue_arn,
                    "buckets": [{ "bucket": bucket, "initialScan": "ENABLED" }],
                },
            },
        }),
    )
    .await;
    let id = text(&created, "ingestionStreamDetail.ingestionStreamId");

    let detail = await_stream_ingested(&router, &collection, &id, 1).await;
    assert_eq!(
        counters(&detail),
        (2, 1, 1),
        "case the stream's initial scan: expected the newline-delimited object counted as the \
         one object it is and only the object holding no document counted failed, got {detail}"
    );
    for (position, document) in staged.iter().enumerate() {
        let document_id = format!("{key}:{}", position + 1);
        let (status, answer) = read_document(&router, &endpoint, "events", &document_id).await;
        assert_eq!(
            status, 200,
            "case the stream document {document_id}: expected the collection to serve it, got \
             {status} with {answer}"
        );
        assert_eq!(
            at(&answer, "_source"),
            parsed(document),
            "case the stream document {document_id}: its source must be its own line's bytes, \
             got {answer}"
        );
    }
}
