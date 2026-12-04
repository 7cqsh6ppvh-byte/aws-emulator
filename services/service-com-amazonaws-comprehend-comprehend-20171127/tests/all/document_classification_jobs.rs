// SPDX-License-Identifier: CC0-1.0

//! Comprehend's asynchronous document classification jobs:
//! `StartDocumentClassificationJob` and the `Describe` that reads what it persisted.
//!
//! THE RULES, each asserted over a SET of inputs rather than over one call:
//!
//! 1. A classification job is performed BY a custom classification model, so a
//!    submission has to name one the service holds AND that holds a fitted model: a
//!    submission naming neither a classifier nor a flywheel is refused with HTTP 400
//!    `InvalidRequestException`, one naming a classifier or a flywheel that resolves
//!    to nothing with `ResourceNotFoundException` and the service's one fixed
//!    not-found sentence, and one naming a classifier whose training has not produced
//!    a model with `ResourceUnavailableException` — whichever `ModelStatus` it stands
//!    at. A refused submission mints NO job.
//! 2. An accepted submission is persisted whole and reported back, unchanged, by the
//!    Describe that reads it; the job walks the documented `JobStatus` machine and
//!    ends `COMPLETED` with the archive it wrote at the location it then reports, one
//!    entry per classified document carrying what the job's own model made of it —
//!    the classes a `MULTI_CLASS` model compared, or the labels a `MULTI_LABEL` model
//!    gave.
//! 3. A `ClientRequestToken` re-presented with the same request names the job it
//!    already created rather than creating a second one.
//! 4. `ListDocumentClassificationJobs` reports the records the family holds, in the
//!    order and selection the one filter a request may set states, bounded by
//!    `MaxResults` and resumed by the cursor it issues.

// `std::thread::sleep`, not `tokio::time::sleep`: the workspace's shared `tokio`
// carries no `time` feature, so there is no timer driver. It is safe here only
// because every call below is awaited sequentially on a current-thread runtime with
// nothing in the background.
use std::collections::BTreeSet;
use std::io::Read;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_comprehend_comprehend_20171127::ops::types::{
    JOB_STATUS_VALUES, MODEL_STATUS_VALUES,
};
use service_com_amazonaws_comprehend_comprehend_20171127::state::{
    document_classifier_arn, service_state, DocumentClassifier, TrainedClassifier, TrainingBudget,
    MAX_CLASSIFIER_FIT_OPERATIONS,
};

use crate::comprehend_client::{
    create_bucket_payload, error_code, error_message, Comprehend, ACCOUNT_ID, REGION,
};

/// The bucket a run's input and output live in.
const BUCKET: &str = "classification-job-bucket";

/// The role every submission below names.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/ComprehendRole";

/// Longest a suite waits for the clock to owe a job its next status. A job walks two
/// phase spans to a terminal status; this leaves ample head-room on a loaded machine.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(40);

/// How long the budget a suite fits its models through may run for. The service's own
/// budgets are its business; this is only so a test that fits a model cannot hang.
const FIT_WAIT: Duration = Duration::from_secs(10);

/// The sentence `InvalidRequestException` carries when a submission names no model to
/// classify its documents with.
///
/// The service's own fixed text: it carries nothing from the request, so every
/// refused row below reads exactly this. Written out here rather than imported from
/// the service, so the suite pins the sentence instead of whatever the code currently
/// believes.
const NO_CLASSIFIER_MESSAGE: &str =
    "CLASSIFIER_ARN_INVALID_MESSAGE: The provided classifier ARN is invalid.";

/// The sentence a refusal naming an ARN the service holds no resource for carries.
const RESOURCE_NOT_FOUND_MESSAGE: &str = "RESOURCE_NOT_FOUND: Could not find specified resource.";

/// The sentence every job not-found refusal carries.
const JOB_NOT_FOUND_MESSAGE: &str = "Could not find specified job.";

/// The statuses a job can never leave (`crate::state::TERMINAL_JOB_STATUSES`).
const TERMINAL_STATUSES: &[&str] = &["COMPLETED", "FAILED", "STOPPED"];

/// The `ModelStatus` values that mean a model was fitted, out of
/// `ops::types::MODEL_STATUS_VALUES`: `DescribeDocumentClassifier` documents `TRAINED`
/// as "the classifier is trained and ready to use", and `TRAINED_WITH_WARNING` as
/// trained on data the service had reservations about.
const TRAINED_STATUSES: &[&str] = &["TRAINED", "TRAINED_WITH_WARNING"];

/// The `MULTI_CLASS` training corpus every suite fits: each label's documents share
/// their own vocabulary, so a model really fitted on them tells the two apart.
const MULTI_CLASS_ROWS: &[(&str, &str)] = &[
    ("BILLING", "invoice payment refund due"),
    ("BILLING", "refund invoice payment pending"),
    ("SUPPORT", "laptop screen broken repair"),
    ("SUPPORT", "screen repair laptop cracked"),
];

/// The `MULTI_LABEL` training corpus: two topic labels crossed with an urgency label,
/// so a document can carry one of each.
const MULTI_LABEL_ROWS: &[(&str, &str)] = &[
    ("BILLING|URGENT", "invoice payment overdue now"),
    ("BILLING", "invoice payment overdue later"),
    ("SUPPORT|URGENT", "laptop screen broken now"),
    ("SUPPORT", "laptop screen broken later"),
];

/// One document a run classifies: the object it is written to, its text, and the
/// labels the fitted model is expected to give it.
struct Classified {
    key: &'static str,
    text: &'static str,
    expected: &'static [&'static str],
}

/// One row of the run table: the classifier's mode, the `InputFormat` the submission
/// names and the documents the run reads.
struct RunRow {
    case: &'static str,
    mode: &'static str,
    rows: &'static [(&'static str, &'static str)],
    input_format: &'static str,
    /// The objects written under the row's input prefix. A `ONE_DOC_PER_LINE` row
    /// writes ONE object holding several documents, so the texts of its
    /// [`Classified`] rows are joined by newlines into that object.
    documents: &'static [Classified],
}

/// The runs rule 2 covers: both `DocumentClassifierMode` values and both modelled
/// `InputFormat` values, so the rule is asserted over a model that picks one class
/// and a model that decides each label, read as whole files and as lines.
const RUN_ROWS: &[RunRow] = &[
    RunRow {
        case: "a multi-class model over one document per file",
        mode: "MULTI_CLASS",
        rows: MULTI_CLASS_ROWS,
        input_format: "ONE_DOC_PER_FILE",
        documents: &[
            Classified {
                key: "billing.txt",
                text: "invoice payment refund overdue",
                expected: &["BILLING"],
            },
            Classified {
                key: "support.txt",
                text: "laptop screen repair cracked",
                expected: &["SUPPORT"],
            },
        ],
    },
    RunRow {
        case: "a multi-label model over one document per line",
        mode: "MULTI_LABEL",
        rows: MULTI_LABEL_ROWS,
        input_format: "ONE_DOC_PER_LINE",
        documents: &[
            Classified {
                key: "tickets.txt",
                text: "invoice payment overdue now",
                expected: &["BILLING", "URGENT"],
            },
            Classified {
                key: "tickets.txt",
                text: "laptop screen broken later",
                expected: &["SUPPORT"],
            },
        ],
    },
];

/// One row of the named-model table: the member a submission names its model with
/// (`None` for a submission that names none), the ARN it names, the error code the
/// refusal carries and its sentence.
struct ModelRow {
    case: &'static str,
    member: Option<&'static str>,
    arn: &'static str,
    code: &'static str,
    message: &'static str,
}

/// The model references rule 1 covers: no model at all, a classifier named directly
/// (both ARN forms the member's pattern admits — with and without a version segment)
/// and a flywheel.
const MODEL_ROWS: &[ModelRow] = &[
    ModelRow {
        case: "neither a classifier nor a flywheel",
        member: None,
        arn: "",
        code: "InvalidRequestException",
        message: NO_CLASSIFIER_MESSAGE,
    },
    ModelRow {
        case: "a classifier nobody created",
        member: Some("DocumentClassifierArn"),
        arn: "arn:aws:comprehend:eu-west-1:123456789012:document-classifier/tickets",
        code: "ResourceNotFoundException",
        message: RESOURCE_NOT_FOUND_MESSAGE,
    },
    ModelRow {
        case: "a version of a classifier nobody created",
        member: Some("DocumentClassifierArn"),
        arn: "arn:aws:comprehend:eu-west-1:123456789012:document-classifier/tickets/version/v2",
        code: "ResourceNotFoundException",
        message: RESOURCE_NOT_FOUND_MESSAGE,
    },
    ModelRow {
        case: "a flywheel",
        member: Some("FlywheelArn"),
        arn: "arn:aws:comprehend:eu-west-1:123456789012:flywheel/tickets",
        code: "ResourceNotFoundException",
        message: RESOURCE_NOT_FOUND_MESSAGE,
    },
];

/// A submission whose `InputDataConfig` points at `input_uri` under [`BUCKET`] and
/// whose output goes under `output_prefix`.
fn submission(job_name: &str, input_uri: &str, output_prefix: &str) -> Value {
    json!({
        "JobName": job_name,
        "InputDataConfig": { "S3Uri": format!("s3://{BUCKET}/{input_uri}") },
        "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/{output_prefix}") },
        "DataAccessRoleArn": ROLE_ARN,
    })
}

/// Fit a model on `rows` in `mode`, exactly as a training run does, and seed the
/// classifier `name` holding it at `status`.
///
/// Seeded through `state::service_state`, the way a handler reaches the store, so the
/// record is the record a handler serves — and the model is one
/// `TrainedClassifier::fit` really fitted, never a stand-in.
fn seed_trained_classifier(
    comprehend: &Comprehend,
    name: &str,
    mode: &str,
    status: &str,
    rows: &[(&str, &str)],
) -> String {
    let documents: Vec<(Vec<String>, String)> = rows
        .iter()
        .map(|(labels, text)| {
            (
                labels.split('|').map(str::to_string).collect(),
                (*text).to_string(),
            )
        })
        .collect();
    let mut budget = TrainingBudget::new(MAX_CLASSIFIER_FIT_OPERATIONS, FIT_WAIT);
    let model = TrainedClassifier::fit(mode, &documents, &mut budget)
        .unwrap_or_else(|reason| panic!("the corpus of {name} fits a model: {reason}"));
    let mut record = new_classifier(name, status);
    record.mode = mode.to_string();
    record.model = Some(model);
    seed(comprehend, record)
}

/// A classifier record standing at `status`, with the clock-owed transitions of a
/// non-terminal status moved clear of now — which is what a classifier that just
/// reached it carries.
fn new_classifier(name: &str, status: &str) -> DocumentClassifier {
    let mut record = DocumentClassifier::submitted(
        0,
        document_classifier_arn(REGION, name, None),
        name.to_string(),
        "en".to_string(),
        SystemTime::now(),
    );
    record.status = status.to_string();
    record.training_due_at = SystemTime::now() + Duration::from_secs(3_600);
    record.terminal_due_at = record.training_due_at + Duration::from_secs(3_600);
    record
}

/// Seed `record` into the store and answer the ARN it is keyed by.
fn seed(comprehend: &Comprehend, mut record: DocumentClassifier) -> String {
    let arn = record.classifier_arn.clone();
    let state = service_state(&**comprehend.engine())
        .expect("the shared engine carries this service's store");
    let mut store = state.lock();
    record.seq = store.mint_document_classifier_seq();
    store.insert_document_classifier(record);
    arn
}

/// How many analysis jobs of every family the store holds.
fn persisted_jobs(comprehend: &Comprehend) -> usize {
    let state = service_state(&**comprehend.engine())
        .expect("the shared engine carries this service's store");
    let store = state.lock();
    store.analysis_jobs.len()
}

/// The properties `DescribeDocumentClassificationJob` reports for `job_id`.
async fn describe(comprehend: &Comprehend, job_id: &str) -> Value {
    let output = comprehend
        .ok(
            "DescribeDocumentClassificationJob",
            &json!({ "JobId": job_id }),
        )
        .await;
    output["DocumentClassificationJobProperties"].clone()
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

#[tokio::test]
async fn a_submission_names_the_model_that_classifies_its_documents() {
    let comprehend = Comprehend::new();

    for row in MODEL_ROWS {
        let case = row.case;
        let mut body = submission("named-model-row", "in/", "out/");
        if let Some(member) = row.member {
            body[member] = json!(row.arn);
        }
        let (status, response) = comprehend
            .call("StartDocumentClassificationJob", &body)
            .await;
        // A modelled client refusal is served with 400 on this route, whatever
        // `httpError` the shape declares — what this row asserts is the error the
        // service chose.
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            row.code,
            "case {case:?}: expected {}, got {response}",
            row.code
        );
        assert_eq!(
            error_message(&response),
            row.message,
            "case {case:?}: expected the service's fixed text, got {response}"
        );
    }

    // Every refusal above was refused WHOLE: nothing of it is persisted, so the
    // store holds no job to describe.
    assert_eq!(
        persisted_jobs(&comprehend),
        0,
        "a refused submission must mint no job"
    );
}

#[tokio::test]
async fn a_classifier_holding_no_fitted_model_cannot_classify_a_job() {
    let comprehend = Comprehend::new();

    // Every `ModelStatus` that is not one of the two trained ones stands for a
    // classifier that has fitted nothing, and the rule holds for each of them.
    let untrained: Vec<&&str> = MODEL_STATUS_VALUES
        .iter()
        .filter(|status| !TRAINED_STATUSES.contains(status))
        .collect();
    assert_eq!(
        untrained.len(),
        MODEL_STATUS_VALUES.len() - TRAINED_STATUSES.len(),
        "the suite must cover every modelled ModelStatus: {MODEL_STATUS_VALUES:?}"
    );

    for status in untrained {
        let case = *status;
        // The classifier's NAME, which its ARN carries, has to satisfy the modelled
        // `DocumentClassifierArn` pattern, so a status spelled with an underscore
        // names its record with a hyphen.
        let name = format!("{}-classifier", case.to_lowercase().replace('_', "-"));
        let arn = seed(&comprehend, new_classifier(&name, case));
        let mut body = submission("untrained-model-row", "in/", "out/");
        body["DocumentClassifierArn"] = json!(arn);
        let (http_status, response) = comprehend
            .call("StartDocumentClassificationJob", &body)
            .await;
        assert_eq!(
            http_status, 400,
            "case {case:?}: expected 400, got {http_status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceUnavailableException",
            "case {case:?}: expected ResourceUnavailableException, got {response}"
        );
        let message = error_message(&response);
        assert!(
            message.contains(case) && message.contains(&arn),
            "case {case:?}: expected the refusal to name the model and its status, got \
             {message:?}"
        );
    }

    // A classifier reporting a trained status while holding no fitted model has
    // nothing to classify with either: the model, not the status, is what a job needs.
    // `new_classifier` fits none, so this record is exactly that.
    let hollow = new_classifier("hollow-classifier", "TRAINED");
    let arn = seed(&comprehend, hollow);
    let mut body = submission("hollow-model-row", "in/", "out/");
    body["DocumentClassifierArn"] = json!(arn);
    let (http_status, response) = comprehend
        .call("StartDocumentClassificationJob", &body)
        .await;
    assert_eq!(
        http_status, 400,
        "a classifier holding no model is refused, got {http_status}: {response}"
    );
    assert_eq!(
        error_code(&response),
        "ResourceUnavailableException",
        "a classifier holding no model is refused as unavailable, got {response}"
    );

    assert_eq!(
        persisted_jobs(&comprehend),
        0,
        "a refused submission must mint no job"
    );
}

#[tokio::test]
async fn a_classification_job_is_persisted_and_its_run_writes_what_the_model_said() {
    for row in RUN_ROWS {
        let case = row.case;
        let comprehend = Comprehend::with_object_storage();
        create_bucket(&comprehend).await;
        let classifier_arn =
            seed_trained_classifier(&comprehend, "tickets", row.mode, "TRAINED", row.rows);

        // A `ONE_DOC_PER_LINE` row writes its documents as the lines of ONE object;
        // a `ONE_DOC_PER_FILE` row writes one object each.
        let mut keys: Vec<&str> = Vec::new();
        for key in row.documents.iter().map(|document| document.key) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        for key in &keys {
            let body = row
                .documents
                .iter()
                .filter(|document| document.key == *key)
                .map(|document| document.text)
                .collect::<Vec<&str>>()
                .join("\n");
            put_object(&comprehend, &format!("corpus/{key}"), body.as_bytes()).await;
        }

        let mut body = submission("classification-run", "corpus/", "classification-out/");
        body["DocumentClassifierArn"] = json!(classifier_arn);
        body["InputDataConfig"]["InputFormat"] = json!(row.input_format);
        body["VolumeKmsKeyId"] = json!("1234abcd-12ab-34cd-56ef-1234567890ab");
        body["Tags"] = json!([{ "Key": "Department", "Value": "Support" }]);

        // A submission with the classifier dropped is refused, and the one that names
        // it is the job the Describe then reports: a refused submission persists
        // nothing of itself.
        let mut without_classifier = body.clone();
        without_classifier
            .as_object_mut()
            .expect("the submission is an object")
            .remove("DocumentClassifierArn");
        let (refused, response) = comprehend
            .call("StartDocumentClassificationJob", &without_classifier)
            .await;
        assert_eq!(
            refused, 400,
            "case {case:?}: a submission naming no model is refused, got {refused}: {response}"
        );

        let submitted = comprehend
            .ok("StartDocumentClassificationJob", &body)
            .await;
        let job_id = submitted["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {submitted}"))
            .to_string();
        assert_eq!(
            submitted["JobStatus"].as_str(),
            Some("SUBMITTED"),
            "case {case:?}: a freshly started job must be SUBMITTED, got {submitted}"
        );
        assert_eq!(
            submitted["DocumentClassifierArn"].as_str(),
            Some(classifier_arn.as_str()),
            "case {case:?}: the job reports the model it classifies with, got {submitted}"
        );
        assert_eq!(
            submitted["JobArn"].as_str(),
            Some(
                format!(
                    "arn:aws:comprehend:{REGION}:{ACCOUNT_ID}:document-classification-job/{job_id}"
                )
                .as_str()
            ),
            "case {case:?}: the job's ARN names its own resource type, region and id, got \
             {submitted}"
        );

        // The submission is reported back member for member, by the Describe that
        // reads the record rather than the request.
        let properties = describe(&comprehend, &job_id).await;
        assert_eq!(
            properties["InputDataConfig"], body["InputDataConfig"],
            "case {case:?}: the input configuration is reported as submitted, got {properties}"
        );
        assert_eq!(
            properties["JobName"].as_str(),
            Some("classification-run"),
            "case {case:?}: the name is reported as submitted, got {properties}"
        );
        assert_eq!(
            properties["DataAccessRoleArn"].as_str(),
            Some(ROLE_ARN),
            "case {case:?}: the role is reported as submitted, got {properties}"
        );
        assert_eq!(
            properties["VolumeKmsKeyId"].as_str(),
            Some("1234abcd-12ab-34cd-56ef-1234567890ab"),
            "case {case:?}: the volume key is reported as submitted, got {properties}"
        );
        assert_eq!(
            properties["DocumentClassifierArn"].as_str(),
            Some(classifier_arn.as_str()),
            "case {case:?}: the classifier is reported as submitted, got {properties}"
        );
        assert!(
            properties["FlywheelArn"].is_null(),
            "case {case:?}: a job naming no flywheel reports none, got {properties}"
        );

        let (seen, settled) = polled_until(&comprehend, case, &job_id, TERMINAL_STATUSES).await;
        assert_eq!(
            seen.last().map(String::as_str),
            Some("COMPLETED"),
            "case {case:?}: expected the run to COMPLETE, saw {seen:?}: {settled}"
        );
        assert!(
            seen.iter().any(|status| status == "IN_PROGRESS"),
            "case {case:?}: a running job must be observable as IN_PROGRESS, saw {seen:?}: \
             {settled}"
        );

        // A finished job reports the archive's own location, under the prefix the
        // submission named and in the per-job directory the output documentation
        // describes.
        let reported = settled["OutputDataConfig"]["S3Uri"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            reported,
            format!(
                "s3://{BUCKET}/classification-out/{ACCOUNT_ID}-CLN-{job_id}/output/output.tar.gz"
            ),
            "case {case:?}: expected the archive's own location, got {settled}"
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
            row.documents.len(),
            "case {case:?}: expected one entry per classified document, got {entries:?}"
        );

        let multi_label = row.mode == "MULTI_LABEL";
        let member = if multi_label { "Labels" } else { "Classes" };
        for (entry, document) in entries.iter().zip(row.documents) {
            assert_eq!(
                entry["File"].as_str(),
                Some(document.key),
                "case {case:?}: an entry names the file it came from, got {entry}"
            );
            assert_eq!(
                entry.get("Line").is_some(),
                row.input_format == "ONE_DOC_PER_LINE",
                "case {case:?}: only a one-document-per-line entry carries a Line, got {entry}"
            );
            let given = entry[member]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected {member}, got {entry}"));
            for label in given {
                let score = label["Score"].as_f64().unwrap_or_default();
                assert!(
                    score > 0.0 && score <= 1.0,
                    "case {case:?}: expected a Score in (0, 1], got {label}"
                );
                assert!(
                    label["Name"].as_str().is_some_and(|name| !name.is_empty()),
                    "case {case:?}: expected a Name, got {label}"
                );
            }
            let names: Vec<&str> = given
                .iter()
                .map(|label| label["Name"].as_str().unwrap_or_default())
                .collect();
            let expected: BTreeSet<&str> = document.expected.iter().copied().collect();
            if multi_label {
                // A multi-label model decides each label on its own, so the entry
                // carries the ones it gave this document.
                assert_eq!(
                    names.iter().copied().collect::<BTreeSet<&str>>(),
                    expected,
                    "case {case:?}: expected the labels of {:?}, got {entry}",
                    document.text
                );
            } else {
                // A multi-class model compares its classes against one another, so
                // the entry carries every class it compared, likeliest first.
                let classes: BTreeSet<&str> = row
                    .rows
                    .iter()
                    .map(|(label, _)| *label)
                    .collect::<BTreeSet<&str>>();
                assert_eq!(
                    names.iter().copied().collect::<BTreeSet<&str>>(),
                    classes,
                    "case {case:?}: expected every class the model holds, got {entry}"
                );
                assert_eq!(
                    names.first().copied(),
                    document.expected.first().copied(),
                    "case {case:?}: expected {:?} to be classified {:?}, got {entry}",
                    document.text,
                    document.expected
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
}

#[tokio::test]
async fn a_page_reports_the_classification_jobs_the_store_holds() {
    let comprehend = Comprehend::new();
    let classifier_arn =
        seed_trained_classifier(&comprehend, "listed", "MULTI_CLASS", "TRAINED", MULTI_CLASS_ROWS);

    // Three submissions, so a page can be shorter than the set it is taken from and
    // a filter can select a strict subset of it.
    let names = ["listed-first", "listed-second", "listed-third"];
    let mut job_ids: Vec<String> = Vec::new();
    for name in names {
        let mut body = submission(name, "in/", "out/");
        body["DocumentClassifierArn"] = json!(classifier_arn);
        let started = comprehend
            .ok("StartDocumentClassificationJob", &body)
            .await;
        job_ids.push(
            started["JobId"]
                .as_str()
                .unwrap_or_else(|| panic!("expected a JobId, got {started}"))
                .to_string(),
        );
    }

    // The whole set, oldest first: the order every submit-time-ascending page is
    // served in, and the properties are the records' own.
    let listed = comprehend
        .ok("ListDocumentClassificationJobs", &json!({}))
        .await;
    let page = listed["DocumentClassificationJobPropertiesList"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a page, got {listed}"))
        .clone();
    assert_eq!(
        page.iter()
            .map(|job| job["JobId"].as_str().unwrap_or_default())
            .collect::<Vec<&str>>(),
        job_ids.iter().map(String::as_str).collect::<Vec<&str>>(),
        "the page reports every job submitted, oldest first, got {listed}"
    );
    assert!(
        listed["NextToken"].is_null(),
        "a page holding the whole set resumes nothing, got {listed}"
    );
    for job in &page {
        assert_eq!(
            job["DocumentClassifierArn"].as_str(),
            Some(classifier_arn.as_str()),
            "each listed job reports the model it classifies with, got {job}"
        );
    }

    // One filter at a time, and each selects the way its own documentation states.
    let filtered = comprehend
        .ok(
            "ListDocumentClassificationJobs",
            &json!({ "Filter": { "JobName": names[1] } }),
        )
        .await;
    assert_eq!(
        filtered["DocumentClassificationJobPropertiesList"]
            .as_array()
            .map(|page| page.len()),
        Some(1),
        "a JobName filter selects the one job that carries it, got {filtered}"
    );
    assert_eq!(
        filtered["DocumentClassificationJobPropertiesList"][0]["JobName"].as_str(),
        Some(names[1]),
        "a JobName filter selects by name, got {filtered}"
    );

    let (status, response) = comprehend
        .call(
            "ListDocumentClassificationJobs",
            &json!({ "Filter": { "JobName": names[0], "JobStatus": "SUBMITTED" } }),
        )
        .await;
    assert_eq!(
        status, 400,
        "only one filter can be set at a time, got {status}: {response}"
    );
    assert_eq!(
        error_code(&response),
        "InvalidFilterException",
        "expected InvalidFilterException, got {response}"
    );

    // A page bounded by `MaxResults` resumes where it left off, and the cursor it
    // issues is the only one the service accepts.
    let first_page = comprehend
        .ok(
            "ListDocumentClassificationJobs",
            &json!({ "MaxResults": 2 }),
        )
        .await;
    assert_eq!(
        first_page["DocumentClassificationJobPropertiesList"]
            .as_array()
            .map(|page| page.len()),
        Some(2),
        "a bounded page carries no more than it was asked for, got {first_page}"
    );
    let next_token = first_page["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a NextToken, got {first_page}"))
        .to_string();
    let second_page = comprehend
        .ok(
            "ListDocumentClassificationJobs",
            &json!({ "MaxResults": 2, "NextToken": next_token }),
        )
        .await;
    assert_eq!(
        second_page["DocumentClassificationJobPropertiesList"][0]["JobId"].as_str(),
        Some(job_ids[2].as_str()),
        "the next page resumes after the last job of the first, got {second_page}"
    );

    let (status, response) = comprehend
        .call(
            "ListDocumentClassificationJobs",
            &json!({ "NextToken": "00000000000000ff" }),
        )
        .await;
    assert_eq!(
        status, 400,
        "a cursor this service never issued is refused, got {status}: {response}"
    );
    assert_eq!(
        error_code(&response),
        "InvalidRequestException",
        "expected InvalidRequestException, got {response}"
    );
}

#[tokio::test]
async fn a_job_id_that_names_no_classification_job_is_refused_as_not_found() {
    let comprehend = Comprehend::new();
    let (status, response) = comprehend
        .call(
            "DescribeDocumentClassificationJob",
            &json!({ "JobId": "0123456789abcdef0123456789abcdef" }),
        )
        .await;
    assert_eq!(status, 400, "expected 400, got {status}: {response}");
    assert_eq!(
        error_code(&response),
        "JobNotFoundException",
        "expected JobNotFoundException, got {response}"
    );
    assert_eq!(
        error_message(&response),
        JOB_NOT_FOUND_MESSAGE,
        "expected the service's fixed not-found text, got {response}"
    );
}

#[tokio::test]
async fn a_repeated_client_request_token_names_the_job_it_already_created() {
    let comprehend = Comprehend::new();
    let classifier_arn =
        seed_trained_classifier(&comprehend, "tokens", "MULTI_CLASS", "TRAINED", MULTI_CLASS_ROWS);
    let other_arn = seed_trained_classifier(
        &comprehend,
        "tokens-other",
        "MULTI_CLASS",
        "TRAINED",
        MULTI_CLASS_ROWS,
    );

    let mut body = submission("idempotent-classification-job", "in/", "out/");
    body["DocumentClassifierArn"] = json!(classifier_arn);
    body["ClientRequestToken"] = json!("classification-token-1");

    let first = comprehend
        .ok("StartDocumentClassificationJob", &body)
        .await;
    let second = comprehend
        .ok("StartDocumentClassificationJob", &body)
        .await;
    assert_eq!(
        first["JobId"], second["JobId"],
        "the same token with the same request names one job, got {first} then {second}"
    );

    // The pair identifies the submission, so the same token carrying a DIFFERENT
    // request is a different submission and gets a job of its own — including a
    // request that names another model.
    for (case, member, value) in [
        ("another job name", "JobName", json!("other-classification-job")),
        ("another classifier", "DocumentClassifierArn", json!(other_arn)),
    ] {
        let mut other = body.clone();
        other[member] = value;
        let third = comprehend
            .ok("StartDocumentClassificationJob", &other)
            .await;
        assert_ne!(
            first["JobId"], third["JobId"],
            "case {case:?}: a token carrying another request is another submission, got \
             {first} then {third}"
        );
    }

    // The replayed token still resolves to the FIRST job: the record the second call
    // answered with is the one the Describe reads.
    let properties = describe(&comprehend, first["JobId"].as_str().unwrap_or_default()).await;
    assert_eq!(
        properties["JobName"].as_str(),
        Some("idempotent-classification-job"),
        "the replayed token still names the first job, got {properties}"
    );
    assert_eq!(
        properties["DocumentClassifierArn"].as_str(),
        Some(classifier_arn.as_str()),
        "the replayed token still names the first job's model, got {properties}"
    );
}
