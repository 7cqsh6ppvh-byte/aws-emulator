// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `CancelJobExecution`: the control plane cancels ONE
//! execution of one job on one device in the SHARED job-execution store
//! (`service_common::iot_job_executions`) the IoT Jobs data plane serves, and
//! `DescribeJobExecution` reports what it wrote.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! `PUT /things/{thingName}/jobs/{jobId}/cancel` signed for the `iot` signing name —
//! after creating the job through `PUT /jobs/{jobId}`, and reads the result back through
//! `GET /things/{thingName}/jobs/{jobId}`, so what the cancel wrote and what a later
//! reader sees cannot disagree.
//!
//! The rules under test:
//!
//! * a cancel moves the addressed execution to the terminal `CANCELED` status, records
//!   `forceCanceled` from the `force` the request carried, disarms the armed timers and
//!   advances the record's `versionNumber` — the version
//!   `CancelJobExecution$expectedVersion` is matched against ("Each time you update the
//!   job execution, its version is incremented");
//! * the `statusDetails` the request carries become the execution's name/value pairs,
//!   while an absent member leaves the stored pairs unchanged ("If not specified, the
//!   statusDetails are unchanged");
//! * `JobExecution$statusDetails` targets the STRUCTURE `JobExecutionStatusDetails`, so a
//!   read reports that structure for every execution and the `detailsMap` inside it only
//!   while the execution carries a pair;
//! * `force` decides which statuses may be cancelled — "If true the job execution will be
//!   canceled if it has status IN_PROGRESS or QUEUED, otherwise the job execution will be
//!   canceled only if it has status QUEUED" — and an execution that already finished moves
//!   no further: both are the modelled `InvalidStateTransitionException` (409);
//! * a mismatched `expectedVersion` is the modelled `VersionConflictException` (409), a
//!   `statusDetails` map no execution may hold is the modelled `InvalidRequestException`
//!   (400), and a pair the store holds no execution for is the modelled
//!   `ResourceNotFoundException` (404) — and every one of those refusals writes nothing.
//!
//! Each table spans what its rule generalises over — the status the execution is in, the
//! `force` flag, the version the record is at, how many detail pairs the request carries
//! and how many the record already held — rather than one recorded request.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use service_common::iot_job_executions::{
    now_epoch_seconds, JobExecutionRecord, JobExecutionStore, MAX_STATUS_DETAIL_NAME_LEN,
    MAX_STATUS_DETAIL_PAIRS, MAX_STATUS_DETAIL_VALUE_LEN, STATUS_CANCELED, STATUS_IN_PROGRESS,
    STATUS_QUEUED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for.
const REGION: &str = "us-east-1";

/// `x-amzn-errortype` for the shape AWS IoT names QUALIFIED with its API doc namespace.
const INVALID_REQUEST: &str = "InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/";
/// `x-amzn-errortype` for the shapes this plane names bare.
const NOT_FOUND: &str = "ResourceNotFoundException";
const INVALID_STATE_TRANSITION: &str = "InvalidStateTransitionException";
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
/// engine handle is kept so a case can put a record in a state only the device-facing
/// plane reaches (a status, a version, a detail map, an armed timer).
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

    /// `CreateThing`: a job targets DEVICES of this account, so every targeted thing is
    /// registered before the job that names it.
    async fn create_thing(&self, thing_name: &str) -> Reply {
        self.call("POST", &format!("/things/{thing_name}"), Some(&json!({})))
            .await
    }

    async fn create_job(&self, job_id: &str, request: &Value) -> Reply {
        self.call("PUT", &format!("/jobs/{job_id}"), Some(request))
            .await
    }

    /// `CancelJobExecution` for one (thing, job) pair, with the `force` query and the body
    /// members the row asks for.
    async fn cancel(&self, thing_name: &str, job_id: &str, force: bool, body: &Value) -> Reply {
        let query = if force { "?force=true" } else { "" };
        self.call(
            "PUT",
            &format!("/things/{thing_name}/jobs/{job_id}/cancel{query}"),
            Some(body),
        )
        .await
    }

    async fn describe(&self, thing_name: &str, job_id: &str) -> Reply {
        self.call("GET", &format!("/things/{thing_name}/jobs/{job_id}"), None)
            .await
    }

    /// Mutate the stored execution of (thing, job) in the SHARED store, so a case can put
    /// a record in a state only the device-facing plane reaches.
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

/// Create `job_id` targeting `thing`, then put its one execution in the state the case
/// needs: the status a device would have left it in, the version it was carried to, the
/// detail pairs it already holds and a step timer armed well into the future (so a cancel
/// is shown to disarm it).
async fn seed(
    emulator: &Emulator,
    thing: &str,
    job_id: &str,
    status: &str,
    version: i64,
    stored_details: &[(&str, &str)],
) {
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
    let pairs: Vec<(String, String)> = stored_details
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    emulator.with_stored_execution(thing, job_id, move |record| {
        record.status = status;
        record.version_number = version;
        if started {
            record.started_at = Some(now - 60);
        }
        record.step_timeout_expires_at = Some(now + 3_600);
        for (name, value) in pairs {
            record.status_details.insert(name, value);
        }
    });
}

/// The `statusDetails` member a request carries, as the wire map.
fn details_body(pairs: &[(&str, &str)]) -> Value {
    let mut map = Map::new();
    for (name, value) in pairs {
        map.insert((*name).to_string(), json!(*value));
    }
    Value::Object(map)
}

/// Ten pairs — [`MAX_STATUS_DETAIL_PAIRS`], the published maximum a job execution's
/// `statusDetails` may hold ("You can specify at most 10 name/value pairs").
const TEN_PAIRS: &[(&str, &str)] = &[
    ("stage", "verify"),
    ("attempt", "3"),
    ("reason", "retired"),
    ("operator", "fleet-ops"),
    ("ticket", "OPS-17"),
    ("region", "us-east-1"),
    ("firmware", "7.2.1"),
    ("rollback", "true"),
    ("channel", "stable"),
    ("note", "superseded-by-the-next-wave"),
];

/// One row of the cancel table.
struct CancelCase {
    case: &'static str,
    job_id: &'static str,
    thing: &'static str,
    /// The `JobExecutionStatus` the execution is in when the cancel arrives.
    before: &'static str,
    /// The pairs the record already holds.
    stored_details: &'static [(&'static str, &'static str)],
    /// The `versionNumber` the record is at when the cancel arrives.
    version_before: i64,
    force: bool,
    /// The `statusDetails` the cancel carries; `None` leaves the member out.
    details: Option<&'static [(&'static str, &'static str)]>,
    /// Whether the cancel names the stored version as its `expectedVersion`.
    names_expected_version: bool,
    /// The `detailsMap` the read must report afterwards; empty means no map at all.
    expected_details: &'static [(&'static str, &'static str)],
}

/// RULE: a cancel of one job execution records the terminal `CANCELED` status, the `force`
/// it was made with and the `statusDetails` it supplied (leaving the stored pairs alone
/// when it supplies none), disarms the execution's timers and advances the record's
/// `versionNumber` — and `DescribeJobExecution` reports exactly that.
#[tokio::test]
async fn a_cancel_records_the_status_the_force_the_details_and_the_next_version() {
    let emulator = Emulator::new();

    // The rows differ in the status the execution is cancelled from, the `force` flag, the
    // version the record is at, whether the cancel carries `statusDetails` at all, how
    // many pairs it carries (none, one, three and the published maximum), whether the
    // record already held pairs, and whether the cancel states an `expectedVersion`.
    let cases: &[CancelCase] = &[
        CancelCase {
            case: "queued, nothing stated",
            job_id: "cancel-execution-bare",
            thing: "cancel-bare",
            before: STATUS_QUEUED,
            stored_details: &[],
            version_before: 1,
            force: false,
            details: None,
            names_expected_version: false,
            expected_details: &[],
        },
        CancelCase {
            case: "queued with one audit pair",
            job_id: "cancel-execution-one-pair",
            thing: "cancel-one-pair",
            before: STATUS_QUEUED,
            stored_details: &[],
            version_before: 1,
            force: false,
            details: Some(&[("reason", "retired")]),
            names_expected_version: false,
            expected_details: &[("reason", "retired")],
        },
        CancelCase {
            case: "queued, three pairs and the version it expects",
            job_id: "cancel-execution-three-pairs",
            thing: "cancel-three-pairs",
            before: STATUS_QUEUED,
            stored_details: &[],
            version_before: 5,
            force: false,
            details: Some(&[
                ("reason", "superseded"),
                ("operator", "fleet-ops"),
                ("ticket", "OPS-17"),
            ]),
            names_expected_version: true,
            expected_details: &[
                ("reason", "superseded"),
                ("operator", "fleet-ops"),
                ("ticket", "OPS-17"),
            ],
        },
        CancelCase {
            case: "in progress, forced, the supplied pairs replace the device's",
            job_id: "cancel-execution-forced",
            thing: "cancel-forced",
            before: STATUS_IN_PROGRESS,
            stored_details: &[("stage", "download")],
            version_before: 4,
            force: true,
            details: Some(&[("reason", "recalled")]),
            names_expected_version: false,
            expected_details: &[("reason", "recalled")],
        },
        CancelCase {
            case: "in progress, forced, no member leaves the device's pairs alone",
            job_id: "cancel-execution-keeps-details",
            thing: "cancel-keeps-details",
            before: STATUS_IN_PROGRESS,
            stored_details: &[("stage", "verify"), ("attempt", "3")],
            version_before: 7,
            force: true,
            details: None,
            names_expected_version: true,
            expected_details: &[("stage", "verify"), ("attempt", "3")],
        },
        CancelCase {
            case: "queued, the published maximum number of pairs",
            job_id: "cancel-execution-max-pairs",
            thing: "cancel-max-pairs",
            before: STATUS_QUEUED,
            stored_details: &[("stage", "download")],
            version_before: 2,
            force: false,
            details: Some(TEN_PAIRS),
            names_expected_version: false,
            expected_details: TEN_PAIRS,
        },
    ];

    assert_eq!(
        TEN_PAIRS.len(),
        MAX_STATUS_DETAIL_PAIRS,
        "case \"the maximum-pairs row\": the row must carry the published maximum of \
         {MAX_STATUS_DETAIL_PAIRS} pairs, got {}",
        TEN_PAIRS.len()
    );

    for case in cases {
        let label = case.case;
        seed(
            &emulator,
            case.thing,
            case.job_id,
            case.before,
            case.version_before,
            case.stored_details,
        )
        .await;

        let mut body = json!({});
        if let Some(details) = case.details {
            body["statusDetails"] = details_body(details);
        }
        if case.names_expected_version {
            body["expectedVersion"] = json!(case.version_before);
        }

        let before = now_epoch_seconds();
        let canceled = emulator
            .cancel(case.thing, case.job_id, case.force, &body)
            .await;
        let after = now_epoch_seconds();
        assert_eq!(
            canceled.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            canceled.status, canceled.body
        );
        assert!(
            canceled.body == Value::Null || canceled.body == json!({}),
            "case {label:?}: the cancel answers an empty body, got {:?}",
            canceled.body
        );

        let read = emulator.describe(case.thing, case.job_id).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: reading the execution back must answer 200, got {} {:?}",
            read.status, read.body
        );
        assert_eq!(
            (
                read.member("status").as_str(),
                read.member("forceCanceled").as_bool(),
                read.member("versionNumber").as_i64(),
            ),
            (
                Some(STATUS_CANCELED),
                Some(case.force),
                Some(case.version_before + 1)
            ),
            "case {label:?}: expected {STATUS_CANCELED}, forceCanceled {}, version {}, \
             got {:?}",
            case.force,
            case.version_before + 1,
            read.body
        );
        let last_updated = read.member("lastUpdatedAt").as_f64().unwrap_or_else(|| {
            panic!("case {label:?}: the execution reported no lastUpdatedAt: {:?}", read.body)
        });
        assert!(
            last_updated >= before as f64 && last_updated <= after as f64,
            "case {label:?}: lastUpdatedAt {last_updated} is outside [{before}, {after}], \
             got {:?}",
            read.body
        );
        // The cancel disarmed the step timer the seed armed an hour out: a cancelled
        // execution has finished, so it has no deadline left to reach.
        assert!(
            read.member("approximateSecondsBeforeTimedOut").is_null(),
            "case {label:?}: a cancelled execution reports no remaining time, got {:?}",
            read.body
        );

        // `statusDetails` is the modelled structure either way; the map inside it is the
        // pairs the execution now holds.
        assert!(
            read.member("statusDetails").is_object(),
            "case {label:?}: statusDetails must be reported as the modelled structure, \
             got {:?}",
            read.body
        );
        let details_map = &read.member("statusDetails")["detailsMap"];
        if case.expected_details.is_empty() {
            assert!(
                details_map.is_null(),
                "case {label:?}: an execution with no pair reports no detailsMap, got {:?}",
                read.body
            );
        } else {
            assert_eq!(
                details_map.as_object().map(Map::len),
                Some(case.expected_details.len()),
                "case {label:?}: expected {} detail pair(s), got {:?}",
                case.expected_details.len(),
                read.body
            );
            for (name, value) in case.expected_details {
                assert_eq!(
                    details_map[*name].as_str(),
                    Some(*value),
                    "case {label:?}: expected detailsMap {name}={value}, got {:?}",
                    read.body
                );
            }
        }

        // Reading the cancelled execution does not change it.
        let again = emulator.describe(case.thing, case.job_id).await;
        assert_eq!(
            again.body, read.body,
            "case {label:?}: two reads of the cancelled execution must agree, got {:?} \
             then {:?}",
            read.body, again.body
        );
    }
}

/// One row of the refusal table: a `CancelJobExecution` this operation must refuse for a
/// pair that DOES have an execution, and the refusal a client sees.
struct RefusalCase {
    case: &'static str,
    thing: &'static str,
    /// The `JobExecutionStatus` the execution is in when the cancel arrives.
    before: &'static str,
    force: bool,
    /// The `expectedVersion` the cancel names, when it names one.
    expected_version: Option<i64>,
    /// The `statusDetails` the cancel carries, when it carries the member.
    details: Option<Value>,
    status: u16,
    code: &'static str,
    /// Fragments the refusal's message must carry, so it is shown to be built from the
    /// request and from the stored execution rather than from nothing. The whole sentence
    /// of the state-transition refusal is pinned by the wording suite beside this one
    /// (`job_execution_cancel_refusal_wording`).
    carries: &'static [&'static str],
}

/// The version every row of the refusal table seeds its execution at, so a row naming an
/// `expectedVersion` names one the record is demonstrably not at.
const SEEDED_VERSION: i64 = 3;

/// The job every row of the refusal table targets, named here so a row may state it among
/// the fragments its refusal must carry.
const REFUSAL_JOB_ID: &str = "cancel-execution-refusals";

/// RULE: a cancel the execution's own state or the request's own members refuse is
/// answered with the error the model declares for it — `force` and the status for the
/// 409 state transition, `expectedVersion` for the 409 version conflict, a `statusDetails`
/// map no execution may hold for the 400 — and the refusal writes NOTHING.
#[tokio::test]
async fn a_refused_cancel_answers_its_modelled_error_and_writes_nothing() {
    let emulator = Emulator::new();
    let job_id = REFUSAL_JOB_ID;

    let over_the_maximum = {
        let mut pairs: Vec<(String, String)> = TEN_PAIRS
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        pairs.push(("one-too-many".to_string(), "refused".to_string()));
        let mut map = Map::new();
        for (name, value) in &pairs {
            map.insert(name.clone(), json!(value));
        }
        Value::Object(map)
    };
    let over_the_value_maximum = json!({
        "note": "x".repeat(MAX_STATUS_DETAIL_VALUE_LEN + 1),
    });
    let over_the_name_maximum = {
        let mut map = Map::new();
        map.insert("n".repeat(MAX_STATUS_DETAIL_NAME_LEN + 1), json!("refused"));
        Value::Object(map)
    };

    let cases: Vec<RefusalCase> = vec![
        RefusalCase {
            case: "an execution the device took up, not forced",
            thing: "refuse-in-progress",
            before: STATUS_IN_PROGRESS,
            force: false,
            expected_version: None,
            details: None,
            status: 409,
            code: INVALID_STATE_TRANSITION,
            carries: &["refuse-in-progress", REFUSAL_JOB_ID],
        },
        RefusalCase {
            case: "an execution that was already cancelled",
            thing: "refuse-canceled",
            before: STATUS_CANCELED,
            force: true,
            expected_version: None,
            details: None,
            status: 409,
            code: INVALID_STATE_TRANSITION,
            carries: &["refuse-canceled", REFUSAL_JOB_ID],
        },
        RefusalCase {
            case: "an execution the device completed",
            thing: "refuse-succeeded",
            before: "SUCCEEDED",
            force: true,
            expected_version: None,
            details: None,
            status: 409,
            code: INVALID_STATE_TRANSITION,
            carries: &["refuse-succeeded", REFUSAL_JOB_ID],
        },
        RefusalCase {
            case: "an execution the device refused",
            thing: "refuse-rejected",
            before: "REJECTED",
            force: false,
            expected_version: None,
            details: None,
            status: 409,
            code: INVALID_STATE_TRANSITION,
            carries: &["refuse-rejected", REFUSAL_JOB_ID],
        },
        RefusalCase {
            case: "an execution a timer finished",
            thing: "refuse-timed-out",
            before: "TIMED_OUT",
            force: true,
            expected_version: None,
            details: None,
            status: 409,
            code: INVALID_STATE_TRANSITION,
            carries: &["refuse-timed-out", REFUSAL_JOB_ID],
        },
        RefusalCase {
            case: "a stale expectedVersion",
            thing: "refuse-stale-version",
            before: STATUS_QUEUED,
            force: false,
            expected_version: Some(SEEDED_VERSION - 1),
            details: None,
            status: 409,
            code: VERSION_CONFLICT,
            // The version-conflict sentence names neither the thing nor the job: it is
            // the execution store's own guard, stated over the two versions alone and
            // pinned whole by the wording suite beside this one
            // (`job_execution_version_conflict_wording`).
            carries: &["Expected version 2 but found version 3"],
        },
        RefusalCase {
            case: "an expectedVersion from the future",
            thing: "refuse-future-version",
            before: STATUS_QUEUED,
            force: true,
            expected_version: Some(SEEDED_VERSION + 6),
            details: None,
            status: 409,
            code: VERSION_CONFLICT,
            carries: &["Expected version 9 but found version 3"],
        },
        RefusalCase {
            case: "one statusDetails pair over the published maximum",
            thing: "refuse-too-many-pairs",
            before: STATUS_QUEUED,
            force: false,
            expected_version: None,
            details: Some(over_the_maximum),
            status: 400,
            code: INVALID_REQUEST,
            carries: &[
                "Invalid status details",
                "'statusDetails'",
                "less than 10 entries",
            ],
        },
        RefusalCase {
            case: "a statusDetails value over the published maximum",
            thing: "refuse-long-value",
            before: STATUS_QUEUED,
            force: false,
            expected_version: None,
            details: Some(over_the_value_maximum),
            status: 400,
            code: INVALID_REQUEST,
            carries: &["note", "1025", "1024"],
        },
        RefusalCase {
            case: "a statusDetails name over its key shape's maximum",
            thing: "refuse-long-name",
            before: STATUS_QUEUED,
            force: false,
            expected_version: None,
            details: Some(over_the_name_maximum),
            status: 400,
            code: INVALID_REQUEST,
            // The key clause states the member and what a key of it has to satisfy —
            // the key shape's own maximum — rather than the length the name had: it is
            // the clause about the MEMBER's value, so it names no one offending name.
            carries: &["statusDetails", "128"],
        },
        RefusalCase {
            case: "a statusDetails name its key shape's pattern refuses",
            thing: "refuse-bad-name",
            before: STATUS_QUEUED,
            force: false,
            expected_version: None,
            details: Some(json!({"not a name": "refused"})),
            status: 400,
            code: INVALID_REQUEST,
            carries: &["not a name"],
        },
    ];

    // ONE job targeting every device of the table, so each row is the same job on a
    // different device and a refusal on one is shown to leave its neighbours alone.
    for case in &cases {
        let registered = emulator.create_thing(case.thing).await;
        assert_eq!(
            registered.status, 200,
            "case {:?}: the device must be registrable, got {} {:?}",
            case.case, registered.status, registered.body
        );
    }
    let created = emulator
        .create_job(
            job_id,
            &json!({
                "targets": cases
                    .iter()
                    .map(|case| target_arn(case.thing))
                    .collect::<Vec<String>>(),
                "document": r#"{"operation":"install"}"#,
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "creating the fan-out job must answer 200, got {} {:?}",
        created.status, created.body
    );
    for case in &cases {
        let status = case.before.to_string();
        emulator.with_stored_execution(case.thing, job_id, move |record| {
            record.status = status;
            record.version_number = SEEDED_VERSION;
            record.status_details
                .insert("stage".to_string(), "download".to_string());
        });
    }

    for case in &cases {
        let label = case.case;
        let was = emulator.describe(case.thing, job_id).await;
        assert_eq!(
            was.status, 200,
            "case {label:?}: the seeded execution must be readable, got {} {:?}",
            was.status, was.body
        );

        let mut body = json!({});
        if let Some(details) = &case.details {
            body["statusDetails"] = details.clone();
        }
        if let Some(expected) = case.expected_version {
            body["expectedVersion"] = json!(expected);
        }
        let refused = emulator.cancel(case.thing, job_id, case.force, &body).await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (case.status, Some(case.code)),
            "case {label:?}: expected {} {}, got {} {:?} {:?}",
            case.status,
            case.code,
            refused.status,
            refused.error_code,
            refused.body
        );
        let message = refused.message();
        for fragment in case.carries {
            assert!(
                message.contains(fragment),
                "case {label:?}: the refusal must state {fragment:?}, got {message:?}"
            );
        }

        // The refusal wrote nothing: the execution reads back exactly as it did.
        let still = emulator.describe(case.thing, job_id).await;
        assert_eq!(
            (still.status, still.body.clone()),
            (was.status, was.body.clone()),
            "case {label:?}: a refused cancel must change nothing, got {:?}",
            still.body
        );
    }
}

/// RULE: a (thing, job) pair the store holds no execution for is refused 404
/// `ResourceNotFoundException`, and the refusal is about the resource that is missing — a
/// `jobId` nobody created is reported as the missing JOB, while an existing job with no
/// execution on the device names the pair it found none for.
#[tokio::test]
async fn a_pair_with_no_execution_cannot_be_canceled() {
    let emulator = Emulator::new();
    seed(
        &emulator,
        "cancel-targeted",
        "cancel-existing-job",
        STATUS_QUEUED,
        1,
        &[],
    )
    .await;
    let registered = emulator.create_thing("cancel-untargeted").await;
    assert_eq!(
        registered.status, 200,
        "the untargeted device must be registrable, got {} {:?}",
        registered.status, registered.body
    );

    // (case, thing, job, whether the job itself exists)
    let cases: &[(&str, &str, &str, bool)] = &[
        ("a job nobody created", "cancel-targeted", "no-such-job", false),
        (
            "a registered thing the job never targeted",
            "cancel-untargeted",
            "cancel-existing-job",
            true,
        ),
        (
            "a thing that was never registered",
            "no-such-thing",
            "cancel-existing-job",
            true,
        ),
        ("neither half exists", "no-such-thing", "no-such-job", false),
    ];

    for (case, thing, job, job_exists) in cases {
        for force in [false, true] {
            let refused = emulator.cancel(thing, job, force, &json!({})).await;
            assert_eq!(
                (refused.status, refused.error_code.as_deref()),
                (404, Some(NOT_FOUND)),
                "case {case:?} (force={force}): expected 404 {NOT_FOUND}, got {} {:?} {:?}",
                refused.status,
                refused.error_code,
                refused.body
            );
            let message = refused.message();
            if *job_exists {
                assert!(
                    message.contains(job) && message.contains(thing),
                    "case {case:?} (force={force}): the refusal must name {job} and \
                     {thing}, got {message:?}"
                );
            } else {
                assert!(
                    message.contains(job) && !message.contains(thing),
                    "case {case:?} (force={force}): the refusal must name the missing job \
                     {job} and not the thing {thing}, got {message:?}"
                );
            }
        }
    }

    // The one real execution is untouched by every refusal above.
    let read = emulator
        .describe("cancel-targeted", "cancel-existing-job")
        .await;
    assert_eq!(
        (read.status, read.member("status").as_str()),
        (200, Some(STATUS_QUEUED)),
        "the targeted device's execution must still be queued, got {} {:?}",
        read.status,
        read.body
    );
}

/// One row of the `statusDetails` table: the case, the device it runs on, and the pairs
/// the execution holds when it is read.
struct DetailsCase {
    case: &'static str,
    thing: &'static str,
    pairs: &'static [(&'static str, &'static str)],
}

/// RULE: `JobExecution$statusDetails` targets the structure `JobExecutionStatusDetails`,
/// so the control plane reports that structure for EVERY execution it reports and the
/// `detailsMap` inside it only while the execution carries a name/value pair — a client
/// reading the map through the member the model declares finds the member the model
/// declares.
#[tokio::test]
async fn the_status_details_structure_is_reported_for_every_execution() {
    let emulator = Emulator::new();

    // The rows differ in how many pairs the execution holds: none, one, and the published
    // maximum.
    let cases: &[DetailsCase] = &[
        DetailsCase {
            case: "no pair at all",
            thing: "details-none",
            pairs: &[],
        },
        DetailsCase {
            case: "one pair",
            thing: "details-one",
            pairs: &[("stage", "download")],
        },
        DetailsCase {
            case: "the published maximum",
            thing: "details-max",
            pairs: TEN_PAIRS,
        },
    ];

    for DetailsCase { case, thing, pairs } in cases {
        let job_id = format!("details-{thing}");
        seed(&emulator, thing, &job_id, STATUS_QUEUED, 1, pairs).await;

        let read = emulator.describe(thing, &job_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: reading the execution must answer 200, got {} {:?}",
            read.status, read.body
        );
        assert!(
            read.member("statusDetails").is_object(),
            "case {case:?}: statusDetails must be the modelled structure, got {:?}",
            read.body
        );
        let details_map = &read.member("statusDetails")["detailsMap"];
        if pairs.is_empty() {
            assert!(
                details_map.is_null(),
                "case {case:?}: an execution with no pair reports no detailsMap, got {:?}",
                read.body
            );
        } else {
            assert_eq!(
                details_map.as_object().map(Map::len),
                Some(pairs.len()),
                "case {case:?}: expected {} pair(s) in detailsMap, got {:?}",
                pairs.len(),
                read.body
            );
            for (name, value) in *pairs {
                assert_eq!(
                    details_map[*name].as_str(),
                    Some(*value),
                    "case {case:?}: expected detailsMap {name}={value}, got {:?}",
                    read.body
                );
            }
        }
    }
}
