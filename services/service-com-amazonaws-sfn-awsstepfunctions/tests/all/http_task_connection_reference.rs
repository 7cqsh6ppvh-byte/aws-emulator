// SPDX-License-Identifier: CC0-1.0

//! WHICH EventBridge connection an HTTP Task (`arn:aws:states:::http:invoke`) is
//! authorized through, and what that connection then contributes to the request.
//!
//! The rules under test:
//!
//! 1. the request an HTTP Task describes names EXACTLY ONE connection, through exactly
//!    one of the two members that name one (`Authentication`, `InvocationConfig`), and
//!    that member carries the connection's `ConnectionArn` — so a definition naming
//!    neither member, naming a member without the ARN, or naming BOTH is refused where
//!    it is SUBMITTED (`InvalidDefinition`, HTTP 400, whose message names the state and
//!    the member), and a definition naming one of them either way is created;
//! 2. the connection it names supplies the request's CREDENTIALS whichever member named
//!    it, so a task naming an API-key connection through `InvocationConfig` reaches the
//!    endpoint carrying that key;
//! 3. the connection's `InvocationHttpParameters` are merged into the request — its
//!    query-string parameters onto the task's own query and its BODY parameters into the
//!    document the request carries — with the CONNECTION's value winning where both name
//!    one key;
//! 4. obtaining those credentials is a call the execution role must be allowed to make
//!    (`events:RetrieveConnectionCredentials` on the connection): a role the account's
//!    documents withhold it from makes no request at all, and the task fails carrying the
//!    authorization error.
//!
//! Rule 1 is driven over this service's own wire protocol through the production router,
//! by both operations that judge a definition (`CreateStateMachine` and
//! `ValidateStateMachineDefinition`), with rows differing along which member is at fault,
//! which query language the state is written in, whether the member is written for
//! EVALUATION, and how deeply the state is nested. Rules 2-4 drive four services' own
//! wire protocols through that router with Step Functions, Lambda, EventBridge and IAM
//! mounted on ONE engine — the shape `core/router/src/lib.rs` mounts them in — against a
//! Lambda function URL whose package RUNS and ECHOES the request it was given, so what is
//! asserted is what really arrived at the endpoint.
//!
//! The harness pieces (`Emulator`, `error_code`, `string`, `REGION`, `package`, `parsed`,
//! `form_encode`, `xml_element`) are the sibling suites' own; `tests/all/main.rs` picks
//! this file up, so each is reached through `crate::<suite>`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::SCHEMA_VALIDATION_FAILED;
use service_com_amazonaws_sfn_awsstepfunctions::state::{
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL, VALIDATION_RESULT_OK,
};
use service_com_amazonaws_sfn_awsstepfunctions::EmulatedService;

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::execution_data_encryption::{form_encode, xml_element};
use crate::lambda_task_control_flow::{package, parsed};
use crate::state_machine_lifecycle::{error_code, string, Emulator, REGION, ROLE_ARN};

/// The `Resource` that names Step Functions' own HTTP Task.
///
/// `pub(crate)`, not private: `tests/all/main.rs` is this binary's crate root, so a
/// sibling suite about the same `Resource` names it through
/// `crate::http_task_connection_reference` rather than spelling a second copy of it.
pub(crate) const HTTP_INVOKE: &str = "arn:aws:states:::http:invoke";

/// The state every definition below declares its one task under.
const STATE: &str = "Call";

/// A connection ARN of the form EventBridge mints, for the definition rows: rule 1 is
/// about the MEMBERS the definition writes, which is judged before any connection is
/// resolved.
const CONNECTION_ARN: &str = "arn:aws:events:us-west-2:000000000000:connection/link/7b3c";

/// How long a wait for a condition may take before it is a failure, and how long one look
/// sleeps before the next.
///
/// Generous on purpose: what is under test is that the condition is reached at all, not
/// how fast this host reaches it.
const PATIENCE: Duration = Duration::from_secs(60);
/// See [`PATIENCE`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// Where `CreateFunction` is bound (`POST /2015-03-31/functions`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The `State` a function reports once it can be invoked (`FunctionConfiguration$State`).
const FUNCTION_ACTIVE: &str = "Active";

/// The runtime and handler the echo package is written for.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "index.handler";

/// The execution role the echoing function runs as: a role of ANOTHER account, which this
/// emulator's IAM is not the one to answer about, so Lambda's own create serves it.
const LAMBDA_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/LambdaExecutionRole";

/// The connection's API-KEY credential: the header name it sends its key under, and the
/// key itself, which lives in the connection's own secret.
const API_KEY_HEADER: &str = "x-api-key";
/// See [`API_KEY_HEADER`].
const API_KEY_VALUE: &str = "the-key-itself";

/// The query-string parameter the connection sends with every invocation through it, and
/// the value the TASK asks for under that same name — the pair the precedence rule is
/// asserted over.
const SHARED_PARAMETER: &str = "mode";
/// See [`SHARED_PARAMETER`].
const FROM_THE_CONNECTION: &str = "from-the-connection";
/// See [`SHARED_PARAMETER`].
const FROM_THE_TASK: &str = "from-the-task";

/// The body parameter only the connection carries, and its value.
const CONNECTION_BODY_PARAMETER: &str = "origin";
/// See [`CONNECTION_BODY_PARAMETER`].
const CONNECTION_BODY_VALUE: &str = "the-connection";

/// The CAUSE Step Functions words a failure of its own HTTP Task with, for the two
/// classes this suite reaches: a retrieval of the connection's credentials the account's
/// documents withhold, and a `RequestBody` the connection's body parameters cannot be
/// merged into.
///
/// Each is FIXED text the service states the same way for every role, connection, body
/// and account, so each is written here as the whole cause rather than as a fragment of
/// one.
///
/// `pub(crate)` for the reason [`HTTP_INVOKE`] is: the sibling suite that drives these
/// two classes over a set of roles, connections and bodies asserts the same sentences.
pub(crate) const CONNECTION_ACCESS_DENIED_CAUSE: &str =
    "No permissions to call RetrieveConnectionCredentials on the connection resource.";
/// See [`CONNECTION_ACCESS_DENIED_CAUSE`].
pub(crate) const BODY_MERGE_REFUSED_CAUSE: &str =
    "Cannot merge connection body authorization parameters with request body.";

/// The handler every request below reaches: it ECHOES the request it was given — the
/// method, the path, the raw query, the headers and the body — so every assertion is about
/// what really arrived at the endpoint.
const ECHO_SOURCE: &str = r#"
import json


def handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps({
            "query": event.get("rawQueryString", ""),
            "headers": event.get("headers", {}),
            "body": event.get("body"),
        }),
    }
"#;

// ---------------------------------------------------------------------------
// Rule 1: the definition names exactly one connection
// ---------------------------------------------------------------------------

/// One definition rule 1 judges, and what the service must answer for it.
struct Definition {
    case: &'static str,
    definition: Value,
    /// The subjects the refusal states, in the order it states them; EMPTY for a
    /// definition that is created.
    refused: Vec<String>,
}

/// The subject an `InvalidDefinition` message carries for one diagnostic: the code, the
/// detail and the place it was found, which is how this service states every subject.
fn subject(detail: &str, location: &str) -> String {
    format!("{SCHEMA_VALIDATION_FAILED}: {detail} at {location}")
}

/// The two subjects a template naming NEITHER connection member is refused for: the
/// field must carry exactly one of them, and the ARN the one the service states first
/// would have named is owed.
fn names_neither(location: &str) -> Vec<String> {
    vec![
        subject(
            "The field must contain exactly one of 'InvocationConfig' or 'Authentication'",
            location,
        ),
        subject(
            "The field 'InvocationConfig.ConnectionArn' is required but was missing",
            location,
        ),
    ]
}

/// A one-state definition whose `Task` state names `resource`, carrying `template`
/// under `member` — `Parameters` for a JSONPath state, `Arguments` for a JSONata one.
fn one_task(resource: &str, member: &str, template: Value) -> Value {
    let mut state = json!({ "Type": "Task", "Resource": resource, "End": true });
    state[member] = template;
    json!({ "StartAt": STATE, "States": { STATE: state } })
}

/// [`one_task`] over this service's own HTTP Task.
fn one_http_task(member: &str, template: Value) -> Value {
    one_task(HTTP_INVOKE, member, template)
}

/// The request every admitted row describes, with `reference` as its connection member.
fn request_with(reference: Value) -> Value {
    let mut template = json!({ "ApiEndpoint": "https://api.test/orders", "Method": "GET" });
    let Value::Object(reference) = reference else {
        panic!("a connection reference is an object of members")
    };
    for (member, value) in reference {
        template[member] = value;
    }
    template
}

/// Every definition rule 1 judges: the four ways a template names no single connection,
/// each asked in both query languages or nested, and the forms that DO name one.
fn definitions() -> Vec<Definition> {
    let at_parameters = format!("/States/{STATE}/Parameters");
    let at_arguments = format!("/States/{STATE}/Arguments");
    vec![
        Definition {
            case: "a template naming neither connection member",
            definition: one_http_task("Parameters", request_with(json!({}))),
            refused: names_neither(&at_parameters),
        },
        Definition {
            case: "an Authentication carrying no ConnectionArn",
            definition: one_http_task(
                "Parameters",
                request_with(json!({ "Authentication": { "InvocationRoleArn": ROLE_ARN } })),
            ),
            refused: vec![subject(
                "The field 'Authentication.ConnectionArn' is required but was missing",
                &at_parameters,
            )],
        },
        Definition {
            case: "an InvocationConfig carrying no ConnectionArn",
            definition: one_http_task(
                "Parameters",
                request_with(json!({ "InvocationConfig": {} })),
            ),
            refused: vec![subject(
                "The field 'InvocationConfig.ConnectionArn' is required but was missing",
                &at_parameters,
            )],
        },
        Definition {
            case: "a template naming both connection members",
            definition: one_http_task(
                "Parameters",
                request_with(json!({
                    "Authentication": { "ConnectionArn": CONNECTION_ARN },
                    "InvocationConfig": { "ConnectionArn": CONNECTION_ARN },
                })),
            ),
            refused: vec![subject(
                "The field 'InvocationConfig' cannot be used with 'Authentication'",
                &at_parameters,
            )],
        },
        Definition {
            case: "a JSONata state whose Arguments name neither member",
            definition: {
                let mut definition = one_http_task("Arguments", request_with(json!({})));
                definition["QueryLanguage"] = json!("JSONata");
                definition
            },
            refused: names_neither(&at_arguments),
        },
        Definition {
            case: "a task nested in one branch of a Parallel state",
            definition: json!({
                "StartAt": "Fan",
                "States": {
                    "Fan": {
                        "Type": "Parallel",
                        "Branches": [one_http_task("Parameters", request_with(json!({})))],
                        "End": true,
                    },
                },
            }),
            refused: names_neither(&format!(
                "/States/Fan/Branches[0]/States/{STATE}/Parameters"
            )),
        },
        Definition {
            case: "the Authentication form",
            definition: one_http_task(
                "Parameters",
                request_with(json!({ "Authentication": { "ConnectionArn": CONNECTION_ARN } })),
            ),
            refused: Vec::new(),
        },
        Definition {
            case: "the InvocationConfig form",
            definition: one_http_task(
                "Parameters",
                request_with(json!({ "InvocationConfig": { "ConnectionArn": CONNECTION_ARN } })),
            ),
            refused: Vec::new(),
        },
        Definition {
            case: "a ConnectionArn written for evaluation",
            definition: one_http_task(
                "Parameters",
                request_with(json!({ "Authentication": { "ConnectionArn.$": "$.arn" } })),
            ),
            refused: Vec::new(),
        },
        Definition {
            case: "a whole connection member written for evaluation",
            definition: one_http_task(
                "Parameters",
                request_with(json!({ "InvocationConfig.$": "$.invocation" })),
            ),
            refused: Vec::new(),
        },
        Definition {
            case: "a JSONata state whose Arguments name one member",
            definition: {
                let mut definition = one_http_task(
                    "Arguments",
                    request_with(
                        json!({ "Authentication": { "ConnectionArn": CONNECTION_ARN } }),
                    ),
                );
                definition["QueryLanguage"] = json!("JSONata");
                definition
            },
            refused: Vec::new(),
        },
        Definition {
            case: "a task declaring no payload template at all",
            definition: json!({
                "StartAt": STATE,
                "States": {
                    STATE: { "Type": "Task", "Resource": HTTP_INVOKE, "End": true },
                },
            }),
            refused: Vec::new(),
        },
        Definition {
            case: "another integration's task, whose request names no connection at all",
            definition: one_task(
                "arn:aws:states:::sqs:sendMessage",
                "Parameters",
                json!({ "QueueUrl": "https://sqs.test/q", "MessageBody": "hi" }),
            ),
            refused: Vec::new(),
        },
    ]
}

/// `CreateStateMachine` refuses a definition whose HTTP Task does not name exactly one
/// connection, and creates one that does.
#[tokio::test]
async fn a_create_refuses_a_task_that_does_not_name_exactly_one_connection() {
    let emulator = Emulator::new();
    for (at, row) in definitions().iter().enumerate() {
        let case = row.case;
        let (status, answered) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("connection-reference-{at}"),
                    "definition": row.definition.to_string(),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        if row.refused.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: the definition must be created, got {status} with {answered:?}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: the definition must be refused with a 400, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            error_code(&answered),
            "InvalidDefinition",
            "case {case:?}: expected an InvalidDefinition, got {answered:?}"
        );
        // Every subject the definition owes, in the order the service states them.
        let stated = row.refused.join(", ");
        let message = string(&answered, "message");
        assert_eq!(
            message,
            format!("{INVALID_STATE_MACHINE_DEFINITION}: '{stated}'"),
            "case {case:?}: expected the refusal to state {stated:?}, got {message:?}"
        );
    }
}

/// `ValidateStateMachineDefinition` reports the same rule as one diagnostic, located at
/// the member that owes it, and cannot disagree with what a create does.
#[tokio::test]
async fn a_validation_reports_the_connection_reference_rule_as_one_diagnostic() {
    let emulator = Emulator::new();
    for row in definitions() {
        let case = row.case;
        let reported = validate(
            &emulator,
            case,
            &json!({ "definition": row.definition.to_string() }),
        )
        .await;
        let result = result_of(&reported);
        let found: Vec<String> = diagnostics(&reported)
            .iter()
            .map(|diagnostic| {
                format!(
                    "{}: {} at {}",
                    string(diagnostic, "code"),
                    string(diagnostic, "message"),
                    diagnostic
                        .get("location")
                        .and_then(Value::as_str)
                        .unwrap_or("<no location>")
                )
            })
            .collect();
        if row.refused.is_empty() {
            assert_eq!(
                result, VALIDATION_RESULT_OK,
                "case {case:?}: expected {VALIDATION_RESULT_OK}, got {result} with {found:?}"
            );
            continue;
        }
        assert_eq!(
            result, VALIDATION_RESULT_FAIL,
            "case {case:?}: expected {VALIDATION_RESULT_FAIL}, got {result} with {found:?}"
        );
        for stated in &row.refused {
            assert!(
                found.iter().any(|diagnostic| diagnostic == stated),
                "case {case:?}: expected the diagnostic {stated:?}, got {found:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rules 2-4: what the connection contributes, and who may use it
// ---------------------------------------------------------------------------

/// Step Functions, Lambda, EventBridge and IAM over ONE engine, so the request a task
/// makes is served by the function URL this suite created, the connection it is authorized
/// through is the one EventBridge stored, and the role it is judged against is the one IAM
/// holds.
///
/// `pub(crate)`, not private, for the reason [`HTTP_INVOKE`] is: a sibling suite that
/// needs the same four services over one engine drives this harness rather than carrying
/// a second copy of it.
pub(crate) struct Chain {
    router: MultiServiceRouter,
}

impl Chain {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        // Amazon API Gateway, for the endpoint rows whose `ApiEndpoint` is a deployed api
        // STAGE rather than a function URL: the stage answers out of that service's own
        // records, over the same in-process transport.
        router.register_service(
            service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(
                engine,
            ),
        );
        Self { router }
    }

    /// A SigV4 `Authorization` header whose credential scope names `service`, which is
    /// what routes the request; the signature is never checked here.
    fn authorization(service: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
             SignedHeaders=host, Signature=0123456789abcdef"
        )
    }

    /// One `awsJson` call, as its status and parsed body.
    async fn rpc(
        &self,
        signing_name: &str,
        target_prefix: &str,
        version: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", &host)
            .header("content-type", format!("application/x-amz-json-{version}"))
            .header("x-amz-target", format!("{target_prefix}.{operation}"))
            .header("authorization", Self::authorization(signing_name))
            .body(Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, parsed(response.into_body()))
    }

    /// One Step Functions call, requiring a 200.
    pub(crate) async fn sfn(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc("states", "AWSStepFunctions", "1.0", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} must answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One EventBridge call, requiring a 200.
    pub(crate) async fn events(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc("events", "AWSEvents", "1.1", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "{operation} must answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One `restJson1` call to Lambda's control plane, as its status and parsed body.
    async fn lambda(&self, method: &str, uri: &str, body: &Value) -> (u16, Value) {
        let payload = if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        };
        let host = format!("lambda.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("http://{host}{uri}"))
            .header("host", &host)
            .header("content-type", "application/json")
            .header("authorization", Self::authorization("lambda"))
            .body(Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, parsed(response.into_body()))
    }

    /// One `awsQuery` call to IAM, as its body.
    async fn iam(&self, action: &str, params: &[(&str, String)]) -> String {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", "iam.amazonaws.com")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", Self::authorization("iam"))
            .body(Bytes::from(body))
            .expect("a well-formed awsQuery request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(&response.into_body()).to_string();
        assert_eq!(
            status, 200,
            "{action} must answer 200 from IAM, got {status} with {text}"
        );
        text
    }

    /// An IAM role this service can assume, carrying `policy` as its inline policy; its
    /// own ARN.
    pub(crate) async fn given_role(&self, name: &str, policy: &Value) -> String {
        let created = self
            .iam(
                "CreateRole",
                &[
                    ("RoleName", name.to_string()),
                    (
                        "AssumeRolePolicyDocument",
                        json!({
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Principal": { "Service": "states.amazonaws.com" },
                                "Action": "sts:AssumeRole",
                            }],
                        })
                        .to_string(),
                    ),
                ],
            )
            .await;
        let arn = xml_element(&created, "Arn")
            .unwrap_or_else(|| panic!("CreateRole answers the role Arn, got {created}"));
        self.iam(
            "PutRolePolicy",
            &[
                ("RoleName", name.to_string()),
                ("PolicyName", "inline".to_string()),
                ("PolicyDocument", policy.to_string()),
            ],
        )
        .await;
        arn
    }

    /// One call to API Gateway's own control plane, requiring an accepted status; its
    /// parsed body.
    async fn api_gateway(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let payload = body.map(|body| body.to_string()).unwrap_or_default();
        let host = format!("apigateway.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{uri}"))
            .header("host", &host)
            .header("content-type", "application/json")
            .header("authorization", Self::authorization("apigateway"))
            .body(Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let answered = parsed(response.into_body());
        assert!(
            (200..300).contains(&status),
            "setup {method} {uri}: expected the call to be accepted, got {status} {answered}"
        );
        answered
    }

    /// A deployed api STAGE whose one `MOCK` method ECHOES the request's query string and
    /// body back; the absolute URL of that method.
    ///
    /// A `MOCK` integration is the one type that needs no backend — "for testing without
    /// actually invoking the backend" (`IntegrationType`) — so what the stage answers is
    /// computed from the api's own records: the request template names the result and the
    /// integration response's template renders what the call carried.
    pub(crate) async fn given_api_stage(&self, name: &str) -> String {
        let created = self
            .api_gateway("POST", "/restapis", Some(json!({ "name": name })))
            .await;
        let api = string(&created, "id");
        let root = string(&created, "rootResourceId");
        let resource = self
            .api_gateway(
                "POST",
                &format!("/restapis/{api}/resources/{root}"),
                Some(json!({ "pathPart": "orders" })),
            )
            .await;
        let resource = string(&resource, "id");
        for verb in ["GET", "POST"] {
            let method = format!("/restapis/{api}/resources/{resource}/methods/{verb}");
            self.api_gateway("PUT", &method, Some(json!({ "authorizationType": "NONE" })))
                .await;
            self.api_gateway(
                "PUT",
                &format!("{method}/integration"),
                Some(json!({
                    "type": "MOCK",
                    "requestTemplates": { "application/json": r#"{"statusCode": 200}"# },
                })),
            )
            .await;
            self.api_gateway(
                "PUT",
                &format!("{method}/integration/responses/200"),
                Some(json!({
                    "responseTemplates": {
                        "application/json": format!(
                            r#"{{"{SHARED_PARAMETER}":"$input.params('{SHARED_PARAMETER}')"}}"#
                        ),
                    },
                })),
            )
            .await;
        }
        self.api_gateway(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(json!({ "stageName": "live" })),
        )
        .await;
        format!("https://{api}.execute-api.{REGION}.amazonaws.com/live/orders")
    }

    /// The echoing function, its URL created and granted to the public; the endpoint
    /// Lambda minted for it.
    async fn given_echo_endpoint(&self, name: &str) -> String {
        let (status, created) = self
            .lambda(
                "POST",
                FUNCTIONS_URI,
                &json!({
                    "FunctionName": name,
                    "Role": LAMBDA_ROLE_ARN,
                    "Runtime": RUNTIME,
                    "Handler": HANDLER,
                    "Timeout": 20,
                    "Code": { "ZipFile": package(ECHO_SOURCE) },
                }),
            )
            .await;
        assert_eq!(
            status, 201,
            "CreateFunction must answer 201, got {status} with {created}"
        );
        let deadline = Instant::now() + PATIENCE;
        loop {
            let (status, configuration) = self
                .lambda(
                    "GET",
                    &format!("{FUNCTIONS_URI}/{name}/configuration"),
                    &Value::Null,
                )
                .await;
            assert_eq!(
                status, 200,
                "GetFunctionConfiguration must resolve the created function, got {status} with \
                 {configuration}"
            );
            if configuration.get("State").and_then(Value::as_str) == Some(FUNCTION_ACTIVE) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the function must reach {FUNCTION_ACTIVE} within {PATIENCE:?}, last saw \
                 {configuration}"
            );
            std::thread::sleep(LOOK_AGAIN);
        }
        let (status, url) = self
            .lambda(
                "POST",
                &format!("/2021-10-31/functions/{name}/url"),
                &json!({ "AuthType": "NONE" }),
            )
            .await;
        assert_eq!(
            status, 201,
            "CreateFunctionUrlConfig must answer 201, got {status} with {url}"
        );
        for (sid, action) in [
            ("public-url", "lambda:InvokeFunctionUrl"),
            ("public-invoke", "lambda:InvokeFunction"),
        ] {
            let (status, granted) = self
                .lambda(
                    "POST",
                    &format!("{FUNCTIONS_URI}/{name}/policy"),
                    &json!({
                        "StatementId": sid,
                        "Action": action,
                        "Principal": "*",
                        "FunctionUrlAuthType": "NONE",
                    }),
                )
                .await;
            assert_eq!(
                status, 201,
                "AddPermission({action}) must answer 201, got {status} with {granted}"
            );
        }
        string(&url, "FunctionUrl")
            .trim_end_matches('/')
            .to_string()
    }

    /// An API-KEY connection carrying the query-string and body parameters every
    /// invocation through it sends, waited out to the state it settles on; its ARN.
    pub(crate) async fn given_connection(&self, name: &str) -> String {
        self.given_connection_with(
            name,
            Some(json!([
                {
                    "Key": SHARED_PARAMETER,
                    "Value": FROM_THE_CONNECTION,
                    "IsValueSecret": false,
                },
                {
                    "Key": CONNECTION_BODY_PARAMETER,
                    "Value": CONNECTION_BODY_VALUE,
                    "IsValueSecret": false,
                },
            ])),
        )
        .await
    }

    /// The same connection, carrying `body_parameters` as the `BodyParameters` of its
    /// `InvocationHttpParameters`: `None` is a connection that sends NONE at all, which
    /// has nothing to merge into the body of a request it authorizes.
    ///
    /// `pub(crate)` for the reason [`HTTP_INVOKE`] is.
    pub(crate) async fn given_connection_with(
        &self,
        name: &str,
        body_parameters: Option<Value>,
    ) -> String {
        let mut parameters = json!({
            "QueryStringParameters": [{
                "Key": SHARED_PARAMETER,
                "Value": FROM_THE_CONNECTION,
                "IsValueSecret": false,
            }],
        });
        if let Some(body_parameters) = body_parameters {
            parameters["BodyParameters"] = body_parameters;
        }
        let created = self
            .events(
                "CreateConnection",
                &json!({
                    "Name": name,
                    "AuthorizationType": "API_KEY",
                    "AuthParameters": {
                        "ApiKeyAuthParameters": {
                            "ApiKeyName": API_KEY_HEADER,
                            "ApiKeyValue": API_KEY_VALUE,
                        },
                        "InvocationHttpParameters": parameters,
                    },
                }),
            )
            .await;
        let arn = string(&created, "ConnectionArn");
        let deadline = Instant::now() + PATIENCE;
        loop {
            let described = self
                .events("DescribeConnection", &json!({ "Name": name }))
                .await;
            if described.get("ConnectionState").and_then(Value::as_str) == Some("AUTHORIZED") {
                return arn;
            }
            assert!(
                Instant::now() < deadline,
                "the connection {name:?} must reach AUTHORIZED within {PATIENCE:?}, last saw \
                 {described}"
            );
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// Create `definition` under `role_arn`, start one execution of it with `input`, and
    /// report that execution once it has left `RUNNING`.
    async fn ran(&self, case: &str, name: &str, definition: &Value, role_arn: &str) -> Value {
        let created = self
            .sfn(
                case,
                "CreateStateMachine",
                &json!({
                    "name": name,
                    "definition": definition.to_string(),
                    "roleArn": role_arn,
                }),
            )
            .await;
        let started = self
            .sfn(
                case,
                "StartExecution",
                &json!({
                    "stateMachineArn": string(&created, "stateMachineArn"),
                    "name": "only",
                    "input": "{}",
                }),
            )
            .await;
        let execution = string(&started, "executionArn");
        let deadline = Instant::now() + PATIENCE;
        loop {
            let described = self
                .sfn(case, "DescribeExecution", &json!({ "executionArn": execution }))
                .await;
            if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
                return described;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected a terminal status within {PATIENCE:?}, last saw \
                 {described}"
            );
            std::thread::sleep(LOOK_AGAIN);
        }
    }
}

/// What the endpoint was given for one row: the whole echo document the task's result
/// carries.
fn echoed(case: &str, described: &Value) -> Value {
    let output = string(described, "output");
    let output: Value = serde_json::from_str(&output).unwrap_or_else(|error| {
        panic!("case {case:?}: the output must be a JSON document, got {error} for {output:?}")
    });
    output
        .get("ResponseBody")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the result must carry a ResponseBody, got {output}"))
}

/// A connection named through EITHER member supplies the request's credentials, and its
/// `InvocationHttpParameters` are merged into the request with the connection's value
/// winning.
///
/// The rows differ along which member names the connection, what the task's own request
/// conflicts with (a query parameter, a body member), and what the body is (a document
/// with its own members, one carrying none, and one that is not a document at all — which
/// has no members for the connection's body parameters, so no request is made for it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_named_either_way_supplies_the_credentials_and_its_parameters() {
    let chain = Chain::new();
    let endpoint = chain.given_echo_endpoint("echo").await;
    let connection = chain.given_connection("link").await;
    // A role the account holds, allowed to retrieve the connection's credentials: the
    // grant is what makes every row below a request that is made at all.
    let role = chain
        .given_role(
            "HttpTaskRole",
            &json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Action": "events:RetrieveConnectionCredentials",
                    "Resource": "*",
                }],
            }),
        )
        .await;

    let rows: Vec<(&str, Value, Option<Value>)> = vec![
        (
            "a connection named through InvocationConfig",
            json!({
                "ApiEndpoint": format!("{endpoint}/orders"),
                "Method": "GET",
                "InvocationConfig": { "ConnectionArn": connection },
            }),
            Some(json!({
                "query": format!("{SHARED_PARAMETER}={FROM_THE_CONNECTION}"),
                "key": API_KEY_VALUE,
                "body": Value::Null,
            })),
        ),
        (
            "a connection named through Authentication, its query parameter overriding \
             the task's",
            json!({
                "ApiEndpoint": format!("{endpoint}/orders"),
                "Method": "GET",
                "Authentication": { "ConnectionArn": connection },
                "QueryParameters": { SHARED_PARAMETER: FROM_THE_TASK, "page": "2" },
            }),
            Some(json!({
                "query": format!("page=2&{SHARED_PARAMETER}={FROM_THE_CONNECTION}"),
                "key": API_KEY_VALUE,
                "body": Value::Null,
            })),
        ),
        (
            "a body whose member the connection's body parameter overrides",
            json!({
                "ApiEndpoint": format!("{endpoint}/orders"),
                "Method": "POST",
                "InvocationConfig": { "ConnectionArn": connection },
                "RequestBody": { SHARED_PARAMETER: FROM_THE_TASK, "order": { "qty": 2 } },
            }),
            Some(json!({
                "query": format!("{SHARED_PARAMETER}={FROM_THE_CONNECTION}"),
                "key": API_KEY_VALUE,
                "body": {
                    SHARED_PARAMETER: FROM_THE_CONNECTION,
                    CONNECTION_BODY_PARAMETER: CONNECTION_BODY_VALUE,
                    "order": { "qty": 2 },
                },
            })),
        ),
        (
            "a body carrying no member of its own",
            json!({
                "ApiEndpoint": format!("{endpoint}/orders"),
                "Method": "POST",
                "Authentication": { "ConnectionArn": connection },
                "RequestBody": {},
            }),
            Some(json!({
                "query": format!("{SHARED_PARAMETER}={FROM_THE_CONNECTION}"),
                "key": API_KEY_VALUE,
                "body": {
                    SHARED_PARAMETER: FROM_THE_CONNECTION,
                    CONNECTION_BODY_PARAMETER: CONNECTION_BODY_VALUE,
                },
            })),
        ),
        (
            "a RequestBody that is not a document the body parameters can be members of",
            json!({
                "ApiEndpoint": format!("{endpoint}/orders"),
                "Method": "POST",
                "Authentication": { "ConnectionArn": connection },
                "RequestBody": "a string body",
            }),
            None,
        ),
    ];

    for (at, (case, parameters, expected)) in rows.iter().enumerate() {
        let definition = json!({
            "StartAt": STATE,
            "States": {
                STATE: {
                    "Type": "Task",
                    "Resource": HTTP_INVOKE,
                    "Parameters": parameters,
                    "End": true,
                },
            },
        });
        let described = chain
            .ran(case, &format!("connection-parameters-{at}"), &definition, &role)
            .await;
        let Some(expected) = expected else {
            // No request is made at all, so the task carries the name the interpreter
            // raises its own failures under and a cause naming the body that could not
            // carry the connection's parameters.
            assert_eq!(
                described.get("status").and_then(Value::as_str),
                Some("FAILED"),
                "case {case:?}: no request can be made for it, so the task must fail, got \
                 {described}"
            );
            assert_eq!(
                described.get("error").and_then(Value::as_str),
                Some("States.Runtime"),
                "case {case:?}: expected States.Runtime, got {described}"
            );
            let cause = described
                .get("cause")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                cause, BODY_MERGE_REFUSED_CAUSE,
                "case {case:?}: expected the service's own fixed cause for a body the \
                 connection's parameters cannot be merged into, got {cause:?}"
            );
            continue;
        };
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: the execution must succeed, got {described}"
        );
        let echo = echoed(case, &described);
        let query = echo.get("query").cloned().unwrap_or(Value::Null);
        assert_eq!(
            &query,
            expected.get("query").expect("every row states a query"),
            "case {case:?}: expected the endpoint to be given the query \
             {:?}, got {query:?}",
            expected.get("query")
        );
        // The credential is the connection's own, which only the connection can supply.
        let headers = echo.get("headers").cloned().unwrap_or(Value::Null);
        let key = headers.get(API_KEY_HEADER).cloned().unwrap_or(Value::Null);
        assert_eq!(
            &key,
            expected.get("key").expect("every row states a key"),
            "case {case:?}: expected the request to carry the connection's key, got \
             {headers:?}"
        );
        // The body as the DOCUMENT it carries: which order its members are written in is
        // no part of what the task sends.
        let sent = echo
            .get("body")
            .and_then(Value::as_str)
            .map(|text| {
                serde_json::from_str::<Value>(text).unwrap_or_else(|error| {
                    panic!("case {case:?}: expected a JSON body, got {error} for {text:?}")
                })
            })
            .unwrap_or(Value::Null);
        assert_eq!(
            &sent,
            expected.get("body").expect("every row states a body"),
            "case {case:?}: expected the endpoint to be given the body {:?}, got {sent:?}",
            expected.get("body")
        );
    }
}

/// The same rule against a deployed API GATEWAY STAGE as the endpoint: the connection's
/// query parameter reaches the method, which echoes it back, whichever member named the
/// connection.
///
/// A second KIND of endpoint for one rule: the request goes over the same in-process
/// transport to whichever service claims the `ApiEndpoint`, so what the connection
/// contributes to it cannot depend on who answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connections_parameters_reach_a_deployed_api_stage() {
    let chain = Chain::new();
    let endpoint = chain.given_api_stage("http-task-target").await;
    let connection = chain.given_connection("link").await;
    let role = chain
        .given_role(
            "ApiStageRole",
            &json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Action": "events:RetrieveConnectionCredentials",
                    "Resource": "*",
                }],
            }),
        )
        .await;
    let rows: Vec<(&str, Value)> = vec![
        (
            "a GET whose query parameter the connection overrides",
            json!({
                "ApiEndpoint": endpoint,
                "Method": "GET",
                "Authentication": { "ConnectionArn": connection },
                "QueryParameters": { SHARED_PARAMETER: FROM_THE_TASK },
            }),
        ),
        (
            "a POST through a connection named by InvocationConfig",
            json!({
                "ApiEndpoint": endpoint,
                "Method": "POST",
                "InvocationConfig": { "ConnectionArn": connection },
                "RequestBody": { "order": { "qty": 2 } },
            }),
        ),
    ];
    for (at, (case, parameters)) in rows.iter().enumerate() {
        let definition = json!({
            "StartAt": STATE,
            "States": {
                STATE: {
                    "Type": "Task",
                    "Resource": HTTP_INVOKE,
                    "Parameters": parameters,
                    "End": true,
                },
            },
        });
        let described = chain
            .ran(case, &format!("api-stage-{at}"), &definition, &role)
            .await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: the stage must answer the request, got {described}"
        );
        let echo = echoed(case, &described);
        assert_eq!(
            echo.get(SHARED_PARAMETER).and_then(Value::as_str),
            Some(FROM_THE_CONNECTION),
            "case {case:?}: the method must have been given the connection's \
             {SHARED_PARAMETER:?}, got {echo}"
        );
    }
}

/// An execution role the account's documents do not allow
/// `events:RetrieveConnectionCredentials` on the connection makes no request at all: the
/// task fails carrying the authorization error, and nothing reached the endpoint.
///
/// The rows differ along WHAT the role's documents say about the retrieval: nothing at
/// all, an allow of another of that service's actions, and an explicit deny beside an
/// allow — against the role that IS allowed it, which is the same task succeeding.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_role_that_may_not_retrieve_the_connections_credentials_makes_no_request() {
    let chain = Chain::new();
    let endpoint = chain.given_echo_endpoint("echo").await;
    let connection = chain.given_connection("link").await;
    let allowed = |action: &str| {
        json!({
            "Version": "2012-10-17",
            "Statement": [{ "Effect": "Allow", "Action": action, "Resource": "*" }],
        })
    };
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "a role allowed the retrieval",
            allowed("events:RetrieveConnectionCredentials"),
            true,
        ),
        (
            "a role whose documents say nothing about the retrieval",
            allowed("events:PutEvents"),
            false,
        ),
        (
            "a role allowed every action of another service",
            allowed("sqs:*"),
            false,
        ),
        (
            "a role allowed the retrieval and explicitly denied it",
            json!({
                "Version": "2012-10-17",
                "Statement": [
                    {
                        "Effect": "Allow",
                        "Action": "events:RetrieveConnectionCredentials",
                        "Resource": "*",
                    },
                    {
                        "Effect": "Deny",
                        "Action": "events:RetrieveConnectionCredentials",
                        "Resource": &connection,
                    },
                ],
            }),
            false,
        ),
    ];

    for (at, (case, policy, served)) in rows.iter().enumerate() {
        let role = chain
            .given_role(&format!("RetrievalRole{at}"), policy)
            .await;
        let definition = json!({
            "StartAt": STATE,
            "States": {
                STATE: {
                    "Type": "Task",
                    "Resource": HTTP_INVOKE,
                    "Parameters": {
                        "ApiEndpoint": format!("{endpoint}/orders"),
                        "Method": "GET",
                        "Authentication": { "ConnectionArn": &connection },
                    },
                    "End": true,
                },
            },
        });
        let described = chain
            .ran(case, &format!("retrieval-{at}"), &definition, &role)
            .await;
        let status = described
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if *served {
            assert_eq!(
                status, "SUCCEEDED",
                "case {case:?}: a role allowed the retrieval must have its request made, got \
                 {described}"
            );
            continue;
        }
        assert_eq!(
            status, "FAILED",
            "case {case:?}: the task must fail rather than make the request, got {described}"
        );
        let error = described
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            error, "Events.ConnectionResource.AccessDenied",
            "case {case:?}: expected the connection-resource access-denied error, got \
             {described}"
        );
        let cause = described
            .get("cause")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            cause, CONNECTION_ACCESS_DENIED_CAUSE,
            "case {case:?}: expected the service's own fixed cause for a retrieval the \
             documents withhold, got {cause:?}"
        );
    }
}
