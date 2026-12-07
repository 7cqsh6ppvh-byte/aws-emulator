// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for reading a stored genome reference's data back
//! (`GetReference`).
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. A reference exists only because an import put
//! it there, so this suite mounts Amazon S3 beside this service on ONE engine (the harness
//! `run_output_objects` owns), stages each genome through Amazon S3's own `PutObject` and
//! imports it with `StartReferenceImportJob`: the bytes a read answers are the ones a
//! client really staged, and nothing of the read's own request is the content.
//!
//! The rules under test, over the files a reference holds:
//!
//! * a read of a reference's data REPORTS: it answers the bytes the part it names carries
//!   — the file's own, in the format it was ingested in — and leaves what every later
//!   caller sees unchanged, so the same read repeated answers the same bytes and the
//!   reference's metadata is the same document before and after a read, a refused one
//!   included;
//! * each modelled `ReferenceFile` is served from the file it names: the FASTA the import
//!   ingested for `SOURCE` and the index derived from its records for `INDEX`, with
//!   `SOURCE` the file a read that names none resolves to. A file the reference holds no
//!   bytes of — the index of a genome whose lines no index can address — is served in no
//!   part at all;
//! * the parts of one file are the spans the reference's own metadata reports: part *n* of
//!   `totalParts` is the *n*-th span of `partSize` bytes, so concatenating every part in
//!   order is the file the metadata reports the length and digest of, and a number past
//!   those parts addresses nothing;
//! * the modelled `range` is the HTTP `Range` header, whose `@pattern` admits digits and
//!   punctuation and therefore no RFC 7233 range UNIT: a value inside the pattern names no
//!   byte range, so the part is served whole, and a value carrying a unit is refused by
//!   the constraint walk before the read happens — with the clause this API's data plane
//!   words a refusal of a parameter the request's envelope carried in, naming the member
//!   and the requirement and nothing of the value;
//! * every read is resolved against the one reference the request names inside the one
//!   reference store it names, and the operation computes its answer from that stored
//!   state — so no input, served or refused, is answered as an operation this emulator has
//!   not implemented.

use std::time::Instant;

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::{
    REFERENCE_FILE_INDEX, REFERENCE_FILE_SOURCE, REFERENCE_NOT_FOUND_MESSAGE,
    REFERENCE_PART_NOT_FOUND_MESSAGE, REFERENCE_STORE_NOT_FOUND_MESSAGE,
};

use crate::private_workflow_runs::error_code;
use crate::run_output_objects::{Emulator, POLL_DEADLINE, POLL_PAUSE, REGION};

/// The bucket every genome of this suite is staged in.
const BUCKET: &str = "omics-reference-reads";

/// A service role ARN satisfying the modelled `RoleArn` (len 20..2048, `^arn:.*`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/OmicsReferenceReadRole";

/// Every terminal value of the modelled `ReferenceImportJobStatus`: what a poll waits for.
/// Source: `smithy_query(query="shape",shape="ReferenceImportJobStatus")` -> SUBMITTED |
/// IN_PROGRESS | CANCELLING | CANCELLED | FAILED | COMPLETED | COMPLETED_WITH_FAILURES.
const TERMINAL_JOB_STATUSES: &[&str] = &[
    "CANCELLED",
    "FAILED",
    "COMPLETED",
    "COMPLETED_WITH_FAILURES",
];

/// A reference store / reference id of the modelled form (10..36 digits) that nothing in
/// this emulator carries.
const UNHELD_ID: &str = "9999999999";

/// One reference to import, and what each of its files must then serve.
struct Row {
    case: &'static str,
    /// The object key the genome is staged at.
    key: &'static str,
    /// The FASTA staged there: the bytes this reference's `SOURCE` file holds, which the
    /// read must answer in the format they were ingested in.
    fasta: String,
    /// The `.fai` the import derives from those records — the bytes the `INDEX` file holds
    /// — or `None` for a genome whose lines no index can address, which is held without
    /// one.
    ///
    /// Each one is written out by hand from the format's own definition, so what the
    /// service derived is checked against the index OF the file rather than against
    /// itself. Source: the FASTA index format — one line per sequence, carrying its name,
    /// how many bases it holds, the byte offset of its first base, the bases per line and
    /// the bytes per line (the format `noodles_fasta::fai` reads and writes).
    index: Option<&'static str>,
}

/// The table: one row per way the genome a reference was imported from can differ — how
/// many records it holds, how wide its lines are, whether a description sits in the
/// header, whether its last line is terminated, and whether any index can address it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one record on a single line",
            key: "genomes/single-line.fasta",
            // ">seq1\n" is 6 bytes, so the first base sits at 6; the record holds 6 bases
            // on one line of 7 bytes with its newline.
            fasta: ">seq1\nACGTAC\n".to_string(),
            index: Some("seq1\t6\t6\t6\t7\n"),
        },
        Row {
            case: "one record with a description, two lines, the last one short",
            key: "genomes/described.fa",
            // ">seq1 the described one\n" is 24 bytes; the record holds 8 + 2 = 10 bases,
            // 8 to a line of 9 bytes.
            fasta: ">seq1 the described one\nAAAACCCC\nGG\n".to_string(),
            index: Some("seq1\t10\t24\t8\t9\n"),
        },
        Row {
            case: "two records, the second named at length",
            key: "genomes/two-records.fasta",
            // ">a\n" is 3 bytes: a's first base sits at 3, it holds 4 bases, 4 to a line of
            // 5. Its line ends at 8, where ">b longer name\n" (15 bytes) starts, so b's
            // first base sits at 23 and it holds 4 + 2 = 6 bases, 4 to a line of 5.
            fasta: ">a\nACGT\n>b longer name\nTTTT\nTT\n".to_string(),
            index: Some("a\t4\t3\t4\t5\nb\t6\t23\t4\t5\n"),
        },
        Row {
            case: "one record at the conventional line width, unterminated",
            key: "genomes/wide.fasta",
            // ">chr1\n" is 6 bytes; the record holds 60 + 7 = 67 bases, 60 to a line of 61,
            // and its last line carries no newline at all.
            fasta: format!(">chr1\n{}\n{}", "A".repeat(60), "CCGGTTA"),
            index: Some("chr1\t67\t6\t60\t61\n"),
        },
        Row {
            case: "a record whose lines no index can address",
            key: "genomes/uneven.fasta",
            // A `.fai` addresses a base by arithmetic over one line width, so a record
            // whose interior lines differ in length carries no index — and the genome is
            // imported all the same.
            fasta: ">scaffold\nACGTAC\nACGTACGTAC\nAC\n".to_string(),
            index: None,
        },
    ]
}

impl Row {
    /// The reference name this row imports under, inside the modelled `ReferenceName`
    /// length (3..255).
    fn name(&self) -> String {
        format!("ref-{}", self.case)
    }

    /// The `s3://` URI the import names for this row.
    fn source_file(&self) -> String {
        format!("s3://{BUCKET}/{}", self.key)
    }
}

/// One emulator with this service and the object store mounted on one engine, holding the
/// bucket the genomes below are staged in.
async fn emulator_with_bucket() -> Emulator {
    let emulator = Emulator::new();
    emulator
        .s3()
        .create_bucket()
        .bucket(BUCKET)
        .send()
        .await
        .expect("the object store takes the bucket");
    emulator
}

/// Stage one genome at `key`, through Amazon S3's own API.
async fn stage(emulator: &Emulator, key: &str, content: &[u8]) {
    emulator
        .s3()
        .put_object()
        .bucket(BUCKET)
        .key(key)
        .body(content.to_vec().into())
        .send()
        .await
        .expect("the object store takes the object");
}

/// `POST /referencestore` — `CreateReferenceStore`, answering the store's id.
async fn create_store(emulator: &Emulator, name: &str) -> String {
    let (status, body) = emulator
        .call("POST", "/referencestore", Some(&json!({ "name": name })))
        .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected 200 from CreateReferenceStore, got {body:?}"
    );
    body.get("id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {name:?}: the create reported no id, got {body:?}"))
        .to_string()
}

/// `GET /referencestore/{store}/reference/{id}/metadata` — `GetReferenceMetadata`.
async fn reference_metadata(emulator: &Emulator, store: &str, id: &str) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!("/referencestore/{store}/reference/{id}/metadata"),
            None,
        )
        .await
}

/// Stage and import every row into `store` with ONE import job, answering the reference id
/// each row became, in the order the rows were given.
///
/// The job's terminal status is owed to the clock, so the CONDITION is polled: a fast
/// machine never waits and a loaded one still settles.
async fn imported_references(emulator: &Emulator, store: &str, rows: &[Row]) -> Vec<String> {
    for row in rows {
        stage(emulator, row.key, row.fasta.as_bytes()).await;
    }
    let sources: Vec<Value> = rows
        .iter()
        .map(|row| json!({ "sourceFile": row.source_file(), "name": row.name() }))
        .collect();
    let (status, body) = emulator
        .call(
            "POST",
            &format!("/referencestore/{store}/importjob"),
            Some(&json!({ "roleArn": ROLE_ARN, "sources": sources })),
        )
        .await;
    assert_eq!(
        status, 200,
        "expected 200 from StartReferenceImportJob, got {body:?}"
    );
    let job = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the start reported no job id, got {body:?}"))
        .to_string();

    let deadline = Instant::now() + POLL_DEADLINE;
    let settled = loop {
        let (status, body) = emulator
            .call(
                "GET",
                &format!("/referencestore/{store}/importjob/{job}"),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "expected 200 from GetReferenceImportJob, got {body:?}"
        );
        let reported = body.get("status").and_then(Value::as_str).unwrap_or_default();
        if TERMINAL_JOB_STATUSES.contains(&reported) {
            break body;
        }
        assert!(
            Instant::now() < deadline,
            "expected the import job to reach a terminal status within {POLL_DEADLINE:?}, \
             last read {body:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    };
    assert_eq!(
        settled.get("status").and_then(Value::as_str),
        Some("COMPLETED"),
        "expected every staged genome to import, got {settled:?}"
    );

    let entries = settled
        .get("sources")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the job reported no sources, got {settled:?}"));
    assert_eq!(
        entries.len(),
        rows.len(),
        "expected one source entry per row, got {entries:?}"
    );
    rows.iter()
        .zip(entries)
        .map(|(row, entry)| {
            entry
                .get("referenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: an imported source must name the reference it became, \
                         got {entry:?}",
                        row.case
                    )
                })
                .to_string()
        })
        .collect()
}

/// `GET /referencestore/{store}/reference/{id}?partNumber=..[&file=..]`, optionally with
/// the `Range` header the modelled `range` member binds, and with the RAW response body
/// beside the response document.
///
/// That is the one wire form this operation binds: `payload` is an `@httpPayload` streaming
/// blob, so a success carries bytes rather than JSON and the harness's JSON `call` cannot
/// express it. A refusal still carries the modelled error document, which is parsed beside
/// those bytes so one helper serves both.
async fn get_reference(
    emulator: &Emulator,
    store: &str,
    id: &str,
    file: Option<&str>,
    part_number: i32,
    range: Option<&str>,
) -> (u16, Vec<u8>, Value) {
    let file_query = file.map(|file| format!("&file={file}")).unwrap_or_default();
    let uri =
        format!("/referencestore/{store}/reference/{id}?partNumber={part_number}{file_query}");
    let mut request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", format!("omics.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDOMICSTEST/20260101/{REGION}/omics/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    if let Some(range) = range {
        request = request.header("range", range);
    }
    let request = request
        .body(bytes::Bytes::new())
        .expect("a well-formed test request");

    let response = emulator.router().dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body().to_vec();
    // A payload of bytes is not JSON, so a success parses as nothing: only a refusal has a
    // document, and the `x-amzn-errortype` header is folded into it the way `call` does.
    let mut parsed: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, raw, parsed)
}

/// Every answer a data read gives is one this emulator computed for the request: never the
/// answer of an operation it has not implemented.
fn assert_answered_from_state(case: &str, status: u16, body: &Value) {
    assert_ne!(
        status, 501,
        "case {case:?}: a reference data read must be answered from the reference's stored \
         state, got {status} {body:?}"
    );
    assert_ne!(
        error_code(body),
        "NotImplemented",
        "case {case:?}: a reference data read must be answered from the reference's stored \
         state, got {body:?}"
    );
}

/// The whole of one file of a reference, read part by part: part *n* of the `totalParts`
/// its metadata reports, concatenated in order.
///
/// Reading the parts the metadata describes is what ties the bytes a read serves to the
/// spans the reference reports being served in, whatever part size this emulator holds a
/// file under.
async fn whole_file(
    emulator: &Emulator,
    case: &str,
    store: &str,
    id: &str,
    file: &str,
    total_parts: i64,
) -> Vec<u8> {
    let mut whole = Vec::new();
    for part_number in 1..=total_parts {
        let part_number = i32::try_from(part_number).expect("a part number the model admits");
        let (status, payload, body) =
            get_reference(emulator, store, id, Some(file), part_number, None).await;
        assert_answered_from_state(case, status, &body);
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 for part {part_number} of {file}, got {status} \
             {body:?}"
        );
        whole.extend_from_slice(&payload);
    }
    whole
}

/// The `FileInformation` the reference's metadata reports for `file`, or `None` when it
/// reports no such file.
fn reported_file(metadata: &Value, file: &str) -> Option<Value> {
    let member = match file {
        REFERENCE_FILE_SOURCE => "source",
        REFERENCE_FILE_INDEX => "index",
        other => panic!("{other:?} is no modelled ReferenceFile"),
    };
    metadata.get("files")?.get(member).cloned()
}

#[tokio::test]
async fn each_file_of_a_reference_serves_the_bytes_it_was_ingested_or_derived_as() {
    let emulator = emulator_with_bucket().await;
    let store = create_store(&emulator, "the genomes to read back").await;
    let rows = rows();
    let references = imported_references(&emulator, &store, &rows).await;

    for (row, id) in rows.iter().zip(&references) {
        let case = row.case;
        let (status, metadata) = reference_metadata(&emulator, &store, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetReferenceMetadata, got {metadata:?}"
        );

        // What each modelled `ReferenceFile` must serve: the FASTA the import ingested, and
        // the index derived from its records — which a genome no index can address holds
        // none of, so that file is served in no part.
        let expected: &[(&str, Option<&[u8]>)] = &[
            (REFERENCE_FILE_SOURCE, Some(row.fasta.as_bytes())),
            (
                REFERENCE_FILE_INDEX,
                row.index.map(|index| index.as_bytes()),
            ),
        ];
        for (file, content) in expected {
            let reported = reported_file(&metadata, file);
            let Some(content) = content else {
                assert!(
                    reported.is_none(),
                    "case {case:?}: expected the reference to report no {file} file, got \
                     {reported:?}"
                );
                let (status, payload, body) =
                    get_reference(&emulator, &store, id, Some(file), 1, None).await;
                assert_answered_from_state(case, status, &body);
                assert_eq!(
                    status, 404,
                    "case {case:?}: a file the reference holds no bytes of is served in no \
                     part, got {status} {body:?} with {} bytes",
                    payload.len()
                );
                assert_eq!(
                    body.get("message").and_then(Value::as_str),
                    Some(REFERENCE_PART_NOT_FOUND_MESSAGE),
                    "case {case:?}: expected the message this service words that refusal \
                     with, got {body:?}"
                );
                continue;
            };
            let reported = reported.unwrap_or_else(|| {
                panic!("case {case:?}: expected the reference to report its {file} file, got {metadata:?}")
            });
            let total_parts = reported
                .get("totalParts")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| panic!("case {case:?}: {file} reported no totalParts, got {reported:?}"));

            // Every part of the file, in order, is the file itself: the length and the
            // digest the metadata reports are of exactly these bytes.
            let whole = whole_file(&emulator, case, &store, id, file, total_parts).await;
            assert_eq!(
                whole,
                *content,
                "case {case:?}: {file} must serve the bytes the import ingested or derived, \
                 got {:?}",
                String::from_utf8_lossy(&whole)
            );
            assert_eq!(
                reported.get("contentLength").and_then(Value::as_i64),
                Some(whole.len() as i64),
                "case {case:?}: {file}'s parts must add up to the length the metadata \
                 reports, got {reported:?}"
            );
            assert_eq!(
                reported.get("md5").and_then(Value::as_str),
                Some(md5_hex(&whole).as_str()),
                "case {case:?}: {file}'s parts must add up to the digest the metadata \
                 reports, got {reported:?}"
            );

            // A part past the ones the file is served in addresses nothing of it.
            let past = i32::try_from(total_parts + 1).expect("a part number the model admits");
            let (status, payload, body) =
                get_reference(&emulator, &store, id, Some(file), past, None).await;
            assert_answered_from_state(case, status, &body);
            assert_eq!(
                status, 404,
                "case {case:?}: part {past} of {file} is past the {total_parts} it is \
                 served in, got {status} {body:?} with {} bytes",
                payload.len()
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException, got {body:?}"
            );
            assert_eq!(
                body.get("message").and_then(Value::as_str),
                Some(REFERENCE_PART_NOT_FOUND_MESSAGE),
                "case {case:?}: expected the message this service words that refusal with, \
                 got {body:?}"
            );
        }

        // A read that names no file resolves to the reference's own source file, and a read
        // repeated answers the same bytes: nothing a read did is visible to a later caller.
        for round in 1..=3 {
            let (status, payload, body) = get_reference(&emulator, &store, id, None, 1, None).await;
            assert_answered_from_state(case, status, &body);
            assert_eq!(
                status, 200,
                "case {case:?}: round {round}, expected 200 for the defaulted file, got \
                 {status} {body:?}"
            );
            assert_eq!(
                payload,
                row.fasta.as_bytes(),
                "case {case:?}: round {round}, a read naming no file must serve the \
                 reference's source file, got {:?}",
                String::from_utf8_lossy(&payload)
            );
        }
        let after = reference_metadata(&emulator, &store, id).await;
        assert_eq!(
            after,
            (200, metadata.clone()),
            "case {case:?}: expected the reference to report exactly what it did before it \
             was read, got {after:?}"
        );
    }
}

#[tokio::test]
async fn a_range_header_the_model_admits_serves_the_whole_part() {
    let emulator = emulator_with_bucket().await;
    let store = create_store(&emulator, "the genomes read with a range").await;
    let rows = rows();
    let references = imported_references(&emulator, &store, &rows).await;
    let row = &rows[0];
    let id = &references[0];

    // Values the modelled `@pattern` admits: digits and punctuation, and nothing else. The
    // rows differ in how the value is formed — a bare number, each shape of a hyphenated
    // span, punctuation that is no range at all — and in length, up to the published
    // bound. Source: the `range` member of `GetReferenceRequest` — `string, len 1..127,
    // pattern ^[\p{N}||\p{P}]+$`.
    let admitted: &[(&str, String)] = &[
        ("a bare number", "0".to_string()),
        ("a hyphenated span", "0-10".to_string()),
        ("an open-ended span", "5-".to_string()),
        ("a suffix span", "-4".to_string()),
        ("a span past the file's length", "100000-200000".to_string()),
        ("punctuation that names no span", "::,.".to_string()),
        ("one character, the shortest the length admits", "7".to_string()),
        (
            "127 characters, the longest the length admits",
            "1".repeat(127),
        ),
    ];
    for (case, range) in admitted {
        for (file, content) in [
            (REFERENCE_FILE_SOURCE, row.fasta.as_bytes()),
            (
                REFERENCE_FILE_INDEX,
                row.index.expect("the first row carries an index").as_bytes(),
            ),
        ] {
            let (status, payload, body) =
                get_reference(&emulator, &store, id, Some(file), 1, Some(range)).await;
            assert_answered_from_state(case, status, &body);
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 for {file} with range {range:?}, got {status} \
                 {body:?}"
            );
            assert_eq!(
                payload, content,
                "case {case:?}: a range value carrying no unit names no byte range, so \
                 {file} must serve the whole part, got {:?}",
                String::from_utf8_lossy(&payload)
            );
        }
    }

    // A value the pattern does NOT admit is refused before the read happens — every RFC
    // 7233 range request is one, because the unit it must carry is letters. The clause
    // states the member and the requirement and nothing of the value, the way this API's
    // data plane words a refusal of a parameter the request's envelope carried. The rows
    // differ in the unit named, its case, and where the letters sit in the value.
    for (case, range) in [
        ("the bytes unit RFC 7233 defines", "bytes=0-10"),
        ("the same unit, open-ended", "bytes=5-"),
        ("the same unit in upper case", "BYTES=0-10"),
        ("another unit entirely", "items=0-1"),
        ("letters trailing a span", "0-10bytes"),
    ] {
        let (status, payload, body) =
            get_reference(&emulator, &store, id, Some(REFERENCE_FILE_SOURCE), 1, Some(range)).await;
        assert_answered_from_state(case, status, &body);
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for range {range:?}, got {status} {body:?} with {} \
             bytes",
            payload.len()
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException for range {range:?}, got {body:?}"
        );
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message,
            "1 validation error detected: Value at 'range' failed to satisfy constraint: \
             Member must satisfy regular expression pattern: [\\p{N}||\\p{P}]+",
            "case {case:?}: expected the constraint refusal this service words for the \
             published expression, got {body:?}"
        );
    }

    // And the reference is as it was: the refusals read nothing and changed nothing.
    let (status, payload, body) =
        get_reference(&emulator, &store, id, Some(REFERENCE_FILE_SOURCE), 1, None).await;
    assert_eq!(
        status, 200,
        "expected the reference still to serve its source file, got {status} {body:?}"
    );
    assert_eq!(
        payload,
        row.fasta.as_bytes(),
        "expected the source file's own bytes, got {:?}",
        String::from_utf8_lossy(&payload)
    );
}

#[tokio::test]
async fn a_data_read_resolves_the_reference_and_store_the_request_names() {
    let emulator = emulator_with_bucket().await;
    let store = create_store(&emulator, "the store holding two references").await;
    let elsewhere = create_store(&emulator, "another store").await;
    let rows = rows();

    // Two references of one store and one of another, every one of them holding DIFFERENT
    // bytes, so a read that resolved the wrong reference — or the right id under the wrong
    // store — cannot answer the right bytes.
    let held = &rows[..2];
    let references = imported_references(&emulator, &store, held).await;
    let other_rows = &rows[2..3];
    let other = imported_references(&emulator, &elsewhere, other_rows).await;

    for (row, id) in held.iter().zip(&references) {
        let (status, payload, body) =
            get_reference(&emulator, &store, id, Some(REFERENCE_FILE_SOURCE), 1, None).await;
        assert_answered_from_state(row.case, status, &body);
        assert_eq!(
            status, 200,
            "case {:?}: expected 200, got {status} {body:?}",
            row.case
        );
        assert_eq!(
            payload,
            row.fasta.as_bytes(),
            "case {:?}: each reference must serve its own bytes, got {:?}",
            row.case,
            String::from_utf8_lossy(&payload)
        );
    }
    let (status, payload, body) =
        get_reference(&emulator, &elsewhere, &other[0], None, 1, None).await;
    assert_eq!(
        status, 200,
        "the other store's reference: expected 200, got {status} {body:?}"
    );
    assert_eq!(
        payload,
        other_rows[0].fasta.as_bytes(),
        "the other store's reference must serve its own bytes, got {:?}",
        String::from_utf8_lossy(&payload)
    );

    // Every way a read can name data no reference of the named store holds is the not-found
    // refusal for what was not there.
    for (case, reference_store_id, reference_id, message) in [
        (
            "the first reference addressed through the other store",
            elsewhere.as_str(),
            references[0].as_str(),
            REFERENCE_NOT_FOUND_MESSAGE,
        ),
        (
            "the other store's reference addressed through this one",
            store.as_str(),
            other[0].as_str(),
            REFERENCE_NOT_FOUND_MESSAGE,
        ),
        (
            "a reference id no store holds",
            store.as_str(),
            UNHELD_ID,
            REFERENCE_NOT_FOUND_MESSAGE,
        ),
        (
            "a reference store this emulator does not hold",
            UNHELD_ID,
            references[0].as_str(),
            REFERENCE_STORE_NOT_FOUND_MESSAGE,
        ),
    ] {
        let (status, payload, body) =
            get_reference(&emulator, reference_store_id, reference_id, None, 1, None).await;
        assert_answered_from_state(case, status, &body);
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} {body:?} with {} bytes",
            payload.len()
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(message),
            "case {case:?}: expected the message this service words that refusal with, got \
             {body:?}"
        );
        assert!(
            payload.is_empty() || serde_json::from_slice::<Value>(&payload).is_ok(),
            "case {case:?}: a refusal must carry the error document and no reference data, \
             got {payload:?}"
        );
    }

    // The references each store holds are untouched by every refusal above: the second
    // reference of this store still serves its own source file.
    let (status, payload, body) =
        get_reference(&emulator, &store, &references[1], None, 1, None).await;
    assert_eq!(status, 200, "expected 200, got {status} {body:?}");
    assert_eq!(
        payload,
        held[1].fasta.as_bytes(),
        "expected the second reference's own bytes, got {:?}",
        String::from_utf8_lossy(&payload)
    );
}

/// The hex MD5 of `bytes`: the digest the metadata reports a file under.
fn md5_hex(bytes: &[u8]) -> String {
    use md5::Digest as _;
    hex::encode(md5::Md5::digest(bytes))
}
