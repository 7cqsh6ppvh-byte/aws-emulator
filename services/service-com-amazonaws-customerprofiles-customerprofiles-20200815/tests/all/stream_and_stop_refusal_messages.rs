// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the sentences the SEGMENT-STREAM surface and `StopUploadJob` word
//! their refusals with. The status and the exception class are not the whole answer: the
//! `Message` is what a client reads to tell one refusal of an operation from another, so
//! each one is the service's own fixed text with only the parts the service interpolates
//! varying.
//!
//! The rules under test:
//!
//! 1. Every operation addressing a domain's segment membership event stream
//!    (`AssociateStreamForSegments`, `GetStreamForSegments`,
//!    `DisassociateStreamForSegments`, all bound to
//!    `/domains/{DomainName}/segment-streams`) reports a `DomainName` that names no stored
//!    domain as `ResourceNotFoundException` (404) with the "with name" sentence, whose ONLY
//!    variable part is the `DomainName` the request's URI label carried.
//! 2. `StopUploadJob` refuses a job whose processing is not under way with
//!    `BadRequestException` (400) and ONE fixed sentence that interpolates nothing at all —
//!    neither the job the request named nor the `UploadJobStatus` that job is actually in —
//!    so the same prose answers from every non-processing state.
//! 3. `StopUploadJob` reports a `JobId` the addressed domain does not hold as
//!    `ResourceNotFoundException` (404) naming the resource kind as the API spells it, whose
//!    ONLY variable part is the `JobId` the request's URI label carried: the `DomainName`
//!    the request also carried is not part of that sentence. A `DomainName` that names no
//!    domain is the absence of the DOMAIN, in the sentence the stop path words that with.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test
//! harness, in `tests/all/domain_profile_lifecycle.rs`; the upload-job helpers are shared
//! with `tests/all/upload_job_processing.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};
use crate::upload_job_processing::{create_job, field, reported, settled_job, start_job, upload_file};

/// The `UploadJobStatus` values a job that is not processing reports, named here only to
/// show that NO such literal reaches the refusal's message
/// (`smithy_query(query="shape", shape="UploadJobStatus")` lists CREATED, IN_PROGRESS,
/// PARTIALLY_SUCCEEDED, SUCCEEDED, FAILED, STOPPED).
const NON_PROCESSING_STATUSES: [&str; 5] = [
    "CREATED",
    "STOPPED",
    "SUCCEEDED",
    "PARTIALLY_SUCCEEDED",
    "FAILED",
];

/// The one `UploadJobStatus` a stop can be served from: "IN_PROGRESS: The upload job is
/// currently processing".
const IN_PROGRESS: &str = "IN_PROGRESS";

/// `AssociateStreamForSegments`: `POST /domains/{DomainName}/segment-streams`.
async fn associate(emulator: &Emulator, domain: &str) -> (u16, Value) {
    emulator
        .post(
            &format!("/domains/{domain}/segment-streams"),
            json!({
                "DestinationArn": "arn:aws:kinesis:us-east-1:000000000000:stream/segment-events",
                "DestinationRoleArn": "arn:aws:iam::000000000000:role/CustomerProfilesSegments",
            }),
        )
        .await
}

/// `GetStreamForSegments`: `GET /domains/{DomainName}/segment-streams`.
async fn get_stream(emulator: &Emulator, domain: &str) -> (u16, Value) {
    emulator
        .send("GET", &format!("/domains/{domain}/segment-streams"), None)
        .await
}

/// `DisassociateStreamForSegments`: `DELETE /domains/{DomainName}/segment-streams`.
async fn disassociate(emulator: &Emulator, domain: &str) -> (u16, Value) {
    emulator
        .send("DELETE", &format!("/domains/{domain}/segment-streams"), None)
        .await
}

/// `StopUploadJob`: `PUT /domains/{DomainName}/upload-jobs/{JobId}/stop`.
async fn stop_job(emulator: &Emulator, domain: &str, job_id: &str) -> (u16, Value) {
    emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/upload-jobs/{job_id}/stop"),
            None,
        )
        .await
}

/// The body one upload job is created from: one mapped column, de-duped by it.
fn job_body(display_name: &str) -> Value {
    json!({
        "DisplayName": display_name,
        "Fields": { "email": field("email", "EMAIL_ADDRESS", "_profile.EmailAddress") },
        "UniqueKey": "email",
    })
}

/// RULE: every operation of the segment-stream surface reports a domain it does not hold as
/// 404 `ResourceNotFoundException` with the "with name" sentence, interpolating only the
/// `DomainName` the request carried.
///
/// The rows differ along what the rule generalises over: the shape of the name the request
/// carries — its length at both modelled bounds (`DomainName` is @length(min 1, max 64),
/// @pattern ^[a-zA-Z0-9_-]+$), the characters the pattern admits, and a name that differs
/// from a STORED one only in case, which names no domain either.
#[tokio::test]
async fn the_segment_stream_surface_words_an_absent_domain_as_the_service_does() {
    let emulator = Emulator::new();
    emulator.create_domain("streammsgdom", 90).await;

    let longest = "d".repeat(64);
    let rows: Vec<(&str, &str)> = vec![
        ("a domain that was never created", "nosuchstreamdom"),
        ("a name of the minimum modelled length", "a"),
        ("a name of the maximum modelled length", &longest),
        ("a hyphenated and underscored name", "no-such_stream-dom_2"),
        ("a name that is all digits", "909090"),
        ("a stored name differing only in case", "STREAMMSGDOM"),
    ];

    for (case, domain) in rows {
        // The sentence is the service's, with the request's own label in it and nothing
        // else: no resource kind other than the domain, no account, no Region.
        let expected = format!("Domain with name {domain} could not be found");
        for (operation, (status, refused)) in [
            ("AssociateStreamForSegments", associate(&emulator, domain).await),
            ("GetStreamForSegments", get_stream(&emulator, domain).await),
            (
                "DisassociateStreamForSegments",
                disassociate(&emulator, domain).await,
            ),
        ] {
            assert_eq!(
                (status, error_code(&refused), error_message(&refused)),
                (404, "ResourceNotFoundException", expected.as_str()),
                "case {case:?}: expected {operation} 404 ResourceNotFoundException \
                 {expected:?}, got {status} {refused:?}"
            );
        }
    }

    // The domain that IS stored is not refused for being absent: it holds no association,
    // which is the other 404 of this surface and a different sentence.
    let (status, read) = get_stream(&emulator, "streammsgdom").await;
    let expected = "No segment event stream found for domain streammsgdom";
    assert_eq!(
        (status, error_message(&read)),
        (404, expected),
        "case \"the stored domain\": expected 404 {expected:?}, got {status} {read:?}"
    );
}

/// RULE: `StopUploadJob` refuses a job that is not processing with one fixed sentence,
/// identical from every non-processing state and interpolating nothing from the request or
/// from state.
///
/// The rows differ along what the rule generalises over: the state the refused job is in —
/// never started, settled by the clock, and already stopped — and the job id and domain the
/// request carries, neither of which may reach the message.
#[tokio::test]
async fn a_stop_of_a_job_that_is_not_processing_is_refused_in_fixed_words() {
    let emulator = Emulator::new();
    emulator.create_domain("stopmsgdom", 30).await;

    // Never started: the job nothing has processed.
    let created = create_job(&emulator, "stopmsgdom", job_body("created.csv")).await;

    // Settled: started, and looked at until its processing has fallen due.
    let settled = create_job(&emulator, "stopmsgdom", job_body("settled.csv")).await;
    upload_file(&emulator, "stopmsgdom", &settled, "email\nada@example.com\n").await;
    let (status, started) = start_job(&emulator, "stopmsgdom", &settled).await;
    assert_eq!(
        status, 200,
        "case \"settled\": expected StartUploadJob 200, got {status} {started:?}"
    );
    let report = settled_job(&emulator, "stopmsgdom", &settled).await;
    assert_ne!(
        reported(&report).0, IN_PROGRESS,
        "case \"settled\": expected a settled job to report a non-processing status, got \
         {report:?}"
    );

    // Already stopped: the one stop that succeeds leaves nothing to stop.
    let stopped = create_job(&emulator, "stopmsgdom", job_body("stopped.csv")).await;
    upload_file(&emulator, "stopmsgdom", &stopped, "email\ngrace@example.com\n").await;
    let (status, started) = start_job(&emulator, "stopmsgdom", &stopped).await;
    assert_eq!(
        status, 200,
        "case \"already stopped\": expected StartUploadJob 200, got {status} {started:?}"
    );
    let (status, answer) = stop_job(&emulator, "stopmsgdom", &stopped).await;
    assert_eq!(
        status, 200,
        "case \"already stopped\": expected the first stop to be served, got {status} \
         {answer:?}"
    );

    let expected = "Job is not in progress and cannot be stopped";
    for (case, job_id) in [
        ("a job nothing has started", &created),
        ("a job whose processing has fallen due", &settled),
        ("a job a call already stopped", &stopped),
    ] {
        let (status, refused) = stop_job(&emulator, "stopmsgdom", job_id).await;
        assert_eq!(
            (status, error_code(&refused), error_message(&refused)),
            (400, "BadRequestException", expected),
            "case {case:?}: expected 400 BadRequestException {expected:?}, got {status} \
             {refused:?}"
        );
        // Nothing of the request or of the job's state is interpolated: not the job, not
        // the domain, and not the status the job reports.
        let message = error_message(&refused).to_string();
        assert!(
            !message.contains(job_id.as_str()) && !message.contains("stopmsgdom"),
            "case {case:?}: the sentence interpolates neither the job nor the domain, got \
             {message:?}"
        );
        for status_literal in NON_PROCESSING_STATUSES {
            assert!(
                !message.contains(status_literal),
                "case {case:?}: the sentence names no UploadJobStatus literal, got \
                 {status_literal:?} in {message:?}"
            );
        }
    }
}

/// RULE: `StopUploadJob` reports a `JobId` the addressed domain does not hold with the
/// service's own not-found sentence, interpolating the `JobId` alone — the `DomainName` the
/// request carried is not part of it — while a domain that is not stored is the absence of
/// the DOMAIN, in that surface's own sentence.
///
/// The rows differ along what the rule generalises over: the shape of the id the request
/// carries, at both modelled bounds of `JobId` (@length(min 1, max 64), @pattern
/// ^[a-zA-Z0-9_-]+$) and over the characters that pattern admits, and whether it is the job
/// or the domain that is missing.
#[tokio::test]
async fn a_stop_of_an_unknown_job_names_only_the_job_id() {
    let emulator = Emulator::new();
    emulator.create_domain("stopabsentdom", 30).await;

    let longest_job = "j".repeat(64);
    let longest_domain = "x".repeat(64);

    // (case, DomainName, JobId, the Message the service answers with)
    let rows: Vec<(&str, &str, &str, String)> = vec![
        (
            "a job the stored domain does not hold",
            "stopabsentdom",
            "no-such-job",
            "Upload Job with Id no-such-job not found".to_string(),
        ),
        (
            "a job id of the minimum modelled length",
            "stopabsentdom",
            "j",
            "Upload Job with Id j not found".to_string(),
        ),
        (
            "a job id of the maximum modelled length",
            "stopabsentdom",
            &longest_job,
            format!("Upload Job with Id {longest_job} not found"),
        ),
        (
            "an underscored, all-digit job id",
            "stopabsentdom",
            "19_84",
            "Upload Job with Id 19_84 not found".to_string(),
        ),
        (
            "a domain that is not stored",
            "nosuchstopdom",
            "any-job",
            "Domain with name nosuchstopdom not found".to_string(),
        ),
        (
            "a domain name of the maximum modelled length",
            &longest_domain,
            "any-job",
            format!("Domain with name {longest_domain} not found"),
        ),
    ];

    for (case, domain, job_id, expected) in rows {
        let (status, refused) = stop_job(&emulator, domain, job_id).await;
        assert_eq!(
            (status, error_code(&refused), error_message(&refused)),
            (404, "ResourceNotFoundException", expected.as_str()),
            "case {case:?}: expected 404 ResourceNotFoundException {expected:?}, got \
             {status} {refused:?}"
        );
    }

    // A missing JOB is reported without the domain the request addressed, which is what
    // tells it apart from a missing DOMAIN.
    let (_, refused) = stop_job(&emulator, "stopabsentdom", "no-such-job").await;
    assert!(
        !error_message(&refused).contains("stopabsentdom"),
        "case \"a missing job\": the sentence names no domain, got {refused:?}"
    );
}
