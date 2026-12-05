// SPDX-License-Identifier: CC0-1.0

//! A maintenance window's `STEP_FUNCTIONS` task really starting its state machine.
//!
//! RULE: when a maintenance window's schedule opens a run, a `STEP_FUNCTIONS` task registered
//! with it starts the state machine its `TaskArn` names — "for STEP_FUNCTIONS tasks, the value
//! is the state machine ARN" (`MaintenanceWindowTask$TaskArn`) — through Step Functions
//! itself, as a session of the role the task runs as
//! (`MaintenanceWindowTask$ServiceRoleArn`), carrying "the inputs for the STEP_FUNCTIONS
//! task" (`MaintenanceWindowStepFunctionsParameters$Input`); the invocation then reports that
//! execution's ARN as "the ID of the action performed in the service that actually handled the
//! task invocation" (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`). Because
//! the start is a real signed call, the service that SERVES it decides it: a role whose
//! policies allow `states:StartExecution` on the state machine starts it, and a role whose
//! policies do not is answered that service's own refusal, which fails the invocation and
//! starts nothing.
//!
//! That is the workflow a client runs when it has a window patch or remediation workflow
//! orchestrated by Step Functions: it registers the task, waits for the window, and then
//! watches the state machine. It only works if three things agree at once — Systems Manager
//! dispatches the task, the role it dispatches as is one Step Functions resolves to the
//! account's own record, and the decision Step Functions takes on the start is the one the
//! policies in force state.
//!
//! Four services have to agree, so this is the suite that can pin it: Systems Manager runs the
//! window, Step Functions holds the state machine and takes the decision, IAM holds the role
//! and its policy document, and STS mints the session the start is signed with. Each crate's
//! own tests can assert only its own half.
//!
//! The rows span what the rule generalises over: the state machine's NAME (the `ssm-` prefix
//! the AWS-managed maintenance-window policy is written around, that prefix capitalised, and a
//! name carrying neither), WHICH document grants the role the start (the AWS-managed policy
//! attached to it, that policy's own statements held on the role INLINE, an inline policy
//! allowing the action on every resource, an inline policy allowing it on ANOTHER state machine
//! only), and whether the task states an `Input` at all.
//!
//! A SECOND rule is pinned here, for the same reason: the registered `Input` is a TEMPLATE, so
//! each maintenance-window pseudo parameter it states arrives at the state machine as the live
//! id of the dispatch being made, while the registration keeps the template. Only both services
//! together can show it — Systems Manager resolves the ids, Step Functions holds the execution
//! whose input is what was delivered.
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

use crate::query_wire::{element, form_encode};

/// The account every generated emulator presents.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every request here signs for. Deliberately not the emulator's default, so an
/// ARN carrying it proves it came from the request's credential scope.
const REGION: &str = "us-west-2";

/// The long-term key every emulator publishes, which is the account's own ambient identity:
/// IAM holds no policy for it, so it is the administrative caller the setup is written as.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The `X-Amz-Target` prefix of Systems Manager's awsJson1_1 wire.
const SSM_TARGET_PREFIX: &str = "AmazonSSM";

/// The `X-Amz-Target` prefix of Step Functions' awsJson1_0 wire.
const SFN_TARGET_PREFIX: &str = "AWSStepFunctions";

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which is what
/// the documentation tells an operator to attach to it.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// The STATEMENTS of that same AWS-managed policy, as AWS publishes its default version (the
/// IAM crate's published managed-policy catalogue, entry `AmazonSSMMaintenanceWindowRole`) —
/// the document an operator puts ON the role when the window's grants are held inline instead
/// of the policy being attached.
const MANAGED_WINDOW_STATEMENTS: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["resource-groups:ListGroupResources","ssm:CancelCommand","ssm:GetAutomationExecution","ssm:GetCommandInvocation","ssm:ListCommandInvocations","ssm:ListCommands","ssm:SendCommand","ssm:StartAutomationExecution","states:DescribeExecution","states:StartExecution","tag:GetResources"],"Resource":"*"},{"Effect":"Allow","Action":["lambda:InvokeFunction"],"Resource":"arn:aws:lambda:*:*:function:SSM*"}]}"#;

/// A definition that succeeds immediately, so the state machine a row starts is one Step
/// Functions can really run.
const DEFINITION: &str =
    r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","Result":{"ran":true},"End":true}}}"#;

/// What the one state of [`DEFINITION`] answers, which is what an execution of it that really
/// ran reports as its output.
const DEFINITION_RESULT: &str = r#"{"ran":true}"#;

/// The `MaintenanceWindowExecutionStatus` values a run that has not settled holds, which is
/// what a read waiting for a run's outcome looks past.
const NON_TERMINAL: [&str; 2] = ["PENDING", "IN_PROGRESS"];

/// How long a read that waits for the window to have run keeps looking. Generous: the
/// condition is what the suite waits for, never a span of time.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How far back a row's window is moved, which is just past the one occurrence its schedule
/// names in that span — so exactly one run of it is owed however often it is materialised.
const AGED: Duration = Duration::from_secs(3_700);

/// The schedule every row's window carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`AGED`] makes exactly one occurrence
/// due.
const SCHEDULE: &str = "rate(1 hour)";

/// The four services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts
/// them — with the engine, which is where a row moves its window's creation back.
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
        service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(Arc::clone(&engine)),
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
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
    )
}

/// One awsJson call, returning `(status, body)`. The error shape travels in `__type`; the
/// header the framework also sets is folded in so one accessor reads either.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// One Systems Manager call, which must succeed.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = json_call(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        SSM_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} {answered}"
    );
    answered
}

/// One Step Functions call, which must succeed.
async fn sfn(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = json_call(
        router,
        "states",
        "application/x-amz-json-1.0",
        SFN_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} {answered}"
    );
    answered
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

/// What a row's service role carries as its one grant.
enum Grant {
    /// The AWS-managed policy for a maintenance window's service role, attached to it.
    ManagedWindowPolicy,
    /// The STATEMENTS of that same policy, held on the role as an INLINE policy — the same
    /// grants reaching the role by the other of the two documents that carry one.
    ManagedWindowStatementsInline,
    /// An inline policy allowing `states:StartExecution` on this resource.
    InlineStartOn(String),
}

/// Create the role a row's task runs as, with the grant the row states, and answer its ARN.
async fn service_role(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    grant: &Grant,
) -> String {
    // The trust policy a maintenance window's service role carries: the service that runs the
    // task is the principal that assumes it.
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "ssm.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    let arn = element(&created, "Arn");
    match grant {
        Grant::ManagedWindowPolicy => {
            iam(
                router,
                case,
                "AttachRolePolicy",
                &[
                    ("RoleName", role_name.to_string()),
                    ("PolicyArn", MANAGED_WINDOW_POLICY.to_string()),
                ],
            )
            .await;
        }
        Grant::ManagedWindowStatementsInline => {
            iam(
                router,
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", role_name.to_string()),
                    ("PolicyName", "maintenance-window-role".to_string()),
                    ("PolicyDocument", MANAGED_WINDOW_STATEMENTS.to_string()),
                ],
            )
            .await;
        }
        Grant::InlineStartOn(resource) => {
            let document = json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Action": "states:StartExecution",
                    "Resource": resource,
                }],
            })
            .to_string();
            iam(
                router,
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", role_name.to_string()),
                    ("PolicyName", "start-executions".to_string()),
                    ("PolicyDocument", document),
                ],
            )
            .await;
        }
    }
    arn
}

/// Create the state machine a row's task names, and answer its ARN.
async fn state_machine(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let role = service_role_for_machine(router, case, name).await;
    let created = sfn(
        router,
        case,
        "CreateStateMachine",
        &json!({ "name": name, "definition": DEFINITION, "roleArn": role }),
    )
    .await;
    created["stateMachineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a stateMachineArn"))
        .to_string()
}

/// The execution role the state machine itself runs as — a role of this account, separate from
/// the role the WINDOW TASK starts it as.
async fn service_role_for_machine(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "states.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", format!("{name}-execution")),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    element(&created, "Arn")
}

/// Create a window on [`SCHEDULE`] and register `task_arn` with it as a `STEP_FUNCTIONS` task
/// running as `role_arn`, then move the window's creation back so an occurrence has passed.
///
/// Answers the `WindowId`.
async fn window_running(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    task_arn: &str,
    role_arn: &str,
    input: Option<&str>,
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
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId"))
        .to_string();
    let mut register = json!({
        "WindowId": window_id,
        "TaskArn": task_arn,
        "TaskType": "STEP_FUNCTIONS",
        "ServiceRoleArn": role_arn,
    });
    if let Some(input) = input {
        register["TaskInvocationParameters"] = json!({ "StepFunctions": { "Input": input } });
    }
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

/// The invocations of every run `window_id` has opened, as the window's own reads report them.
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
///
/// The case waits for the INVOCATION rather than for a span: one the window has not dispatched
/// yet is looked for again, and one that never settles fails the case at the deadline rather
/// than hanging it.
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
        // Hand the runtime back, so anything the emulator is doing beside this task makes
        // progress between attempts rather than only when this one happens to block.
        ::tokio::task::yield_now().await;
    }
}

/// The executions Step Functions holds for `state_machine_arn`.
async fn executions(router: &MultiServiceRouter, case: &str, state_machine_arn: &str) -> Vec<Value> {
    let listed = sfn(
        router,
        case,
        "ListExecutions",
        &json!({ "stateMachineArn": state_machine_arn }),
    )
    .await;
    listed["executions"].as_array().cloned().unwrap_or_default()
}

/// RULE: a due window's `STEP_FUNCTIONS` task starts the state machine it names, as the role
/// it runs as, and the invocation reports the execution that service minted.
#[tokio::test]
async fn a_window_task_starts_the_state_machine_its_role_may_start() {
    // (case, the state machine's name, the grant its service role carries, the task's Input)
    let rows: [(&str, &str, Grant, Option<&str>); 3] = [
        (
            "an ssm-prefixed machine under the AWS-managed window policy",
            "ssm-window-workflow",
            Grant::ManagedWindowPolicy,
            Some(r#"{"wave":1}"#),
        ),
        (
            "the same prefix capitalised, under the same managed policy",
            "SSM-Window-Workflow",
            Grant::ManagedWindowPolicy,
            None,
        ),
        (
            "a machine carrying neither prefix, under an inline grant of every resource",
            "patch-workflow",
            Grant::InlineStartOn("*".to_string()),
            Some(r#"{"wave":2,"nested":{"ok":true}}"#),
        ),
    ];

    for (case, machine_name, grant, input) in rows {
        let (router, engine) = build_router();
        let machine_arn = state_machine(&router, case, machine_name).await;
        let role_arn = service_role(&router, case, &format!("{machine_name}-window"), &grant).await;
        let window_id = window_running(
            &router,
            &engine,
            case,
            machine_name,
            &machine_arn,
            &role_arn,
            input,
        )
        .await;

        let invocation = settled_invocation(
            &router,
            case,
            &window_id,
            "the invocation to report the execution it started",
            |invocation| invocation["ExecutionId"].as_str().is_some(),
        )
        .await;
        assert_eq!(
            invocation["TaskType"].as_str(),
            Some("STEP_FUNCTIONS"),
            "case {case:?}: expected the task type the register stated, got {invocation}"
        );

        // The id the invocation reports is one STEP FUNCTIONS holds an execution under: the
        // start was a real call to that service, not a value this one made up.
        let listed = executions(&router, case, &machine_arn).await;
        let arns: Vec<&str> = listed
            .iter()
            .filter_map(|execution| execution["executionArn"].as_str())
            .collect();
        assert_eq!(
            arns,
            vec![invocation["ExecutionId"].as_str().unwrap_or_default()],
            "case {case:?}: expected the one execution the dispatch started, got {listed:?}"
        );
        assert_eq!(
            listed[0]["stateMachineArn"].as_str(),
            Some(machine_arn.as_str()),
            "case {case:?}: expected the execution to belong to the machine the task named, \
             got {listed:?}"
        );

        // ...and it was started with the input the task states, read back through Step
        // Functions' own describe. A task stating none starts the execution carrying the
        // empty document that service supplies.
        let described = sfn(
            &router,
            case,
            "DescribeExecution",
            &json!({ "executionArn": arns[0] }),
        )
        .await;
        let started_with: Value = described["input"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let expected: Value = input
            .map(|text| serde_json::from_str(text).expect("the row's input is JSON"))
            .unwrap_or_else(|| json!({}));
        assert_eq!(
            started_with, expected,
            "case {case:?}: expected the execution to carry the task's own input, got \
             {described}"
        );
    }
}

/// RULE: the start is decided by the service that serves it, so a task whose role may not
/// start the state machine starts NOTHING and the invocation reports that refusal.
#[tokio::test]
async fn a_role_that_may_not_start_the_machine_starts_nothing() {
    let case = "a role allowed to start another machine only";
    let (router, engine) = build_router();
    let machine_arn = state_machine(&router, case, "ssm-refused-workflow").await;
    let elsewhere = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:ssm-other-workflow");
    let role_arn = service_role(
        &router,
        case,
        "ssm-refused-workflow-window",
        &Grant::InlineStartOn(elsewhere),
    )
    .await;
    let window_id = window_running(
        &router,
        &engine,
        case,
        "ssm-refused-workflow",
        &machine_arn,
        &role_arn,
        None,
    )
    .await;

    let invocation = settled_invocation(
        &router,
        case,
        &window_id,
        "the invocation to report the refusal of the start",
        |invocation| invocation["Status"].as_str() == Some("FAILED"),
    )
    .await;
    assert!(
        invocation["ExecutionId"].as_str().is_none(),
        "case {case:?}: expected no execution id for a start nothing served, got {invocation}"
    );
    let details = invocation["StatusDetails"].as_str().unwrap_or_default();
    assert!(
        details.contains("AccessDeniedException"),
        "case {case:?}: expected the serving service's own refusal, got {invocation}"
    );

    // And Step Functions holds no execution of that machine at all.
    let listed = executions(&router, case, &machine_arn).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: expected a refused start to start nothing, got {listed:?}"
    );
}

/// The `WindowTaskId` the one task registered with `window_id` was minted under.
async fn window_task_id(router: &MultiServiceRouter, case: &str, window_id: &str) -> String {
    let listed = ssm(
        router,
        case,
        "DescribeMaintenanceWindowTasks",
        &json!({ "WindowId": window_id }),
    )
    .await;
    listed["Tasks"][0]["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the window must hold its one task, got {listed}"))
        .to_string()
}

/// The `TaskInvocationParameters` a read of that task reports.
async fn registered_input(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    task_id: &str,
) -> Value {
    let read = ssm(
        router,
        case,
        "GetMaintenanceWindowTask",
        &json!({ "WindowId": window_id, "WindowTaskId": task_id }),
    )
    .await;
    read["TaskInvocationParameters"]["StepFunctions"]["Input"].clone()
}

/// RULE: "the inputs for the STEP_FUNCTIONS task"
/// (`MaintenanceWindowStepFunctionsParameters$Input`) are a TEMPLATE: each maintenance-window
/// pseudo parameter the registered input states is replaced, in the input the dispatch delivers,
/// by the live id of the dispatch being made — the window, the registered task, the run, the
/// task execution and the invocation — so the execution the state machine really runs sees ids
/// a caller can read the window invocation back through. Anything the dispatch holds no id for
/// is handed on as written, and the registration itself still reports the template.
///
/// Only this suite can pin it: Systems Manager resolves the ids and Step Functions holds the
/// execution whose input is what was delivered.
///
/// The rows differ along the FORM of the template: the flat object whose every value is one
/// placeholder, placeholders embedded in surrounding text beside a name no id stands for, and
/// placeholders nested in an object and an array, one of them stated twice.
#[tokio::test]
async fn a_window_task_starts_the_machine_with_its_pseudo_parameters_resolved() {
    // (case, the registered input template, the input the execution must carry)
    #[allow(clippy::type_complexity)]
    let rows: [(&str, &str, fn(&Ids) -> Value); 3] = [
        (
            "one placeholder per value",
            r#"{"window":"{{WINDOW_ID}}","windowTask":"{{WINDOW_TASK_ID}}","windowExecution":"{{WINDOW_EXECUTION_ID}}","taskExecution":"{{TASK_EXECUTION_ID}}","invocation":"{{INVOCATION_ID}}"}"#,
            |ids| {
                json!({
                    "window": ids.window,
                    "windowTask": ids.task,
                    "windowExecution": ids.run,
                    "taskExecution": ids.task_execution,
                    "invocation": ids.invocation,
                })
            },
        ),
        (
            "placeholders embedded in text, beside a name no id of a window run stands for",
            r#"{"correlation":"run {{WINDOW_EXECUTION_ID}} of {{WINDOW_ID}}","other":"{{NOT_A_PSEUDO_PARAMETER}}"}"#,
            |ids| {
                json!({
                    "correlation": format!("run {} of {}", ids.run, ids.window),
                    "other": "{{NOT_A_PSEUDO_PARAMETER}}",
                })
            },
        ),
        (
            "placeholders nested in an object and an array, the invocation stated twice",
            r#"{"nested":{"invocation":"{{INVOCATION_ID}}"},"all":["{{INVOCATION_ID}}","{{ TASK_EXECUTION_ID }}"]}"#,
            |ids| {
                json!({
                    "nested": { "invocation": ids.invocation },
                    "all": [ids.invocation, ids.task_execution],
                })
            },
        ),
    ];

    for (ordinal, (case, template, expected)) in rows.into_iter().enumerate() {
        let (router, engine) = build_router();
        let machine_name = format!("ssm-pseudo-parameter-workflow-{ordinal}");
        let machine_arn = state_machine(&router, case, &machine_name).await;
        let role_arn = service_role(
            &router,
            case,
            &format!("{machine_name}-window"),
            &Grant::ManagedWindowPolicy,
        )
        .await;
        let window_id = window_running(
            &router,
            &engine,
            case,
            &machine_name,
            &machine_arn,
            &role_arn,
            Some(template),
        )
        .await;
        let task_id = window_task_id(&router, case, &window_id).await;

        let invocation = settled_invocation(
            &router,
            case,
            &window_id,
            "the invocation to report the execution it started",
            |invocation| invocation["ExecutionId"].as_str().is_some(),
        )
        .await;
        let member = |name: &str| {
            invocation[name]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the invocation reports {name}, got {invocation}")
                })
                .to_string()
        };
        let ids = Ids {
            window: window_id.clone(),
            task: task_id.clone(),
            run: member("WindowExecutionId"),
            task_execution: member("TaskExecutionId"),
            invocation: member("InvocationId"),
        };

        // What the EXECUTION was started with, read back through Step Functions' own describe:
        // the delivered input, not the registered template.
        let described = sfn(
            &router,
            case,
            "DescribeExecution",
            &json!({ "executionArn": member("ExecutionId") }),
        )
        .await;
        let started_with: Value = described["input"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let want = expected(&ids);
        assert_eq!(
            started_with, want,
            "case {case:?}: expected the execution to carry the ids of its own dispatch \
             {want}, got {described}"
        );

        // The REGISTRATION is untouched: a read of the task still reports the template, so the
        // next run of the window resolves it against its own ids.
        let read_back = registered_input(&router, case, &window_id, &task_id).await;
        assert_eq!(
            read_back,
            json!(template),
            "case {case:?}: expected the registered template read back as written, got \
             {read_back}"
        );
    }
}

/// The live ids ONE dispatch of a window task carries, as the window's own reads report them.
#[derive(Debug, Clone)]
struct Ids {
    /// The `WindowId` the create minted.
    window: String,
    /// The `WindowTaskId` the register minted.
    task: String,
    /// The `WindowExecutionId` of the run that dispatched it.
    run: String,
    /// The `TaskExecutionId` of that run's task execution.
    task_execution: String,
    /// The `InvocationId` of the invocation itself.
    invocation: String,
}

/// The runs `window_id` has opened, as `DescribeMaintenanceWindowExecutions` reports them.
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

/// Look at `window_id`'s runs again until one of them reports a terminal
/// `MaintenanceWindowExecutionStatus`, or until [`POLL_DEADLINE`] passes.
///
/// This is the wait a client that registered a task and waits for the window's outcome makes:
/// it waits for the run's own status and never for a span of time.
async fn settled_run(router: &MultiServiceRouter, case: &str, window_id: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        if let Some(found) = listed.iter().find(|run| {
            run["Status"]
                .as_str()
                .is_some_and(|status| !NON_TERMINAL.contains(&status))
        }) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window's run to reach a terminal status with nothing \
             but the clock running, got {listed:?}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// Read `execution_arn` again until Step Functions reports it outside `RUNNING`, or until
/// [`POLL_DEADLINE`] passes.
///
/// A started execution is work that service is performing, so the row waits for the EXECUTION's
/// own status rather than for a span of time.
async fn settled_execution(router: &MultiServiceRouter, case: &str, execution_arn: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = sfn(
            router,
            case,
            "DescribeExecution",
            &json!({ "executionArn": execution_arn }),
        )
        .await;
        if described["status"].as_str() != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the started execution to reach a terminal status, got \
             {described}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// RULE: the grants a window's service role holds are the union of its identity policies
/// whatever document carries them, so a role holding the AWS-managed maintenance-window
/// policy's STATEMENTS inline starts the state machine exactly as one with that policy attached
/// does — and the whole chain a client follows settles on it: the `WindowExecution` reaches a
/// terminal `MaintenanceWindowExecutionStatus`, its one task execution reports the state
/// machine's ARN with `STEP_FUNCTIONS` and the outcome of the dispatch, Step Functions holds
/// exactly the one execution the invocation reports, that execution ran the machine's own
/// definition on the task's registered `Input`, and `GetMaintenanceWindowTask` reads the
/// `ServiceRoleArn` back.
///
/// The rows differ along the state machine's NAME — the `SSM-` prefix the managed policy is
/// written around and a name carrying none — and along the `Input` the task states.
#[tokio::test]
async fn a_window_role_holding_the_managed_statements_inline_runs_the_whole_flow() {
    // (case, the state machine's name, the task's Input)
    let rows: [(&str, &str, &str); 2] = [
        (
            "an SSM-prefixed machine under the managed statements held inline",
            "SSM-inline-window-workflow",
            r#"{"probe":"inline-managed-statements"}"#,
        ),
        (
            "a machine carrying no prefix, under the same statements",
            "inline-patch-workflow",
            r#"{"probe":"inline-no-prefix","nested":{"wave":2}}"#,
        ),
    ];

    for (case, machine_name, input) in rows {
        let (router, engine) = build_router();
        let machine_arn = state_machine(&router, case, machine_name).await;
        let role_arn = service_role(
            &router,
            case,
            &format!("{machine_name}-window"),
            &Grant::ManagedWindowStatementsInline,
        )
        .await;
        let window_id = window_running(
            &router,
            &engine,
            case,
            machine_name,
            &machine_arn,
            &role_arn,
            Some(input),
        )
        .await;
        let task_id = window_task_id(&router, case, &window_id).await;

        // The run of the window settles, and it settles on the outcome of the one task it
        // dispatched.
        let run = settled_run(&router, case, &window_id).await;
        assert_eq!(
            run["Status"].as_str(),
            Some("SUCCESS"),
            "case {case:?}: expected the run of a window whose task was performed to end \
             SUCCESS, got {run}"
        );
        let run_id = run["WindowExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the run reports a WindowExecutionId"))
            .to_string();

        // The task execution reports the task that ran: the ARN it was registered with, its
        // type, and what became of the dispatch.
        let tasks = ssm(
            &router,
            case,
            "DescribeMaintenanceWindowExecutionTasks",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        let identities = tasks["WindowExecutionTaskIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let reported: Vec<(Option<&str>, Option<&str>, Option<&str>)> = identities
            .iter()
            .map(|task| {
                (
                    task["TaskArn"].as_str(),
                    task["TaskType"].as_str(),
                    task["Status"].as_str(),
                )
            })
            .collect();
        assert_eq!(
            reported,
            vec![(
                Some(machine_arn.as_str()),
                Some("STEP_FUNCTIONS"),
                Some("SUCCESS")
            )],
            "case {case:?}: expected the one task the window dispatched, got {tasks}"
        );

        // Step Functions holds exactly the one execution the invocation reports...
        let invocation = settled_invocation(
            &router,
            case,
            &window_id,
            "the invocation to report the execution it started",
            |invocation| invocation["ExecutionId"].as_str().is_some(),
        )
        .await;
        let execution_arn = invocation["ExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the invocation reports an ExecutionId"))
            .to_string();
        let listed = executions(&router, case, &machine_arn).await;
        let arns: Vec<&str> = listed
            .iter()
            .filter_map(|execution| execution["executionArn"].as_str())
            .collect();
        assert_eq!(
            arns,
            vec![execution_arn.as_str()],
            "case {case:?}: expected the one execution the dispatch started, got {listed:?}"
        );

        // ...and that execution really ran the machine's definition on the task's input.
        let described = settled_execution(&router, case, &execution_arn).await;
        assert_eq!(
            described["status"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: expected the started execution to have succeeded, got {described}"
        );
        let payload = |member: &str| -> Value {
            described[member]
                .as_str()
                .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
                .unwrap_or(Value::Null)
        };
        assert_eq!(
            payload("input"),
            serde_json::from_str::<Value>(input).expect("the row's input is JSON"),
            "case {case:?}: expected the execution to carry the task's own input, got {described}"
        );
        assert_eq!(
            payload("output"),
            serde_json::from_str::<Value>(DEFINITION_RESULT).expect("the result is JSON"),
            "case {case:?}: expected the output the machine's own definition answers, got \
             {described}"
        );

        // And the registration reads back the role the task runs as.
        let read = ssm(
            &router,
            case,
            "GetMaintenanceWindowTask",
            &json!({ "WindowId": window_id, "WindowTaskId": task_id }),
        )
        .await;
        assert_eq!(
            read["ServiceRoleArn"].as_str(),
            Some(role_arn.as_str()),
            "case {case:?}: expected the registered service role read back, got {read}"
        );
        assert_eq!(
            read["TaskArn"].as_str(),
            Some(machine_arn.as_str()),
            "case {case:?}: expected the registered task ARN read back, got {read}"
        );
    }
}
