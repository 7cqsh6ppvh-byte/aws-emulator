// SPDX-License-Identifier: CC0-1.0

//! The ONE write a DEVICE's report makes to a job execution, driven through BOTH
//! operations of the IoT Jobs data plane that perform it.
//!
//! The rule these rows pin: a device update of a stored execution REPLACES its
//! `statusDetails` with the map the request carries (an absent member leaves the stored
//! map alone — "If not specified, the statusDetails are unchanged"), (re-)arms the step
//! timer the request asks for, records the status the device reports — STARTING the
//! execution when that status is `IN_PROGRESS`, which stamps `startedAt` and arms the
//! job's own in-progress timer on the FIRST start ("The timer is started when the job
//! execution status is set to IN_PROGRESS", `TimeoutConfig`) — stamps `lastUpdatedAt` at
//! the instant of the call and advances the version: "Job execution versions are
//! incremented each time they are updated by a device" (`JobExecution$versionNumber`).
//! `StartNextPendingJobExecution` and `UpdateJobExecution` are the two operations a
//! device writes an execution through, so both make exactly that one write, and a
//! refused `statusDetails` map writes nothing through either.
//!
//! The suite is cross-service on purpose: the execution each row writes is created by
//! the IoT CONTROL plane (`iot:CreateJob` targeting the device, the writer of the shared
//! job-execution store) and read back through that plane's own
//! `iot:DescribeJobExecution`, so what every assertion reads is the record the two
//! services share rather than one plane's view of it. Only a configuration with both
//! services mounted on ONE engine — what `core/router` ships — can observe that.
//!
//! The rows span what the rule generalises over: which operation applies the update, the
//! status the device reports (a start, and each terminal class a device may report), the
//! members the request carries (neither, each alone, both), the size of the map it
//! carries (no pair, one, several) and the magnitude of the step timeout (each published
//! bound and a value inside the range), against jobs created with and without an
//! in-progress timeout of their own.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::state::{
    now_epoch_seconds, FIRST_VERSION_NUMBER, MAX_STATUS_DETAIL_VALUE_LEN, MAX_STEP_TIMEOUT_MINUTES,
    MIN_STEP_TIMEOUT_MINUTES, STATUS_IN_PROGRESS, STATUS_QUEUED, STATUS_REJECTED, STATUS_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The account every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";
/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// The two signing names this suite signs for — how the router picks the service that
/// serves each request: the IoT control plane, and the Jobs data plane the device talks
/// to.
const IOT: &str = "iot";
const IOT_JOBS_DATA: &str = "iot-jobs-data";

/// One more terminal value of the modelled `JobExecutionStatus` enum (`CANCELED |
/// FAILED | IN_PROGRESS | QUEUED | REJECTED | REMOVED | SUCCEEDED | TIMED_OUT`,
/// `UpdateJobExecutionRequest$status`), so the terminal rows are not all one value.
const STATUS_FAILED: &str = "FAILED";

/// Seconds in one minute: every timeout the request carries is in MINUTES, while the
/// remaining time an execution reports is in seconds.
const SECONDS_PER_MINUTE: i64 = 60;

type Iot = service_com_amazonaws_iot_awsiotservice::EmulatedService<engine::InMemoryEngine>;
type IotJobsData =
    service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::EmulatedService<
        engine::InMemoryEngine,
    >;

/// One answer off the wire, reduced to what these rows assert on.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_code: String,
    body: Value,
}

impl Answer {
    /// One member of the reported `execution`.
    fn member(&self, name: &str) -> &Value {
        &self.body["execution"][name]
    }

    fn text(&self, name: &str) -> String {
        self.member(name).as_str().unwrap_or_default().to_string()
    }

    fn number(&self, name: &str) -> Option<i64> {
        self.member(name).as_i64()
    }

    /// A timestamp member, in epoch seconds as restJson1 carries one.
    fn instant(&self, name: &str) -> Option<f64> {
        self.member(name).as_f64()
    }
}

/// The IoT control plane and the IoT Jobs data plane over ONE shared engine, exactly as
/// `router/src/lib.rs` mounts them.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These rows exercise handler behaviour, not request signing.
        router.set_request_authentication(false);
        router.register_service(Iot::new(Arc::clone(&engine)));
        router.register_service(IotJobsData::new(engine));
        Self { router }
    }

    /// Dispatch one request signed for `signing_name`.
    async fn call(
        &self,
        signing_name: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Answer {
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://localhost:9297{path}"))
            .header("host", "localhost:9297")
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(payload)
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let raw = response.into_body();
        let body: Value = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        let error_code = if error_code.is_empty() {
            body.get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        } else {
            error_code
        };
        Answer {
            status,
            error_code,
            body,
        }
    }

    /// `iot:CreateThing` — a job targets a DEVICE of this account, so the thing is
    /// registered in the plane that owns that record first.
    async fn create_thing(&self, thing: &str) -> Answer {
        self.call(IOT, "POST", &format!("/things/{thing}"), Some(json!({})))
            .await
    }

    /// `iot:CreateJob` — the writer that CREATES the execution the device then reports
    /// on.
    async fn create_job(&self, job_id: &str, request: Value) -> Answer {
        self.call(IOT, "PUT", &format!("/jobs/{job_id}"), Some(request))
            .await
    }

    /// `iot:DescribeJobExecution` — the shared record read through the OTHER plane, so
    /// what the device wrote is read where a management client reads it (and a finished
    /// execution is reported rather than refused).
    async fn describe_execution(&self, thing: &str, job_id: &str) -> Answer {
        self.call(IOT, "GET", &format!("/things/{thing}/jobs/{job_id}"), None)
            .await
    }

    /// `iot-jobs-data:StartNextPendingJobExecution` — the device polling for the work it
    /// should be doing.
    async fn start_next(&self, thing: &str, body: Value) -> Answer {
        self.call(
            IOT_JOBS_DATA,
            "PUT",
            &format!("/things/{thing}/jobs/$next"),
            Some(body),
        )
        .await
    }

    /// `iot-jobs-data:UpdateJobExecution` — the device reporting what it made of the
    /// execution it holds.
    async fn update_execution(&self, thing: &str, job_id: &str, body: Value) -> Answer {
        self.call(
            IOT_JOBS_DATA,
            "POST",
            &format!("/things/{thing}/jobs/{job_id}"),
            Some(body),
        )
        .await
    }

    /// Create the row's device and its job, and answer the execution the create left
    /// queued for that device.
    async fn seed(&self, row: &Row) -> Answer {
        let case = row.case;
        let thing = self.create_thing(row.thing).await;
        assert_eq!(
            thing.status, 200,
            "case {case:?}: setup must register the device, got {} {:?}",
            thing.status, thing.body
        );
        let mut request = json!({
            "targets": [thing_arn(row.thing)],
            "document": r#"{"operation":"reboot"}"#,
        });
        if let Some(minutes) = row.in_progress_timeout_minutes {
            request["timeoutConfig"] = json!({"inProgressTimeoutInMinutes": minutes});
        }
        let created = self.create_job(row.job_id, request).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: setup must create the job, got {} {:?}",
            created.status, created.body
        );
        self.describe_execution(row.thing, row.job_id).await
    }

    /// Apply the row's device update through the operation it names.
    async fn apply(&self, row: &Row) -> Answer {
        match row.writer {
            Writer::Poll => self.start_next(row.thing, row.body()).await,
            Writer::Report => {
                self.update_execution(row.thing, row.job_id, row.body())
                    .await
            }
        }
    }
}

/// The ARN a job's `targets` entry names a device by.
fn thing_arn(thing: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT}:thing/{thing}")
}

/// Which operation applies a row's device update — the two the data plane gives a
/// device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// `StartNextPendingJobExecution`: the device polls for work and is handed the
    /// pending execution, which the poll takes up as `IN_PROGRESS`.
    Poll,
    /// `UpdateJobExecution`: the device reports a status of its own choosing.
    Report,
}

/// One row: the job the device finds, the operation it writes through and what that
/// request carries.
struct Row {
    case: &'static str,
    /// One device and one job per row, so no row sees another's execution.
    thing: &'static str,
    job_id: &'static str,
    /// The job's own `timeoutConfig.inProgressTimeoutInMinutes`, when the row's create
    /// carries one: the timer a first start arms.
    in_progress_timeout_minutes: Option<i64>,
    writer: Writer,
    /// The `status` the report carries. A poll carries none: it takes the execution up.
    reported_status: Option<&'static str>,
    /// The `statusDetails` the request carries, if any.
    details: Option<Value>,
    /// The `stepTimeoutInMinutes` the request carries, if any.
    step_minutes: Option<i64>,
}

impl Row {
    /// The status the execution stands in once the update is applied.
    fn expected_status(&self) -> &'static str {
        self.reported_status.unwrap_or(STATUS_IN_PROGRESS)
    }

    /// Whether this update STARTS the execution, which is what stamps `startedAt` and
    /// arms the job's own timer.
    fn starts_the_execution(&self) -> bool {
        self.expected_status() == STATUS_IN_PROGRESS
    }

    /// The request body: only the members the row carries.
    fn body(&self) -> Value {
        let mut body = json!({});
        if let Some(status) = self.reported_status {
            body["status"] = json!(status);
        }
        if let Some(details) = &self.details {
            body["statusDetails"] = details.clone();
        }
        if let Some(minutes) = self.step_minutes {
            body["stepTimeoutInMinutes"] = json!(minutes);
        }
        body
    }

    /// The `statusDetails` the execution reports afterwards, as the control plane's
    /// `JobExecutionStatusDetails` structure: the structure carries the map the request
    /// carried, and the structure with NO map inside it while the execution holds no pair
    /// at all (the create stored none).
    fn expected_details(&self) -> Value {
        match self
            .details
            .as_ref()
            .filter(|map| !map.as_object().is_some_and(serde_json::Map::is_empty))
        {
            Some(map) => json!({"detailsMap": map}),
            None => json!({}),
        }
    }

    /// The minutes on the soonest timer armed once the update is applied, or `None`
    /// while nothing is counting down: a terminal execution has no deadline left to
    /// reach, the step timer is armed by the minutes the request carried, and the job's
    /// own timer by the first start.
    fn armed_minutes(&self) -> Option<i64> {
        if !self.starts_the_execution() {
            return None;
        }
        [self.step_minutes, self.in_progress_timeout_minutes]
            .into_iter()
            .flatten()
            .min()
    }
}

/// The table. The bounds of `stepTimeoutInMinutes` are the ones the member's own
/// documentation publishes (`MIN_STEP_TIMEOUT_MINUTES`..=`MAX_STEP_TIMEOUT_MINUTES`:
/// "Valid values for this parameter range from 1 to 10080").
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a poll carrying neither member starts the queued execution",
            thing: "jobs-write-poll-bare",
            job_id: "jobs-write-poll-bare",
            in_progress_timeout_minutes: None,
            writer: Writer::Poll,
            reported_status: None,
            details: None,
            step_minutes: None,
        },
        Row {
            case: "a poll carrying one detail pair",
            thing: "jobs-write-poll-details",
            job_id: "jobs-write-poll-details",
            in_progress_timeout_minutes: None,
            writer: Writer::Poll,
            reported_status: None,
            details: Some(json!({"stage": "download"})),
            step_minutes: None,
        },
        Row {
            case: "a poll carrying the documented minimum step timeout",
            thing: "jobs-write-poll-min-step",
            job_id: "jobs-write-poll-min-step",
            in_progress_timeout_minutes: None,
            writer: Writer::Poll,
            reported_status: None,
            details: None,
            step_minutes: Some(MIN_STEP_TIMEOUT_MINUTES),
        },
        Row {
            case: "a poll carrying several pairs and a step timeout inside the range",
            thing: "jobs-write-poll-both",
            job_id: "jobs-write-poll-both",
            in_progress_timeout_minutes: Some(20),
            writer: Writer::Poll,
            reported_status: None,
            details: Some(json!({"stage": "install", "attempt": "1", "retry": "0"})),
            step_minutes: Some(7),
        },
        Row {
            case: "a poll carrying a map with no pair, against a job with its own timer",
            thing: "jobs-write-poll-empty-map",
            job_id: "jobs-write-poll-empty-map",
            in_progress_timeout_minutes: Some(10),
            writer: Writer::Poll,
            reported_status: None,
            details: Some(json!({})),
            step_minutes: None,
        },
        Row {
            case: "a report of IN_PROGRESS carrying neither member",
            thing: "jobs-write-report-bare",
            job_id: "jobs-write-report-bare",
            in_progress_timeout_minutes: None,
            writer: Writer::Report,
            reported_status: Some(STATUS_IN_PROGRESS),
            details: None,
            step_minutes: None,
        },
        Row {
            case: "a report of IN_PROGRESS at the documented maximum step timeout",
            thing: "jobs-write-report-max-step",
            job_id: "jobs-write-report-max-step",
            in_progress_timeout_minutes: None,
            writer: Writer::Report,
            reported_status: Some(STATUS_IN_PROGRESS),
            details: Some(json!({"stage": "verify"})),
            step_minutes: Some(MAX_STEP_TIMEOUT_MINUTES),
        },
        Row {
            case: "a report of IN_PROGRESS whose step timer is sooner than the job's",
            thing: "jobs-write-report-two-timers",
            job_id: "jobs-write-report-two-timers",
            in_progress_timeout_minutes: Some(30),
            writer: Writer::Report,
            reported_status: Some(STATUS_IN_PROGRESS),
            details: None,
            step_minutes: Some(MIN_STEP_TIMEOUT_MINUTES),
        },
        Row {
            case: "a report of SUCCEEDED carrying several pairs",
            thing: "jobs-write-report-succeeded",
            job_id: "jobs-write-report-succeeded",
            in_progress_timeout_minutes: None,
            writer: Writer::Report,
            reported_status: Some(STATUS_SUCCEEDED),
            details: Some(json!({"stage": "done", "code": "0"})),
            step_minutes: None,
        },
        Row {
            case: "a report of FAILED carrying a step timeout",
            thing: "jobs-write-report-failed",
            job_id: "jobs-write-report-failed",
            in_progress_timeout_minutes: Some(15),
            writer: Writer::Report,
            reported_status: Some(STATUS_FAILED),
            details: Some(json!({"reason": "checksum"})),
            step_minutes: Some(5),
        },
        Row {
            case: "a report of REJECTED carrying neither member",
            thing: "jobs-write-report-rejected",
            job_id: "jobs-write-report-rejected",
            in_progress_timeout_minutes: None,
            writer: Writer::Report,
            reported_status: Some(STATUS_REJECTED),
            details: None,
            step_minutes: None,
        },
    ]
}

/// RULE: both operations a device writes an execution through make the SAME write — the
/// details the request carries replace the stored map, the step timer is (re-)armed, the
/// reported status is recorded and starts the execution exactly when it is
/// `IN_PROGRESS`, `lastUpdatedAt` is stamped at the instant of the call and
/// `versionNumber` advances by one device update.
#[tokio::test]
async fn a_device_update_is_one_write_whichever_operation_applies_it() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        let before = emulator.seed(&row).await;
        assert_eq!(
            (
                before.status,
                before.text("status"),
                before.number("versionNumber"),
                before.member("startedAt").is_null(),
                before.member("statusDetails").clone(),
            ),
            (
                200,
                STATUS_QUEUED.to_string(),
                Some(FIRST_VERSION_NUMBER),
                true,
                json!({}),
            ),
            "case {case:?}: the device must find a queued, never-started execution at \
             version {FIRST_VERSION_NUMBER} whose statusDetails structure holds no map, \
             got {} {:?}",
            before.status,
            before.body
        );

        let earliest = now_epoch_seconds();
        let answered = emulator.apply(&row).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the device update must answer 200, got {} {:?}",
            answered.status, answered.body
        );
        let read = emulator.describe_execution(row.thing, row.job_id).await;
        let latest = now_epoch_seconds();
        assert_eq!(
            read.status, 200,
            "case {case:?}: the written execution must read back, got {} {:?}",
            read.status, read.body
        );

        // The status the device reported, at one more version than it found: one device
        // update, one version.
        let expected_version = FIRST_VERSION_NUMBER + 1;
        assert_eq!(
            (read.text("status"), read.number("versionNumber")),
            (row.expected_status().to_string(), Some(expected_version)),
            "case {case:?}: expected {} at version {expected_version}, got {:?}",
            row.expected_status(),
            read.body
        );

        // `lastUpdatedAt` is stamped at the instant of the call.
        let last_updated_at = read.instant("lastUpdatedAt").unwrap_or_else(|| {
            panic!("case {case:?}: the execution reported no lastUpdatedAt, got {:?}", read.body)
        });
        assert!(
            last_updated_at >= earliest as f64 && last_updated_at <= latest as f64,
            "case {case:?}: expected lastUpdatedAt within [{earliest}, {latest}], \
             got {last_updated_at}"
        );

        // `startedAt` is stamped exactly by the update that STARTS the execution.
        if row.starts_the_execution() {
            let started_at = read.instant("startedAt").unwrap_or_else(|| {
                panic!("case {case:?}: a started execution reports startedAt, got {:?}", read.body)
            });
            assert!(
                started_at >= earliest as f64 && started_at <= latest as f64,
                "case {case:?}: expected startedAt within [{earliest}, {latest}], \
                 got {started_at}"
            );
        } else {
            assert!(
                read.member("startedAt").is_null(),
                "case {case:?}: an execution no device ever started carries no startedAt, \
                 got {:?}",
                read.body
            );
        }

        // The details: the map the request carried, and the structure with no map inside
        // it while it carried none or carried one with no pair in it.
        assert_eq!(
            read.member("statusDetails"),
            &row.expected_details(),
            "case {case:?}: expected the details {}, got {:?}",
            row.expected_details(),
            read.body
        );

        // The timers the update armed, read through the seconds the execution reports
        // against the soonest of them.
        match row.armed_minutes() {
            Some(minutes) => {
                let seconds_left = read
                    .number("approximateSecondsBeforeTimedOut")
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: a {minutes}-minute timer must be counting down, \
                             got {:?}",
                            read.body
                        )
                    });
                let from = earliest + minutes * SECONDS_PER_MINUTE - latest;
                let to = latest + minutes * SECONDS_PER_MINUTE - earliest;
                assert!(
                    (from..=to).contains(&seconds_left),
                    "case {case:?}: expected the seconds left on a {minutes}-minute timer \
                     within {from}..={to}, got {seconds_left}"
                );
            }
            None => assert!(
                read.member("approximateSecondsBeforeTimedOut").is_null(),
                "case {case:?}: nothing is counting down on this execution, got {:?}",
                read.body
            ),
        }
    }
}

/// RULE, the other half of the same write: a `statusDetails` map the execution cannot
/// hold is refused — 400 `InvalidRequestException`, whichever operation carries it — and
/// NOTHING is written, so the execution stands exactly as the device found it.
///
/// The rows span the operation the refused map arrives through and the bound it breaks:
/// a value one character past the published ceiling ("The maximum length of the value in
/// the name/value pair is 1,024 characters"), and a name outside what the map's key
/// shape admits (`DetailsKey`, pattern `^[a-zA-Z0-9:_-]+$`).
#[tokio::test]
async fn a_refused_device_update_writes_nothing_through_either_operation() {
    let emulator = Emulator::new();
    let over_long_value = "v".repeat(MAX_STATUS_DETAIL_VALUE_LEN + 1);

    // (case, the row's own device and job, the operation, the map it carries)
    let refused: Vec<(&'static str, &'static str, Writer, Value)> = vec![
        (
            "a poll carrying a value past the published ceiling",
            "jobs-write-refused-poll-value",
            Writer::Poll,
            json!({"stage": over_long_value}),
        ),
        (
            "a poll carrying a name outside the key pattern",
            "jobs-write-refused-poll-name",
            Writer::Poll,
            json!({"bad name": "v"}),
        ),
        (
            "a report carrying a value past the published ceiling",
            "jobs-write-refused-report-value",
            Writer::Report,
            json!({"stage": over_long_value}),
        ),
        (
            "a report carrying a name outside the key pattern",
            "jobs-write-refused-report-name",
            Writer::Report,
            json!({"bad name": "v"}),
        ),
    ];

    for (case, name, writer, details) in refused {
        let row = Row {
            case,
            // One device and one job per row, as in the table above.
            thing: name,
            job_id: name,
            in_progress_timeout_minutes: None,
            writer,
            reported_status: (writer == Writer::Report).then_some(STATUS_IN_PROGRESS),
            details: Some(details),
            step_minutes: None,
        };

        let before = emulator.seed(&row).await;
        assert_eq!(
            before.status, 200,
            "case {case:?}: the device must find its execution, got {} {:?}",
            before.status, before.body
        );

        let answered = emulator.apply(&row).await;
        assert_eq!(
            (answered.status, answered.error_code.as_str()),
            (400, "InvalidRequestException"),
            "case {case:?}: expected 400 InvalidRequestException, got {} {} {:?}",
            answered.status,
            answered.error_code,
            answered.body
        );

        let after = emulator.describe_execution(row.thing, row.job_id).await;
        assert_eq!(
            (after.status, after.body.clone()),
            (before.status, before.body.clone()),
            "case {case:?}: the refused update must leave the execution exactly as it was, \
             got {:?}",
            after.body
        );
    }
}
