// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the reference-import slice of this service:
//! `StartReferenceImportJob`, the job's own reader `GetReferenceImportJob`, and
//! `GetReferenceMetadata`, which reports what the import produced.
//!
//! The import READS its sources out of the object store that holds them, so this suite
//! mounts Amazon S3 beside this service on ONE engine — exactly as the assembled router
//! mounts them — and stages each source through Amazon S3's own `PutObject`: what the
//! import ingests is what a client really staged, and nothing of the request is the
//! content.
//!
//! The rules under test:
//!
//! 1. a start stores a job and answers from that record: the job is in the modelled
//!    non-terminal `SUBMITTED`, carries the store and role the request named, and a
//!    replayed `clientToken` answers with that same job rather than importing twice;
//! 2. the job's terminal status is what its SOURCES established — every source imported
//!    (`COMPLETED`), none imported (`FAILED`), or some of each
//!    (`COMPLETED_WITH_FAILURES`) — and each source reports the outcome of its own file,
//!    with the reference it became or the reason it failed;
//! 3. a source that was imported IS a reference of the store, read back through
//!    `GetReferenceMetadata`, and every value it reports is derived from the bytes the
//!    object store served: the digest of the file as ingested, its length and parts, and
//!    the FASTA index of its records — which a genome whose lines no index can address is
//!    held without;
//! 4. a deleted store takes its references and its import jobs with it;
//! 5. an id no store, job or reference carries is the modelled 404.
//!
//! The rows differ along what the rules generalise over: how many sources one job names,
//! the shape of each source's FASTA (one record or several, the line width, the case of
//! the bases, a missing final newline, lines no index can address), whether the source was
//! staged as a gzip stream, which optional members the source carried, and each class of
//! answer the object store can give for a source's file.

use std::time::Instant;

use md5::Digest as _;
use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::{
    REFERENCE_FILE_PART_SIZE, SOURCE_FILE_ABSENT_MESSAGE, SOURCE_FILE_NOT_FASTA_MESSAGE,
};

use crate::private_workflow_runs::{assert_members, assert_timestamp, error_code, tag_map, ACCOUNT};
use crate::run_output_objects::{Emulator, POLL_DEADLINE, POLL_PAUSE, REGION};

/// The bucket every source of this suite is staged in.
const BUCKET: &str = "omics-reference-sources";

/// A service role ARN satisfying the modelled `RoleArn` (len 20..2048, `^arn:.*`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/OmicsImportRole";

/// Every terminal value of the modelled `ReferenceImportJobStatus`: what a poll waits for.
/// Source: `smithy_query(query="shape",shape="ReferenceImportJobStatus")` -> SUBMITTED |
/// IN_PROGRESS | CANCELLING | CANCELLED | FAILED | COMPLETED | COMPLETED_WITH_FAILURES.
const TERMINAL_JOB_STATUSES: &[&str] = &["CANCELLED", "FAILED", "COMPLETED", "COMPLETED_WITH_FAILURES"];

/// The published bounds of the modelled `ImportJobId` / `ReferenceId` length (10..36).
/// Source: the `id` members of `StartReferenceImportJobResponse` and
/// `GetReferenceMetadataResponse`.
const ID_WIDTH: (usize, usize) = (10, 36);

/// One emulator with this service and the object store mounted on one engine, holding a
/// bucket the sources below are staged in.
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

/// Stage one source file at `key`, through Amazon S3's own API.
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

/// `content` inside a gzip frame, the way a FASTA is staged compressed. Built with the
/// maintained implementation of the format, entirely in memory.
fn gzipped(content: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder =
        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(content).expect("the encoder takes the bytes");
    encoder.finish().expect("the frame closes")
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

/// `POST /referencestore/{id}/importjob` — `StartReferenceImportJob`.
async fn start_import(emulator: &Emulator, store: &str, body: &Value) -> (u16, Value) {
    emulator
        .call(
            "POST",
            &format!("/referencestore/{store}/importjob"),
            Some(body),
        )
        .await
}

/// `GET /referencestore/{store}/importjob/{id}` — `GetReferenceImportJob`.
async fn get_import_job(emulator: &Emulator, store: &str, id: &str) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!("/referencestore/{store}/importjob/{id}"),
            None,
        )
        .await
}

/// `GET /referencestore/{store}/reference/{id}/metadata` — `GetReferenceMetadata`.
async fn get_reference_metadata(emulator: &Emulator, store: &str, id: &str) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!("/referencestore/{store}/reference/{id}/metadata"),
            None,
        )
        .await
}

/// Assert `id` is the decimal the modelled `ImportJobId` / `ReferenceId` describes.
fn assert_id_form(case: &str, id: &str) {
    let (min, max) = ID_WIDTH;
    assert!(
        id.len() >= min && id.len() <= max && id.bytes().all(|b| b.is_ascii_digit()),
        "case {case:?}: expected a {min}..{max} digit decimal id, got {id:?}"
    );
}

/// The job once the clock has moved it to a terminal status: the CONDITION is polled, so a
/// fast machine never waits and a loaded one still settles.
async fn settled_job(emulator: &Emulator, store: &str, id: &str, case: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = get_import_job(emulator, store, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetReferenceImportJob, got {body:?}"
        );
        let reported = body.get("status").and_then(Value::as_str).unwrap_or_default();
        if TERMINAL_JOB_STATUSES.contains(&reported) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the import job to reach a terminal status within \
             {POLL_DEADLINE:?}, last read {body:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The hex MD5 of `bytes`: the digest a file the service ingested must report.
fn md5_hex(bytes: &[u8]) -> String {
    hex::encode(md5::Md5::digest(bytes))
}

/// The `FileInformation` the service must report for a file of `content`: its length, the
/// parts it is served in and the digest of it. `totalParts` is one for every file here —
/// each is far below one part of [`REFERENCE_FILE_PART_SIZE`].
fn expected_file(content: &[u8]) -> Value {
    json!({
        "totalParts": 1,
        "partSize": REFERENCE_FILE_PART_SIZE,
        "contentLength": content.len(),
        "md5": md5_hex(content),
    })
}

/// One source of an import, and what the import of it must produce.
struct SourceCase {
    /// How the row is reported in a failure, and the source's `name` is derived from it.
    case: &'static str,
    /// The object key the source's `sourceFile` names.
    key: &'static str,
    /// The FASTA to stage at that key — the file the import must hold — or `None` to stage
    /// nothing, so the store holds no object there.
    content: Option<String>,
    /// Whether the OBJECT staged is that FASTA inside a gzip frame: the compression is how
    /// the file travelled, so what the reference holds is the FASTA itself.
    gzip: bool,
    /// The source's optional `description`.
    description: Option<&'static str>,
    /// How many tags the source carries.
    tags: usize,
    /// The `.fai` index the import must derive from the staged bytes, or `None` for a
    /// source no index can address and for one that cannot be imported at all.
    ///
    /// Each one is the FASTA index of that row's own bytes, written out by hand from the
    /// format's definition — per sequence: its name, the number of bases it holds, the
    /// byte offset of its first base, the bases per line and the bytes per line — so what
    /// the service derives is checked against the index of the file and not against
    /// itself.
    index: Option<&'static str>,
    /// The `ReferenceImportJobItemStatus` the source must end in.
    /// Source: `smithy_query(query="shape",shape="ReferenceImportJobItemStatus")` ->
    /// NOT_STARTED | IN_PROGRESS | FINISHED | FAILED.
    status: &'static str,
    /// The source's `statusMessage`, for a source that failed.
    status_message: Option<&'static str>,
}

impl SourceCase {
    /// The reference name this row imports under, inside the modelled `ReferenceName`
    /// length (3..255).
    fn name(&self) -> String {
        format!("ref-{}", self.case)
    }

    /// The `s3://` URI the request names for this row.
    fn source_file(&self) -> String {
        format!("s3://{BUCKET}/{}", self.key)
    }

    /// The FASTA this row imports.
    fn fasta(&self) -> &[u8] {
        self.content
            .as_deref()
            .expect("a row that imports stages its content")
            .as_bytes()
    }

    /// The bytes staged in the object store for it: the FASTA, inside a gzip frame for a
    /// row staged compressed.
    fn staged(&self) -> Option<Vec<u8>> {
        let content = self.content.as_deref()?.as_bytes().to_vec();
        Some(if self.gzip {
            gzipped(&content)
        } else {
            content
        })
    }

    /// The source entry of the request body.
    fn request(&self) -> Value {
        let mut source = json!({ "sourceFile": self.source_file(), "name": self.name() });
        if let Some(description) = self.description {
            source["description"] = json!(description);
        }
        if self.tags > 0 {
            source["tags"] = tag_map(self.tags);
        }
        source
    }
}

/// Stage every row of `sources` that stages anything.
async fn stage_all(emulator: &Emulator, sources: &[SourceCase]) {
    for source in sources {
        if let Some(staged) = source.staged() {
            stage(emulator, source.key, &staged).await;
        }
    }
}

/// The sources that IMPORT: the rows differ in how many records the FASTA holds, how wide
/// its lines are, the case of its bases, whether it ends in a newline, whether any index
/// can address it, and whether it was staged compressed.
fn imported_sources() -> Vec<SourceCase> {
    vec![
        SourceCase {
            case: "one record whose last line is short and unterminated",
            key: "genomes/one-record.fasta",
            // ">chr1 the first\n" is 16 bytes, so the first base is at 16; the record holds
            // 10 + 10 + 4 = 24 bases, 10 to a line, each line 11 bytes with its newline.
            content: Some(">chr1 the first\nACGTACGTAC\nACGTACGTAC\nACGT".to_string()),
            gzip: false,
            description: Some("the first reference"),
            tags: 0,
            index: Some("chr1\t24\t16\t10\t11\n"),
            status: "FINISHED",
            status_message: None,
        },
        SourceCase {
            case: "two records of different widths",
            key: "genomes/two-records.fasta",
            // ">chr1\n" is 6 bytes: chr1's first base is at 6, it holds 4 bases, 4 to a
            // line of 5 bytes. Its sequence line ends at 11, ">chr2 second\n" is 13 bytes,
            // so chr2's first base is at 24: 8 + 2 = 10 bases, 8 to a line of 9 bytes.
            content: Some(">chr1\nACGT\n>chr2 second\nTTTTTTTT\nTT\n".to_string()),
            gzip: false,
            description: None,
            tags: 3,
            index: Some("chr1\t4\t6\t4\t5\nchr2\t10\t24\t8\t9\n"),
            status: "FINISHED",
            status_message: None,
        },
        SourceCase {
            case: "lower case bases and an ambiguity code",
            key: "genomes/lowercase.fa",
            // ">scaffold_1\n" is 12 bytes; the record holds 5 bases on one line of 6.
            content: Some(">scaffold_1\nacgtn\n".to_string()),
            gzip: false,
            description: Some("a scaffold"),
            tags: 1,
            index: Some("scaffold_1\t5\t12\t5\t6\n"),
            status: "FINISHED",
            status_message: None,
        },
        SourceCase {
            case: "three records at the conventional line width",
            key: "genomes/three-records.fasta",
            // ">a\n" is 3 bytes: a's first base is at 3 and it holds 60 + 30 = 90 bases, 60
            // to a line of 61. Its lines end at 3 + 61 + 31 = 95, where ">b\n" starts, so
            // b's first base is at 98 and it holds 60 bases; that line ends at 159, where
            // ">c\n" starts, so c's first base is at 162 and it holds 5.
            content: Some(format!(
                ">a\n{}\n{}\n>b\n{}\n>c\n{}\n",
                "A".repeat(60),
                "C".repeat(30),
                "G".repeat(60),
                "T".repeat(5)
            )),
            gzip: false,
            description: None,
            tags: 0,
            index: Some("a\t90\t3\t60\t61\nb\t60\t98\t60\t61\nc\t5\t162\t5\t6\n"),
            status: "FINISHED",
            status_message: None,
        },
        SourceCase {
            case: "a genome staged inside a gzip frame",
            key: "genomes/compressed.fasta.gz",
            // The same arithmetic as the first row, over the FASTA the frame holds: what
            // the reference holds is that FASTA, not the frame it travelled in.
            content: Some(">chrZ\nACGTACGTAC\nACGT\n".to_string()),
            gzip: true,
            description: Some("compressed in transit"),
            tags: 2,
            // ">chrZ\n" is 6 bytes; the record holds 10 + 4 = 14 bases, 10 to a line of 11.
            index: Some("chrZ\t14\t6\t10\t11\n"),
            status: "FINISHED",
            status_message: None,
        },
        SourceCase {
            case: "a record whose lines no index can address",
            key: "genomes/uneven.fasta",
            // A `.fai` addresses a base by arithmetic over one line width, so a record
            // whose interior lines differ in length can carry no index at all — and the
            // genome is imported all the same.
            content: Some(">chr1\nACGTAC\nACGTACGTAC\nAC\n".to_string()),
            gzip: false,
            description: None,
            tags: 0,
            index: None,
            status: "FINISHED",
            status_message: None,
        },
    ]
}

/// The sources that do NOT import: one row per class of answer the object store can give
/// about a source's file, and one for bytes that are no FASTA at all.
fn failing_sources() -> Vec<SourceCase> {
    vec![
        SourceCase {
            case: "an object the store holds nothing at",
            key: "genomes/absent.fasta",
            content: None,
            gzip: false,
            description: None,
            tags: 0,
            index: None,
            status: "FAILED",
            status_message: Some(SOURCE_FILE_ABSENT_MESSAGE),
        },
        SourceCase {
            case: "a bucket the store does not hold",
            key: "genomes/elsewhere.fasta",
            content: None,
            gzip: false,
            description: Some("staged in no bucket"),
            tags: 0,
            index: None,
            status: "FAILED",
            status_message: Some(SOURCE_FILE_ABSENT_MESSAGE),
        },
        SourceCase {
            case: "bytes that are no FASTA",
            key: "genomes/notes.txt",
            content: Some("chr1 is 24 bases long\n".to_string()),
            gzip: false,
            description: None,
            tags: 2,
            index: None,
            status: "FAILED",
            status_message: Some(SOURCE_FILE_NOT_FASTA_MESSAGE),
        },
    ]
}

/// The source entry `GetReferenceImportJob` must report for one row, minus the
/// `referenceId` a source that imported carries.
fn expected_source(source: &SourceCase) -> Value {
    let mut expected = json!({
        "sourceFile": source.source_file(),
        "name": source.name(),
        "status": source.status,
    });
    if let Some(description) = source.description {
        expected["description"] = json!(description);
    }
    if source.tags > 0 {
        expected["tags"] = tag_map(source.tags);
    }
    if let Some(message) = source.status_message {
        expected["statusMessage"] = json!(message);
    }
    expected
}

#[tokio::test]
async fn every_imported_source_becomes_a_reference_read_back_from_state() {
    let emulator = emulator_with_bucket().await;
    let store = create_store(&emulator, "the imported genomes").await;
    let sources = imported_sources();
    stage_all(&emulator, &sources).await;

    // ONE job naming every source: the rule holds per source, so a job's own answer is
    // the answer for each of the files it named.
    let request = json!({
        "roleArn": ROLE_ARN,
        "clientToken": "import-every-source",
        "sources": sources.iter().map(SourceCase::request).collect::<Vec<_>>(),
    });
    let (status, started) = start_import(&emulator, &store, &request).await;
    assert_eq!(
        status, 200,
        "case \"every source\": expected 200 from StartReferenceImportJob, got {started:?}"
    );
    let job_id = started
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the start reported no job id, got {started:?}"))
        .to_string();
    assert_id_form("every source", &job_id);
    assert_timestamp("every source", "creationTime", &started);
    assert_members(
        "every source",
        "StartReferenceImportJob",
        &json!({
            "referenceStoreId": store,
            "roleArn": ROLE_ARN,
            // A job is accepted here and finished by the clock, so the start answers with
            // the modelled non-terminal status.
            "status": "SUBMITTED",
        }),
        &started,
    );

    let settled = settled_job(&emulator, &store, &job_id, "every source").await;
    assert_members(
        "every source",
        "GetReferenceImportJob",
        &json!({
            "id": job_id,
            "referenceStoreId": store,
            "roleArn": ROLE_ARN,
            // Every source imported, so the job's own status is the complete one.
            "status": "COMPLETED",
            "creationTime": started.get("creationTime").cloned().unwrap_or(Value::Null),
        }),
        &settled,
    );
    assert_timestamp("every source", "completionTime", &settled);

    let reported = settled
        .get("sources")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the job reported no sources, got {settled:?}"))
        .clone();
    assert_eq!(
        reported.len(),
        sources.len(),
        "case \"every source\": expected one entry per source, got {reported:?}"
    );

    for (source, entry) in sources.iter().zip(&reported) {
        let case = source.case;
        assert_members(case, "GetReferenceImportJob", &expected_source(source), entry);
        let reference_id = entry
            .get("referenceId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: an imported source must report the \
                                      reference it became, got {entry:?}"))
            .to_string();
        assert_id_form(case, &reference_id);

        // The reference is read back through its OWN reader, so what is asserted is what a
        // client reads rather than anything the import claimed.
        let (status, metadata) = get_reference_metadata(&emulator, &store, &reference_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetReferenceMetadata, got {metadata:?}"
        );
        let content = source.fasta();
        let mut files = json!({ "source": expected_file(content) });
        if let Some(index) = source.index {
            files["index"] = expected_file(index.as_bytes());
        }
        let mut expected = json!({
            "id": reference_id,
            "arn": format!(
                "arn:aws:omics:{REGION}:{ACCOUNT}:referenceStore/{store}/reference/{reference_id}"
            ),
            "referenceStoreId": store,
            // The digest of the file as ingested, which a client gets by digesting the
            // bytes it staged.
            "md5": md5_hex(content),
            "name": source.name(),
            "status": "ACTIVE",
            "creationType": "IMPORT",
            "creationJobId": job_id,
            // The source file the import read and the index derived from its records.
            "files": files,
        });
        if let Some(description) = source.description {
            expected["description"] = json!(description);
        }
        assert_members(case, "GetReferenceMetadata", &expected, &metadata);
        if source.index.is_none() {
            assert!(
                metadata
                    .get("files")
                    .and_then(|files| files.get("index"))
                    .is_none(),
                "case {case:?}: a genome no index can address must report no index file, \
                 got {metadata:?}"
            );
        }
        assert_timestamp(case, "creationTime", &metadata);
        assert_timestamp(case, "updateTime", &metadata);

        // A read changes nothing: the second read reports the same record.
        let (_, again) = get_reference_metadata(&emulator, &store, &reference_id).await;
        assert_eq!(
            again, metadata,
            "case {case:?}: a second read must report the same reference, got {again:?}"
        );
    }
}

#[tokio::test]
async fn a_jobs_status_is_what_its_sources_established() {
    let emulator = emulator_with_bucket().await;
    let store = create_store(&emulator, "the mixed genomes").await;
    let importing = imported_sources();
    let good = &importing[0];
    stage(&emulator, good.key, &good.staged().expect("a staged row")).await;
    let failing = failing_sources();
    stage_all(&emulator, &failing).await;

    // One job per row of the failing table, so each class of answer the object store can
    // give is the whole of one job: nothing imported, so the job itself failed.
    for (index, source) in failing.iter().enumerate() {
        let case = source.case;
        // The row that names a bucket the store does not hold addresses one by its own
        // name, so the URI is well formed and no object can be served from it.
        let mut request = source.request();
        if case == "a bucket the store does not hold" {
            request["sourceFile"] = json!(format!("s3://omics-no-such-bucket/{}", source.key));
        }
        let body = json!({
            "roleArn": ROLE_ARN,
            "clientToken": format!("failing-{index}"),
            "sources": [request.clone()],
        });
        let (status, started) = start_import(&emulator, &store, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from StartReferenceImportJob, got {started:?}"
        );
        let job_id = started
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the start reported no job id"))
            .to_string();
        let settled = settled_job(&emulator, &store, &job_id, case).await;
        assert_members(
            case,
            "GetReferenceImportJob",
            &json!({ "status": "FAILED" }),
            &settled,
        );
        let entry = settled
            .get("sources")
            .and_then(Value::as_array)
            .and_then(|sources| sources.first().cloned())
            .unwrap_or_else(|| panic!("case {case:?}: the job reported no source, got {settled:?}"));
        let mut expected = expected_source(source);
        expected["sourceFile"] = request["sourceFile"].clone();
        assert_members(case, "GetReferenceImportJob", &expected, &entry);
        assert!(
            entry.get("referenceId").is_none(),
            "case {case:?}: a source that did not import names no reference, got {entry:?}"
        );
    }

    // And one job naming a source of each kind: some imported, so the job carries the
    // status for exactly that.
    let case = "one source of each kind";
    let body = json!({
        "roleArn": ROLE_ARN,
        "clientToken": "mixed",
        "sources": [good.request(), failing[0].request()],
    });
    let (status, started) = start_import(&emulator, &store, &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from StartReferenceImportJob, got {started:?}"
    );
    let job_id = started
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the start reported no job id"))
        .to_string();
    let settled = settled_job(&emulator, &store, &job_id, case).await;
    assert_members(
        case,
        "GetReferenceImportJob",
        &json!({ "status": "COMPLETED_WITH_FAILURES" }),
        &settled,
    );
    let entries = settled
        .get("sources")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: the job reported no sources"))
        .clone();
    assert_eq!(
        entries.len(),
        2,
        "case {case:?}: expected one entry per source, got {entries:?}"
    );
    assert_members(
        case,
        "GetReferenceImportJob",
        &json!({ "status": "FINISHED" }),
        &entries[0],
    );
    assert_members(
        case,
        "GetReferenceImportJob",
        &json!({
            "status": "FAILED",
            "statusMessage": SOURCE_FILE_ABSENT_MESSAGE,
        }),
        &entries[1],
    );
}

#[tokio::test]
async fn a_replayed_client_token_returns_the_same_import_job() {
    let emulator = emulator_with_bucket().await;
    let store = create_store(&emulator, "the replayed genomes").await;
    let source = &imported_sources()[0];
    stage(&emulator, source.key, &source.staged().expect("a staged row")).await;

    // The rule generalises over the token's text and over how much of the rest of the
    // request changes on the replay: the token alone decides.
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "identical replay",
            json!({ "clientToken": "import-1", "roleArn": ROLE_ARN, "sources": [source.request()] }),
            json!({ "clientToken": "import-1", "roleArn": ROLE_ARN, "sources": [source.request()] }),
        ),
        (
            "replay naming another role and another source",
            json!({ "clientToken": "import-2", "roleArn": ROLE_ARN, "sources": [source.request()] }),
            json!({
                "clientToken": "import-2",
                "roleArn": "arn:aws:iam::000000000000:role/OmicsOtherRole",
                "sources": [{ "sourceFile": format!("s3://{BUCKET}/genomes/absent.fasta"), "name": "ref-other" }],
            }),
        ),
        (
            "replay of a token that is all punctuation",
            json!({ "clientToken": "::import-3::", "roleArn": ROLE_ARN, "sources": [source.request()] }),
            json!({ "clientToken": "::import-3::", "roleArn": ROLE_ARN, "sources": [source.request()] }),
        ),
    ];

    let mut first = Vec::new();
    for (case, body, _) in &rows {
        let (status, started) = start_import(&emulator, &store, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from StartReferenceImportJob, got {started:?}"
        );
        first.push(started);
    }

    for ((case, _, replay), original) in rows.iter().zip(&first) {
        let (status, body) = start_import(&emulator, &store, replay).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from the replay, got {body:?}"
        );
        for member in ["id", "referenceStoreId", "roleArn", "creationTime"] {
            assert_eq!(
                body.get(member),
                original.get(member),
                "case {case:?}: a replayed clientToken must answer with the original \
                 {member}, got {body:?}"
            );
        }
        // And the job it answered with imported ONCE: its sources are the ones the first
        // call named, however the replay was written.
        let job_id = body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the replay reported no job id"))
            .to_string();
        let settled = settled_job(&emulator, &store, &job_id, case).await;
        let entries = settled
            .get("sources")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: the job reported no sources"))
            .clone();
        assert_eq!(
            entries.len(),
            1,
            "case {case:?}: expected the sources of the first call, got {entries:?}"
        );
        assert_members(
            case,
            "GetReferenceImportJob",
            &json!({ "sourceFile": source.source_file(), "status": "FINISHED" }),
            &entries[0],
        );
    }

    // A start that presents no token is deduped against nothing: each one is its own job,
    // even when every other member is identical.
    let untokened = json!({ "roleArn": ROLE_ARN, "sources": [source.request()] });
    let (_, one) = start_import(&emulator, &store, &untokened).await;
    let (_, two) = start_import(&emulator, &store, &untokened).await;
    assert_ne!(
        one.get("id"),
        two.get("id"),
        "case \"no token at all\": two starts carrying no clientToken must be two jobs, \
         got {one:?} twice"
    );

    // And a token is replayed only against the store its job imports into: a job is held
    // BY a store, so the same token presented for another store starts a job of THAT
    // store rather than answering with the first one's.
    let case = "the same token under another store";
    let other = create_store(&emulator, "another store entirely").await;
    let body = json!({ "clientToken": "import-1", "roleArn": ROLE_ARN, "sources": [source.request()] });
    let (status, elsewhere) = start_import(&emulator, &other, &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from StartReferenceImportJob, got {elsewhere:?}"
    );
    assert_members(
        case,
        "StartReferenceImportJob",
        &json!({ "referenceStoreId": other }),
        &elsewhere,
    );
    assert_ne!(
        elsewhere.get("id"),
        first[0].get("id"),
        "case {case:?}: a token presented for another store must start its own job, \
         got {elsewhere:?}"
    );
}

#[tokio::test]
async fn a_deleted_store_takes_its_references_and_jobs_with_it() {
    let emulator = emulator_with_bucket().await;
    let source = &imported_sources()[0];
    stage(&emulator, source.key, &source.staged().expect("a staged row")).await;

    let store = create_store(&emulator, "a store holding a reference").await;
    let body = json!({
        "roleArn": ROLE_ARN,
        "clientToken": "holds-a-reference",
        "sources": [source.request()],
    });
    let (status, started) = start_import(&emulator, &store, &body).await;
    assert_eq!(
        status, 200,
        "case \"a store holding a reference\": expected 200 from the start, got {started:?}"
    );
    let job_id = started
        .get("id")
        .and_then(Value::as_str)
        .expect("the start reported a job id")
        .to_string();
    let settled = settled_job(&emulator, &store, &job_id, "a store holding a reference").await;
    let reference_id = settled
        .get("sources")
        .and_then(Value::as_array)
        .and_then(|sources| sources.first())
        .and_then(|entry| entry.get("referenceId"))
        .and_then(Value::as_str)
        .expect("the imported source reported its reference")
        .to_string();
    let (status, body) = get_reference_metadata(&emulator, &store, &reference_id).await;
    assert_eq!(
        status, 200,
        "case \"a store holding a reference\": the reference must read back before the \
         delete, got {body:?}"
    );

    // The store goes, and with it everything held inside it: a reference and a job are
    // readable only through the store that holds them, so neither is left behind under an
    // id nothing can reach.
    let (status, body) = emulator
        .call("DELETE", &format!("/referencestore/{store}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"a store holding a reference\": expected 200 from DeleteReferenceStore, \
         got {body:?}"
    );
    for (case, (status, body)) in [
        (
            "the reference of a deleted store",
            get_reference_metadata(&emulator, &store, &reference_id).await,
        ),
        (
            "the import job of a deleted store",
            get_import_job(&emulator, &store, &job_id).await,
        ),
        (
            "the deleted store itself",
            emulator
                .call("GET", &format!("/referencestore/{store}"), None)
                .await,
        ),
    ] {
        assert_eq!(status, 404, "case {case:?}: expected 404, got {body:?}");
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body:?}"
        );
    }
}

#[tokio::test]
async fn an_unknown_store_job_or_reference_is_not_found() {
    let emulator = emulator_with_bucket().await;
    let source = &imported_sources()[0];
    stage(&emulator, source.key, &source.staged().expect("a staged row")).await;
    let store = create_store(&emulator, "the only store").await;
    let other = create_store(&emulator, "another store").await;
    let body = json!({
        "roleArn": ROLE_ARN,
        "clientToken": "the-only-job",
        "sources": [source.request()],
    });
    let (_, started) = start_import(&emulator, &store, &body).await;
    let job_id = started
        .get("id")
        .and_then(Value::as_str)
        .expect("the start reported a job id")
        .to_string();
    let settled = settled_job(&emulator, &store, &job_id, "the only job").await;
    let reference_id = settled
        .get("sources")
        .and_then(Value::as_array)
        .and_then(|sources| sources.first())
        .and_then(|entry| entry.get("referenceId"))
        .and_then(Value::as_str)
        .expect("the imported source reported its reference")
        .to_string();

    // The rule generalises over the id's width and value, across the whole modelled
    // 10..36 length: anything the registry the request addresses does not hold is not
    // found, an id another store really holds included.
    let (min, max) = ID_WIDTH;
    let unheld = [
        "0".repeat(min),
        "9".repeat(min),
        "1".repeat(max),
        "9".repeat(max),
        reference_id.clone(),
    ];
    for id in &unheld {
        let (status, body) = get_import_job(&emulator, &store, id).await;
        assert_eq!(
            status, 404,
            "case {id:?}: expected 404 from GetReferenceImportJob, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {id:?}: expected ResourceNotFoundException, got {body:?}"
        );
    }
    let unheld_references = [
        "0".repeat(min),
        "9".repeat(max),
        job_id.clone(),
    ];
    for id in &unheld_references {
        let (status, body) = get_reference_metadata(&emulator, &store, id).await;
        assert_eq!(
            status, 404,
            "case {id:?}: expected 404 from GetReferenceMetadata, got {body:?}"
        );
    }

    // A job and a reference are held BY a store: neither is reachable through another one.
    let (status, body) = get_import_job(&emulator, &other, &job_id).await;
    assert_eq!(
        status, 404,
        "case \"a job id under another store\": expected 404, got {body:?}"
    );
    let (status, body) = get_reference_metadata(&emulator, &other, &reference_id).await;
    assert_eq!(
        status, 404,
        "case \"a reference id under another store\": expected 404, got {body:?}"
    );

    // And a store no registry holds has no job collection at all, for the start as much as
    // for the reads.
    let absent = "9".repeat(min);
    let (status, body) = start_import(
        &emulator,
        &absent,
        &json!({ "roleArn": ROLE_ARN, "sources": [source.request()] }),
    )
    .await;
    assert_eq!(
        status, 404,
        "case \"a start against an unheld store\": expected 404, got {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ResourceNotFoundException",
        "case \"a start against an unheld store\": expected ResourceNotFoundException, \
         got {body:?}"
    );
    let (status, body) = get_import_job(&emulator, &absent, &job_id).await;
    assert_eq!(
        status, 404,
        "case \"a read against an unheld store\": expected 404, got {body:?}"
    );
}
