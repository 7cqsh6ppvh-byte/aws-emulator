// SPDX-License-Identifier: CC0-1.0

//! Comprehend's asynchronous entity detection jobs: `StartEntitiesDetectionJob` and
//! the `Describe`/`Stop` operations that read and end what it persisted.
//!
//! THE RULES, each asserted over a SET of inputs rather than over one call:
//!
//! 1. A submission is accepted only when its input configuration matches the model
//!    that would analyse it: a `DocumentReaderConfig` asks for the text of a
//!    semi-structured document to be extracted, which only a custom entity
//!    recognizer trained on such documents reads, so a submission that pairs one
//!    with the service's own pre-trained model is refused with HTTP 400
//!    `InvalidRequestException` and mints NO job — whatever `InputFormat` it names.
//! 2. A submission that names the custom model to analyse with names a resource the
//!    service has to hold: an `EntityRecognizerArn` or a `FlywheelArn` that resolves
//!    to nothing is refused with HTTP 404 `ResourceNotFoundException`.
//! 3. An accepted submission is persisted whole and reported back, unchanged, by the
//!    Describe that reads it; the job walks the documented `JobStatus` machine and
//!    ends `COMPLETED` with the archive it wrote at the location it then reports,
//!    one entry per analysed document carrying the entities the recognizer found.
//! 4. A stop is accepted only for a job that is still owed a transition; a job that
//!    has reached a status it can never leave refuses it, whichever terminal status
//!    it reached, and a `JobId` that names no job is refused as not found.
//! 5. A `ClientRequestToken` re-presented with the same request names the job it
//!    already created rather than creating a second one.

// `std::thread::sleep`, not `tokio::time::sleep`: the workspace's shared `tokio`
// carries no `time` feature, so there is no timer driver. It is safe here only
// because every call below is awaited sequentially on a current-thread runtime with
// nothing in the background.
use std::io::Read;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_comprehend_comprehend_20171127::ops::types::{
    ENTITY_TYPE_VALUES, INPUT_FORMAT_VALUES, JOB_STATUS_VALUES,
};

use crate::comprehend_client::{
    create_bucket_payload, error_code, error_message, Comprehend, ACCOUNT_ID,
};

/// The bucket a run's input and output live in.
const BUCKET: &str = "entities-job-bucket";

/// The role every submission below names.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/ComprehendRole";

/// Longest a suite waits for the clock to owe a job its next status. A job walks two
/// phase spans to a terminal status; this leaves ample head-room on a loaded machine.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(40);

/// The sentence `InvalidRequestException` carries when a `DocumentReaderConfig` is
/// submitted for a job the pre-trained model analyses.
///
/// The service's own fixed `ENTITY_RECOGNIZER_INVALID_INPUT` text: it carries nothing
/// from the request, so every refused row below reads exactly this. Written out here
/// rather than imported from the service, so the suite pins the sentence instead of
/// whatever the code currently believes.
const READER_CONFIG_MESSAGE: &str = "ENTITY_RECOGNIZER_INVALID_INPUT: DocumentReaderConfig \
     field is only valid for Entity Recognizer trained with Semi-Structured documents.";

/// The sentence a refusal naming a custom MODEL that resolves to nothing carries.
const MODEL_NOT_FOUND_MESSAGE: &str = "Could not find specified model.";

/// The sentence a refusal naming any other absent resource carries.
const RESOURCE_NOT_FOUND_MESSAGE: &str = "RESOURCE_NOT_FOUND: Could not find specified resource.";

/// The sentence a stop refused for a job that has reached a terminal status carries.
const ALREADY_TERMINAL_MESSAGE: &str = "Job is already in terminal state.";

/// The sentence every job not-found refusal carries.
const JOB_NOT_FOUND_MESSAGE: &str = "Could not find specified job.";

/// The statuses a job can never leave (`crate::state::TERMINAL_JOB_STATUSES`).
const TERMINAL_STATUSES: &[&str] = &["COMPLETED", "FAILED", "STOPPED"];

/// A document naming a person, an organization and a place, so the recognizer has
/// entities to find in it.
const REPORT_DOCUMENT: &str = "Maria Gonzalez joined Acme Corporation in Seattle last March.";

/// A second document, so a prefix can hold more than one.
const INVOICE_DOCUMENT: &str = "Our support team at Globex Industries resolved the dispute.";

/// A `DocumentReaderConfig`, as the modelled shape declares it: `DocumentReadAction`
/// is its one required member and `TEXTRACT_DETECT_DOCUMENT_TEXT` is one of its
/// declared values (`smithy_query(query="shape",shape="DocumentReaderConfig")`).
fn reader_config() -> Value {
    json!({ "DocumentReadAction": "TEXTRACT_DETECT_DOCUMENT_TEXT" })
}

/// One row of the input-configuration table: the `InputFormat` the submission names
/// (`None` for a submission that names none), whether it carries a
/// `DocumentReaderConfig`, and whether the service accepts it.
struct InputRow {
    case: &'static str,
    input_format: Option<&'static str>,
    reader_config: bool,
    accepted: bool,
}

/// The input configurations rule 1 covers: both modelled `InputFormat` values and the
/// absent member, each with and without a reader configuration.
const INPUT_ROWS: &[InputRow] = &[
    InputRow {
        case: "no reader config, no format",
        input_format: None,
        reader_config: false,
        accepted: true,
    },
    InputRow {
        case: "no reader config, one document per file",
        input_format: Some("ONE_DOC_PER_FILE"),
        reader_config: false,
        accepted: true,
    },
    InputRow {
        case: "no reader config, one document per line",
        input_format: Some("ONE_DOC_PER_LINE"),
        reader_config: false,
        accepted: true,
    },
    InputRow {
        case: "a reader config, no format",
        input_format: None,
        reader_config: true,
        accepted: false,
    },
    InputRow {
        case: "a reader config, one document per file",
        input_format: Some("ONE_DOC_PER_FILE"),
        reader_config: true,
        accepted: false,
    },
    InputRow {
        case: "a reader config, one document per line",
        input_format: Some("ONE_DOC_PER_LINE"),
        reader_config: true,
        accepted: false,
    },
];

/// One row of the named-model table: the member a submission names its model with,
/// the ARN it names, and the sentence the refusal carries.
struct ModelRow {
    case: &'static str,
    member: &'static str,
    arn: &'static str,
    message: &'static str,
}

/// The model references rule 2 covers: an entity recognizer named directly (both ARN
/// forms the member's pattern admits — with and without a version segment) and a
/// flywheel.
const MODEL_ROWS: &[ModelRow] = &[
    ModelRow {
        case: "an entity recognizer",
        member: "EntityRecognizerArn",
        arn: "arn:aws:comprehend:eu-west-1:123456789012:entity-recognizer/orders",
        message: MODEL_NOT_FOUND_MESSAGE,
    },
    ModelRow {
        case: "a version of an entity recognizer",
        member: "EntityRecognizerArn",
        arn: "arn:aws:comprehend:eu-west-1:123456789012:entity-recognizer/orders/version/v2",
        message: MODEL_NOT_FOUND_MESSAGE,
    },
    ModelRow {
        case: "a flywheel",
        member: "FlywheelArn",
        arn: "arn:aws:comprehend:eu-west-1:123456789012:flywheel/orders",
        message: RESOURCE_NOT_FOUND_MESSAGE,
    },
];

/// A submission whose `InputDataConfig` points at `input_uri` under [`BUCKET`] and
/// whose output goes under `output_prefix`.
fn submission(job_name: &str, input_uri: &str, output_prefix: &str) -> Value {
    json!({
        "JobName": job_name,
        "LanguageCode": "en",
        "InputDataConfig": { "S3Uri": format!("s3://{BUCKET}/{input_uri}") },
        "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/{output_prefix}") },
        "DataAccessRoleArn": ROLE_ARN,
    })
}

/// The properties `DescribeEntitiesDetectionJob` reports for `job_id`.
async fn describe(comprehend: &Comprehend, job_id: &str) -> Value {
    let output = comprehend
        .ok("DescribeEntitiesDetectionJob", &json!({ "JobId": job_id }))
        .await;
    output["EntitiesDetectionJobProperties"].clone()
}

/// Poll `job_id` until the clock owes it a status in `wanted`, returning every status
/// seen in order and the properties it then reports.
async fn polled_until(
    comprehend: &Comprehend,
    case: &str,
    job_id: &str,
    wanted: &[&str],
) -> (Vec<String>, Value) {
    let started = Instant::now();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let properties = describe(comprehend, job_id).await;
        let status = properties["JobStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            JOB_STATUS_VALUES.contains(&status.as_str()),
            "case {case:?}: {status:?} is not a modelled JobStatus: {properties}"
        );
        if seen.last() != Some(&status) {
            seen.push(status.clone());
        }
        if wanted.contains(&status.as_str()) {
            return (seen, properties);
        }
        assert!(
            started.elapsed() < SETTLE_TIMEOUT,
            "case {case:?}: the job never reached one of {wanted:?}; statuses seen: {seen:?}"
        );
        sleep(POLL_PAUSE);
    }
}

/// Create `BUCKET`, so a run's reads and writes have somewhere to go.
async fn create_bucket(comprehend: &Comprehend) {
    let (status, body) = comprehend
        .s3("PUT", &format!("/{BUCKET}"), create_bucket_payload().as_bytes())
        .await;
    assert_eq!(
        status,
        200,
        "CreateBucket {BUCKET}: expected 200, got {status}: {:?}",
        String::from_utf8_lossy(&body)
    );
}

/// Write one object into `BUCKET`.
async fn put_object(comprehend: &Comprehend, key: &str, body: &[u8]) {
    let (status, response) = comprehend
        .s3("PUT", &format!("/{BUCKET}/{key}"), body)
        .await;
    assert_eq!(
        status,
        200,
        "PutObject {key}: expected 200, got {status}: {:?}",
        String::from_utf8_lossy(&response)
    );
}

/// The JSON documents the `output.tar.gz` at `archive` holds: it is gunzipped, its
/// single `output` member is read, and each line is parsed.
fn archive_entries(case: &str, archive: &[u8]) -> Vec<Value> {
    let decoder = flate2::read::GzDecoder::new(archive);
    let mut tar = tar::Archive::new(decoder);
    let mut body = String::new();
    for entry in tar
        .entries()
        .unwrap_or_else(|error| panic!("case {case:?}: the output archive is not a tar: {error}"))
    {
        let mut entry = entry
            .unwrap_or_else(|error| panic!("case {case:?}: unreadable archive entry: {error}"));
        entry
            .read_to_string(&mut body)
            .unwrap_or_else(|error| panic!("case {case:?}: unreadable archive member: {error}"));
    }
    body.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("case {case:?}: output line {line:?} is not JSON: {error}")
            })
        })
        .collect()
}

/// The characters of `text` from `begin` up to `end`, the half-open span of
/// zero-based character offsets an entity reports.
fn slice(text: &str, begin: usize, end: usize) -> String {
    text.chars().skip(begin).take(end - begin).collect()
}

#[tokio::test]
async fn a_reader_config_is_refused_for_a_job_the_pretrained_model_analyses() {
    let comprehend = Comprehend::new();

    // The table covers every modelled `InputFormat` value, and the absent member
    // besides: the rule holds whichever one the submission names.
    for format in INPUT_FORMAT_VALUES {
        assert!(
            INPUT_ROWS
                .iter()
                .any(|row| row.input_format == Some(*format)),
            "the table must cover the modelled InputFormat {format:?}"
        );
    }
    assert!(
        INPUT_ROWS.iter().any(|row| row.input_format.is_none()),
        "the table must cover a submission naming no InputFormat"
    );

    for row in INPUT_ROWS {
        let case = row.case;
        let mut body = submission("input-config-row", "in/", "out/");
        if let Some(format) = row.input_format {
            body["InputDataConfig"]["InputFormat"] = json!(format);
        }
        if row.reader_config {
            body["InputDataConfig"]["DocumentReaderConfig"] = reader_config();
        }
        let (status, response) = comprehend.call("StartEntitiesDetectionJob", &body).await;

        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: this configuration is analysed, expected 200, got {status}: \
                 {response}"
            );
            assert_eq!(
                response["JobStatus"].as_str(),
                Some("SUBMITTED"),
                "case {case:?}: a freshly started job must be SUBMITTED, got {response}"
            );
            // The pre-trained model analysed it, so there is no custom model ARN to
            // report.
            assert!(
                response["EntityRecognizerArn"].is_null(),
                "case {case:?}: a job the pre-trained model analyses names no custom \
                 recognizer, got {response}"
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "InvalidRequestException",
            "case {case:?}: expected InvalidRequestException, got {response}"
        );
        assert_eq!(
            error_message(&response),
            READER_CONFIG_MESSAGE,
            "case {case:?}: expected the service's fixed ENTITY_RECOGNIZER_INVALID_INPUT \
             text, got {response}"
        );
    }
}

#[tokio::test]
async fn a_refused_submission_mints_no_entities_job() {
    let comprehend = Comprehend::new();
    let refused_row = INPUT_ROWS
        .iter()
        .find(|row| !row.accepted)
        .expect("the table holds a refused configuration");

    // A refused submission is refused WHOLE: nothing of it is persisted, so the
    // accepted twin below is the only job the name resolves to.
    let mut body = submission("refused-entities-job", "in/", "out/");
    body["InputDataConfig"]["DocumentReaderConfig"] = reader_config();
    if let Some(format) = refused_row.input_format {
        body["InputDataConfig"]["InputFormat"] = json!(format);
    }
    let (status, response) = comprehend.call("StartEntitiesDetectionJob", &body).await;
    assert_eq!(
        status, 400,
        "case {:?}: expected 400, got {status}: {response}",
        refused_row.case
    );

    // The same submission with the reader configuration dropped is accepted, and the
    // job it mints is the one the Describe then reports.
    body["InputDataConfig"]
        .as_object_mut()
        .expect("the input configuration is an object")
        .remove("DocumentReaderConfig");
    let accepted = comprehend.ok("StartEntitiesDetectionJob", &body).await;
    let job_id = accepted["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a JobId, got {accepted}"))
        .to_string();
    let properties = describe(&comprehend, &job_id).await;
    assert_eq!(
        properties["JobName"].as_str(),
        Some("refused-entities-job"),
        "the accepted job is the one the name now resolves to, got {properties}"
    );
}

#[tokio::test]
async fn a_submission_naming_a_model_the_service_does_not_hold_is_refused() {
    let comprehend = Comprehend::new();

    for row in MODEL_ROWS {
        let case = row.case;
        let mut body = submission("named-model-row", "in/", "out/");
        body[row.member] = json!(row.arn);
        let (status, response) = comprehend.call("StartEntitiesDetectionJob", &body).await;
        // A modelled client refusal is served with 400 on this route, whatever
        // `httpError` the shape declares — what this row asserts is the error the
        // service chose.
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {response}"
        );
        assert_eq!(
            error_message(&response),
            row.message,
            "case {case:?}: expected the service's fixed not-found text, got {response}"
        );
    }
}

#[tokio::test]
async fn an_entities_job_is_persisted_and_its_run_writes_the_entities_it_found() {
    let comprehend = Comprehend::with_object_storage();
    create_bucket(&comprehend).await;
    put_object(&comprehend, "corpus/report.txt", REPORT_DOCUMENT.as_bytes()).await;
    put_object(&comprehend, "corpus/invoice.txt", INVOICE_DOCUMENT.as_bytes()).await;

    let case = "two files, one document per file";
    let mut body = submission("entities-run", "corpus/", "entities-out/");
    body["InputDataConfig"]["InputFormat"] = json!("ONE_DOC_PER_FILE");
    body["VolumeKmsKeyId"] = json!("1234abcd-12ab-34cd-56ef-1234567890ab");
    body["Tags"] = json!([{ "Key": "Department", "Value": "Sales" }]);
    let submitted = comprehend.ok("StartEntitiesDetectionJob", &body).await;
    let job_id = submitted["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {submitted}"))
        .to_string();
    assert_eq!(
        submitted["JobArn"].as_str(),
        Some(
            format!("arn:aws:comprehend:eu-west-1:{ACCOUNT_ID}:entities-detection-job/{job_id}")
                .as_str()
        ),
        "case {case:?}: the job's ARN names its own resource type, region and id, got \
         {submitted}"
    );

    // The submission is reported back member for member, by the Describe that reads
    // the record rather than the request.
    let submitted_properties = describe(&comprehend, &job_id).await;
    assert_eq!(
        submitted_properties["InputDataConfig"],
        body["InputDataConfig"],
        "case {case:?}: the input configuration is reported as submitted, got \
         {submitted_properties}"
    );
    assert_eq!(
        submitted_properties["LanguageCode"].as_str(),
        Some("en"),
        "case {case:?}: the language is reported as submitted, got {submitted_properties}"
    );
    assert_eq!(
        submitted_properties["DataAccessRoleArn"].as_str(),
        Some(ROLE_ARN),
        "case {case:?}: the role is reported as submitted, got {submitted_properties}"
    );
    assert_eq!(
        submitted_properties["VolumeKmsKeyId"].as_str(),
        Some("1234abcd-12ab-34cd-56ef-1234567890ab"),
        "case {case:?}: the volume key is reported as submitted, got {submitted_properties}"
    );
    assert!(
        submitted_properties["EntityRecognizerArn"].is_null()
            && submitted_properties["FlywheelArn"].is_null(),
        "case {case:?}: a job the pre-trained model analyses names no model, got \
         {submitted_properties}"
    );

    let (seen, properties) = polled_until(&comprehend, case, &job_id, TERMINAL_STATUSES).await;
    assert_eq!(
        seen.last().map(String::as_str),
        Some("COMPLETED"),
        "case {case:?}: expected the run to COMPLETE, saw {seen:?}: {properties}"
    );
    assert!(
        seen.iter().any(|status| status == "IN_PROGRESS"),
        "case {case:?}: a running job must be observable as IN_PROGRESS, saw {seen:?}: \
         {properties}"
    );

    // A finished job reports the archive's own location, under the prefix the
    // submission named and in the per-job directory the output documentation
    // describes.
    let reported = properties["OutputDataConfig"]["S3Uri"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        reported,
        format!("s3://{BUCKET}/entities-out/{ACCOUNT_ID}-NER-{job_id}/output/output.tar.gz"),
        "case {case:?}: expected the archive's own location, got {properties}"
    );

    let key = reported
        .strip_prefix(&format!("s3://{BUCKET}/"))
        .unwrap_or_default()
        .to_string();
    let (status, archive) = comprehend.s3("GET", &format!("/{BUCKET}/{key}"), b"").await;
    assert_eq!(
        status, 200,
        "case {case:?}: the reported output archive must be readable, got {status}"
    );
    let entries = archive_entries(case, &archive);
    let documents = [
        ("invoice.txt", INVOICE_DOCUMENT),
        ("report.txt", REPORT_DOCUMENT),
    ];
    assert_eq!(
        entries.len(),
        documents.len(),
        "case {case:?}: expected one entry per analysed document, got {entries:?}"
    );

    for (entry, (file, document)) in entries.iter().zip(documents) {
        assert_eq!(
            entry["File"].as_str(),
            Some(file),
            "case {case:?}: an entry names the file it came from, got {entry}"
        );
        assert!(
            entry.get("Line").is_none(),
            "case {case:?}: a one-document-per-file entry carries no Line, got {entry}"
        );
        let entities = entry["Entities"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected Entities, got {entry}"));
        assert!(
            !entities.is_empty(),
            "case {case:?}: expected the entities of {document:?}, got {entry}"
        );
        for entity in entities {
            let begin = entity["BeginOffset"].as_u64().unwrap_or_default() as usize;
            let end = entity["EndOffset"].as_u64().unwrap_or_default() as usize;
            assert!(
                begin < end,
                "case {case:?}: expected a non-empty span, got {entity}"
            );
            // The entity is a span of the document ITSELF: slicing the document by
            // the offsets reported returns the text reported.
            assert_eq!(
                slice(document, begin, end),
                entity["Text"].as_str().unwrap_or_default(),
                "case {case:?}: the offsets must span the entity's own text in {document:?}, \
                 got {entity}"
            );
            let entity_type = entity["Type"].as_str().unwrap_or_default();
            assert!(
                ENTITY_TYPE_VALUES.contains(&entity_type),
                "case {case:?}: {entity_type:?} is not a modelled EntityType, got {entity}"
            );
            let score = entity["Score"].as_f64().unwrap_or_default();
            assert!(
                score > 0.0 && score <= 1.0,
                "case {case:?}: expected a Score in (0, 1], got {entity}"
            );
        }
    }

    // Reading a settled job never moves it on.
    let once = describe(&comprehend, &job_id).await;
    let twice = describe(&comprehend, &job_id).await;
    assert_eq!(
        once, twice,
        "case {case:?}: reading a finished job changed it: {once} then {twice}"
    );
}

#[tokio::test]
async fn a_stop_is_accepted_only_while_a_transition_is_still_owed() {
    let comprehend = Comprehend::with_object_storage();
    create_bucket(&comprehend).await;
    put_object(&comprehend, "stop/doc.txt", REPORT_DOCUMENT.as_bytes()).await;

    // Two jobs whose runs end in DIFFERENT terminal statuses: one whose input the
    // emulator reads (COMPLETED) and one pointing at a bucket that does not exist, so
    // its run cannot read anything (FAILED). Both are started before either is polled,
    // so their spans overlap.
    let completing = comprehend
        .ok(
            "StartEntitiesDetectionJob",
            &submission("stop-completed", "stop/", "stop-out/"),
        )
        .await;
    let mut failing_body = submission("stop-failed", "stop/", "stop-out/");
    failing_body["InputDataConfig"]["S3Uri"] = json!("s3://no-such-entities-bucket/in/");
    let failing = comprehend
        .ok("StartEntitiesDetectionJob", &failing_body)
        .await;

    for (case, started, wanted) in [
        ("a completed job", &completing, "COMPLETED"),
        ("a failed job", &failing, "FAILED"),
    ] {
        let job_id = started["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {started}"))
            .to_string();
        let (_, properties) = polled_until(&comprehend, case, &job_id, TERMINAL_STATUSES).await;
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some(wanted),
            "case {case:?}: expected the run to end {wanted}, got {properties}"
        );

        // A job that has reached a status it can never leave has nothing to mark for
        // termination, so the stop is refused and the record keeps that status.
        let (status, response) = comprehend
            .call("StopEntitiesDetectionJob", &json!({ "JobId": job_id }))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "InvalidRequestException",
            "case {case:?}: expected InvalidRequestException, got {response}"
        );
        assert_eq!(
            error_message(&response),
            ALREADY_TERMINAL_MESSAGE,
            "case {case:?}: expected the service's fixed terminal-state text, got {response}"
        );
        let after = describe(&comprehend, &job_id).await;
        assert_eq!(
            after["JobStatus"].as_str(),
            Some(wanted),
            "case {case:?}: a refused stop changes nothing, got {after}"
        );
    }

    // A job still owed a transition accepts the stop and is marked for termination.
    let running = comprehend
        .ok(
            "StartEntitiesDetectionJob",
            &submission("stop-running", "stop/", "stop-out/"),
        )
        .await;
    let job_id = running["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a JobId, got {running}"))
        .to_string();
    let stopped = comprehend
        .ok("StopEntitiesDetectionJob", &json!({ "JobId": job_id }))
        .await;
    assert_eq!(
        stopped["JobStatus"].as_str(),
        Some("STOP_REQUESTED"),
        "a job still owed a transition is marked for termination, got {stopped}"
    );
    assert_eq!(
        stopped["JobId"].as_str(),
        Some(job_id.as_str()),
        "the stop names the job it marked, got {stopped}"
    );
    let (_, settled) = polled_until(&comprehend, "a stopped job", &job_id, TERMINAL_STATUSES).await;
    assert_eq!(
        settled["JobStatus"].as_str(),
        Some("STOPPED"),
        "the clock owes a stopped job STOPPED, got {settled}"
    );

    // A `JobId` that names no job is refused as not found, by both readers of the
    // family's records.
    for operation in ["StopEntitiesDetectionJob", "DescribeEntitiesDetectionJob"] {
        let (status, response) = comprehend
            .call(operation, &json!({ "JobId": "0123456789abcdef0123456789abcdef" }))
            .await;
        assert_eq!(
            status, 400,
            "case {operation:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "JobNotFoundException",
            "case {operation:?}: expected JobNotFoundException, got {response}"
        );
        assert_eq!(
            error_message(&response),
            JOB_NOT_FOUND_MESSAGE,
            "case {operation:?}: expected the service's fixed not-found text, got {response}"
        );
    }
}

#[tokio::test]
async fn a_repeated_client_request_token_names_the_job_it_already_created() {
    let comprehend = Comprehend::new();
    let mut body = submission("idempotent-entities-job", "in/", "out/");
    body["ClientRequestToken"] = json!("entities-token-1");

    let first = comprehend.ok("StartEntitiesDetectionJob", &body).await;
    let second = comprehend.ok("StartEntitiesDetectionJob", &body).await;
    assert_eq!(
        first["JobId"], second["JobId"],
        "the same token with the same request names one job, got {first} then {second}"
    );

    // The pair identifies the submission, so the same token carrying a DIFFERENT
    // request is a different submission and gets a job of its own.
    let mut other = body.clone();
    other["JobName"] = json!("other-entities-job");
    let third = comprehend.ok("StartEntitiesDetectionJob", &other).await;
    assert_ne!(
        first["JobId"], third["JobId"],
        "a token carrying another request is another submission, got {first} then {third}"
    );

    // The replayed token still resolves to the FIRST job: the record the second call
    // answered with is the one the Describe reads.
    let first_properties = describe(&comprehend, first["JobId"].as_str().unwrap_or_default()).await;
    assert_eq!(
        first_properties["JobName"].as_str(),
        Some("idempotent-entities-job"),
        "the replayed token still names the first job, got {first_properties}"
    );
}
