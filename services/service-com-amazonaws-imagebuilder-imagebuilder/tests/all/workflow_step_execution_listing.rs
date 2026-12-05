// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the listing of the STEPS of one workflow run:
//! `ListWorkflowStepExecutions`.
//!
//! The rules under test:
//!
//! * `ListWorkflowStepExecutions` "returns runtime data for each step in a runtime instance of
//!   the workflow that you specify in the request", addressed by the run's own
//!   `workflowExecutionId`. A step's runtime instance exists because a RUN of a workflow ran the
//!   step its document declares, so the listing carries one entry per declared step, in document
//!   order.
//! * Every member an entry shares with a read of the step it names
//!   (`GetWorkflowStepExecution`) reports the same value, because a listed entry and a read of
//!   that entry are the same facts of the same record. The run, the workflow build version that
//!   ran and the image build version that owns it are stated once in the listing's own answer
//!   rather than per entry (the modelled `WorkflowStepMetadata` carries none of them —
//!   `smithy_query(query="shape",shape="WorkflowStepMetadata")`).
//! * A page carries at most `maxResults` entries of that one order, and a `nextToken` is
//!   answered only while an entry a page did not carry remains; walking the pages of any page
//!   size reaches every step exactly once, in the same order.
//! * A `workflowExecutionId` no build of the calling Region recorded reaches no run, and is
//!   reported as the missing resource it names (HTTP 404 `ResourceNotFoundException`) — the same
//!   answer a read of that run reports; while a `nextToken` this listing did not issue names no
//!   position in it and is refused as that parameter's value (HTTP 400
//!   `InvalidParameterValueException`).
//! * The listing REPORTS: two listings of one run answer the same steps, because listing writes
//!   nothing a later caller can observe.
//!
//! The rows span what those rules generalise over: how many steps the document declares (five,
//! two, one), which page size the listing is asked for (one, every size up to the step count,
//! and one past it), which Region asks, the form of an id that reaches no run, the way a token
//! misses the listing it names a position in, and whether the build that ran the workflow is
//! still outstanding or has finished.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handlers behind it — so what is asserted is
//! what a signed AWS SDK request observes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call is signed for unless a case signs for another.
const REGION: &str = "us-west-2";

/// A second Region, which a case asks for a run of the first Region's build from.
const OTHER_REGION: &str = "eu-west-1";

/// The error a resource the request named that does not exist is reported as
/// (`smithy_query(query="shape",shape="ResourceNotFoundException")`, `@httpError` 404).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The error this service refuses a parameter whose value its model does not admit with
/// (`smithy_query(query="shape",shape="InvalidParameterValueException")`, `@httpError` 400).
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The requirement a refusal of a continuation token states: a token is opaque, so the only
/// value the parameter admits is one a previous page of that same listing handed back.
const TOKEN_REQUIREMENT: &str = "The provided token does not meet the required format.";

/// The resource kind a report of a run this store holds nothing for names: this model's own name
/// for the runtime instance of a workflow.
const WORKFLOW_EXECUTION_RESOURCE_TYPE: &str = "WorkflowExecution";

/// The status an image reports once the build queued for it is due to have finished.
const AVAILABLE_STATUS: &str = "AVAILABLE";

/// The modelled `WorkflowStepExecutionStatus` values a step of a finished build and of an
/// outstanding one carry (`smithy_query(query="shape",shape="WorkflowStepExecutionStatus")`).
const COMPLETED_STATUS: &str = "COMPLETED";
const RUNNING_STATUS: &str = "RUNNING";

/// How long a case waits for a queued build to reach its available instant before giving up.
/// Generous: the span itself is a few seconds, and what a case asserts is the CONDITION it polls
/// for, never how fast the host reached it.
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

/// The steps the five-step document declares, in the order it declares them.
const FIVE_STEPS: &[(&str, &str)] = &[
    ("LaunchBuildInstance", "LaunchInstance"),
    ("BootstrapBuildInstance", "BootstrapInstanceForContainer"),
    ("ApplyBuildComponents", "ExecuteComponents"),
    ("SanitizeInstance", "SanitizeInstance"),
    ("CreateImageFromInstance", "CreateImage"),
];

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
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

/// The YAML document declaring `steps`, as a workflow of this service carries it.
fn workflow_document(steps: &[(&str, &str)]) -> String {
    let mut document = String::from("name: StepListing\nschemaVersion: 1.0\nsteps:\n");
    for (name, action) in steps {
        document.push_str(&format!("  - name: {name}\n    action: {action}\n"));
    }
    document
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

/// `CreateImage` of a build that runs `workflow`, answering the image build version ARN it
/// filed.
async fn build_running(
    router: &MultiServiceRouter,
    recipe: &str,
    configuration: &str,
    token: &str,
    workflow: &str,
) -> String {
    let case = format!("queue the build {token}");
    let (status, answer) = call(
        router,
        "PUT",
        "/CreateImage",
        Some(&json!({
            "imageRecipeArn": recipe,
            "infrastructureConfigurationArn": configuration,
            "clientToken": token,
            "executionRole": "ImageBuilderWorkflowRole",
            "workflows": [{ "workflowArn": workflow }],
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageBuildVersionArn")
}

/// The one runtime instance the build `image` recorded, as `ListWorkflowExecutions` publishes
/// it: the run's own id.
async fn recorded_run(router: &MultiServiceRouter, case: &str, image: &str) -> String {
    let (status, answer) = call(
        router,
        "POST",
        "/ListWorkflowExecutions",
        Some(&json!({ "imageBuildVersionArn": image })),
    )
    .await;
    let answer = assert_ok(case, status, answer);
    let runs = answer
        .get("workflowExecutions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected the build's runs in {answer}"));
    assert_eq!(
        runs.len(),
        1,
        "case {case:?}: expected the one run the build ran, got {answer}"
    );
    text(case, &runs[0], "workflowExecutionId")
}

/// One page of `ListWorkflowStepExecutions` for the run `id`, with `paging` added to the body.
async fn step_page_in(
    router: &MultiServiceRouter,
    region: &str,
    id: &str,
    paging: &[(&str, Value)],
) -> (u16, Value) {
    let mut body = Map::new();
    body.insert("workflowExecutionId".to_string(), json!(id));
    for (member, value) in paging {
        body.insert((*member).to_string(), value.clone());
    }
    call_in(
        router,
        region,
        "POST",
        "/ListWorkflowStepExecutions",
        Some(&Value::Object(body)),
    )
    .await
}

/// One successful page of `ListWorkflowStepExecutions` for the run `id`, signed for [`REGION`].
async fn step_page(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    paging: &[(&str, Value)],
) -> Value {
    let (status, body) = step_page_in(router, REGION, id, paging).await;
    assert_ok(case, status, body)
}

/// The entries one page carries.
fn entries(case: &str, page: &Value) -> Vec<Value> {
    page.get("steps")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a page of steps in {page}"))
        .clone()
}

/// One successful `GetWorkflowStepExecution` for `id`.
async fn step_read(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/GetWorkflowStepExecution?stepExecutionId={id}"),
        None,
    )
    .await;
    assert_ok(case, status, body)
}

/// The build status a read of the image `arn` reports.
async fn image_status(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let (status, body) = call(
        router,
        "GET",
        &format!("/GetImage?imageBuildVersionArn={arn}"),
        None,
    )
    .await;
    let body = assert_ok(case, status, body);
    body.pointer("/image/state/status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Read the image `arn` back until the build it queued reports `AVAILABLE`.
///
/// The build a create queues is outstanding for a span this emulator chooses, so what a case
/// waits for is the CONDITION — the status the read reports — looked for again until it holds or
/// [`AVAILABLE_DEADLINE`] passes.
async fn wait_for_available(router: &MultiServiceRouter, case: &str, arn: &str) {
    let giving_up = Instant::now() + AVAILABLE_DEADLINE;
    loop {
        let reported = image_status(router, case, arn).await;
        if reported == AVAILABLE_STATUS {
            return;
        }
        assert!(
            Instant::now() < giving_up,
            "case {case:?}: expected the queued build to reach {AVAILABLE_STATUS}, last read \
             reported {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The three resources every case builds its runs on: a component, a recipe over it and an
/// infrastructure configuration.
async fn given_recipe(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let component = create_component(router, &format!("{name} Component")).await;
    let recipe = create_recipe(router, &format!("{name} Recipe"), &component).await;
    let configuration = create_configuration(router, &format!("{name} Configuration")).await;
    (recipe, configuration)
}

/// One run the listing is asked about: the steps its workflow document declares, and the
/// workflow build version the build runs.
struct Row {
    /// What this row is, named in every assertion it makes.
    case: &'static str,
    /// The steps the document declares, in the order it declares them.
    declared: &'static [(&'static str, &'static str)],
    /// The workflow build version the build names.
    workflow: String,
}

#[tokio::test]
async fn a_listing_reports_every_step_the_run_s_document_declares() {
    let router = emulator();
    let (recipe, configuration) = given_recipe(&router, "Step Listing").await;

    let five = create_workflow(
        &router,
        "Step Listing Five",
        &workflow_document(FIVE_STEPS),
    )
    .await;
    let two = create_workflow(
        &router,
        "Step Listing Two",
        &workflow_document(&FIVE_STEPS[..2]),
    )
    .await;
    let one = create_workflow(
        &router,
        "Step Listing One",
        &workflow_document(&FIVE_STEPS[..1]),
    )
    .await;
    let rows = [
        Row {
            case: "a run of a five-step document",
            declared: FIVE_STEPS,
            workflow: five,
        },
        Row {
            case: "a run of a two-step document",
            declared: &FIVE_STEPS[..2],
            workflow: two,
        },
        Row {
            case: "a run of a one-step document",
            declared: &FIVE_STEPS[..1],
            workflow: one,
        },
    ];

    for (
        index,
        Row {
            case,
            declared,
            workflow,
        },
    ) in rows.iter().enumerate()
    {
        let image = build_running(
            &router,
            &recipe,
            &configuration,
            &format!("step-listing-{index}"),
            workflow,
        )
        .await;
        let run = recorded_run(&router, case, &image).await;
        // A build finishes a span after it was queued; the listing is read once the build has
        // reached its terminal status, so the status an entry reports and the status its own
        // read reports are both the terminal one and the two can be compared.
        wait_for_available(&router, case, &image).await;

        let page = step_page(&router, case, &run, &[]).await;
        let listed = entries(case, &page);
        assert_eq!(
            listed.len(),
            declared.len(),
            "case {case:?}: expected one entry per declared step, got {page}"
        );
        // The run and the resources that own it are stated once for the page.
        let reported_run = text(case, &page, "workflowExecutionId");
        assert_eq!(
            reported_run, run,
            "case {case:?}: expected the run the request named, got {reported_run:?}"
        );
        let ran = text(case, &page, "workflowBuildVersionArn");
        assert_eq!(
            &ran, workflow,
            "case {case:?}: expected the workflow build version that ran, got {ran:?}"
        );
        let owner = text(case, &page, "imageBuildVersionArn");
        assert_eq!(
            owner, image,
            "case {case:?}: expected the build version that owns the run, got {owner:?}"
        );
        assert!(
            page.get("requestId")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected the answer to name the request it answers, got {page}"
        );
        assert!(
            page.get("nextToken").is_none_or(Value::is_null),
            "case {case:?}: expected no further page when every entry was carried, got {page}"
        );

        // Each entry stands for the step the document declares at its position, and agrees with
        // a read of the step it names on every member the two share.
        for (position, (entry, (name, action))) in listed.iter().zip(declared.iter()).enumerate() {
            let case = format!("{case}, step {position}");
            let case = case.as_str();
            assert_eq!(
                text(case, entry, "name"),
                *name,
                "case {case:?}: expected the step the document declares here, got {entry}"
            );
            assert_eq!(
                text(case, entry, "action"),
                *action,
                "case {case:?}: expected the action the document declares, got {entry}"
            );
            assert_eq!(
                text(case, entry, "status"),
                COMPLETED_STATUS,
                "case {case:?}: expected the status of the build that ran it, got {entry}"
            );
            let step_id = text(case, entry, "stepExecutionId");
            let read = step_read(&router, case, &step_id).await;
            // Every member the listed entry and the read of that step share, read from the one
            // record both report.
            for member in [
                "stepExecutionId",
                "name",
                "action",
                "status",
                "description",
                "message",
                "inputs",
                "outputs",
                "startTime",
                "endTime",
                "attemptNumber",
                "maxAttempts",
            ] {
                let listed = entry.get(member).unwrap_or(&Value::Null);
                let got = read.get(member).unwrap_or(&Value::Null);
                assert_eq!(
                    listed, got,
                    "case {case:?}: expected the listing and the read to agree on {member}, got \
                     {listed} and {got}"
                );
            }
            // The run and the build are the listing's own answer, not an entry's.
            for member in [
                "workflowExecutionId",
                "workflowBuildVersionArn",
                "imageBuildVersionArn",
            ] {
                assert!(
                    entry.get(member).is_none_or(Value::is_null),
                    "case {case:?}: expected no {member} on an entry, got {entry}"
                );
            }
        }
    }
}

#[tokio::test]
async fn pages_of_any_size_walk_every_step_once_in_document_order() {
    let router = emulator();
    let (recipe, configuration) = given_recipe(&router, "Step Paging").await;
    let workflow = create_workflow(
        &router,
        "Step Paging Five",
        &workflow_document(FIVE_STEPS),
    )
    .await;
    let image = build_running(&router, &recipe, &configuration, "step-paging", &workflow).await;
    let run = recorded_run(&router, "the paged run", &image).await;

    let declared: Vec<&str> = FIVE_STEPS.iter().map(|(name, _)| *name).collect();

    // Rows: every page size up to the step count, and the first one past it.
    for page_size in 1..=declared.len() + 1 {
        let case = format!("pages of {page_size} entries");
        let case = case.as_str();
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut paging: Vec<(&str, Value)> = vec![("maxResults", json!(page_size))];
            if let Some(token) = token.as_deref() {
                paging.push(("nextToken", json!(token)));
            }
            let page = step_page(&router, case, &run, &paging).await;
            let listed = entries(case, &page);
            pages += 1;
            assert!(
                listed.len() <= page_size,
                "case {case:?}: a page must carry at most the size asked for, got {page}"
            );
            let remaining = declared.len() - walked.len();
            assert_eq!(
                listed.len(),
                remaining.min(page_size),
                "case {case:?}: expected the entries still to come, got {page}"
            );
            for entry in &listed {
                walked.push(text(case, entry, "name"));
            }
            token = page
                .get("nextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            let outstanding = declared.len() - walked.len();
            assert_eq!(
                token.is_some(),
                outstanding > 0,
                "case {case:?}: a further page is answered exactly while an entry remains, got \
                 {page}"
            );
            if token.is_none() {
                break;
            }
            assert!(
                pages <= declared.len() + 1,
                "case {case:?}: expected the walk to end, got {pages} pages of {walked:?}"
            );
        }
        assert_eq!(
            walked, declared,
            "case {case:?}: expected every step once in document order, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn a_token_this_listing_did_not_issue_is_refused() {
    let router = emulator();
    let (recipe, configuration) = given_recipe(&router, "Step Token").await;
    let first = create_workflow(&router, "Step Token First", &workflow_document(FIVE_STEPS)).await;
    let second = create_workflow(
        &router,
        "Step Token Second",
        &workflow_document(&FIVE_STEPS[..2]),
    )
    .await;
    let one = build_running(&router, &recipe, &configuration, "step-token-one", &first).await;
    let other = build_running(&router, &recipe, &configuration, "step-token-two", &second).await;
    let run = recorded_run(&router, "the run a token is issued for", &one).await;
    let another = recorded_run(&router, "the other run", &other).await;

    // The token the first page of one run's listing handed back is a position in THAT listing.
    let case = "the token the first page handed back";
    let page = step_page(&router, case, &run, &[("maxResults", json!(1))]).await;
    let issued = text(case, &page, "nextToken");
    let resumed = step_page(
        &router,
        case,
        &run,
        &[("maxResults", json!(1)), ("nextToken", json!(issued))],
    )
    .await;
    assert_eq!(
        text(case, &entries(case, &resumed)[0], "name"),
        FIVE_STEPS[1].0,
        "case {case:?}: expected the page to resume after the entry the token names, got \
         {resumed}"
    );

    // (case, the run asked about, the token it carries) — a value this service never issued,
    // a token shaped like one, and the token issued for ANOTHER run's listing.
    for (case, id, token) in [
        (
            "a value this service never issued",
            run.as_str(),
            "not-a-token",
        ),
        (
            "a value shaped like a token this service issues",
            run.as_str(),
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ),
        (
            "the token issued for another run's listing",
            another.as_str(),
            issued.as_str(),
        ),
    ] {
        let (status, body) = step_page_in(
            &router,
            REGION,
            id,
            &[("nextToken", json!(token)), ("maxResults", json!(1))],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        let code = error_code(case, &body);
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {INVALID_PARAMETER_VALUE:?}, got {code:?} in {body}"
        );
        let expected =
            format!("The value supplied for parameter 'nextToken' is not valid. {TOKEN_REQUIREMENT}");
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_run_no_build_of_this_region_recorded_is_reported_missing() {
    let router = emulator();
    let (recipe, configuration) = given_recipe(&router, "Step Missing").await;
    let workflow = create_workflow(
        &router,
        "Step Missing Flow",
        &workflow_document(&FIVE_STEPS[..1]),
    )
    .await;
    let image = build_running(&router, &recipe, &configuration, "step-missing", &workflow).await;
    let run = recorded_run(&router, "the recorded run", &image).await;

    // (case, the Region that asks, the id it names) — an id of the right form that nothing
    // recorded, another one, and the real id asked for from a Region whose builds do not
    // include the build that recorded it.
    for (case, region, id) in [
        (
            "an id of the modelled form that no build recorded",
            REGION,
            "wf-01234567-89ab-cdef-0123-456789abcdef".to_string(),
        ),
        (
            "another id of that form",
            REGION,
            "wf-ffffffff-0000-1111-2222-333344445555".to_string(),
        ),
        (
            "the recorded id, asked for from another Region",
            OTHER_REGION,
            run.clone(),
        ),
    ] {
        let (status, body) = step_page_in(&router, region, &id, &[]).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} with {body}"
        );
        let code = error_code(case, &body);
        assert_eq!(
            code, RESOURCE_NOT_FOUND,
            "case {case:?}: expected {RESOURCE_NOT_FOUND:?}, got {code:?} in {body}"
        );
        let expected = format!(
            "The following required resource '{WORKFLOW_EXECUTION_RESOURCE_TYPE}' cannot be \
             found: '{id}'."
        );
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn the_listing_reports_the_build_s_own_progress_and_writes_nothing() {
    let router = emulator();
    let (recipe, configuration) = given_recipe(&router, "Step Progress").await;
    let workflow = create_workflow(
        &router,
        "Step Progress Flow",
        &workflow_document(&FIVE_STEPS[..2]),
    )
    .await;
    let image = build_running(&router, &recipe, &configuration, "step-progress", &workflow).await;
    let run = recorded_run(&router, "the outstanding run", &image).await;

    // The build a create queues is outstanding for a span, so a caller listing straight after
    // the create sees its steps running and no instant they ended at.
    let case = "the steps of an outstanding build";
    let page = step_page(&router, case, &run, &[]).await;
    let listed = entries(case, &page);
    assert_eq!(
        listed.len(),
        2,
        "case {case:?}: expected one entry per declared step, got {page}"
    );
    for entry in &listed {
        assert_eq!(
            text(case, entry, "status"),
            RUNNING_STATUS,
            "case {case:?}: expected a step of an outstanding build to be running, got {entry}"
        );
        assert!(
            entry.get("endTime").is_none_or(Value::is_null),
            "case {case:?}: expected no end instant on a step that has not finished, got {entry}"
        );
    }
    // Listing REPORTS: a second listing of the same run answers the same steps, with the same
    // ids, whatever the clock has done in between.
    let again = step_page(&router, case, &run, &[]).await;
    let ids = |page: &Value| -> Vec<String> {
        entries(case, page)
            .iter()
            .map(|entry| text(case, entry, "stepExecutionId"))
            .collect()
    };
    assert_eq!(
        ids(&again),
        ids(&page),
        "case {case:?}: expected the same step instances, got {again}"
    );

    // Once the build is due to have finished, every step of it reports the terminal status the
    // build ended in, and the instant it ended at.
    let case = "the steps of a build that finished";
    wait_for_available(&router, case, &image).await;
    let page = step_page(&router, case, &run, &[]).await;
    for entry in &entries(case, &page) {
        assert_eq!(
            text(case, entry, "status"),
            COMPLETED_STATUS,
            "case {case:?}: expected a step of a finished build to be completed, got {entry}"
        );
        assert!(
            entry
                .get("endTime")
                .and_then(Value::as_str)
                .is_some_and(|instant| !instant.is_empty()),
            "case {case:?}: expected the instant the step finished, got {entry}"
        );
    }
}
