// SPDX-License-Identifier: CC0-1.0

//! The first-class STEP FUNCTIONS subtypes of an HTTP api, driven AT THE ADDRESS THE API
//! PUBLISHES — over a real connection to the value `Api$ApiEndpoint` carries, with the
//! workflow read back out of Step Functions' own records.
//!
//! RULE: **the value an api publishes as its `ApiEndpoint` is an address THIS emulator answers
//! on — the `host:port` the socket serving that api's data plane landed on, dialled as given,
//! with the api's own id behind the reserved data-plane path — and a request made there is
//! resolved all the way to the route's integration, so an `AWS_PROXY` route naming an
//! `IntegrationSubtype` performs that action in the service that OWNS it, as a session of the
//! role its `CredentialsArn` names, and the client dialling the published value is answered
//! that action's own document or the owning service's own refusal, relayed.**
//!
//! `Api$ApiEndpoint` is "The URI of the API, of the form
//! `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically appended to this
//! URI to form a complete path to a deployed API stage" — a value whose whole purpose is that a
//! client DIALS it and appends the stage and route path to it. A published address nothing
//! answers on takes every route of the api with it, whatever the route's integration is, which
//! is why the half of each scenario that proves a subtype really drives Step Functions is
//! asserted HERE, on the wire, rather than only in process.
//!
//! Nothing asserted below is a value this gateway fills in: each answer is the document Step
//! Functions produced, and what the run came to is read back through that service's own
//! `DescribeExecution`, which is why it is mounted beside this one.
//!
//! The rows span what the rule generalises over: the subtype the route names
//! (`StepFunctions-StartExecution`, `StepFunctions-StartSyncExecution`,
//! `StepFunctions-StopExecution`), where each mapped parameter comes from (the posted body, a
//! member selected out of it, a header, a path variable, a query-string parameter, a static
//! value), the bytes posted (a non-ASCII document, a nested member, the empty document),
//! the outcome the workflow reaches (succeeded, failed, aborted), and whether the integration's
//! role holds the action at all.
//!
//! What the owning suites pin and this one does not restate: the whole mapping-expression
//! catalogue and the per-subtype refusals in process
//! (`http_api_step_functions_subtype.rs`), the FORM of the published value for every address
//! this emulator may be reached at (`published_endpoint_is_dialable_as_given.rs`,
//! `http_api_published_invoke_address.rs`), and what the published socket decides for a request
//! that addresses no api of it (`published_invoke_socket_front_door.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::published_invoke_socket_front_door::{
    announced_parts, request_with_body, Answered, Published,
};
use crate::query_form::form_encode;

/// The Region every request below is signed for, and so the Region the apis, roles and
/// workflows of this suite live in.
const REGION: &str = "us-east-1";

/// The access-key id standing for the account's own published credential: neither the token
/// service nor IAM holds a record of it, so every request this suite makes on its own behalf
/// speaks for the account's ambient identity.
const ACCOUNT_KEY: &str = "AKIDEMULATOR";

/// The endpoint this emulator is taken to be served at, which is what makes it publish a
/// dialable address for an api's data plane at all — a well-formed authority nothing dials: the
/// socket the api is published on binds a loopback port of its own.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The inline policy name this suite writes a role's grant under.
const INLINE_POLICY: &str = "inline";

/// The role every state machine below acts as, and the service principal it trusts.
const WORKFLOW_ROLE: &str = "published-endpoint-workflow";
const STATES_PRINCIPAL: &str = "states.amazonaws.com";

/// The service principal an integration role trusts, which is the one API Gateway assumes a
/// `CredentialsArn` role as.
const GATEWAY_PRINCIPAL: &str = "apigateway.amazonaws.com";

/// The three `IntegrationSubtype` values under test, exactly as
/// `Integration$IntegrationSubtype` spells the action each names.
const START_EXECUTION: &str = "StepFunctions-StartExecution";
const START_SYNC_EXECUTION: &str = "StepFunctions-StartSyncExecution";
const STOP_EXECUTION: &str = "StepFunctions-StopExecution";

/// The IAM actions a statement on an integration role names for them
/// (`<arnNamespace>:<OperationName>`).
const START_EXECUTION_ACTION: &str = "states:StartExecution";
const START_SYNC_EXECUTION_ACTION: &str = "states:StartSyncExecution";
const STOP_EXECUTION_ACTION: &str = "states:StopExecution";

/// A definition whose single `Pass` state passes its input straight through, so the output of a
/// run is the input it ran on.
const ECHO_DEFINITION: &str = r#"{"StartAt":"Echo","States":{"Echo":{"Type":"Pass","End":true}}}"#;

/// A definition whose single `Fail` state ends the run with the error and cause it names.
const FAIL_DEFINITION: &str = r#"{"StartAt":"Boom","States":{"Boom":{"Type":"Fail",
    "Error":"OrderRejected","Cause":"the order was rejected"}}}"#;

/// The error and cause [`FAIL_DEFINITION`] ends with.
const FAIL_ERROR: &str = "OrderRejected";
const FAIL_CAUSE: &str = "the order was rejected";

/// A definition whose `Wait` state holds a run far longer than any test takes, so a run of it is
/// still `RUNNING` when a route is asked to stop it.
const HOLD_DEFINITION: &str = r#"{"StartAt":"Hold","States":{
    "Hold":{"Type":"Wait","Seconds":600,"Next":"Done"},
    "Done":{"Type":"Pass","End":true}}}"#;

/// The status and media type a performed action's document is answered under.
const PERFORMED: u16 = 200;
const JSON_MEDIA_TYPE: &str = "application/json";

/// The status Step Functions answers every client refusal under, which is what a relayed
/// refusal carries.
const CLIENT_REFUSAL: u16 = 400;

/// The errors Step Functions names for the refusals this suite drives: the AWS-common
/// authorization refusal, and the read of an execution nothing started (`DescribeExecution`
/// lists `ExecutionDoesNotExist`).
const ACCESS_DENIED: &str = "AccessDeniedException";
const EXECUTION_DOES_NOT_EXIST: &str = "ExecutionDoesNotExist";

/// The member a relayed refusal names the error SHAPE under, and the one Step Functions' own
/// error shapes state their detail text in: `message`, the member every error shape of that
/// model declares — a refusal relayed by this gateway is that service's own document, so the
/// member is the one that service wrote.
const SHAPE_MEMBER: &str = "__type";
const DETAIL_MEMBER: &str = "message";

/// The media type Step Functions states a document under, which is the media type a relayed
/// refusal of one of its actions carries: this emulator serves that api as `awsJson1_0`.
const SFN_MEDIA_TYPE: &str = "application/x-amz-json-1.0";

/// The statuses Step Functions reports for a run that has not finished, one a `StopExecution`
/// ended, and one that ran to the end.
const RUNNING: &str = "RUNNING";
const ABORTED: &str = "ABORTED";
const SUCCEEDED: &str = "SUCCEEDED";

/// The reserved stage "that serves an api's root", reached with no stage segment at all — so
/// the invoke URL is the published value with the route path appended.
const ROOT_STAGE: &str = "$default";

/// How long a poll waits for a STANDARD run to reach a terminal status, and how long one turn
/// of it waits before looking again.
///
/// Generous on purpose: what is waited for is the CONDITION (a status that is no longer
/// `RUNNING`), re-read until it holds, so a slow or loaded host only takes more turns of the
/// loop and the budget is never what a case asserts.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// This service, Step Functions, IAM and the token service over ONE shared engine, as
/// `core/router/src/lib.rs` mounts them, with this emulator taken to be SERVED on a port — which
/// is what makes an api publish a socket of its own rather than the endpoint a request arrived
/// at.
struct Emulator {
    router: MultiServiceRouter,
}

/// The media type an answer read off the published address states for its body, or the empty
/// string when it stated none.
///
/// The answer itself is the shape the ONE raw HTTP/1.1 client of these addresses reads
/// (`published_invoke_socket_front_door::Answered`), so no suite reads one differently from
/// another; what is added here is the one field every case below asserts.
fn media_type(answered: &Answered) -> &str {
    answered.field("content-type").unwrap_or_default()
}

impl Emulator {
    fn served() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: the `Authorization` header carries only the credential scope,
        // which is where a service reads the Region and the caller's access key id. The
        // INTEGRATION's own call is signed by this emulator, with the session it minted.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                engine,
            ),
        );
        router.set_url_base(EndpointUrl::parse(SERVED_AT).expect("a well-formed endpoint"));
        Self { router }
    }

    /// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
    /// request. The signature is never checked here.
    fn authorization(service: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{REGION}/{service}/\
             aws4_request, SignedHeaders=host, Signature=not-verified"
        )
    }

    /// One Step Functions call (`awsJson1_0`, `AWSStepFunctions.<Operation>`), as its status and
    /// parsed body.
    async fn sfn(&self, operation: &str, body: &Value) -> (u16, Value) {
        let host = format!("states.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", host)
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("AWSStepFunctions.{operation}"))
            .header("authorization", Self::authorization("states"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, parsed(&response.into_body()))
    }

    /// One Step Functions call that must be served.
    async fn sfn_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, answered) = self.sfn(operation, body).await;
        assert_eq!(
            status, PERFORMED,
            "case {case:?}: expected {operation} to succeed, got {status} with {answered}"
        );
        answered
    }

    /// One awsQuery call to IAM, as the account's own credential, which must be served.
    async fn iam(&self, case: &str, action: &str, params: &[(&str, String)]) {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("https://iam.amazonaws.com/")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", Self::authorization("iam"))
            .body(bytes::Bytes::from(body))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let answered = String::from_utf8_lossy(response.body()).to_string();
        assert_eq!(
            status, PERFORMED,
            "case {case:?}: IAM {action} must succeed, got {status} {answered}"
        );
    }

    /// One control-plane call against this service (`restJson1` under `/v2`), as its status and
    /// parsed body. Addressed at this service's own AWS host, which is a caller that resolves
    /// AWS's own hostnames: what the api publishes is settled by the socket it is served on and
    /// not by the host this call carried.
    async fn control(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(value.to_string()),
            None => bytes::Bytes::new(),
        };
        let host = format!("apigateway.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{uri}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header("authorization", Self::authorization("apigateway"))
            .body(payload)
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, parsed(&response.into_body()))
    }

    /// A role trusting `principal`, carrying `statements` as its inline identity policy —
    /// written with IAM's own operations, so the role a session is minted of is the record
    /// `iam:CreateRole` wrote. Answers its ARN.
    async fn role(
        &self,
        case: &str,
        name: &str,
        principal: &str,
        statements: Option<Value>,
    ) -> String {
        let trust = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": principal},
                "Action": "sts:AssumeRole",
            }],
        });
        self.iam(
            case,
            "CreateRole",
            &[
                ("RoleName", name.to_string()),
                ("AssumeRolePolicyDocument", trust.to_string()),
            ],
        )
        .await;
        if let Some(statements) = statements {
            let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
            self.iam(
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", name.to_string()),
                    ("PolicyName", INLINE_POLICY.to_string()),
                    ("PolicyDocument", document),
                ],
            )
            .await;
        }
        role_arn(name)
    }

    /// The role every state machine of a case acts as, created once per emulator.
    async fn workflow_role(&self, case: &str) -> String {
        self.role(case, WORKFLOW_ROLE, STATES_PRINCIPAL, None).await
    }

    /// A state machine of `kind` carrying `definition`, acting as `role`; answers its ARN.
    async fn state_machine(
        &self,
        case: &str,
        name: &str,
        kind: &str,
        definition: &str,
        role: &str,
    ) -> String {
        let created = self
            .sfn_ok(
                case,
                "CreateStateMachine",
                &json!({
                    "name": name,
                    "definition": definition,
                    "roleArn": role,
                    "type": kind,
                }),
            )
            .await;
        created["stateMachineArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no stateMachineArn in {created}"))
            .to_string()
    }

    /// An api carrying one integration per `(route key, integration)` pair and the stage that
    /// serves its root, with auto-deploy on; answers the address it PUBLISHED, split as a client
    /// that dials it addresses it.
    ///
    /// The split also holds the published value to the rule: a `host:port` on the interface the
    /// core binds, with the api's own id behind the reserved data-plane path
    /// (`published_invoke_socket_front_door::announced_parts`, the one reading of an announced
    /// address every suite that dials one shares).
    async fn api(&self, case: &str, routes: &[(String, Value)]) -> Published {
        let (status, api) = self
            .control(
                "POST",
                "/v2/apis",
                Some(json!({ "name": "workflow-api", "protocolType": "HTTP" })),
            )
            .await;
        assert_eq!(status, 201, "case {case:?}: CreateApi answered {status} {api}");
        let api_id = api["apiId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no apiId in {api}"))
            .to_string();
        let announced = api["apiEndpoint"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no apiEndpoint in {api}"))
            .to_string();
        for (route_key, integration) in routes {
            let (status, created) = self
                .control(
                    "POST",
                    &format!("/v2/apis/{api_id}/integrations"),
                    Some(integration.clone()),
                )
                .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateIntegration answered {status} {created}"
            );
            let integration_id = created["integrationId"].as_str().unwrap_or_default();
            // The subtype must read back: it is what decides which action the route performs.
            assert_eq!(
                created["integrationSubtype"],
                integration["integrationSubtype"],
                "case {case:?}: expected the subtype to be recorded, got {created}"
            );
            let (status, route) = self
                .control(
                    "POST",
                    &format!("/v2/apis/{api_id}/routes"),
                    Some(json!({
                        "routeKey": route_key,
                        "target": format!("integrations/{integration_id}"),
                    })),
                )
                .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateRoute answered {status} {route}"
            );
        }
        let (status, stage) = self
            .control(
                "POST",
                &format!("/v2/apis/{api_id}/stages"),
                Some(json!({ "stageName": ROOT_STAGE, "autoDeploy": true })),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateStage answered {status} {stage}"
        );
        let (authority, base) = announced_parts(case, &api_id, &announced);
        Published {
            api_id,
            authority,
            base,
        }
    }

    /// The execution `execution_arn` names, read back through Step Functions' own
    /// `DescribeExecution` once the run has reached a terminal status.
    ///
    /// The wait is for the CONDITION: the record is re-read until its status is no longer
    /// `RUNNING`, or until a deadline far beyond any span this emulator owes the transition has
    /// passed.
    async fn settled(&self, case: &str, execution_arn: &str) -> Value {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let described = self
                .sfn_ok(
                    case,
                    "DescribeExecution",
                    &json!({ "executionArn": execution_arn }),
                )
                .await;
            if described["status"] != json!(RUNNING) {
                return described;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {execution_arn} to reach a terminal status, got \
                 {described}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// One request written straight onto the address the api PUBLISHED, with the answer read back
/// as it goes out.
///
/// The target is the published value with the route path appended — the composition
/// `Api$ApiEndpoint` documents, the stage that serves the api's root being reached with no stage
/// segment at all — so what is exercised is the address a client was handed, not a path this
/// test invented. The connection, the request bytes and the reading of the answer are the ONE
/// raw HTTP/1.1 client every suite that drives one of this service's core-owned addresses
/// shares (`published_invoke_socket_front_door::request_with_body`), so none of them can read an
/// answer differently from another. No credential is sent: the routes below carry the default
/// `AuthorizationType` of `NONE`.
async fn posted(
    case: &str,
    published: &Published,
    path: &str,
    headers: &[(String, String)],
    body: &str,
) -> Answered {
    let mut fields: Vec<(&str, &str)> = vec![("content-type", JSON_MEDIA_TYPE)];
    fields.extend(
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
    );
    request_with_body(
        case,
        &published.authority,
        "POST",
        &format!("{}{path}", published.base),
        &published.authority,
        &fields,
        body,
    )
    .await
}

/// [`posted`], with no field beyond the ones every request here carries.
async fn post(case: &str, published: &Published, path: &str, body: &str) -> Answered {
    posted(case, published, path, &[], body).await
}

/// One response body as the JSON it is, or the text it is for a body that is not JSON.
fn parsed(body: &[u8]) -> Value {
    if body.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(body).to_string()))
}

/// The ARN of the role `name`, as IAM holds it.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// The ARN Step Functions gives one execution of a STANDARD state machine, spelled by the owner
/// of that form rather than by a second copy of it here.
fn standard_execution_arn(machine: &str, execution: &str) -> String {
    service_com_amazonaws_sfn_awsstepfunctions::state::execution_arn(REGION, machine, execution)
}

/// The integration a route below carries: the first-class subtype `subtype`, performed under
/// `credentials_arn`, with `request_parameters` mapping the action's parameters.
fn subtype_integration(subtype: &str, credentials_arn: &str, request_parameters: Value) -> Value {
    json!({
        "integrationType": "AWS_PROXY",
        "integrationSubtype": subtype,
        "payloadFormatVersion": "1.0",
        "credentialsArn": credentials_arn,
        "requestParameters": request_parameters,
    })
}

/// A statement granting `action` on every resource, which is what an integration's role needs to
/// perform the action the subtype names.
fn grant(action: &str) -> Value {
    json!([{ "Effect": "Allow", "Action": action, "Resource": "*" }])
}

/// The JSON document the string member `member` of `body` carries.
fn document(case: &str, body: &Value, member: &str) -> Value {
    let text = body
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member:?} in {body}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case:?}: expected {member:?} to be JSON: {error}"))
}

/// Assert `answered` is an action's own document: the status and the media type a performed
/// action is relayed under.
fn assert_performed(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status,
        PERFORMED,
        "case {case:?}: expected the action's own answer at the published address, got {answered:?}"
    );
    assert_eq!(
        media_type(answered),
        JSON_MEDIA_TYPE,
        "case {case:?}: expected {JSON_MEDIA_TYPE:?}, got {answered:?}"
    );
}

/// RULE at the published address, for `StepFunctions-StartExecution`: a POST to the value the
/// api published starts a run of the state machine the route's `RequestParameters` map, named and
/// fed by that same mapping, and answers that action's own document — so the run the client's
/// `executionArn` names is one Step Functions itself holds, with the posted bytes as its input.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_execution_subtype_route_starts_the_posted_run_at_the_published_address() {
    /// One case: the route, the request made to it, the parameters the integration maps, the
    /// execution name the mapping names, and the input the run must have been given.
    struct Row {
        case: &'static str,
        route_key: &'static str,
        path: &'static str,
        headers: &'static [(&'static str, &'static str)],
        body: &'static str,
        parameters: fn(&str) -> Value,
        name: &'static str,
        input: &'static str,
    }
    // Rows differ along WHERE each parameter comes from and WHAT the posted body carries: a
    // header-named run over a non-ASCII JSON body, a statically named run over a member selected
    // out of the body, and a run named from a path variable over an empty document.
    let rows: &[Row] = &[
        Row {
            case: "the name from a header and the whole posted body as the input",
            route_key: "POST /start",
            path: "/start",
            headers: &[("x-execution-name", "run-from-header")],
            body: r#"{"orderId":"o-1","lines":[1,2,3],"note":"café","amount":42.5}"#,
            parameters: |machine| {
                json!({
                    "StateMachineArn": machine,
                    "Name": "$request.header.x-execution-name",
                    "Input": "$request.body",
                })
            },
            name: "run-from-header",
            input: r#"{"orderId":"o-1","lines":[1,2,3],"note":"café","amount":42.5}"#,
        },
        Row {
            case: "a static name and a member of the posted body as the input",
            route_key: "POST /invoices",
            path: "/invoices",
            headers: &[],
            body: r#"{"kind":"raised","payload":{"total":12,"tags":["a","b"]}}"#,
            parameters: |machine| {
                json!({
                    "StateMachineArn": machine,
                    "Name": "fixed-run",
                    "Input": "$request.body.payload",
                })
            },
            name: "fixed-run",
            input: r#"{"total":12,"tags":["a","b"]}"#,
        },
        Row {
            case: "a name from a path variable and an empty document as the input",
            route_key: "POST /shipments/{label}",
            path: "/shipments/run-7",
            headers: &[],
            body: "{}",
            parameters: |machine| {
                json!({
                    "StateMachineArn": machine,
                    "Name": "$request.path.label",
                    "Input": "$request.body",
                })
            },
            name: "run-7",
            input: "{}",
        },
    ];

    let case = "an api whose start-execution routes are driven at the address it published";
    let machine = "orders";
    let emulator = Emulator::served();
    let workflow = emulator.workflow_role(case).await;
    let machine_arn = emulator
        .state_machine(case, machine, "STANDARD", ECHO_DEFINITION, &workflow)
        .await;
    let role = emulator
        .role(
            case,
            "apigateway-may-start",
            GATEWAY_PRINCIPAL,
            Some(grant(START_EXECUTION_ACTION)),
        )
        .await;
    let routes: Vec<(String, Value)> = rows
        .iter()
        .map(|row| {
            (
                row.route_key.to_string(),
                subtype_integration(START_EXECUTION, &role, (row.parameters)(&machine_arn)),
            )
        })
        .collect();
    let published = emulator.api(case, &routes).await;

    for row in rows {
        let case = row.case;
        let headers: Vec<(String, String)> = row
            .headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let answered = posted(case, &published, row.path, &headers, row.body).await;
        assert_performed(case, &answered);
        let answer = answered.json();
        let execution_arn = standard_execution_arn(machine, row.name);
        assert_eq!(
            answer["executionArn"],
            json!(execution_arn),
            "case {case:?}: expected the run the mapping named, got {answered:?}"
        );
        assert!(
            answer["startDate"].is_number(),
            "case {case:?}: expected the startDate the action answered, got {answered:?}"
        );
        // What Step Functions itself holds for that run: the input is the bytes posted to the
        // published address, as the mapping selected them.
        let described = emulator
            .sfn_ok(
                case,
                "DescribeExecution",
                &json!({ "executionArn": execution_arn }),
            )
            .await;
        let expected: Value = serde_json::from_str(row.input)
            .unwrap_or_else(|error| panic!("case {case:?}: the input must be JSON: {error}"));
        assert_eq!(
            document(case, &described, "input"),
            expected,
            "case {case:?}: expected the posted body as the run's input, got {described}"
        );
        assert_eq!(
            described["stateMachineArn"],
            json!(machine_arn),
            "case {case:?}: expected the run to belong to the mapped state machine, got \
             {described}"
        );
        let settled = emulator.settled(case, &execution_arn).await;
        assert_eq!(
            settled["status"],
            json!(SUCCEEDED),
            "case {case:?}: expected the run to have run, got {settled}"
        );
    }
}

/// RULE at the published address, for `StepFunctions-StartSyncExecution`: a POST to the value the
/// api published answers the SYNCHRONOUS start's own document — what the Express run came to —
/// so the client dialling that address receives the state machine's own output, or the error and
/// cause a failing run ended with.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_sync_execution_subtype_route_answers_the_runs_output_at_the_published_address() {
    /// One case: the Express workflow the route starts, and the terminal outcome the answer must
    /// state.
    struct Row {
        case: &'static str,
        machine: &'static str,
        definition: &'static str,
        route_key: &'static str,
        path: &'static str,
        body: &'static str,
        status: &'static str,
        output: Option<&'static str>,
        error: Option<&'static str>,
        cause: Option<&'static str>,
    }
    // Rows differ along the OUTCOME the walk reaches: a run that succeeds, whose output is the
    // document posted to the published address, and one that fails with an error and a cause.
    let rows: &[Row] = &[
        Row {
            case: "a run that succeeds, whose output is the posted document",
            machine: "priced-orders",
            definition: ECHO_DEFINITION,
            route_key: "POST /sync",
            path: "/sync",
            body: r#"{"orderId":"o-2","note":"café","amount":42.5}"#,
            status: SUCCEEDED,
            output: Some(r#"{"orderId":"o-2","note":"café","amount":42.5}"#),
            error: None,
            cause: None,
        },
        Row {
            case: "a run that fails",
            machine: "rejected-orders",
            definition: FAIL_DEFINITION,
            route_key: "POST /sync-rejected",
            path: "/sync-rejected",
            body: r#"{"orderId":"o-3"}"#,
            status: "FAILED",
            output: None,
            error: Some(FAIL_ERROR),
            cause: Some(FAIL_CAUSE),
        },
    ];

    let case = "an api whose synchronous routes are driven at the address it published";
    let emulator = Emulator::served();
    let workflow = emulator.workflow_role(case).await;
    let role = emulator
        .role(
            case,
            "apigateway-may-start-sync",
            GATEWAY_PRINCIPAL,
            Some(grant(START_SYNC_EXECUTION_ACTION)),
        )
        .await;
    let mut routes: Vec<(String, Value)> = Vec::new();
    let mut machine_arns: Vec<String> = Vec::new();
    for row in rows {
        let machine_arn = emulator
            .state_machine(case, row.machine, "EXPRESS", row.definition, &workflow)
            .await;
        routes.push((
            row.route_key.to_string(),
            subtype_integration(
                START_SYNC_EXECUTION,
                &role,
                json!({
                    "StateMachineArn": machine_arn,
                    "Name": "$request.header.x-execution-name",
                    "Input": "$request.body",
                }),
            ),
        ));
        machine_arns.push(machine_arn);
    }
    let published = emulator.api(case, &routes).await;

    for (row, machine_arn) in rows.iter().zip(&machine_arns) {
        let case = row.case;
        let headers = vec![("x-execution-name".to_string(), "sync-run".to_string())];
        let answered = posted(case, &published, row.path, &headers, row.body).await;
        // "StartSyncExecution will return a 200 OK response, even if your execution fails": the
        // gateway relays the action's own answer, so a failed run is a 200 too.
        assert_performed(case, &answered);
        let answer = answered.json();
        assert_eq!(
            answer["status"],
            json!(row.status),
            "case {case:?}: expected the run's terminal status, got {answered:?}"
        );
        assert_eq!(
            answer["input"],
            json!(row.body),
            "case {case:?}: expected the posted body as the run's input, got {answered:?}"
        );
        assert_eq!(
            answer["stateMachineArn"],
            json!(machine_arn),
            "case {case:?}: expected the run to belong to the mapped state machine, got {answered:?}"
        );
        for (member, expected) in [("error", row.error), ("cause", row.cause)] {
            assert_eq!(
                answer.get(member).and_then(Value::as_str),
                expected,
                "case {case:?}: expected {member:?} to be {expected:?}, got {answered:?}"
            );
        }
        match row.output {
            Some(output) => {
                let expected: Value = serde_json::from_str(output).unwrap_or_else(|error| {
                    panic!("case {case:?}: the output must be JSON: {error}")
                });
                assert_eq!(
                    document(case, &answer, "output"),
                    expected,
                    "case {case:?}: expected the state machine's own output, got {answered:?}"
                );
            }
            None => assert!(
                answer.get("output").is_none_or(Value::is_null),
                "case {case:?}: expected no output for a failed run, got {answered:?}"
            ),
        }
    }
}

/// RULE at the published address, for `StepFunctions-StopExecution`: a POST to the value the api
/// published stops the execution the route's `RequestParameters` map — with the error and cause
/// that mapping names recorded on the run — and a role that does not hold the action stops
/// nothing, the caller being told Step Functions' own refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_execution_subtype_route_aborts_the_named_run_at_the_published_address() {
    /// One case: the run the route is asked to stop, where the mapping takes each parameter
    /// from, the request made to the route, whether its role may stop a run, and what the run
    /// must look like afterwards.
    struct Row {
        case: &'static str,
        run: &'static str,
        route_key: &'static str,
        path: &'static str,
        /// The parameters the integration maps, as a function of the running execution's ARN.
        parameters: fn(&str) -> Value,
        /// Whether the client names the run in the `x-execution-arn` field of its request.
        names_the_run_in_a_header: bool,
        /// Whether the client names the run in the `exec` query-string parameter.
        names_the_run_in_the_query: bool,
        headers: &'static [(&'static str, &'static str)],
        granted: bool,
        /// The `error` and `cause` the stopped run must then report, when the mapping named
        /// them.
        recorded: Option<(&'static str, &'static str)>,
    }
    // Rows differ along WHERE the mapping takes the run and the stop's own members from — a
    // static value, a header beside a static cause, a query-string parameter the client sent —
    // and along whether the role holds the action at all.
    let rows: &[Row] = &[
        Row {
            case: "the run named by a static value",
            run: "held-static",
            route_key: "POST /stop/static",
            path: "/stop/static",
            parameters: |execution| json!({ "ExecutionArn": execution }),
            names_the_run_in_a_header: false,
            names_the_run_in_the_query: false,
            headers: &[],
            granted: true,
            recorded: None,
        },
        Row {
            case: "the run named by a header, with an error and a cause mapped beside it",
            run: "held-mapped",
            route_key: "POST /stop/mapped",
            path: "/stop/mapped",
            parameters: |_execution| {
                json!({
                    "ExecutionArn": "$request.header.x-execution-arn",
                    "Error": "$request.header.x-error",
                    "Cause": "the client asked for it",
                })
            },
            names_the_run_in_a_header: true,
            names_the_run_in_the_query: false,
            headers: &[("x-error", "ClientAborted")],
            granted: true,
            recorded: Some(("ClientAborted", "the client asked for it")),
        },
        Row {
            case: "the run named by a query-string parameter",
            run: "held-query",
            route_key: "POST /stop/query",
            path: "/stop/query",
            parameters: |_execution| json!({ "ExecutionArn": "$request.querystring.exec" }),
            names_the_run_in_a_header: false,
            names_the_run_in_the_query: true,
            headers: &[],
            granted: true,
            recorded: None,
        },
        Row {
            case: "a role that does not hold the action",
            run: "held-refused",
            route_key: "POST /stop/refused",
            path: "/stop/refused",
            parameters: |execution| json!({ "ExecutionArn": execution }),
            names_the_run_in_a_header: false,
            names_the_run_in_the_query: false,
            headers: &[],
            granted: false,
            recorded: None,
        },
    ];

    let case = "an api whose stop routes are driven at the address it published";
    let emulator = Emulator::served();
    let workflow = emulator.workflow_role(case).await;
    let machine_arn = emulator
        .state_machine(case, "held-orders", "STANDARD", HOLD_DEFINITION, &workflow)
        .await;
    let may_stop = emulator
        .role(
            case,
            "apigateway-may-stop",
            GATEWAY_PRINCIPAL,
            Some(grant(STOP_EXECUTION_ACTION)),
        )
        .await;
    // The refused role holds a grant of ANOTHER action of the same service, so what refuses the
    // call is the missing permission and not a role nothing is known about.
    let may_not_stop = emulator
        .role(
            case,
            "apigateway-may-not-stop",
            GATEWAY_PRINCIPAL,
            Some(grant(START_EXECUTION_ACTION)),
        )
        .await;
    // The runs the routes are asked to stop, each started where a client starts one, so what a
    // stop acts on is a run Step Functions itself holds.
    let mut execution_arns: Vec<String> = Vec::new();
    for row in rows {
        let started = emulator
            .sfn_ok(
                case,
                "StartExecution",
                &json!({
                    "stateMachineArn": machine_arn,
                    "name": row.run,
                    "input": r#"{"n":1}"#,
                }),
            )
            .await;
        execution_arns.push(
            started["executionArn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no executionArn in {started}"))
                .to_string(),
        );
    }
    let routes: Vec<(String, Value)> = rows
        .iter()
        .zip(&execution_arns)
        .map(|(row, execution_arn)| {
            let role = if row.granted {
                &may_stop
            } else {
                &may_not_stop
            };
            (
                row.route_key.to_string(),
                subtype_integration(STOP_EXECUTION, role, (row.parameters)(execution_arn)),
            )
        })
        .collect();
    let published = emulator.api(case, &routes).await;

    for (row, execution_arn) in rows.iter().zip(&execution_arns) {
        let case = row.case;
        let mut headers: Vec<(String, String)> = row
            .headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        if row.names_the_run_in_a_header {
            headers.push(("x-execution-arn".to_string(), execution_arn.clone()));
        }
        let path = if row.names_the_run_in_the_query {
            format!("{}?exec={}", row.path, form_encode(execution_arn))
        } else {
            row.path.to_string()
        };
        let answered = posted(case, &published, &path, &headers, r#"{"n":1}"#).await;

        if !row.granted {
            // Step Functions' OWN refusal, relayed to the client that dialled the published
            // address, and the run is left as it was.
            assert_eq!(
                answered.status,
                CLIENT_REFUSAL,
                "case {case:?}: expected the service's own status, got {answered:?}"
            );
            let relayed = answered.json();
            let named = relayed[SHAPE_MEMBER].as_str().unwrap_or_default();
            assert!(
                named.ends_with(ACCESS_DENIED),
                "case {case:?}: expected the service's own {ACCESS_DENIED}, got {answered:?}"
            );
            let described = emulator
                .sfn_ok(
                    case,
                    "DescribeExecution",
                    &json!({ "executionArn": execution_arn }),
                )
                .await;
            assert_eq!(
                described["status"],
                json!(RUNNING),
                "case {case:?}: expected the run to be untouched, got {described}"
            );
            continue;
        }

        assert_performed(case, &answered);
        // The document `StopExecutionOutput` declares: the instant the run was stopped at, as
        // this wire states a timestamp.
        assert!(
            answered.json()["stopDate"].is_number(),
            "case {case:?}: expected the stopDate the action answered, got {answered:?}"
        );
        let settled = emulator.settled(case, execution_arn).await;
        assert_eq!(
            settled["status"],
            json!(ABORTED),
            "case {case:?}: expected the run to have been stopped, got {settled}"
        );
        match row.recorded {
            Some((error, cause)) => {
                assert_eq!(
                    settled["error"],
                    json!(error),
                    "case {case:?}: expected the mapped error on the run, got {settled}"
                );
                assert_eq!(
                    settled["cause"],
                    json!(cause),
                    "case {case:?}: expected the mapped cause on the run, got {settled}"
                );
            }
            None => assert!(
                settled.get("error").is_none() && settled.get("cause").is_none(),
                "case {case:?}: a stop that mapped neither must record neither, got {settled}"
            ),
        }
    }
}

/// RULE at the published address, for a route whose credentials carry no grant: Step Functions
/// decides on the integration role's own policies whether the run happens, so a POST to the
/// value the api published is answered that service's own refusal and starts nothing — while a
/// sibling route of the SAME published address whose role does hold the action keeps starting
/// runs, before and after.
#[tokio::test(flavor = "multi_thread")]
async fn a_route_whose_role_lacks_the_grant_starts_nothing_at_the_published_address() {
    let case = "a route whose role holds no start permission beside one that does";
    let machine = "orders";
    let emulator = Emulator::served();
    let workflow = emulator.workflow_role(case).await;
    let machine_arn = emulator
        .state_machine(case, machine, "STANDARD", ECHO_DEFINITION, &workflow)
        .await;
    let permitted = emulator
        .role(
            case,
            "apigateway-may-start",
            GATEWAY_PRINCIPAL,
            Some(grant(START_EXECUTION_ACTION)),
        )
        .await;
    // The refused role holds a grant of ANOTHER action of the same service, so what refuses the
    // call is the missing permission and not a role nothing is known about.
    let refused = emulator
        .role(
            case,
            "apigateway-may-not-start",
            GATEWAY_PRINCIPAL,
            Some(grant("states:DescribeExecution")),
        )
        .await;
    let parameters = |name: &str| {
        json!({
            "StateMachineArn": machine_arn,
            "Name": name,
            "Input": "$request.body",
        })
    };
    let published = emulator
        .api(
            case,
            &[
                (
                    "POST /permitted/{name}".to_string(),
                    subtype_integration(
                        START_EXECUTION,
                        &permitted,
                        parameters("$request.path.name"),
                    ),
                ),
                (
                    "POST /refused".to_string(),
                    subtype_integration(START_EXECUTION, &refused, parameters("refused-run")),
                ),
            ],
        )
        .await;
    // The api is published on an address of its own data plane, with its id in the path: the
    // front door's endpoint is not what a client was handed.
    assert_ne!(
        published.authority,
        SERVED_AT
            .split_once("://")
            .map_or(SERVED_AT, |(_scheme, rest)| rest),
        "case {case:?}: expected the api's own data-plane address, got {:?}",
        published.authority
    );
    assert!(
        published.base.ends_with(&published.api_id),
        "case {case:?}: expected the api named in the published path, got {:?}",
        published.base
    );

    // Before: the permitted route starts a run.
    let answered = post(case, &published, "/permitted/before", r#"{"n":1}"#).await;
    assert_performed(case, &answered);

    // The refused route, at the SAME published address, is answered Step Functions' own refusal.
    let answered = post(case, &published, "/refused", r#"{"n":2}"#).await;
    assert_eq!(
        answered.status,
        CLIENT_REFUSAL,
        "case {case:?}: expected the service's own status, got {answered:?}"
    );
    assert_eq!(
        media_type(&answered),
        SFN_MEDIA_TYPE,
        "case {case:?}: expected the media type Step Functions stated its refusal under, got \
         {answered:?}"
    );
    let relayed = answered.json();
    let named = relayed[SHAPE_MEMBER].as_str().unwrap_or_default();
    assert!(
        named.ends_with(ACCESS_DENIED),
        "case {case:?}: expected the error the service named, got {answered:?}"
    );
    let detail = relayed[DETAIL_MEMBER].as_str().unwrap_or_default();
    assert!(
        detail.contains(START_EXECUTION_ACTION) && detail.contains(&machine_arn),
        "case {case:?}: expected the service's own sentence about the refused action, got {answered:?}"
    );
    // Nothing was started: the execution the mapping named does not exist.
    let (status, described) = emulator
        .sfn(
            "DescribeExecution",
            &json!({ "executionArn": standard_execution_arn(machine, "refused-run") }),
        )
        .await;
    assert_eq!(
        status, CLIENT_REFUSAL,
        "case {case:?}: expected no such execution, got {status} {described}"
    );
    let named = described[SHAPE_MEMBER].as_str().unwrap_or_default();
    assert!(
        named.ends_with(EXECUTION_DOES_NOT_EXIST),
        "case {case:?}: expected {EXECUTION_DOES_NOT_EXIST}, got {described}"
    );

    // After: the permitted route is unaffected by its sibling's refusal.
    let answered = post(case, &published, "/permitted/after", r#"{"n":3}"#).await;
    assert_performed(case, &answered);
    for name in ["before", "after"] {
        let settled = emulator
            .settled(case, &standard_execution_arn(machine, name))
            .await;
        assert_eq!(
            settled["status"],
            json!(SUCCEEDED),
            "case {case:?}: expected the run {name:?} to have run, got {settled}"
        );
    }
}
