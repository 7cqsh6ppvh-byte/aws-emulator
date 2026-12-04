// SPDX-License-Identifier: CC0-1.0

//! The events Systems Manager publishes BESIDE a parameter-store change reach an EventBridge
//! rule's Amazon SQS target: a maintenance window's own state, a target's registration, the
//! statuses a run of a window reaches, and a parameter policy acting.
//!
//! The RULE pinned here: **a change Systems Manager makes to a maintenance window, to the
//! targets registered with one, to a run of one, and the action a parameter POLICY performs
//! when it comes due, are each published once onto the account's DEFAULT EventBridge bus as
//! `source` `aws.ssm` under the `detail-type` of that kind of change, carrying in the `detail`
//! the ids of the records the change was about and the `status` it reached — `ENABLED` or
//! `DISABLED` for the window, `REGISTERED`, `UPDATED` or `DEREGISTERED` for a target's
//! registration, the `MaintenanceWindowExecutionStatus` a run, a task execution or an
//! invocation reached, and the policy type that acted for a policy action. EventBridge routes
//! the envelope by its CONTENT, so a rule whose `EventPattern` matches hands it unchanged to
//! every one of that rule's targets and a rule filtering on the `status` receives only the
//! changes that reached it. A window's run also PERFORMS the work its tasks name — the command
//! a `RUN_COMMAND` task sends, the Automation execution an `AUTOMATION` task starts — and the
//! invocation reports the id that work is held under in the service that performed it, which
//! that service's own read resolves. A call that changed nothing publishes nothing.**
//!
//! Source for the envelopes: the Systems Manager maintenance-window and Parameter Store
//! EventBridge event types. The Smithy model describes the control plane rather than the bus
//! (`smithy_query(query="operation", operation="UpdateMaintenanceWindow")` models only the
//! synchronous response), so every asserted `detail` member is asserted against what the SAME
//! change's own control-plane surface reports for it — the window id a create answered, the
//! target id a register answered, the statuses a read of the run reports and the id the
//! serving operation minted — never against a value this suite put there alone.
//!
//! Four crates have to agree for the rule to hold — Systems Manager publishes the changes and
//! performs the work, EventBridge matches each envelope against the installed patterns and
//! hands it over, and Amazon SQS holds what was handed to it — so the suite lives here rather
//! than in any one of them.
//!
//! Nothing here sleeps for a transition: a window's `CreatedDate` is moved BACK through the
//! engine so an occurrence its own schedule names has already passed, a policy is given an
//! instant a short way ahead, and every read that waits looks AGAIN — on a bounded interval
//! ([`LOOK_AGAIN_AFTER`]) — until the condition holds or a generous deadline passes. What a case
//! waits for is carried by the CLOCK, so looking again at once rather than after a pause would
//! only make the host serve more of this suite's own reads per second of the span waited for,
//! which is what would decide the outcome on a loaded host.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::{
    ComAmazonawsSsmAmazonssmState, ManagedNodeRecord, RESOURCE_TYPE_EC2_INSTANCE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and which an envelope's `region` names.
const REGION: &str = "us-west-2";

/// The `source` every event below carries, spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ssm";

/// The `detail-type` of the event published when a window is enabled or disabled.
const WINDOW_STATE_CHANGE: &str = "Maintenance Window State-change Notification";

/// The `detail-type` of the event published when a target's registration changes.
const TARGET_REGISTRATION: &str = "Maintenance Window Target Registration Notification";

/// The `detail-type` of the event published when a RUN of a window reaches a status.
const EXECUTION_STATE_CHANGE: &str = "Maintenance Window Execution State-change Notification";

/// The same for one task execution of a run.
const TASK_EXECUTION_STATE_CHANGE: &str =
    "Maintenance Window Task Execution State-change Notification";

/// The same for one invocation — the task run against one target.
const INVOCATION_STATE_CHANGE: &str =
    "Maintenance Window Task Target Invocation State-change Notification";

/// The `detail-type` of the event published when a parameter policy acts.
const POLICY_ACTION: &str = "Parameter Store Policy Action";

/// The status a run, a task execution and an invocation reach when they finish without a
/// failure (`MaintenanceWindowExecutionStatus`).
const SUCCESS: &str = "SUCCESS";

/// How the state-change event of an `AUTOMATION` task's invocation words the completion of the
/// Automation execution it started — recorded behaviour of that event, where a command
/// invocation's own event reports [`SUCCESS`].
const AUTOMATION_COMPLETE: &str = "COMPLETE";

/// A command document Systems Manager publishes whose plugin runs on Linux.
const SHELL_DOCUMENT: &str = "AWS-RunShellScript";

/// The node a window's registered target names, seeded as a registered managed node the way
/// every Run Command suite of the Systems Manager crate seeds one.
const NODE: &str = "i-0abc1234";

/// The schedule every window below carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`AGED`] makes exactly one occurrence due.
const SCHEDULE: &str = "rate(1 hour)";

/// How far back a window is moved, which is just past the one occurrence its schedule names in
/// that span — so exactly one run of it is owed however often it is materialised.
const AGED: Duration = Duration::from_secs(3_700);

/// How long a poll loop looks for what it waits on before failing the case.
///
/// Generous on purpose: the loop waits for the CONDITION, looked for again until it holds, and
/// this deadline only bounds one that never holds at all — so a loaded or a slow host still
/// sees one that does.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll loop pauses before it looks again.
///
/// Short enough that the condition is picked up as soon as it holds, and long enough that the
/// loop is not SPINNING while it waits: a loop that only yields keeps a core busy for the whole
/// wait, which on a host already running the rest of the suite slows down the very clock-owed
/// work it is waiting for. See [`POLL_DEADLINE`] for what bounds the wait itself.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// Systems Manager, EventBridge and Amazon SQS over ONE engine, as `core/router/src/lib.rs`
/// mounts them — with the engine, which is where a case moves a window's creation back and
/// seeds the node a target names.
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

/// One Systems Manager call, with whatever status it answered.
async fn ssm_answered(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        &format!("AmazonSSM.{operation}"),
        body,
    )
    .await
}

/// The same call, which must answer 200.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = ssm_answered(router, operation, body).await;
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
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
         {parsed}"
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

/// A queue called `name` carrying the grant a rule's target needs — EventBridge makes the
/// target's `sqs:SendMessage` as its own service principal and relies on the queue's resource
/// policy for it — and an ENABLED rule of the same name whose `EventPattern` is `pattern` on
/// the default bus, with that queue as its only target. Answers the queue's url.
async fn given_rule_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    pattern: &Value,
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
        &json!({ "Rule": name, "Targets": [{ "Id": format!("{name}-target"), "Arn": arn }] }),
    )
    .await;
    url
}

/// Every envelope waiting on the queue at `url`, oldest first.
///
/// Drained in several receives because one `ReceiveMessage` answers at most ten messages and a
/// received message is invisible afterwards, so the loop sees each message once.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    /// How many `ReceiveMessage` calls one drain makes at most.
    const MAX_RECEIVES: usize = 8;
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

/// Poll the queue at `url` until the envelopes it has handed over satisfy `enough`, or until
/// [`POLL_DEADLINE`] passes, answering everything drained.
///
/// The case waits for the ENVELOPES rather than for a span: one not delivered yet is looked for
/// again, and one that is never delivered fails the case at the deadline rather than hanging
/// it. A drain takes what it reports off the queue, so what each attempt collects is kept.
async fn delivered_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    what: &str,
    enough: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut envelopes = Vec::new();
    loop {
        envelopes.extend(drain(router, case, url).await);
        if enough(&envelopes) {
            return envelopes;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} on {url:?}, got {envelopes:?}"
        );
        // Pause before looking again, so the emulator's own clock-owed work gets the host
        // rather than this loop spinning on it; what the case waits for is still the
        // ENVELOPES, never a fixed span.
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The `detail.status` of every envelope of `detail_type` among `envelopes`, in the order they
/// were delivered.
fn statuses_of(envelopes: &[Value], detail_type: &str) -> Vec<String> {
    envelopes
        .iter()
        .filter(|envelope| envelope["detail-type"] == json!(detail_type))
        .filter_map(|envelope| envelope["detail"]["status"].as_str().map(str::to_string))
        .collect()
}

/// Hold the envelope of `detail_type` carrying `status` to the members every event of this
/// source carries, and answer its `detail`.
fn asserted_detail(case: &str, envelopes: &[Value], detail_type: &str, status: &str) -> Value {
    let found = envelopes
        .iter()
        .find(|envelope| {
            envelope["detail-type"] == json!(detail_type)
                && envelope["detail"]["status"] == json!(status)
        })
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a {detail_type:?} envelope with the status \
                 {status:?}, got {envelopes:?}"
            )
        });
    assert_eq!(
        found["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: expected the source {EVENT_SOURCE:?}, got {found}"
    );
    assert_eq!(
        found["region"],
        json!(REGION),
        "case {case:?}: expected the region {REGION:?}, got {found}"
    );
    assert!(
        found["time"].as_str().is_some_and(|at| !at.is_empty()),
        "case {case:?}: expected the envelope to carry a time, got {found}"
    );
    found["detail"].clone()
}

/// Seed the node a window's registered target names, the way a node's own registration would.
fn given_node(engine: &Arc<engine::InMemoryEngine>) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut record = ManagedNodeRecord::registering(NODE, RESOURCE_TYPE_EC2_INSTANCE, at);
    record.properties.platform_type = Some("Linux".to_string());
    record.properties.ping_status = Some("Online".to_string());
    assert!(
        engine
            .state::<ComAmazonawsSsmAmazonssmState>()
            .lock()
            .insert_managed_node(REGION, record),
        "the seeded node must carry the node id it is stored under"
    );
}

/// Move `window_id`'s creation back by [`AGED`], so an occurrence its own schedule names has
/// already passed and exactly one run of it is owed.
fn aged(engine: &Arc<engine::InMemoryEngine>, case: &str, window_id: &str) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(AGED)
        .unwrap_or(window.created_date);
}

/// Create a window on [`SCHEDULE`], answering its `WindowId`.
async fn given_window(router: &MultiServiceRouter, case: &str, name: &str) -> String {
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
    created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId"))
        .to_string()
}

/// Register the node [`NODE`] as a target of `window_id`, answering its `WindowTargetId`.
async fn given_target(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    owner_information: &str,
) -> String {
    let registered = ssm(
        router,
        case,
        "RegisterTargetWithMaintenanceWindow",
        &json!({
            "WindowId": window_id,
            "ResourceType": "INSTANCE",
            "Targets": [{ "Key": "InstanceIds", "Values": [NODE] }],
            "OwnerInformation": owner_information,
        }),
    )
    .await;
    registered["WindowTargetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the register reports a WindowTargetId"))
        .to_string()
}

/// Every invocation of every run `window_id` has opened, as the window's own reads report them.
async fn invocations(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let listed = ssm(
        router,
        case,
        "DescribeMaintenanceWindowExecutions",
        &json!({ "WindowId": window_id }),
    )
    .await;
    let mut reported = Vec::new();
    for run in listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let Some(run_id) = run["WindowExecutionId"].as_str() else {
            continue;
        };
        let tasks = ssm(
            router,
            case,
            "DescribeMaintenanceWindowExecutionTasks",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        for task in tasks["WindowExecutionTaskIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let Some(task_id) = task["TaskExecutionId"].as_str() else {
                continue;
            };
            let held = ssm(
                router,
                case,
                "DescribeMaintenanceWindowExecutionTaskInvocations",
                &json!({ "WindowExecutionId": run_id, "TaskId": task_id }),
            )
            .await;
            reported.extend(
                held["WindowExecutionTaskInvocationIdentities"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
        }
    }
    reported
}

/// Look at `window_id`'s invocations again until ONE of them satisfies `settled`, or until
/// [`POLL_DEADLINE`] passes.
async fn settled_invocation(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    what: &str,
    settled: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = invocations(router, case, window_id).await;
        if let Some(found) = reported.iter().find(|invocation| settled(invocation)) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} with nothing but the clock running, got {reported:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Look at `window_id`'s runs again until one of them reports `status`, or until
/// [`POLL_DEADLINE`] passes.
///
/// A run reaches its own terminal status once the work its dispatches handed to the serving
/// service has finished, which is AFTER its invocations have — so a case that is about what the
/// run published waits for the run itself, reading the surface that publishes it.
async fn settled_run(router: &MultiServiceRouter, case: &str, window_id: &str, status: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = ssm(
            router,
            case,
            "DescribeMaintenanceWindowExecutions",
            &json!({ "WindowId": window_id }),
        )
        .await;
        let runs = listed["WindowExecutions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if runs.iter().any(|run| run["Status"] == json!(status)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a run reporting {status:?} with nothing but the clock \
             running, got {runs:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// RULE: every change to a maintenance window's own state publishes the state it now stands
/// in, and every change to a target's registration publishes the status that registration
/// reached — so a rule filtering on one status receives only the changes that reached it.
///
/// The rows are the statuses the rule generalises over, driven in order through the write that
/// reaches each: the window disabled and enabled again, and a target registered, updated and
/// deregistered.
#[tokio::test]
async fn window_and_target_changes_publish_the_status_they_reached() {
    let case = "a window disabled and enabled, with a target registered, updated and removed";
    let (router, engine) = build_router();
    given_node(&engine);
    let unfiltered = given_rule_queue(
        &router,
        case,
        "every-ssm-change",
        &json!({ "source": [EVENT_SOURCE] }),
    )
    .await;
    let disabled_only = given_rule_queue(
        &router,
        case,
        "disabled-windows-only",
        &json!({ "source": [EVENT_SOURCE], "detail": { "status": ["DISABLED"] } }),
    )
    .await;

    let window_id = given_window(&router, case, "window-state-changes").await;
    let window_target_id = given_target(&router, case, &window_id, "wave-one").await;
    ssm(
        &router,
        case,
        "UpdateMaintenanceWindowTarget",
        &json!({
            "WindowId": window_id,
            "WindowTargetId": window_target_id,
            "OwnerInformation": "wave-two",
        }),
    )
    .await;
    for enabled in [false, true] {
        ssm(
            &router,
            case,
            "UpdateMaintenanceWindow",
            &json!({ "WindowId": window_id, "Enabled": enabled }),
        )
        .await;
    }
    ssm(
        &router,
        case,
        "DeregisterTargetFromMaintenanceWindow",
        &json!({ "WindowId": window_id, "WindowTargetId": window_target_id }),
    )
    .await;

    let envelopes = delivered_until(
        &router,
        case,
        &unfiltered,
        "both window states and all three registration statuses",
        |held| {
            statuses_of(held, WINDOW_STATE_CHANGE).len() >= 2
                && statuses_of(held, TARGET_REGISTRATION).len() >= 3
        },
    )
    .await;

    assert_eq!(
        statuses_of(&envelopes, WINDOW_STATE_CHANGE),
        vec!["DISABLED".to_string(), "ENABLED".to_string()],
        "case {case:?}: expected one state-change per write, in the order they were made, got \
         {envelopes:?}"
    );
    assert_eq!(
        statuses_of(&envelopes, TARGET_REGISTRATION),
        vec![
            "REGISTERED".to_string(),
            "UPDATED".to_string(),
            "DEREGISTERED".to_string(),
        ],
        "case {case:?}: expected one registration event per write, in the order they were \
         made, got {envelopes:?}"
    );

    // The detail names the records the change was about, read against the ids the control
    // plane's own answers carried.
    let disabled = asserted_detail(case, &envelopes, WINDOW_STATE_CHANGE, "DISABLED");
    assert_eq!(
        disabled["window-id"],
        json!(window_id),
        "case {case:?}: expected the window the update addressed, got {disabled}"
    );
    let enabled = asserted_detail(case, &envelopes, WINDOW_STATE_CHANGE, "ENABLED");
    let disabled_version = disabled["window-version"].as_str().unwrap_or_default();
    let enabled_version = enabled["window-version"].as_str().unwrap_or_default();
    assert!(
        !disabled_version.is_empty() && disabled_version != enabled_version,
        "case {case:?}: expected each write to state the version it left the window at, got \
         {disabled} then {enabled}"
    );
    let registered = asserted_detail(case, &envelopes, TARGET_REGISTRATION, "REGISTERED");
    assert_eq!(
        registered["window-target-id"],
        json!(window_target_id),
        "case {case:?}: expected the target the register minted, got {registered}"
    );
    assert_eq!(
        registered["window-id"],
        json!(window_id),
        "case {case:?}: expected the window the target belongs to, got {registered}"
    );
    assert_eq!(
        registered["owner-information"],
        json!("wave-one"),
        "case {case:?}: expected the owner information the register stated, got {registered}"
    );

    // ...and the rule that filters on one status received only the changes that reached it.
    let filtered = drain(&router, case, &disabled_only).await;
    let selected: Vec<String> = filtered
        .iter()
        .filter_map(|envelope| envelope["detail"]["status"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        selected,
        vec!["DISABLED".to_string()],
        "case {case:?}: expected the filtered rule to receive the disabled change alone, got \
         {filtered:?}"
    );
}

/// RULE: a window whose schedule fires RUNS its registered task — performing the work the task
/// names in the service that owns it, which that service's own read then resolves by the id the
/// invocation reports — and publishes the status each level of the run reaches.
///
/// `task_type` is what the rule generalises over: it decides the work performed, the service
/// that holds it and how that service words the completion an invocation's event reports
/// (`announced` — a command invocation that ran to the end is a successful one, an Automation
/// execution that ran to the end is a completed one).
async fn a_window_run_performs_its_task(
    case: &str,
    task_type: &str,
    read_operation: &str,
    addressed_by: &str,
    announced: &str,
) {
    let (router, engine) = build_router();
    given_node(&engine);
    let unfiltered = given_rule_queue(
        &router,
        case,
        "every-window-run-change",
        &json!({ "source": [EVENT_SOURCE] }),
    )
    .await;
    let window_id = given_window(&router, case, "window-runs").await;
    let window_target_id = given_target(&router, case, &window_id, "the-wave").await;

    // What the task names: a published command document for the send, and a runbook this case
    // created for the automation — each a document this emulator really holds, so the work the
    // dispatch performs is work that service can run.
    let task_arn = if task_type == "RUN_COMMAND" {
        SHELL_DOCUMENT.to_string()
    } else {
        let name = "window-runbook";
        ssm(
            &router,
            case,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Automation",
                "Content": json!({
                    "schemaVersion": "0.3",
                    "mainSteps": [{
                        "name": "settle",
                        "action": "aws:sleep",
                        "inputs": { "Duration": "PT0S" },
                    }],
                })
                .to_string(),
            }),
        )
        .await;
        name.to_string()
    };
    let mut register = json!({
        "WindowId": window_id,
        "TaskArn": task_arn,
        "TaskType": task_type,
        "Targets": [{ "Key": "WindowTargetIds", "Values": [window_target_id] }],
        "MaxConcurrency": "1",
        "MaxErrors": "1",
    });
    if task_type == "RUN_COMMAND" {
        register["TaskInvocationParameters"] = json!({
            "RunCommand": { "Parameters": { "commands": ["echo window"] } },
        });
    }
    ssm(&router, case, "RegisterTaskWithMaintenanceWindow", &register).await;
    aged(&engine, case, &window_id);

    let invocation = settled_invocation(
        &router,
        case,
        &window_id,
        "the invocation to report the work it performed",
        |invocation| {
            invocation["ExecutionId"].as_str().is_some()
                && invocation["Status"].as_str() == Some(SUCCESS)
        },
    )
    .await;
    assert_eq!(
        invocation["TaskType"].as_str(),
        Some(task_type),
        "case {case:?}: expected the task type the register stated, got {invocation}"
    );
    assert_eq!(
        invocation["WindowTargetId"].as_str(),
        Some(window_target_id.as_str()),
        "case {case:?}: expected the invocation to be against the registered target, got \
         {invocation}"
    );

    // The id the invocation reports is one the SERVING service holds the work under: the
    // dispatch really performed it rather than reporting an id nothing minted.
    let execution_id = invocation["ExecutionId"].as_str().unwrap_or_default();
    let mut read = json!({ addressed_by: execution_id });
    if read_operation == "GetCommandInvocation" {
        read["InstanceId"] = json!(NODE);
    }
    let (status, performed) = ssm_answered(&router, read_operation, &read).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {read_operation} to resolve the id the invocation reports, got \
         {status} with {performed}"
    );

    // ...and every level of the run published the status it reached. The run reaches its own
    // only once the work its dispatch started has finished, so it is waited for on the surface
    // that reports it — reading a run is also what publishes what it reached.
    settled_run(&router, case, &window_id, SUCCESS).await;
    let envelopes = delivered_until(
        &router,
        case,
        &unfiltered,
        "the run, its task execution and its invocation each reporting their completion",
        |held| {
            statuses_of(held, EXECUTION_STATE_CHANGE)
                .iter()
                .any(|held| held == SUCCESS)
                && statuses_of(held, TASK_EXECUTION_STATE_CHANGE)
                    .iter()
                    .any(|held| held == SUCCESS)
                && statuses_of(held, INVOCATION_STATE_CHANGE)
                    .iter()
                    .any(|held| held == announced)
        },
    )
    .await;
    let run = asserted_detail(case, &envelopes, EXECUTION_STATE_CHANGE, SUCCESS);
    assert_eq!(
        run["window-id"],
        json!(window_id),
        "case {case:?}: expected the run's event to name its window, got {run}"
    );
    let invoked = asserted_detail(case, &envelopes, INVOCATION_STATE_CHANGE, announced);
    assert_eq!(
        invoked["window-target-id"],
        json!(window_target_id),
        "case {case:?}: expected the invocation's event to name the target it ran against, got \
         {invoked}"
    );
    assert_eq!(
        invoked["owner-information"],
        json!("the-wave"),
        "case {case:?}: expected the owner information the target was registered with, got \
         {invoked}"
    );
    let task = asserted_detail(case, &envelopes, TASK_EXECUTION_STATE_CHANGE, SUCCESS);
    assert_eq!(
        task["window-execution-id"], run["window-execution-id"],
        "case {case:?}: expected the task execution's event to name the run it belongs to, got \
         {task}"
    );
}

/// RULE (see [`a_window_run_performs_its_task`]) for a `RUN_COMMAND` task: the work is a
/// command Run Command holds, which its own read resolves by the command id, and the
/// invocation's event reports the successful completion of it.
#[tokio::test]
async fn a_run_command_window_task_sends_the_command_it_names() {
    a_window_run_performs_its_task(
        "a RUN_COMMAND task, whose command Run Command holds",
        "RUN_COMMAND",
        "GetCommandInvocation",
        "CommandId",
        SUCCESS,
    )
    .await;
}

/// RULE (see [`a_window_run_performs_its_task`]) for an `AUTOMATION` task: the work is an
/// execution Automation holds, which its own read resolves by the automation execution id, and
/// the invocation's event reports that execution as COMPLETE.
#[tokio::test]
async fn an_automation_window_task_starts_the_execution_it_names() {
    a_window_run_performs_its_task(
        "an AUTOMATION task, whose execution Automation holds",
        "AUTOMATION",
        "GetAutomationExecution",
        "AutomationExecutionId",
        AUTOMATION_COMPLETE,
    )
    .await;
}

/// The instant `ahead` from now, as a parameter policy's `Timestamp` attribute states one.
fn stated_instant(ahead: Duration) -> String {
    let at = ::aws_smithy_types::DateTime::from(SystemTime::now() + ahead);
    at.fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("the instant renders")
}

/// One row of [`a_parameter_policy_acts_at_its_instant_and_announces_it`]: the case, the
/// parameter's name, how far ahead its expiration stands, the notification's lead and the unit
/// it is stated in, the policy types expected to have acted, and whether the parameter is
/// expected to be gone.
type PolicyRow = (
    &'static str,
    &'static str,
    Duration,
    (u32, &'static str),
    &'static [&'static str],
    bool,
);

/// RULE: a parameter policy ACTS at the instant its own attributes state and announces the
/// action it performed, naming the parameter and the policy type that acted — and the one
/// action that changes the store, the expiry, deletes the parameter.
///
/// The rows differ along what the rule generalises over: the policy the parameter carries and
/// the UNIT its notification states its lead in, which is what decides the instant the action
/// falls due at.
#[tokio::test]
async fn a_parameter_policy_acts_at_its_instant_and_announces_it() {
    let rows: [PolicyRow; 3] = [
        (
            "a notification an hour before an expiration an hour away, so it is due at once",
            "/policies/notified-in-hours",
            Duration::from_secs(60 * 60),
            (1, "Hours"),
            &["ExpirationNotification"],
            false,
        ),
        (
            "the same lead stated in days, against an expiration a day away",
            "/policies/notified-in-days",
            Duration::from_secs(24 * 60 * 60),
            (1, "Days"),
            &["ExpirationNotification"],
            false,
        ),
        (
            "an expiration a short way ahead, which deletes the parameter when it is reached",
            "/policies/expires",
            Duration::from_secs(2),
            (1, "Hours"),
            &["Expiration", "ExpirationNotification"],
            true,
        ),
    ];

    for (case, name, expires_in, (before, unit), expected, gone) in rows {
        let (router, _engine) = build_router();
        let queue = given_rule_queue(
            &router,
            case,
            "parameter-policy-actions",
            &json!({ "source": [EVENT_SOURCE], "detail-type": [POLICY_ACTION] }),
        )
        .await;
        let policies = json!([
            {
                "Type": "Expiration",
                "Version": "1.0",
                "Attributes": { "Timestamp": stated_instant(expires_in) },
            },
            {
                "Type": "ExpirationNotification",
                "Version": "1.0",
                "Attributes": { "Before": before.to_string(), "Unit": unit },
            },
        ]);
        ssm(
            &router,
            case,
            "PutParameter",
            &json!({
                "Name": name,
                "Value": "rotated",
                "Type": "String",
                "Tier": "Advanced",
                "Policies": policies.to_string(),
            }),
        )
        .await;

        let wanted = expected.len();
        let envelopes = delivered_until(
            &router,
            case,
            &queue,
            "the policy action each stored policy owes",
            |held| held.len() >= wanted,
        )
        .await;
        let mut acted: Vec<String> = envelopes
            .iter()
            .filter(|envelope| envelope["detail-type"] == json!(POLICY_ACTION))
            .filter_map(|envelope| {
                envelope["detail"]["policy-type"]
                    .as_str()
                    .map(str::to_string)
            })
            .collect();
        acted.sort();
        let mut wanted_types: Vec<String> =
            expected.iter().map(|policy| (*policy).to_string()).collect();
        wanted_types.sort();
        assert_eq!(
            acted, wanted_types,
            "case {case:?}: expected the policies due by now to have acted, got {envelopes:?}"
        );
        let announced = envelopes
            .iter()
            .find(|envelope| envelope["detail-type"] == json!(POLICY_ACTION))
            .unwrap_or_else(|| panic!("case {case:?}: expected a policy action, got {envelopes:?}"));
        assert_eq!(
            announced["detail"]["parameter-name"],
            json!(name),
            "case {case:?}: expected the action to name the parameter it acted on, got \
             {announced}"
        );
        assert_eq!(
            announced["detail"]["parameter-type"],
            json!("String"),
            "case {case:?}: expected the type the put stored the parameter as, got {announced}"
        );
        // The action names the POLICY that acted by its own text, which is how a client tells
        // which of the several a parameter may carry came due.
        let stated: Value = announced["detail"]["policy-content"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        assert!(
            policies
                .as_array()
                .is_some_and(|written| written.contains(&stated)),
            "case {case:?}: expected the text of one policy the put stored, got {announced}"
        );
        assert_eq!(
            stated["Type"], announced["detail"]["policy-type"],
            "case {case:?}: expected the policy's text to be the one that acted, got {announced}"
        );
        assert_eq!(
            announced["source"],
            json!(EVENT_SOURCE),
            "case {case:?}: expected the source {EVENT_SOURCE:?}, got {announced}"
        );

        // The expiry is the one action that changes the store: once it has acted the parameter
        // is gone, and a notification leaves the parameter exactly as it stands.
        let (status, read) = ssm_answered(&router, "GetParameter", &json!({ "Name": name })).await;
        if gone {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the expired parameter to be gone, got {status} with \
                 {read}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected a notification to leave the parameter, got {status} \
                 with {read}"
            );
            assert_eq!(
                read["Parameter"]["Name"],
                json!(name),
                "case {case:?}: expected the parameter the put stored, got {read}"
            );
        }
    }
}

/// The status a policy the clock has applied is reported in, and the one a policy it has not
/// reached is — the two `ParameterInlinePolicy$PolicyStatus` names a stored policy is read in
/// here, spelled out rather than imported from the service crate, so a wrong constant in the
/// implementation cannot make this suite pass.
const POLICY_FINISHED: &str = "Finished";
const POLICY_PENDING: &str = "Pending";

/// The instant `text` states, as the whole seconds since the epoch both an envelope's `time`
/// and a policy's `Timestamp` attribute are written to ([`stated_instant`]).
fn instant_of(case: &str, text: &str) -> i64 {
    ::aws_smithy_types::DateTime::from_str(text, ::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: expected an RFC 3339 instant, got {text:?}: {error}")
        })
        .secs()
}

/// One row of [`a_notification_policy_announces_itself_while_the_parameter_stands`]: the case,
/// the parameter's name, the notification's policy type, the lead or period its attributes
/// state as `(count, unit)`, and how far ahead the expiration the document states stands —
/// `None` for a document that states none, which a no-change notification needs no more than
/// the parameter does.
type NotificationRow = (
    &'static str,
    &'static str,
    &'static str,
    (u32, &'static str),
    Option<Duration>,
);

/// RULE: a parameter policy whose action is the ANNOUNCEMENT alone — a notification — is
/// announced on the account's default bus while the parameter still stands and, where it warns
/// about an expiration, at an instant before that expiration: one envelope of
/// [`POLICY_ACTION`] from `aws.ssm`, the parameter's own ARN among its `resources`, and a
/// `detail` naming the parameter, the type the put stored it as, the policy's own text and the
/// [`SUCCESS`] status of the action carried out. From then on that policy is reported
/// [`POLICY_FINISHED`], a policy the clock has not applied is reported [`POLICY_PENDING`], and
/// the parameter still reads its value back.
///
/// The rows differ along what the rule generalises over: the policy type that notifies, the
/// COUNT and the UNIT its span is stated in, and how far out the instant that span names falls
/// — a lead of days or hours against an expiration further away than the lead is the
/// configuration a notification exists for ("warn me a day ahead"), and the one the clock has
/// to carry on its own, since nothing calls again in between.
#[tokio::test]
async fn a_notification_policy_announces_itself_while_the_parameter_stands() {
    let hour = 60 * 60;
    let rows: [NotificationRow; 4] = [
        (
            "a lead of an hour, before an expiration an hour and two minutes away",
            "/policies/lead-in-hours",
            "ExpirationNotification",
            (1, "Hours"),
            Some(Duration::from_secs(hour + 120)),
        ),
        (
            "the same lead stated in days, before an expiration a day and two minutes away",
            "/policies/lead-in-days",
            "ExpirationNotification",
            (1, "Days"),
            Some(Duration::from_secs(24 * hour + 120)),
        ),
        (
            "a lead of six hours, before an expiration a week away",
            "/policies/lead-in-six-hours",
            "ExpirationNotification",
            (6, "Hours"),
            Some(Duration::from_secs(7 * 24 * hour)),
        ),
        (
            "a no-change notification a day after the write, with no expiration at all",
            "/policies/unchanged-for-a-day",
            "NoChangeNotification",
            (1, "Days"),
            None,
        ),
    ];

    for (case, name, policy_type, (count, unit), expires_in) in rows {
        let (router, _engine) = build_router();
        let queue = given_rule_queue(
            &router,
            case,
            "parameter-policy-notifications",
            &json!({
                "source": [EVENT_SOURCE],
                "detail-type": [POLICY_ACTION],
                "detail": { "parameter-name": [name] },
            }),
        )
        .await;
        // The attribute the span is stated in is the one that policy type measures: a lead
        // BEFORE the expiration for an expiration notification, a period AFTER the last write
        // for a no-change notification.
        let span = if policy_type == "NoChangeNotification" {
            "After"
        } else {
            "Before"
        };
        let notification = json!({
            "Type": policy_type,
            "Version": "1.0",
            "Attributes": { span: count.to_string(), "Unit": unit },
        });
        let expiration = expires_in.map(|ahead| {
            json!({
                "Type": "Expiration",
                "Version": "1.0",
                "Attributes": { "Timestamp": stated_instant(ahead) },
            })
        });
        let written: Vec<Value> = expiration
            .clone()
            .into_iter()
            .chain([notification.clone()])
            .collect();
        ssm(
            &router,
            case,
            "PutParameter",
            &json!({
                "Name": name,
                "Value": "lead-time",
                "Type": "String",
                "Tier": "Advanced",
                "Policies": Value::Array(written).to_string(),
            }),
        )
        .await;

        let envelopes = delivered_until(
            &router,
            case,
            &queue,
            "the policy action the stored notification owes",
            |held| {
                held.iter()
                    .any(|envelope| envelope["detail"]["policy-type"] == json!(policy_type))
            },
        )
        .await;
        let announced = envelopes
            .iter()
            .find(|envelope| envelope["detail"]["policy-type"] == json!(policy_type))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the notification's action, got {envelopes:?}")
            });
        assert_eq!(
            announced["source"],
            json!(EVENT_SOURCE),
            "case {case:?}: expected the source {EVENT_SOURCE:?}, got {announced}"
        );
        assert_eq!(
            announced["detail-type"],
            json!(POLICY_ACTION),
            "case {case:?}: expected the detail-type {POLICY_ACTION:?}, got {announced}"
        );
        assert_eq!(
            announced["detail"]["parameter-name"],
            json!(name),
            "case {case:?}: expected the action to name the parameter, got {announced}"
        );
        assert_eq!(
            announced["detail"]["parameter-type"],
            json!("String"),
            "case {case:?}: expected the type the put stored the parameter as, got {announced}"
        );
        assert_eq!(
            announced["detail"]["action-status"],
            json!(SUCCESS),
            "case {case:?}: expected the status of an action carried out, got {announced}"
        );
        // The action names the POLICY that acted by its own text, which is how a client tells
        // which of the several a parameter may carry came due.
        let content: Value = announced["detail"]["policy-content"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        assert_eq!(
            content, notification,
            "case {case:?}: expected the notification's own text, got {announced}"
        );

        // The parameter a notification acted on is left exactly as it stands: its value still
        // reads back, and the ARN that read reports is the resource the action named.
        let read = ssm(&router, case, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            read["Parameter"]["Value"],
            json!("lead-time"),
            "case {case:?}: expected the parameter to outlive its notification, got {read}"
        );
        assert_eq!(
            announced["resources"],
            json!([read["Parameter"]["ARN"]]),
            "case {case:?}: expected the resources to name the parameter's own ARN, got \
             {announced} beside {read}"
        );

        // An announcement about an expiration lands BEFORE it: the warning is of no use at or
        // after the instant it warns about.
        if let Some(expiration) = &expiration {
            let at = instant_of(case, announced["time"].as_str().unwrap_or_default());
            let expires = instant_of(
                case,
                expiration["Attributes"]["Timestamp"]
                    .as_str()
                    .unwrap_or_default(),
            );
            assert!(
                at < expires,
                "case {case:?}: expected the announcement before the expiration at {expires}, \
                 got {at} in {announced}"
            );
        }

        // And from then on each policy is reported in the status the clock brought it to: the
        // notification was applied, the expiration still ahead of the clock was not.
        let described = ssm(&router, case, "DescribeParameters", &json!({})).await;
        let metadata = described["Parameters"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|held| held["Name"] == json!(name))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the parameter's metadata, got {described}")
            });
        let reported: Vec<(String, String)> = metadata["Policies"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|held| {
                (
                    held["PolicyType"].as_str().unwrap_or_default().to_string(),
                    held["PolicyStatus"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let mut wanted = Vec::new();
        if expiration.is_some() {
            wanted.push(("Expiration".to_string(), POLICY_PENDING.to_string()));
        }
        wanted.push((policy_type.to_string(), POLICY_FINISHED.to_string()));
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the statuses {wanted:?}, got {metadata}"
        );
    }
}
