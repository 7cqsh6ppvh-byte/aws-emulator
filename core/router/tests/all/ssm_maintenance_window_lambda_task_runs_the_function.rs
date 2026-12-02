// SPDX-License-Identifier: CC0-1.0

//! A maintenance window's `LAMBDA` task really RUNNING its function, and a cancel of a run
//! that is still running one.
//!
//! RULE: a dispatched maintenance-window task performs its work in the service its `TaskArn`
//! names — "for LAMBDA tasks, the value is the function name or ARN"
//! (`MaintenanceWindowTask$TaskArn`) — and the dispatch, the task execution holding it and the
//! run itself report `IN_PROGRESS` until that work is over, so a task whose work takes a long
//! time is observable as running for that long and the priority group queued behind it is not
//! dispatched at all while it runs ("tasks in a maintenance window are scheduled in priority
//! order", `MaintenanceWindowTask$Priority`). An `Invoke` of a function answers only once the
//! function has returned, so a window task of that type lasts exactly as long as the function
//! does. Because the invocation is a real signed call, the service that SERVES it decides it:
//! a role whose policies allow `lambda:InvokeFunction` on the function has it run, and a role
//! whose policies do not is answered that service's own refusal, which fails the invocation
//! and runs nothing.
//!
//! RULE: `CancelMaintenanceWindowExecution` "stops a maintenance window execution that is
//! already in progress and cancels any tasks in the window that haven't already starting
//! running", so a cancel that reaches a run while one of its tasks is still running leaves
//! that task `CANCELLED`, leaves every task still queued behind it `CANCELLED` with no work
//! performed for it at all, and takes the run through `CANCELLING` to `CANCELLED` — and what
//! the already-running work came to afterwards changes none of that.
//!
//! Five services have to agree, so this is the suite that can pin it: Systems Manager runs the
//! window, Lambda holds the functions and runs them, IAM holds the roles and their policies,
//! STS mints the session the invocation is signed with, and CloudFormation builds the
//! deployment package from the inline source below (`core/router/Cargo.toml` is a pinned path,
//! so this test crate can take no archive writer of its own). Each crate's own tests can
//! assert only its own half.
//!
//! WHAT MAKES THE WAIT OBSERVABLE WITHOUT TIMING: the function this suite runs waits for a
//! parameter to appear — the window task's own `Payload` names it — so it is still running
//! for exactly as long as the suite leaves that parameter unwritten, whatever speed the host
//! runs at. Every read that waits looks AGAIN until the condition holds or a generous deadline
//! passes, and the window's `CreatedDate` is moved BACK through the engine so an occurrence its
//! own schedule names has already passed: nothing here sleeps for a transition.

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

/// The long-term key every emulator publishes, which is the account's own ambient identity:
/// IAM holds no policy for it, so it is the administrative caller the setup is written as.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The `X-Amz-Target` prefix of Systems Manager's awsJson1_1 wire.
const SSM_TARGET_PREFIX: &str = "AmazonSSM";

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which is what
/// its documentation tells an operator to attach to it — and what decides which functions a
/// dispatched task may invoke: it allows `lambda:InvokeFunction` on
/// `arn:aws:lambda:*:*:function:SSM*` and on nothing else.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// The trust policy a maintenance window's service role carries: the service that runs the
/// task is the principal that assumes it.
const SSM_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ssm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The schedule every window here carries: one occurrence every half hour, the series anchored
/// at the window's creation, so moving the creation back by one period makes exactly one
/// occurrence due.
const SCHEDULE: &str = "rate(30 minutes)";

/// One period of [`SCHEDULE`].
const PERIOD: Duration = Duration::from_secs(30 * 60);

/// How long a read that waits for the run to get somewhere keeps looking. Generous: the
/// condition is what this suite waits for, never a span of time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long one look waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(100);

/// How long a row that asserts an ABSENCE of change keeps looking before concluding nothing
/// changed: the span a level of a run settles in, so a change the clock would have carried has
/// had its chance.
const QUIET_WINDOW: Duration = Duration::from_secs(2);

/// The runtime the functions below run on, and how long Lambda allows each of them to run:
/// generously more than the span the gated function waits for its parameter, so the function
/// is stopped by the suite writing that parameter and never by its own bound.
const RUNTIME: &str = "python3.12";
const FUNCTION_TIMEOUT: u64 = 120;

/// The function the window's priority-1 task names in the rows whose work must be OBSERVABLE
/// while it runs: AWS's managed policy for a window's service role allows invoking a function
/// whose name starts with `SSM`, so this is a function such a role may run.
const GATED_FUNCTION: &str = "SSM-window-gated";

/// The function its priority-2 task names, which writes the marker below when it runs — so
/// "the lower-priority function was never invoked" is observable as that marker's absence.
const MARKER_FUNCTION: &str = "SSM-window-marker";

/// A function the managed policy does NOT allow such a role to invoke, because its name does
/// not carry that prefix.
const DENIED_FUNCTION: &str = "window-unprefixed-probe";

/// The two handlers the functions run, deployed from one inline source.
///
/// `gated` is still running for as long as the parameter its event names is absent, which is
/// what makes a window task's work observably in flight without this suite timing anything;
/// `marker` writes the parameter its event names, which is what makes an invocation that
/// really happened observable. Both read the name out of the EVENT, which is the `Payload` the
/// window task was registered with ("JSON to provide to your Lambda function as input",
/// `MaintenanceWindowLambdaParameters$Payload`) — so a run that reaches the function at all
/// proves that payload arrived.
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

/// Keep these at or above the sizes the emulator's own boot path gives its workers: the
/// handlers above run on a worker, and assembling the router costs stack.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;
const WORKER_STACK_SIZE: usize = 16 * 1024 * 1024;

/// The five services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts them
/// — with the engine, which is where a window's creation is moved back.
fn build_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region and the caller's access key id.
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

/// The template the functions are deployed from: the execution role they run as, and one
/// function per handler above.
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
                    // What the handlers do: read the parameter that releases them and write
                    // the one that records they ran.
                    "Policies": [{
                        "PolicyName": "window-handler-parameters",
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
            "Denied": function(DENIED_FUNCTION, "marker"),
        },
        "Outputs": {
            "GatedArn": { "Value": { "Fn::GetAtt": ["Gated", "Arn"] } },
            "MarkerArn": { "Value": { "Fn::GetAtt": ["Marker", "Arn"] } },
            "DeniedArn": { "Value": { "Fn::GetAtt": ["Denied", "Arn"] } },
        },
    })
    .to_string()
}

/// Deploy the stack and answer the ARN each function was created under, by output key.
///
/// The wait is on the stack reaching a terminal status — the condition — rather than on a span
/// of time.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
) -> ::std::collections::BTreeMap<String, String> {
    let stack = "ssm-window-lambda-task";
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

/// Create the service role the window's tasks run as — trusted by Systems Manager, carrying
/// the AWS-managed policy for one — and answer its ARN.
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

/// The `Payload` a task is registered with, as the wire carries that blob member: the two
/// parameter names this run's handlers read and write.
fn payload(gate: &str, marker: &str) -> String {
    ::aws_smithy_types::base64::encode(
        json!({ "gate": gate, "marker": marker })
            .to_string()
            .as_bytes(),
    )
}

/// One task to register with a window: the function it names and its priority.
struct TaskSpec<'a> {
    function_arn: &'a str,
    priority: i64,
}

/// What ONE row's window is: its name, the tasks registered with it, the role those tasks run
/// as, and the two parameters the handlers it runs read and write.
struct WindowSpec<'a> {
    name: &'a str,
    tasks: &'a [TaskSpec<'a>],
    role_arn: &'a str,
    gate: &'a str,
    marker: &'a str,
}

/// Create a window on [`SCHEDULE`], register `spec`'s tasks with it as `LAMBDA` tasks running
/// as its role and carrying the payload above, then move the window's creation back so its one
/// occurrence has just passed and its highest-priority group has been dispatched.
///
/// Answers the `WindowId`.
async fn window_running(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    spec: &WindowSpec<'_>,
) -> String {
    let created = ssm(
        router,
        case,
        "CreateMaintenanceWindow",
        &json!({
            "Name": spec.name,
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
    for task in spec.tasks {
        ssm(
            router,
            case,
            "RegisterTaskWithMaintenanceWindow",
            &json!({
                "WindowId": window_id,
                "TaskArn": task.function_arn,
                "TaskType": "LAMBDA",
                "Priority": task.priority,
                "ServiceRoleArn": spec.role_arn,
                "TaskInvocationParameters": {
                    "Lambda": { "Payload": payload(spec.gate, spec.marker) },
                },
            }),
        )
        .await;
    }
    // The schedule is read against the clock, so ageing the window is how a suite asks about
    // an occurrence the clock has reached without waiting for one: one period, plus the span a
    // run waits before dispatching its highest-priority group.
    let aged = PERIOD + RUN_STEP + Duration::from_secs(1);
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

/// The `Status` a reported record carries.
fn status_of(reported: &Value) -> String {
    reported["Status"].as_str().unwrap_or_default().to_string()
}

/// The task execution of `run_id` that ran the task naming `function_arn`, or `None` while the
/// run lists none for it.
async fn task_execution_of(
    router: &MultiServiceRouter,
    case: &str,
    run_id: &str,
    function_arn: &str,
) -> Option<Value> {
    task_executions(router, case, run_id)
        .await
        .into_iter()
        .find(|identity| identity["TaskArn"].as_str() == Some(function_arn))
}

/// Look at `window_id`'s runs again until one satisfies `reached`, or until [`POLL_DEADLINE`]
/// passes.
async fn run_until(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    what: &str,
    reached: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        if let Some(found) = listed.iter().find(|run| reached(run)) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} with nothing but the clock running, got {listed:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Look at the task execution of `run_id` that ran `function_arn` again until it satisfies
/// `reached`, or until [`POLL_DEADLINE`] passes.
async fn task_until(
    router: &MultiServiceRouter,
    case: &str,
    run_id: &str,
    function_arn: &str,
    what: &str,
    reached: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let held = task_execution_of(router, case, run_id, function_arn).await;
        if let Some(found) = held.as_ref().filter(|identity| reached(identity)) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}, got {held:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The id of the one run `window_id` has opened.
async fn opened_run(router: &MultiServiceRouter, case: &str, window_id: &str) -> String {
    let run = run_until(router, case, window_id, "the run to open", |run| {
        !status_of(run).is_empty()
    })
    .await;
    run["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
        .to_string()
}

/// Write the parameter the gated handler is waiting for, which is what lets its invocation
/// finish.
async fn release(router: &MultiServiceRouter, case: &str, gate: &str) {
    ssm(
        router,
        case,
        "PutParameter",
        &json!({ "Name": gate, "Value": "go", "Type": "String", "Overwrite": true }),
    )
    .await;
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

/// RULE: a window's `LAMBDA` task runs the function it names, is reported as running for as
/// long as that function runs, and settles on what the function came to — while the group
/// behind it waits for it; and a task naming a function the role may not invoke is answered
/// that service's own refusal and runs nothing.
#[test]
fn a_window_task_runs_the_function_it_names_for_as_long_as_it_runs() {
    driven("the lambda-task rows", drive_runs());
}

/// RULE: a cancel of a run that is still running its function leaves that task `CANCELLED`,
/// the task queued behind it `CANCELLED` with no work performed for it, and the run
/// `CANCELLED` — and the function finishing afterwards changes none of it.
#[test]
fn a_cancel_stops_a_run_whose_function_is_still_running() {
    driven("the cancelled-run rows", drive_cancel());
}

/// Drive `body` on a MULTI-THREAD runtime with the worker stack the emulator's own boot path
/// gives its workers (`core/router/src/main.rs`), because that is the runtime the emulator
/// serves on: a window's dispatch is performed by a task of its own and the function it
/// invokes runs on a thread of its own, so which thread each runs on is part of what is under
/// test. Assembling the router costs stack, so the suite is driven on an explicitly sized
/// thread.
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

/// The rows about a run nothing cancels.
async fn drive_runs() {
    let (router, engine) = build_router();
    let functions = deployed(&router, "the lambda-task rows").await;
    let gated = functions
        .get("GatedArn")
        .cloned()
        .expect("the stack reports the gated function's ARN");
    let marker_function = functions
        .get("MarkerArn")
        .cloned()
        .expect("the stack reports the marker function's ARN");
    let denied = functions
        .get("DeniedArn")
        .cloned()
        .expect("the stack reports the unprefixed function's ARN");
    let role = window_service_role(&router, "the lambda-task rows", "window-lambda-role").await;

    // (case, the function the priority-1 task names, whether the role may invoke it)
    let rows: [(&str, &str, bool); 2] = [
        (
            "a function the window's role may invoke",
            gated.as_str(),
            true,
        ),
        (
            "a function the window's role may not invoke",
            denied.as_str(),
            false,
        ),
    ];

    for (ordinal, (case, first_function, allowed)) in rows.into_iter().enumerate() {
        let gate = format!("/window-run/gate-{ordinal}");
        let marker = format!("/window-run/marker-{ordinal}");
        let tasks = [
            TaskSpec {
                function_arn: first_function,
                priority: 1,
            },
            TaskSpec {
                function_arn: marker_function.as_str(),
                priority: 2,
            },
        ];
        let window = window_running(
            &router,
            &engine,
            case,
            &WindowSpec {
                name: &format!("lambda-task-window-{ordinal}"),
                tasks: &tasks,
                role_arn: &role,
                gate: &gate,
                marker: &marker,
            },
        )
        .await;
        let run_id = opened_run(&router, case, &window).await;

        if !allowed {
            // The invocation the serving service REFUSED: nothing ran, so the task reports
            // that service's own sentence and no action of its own, and the run is as good as
            // the tasks it dispatched.
            let failed = task_until(
                &router,
                case,
                &run_id,
                first_function,
                "the refused task to fail",
                |identity| status_of(identity) == "FAILED",
            )
            .await;
            let task_execution_id = failed["TaskExecutionId"].as_str().unwrap_or_default();
            let held = invocations(&router, case, &run_id, task_execution_id).await;
            for invocation in &held {
                assert_eq!(
                    status_of(invocation),
                    "FAILED",
                    "case {case:?}: a refused invocation reports the refusal, got {invocation}"
                );
                assert!(
                    invocation["StatusDetails"]
                        .as_str()
                        .is_some_and(|why| !why.is_empty()),
                    "case {case:?}: a refused invocation reports why, got {invocation}"
                );
                assert!(
                    invocation["ExecutionId"].as_str().is_none(),
                    "case {case:?}: nothing ran, so no action is reported, got {invocation}"
                );
            }
            let stopped = run_until(&router, case, &window, "the run to settle", |run| {
                run["WindowExecutionId"].as_str() == Some(run_id.as_str())
                    && status_of(run) == "FAILED"
            })
            .await;
            assert_eq!(
                status_of(&stopped),
                "FAILED",
                "case {case:?}: a run is as good as what it dispatched, got {stopped}"
            );
            continue;
        }

        // The function is still running — it is waiting for a parameter this suite has not
        // written — so the task, its invocation and the run are all reported as running, and
        // the group behind it has not been dispatched at all.
        let running = task_until(
            &router,
            case,
            &run_id,
            first_function,
            "the task to be reported as running while its function runs",
            |identity| status_of(identity) == "IN_PROGRESS",
        )
        .await;
        let task_execution_id = running["TaskExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a task execution reports its id"))
            .to_string();
        let held = invocations(&router, case, &run_id, &task_execution_id).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: expected the one dispatch of the task, got {held:?}"
        );
        assert_eq!(
            status_of(&held[0]),
            "IN_PROGRESS",
            "case {case:?}: the dispatch runs for as long as its function does, got {:?}",
            held[0]
        );
        let open = runs(&router, case, &window).await;
        assert_eq!(
            open.iter().map(status_of).collect::<Vec<String>>(),
            vec!["IN_PROGRESS".to_string()],
            "case {case:?}: a run whose task is still running is still running, got {open:?}"
        );
        let queued = task_execution_of(&router, case, &run_id, marker_function.as_str()).await;
        assert_eq!(
            queued.as_ref().map(status_of),
            Some("PENDING".to_string()),
            "case {case:?}: the group behind a running one is still queued, got {queued:?}"
        );
        assert!(
            !parameter_held(&router, case, &marker).await,
            "case {case:?}: the queued function has not been invoked, so it wrote nothing"
        );

        // Released, the function returns: the dispatch reports the action the serving service
        // performed for it, the group behind it is dispatched and really runs, and the run
        // settles on what its tasks came to.
        release(&router, case, &gate).await;
        let settled = run_until(&router, case, &window, "the run to settle", |run| {
            run["WindowExecutionId"].as_str() == Some(run_id.as_str())
                && status_of(run) == "SUCCESS"
        })
        .await;
        assert!(
            settled["EndTime"].as_f64().is_some(),
            "case {case:?}: a settled run reports when it ended, got {settled}"
        );
        for function_arn in [first_function, marker_function.as_str()] {
            let identity = task_execution_of(&router, case, &run_id, function_arn)
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {function_arn} has a task execution of its own")
                });
            assert_eq!(
                status_of(&identity),
                "SUCCESS",
                "case {case:?}: {function_arn} ran to the end, got {identity}"
            );
            let task_execution_id = identity["TaskExecutionId"].as_str().unwrap_or_default();
            let held = invocations(&router, case, &run_id, task_execution_id).await;
            for invocation in &held {
                assert!(
                    invocation["ExecutionId"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty()),
                    "case {case:?}: a dispatch that really ran reports the action that \
                     handled it, got {invocation}"
                );
            }
        }
        assert!(
            parameter_held(&router, case, &marker).await,
            "case {case:?}: the queued function ran once its own group was dispatched, so it \
             wrote its marker"
        );
    }
}

/// The rows about a cancel that reaches a run while its function is still running.
async fn drive_cancel() {
    let case = "a run whose priority-1 function is still running";
    let (router, engine) = build_router();
    let functions = deployed(&router, case).await;
    let gated = functions
        .get("GatedArn")
        .cloned()
        .expect("the stack reports the gated function's ARN");
    let marker_function = functions
        .get("MarkerArn")
        .cloned()
        .expect("the stack reports the marker function's ARN");
    let role = window_service_role(&router, case, "window-cancel-lambda-role").await;
    let gate = "/window-run/cancelled-gate";
    let marker = "/window-run/cancelled-marker";

    let tasks = [
        TaskSpec {
            function_arn: gated.as_str(),
            priority: 1,
        },
        TaskSpec {
            function_arn: marker_function.as_str(),
            priority: 2,
        },
    ];
    let window = window_running(
        &router,
        &engine,
        case,
        &WindowSpec {
            name: "lambda-cancel-window",
            tasks: &tasks,
            role_arn: &role,
            gate,
            marker,
        },
    )
    .await;
    let run_id = opened_run(&router, case, &window).await;
    let running = task_until(
        &router,
        case,
        &run_id,
        gated.as_str(),
        "the task to be reported as running while its function runs",
        |identity| status_of(identity) == "IN_PROGRESS",
    )
    .await;
    let task_execution_id = running["TaskExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a task execution reports its id"))
        .to_string();

    // The cancel reaches the run while that function is still running.
    let cancelled = ssm(
        &router,
        case,
        "CancelMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        cancelled["WindowExecutionId"].as_str(),
        Some(run_id.as_str()),
        "case {case:?}: the cancel reports the run it stopped, got {cancelled}"
    );

    let stopped = run_until(&router, case, &window, "the cancelled run to stop", |run| {
        run["WindowExecutionId"].as_str() == Some(run_id.as_str())
            && status_of(run) == "CANCELLED"
    })
    .await;
    assert!(
        stopped["EndTime"].as_f64().is_some(),
        "case {case:?}: a stopped run reports when it stopped, got {stopped}"
    );
    let in_flight = task_execution_of(&router, case, &run_id, gated.as_str())
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the running task is still listed"));
    assert_eq!(
        status_of(&in_flight),
        "CANCELLED",
        "case {case:?}: the task the cancel caught running reports CANCELLED, got {in_flight}"
    );
    for invocation in &invocations(&router, case, &run_id, &task_execution_id).await {
        assert_eq!(
            status_of(invocation),
            "CANCELLED",
            "case {case:?}: the dispatch the cancel caught running reports CANCELLED, got \
             {invocation}"
        );
    }
    let queued = task_execution_of(&router, case, &run_id, marker_function.as_str())
        .await
        .unwrap_or_else(|| {
            panic!("case {case:?}: the run lists the task it withheld, with its own status")
        });
    assert_eq!(
        status_of(&queued),
        "CANCELLED",
        "case {case:?}: a task the run never started reports CANCELLED, got {queued}"
    );
    let queued_id = queued["TaskExecutionId"].as_str().unwrap_or_default();
    let withheld = invocations(&router, case, &run_id, queued_id).await;
    assert!(
        !withheld.is_empty(),
        "case {case:?}: the withheld task lists the dispatch it would have made, got \
         {withheld:?}"
    );
    for invocation in &withheld {
        assert!(
            invocation["ExecutionId"].as_str().is_none(),
            "case {case:?}: nothing was performed for a withheld dispatch, got {invocation}"
        );
        assert_eq!(
            status_of(invocation),
            "CANCELLED",
            "case {case:?}: a withheld dispatch reports CANCELLED, got {invocation}"
        );
    }
    assert!(
        !parameter_held(&router, case, marker).await,
        "case {case:?}: the queued function was never invoked, so it wrote nothing"
    );

    // "Tasks already in progress will continue to completion": the function the cancel caught
    // running is released here, and what it came to changes nothing about the run the cancel
    // stopped. What is asserted is an ABSENCE of change, so the three records are read AGAIN
    // over a quiet window rather than once.
    release(&router, case, gate).await;
    let looks = QUIET_WINDOW.as_millis() / POLL_PAUSE.as_millis();
    for _ in 0..looks {
        let read = ssm(
            &router,
            case,
            "GetMaintenanceWindowExecution",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        assert_eq!(
            status_of(&read),
            "CANCELLED",
            "case {case:?}: a cancelled run stays cancelled, got {read}"
        );
        let held = task_execution_of(&router, case, &run_id, gated.as_str())
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the stopped task is still listed"));
        assert_eq!(
            status_of(&held),
            "CANCELLED",
            "case {case:?}: a cancelled task stays cancelled, got {held}"
        );
        assert!(
            !parameter_held(&router, case, marker).await,
            "case {case:?}: a cancelled run performs nothing for the task it withheld"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}
