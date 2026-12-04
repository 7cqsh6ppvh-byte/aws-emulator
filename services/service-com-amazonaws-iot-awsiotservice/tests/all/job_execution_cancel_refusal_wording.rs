// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the SENTENCE `CancelJobExecution` refuses an un-cancelable
//! job execution with.
//!
//! `CancelJobExecution$force` states which statuses may be cancelled — "If true the job
//! execution will be canceled if it has status IN_PROGRESS or QUEUED, otherwise the job
//! execution will be canceled only if it has status QUEUED. If you attempt to cancel a job
//! execution that is IN_PROGRESS, and you do not set force to true, then an
//! InvalidStateTransitionException will be thrown" — and an execution that has already
//! finished moves no further. Every one of those is ONE error class of ONE operation, so
//! every one of them is refused 409 `InvalidStateTransitionException` carrying the same
//! fixed sentence, whose only variable parts are the thing and the job the request path
//! named:
//!
//! ```text
//! Job execution for thing <thingName> within job <jobId> cannot be canceled.
//! ```
//!
//! The sentence states neither the status the execution is in nor what a caller might do
//! instead, so a client that branches on the refusal text reads the same sentence whatever
//! status produced it.
//!
//! The table spans what the rule generalises over: the `JobExecutionStatus` the execution
//! is in (the status a device took it to, and every terminal status the model declares),
//! the `force` flag the request carried, and the FORM of the two names the sentence
//! substitutes (short, long, mixed case, digits, and the `:`/`_`/`-` characters
//! `ThingName` and `JobId` admit) — rather than one recorded request. The rows the rule
//! says must SUCCEED are driven too, so the wording is shown to be the refusal's and not
//! an answer this operation gives every caller.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use service_common::iot_job_executions::{
    now_epoch_seconds, JobExecutionRecord, JobExecutionStore, STATUS_CANCELED, STATUS_FAILED,
    STATUS_IN_PROGRESS, STATUS_QUEUED, STATUS_REJECTED, STATUS_SUCCEEDED, STATUS_TIMED_OUT,
};
use smithy_server_runtime::MultiServiceRouter;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for.
const REGION: &str = "us-east-1";

/// `x-amzn-errortype` for the state-transition refusal, as this plane names the shape.
const INVALID_STATE_TRANSITION: &str = "InvalidStateTransitionException";

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name:
/// the scope is how the router picks the claiming service.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it. The
/// engine handle is kept so a case can put a record in the status only the device-facing
/// plane reaches.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_code,
            body,
        }
    }

    async fn create_thing(&self, thing_name: &str) -> Reply {
        self.call("POST", &format!("/things/{thing_name}"), Some(&json!({})))
            .await
    }

    async fn create_job(&self, job_id: &str, request: &Value) -> Reply {
        self.call("PUT", &format!("/jobs/{job_id}"), Some(request))
            .await
    }

    /// `CancelJobExecution` for one (thing, job) pair, with the `force` query the row asks
    /// for.
    async fn cancel(&self, thing_name: &str, job_id: &str, force: bool) -> Reply {
        let query = if force { "?force=true" } else { "" };
        self.call(
            "PUT",
            &format!("/things/{thing_name}/jobs/{job_id}/cancel{query}"),
            Some(&json!({})),
        )
        .await
    }

    async fn describe(&self, thing_name: &str, job_id: &str) -> Reply {
        self.call("GET", &format!("/things/{thing_name}/jobs/{job_id}"), None)
            .await
    }

    /// Mutate the stored execution of (thing, job) in the SHARED store, so a case can put
    /// a record in a status only the device-facing plane reaches.
    fn with_stored_execution<F>(&self, thing_name: &str, job_id: &str, mutate: F)
    where
        F: FnOnce(&mut JobExecutionRecord),
    {
        let store = self.engine.state::<JobExecutionStore>();
        let mut store = store.lock();
        let index = store
            .execution_index(thing_name, job_id, None)
            .unwrap_or_else(|| panic!("{thing_name} must hold an execution of {job_id}"));
        mutate(
            store
                .record_mut(thing_name, index)
                .expect("the index came from this store"),
        );
    }
}

/// The ARN a `targets` entry names a device by.
fn target_arn(thing_name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{thing_name}")
}

/// The sentence this operation refuses an un-cancelable execution with: its fixed text,
/// with the thing and the job the request path named substituted into it.
fn expected_refusal(thing_name: &str, job_id: &str) -> String {
    format!("Job execution for thing {thing_name} within job {job_id} cannot be canceled.")
}

/// Create `job_id` targeting `thing` and put its one execution in the status the row needs.
async fn seed(emulator: &Emulator, thing: &str, job_id: &str, status: &str) {
    let registered = emulator.create_thing(thing).await;
    assert_eq!(
        registered.status, 200,
        "the targeted device {thing} must be registrable, got {} {:?}",
        registered.status, registered.body
    );
    let created = emulator
        .create_job(
            job_id,
            &json!({
                "targets": [target_arn(thing)],
                "document": r#"{"operation":"reboot"}"#,
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the job {job_id} must be creatable, got {} {:?}",
        created.status, created.body
    );

    let now = now_epoch_seconds();
    let status = status.to_string();
    let started = status != STATUS_QUEUED;
    emulator.with_stored_execution(thing, job_id, move |record| {
        record.status = status;
        if started {
            record.started_at = Some(now - 60);
        }
    });
}

/// The longest `thingName` the model admits: `CancelJobExecution$thingName` targets
/// `ThingName`, declared with length 1..128.
const MAX_THING_NAME_LEN: usize = 128;
/// The longest `jobId` the model admits: `CancelJobExecution$jobId` targets `JobId`,
/// declared with length 1..64.
const MAX_JOB_ID_LEN: usize = 64;

/// One row: the status the execution is in, the `force` the cancel carries, and whether
/// the rule admits that cancel.
struct Row {
    case: &'static str,
    /// A `thingName` of a form `ThingName` admits (`^[a-zA-Z0-9:_-]+$`, 1..128).
    thing: String,
    /// A `jobId` of a form `JobId` admits (`^[a-zA-Z0-9_-]+$`, 1..64).
    job_id: String,
    /// The `JobExecutionStatus` the execution is in when the cancel arrives.
    before: &'static str,
    force: bool,
    /// Whether the rule lets this cancel proceed.
    cancelable: bool,
}

impl Row {
    /// A row naming its pair as string literals.
    fn new(
        case: &'static str,
        thing: &str,
        job_id: &str,
        before: &'static str,
        force: bool,
        cancelable: bool,
    ) -> Self {
        Self {
            case,
            thing: thing.to_string(),
            job_id: job_id.to_string(),
            before,
            force,
            cancelable,
        }
    }
}

/// RULE: `CancelJobExecution` refuses a cancel the addressed execution's status does not
/// admit — an execution a device took up that the request did not force, and an execution
/// that already finished — with 409 `InvalidStateTransitionException` whose message is the
/// fixed sentence "Job execution for thing <thingName> within job <jobId> cannot be
/// canceled.", naming only the pair the request path addressed and stating neither the
/// status nor a remedy; a cancel the status DOES admit answers 200.
#[tokio::test]
async fn an_uncancelable_execution_is_refused_in_one_fixed_sentence() {
    let emulator = Emulator::new();

    // The pair at the published maxima of the two members the sentence substitutes, built
    // from the declared lengths rather than written out, so each name is exactly as long
    // as its member admits.
    let longest_thing = format!("{}9", "a".repeat(MAX_THING_NAME_LEN - 1));
    let longest_job_id = format!("{}9", "c".repeat(MAX_JOB_ID_LEN - 1));

    let rows: Vec<Row> = vec![
        // The status `force` decides: taken up by its device, and not forced. The three
        // rows differ only in the FORM of the pair the sentence substitutes.
        Row::new(
            "taken up by the device, not forced",
            "t",
            "j",
            STATUS_IN_PROGRESS,
            false,
            false,
        ),
        Row::new(
            "taken up by the device, not forced, names carrying every admitted character \
             class",
            "Line:3_sensor-07",
            "Rollout_2026-Q1-wave7",
            STATUS_IN_PROGRESS,
            false,
            false,
        ),
        Row::new(
            "taken up by the device, not forced, names at their published lengths",
            &longest_thing,
            &longest_job_id,
            STATUS_IN_PROGRESS,
            false,
            false,
        ),
        // Every terminal `JobExecutionStatus` the model declares: the execution has
        // finished, so it moves no further whether or not the cancel forced it.
        Row::new(
            "already cancelled, forced",
            "already-canceled",
            "terminal-canceled",
            STATUS_CANCELED,
            true,
            false,
        ),
        Row::new(
            "completed by the device, not forced",
            "completed",
            "terminal-succeeded",
            STATUS_SUCCEEDED,
            false,
            false,
        ),
        Row::new(
            "failed on the device, forced",
            "failed",
            "terminal-failed",
            STATUS_FAILED,
            true,
            false,
        ),
        Row::new(
            "refused by the device, not forced",
            "rejected",
            "terminal-rejected",
            STATUS_REJECTED,
            false,
            false,
        ),
        Row::new(
            "finished by a timer, forced",
            "timed-out",
            "terminal-timed-out",
            STATUS_TIMED_OUT,
            true,
            false,
        ),
        // The statuses the rule admits: queued either way, taken up when forced.
        Row::new(
            "still queued, not forced",
            "queued-plain",
            "queued-unforced",
            STATUS_QUEUED,
            false,
            true,
        ),
        Row::new(
            "still queued, forced",
            "queued-forced",
            "queued-forced-cancel",
            STATUS_QUEUED,
            true,
            true,
        ),
        Row::new(
            "taken up by the device, forced",
            "in-progress-forced",
            "forced-cancel",
            STATUS_IN_PROGRESS,
            true,
            true,
        ),
    ];

    for row in &rows {
        let label = row.case;
        let (thing, job_id) = (row.thing.as_str(), row.job_id.as_str());
        seed(&emulator, thing, job_id, row.before).await;
        let before = emulator.describe(thing, job_id).await;
        assert_eq!(
            before.status, 200,
            "case {label:?}: the seeded execution must be readable, got {} {:?}",
            before.status, before.body
        );

        let answered = emulator.cancel(thing, job_id, row.force).await;

        if row.cancelable {
            assert_eq!(
                answered.status, 200,
                "case {label:?}: the cancel must be accepted, got {} {:?}",
                answered.status, answered.body
            );
            let read = emulator.describe(thing, job_id).await;
            assert_eq!(
                read.body["execution"]["status"].as_str(),
                Some(STATUS_CANCELED),
                "case {label:?}: the cancelled execution must read {STATUS_CANCELED}, \
                 got {:?}",
                read.body
            );
            continue;
        }

        assert_eq!(
            (answered.status, answered.error_code.as_deref()),
            (409, Some(INVALID_STATE_TRANSITION)),
            "case {label:?}: expected 409 {INVALID_STATE_TRANSITION}, got {} {:?} {:?}",
            answered.status,
            answered.error_code,
            answered.body
        );
        let message = answered.message();
        let expected = expected_refusal(thing, job_id);
        assert_eq!(
            message, expected,
            "case {label:?}: expected {expected:?}, got {message:?}"
        );

        // The refusal wrote nothing: the execution reads back exactly as it did.
        let still = emulator.describe(thing, job_id).await;
        assert_eq!(
            (still.status, still.body.clone()),
            (before.status, before.body.clone()),
            "case {label:?}: a refused cancel must change nothing, got {:?}",
            still.body
        );
    }
}

/// RULE (the same one, read as an invariant): the refusal of an un-cancelable execution
/// reads IDENTICALLY whichever status produced it — it names no status — so the sentence
/// one (thing, job) pair is refused with does not depend on how its execution finished.
#[tokio::test]
async fn the_refusal_sentence_does_not_depend_on_the_status() {
    let emulator = Emulator::new();
    let thing = "one-device";
    let job_id = "one-job";
    seed(&emulator, thing, job_id, STATUS_IN_PROGRESS).await;

    // Every status this operation refuses, walked over the SAME execution: the device-facing
    // plane is what puts the record in each of them, and the cancel is refused in one
    // sentence each time.
    let statuses = [
        STATUS_IN_PROGRESS,
        STATUS_SUCCEEDED,
        STATUS_FAILED,
        STATUS_REJECTED,
        STATUS_TIMED_OUT,
        STATUS_CANCELED,
    ];
    let mut seen: Vec<String> = Vec::new();
    for status in statuses {
        let next = status.to_string();
        emulator.with_stored_execution(thing, job_id, move |record| {
            record.status = next;
        });
        // `force` is irrelevant to every row but the first, which is the one the flag
        // decides — so this walk never forces, and the first row is the unforced one.
        let refused = emulator.cancel(thing, job_id, false).await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (409, Some(INVALID_STATE_TRANSITION)),
            "status {status:?}: expected 409 {INVALID_STATE_TRANSITION}, got {} {:?} {:?}",
            refused.status,
            refused.error_code,
            refused.body
        );
        seen.push(refused.message());
    }

    let expected = expected_refusal(thing, job_id);
    for (status, message) in statuses.iter().zip(&seen) {
        assert_eq!(
            message, &expected,
            "status {status:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(status),
            "status {status:?}: the refusal must name no status, got {message:?}"
        );
    }
}
