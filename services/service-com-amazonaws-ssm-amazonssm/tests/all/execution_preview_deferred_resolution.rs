// SPDX-License-Identifier: CC0-1.0

//! What `StartExecutionPreview` does with a runbook that resolves to NOTHING.
//!
//! The rule under test, asserted over a TABLE of starts rather than the one a recording
//! happened to make:
//!
//! 1. The start is ASYNCHRONOUS — it answers with the id of a preview nothing has worked
//!    out yet — and the only errors it models are `ValidationException` and
//!    `InternalServerError`
//!    (`smithy_query(query="operation", operation="StartExecutionPreview")`), so a runbook
//!    name or a runbook VERSION that resolves to nothing is not refused: the start is
//!    served with a minted `ExecutionPreviewId`, the preview is persisted, and the miss is
//!    reported by the PREVIEW, which reaches the terminal `Failed` status
//!    (`ExecutionPreviewStatus` = Pending | InProgress | Success | Failed) naming the CLASS
//!    of the failure and stating why, with no `ExecutionPreview` to report.
//! 2. What is wrong with the REQUEST itself is still refused HTTP 400 /
//!    `ValidationException`, whether or not the runbook resolves — nothing has to resolve
//!    for the target members of one request to be judged against each other.
//! 3. The positive control: a start whose runbook and version DO resolve still reaches
//!    `Success` and reports the computation.
//!
//! A preview is `Pending` until the service has worked it out, so the cases that look
//! before and after that instant move the clock through the service's own state
//! ([`hold_pending`], [`work_out`]) rather than waiting for it.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! and an `awsJson1_1` body through the multi-service router.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, router_with_engine};

/// A document Systems Manager publishes that is a COMMAND document, so it exists but has no
/// execution to preview.
const PUBLISHED_COMMAND: &str = "AWS-RunShellScript";

/// A document Systems Manager publishes that is a SESSION document — a second type, to pin
/// that the rule is about the type rather than about one entry of the catalogue.
const PUBLISHED_SESSION: &str = "AWS-StartSSHSession";

/// The sentence this service words a document miss with: the name is the request's.
fn document_missing(name: &str) -> String {
    format!("Document with name {name} does not exist.")
}

/// The sentence an operation that previews or runs a runbook words the miss of an
/// Automation runbook with. Fixed text for that error class, repeating no part of the
/// request.
const NO_RUNBOOK: &str = "Invalid input for field document name, expected valid document in account.";

/// The sentence the miss of a VERSION of a runbook that does resolve is worded with.
fn version_missing(name: &str, version: &str) -> String {
    format!("Document {name} version {version} does not exist.")
}

/// The failure class a preview of a document that does not resolve names: the error Systems
/// Manager raises when the SSM document doesn't exist
/// (`smithy_query(query="shape",shape="InvalidDocument")`).
const INVALID_DOCUMENT: &str = "InvalidDocument";

/// The failure class a preview whose runbook resolved but holds no such version names
/// (`smithy_query(query="shape",shape="InvalidDocumentVersion")`).
const INVALID_DOCUMENT_VERSION: &str = "InvalidDocumentVersion";

/// A one-step Automation runbook declaring the parameter `Node`.
fn runbook_content() -> Value {
    json!({
        "schemaVersion": "0.3",
        "description": "one step, for the preview to work out",
        "parameters": {"Node": {"type": "String", "default": "i-0abc1234"}},
        "mainSteps": [{"name": "only", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}}],
    })
}

/// Create a document of `document_type` with `content`, asserting the create succeeded.
async fn document(router: &MultiServiceRouter, name: &str, document_type: &str, content: &Value) {
    let (status, created) = call(
        router,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": document_type,
            "Content": content.to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the {document_type} document {name} must be created first, got {status} with {created}"
    );
}

/// Start a preview, asserting the start was SERVED and answering the id it minted.
async fn started(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, response) = call(router, "StartExecutionPreview", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the start to be served, got {status} with {response}"
    );
    let id = response["ExecutionPreviewId"].as_str().unwrap_or_default();
    assert_eq!(
        id.chars().count(),
        36,
        "case {case:?}: expected the modelled 36-character preview id, got {response}"
    );
    id.to_string()
}

/// Read a preview back, asserting the read succeeded.
async fn read(router: &MultiServiceRouter, case: &str, preview_id: &str) -> Value {
    let (status, response) = call(
        router,
        "GetExecutionPreview",
        &json!({"ExecutionPreviewId": preview_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the read to be served, got {status} with {response}"
    );
    response
}

/// How many previews the store holds, to pin what a start persisted.
fn stored(engine: &Arc<engine::InMemoryEngine>) -> usize {
    engine
        .state::<ComAmazonawsSsmAmazonssmState>()
        .lock()
        .execution_previews
        .len()
}

/// Move every preview's due instant by `shift` from now, through the store — so a case
/// looks before or after the instant the service has the preview worked out at without
/// waiting for the clock to reach it.
fn due_at(engine: &Arc<engine::InMemoryEngine>, shift: Duration, ahead: bool) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let now = SystemTime::now();
    let moved = if ahead { now + shift } else { now - shift };
    for preview in store.execution_previews.values_mut() {
        preview.ready_at = moved;
    }
}

/// Hold every preview before the instant it is due, so a read reports what a caller sees
/// straight after the start.
fn hold_pending(engine: &Arc<engine::InMemoryEngine>) {
    due_at(engine, Duration::from_secs(3_600), true);
}

/// Let the clock reach the instant every preview is due to have been worked out at.
fn work_out(engine: &Arc<engine::InMemoryEngine>) {
    due_at(engine, Duration::from_secs(3_600), false);
}

/// RULE 1: a start whose runbook or whose version of it resolves to nothing is SERVED, and
/// the preview it minted ends `Failed` stating the CLASS of the failure and why — over every
/// way a runbook fails to resolve: a name no document carries (three forms the modelled
/// `DocumentName` pattern admits), a document of another type (two the catalogue publishes
/// and one the account created), and a version number the runbook does not hold.
#[tokio::test]
async fn a_start_whose_runbook_resolves_to_nothing_is_served_and_the_preview_fails() {
    let (router, engine) = router_with_engine();
    document(&router, "Resolving", "Automation", &runbook_content()).await;
    document(
        &router,
        "AccountCommand",
        "Command",
        &json!({
            "schemaVersion": "2.2",
            "description": "a command document the account created",
            "mainSteps": [{
                "name": "only",
                "action": "aws:runShellScript",
                "inputs": {"runCommand": ["true"]},
            }],
        }),
    )
    .await;

    // One row per way the preview has nothing to work out: the start's body, the reason the
    // failed preview must state, and the class of the failure it must name — the error code
    // Systems Manager raises for a document that does not resolve and for a version it does
    // not hold.
    let rows: Vec<(&str, Value, String, &str)> = vec![
        (
            "a three-character name no document carries",
            json!({"DocumentName": "abc"}),
            document_missing("abc"),
            INVALID_DOCUMENT,
        ),
        (
            "a dotted, hyphenated and underscored name no document carries",
            json!({"DocumentName": "no_such.runbook-9"}),
            document_missing("no_such.runbook-9"),
            INVALID_DOCUMENT,
        ),
        (
            "a long name no document carries",
            json!({"DocumentName": "N".repeat(128)}),
            document_missing(&"N".repeat(128)),
            INVALID_DOCUMENT,
        ),
        (
            "a published command document, which has no execution to preview",
            json!({"DocumentName": PUBLISHED_COMMAND}),
            NO_RUNBOOK.to_string(),
            INVALID_DOCUMENT,
        ),
        (
            "a published session document",
            json!({"DocumentName": PUBLISHED_SESSION}),
            NO_RUNBOOK.to_string(),
            INVALID_DOCUMENT,
        ),
        (
            "a command document the account itself created",
            json!({"DocumentName": "AccountCommand"}),
            NO_RUNBOOK.to_string(),
            INVALID_DOCUMENT,
        ),
        (
            "a version number the runbook does not hold",
            json!({"DocumentName": "Resolving", "DocumentVersion": "7"}),
            version_missing("Resolving", "7"),
            INVALID_DOCUMENT_VERSION,
        ),
        (
            "a far larger version number it does not hold either",
            json!({"DocumentName": "Resolving", "DocumentVersion": "4096"}),
            version_missing("Resolving", "4096"),
            INVALID_DOCUMENT_VERSION,
        ),
    ];

    for (case, body, says, class) in rows {
        let held = stored(&engine);
        let id = started(&router, case, &body).await;
        assert_eq!(
            stored(&engine),
            held + 1,
            "case {case:?}: a served start must persist the preview it minted"
        );

        // Before the instant the service has it worked out, the preview is `Pending` with
        // nothing supplemental to report and no end instant.
        hold_pending(&engine);
        let pending = read(&router, case, &id).await;
        assert_eq!(
            (
                pending["Status"].as_str(),
                pending["StatusMessage"].as_str(),
                pending["StatusCode"].as_str(),
                pending["EndedAt"].as_str(),
            ),
            (Some("Pending"), None, None, None),
            "case {case:?}: expected a preview nothing has worked out yet, got {pending}"
        );

        // Once it is due, it has ended `Failed`, stating why, with no preview to report.
        work_out(&engine);
        let failed = read(&router, case, &id).await;
        assert_eq!(
            failed["Status"].as_str(),
            Some("Failed"),
            "case {case:?}: expected the preview to have ended Failed, got {failed}"
        );
        assert_eq!(
            failed["StatusMessage"].as_str(),
            Some(says.as_str()),
            "case {case:?}: expected the failure to state {says:?}, got {failed}"
        );
        assert_eq!(
            failed["StatusCode"].as_str(),
            Some(class),
            "case {case:?}: expected the failure class {class:?}, got {failed}"
        );
        assert_eq!(
            failed["ExecutionPreviewId"].as_str(),
            Some(id.as_str()),
            "case {case:?}: expected the preview read back under its own id, got {failed}"
        );
        assert!(
            failed["ExecutionPreview"].is_null(),
            "case {case:?}: a preview nothing was worked out for reports none, got {failed}"
        );
        assert!(
            !failed["EndedAt"].is_null(),
            "case {case:?}: an ended preview reports when it ended, got {failed}"
        );

        // A read reports; reading it again reports the same thing.
        let again = read(&router, case, &id).await;
        assert_eq!(
            again, failed,
            "case {case:?}: a second read must report what the first did, got {again}"
        );
    }
}

/// RULE 2: what is wrong with the REQUEST is still refused, and persists nothing — asserted
/// on a runbook name that resolves to nothing, so the refusal cannot be coming from the
/// resolution.
#[tokio::test]
async fn a_request_that_cannot_hold_together_is_still_refused() {
    let (router, engine) = router_with_engine();
    document(&router, "Resolving", "Automation", &runbook_content()).await;

    let target = json!({"Key": "InstanceIds", "Values": ["i-0abc1234"]});
    // One row per combination of the target members that cannot hold together, each sent
    // with a runbook name no document carries AND with one that resolves.
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "targets with no parameter to bind them to",
            json!({"Automation": {"Targets": [target.clone()]}}),
            "TargetParameterName must be specified with Targets",
        ),
        (
            "a target parameter with no targets",
            json!({"Automation": {"TargetParameterName": "Node"}}),
            "Targets must be specified with TargetParameterName Node",
        ),
        (
            "the targets named two ways at once",
            json!({"Automation": {
                "TargetParameterName": "Node",
                "Targets": [target.clone()],
                "TargetMaps": [{"Node": ["i-0abc1234"]}],
            }}),
            "Targets and TargetMaps cannot both be provided.",
        ),
    ];

    for (case, inputs, says) in rows {
        for runbook in ["No-Such-Runbook", "Resolving"] {
            let case = format!("{case} naming {runbook}");
            let (status, response) = call(
                &router,
                "StartExecutionPreview",
                &json!({"DocumentName": runbook, "ExecutionInputs": inputs}),
            )
            .await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected the invalid request to be refused, got {status} with \
                 {response}"
            );
            assert_eq!(
                error_message(&response),
                says,
                "case {case:?}: expected the refusal to state {says:?}, got {response}"
            );
            assert_eq!(
                stored(&engine),
                0,
                "case {case:?}: a refused start must persist nothing"
            );
        }
    }
}

/// RULE 3, the positive control: a start whose runbook and version both resolve still
/// reaches `Success` and reports what it worked out — over each spelling of the version the
/// modelled pattern admits.
#[tokio::test]
async fn a_start_that_resolves_still_reaches_success() {
    let (router, engine) = router_with_engine();
    document(&router, "Resolving", "Automation", &runbook_content()).await;

    for version in [None, Some("$DEFAULT"), Some("$LATEST"), Some("1")] {
        let case = format!("version {version:?}");
        let mut body = json!({"DocumentName": "Resolving"});
        if let Some(version) = version {
            body["DocumentVersion"] = json!(version);
        }
        let id = started(&router, &case, &body).await;
        work_out(&engine);
        let reported = read(&router, &case, &id).await;
        assert_eq!(
            (
                reported["Status"].as_str(),
                reported["StatusMessage"].as_str(),
                reported["StatusCode"].as_str()
            ),
            (Some("Success"), None, None),
            "case {case:?}: expected the preview to have been worked out, with no failure \
             class to name, got {reported}"
        );
        assert_eq!(
            reported["ExecutionPreview"]["Automation"]["StepPreviews"]["NonMutating"].as_i64(),
            Some(1),
            "case {case:?}: expected the runbook's one non-mutating step, got {reported}"
        );
    }
}
