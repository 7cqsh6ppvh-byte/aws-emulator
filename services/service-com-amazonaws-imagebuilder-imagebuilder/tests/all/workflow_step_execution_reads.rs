// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the runtime instances of the workflow STEPS an image build ran:
//! what `GetWorkflowStepExecution` reports about one, and how a `stepExecutionId` that reaches
//! none is answered.
//!
//! The rules under test:
//!
//! * `GetWorkflowStepExecution` "retrieves runtime information for a specific runtime instance
//!   of the workflow step", named by "the unique identifier for the runtime instance of the
//!   workflow step". A step's runtime instance exists because a RUN of a workflow ran the step
//!   the workflow DOCUMENT declares, and that run exists because a build ran the workflow — so a
//!   read of one reports the step as its document declared it (`name`, `action`,
//!   `description`, the `inputs` "Image Builder provided for the specified runtime instance of
//!   the workflow step, as a JSON-encoded string", `onFailure`, `timeoutSeconds`,
//!   `maxAttempts`), the run and the build that own it (`workflowExecutionId`,
//!   `workflowBuildVersionArn`, `imageBuildVersionArn`), and a `status` that moves with the
//!   build's own: a build still running has running steps and a build that finished has steps
//!   in the terminal state it ended in, at the instant it reached it.
//! * A field the document does not set reports the value its own member documents: `onFailure`
//!   "defaults to Abort" when "the step doesn't set a value", and `maxAttempts` is "one
//!   attempt" when "the step doesn't configure retries". Nothing retries a step here, so every
//!   instance is on `attemptNumber` one, and nothing of a step produced a `message`, an output
//!   or a rollback.
//! * A workflow AWS itself owns is not a resource of this store and this emulator holds no
//!   document for one, so a run of one records no step and the run reports none.
//! * A `stepExecutionId` no build of the calling Region recorded reaches no step instance and is
//!   reported as the missing resource it names (HTTP 404 `ResourceNotFoundException`), while a
//!   value outside the modelled `WorkflowStepExecutionId` pattern is refused as that
//!   parameter's value (HTTP 400 `InvalidParameterValueException`) and a read that leaves the
//!   member out is refused as the bad request it is (HTTP 400 `InvalidRequestException`).
//! * The read REPORTS: two reads of one step instance answer the same step, because reading
//!   writes nothing a later caller can observe.
//!
//! The rows span what those rules generalise over: which of the step fields the document sets
//! and which it leaves to their documented defaults, the kinds of value a step's inputs carry
//! (text, whole numbers, flags, a sequence, a nested mapping, none at all), where the step sits
//! in the document, whether the workflow that ran is one this account created or one AWS owns,
//! which Region asks, and the way an id misses the pattern it has to match.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handlers behind it — so what is asserted is
//! what a signed AWS SDK request observes. The step ids themselves are published by
//! `ListWorkflowStepExecutions`, whose own suite is
//! `tests/all/workflow_step_execution_listing.rs`; this suite is about a read of ONE instance,
//! so it reads the ids a run recorded out of the store the run filed them in
//! ([`recorded_runs`]) and reads the step each one names over the wire.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use service_com_amazonaws_imagebuilder_imagebuilder::state::ComAmazonawsImagebuilderImagebuilderState;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call is signed for unless a case signs for another.
const REGION: &str = "us-west-2";

/// A second Region, which a case reads a step instance of the first Region's build from.
const OTHER_REGION: &str = "eu-west-1";

/// The error a resource the request named that does not exist is reported as
/// (`smithy_query(query="shape",shape="ResourceNotFoundException")`, `@httpError` 404).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The error this service refuses a parameter whose value its model does not admit with
/// (`smithy_query(query="shape",shape="InvalidParameterValueException")`, `@httpError` 400).
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The error this service answers a request that left out a member its operation requires with
/// (`smithy_query(query="shape",shape="InvalidRequestException")`, `@httpError` 400).
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The modelled `WorkflowStepExecutionId` pattern
/// (`smithy_query(query="shape",shape="WorkflowStepExecutionId")`), which a refusal of that
/// member quotes as the model writes it: there is no partition or Region field in it to restate.
const STEP_EXECUTION_ID_PATTERN: &str =
    "^step-[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";

/// The resource kind a report of a step instance this store holds nothing for names: this
/// model's own name for the runtime instance of a workflow step.
const STEP_EXECUTION_RESOURCE_TYPE: &str = "WorkflowStepExecution";

/// The status an image reports once the build queued for it is due to have finished.
const AVAILABLE_STATUS: &str = "AVAILABLE";

/// The modelled `WorkflowStepExecutionStatus` values a step of a finished build and of an
/// outstanding one carry (`smithy_query(query="shape",shape="WorkflowStepExecutionStatus")`).
const COMPLETED_STATUS: &str = "COMPLETED";
const RUNNING_STATUS: &str = "RUNNING";

/// How long a case waits for a queued build to reach its available instant before giving up.
/// Generous: the span itself is a few seconds, and what a case asserts is the CONDITION it
/// polls for, never how fast the host reached it.
const AVAILABLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long a case waits between two reads while polling for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A component document with one build phase, which is all a recipe these cases build needs.
const BUILD_DOCUMENT: &str = concat!(
    "name: HelloWorld\n",
    "schemaVersion: 1.0\n",
    "phases:\n",
    "  - name: build\n",
    "    steps:\n",
    "      - name: Greet\n",
    "        action: ExecuteBash\n",
    "        inputs:\n",
    "          commands:\n",
    "            - echo hello\n",
);

/// One emulator with an empty store, mounted exactly as the router mounts it, beside the shared
/// engine a workflow run files its runtime details in.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// Status and parsed body of one call, signed for `region`. The error shape an answer names is
/// folded into the body under `__type`, where `restJson1` also carries it.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{region}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    let request = builder.body(payload).expect("a well-formed test request");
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

/// [`call_in`] for [`REGION`], which every case but the cross-Region row signs for.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    call_in(router, REGION, method, uri, body).await
}

/// Assert the call succeeded and answer its body.
fn assert_ok(case: &str, status: u16, body: Value) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    body
}

/// Read `name` out of an answer, panicking with the case when it is absent.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// The error shape an answer names, reduced to its shape name.
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence an answer carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `CreateComponent` for `name`, answering its build version ARN.
async fn create_component(router: &MultiServiceRouter, name: &str) -> String {
    let case = format!("create the component {name}");
    let (status, answer) = call(
        router,
        "PUT",
        "/CreateComponent",
        Some(&json!({
            "name": name,
            "semanticVersion": "1.0.0",
            "platform": "Linux",
            "clientToken": format!("component-{name}"),
            "data": BUILD_DOCUMENT,
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "componentBuildVersionArn")
}

/// `CreateImageRecipe` for `name`, answering its ARN.
async fn create_recipe(router: &MultiServiceRouter, name: &str, component_arn: &str) -> String {
    let case = format!("create the image recipe {name}");
    let (status, answer) = call(
        router,
        "PUT",
        "/CreateImageRecipe",
        Some(&json!({
            "name": name,
            "semanticVersion": "1.0.0",
            "parentImage": "ami-0123456789abcdef0",
            "clientToken": format!("recipe-{name}"),
            "components": [{ "componentArn": component_arn }],
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageRecipeArn")
}

/// `CreateInfrastructureConfiguration` for `name`, answering its ARN.
async fn create_configuration(router: &MultiServiceRouter, name: &str) -> String {
    let case = format!("create the infrastructure configuration {name}");
    let (status, answer) = call(
        router,
        "PUT",
        "/CreateInfrastructureConfiguration",
        Some(&json!({
            "name": name,
            "clientToken": format!("configuration-{name}"),
            "instanceProfileName": "EC2InstanceProfileForImageBuilder",
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "infrastructureConfigurationArn")
}

/// `CreateWorkflow` for the build workflow `name` carrying `document`, answering its build
/// version ARN.
async fn create_workflow(router: &MultiServiceRouter, name: &str, document: &str) -> String {
    let case = format!("create the workflow {name}");
    let (status, answer) = call(
        router,
        "PUT",
        "/CreateWorkflow",
        Some(&json!({
            "name": name,
            "semanticVersion": "1.0.0",
            "type": "BUILD",
            "clientToken": format!("workflow-{name}"),
            "data": document,
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "workflowBuildVersionArn")
}

/// `CreateImage` of `recipe`, answering the image build version ARN it filed.
async fn create_image(
    router: &MultiServiceRouter,
    recipe: &str,
    configuration: &str,
    token: &str,
    extra: &[(&str, Value)],
) -> String {
    let mut body = Map::new();
    body.insert("imageRecipeArn".to_string(), json!(recipe));
    body.insert(
        "infrastructureConfigurationArn".to_string(),
        json!(configuration),
    );
    body.insert("clientToken".to_string(), json!(token));
    for (member, value) in extra {
        body.insert((*member).to_string(), value.clone());
    }
    let case = format!("queue the build {token}");
    let (status, answer) = call(router, "PUT", "/CreateImage", Some(&Value::Object(body))).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageBuildVersionArn")
}

/// `CreateImage` of a build that names `workflow`, under the role a workflow run needs.
async fn build_running(
    router: &MultiServiceRouter,
    recipe: &str,
    configuration: &str,
    token: &str,
    workflow: &str,
) -> String {
    create_image(
        router,
        recipe,
        configuration,
        token,
        &[
            ("executionRole", json!("ImageBuilderWorkflowRole")),
            ("workflows", json!([{ "workflowArn": workflow }])),
        ],
    )
    .await
}

/// The `dateCreated` and the build status a read of the image `arn` reports.
async fn image_state(router: &MultiServiceRouter, case: &str, arn: &str) -> (String, String) {
    let (status, body) = call(
        router,
        "GET",
        &format!("/GetImage?imageBuildVersionArn={arn}"),
        None,
    )
    .await;
    let body = assert_ok(case, status, body);
    let image = body
        .get("image")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an image in {body}"));
    let build_status = image
        .get("state")
        .and_then(|state| state.get("status"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (text(case, &image, "dateCreated"), build_status)
}

/// Read the image `arn` back until the build it queued reports `AVAILABLE`.
///
/// The build a create queues is outstanding for a span this emulator chooses, so what a case
/// waits for is the CONDITION — the status the read reports — looked for again until it holds or
/// [`AVAILABLE_DEADLINE`] passes.
async fn wait_for_available(router: &MultiServiceRouter, case: &str, arn: &str) {
    let giving_up = Instant::now() + AVAILABLE_DEADLINE;
    loop {
        let (_, build_status) = image_state(router, case, arn).await;
        if build_status == AVAILABLE_STATUS {
            return;
        }
        assert!(
            Instant::now() < giving_up,
            "case {case:?}: expected the queued build to reach {AVAILABLE_STATUS}, last read \
             reported {build_status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One successful `GetWorkflowStepExecution` for `id`.
async fn step_execution(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/GetWorkflowStepExecution?stepExecutionId={id}"),
        None,
    )
    .await;
    assert_ok(case, status, body)
}

/// One successful `GetWorkflowExecution` for `id`.
async fn workflow_execution(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/GetWorkflowExecution?workflowExecutionId={id}"),
        None,
    )
    .await;
    assert_ok(case, status, body)
}

/// What one workflow RUN of the build `image` recorded: its own id, the workflow build version
/// that ran, and the id of each step instance it recorded, in document order.
///
/// The ids are read out of the store the run filed them in rather than through the listing that
/// publishes them (`ListWorkflowStepExecutions`, whose own suite covers it), so what this suite
/// asserts about a read of one instance depends on nothing but the run that recorded it: a
/// step's runtime details exist because a run ran the step, so nothing a request carries can
/// derive one. The step each id names is read over the wire like any caller reads it.
fn recorded_runs(
    engine: &Arc<engine::InMemoryEngine>,
    image: &str,
) -> Vec<(String, String, Vec<String>)> {
    engine
        .state::<ComAmazonawsImagebuilderImagebuilderState>()
        .lock()
        .images
        .get(image)
        .map(|build| {
            build
                .workflow_executions
                .iter()
                .map(|run| {
                    (
                        run.workflow_execution_id.clone(),
                        run.workflow_build_version_arn.clone(),
                        run.steps
                            .iter()
                            .map(|step| step.step_execution_id.clone())
                            .collect(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One step a workflow document declares: what it declares, and what a read of the runtime
/// instance of it must report.
struct Step {
    /// What this row is, named in every assertion it makes.
    case: &'static str,
    /// The step as the workflow document declares it, indented as an element of `steps`.
    declared: &'static str,
    /// The members a read of its runtime instance must report, with the value each one carries.
    reported: Vec<(&'static str, Value)>,
    /// The members a read must report nothing for, because the document declared nothing for
    /// them.
    unreported: Vec<&'static str>,
    /// The input parameters a read must report, as the JSON the step's own `inputs` node
    /// carries, and `None` for a step whose document declares none.
    inputs: Option<Value>,
}

/// The members no step instance this emulator records reports a value for, whatever its
/// document declares: nothing of a step produced a message or an output value, and nothing
/// rolled one back.
const NEVER_REPORTED: &[&str] = &["message", "outputs", "rollbackStatus"];

/// RULE: a runtime instance of a workflow step exists because a RUN of a workflow ran the step
/// its document declares, so a read of one reports the step as the document declared it — with
/// each field the document leaves out reported as its own member documents — plus the run and
/// the build that own it, and a status that moves with that build's own.
///
/// The rows differ along which step fields the document sets and which it leaves to their
/// documented defaults, the kinds of value a step's inputs carry, and where the step sits in the
/// document.
#[tokio::test]
async fn a_runs_step_instances_report_the_steps_the_workflow_document_declared() {
    let (router, engine) = emulator();
    let component = create_component(&router, "Step Instance Component").await;
    let configuration = create_configuration(&router, "Step Instance Infra").await;
    let recipe = create_recipe(&router, "Step Instance Recipe", &component).await;

    let rows: Vec<Step> = vec![
        Step {
            case: "a step that declares every field",
            declared: concat!(
                "  - name: EverySettingStep\n",
                "    action: ExecuteBash\n",
                "    description: Runs the probe command\n",
                "    onFailure: Continue\n",
                "    timeoutSeconds: 1800\n",
                "    maxAttempts: 3\n",
                "    inputs:\n",
                "      commands:\n",
                "        - echo probe\n",
                "      waitFor: ssmAgent\n",
                "      attempts: 2\n",
                "      verbose: true\n",
            ),
            reported: vec![
                ("name", json!("EverySettingStep")),
                ("action", json!("ExecuteBash")),
                ("description", json!("Runs the probe command")),
                ("onFailure", json!("Continue")),
                ("timeoutSeconds", json!(1800)),
                ("maxAttempts", json!(3)),
                ("attemptNumber", json!(1)),
            ],
            unreported: Vec::new(),
            inputs: Some(json!({
                "commands": ["echo probe"],
                "waitFor": "ssmAgent",
                "attempts": 2,
                "verbose": true,
            })),
        },
        Step {
            // "If the step doesn't set a value, it defaults to Abort" (`onFailure`), and "if
            // the step doesn't configure retries, the maximum is one attempt" (`maxAttempts`).
            case: "a step that declares only its name and action",
            declared: concat!(
                "  - name: DefaultedStep\n", //
                "    action: LaunchInstance\n",
            ),
            reported: vec![
                ("name", json!("DefaultedStep")),
                ("action", json!("LaunchInstance")),
                ("onFailure", json!("Abort")),
                ("maxAttempts", json!(1)),
                ("attemptNumber", json!(1)),
            ],
            unreported: vec!["description", "timeoutSeconds", "inputs"],
            inputs: None,
        },
        Step {
            // The smallest timeout the modelled `timeoutSeconds` admits (range 0..43200), and
            // a nested mapping among the inputs.
            case: "a step at the end of the document with a zero timeout and nested inputs",
            declared: concat!(
                "  - name: NestedInputsStep\n",
                "    action: RunSysPrep\n",
                "    onFailure: Abort\n",
                "    timeoutSeconds: 0\n",
                "    inputs:\n",
                "      instance:\n",
                "        id: i-0123456789abcdef0\n",
                "        attempts: 1\n",
                "      tags:\n",
                "        - probe\n",
                "        - nested\n",
            ),
            reported: vec![
                ("name", json!("NestedInputsStep")),
                ("action", json!("RunSysPrep")),
                ("onFailure", json!("Abort")),
                ("timeoutSeconds", json!(0)),
                ("maxAttempts", json!(1)),
                ("attemptNumber", json!(1)),
            ],
            unreported: vec!["description"],
            inputs: Some(json!({
                "instance": { "id": "i-0123456789abcdef0", "attempts": 1 },
                "tags": ["probe", "nested"],
            })),
        },
    ];

    let mut document = String::from("name: StepProbe\nschemaVersion: 1.0\nsteps:\n");
    for row in &rows {
        document.push_str(row.declared);
    }
    let workflow = create_workflow(&router, "Step Instance Workflow", &document).await;
    let image = build_running(
        &router,
        &recipe,
        &configuration,
        "step-instances",
        &workflow,
    )
    .await;

    let runs = recorded_runs(&engine, &image);
    assert_eq!(
        runs.len(),
        1,
        "case \"the build that ran one workflow\": expected one runtime instance, got {runs:?}"
    );
    let (run_id, ran_workflow, step_ids) = &runs[0];
    assert_eq!(
        ran_workflow, &workflow,
        "case \"the build that ran one workflow\": expected the workflow it named, got \
         {ran_workflow:?}"
    );
    assert_eq!(
        step_ids.len(),
        rows.len(),
        "case \"the build that ran one workflow\": expected one step instance per declared step, \
         got {step_ids:?}"
    );

    // The run and its steps agree on how many steps the document defines, because both are read
    // from that one document.
    let run = workflow_execution(&router, "the run of the probe workflow", run_id).await;
    let total = run.get("totalStepCount").and_then(Value::as_i64);
    assert_eq!(
        total,
        Some(i64::try_from(rows.len()).expect("the row count fits")),
        "case \"the run of the probe workflow\": expected the steps its document defines, got \
         {run}"
    );

    let (date_created, _) = image_state(&router, "the queued build", &image).await;
    for (id, row) in step_ids.iter().zip(rows.iter()) {
        let case = row.case;
        let read = step_execution(&router, case, id).await;

        let reported_id = text(case, &read, "stepExecutionId");
        assert_eq!(
            &reported_id, id,
            "case {case:?}: expected the id the run recorded, got {reported_id:?}"
        );
        let reported_run = text(case, &read, "workflowExecutionId");
        assert_eq!(
            &reported_run, run_id,
            "case {case:?}: expected the run that ran it, got {reported_run:?}"
        );
        let defined_by = text(case, &read, "workflowBuildVersionArn");
        assert_eq!(
            defined_by, workflow,
            "case {case:?}: expected the workflow build version that defines it, got \
             {defined_by:?}"
        );
        let owner = text(case, &read, "imageBuildVersionArn");
        assert_eq!(
            owner, image,
            "case {case:?}: expected the build version that owns it, got {owner:?}"
        );
        let started = text(case, &read, "startTime");
        assert_eq!(
            started, date_created,
            "case {case:?}: expected the instant the build started, got {started:?}"
        );

        for (member, expected) in &row.reported {
            let actual = read.get(*member);
            assert_eq!(
                actual,
                Some(expected),
                "case {case:?}: expected {member} to report {expected}, got {actual:?}"
            );
        }
        for member in row.unreported.iter().chain(NEVER_REPORTED) {
            assert!(
                read.get(*member).is_none_or(Value::is_null),
                "case {case:?}: expected nothing in {member}, got {read}"
            );
        }
        match &row.inputs {
            Some(expected) => {
                let reported = text(case, &read, "inputs");
                let parsed: Value = serde_json::from_str(&reported).unwrap_or_else(|_| {
                    panic!("case {case:?}: expected JSON-encoded inputs, got {reported:?}")
                });
                assert_eq!(
                    &parsed, expected,
                    "case {case:?}: expected the inputs its document declares, got {reported:?}"
                );
            }
            None => assert!(
                read.get("inputs").is_none_or(Value::is_null),
                "case {case:?}: expected no inputs, got {read}"
            ),
        }

        // The build is outstanding or finished by the time this read is answered, and either
        // way the step reports the state of the build whose workflow runs it.
        let reported_status = text(case, &read, "status");
        assert!(
            [RUNNING_STATUS, COMPLETED_STATUS].contains(&reported_status.as_str()),
            "case {case:?}: expected a running or completed step, got {reported_status:?}"
        );
        if reported_status == RUNNING_STATUS {
            assert!(
                read.get("endTime").is_none_or(Value::is_null),
                "case {case:?}: a running step has not ended, got {read}"
            );
        }
    }

    // Once the build is due, every step of its workflow reports the terminal status the build
    // reached and the instant it ended — and reading one twice answers the same step, because a
    // read writes nothing a later caller can observe.
    wait_for_available(&router, "the finished build", &image).await;
    for (id, row) in step_ids.iter().zip(rows.iter()) {
        let case = &format!("{}, once the build finished", row.case);
        let read = step_execution(&router, case, id).await;
        let reported_status = text(case, &read, "status");
        assert_eq!(
            reported_status, COMPLETED_STATUS,
            "case {case:?}: expected a step of a finished build to report {COMPLETED_STATUS}, got \
             {reported_status:?}"
        );
        let ended = text(case, &read, "endTime");
        assert!(
            !ended.is_empty(),
            "case {case:?}: expected the instant the step ended, got {read}"
        );
        let again = step_execution(&router, case, id).await;
        assert_eq!(
            drop_request_id(&again),
            drop_request_id(&read),
            "case {case:?}: expected two reads to answer the same step"
        );
    }
}

/// One answer without the id it names its own request by, which differs per call.
fn drop_request_id(body: &Value) -> Value {
    let mut copied = body.clone();
    if let Value::Object(map) = &mut copied {
        map.remove("requestId");
    }
    copied
}

/// RULE: a workflow AWS itself owns is not a resource of this store and this emulator holds no
/// document for one, so a run of one records no step instance and the run reports none.
#[tokio::test]
async fn a_run_of_a_workflow_this_store_holds_no_document_for_records_no_step() {
    let (router, engine) = emulator();
    let component = create_component(&router, "Default Set Component").await;
    let configuration = create_configuration(&router, "Default Set Infra").await;
    let recipe = create_recipe(&router, "Default Set Recipe", &component).await;
    // A build that names no workflows runs the default workflow set, which are AWS's own
    // workflow resources.
    let image = create_image(&router, &recipe, &configuration, "default-set", &[]).await;

    let runs = recorded_runs(&engine, &image);
    assert!(
        !runs.is_empty(),
        "case \"a build that named no workflows\": expected the default workflow set to run, got \
         {runs:?}"
    );
    for (run_id, ran_workflow, step_ids) in &runs {
        let case = &format!("the default run of {ran_workflow}");
        assert!(
            step_ids.is_empty(),
            "case {case:?}: expected no step instance for a workflow with no document here, got \
             {step_ids:?}"
        );
        let run = workflow_execution(&router, case, run_id).await;
        let total = run.get("totalStepCount").and_then(Value::as_i64);
        assert_eq!(
            total,
            Some(0),
            "case {case:?}: expected no step to be claimed for it, got {run}"
        );
    }
}

/// RULE: a `stepExecutionId` no build of the calling Region recorded reaches no runtime instance
/// of a workflow step, and is reported as the missing resource it names.
///
/// The rows differ along why the id reaches nothing: nothing ever recorded it, a build of
/// ANOTHER Region recorded it, and the case of its hex digits.
#[tokio::test]
async fn a_step_id_no_build_of_this_region_recorded_is_reported_missing() {
    let (router, engine) = emulator();
    let component = create_component(&router, "Missing Step Component").await;
    let configuration = create_configuration(&router, "Missing Step Infra").await;
    let recipe = create_recipe(&router, "Missing Step Recipe", &component).await;
    let workflow = create_workflow(
        &router,
        "Missing Step Workflow",
        "name: StepProbe\nschemaVersion: 1.0\nsteps:\n  - name: OnlyStep\n    action: ExecuteBash\n",
    )
    .await;
    let image = build_running(&router, &recipe, &configuration, "missing-step", &workflow).await;
    let runs = recorded_runs(&engine, &image);
    let recorded = runs
        .first()
        .and_then(|(_, _, steps)| steps.first().cloned())
        .expect("the run recorded the step its document declares");

    // (case, the id read, the Region that asks)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "an id nothing recorded",
            "step-0123abcd-ef01-2345-6789-abcdef012345".to_string(),
            REGION,
        ),
        (
            "an id nothing recorded, in the upper case the pattern admits too",
            "step-0123ABCD-EF01-2345-6789-ABCDEF012345".to_string(),
            REGION,
        ),
        (
            "a step another Region's build recorded",
            recorded.clone(),
            OTHER_REGION,
        ),
    ];
    for (case, id, region) in rows {
        let (status, answered) = call_in(
            &router,
            region,
            "GET",
            &format!("/GetWorkflowStepExecution?stepExecutionId={id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404 for {id:?}, got {status} with {answered}"
        );
        let code = error_code(case, &answered);
        assert_eq!(
            code, RESOURCE_NOT_FOUND,
            "case {case:?}: expected the error code {RESOURCE_NOT_FOUND:?}, got {code:?}"
        );
        let expected = format!(
            "The following required resource '{STEP_EXECUTION_RESOURCE_TYPE}' cannot be found: \
             '{id}'."
        );
        let actual = error_message(&answered);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the message {expected:?}, got {actual:?}"
        );
    }

    // The Region that recorded it reads it back: the rows above are about the id, not about the
    // operation.
    let read = step_execution(&router, "the step its own Region reads", &recorded).await;
    let reported = text("the step its own Region reads", &read, "stepExecutionId");
    assert_eq!(
        reported, recorded,
        "case \"the step its own Region reads\": expected the recorded step, got {read}"
    );
}

/// RULE: a `stepExecutionId` outside the pattern the modelled member requires is refused as that
/// parameter's value, with the expression quoted as the model writes it — never answered as a
/// step and never reported as an operation nobody has written.
///
/// The rows differ along the way the value misses the pattern.
#[tokio::test]
async fn a_step_id_outside_its_pattern_is_refused_as_that_parameters_value() {
    let (router, _engine) = emulator();

    let rows = [
        (
            "the hex digits with no dashes",
            "step-0123456789abcdef0123456789abcdef",
        ),
        ("no step- prefix", "0123abcd-ef01-2345-6789-abcdef012345"),
        (
            "the prefix of another id of this API",
            "wf-0123abcd-ef01-2345-6789-abcdef012345",
        ),
        (
            "too few hex digits in the first group",
            "step-0123abc-ef01-2345-6789-abcdef012345",
        ),
        (
            "a character that is not hex",
            "step-0123abcg-ef01-2345-6789-abcdef012345",
        ),
        (
            "trailing text after a well-formed id",
            "step-0123abcd-ef01-2345-6789-abcdef012345x",
        ),
        ("the prefix alone", "step-"),
    ];
    for (case, id) in rows {
        let (status, refused) = call(
            &router,
            "GET",
            &format!("/GetWorkflowStepExecution?stepExecutionId={id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for {id:?}, got {status} with {refused}"
        );
        let code = error_code(case, &refused);
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {case:?}: expected the error code {INVALID_PARAMETER_VALUE:?}, got {code:?}"
        );
        let expected = format!(
            "The value supplied for parameter 'stepExecutionId' is not valid. stepExecutionId \
             must match pattern {STEP_EXECUTION_ID_PATTERN}"
        );
        let actual = error_message(&refused);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the message {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: a request whose method and path are the ones this read binds IS its request, so one
/// that leaves out the member it requires is refused as a bad request naming the properties it
/// had to carry.
///
/// The rows differ along what else the request line carried.
#[tokio::test]
async fn a_read_that_omits_the_step_id_is_refused_as_a_bad_request() {
    let (router, _engine) = emulator();

    let rows = [
        ("no query string at all", "/GetWorkflowStepExecution"),
        ("an empty query string", "/GetWorkflowStepExecution?"),
        (
            "another parameter instead",
            "/GetWorkflowStepExecution?workflowExecutionId=wf-0123abcd-ef01-2345-6789-abcdef012345",
        ),
    ];
    for (case, uri) in rows {
        let (status, refused) = call(&router, "GET", uri, None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for {uri}, got {status} with {refused}"
        );
        let code = error_code(case, &refused);
        assert_eq!(
            code, INVALID_REQUEST,
            "case {case:?}: expected the error code {INVALID_REQUEST:?}, got {code:?}"
        );
        let expected = "Your request is invalid. Request must contain ['stepExecutionId'] \
                        properties. Verify your request and try again.";
        let actual = error_message(&refused);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the message {expected:?}, got {actual:?}"
        );
    }
}
