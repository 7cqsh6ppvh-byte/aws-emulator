// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of WHICH execution a `CancelJobExecution` moves, and of what
//! every reader of the SHARED job-execution store
//! (`service_common::iot_job_executions`) reports once it has moved.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! `PUT /things/{thingName}/jobs/{jobId}/cancel` signed for the `iot` signing name —
//! after creating the job through `PUT /jobs/{jobId}`, and reads the result back through
//! the implemented readers of the same store: `GET /things/{thingName}/jobs/{jobId}`
//! (`DescribeJobExecution`), `GET /things/{thingName}/jobs`
//! (`ListJobExecutionsForThing`), `GET /jobs/{jobId}/things`
//! (`ListJobExecutionsForJob`) and `GET /jobs/{jobId}` (`DescribeJob`).
//!
//! The rules under test:
//!
//! * `CancelJobExecution` addresses ONE execution — the pair `(thingName, jobId)` the
//!   request path names, and, carrying no `executionNumber`, the LATEST execution of that
//!   pair (the default `DescribeJobExecution$executionNumber` documents) — so the cancel
//!   moves that one record and leaves every other execution of the same device, of the
//!   same job on another device, and every earlier execution of the same pair exactly as
//!   it stood, version included;
//! * the cancel writes to the one store every reader of it answers from, so the moved
//!   execution's status, `forceCanceled` and `executionNumber` are reported identically by
//!   the single-execution read, the per-device listing, the per-job listing (filtered by
//!   `JobExecutionStatus` or not) and the job's own `jobProcessDetails` counters — no
//!   reader of the pair can disagree with another.
//!
//! Each table spans what its rule generalises over — how many executions the addressed
//! pair holds, which statuses the earlier ones are in, the `force` the cancel carries, how
//! many devices the job targets and how many of them are cancelled — rather than one
//! recorded request.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use service_common::iot_job_executions::{
    now_epoch_seconds, JobExecutionRecord, JobExecutionStore, FIRST_EXECUTION_NUMBER,
    FIRST_VERSION_NUMBER, STATUS_CANCELED, STATUS_IN_PROGRESS, STATUS_QUEUED, STATUS_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for.
const REGION: &str = "us-east-1";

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
    body: Value,
}

impl Reply {
    /// One member of the `execution` a `DescribeJobExecution` answer reports.
    fn member(&self, name: &str) -> &Value {
        &self.body["execution"][name]
    }

    /// The `executionSummaries` a listing answers with.
    fn summaries(&self) -> &[Value] {
        self.body["executionSummaries"]
            .as_array()
            .map_or(&[], Vec::as_slice)
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it. The
/// engine handle is kept so a case can put a record in a state only the device-facing
/// plane reaches (a status, or another execution of a re-targeted job).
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
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply { status, body }
    }

    async fn create_thing(&self, thing_name: &str) -> Reply {
        self.call("POST", &format!("/things/{thing_name}"), Some(&json!({})))
            .await
    }

    async fn create_job(&self, job_id: &str, request: &Value) -> Reply {
        self.call("PUT", &format!("/jobs/{job_id}"), Some(request))
            .await
    }

    /// `CancelJobExecution` for one pair, with the `force` query the row asks for.
    async fn cancel(&self, thing_name: &str, job_id: &str, force: bool) -> Reply {
        let query = if force { "?force=true" } else { "" };
        self.call(
            "PUT",
            &format!("/things/{thing_name}/jobs/{job_id}/cancel{query}"),
            Some(&json!({})),
        )
        .await
    }

    /// `DescribeJobExecution` for one execution of a pair; without a number it is the
    /// pair's latest, the same default the cancel addresses.
    async fn describe_execution(
        &self,
        thing_name: &str,
        job_id: &str,
        execution_number: Option<i64>,
    ) -> Reply {
        let query = execution_number
            .map(|number| format!("?executionNumber={number}"))
            .unwrap_or_default();
        self.call(
            "GET",
            &format!("/things/{thing_name}/jobs/{job_id}{query}"),
            None,
        )
        .await
    }

    /// `ListJobExecutionsForThing`, optionally filtered by `JobExecutionStatus`.
    async fn list_for_thing(&self, thing_name: &str, status: Option<&str>) -> Reply {
        let query = status
            .map(|status| format!("?status={status}"))
            .unwrap_or_default();
        self.call("GET", &format!("/things/{thing_name}/jobs{query}"), None)
            .await
    }

    /// `ListJobExecutionsForJob`, optionally filtered by `JobExecutionStatus`.
    async fn list_for_job(&self, job_id: &str, status: Option<&str>) -> Reply {
        let query = status
            .map(|status| format!("?status={status}"))
            .unwrap_or_default();
        self.call("GET", &format!("/jobs/{job_id}/things{query}"), None)
            .await
    }

    /// `DescribeJob` — the job whose `jobProcessDetails` counts its executions by status.
    async fn describe_job(&self, job_id: &str) -> Reply {
        self.call("GET", &format!("/jobs/{job_id}"), None).await
    }

    /// Enqueue ANOTHER execution of `job_id` on `thing_name`, numbered as a re-target
    /// would number it, so a case can address a device that holds several executions of
    /// one job.
    fn add_execution(&self, thing_name: &str, job_id: &str) -> i64 {
        let store = self.engine.state::<JobExecutionStore>();
        let mut store = store.lock();
        let execution_number = store.next_execution_number(thing_name, job_id);
        let mut record = JobExecutionRecord::queued(
            job_id.to_string(),
            thing_name.to_string(),
            Some("{}".to_string()),
            now_epoch_seconds(),
        );
        record.execution_number = execution_number;
        store
            .try_insert_execution(record)
            .expect("the store admits another execution");
        execution_number
    }

    /// Put ONE stored execution in the status a device would have left it in, without
    /// touching its version — so a record a cancel did not reach is recognisable by
    /// still being at [`FIRST_VERSION`].
    fn set_status(&self, thing_name: &str, job_id: &str, execution_number: i64, status: &str) {
        let store = self.engine.state::<JobExecutionStore>();
        let mut store = store.lock();
        let index = store
            .execution_index(thing_name, job_id, Some(execution_number))
            .unwrap_or_else(|| {
                panic!("{thing_name} must hold execution {execution_number} of {job_id}")
            });
        let now = now_epoch_seconds();
        let record = store
            .record_mut(thing_name, index)
            .expect("the index came from this store");
        record.status = status.to_string();
        if status != STATUS_QUEUED {
            record.started_at = Some(now - 60);
        }
    }
}

/// The ARN a `targets` entry names a device by, and the `thingArn` a per-job listing
/// reports for it.
fn thing_arn(thing_name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{thing_name}")
}

/// Create `job_id` targeting every device of `things`, each getting execution number 1.
async fn seed_job(emulator: &Emulator, case: &str, job_id: &str, things: &[String]) {
    for thing in things {
        let registered = emulator.create_thing(thing).await;
        assert_eq!(
            registered.status, 200,
            "case {case:?}: the targeted device {thing} must be registrable, got {registered:?}"
        );
    }
    let created = emulator
        .create_job(
            job_id,
            &json!({
                "targets": things.iter().map(|t| thing_arn(t)).collect::<Vec<String>>(),
                "document": r#"{"operation":"reboot"}"#,
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the job {job_id} must be creatable, got {created:?}"
    );
}

/// One row of the addressing table: the executions the addressed pair holds, newest last.
struct AddressingCase {
    case: &'static str,
    /// The `JobExecutionStatus` of each stored execution of the pair, execution number 1
    /// first; the LAST entry is the one the cancel must move.
    stored: &'static [&'static str],
    force: bool,
}

/// RULE: a cancel addresses the latest execution of the (thing, job) pair its path names
/// and writes to that record only — every earlier execution of the pair, the same job's
/// execution on another device and another job's execution on the same device keep the
/// status, the force flag and the version they stood at.
#[tokio::test]
async fn a_cancel_moves_only_the_latest_execution_of_the_addressed_pair() {
    let emulator = Emulator::new();

    // The rows differ in how many executions the pair holds (one, two, three), the
    // statuses the earlier ones are in (still queued, already finished), and the status
    // the latest is cancelled from together with the `force` that admits it.
    let cases: &[AddressingCase] = &[
        AddressingCase {
            case: "one queued execution",
            stored: &[STATUS_QUEUED],
            force: false,
        },
        AddressingCase {
            case: "two queued executions",
            stored: &[STATUS_QUEUED, STATUS_QUEUED],
            force: false,
        },
        AddressingCase {
            case: "the earlier attempt already succeeded",
            stored: &[STATUS_SUCCEEDED, STATUS_QUEUED],
            force: false,
        },
        AddressingCase {
            case: "three executions, the latest taken up and forced",
            stored: &[STATUS_SUCCEEDED, STATUS_QUEUED, STATUS_IN_PROGRESS],
            force: true,
        },
    ];

    for (row, case) in cases.iter().enumerate() {
        let label = case.case;
        let job_id = format!("cancel-scope-job-{row}");
        let other_job_id = format!("cancel-scope-other-job-{row}");
        let thing = format!("cancel-scope-thing-{row}");
        let bystander = format!("cancel-scope-bystander-{row}");

        // The job the cancel addresses targets the device AND a second device, so the
        // same job's execution elsewhere is a bystander of this cancel.
        seed_job(
            &emulator,
            label,
            &job_id,
            &[thing.clone(), bystander.clone()],
        )
        .await;
        // A second job on the SAME device, so another job of the same device is a
        // bystander too.
        seed_job(
            &emulator,
            label,
            &other_job_id,
            std::slice::from_ref(&thing),
        )
        .await;

        // The pair's executions: number 1 came from the create, the rest are the
        // re-targets, and each is put in the status the row names.
        for _ in 1..case.stored.len() {
            emulator.add_execution(&thing, &job_id);
        }
        for (position, status) in case.stored.iter().enumerate() {
            emulator.set_status(
                &thing,
                &job_id,
                FIRST_EXECUTION_NUMBER + position as i64,
                status,
            );
        }

        let canceled = emulator.cancel(&thing, &job_id, case.force).await;
        assert_eq!(
            canceled.status, 200,
            "case {label:?}: the cancel must answer 200, got {canceled:?}"
        );

        let latest = FIRST_EXECUTION_NUMBER + case.stored.len() as i64 - 1;
        for (position, stored) in case.stored.iter().enumerate() {
            let number = FIRST_EXECUTION_NUMBER + position as i64;
            let moved = number == latest;
            let read = emulator
                .describe_execution(&thing, &job_id, Some(number))
                .await;
            assert_eq!(
                read.status, 200,
                "case {label:?}: execution {number} must stay readable, got {read:?}"
            );
            let expected_status = if moved { STATUS_CANCELED } else { *stored };
            assert_eq!(
                read.member("status"),
                &json!(expected_status),
                "case {label:?}: expected execution {number} in {expected_status}, got {}",
                read.member("status")
            );
            let expected_force = if moved { json!(case.force) } else { Value::Null };
            assert_eq!(
                read.member("forceCanceled"),
                &expected_force,
                "case {label:?}: expected execution {number} to report forceCanceled \
                 {expected_force}, got {}",
                read.member("forceCanceled")
            );
            // A record still at the version a create stamps is one nothing has written
            // to; the cancelled one is one write further on.
            let expected_version = if moved {
                FIRST_VERSION_NUMBER + 1
            } else {
                FIRST_VERSION_NUMBER
            };
            assert_eq!(
                read.member("versionNumber"),
                &json!(expected_version),
                "case {label:?}: expected execution {number} at version \
                 {expected_version}, got {}",
                read.member("versionNumber")
            );
            assert_eq!(
                read.member("executionNumber"),
                &json!(number),
                "case {label:?}: expected execution {number} to report its own number, got {}",
                read.member("executionNumber")
            );
        }

        // The cancel names no execution number, so the pair's LATEST execution is both
        // what it moved and what a reader of the pair without a number sees.
        let default_read = emulator.describe_execution(&thing, &job_id, None).await;
        assert_eq!(
            (
                default_read.member("executionNumber").clone(),
                default_read.member("status").clone()
            ),
            (json!(latest), json!(STATUS_CANCELED)),
            "case {label:?}: expected the pair's latest execution ({latest}) cancelled, got \
             {default_read:?}"
        );

        // The bystanders: the same job on another device, and another job on the same
        // device, each still queued at the version it was created at.
        for (what, bystander_thing, bystander_job) in [
            ("the same job on another device", &bystander, &job_id),
            ("another job on the same device", &thing, &other_job_id),
        ] {
            let read = emulator
                .describe_execution(bystander_thing, bystander_job, None)
                .await;
            assert_eq!(
                (
                    read.status,
                    read.member("status").clone(),
                    read.member("versionNumber").clone(),
                    read.member("forceCanceled").clone()
                ),
                (
                    200,
                    json!(STATUS_QUEUED),
                    json!(FIRST_VERSION_NUMBER),
                    Value::Null
                ),
                "case {label:?}: {what} must be untouched by the cancel, got {read:?}"
            );
        }
    }
}

/// One row of the visibility table.
struct VisibilityCase {
    case: &'static str,
    /// How many devices the job targets.
    devices: usize,
    /// How many of them are cancelled, the first `canceled` of them.
    canceled: usize,
    /// Whether each cancel forces an execution a device has taken up (`IN_PROGRESS`) or
    /// cancels one still `QUEUED`.
    force: bool,
}

/// RULE: a cancel writes to the one store every reader of job executions answers from, so
/// the single-execution read, the per-device listing, the per-job listing (filtered by
/// status or not) and the job's own per-status counters all report the cancelled execution
/// as cancelled and the executions it did not reach as they stand.
#[tokio::test]
async fn a_cancelled_execution_is_reported_by_every_reader_of_the_shared_store() {
    let emulator = Emulator::new();

    // The rows differ in how many devices the job targets, how many of them are
    // cancelled (the only one, one of several, several of several, all of them) and
    // whether the cancel forces an execution the device has taken up.
    let cases: &[VisibilityCase] = &[
        VisibilityCase {
            case: "the only device of the job",
            devices: 1,
            canceled: 1,
            force: false,
        },
        VisibilityCase {
            case: "one device of three",
            devices: 3,
            canceled: 1,
            force: false,
        },
        VisibilityCase {
            case: "two devices of three, forced from in progress",
            devices: 3,
            canceled: 2,
            force: true,
        },
        VisibilityCase {
            case: "every device of two",
            devices: 2,
            canceled: 2,
            force: false,
        },
    ];

    for (row, case) in cases.iter().enumerate() {
        let label = case.case;
        let job_id = format!("cancel-visibility-job-{row}");
        let things: Vec<String> = (0..case.devices)
            .map(|index| format!("cancel-visibility-thing-{row}-{index}"))
            .collect();
        seed_job(&emulator, label, &job_id, &things).await;

        // What each device's execution must read as once the cancels are made.
        let mut expected: BTreeMap<String, &str> = things
            .iter()
            .map(|thing| (thing.clone(), STATUS_QUEUED))
            .collect();
        for thing in things.iter().take(case.canceled) {
            if case.force {
                // A forced cancel is the one that may move an execution the device has
                // taken up, so the row that forces starts from that status.
                emulator.set_status(thing, &job_id, FIRST_EXECUTION_NUMBER, STATUS_IN_PROGRESS);
            }
            let canceled = emulator.cancel(thing, &job_id, case.force).await;
            assert_eq!(
                canceled.status, 200,
                "case {label:?}: cancelling {thing} must answer 200, got {canceled:?}"
            );
            expected.insert(thing.clone(), STATUS_CANCELED);
        }

        // Reader 1: the single-execution read of each device.
        for (thing, status) in &expected {
            let read = emulator.describe_execution(thing, &job_id, None).await;
            assert_eq!(
                read.member("status"),
                &json!(status),
                "case {label:?}: expected {thing} in {status}, got {read:?}"
            );
        }

        // Reader 2: the per-device listing, unfiltered and filtered by each status the
        // devices of this row are in.
        for (thing, status) in &expected {
            let listed = emulator.list_for_thing(thing, None).await;
            let rows: Vec<(&str, &Value)> = listed
                .summaries()
                .iter()
                .filter(|summary| summary["jobId"] == json!(job_id))
                .map(|summary| {
                    (
                        summary["jobExecutionSummary"]["status"]
                            .as_str()
                            .unwrap_or_default(),
                        &summary["jobExecutionSummary"]["executionNumber"],
                    )
                })
                .collect();
            assert_eq!(
                rows,
                vec![(*status, &json!(FIRST_EXECUTION_NUMBER))],
                "case {label:?}: expected {thing}'s listing to report one execution of \
                 {job_id} in {status}, got {listed:?}"
            );

            for filter in [STATUS_QUEUED, STATUS_IN_PROGRESS, STATUS_CANCELED] {
                let filtered = emulator.list_for_thing(thing, Some(filter)).await;
                let matching = filtered
                    .summaries()
                    .iter()
                    .filter(|summary| summary["jobId"] == json!(job_id))
                    .count();
                let wanted = usize::from(filter == *status);
                assert_eq!(
                    matching, wanted,
                    "case {label:?}: expected {wanted} execution(s) of {job_id} on {thing} \
                     under status={filter}, got {matching} in {filtered:?}"
                );
            }
        }

        // Reader 3: the per-job listing, which names the device by ARN.
        let listed = emulator.list_for_job(&job_id, None).await;
        let reported: BTreeMap<String, String> = listed
            .summaries()
            .iter()
            .map(|summary| {
                (
                    summary["thingArn"].as_str().unwrap_or_default().to_string(),
                    summary["jobExecutionSummary"]["status"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        let wanted: BTreeMap<String, String> = expected
            .iter()
            .map(|(thing, status)| (thing_arn(thing), (*status).to_string()))
            .collect();
        assert_eq!(
            reported, wanted,
            "case {label:?}: expected the job's listing to report {wanted:?}, got {listed:?}"
        );

        for filter in [STATUS_QUEUED, STATUS_IN_PROGRESS, STATUS_CANCELED] {
            let filtered = emulator.list_for_job(&job_id, Some(filter)).await;
            let arns: Vec<String> = filtered
                .summaries()
                .iter()
                .map(|summary| summary["thingArn"].as_str().unwrap_or_default().to_string())
                .collect();
            let mut wanted_arns: Vec<String> = expected
                .iter()
                .filter(|(_, status)| **status == filter)
                .map(|(thing, _)| thing_arn(thing))
                .collect();
            wanted_arns.sort();
            let mut got = arns.clone();
            got.sort();
            assert_eq!(
                got, wanted_arns,
                "case {label:?}: expected status={filter} to list {wanted_arns:?}, got {arns:?}"
            );
        }

        // Reader 4: the job's own counters, one per `JobExecutionStatus`.
        let job = emulator.describe_job(&job_id).await;
        let counters = [
            ("numberOfCanceledThings", case.canceled),
            ("numberOfQueuedThings", case.devices - case.canceled),
            ("numberOfInProgressThings", 0),
        ];
        for (counter, wanted_count) in counters {
            assert_eq!(
                job.body
                    .pointer(&format!("/job/jobProcessDetails/{counter}")),
                Some(&json!(wanted_count)),
                "case {label:?}: expected {counter} at {wanted_count}, got {job:?}"
            );
        }
    }
}
