// SPDX-License-Identifier: CC0-1.0

//! A submitted DICOM import job SETTLES on its own, whatever the client does next.
//!
//! RULE: `DICOMImportJobProperties$jobStatus` is `@required` and `JobStatus` declares two
//! terminal members, `COMPLETED` and `FAILED`
//! (`smithy_query(query="shape",shape="JobStatus,DICOMImportJobProperties")`), and
//! `GetDICOMImportJob` is how a client learns "more about the job or job progress"
//! (`smithy_query(query="operation",operation="GetDICOMImportJob")`). AWS HealthImaging
//! drives a job it accepted to one of those two statuses itself, so no client action is part
//! of finishing it: once the completion of a job has fallen due, every read of it answers a
//! terminal `jobStatus` with `endedAt` set — at any polling interval, and whether or not the
//! client polled the job at all before then. Nothing the service does on the side of that
//! completion, the output manifests it writes beneath `outputS3Uri` among them, may hold the
//! status back past the instant it fell due.
//!
//! Only a cross-service suite can pin this: the job's results are objects of Amazon S3 and
//! the role the import runs as is IAM's, so a job that owes those results exists only where
//! all three services are mounted on one engine. The medical-imaging crate's own suites
//! reach a job whose input prefix no object store answered about, which owes none.
//!
//! The rows vary what the rule generalises over — what the CLIENT does after the submit:
//! a client that polls the job tightly, one that polls it at an interval wider than the
//! whole completion window, and one that never reads the job until its results are already
//! written, whose single read must then report the job finished.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_medicalimaging_ahigatewayservice::state::IMPORT_JOB_COMPLETION_DELAY;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// The long-term key every emulator publishes, which is what these calls are signed with.
/// The signature itself is never checked: this router runs with request authentication off,
/// as every suite in this crate runs it.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The bucket the imported objects are staged in and the results are written to.
const BUCKET: &str = "healthimaging-settles-shelf";

/// The prefix under that bucket every job's results go to.
const OUTPUT_PREFIX: &str = "results/";

/// A trust policy that lets AWS HealthImaging assume the role it is attached to. It carries
/// none of the characters that are significant in an `application/x-www-form-urlencoded`
/// body.
const HEALTHIMAGING_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"medical-imaging.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// How long a poll loop waits for a condition the service owes before giving up. Far past
/// every span this emulator gives one, so a slow machine does not fail a case the clock
/// would have settled.
const POLL_BUDGET: Duration = Duration::from_secs(60);

/// What one call answered.
struct Answer {
    status: u16,
    body: Bytes,
}

impl Answer {
    /// The body as text, for a JSON or XML answer.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as JSON, `Null` when it is neither JSON nor present.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The member at `path` of a JSON body.
    fn field(&self, path: &[&str]) -> Value {
        let body = self.json();
        let mut cursor = &body;
        for key in path {
            cursor = &cursor[*key];
        }
        cursor.clone()
    }

    /// The member at `path` of a JSON body, as text.
    fn string(&self, path: &[&str]) -> String {
        self.field(path).as_str().unwrap_or_default().to_string()
    }
}

/// The three services this rule spans, over ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_medicalimaging_ahigatewayservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One AWS HealthImaging call that has to succeed.
async fn imaging_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answer = dispatch(
        router,
        method,
        &format!("medical-imaging.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("medical-imaging")),
        ],
        Bytes::from(payload),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from {method} {path}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer
}

/// One Amazon S3 REST call, path-style as the emulator serves it.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: Bytes) -> Answer {
    let credential = authorization("s3");
    dispatch(
        router,
        method,
        &format!("s3.{REGION}.amazonaws.com"),
        path,
        &[("authorization", &credential)],
        body,
    )
    .await
}

/// The text of every `<name>…</name>` element of an XML body.
fn xml_elements(body: &str, name: &str) -> Vec<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let mut found = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find(&open) {
        let from = start + open.len();
        let Some(end) = rest[from..].find(&close) else {
            break;
        };
        found.push(rest[from..from + end].to_string());
        rest = &rest[from + end + close.len()..];
    }
    found
}

/// The keys Amazon S3 lists under one prefix of a bucket.
async fn keys_under(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let listed = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        Bytes::new(),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: expected HTTP 200 listing {prefix}, got {} with {:?}",
        listed.status,
        listed.text()
    );
    xml_elements(&listed.text(), "Key")
}

/// One IAM role created with `trust` as its trust policy, answering its ARN.
async fn role(router: &MultiServiceRouter, name: &str) -> String {
    let created = dispatch(
        router,
        "POST",
        "iam.amazonaws.com",
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization("iam")),
        ],
        Bytes::from(format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={name}\
             &AssumeRolePolicyDocument={HEALTHIMAGING_TRUST}"
        )),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup CreateRole({name}): expected HTTP 200 from IAM, got {} with {:?}",
        created.status,
        created.text()
    );
    let body = created.text();
    xml_elements(&body, "Arn")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("setup CreateRole({name}): no <Arn> in {body}"))
}

/// `value`, padded to an even length with `pad` — every DICOM data element's value has an
/// even length (DICOM PS3.5, data element structure).
fn padded(value: &[u8], pad: u8) -> Vec<u8> {
    let mut bytes = value.to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(pad);
    }
    bytes
}

/// One data element in explicit VR little endian: the tag, the value representation, then
/// the value's length — 32-bit for the value representations DICOM gives the long form, and
/// 16-bit for every other (DICOM PS3.5).
fn element(group: u16, tag: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(group.to_le_bytes());
    out.extend(tag.to_le_bytes());
    out.extend(vr);
    if matches!(vr, b"OB" | b"OW" | b"OF" | b"SQ" | b"UT" | b"UN") {
        out.extend([0_u8, 0]);
        out.extend(
            u32::try_from(value.len())
                .expect("a short value")
                .to_le_bytes(),
        );
    } else {
        out.extend(
            u16::try_from(value.len())
                .expect("a short value")
                .to_le_bytes(),
        );
    }
    out.extend(value);
    out
}

/// The transfer syntax UID of Explicit VR Little Endian, the encoding most DICOM files on
/// disk carry (DICOM PS3.6, registry of transfer syntax UIDs).
const EXPLICIT_VR_LE: &str = "1.2.840.10008.1.2.1";

/// The SOP class every file below declares: Secondary Capture Image Storage.
const SOP_CLASS: &str = "1.2.840.10008.5.1.4.1.1.7";

/// The pixel data every file below carries.
const PIXELS: &[u8] = &[0x01, 0x02, 0x03, 0x04, 0xfd, 0xfe, 0xff, 0x00];

/// One readable DICOM Part 10 file of the given study: the 128-byte preamble, the `DICM`
/// magic code, the file meta group (always explicit VR little endian, as DICOM PS3.10
/// requires) and then the dataset in the transfer syntax the meta group declares.
fn part10(study_uid: &str, series_uid: &str, sop_uid: &str) -> Vec<u8> {
    let meta = {
        let mut meta = Vec::new();
        meta.extend(element(0x0002, 0x0001, b"OB", &[0x00, 0x01]));
        meta.extend(element(
            0x0002,
            0x0002,
            b"UI",
            &padded(SOP_CLASS.as_bytes(), 0),
        ));
        meta.extend(element(0x0002, 0x0003, b"UI", &padded(sop_uid.as_bytes(), 0)));
        meta.extend(element(
            0x0002,
            0x0010,
            b"UI",
            &padded(EXPLICIT_VR_LE.as_bytes(), 0),
        ));
        meta
    };
    let mut dataset = Vec::new();
    for (group, tag, vr, value) in [
        (0x0008_u16, 0x0018_u16, b"UI", padded(sop_uid.as_bytes(), 0)),
        (0x0008, 0x0020, b"DA", padded(b"20240115", b' ')),
        (0x0008, 0x0030, b"TM", padded(b"101500", b' ')),
        (0x0008, 0x0060, b"CS", padded(b"CT", b' ')),
        (0x0010, 0x0010, b"PN", padded(b"SETTLES^ONE", b' ')),
        (0x0010, 0x0020, b"LO", padded(b"PID-1", b' ')),
        (0x0020, 0x000D, b"UI", padded(study_uid.as_bytes(), 0)),
        (0x0020, 0x000E, b"UI", padded(series_uid.as_bytes(), 0)),
        (0x0020, 0x0011, b"IS", padded(b"1", b' ')),
        (0x7FE0, 0x0010, b"OB", padded(PIXELS, 0)),
    ] {
        dataset.extend(element(group, tag, vr, &value));
    }

    let mut file = vec![0_u8; 128];
    file.extend_from_slice(b"DICM");
    // (0002,0000) File Meta Information Group Length: the byte count of the meta group's
    // remaining elements, which is how a reader knows where the dataset begins.
    let group_length = u32::try_from(meta.len()).expect("a short meta group");
    file.extend(element(0x0002, 0x0000, b"UL", &group_length.to_le_bytes()));
    file.extend(meta);
    file.extend(dataset);
    file
}

/// Create a data store and poll `GetDatastore` until it reports `ACTIVE`.
async fn active_datastore(router: &MultiServiceRouter, case: &str) -> String {
    let created = imaging_ok(
        router,
        case,
        "POST",
        "/datastore",
        Some(json!({ "datastoreName": "settles.store", "clientToken": "settles-store" })),
    )
    .await;
    let datastore_id = created.string(&["datastoreId"]);
    let deadline = tokio::time::Instant::now() + POLL_BUDGET;
    loop {
        let read = imaging_ok(
            router,
            case,
            "GET",
            &format!("/datastore/{datastore_id}"),
            None,
        )
        .await;
        let status = read.string(&["datastoreProperties", "datastoreStatus"]);
        if status == "ACTIVE" {
            return datastore_id;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: the data store never reached ACTIVE, last {status:?}"
        );
        tokio::time::sleep(IMPORT_JOB_COMPLETION_DELAY / 20).await;
    }
}

/// One row of the table: what the client does after the submit.
struct SettleCase {
    case: &'static str,
    /// The study the row's own file describes, so one row's import cannot be read as
    /// another's.
    study_uid: &'static str,
    /// How long the client waits between two reads of the job, or `None` for a client that
    /// does not read the job until its results are already written.
    poll_interval: Option<Duration>,
}

/// The rows: a client that polls tightly, one that polls at an interval WIDER than the
/// whole completion window, and one that does not read the job at all until the results it
/// owes are there.
fn settle_cases() -> Vec<SettleCase> {
    vec![
        SettleCase {
            case: "a client that polls the job tightly",
            study_uid: "1.2.826.0.1.3680043.9.7133.1.1",
            poll_interval: Some(IMPORT_JOB_COMPLETION_DELAY / 20),
        },
        SettleCase {
            case: "a client that polls the job wider than the completion window",
            study_uid: "1.2.826.0.1.3680043.9.7133.1.2",
            poll_interval: Some(IMPORT_JOB_COMPLETION_DELAY + IMPORT_JOB_COMPLETION_DELAY / 2),
        },
        SettleCase {
            case: "a client that reads the job only once its results are written",
            study_uid: "1.2.826.0.1.3680043.9.7133.1.3",
            poll_interval: None,
        },
    ]
}

/// RULE (above): a submitted DICOM import job reaches a terminal `jobStatus` on its own.
/// Whatever the client does after the submit, a read taken once the completion has fallen
/// due answers `COMPLETED` (here: every row's input prefix holds one readable DICOM P10
/// file) with `endedAt` set and no `message`, and the study the import read is then
/// searchable — so a poll loop terminates and the flows that depend on the imported image
/// set can proceed.
#[tokio::test]
async fn a_submitted_dicom_import_job_settles_whatever_the_client_does_next() {
    let router = emulator();
    let created = s3(&router, "PUT", &format!("/{BUCKET}"), Bytes::new()).await;
    assert_eq!(
        created.status, 200,
        "setup: expected the bucket to be created, got {} with {:?}",
        created.status,
        created.text()
    );
    let role_arn = role(&router, "HealthImagingSettles").await;
    let datastore_id = active_datastore(&router, "setup").await;

    for (index, row) in settle_cases().into_iter().enumerate() {
        let case = row.case;
        let input_prefix = format!("dicom-{index}/");
        let staged = s3(
            &router,
            "PUT",
            &format!("/{BUCKET}/{input_prefix}slice-1.dcm"),
            Bytes::from(part10(
                row.study_uid,
                &format!("{}.1", row.study_uid),
                &format!("{}.1.1", row.study_uid),
            )),
        )
        .await;
        assert_eq!(
            staged.status, 200,
            "case {case:?}: expected the DICOM file to be staged, got {} with {:?}",
            staged.status,
            staged.text()
        );

        let submitted = imaging_ok(
            &router,
            case,
            "POST",
            &format!("/startDICOMImportJob/datastore/{datastore_id}"),
            Some(json!({
                "clientToken": format!("settles-{index}"),
                "dataAccessRoleArn": role_arn,
                "inputS3Uri": format!("s3://{BUCKET}/{input_prefix}"),
                "outputS3Uri": format!("s3://{BUCKET}/{OUTPUT_PREFIX}"),
                "jobName": "settles.job",
            })),
        )
        .await;
        let job_id = submitted.string(&["jobId"]);
        assert_eq!(
            submitted.string(&["jobStatus"]),
            "SUBMITTED",
            "case {case:?}: expected the submit to answer a non-terminal jobStatus, got \
             {submitted:?}",
            submitted = submitted.text()
        );

        let read = match row.poll_interval {
            // A client that polls the job: every read answers 200, and one of them reports
            // the job finished.
            Some(interval) => {
                let deadline = tokio::time::Instant::now() + POLL_BUDGET;
                loop {
                    let read = imaging_ok(
                        &router,
                        case,
                        "GET",
                        &format!("/getDICOMImportJob/datastore/{datastore_id}/job/{job_id}"),
                        None,
                    )
                    .await;
                    let status = read.string(&["jobProperties", "jobStatus"]);
                    if status == "COMPLETED" || status == "FAILED" {
                        break read;
                    }
                    assert!(
                        status == "SUBMITTED" || status == "IN_PROGRESS",
                        "case {case:?}: expected a modelled jobStatus, got {status:?}"
                    );
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "case {case:?}: the import job never reached a terminal status, last \
                         {status:?}"
                    );
                    tokio::time::sleep(interval).await;
                }
            }
            // A client that never reads the job: the service writes the results of the
            // completion itself, so they appear under the output prefix with nothing asked
            // of this service at all — and the FIRST read of the job, taken then, reports it
            // finished.
            None => {
                let folder = format!("{OUTPUT_PREFIX}{datastore_id}-DicomImport-{job_id}/");
                let summary_key = format!("{folder}job-output-manifest.json");
                let deadline = tokio::time::Instant::now() + POLL_BUDGET;
                loop {
                    let keys = keys_under(&router, case, &folder).await;
                    if keys.contains(&summary_key) {
                        break;
                    }
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "case {case:?}: the job's results were never written without a read of \
                         the job, last listing {keys:?}"
                    );
                    tokio::time::sleep(IMPORT_JOB_COMPLETION_DELAY / 20).await;
                }
                imaging_ok(
                    &router,
                    case,
                    "GET",
                    &format!("/getDICOMImportJob/datastore/{datastore_id}/job/{job_id}"),
                    None,
                )
                .await
            }
        };

        let status = read.string(&["jobProperties", "jobStatus"]);
        assert_eq!(
            status,
            "COMPLETED",
            "case {case:?}: expected a job that imported one readable P10 file to complete, got \
             {status:?} with {body:?}",
            body = read.text()
        );
        assert!(
            read.field(&["jobProperties", "endedAt"]).as_f64().is_some(),
            "case {case:?}: expected an endedAt once the job ended, got {body:?}",
            body = read.text()
        );
        assert!(
            read.field(&["jobProperties", "message"]).is_null(),
            "case {case:?}: expected no message on a job that did not fail, got {body:?}",
            body = read.text()
        );

        // What the finished job leaves: its results under its own output folder, and the
        // study it read, searchable — the flows a client reaches after the import.
        let folder = format!("{OUTPUT_PREFIX}{datastore_id}-DicomImport-{job_id}/");
        let written = keys_under(&router, case, &folder).await;
        assert!(
            written.contains(&format!("{folder}job-output-manifest.json")),
            "case {case:?}: expected the finished job's summary under {folder}, got {written:?}"
        );
        let found = imaging_ok(
            &router,
            case,
            "POST",
            &format!("/datastore/{datastore_id}/searchImageSets"),
            Some(json!({
                "filters": [{
                    "operator": "EQUAL",
                    "values": [{ "DICOMStudyInstanceUID": row.study_uid }],
                }],
            })),
        )
        .await;
        let summaries = found.field(&["imageSetsMetadataSummaries"]);
        let summaries = summaries.as_array().cloned().unwrap_or_default();
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: expected the study the import read to be searchable, got \
             {summaries:?}"
        );
    }
}
