// SPDX-License-Identifier: CC0-1.0

//! A maintenance window on a RECURRING `cron(...)` schedule running a `LAMBDA` task, and the
//! three linked records that run writes.
//!
//! RULE: at each occurrence a window's schedule names that the clock has reached — a recurring
//! `cron(...)` expression names one per interval it states — Systems Manager opens one
//! `WindowExecution` of that window and dispatches every task registered with it, including a
//! task registered with NO target at all, which "targets are optional for other maintenance
//! window task types (Automation, Lambda, and Step Functions)"
//! (`RegisterTaskWithMaintenanceWindowRequest$Targets`) admits. The run records one task
//! execution per task it dispatched and one invocation per target that dispatch reached, and
//! the three levels LINK BY ID: `GetMaintenanceWindowExecution` names its task executions in
//! `TaskIds`, `GetMaintenanceWindowExecutionTask` reports the run's id beside the task
//! execution's own with the registered task's `Type` and `TaskArn`, and every invocation —
//! listed by `DescribeMaintenanceWindowExecutionTaskInvocations` and read by
//! `GetMaintenanceWindowExecutionTaskInvocation` — reports that same pair of ids beside its
//! own `InvocationId` and the registered type as its `TaskType`. A `LAMBDA` dispatch really
//! invokes the function its `TaskArn` names, so a run that reached one is observable as that
//! function's own effect.
//!
//! Five services have to agree, so this is the suite that can pin it: Systems Manager runs the
//! window, Lambda holds the function and runs it, IAM holds the service role and the managed
//! policy that decides which functions it may invoke, STS mints the session the invocation is
//! signed with, and CloudFormation builds the deployment package from the inline source below
//! (`core/router/Cargo.toml` is a pinned path, so this test crate can take no archive writer of
//! its own).
//!
//! WHAT MAKES THE SCHEDULE OBSERVABLE WITHOUT TIMING: the window's `CreatedDate` is moved BACK
//! through the engine, so an occurrence its own schedule names has already passed — the
//! schedule is read against the clock, so ageing the window is how a suite asks about an
//! occurrence the clock has reached rather than waiting for the next cron minute to come round.
//! Every read that waits looks AGAIN until the condition holds or a generous deadline passes,
//! and nothing here sleeps for a transition or asserts on elapsed time.
//!
//! The suite is a TABLE: the rows differ along the interval the cron expression states, which of
//! its fields carries the "no specific value" wildcard, how long the window has been scheduled
//! for, how long it is open for, and whether the task names a registered target or none at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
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

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which decides
/// which functions a dispatched task may invoke: it allows `lambda:InvokeFunction` on
/// `arn:aws:lambda:*:*:function:SSM*` and on nothing else.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// The trust policy a maintenance window's service role carries: the service that runs the task
/// is the principal that assumes it.
const SSM_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ssm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The runtime the function below runs on, and how long Lambda allows it to run.
const RUNTIME: &str = "python3.12";
const FUNCTION_TIMEOUT: u64 = 120;

/// The function every row's task names: the managed policy above allows a window's service role
/// to invoke a function whose name starts with `SSM`, so this is a function such a role may run.
const MARKER_FUNCTION: &str = "SSM-cron-window-marker";

/// The handler the function runs, deployed from this inline source.
///
/// It writes the parameter its EVENT names, and the event is the `Payload` the window task was
/// registered with ("JSON to provide to your Lambda function as input",
/// `MaintenanceWindowLambdaParameters$Payload`) — so a parameter that exists is a dispatch that
/// really reached the function with that payload, and not a status this emulator wrote for work
/// nothing ran.
const HANDLER: &str = r#"
import boto3

CLIENT = boto3.client("ssm")


def marker(event, context):
    name = event["marker"]
    CLIENT.put_parameter(Name=name, Value="ran", Type="String", Overwrite=True)
    return {"wrote": name}
"#;

/// Keep these at or above the sizes the emulator's own boot path gives its workers: the handler
/// above runs on a worker, and assembling the router costs stack.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;
const WORKER_STACK_SIZE: usize = 16 * 1024 * 1024;

/// How long a read that waits for a run to get somewhere keeps looking. Generous: the condition
/// is what this suite waits for, never a span of time.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(100);

/// The `MaintenanceWindowExecutionStatus` values a record this surface reports has to be one of.
const EXECUTION_STATUSES: [&str; 8] = [
    "PENDING",
    "IN_PROGRESS",
    "SUCCESS",
    "FAILED",
    "TIMED_OUT",
    "CANCELLING",
    "CANCELLED",
    "SKIPPED_OVERLAPPING",
];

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

/// One Systems Manager call, as its status and the document it answered.
async fn ssm_call(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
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
    (status, parsed)
}

/// One Systems Manager call, which must succeed.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = ssm_call(router, operation, body).await;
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

/// The template the function is deployed from: the execution role it runs as, and the function
/// itself.
fn template() -> String {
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
                    // What the handler does: write the parameter that records it ran.
                    "Policies": [{
                        "PolicyName": "cron-window-handler-parameters",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": ["ssm:PutParameter"],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Marker": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": MARKER_FUNCTION,
                    "Runtime": RUNTIME,
                    "Handler": "index.marker",
                    "Role": { "Fn::GetAtt": ["HandlerRole", "Arn"] },
                    "Timeout": FUNCTION_TIMEOUT,
                    "Code": { "ZipFile": HANDLER },
                },
            },
        },
        "Outputs": {
            "MarkerArn": { "Value": { "Fn::GetAtt": ["Marker", "Arn"] } },
        },
    })
    .to_string()
}

/// Deploy the stack and answer the ARN the function was created under.
///
/// The wait is on the stack reaching a terminal status — the condition — rather than on a span
/// of time.
async fn deployed_function(router: &MultiServiceRouter, case: &str) -> String {
    let stack = "ssm-cron-window-lambda";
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
    let outputs = loop {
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
            break outputs_of(&body);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack to settle, last saw {reached}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    };
    outputs
        .get("MarkerArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack reports the function's ARN"))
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

/// The `Payload` a task is registered with, as the wire carries that blob member: the parameter
/// name this row's handler writes.
fn payload(marker: &str) -> String {
    ::aws_smithy_types::base64::encode(json!({ "marker": marker }).to_string().as_bytes())
}

/// Move `window_id`'s `CreatedDate` back by `aged`, so occurrences its stored schedule names have
/// already passed.
fn age_window(engine: &Arc<engine::InMemoryEngine>, case: &str, window_id: &str, aged: Duration) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(aged)
        .unwrap_or(window.created_date);
}

/// The runs `window_id` holds, as the listing reports them — in the order they started.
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

/// The `Status` a reported record carries.
fn status_of(reported: &Value) -> String {
    reported["Status"].as_str().unwrap_or_default().to_string()
}

/// The `StartTime` a reported run carries, as the epoch seconds the wire states it in.
fn start_time_of(reported: &Value) -> f64 {
    reported["StartTime"].as_f64().unwrap_or_default()
}

/// Whether `status` is one a record stays at: `PENDING` and `IN_PROGRESS` are still going and
/// `CANCELLING` is still stopping.
fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "SUCCESS" | "FAILED" | "TIMED_OUT" | "CANCELLED" | "SKIPPED_OVERLAPPING"
    )
}

/// Look at `window_id`'s runs again until the OLDEST one has settled, and answer it.
///
/// The oldest is the one every occurrence of a row has had time to settle: a schedule naming an
/// occurrence a minute keeps opening runs, so a newer one may still be going.
async fn settled_run(router: &MultiServiceRouter, case: &str, window_id: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        for reported in &listed {
            let status = status_of(reported);
            assert!(
                EXECUTION_STATUSES.contains(&status.as_str()),
                "case {case:?}: {status:?} is no modelled execution status, got {reported}"
            );
        }
        // The oldest by the instant it STARTED rather than by its place in the listing: what a
        // row asserts about is the run whose occurrence has had time to settle, which is the
        // earliest one however the listing happens to order them.
        let oldest = listed
            .iter()
            .min_by(|left, right| start_time_of(left).total_cmp(&start_time_of(right)))
            .cloned();
        if let Some(oldest) = oldest.filter(|run| is_terminal(&status_of(run))) {
            return oldest;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the schedule to open a run that settles, with nothing but \
             the clock running, got {listed:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Whether the parameter `name` is held, which is how a function that really ran is observed.
async fn parameter_held(router: &MultiServiceRouter, case: &str, name: &str) -> bool {
    let (status, body) = ssm_call(router, "GetParameter", &json!({ "Name": name })).await;
    assert!(
        status == 200 || status == 400,
        "case {case:?}: a read of {name} is served or reports a miss, got {status} {body}"
    );
    status == 200
}

/// One row of the table below.
struct Row {
    /// What a failing assertion calls this row.
    case: &'static str,
    /// The recurring `cron(...)` expression the window is scheduled on.
    schedule: &'static str,
    /// How long the window has been scheduled for, so an occurrence of that expression has
    /// passed.
    aged: Duration,
    /// "The duration of the maintenance window in hours".
    duration: i64,
    /// "The number of hours before the end of the maintenance window that Amazon Web Services
    /// Systems Manager stops scheduling new tasks for execution".
    cutoff: i64,
    /// Whether the task names a REGISTERED target of the window, rather than no target at all.
    names_target: bool,
}

/// RULE: a window on a recurring cron schedule whose occurrence the clock has reached opens a
/// run that dispatches its `LAMBDA` task — one registered with no target included — really
/// invoking the function the task names, and the run, its task execution and that task's
/// invocation link by id and report `LAMBDA` as the type everywhere the surface states one.
#[test]
fn a_cron_window_lambda_task_records_a_linked_execution_chain() {
    driven("the cron-window lambda rows", drive_rows());
}

/// Drive `body` on a MULTI-THREAD runtime with the worker stack the emulator's own boot path
/// gives its workers (`core/router/src/main.rs`), because that is the runtime the emulator serves
/// on: a window's dispatch is performed by a task of its own and the function it invokes runs on
/// a thread of its own. Assembling the router costs stack, so the suite is driven on an
/// explicitly sized thread.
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

/// The rows: one window each, differing along the cron expression's form and interval, how long
/// the window has been scheduled for, how long it is open for, and what its task targets.
async fn drive_rows() {
    let setup = "the cron-window lambda rows";
    let (router, engine) = build_router();
    let function_arn = deployed_function(&router, setup).await;
    let role_arn = window_service_role(&router, setup, "cron-window-lambda-role").await;

    let rows = [
        Row {
            case: "a cron naming every minute, one targetless task",
            schedule: "cron(0/1 * * * ? *)",
            aged: Duration::from_secs(70),
            duration: 1,
            cutoff: 0,
            names_target: false,
        },
        Row {
            case: "a cron naming every five minutes, one targetless task",
            schedule: "cron(0/5 * * * ? *)",
            aged: Duration::from_secs(5 * 60 + 70),
            duration: 2,
            cutoff: 1,
            names_target: false,
        },
        Row {
            // The "no specific value" wildcard in the day-of-MONTH field rather than the
            // day-of-week one, which is the other field it stands in.
            case: "a cron naming every quarter hour, a task naming a registered target",
            schedule: "cron(0/15 * ? * * *)",
            aged: Duration::from_secs(15 * 60 + 70),
            duration: 24,
            cutoff: 23,
            names_target: true,
        },
    ];

    for (ordinal, row) in rows.iter().enumerate() {
        let case = row.case;
        let marker = format!("/cron-window/marker-{ordinal}");
        let created = ssm(
            &router,
            case,
            "CreateMaintenanceWindow",
            &json!({
                "Name": format!("cron-window-lambda-{ordinal}"),
                "Schedule": row.schedule,
                "Duration": row.duration,
                "Cutoff": row.cutoff,
                "AllowUnassociatedTargets": true,
            }),
        )
        .await;
        let window_id = created["WindowId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
            .to_string();

        // What the task targets: a registered target of the window named by id, or nothing at
        // all — "for maintenance window tasks without a target specified, you can't supply a
        // value for this option" is why the bounds go with the targets rather than on their own.
        let mut register = json!({
            "WindowId": window_id,
            "TaskArn": function_arn,
            "TaskType": "LAMBDA",
            "Priority": 1,
            "ServiceRoleArn": role_arn,
            "TaskInvocationParameters": { "Lambda": { "Payload": payload(&marker) } },
        });
        let mut target_id: Option<String> = None;
        if row.names_target {
            let registered = ssm(
                &router,
                case,
                "RegisterTargetWithMaintenanceWindow",
                &json!({
                    "WindowId": window_id,
                    "ResourceType": "INSTANCE",
                    "Targets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
                    "OwnerInformation": "cron-window-chain",
                }),
            )
            .await;
            let id = registered["WindowTargetId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the register reports a WindowTargetId, got {registered}")
                })
                .to_string();
            register["Targets"] = json!([{ "Key": "WindowTargetIds", "Values": [id.clone()] }]);
            register["MaxConcurrency"] = json!("1");
            register["MaxErrors"] = json!("1");
            target_id = Some(id);
        }
        ssm(
            &router,
            case,
            "RegisterTaskWithMaintenanceWindow",
            &register,
        )
        .await;

        // The schedule is read against the clock, so ageing the window is how this row asks about
        // an occurrence the clock has reached.
        age_window(&engine, case, &window_id, row.aged);

        let run = settled_run(&router, case, &window_id).await;
        assert_eq!(
            run["WindowId"].as_str(),
            Some(window_id.as_str()),
            "case {case:?}: a run names the window it is a run of, got {run}"
        );
        assert_eq!(
            status_of(&run),
            "SUCCESS",
            "case {case:?}: every dispatch of this run was admitted, got {run}"
        );
        assert!(
            run["StartTime"].as_f64().is_some() && run["EndTime"].as_f64().is_some(),
            "case {case:?}: a settled run reports when it started and ended, got {run}"
        );
        let run_id = run["WindowExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
            .to_string();

        // The run names the ONE task execution it dispatched, for the one task registered.
        let read_run = ssm(
            &router,
            case,
            "GetMaintenanceWindowExecution",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        assert_eq!(
            read_run["WindowExecutionId"].as_str(),
            Some(run_id.as_str()),
            "case {case:?}: a read reports the id it was asked for, got {read_run}"
        );
        assert_eq!(
            status_of(&read_run),
            status_of(&run),
            "case {case:?}: a read and a listing report one run, got {read_run}"
        );
        let task_ids: Vec<String> = read_run["TaskIds"]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            task_ids.len(),
            1,
            "case {case:?}: expected the one task execution of the one registered task, got \
             {read_run}"
        );
        let task_execution_id = task_ids[0].clone();

        // The task execution the run named: the run's id beside its own, and the registered
        // task's type and ARN.
        let read_task = ssm(
            &router,
            case,
            "GetMaintenanceWindowExecutionTask",
            &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
        )
        .await;
        assert_eq!(
            read_task["WindowExecutionId"].as_str(),
            Some(run_id.as_str()),
            "case {case:?}: a task execution names its run, got {read_task}"
        );
        assert_eq!(
            read_task["TaskExecutionId"].as_str(),
            Some(task_execution_id.as_str()),
            "case {case:?}: a task execution reports the id it was asked for, got {read_task}"
        );
        assert_eq!(
            read_task["Type"].as_str(),
            Some("LAMBDA"),
            "case {case:?}: a task execution reports the type registered, got {read_task}"
        );
        assert_eq!(
            read_task["TaskArn"].as_str(),
            Some(function_arn.as_str()),
            "case {case:?}: a task execution names the task that ran, got {read_task}"
        );
        assert_eq!(
            read_task["ServiceRole"].as_str(),
            Some(role_arn.as_str()),
            "case {case:?}: a task execution reports the role it ran as, got {read_task}"
        );
        assert_eq!(
            status_of(&read_task),
            "SUCCESS",
            "case {case:?}: the dispatched task ran to the end, got {read_task}"
        );

        // The invocations that task execution ran: one dispatch, whichever target it reached.
        let listed = ssm(
            &router,
            case,
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
        )
        .await;
        let identities = listed["WindowExecutionTaskInvocationIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            identities.len(),
            1,
            "case {case:?}: expected the one dispatch of the task, got {listed}"
        );
        let identity = identities[0].clone();
        assert_eq!(
            identity["WindowExecutionId"].as_str(),
            Some(run_id.as_str()),
            "case {case:?}: an invocation names its run, got {identity}"
        );
        assert_eq!(
            identity["TaskExecutionId"].as_str(),
            Some(task_execution_id.as_str()),
            "case {case:?}: an invocation names the task execution that ran it, got {identity}"
        );
        assert_eq!(
            identity["TaskType"].as_str(),
            Some("LAMBDA"),
            "case {case:?}: an invocation reports the task's type, got {identity}"
        );
        assert_eq!(
            identity["WindowTargetId"].as_str().map(str::to_string),
            target_id,
            "case {case:?}: an invocation names the registered target it ran against, and none \
             where the task named none, got {identity}"
        );
        let invocation_id = identity["InvocationId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: an invocation reports its id, got {identity}"))
            .to_string();

        // And the single read of that invocation: the same three ids, and the same type.
        let read_invocation = ssm(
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
            read_invocation["WindowExecutionId"].as_str(),
            Some(run_id.as_str()),
            "case {case:?}: a read of an invocation names its run, got {read_invocation}"
        );
        assert_eq!(
            read_invocation["TaskExecutionId"].as_str(),
            Some(task_execution_id.as_str()),
            "case {case:?}: a read of an invocation names its task execution, got \
             {read_invocation}"
        );
        assert_eq!(
            read_invocation["InvocationId"].as_str(),
            Some(invocation_id.as_str()),
            "case {case:?}: a read of an invocation reports the id it was asked for, got \
             {read_invocation}"
        );
        assert_eq!(
            read_invocation["TaskType"].as_str(),
            Some("LAMBDA"),
            "case {case:?}: a read of an invocation reports the task's type, got {read_invocation}"
        );
        assert_eq!(
            status_of(&read_invocation),
            status_of(&identity),
            "case {case:?}: a read and a listing report one invocation, got {read_invocation}"
        );
        assert!(
            read_invocation["ExecutionId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {case:?}: a dispatch that really ran reports the action that handled it, got \
             {read_invocation}"
        );

        // The function itself: it wrote the parameter its payload named, so the dispatch really
        // reached it rather than being reported as having run.
        assert!(
            parameter_held(&router, case, &marker).await,
            "case {case:?}: the dispatched function ran, so it wrote {marker}"
        );
    }
}
