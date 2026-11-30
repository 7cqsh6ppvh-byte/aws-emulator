// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for how the upload-job operations report a `JobId` the domain they were
//! addressed under does not hold.
//!
//! The rule under test: every operation addressing one upload job
//! (`/domains/{DomainName}/upload-jobs/{JobId}` and the paths under it) answers a job that
//! domain does not hold with `ResourceNotFoundException` (404) and one fixed sentence whose
//! only variable part is the `JobId` the request's URI label carried — the domain the job
//! was looked for in is not part of it, even though the request carries that name. A job is
//! held by the DOMAIN it was created under, so a job id minted in another domain is a job
//! this one does not hold.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test harness,
//! in `tests/all/domain_profile_lifecycle.rs`; the upload-job helpers are shared with
//! `tests/all/upload_job_processing.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};
use crate::upload_job_processing::{create_job, field, upload_file};

/// The job metadata every job below is created with.
fn job_body(display_name: &str) -> Value {
    json!({
        "DisplayName": display_name,
        "Fields": { "email": field("email", "EMAIL_ADDRESS", "_profile.EmailAddress") },
        "UniqueKey": "email",
    })
}

/// A job id a domain does not hold is reported in one sentence naming only that id, by every
/// operation that addresses one job — over a table spanning a job created in ANOTHER domain
/// and ids no create ever minted, of the form the `JobId` label is modelled with.
#[tokio::test]
async fn an_upload_job_the_domain_does_not_hold_is_reported_by_its_id_alone() {
    let emulator = Emulator::new();
    emulator.create_domain("jobownerdom", 30).await;
    emulator.create_domain("jobotherdom", 30).await;

    // A job that EXISTS, in a domain that is not the one the calls below address, with its
    // file uploaded so nothing but its ownership can refuse a start of it.
    let elsewhere = create_job(&emulator, "jobownerdom", job_body("owned.csv")).await;
    upload_file(
        &emulator,
        "jobownerdom",
        &elsewhere,
        "email\nada@example.test\n",
    )
    .await;

    // (case, the JobId the request carries). The upload-job `JobId` is modelled
    // `^[a-f0-9]{32}$`, so every row is an id of that form.
    let ids: Vec<(&str, String)> = vec![
        ("a job created in another domain", elsewhere.clone()),
        ("an id no create minted", "0".repeat(32)),
        ("an id of hexadecimal letters only", "abcdef".repeat(5) + "ab"),
    ];

    for (case, job_id) in ids {
        let expected = format!("Upload Job with Id {job_id} not found");

        // (the operation, its method, its path under the job)
        let calls: Vec<(&str, &str, String)> = vec![
            (
                "StartUploadJob",
                "PUT",
                format!("/domains/jobotherdom/upload-jobs/{job_id}"),
            ),
            (
                "StopUploadJob",
                "PUT",
                format!("/domains/jobotherdom/upload-jobs/{job_id}/stop"),
            ),
            (
                "GetUploadJob",
                "GET",
                format!("/domains/jobotherdom/upload-jobs/{job_id}"),
            ),
            (
                "GetUploadJobPath",
                "GET",
                format!("/domains/jobotherdom/upload-jobs/{job_id}/path"),
            ),
        ];

        for (operation, method, path) in calls {
            let (status, body) = emulator.send(method, &path, None).await;
            assert_eq!(
                (status, error_code(&body), error_message(&body)),
                (404, "ResourceNotFoundException", expected.as_str()),
                "case {case:?} through {operation}: expected 404 ResourceNotFoundException \
                 {expected:?}, got {status} {body:?}"
            );
            assert!(
                !error_message(&body).contains("jobotherdom"),
                "case {case:?} through {operation}: the sentence must not name the domain, \
                 got {body:?}"
            );
        }
    }

    // The job is held by the domain it was created under, so the same calls are served
    // there: what the refusals above report is ownership, not an absent job.
    let (status, body) = emulator.get_upload_job("jobownerdom", &elsewhere).await;
    assert_eq!(
        status, 200,
        "expected the owning domain to serve its own job, got {status} {body:?}"
    );
    let (status, body) = emulator
        .send(
            "PUT",
            &format!("/domains/jobownerdom/upload-jobs/{elsewhere}"),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "expected the owning domain to start its own job, got {status} {body:?}"
    );
}
