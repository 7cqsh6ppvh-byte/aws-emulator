// SPDX-License-Identifier: CC0-1.0

//! Cancelling Comprehend's PII entities detection jobs:
//! `StopPiiEntitiesDetectionJob`.
//!
//! RULE: cancelling an asynchronous analysis job is accepted exactly while the job
//! has not reached a status it can never leave — the call MARKS the job for
//! termination, answers `STOP_REQUESTED` and persists that, so the matching
//! `Describe*` observes it and the clock then owes the job `STOPPED` — while a job
//! that already holds one of the terminal statuses has nothing to mark, so the stop
//! is refused with 400 `InvalidRequestException` and the record is left exactly as it
//! was. A `JobId` this family never minted is refused with `JobNotFoundException`.
//!
//! Each suite asserts that over a SET of inputs: the submissions a PII job accepts
//! (both modes, with and without a redaction configuration), both non-terminal phases
//! a stop can arrive in, every terminal status a job of this family can be driven
//! into, and a set of job ids that differ along what makes them name nothing. The
//! recorded unit — a stop refused once the job had finished — is ONE row of the
//! second suite.

// `std::thread::sleep`, not `tokio::time::sleep`: the workspace's shared `tokio`
// carries no `time` feature, so there is no timer driver. It is safe here only
// because every call below is awaited sequentially on a current-thread runtime with
// nothing in the background.
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_comprehend_comprehend_20171127::state::{
    JOB_ALREADY_TERMINAL_MESSAGE, JOB_NOT_FOUND_MESSAGE, TERMINAL_JOB_STATUSES,
};

use crate::comprehend_client::{error_code, error_message, Comprehend};

/// Longest a suite waits for the clock to owe a job its next status. A job walks at
/// most two phase spans (`crate::state::LIFECYCLE_PHASE_SPAN` each) to a terminal
/// status, plus the stopping span; this leaves ample head-room on a loaded machine.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// How often a poll loop looks again. Nothing is asserted about this interval: it is
/// how fast the store is asked, not a deadline.
const POLL_INTERVAL: Duration = Duration::from_millis(40);

/// The terminal status the clock owes a STARTED PII job in THIS suite, whose
/// emulator mounts no object storage: running one means reading the documents from
/// the Amazon S3 location `InputDataConfig` names, and nothing answers those calls
/// here, so the run reports what it could not read. `pii_entities_job_run` is the
/// suite that mounts object storage and asserts a run that completes.
const STARTED_TERMINAL_STATUS: &str = "FAILED";

/// A `StartPiiEntitiesDetectionJob` body carrying `mode`, and `redaction_config` when
/// one is given.
fn submission(mode: &str, redaction_config: Option<Value>) -> Value {
    let mut body = json!({
        "JobName": "pii-cancellation-job",
        "LanguageCode": "en",
        "Mode": mode,
        "InputDataConfig": {
            "S3Uri": "s3://bucket/in/",
            "InputFormat": "ONE_DOC_PER_LINE",
        },
        "OutputDataConfig": { "S3Uri": "s3://bucket/out/" },
        "DataAccessRoleArn": "arn:aws:iam::123456789012:role/ComprehendRole",
    });
    if let Some(config) = redaction_config {
        body["RedactionConfig"] = config;
    }
    body
}

/// A redaction configuration naming the entity types to redact, and how.
fn redaction_config() -> Value {
    json!({
        "PiiEntityTypes": ["NAME", "EMAIL"],
        "MaskMode": "MASK",
        "MaskCharacter": "*",
    })
}

/// Start a PII job and return its `JobId`.
async fn start(comprehend: &Comprehend, case: &str, body: &Value) -> String {
    let output = comprehend.ok("StartPiiEntitiesDetectionJob", body).await;
    assert_eq!(
        output["JobStatus"].as_str(),
        Some("SUBMITTED"),
        "case {case:?}: a freshly started job must be SUBMITTED, got {output}"
    );
    output["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {output}"))
        .to_string()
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

/// The status those properties report.
fn reported_status(properties: &Value) -> String {
    properties["JobStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Look again until `job_id` reports `wanted`, returning the properties that
/// reported it.
///
/// `before` are the statuses the job may still be reported with on the way there: one
/// outside that set means the lifecycle moved past `wanted`, which the caller's row is
/// about.
async fn poll_until_status(
    comprehend: &Comprehend,
    case: &str,
    job_id: &str,
    wanted: &str,
    before: &[&str],
) -> Value {
    let started = Instant::now();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let properties = describe(comprehend, job_id).await;
        let status = reported_status(&properties);
        if seen.last() != Some(&status) {
            seen.push(status.clone());
        }
        if status == wanted {
            return properties;
        }
        assert!(
            before.contains(&status.as_str()),
            "case {case:?}: expected {wanted:?} to be reported, but the job reached \
             {status:?}; statuses seen: {seen:?}"
        );
        assert!(
            started.elapsed() < SETTLE_TIMEOUT,
            "case {case:?}: the job never reported {wanted:?}; statuses seen: {seen:?}"
        );
        sleep(POLL_INTERVAL);
    }
}

/// One row of the cancellation table: what the job was started with, and the
/// non-terminal phase the stop is issued from.
struct Cancellation {
    case: &'static str,
    mode: &'static str,
    redaction: bool,
    /// The status the caller waits for before issuing the stop.
    stop_after: &'static str,
}

/// Both modes a PII job accepts, and both non-terminal phases a stop can arrive in.
const CANCELLATIONS: &[Cancellation] = &[
    Cancellation {
        case: "offsets, stopped while still queued",
        mode: "ONLY_OFFSETS",
        redaction: false,
        stop_after: "SUBMITTED",
    },
    Cancellation {
        case: "redaction, stopped while still queued",
        mode: "ONLY_REDACTION",
        redaction: true,
        stop_after: "SUBMITTED",
    },
    Cancellation {
        case: "offsets, stopped once the job is running",
        mode: "ONLY_OFFSETS",
        redaction: false,
        stop_after: "IN_PROGRESS",
    },
];

#[tokio::test]
async fn a_stop_on_a_non_terminal_job_answers_stop_requested_then_settles_to_stopped() {
    let comprehend = Comprehend::new();

    for row in CANCELLATIONS {
        let case = row.case;
        let config = row.redaction.then(redaction_config);
        let job_id = start(&comprehend, case, &submission(row.mode, config)).await;

        // The phase the stop is issued from: the submission already reported
        // `SUBMITTED`, and the running phase is waited for by looking again.
        if row.stop_after != "SUBMITTED" {
            poll_until_status(&comprehend, case, &job_id, row.stop_after, &["SUBMITTED"]).await;
        }

        let (status, stopped) = comprehend
            .call(
                "StopPiiEntitiesDetectionJob",
                &json!({ "JobId": &job_id }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {stopped}"
        );
        assert_eq!(
            stopped["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: the stop reported a different JobId: {stopped}"
        );
        assert_eq!(
            stopped["JobStatus"].as_str(),
            Some("STOP_REQUESTED"),
            "case {case:?}: a stop on a non-terminal job must answer STOP_REQUESTED, got \
             {stopped}"
        );

        // The marked state is the STORED one, so Describe observes it, and the stop
        // explains itself in the modelled Message. The stopping span is non-zero but
        // not infinite, so a read taken straight after the call sees either the marked
        // state or the `STOPPED` it settles into.
        let properties = describe(&comprehend, &job_id).await;
        let observed = reported_status(&properties);
        assert!(
            observed == "STOP_REQUESTED" || observed == "STOPPED",
            "case {case:?}: the stop was not persisted, Describe says {properties}"
        );
        assert!(
            properties["Message"]
                .as_str()
                .is_some_and(|message| message.contains("request of the caller")),
            "case {case:?}: expected the stop to name its reason in Message, got {properties}"
        );

        // And the clock owes the cancelled job STOPPED — never the status it would
        // have reached had nobody stopped it.
        let settled = poll_until_status(
            &comprehend,
            case,
            &job_id,
            "STOPPED",
            &["STOP_REQUESTED"],
        )
        .await;
        assert!(
            settled["EndTime"].as_f64().is_some_and(|end| end > 0.0),
            "case {case:?}: a stopped job must carry an EndTime, got {settled}"
        );
        // STOPPED is terminal: reading it again never moves it on.
        let again = describe(&comprehend, &job_id).await;
        assert_eq!(
            settled, again,
            "case {case:?}: reading a stopped job changed it: {settled} then {again}"
        );
    }
}

#[tokio::test]
async fn a_stop_on_a_terminal_job_is_refused_and_changes_nothing() {
    let comprehend = Comprehend::new();

    // Every terminal status a PII job can be driven into here: the one the clock owes
    // a started job, and the one it owes a cancelled one. `COMPLETED` is in the
    // modelled vocabulary (`JobStatus`) but no job of this family reaches it, because
    // nothing performs the batch run, so it cannot be driven.
    for row in TERMINAL_JOB_STATUSES {
        if *row == "COMPLETED" {
            continue;
        }
        let job_id = start(&comprehend, row, &submission("ONLY_OFFSETS", None)).await;

        let before = if *row == "STOPPED" {
            let (status, stopped) = comprehend
                .call(
                    "StopPiiEntitiesDetectionJob",
                    &json!({ "JobId": &job_id }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {row}: expected the stop of a queued job to be accepted, got {status}: \
                 {stopped}"
            );
            poll_until_status(&comprehend, row, &job_id, "STOPPED", &["STOP_REQUESTED"]).await
        } else {
            poll_until_status(
                &comprehend,
                row,
                &job_id,
                STARTED_TERMINAL_STATUS,
                &["SUBMITTED", "IN_PROGRESS"],
            )
            .await
        };
        assert_eq!(
            reported_status(&before).as_str(),
            *row,
            "case {row}: expected the job to settle into {row}, got {before}"
        );

        // Twice, so the refusal is not a one-off and neither call moves the job.
        for attempt in 1..=2 {
            let (status, body) = comprehend
                .call(
                    "StopPiiEntitiesDetectionJob",
                    &json!({ "JobId": &job_id }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {row} attempt {attempt}: expected 400, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidRequestException",
                "case {row} attempt {attempt}: expected InvalidRequestException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                JOB_ALREADY_TERMINAL_MESSAGE,
                "case {row} attempt {attempt}: unexpected refusal message in {body}"
            );
            let after = describe(&comprehend, &job_id).await;
            assert_eq!(
                after, before,
                "case {row} attempt {attempt}: a refused stop must leave the job unchanged: \
                 {before} became {after}"
            );
        }
    }
}

#[tokio::test]
async fn a_stop_refuses_a_job_id_this_family_never_minted() {
    let comprehend = Comprehend::new();
    // One real PII job, so every refusal below is about the id it named and not about
    // an empty store.
    let seed = start(
        &comprehend,
        "the seed job",
        &submission("ONLY_OFFSETS", None),
    )
    .await;

    // A job of ANOTHER family is not a PII job: each family has its own id space.
    let foreign = comprehend
        .ok(
            "StartSentimentDetectionJob",
            &json!({
                "LanguageCode": "en",
                "InputDataConfig": { "S3Uri": "s3://bucket/in/" },
                "OutputDataConfig": { "S3Uri": "s3://bucket/out/" },
                "DataAccessRoleArn": "arn:aws:iam::123456789012:role/ComprehendRole",
            }),
        )
        .await["JobId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Ids differing along length and character set inside what `JobId` declares
    // (`smithy_query(query="shape", shape="JobId")`: length 1..32, pattern
    // `^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$`), including both published length bounds, and
    // one that names a real job of another family.
    let absent: Vec<(&str, String)> = vec![
        ("the shortest id the member admits", "7".to_string()),
        (
            "the longest id the member admits",
            "0123456789abcdef0123456789abcdef".to_string(),
        ),
        ("a readable name", "never-created-job".to_string()),
        (
            "the punctuation the pattern admits",
            "Job.id:with/odd=chars+%@_".to_string(),
        ),
        ("letters outside ASCII", "trabajó-inexistente".to_string()),
        ("a job of another family", foreign),
    ];

    for (reason, job_id) in absent {
        let (status, body) = comprehend
            .call("StopPiiEntitiesDetectionJob", &json!({ "JobId": &job_id }))
            .await;
        assert_eq!(
            status, 400,
            "case {reason:?}: a modelled client refusal is served with 400, got {status}: \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            "JobNotFoundException",
            "case {reason:?}: expected JobNotFoundException, got {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, JOB_NOT_FOUND_MESSAGE,
            "case {reason:?}: expected {JOB_NOT_FOUND_MESSAGE:?}, got {message:?}"
        );
        assert!(
            !message.contains(job_id.as_str()),
            "case {reason:?}: the refusal must echo nothing of the request, but {message:?} \
             carries {job_id:?}"
        );
    }

    // The refusals resolved nothing away: the seed job is still reported, and a job
    // that exists is still stoppable. The stoppable one is freshly started, so the row
    // is about resolution rather than about which phase the clock has moved the seed
    // job into by now.
    let reported = describe(&comprehend, &seed).await;
    assert_eq!(
        reported["JobId"].as_str(),
        Some(seed.as_str()),
        "case \"the seed job\": expected it to still be reported, got {reported}"
    );
    let live = start(
        &comprehend,
        "the job that exists",
        &submission("ONLY_OFFSETS", None),
    )
    .await;
    let (status, stopped) = comprehend
        .call("StopPiiEntitiesDetectionJob", &json!({ "JobId": &live }))
        .await;
    assert_eq!(
        status, 200,
        "case \"the job that exists\": expected 200, got {status}: {stopped}"
    );
    assert_eq!(
        stopped["JobStatus"].as_str(),
        Some("STOP_REQUESTED"),
        "case \"the job that exists\": expected STOP_REQUESTED, got {stopped}"
    );
}
