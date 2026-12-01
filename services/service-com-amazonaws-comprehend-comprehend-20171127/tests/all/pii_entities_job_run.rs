// SPDX-License-Identifier: CC0-1.0

//! The run a Comprehend PII entities detection job performs, over object storage
//! mounted beside Comprehend on the same engine.
//!
//! RULE: a `Start*DetectionJob` READS every input document from the Amazon S3
//! location `InputDataConfig` names, analyses it in process with the service's own
//! analysis for that family, and writes the `output.tar.gz` back under the prefix
//! `OutputDataConfig` names, walking `SUBMITTED` -> `IN_PROGRESS` -> `COMPLETED`; for
//! this family the per-document analysis is the ONE PII recognizer the service has —
//! the same one `DetectPiiEntities` answers from — and what each entry carries is
//! what the submitted `Mode` asks for: where the entities are (`ONLY_OFFSETS`), or
//! the document with the entity types `RedactionConfig` names replaced as its
//! `MaskMode` and `MaskCharacter` say (`ONLY_REDACTION`).
//!
//! Every expectation below is computed from what `DetectPiiEntities` reports for the
//! SAME text, so the suites assert the two paths agree rather than pinning a
//! recognizer catalogue, and the redaction rows are a TABLE differing along the mask
//! mode, the mask character and the entity types redacted.

// `std::thread::sleep`, not `tokio::time::sleep`: the workspace's shared `tokio`
// carries no `time` feature, so there is no timer driver. It is safe here only
// because every call below is awaited sequentially on a current-thread runtime with
// nothing in the background.
use std::io::Read;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::comprehend_client::{create_bucket_payload, Comprehend};

/// The bucket every run's input and output live in.
const BUCKET: &str = "pii-job-run-bucket";

/// The input prefix every submission points at.
const INPUT_PREFIX: &str = "in/";

/// The object the input prefix holds.
const INPUT_KEY: &str = "in/first.txt";

/// The file name an output entry names for [`INPUT_KEY`], which is the key relative
/// to the submitted prefix.
const INPUT_FILE: &str = "first.txt";

/// Two documents, one per line, each naming values a PII recognizer has something to
/// say about.
const DOCUMENTS: &[&str] = &[
    "Contact Amy Jones at amy.jones@example.com or on +1 (555) 010-1234.",
    "Her home address is 1600 Pennsylvania Avenue and her IP is 192.0.2.44.",
];

/// The language every submission names; one of the two a PII job accepts.
const LANGUAGE: &str = "en";

/// The role ARN every submission names.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/ComprehendRole";

/// Longest a suite waits for the clock to owe a job its next status. A job walks two
/// phase spans (`crate::state::LIFECYCLE_PHASE_SPAN` each) to a terminal status; this
/// leaves ample head-room on a loaded machine.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// How often a poll loop looks again. Nothing is asserted about this interval.
const POLL_INTERVAL: Duration = Duration::from_millis(40);

/// The mask character `RedactionConfig$MaskCharacter` stands for when a submission
/// names none.
const DEFAULT_MASK_CHARACTER: char = '*';

/// Create `BUCKET` and write the input object, so a run's reads and writes have
/// somewhere to go.
async fn seed(comprehend: &Comprehend) {
    let (status, body) = comprehend
        .s3(
            "PUT",
            &format!("/{BUCKET}"),
            create_bucket_payload().as_bytes(),
        )
        .await;
    assert_eq!(
        status,
        200,
        "CreateBucket {BUCKET}: expected 200, got {status}: {:?}",
        String::from_utf8_lossy(&body)
    );
    let document = DOCUMENTS.join("\n");
    let (status, response) = comprehend
        .s3("PUT", &format!("/{BUCKET}/{INPUT_KEY}"), document.as_bytes())
        .await;
    assert_eq!(
        status,
        200,
        "PutObject {INPUT_KEY}: expected 200, got {status}: {:?}",
        String::from_utf8_lossy(&response)
    );
}

/// A `StartPiiEntitiesDetectionJob` body for `mode`, writing under `output_prefix`.
fn submission(mode: &str, output_prefix: &str, redaction_config: Option<Value>) -> Value {
    let mut body = json!({
        "LanguageCode": LANGUAGE,
        "Mode": mode,
        "InputDataConfig": {
            "S3Uri": format!("s3://{BUCKET}/{INPUT_PREFIX}"),
            "InputFormat": "ONE_DOC_PER_LINE",
        },
        "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/{output_prefix}") },
        "DataAccessRoleArn": ROLE_ARN,
    });
    if let Some(config) = redaction_config {
        body["RedactionConfig"] = config;
    }
    body
}

/// The properties `DescribePiiEntitiesDetectionJob` reports for `job_id`.
async fn describe(comprehend: &Comprehend, job_id: &str) -> Value {
    let output = comprehend
        .ok(
            "DescribePiiEntitiesDetectionJob",
            &json!({ "JobId": job_id }),
        )
        .await;
    output["PiiEntitiesDetectionJobProperties"].clone()
}

/// Start a job and look again until the clock owes it a terminal status, returning
/// every status seen in order and the properties it ended with.
async fn run(comprehend: &Comprehend, case: &str, body: &Value) -> (Vec<String>, Value) {
    let submitted = comprehend.ok("StartPiiEntitiesDetectionJob", body).await;
    let job_id = submitted["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {submitted}"))
        .to_string();

    let started = Instant::now();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let properties = describe(comprehend, &job_id).await;
        let status = properties["JobStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if seen.last() != Some(&status) {
            seen.push(status.clone());
        }
        if matches!(status.as_str(), "COMPLETED" | "FAILED" | "STOPPED") {
            return (seen, properties);
        }
        assert!(
            started.elapsed() < SETTLE_TIMEOUT,
            "case {case:?}: the job never reached a terminal status; statuses seen: {seen:?}"
        );
        sleep(POLL_INTERVAL);
    }
}

/// The entries of the `output.tar.gz` the job reported, fetched from the location the
/// completed job reports in `OutputDataConfig$S3Uri`.
async fn output_entries(comprehend: &Comprehend, case: &str, properties: &Value) -> Vec<Value> {
    assert_eq!(
        properties["JobStatus"].as_str(),
        Some("COMPLETED"),
        "case {case:?}: expected the run to COMPLETE, got {properties}"
    );
    let archive_uri = properties["OutputDataConfig"]["S3Uri"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let path = archive_uri
        .strip_prefix("s3://")
        .unwrap_or_else(|| panic!("case {case:?}: expected an S3 URI, got {archive_uri:?}"));
    assert!(
        path.ends_with("output.tar.gz"),
        "case {case:?}: expected the reported location to name the archive, got \
         {archive_uri:?}"
    );
    let (status, archive) = comprehend.s3("GET", &format!("/{path}"), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the reported output archive must be readable, got {status}"
    );

    let decoder = flate2::read::GzDecoder::new(archive.as_slice());
    let mut tar = tar::Archive::new(decoder);
    let mut body = String::new();
    let mut names: Vec<String> = Vec::new();
    for entry in tar
        .entries()
        .unwrap_or_else(|error| panic!("case {case:?}: the output archive is not a tar: {error}"))
    {
        let mut entry = entry
            .unwrap_or_else(|error| panic!("case {case:?}: unreadable archive entry: {error}"));
        names.push(
            entry
                .path()
                .map(|path| path.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        entry
            .read_to_string(&mut body)
            .unwrap_or_else(|error| panic!("case {case:?}: unreadable archive member: {error}"));
    }
    assert_eq!(
        names,
        vec!["output".to_string()],
        "case {case:?}: expected the archive to hold one `output` member, got {names:?}"
    );
    body.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("case {case:?}: output line {line:?} is not JSON: {error}")
            })
        })
        .collect()
}

/// What `DetectPiiEntities` — the service's real-time answer from the SAME recognizer
/// — reports for `text`.
async fn detected(comprehend: &Comprehend, text: &str) -> Vec<Value> {
    let output = comprehend
        .ok(
            "DetectPiiEntities",
            &json!({ "Text": text, "LanguageCode": LANGUAGE }),
        )
        .await;
    output["Entities"].as_array().cloned().unwrap_or_default()
}

/// The characters of `text` over the half-open span of zero-based character offsets
/// an entity reports.
fn slice(text: &str, begin: usize, end: usize) -> String {
    text.chars().skip(begin).take(end.saturating_sub(begin)).collect()
}

/// One entity's `(Type, BeginOffset, EndOffset)`.
fn span_of(entity: &Value) -> (String, usize, usize) {
    (
        entity["Type"].as_str().unwrap_or_default().to_string(),
        entity["BeginOffset"].as_u64().unwrap_or_default() as usize,
        entity["EndOffset"].as_u64().unwrap_or_default() as usize,
    )
}

#[tokio::test]
async fn an_offsets_job_reports_the_same_entities_the_real_time_analysis_does() {
    let comprehend = Comprehend::with_object_storage();
    seed(&comprehend).await;

    let case = "offsets over a prefix, one document per line";
    let (seen, properties) = run(
        &comprehend,
        case,
        &submission("ONLY_OFFSETS", "offsets-out/", None),
    )
    .await;

    // The documented walk, with the running phase observable to a poller.
    assert_eq!(
        seen,
        vec![
            "SUBMITTED".to_string(),
            "IN_PROGRESS".to_string(),
            "COMPLETED".to_string(),
        ],
        "case {case:?}: expected the documented status walk, statuses seen: {seen:?}"
    );
    assert!(
        properties["EndTime"].as_f64().is_some_and(|end| end > 0.0),
        "case {case:?}: a terminal job carries an EndTime, got {properties}"
    );
    assert!(
        properties["Message"].is_null(),
        "case {case:?}: a completed run has nothing to report, got {properties}"
    );

    let entries = output_entries(&comprehend, case, &properties).await;
    assert_eq!(
        entries.len(),
        DOCUMENTS.len(),
        "case {case:?}: expected one entry per analysed document, got {entries:?}"
    );

    let mut entities_seen = 0usize;
    for (line, document) in DOCUMENTS.iter().enumerate() {
        let entry = &entries[line];
        assert_eq!(
            entry["File"].as_str(),
            Some(INPUT_FILE),
            "case {case:?}: an entry names the file it came from, got {entry}"
        );
        assert_eq!(
            entry["Line"].as_u64(),
            Some(line as u64),
            "case {case:?}: an entry names the line it came from, got {entry}"
        );

        let reported = entry["Entities"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected Entities, got {entry}"))
            .clone();
        let expected = detected(&comprehend, document).await;
        entities_seen += expected.len();
        assert_eq!(
            reported.iter().map(span_of).collect::<Vec<_>>(),
            expected.iter().map(span_of).collect::<Vec<_>>(),
            "case {case:?}: line {line} must report the entities the real-time analysis \
             reports for {document:?}, got {reported:?}"
        );
        for (position, entity) in reported.iter().enumerate() {
            let (entity_type, begin, end) = span_of(entity);
            assert!(
                end > begin,
                "case {case:?}: expected a non-empty span, got {entity}"
            );
            let text = slice(document, begin, end);
            assert!(
                !text.trim().is_empty(),
                "case {case:?}: the offsets must span text of {document:?}, got {entity}"
            );
            let score = entity["Score"].as_f64().unwrap_or_default();
            assert!(
                score > 0.0 && score <= 1.0,
                "case {case:?}: expected a Score in (0, 1], got {entity}"
            );
            let expected_score = expected[position]["Score"].as_f64().unwrap_or_default();
            assert!(
                (score - expected_score).abs() < 1e-6,
                "case {case:?}: expected the real-time Score {expected_score} for \
                 {entity_type:?}, got {score}"
            );
        }
    }
    // A run that found nothing would make every comparison above vacuous.
    assert!(
        entities_seen > 0,
        "case {case:?}: the recognizer found no entity in {DOCUMENTS:?}, so the suite \
         asserted nothing"
    );
}

/// One redaction row: what the submitted `RedactionConfig` carries.
struct Redaction {
    case: &'static str,
    output_prefix: &'static str,
    /// `RedactionConfig$PiiEntityTypes`.
    types: &'static [&'static str],
    /// `RedactionConfig$MaskMode`, or `None` to leave the member out.
    mask_mode: Option<&'static str>,
    /// `RedactionConfig$MaskCharacter`, or `None` to leave the member out.
    mask_character: Option<&'static str>,
}

/// The rows, differing along the mask mode, the mask character and which entity types
/// are redacted. `ALL` and a single type are both drawn from
/// `smithy_query(query="shape", shape="PiiEntityType")`; the mask modes are the whole
/// of `smithy_query(query="shape", shape="PiiEntitiesDetectionMaskMode")`.
const REDACTIONS: &[Redaction] = &[
    Redaction {
        case: "every type, the mask mode and character left out",
        output_prefix: "redaction-default-out/",
        types: &["ALL"],
        mask_mode: None,
        mask_character: None,
    },
    Redaction {
        case: "every type masked with a chosen character",
        output_prefix: "redaction-hash-out/",
        types: &["ALL"],
        mask_mode: Some("MASK"),
        mask_character: Some("#"),
    },
    Redaction {
        case: "every type replaced with its entity type",
        output_prefix: "redaction-type-out/",
        types: &["ALL"],
        mask_mode: Some("REPLACE_WITH_PII_ENTITY_TYPE"),
        mask_character: None,
    },
    Redaction {
        case: "one type only",
        output_prefix: "redaction-email-out/",
        types: &["EMAIL"],
        mask_mode: Some("MASK"),
        mask_character: Some("*"),
    },
];

/// `document` with every entity of a type `row` redacts replaced the way `row` says,
/// computed in the suite from what the real-time analysis reported.
fn expected_redaction(row: &Redaction, document: &str, entities: &[Value]) -> String {
    let characters: Vec<char> = document.chars().collect();
    let mask = row
        .mask_character
        .and_then(|character| character.chars().next())
        .unwrap_or(DEFAULT_MASK_CHARACTER);
    let mut redacted = String::new();
    let mut cursor = 0usize;
    for entity in entities {
        let (entity_type, begin, end) = span_of(entity);
        let redacts = row
            .types
            .iter()
            .any(|wanted| *wanted == "ALL" || *wanted == entity_type);
        if !redacts || begin < cursor || end > characters.len() {
            continue;
        }
        redacted.extend(&characters[cursor..begin]);
        if row.mask_mode == Some("REPLACE_WITH_PII_ENTITY_TYPE") {
            redacted.push('[');
            redacted.push_str(&entity_type);
            redacted.push(']');
        } else {
            for _ in begin..end {
                redacted.push(mask);
            }
        }
        cursor = end;
    }
    redacted.extend(&characters[cursor..]);
    redacted
}

#[tokio::test]
async fn a_redaction_job_writes_each_document_with_the_configured_types_replaced() {
    let comprehend = Comprehend::with_object_storage();
    seed(&comprehend).await;

    // What the real-time analysis reports for each document, which is what the run's
    // redaction has to cover.
    let mut entities: Vec<Vec<Value>> = Vec::new();
    for document in DOCUMENTS {
        entities.push(detected(&comprehend, document).await);
    }
    assert!(
        entities.iter().any(|found| !found.is_empty()),
        "case \"setup\": the recognizer found no entity in {DOCUMENTS:?}, so the suite \
         would assert nothing"
    );

    for row in REDACTIONS {
        let case = row.case;
        let mut config = json!({ "PiiEntityTypes": row.types });
        if let Some(mask_mode) = row.mask_mode {
            config["MaskMode"] = json!(mask_mode);
        }
        if let Some(mask_character) = row.mask_character {
            config["MaskCharacter"] = json!(mask_character);
        }
        let (_, properties) = run(
            &comprehend,
            case,
            &submission("ONLY_REDACTION", row.output_prefix, Some(config)),
        )
        .await;
        let entries = output_entries(&comprehend, case, &properties).await;
        assert_eq!(
            entries.len(),
            DOCUMENTS.len(),
            "case {case:?}: expected one entry per analysed document, got {entries:?}"
        );

        for (line, document) in DOCUMENTS.iter().enumerate() {
            let entry = &entries[line];
            assert_eq!(
                entry["Line"].as_u64(),
                Some(line as u64),
                "case {case:?}: an entry names the line it came from, got {entry}"
            );
            let redacted = entry["RedactedText"].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: expected the redacted document, got {entry}")
            });
            let expected = expected_redaction(row, document, &entities[line]);
            assert_eq!(
                redacted, expected,
                "case {case:?}: line {line} of {document:?} must be written with the \
                 configured types replaced"
            );
            // A redacted entity's own text is gone, and an entity of a type this row
            // does not name is left exactly as it was.
            for entity in &entities[line] {
                let (entity_type, begin, end) = span_of(entity);
                let text = slice(document, begin, end);
                if text.trim().is_empty() {
                    continue;
                }
                let named = row
                    .types
                    .iter()
                    .any(|wanted| *wanted == "ALL" || *wanted == entity_type);
                if named {
                    assert!(
                        !redacted.contains(&text),
                        "case {case:?}: the {entity_type:?} text {text:?} must not survive \
                         the redaction, got {redacted:?}"
                    );
                } else {
                    assert!(
                        redacted.contains(&text),
                        "case {case:?}: the {entity_type:?} text {text:?} is not redacted by \
                         this configuration, so it must survive, got {redacted:?}"
                    );
                }
            }
        }
    }
}
