// SPDX-License-Identifier: CC0-1.0

//! What the archive-scoped JOB operations SAY when the archive they were handed is stored but
//! is no longer `ACTIVE`, over the wire.
//!
//! Every assertion goes through the real request path — `MultiServiceRouter::dispatch` with
//! `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so what it
//! pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULE: an archive-scoped job operation handed an `ArchiveId` that resolves to a stored
//! archive outside `ACTIVE` refuses the request with HTTP 400 and the modelled
//! `ValidationException` (`@httpError 400`, the only validation failure these operations model
//! — `smithy_query(query="operation",operation="ListArchiveSearches,ListArchiveExports,StartArchiveSearch")`),
//! and its `Message` is ONE sentence of fixed text, the same bytes for every one of those
//! operations: it carries no variable part, so it states neither the `ArchiveId` the request
//! named, nor the archive's name, nor the state the archive is in.
//!
//! The table spans what that generalises over: the attributes the refused archive was created
//! with (bare name; a retention period; tags; both), whether it had already run a job to
//! completion before it stopped being `ACTIVE`, which job operation the client called, and
//! what else that request carried (a page size at each end of `PageSize`'s modelled 1..50
//! range, a search over two different ranges and at both ends of `SearchMaxResults`' modelled
//! 0..1000 range). The sentence is required to be invariant across every one of those rows,
//! which is asserted once over the set of answers as well as row by row.
//!
//! `archive_not_active_wording_per_surface.rs` pins how this sentence differs from the archive
//! RESOURCE surface's own, and `archive_state_gate_and_arn.rs` pins the gate's status and error
//! shape; this suite is about the job surface's sentence being one fixed text whatever the
//! archive and whatever the request. Nothing here waits for a fixed time: where a job's
//! completion matters, the CONDITION is polled for.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the suite signs for.
const REGION: &str = "us-east-2";

/// The whole message an archive-scoped job operation answers a non-`ACTIVE` archive with,
/// spelled out here rather than read off the implementation so a change of wording fails this
/// suite.
const JOB_NOT_ACTIVE: &str = "Archive is not active.";

/// The `ArchiveState` a deleted archive is left in (the model's `ArchiveState` enum is
/// `ACTIVE | PENDING_DELETION`, `smithy_query(query="shape",shape="ArchiveState")`), which the
/// refusal must not echo either.
const ARCHIVE_STATE_PENDING_DELETION: &str = "PENDING_DELETION";

/// The `SearchState` a job reports once its completion has fallen due.
const SEARCH_STATE_COMPLETED: &str = "COMPLETED";

/// How long this suite waits for a job's completion to fall due before giving up. Generously
/// past the service's own completion span, since what is waited for is a CONDITION (the job
/// reports `COMPLETED`) and not a duration.
const COMPLETION_DEADLINE: Duration = Duration::from_secs(60);

/// How often it looks again while waiting for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The two instants the searches below are asked over. Any pair inside `Timestamp`'s range
/// does; these are epoch seconds a day apart.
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
        // The signature itself is not under test here, and the fixed test credential below is
        // not this process's signing key.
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

    /// Create an archive from a whole `CreateArchive` body and return its `ArchiveId`.
    async fn create(&self, case: &str, body: Value) -> String {
        let (status, out) = self.call("CreateArchive", body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateArchive must answer 200, got {status} {out:?}"
        );
        out["ArchiveId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateArchive returned no ArchiveId: {out:?}"))
            .to_string()
    }

    /// Submit a search on `archive_id` and return its `SearchId`.
    async fn start_search(&self, case: &str, archive_id: &str) -> String {
        let (status, out) = self
            .call(
                "StartArchiveSearch",
                json!({
                    "ArchiveId": archive_id,
                    "FromTimestamp": RANGE_FROM,
                    "ToTimestamp": RANGE_TO,
                    "MaxResults": 10,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: StartArchiveSearch must answer 200 while the archive is ACTIVE, got \
             {status} {out:?}"
        );
        out["SearchId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: StartArchiveSearch returned no SearchId: {out:?}")
            })
            .to_string()
    }

    /// `DeleteArchive` the archive, which takes it out of `ACTIVE`, and check it reads back in
    /// the state that gate answers.
    async fn delete(&self, case: &str, archive_id: &str) {
        let (status, out) = self
            .call("DeleteArchive", json!({ "ArchiveId": archive_id }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteArchive must answer 200, got {status} {out:?}"
        );
        let (status, after) = self
            .call("GetArchive", json!({ "ArchiveId": archive_id }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a deleted archive must still resolve, got {status} {after:?}"
        );
        assert_eq!(
            after["ArchiveState"].as_str(),
            Some(ARCHIVE_STATE_PENDING_DELETION),
            "case {case:?}: the deletion must take the archive out of ACTIVE, got {after:?}"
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

/// One refused archive: what it varies, the `CreateArchive` body that makes it, and whether a
/// job of it is let run to completion before the archive stops being `ACTIVE`.
struct ArchiveRow {
    case: &'static str,
    name: &'static str,
    create: fn(&str) -> Value,
    complete_a_job_first: bool,
}

/// The archives this gate is read through. `Retention` values are of the model's
/// `RetentionPeriod` enum (`smithy_query(query="shape",shape="RetentionPeriod")`).
fn archive_rows() -> Vec<ArchiveRow> {
    vec![
        ArchiveRow {
            case: "an archive created with nothing but a name",
            name: "job-gate-bare",
            create: |name| json!({ "ArchiveName": name }),
            complete_a_job_first: false,
        },
        ArchiveRow {
            case: "an archive created with a retention period",
            name: "job-gate-retained",
            create: |name| {
                json!({
                    "ArchiveName": name,
                    "Retention": { "RetentionPeriod": "THREE_MONTHS" },
                })
            },
            complete_a_job_first: false,
        },
        ArchiveRow {
            case: "an archive created with tags",
            name: "job-gate-tagged",
            create: |name| {
                json!({
                    "ArchiveName": name,
                    "Tags": [{ "Key": "team", "Value": "mail" }],
                })
            },
            complete_a_job_first: false,
        },
        ArchiveRow {
            case: "an archive that had already completed a search of its own",
            name: "job-gate-after-completed-search",
            create: |name| {
                json!({
                    "ArchiveName": name,
                    "Retention": { "RetentionPeriod": "EIGHTEEN_MONTHS" },
                    "Tags": [{ "Key": "stage", "Value": "test" }],
                })
            },
            complete_a_job_first: true,
        },
    ]
}

/// One refused call: what it varies and the request to make for a given `ArchiveId`.
///
/// `StartArchiveExport` and `StopArchiveExport` are left out: they are still scaffolds, so they
/// answer 501 for every input and reach no state gate.
fn job_calls(archive_id: &str) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "the search listing, unpaged",
            "ListArchiveSearches",
            json!({ "ArchiveId": archive_id }),
        ),
        (
            "the search listing, smallest page",
            "ListArchiveSearches",
            json!({ "ArchiveId": archive_id, "PageSize": 1 }),
        ),
        (
            "the export listing, largest page",
            "ListArchiveExports",
            json!({ "ArchiveId": archive_id, "PageSize": 50 }),
        ),
        (
            "the export listing, unpaged",
            "ListArchiveExports",
            json!({ "ArchiveId": archive_id }),
        ),
        (
            "a new search over the whole range, no results asked for",
            "StartArchiveSearch",
            json!({
                "ArchiveId": archive_id,
                "FromTimestamp": RANGE_FROM,
                "ToTimestamp": RANGE_TO,
                "MaxResults": 0,
            }),
        ),
        (
            "a new filtered search over a minute, every result asked for",
            "StartArchiveSearch",
            json!({
                "ArchiveId": archive_id,
                "FromTimestamp": RANGE_FROM,
                "ToTimestamp": RANGE_FROM + 60.0,
                "MaxResults": 1000,
                "Filters": {
                    "Include": [{
                        "StringExpression": {
                            "Evaluate": { "Attribute": "SUBJECT" },
                            "Operator": "CONTAINS",
                            "Values": ["invoice"],
                        }
                    }]
                },
            }),
        ),
    ]
}

/// Look again at `search_id` until the job reports `COMPLETED` or [`COMPLETION_DEADLINE`]
/// passes. The CONDITION is waited for, never a fixed time.
async fn poll_until_completed(harness: &Harness, case: &str, search_id: &str) {
    let deadline = Instant::now() + COMPLETION_DEADLINE;
    loop {
        let (status, out) = harness
            .call("GetArchiveSearch", json!({ "SearchId": search_id }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetArchiveSearch must answer 200 while the archive is ACTIVE, got \
             {status} {out:?}"
        );
        if out["Status"]["State"].as_str() == Some(SEARCH_STATE_COMPLETED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the search never reported {SEARCH_STATE_COMPLETED}, last read {out:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn every_archive_job_operation_states_one_fixed_not_active_sentence() {
    let harness = Harness::new();
    // Every answer this suite read, so the sentence can be asserted invariant over the whole
    // table and not only row by row.
    let mut sentences: BTreeSet<String> = BTreeSet::new();

    for row in archive_rows() {
        let archive_id = harness.create(row.case, (row.create)(row.name)).await;
        if row.complete_a_job_first {
            let search_id = harness.start_search(row.case, &archive_id).await;
            poll_until_completed(&harness, row.case, &search_id).await;
        }

        // Positive control: while the archive is ACTIVE every one of these calls is served, so
        // what the rows below read is the archive's STATE and not the request's shape.
        for (variant, operation, body) in job_calls(&archive_id) {
            let case = format!("{} / {variant} ({operation})", row.case);
            let (status, out) = harness.call(operation, body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: an ACTIVE archive must be served, got {status} {out:?}"
            );
        }

        harness.delete(row.case, &archive_id).await;

        for (variant, operation, body) in job_calls(&archive_id) {
            let case = format!("{} / {variant} ({operation})", row.case);
            let (status, out) = harness.call(operation, body).await;

            assert_eq!(
                status, 400,
                "case {case:?}: a non-ACTIVE archive must be refused with 400, got {status} \
                 {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {out:?}"
            );
            let message = error_message(&out);
            assert_eq!(
                message, JOB_NOT_ACTIVE,
                "case {case:?}: expected the job surface's sentence {JOB_NOT_ACTIVE:?}, got \
                 {message:?} in {out:?}"
            );
            // The sentence is wholly fixed: no part of it comes from the request or from state.
            assert!(
                !message.contains(archive_id.as_str())
                    && !message.contains(row.name)
                    && !message.contains(ARCHIVE_STATE_PENDING_DELETION),
                "case {case:?}: the message must echo neither the id, the name nor the state, \
                 got {message:?}"
            );
            sentences.insert(message);
        }
    }

    assert_eq!(
        sentences,
        BTreeSet::from([JOB_NOT_ACTIVE.to_string()]),
        "every archive-scoped job refusal must state the one sentence {JOB_NOT_ACTIVE:?}, read \
         {sentences:?}"
    );
}
