// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests pinning the VALUE half of a constraint clause for a parameter an
//! operation reads off the REQUEST LINE — its path labels and its query string.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization and the modelled-constraint walk — so what is asserted is what a signed AWS
//! SDK request observes. The HTTP harness is the one `private_workflow_runs` owns.
//!
//! The rule under test: on the operations this model serves on its own `storage-` endpoint —
//! the READ/WRITE DATA PLANE — a constraint refusal names the offending member and the
//! requirement it broke and NO value, for every parameter that operation reads off the
//! request line, its `@httpLabel` path labels as well as its `@httpQuery` parameters; the
//! control planes (`control-storage-` and `workflows-`) keep quoting the value the request
//! carried, whichever binding carried it. Which plane is serving the request is what decides
//! it, not the member's name: `id` is a path label of the data plane's read set read AND of
//! half the control plane's reads, and the two are worded differently.
//!
//! The rows therefore vary along everything the rule generalises over: the plane, the
//! operation, the member, the binding (a path label and a query parameter), the constraint
//! class (a `@pattern`, both ends of a `@length`) and the shape of the offending value —
//! including operations and members the issue that prompted this suite never cited.
//! `constraint_violation_messages` pins the rest of this service's refusal wording: the
//! envelope, the published form of a `@pattern` expression, the enum value sets and the
//! `null` an absent member is stated as. The clause frames are written out here rather than
//! read from the emulator's own helpers, so the test pins the wording independently of the
//! code that produces it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{call, emulator, error_code};
use crate::read_set_upload_parts::{get_read_set, upload_part};

/// A sequence store / read set / reference / upload id of the modelled form (10..36 digits)
/// that nothing in an empty emulator carries: the constraint walk refuses a bad request
/// before any handler looks anything up, so a refusal row needs no fixture at all.
const WELL_FORMED_ID: &str = "1234567890";

/// The published bounds of the modelled id length shared by `ReadSetId`, `ReferenceId`,
/// `SequenceStoreId`, `ReferenceStoreId` and `UploadId` (10..36). Source: the `id`,
/// `sequenceStoreId`, `referenceStoreId` and `uploadId` members of the requests below, each
/// `@length(min 10, max 36)` with `@pattern "^[0-9]+$"`.
const ID_WIDTH: (usize, usize) = (10, 36);

/// The published bounds of the modelled `partNumber` range (1..10000). Source: the
/// `partNumber` member of `GetReadSetRequest`, `GetReferenceRequest` and
/// `UploadReadSetPartRequest`.
const FIRST_PART: i32 = 1;

/// The one-violation envelope AWS states a constraint refusal in.
fn envelope(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause for a parameter whose value the refusal QUOTES back.
fn quoted_clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The clause for a parameter the refusal states NO value of: the member path and the
/// requirement alone.
fn valueless_clause(path: &str, requirement: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: {requirement}")
}

/// `Member must satisfy regular expression pattern: <expression>`, over the expression the
/// service publishes for the modelled id pattern — the model's `^[0-9]+$` without the
/// whole-value anchors it wraps the expression in.
fn must_be_decimal() -> String {
    "Member must satisfy regular expression pattern: [0-9]+".to_string()
}

/// `Member must have length greater than or equal to <min>`, over the model's own bound.
fn at_least(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// `Member must have length less than or equal to <max>`, over the model's own bound.
fn at_most(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// One row: how the request was made, the member the clause must name, the requirement it
/// must state, and the value it must quote (`None` for a clause that states none).
struct Case {
    case: &'static str,
    path: &'static str,
    requirement: String,
    quoted: Option<String>,
    answer: (u16, Value),
}

/// `GET /sequencestore/{store}/readset/{id}?partNumber=1` — the data plane's read set read,
/// as the refusal document alone (its success is a payload of bytes rather than JSON).
async fn read_set(router: &MultiServiceRouter, store: &str, id: &str) -> (u16, Value) {
    let (status, _payload, body) = get_read_set(router, store, id, None, FIRST_PART).await;
    (status, body)
}

/// `GET /referencestore/{store}/reference/{id}?partNumber=1` — the data plane's other read.
async fn reference(router: &MultiServiceRouter, store: &str, id: &str) -> (u16, Value) {
    let uri = format!("/referencestore/{store}/reference/{id}?partNumber={FIRST_PART}");
    call(router, "GET", &uri, None).await
}

/// `PUT /sequencestore/{store}/upload/{upload}/part?partSource=SOURCE1&partNumber=1` — the
/// data plane's write.
async fn uploaded_part(
    router: &MultiServiceRouter,
    store: &str,
    upload: &str,
) -> (u16, Value) {
    upload_part(
        router,
        store,
        upload,
        "SOURCE1",
        FIRST_PART,
        b"the part's bytes",
    )
    .await
}

/// `POST /sequencestore/{store}/upload/{upload}/complete` — the data plane's completion,
/// whose ids are path labels and whose parts arrive in the body.
async fn completed_upload(
    router: &MultiServiceRouter,
    store: &str,
    upload: &str,
) -> (u16, Value) {
    let uri = format!("/sequencestore/{store}/upload/{upload}/complete");
    let body = json!({ "parts": [{ "partNumber": FIRST_PART, "partSource": "SOURCE1", "checksum": "00" }] });
    call(router, "POST", &uri, Some(&body)).await
}

#[tokio::test]
async fn a_data_plane_request_line_parameter_states_no_value() {
    let router = emulator();
    let (min, max) = ID_WIDTH;
    let short = "1".repeat(min - 1);
    let long = "1".repeat(max + 1);
    let rows = vec![
        // The read whose recorded refusal this suite was written for: the read set id on
        // the path, broken on its pattern.
        Case {
            case: "GetReadSet, a read set id that is not decimal",
            path: "id",
            requirement: must_be_decimal(),
            quoted: None,
            answer: read_set(&router, WELL_FORMED_ID, "readset1234").await,
        },
        Case {
            case: "GetReadSet, a read set id below the published length",
            path: "id",
            requirement: at_least(min),
            quoted: None,
            answer: read_set(&router, WELL_FORMED_ID, &short).await,
        },
        Case {
            case: "GetReadSet, a read set id above the published length",
            path: "id",
            requirement: at_most(max),
            quoted: None,
            answer: read_set(&router, WELL_FORMED_ID, &long).await,
        },
        Case {
            case: "GetReadSet, the store id on the path",
            path: "sequenceStoreId",
            requirement: must_be_decimal(),
            quoted: None,
            answer: read_set(&router, "store-70001", WELL_FORMED_ID).await,
        },
        Case {
            case: "GetReference, the reference id on the path",
            path: "id",
            requirement: must_be_decimal(),
            quoted: None,
            answer: reference(&router, WELL_FORMED_ID, "reference-70").await,
        },
        Case {
            case: "GetReference, the store id on the path",
            path: "referenceStoreId",
            requirement: at_least(min),
            quoted: None,
            answer: reference(&router, &short, WELL_FORMED_ID).await,
        },
        Case {
            case: "UploadReadSetPart, the upload id on the path",
            path: "uploadId",
            requirement: must_be_decimal(),
            quoted: None,
            answer: uploaded_part(&router, WELL_FORMED_ID, "upload-70001").await,
        },
        Case {
            case: "UploadReadSetPart, the store id on the path",
            path: "sequenceStoreId",
            requirement: at_most(max),
            quoted: None,
            answer: uploaded_part(&router, &long, WELL_FORMED_ID).await,
        },
        Case {
            case: "CompleteMultipartReadSetUpload, the upload id on the path",
            path: "uploadId",
            requirement: must_be_decimal(),
            quoted: None,
            answer: completed_upload(&router, WELL_FORMED_ID, "upload-70001").await,
        },
        // The control planes keep quoting the value, including at the SAME member name the
        // data plane states no value of.
        Case {
            case: "GetReferenceStore, the store id on the control plane's path",
            path: "id",
            requirement: must_be_decimal(),
            quoted: Some("store-70001".to_string()),
            answer: call(&router, "GET", "/referencestore/store-70001", None).await,
        },
        Case {
            case: "DeleteReferenceStore, the store id on the control plane's path",
            path: "id",
            requirement: at_least(min),
            quoted: Some(short.clone()),
            answer: call(&router, "DELETE", &format!("/referencestore/{short}"), None).await,
        },
        Case {
            case: "GetSequenceStore, the store id on the control plane's path",
            path: "id",
            requirement: at_most(max),
            quoted: Some(long.clone()),
            answer: call(&router, "GET", &format!("/sequencestore/{long}"), None).await,
        },
        Case {
            case: "GetReadSetMetadata, the read set id on the control plane's path",
            path: "id",
            requirement: must_be_decimal(),
            quoted: Some("readset1234".to_string()),
            answer: call(
                &router,
                "GET",
                &format!("/sequencestore/{WELL_FORMED_ID}/readset/readset1234/metadata"),
                None,
            )
            .await,
        },
        Case {
            case: "GetRun, the run id on the workflows plane's path",
            path: "id",
            requirement: must_be_decimal(),
            quoted: Some("run-7".to_string()),
            answer: call(&router, "GET", "/run/run-7", None).await,
        },
    ];

    for row in rows {
        let (status, body) = row.answer;
        let expected = match &row.quoted {
            Some(value) => envelope(&quoted_clause(value, row.path, &row.requirement)),
            None => envelope(&valueless_clause(row.path, &row.requirement)),
        };
        assert_eq!(
            status, 400,
            "case {:?}: expected 400, got {status} and {body:?}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected ValidationException, got {body:?}",
            row.case
        );
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {:?}: expected {expected:?}, got {message:?}",
            row.case
        );
        if row.quoted.is_none() {
            assert!(
                !message.contains("Value '"),
                "case {:?}: a data-plane request-line parameter's clause quotes no value, got \
                 {message:?}",
                row.case
            );
        }
    }
}
