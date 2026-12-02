// SPDX-License-Identifier: CC0-1.0

//! A RUN of a maintenance window reaching an EventBridge rule's Amazon SQS target.
//!
//! The RULE pinned here: **each status transition of a maintenance window run — the window
//! execution itself, each task execution it dispatched and each target invocation of those
//! task executions — is published onto the account's DEFAULT EventBridge bus as `source`
//! `aws.ssm` with the `detail-type` of that level (`Maintenance Window Execution State-change
//! Notification`, `Maintenance Window Task Execution State-change Notification`, `Maintenance
//! Window Task Target Invocation State-change Notification`), naming the WINDOW's ARN in the
//! envelope's `resources`, and carrying in its `detail` the `status` the record reached and the
//! ids the window's own describe operations report it by — `window-id`, `window-execution-id`
//! and `task-execution-id`. EventBridge routes the envelope by its CONTENT, so a rule whose
//! `EventPattern` matches that source and detail-type hands it UNCHANGED to every one of that
//! rule's targets, and a queue target receives it where that QUEUE's own resource policy admits
//! `sqs:SendMessage` to the `events.amazonaws.com` principal.**
//!
//! That is how an operator alerts and automates on a window task's outcome: a task that
//! SUCCEEDED and one the serving service REFUSED both reach the rule's target, so nothing
//! downstream depends on a client happening to poll the control plane.
//!
//! Source for the envelope: the recorded/documented maintenance-window EventBridge events,
//! which are not in the Smithy model — `DescribeMaintenanceWindowExecutions` and its siblings
//! model the control plane alone. Every `detail` id asserted here is therefore asserted against
//! what the SAME run's own control-plane surface reports for it — the `WindowExecutionId` the
//! execution listing reports and the `TaskExecutionId` the task listing reports, which is what
//! names the record at each level this `detail` identifies — never against a value this suite
//! put there alone, and the status of each level is held to the status that level's own listing
//! reports.
//!
//! Three crates have to agree for the rule to hold — Systems Manager runs the window and
//! publishes each transition, EventBridge matches the envelope against each installed pattern
//! and hands it over, and Amazon SQS holds what was handed to it — so the suite lives here
//! rather than in any one of them.
//!
//! The rows differ along what the rule generalises over: WHICH level of the run the rule is
//! patterned on, and whether the dispatch of the run's task SUCCEEDED or was refused by the
//! service that performs it.
//!
//! Nothing here sleeps for a transition: the window's `CreatedDate` is moved BACK through the
//! engine so an occurrence its own schedule names has already passed, and every read that
//! waits looks AGAIN until the condition holds or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

/// The account every generated emulator presents, which an envelope's `account` names.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every request below is signed for, and which an envelope's `region` names.
const REGION: &str = "us-west-2";

/// The `source` Systems Manager publishes under, spelled out here rather than imported from
/// the service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ssm";

/// The `detail-type` of each level of a run, same reason.
const WINDOW_EXECUTION_CHANGE: &str = "Maintenance Window Execution State-change Notification";
const TASK_EXECUTION_CHANGE: &str = "Maintenance Window Task Execution State-change Notification";
const TARGET_INVOCATION_CHANGE: &str =
    "Maintenance Window Task Target Invocation State-change Notification";

/// The schedule every window below carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`AGED`] makes exactly one occurrence due.
const SCHEDULE: &str = "rate(1 hour)";

/// How far back a case's window is moved, which is just past the one occurrence its schedule
/// names in that span.
const AGED: Duration = Duration::from_secs(3_700);

/// How long a poll loop looks for a condition before failing the case.
///
/// Generous on purpose: the loop waits for the CONDITION, looked for again until it holds, and
/// this deadline only bounds one that never holds at all — so a loaded or a slow host still
/// sees one that does.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// The statuses a run, a task execution or an invocation stops moving at.
const TERMINAL: [&str; 4] = ["SUCCESS", "FAILED", "TIMED_OUT", "CANCELLED"];

/// Systems Manager, EventBridge and Amazon SQS over ONE engine, as `core/router/src/lib.rs`
/// mounts them — with the engine, which is where a case moves its window's creation back.
fn build_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
    )
}

/// One JSON-protocol call at `signing_name`'s endpoint, as its status and parsed body.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Systems Manager call, which must answer 200.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        &format!("AmazonSSM.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Systems Manager {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call, which must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(
        router,
        "events",
        "application/x-amz-json-1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS call, which must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(
        router,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// A queue carrying a rule on `detail_type`, as the url a case reads it through.
///
/// EventBridge makes the target's `sqs:SendMessage` as its own service principal and relies on
/// the queue's resource policy for it, so a queue that has granted it nothing receives nothing.
async fn given_rule_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    detail_type: &str,
) -> String {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    )
    .await;
    let pattern = json!({ "source": [EVENT_SOURCE], "detail-type": [detail_type] });
    events(
        router,
        case,
        "PutRule",
        &json!({ "Name": name, "State": "ENABLED", "EventPattern": pattern.to_string() }),
    )
    .await;
    events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "Targets": [{ "Id": format!("{name}-target"), "Arn": arn }],
        }),
    )
    .await;
    url
}

/// Create a window on [`SCHEDULE`], register `task` with it and move its creation back so an
/// occurrence has passed. Answers the `WindowId`.
async fn window_running(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    task: &Value,
) -> String {
    let created = ssm(
        router,
        case,
        "CreateMaintenanceWindow",
        &json!({
            "Name": name,
            "Schedule": SCHEDULE,
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    let window_id = created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a WindowId in {created}"))
        .to_string();
    let mut register = task.clone();
    register["WindowId"] = json!(window_id);
    ssm(router, case, "RegisterTaskWithMaintenanceWindow", &register).await;

    // The schedule is read against the clock, so ageing the window is how a suite asks about
    // an occurrence the clock has reached without waiting for one.
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, &window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(AGED)
        .unwrap_or(window.created_date);
    drop(store);
    window_id
}

/// What the window's own describe operations report for the one run it has opened: the run, its
/// one task execution and that task execution's one invocation, each as the ids and status the
/// control plane reports.
#[derive(Debug, Clone, Default)]
struct Reported {
    window_execution_id: String,
    status: String,
    task_execution_id: String,
    task_status: String,
    invocation_status: String,
}

/// Read that run through the control plane, looking again until its every level has settled.
///
/// Each read is also what makes the clock's owed work happen, so this is the poll a client
/// waiting for its window to have run makes.
async fn settled_run(router: &MultiServiceRouter, case: &str, window_id: &str) -> Reported {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let mut held = Reported::default();
        let runs = ssm(
            router,
            case,
            "DescribeMaintenanceWindowExecutions",
            &json!({ "WindowId": window_id }),
        )
        .await;
        let listed = runs["WindowExecutions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(run) = listed.first() {
            held.window_execution_id = run["WindowExecutionId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            held.status = run["Status"].as_str().unwrap_or_default().to_string();
            let tasks = ssm(
                router,
                case,
                "DescribeMaintenanceWindowExecutionTasks",
                &json!({ "WindowExecutionId": held.window_execution_id }),
            )
            .await;
            if let Some(task) = tasks["WindowExecutionTaskIdentities"]
                .as_array()
                .and_then(|identities| identities.first())
            {
                held.task_execution_id =
                    task["TaskExecutionId"].as_str().unwrap_or_default().to_string();
                held.task_status = task["Status"].as_str().unwrap_or_default().to_string();
                let invocations = ssm(
                    router,
                    case,
                    "DescribeMaintenanceWindowExecutionTaskInvocations",
                    &json!({
                        "WindowExecutionId": held.window_execution_id,
                        "TaskId": held.task_execution_id,
                    }),
                )
                .await;
                if let Some(invocation) = invocations["WindowExecutionTaskInvocationIdentities"]
                    .as_array()
                    .and_then(|identities| identities.first())
                {
                    held.invocation_status =
                        invocation["Status"].as_str().unwrap_or_default().to_string();
                }
            }
        }
        if TERMINAL.contains(&held.status.as_str())
            && TERMINAL.contains(&held.task_status.as_str())
            && TERMINAL.contains(&held.invocation_status.as_str())
        {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window's run to settle with nothing but the clock \
             running, got {held:?}"
        );
        // Hand the runtime back, so anything the emulator is doing beside this task makes
        // progress between attempts rather than only when this one happens to block.
        ::tokio::task::yield_now().await;
    }
}

/// Everything waiting on the queue at `url`, oldest first.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    /// How many `ReceiveMessage` calls one drain makes at most: one answers at most ten
    /// messages, and a received one is invisible afterwards, so the loop sees each once.
    const MAX_RECEIVES: usize = 4;
    let mut envelopes = Vec::new();
    for _ in 0..MAX_RECEIVES {
        let received = sqs(
            router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            break;
        }
        for message in messages {
            let raw = message["Body"].as_str().unwrap_or_default();
            envelopes.push(serde_json::from_str::<Value>(raw).unwrap_or(Value::Null));
        }
    }
    envelopes
}

/// Poll the queue at `url` until one envelope whose `detail.status` is `status` has been handed
/// over, or until [`POLL_DEADLINE`] passes; answer it.
///
/// Reading the control plane again between attempts is what makes the clock's owed work happen,
/// so a transition that is still owed is looked for again rather than waited out.
async fn delivered_with_status(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    status: &str,
    window_id: &str,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut envelopes: Vec<Value> = Vec::new();
    loop {
        envelopes.extend(drain(router, case, url).await);
        if let Some(found) = envelopes
            .iter()
            .find(|envelope| envelope["detail"]["status"].as_str() == Some(status))
        {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected an envelope of status {status:?} on {url:?}, got \
             {envelopes:?}"
        );
        ssm(
            router,
            case,
            "DescribeMaintenanceWindowExecutions",
            &json!({ "WindowId": window_id }),
        )
        .await;
        ::tokio::task::yield_now().await;
    }
}

/// Hold one envelope to the envelope members the rule says every one of them carries.
fn assert_envelope(case: &str, envelope: &Value, detail_type: &str, window_id: &str) {
    assert_eq!(
        envelope["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: expected the source {EVENT_SOURCE:?}, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(detail_type),
        "case {case:?}: expected the detail-type {detail_type:?}, got {envelope}"
    );
    assert_eq!(
        envelope["account"],
        json!(ACCOUNT),
        "case {case:?}: expected the account {ACCOUNT:?}, got {envelope}"
    );
    assert_eq!(
        envelope["region"],
        json!(REGION),
        "case {case:?}: expected the region {REGION:?}, got {envelope}"
    );
    // "The Amazon Resource Names (ARNs) that identify the resources that are involved in the
    // event": the maintenance WINDOW the run belongs to, spelled out here rather than taken
    // from the implementation.
    assert_eq!(
        envelope["resources"],
        json!([format!(
            "arn:aws:ssm:{REGION}:{ACCOUNT}:maintenancewindow/{window_id}"
        )]),
        "case {case:?}: expected the window's own ARN in resources, got {envelope}"
    );
    assert!(
        envelope["id"].as_str().is_some_and(|id| !id.is_empty()),
        "case {case:?}: expected the envelope to carry an id, got {envelope}"
    );
    assert!(
        envelope["time"].as_str().is_some_and(|at| !at.is_empty()),
        "case {case:?}: expected the envelope to carry a time, got {envelope}"
    );
}

/// The task every case registers with its window: a `RUN_COMMAND` task naming no node and no
/// criteria at all, so there is nothing to run a command ON and its dispatch performs no call
/// of its own — what each case is about is the TRANSITIONS the run publishes rather than the
/// action a task type names. (A `LAMBDA` task would really invoke its function in the Lambda
/// service, which this suite does not mount; that dispatch is driven in
/// `all/ssm_maintenance_window_lambda_task_runs_the_function.rs`.)
fn dispatched_task(document: &str) -> Value {
    json!({
        "TaskArn": document,
        "TaskType": "RUN_COMMAND",
        "Priority": 1,
    })
}

/// RULE: each level of a run publishes its own state change, naming the record by the ids the
/// window's own describe operations report it by, and reporting the status that LEVEL reports —
/// the `MaintenanceWindowExecutionStatus` the API reports for the run and its task executions,
/// and the invocation's own completion for a target invocation that finished without a failure.
///
/// The rows are the three levels: the rule each case installs is patterned on one of them, and
/// the envelope it receives is held to the ids and the status the control plane reports for
/// that level of the same run.
#[tokio::test]
async fn each_level_of_a_run_publishes_its_own_state_change() {
    // (case, the detail-type the rule is patterned on, the status that level publishes once it
    // has finished without a failure)
    let rows: [(&str, &str, &str); 3] = [
        ("the run itself", WINDOW_EXECUTION_CHANGE, "SUCCESS"),
        (
            "the task execution it dispatched",
            TASK_EXECUTION_CHANGE,
            "SUCCESS",
        ),
        (
            "the target invocation of that task",
            TARGET_INVOCATION_CHANGE,
            "SUCCESS",
        ),
    ];

    for (ordinal, (case, detail_type, published)) in rows.into_iter().enumerate() {
        let (router, engine) = build_router();
        let queue = given_rule_queue(
            &router,
            case,
            &format!("window-state-changes-{ordinal}"),
            detail_type,
        )
        .await;
        let task = dispatched_task("AWS-UpdateSSMAgent");
        let window = window_running(
            &router,
            &engine,
            case,
            &format!("published-run-window-{ordinal}"),
            &task,
        )
        .await;
        let tasks = ssm(
            &router,
            case,
            "DescribeMaintenanceWindowTasks",
            &json!({ "WindowId": window }),
        )
        .await;
        assert!(
            tasks["Tasks"][0]["WindowTaskId"].as_str().is_some(),
            "case {case:?}: expected the registered task in {tasks}"
        );

        let reported = settled_run(&router, case, &window).await;
        assert_eq!(
            reported.status, "SUCCESS",
            "case {case:?}: a run whose task was dispatched settles on SUCCESS, got {reported:?}"
        );

        let envelope = delivered_with_status(&router, case, &queue, published, &window).await;
        assert_envelope(case, &envelope, detail_type, &window);
        let detail = &envelope["detail"];
        assert_eq!(
            detail["window-id"].as_str(),
            Some(window.as_str()),
            "case {case:?}: expected the window the run belongs to, got {envelope}"
        );
        assert_eq!(
            detail["window-execution-id"].as_str(),
            Some(reported.window_execution_id.as_str()),
            "case {case:?}: expected the run the execution listing reports, got {envelope}"
        );
        assert!(
            detail["start-time"].as_str().is_some(),
            "case {case:?}: expected the record's own start instant, got {envelope}"
        );
        // The levels below the run name the record that moved as well: the task execution the
        // task listing reports.
        if detail_type == WINDOW_EXECUTION_CHANGE {
            assert!(
                detail["task-execution-id"].is_null(),
                "case {case:?}: the run's own change names no task execution, got {envelope}"
            );
        } else {
            assert_eq!(
                detail["task-execution-id"].as_str(),
                Some(reported.task_execution_id.as_str()),
                "case {case:?}: expected the task execution the task listing reports, got \
                 {envelope}"
            );
        }
    }
}

/// RULE: the status a transition publishes is the one the record REACHED, so a task the
/// serving service refused publishes the failure the control plane reports for it — the event
/// an operator alerts on.
#[tokio::test]
async fn a_refused_task_publishes_the_failure_its_run_reports() {
    let case = "a command task addressed to a node this Region holds none of";
    let (router, engine) = build_router();
    let queue = given_rule_queue(&router, case, "window-failures", TASK_EXECUTION_CHANGE).await;
    let task = json!({
        "TaskArn": "AWS-RunShellScript",
        "TaskType": "RUN_COMMAND",
        "Priority": 1,
        "MaxConcurrency": "1",
        "MaxErrors": "1",
        "Targets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
        "TaskInvocationParameters": {
            "RunCommand": { "Parameters": { "commands": ["echo never"] } },
        },
    });
    let window = window_running(&router, &engine, case, "failed-run-window", &task).await;
    let tasks = ssm(
        &router,
        case,
        "DescribeMaintenanceWindowTasks",
        &json!({ "WindowId": window }),
    )
    .await;
    assert!(
        tasks["Tasks"][0]["WindowTaskId"].as_str().is_some(),
        "case {case:?}: expected the registered task in {tasks}"
    );

    let reported = settled_run(&router, case, &window).await;
    assert_eq!(
        reported.task_status, "FAILED",
        "case {case:?}: a task the serving service refused reports FAILED, got {reported:?}"
    );

    let envelope = delivered_with_status(&router, case, &queue, "FAILED", &window).await;
    assert_envelope(case, &envelope, TASK_EXECUTION_CHANGE, &window);
    let detail = &envelope["detail"];
    assert_eq!(
        detail["window-execution-id"].as_str(),
        Some(reported.window_execution_id.as_str()),
        "case {case:?}: expected the run the execution listing reports, got {envelope}"
    );
    assert_eq!(
        detail["task-execution-id"].as_str(),
        Some(reported.task_execution_id.as_str()),
        "case {case:?}: expected the task execution the task listing reports, got {envelope}"
    );
    assert_eq!(
        detail["status"].as_str(),
        Some("FAILED"),
        "case {case:?}: expected the status the record reached, got {envelope}"
    );
}
