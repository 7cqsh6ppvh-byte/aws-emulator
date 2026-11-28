// SPDX-License-Identifier: CC0-1.0

//! `StopBackupJob`: how the `BackupJobId` the request carries is graded, and the token each
//! refusal carries.
//!
//! The RULE under test: a stop reads the identifier it was given BEFORE it resolves a job —
//! a value that is not of the form a backup job's id takes (the hyphenated 8-4-4-4-12 UUID
//! this service mints one in) is refused as a parameter value this service cannot accept,
//! with the fixed sentence AWS states for that condition and that condition's own `Code`
//! token, while an id of that form naming no job of this account is the not-found condition,
//! with its own sentence and its own token. Every modelled refusal of the operation carries
//! the token of the condition it states, so a client can switch on `Code` instead of parsing
//! prose.
//!
//! The tables span what the rule generalises over: the FORM in which a value misses the
//! identifier grammar (a bare word, hex without hyphens, a truncated UUID, one too long, one
//! grouped by the wrong hyphens, one with a non-hex character, a URL-escaped space), and —
//! for the well-formed half — the case and version of the UUID. The two halves are asserted
//! against the SAME emulator that cancels the id it did mint, so neither refusal is answered
//! for everything.
//!
//! Every case drives real HTTP through the router: the Backup wire is the shared harness in
//! `vault_and_backup_job.rs`.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::vault_and_backup_job::{
    call, call_reported, create_vault, error_code, router, start_job, string_at, ACCOUNT, REGION,
};

/// The error class AWS answers a `BackupJobId` it cannot read with, and the class it answers
/// an id naming no job of this account with (both modelled on `StopBackupJob`:
/// `smithy_query(query="operation",operation="StopBackupJob")`).
const PARAMETER_VALUE: &str = "InvalidParameterValueException";
const NOT_FOUND: &str = "ResourceNotFoundException";

/// `Code` AWS states for "the `BackupJobId` is not a UUID" on this operation, and the fixed
/// sentence that goes with it. The 8-4-4-4-12 spelling inside the sentence is the UUID
/// template AWS prints, not a value of any request.
const ID_INVALID_CODE: &str = "ERROR_3406";
const ID_INVALID_MESSAGE: &str = "The BackupJobID must be a Universally Unique Identifier \
                                  (UUID) in this format: \
                                  xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx. Recheck the ID and \
                                  try again.";

/// `Code` AWS states for "this account holds no backup job under that id" on this operation,
/// and its fixed sentence. A distinct token from the one a READ of a backup job states
/// (`error_bodies.rs` pins that one), since AWS Backup numbers its tokens per call.
const NOT_FOUND_CODE: &str = "ERROR_2405";
const NOT_FOUND_MESSAGE: &str = "BackupJob not found";

/// The role every job of this suite runs with: what these cases test is how the identifier is
/// graded, not the outcome a role decides.
fn role() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/service-role/AWSBackupDefaultServiceRole")
}

/// `StopBackupJob` for one job id (`POST /backup-jobs/{BackupJobId}`, no body), answering the
/// status, the error shape the response NAMES to a client and the parsed body.
async fn stop_job(router: &MultiServiceRouter, job_id: &str) -> (u16, String, Value) {
    call_reported(router, "POST", &format!("/backup-jobs/{job_id}"), None).await
}

/// Start one job of a DynamoDB table into `vault`, answering its `BackupJobId`.
async fn started_job(router: &MultiServiceRouter, case: &str, vault: &str) -> String {
    let payload = serde_json::json!({
        "BackupVaultName": vault,
        "ResourceArn": format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/demo"),
        "IamRoleArn": role(),
    });
    let (status, started) = start_job(router, &payload.to_string()).await;
    assert_eq!(
        status, 200,
        "setup {case:?}: expected StartBackupJob 200, got {status} {started:?}"
    );
    string_at(&started, "BackupJobId")
}

/// The `Code` member of an error body, or `"<unset>"`.
fn member_code(body: &Value) -> String {
    body.get("Code")
        .and_then(Value::as_str)
        .unwrap_or("<unset>")
        .to_string()
}

/// A `BackupJobId` that is not an identifier a backup job can be addressed by is refused as a
/// parameter value, in that class, with its own token and the fixed sentence — and nothing is
/// resolved: the job the same emulator holds is left running and can still be cancelled.
#[tokio::test]
async fn a_malformed_backup_job_id_is_refused_as_a_parameter_value() {
    let router = router();
    let (status, created) = create_vault(&router, "grammar-vault", "{}").await;
    assert_eq!(
        status, 200,
        "setup: expected CreateBackupVault 200, got {status} {created:?}"
    );
    let job_id = started_job(&router, "the id this emulator minted", "grammar-vault").await;

    // The rows differ in HOW the value misses the hyphenated 8-4-4-4-12 hex grammar.
    let malformed = [
        ("a bare word", "no-such-job".to_string()),
        (
            "hex without hyphens",
            "0123456789abcdef0123456789abcdef".to_string(),
        ),
        ("a single digit", "7".to_string()),
        (
            "a truncated UUID",
            "db89c7cd-0000-4000-8000-00000000000".to_string(),
        ),
        (
            "a UUID with one character too many",
            "db89c7cd-0000-4000-8000-0000000000012".to_string(),
        ),
        (
            "the right length, hyphens in the wrong places",
            "db89c7cd0-000-4000-8000-000000000001".to_string(),
        ),
        (
            "a non-hex character in the last group",
            "db89c7cd-0000-4000-8000-00000000000z".to_string(),
        ),
        (
            "a URL-escaped space inside the id",
            "db89c7cd-0000-4000-8000-0000000%2001".to_string(),
        ),
        ("the job's id with a suffix", format!("{job_id}-copy")),
    ];

    for (case, id) in malformed {
        let (status, errortype, refused) = stop_job(&router, &id).await;
        assert_eq!(
            (
                status,
                errortype.as_str(),
                error_code(&refused).as_str(),
                member_code(&refused).as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                PARAMETER_VALUE,
                PARAMETER_VALUE,
                ID_INVALID_CODE,
                ID_INVALID_MESSAGE,
            ),
            "case {case:?} ({id:?}): expected 400 {PARAMETER_VALUE} with Code \
             {ID_INVALID_CODE} and the fixed sentence, got {status} {errortype} {refused:?}"
        );
        assert!(
            !string_at(&refused, "Message").contains(id.as_str()),
            "case {case:?} ({id:?}): the sentence must not echo the rejected value, \
             got {refused:?}"
        );
    }

    // Nothing above resolved a job, so the job this emulator holds is still there to cancel.
    let (status, described) = call(&router, "GET", &format!("/backup-jobs/{job_id}"), None).await;
    let state = string_at(&described, "State");
    assert_eq!(
        status, 200,
        "case \"the id this emulator minted\": expected DescribeBackupJob 200, got {status} \
         {described:?}"
    );
    assert!(
        state != "ABORTING" && state != "ABORTED",
        "case \"the id this emulator minted\": a refused stop cancels nothing, got State \
         {state:?} in {described:?}"
    );
    let (status, stopped, body) = stop_job(&router, &job_id).await;
    assert_eq!(
        status, 200,
        "case \"the id this emulator minted\": expected StopBackupJob 200, got {status} \
         {stopped} {body:?}"
    );
}

/// An id of the form a backup job's id takes which names no job of this account is the
/// not-found condition: that class, this operation's own token for it, and its fixed sentence.
///
/// The rows vary the case and the version of the UUID, which the grammar admits alike.
#[tokio::test]
async fn an_unknown_well_formed_backup_job_id_is_refused_as_absent_with_its_code() {
    let router = router();
    let (status, created) = create_vault(&router, "absent-code-vault", "{}").await;
    assert_eq!(
        status, 200,
        "setup: expected CreateBackupVault 200, got {status} {created:?}"
    );
    let job_id = started_job(&router, "the id this emulator minted", "absent-code-vault").await;

    let unknown = [
        (
            "lower case, never minted",
            "db89c7cd-0000-4000-8000-000000000001",
        ),
        (
            "upper case, as AWS documents its own ids",
            "8F81F553-3A74-4A3F-B93D-B3360DC80C50",
        ),
        (
            "a version 1 UUID",
            "f47ac10b-58cc-1372-a567-0e02b2c3d479",
        ),
        (
            "the all-zero UUID",
            "00000000-0000-0000-0000-000000000000",
        ),
    ];

    for (case, id) in unknown {
        let (status, errortype, refused) = stop_job(&router, id).await;
        assert_eq!(
            (
                status,
                errortype.as_str(),
                error_code(&refused).as_str(),
                member_code(&refused).as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                NOT_FOUND,
                NOT_FOUND,
                NOT_FOUND_CODE,
                NOT_FOUND_MESSAGE,
            ),
            "case {case:?} ({id:?}): expected 400 {NOT_FOUND} with Code {NOT_FOUND_CODE} \
             and the fixed sentence, got {status} {errortype} {refused:?}"
        );
        assert!(
            !string_at(&refused, "Message").contains(id),
            "case {case:?} ({id:?}): the sentence must not echo the requested id, \
             got {refused:?}"
        );
    }

    // The same emulator cancels the id it did mint, so the refusal above is derived from what
    // is stored rather than answered for every well-formed id.
    let (status, stopped, body) = stop_job(&router, &job_id).await;
    assert_eq!(
        status, 200,
        "case \"the id this emulator minted\": expected StopBackupJob 200, got {status} \
         {stopped} {body:?}"
    );
}
