// SPDX-License-Identifier: CC0-1.0

//! What CodeCommit answers a request whose BLOB ID member is missing or malformed,
//! over the wire.
//!
//! The rule under test, over the two members the model marks `@required` and types
//! `ObjectId` (`smithy_query(query="operation",operation="GetBlob,GetBlobDifferences")`
//! — `GetBlob`'s `blobId` and `GetBlobDifferences`'s `afterBlobId`):
//!
//! * a member the request did NOT SEND is `BlobIdRequiredException`, HTTP 400, with
//!   the error code and the status ALONE — the body carries no `message` member at
//!   all, because the service associates no message with that refusal and an error
//!   shape's documentation sentence is not a wire message (`message` is "any message
//!   associated with the exception",
//!   `smithy_query(query="shape",shape="BlobIdRequiredException")`);
//! * a member that IS present and does not name a git object — the 40 hexadecimal
//!   characters an object name is wide — is `InvalidBlobIdException`, HTTP 400, whose
//!   message is the value the request sent followed by the fixed text
//!   ` is not a valid git object ID`. `ObjectId` carries no modelled constraint, so
//!   every such value reaches the handler, the empty string included.
//!
//! So the tables below vary what the rule generalises over: which operation and which
//! member carried the id, whether the request's other members were sent, and — for the
//! malformed class — the WAY the value fails the object-name rule (its width, its
//! alphabet, emptiness, blankness, a reference name rather than an object name). The
//! sibling suites own the neighbouring rules: `blob_content.rs` and
//! `blob_differences.rs` pin which error each unservable request earns, and
//! `git_object_and_commit_specifier_messages.rs` pins `InvalidBlobIdException`'s text
//! across every member that carries a blob id.

use serde_json::{json, Value};

use crate::harness::error_with_message;
use crate::repository_lifecycle::{base64, call, emulator, ok, string_at};

/// The HTTP status both refusals model (`errorKind: client`, `httpError: 400` on each
/// of the two error shapes).
const CLIENT_ERROR_STATUS: u16 = 400;

/// A well-formed git object name: 40 hexadecimal characters. It names no object any
/// repository holds, which is enough for a row whose subject is another member.
const WELL_FORMED_OBJECT_ID: &str = "0123456789abcdef0123456789abcdef01234567";

/// `InvalidBlobIdException`'s text for a value that does not name a git object,
/// spelled out here rather than read from the crate so the test states the
/// requirement rather than echoing the implementation.
fn invalid_blob_id(blob_id: &str) -> String {
    format!("{blob_id} is not a valid git object ID")
}

/// The error code an awsJson error body names, which may be namespace-qualified.
fn code_of(body: &Value) -> String {
    let named = string_at(body, "/__type");
    match named.rsplit_once('#') {
        Some((_, shape)) => shape.to_string(),
        None => named,
    }
}

/// A repository holding one file, answering the object name of its content — a blob
/// id the service really holds, so a row about one member can send a usable value for
/// the other.
async fn seeded(router: &smithy_server_runtime::MultiServiceRouter, repository: &str) -> String {
    ok(
        router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let written = ok(
        router,
        "PutFile",
        &json!({
            "repositoryName": repository,
            "branchName": "main",
            "filePath": "README.md",
            "fileContent": base64(b"# blob id members\n"),
        }),
    )
    .await;
    string_at(&written, "/blobId")
}

/// A blob id member the request did not send is refused with the code and the status
/// alone: the body carries NO `message` member.
///
/// The rows differ along which operation and which `@required` member was left out,
/// and along what else the request carried — nothing beyond the repository, the
/// comparison's other (optional) side, and members that are valid in their own right
/// — because none of that changes the refusal.
#[tokio::test]
async fn a_blob_id_the_request_did_not_send_is_refused_with_no_message() {
    let router = emulator();
    let repository = "absent-blob-id";
    let held = seeded(&router, repository).await;

    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "GetBlob with no blobId",
            "GetBlob",
            json!({ "repositoryName": repository }),
        ),
        (
            "GetBlob with no blobId and a repository that does not exist",
            "GetBlob",
            json!({ "repositoryName": "no-such-repository" }),
        ),
        (
            "GetBlobDifferences with no afterBlobId",
            "GetBlobDifferences",
            json!({ "repositoryName": repository }),
        ),
        (
            "GetBlobDifferences with no afterBlobId but a beforeBlobId",
            "GetBlobDifferences",
            json!({ "repositoryName": repository, "beforeBlobId": held }),
        ),
        (
            "GetBlobDifferences with no afterBlobId and a page size",
            "GetBlobDifferences",
            json!({ "repositoryName": repository, "MaxResults": 5 }),
        ),
    ];

    for (case, operation, body) in rows {
        let (status, answered) = call(&router, operation, &body).await;
        assert_eq!(
            status, CLIENT_ERROR_STATUS,
            "case {case:?}: expected HTTP {CLIENT_ERROR_STATUS}, got {status} with {answered}"
        );
        assert_eq!(
            code_of(&answered),
            "BlobIdRequiredException",
            "case {case:?}: expected BlobIdRequiredException, got {answered}"
        );
        assert!(
            answered.get("message").is_none() && answered.get("Message").is_none(),
            "case {case:?}: this refusal carries no message member at all, got {answered}"
        );
    }

    // None of the refusals changed what the repository holds.
    let read = ok(
        &router,
        "GetBlob",
        &json!({ "repositoryName": repository, "blobId": held }),
    )
    .await;
    assert!(
        read.get("content").is_some(),
        "a refused read must leave the stored object readable, got {read}"
    );
}

/// The values that are PRESENT and do not name a git object, spanning the ways a
/// value can fail the object-name rule: its width (40) and its alphabet
/// (hexadecimal), including the two that carry no characters at all.
fn malformed_blob_ids() -> Vec<(&'static str, String)> {
    vec![
        ("the empty string", String::new()),
        ("a single space", " ".to_string()),
        ("blank throughout", "    ".to_string()),
        ("one character short of an object name", "a".repeat(39)),
        ("one character past an object name", "f".repeat(41)),
        ("the right width but not hexadecimal", "z".repeat(40)),
        (
            "the right width with one non-hexadecimal character",
            format!("{}-", &WELL_FORMED_OBJECT_ID[..39]),
        ),
        ("a single hexadecimal character", "e".to_string()),
        (
            "a reference name rather than an object name",
            "refs/heads/main".to_string(),
        ),
        ("an object name with surrounding blanks", format!(" {WELL_FORMED_OBJECT_ID} ")),
    ]
}

/// A blob id that IS present and names no git object is the OTHER refusal, and its
/// message names the value the request sent.
///
/// The rows differ along the way the value fails the object-name rule and along which
/// member carried it, so the empty string — the one the recorded trace sent — is one
/// row of the class rather than the rule.
#[tokio::test]
async fn a_present_blob_id_that_names_no_git_object_is_invalid_and_names_the_value() {
    let router = emulator();
    let repository = "malformed-blob-id";
    let held = seeded(&router, repository).await;

    for (label, rejected) in malformed_blob_ids() {
        let requests: Vec<(&str, Value)> = vec![
            (
                "GetBlob",
                json!({ "repositoryName": repository, "blobId": rejected }),
            ),
            (
                "GetBlobDifferences",
                json!({ "repositoryName": repository, "afterBlobId": rejected }),
            ),
            (
                "GetBlobDifferences",
                json!({
                    "repositoryName": repository,
                    "beforeBlobId": held,
                    "afterBlobId": rejected,
                }),
            ),
        ];
        for (operation, body) in requests {
            let (code, message) =
                error_with_message(&router, operation, &body, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, "InvalidBlobIdException",
                "case ({operation}, {label}, {rejected:?}): expected InvalidBlobIdException, \
                 got {code:?}"
            );
            let expected = invalid_blob_id(&rejected);
            assert_eq!(
                message, expected,
                "case ({operation}, {label}, {rejected:?}): expected message {expected:?}, got \
                 {message:?}"
            );
        }
    }
}

/// The refusal for an absent blob id displaces nothing: a request whose blob id was
/// SENT is refused for whatever else is at fault, in the words that member's own error
/// carries.
///
/// The rows differ along which other member is at fault and how: a repository name
/// left out, one outside the modelled pattern, and a well-formed object name the
/// repository does not hold.
#[tokio::test]
async fn a_request_that_sent_its_blob_id_is_refused_for_what_is_actually_at_fault() {
    let router = emulator();
    let repository = "other-faults";
    let held = seeded(&router, repository).await;

    let rows: Vec<(&str, &str, Value, &str, bool)> = vec![
        (
            "no repository name at all",
            "GetBlob",
            json!({ "blobId": held }),
            "RepositoryNameRequiredException",
            true,
        ),
        (
            // `RepositoryName`'s modelled pattern is ^[\w\.-]+$.
            "a repository name outside the modelled pattern",
            "GetBlob",
            json!({ "repositoryName": "not a name!", "blobId": held }),
            "InvalidRepositoryNameException",
            true,
        ),
        (
            "a well-formed object name the repository does not hold",
            "GetBlob",
            json!({ "repositoryName": repository, "blobId": WELL_FORMED_OBJECT_ID }),
            "BlobIdDoesNotExistException",
            true,
        ),
        (
            "no repository name at all on the comparison",
            "GetBlobDifferences",
            json!({ "afterBlobId": held }),
            "RepositoryNameRequiredException",
            true,
        ),
    ];

    for (case, operation, body, expected, carries_message) in rows {
        let (status, answered) = call(&router, operation, &body).await;
        assert_eq!(
            status, CLIENT_ERROR_STATUS,
            "case {case:?}: expected HTTP {CLIENT_ERROR_STATUS}, got {status} with {answered}"
        );
        assert_eq!(
            code_of(&answered),
            expected,
            "case {case:?}: expected {expected}, got {answered}"
        );
        assert_eq!(
            answered.get("message").is_some(),
            carries_message,
            "case {case:?}: expected a message member to be present={carries_message}, got \
             {answered}"
        );
    }
}
