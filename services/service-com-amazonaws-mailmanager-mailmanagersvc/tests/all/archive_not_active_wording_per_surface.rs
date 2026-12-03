// SPDX-License-Identifier: CC0-1.0

//! How each surface of this service words the refusal of an archive that is stored but is not
//! `ACTIVE`, over the wire.
//!
//! RULE: an archive marked for deletion is "marked for deletion ... No further modifications can
//! be made in this state" (the model's `Archive$ArchiveState`), so it neither takes a change to
//! its attributes nor starts or reports an archive-scoped job: every one of those calls is refused
//! with the modelled `ValidationException` (HTTP 400) whose `Message` is wholly FIXED — it echoes
//! neither the `ArchiveId` the request carried nor the state the archive is in. The SENTENCE is
//! the one its own surface states: the archive RESOURCE surface, which changes the archive's
//! attributes, answers `Archive is not Active`, while the archive-scoped JOB surface answers
//! `Archive is not active.` — the same split those two surfaces make for the LOOKUP miss, where
//! the resource surface spells the id out (`Archive <id> not found.`) and the job surface does not
//! (`Archive not found.`).
//!
//! The table spans what that generalises over: WHICH surface the call belongs to, which operation
//! of it was called, and what the request asked that operation to do (a rename, a new retention,
//! both at once; a new search over different ranges, and each of the two job listings with and
//! without a page size). Only `DeleteArchive` puts an archive outside `ACTIVE`, since
//! `ArchiveState` is an enum of `ACTIVE | PENDING_DELETION`
//! (`smithy_query(query="shape",shape="ArchiveState")`).
//!
//! `archive_state_gate_and_arn.rs` holds the same rule over the gate's status and error shape;
//! this suite is about the WORDING of the two surfaces and the state the refused archive is left
//! in. Nothing here waits for a clock: the gate is reached from the instant the delete returns.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the suite signs for.
const REGION: &str = "us-west-2";

/// The sentence the archive RESOURCE surface states, spelled out here rather than read off the
/// implementation so a change of wording fails this suite.
const RESOURCE_SENTENCE: &str = "Archive is not Active";

/// The sentence the archive-scoped JOB surface states, spelled out for the same reason.
const JOB_SENTENCE: &str = "Archive is not active.";

/// The two instants the searches below are asked over. Any pair inside `Timestamp`'s range does;
/// these are epoch seconds a day apart.
const RANGE_FROM: f64 = 1_761_000_000.0;
/// See [`RANGE_FROM`].
const RANGE_TO: f64 = 1_761_086_400.0;

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below is not
        // this process's signing key.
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

    /// Create an archive and return its `ArchiveId`.
    async fn create(&self, name: &str) -> String {
        let (status, out) = self.call("CreateArchive", json!({ "ArchiveName": name })).await;
        assert_eq!(
            status, 200,
            "case {name:?}: CreateArchive must answer 200, got {status} {out:?}"
        );
        out["ArchiveId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: CreateArchive returned no ArchiveId: {out:?}"))
            .to_string()
    }

    /// `DeleteArchive` the archive, which moves it to `PENDING_DELETION`.
    async fn delete(&self, archive_id: &str) {
        let (status, out) = self
            .call("DeleteArchive", json!({ "ArchiveId": archive_id }))
            .await;
        assert_eq!(
            status, 200,
            "DeleteArchive must answer 200, got {status} {out:?}"
        );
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
fn error_message(body: &Value) -> String {
    body["Message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or("<no Message>")
        .to_string()
}

/// One row: what it varies, the call to make for a given `ArchiveId`, and the sentence the surface
/// that call belongs to states.
struct Row {
    case: &'static str,
    request: fn(&str) -> (&'static str, Value),
    sentence: &'static str,
}

/// Every call this gate refuses, across both surfaces.
///
/// `StartArchiveExport` is left out: it is still a scaffold, so it answers 501 for every input and
/// has no state gate to reach.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the resource surface asked for a rename",
            request: |id| {
                (
                    "UpdateArchive",
                    json!({ "ArchiveId": id, "ArchiveName": "renamed-while-pending" }),
                )
            },
            sentence: RESOURCE_SENTENCE,
        },
        Row {
            case: "the resource surface asked for a new retention",
            request: |id| {
                (
                    "UpdateArchive",
                    json!({
                        "ArchiveId": id,
                        "Retention": { "RetentionPeriod": "SIX_MONTHS" },
                    }),
                )
            },
            sentence: RESOURCE_SENTENCE,
        },
        Row {
            case: "the resource surface asked for both at once",
            request: |id| {
                (
                    "UpdateArchive",
                    json!({
                        "ArchiveId": id,
                        "ArchiveName": "renamed-and-retained-while-pending",
                        "Retention": { "RetentionPeriod": "NINE_MONTHS" },
                    }),
                )
            },
            sentence: RESOURCE_SENTENCE,
        },
        Row {
            case: "the job surface asked to start a search over the whole range",
            request: |id| {
                (
                    "StartArchiveSearch",
                    json!({
                        "ArchiveId": id,
                        "FromTimestamp": RANGE_FROM,
                        "ToTimestamp": RANGE_TO,
                        "MaxResults": 10,
                    }),
                )
            },
            sentence: JOB_SENTENCE,
        },
        Row {
            case: "the job surface asked to start a search over a narrower range",
            request: |id| {
                (
                    "StartArchiveSearch",
                    json!({
                        "ArchiveId": id,
                        "FromTimestamp": RANGE_FROM,
                        "ToTimestamp": RANGE_FROM + 60.0,
                        "MaxResults": 1,
                    }),
                )
            },
            sentence: JOB_SENTENCE,
        },
        Row {
            case: "the job surface asked for the search listing",
            request: |id| ("ListArchiveSearches", json!({ "ArchiveId": id })),
            sentence: JOB_SENTENCE,
        },
        Row {
            case: "the job surface asked for one page of the search listing",
            request: |id| {
                (
                    "ListArchiveSearches",
                    json!({ "ArchiveId": id, "PageSize": 1 }),
                )
            },
            sentence: JOB_SENTENCE,
        },
        Row {
            case: "the job surface asked for the export listing",
            request: |id| ("ListArchiveExports", json!({ "ArchiveId": id })),
            sentence: JOB_SENTENCE,
        },
        Row {
            case: "the job surface asked for one page of the export listing",
            request: |id| {
                (
                    "ListArchiveExports",
                    json!({ "ArchiveId": id, "PageSize": 1 }),
                )
            },
            sentence: JOB_SENTENCE,
        },
    ]
}

#[tokio::test]
async fn each_surface_words_the_state_gate_in_its_own_fixed_sentence() {
    let harness = Harness::new();
    let archive_id = harness.create("gate-wording").await;
    harness.delete(&archive_id).await;

    for row in rows() {
        let (operation, body) = (row.request)(&archive_id);
        let case = format!("{} ({operation})", row.case);
        let (status, out) = harness.call(operation, body).await;

        assert_eq!(
            status, 400,
            "case {case:?}: a non-ACTIVE archive is refused with 400, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {out:?}"
        );
        assert_eq!(
            error_message(&out),
            row.sentence,
            "case {case:?}: expected the sentence of that surface {:?}, got {out:?}",
            row.sentence
        );
        // The sentence is wholly fixed: it states neither the id the request carried nor the state
        // the archive is in.
        let message = error_message(&out);
        assert!(
            !message.contains(archive_id.as_str()) && !message.contains("PENDING_DELETION"),
            "case {case:?}: the message must echo neither the id nor the state, got {message:?}"
        );
    }

    // The two surfaces really do word it differently, which is what the rows above assert one at a
    // time: a client reading both sentences cannot be told the same one twice.
    assert_ne!(
        RESOURCE_SENTENCE, JOB_SENTENCE,
        "the two surfaces of this gate state different sentences"
    );

    // None of those refusals changed the archive: it still reads back under the name it was
    // created with, in the state the delete left it in.
    let (status, after) = harness
        .call("GetArchive", json!({ "ArchiveId": &archive_id }))
        .await;
    assert_eq!(
        status, 200,
        "an archive pending deletion must still resolve, got {status} {after:?}"
    );
    assert_eq!(
        (
            after["ArchiveName"].as_str(),
            after["ArchiveState"].as_str()
        ),
        (Some("gate-wording"), Some("PENDING_DELETION")),
        "the refused requests must have changed nothing, got {after:?}"
    );
}

#[tokio::test]
async fn an_active_archive_is_served_by_both_surfaces() {
    // The boundary of the rule: the sentences above answer the STATE of the archive, so an archive
    // that is `ACTIVE` is served by the very same calls. Rows differ along the surface and the
    // operation, as the table does.
    let harness = Harness::new();
    let archive_id = harness.create("gate-served").await;

    let (status, renamed) = harness
        .call(
            "UpdateArchive",
            json!({ "ArchiveId": &archive_id, "ArchiveName": "gate-served-renamed" }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the resource surface\": an ACTIVE archive takes a rename, got {status} {renamed:?}"
    );

    for (case, operation, body) in [
        (
            "the search listing",
            "ListArchiveSearches",
            json!({ "ArchiveId": &archive_id }),
        ),
        (
            "the export listing",
            "ListArchiveExports",
            json!({ "ArchiveId": &archive_id }),
        ),
        (
            "a new search job",
            "StartArchiveSearch",
            json!({
                "ArchiveId": &archive_id,
                "FromTimestamp": RANGE_FROM,
                "ToTimestamp": RANGE_TO,
                "MaxResults": 10,
            }),
        ),
    ] {
        let (status, out) = harness.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an ACTIVE archive is served by {operation}, got {status} {out:?}"
        );
    }
}
