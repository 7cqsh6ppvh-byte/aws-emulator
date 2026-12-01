// SPDX-License-Identifier: CC0-1.0

//! Comprehend's targeted sentiment detection jobs: `StartTargetedSentimentDetectionJob`
//! and the `Describe`/`List`/`Stop` operations that read and end what it persisted.
//!
//! THE RULES, each asserted over a SET of inputs rather than over one call:
//!
//! 1. A `Start*DetectionJob` submission is accepted only when its `InputDataConfig`
//!    names a configuration the service analyses: a `DocumentReaderConfig` describes
//!    the text extraction of ONE file, so it is admitted only with the input format
//!    that reads a file as one document, and any other format refuses the submission
//!    with HTTP 400 `InvalidRequestException` and mints NO job. The rule is a
//!    property of a submitted `InputDataConfig`, so the first suite asserts it over
//!    EVERY `Start*DetectionJob` family this emulator implements and over every
//!    modelled `InputFormat` value.
//! 2. An accepted submission is persisted whole and reported back, unchanged, by the
//!    Describe and the List that read it; the job walks the documented `JobStatus`
//!    machine, and a run whose documents this emulator reads ends `COMPLETED` with
//!    the archive it wrote at the location the job then reports.
//! 3. A stop is accepted only for a job that is still owed a transition; a job that
//!    has reached a status it can never leave refuses it, whichever terminal status
//!    it reached.
//! 4. The job reads the one language its `LanguageCode` documentation names
//!    ("Currently, English is the only supported language"), and every other value
//!    the enum declares is refused at the request-validation boundary.

// `std::thread::sleep`, not `tokio::time::sleep`: the workspace's shared `tokio`
// carries no `time` feature, so there is no timer driver. It is safe here only
// because every call below is awaited sequentially on a current-thread runtime with
// nothing in the background.
use std::io::Read;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_comprehend_comprehend_20171127::ops::types::{
    INPUT_FORMAT_VALUES, JOB_STATUS_VALUES, LANGUAGE_CODE_VALUES,
};

use crate::comprehend_client::{
    create_bucket_payload, error_code, error_message, Comprehend, ACCOUNT_ID, REGION,
};

/// The bucket a run's input and output live in.
const BUCKET: &str = "targeted-sentiment-bucket";

/// The role every submission below names.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/ComprehendRole";

/// Longest a suite waits for the clock to owe a job its next status. A job walks two
/// phase spans (`crate::state::LIFECYCLE_PHASE_SPAN` each) to a terminal status; this
/// leaves ample head-room on a loaded machine.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(40);

/// The sentence `InvalidRequestException` carries when a `DocumentReaderConfig` is
/// paired with an input format that reads a file as several documents.
///
/// The service's own fixed `INVALID_INPUT_DATA_CONFIG` text: it carries nothing from
/// the request, so every refused row below reads exactly this. Written out here
/// rather than imported from the service, so the suite pins the sentence instead of
/// whatever the code currently believes.
const READER_CONFIG_MESSAGE: &str = "INVALID_INPUT_DATA_CONFIG: Only ONE_DOC_PER_FILE input \
     format is supported with DocumentReaderConfig";

/// The sentence a stop refused for a job that has reached a terminal status carries.
const ALREADY_TERMINAL_MESSAGE: &str = "Job is already in terminal state.";

/// The sentence every job not-found refusal carries.
const JOB_NOT_FOUND_MESSAGE: &str = "Could not find specified job.";

/// The most bytes of ONE document a run's analysis reads
/// (`crate::state::MAX_ANALYSED_DOCUMENT_BYTES`).
///
/// The emulator's own bound on what one document's analysis may cost, not an AWS
/// quota. Written out here rather than imported from the service, so the suite pins
/// the bound it asserts around instead of whatever the code currently believes.
const MAX_ANALYSED_DOCUMENT_BYTES: usize = 64 * 1024;

/// A document naming people and products, so the analyser has entities to place and
/// sentiment-bearing words around them.
const REVIEW_DOCUMENT: &str =
    "Maria loves the new laptop, but the broken screen disappointed her badly.";

/// A second document, so a prefix can hold more than one line.
const INVOICE_DOCUMENT: &str = "Our support team at Acme resolved the invoice dispute quickly.";

/// A `DocumentReaderConfig`, as the modelled shape declares it: `DocumentReadAction`
/// is its one required member and `TEXTRACT_DETECT_DOCUMENT_TEXT` is one of its
/// declared values (`smithy_query(query="shape",shape="DocumentReaderConfig")`).
fn reader_config() -> Value {
    json!({ "DocumentReadAction": "TEXTRACT_DETECT_DOCUMENT_TEXT" })
}

/// One `Start*DetectionJob` operation whose input models an `InputDataConfig`, with
/// the members its own input requires beside it.
struct Family {
    start: &'static str,
    /// The language every row of this family submits, or `None` for the family whose
    /// input models no `LanguageCode` (dominant language detects it).
    language: Option<&'static str>,
    /// The `Mode` the PII family's input requires; `None` for every other family.
    mode: Option<&'static str>,
}

/// Every `Start*DetectionJob` family this emulator implements, so rule 1 is asserted
/// where it holds rather than on the targeted-sentiment family alone.
const FAMILIES: &[Family] = &[
    Family {
        start: "StartTargetedSentimentDetectionJob",
        language: Some("en"),
        mode: None,
    },
    Family {
        start: "StartSentimentDetectionJob",
        language: Some("en"),
        mode: None,
    },
    Family {
        start: "StartKeyPhrasesDetectionJob",
        language: Some("en"),
        mode: None,
    },
    Family {
        start: "StartDominantLanguageDetectionJob",
        language: None,
        mode: None,
    },
    Family {
        start: "StartPiiEntitiesDetectionJob",
        language: Some("en"),
        mode: Some("ONLY_OFFSETS"),
    },
];

/// One row of the run table: how the input is split into documents, the objects the
/// input prefix holds, and the `(File, Line)` of every output entry the run owes, in
/// archive order.
struct Run {
    case: &'static str,
    input_format: Option<&'static str>,
    objects: Vec<(&'static str, String)>,
    entries: &'static [(&'static str, Option<usize>)],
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
        accepted: true,
    },
    InputRow {
        case: "a reader config, one document per file",
        input_format: Some("ONE_DOC_PER_FILE"),
        reader_config: true,
        accepted: true,
    },
    InputRow {
        case: "a reader config, one document per line",
        input_format: Some("ONE_DOC_PER_LINE"),
        reader_config: true,
        accepted: false,
    },
];

/// A submission for `family` whose `InputDataConfig` is `row`'s, named `job_name`.
fn submission(family: &Family, row: &InputRow, job_name: &str) -> Value {
    let mut input = json!({ "S3Uri": "s3://submission-bucket/in/" });
    if let Some(format) = row.input_format {
        input["InputFormat"] = json!(format);
    }
    if row.reader_config {
        input["DocumentReaderConfig"] = reader_config();
    }
    let mut body = json!({
        "JobName": job_name,
        "InputDataConfig": input,
        "OutputDataConfig": { "S3Uri": "s3://submission-bucket/out/" },
        "DataAccessRoleArn": ROLE_ARN,
    });
    if let Some(language) = family.language {
        body["LanguageCode"] = json!(language);
    }
    if let Some(mode) = family.mode {
        body["Mode"] = json!(mode);
    }
    body
}

/// The properties `DescribeTargetedSentimentDetectionJob` reports for `job_id`.
async fn describe(comprehend: &Comprehend, job_id: &str) -> Value {
    let output = comprehend
        .ok(
            "DescribeTargetedSentimentDetectionJob",
            &json!({ "JobId": job_id }),
        )
        .await;
    output["TargetedSentimentDetectionJobProperties"].clone()
}

/// The jobs `ListTargetedSentimentDetectionJobs` reports under the name `job_name`.
async fn listed(comprehend: &Comprehend, job_name: &str) -> Vec<Value> {
    let output = comprehend
        .ok(
            "ListTargetedSentimentDetectionJobs",
            &json!({ "Filter": { "JobName": job_name } }),
        )
        .await;
    output["TargetedSentimentDetectionJobPropertiesList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Poll `job_id` until the clock owes it a status in `wanted`, returning the
/// properties it then reports.
async fn polled_until(
    comprehend: &Comprehend,
    case: &str,
    job_id: &str,
    wanted: &[&str],
) -> Value {
    let started = Instant::now();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let properties = describe(comprehend, job_id).await;
        let status = properties["JobStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if seen.last() != Some(&status) {
            seen.push(status.clone());
        }
        if wanted.contains(&status.as_str()) {
            return properties;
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
/// zero-based character offsets a mention reports.
fn slice(text: &str, begin: usize, end: usize) -> String {
    text.chars().skip(begin).take(end - begin).collect()
}

/// The mentions one analysed document's entities name, as `(Text, Type, Sentiment)`
/// triples in reported order.
fn mention_summary(entities: &[Value]) -> Vec<(String, String, String)> {
    entities
        .iter()
        .flat_map(|entity| {
            entity["Mentions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
        })
        .map(|mention| {
            (
                mention["Text"].as_str().unwrap_or_default().to_string(),
                mention["Type"].as_str().unwrap_or_default().to_string(),
                mention["MentionSentiment"]["Sentiment"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_reader_config_is_admitted_only_with_the_one_document_per_file_format() {
    let comprehend = Comprehend::new();

    // The table covers every modelled `InputFormat` value, and the absent member
    // besides.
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

    for family in FAMILIES {
        for row in INPUT_ROWS {
            let case = format!("{}: {}", family.start, row.case);
            let body = submission(family, row, "input-config-row");
            let (status, response) = comprehend.call(family.start, &body).await;

            if row.accepted {
                assert_eq!(
                    status, 200,
                    "case {case:?}: this configuration is analysed, expected 200, got \
                     {status}: {response}"
                );
                assert_eq!(
                    response["JobStatus"].as_str(),
                    Some("SUBMITTED"),
                    "case {case:?}: a freshly started job must be SUBMITTED, got {response}"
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
                "case {case:?}: expected the service's fixed INVALID_INPUT_DATA_CONFIG \
                 text, got {response}"
            );
        }
    }
}

#[tokio::test]
async fn a_refused_submission_mints_no_targeted_sentiment_job() {
    let comprehend = Comprehend::new();
    let family = &FAMILIES[0];
    let refused_row = INPUT_ROWS
        .iter()
        .find(|row| !row.accepted)
        .expect("the table holds a refused configuration");

    // Every refused row is refused under its own job name, and the name then names
    // nothing: a refusal that had minted a job would list one.
    let job_name = "refused-targeted-job";
    let (status, response) = comprehend
        .call(family.start, &submission(family, refused_row, job_name))
        .await;
    assert_eq!(
        status, 400,
        "case {:?}: expected 400, got {status}: {response}",
        refused_row.case
    );
    assert!(
        listed(&comprehend, job_name).await.is_empty(),
        "case {:?}: a refused submission must mint no job, but one is listed under \
         {job_name:?}",
        refused_row.case
    );

    // The same submission with the reader configuration dropped is accepted, and
    // then exactly ONE job carries the name.
    let accepted_row = INPUT_ROWS
        .iter()
        .find(|row| row.accepted && row.input_format == refused_row.input_format)
        .expect("the table holds the same format without a reader config");
    let started = comprehend
        .ok(family.start, &submission(family, accepted_row, job_name))
        .await;
    let jobs = listed(&comprehend, job_name).await;
    assert_eq!(
        jobs.len(),
        1,
        "case {:?}: expected exactly the accepted job under {job_name:?}, got {jobs:?}",
        accepted_row.case
    );
    assert_eq!(
        jobs[0]["JobId"].as_str(),
        started["JobId"].as_str(),
        "case {:?}: the listed job must be the accepted one, got {jobs:?}",
        accepted_row.case
    );
}

#[tokio::test]
async fn a_started_job_is_persisted_and_read_back_whole() {
    let comprehend = Comprehend::new();

    // Rows differing along which optional members the submission carries: every one
    // of them comes back from the store unchanged.
    let rows: &[(&str, Value)] = &[
        (
            "every optional member set",
            json!({
                "JobName": "targeted-full",
                "LanguageCode": "en",
                "InputDataConfig": {
                    "S3Uri": "s3://targeted-full/in/",
                    "InputFormat": "ONE_DOC_PER_LINE",
                },
                "OutputDataConfig": {
                    "S3Uri": "s3://targeted-full/out/",
                    "KmsKeyId": "arn:aws:kms:eu-west-1:000000000000:key/abcd-1234",
                },
                "DataAccessRoleArn": ROLE_ARN,
                "VolumeKmsKeyId": "1234abcd-12ab-34cd-56ef-1234567890ab",
                "VpcConfig": {
                    "SecurityGroupIds": ["sg-0123456789abcdef0"],
                    "Subnets": ["subnet-0123456789abcdef0", "subnet-0fedcba9876543210"],
                },
                "Tags": [{ "Key": "team", "Value": "research" }, { "Key": "cost-centre" }],
            }),
        ),
        (
            "only the required members",
            json!({
                "LanguageCode": "en",
                "InputDataConfig": { "S3Uri": "s3://targeted-min/corpus/" },
                "OutputDataConfig": { "S3Uri": "s3://targeted-min/results/" },
                "DataAccessRoleArn": "arn:aws:iam::210987654321:role/path/to/OtherRole",
            }),
        ),
    ];

    for (case, body) in rows {
        let output = comprehend
            .ok("StartTargetedSentimentDetectionJob", body)
            .await;
        let job_id = output["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {output}"))
            .to_string();
        let job_arn = output["JobArn"].as_str().unwrap_or_default().to_string();

        assert!(
            job_id.len() == 32 && job_id.chars().all(|c| c.is_ascii_hexdigit()),
            "case {case:?}: expected a 32-character hex JobId, got {job_id:?}"
        );
        // The ARN form the output member's own documentation states.
        assert_eq!(
            job_arn,
            format!(
                "arn:aws:comprehend:{REGION}:{ACCOUNT_ID}:targeted-sentiment-detection-job/\
                 {job_id}"
            ),
            "case {case:?}: unexpected JobArn"
        );

        let properties = describe(&comprehend, &job_id).await;
        assert_eq!(
            properties["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: Describe reported a different JobId: {properties}"
        );
        assert_eq!(
            properties["JobArn"].as_str(),
            Some(job_arn.as_str()),
            "case {case:?}: Describe reported a different JobArn: {properties}"
        );
        // The submitted members come back unchanged. `OutputDataConfig` is left out:
        // its `S3Uri` becomes the archive's own location once a run has written one,
        // which the run suite asserts.
        for member in [
            "JobName",
            "LanguageCode",
            "InputDataConfig",
            "DataAccessRoleArn",
            "VolumeKmsKeyId",
            "VpcConfig",
        ] {
            let submitted = body.get(member).cloned().unwrap_or(Value::Null);
            let reported = properties.get(member).cloned().unwrap_or(Value::Null);
            assert_eq!(
                reported, submitted,
                "case {case:?}: Describe must report the {member} Start was called with, \
                 got {reported} for {submitted}"
            );
        }
        assert!(
            properties["SubmitTime"].as_f64().is_some_and(|at| at > 0.0),
            "case {case:?}: expected a populated SubmitTime, got {properties}"
        );
        assert!(
            JOB_STATUS_VALUES.contains(&properties["JobStatus"].as_str().unwrap_or_default()),
            "case {case:?}: unexpected JobStatus in {properties}"
        );

        // A job of ANOTHER family is not a targeted sentiment job: each family has
        // its own id space, so the Describe refuses an id it never minted.
        let sentiment = comprehend
            .ok(
                "StartSentimentDetectionJob",
                &json!({
                    "LanguageCode": "en",
                    "InputDataConfig": { "S3Uri": "s3://targeted-min/corpus/" },
                    "OutputDataConfig": { "S3Uri": "s3://targeted-min/results/" },
                    "DataAccessRoleArn": ROLE_ARN,
                }),
            )
            .await;
        for foreign in [
            sentiment["JobId"].as_str().unwrap_or_default().to_string(),
            "00000000000000000000000000000000".to_string(),
            "a".to_string(),
        ] {
            let (status, response) = comprehend
                .call(
                    "DescribeTargetedSentimentDetectionJob",
                    &json!({ "JobId": foreign }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}/{foreign:?}: expected 400, got {status}: {response}"
            );
            assert_eq!(
                error_code(&response),
                "JobNotFoundException",
                "case {case:?}/{foreign:?}: expected JobNotFoundException, got {response}"
            );
            assert_eq!(
                error_message(&response),
                JOB_NOT_FOUND_MESSAGE,
                "case {case:?}/{foreign:?}: expected the fixed not-found sentence, got \
                 {response}"
            );
        }
    }
}

#[tokio::test]
async fn repeating_a_client_request_token_returns_the_first_job() {
    let comprehend = Comprehend::new();
    let mut body = json!({
        "JobName": "token-job",
        "LanguageCode": "en",
        "InputDataConfig": { "S3Uri": "s3://token-bucket/in/" },
        "OutputDataConfig": { "S3Uri": "s3://token-bucket/out/" },
        "DataAccessRoleArn": ROLE_ARN,
    });
    body["ClientRequestToken"] = json!("repeated-token");

    let first = comprehend
        .ok("StartTargetedSentimentDetectionJob", &body)
        .await;
    let repeated = comprehend
        .ok("StartTargetedSentimentDetectionJob", &body)
        .await;
    assert_eq!(
        repeated["JobId"], first["JobId"],
        "case \"repeated token\": expected the first JobId, got {repeated}"
    );

    // A submission carrying no token mints its own job every time.
    let mut plain = body.clone();
    if let Some(members) = plain.as_object_mut() {
        members.remove("ClientRequestToken");
    }
    let one = comprehend
        .ok("StartTargetedSentimentDetectionJob", &plain)
        .await;
    let two = comprehend
        .ok("StartTargetedSentimentDetectionJob", &plain)
        .await;
    assert_ne!(
        one["JobId"], two["JobId"],
        "case \"no token\": each submission must mint its own JobId"
    );
}

#[tokio::test]
async fn a_document_past_the_analysis_bound_ends_the_run_in_the_modelled_failure() {
    // The bound on what ONE document's analysis may cost, reported the way every
    // other run bound is: the modelled FAILED state naming it, never a COMPLETED run
    // over a document nothing analysed. Rows span the bound itself: a document just
    // inside it is analysed, one just past it ends the run.
    let sentence = format!("{REVIEW_DOCUMENT} ");
    let copies = MAX_ANALYSED_DOCUMENT_BYTES / sentence.len();
    let inside = sentence.repeat(copies);
    let past = sentence.repeat(copies + 2);
    assert!(
        inside.len() <= MAX_ANALYSED_DOCUMENT_BYTES && past.len() > MAX_ANALYSED_DOCUMENT_BYTES,
        "the rows must span the bound, got {} and {} bytes",
        inside.len(),
        past.len()
    );

    for (case, document, expected_status) in [
        ("a document inside the bound", inside, "COMPLETED"),
        ("a document past the bound", past, "FAILED"),
    ] {
        let comprehend = Comprehend::with_object_storage();
        create_bucket(&comprehend).await;
        put_object(&comprehend, "sized/doc.txt", document.as_bytes()).await;

        let submitted = comprehend
            .ok(
                "StartTargetedSentimentDetectionJob",
                &json!({
                    "JobName": "sized-run",
                    "LanguageCode": "en",
                    "InputDataConfig": { "S3Uri": format!("s3://{BUCKET}/sized/") },
                    "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/sized-out/") },
                    "DataAccessRoleArn": ROLE_ARN,
                }),
            )
            .await;
        let job_id = submitted["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {submitted}"))
            .to_string();
        let properties = polled_until(
            &comprehend,
            case,
            &job_id,
            &["COMPLETED", "FAILED", "STOPPED"],
        )
        .await;
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some(expected_status),
            "case {case:?}: expected the run to end {expected_status}, got {properties}"
        );
        if expected_status == "FAILED" {
            let message = properties["Message"].as_str().unwrap_or_default();
            for expected in [
                &document.len().to_string(),
                &MAX_ANALYSED_DOCUMENT_BYTES.to_string(),
                &format!("s3://{BUCKET}/sized/"),
            ] {
                assert!(
                    message.contains(expected.as_str()),
                    "case {case:?}: the failure must name {expected:?}, got {message:?}"
                );
            }
        } else {
            assert!(
                properties["Message"].is_null(),
                "case {case:?}: a completed run has nothing to report, got {properties}"
            );
        }
    }
}

#[tokio::test]
async fn a_job_analyses_its_documents_and_writes_the_output_archive() {
    // Rows differing along how the input is split into documents, which is what
    // decides the entries the archive holds.
    let corpus = format!("{REVIEW_DOCUMENT}\n{INVOICE_DOCUMENT}");
    let rows: &[Run] = &[
        Run {
            case: "one document per file",
            input_format: None,
            objects: vec![("file/review.txt", REVIEW_DOCUMENT.to_string())],
            entries: &[("review.txt", None)],
        },
        Run {
            case: "one document per line",
            input_format: Some("ONE_DOC_PER_LINE"),
            // Two documents in one object, so the entries carry line numbers.
            objects: vec![("lines/corpus.txt", corpus)],
            entries: &[("corpus.txt", Some(0)), ("corpus.txt", Some(1))],
        },
    ];

    for Run {
        case,
        input_format,
        objects,
        entries: expected_entries,
    } in rows
    {
        let comprehend = Comprehend::with_object_storage();
        create_bucket(&comprehend).await;
        for (key, body) in objects {
            put_object(&comprehend, key, body.as_bytes()).await;
        }
        let prefix = objects[0]
            .0
            .split_once('/')
            .map(|(directory, _)| format!("{directory}/"))
            .unwrap_or_default();

        let mut input = json!({ "S3Uri": format!("s3://{BUCKET}/{prefix}") });
        if let Some(format) = input_format {
            input["InputFormat"] = json!(format);
        }
        let submitted = comprehend
            .ok(
                "StartTargetedSentimentDetectionJob",
                &json!({
                    "JobName": "targeted-run",
                    "LanguageCode": "en",
                    "InputDataConfig": input,
                    "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/out/") },
                    "DataAccessRoleArn": ROLE_ARN,
                }),
            )
            .await;
        let job_id = submitted["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {submitted}"))
            .to_string();

        let properties = polled_until(
            &comprehend,
            case,
            &job_id,
            &["COMPLETED", "FAILED", "STOPPED"],
        )
        .await;
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: the documents are readable, so the run completes, got \
             {properties}"
        );
        assert!(
            properties["Message"].is_null(),
            "case {case:?}: a completed run has nothing to report, got {properties}"
        );
        assert!(
            properties["EndTime"].as_f64().is_some_and(|at| at > 0.0),
            "case {case:?}: a terminal job carries an EndTime, got {properties}"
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
            format!(
                "s3://{BUCKET}/out/{ACCOUNT_ID}-TARGETED_SENTIMENT-{job_id}/output/\
                 output.tar.gz"
            ),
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
        assert_eq!(
            entries.len(),
            expected_entries.len(),
            "case {case:?}: expected one entry per analysed document, got {entries:?}"
        );

        for (entry, (file, line)) in entries.iter().zip(expected_entries.iter()) {
            assert_eq!(
                entry["File"].as_str(),
                Some(*file),
                "case {case:?}: an entry names the file it came from, got {entry}"
            );
            match line {
                None => assert!(
                    entry.get("Line").is_none(),
                    "case {case:?}: a one-document-per-file entry carries no Line, got {entry}"
                ),
                Some(line) => assert_eq!(
                    entry["Line"].as_u64(),
                    Some(*line as u64),
                    "case {case:?}: an entry names the line it came from, got {entry}"
                ),
            }

            // The document this entry was analysed from: the whole object, or the
            // line the entry names.
            let (_, body) = objects
                .iter()
                .find(|(key, _)| key.ends_with(file))
                .unwrap_or_else(|| panic!("case {case:?}: no object matches {file:?}"));
            let document = match line {
                None => (*body).to_string(),
                Some(line) => body
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .nth(*line)
                    .unwrap_or_else(|| panic!("case {case:?}: {file:?} has no line {line}"))
                    .to_string(),
            };

            let entities = entry["Entities"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected Entities, got {entry}"));
            assert!(
                !entities.is_empty(),
                "case {case:?}: expected the entities of {document:?}, got {entry}"
            );
            for entity in entities {
                let mentions = entity["Mentions"].as_array().unwrap_or_else(|| {
                    panic!("case {case:?}: an entity reports its Mentions, got {entity}")
                });
                assert!(
                    !mentions.is_empty(),
                    "case {case:?}: an entity names at least one mention, got {entity}"
                );
                for mention in mentions {
                    let begin = mention["BeginOffset"].as_u64().unwrap_or_default() as usize;
                    let end = mention["EndOffset"].as_u64().unwrap_or_default() as usize;
                    assert!(
                        begin < end,
                        "case {case:?}: expected a non-empty span, got {mention}"
                    );
                    // The mention is a span of the document ITSELF.
                    assert_eq!(
                        slice(&document, begin, end),
                        mention["Text"].as_str().unwrap_or_default(),
                        "case {case:?}: the offsets must span the mention's own text in \
                         {document:?}, got {mention}"
                    );
                    for member in ["Score", "GroupScore"] {
                        let score = mention[member].as_f64().unwrap_or_default();
                        assert!(
                            score > 0.0 && score <= 1.0,
                            "case {case:?}: expected a {member} in (0, 1], got {mention}"
                        );
                    }
                    assert!(
                        mention["MentionSentiment"]["Sentiment"].is_string(),
                        "case {case:?}: a mention reports its sentiment, got {mention}"
                    );
                }
            }

            // The job's analysis IS this service's targeted sentiment analysis: the
            // same document submitted to `DetectTargetedSentiment` names the same
            // mentions, with the same types and the same mention sentiments.
            let synchronous = comprehend
                .ok(
                    "DetectTargetedSentiment",
                    &json!({ "Text": document, "LanguageCode": "en" }),
                )
                .await;
            let expected = synchronous["Entities"].as_array().cloned().unwrap_or_default();
            assert_eq!(
                mention_summary(entities),
                mention_summary(&expected),
                "case {case:?}: the job must analyse {document:?} the way \
                 DetectTargetedSentiment does, got {entry} for {synchronous}"
            );
        }
    }
}

#[tokio::test]
async fn a_stop_is_accepted_only_while_the_job_is_still_owed_a_transition() {
    let comprehend = Comprehend::new();
    let submission = json!({
        "JobName": "stoppable-job",
        "LanguageCode": "en",
        "InputDataConfig": { "S3Uri": "s3://stop-bucket/in/" },
        "OutputDataConfig": { "S3Uri": "s3://stop-bucket/out/" },
        "DataAccessRoleArn": ROLE_ARN,
    });

    // A job that no family ever minted.
    for job_id in ["doesnotexist", "00000000000000000000000000000000"] {
        let (status, response) = comprehend
            .call(
                "StopTargetedSentimentDetectionJob",
                &json!({ "JobId": job_id }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {job_id:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "JobNotFoundException",
            "case {job_id:?}: expected JobNotFoundException, got {response}"
        );
        assert_eq!(
            error_message(&response),
            JOB_NOT_FOUND_MESSAGE,
            "case {job_id:?}: expected the fixed not-found sentence, got {response}"
        );
    }

    // A job that is still owed a transition is marked for termination, and the clock
    // then owes it STOPPED.
    let started = comprehend
        .ok("StartTargetedSentimentDetectionJob", &submission)
        .await;
    let stoppable = started["JobId"].as_str().unwrap_or_default().to_string();
    let stopped = comprehend
        .ok(
            "StopTargetedSentimentDetectionJob",
            &json!({ "JobId": &stoppable }),
        )
        .await;
    assert_eq!(
        stopped["JobId"].as_str(),
        Some(stoppable.as_str()),
        "case \"a running job\": the stop names the job it stopped, got {stopped}"
    );
    assert_eq!(
        stopped["JobStatus"].as_str(),
        Some("STOP_REQUESTED"),
        "case \"a running job\": a stopped job is marked for termination, got {stopped}"
    );
    let settled = polled_until(&comprehend, "a running job", &stoppable, &["STOPPED"]).await;
    assert_eq!(
        settled["JobStatus"].as_str(),
        Some("STOPPED"),
        "case \"a running job\": the clock owes the stop its STOPPED status, got {settled}"
    );

    // Every job that has reached a status it can never leave refuses the stop with
    // the one sentence: the one this suite stopped (STOPPED), and one that reached
    // its own terminal status with no stop at all (its documents are unreadable
    // without object storage, so the run reports FAILED).
    let failing = comprehend
        .ok("StartTargetedSentimentDetectionJob", &submission)
        .await;
    let failed = failing["JobId"].as_str().unwrap_or_default().to_string();
    let reported = polled_until(
        &comprehend,
        "a finished job",
        &failed,
        &["COMPLETED", "FAILED", "STOPPED"],
    )
    .await;
    assert_eq!(
        reported["JobStatus"].as_str(),
        Some("FAILED"),
        "case \"a finished job\": a run that read nothing reports its failure, got \
         {reported}"
    );

    for (case, job_id) in [("a stopped job", &stoppable), ("a finished job", &failed)] {
        let (status, response) = comprehend
            .call(
                "StopTargetedSentimentDetectionJob",
                &json!({ "JobId": job_id }),
            )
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
            "case {case:?}: expected the fixed terminal-state sentence, got {response}"
        );
        // The refusal wrote nothing: the job keeps the status it had.
        let after = describe(&comprehend, job_id).await;
        assert_eq!(
            after["JobStatus"],
            if case == "a stopped job" {
                json!("STOPPED")
            } else {
                json!("FAILED")
            },
            "case {case:?}: a refused stop must not change the job, got {after}"
        );
    }
}

#[tokio::test]
async fn only_the_language_targeted_sentiment_reads_is_accepted() {
    let comprehend = Comprehend::new();

    // The documented set — `LanguageCode`: "Currently, English is the only supported
    // language" — asserted over EVERY modelled `LanguageCode` value.
    for code in LANGUAGE_CODE_VALUES {
        let body = json!({
            "JobName": format!("language-{code}"),
            "LanguageCode": code,
            "InputDataConfig": { "S3Uri": "s3://language-bucket/in/" },
            "OutputDataConfig": { "S3Uri": "s3://language-bucket/out/" },
            "DataAccessRoleArn": ROLE_ARN,
        });
        let (status, response) = comprehend
            .call("StartTargetedSentimentDetectionJob", &body)
            .await;

        if *code == "en" {
            assert_eq!(
                status, 200,
                "case {code:?}: expected 200, got {status}: {response}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {code:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {code:?}: a language outside the operation's own set is a \
             request-validation refusal, got {response}"
        );
        assert_eq!(
            error_message(&response),
            format!(
                "Value '{code}' at 'languageCode'failed to satisfy constraint: Member must \
                 satisfy enum value set: [en]"
            ),
            "case {code:?}: unexpected refusal clause, got {response}"
        );
        // Nothing was minted for the refused language.
        assert!(
            listed(&comprehend, &format!("language-{code}")).await.is_empty(),
            "case {code:?}: a refused submission must mint no job"
        );
    }
}
