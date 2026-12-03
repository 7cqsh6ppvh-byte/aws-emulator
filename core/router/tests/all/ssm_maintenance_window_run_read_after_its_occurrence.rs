// SPDX-License-Identifier: CC0-1.0

//! What a run of a maintenance window reports to a client whose FIRST read lands long after the
//! occurrence the run opened at.
//!
//! RULE: a dispatched maintenance-window task is finished only once the work it was registered
//! to perform has really been performed — "the ARN of the task to run" names work in another
//! service for every task type a window takes (`MaintenanceWindowTask$TaskArn`) — so a dispatch
//! whose call to that service has not been made yet has not finished, whatever the task's
//! `TaskType`, and the invocation, the task execution holding it and the run itself report a
//! non-terminal `MaintenanceWindowExecutionStatus` until it has. However long ago the clock
//! alone would have carried every level of the run to an end, a client reading it for the first
//! time is never told that work was done before anything was asked to do it: the run settles
//! only on dispatches that report "the ID of the action performed in the service that actually
//! handled the task invocation"
//! (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`).
//!
//! RULE: once a run has run, the record chain a client is told to follow is walkable:
//! `GetMaintenanceWindowExecution` reports `TaskIds`, "the ID of the task executions from the
//! maintenance window execution", which are the same ids
//! `DescribeMaintenanceWindowExecutionTasks` lists; each of those reads back through
//! `GetMaintenanceWindowExecutionTask` with the `TaskArn` and the `Type` it was registered with;
//! and each task execution's invocations list through
//! `DescribeMaintenanceWindowExecutionTaskInvocations` and read back through
//! `GetMaintenanceWindowExecutionTaskInvocation`, every record echoing the ids of the level
//! above it.
//!
//! WHY THIS IS A ROUTER SUITE: the work a dispatched task performs lives in another service —
//! Lambda holds the functions and runs them, IAM holds the roles whose policies decide whether a
//! dispatch may make its call, STS mints the session it is signed with and CloudFormation builds
//! the deployment package from the inline source below (`core/router/Cargo.toml` is a pinned
//! path, so this test crate can take no archive writer of its own). Systems Manager's own crate
//! can assert only its half.
//!
//! WHAT MAKES THE WAIT OBSERVABLE WITHOUT TIMING: a window's `CreatedDate` is moved BACK through
//! the engine, far enough that the clock alone would already have ended the whole run, so the
//! rows are about the WORK and never about a span of time; the function one row runs waits for a
//! parameter this suite leaves unwritten, so its dispatch is in flight for exactly as long as
//! the suite says; and every read that waits looks AGAIN until the condition holds or a generous
//! deadline passes. Nothing here sleeps for a transition or asserts on the wall clock.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_runs::RUN_STEP;
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode, opt_element, outputs_of};

/// The Region every request here signs for.
const REGION: &str = "us-west-2";

/// The long-term key every emulator publishes, which is the account's own ambient identity: IAM
/// holds no policy for it, so it is the administrative caller the setup is written as.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The `X-Amz-Target` prefix of Systems Manager's awsJson1_1 wire.
const SSM_TARGET_PREFIX: &str = "AmazonSSM";

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which is what
/// decides the calls a dispatched task of one may make.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// The trust policy a maintenance window's service role carries: the service that runs the task
/// is the principal that assumes it.
const SSM_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ssm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The schedule every window here carries: one occurrence every half hour, the series anchored at
/// the window's creation, so moving that creation back by one period makes exactly one occurrence
/// due.
const SCHEDULE: &str = "rate(30 minutes)";

/// One period of [`SCHEDULE`].
const PERIOD: Duration = Duration::from_secs(30 * 60);

/// How far PAST its occurrence every window here is moved: one period, plus more spans than a run
/// has levels (dispatch, invocation, task execution, run), so by the first read the clock alone
/// would have carried every level of the run to an end. That is what makes these rows about the
/// work the run performed rather than about the clock.
fn aged_past_the_whole_run() -> Duration {
    PERIOD + 5 * RUN_STEP
}

/// How long a read that waits for the run to get somewhere keeps looking. Generous: the condition
/// is what this suite waits for, never a span of time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long one look waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(100);

/// How long a row asserting an ABSENCE of change keeps looking before concluding nothing changed:
/// more than the span a level of a run settles in, so a change the clock would have carried has
/// had its chance.
const QUIET_WINDOW: Duration = Duration::from_secs(2);

/// The runtime the functions below run on, and how long Lambda allows each of them to run:
/// generously more than the span the gated function waits for its parameter, so that function is
/// stopped by this suite writing the parameter and never by its own bound.
const RUNTIME: &str = "python3.12";
const FUNCTION_TIMEOUT: u64 = 120;

/// The function a row's task names when the work must be OBSERVABLE while it runs: AWS's managed
/// policy for a window's service role allows invoking a function whose name starts with `SSM`, so
/// this is a function such a role may run.
const GATED_FUNCTION: &str = "SSM-late-read-gated";

/// The function a row names when the work must really HAPPEN: it writes the parameter its event
/// names, so an invocation that was really performed is observable as that parameter.
const MARKER_FUNCTION: &str = "SSM-late-read-marker";

/// The two handlers the functions run, deployed from one inline source.
///
/// Both read the name they act on out of the EVENT, which is the `Payload` the window task was
/// registered with ("JSON to provide to your Lambda function as input",
/// `MaintenanceWindowLambdaParameters$Payload`), so a run that reaches the function at all proves
/// that payload arrived.
const HANDLERS: &str = r#"
import time

import boto3

CLIENT = boto3.client("ssm")

WAITS_FOR = 60.0
LOOKS_AGAIN_AFTER = 0.1


def gated(event, context):
    gate = event["gate"]
    giving_up_at = time.time() + WAITS_FOR
    while time.time() < giving_up_at:
        try:
            CLIENT.get_parameter(Name=gate)
        except Exception:
            time.sleep(LOOKS_AGAIN_AFTER)
            continue
        return {"released": gate}
    raise RuntimeError("the gate was never written")


def marker(event, context):
    name = event["marker"]
    CLIENT.put_parameter(Name=name, Value="ran", Type="String", Overwrite=True)
    return {"wrote": name}
"#;

/// Keep these at or above the sizes the emulator's own boot path gives its workers: the handlers
/// above run on a worker, and assembling the router costs stack.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;
const WORKER_STACK_SIZE: usize = 16 * 1024 * 1024;

/// The `MaintenanceWindowExecutionStatus` values a record stops moving at: one that is `PENDING`
/// or `IN_PROGRESS` is still going and `CANCELLING` is still stopping, from that modelled enum.
const TERMINAL_STATUSES: [&str; 5] = [
    "SUCCESS",
    "FAILED",
    "TIMED_OUT",
    "CANCELLED",
    "SKIPPED_OVERLAPPING",
];

/// Whether `status` is one of [`TERMINAL_STATUSES`].
fn is_terminal(status: &str) -> bool {
    TERMINAL_STATUSES.contains(&status)
}

/// The five services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts them —
/// with the engine, which is where a window's creation is moved back.
fn build_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which is
    // where a service reads the Region and the caller's access key id.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
    )
}

/// One Systems Manager call, which must succeed.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{SSM_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("ssm"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} {parsed}"
    );
    parsed
}

/// One IAM awsQuery call, which must succeed, answering the XML it sent.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, String)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("https://iam.amazonaws.com/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must succeed, got {status} with {text}"
    );
    text
}

/// One CloudFormation awsQuery call, as its status and the XML it answered.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    parameters: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// The template the functions are deployed from: the execution role they run as, and one function
/// per handler above.
fn template() -> String {
    let function = |name: &str, handler: &str| {
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": name,
                "Runtime": RUNTIME,
                "Handler": format!("index.{handler}"),
                "Role": { "Fn::GetAtt": ["HandlerRole", "Arn"] },
                "Timeout": FUNCTION_TIMEOUT,
                "Code": { "ZipFile": HANDLERS },
            },
        })
    };
    json!({
        "Resources": {
            "HandlerRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "lambda.amazonaws.com" },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    // What the handlers do: read the parameter that releases them and write the
                    // one that records they ran.
                    "Policies": [{
                        "PolicyName": "late-read-handler-parameters",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": ["ssm:GetParameter", "ssm:PutParameter"],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Gated": function(GATED_FUNCTION, "gated"),
            "Marker": function(MARKER_FUNCTION, "marker"),
        },
        "Outputs": {
            "GatedArn": { "Value": { "Fn::GetAtt": ["Gated", "Arn"] } },
            "MarkerArn": { "Value": { "Fn::GetAtt": ["Marker", "Arn"] } },
        },
    })
    .to_string()
}

/// Deploy the stack and answer the ARN each function was created under, by output key.
///
/// The wait is on the stack reaching a terminal status — the condition — rather than on a span of
/// time.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> ::std::collections::BTreeMap<String, String> {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack.to_string()),
            ("TemplateBody", template()),
            ("Capabilities.member.1", "CAPABILITY_IAM".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the stack must be accepted, got {status} with {body}"
    );
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack.to_string())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the stack must be readable, got {status} with {body}"
        );
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") {
            assert_eq!(
                reached, "CREATE_COMPLETE",
                "case {case:?}: the stack must deploy, got {reached} with {body}"
            );
            return outputs_of(&body);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack to settle, last saw {reached}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Create the service role the window's tasks run as — trusted by Systems Manager, carrying the
/// AWS-managed policy for one — and answer its ARN.
async fn window_service_role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", SSM_TRUST_POLICY.to_string()),
        ],
    )
    .await;
    iam(
        router,
        case,
        "AttachRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyArn", MANAGED_WINDOW_POLICY.to_string()),
        ],
    )
    .await;
    element(&created, "Arn")
}

/// The `Payload` a `LAMBDA` task is registered with, as the wire carries that blob member: the two
/// parameter names this suite's handlers read and write.
fn payload(gate: &str, marker: &str) -> String {
    ::aws_smithy_types::base64::encode(
        json!({ "gate": gate, "marker": marker })
            .to_string()
            .as_bytes(),
    )
}

/// Create the runbook `name`: one step that waits out `span`, and no parameter without a default,
/// so an `AUTOMATION` task naming it starts an execution Automation admits and runs for that span.
async fn given_runbook(router: &MultiServiceRouter, case: &str, name: &str, span: &str) {
    ssm(
        router,
        case,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": "Automation",
            "Content": json!({
                "schemaVersion": "0.3",
                "mainSteps": [{
                    "name": "work",
                    "action": "aws:sleep",
                    "inputs": { "Duration": span },
                }],
            })
            .to_string(),
        }),
    )
    .await;
}

/// One task to register with a window: its type, the work its `TaskArn` names, the priority it
/// falls into and the invocation parameters that type takes.
struct TaskSpec {
    task_type: &'static str,
    task_arn: String,
    priority: i64,
    invocation_parameters: Value,
}

/// Create a window on [`SCHEDULE`], register `tasks` with it running as `role_arn`, then move the
/// window's creation back so its one occurrence — and every span the clock alone gives that run —
/// has already passed.
///
/// Answers the `WindowId`.
async fn window_past_its_whole_run(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    role_arn: &str,
    tasks: &[TaskSpec],
) -> String {
    let created = ssm(
        router,
        case,
        "CreateMaintenanceWindow",
        &json!({
            "Name": name,
            "Schedule": SCHEDULE,
            "Duration": 2,
            "Cutoff": 0,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    let window_id = created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string();
    for task in tasks {
        ssm(
            router,
            case,
            "RegisterTaskWithMaintenanceWindow",
            &json!({
                "WindowId": window_id,
                "TaskArn": task.task_arn,
                "TaskType": task.task_type,
                "Priority": task.priority,
                "ServiceRoleArn": role_arn,
                "TaskInvocationParameters": task.invocation_parameters,
            }),
        )
        .await;
    }
    // The schedule is read against the clock, so ageing the window is how a suite asks about an
    // occurrence the clock has reached without waiting for one.
    let aged = aged_past_the_whole_run();
    {
        let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
        let mut store = state.lock();
        let window = store
            .maintenance_window_mut(REGION, &window_id)
            .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
        window.created_date = window
            .created_date
            .checked_sub(aged)
            .unwrap_or(window.created_date);
    }
    window_id
}

/// The `Status` a reported record carries.
fn status_of(reported: &Value) -> String {
    reported["Status"].as_str().unwrap_or_default().to_string()
}

/// The runs `window_id` holds, as the listing reports them.
async fn runs(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let listed = ssm(
        router,
        case,
        "DescribeMaintenanceWindowExecutions",
        &json!({ "WindowId": window_id }),
    )
    .await;
    listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The id of the one run `window_id` has opened, once it has opened one.
async fn opened_run(router: &MultiServiceRouter, case: &str, window_id: &str) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        if let Some(run) = listed.first() {
            return run["WindowExecutionId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window to open a run with nothing but the clock \
             running, got {listed:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// One read of the run `run_id`.
async fn run_read(router: &MultiServiceRouter, case: &str, run_id: &str) -> Value {
    ssm(
        router,
        case,
        "GetMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await
}

/// The task executions of `run_id`, as the run's own listing reports them.
async fn task_executions(router: &MultiServiceRouter, case: &str, run_id: &str) -> Vec<Value> {
    let listed = ssm(
        router,
        case,
        "DescribeMaintenanceWindowExecutionTasks",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    listed["WindowExecutionTaskIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The task execution of `run_id` that ran the task naming `task_arn`, or `None` while the run
/// lists none for it.
async fn task_execution_of(
    router: &MultiServiceRouter,
    case: &str,
    run_id: &str,
    task_arn: &str,
) -> Option<Value> {
    task_executions(router, case, run_id)
        .await
        .into_iter()
        .find(|identity| identity["TaskArn"].as_str() == Some(task_arn))
}

/// The invocations of one task execution of `run_id`.
async fn invocations(
    router: &MultiServiceRouter,
    case: &str,
    run_id: &str,
    task_execution_id: &str,
) -> Vec<Value> {
    let listed = ssm(
        router,
        case,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
    )
    .await;
    listed["WindowExecutionTaskInvocationIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Whether the parameter `name` is held, which is how a handler that really ran is observed.
async fn parameter_held(router: &MultiServiceRouter, case: &str, name: &str) -> bool {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{SSM_TARGET_PREFIX}.GetParameter"))
        .header("authorization", authorization("ssm"))
        .body(Bytes::from(json!({ "Name": name }).to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    assert!(
        status == 200 || status == 400,
        "case {case:?}: a read of {name} is served or reports a miss, got {status} with {}",
        String::from_utf8_lossy(response.body())
    );
    status == 200
}

/// Write the parameter the gated handler is waiting for, which is what lets its invocation finish.
async fn release(router: &MultiServiceRouter, case: &str, gate: &str) {
    ssm(
        router,
        case,
        "PutParameter",
        &json!({ "Name": gate, "Value": "go", "Type": "String", "Overwrite": true }),
    )
    .await;
}

/// How a row proves the work its task names was really performed.
enum WorkProof {
    /// The function wrote this parameter, so an invocation that really happened is observable as
    /// the parameter being held.
    Parameter(String),
    /// The id the invocation reports names an Automation execution that service holds, terminal by
    /// the time the run is.
    AutomationExecution,
}

/// Drive `body` on a MULTI-THREAD runtime with the worker stack the emulator's own boot path gives
/// its workers (`core/router/src/main.rs`), because that is the runtime the emulator serves on: a
/// window's dispatch is performed by a task of its own and the function it invokes runs on a
/// thread of its own. Assembling the router costs stack, so the suite is driven on an explicitly
/// sized thread.
fn driven(name: &str, body: impl ::std::future::Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .name(name.to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = ::tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(WORKER_STACK_SIZE)
                .build()
                .expect("a multi-thread runtime");
            runtime.block_on(body);
        })
        .expect("the sized thread spawns")
        .join()
        .expect("the suite thread runs to completion");
}

/// RULE: a run read for the first time long after its occurrence settles only on work that was
/// really performed, and the record chain from the run to its invocations is walkable.
#[test]
fn a_late_read_reports_only_work_that_was_performed() {
    driven("the late-read rows", drive_late_read());
}

/// RULE: a dispatch whose work has not been performed is reported as running, and the priority
/// group queued behind it is not dispatched at all — however long ago the clock alone would have
/// ended both.
#[test]
fn a_dispatch_whose_work_has_not_run_is_reported_as_running() {
    driven("the work-in-flight rows", drive_work_in_flight());
}

/// The rows about a run whose work is over by the time it is read.
async fn drive_late_read() {
    let (router, engine) = build_router();
    let setup = "the late-read rows";
    let functions = deployed(&router, setup, "ssm-late-read-functions").await;
    let marker_function = functions
        .get("MarkerArn")
        .cloned()
        .expect("the stack reports the marker function's ARN");
    let role = window_service_role(&router, setup, "window-late-read-role").await;
    let runbook = "late-read-runbook";
    given_runbook(&router, setup, runbook, "PT3S").await;

    // (case, the task registered with the window, how the row proves the work really happened)
    let rows: [(&str, TaskSpec, WorkProof); 2] = [
        (
            // A call that RUNS the work: `Invoke` answers only once the function has returned.
            "a LAMBDA task, whose dispatch runs the work it names",
            TaskSpec {
                task_type: "LAMBDA",
                task_arn: marker_function.clone(),
                priority: 1,
                invocation_parameters: json!({
                    "Lambda": { "Payload": payload("/late-read/unused-gate", "/late-read/marker") },
                }),
            },
            WorkProof::Parameter("/late-read/marker".to_string()),
        ),
        (
            // A call that SUBMITS the work: `StartAutomationExecution` answers as soon as the
            // execution is admitted, and that execution goes on running afterwards.
            "an AUTOMATION task, whose dispatch submits the work it names",
            TaskSpec {
                task_type: "AUTOMATION",
                task_arn: runbook.to_string(),
                priority: 1,
                invocation_parameters: json!({
                    "Automation": { "DocumentVersion": "$DEFAULT" },
                }),
            },
            WorkProof::AutomationExecution,
        ),
    ];

    for (ordinal, (case, task, proof)) in rows.into_iter().enumerate() {
        let task_type = task.task_type;
        let task_arn = task.task_arn.clone();
        let window = window_past_its_whole_run(
            &router,
            &engine,
            case,
            &format!("late-read-window-{ordinal}"),
            &role,
            ::std::slice::from_ref(&task),
        )
        .await;
        let run_id = opened_run(&router, case, &window).await;

        // The run settles only once the work its dispatch named has been performed, so this waits
        // for the condition and never for a span.
        let deadline = Instant::now() + POLL_DEADLINE;
        let settled = loop {
            let read = run_read(&router, case, &run_id).await;
            if is_terminal(&status_of(&read)) {
                break read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the run to settle with nothing but the clock running, \
                 got {read}"
            );
            ::tokio::time::sleep(POLL_PAUSE).await;
        };
        assert_eq!(
            status_of(&settled),
            "SUCCESS",
            "case {case:?}: a run is as good as the tasks it dispatched, got {settled}"
        );
        assert!(
            settled["EndTime"].as_f64().is_some(),
            "case {case:?}: a settled run reports when it ended, got {settled}"
        );

        // The chain: the run's own `TaskIds` are the task executions the run's listing reports.
        let reported_ids: BTreeSet<String> = settled["TaskIds"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|id| id.as_str().map(str::to_string))
            .collect();
        let listed = task_executions(&router, case, &run_id).await;
        let listed_ids: BTreeSet<String> = listed
            .iter()
            .filter_map(|identity| identity["TaskExecutionId"].as_str().map(str::to_string))
            .collect();
        assert!(
            !reported_ids.is_empty(),
            "case {case:?}: a run that has run reports the task executions it ran, got {settled}"
        );
        assert_eq!(
            reported_ids, listed_ids,
            "case {case:?}: the run's TaskIds are the task executions it lists, got {listed:?}"
        );

        // Each of them reads back as the task it ran, with the type and ARN it was registered
        // with.
        let identity = task_execution_of(&router, case, &run_id, &task_arn)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: {task_arn} has a task execution of its own"));
        let task_execution_id = identity["TaskExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a task execution reports its id"))
            .to_string();
        let read = ssm(
            &router,
            case,
            "GetMaintenanceWindowExecutionTask",
            &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
        )
        .await;
        assert_eq!(
            read["WindowExecutionId"].as_str(),
            Some(run_id.as_str()),
            "case {case:?}: the task execution echoes the run it belongs to, got {read}"
        );
        assert_eq!(
            read["TaskExecutionId"].as_str(),
            Some(task_execution_id.as_str()),
            "case {case:?}: the task execution echoes its own id, got {read}"
        );
        assert_eq!(
            read["Type"].as_str(),
            Some(task_type),
            "case {case:?}: the task execution reports the type it was registered with, got {read}"
        );
        assert_eq!(
            read["TaskArn"].as_str(),
            Some(task_arn.as_str()),
            "case {case:?}: the task execution reports the work it was registered to run, got \
             {read}"
        );
        assert_eq!(
            status_of(&read),
            "SUCCESS",
            "case {case:?}: the dispatch ran to the end, got {read}"
        );

        // And each invocation of it reports the action that really performed it, which is what
        // reading the run as settled rests on.
        let held = invocations(&router, case, &run_id, &task_execution_id).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: a targetless task is one dispatch, got {held:?}"
        );
        let mut performed: Vec<String> = Vec::new();
        for invocation in &held {
            assert_eq!(
                invocation["WindowExecutionId"].as_str(),
                Some(run_id.as_str()),
                "case {case:?}: the invocation echoes the run it belongs to, got {invocation}"
            );
            assert_eq!(
                invocation["TaskExecutionId"].as_str(),
                Some(task_execution_id.as_str()),
                "case {case:?}: the invocation echoes the task execution it belongs to, got \
                 {invocation}"
            );
            assert_eq!(
                status_of(invocation),
                "SUCCESS",
                "case {case:?}: the dispatch ran to the end, got {invocation}"
            );
            let action = invocation["ExecutionId"].as_str().unwrap_or_default();
            assert!(
                !action.is_empty(),
                "case {case:?}: a run reported as settled performed its work, so the dispatch \
                 reports the action that handled it, got {invocation}"
            );
            performed.push(action.to_string());

            // The last link: the invocation reads back by its own id.
            let invocation_id = invocation["InvocationId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: an invocation reports its id"));
            let read = ssm(
                &router,
                case,
                "GetMaintenanceWindowExecutionTaskInvocation",
                &json!({
                    "WindowExecutionId": run_id,
                    "TaskId": task_execution_id,
                    "InvocationId": invocation_id,
                }),
            )
            .await;
            assert_eq!(
                (
                    read["WindowExecutionId"].as_str(),
                    read["TaskExecutionId"].as_str(),
                    read["InvocationId"].as_str(),
                    read["TaskType"].as_str(),
                ),
                (
                    Some(run_id.as_str()),
                    Some(task_execution_id.as_str()),
                    Some(invocation_id),
                    Some(task_type),
                ),
                "case {case:?}: the invocation reads back as the one the listing named, got {read}"
            );
        }

        // What the row itself proves: the work really happened where it lives.
        match &proof {
            WorkProof::Parameter(name) => assert!(
                parameter_held(&router, case, name).await,
                "case {case:?}: the function the task named really ran, so it wrote {name}"
            ),
            WorkProof::AutomationExecution => {
                for action in &performed {
                    let read = ssm(
                        &router,
                        case,
                        "GetAutomationExecution",
                        &json!({ "AutomationExecutionId": action }),
                    )
                    .await;
                    assert_eq!(
                        read["AutomationExecution"]["AutomationExecutionStatus"].as_str(),
                        Some("Success"),
                        "case {case:?}: the run settled, so the execution {action} it started \
                         has too, got {read}"
                    );
                }
            }
        }
    }
}

/// The rows about a run whose first group's work is still being performed when it is read.
async fn drive_work_in_flight() {
    let (router, engine) = build_router();
    let case = "a run read past every span the clock gives it while its function waits";
    let functions = deployed(&router, case, "ssm-work-in-flight-functions").await;
    let gated = functions
        .get("GatedArn")
        .cloned()
        .expect("the stack reports the gated function's ARN");
    let marker_function = functions
        .get("MarkerArn")
        .cloned()
        .expect("the stack reports the marker function's ARN");
    let role = window_service_role(&router, case, "window-work-in-flight-role").await;
    let gate = "/work-in-flight/gate";
    let marker = "/work-in-flight/marker";

    let tasks = [
        TaskSpec {
            task_type: "LAMBDA",
            task_arn: gated.clone(),
            priority: 1,
            invocation_parameters: json!({ "Lambda": { "Payload": payload(gate, marker) } }),
        },
        TaskSpec {
            task_type: "LAMBDA",
            task_arn: marker_function.clone(),
            priority: 2,
            invocation_parameters: json!({ "Lambda": { "Payload": payload(gate, marker) } }),
        },
    ];
    let window = window_past_its_whole_run(
        &router,
        &engine,
        case,
        "work-in-flight-window",
        &role,
        &tasks,
    )
    .await;
    let run_id = opened_run(&router, case, &window).await;

    // The gate is unwritten, so the priority-1 function is still running for as long as this suite
    // leaves it so: every level of the run is reported as running and the group behind it has not
    // been dispatched at all — asserted again and again over a quiet window, because what is
    // under test is an ABSENCE of the change the clock alone would have made.
    let looks = QUIET_WINDOW.as_millis() / POLL_PAUSE.as_millis();
    for _ in 0..looks {
        let read = run_read(&router, case, &run_id).await;
        assert_eq!(
            status_of(&read),
            "IN_PROGRESS",
            "case {case:?}: the run's work is still being performed, so the run is running, got \
             {read}"
        );
        assert!(
            read["EndTime"].as_f64().is_none(),
            "case {case:?}: a run that has not finished reports no end, got {read}"
        );
        let running = task_execution_of(&router, case, &run_id, &gated)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the dispatched task is listed"));
        assert_eq!(
            status_of(&running),
            "IN_PROGRESS",
            "case {case:?}: a dispatch whose function is still running is running, got {running}"
        );
        let task_execution_id = running["TaskExecutionId"].as_str().unwrap_or_default();
        for invocation in &invocations(&router, case, &run_id, task_execution_id).await {
            assert_eq!(
                status_of(invocation),
                "IN_PROGRESS",
                "case {case:?}: the dispatch runs for as long as its function does, got \
                 {invocation}"
            );
        }
        let queued = task_execution_of(&router, case, &run_id, &marker_function)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the queued task is listed"));
        assert_eq!(
            status_of(&queued),
            "PENDING",
            "case {case:?}: the group behind a running one is still queued, got {queued}"
        );
        assert!(
            !parameter_held(&router, case, marker).await,
            "case {case:?}: the queued function has not been invoked, so it wrote nothing"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }

    // Released, the function returns: the group behind it is dispatched and really runs, and the
    // run settles on what its tasks came to.
    release(&router, case, gate).await;
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = run_read(&router, case, &run_id).await;
        if is_terminal(&status_of(&read)) {
            assert_eq!(
                status_of(&read),
                "SUCCESS",
                "case {case:?}: both functions ran to the end, got {read}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the released run to settle, got {read}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
    assert!(
        parameter_held(&router, case, marker).await,
        "case {case:?}: the queued function ran once its own group was dispatched, so it wrote \
         its marker"
    );
    for task_arn in [&gated, &marker_function] {
        let identity = task_execution_of(&router, case, &run_id, task_arn)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: {task_arn} has a task execution of its own"));
        assert_eq!(
            status_of(&identity),
            "SUCCESS",
            "case {case:?}: {task_arn} ran to the end, got {identity}"
        );
        let task_execution_id = identity["TaskExecutionId"].as_str().unwrap_or_default();
        for invocation in &invocations(&router, case, &run_id, task_execution_id).await {
            assert!(
                invocation["ExecutionId"]
                    .as_str()
                    .is_some_and(|action| !action.is_empty()),
                "case {case:?}: a dispatch that really ran reports the action that handled it, \
                 got {invocation}"
            );
        }
    }
}
