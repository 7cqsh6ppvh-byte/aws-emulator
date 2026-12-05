// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the SENTENCE `CancelJobExecution` refuses a stale
//! `expectedVersion` with.
//!
//! `CancelJobExecution$expectedVersion` is the optimistic-concurrency guard in front of the
//! write — "(Optional) The expected current version of the job execution. Each time you
//! update the job execution, its version is incremented. If the version of the job
//! execution stored in Jobs does not match, the update is rejected" — and the model gives
//! that rejection its own `VersionConflictException` (HTTP 409), "An exception thrown when
//! the version of an entity specified with the expectedVersion parameter does not match the
//! latest version in the system".
//!
//! The rule under test: the guard is the job EXECUTION's, not one operation's, so the
//! refusal is one fixed sentence whose only variable parts are the version the request
//! asked for and the version the record stands at, in that order:
//!
//! ```text
//! Expected version <expectedVersion> but found version <versionNumber>
//! ```
//!
//! It names neither the device nor the job, closes with no period, and is stated the same
//! way by every plane that applies the guard to these records — so a client that parses the
//! live version out of the refusal to re-issue its conditional cancel gets the same parse
//! here as it does from the device-facing report of the same execution.
//!
//! The table spans what the rule generalises over: WHERE the requested version sits
//! relative to the stored one (behind by one, far behind, ahead by one, far ahead), the
//! values `ExpectedVersion` (a long) admits outside the ordinals an execution ever carries
//! (zero, negative, the largest long), the version the RECORD stands at (its first, and
//! versions a device's reports carried it to), the `force` flag the request carried, and
//! the FORM of the two names the sentence must NOT substitute — rather than one recorded
//! request. The version the record IS at is driven too, so the sentence is shown to be the
//! refusal's and not an answer this operation gives every caller.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use service_common::iot_job_executions::{
    now_epoch_seconds, JobExecutionRecord, JobExecutionStore, FIRST_VERSION_NUMBER, STATUS_CANCELED,
    STATUS_QUEUED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for.
const REGION: &str = "us-east-1";

/// `x-amzn-errortype` for the version-conflict refusal, as this plane names the shape.
const VERSION_CONFLICT: &str = "VersionConflictException";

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
    /// One member of the `execution` a `DescribeJobExecution` answer reports.
    fn member(&self, name: &str) -> &Value {
        &self.body["execution"][name]
    }

    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it. The
/// engine handle is kept so a case can put a record at the version a device's own reports
/// would have carried it to.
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

    /// `CancelJobExecution` for one (thing, job) pair, with the `force` query and the
    /// `expectedVersion` the row asks for (absent when the row names none).
    async fn cancel(
        &self,
        thing_name: &str,
        job_id: &str,
        force: bool,
        expected_version: Option<i64>,
    ) -> Reply {
        let query = if force { "?force=true" } else { "" };
        let mut body = json!({});
        if let Some(expected) = expected_version {
            body["expectedVersion"] = json!(expected);
        }
        self.call(
            "PUT",
            &format!("/things/{thing_name}/jobs/{job_id}/cancel{query}"),
            Some(&body),
        )
        .await
    }

    async fn describe(&self, thing_name: &str, job_id: &str) -> Reply {
        self.call("GET", &format!("/things/{thing_name}/jobs/{job_id}"), None)
            .await
    }

    /// Mutate the stored execution of (thing, job) in the SHARED store, so a case can put a
    /// record at the version a device's own reports would have carried it to.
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

/// The sentence a stale `expectedVersion` is refused with: its fixed text, with the version
/// the request asked for and the version the record stands at substituted, in that order.
/// Written out here rather than imported, so the test pins the wording rather than
/// restating whatever the emulator happens to build.
fn expected_refusal(expected: i64, stored: i64) -> String {
    format!("Expected version {expected} but found version {stored}")
}

/// Create `job_id` targeting `thing`, leave its one execution `QUEUED` — the status a cancel
/// is admitted from — and put it at `version` with one detail pair, so a refused cancel is
/// shown to have written nothing.
async fn seed(emulator: &Emulator, thing: &str, job_id: &str, version: i64) {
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
                "document": r#"{"operation":"rotate-credentials"}"#,
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the job {job_id} must be creatable, got {} {:?}",
        created.status, created.body
    );

    let now = now_epoch_seconds();
    emulator.with_stored_execution(thing, job_id, move |record| {
        record.status = STATUS_QUEUED.to_string();
        record.version_number = version;
        record.step_timeout_expires_at = Some(now + 3_600);
        record
            .status_details
            .insert("stage".to_string(), "download".to_string());
    });
}

/// The longest `thingName` the model admits: `CancelJobExecution$thingName` targets
/// `ThingName`, declared with length 1..128.
const MAX_THING_NAME_LEN: usize = 128;
/// The longest `jobId` the model admits: `CancelJobExecution$jobId` targets `JobId`,
/// declared with length 1..64.
const MAX_JOB_ID_LEN: usize = 64;

/// One row: the version the record stands at, the `expectedVersion` the cancel names and the
/// `force` it carried.
struct Row {
    case: &'static str,
    /// A `thingName` of a form `ThingName` admits (`^[a-zA-Z0-9:_-]+$`, 1..128).
    thing: String,
    /// A `jobId` of a form `JobId` admits (`^[a-zA-Z0-9_-]+$`, 1..64).
    job_id: String,
    /// The `versionNumber` the stored execution is at when the cancel arrives.
    stored: i64,
    /// The `expectedVersion` the cancel names.
    expected: i64,
    force: bool,
}

impl Row {
    fn new(
        case: &'static str,
        thing: &str,
        job_id: &str,
        stored: i64,
        expected: i64,
        force: bool,
    ) -> Self {
        Self {
            case,
            thing: thing.to_string(),
            job_id: job_id.to_string(),
            stored,
            expected,
            force,
        }
    }
}

/// RULE: a `CancelJobExecution` whose `expectedVersion` is not the `versionNumber` the
/// addressed execution stands at is refused 409 `VersionConflictException` whose message is
/// the fixed sentence "Expected version <expectedVersion> but found version <versionNumber>"
/// — the requested version first, the stored one second, naming neither the thing nor the
/// job and closing with no period — and the refusal writes nothing.
#[tokio::test]
async fn a_stale_expected_version_is_refused_in_one_fixed_sentence() {
    let emulator = Emulator::new();

    // The pair at the published maxima of the two members the request path carries, built
    // from the declared lengths rather than written out: the sentence must substitute
    // neither, however long they are.
    let longest_thing = format!("{}9", "a".repeat(MAX_THING_NAME_LEN - 1));
    let longest_job_id = format!("{}9", "c".repeat(MAX_JOB_ID_LEN - 1));

    let rows: Vec<Row> = vec![
        // Where the requested version sits relative to the stored one: the guard is an
        // EXACT match, not a floor, so a version from the future is as wrong as a stale one.
        Row::new("one version behind", "behind-by-one", "ver-behind-one", 4, 3, false),
        Row::new("many versions behind", "behind-by-many", "ver-behind-many", 9, 1, true),
        Row::new("one version ahead", "ahead-by-one", "ver-ahead-one", 2, 3, false),
        Row::new(
            "far ahead of a freshly created execution",
            "ahead-by-many",
            "ver-ahead-many",
            FIRST_VERSION_NUMBER,
            FIRST_VERSION_NUMBER + 3,
            true,
        ),
        // Values `ExpectedVersion` (a long) admits that no execution's ordinal ever is:
        // they are the same guard failing, so they read as the same sentence.
        Row::new("zero, an ordinal no execution carries", "version-zero", "ver-zero", 2, 0, false),
        Row::new("a negative version", "version-negative", "ver-negative", 3, -5, true),
        Row::new(
            "the largest long the member admits",
            "version-max",
            "ver-max",
            2,
            i64::MAX,
            false,
        ),
        // The FORM of the two names the sentence must not substitute.
        Row::new(
            "names carrying every admitted character class",
            "Line:3_sensor-07",
            "Rollout_2026-Q1-wave7",
            5,
            2,
            false,
        ),
        Row::new(
            "names at their published lengths",
            &longest_thing,
            &longest_job_id,
            FIRST_VERSION_NUMBER,
            FIRST_VERSION_NUMBER + 1,
            true,
        ),
    ];

    for row in &rows {
        let label = row.case;
        let (thing, job_id) = (row.thing.as_str(), row.job_id.as_str());
        seed(&emulator, thing, job_id, row.stored).await;
        let before = emulator.describe(thing, job_id).await;
        assert_eq!(
            before.status, 200,
            "case {label:?}: the seeded execution must be readable, got {} {:?}",
            before.status, before.body
        );
        assert_eq!(
            before.member("versionNumber").as_i64(),
            Some(row.stored),
            "case {label:?}: the seeded execution must stand at version {}, got {:?}",
            row.stored,
            before.body
        );

        let refused = emulator
            .cancel(thing, job_id, row.force, Some(row.expected))
            .await;

        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (409, Some(VERSION_CONFLICT)),
            "case {label:?}: expected 409 {VERSION_CONFLICT}, got {} {:?} {:?}",
            refused.status,
            refused.error_code,
            refused.body
        );
        let message = refused.message();
        let expected = expected_refusal(row.expected, row.stored);
        assert_eq!(
            message, expected,
            "case {label:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(thing) && !message.contains(job_id),
            "case {label:?}: the refusal must name neither {thing} nor {job_id}, got \
             {message:?}"
        );
        assert!(
            !message.ends_with('.'),
            "case {label:?}: the refusal closes with no period, got {message:?}"
        );

        // The refusal wrote nothing: the execution reads back exactly as it did, still
        // queued at the version it stood at, with the pairs it already held.
        let still = emulator.describe(thing, job_id).await;
        assert_eq!(
            (still.status, still.body.clone()),
            (before.status, before.body.clone()),
            "case {label:?}: a refused cancel must change nothing, got {:?}",
            still.body
        );
        assert_eq!(
            still.member("status").as_str(),
            Some(STATUS_QUEUED),
            "case {label:?}: the refused execution stays {STATUS_QUEUED}, got {:?}",
            still.body
        );
    }
}

/// RULE (the same guard, read as what it is FOR): the version the refusal reports is the one
/// the record stands at, so a conditional cancel loop that parses it out and re-issues the
/// cancel makes progress — and once the accepted cancel has advanced the record, the version
/// the caller sent before is refused with the sentence naming the version that now stands.
#[tokio::test]
async fn the_reported_version_is_the_one_a_retry_succeeds_with() {
    let emulator = Emulator::new();

    // Every row drives the same walk from a different starting version, so the two numbers
    // the sentence carries are shown to come from the request and the record rather than
    // from one recorded pair of values.
    for stored in [FIRST_VERSION_NUMBER, 2, 7] {
        let thing = format!("retry-from-{stored}");
        let job_id = format!("ver-retry-{stored}");
        seed(&emulator, &thing, &job_id, stored).await;

        // A cancel naming a version the record is not at is refused, and the refusal states
        // the version that stands.
        let stale = stored - 1;
        let refused = emulator.cancel(&thing, &job_id, false, Some(stale)).await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (409, Some(VERSION_CONFLICT)),
            "case {stored}: expected 409 {VERSION_CONFLICT}, got {} {:?} {:?}",
            refused.status,
            refused.error_code,
            refused.body
        );
        let message = refused.message();
        let expected = expected_refusal(stale, stored);
        assert_eq!(
            message, expected,
            "case {stored}: expected {expected:?}, got {message:?}"
        );

        // The version the refusal named is the one the retry succeeds with: "Each time you
        // update the job execution, its version is incremented", so the accepted cancel
        // advances the record.
        let accepted = emulator.cancel(&thing, &job_id, false, Some(stored)).await;
        assert_eq!(
            accepted.status, 200,
            "case {stored}: the cancel naming the stored version must be accepted, got {} \
             {:?}",
            accepted.status, accepted.body
        );
        let read = emulator.describe(&thing, &job_id).await;
        assert_eq!(
            (
                read.member("status").as_str(),
                read.member("versionNumber").as_i64()
            ),
            (Some(STATUS_CANCELED), Some(stored + 1)),
            "case {stored}: the cancelled execution must read {STATUS_CANCELED} at version \
             {}, got {:?}",
            stored + 1,
            read.body
        );

        // The version the caller held before its cancel is now stale, and the guard is
        // applied BEFORE the status: the sentence names the version that now stands rather
        // than reporting the execution as one that cannot be cancelled again.
        let again = emulator.cancel(&thing, &job_id, false, Some(stored)).await;
        assert_eq!(
            (again.status, again.error_code.as_deref()),
            (409, Some(VERSION_CONFLICT)),
            "case {stored}: expected 409 {VERSION_CONFLICT} on the pre-cancel version, got \
             {} {:?} {:?}",
            again.status,
            again.error_code,
            again.body
        );
        let message = again.message();
        let expected = expected_refusal(stored, stored + 1);
        assert_eq!(
            message, expected,
            "case {stored}: expected {expected:?}, got {message:?}"
        );
    }
}

/// RULE (the same one, read as an invariant): the refusal depends only on the two versions,
/// so two different (thing, job) pairs whose executions stand at the same version are
/// refused the same `expectedVersion` with the IDENTICAL sentence — and a cancel that names
/// no `expectedVersion` at all is not guarded, whatever version the record is at.
#[tokio::test]
async fn the_refusal_depends_only_on_the_two_versions() {
    let emulator = Emulator::new();
    let stored = 6;
    let asked_for = 2;

    // Two pairs that share nothing but the version their executions stand at.
    let pairs = [
        ("plant-a:line-1", "wave-alpha"),
        ("plant-b_line-9", "rollout-beta-2026"),
    ];
    let mut seen: Vec<String> = Vec::new();
    for (thing, job_id) in pairs {
        seed(&emulator, thing, job_id, stored).await;
        let refused = emulator.cancel(thing, job_id, true, Some(asked_for)).await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (409, Some(VERSION_CONFLICT)),
            "pair {thing}/{job_id}: expected 409 {VERSION_CONFLICT}, got {} {:?} {:?}",
            refused.status,
            refused.error_code,
            refused.body
        );
        seen.push(refused.message());
    }
    let expected = expected_refusal(asked_for, stored);
    for ((thing, job_id), message) in pairs.iter().zip(&seen) {
        assert_eq!(
            message, &expected,
            "pair {thing}/{job_id}: expected {expected:?}, got {message:?}"
        );
    }

    // "(Optional)": a cancel that names no `expectedVersion` passes the guard it does not
    // invoke, so the same record at the same version is cancelled.
    let (thing, job_id) = ("plant-c-line-3", "unguarded-cancel");
    seed(&emulator, thing, job_id, stored).await;
    let accepted = emulator.cancel(thing, job_id, false, None).await;
    assert_eq!(
        accepted.status, 200,
        "an unguarded cancel must be accepted, got {} {:?}",
        accepted.status, accepted.body
    );
    let read = emulator.describe(thing, job_id).await;
    assert_eq!(
        (
            read.member("status").as_str(),
            read.member("versionNumber").as_i64()
        ),
        (Some(STATUS_CANCELED), Some(stored + 1)),
        "the unguarded cancel must leave the execution {STATUS_CANCELED} at version {}, got \
         {:?}",
        stored + 1,
        read.body
    );
}
