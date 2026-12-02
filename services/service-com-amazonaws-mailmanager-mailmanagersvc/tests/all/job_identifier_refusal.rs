// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a value it will not take one of its JOBS by, end to end over
//! the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so
//! what it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULE: an operation that addresses a job by an identifier refuses a request it cannot take
//! that identifier from with the modelled `ValidationException` — HTTP 400 and a `Message`
//! — and the sentence states the condition: `Invalid ` followed by the input MEMBER's name
//! as the model spells it for a value this service will not take, and `No resource
//! identifier provided` for a request that carries no value for the member at all. Neither
//! echoes the value it was handed or anything from the store. A value outside the member's
//! modelled constraint and a value that merely names no job are the SAME answer: this
//! service has no job to speak about either way, so what it refuses is the member.
//!
//! The table spans what that generalises over: every operation that takes one
//! (`ExportId` on the two export operations, `SearchId` on the three search operations,
//! `JobId` on the three import-job operations), the member's constraints as the model
//! declares them (`smithy_query(query="shape",shape="ExportId,SearchId,JobId")`: `ExportId`
//! and `SearchId` are `@length 1..64` strings, `JobId` a `@length 1..255` string matching
//! `^[a-zA-Z0-9-]+$`), and the ways a request misses them — one character past the maximum
//! length, far past it, the empty string below the minimum, for the pattern-constrained
//! member a value whose characters the pattern does not admit, and no value at all. A value
//! INSIDE every constraint that names no job is a row of the same table, for the operations
//! that read one.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for.
const REGION: &str = "eu-west-1";

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below
        // is not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/{REGION}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` of a failure body, whichever casing the protocol put it under.
fn error_message(body: &Value) -> Option<&str> {
    body["Message"].as_str().or_else(|| body["message"].as_str())
}

/// The operations that address a job by an identifier, and the member each takes it through.
///
/// `GetArchiveMessage` and `GetArchiveMessageContent` are not here: their
/// `ArchivedMessageId` declares no constraint at all
/// (`smithy_query(query="operation",operation="GetArchiveMessage")`), so no value of it is
/// outside one.
const JOB_OPERATIONS: [(&str, &str); 8] = [
    ("GetArchiveExport", "ExportId"),
    ("StopArchiveExport", "ExportId"),
    ("GetArchiveSearch", "SearchId"),
    ("GetArchiveSearchResults", "SearchId"),
    ("StopArchiveSearch", "SearchId"),
    ("GetAddressListImportJob", "JobId"),
    ("StartAddressListImportJob", "JobId"),
    ("StopAddressListImportJob", "JobId"),
];

/// The longest value each member's modelled `@length` admits.
fn max_length_of(member: &str) -> usize {
    match member {
        // `JobId` is `@length 1..255`; `ExportId` and `SearchId` are `@length 1..64`.
        "JobId" => 255,
        _ => 64,
    }
}

/// A value outside a member's modelled constraints is refused as that MEMBER, by every
/// operation that addresses a job by one.
#[tokio::test]
async fn a_value_outside_an_identifiers_constraint_is_refused_as_an_invalid_member() {
    let harness = Harness::new();

    for (operation, member) in JOB_OPERATIONS {
        let max = max_length_of(member);
        let mut values: Vec<(String, String)> = vec![
            (
                "one character past the longest value admitted".to_string(),
                "j".repeat(max + 1),
            ),
            ("far past the longest value admitted".to_string(), "j".repeat(max * 3)),
            ("the empty string, below the shortest".to_string(), String::new()),
            (
                "a plausible minted value past the longest admitted".to_string(),
                format!("{}x", "0123456789abcdef".repeat(max / 16 + 1)),
            ),
        ];
        if member == "JobId" {
            // `JobId` is the one of the three that also declares a `@pattern`.
            for (label, value) in [
                ("a value the pattern does not admit", "no_such_job_0001"),
                ("a value carrying a space", "no such job"),
                ("a value carrying a separator", "jobs/0001"),
            ] {
                values.push((label.to_string(), value.to_string()));
            }
        }

        for (label, value) in values {
            let case = format!("{operation}/{member}: {label}");
            let mut body = serde_json::Map::new();
            body.insert(member.to_string(), Value::String(value.clone()));
            let (status, out) = harness.call(operation, Value::Object(body)).await;

            assert_eq!(
                status, 400,
                "case {case:?}: a value outside the constraint must be refused with 400, got \
                 {status} {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ValidationException",
                "case {case:?}: unexpected error code, got {out:?}"
            );
            let expected = format!("Invalid {member}");
            assert_eq!(
                error_message(&out),
                Some(expected.as_str()),
                "case {case:?}: expected message {expected:?}, got {out:?}"
            );
            // The refusal is wholly fixed text: it echoes neither the value nor the
            // constraint it broke.
            let message = error_message(&out).unwrap_or_default();
            assert!(
                (value.is_empty() || !message.contains(value.as_str()))
                    && !message.contains("constraint"),
                "case {case:?}: the message must echo no value, got {out:?}"
            );
        }
    }
}

/// A request that carries no value for the member a job is identified by is refused as
/// identifying no resource — a different statement from a value the service will not take,
/// and the same one whichever operation was asked.
#[tokio::test]
async fn a_request_carrying_no_identifier_is_refused_as_naming_no_resource() {
    let harness = Harness::new();

    for (operation, member) in JOB_OPERATIONS {
        // Rows: the member left out of an empty body, and left out of a body carrying
        // something else — two requests that provide no value for it. A member sent as JSON
        // `null` is a different class: the codec cannot read a string from it at all, which
        // the framework words as the serialization failure it is.
        for (label, body) in [
            ("the member left out of an empty body", json!({})),
            (
                "the member left out of a body carrying another",
                json!({ "NotTheIdentifier": "x" }),
            ),
        ] {
            let case = format!("{operation}/{member}: {label}");
            let (status, out) = harness.call(operation, body).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a request identifying no job must be refused with 400, got \
                 {status} {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ValidationException",
                "case {case:?}: unexpected error code, got {out:?}"
            );
            assert_eq!(
                error_message(&out),
                Some("No resource identifier provided"),
                "case {case:?}: unexpected message, got {out:?}"
            );
            // The sentence names neither the member nor the operation.
            let message = error_message(&out).unwrap_or_default();
            assert!(
                !message.contains(member) && !message.contains(operation),
                "case {case:?}: the message must name neither the member nor the operation, \
                 got {out:?}"
            );
        }
    }
}

/// A value INSIDE every constraint that names no job is the same refusal, so a caller reads
/// one answer for "this is not a job of mine" however the value failed.
///
/// Only the operations that READ a job are rows: the three that act on one are still
/// scaffolds, and a scaffold answers no state at all.
#[tokio::test]
async fn a_well_formed_identifier_that_names_no_job_is_refused_the_same_way() {
    let harness = Harness::new();

    let rows: [(&str, &str); 3] = [
        ("GetArchiveSearch", "SearchId"),
        ("GetArchiveSearchResults", "SearchId"),
        ("GetAddressListImportJob", "JobId"),
    ];
    for (operation, member) in rows {
        let max = max_length_of(member);
        for (label, value) in [
            ("the shortest value admitted", "j".to_string()),
            ("a plausible minted value", "0123456789abcdef".repeat(2)),
            ("a hyphenated value", "no-such-job-0001".to_string()),
            ("the longest value admitted", "j".repeat(max)),
        ] {
            let case = format!("{operation}/{member}: {label}");
            let mut body = serde_json::Map::new();
            body.insert(member.to_string(), Value::String(value.clone()));
            let (status, out) = harness.call(operation, Value::Object(body)).await;

            assert_eq!(
                status, 400,
                "case {case:?}: an identifier naming no job must be refused with 400, got \
                 {status} {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ValidationException",
                "case {case:?}: unexpected error code, got {out:?}"
            );
            let expected = format!("Invalid {member}");
            assert_eq!(
                error_message(&out),
                Some(expected.as_str()),
                "case {case:?}: expected message {expected:?}, got {out:?}"
            );
        }
    }
}

/// A value inside every constraint that DOES name a job is served: the refusal above is
/// about the value, not a blanket rejection of the member.
#[tokio::test]
async fn an_identifier_that_names_a_job_is_served() {
    let harness = Harness::new();

    let (status, out) = harness
        .call("CreateArchive", json!({ "ArchiveName": "identifier-rule" }))
        .await;
    assert_eq!(status, 200, "CreateArchive must answer 200, got {status} {out:?}");
    let archive_id = out["ArchiveId"]
        .as_str()
        .unwrap_or_else(|| panic!("no ArchiveId in {out:?}"))
        .to_string();

    let (status, out) = harness
        .call(
            "StartArchiveSearch",
            json!({
                "ArchiveId": &archive_id,
                // Any pair inside `Timestamp`'s range does; these are epoch seconds a day
                // apart.
                "FromTimestamp": 1_761_000_000.0,
                "ToTimestamp": 1_761_086_400.0,
                "MaxResults": 10,
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "StartArchiveSearch must answer 200, got {status} {out:?}"
    );
    let search_id = out["SearchId"]
        .as_str()
        .unwrap_or_else(|| panic!("no SearchId in {out:?}"))
        .to_string();

    let (status, out) = harness
        .call("GetArchiveSearch", json!({ "SearchId": &search_id }))
        .await;
    assert_eq!(
        status, 200,
        "case \"a SearchId naming a live job\": expected 200, got {status} {out:?}"
    );
    assert_eq!(
        out["ArchiveId"].as_str(),
        Some(archive_id.as_str()),
        "case \"a SearchId naming a live job\": the job must report the archive it searches, \
         got {out:?}"
    );
}
