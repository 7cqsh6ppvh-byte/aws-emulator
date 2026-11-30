// SPDX-License-Identifier: CC0-1.0

//! What `StartCodeReviewJob` STORES and `BatchGetCodeReviewJobs` reads back, end to end
//! over the wire: the lifecycle of a code review job.
//!
//! Every call goes through the real `MultiServiceRouter` the emulator boots, as a
//! `restJson1` `POST /<OperationName>` with a JSON body signed for the `securityagent`
//! signing name; the harness is `crate::support`. So nothing in this file can pass
//! against a handler that answers a canned body: a value must come back out of the
//! shared store through a read before a case counts.
//!
//! The rules this suite owns:
//!
//! * a start mints an opaque identity of the code review job CLASS and snapshots the
//!   code review's title and configuration onto a record that is running, so the batch
//!   read of that id reports the review's own documents, repositories and settings and
//!   none of the results of an analysis nothing ran;
//! * a started job is owed a TERMINAL status by the clock, so a caller that keeps reading
//!   it sees it reach one, at the instant it fell due, without asking for anything else —
//!   and every later read reports that same settled record;
//! * a job is reachable only through the agent space whose code review it runs, each
//!   requested id is answered once in the order it was asked for, and an id the store does
//!   not hold is reported in `notFound` rather than as a failure;
//! * a start the service cannot accept is refused with the service's own error and stores
//!   nothing: an id that resolves to no agent space or no code review of it, an id that
//!   never could, a diff source that points at no file, and a code review already holding
//!   its quota of jobs.
//!
//! Each case asserts its rule over a TABLE of inputs: the rows differ along the
//! configuration the review was created with, whether the start narrows the scan to a
//! diff, how many ids a read asks for, how many resolve and how often each is repeated,
//! and which member of the start is at fault.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_securityagent_securityagent::state::{
    service_state, CODE_REVIEW_ID_PREFIX, CODE_REVIEW_JOB_ID_PREFIX, JOB_SETTLE_AFTER,
    JOB_STATUS_COMPLETED, JOB_STATUS_IN_PROGRESS, MAX_CODE_REVIEW_JOBS_PER_CODE_REVIEW,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::support::{assert_uuid_body, call, emulator, emulator_on, member, ok};

/// How long a poll for a status the clock owes keeps looking before it gives up.
///
/// Generous on purpose: the condition it waits for is a stored due instant (the service's
/// own settle span) and not the speed of the host, so the deadline only has to be far
/// above the span, never tight. Nothing here asserts on elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll waits between two reads while the clock has not made the outcome due
/// yet.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The members of `CodeReviewJob` that report the RESULTS of the analysis: nothing in this
/// emulator analyses the configured source, so a job never reports any of them
/// (`smithy_query(query="shape",shape="CodeReviewJob",
/// model_path="services/service-com-amazonaws-securityagent-securityagent/smithy-model/com-amazonaws-securityagent-securityagent.json")`).
const RESULT_MEMBERS: [&str; 4] = ["overview", "steps", "executionContext", "errorInformation"];

/// The members of a stored code review every job started from it carries, under the member
/// of `CodeReviewJob` that holds it (compare
/// `smithy_query(query="shape",shape="CodeReviewJob,Assets")`).
const SNAPSHOT_MEMBERS: [&str; 5] = [
    "serviceRole",
    "logConfig",
    "codeRemediationStrategy",
    "maxTaskHours",
    "reportDestination",
];

/// The asset lists of a code review that `CodeReviewJob` carries flattened onto the job.
const SNAPSHOT_ASSET_MEMBERS: [&str; 3] = ["documents", "sourceCode", "integratedRepositories"];

/// A code review configured with every member a job snapshots, so a job started from it
/// has something of the review's own to carry.
fn code_review_request(agent_space_id: &str, title: &str) -> Value {
    json!({
        "agentSpaceId": agent_space_id,
        "title": title,
        "assets": {
            "documents": [{"s3Location": "s3://sec-agent/threat-model.pdf"}],
            "sourceCode": [{"s3Location": "s3://sec-agent/service.zip"}],
            "integratedRepositories": [{
                "integrationId": "int-1",
                "providerResourceId": "repo-7",
                "branch": "main",
            }],
        },
        "serviceRole": "arn:aws:iam::000000000000:role/SecurityAgentCodeReview",
        "logConfig": {"logGroup": "/aws/securityagent/code-reviews", "logStream": "alpha"},
        "codeRemediationStrategy": "AUTOMATIC",
        "maxTaskHours": 2.5,
        "reportDestination": {"integrationId": "int-1", "containerId": "space-1"},
    })
}

/// A code review configured with nothing but what the model makes required, so a case has
/// a row whose job carries no asset of the review at all.
fn bare_code_review_request(agent_space_id: &str, title: &str) -> Value {
    json!({
        "agentSpaceId": agent_space_id,
        "title": title,
        "assets": {},
    })
}

/// `CreateAgentSpace`, as the id of the record it minted.
async fn create_agent_space(router: &MultiServiceRouter, name: &str, case: &str) -> String {
    let created = ok(router, "CreateAgentSpace", &json!({"name": name}), case).await;
    member(&created, "agentSpaceId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateAgentSpace returned no agentSpaceId"))
}

/// `CreateCodeReview` with `request`, as the id of the record it minted.
async fn create_code_review(router: &MultiServiceRouter, request: &Value, case: &str) -> String {
    let created = ok(router, "CreateCodeReview", request, case).await;
    member(&created, "codeReviewId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateCodeReview returned no codeReviewId"))
}

/// The whole 200 payload of a `StartCodeReviewJob`.
async fn start_job(
    router: &MultiServiceRouter,
    agent_space_id: &str,
    code_review_id: &str,
    extras: &Value,
    case: &str,
) -> Value {
    let mut request = extras.clone();
    request["agentSpaceId"] = json!(agent_space_id);
    request["codeReviewId"] = json!(code_review_id);
    ok(router, "StartCodeReviewJob", &request, case).await
}

/// The id a start minted, which every read of that job is addressed by.
async fn started_job_id(
    router: &MultiServiceRouter,
    agent_space_id: &str,
    code_review_id: &str,
    case: &str,
) -> String {
    member(
        &start_job(router, agent_space_id, code_review_id, &json!({}), case).await,
        "codeReviewJobId",
    )
    .unwrap_or_else(|| panic!("case {case:?}: the start returned no codeReviewJobId"))
}

/// The whole 200 payload of a `BatchGetCodeReviewJobs` over `ids` in `agent_space_id`.
async fn batch_get(
    router: &MultiServiceRouter,
    agent_space_id: &str,
    ids: &[String],
    case: &str,
) -> Value {
    ok(
        router,
        "BatchGetCodeReviewJobs",
        &json!({"agentSpaceId": agent_space_id, "codeReviewJobIds": ids}),
        case,
    )
    .await
}

/// The one stored job `code_review_job_id` names, as `BatchGetCodeReviewJobs` reports it.
async fn read_job(
    router: &MultiServiceRouter,
    agent_space_id: &str,
    code_review_job_id: &str,
    case: &str,
) -> Value {
    let payload = batch_get(
        router,
        agent_space_id,
        &[code_review_job_id.to_string()],
        case,
    )
    .await;
    payload
        .get("codeReviewJobs")
        .and_then(Value::as_array)
        .and_then(|jobs| jobs.first())
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the job {code_review_job_id} must read back: {payload}")
        })
}

/// Read the job until its status is `status`, or give up after [`SETTLE_DEADLINE`].
///
/// Waits for the CONDITION rather than for a span: the outcome is due at an instant the
/// store holds, so this looks again until the store reports it.
async fn poll_until_status(
    router: &MultiServiceRouter,
    agent_space_id: &str,
    code_review_job_id: &str,
    status: &str,
    case: &str,
) -> Value {
    let give_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let job = read_job(router, agent_space_id, code_review_job_id, case).await;
        if member(&job, "status").as_deref() == Some(status) {
            return job;
        }
        assert!(
            Instant::now() < give_up_at,
            "case {case:?}: expected the job to reach {status}, it is still {job}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A member that must be present AND a JSON array.
fn array(payload: &Value, name: &str, case: &str) -> Vec<Value> {
    payload
        .get(name)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} member, got {payload}"))
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected {name} to be an array, got {payload}"))
        .clone()
}

/// A list of strings that must be present.
fn strings(payload: &Value, name: &str, case: &str) -> Vec<String> {
    array(payload, name, case)
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a {name} entry is not a string: {entry}"))
                .to_string()
        })
        .collect()
}

/// RULE: a `@timestampFormat("date-time")` member is an RFC 3339 instant STRING — a JSON
/// epoch number is the restJson1 default for a timestamp carrying no format — so a job's
/// `createdAt` and `updatedAt` have to come back as strings a client can parse.
fn date_time(payload: &Value, name: &str, case: &str) -> DateTime {
    let value = payload
        .get(name)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} member, got {payload}"));
    let text = value.as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected {name} as an RFC 3339 date-time string, got {value}")
    });
    DateTime::from_str(text, Format::DateTime).unwrap_or_else(|error| {
        panic!("case {case:?}: {name} {text:?} is not an RFC 3339 date-time: {error}")
    })
}

/// RULE: a start answers from the record it persisted — the id it minted is of the code
/// review job CLASS, the job runs the CODE REVIEW's title and configuration, it is
/// reported running, and it reports no result of work nothing ran.
#[tokio::test]
async fn a_started_job_runs_the_code_reviews_configuration() {
    let router = emulator();
    let agent_space_id = create_agent_space(&router, "code-review-jobs", "seed").await;
    let configured = code_review_request(&agent_space_id, "nightly code review");
    let configured_id = create_code_review(&router, &configured, "seed").await;
    let bare = bare_code_review_request(&agent_space_id, "bare code review");
    let bare_id = create_code_review(&router, &bare, "seed").await;

    // The rows differ along the configuration the job runs and whether the start narrows
    // the scan to a diff.
    let rows: Vec<(&str, &Value, &String, Value)> = vec![
        (
            "a full scan of a fully configured review",
            &configured,
            &configured_id,
            json!({}),
        ),
        (
            "a differential scan of the same review",
            &configured,
            &configured_id,
            json!({"diffSource": {"s3Uri": "s3://sec-agent/changes.diff"}}),
        ),
        (
            "a full scan of a review configured with nothing optional",
            &bare,
            &bare_id,
            json!({}),
        ),
        (
            "a differential scan of that bare review",
            &bare,
            &bare_id,
            json!({"diffSource": {"s3Uri": "s3://sec-agent/other.diff"}}),
        ),
    ];

    let mut minted: Vec<String> = Vec::new();
    for (case, review, review_id, extras) in rows {
        let started = start_job(&router, &agent_space_id, review_id, &extras, case).await;

        // The id is the service's to choose: the job class's prefix over an opaque uuid
        // body, carrying nothing of the request.
        let job_id = member(&started, "codeReviewJobId")
            .unwrap_or_else(|| panic!("case {case:?}: the start returned no codeReviewJobId"));
        let body = job_id
            .strip_prefix(CODE_REVIEW_JOB_ID_PREFIX)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a codeReviewJobId of the job class \
                     ({CODE_REVIEW_JOB_ID_PREFIX}<uuid>), got {job_id:?}"
                )
            });
        assert_uuid_body(body, case, "codeReviewJobId");
        assert!(
            !minted.contains(&job_id),
            "case {case:?}: expected a fresh id per start, got {job_id:?} again"
        );
        minted.push(job_id.clone());

        assert_eq!(
            member(&started, "status").as_deref(),
            Some(JOB_STATUS_IN_PROGRESS),
            "case {case:?}: expected a started job to be running, got {started}"
        );
        assert_eq!(
            member(&started, "codeReviewId").as_deref(),
            Some(review_id.as_str()),
            "case {case:?}: expected the start to report the code review it runs, got \
             {started}"
        );
        assert_eq!(
            member(&started, "agentSpaceId").as_deref(),
            Some(agent_space_id.as_str()),
            "case {case:?}: expected the start to report the owning agent space, got \
             {started}"
        );
        assert_eq!(
            member(&started, "title").as_deref(),
            member(review, "title").as_deref(),
            "case {case:?}: expected the job to run under the code review's title, got \
             {started}"
        );
        for instant in ["createdAt", "updatedAt"] {
            date_time(&started, instant, case);
        }

        // The read of that id answers the stored record: the code review's configuration,
        // flattened onto the job the way the model lays the shape out.
        let job = read_job(&router, &agent_space_id, &job_id, case).await;
        assert_eq!(
            member(&job, "codeReviewJobId").as_deref(),
            Some(job_id.as_str()),
            "case {case:?}: expected the read to answer the job that was asked for, got \
             {job}"
        );
        assert_eq!(
            member(&job, "codeReviewId").as_deref(),
            Some(review_id.as_str()),
            "case {case:?}: expected the read to report the code review the job runs, got \
             {job}"
        );
        assert_eq!(
            member(&job, "title").as_deref(),
            member(review, "title").as_deref(),
            "case {case:?}: expected the read to report the review's title, got {job}"
        );
        assert_eq!(
            job.get("createdAt"),
            started.get("createdAt"),
            "case {case:?}: expected the read to report the created instant the start \
             answered, got {job}"
        );

        // The code review's assets, each under the member of `CodeReviewJob` that carries
        // it, and the rest of its configuration member for member.
        let assets = review
            .get("assets")
            .unwrap_or_else(|| panic!("case {case:?}: the code review carries assets"));
        for member_name in SNAPSHOT_ASSET_MEMBERS {
            assert_eq!(
                job.get(member_name),
                assets.get(member_name),
                "case {case:?}: expected the job to carry the review's {member_name}, got \
                 {job}"
            );
        }
        for member_name in SNAPSHOT_MEMBERS {
            assert_eq!(
                job.get(member_name),
                review.get(member_name),
                "case {case:?}: expected the job to carry the review's {member_name}, got \
                 {job}"
            );
        }
        // Nothing analysed the configured source, so no result of that analysis is
        // reported.
        for member_name in RESULT_MEMBERS {
            assert!(
                job.get(member_name).is_none(),
                "case {case:?}: expected no {member_name} on a job nothing analysed, got \
                 {job}"
            );
        }
    }
}

/// RULE: a started job is owed a TERMINAL status by the clock, so a caller that keeps
/// reading it sees the job reach one with nothing else asked for, and every later read
/// reports that same settled record.
#[tokio::test]
async fn a_started_job_reaches_a_terminal_status() {
    let router = emulator();
    let agent_space_id = create_agent_space(&router, "code-review-job-settles", "seed").await;
    let configured_id = create_code_review(
        &router,
        &code_review_request(&agent_space_id, "settling review"),
        "seed",
    )
    .await;
    let bare_id = create_code_review(
        &router,
        &bare_code_review_request(&agent_space_id, "bare settling review"),
        "seed",
    )
    .await;

    // The rows differ along the review the job runs and whether the start narrowed the
    // scan: the status a job is owed is the same either way.
    let rows: Vec<(&str, &String, Value)> = vec![
        ("a full scan", &configured_id, json!({})),
        (
            "a differential scan",
            &configured_id,
            json!({"diffSource": {"s3Uri": "s3://sec-agent/changes.diff"}}),
        ),
        ("a full scan of a bare review", &bare_id, json!({})),
    ];

    for (case, review_id, extras) in rows {
        let started = start_job(&router, &agent_space_id, review_id, &extras, case).await;
        let job_id = member(&started, "codeReviewJobId")
            .unwrap_or_else(|| panic!("case {case:?}: the start returned no codeReviewJobId"));
        // The transition is never immediate: the caller sees the job running first.
        assert_eq!(
            member(&started, "status").as_deref(),
            Some(JOB_STATUS_IN_PROGRESS),
            "case {case:?}: expected a started job to be running, got {started}"
        );

        let settled =
            poll_until_status(&router, &agent_space_id, &job_id, JOB_STATUS_COMPLETED, case).await;

        // The record changed when the outcome fell DUE, not when some later read happened
        // to report it, so the settled record's own instants say so.
        let created = date_time(&settled, "createdAt", case);
        let updated = date_time(&settled, "updatedAt", case);
        assert!(
            updated.as_secs_f64() > created.as_secs_f64(),
            "case {case:?}: expected the settled job's updatedAt to be after its \
             createdAt, got {settled}"
        );

        // And the settled record is the one every later read reports: reading a terminal
        // job neither moves it on nor touches it again.
        let again = read_job(&router, &agent_space_id, &job_id, case).await;
        assert_eq!(
            again, settled,
            "case {case:?}: expected a terminal job to read back unchanged, got {again}"
        );
    }
}

/// RULE: the terminal status is materialised at the instant it fell DUE — the first read
/// after that instant reports it, whichever read that is, and it is stamped with the due
/// instant rather than with the instant of the read.
///
/// The due instant is what the rule is about, so the rows move the stored one rather than
/// waiting for the clock: a job whose settle fell due that long ago is exactly what a
/// backdated record is.
#[tokio::test]
async fn the_terminal_status_is_due_at_the_stored_instant() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    let agent_space_id = create_agent_space(&router, "code-review-job-due", "seed").await;
    let code_review_id = create_code_review(
        &router,
        &code_review_request(&agent_space_id, "due review"),
        "seed",
    )
    .await;

    // The rows differ along how far the stored due instant is from now: one settle span
    // ahead of it, exactly at it, and well behind it. A negative offset is an instant that
    // has already passed.
    let rows: [(&str, i64, bool); 3] = [
        (
            "one settle span before it falls due",
            JOB_SETTLE_AFTER.as_secs() as i64,
            false,
        ),
        ("at the instant it falls due", 0, true),
        (
            "well after it fell due",
            -10 * JOB_SETTLE_AFTER.as_secs() as i64,
            true,
        ),
    ];

    for (case, offset_seconds, settled) in rows {
        let job_id = started_job_id(&router, &agent_space_id, &code_review_id, case).await;
        let offset = Duration::from_secs(offset_seconds.unsigned_abs());
        let due = if offset_seconds < 0 {
            SystemTime::now() - offset
        } else {
            SystemTime::now() + offset
        };
        {
            let state = service_state(&*engine).expect("the service store is reachable");
            let mut state = state.lock();
            let job = state
                .code_review_jobs
                .get_mut(&job_id)
                .unwrap_or_else(|| panic!("case {case:?}: the job is in the store"));
            job.settles_at = Some(due);
        }

        let job = read_job(&router, &agent_space_id, &job_id, case).await;
        let expected = if settled {
            JOB_STATUS_COMPLETED
        } else {
            JOB_STATUS_IN_PROGRESS
        };
        assert_eq!(
            member(&job, "status").as_deref(),
            Some(expected),
            "case {case:?}: expected the read to report {expected}, got {job}"
        );
        if settled {
            assert_eq!(
                member(&job, "updatedAt"),
                DateTime::from(due).fmt(Format::DateTime).ok(),
                "case {case:?}: expected the settled job to be stamped with the instant \
                 the outcome fell due, got {job}"
            );
        }
    }
}

/// One row of the batch-read case: the case name, the agent space the read names, the
/// ids it asks for, the ids that must come back as jobs, and the ids that must come back
/// in `notFound`.
type ReadRow<'a> = (&'a str, &'a str, Vec<String>, Vec<String>, Vec<String>);

/// RULE: a job is reachable only through the agent space whose code review it runs, every
/// requested id is answered exactly once in the order it was asked for, and an id the
/// store does not hold is reported in `notFound` rather than as a failure.
#[tokio::test]
async fn a_read_answers_each_requested_id_once() {
    let router = emulator();
    let here = create_agent_space(&router, "code-review-jobs-here", "seed").await;
    let elsewhere = create_agent_space(&router, "code-review-jobs-elsewhere", "seed").await;
    let code_review_id = create_code_review(
        &router,
        &code_review_request(&here, "read-back review"),
        "seed",
    )
    .await;
    let first = started_job_id(&router, &here, &code_review_id, "seed").await;
    let second = started_job_id(&router, &here, &code_review_id, "seed").await;
    let unknown = format!("{CODE_REVIEW_JOB_ID_PREFIX}00000000-0000-4000-8000-000000000000");

    // The rows differ along how many ids are asked for, how many resolve, how often each is
    // repeated and which agent space the read names.
    let rows: Vec<ReadRow> = vec![
        (
            "no id at all",
            here.as_str(),
            vec![],
            vec![],
            vec![],
        ),
        (
            "one stored id",
            here.as_str(),
            vec![first.clone()],
            vec![first.clone()],
            vec![],
        ),
        (
            "both stored ids, second first",
            here.as_str(),
            vec![second.clone(), first.clone()],
            vec![second.clone(), first.clone()],
            vec![],
        ),
        (
            "a stored id repeated three times",
            here.as_str(),
            vec![first.clone(), first.clone(), first.clone()],
            vec![first.clone()],
            vec![],
        ),
        (
            "a stored id beside one nothing started",
            here.as_str(),
            vec![first.clone(), unknown.clone()],
            vec![first.clone()],
            vec![unknown.clone()],
        ),
        (
            "an unknown id repeated",
            here.as_str(),
            vec![unknown.clone(), unknown.clone()],
            vec![],
            vec![unknown.clone()],
        ),
        (
            "both stored ids read through another agent space",
            elsewhere.as_str(),
            vec![first.clone(), second.clone()],
            vec![],
            vec![first.clone(), second.clone()],
        ),
    ];

    for (case, agent_space_id, asked, found, missing) in rows {
        let payload = batch_get(&router, agent_space_id, &asked, case).await;
        let answered: Vec<String> = array(&payload, "codeReviewJobs", case)
            .iter()
            .map(|job| {
                member(job, "codeReviewJobId")
                    .unwrap_or_else(|| panic!("case {case:?}: a job carries no id: {job}"))
            })
            .collect();
        assert_eq!(
            answered, found,
            "case {case:?}: expected the jobs {found:?} in that order, got {answered:?}"
        );
        assert_eq!(
            strings(&payload, "notFound", case),
            missing,
            "case {case:?}: expected {missing:?} reported not found, got {payload}"
        );
    }
}

/// RULE: a start the service cannot accept is refused with the service's own error and
/// stores NOTHING — no job is minted and the jobs already stored are left as they were.
#[tokio::test]
async fn a_refused_start_stores_nothing() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    let here = create_agent_space(&router, "refusals-here", "seed").await;
    let elsewhere = create_agent_space(&router, "refusals-elsewhere", "seed").await;
    let code_review_id =
        create_code_review(&router, &code_review_request(&here, "refusals"), "seed").await;
    let running = started_job_id(&router, &here, &code_review_id, "seed").await;
    let unknown_review = format!("{CODE_REVIEW_ID_PREFIX}00000000-0000-4000-8000-000000000000");

    // The rows differ along which id resolves to nothing, which member is at fault and how.
    let rows: Vec<(&str, Value, u16, &str)> = vec![
        (
            "a code review nothing created",
            json!({"agentSpaceId": here, "codeReviewId": unknown_review}),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a code review of another agent space",
            json!({"agentSpaceId": elsewhere, "codeReviewId": code_review_id}),
            404,
            "ResourceNotFoundException",
        ),
        (
            "an agent space nothing created",
            json!({
                "agentSpaceId": "as-00000000-0000-4000-8000-000000000000",
                "codeReviewId": code_review_id,
            }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a start that names no code review at all",
            json!({"agentSpaceId": here}),
            400,
            "ValidationException",
        ),
        (
            "a start whose code review id is empty",
            json!({"agentSpaceId": here, "codeReviewId": ""}),
            400,
            "ValidationException",
        ),
        (
            "a start that names no agent space",
            json!({"codeReviewId": code_review_id}),
            400,
            "ValidationException",
        ),
        (
            "a start whose agent space id is empty",
            json!({"agentSpaceId": "", "codeReviewId": code_review_id}),
            400,
            "ValidationException",
        ),
        (
            "a differential scan whose diff source is empty",
            json!({
                "agentSpaceId": here,
                "codeReviewId": code_review_id,
                "diffSource": {"s3Uri": ""},
            }),
            400,
            "ValidationException",
        ),
        (
            "a differential scan whose diff source is only whitespace",
            json!({
                "agentSpaceId": here,
                "codeReviewId": code_review_id,
                "diffSource": {"s3Uri": "   "},
            }),
            400,
            "ValidationException",
        ),
    ];

    let before = read_job(&router, &here, &running, "before the refusals").await;
    for (case, request, status, code) in rows {
        let answer = call(&router, "StartCodeReviewJob", &request).await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected {status} from StartCodeReviewJob, got {} ({}) with {}",
            answer.status, answer.error_code, answer.body
        );
        assert_eq!(
            answer.error_code, code,
            "case {case:?}: expected {code}, got {} with {}",
            answer.error_code, answer.body
        );
        assert!(
            member(&answer.body, "message").is_some_and(|message| !message.trim().is_empty()),
            "case {case:?}: expected the refusal to say what was wrong, got {}",
            answer.body
        );
        // Nothing was minted and nothing already stored moved.
        let stored = {
            let state = service_state(&*engine).expect("the service store is reachable");
            let state = state.lock();
            state.code_review_jobs.len()
        };
        assert_eq!(
            stored, 1,
            "case {case:?}: expected a refused start to mint no job, the store holds \
             {stored}"
        );
        assert_eq!(
            read_job(&router, &here, &running, case).await,
            before,
            "case {case:?}: expected a refused start to leave the stored job as it was"
        );
    }
}

/// RULE: one code review holds a BOUNDED number of jobs — past the quota a start is
/// refused with the service's own error and the store stops growing.
#[tokio::test]
async fn a_start_past_the_job_quota_is_refused() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    let agent_space_id = create_agent_space(&router, "code-review-job-quota", "seed").await;
    let code_review_id = create_code_review(
        &router,
        &bare_code_review_request(&agent_space_id, "quota review"),
        "seed",
    )
    .await;
    // A second review of the same space, so the bound is shown to be per code review
    // rather than per account.
    let other_review_id = create_code_review(
        &router,
        &bare_code_review_request(&agent_space_id, "other quota review"),
        "seed",
    )
    .await;

    for index in 0..MAX_CODE_REVIEW_JOBS_PER_CODE_REVIEW {
        let case = format!("job {index} of the quota");
        started_job_id(&router, &agent_space_id, &code_review_id, &case).await;
    }

    let case = "one job past the quota";
    let answer = call(
        &router,
        "StartCodeReviewJob",
        &json!({"agentSpaceId": agent_space_id, "codeReviewId": code_review_id}),
    )
    .await;
    assert_eq!(
        answer.status, 402,
        "case {case:?}: expected 402 past the job quota, got {} ({}) with {}",
        answer.status, answer.error_code, answer.body
    );
    assert_eq!(
        answer.error_code, "ServiceQuotaExceededException",
        "case {case:?}: expected ServiceQuotaExceededException, got {} with {}",
        answer.error_code, answer.body
    );
    assert!(
        member(&answer.body, "message").is_some_and(|message| {
            message.contains(&MAX_CODE_REVIEW_JOBS_PER_CODE_REVIEW.to_string())
        }),
        "case {case:?}: expected the refusal to name the quota, got {}",
        answer.body
    );

    let stored = {
        let state = service_state(&*engine).expect("the service store is reachable");
        let state = state.lock();
        state.code_review_jobs.len()
    };
    assert_eq!(
        stored, MAX_CODE_REVIEW_JOBS_PER_CODE_REVIEW,
        "case {case:?}: expected the refused start to mint no job"
    );

    // The quota is the code review's own: another review of the same space still starts.
    started_job_id(
        &router,
        &agent_space_id,
        &other_review_id,
        "a job of another code review",
    )
    .await;
}
