// SPDX-License-Identifier: CC0-1.0

//! What the EMR Serverless attempts listing of a job run reports, and how it refuses an
//! identifier it cannot address, end to end over HTTP.
//!
//! Every case goes through the real router (restJson1, SigV4 signing name
//! `emr-serverless`), so each one exercises routing, deserialization, the handler, the
//! persisted record and serialization — the same path an SDK client takes.
//!
//! Two rules are under test, each asserted over a TABLE rather than over one request:
//!
//! 1. Every attempt summary this service reports carries the extended-support flag as a
//!    BOOLEAN — never an absent member a client cannot tell "off" from "not reported" —
//!    and it is the same flag the job run's own read reports, because an attempt runs
//!    under the extended support its run does. The rows differ along what the run was
//!    submitted with and along the page shape the listing is asked for, since the rule
//!    generalises over both.
//! 2. A `jobRunId` that is not of the form this service's ids take addresses no job run of
//!    any application, so the attempts listing refuses it as CLIENT INPUT — HTTP 400 on
//!    the modelled `ValidationException`, whose message is the fixed lead `Invalid ID: `
//!    followed by the identifier exactly as the request's URI label carried it — before
//!    anything is resolved. An id OF that form naming no run of an existing application
//!    stays the job run's own not-found refusal (HTTP 404), and the application's stays
//!    reserved for an `applicationId` naming no application. The rows differ along the
//!    identifier's width — including both sides of the one width this service's ids have
//!    and the modelled `@length` bounds 1 and 64 — and along its characters.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_lifecycle::{
    call, create_application, emulator, get_application, get_job_run, minimal_create,
    start_application, start_job_run, Answer, EXECUTION_ROLE,
};

/// How long a row waits for a status it polls for before it gives up. Generous: the
/// statuses waited for here are owed within one clock-owed transition span, so this budget
/// is only ever spent on a host that has stopped making progress.
const BUDGET: Duration = Duration::from_secs(60);

/// How often a row looks again while it waits for a status.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The width every id this service issues has, written out here rather than read from the
/// crate, so a wrong width in `src/` cannot make this suite pass. Source: the ids
/// `CreateApplication` and `StartJobRun` answer with, which rule 2's rows assert against.
const ID_WIDTH: usize = 16;

/// What a `ResourceNotFoundException` says when the job-run id names no run of an existing
/// application. Source: the recorded refusal of a job-run read.
const JOB_RUN_NOT_FOUND: &str = "Job Run with given ID doesn't exist";

/// The same, for an application id that names no application.
const APPLICATION_NOT_FOUND: &str = "Application does not exist";

/// The fixed lead of the refusal of an identifier that is not of this service's id form,
/// followed by the identifier the request carried.
const INVALID_ID_LEAD: &str = "Invalid ID: ";

/// `ListJobRunAttempts`: GET /applications/{applicationId}/jobruns/{jobRunId}/attempts.
async fn list_job_run_attempts(
    router: &MultiServiceRouter,
    application_id: &str,
    job_run_id: &str,
    query: &str,
) -> Answer {
    call(
        router,
        "GET",
        &format!("/applications/{application_id}/jobruns/{job_run_id}/attempts{query}"),
        None,
    )
    .await
}

/// Poll `GetApplication` until the application reports `want`.
///
/// The wait is on the CONDITION, not on a span: it looks again every [`POLL_INTERVAL`]
/// until the status is there or the generous [`BUDGET`] passes.
async fn poll_until_state(
    router: &MultiServiceRouter,
    case: &str,
    application_id: &str,
    want: &str,
) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let answer = get_application(router, application_id).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: GetApplication expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let state = answer
            .at("/application/state")
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state == want {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the application must reach {want:?}, last saw {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create one application and bring it to `STARTED`, answering its id.
async fn started_application(router: &MultiServiceRouter, case: &str, token: &str) -> String {
    let created = create_application(router, minimal_create(token)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateApplication expected 200, got {} with {:?}",
        created.status, created.body
    );
    let id = created
        .at("/applicationId")
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        id.len(),
        ID_WIDTH,
        "case {case:?}: an application id this service mints is {ID_WIDTH} characters, got {id:?}"
    );
    poll_until_state(router, case, &id, "CREATED").await;
    let started = start_application(router, &id).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: StartApplication expected 200, got {} with {:?}",
        started.status, started.body
    );
    poll_until_state(router, case, &id, "STARTED").await;
    id
}

/// Submit one job run on `application_id` and answer the id it was given.
async fn submitted_job_run(
    router: &MultiServiceRouter,
    case: &str,
    application_id: &str,
    request: Value,
) -> String {
    let submitted = start_job_run(router, application_id, request).await;
    assert_eq!(
        submitted.status, 200,
        "case {case:?}: StartJobRun expected 200, got {} with {:?}",
        submitted.status, submitted.body
    );
    let job_run_id = submitted
        .at("/jobRunId")
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        job_run_id.len(),
        ID_WIDTH,
        "case {case:?}: a job-run id this service mints is {ID_WIDTH} characters, got {job_run_id:?}"
    );
    job_run_id
}

/// A `StartJobRun` body carrying the required members plus whatever `extra` members a row
/// adds.
fn job_run_body(token: &str, extra: Value) -> Value {
    let mut body = json!({
        "clientToken": token,
        "executionRoleArn": EXECUTION_ROLE,
        "jobDriver": { "sparkSubmit": { "entryPoint": "s3://bucket/app.py" } },
    });
    if let (Some(target), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (name, value) in extra {
            target.insert(name.clone(), value.clone());
        }
    }
    body
}

/// The elements of the `jobRunAttempts` list an answer carries.
fn attempts(answer: &Answer) -> Vec<Value> {
    answer
        .body
        .get("jobRunAttempts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Rule 1: every attempt summary reports the extended-support flag as a boolean, and it is
/// the flag the run's own read reports.
#[tokio::test]
async fn every_attempt_summary_reports_the_extended_support_flag_as_a_boolean() {
    let router = emulator();
    let application_id = started_application(&router, "flag", "tok-attempt-flag").await;

    // One row per job run, differing along the members the submit carried — the rule is
    // about the attempt summary's shape, so nothing a run was submitted with may change
    // whether the flag is reported.
    let submits: [(&str, Value); 4] = [
        ("a run submitted with only the required members", json!({})),
        ("a named run", json!({ "name": "attempt-flag-named" })),
        (
            "a run with a retry policy",
            json!({ "retryPolicy": { "maxAttempts": 3 } }),
        ),
        (
            "a tagged batch run",
            json!({ "mode": "BATCH", "tags": { "team": "data" } }),
        ),
    ];

    for (index, (case, extra)) in submits.into_iter().enumerate() {
        let job_run_id = submitted_job_run(
            &router,
            case,
            &application_id,
            job_run_body(&format!("tok-attempt-flag-{index}"), extra),
        )
        .await;

        // What the run's own read reports the flag as: an attempt runs under the extended
        // support of its run, so the two answers must agree.
        let read = get_job_run(&router, &application_id, &job_run_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetJobRun expected 200, got {} with {:?}",
            read.status, read.body
        );
        let on_the_run = read.at("/jobRun/extendedSupportEnabled");
        assert!(
            on_the_run.is_boolean(),
            "case {case:?}: the job run reports the flag as a boolean, got {on_the_run:?}"
        );

        // Both page shapes of the same listing: the default page, and a page asked for one
        // element at a time.
        for query in ["", "?maxResults=1"] {
            let listed = list_job_run_attempts(&router, &application_id, &job_run_id, query).await;
            assert_eq!(
                listed.status, 200,
                "case {case:?} {query:?}: ListJobRunAttempts expected 200, got {} with {:?}",
                listed.status, listed.body
            );
            let listed_attempts = attempts(&listed);
            assert!(
                !listed_attempts.is_empty(),
                "case {case:?} {query:?}: the run has made an attempt, got {:?}",
                listed.body
            );
            for attempt in &listed_attempts {
                let flag = attempt
                    .get("extendedSupportEnabled")
                    .cloned()
                    .unwrap_or(Value::Null);
                assert!(
                    flag.is_boolean(),
                    "case {case:?} {query:?}: every attempt summary reports the flag as a \
                     boolean, got {flag:?} in {attempt:?}"
                );
                assert_eq!(
                    flag, on_the_run,
                    "case {case:?} {query:?}: the attempt reports the flag its run does \
                     ({on_the_run:?}), got {flag:?}"
                );
            }
        }
    }
}

/// Rule 2: an identifier that is not of this service's id form is refused as client input
/// with the id echoed; one of that form that resolves to nothing is the not-found refusal
/// of the resource it addressed.
#[tokio::test]
async fn an_attempts_listing_refuses_an_identifier_that_is_not_an_id_of_this_service() {
    let router = emulator();
    let application_id = started_application(&router, "refusal", "tok-attempt-refusal").await;
    let job_run_id = submitted_job_run(
        &router,
        "the run under test",
        &application_id,
        job_run_body("tok-attempt-refusal-run", json!({})),
    )
    .await;

    // The id the run was given is served, so the rows below are about the identifiers that
    // are not it rather than about the operation being unavailable.
    let served = list_job_run_attempts(&router, &application_id, &job_run_id, "").await;
    assert_eq!(
        served.status, 200,
        "the run's own id expected 200, got {} with {:?}",
        served.status, served.body
    );
    assert_eq!(
        attempts(&served).len(),
        1,
        "a run nothing retried has made one attempt, got {:?}",
        served.body
    );

    // Identifiers inside the modelled `@length 1..64` and `^[0-9a-z]+$` that are of no
    // width this service's ids have — both sides of that width, both modelled length
    // bounds, letters, digits and both — so none of them is an id this service could have
    // issued.
    let malformed: Vec<String> = vec![
        "9".to_string(),
        "doesnotexist".to_string(),
        "f".repeat(ID_WIDTH - 1),
        "f".repeat(ID_WIDTH + 1),
        "00fakejobrun0000000000000000000".to_string(),
        "z".repeat(64),
    ];
    for id in &malformed {
        assert!(
            id.len() != ID_WIDTH && (1..=64).contains(&id.len()),
            "case {id:?}: a row must carry a modelled value of another width than {ID_WIDTH}"
        );
        let answer = list_job_run_attempts(&router, &application_id, id, "").await;
        assert_eq!(
            answer.status, 400,
            "case {id:?}: expected 400, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {id:?}: expected ValidationException, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.resolved_error_shape(),
            Some("ValidationException"),
            "case {id:?}: expected the ValidationException identity, got {:?}",
            answer.error_type
        );
        assert_eq!(
            answer.at("/message"),
            json!(format!("{INVALID_ID_LEAD}{id}")),
            "case {id:?}: the refusal states the lead and the id as supplied, got {:?}",
            answer.body
        );

        // The id's form is read BEFORE anything is resolved, so an application that does
        // not exist either does not change the answer.
        let unknown_application =
            list_job_run_attempts(&router, "0000000000000099", id, "").await;
        assert_eq!(
            unknown_application.status, 400,
            "case {id:?} on an unknown application: expected 400, got {} with {:?}",
            unknown_application.status, unknown_application.body
        );
        assert_eq!(
            unknown_application.at("/message"),
            json!(format!("{INVALID_ID_LEAD}{id}")),
            "case {id:?} on an unknown application: the id's form is refused first, got {:?}",
            unknown_application.body
        );
    }

    // Identifiers that ARE of this service's id form and name no run of this application:
    // the job run's own not-found refusal, which states the resource class and echoes no
    // id. The rows differ along their characters.
    let unowned = ["0000000000000099", "ffffffffffffffff", "abcdefghij123456"];
    for id in unowned {
        assert_eq!(
            id.len(),
            ID_WIDTH,
            "case {id:?}: a row here must carry an id of this service's own width"
        );
        assert_ne!(
            id, job_run_id,
            "case {id:?}: a row here must name no run of this application"
        );
        let answer = list_job_run_attempts(&router, &application_id, id, "").await;
        assert_eq!(
            answer.status, 404,
            "case {id:?}: expected 404, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.resolved_error_shape(),
            Some("ResourceNotFoundException"),
            "case {id:?}: expected the ResourceNotFoundException identity, got {:?}",
            answer.error_type
        );
        assert_eq!(
            answer.at("/message"),
            json!(JOB_RUN_NOT_FOUND),
            "case {id:?}: the refusal states the job-run class, got {:?}",
            answer.body
        );
        assert!(
            !answer.body.to_string().contains(id),
            "case {id:?}: the job-run not-found refusal echoes no id, got {:?}",
            answer.body
        );

        // The application's own not-found refusal stays reserved for an application id
        // that names no application, with a job-run id of this service's form.
        let unknown_application = list_job_run_attempts(&router, id, &job_run_id, "").await;
        assert_eq!(
            unknown_application.status, 404,
            "case {id:?} as the application: expected 404, got {} with {:?}",
            unknown_application.status, unknown_application.body
        );
        assert_eq!(
            unknown_application.at("/message"),
            json!(APPLICATION_NOT_FOUND),
            "case {id:?} as the application: the refusal states the application class, got {:?}",
            unknown_application.body
        );
    }
}
