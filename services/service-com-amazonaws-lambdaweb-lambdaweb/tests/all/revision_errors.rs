// SPDX-License-Identifier: CC0-1.0

//! The ERRORS a revision reports, driven over the same router the emulator boots with
//! Amazon S3 mounted beside this service on one engine.
//!
//! RULE: `errors` is "a list of errors encountered during revision creation", and the
//! member "is absent when the revision has no errors" — so a revision whose build FAILED
//! ("Failed – The revision build failed", `RevisionState`) reports the failure that settled
//! it as a `RevisionError`: the revision attribute the failure is about, the code the class
//! is classified under and the human-readable sentence, which are that shape's three
//! `@required` members and the sentence the revision's own `stateReason` carries. A
//! revision that has encountered none — one still building, and one that built — reports no
//! `errors` member at all, never an empty list (`RevisionErrors` is constrained to 1..50
//! entries).
//!
//! The tables below state that rule over a SET of inputs: the rows differ in WHAT the
//! deployment package is, so they span both failure classes a build establishes (bytes that
//! are no archive, and an object Amazon S3 will not hand over, under each code it refuses a
//! read with) beside the packages that build. The recorded case — an object whose body is
//! `b"not a zip archive"` — is one row of the class.

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_lambdaweb_lambdaweb::state::code_package::{
    CODE_OBJECT_ATTRIBUTE, CODE_OBJECT_REFUSED_CODE, NOT_A_ZIP_ARCHIVE_CODE,
    NOT_A_ZIP_ARCHIVE_REASON,
};

use super::revision_build_outcome::{archive, create_bucket, stage_object, BUCKET};
use super::web_function_lifecycle::{build_config, role_arn, Emulator, Reply};

/// The region every request here signs with.
const REGION: &str = "us-east-1";

/// A bucket this emulator's Amazon S3 holds no record of, so a build pointed at it is
/// refused the read. Satisfies the modelled `bucket` pattern
/// `^([a-z0-9][a-z0-9\.\-]{1,61}[a-z0-9])$`.
const ABSENT_BUCKET: &str = "lambda-web-absent-packages";

/// The sentence a build that was refused the object fails with, around the two parts
/// Amazon S3 itself worded.
fn refusal_reason(code: &str, message: &str) -> String {
    format!("Error occurred while GetObject. S3 Error Code: {code}. S3 Error Message: {message}")
}

/// One row: the case, where the revision's code object is, the bytes staged under its key
/// (`None` stages nothing at all) and the error the revision must report once its build has
/// settled (`None` for a build that settles with none).
struct Row {
    case: &'static str,
    bucket: &'static str,
    key: &'static str,
    staged: Option<Vec<u8>>,
    error: Option<Expected>,
}

/// The error a revision reports: the code it is classified under, and the sentence it is
/// worded with — which is also that revision's `stateReason`.
struct Expected {
    error_code: &'static str,
    error_message: String,
}

/// The rows every test below drives, spanning what the rule generalises over: whether the
/// build read a package at all, and — for one it did not — which answer about the object
/// established that.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an archive with one entry",
            bucket: BUCKET,
            key: "errors-one-entry.zip",
            staged: Some(archive(&[("index.mjs", b"export const handler = () => 1;")])),
            error: None,
        },
        Row {
            case: "an archive with several entries, one of them nested",
            bucket: BUCKET,
            key: "errors-several-entries.zip",
            staged: Some(archive(&[
                ("index.mjs", b"export const handler = () => 1;"),
                ("src/app.mjs", b"export const app = 1;"),
            ])),
            error: None,
        },
        Row {
            // The recorded case: an object whose body is plain text.
            case: "bytes that are no archive",
            bucket: BUCKET,
            key: "errors-not-a-zip.zip",
            staged: Some(b"not a zip archive".to_vec()),
            error: Some(Expected {
                error_code: NOT_A_ZIP_ARCHIVE_CODE,
                error_message: NOT_A_ZIP_ARCHIVE_REASON.to_string(),
            }),
        },
        Row {
            case: "an object with no bytes at all",
            bucket: BUCKET,
            key: "errors-empty.zip",
            staged: Some(Vec::new()),
            error: Some(Expected {
                error_code: NOT_A_ZIP_ARCHIVE_CODE,
                error_message: NOT_A_ZIP_ARCHIVE_REASON.to_string(),
            }),
        },
        Row {
            case: "an archive whose central directory was cut off",
            bucket: BUCKET,
            key: "errors-truncated.zip",
            staged: Some({
                let mut built = archive(&[("index.mjs", b"export const handler = () => 1;")]);
                built.truncate(built.len() / 2);
                built
            }),
            error: Some(Expected {
                error_code: NOT_A_ZIP_ARCHIVE_CODE,
                error_message: NOT_A_ZIP_ARCHIVE_REASON.to_string(),
            }),
        },
        Row {
            case: "a key the bucket holds nothing under",
            bucket: BUCKET,
            key: "errors-absent.zip",
            staged: None,
            error: Some(Expected {
                error_code: CODE_OBJECT_REFUSED_CODE,
                error_message: refusal_reason("NoSuchKey", "The specified key does not exist."),
            }),
        },
        Row {
            case: "a bucket the object store holds no record of",
            bucket: ABSENT_BUCKET,
            key: "errors-absent-bucket.zip",
            staged: None,
            error: Some(Expected {
                error_code: CODE_OBJECT_REFUSED_CODE,
                error_message: refusal_reason("NoSuchBucket", "The specified bucket does not exist"),
            }),
        },
    ]
}

/// Stage every row's object that has bytes, in the one bucket this suite creates.
async fn stage(emulator: &Emulator, rows: &[Row]) {
    create_bucket(emulator).await;
    for row in rows {
        if row.bucket != BUCKET {
            continue;
        }
        if let Some(bytes) = &row.staged {
            stage_object(emulator, row.key, bytes.clone()).await;
        }
    }
}

/// `PUT /web-functions` with an initial revision built from `bucket`/`key`.
async fn create_function(emulator: &Emulator, name: &str, bucket: &str, key: &str) -> Reply {
    emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({
                "functionName": name,
                "revisionConfig": {
                    "buildConfig": build_config("nodejs24.x", bucket, key, None),
                    "serviceConfig": { "executionRoleArn": role_arn(name) },
                },
            })),
        )
        .await
}

/// `POST /web-functions/{name}/revisions` built from `bucket`/`key`.
async fn create_revision(emulator: &Emulator, name: &str, bucket: &str, key: &str) -> Reply {
    emulator
        .send(
            "POST",
            &format!("/web-functions/{name}/revisions"),
            REGION,
            Some(json!({
                "buildConfig": build_config("nodejs24.x", bucket, key, None),
                "serviceConfig": { "executionRoleArn": role_arn(name) },
            })),
        )
        .await
}

/// `GET /web-functions/{name}/revisions/{revisionId}`, as the 200 body.
async fn get_revision(emulator: &Emulator, name: &str, revision_id: &str) -> Value {
    let read = emulator
        .send(
            "GET",
            &format!("/web-functions/{name}/revisions/{revision_id}"),
            REGION,
            None,
        )
        .await;
    assert_eq!(
        read.status, 200,
        "GetWebFunctionRevision {name}/{revision_id}: expected 200, got {} {:?}",
        read.status, read.body
    );
    read.body
}

/// Poll `GetWebFunctionRevision` until the revision's build has SETTLED — `Active` or
/// `Failed` — and report the whole revision as it was then read.
///
/// The end of a build is owed to the CLOCK, so the test waits for the CONDITION: it looks
/// again until it holds, or until a deadline far longer than the service's own span has
/// passed. Nothing here is decided by how fast the host runs.
async fn poll_until_settled(emulator: &Emulator, name: &str, revision_id: &str) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let revision = get_revision(emulator, name, revision_id).await;
        if text(&revision, "state") != "Pending" {
            return revision;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the revision {name}/{revision_id} never settled, last read {revision:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A member of a JSON object as a string, or the empty string when it is absent.
fn text(object: &Value, name: &str) -> String {
    object
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `errors` member of a revision document, as it arrived: `None` when the member is
/// absent (or null), which is what a revision with no errors reports.
fn errors(revision: &Value) -> Option<Vec<Value>> {
    revision
        .get("errors")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_array()
                .unwrap_or_else(|| panic!("the errors member is a list, got {value:?}"))
                .clone()
        })
}

/// Assert `revision` reports exactly the error `expected` says it must, on the attribute
/// every build failure is about, with the three members `RevisionError` requires — or no
/// `errors` member at all when it says there is none.
fn assert_reported(case: &str, revision: &Value, expected: Option<&Expected>) {
    let reported = errors(revision);
    let Some(expected) = expected else {
        assert!(
            reported.is_none(),
            "case {case:?}: a revision with no errors reports no errors member, got {reported:?}"
        );
        return;
    };
    let reported = reported.unwrap_or_else(|| {
        panic!("case {case:?}: a revision whose build failed reports its errors, got {revision:?}")
    });
    // The list the model constrains to 1..50 entries: one failure, reported once.
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected one reported error, got {reported:?}"
    );
    let error = &reported[0];
    assert_eq!(
        text(error, "attribute"),
        CODE_OBJECT_ATTRIBUTE,
        "case {case:?}: expected the error on {CODE_OBJECT_ATTRIBUTE}, got {error:?}"
    );
    assert_eq!(
        text(error, "errorCode"),
        expected.error_code,
        "case {case:?}: expected the code {:?}, got {error:?}",
        expected.error_code
    );
    assert_eq!(
        text(error, "errorMessage"),
        expected.error_message,
        "case {case:?}: expected the message {:?}, got {error:?}",
        expected.error_message
    );
    // The error and the state the revision settled in are ONE fact: the sentence the
    // revision is `Failed` with is the sentence the error is worded with.
    assert_eq!(
        text(revision, "state"),
        "Failed",
        "case {case:?}: a revision that reports an error settled Failed, got {revision:?}"
    );
    assert_eq!(
        text(revision, "stateReason"),
        expected.error_message,
        "case {case:?}: expected the stateReason beside the error, got {revision:?}"
    );
}

/// RULE, over the create that takes an initial revision: the revision reports the error
/// that settled its build, and none when its build encountered none — and it reports none
/// while the build is still running, because nothing has been encountered yet.
#[tokio::test]
async fn an_initial_revision_reports_the_error_its_build_settled_with() {
    let emulator = Emulator::with_object_store();
    let rows = rows();
    stage(&emulator, &rows).await;

    let mut created = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let name = format!("revision-errors-{index}");
        let reply = create_function(&emulator, &name, row.bucket, row.key).await;
        assert_eq!(
            reply.status, 202,
            "case {:?}: CreateWebFunction expected 202, got {} {:?}",
            row.case, reply.status, reply.body
        );
        let revision = reply
            .field("revision")
            .cloned()
            .unwrap_or_else(|| panic!("case {:?}: the create reports its revision", row.case));
        created.push((name, text(&revision, "revisionId")));
    }

    for (row, (name, revision_id)) in rows.iter().zip(&created) {
        let revision = poll_until_settled(&emulator, name, revision_id).await;
        assert_reported(row.case, &revision, row.error.as_ref());
    }
}

/// RULE, over the other create path: a revision added to an existing function reports the
/// error of its OWN build the same way, and its create — which answers while the build is
/// still `Pending` — reports no errors member at all.
#[tokio::test]
async fn a_later_revision_reports_the_error_its_build_settled_with() {
    let emulator = Emulator::with_object_store();
    let rows = rows();
    stage(&emulator, &rows).await;

    let name = "revision-errors-later";
    let created_function =
        create_function(&emulator, name, BUCKET, "errors-one-entry.zip").await;
    assert_eq!(
        created_function.status, 202,
        "the function is created, got {} {:?}",
        created_function.status, created_function.body
    );

    let mut created = Vec::new();
    for row in &rows {
        let reply = create_revision(&emulator, name, row.bucket, row.key).await;
        assert_eq!(
            reply.status, 202,
            "case {:?}: CreateWebFunctionRevision expected 202, got {} {:?}",
            row.case, reply.status, reply.body
        );
        // The build has not settled yet, so nothing has been encountered: the member is
        // absent whatever the object turns out to be.
        assert_eq!(
            text(&reply.body, "state"),
            "Pending",
            "case {:?}: a just-created revision is still building, got {:?}",
            row.case,
            reply.body
        );
        assert!(
            errors(&reply.body).is_none(),
            "case {:?}: a revision still building reports no errors member, got {:?}",
            row.case,
            reply.body
        );
        created.push(text(&reply.body, "revisionId"));
    }

    for (row, revision_id) in rows.iter().zip(&created) {
        let revision = poll_until_settled(&emulator, name, revision_id).await;
        assert_reported(row.case, &revision, row.error.as_ref());
    }
}

/// RULE, as an invariant: reading a revision never changes what a later reader sees, so the
/// error a settled revision reports is the same on every read — a revision whose build
/// failed keeps reporting exactly one error, and one that built keeps reporting none.
#[tokio::test]
async fn the_reported_errors_are_stable_across_reads() {
    let emulator = Emulator::with_object_store();
    let rows = rows();
    stage(&emulator, &rows).await;

    let name = "revision-errors-stable";
    let created_function =
        create_function(&emulator, name, BUCKET, "errors-one-entry.zip").await;
    assert_eq!(
        created_function.status, 202,
        "the function is created, got {} {:?}",
        created_function.status, created_function.body
    );

    for row in &rows {
        let reply = create_revision(&emulator, name, row.bucket, row.key).await;
        assert_eq!(
            reply.status, 202,
            "case {:?}: CreateWebFunctionRevision expected 202, got {} {:?}",
            row.case, reply.status, reply.body
        );
        let revision_id = text(&reply.body, "revisionId");
        let settled = poll_until_settled(&emulator, name, &revision_id).await;
        assert_reported(row.case, &settled, row.error.as_ref());
        // Read twice more: a reporting operation reports, so the second and third answers
        // carry exactly what the first did.
        for read in 1..=2 {
            let again = get_revision(&emulator, name, &revision_id).await;
            assert_eq!(
                errors(&again),
                errors(&settled),
                "case {:?}: read {read} must report the same errors as the first, got {again:?}",
                row.case
            );
        }
    }
}
