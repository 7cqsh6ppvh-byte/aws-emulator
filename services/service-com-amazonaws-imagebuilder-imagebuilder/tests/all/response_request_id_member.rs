// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the `requestId` member every response of this service names the
//! request it answered in.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door, the modelled-constraint walk and the handlers —
//! so what is asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: Image Builder names the request a response answers in a TOP-LEVEL
//! `requestId` member of the response BODY, whatever the operation and whichever way the call
//! went — a success as much as a failure — and the member is reported once, by a non-empty id
//! of its own per response. The member belongs to this service's response envelope rather
//! than to any one shape: most of this model's output structures declare it (`requestId`, a
//! `NonEmptyString` of `len 1..1024` —
//! `smithy_query(query="operation",operation="ListComponents")`), the newer ones declare it
//! nowhere (`smithy_query(query="operation",operation="CreateWorkflow,DeleteWorkflow,\
//! GetWorkflow,ListWorkflows,ListWorkflowBuildVersions,ListWaitingWorkflowSteps,\
//! ListTagsForResource")` report no such member on any of their outputs), and no error shape
//! of the model declares it at all — yet every answer carries it.
//!
//! The rows span what the rule generalises over: whether the operation's own output structure
//! declares the member or not, which HTTP method the call takes (PUT, DELETE, GET, POST),
//! where its parameters ride (a body, a query parameter, a path label), and what kind of
//! answer it is (a create's echo, a delete's echo, a read's nested structure, a listing's page
//! of entries, an empty listing, a map of tags). The one answer that carries NO CONTENT — the
//! members-less tag mutations' `204` — is covered on its own: a body that does not exist
//! carries no member, and is left exactly as it was framed.

use std::sync::Arc;

use serde_json::{json, Value};
// The FORM of a request id is stated once for every emulated service, beside the mint
// itself, so this suite reads it from there rather than restating it.
use service_common::query_error_envelope::is_request_id;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every case signs for; the ARNs it builds carry it.
const REGION: &str = "us-west-2";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The member every response names the request it answers in.
const REQUEST_ID: &str = "requestId";

/// A workflow document declaring one step: the steps are the process Image Builder runs, so
/// this is the smallest document this service accepts.
const WORKFLOW_DOCUMENT: &str = concat!(
    "name: BuildImage\n",
    "schemaVersion: 1.0\n",
    "steps:\n",
    "  - name: LaunchBuildInstance\n",
    "    action: LaunchInstance\n",
    "    onFailure: Abort\n",
);

/// A build component document: one `build` phase, which is all a component these cases create
/// needs.
const COMPONENT_DOCUMENT: &str = concat!(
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

/// A request signed for `imagebuilder` in [`REGION`] — the signal the router routes on and the
/// handlers read the Region from.
fn request(method: &str, uri: &str, body: Option<&Value>) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{REGION}/imagebuilder/\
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
    builder.body(payload).expect("a well-formed test request")
}

/// What one call answered, as a client reads it.
struct Answer {
    status: u16,
    /// The body as the client receives it, so a member reported twice is caught rather than
    /// parsed down to one.
    text: String,
    /// The parsed body, or `Value::Null` for an answer that carries no body at all.
    body: Value,
}

impl Answer {
    /// How many times the body spells the member this service names the request in.
    fn request_id_members(&self) -> usize {
        self.text.matches(r#""requestId""#).count()
    }

    /// The id the body names the request by, or the empty string when it names none.
    fn request_id(&self) -> &str {
        self.body
            .get(REQUEST_ID)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// Call the emulator and read the answer.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<&Value>) -> Answer {
    let response = router.dispatch(request(method, uri, body)).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let text = String::from_utf8_lossy(&raw).to_string();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    Answer { status, text, body }
}

/// Percent-encode one path segment, as an AWS SDK encodes a NON-greedy `@httpLabel`: the `:`
/// and `/` of an ARN travel as `%3A` and `%2F`, so the whole ARN stays ONE segment.
fn encode_label(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// `CreateWorkflow` for `name` at `version`, answering the build version ARN it minted.
async fn given_workflow(router: &MultiServiceRouter, name: &str, version: &str) -> String {
    let answered = call(
        router,
        "PUT",
        "/CreateWorkflow",
        Some(&json!({
            "name": name,
            "semanticVersion": version,
            "type": "BUILD",
            "clientToken": format!("token-{name}"),
            "data": WORKFLOW_DOCUMENT,
        })),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "setup: expected the create of {name:?} to be accepted, got {} with {}",
        answered.status, answered.text
    );
    answered
        .body
        .get("workflowBuildVersionArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: expected a workflow ARN in {}", answered.text))
        .to_string()
}

/// `CreateComponent` for `name`, carrying one tag, answering the build version ARN it minted.
async fn given_component(router: &MultiServiceRouter, name: &str) -> String {
    let answered = call(
        router,
        "PUT",
        "/CreateComponent",
        Some(&json!({
            "name": name,
            "semanticVersion": "1.0.0",
            "platform": "Linux",
            "clientToken": format!("token-{name}"),
            "tags": { "suite": "response-request-id" },
            "data": COMPONENT_DOCUMENT,
        })),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "setup: expected the create of {name:?} to be accepted, got {} with {}",
        answered.status, answered.text
    );
    answered
        .body
        .get("componentBuildVersionArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: expected a component ARN in {}", answered.text))
        .to_string()
}

/// One row of the table: a call this service answers, and a member its answer must still
/// carry beside the id.
struct Row {
    /// What this row is, named in every assertion it makes.
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    /// A member the answer carries of its own, which naming the request must leave alone.
    carries: &'static str,
}

#[tokio::test]
async fn every_success_names_the_request_it_answers_in_its_body() {
    let router = emulator();

    let workflow = given_workflow(&router, "Request Id Flow", "1.0.0").await;
    let doomed = given_workflow(&router, "Request Id Doomed Flow", "2.4.0").await;
    let component = given_component(&router, "Request Id Component").await;
    let version_arn =
        format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:workflow/build/request-id-flow/1.0.0");

    let rows: Vec<Row> = vec![
        // The two workflow mutations, whose output structures declare no such member.
        Row {
            case: "a workflow create, whose output models no requestId",
            method: "PUT",
            uri: "/CreateWorkflow".to_string(),
            body: Some(json!({
                "name": "Request Id Created Flow",
                "semanticVersion": "3.1.4",
                "type": "TEST",
                "clientToken": "token-request-id-created-flow",
                "data": WORKFLOW_DOCUMENT,
            })),
            carries: "workflowBuildVersionArn",
        },
        Row {
            case: "a workflow delete, whose output models no requestId",
            method: "DELETE",
            uri: format!("/DeleteWorkflow?workflowBuildVersionArn={doomed}"),
            body: None,
            carries: "workflowBuildVersionArn",
        },
        // A read, whose answer is a nested structure.
        Row {
            case: "a workflow read",
            method: "GET",
            uri: format!("/GetWorkflow?workflowBuildVersionArn={workflow}"),
            body: None,
            carries: "workflow",
        },
        // Listings: a page of entries, a page of one name's builds, and an empty page.
        Row {
            case: "a workflow listing",
            method: "POST",
            uri: "/ListWorkflows".to_string(),
            body: Some(json!({})),
            carries: "workflowVersionList",
        },
        Row {
            case: "a build-version listing of one workflow version",
            method: "POST",
            uri: "/ListWorkflowBuildVersions".to_string(),
            body: Some(json!({ "workflowVersionArn": version_arn })),
            carries: "workflowSummaryList",
        },
        Row {
            case: "a listing of the waiting workflow steps, of which there are none",
            method: "POST",
            uri: "/ListWaitingWorkflowSteps".to_string(),
            body: Some(json!({})),
            carries: "steps",
        },
        // A map of tags, read through a path label.
        Row {
            case: "a tag listing, read through a path label",
            method: "GET",
            uri: format!("/tags/{}", encode_label(&component)),
            body: None,
            carries: "tags",
        },
        // The other half of the rule: an operation whose own output structure DECLARES the
        // member, whose handler reports it and whose report is left exactly as written.
        Row {
            case: "a component create, whose output models requestId",
            method: "PUT",
            uri: "/CreateComponent".to_string(),
            body: Some(json!({
                "name": "Request Id Created Component",
                "semanticVersion": "1.2.3",
                "platform": "Linux",
                "clientToken": "token-request-id-created-component",
                "data": COMPONENT_DOCUMENT,
            })),
            carries: "componentBuildVersionArn",
        },
        Row {
            case: "a component read, whose output models requestId",
            method: "GET",
            uri: format!("/GetComponent?componentBuildVersionArn={component}"),
            body: None,
            carries: "component",
        },
        Row {
            case: "a component listing, whose output models requestId",
            method: "POST",
            uri: "/ListComponents".to_string(),
            body: Some(json!({})),
            carries: "componentVersionList",
        },
    ];

    let mut seen: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let answered = call(&router, row.method, &row.uri, row.body.as_ref()).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            answered.status, answered.text
        );
        let reported = answered.request_id();
        assert!(
            is_request_id(reported),
            "case {case:?}: expected the answer to name the request it answers, got {reported:?} \
             in {}",
            answered.text
        );
        assert_eq!(
            answered.request_id_members(),
            1,
            "case {case:?}: expected exactly one requestId member, got {}",
            answered.text
        );
        assert!(
            !seen.contains(&reported.to_string()),
            "case {case:?}: expected an id of its own, got {reported:?}, already answered to \
             another request"
        );
        assert!(
            answered.body.get(row.carries).is_some(),
            "case {case:?}: expected the answer to carry its own {:?} beside the id, got {}",
            row.carries,
            answered.text
        );
        // The member is reported whether or not the output structure declares it, which is
        // the point of the rule: a client reads it the same way either way.
        assert!(
            matches!(answered.body, Value::Object(_)),
            "case {case:?}: expected a JSON object carrying the member, got {}",
            answered.text
        );
        seen.push(reported.to_string());
    }

    // The create a row made is readable back through the implemented reader, so the member
    // named beside the resource did not displace the resource itself.
    let created = format!(
        "arn:aws:imagebuilder:{REGION}:{ACCOUNT}:workflow/test/request-id-created-flow/3.1.4/1"
    );
    let case = "the workflow a row created, read back";
    let answered = call(
        &router,
        "GET",
        &format!("/GetWorkflow?workflowBuildVersionArn={created}"),
        None,
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200, got {} with {}",
        answered.status, answered.text
    );
    let reached = answered
        .body
        .pointer("/workflow/arn")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        reached, created,
        "case {case:?}: expected the created workflow under {created:?}, got {}",
        answered.text
    );
    assert!(
        is_request_id(answered.request_id()),
        "case {case:?}: expected the read to name the request it answers, got {}",
        answered.text
    );
}

#[tokio::test]
async fn a_failure_of_an_operation_whose_output_models_no_request_id_names_the_request_too() {
    let router = emulator();
    let absent =
        format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:workflow/build/request-id-absent/1.0.0/1");

    // (case, the method, the URI) — a read and a delete of a workflow nothing created, so the
    // same operations whose SUCCESS carries no modelled member are driven into their refusal.
    for (case, method, uri) in [
        (
            "a read of a workflow nothing created",
            "GET",
            format!("/GetWorkflow?workflowBuildVersionArn={absent}"),
        ),
        (
            "a delete of a workflow nothing created",
            "DELETE",
            format!("/DeleteWorkflow?workflowBuildVersionArn={absent}"),
        ),
    ] {
        let answered = call(&router, method, &uri, None).await;
        assert_eq!(
            answered.status, 404,
            "case {case:?}: expected HTTP 404, got {} with {}",
            answered.status, answered.text
        );
        assert!(
            is_request_id(answered.request_id()),
            "case {case:?}: expected the refusal to name the request it answers, got {}",
            answered.text
        );
        assert_eq!(
            answered.request_id_members(),
            1,
            "case {case:?}: expected exactly one requestId member, got {}",
            answered.text
        );
    }
}

#[tokio::test]
async fn an_answer_that_carries_no_content_names_the_request_nowhere() {
    let router = emulator();
    let component = given_component(&router, "No Content Component").await;
    let label = encode_label(&component);

    // The two members-less output structures of this model: their success carries no body at
    // all, so there is no object in it to name the request in. (case, the method, the URI)
    for (case, method, uri) in [
        (
            "a tag write, whose output structure declares no member",
            "POST",
            format!("/tags/{label}"),
        ),
        (
            "a tag removal, whose output structure declares no member",
            "DELETE",
            format!("/tags/{label}?tagKeys=suite"),
        ),
    ] {
        let body = json!({ "tags": { "suite": "response-request-id" } });
        let sent = (method == "POST").then_some(body);
        let answered = call(&router, method, &uri, sent.as_ref()).await;
        assert_eq!(
            answered.status, 204,
            "case {case:?}: expected HTTP 204, got {} with {}",
            answered.status, answered.text
        );
        assert!(
            answered.text.is_empty(),
            "case {case:?}: expected no body at all, got {}",
            answered.text
        );
        assert_eq!(
            answered.request_id_members(),
            0,
            "case {case:?}: expected no requestId member in a body that does not exist, got {}",
            answered.text
        );
    }
}
