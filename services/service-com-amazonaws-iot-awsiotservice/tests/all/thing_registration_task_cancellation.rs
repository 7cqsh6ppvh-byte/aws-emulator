// SPDX-License-Identifier: CC0-1.0

//! `StopThingRegistrationTask` end to end over the wire, with AWS IoT and Amazon S3 mounted on
//! ONE engine — the shape `core/router/src/lib.rs` mounts them in — so the input file a task
//! names is an object staged with `PutObject`.
//!
//! The RULES asserted here:
//!
//! * a bulk thing provisioning task whose run is still owed is CANCELLED: the stop answers
//!   200, and from then on `DescribeThingRegistrationTask` reports the cancelling status
//!   until the clock makes the cancellation due and the cancelled status from that instant
//!   on, with everything the start supplied unchanged and the things the run provisioned
//!   still in the registry;
//! * a task that is NOT in progress — one the clock has already brought to a terminal status
//!   and one a caller already stopped — keeps the status it reached and the stop is refused
//!   HTTP 400 `InvalidRequestException`;
//! * a `taskId` this account started no task under is HTTP 404 `ResourceNotFoundException`.
//!
//! The tables span what the rules generalise over rather than one recorded task: how many
//! lines the input file has, whether the object store serves it at all, and which terminal
//! status the task reached before the stop.
//!
//! No case waits for a span to pass: the instants a task records are moved into the past, the
//! state a caller that waited would find.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::thing_registration::{
    CANCELLATION_SPAN, REGISTRATION_SPAN, TASK_STATUS_CANCELLED, TASK_STATUS_CANCELLING,
    TASK_STATUS_COMPLETED, TASK_STATUS_FAILED, TASK_STATUS_IN_PROGRESS,
};
use service_com_amazonaws_iot_awsiotservice::state::ComAmazonawsIotAwsiotserviceState;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for. Amazon S3 places a bucket created with no
/// `LocationConstraint` in us-east-1, which is also the Region IoT serves a request in, so one
/// Region label serves every call here.
const REGION: &str = "us-east-1";

/// The bucket every input file below is staged in.
const BUCKET: &str = "iot-task-cancellation";

/// The role each start names. It names a role of another account, which this account's IAM is
/// not asked about, so no case here depends on an IAM record
/// (`services/common/src/iam_role.rs`).
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/bulk-reader";

/// What AWS IoT refuses a stop of a task that is not in progress with, spelled out here rather
/// than taken from the handler, so the assertion is independent of the code under test.
const NOT_ABLE_TO_CANCEL: &str = "Not Able to cancel";

/// The sentence the bulk thing-provisioning task family states a miss with. It carries no part
/// of the request.
const MISSING_TASK: &str = "Task doesn't exist";

/// The modelled error a refused stop carries (`@httpError 400`), as this service NAMES it in
/// `x-amzn-errortype`: the shape name, a `:`, and the service's API doc namespace.
const INVALID_REQUEST: &str = "InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/";

/// The modelled error a stop of a task nobody started carries (`@httpError 404`).
const NOT_FOUND: &str = "ResourceNotFoundException";

/// How far PAST a due instant a case places it, so the transition the clock owes has landed
/// rather than being exactly due.
const PAST_DUE: Duration = Duration::from_secs(1);

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    /// A string member of the body, or `None` when it is absent or not a string.
    fn text(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// An integer member of the body, or `None` when it is absent or not a number.
    fn number(&self, name: &str) -> Option<i64> {
        self.body.get(name).and_then(Value::as_i64)
    }
}

/// The emulator: the IoT control plane and Amazon S3 on ONE shared engine.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { engine, router }
    }

    /// One request through the real router, claimed by the service its credential scope names.
    /// Signature verification is off in this harness, so the signature itself is never checked.
    async fn send(
        &self,
        method: &str,
        path: &str,
        signing_name: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Reply {
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{signing_name}.{REGION}.amazonaws.com{path}"))
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDTESTIOT/20260101/{REGION}/{signing_name}/aws4_request, \
                     SignedHeaders=host, Signature=0000"
                ),
            )
            .header("content-type", content_type)
            .body(bytes::Bytes::from(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_code,
            body,
        }
    }

    /// One IoT control-plane call: restJson1, the body carrying the operation's members.
    async fn iot(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        self.send(method, path, "iot", "application/json", payload)
            .await
    }

    /// `PUT /<bucket>` — `CreateBucket` — so the staged objects have a bucket to live in.
    async fn given_bucket(&self) {
        let reply = self
            .send("PUT", &format!("/{BUCKET}"), "s3", "application/octet-stream", Vec::new())
            .await;
        assert_eq!(
            reply.status, 200,
            "the input file bucket must be created first, got {} {}",
            reply.status, reply.body
        );
    }

    /// `PUT /<bucket>/<key>` — `PutObject` — staging `contents` as an input file.
    async fn given_object(&self, case: &str, key: &str, contents: &str) {
        let reply = self
            .send(
                "PUT",
                &format!("/{BUCKET}/{key}"),
                "s3",
                "application/octet-stream",
                contents.as_bytes().to_vec(),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the input file must be staged, got {} {}",
            reply.status, reply.body
        );
    }

    /// `POST /thing-registration-tasks` — `StartThingRegistrationTask` — answered with the id
    /// of the task it recorded.
    async fn start_task(&self, case: &str, key: &str) -> String {
        let reply = self
            .iot(
                "POST",
                "/thing-registration-tasks",
                Some(&json!({
                    "inputFileBucket": BUCKET,
                    "inputFileKey": key,
                    "roleArn": ROLE_ARN,
                    "templateBody": template_body(),
                })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected the start to be accepted, got {} {}",
            reply.status, reply.body
        );
        reply
            .text("taskId")
            .unwrap_or_else(|| panic!("case {case:?}: expected a taskId, got {}", reply.body))
    }

    /// `PUT /thing-registration-tasks/{taskId}/cancel` — `StopThingRegistrationTask`.
    async fn stop_task(&self, task_id: &str) -> Reply {
        self.iot(
            "PUT",
            &format!("/thing-registration-tasks/{task_id}/cancel"),
            None,
        )
        .await
    }

    /// `GET /thing-registration-tasks/{taskId}` — `DescribeThingRegistrationTask`.
    async fn describe_task(&self, task_id: &str) -> Reply {
        self.iot(
            "GET",
            &format!("/thing-registration-tasks/{task_id}"),
            None,
        )
        .await
    }

    /// `GET /things/{thingName}` — `DescribeThing`, the reader that says whether a thing a
    /// task provisioned is in the registry.
    async fn describe_thing(&self, thing_name: &str) -> Reply {
        self.iot("GET", &format!("/things/{thing_name}"), None).await
    }

    /// Make the completion the clock owes `task_id` DUE, by moving the instants it recorded
    /// into the past — the state a caller that waited out [`REGISTRATION_SPAN`] would find,
    /// without this test waiting for it.
    fn complete_run(&self, case: &str, task_id: &str) {
        let state = self.engine.state::<ComAmazonawsIotAwsiotserviceState>();
        let mut store = state.lock();
        let task = store
            .thing_registration_tasks
            .get_mut(task_id)
            .unwrap_or_else(|| panic!("case {case:?}: the started task is on record"));
        let started = SystemTime::now() - REGISTRATION_SPAN - PAST_DUE;
        task.creation_date = started;
        task.completed_at = started + REGISTRATION_SPAN;
    }

    /// Make the cancellation the clock owes a STOPPED task due, the same way.
    fn complete_cancellation(&self, case: &str, task_id: &str) {
        let state = self.engine.state::<ComAmazonawsIotAwsiotserviceState>();
        let mut store = state.lock();
        let task = store
            .thing_registration_tasks
            .get_mut(task_id)
            .unwrap_or_else(|| panic!("case {case:?}: the stopped task is on record"));
        assert!(
            task.cancelled_at.is_some(),
            "case {case:?}: the task must have been stopped before its cancellation is due"
        );
        task.cancelled_at = Some(SystemTime::now() - CANCELLATION_SPAN - PAST_DUE);
    }
}

/// The provisioning template every task below carries: one parameter per line, substituted
/// into the `ThingName` of the template's `AWS::IoT::Thing` resource.
fn template_body() -> String {
    json!({
        "Parameters": { "SerialNumber": { "Type": "String" } },
        "Resources": {
            "thing": {
                "Type": "AWS::IoT::Thing",
                "Properties": { "ThingName": { "Ref": "SerialNumber" } },
            },
        },
    })
    .to_string()
}

/// A newline-delimited JSON input file provisioning one thing per name.
fn input_file(thing_names: &[String]) -> String {
    thing_names
        .iter()
        .map(|thing_name| json!({ "SerialNumber": thing_name }).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The thing names row `index` provisions, `count` of them.
fn thing_names(index: usize, count: usize) -> Vec<String> {
    (0..count)
        .map(|line| format!("cancel-probe-{index}-{line}"))
        .collect()
}

/// One task a case starts and then stops.
struct Startable {
    case: &'static str,
    /// The names its input file provisions, or an EMPTY list for a task whose object is never
    /// staged at all.
    things: Vec<String>,
    /// Whether the object store serves the task's input file.
    staged: bool,
}

/// RULE: a task whose run is still owed is cancelled — the stop answers 200, the task reports
/// the cancelling status until the clock makes the cancellation due and the cancelled status
/// from then on, everything the start supplied is unchanged, and the things the run provisioned
/// are still in the registry.
#[tokio::test]
async fn a_task_whose_run_is_still_owed_is_cancelled() {
    let emulator = Emulator::new();
    emulator.given_bucket().await;

    // The rows span what the rule generalises over: how many lines the input file provisions,
    // and whether the object store serves the file at all.
    let rows = [
        Startable {
            case: "a one-line input file",
            things: thing_names(0, 1),
            staged: true,
        },
        Startable {
            case: "an input file of several lines",
            things: thing_names(1, 3),
            staged: true,
        },
        Startable {
            case: "an input file the object store does not serve",
            things: Vec::new(),
            staged: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let key = format!("devices/{index}.json");
        if row.staged {
            emulator
                .given_object(case, &key, &input_file(&row.things))
                .await;
        }
        let task_id = emulator.start_task(case, &key).await;

        // The task is answered in the non-terminal status, which is what makes the stop
        // admissible at all.
        let started = emulator.describe_task(&task_id).await;
        assert_eq!(
            started.text("status").as_deref(),
            Some(TASK_STATUS_IN_PROGRESS),
            "case {case:?}: a fresh task must report {TASK_STATUS_IN_PROGRESS}, got {}",
            started.body
        );

        let stopped = emulator.stop_task(&task_id).await;
        assert_eq!(
            stopped.status, 200,
            "case {case:?}: expected the stop to answer 200, got {} {}",
            stopped.status, stopped.body
        );

        // What the stop WROTE: the task is cancelling, and it still reports what the start
        // supplied.
        let cancelling = emulator.describe_task(&task_id).await;
        assert_eq!(
            cancelling.text("status").as_deref(),
            Some(TASK_STATUS_CANCELLING),
            "case {case:?}: expected {TASK_STATUS_CANCELLING} while the cancellation is owed, \
             got {}",
            cancelling.body
        );
        assert_eq!(
            (
                cancelling.text("taskId"),
                cancelling.text("inputFileBucket"),
                cancelling.text("inputFileKey"),
                cancelling.text("roleArn"),
                cancelling.text("templateBody"),
            ),
            (
                Some(task_id.clone()),
                Some(BUCKET.to_string()),
                Some(key.clone()),
                Some(ROLE_ARN.to_string()),
                Some(template_body()),
            ),
            "case {case:?}: the stop changes no value the start supplied, got {}",
            cancelling.body
        );

        // A second stop finds a task that is no longer in progress.
        let again = emulator.stop_task(&task_id).await;
        assert_eq!(
            (again.status, again.error_code.as_deref()),
            (400, Some(INVALID_REQUEST)),
            "case {case:?}: expected a second stop to be refused, got {} {}",
            again.status,
            again.body
        );

        // The cancellation the clock owed is now due: the task holds the terminal cancelled
        // status.
        emulator.complete_cancellation(case, &task_id);
        let cancelled = emulator.describe_task(&task_id).await;
        assert_eq!(
            cancelled.text("status").as_deref(),
            Some(TASK_STATUS_CANCELLED),
            "case {case:?}: expected {TASK_STATUS_CANCELLED} once the cancellation is due, got {}",
            cancelled.body
        );
        assert_eq!(
            cancelled.number("successCount"),
            Some(i64::try_from(row.things.len()).expect("a line count fits an i64")),
            "case {case:?}: a stopped task reports the lines its run provisioned, got {}",
            cancelled.body
        );

        // The things the run provisioned are in the registry: the stop takes nothing back.
        for thing_name in &row.things {
            let thing = emulator.describe_thing(thing_name).await;
            assert_eq!(
                thing.status, 200,
                "case {case:?}: expected {thing_name} still registered, got {} {}",
                thing.status, thing.body
            );
        }
    }
}

/// Which terminal status a task had reached before the stop found it.
enum Reached {
    /// The clock brought the run to its end.
    Run,
    /// A caller stopped it and the cancellation is still owed.
    StopOwed,
    /// A caller stopped it and the clock made the cancellation due.
    StopDue,
}

/// One task the stop must refuse.
struct Uncancellable {
    case: &'static str,
    /// Whether the object store serves the task's input file — an unstaged one is a task whose
    /// run FAILED.
    staged: bool,
    reached: Reached,
    /// The status the task keeps, which the refusal must not change.
    status: &'static str,
}

/// RULE: a task that is not in progress keeps the status it reached and the stop is refused
/// HTTP 400 `InvalidRequestException`; a `taskId` this account started no task under is a 404.
#[tokio::test]
async fn a_stop_of_a_task_that_is_not_in_progress_is_refused() {
    let emulator = Emulator::new();
    emulator.given_bucket().await;

    // The rows span every terminal status a task of this plane reaches: the run completed, the
    // run failed, and the two stages of a cancellation.
    let rows = [
        Uncancellable {
            case: "a task whose run the clock completed",
            staged: true,
            reached: Reached::Run,
            status: TASK_STATUS_COMPLETED,
        },
        Uncancellable {
            case: "a task whose run could not be performed",
            staged: false,
            reached: Reached::Run,
            status: TASK_STATUS_FAILED,
        },
        Uncancellable {
            case: "a task a caller already stopped",
            staged: true,
            reached: Reached::StopOwed,
            status: TASK_STATUS_CANCELLING,
        },
        Uncancellable {
            case: "a task whose cancellation the clock completed",
            staged: true,
            reached: Reached::StopDue,
            status: TASK_STATUS_CANCELLED,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let key = format!("terminal/{index}.json");
        let things = thing_names(100 + index, 2);
        if row.staged {
            emulator.given_object(case, &key, &input_file(&things)).await;
        }
        let task_id = emulator.start_task(case, &key).await;
        match row.reached {
            Reached::Run => emulator.complete_run(case, &task_id),
            Reached::StopOwed | Reached::StopDue => {
                let stopped = emulator.stop_task(&task_id).await;
                assert_eq!(
                    stopped.status, 200,
                    "case {case:?}: the first stop must be accepted, got {} {}",
                    stopped.status, stopped.body
                );
                if matches!(row.reached, Reached::StopDue) {
                    emulator.complete_cancellation(case, &task_id);
                }
            }
        }

        let reached = emulator.describe_task(&task_id).await;
        assert_eq!(
            reached.text("status").as_deref(),
            Some(row.status),
            "case {case:?}: expected the task to have reached {}, got {}",
            row.status,
            reached.body
        );

        let refused = emulator.stop_task(&task_id).await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (400, Some(INVALID_REQUEST)),
            "case {case:?}: expected a refused stop, got {} {}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.text("message").as_deref(),
            Some(NOT_ABLE_TO_CANCEL),
            "case {case:?}: expected message {NOT_ABLE_TO_CANCEL:?}, got {}",
            refused.body
        );

        // The refusal changed nothing: the task still reports the status it had reached.
        let after = emulator.describe_task(&task_id).await;
        assert_eq!(
            after.text("status").as_deref(),
            Some(row.status),
            "case {case:?}: the refused stop must leave the status alone, got {}",
            after.body
        );
    }
}

/// RULE: a `taskId` within its modelled constraints that names no task of this account is
/// reported missing — HTTP 404, the not-found shape, this family's own sentence — whatever the
/// id's form or length.
#[tokio::test]
async fn a_stop_of_a_task_nobody_started_is_reported_missing() {
    // The ids differ in form and in length, the last sitting exactly on the modelled maximum of
    // `TaskId` (`length 0..40`: `smithy_query(query="shape",shape="TaskId")`), so what the
    // refusal turns on is the account's state and not the shape of the id.
    let ids = [
        "t".to_string(),
        "00000000-0000-4000-8000-000000000000".to_string(),
        "task.nobody_started+ever".to_string(),
        "a".repeat(40),
    ];
    for task_id in ids {
        let emulator = Emulator::new();
        let reply = emulator.stop_task(&task_id).await;
        assert_eq!(
            (reply.status, reply.error_code.as_deref()),
            (404, Some(NOT_FOUND)),
            "case {task_id:?}: expected a 404 {NOT_FOUND}, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.text("message").as_deref(),
            Some(MISSING_TASK),
            "case {task_id:?}: expected message {MISSING_TASK:?}, got {}",
            reply.body
        );
    }
}
