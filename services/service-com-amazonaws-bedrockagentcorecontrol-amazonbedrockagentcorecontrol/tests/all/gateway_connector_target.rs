// SPDX-License-Identifier: CC0-1.0

//! The tools a gateway target backed by a BUILT-IN CONNECTOR contributes to its gateway's
//! MCP surface, and what a `tools/call` on one of them performs.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > A gateway target backed by a built-in connector contributes one tool per OPERATION OF
//! > THE SERVICE THAT CONNECTOR INTEGRATES which its `targetConfiguration` selects — the
//! > `enabled` list where it names any, else the operations its `configurations` provision,
//! > else every operation the connector provides — listed under
//! > `<targetName>___<OperationName>`, with that operation's agent-supplied members as the
//! > tool's `inputSchema` minus every member the configuration pins a value for. A
//! > `tools/call` on such a tool performs THAT operation of that service, as a session of
//! > the gateway's role, with the pinned values sent as the configuration fixed them, and
//! > reports what the service answered: its result, or its refusal relayed as a tool error.
//! > A call whose arguments the tool's own schema does not admit — a pinned parameter it
//! > names, a member it leaves out — is refused by the gateway itself, before that service
//! > is called at all.
//!
//! The rows span what the rule generalises over: which member states the selection and how
//! many operations it names, whether a member is pinned, whether a required member is
//! carried, the member's type (a string, an enum), and — for the calls — whether the
//! gateway's role may perform the operation the tool names.
//!
//! The connected service is the emulator's own Step Functions, mounted beside this service
//! on the SAME shared engine, so the state machine a tool starts, the task token a worker is
//! handed and the execution a callback resumes are all that service's own records; the
//! gateway's role and its document live in the IAM store of that same engine; and every
//! assertion is made over the wire of the URL `CreateGateway` published, so what is checked
//! is what an MCP client of that gateway sees.
//!
//! Sources: `smithy_query(query="shape",
//! shape="ConnectorTargetConfiguration,ConnectorSource,ConnectorConfiguration")` for the
//! configuration the target carries, and `smithy_query(query="operation",
//! operation="StartExecution,SendTaskSuccess,DescribeExecution",
//! model_path="services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json")`
//! for the members the connector's tools advertise and the errors they report.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::{
    state, EmulatedService,
};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::Role;
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;

use crate::gateway_mcp_endpoint::{mcp_message, split_url};

/// The Region every request here is signed for, and so the Region of the workflow records
/// the connector's tools reach.
pub(crate) const REGION: &str = "us-west-2";

/// The target's name, which every tool of it is qualified by.
pub(crate) const TARGET: &str = "wf";

/// The `connectorId` of the built-in Step Functions connector.
pub(crate) const CONNECTOR_ID: &str = "states";

/// The name of the inline document a gateway role carries.
const POLICY_NAME: &str = "gateway-connector";

/// How long a session minted for a tool call may last, which a seeded role admits.
const SESSION_SECONDS: i32 = 3600;

/// The sentence Step Functions opens an authorization failure with, which is what a tool
/// call the gateway's role may not make must relay.
const NOT_AUTHORIZED_CLAUSE: &str = "is not authorized to perform: states:StartExecution";

/// How a gateway reports a call the service behind a connector target answered without
/// serving: the exception a failed dependency is named by, then what that service stated.
const DEPENDENCY_FAILED: &str = "DependencyFailedException";
/// See [`DEPENDENCY_FAILED`].
const DEPENDENCY_FAILED_SEPARATOR: &str = " - ";

/// The operations the Step Functions connector provides as tools, which is what a target
/// selecting none of them in particular advertises.
///
/// Source: the operations of the Step Functions model the connector integrates
/// (`smithy_query(query="list_operations",
/// model_path="services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json")`),
/// as the recorded connector target projects them.
const CONNECTOR_TOOLS: &[&str] = &[
    "DescribeExecution",
    "DescribeStateMachine",
    "GetExecutionHistory",
    "ListExecutions",
    "SendTaskFailure",
    "SendTaskHeartbeat",
    "SendTaskSuccess",
    "StartExecution",
    "StartSyncExecution",
    "StopExecution",
];

/// How often a wait looks at the execution again, and how long it waits at all.
///
/// The wait is for the CONDITION — the execution leaving `RUNNING` — so the deadline is
/// generous and a host that settles an execution quickly spends none of it: nothing here
/// measures how fast the host runs.
const POLL: Duration = Duration::from_millis(25);
/// See [`POLL`].
const DEADLINE: Duration = Duration::from_secs(60);

/// This service and the emulator's own Step Functions over one shared engine.
///
/// The harness the suites about this connector share: `gateway_connector_argument_binding`
/// drives the same two services over the same wire.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

/// One answer off the wire.
struct Answer {
    status: u16,
    body: Value,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        // `default()` registers no authenticator: the suite exercises routing, the
        // handlers and the authorization decisions rather than this process's SigV4 keys.
        let mut router = MultiServiceRouter::default();
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(Arc::clone(&engine)),
        );
        Self { router, engine }
    }

    /// A SigV4 credential scope for `signing_name`, naming `access_key_id` — which is what
    /// routes the request and names the Region its records carry.
    fn authorization(signing_name: &str, access_key_id: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential={access_key_id}/20240101/{REGION}/{signing_name}/\
             aws4_request, SignedHeaders=host, Signature=not-verified"
        )
    }

    /// One AgentCore control-plane call.
    async fn control(&self, method: &str, uri: &str, body: Option<&Value>) -> Answer {
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let mut request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", format!("bedrock-agentcore-control.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                Self::authorization("bedrock-agentcore", "AKIDEXAMPLE"),
            );
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let request = request.body(payload).expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        Answer {
            status: response.status().as_u16(),
            body: mcp_message(response.body()),
        }
    }

    /// One Step Functions call over that service's own wire (`awsJson1_0`, `POST /` with
    /// `X-Amz-Target: AWSStepFunctions.<Operation>`), which must be served.
    pub(crate) async fn workflow(&self, what: &str, operation: &str, body: &Value) -> Value {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("states.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("AWSStepFunctions.{operation}"))
            .header("authorization", Self::authorization("states", "AKIDEXAMPLE"))
            .body(Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let answered = mcp_message(response.body());
        assert_eq!(
            status, 200,
            "setup {what}: expected HTTP 200 from Step Functions, got {status} with {answered}"
        );
        answered
    }

    /// One signed JSON-RPC call to the gateway's published MCP endpoint.
    async fn mcp(&self, case: &str, url: &str, message: &Value) -> Answer {
        let (host, path) = split_url(case, url);
        let request = http::Request::builder()
            .method("POST")
            .uri(path)
            .header("host", host)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header(
                "authorization",
                Self::authorization("bedrock-agentcore", "AKIDEXAMPLE"),
            )
            .body(Bytes::from(message.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        Answer {
            status: response.status().as_u16(),
            body: mcp_message(response.body()),
        }
    }

    /// Record the role `name` as `iam:CreateRole` records it, with `document` in force on it
    /// as `iam:PutRolePolicy` puts one — `None` for a role carrying no document at all.
    /// Answers the role's ARN.
    pub(crate) fn given_role(&self, name: &str, document: Option<&str>) -> String {
        let role_arn = format!(
            "arn:aws:iam::{}:role/{name}",
            ::engine::emulator_account_id()
        );
        let store = iam::service_state(&*self.engine).expect("the IAM store");
        let mut store = store.lock();
        store.roles.insert(
            iam::name_key(name),
            Role {
                path: "/".to_string(),
                role_name: name.to_string(),
                role_id: sts::role_id(&role_arn),
                arn: role_arn.clone(),
                create_date: ::aws_smithy_types::DateTime::from_secs(0),
                assume_role_policy_document: None,
                description: None,
                max_session_duration: Some(SESSION_SECONDS),
                max_signin_session_duration: None,
                permissions_boundary: None,
                tags: None,
                role_last_used: None,
                source_role_template: None,
            },
        );
        if let Some(document) = document {
            store.role_inline_policies.insert(
                iam::name_key(name),
                BTreeMap::from([(
                    iam::name_key(POLICY_NAME),
                    iam::InlinePolicy {
                        policy_name: POLICY_NAME.to_string(),
                        policy_document: document.to_string(),
                    },
                )]),
            );
        }
        role_arn
    }

    /// Create an `MCP` gateway whose role is `role_arn`, and answer its `(id, url)`.
    pub(crate) async fn given_gateway(&self, name: &str, role_arn: &str) -> (String, String) {
        let answer = self
            .control(
                "POST",
                "/gateways/",
                Some(&json!({
                    "name": name,
                    "roleArn": role_arn,
                    "protocolType": "MCP",
                    "authorizerType": "AWS_IAM",
                })),
            )
            .await;
        assert_eq!(
            answer.status, 202,
            "setup CreateGateway: expected HTTP 202, got {} with {}",
            answer.status, answer.body
        );
        (
            string_of("CreateGateway", &answer.body, "gatewayId"),
            string_of("CreateGateway", &answer.body, "gatewayUrl"),
        )
    }

    /// Create a connector target named `target` on `gateway_id`, with the connector
    /// configuration `connector`.
    pub(crate) async fn given_target(&self, gateway_id: &str, target: &str, connector: Value) {
        let answer = self
            .control(
                "POST",
                &format!("/gateways/{gateway_id}/targets/"),
                Some(&json!({
                    "name": target,
                    "targetConfiguration": {"mcp": {"connector": connector}},
                })),
            )
            .await;
        assert_eq!(
            answer.status, 202,
            "setup CreateGatewayTarget: expected HTTP 202, got {} with {}",
            answer.status, answer.body
        );
    }

    /// Make every clock-owed `CREATING` -> `READY` transition fall due, so the next request
    /// materialises `READY` without waiting it out on the wall clock. Writes only the due
    /// instant the emulator itself stores.
    pub(crate) fn settle(&self) {
        let store = self.engine.state::<
            state::ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState,
        >();
        let mut store = store.lock();
        let past = SystemTime::now() - Duration::from_secs(1);
        for gateway in store.gateways.values_mut() {
            gateway.settles_at = past;
            for target in gateway.targets.values_mut() {
                target.settles_at = past;
            }
        }
    }

    /// The whole `tools/list` result of the gateway at `url`.
    pub(crate) async fn tools(&self, case: &str, url: &str) -> Value {
        let answer = self.mcp(case, url, &rpc(1, "tools/list", json!({}))).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected tools/list to be served, got {} with {}",
            answer.status, answer.body
        );
        answer.body["result"].clone()
    }

    /// The tool names the gateway at `url` advertises, sorted.
    async fn advertised(&self, case: &str, url: &str) -> Vec<String> {
        let mut names: Vec<String> = self.tools(case, url).await["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|tool| {
                tool["name"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a tool carries a name"))
                    .to_string()
            })
            .collect();
        names.sort();
        names
    }

    /// One `tools/call` on `tool` with `arguments`, and the `(isError, text)` of its result.
    pub(crate) async fn tool_call(
        &self,
        case: &str,
        url: &str,
        tool: &str,
        arguments: Value,
    ) -> (bool, String) {
        let answer = self
            .mcp(
                case,
                url,
                &rpc(2, "tools/call", json!({"name": tool, "arguments": arguments})),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected tools/call to be served, got {} with {}",
            answer.status, answer.body
        );
        let result = &answer.body["result"];
        let items = result["content"].as_array().cloned().unwrap_or_else(|| {
            panic!(
                "case {case:?}: a tools/call answers a result carrying content, got {}",
                answer.body
            )
        });
        let text: Vec<String> = items
            .iter()
            .map(|item| item["text"].as_str().unwrap_or_default().to_string())
            .collect();
        (
            result["isError"].as_bool().unwrap_or_default(),
            text.join("\n"),
        )
    }
}

/// A JSON-RPC request object.
fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// A required string member of a response body.
pub(crate) fn string_of(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("{what} must carry a non-empty {member:?}, got {body}"))
}

/// The qualified name the target's tool `tool` is advertised under.
pub(crate) fn qualified(tool: &str) -> String {
    format!("{TARGET}___{tool}")
}

/// An identity-based document allowing `actions` on every resource.
pub(crate) fn allow(actions: &[&str]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": actions, "Resource": "*"}],
    })
    .to_string()
}

/// A one-`Task` state machine definition whose state is the activity `activity_arn`.
fn activity_definition(activity_arn: &str) -> String {
    json!({
        "StartAt": "Work",
        "States": {"Work": {"Type": "Task", "Resource": activity_arn, "End": true}},
    })
    .to_string()
}

/// The tool result's text as the JSON document the connected service answered.
pub(crate) fn answered(case: &str, text: &str) -> Value {
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case:?}: expected JSON tool content, got {error} for {text:?}"))
}

/// What a row of the call table expects of the tool's answer.
enum Expected {
    /// The connected service served the call, so the tool reports its answer.
    Served,
    /// The connected service answered without serving it, so the tool reports a dependency
    /// failure whose document names this error type of that service.
    DependencyFailed(&'static str),
    /// The tool's own schema refuses the call before anything is called, with this text.
    ToolRefused(&'static str),
}

impl Expected {
    /// Whether the answer is a tool failure.
    fn is_failure(&self) -> bool {
        !matches!(self, Self::Served)
    }
}

/// A relayed tool failure split into `(the exception named, the separator, the detail)`, the
/// way a client reading such a text splits it.
fn relayed(case: &str, text: &str) -> (String, String, String) {
    match text.split_once(DEPENDENCY_FAILED_SEPARATOR) {
        Some((named, detail)) => (
            named.to_string(),
            DEPENDENCY_FAILED_SEPARATOR.to_string(),
            detail.to_string(),
        ),
        None => panic!("case {case:?}: expected a relayed failure, got {text:?}"),
    }
}

/// RULE: a connector target contributes one tool per operation of the connected service its
/// configuration selects, under `<targetName>___<OperationName>`.
#[tokio::test]
async fn a_connector_target_advertises_one_tool_per_selected_operation() {
    let emulator = Emulator::new();
    let role_arn = emulator.given_role("ConnectorProjectionRole", Some(&allow(&["states:*"])));

    // (case, the target's name, the connector configuration, the tools it contributes)
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "a selection of three operations",
            "sel",
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "enabled": ["StartExecution", "SendTaskSuccess", "DescribeExecution"],
            }),
            vec![
                "sel___DescribeExecution".to_string(),
                "sel___SendTaskSuccess".to_string(),
                "sel___StartExecution".to_string(),
            ],
        ),
        (
            "one operation, provisioned by a configuration that pins its state machine",
            "pin",
            json!({
                "source": {"connectorId": CONNECTOR_ID, "version": "1.0.0"},
                "configurations": [{
                    "name": "StartExecution",
                    "description": "run the order workflow",
                    "parameterValues": {
                        "stateMachineArn":
                            format!("arn:aws:states:{REGION}:000000000000:stateMachine:orders"),
                    },
                }],
            }),
            vec!["pin___StartExecution".to_string()],
        ),
        (
            "no selection at all, so every operation the connector provides",
            "all",
            json!({"source": {"connectorId": CONNECTOR_ID}}),
            CONNECTOR_TOOLS
                .iter()
                .map(|tool| format!("all___{tool}"))
                .collect(),
        ),
        (
            "a connector this emulator carries nothing for",
            "other",
            json!({"source": {"connectorId": "bedrock-knowledge-bases"}}),
            Vec::new(),
        ),
    ];
    for (case, target, connector, expected) in rows {
        let (gateway_id, url) = emulator
            .given_gateway(&format!("gateway{target}"), &role_arn)
            .await;
        emulator.settle();
        emulator.given_target(&gateway_id, target, connector).await;
        emulator.settle();
        let mut expected = expected;
        expected.sort();
        let actual = emulator.advertised(case, &url).await;
        assert_eq!(
            actual, expected,
            "case {case:?}: expected exactly {expected:?}, got {actual:?}"
        );
        // Listing changes nothing a later caller sees.
        let again = emulator.advertised(case, &url).await;
        assert_eq!(
            again, actual,
            "case {case:?}: a second listing must answer the same tools, got {again:?}"
        );
    }
}

/// RULE: a connector tool's `inputSchema` is its operation's agent-supplied members, typed
/// and constrained as that operation declares them, minus every member the configuration
/// pins a value for.
#[tokio::test]
async fn a_connector_tools_schema_is_its_operations_unpinned_members() {
    let emulator = Emulator::new();
    let role_arn = emulator.given_role("ConnectorSchemaRole", Some(&allow(&["states:*"])));
    let (gateway_id, url) = emulator.given_gateway("schemagateway", &role_arn).await;
    emulator.settle();
    let pinned = format!("arn:aws:states:{REGION}:000000000000:stateMachine:orders");
    emulator
        .given_target(
            &gateway_id,
            TARGET,
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "enabled": [
                    "StartExecution", "DescribeExecution", "ListExecutions", "SendTaskSuccess",
                ],
                "configurations": [{
                    "name": "StartExecution",
                    "description": "run the order workflow",
                    "parameterValues": {"stateMachineArn": pinned},
                }],
            }),
        )
        .await;
    emulator.settle();

    let case = "the advertised schemas";
    let tools = emulator.tools(case, &url).await;
    let entry = |name: &str| -> Value {
        tools["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .find(|tool| tool["name"].as_str() == Some(name))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no tool named {name:?} in {tools}"))
    };

    // A pinned member is the target's, not the agent's: `StartExecution`'s state machine is
    // fixed by the configuration, so the tool advertises only the execution's data.
    let start = entry(&qualified("StartExecution"));
    assert_eq!(
        start["inputSchema"],
        json!({
            "type": "object",
            "properties": {"input": {"type": "string"}},
            "required": [],
        }),
        "case {case:?}: expected the pin to leave the schema, got {start}"
    );
    assert_eq!(
        start["description"],
        json!("run the order workflow"),
        "case {case:?}: expected the configuration's description, got {start}"
    );

    // A member the operation requires is required of a call; an enum member carries the
    // values its modelled type admits; and a tool the configuration describes nowhere
    // carries no description.
    let describe = entry(&qualified("DescribeExecution"));
    assert_eq!(
        describe["inputSchema"]["required"],
        json!(["executionArn"]),
        "case {case:?}: expected only the addressed execution to be required, got {describe}"
    );
    assert_eq!(
        describe["inputSchema"]["properties"]["includedData"]["enum"],
        json!(["ALL_DATA", "METADATA_ONLY"]),
        "case {case:?}: expected the member's own value list, got {describe}"
    );
    assert!(
        describe.get("description").is_none(),
        "case {case:?}: a tool the configuration describes nowhere carries no description, \
         got {describe}"
    );
    let listed = entry(&qualified("ListExecutions"));
    assert_eq!(
        listed["inputSchema"]["properties"]["statusFilter"]["enum"],
        json!(["RUNNING", "SUCCEEDED", "FAILED", "TIMED_OUT", "ABORTED", "PENDING_REDRIVE"]),
        "case {case:?}: expected the status filter's own value list, got {listed}"
    );
    assert_eq!(
        listed["inputSchema"]["properties"]["stateMachineArn"]["type"],
        json!("string"),
        "case {case:?}: expected the member's modelled type, got {listed}"
    );
    assert_eq!(
        entry(&qualified("SendTaskSuccess"))["inputSchema"]["required"],
        json!(["taskToken", "output"]),
        "case {case:?}: expected both members the reply requires, got {}",
        entry(&qualified("SendTaskSuccess"))
    );
}

/// RULE: a `tools/call` on a connector tool performs that operation of the connected
/// service, as a session of the gateway's role, with the pinned values sent as the
/// configuration fixed them — which is what makes the callback round trip work: the
/// execution a tool started waits at its task, a reply the service refuses leaves it
/// waiting, and the one it accepts resumes it.
#[tokio::test]
async fn a_connector_tool_call_performs_the_operation_and_resumes_a_waiting_execution() {
    let emulator = Emulator::new();
    let activity_arn = string_of(
        "CreateActivity",
        &emulator
            .workflow("CreateActivity", "CreateActivity", &json!({"name": "approve"}))
            .await,
        "activityArn",
    );
    let machine_arn = string_of(
        "CreateStateMachine",
        &emulator
            .workflow(
                "CreateStateMachine",
                "CreateStateMachine",
                &json!({
                    "name": "orders",
                    "definition": activity_definition(&activity_arn),
                    "roleArn": "arn:aws:iam::000000000000:role/StepFunctionsRole",
                    "type": "STANDARD",
                }),
            )
            .await,
        "stateMachineArn",
    );
    let role_arn = emulator.given_role("ConnectorCallRole", Some(&allow(&["states:*"])));
    let (gateway_id, url) = emulator.given_gateway("callgateway", &role_arn).await;
    emulator.settle();
    emulator
        .given_target(
            &gateway_id,
            TARGET,
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "enabled": [
                    "StartExecution", "SendTaskSuccess", "SendTaskHeartbeat", "DescribeExecution",
                ],
                "configurations": [{
                    "name": "StartExecution",
                    "parameterValues": {"stateMachineArn": machine_arn},
                }],
            }),
        )
        .await;
    emulator.settle();

    // A call that names the PINNED member is refused before Step Functions is reached: the
    // pin is the target's, so there is no execution to start — not on the state machine the
    // agent named, and not on the pinned one either.
    let case = "a start naming another state machine";
    let (refused, text) = emulator
        .tool_call(
            case,
            &url,
            &qualified("StartExecution"),
            json!({
                "input": json!({"order": 7}).to_string(),
                "stateMachineArn":
                    format!("arn:aws:states:{REGION}:000000000000:stateMachine:somewhere-else"),
            }),
        )
        .await;
    assert!(
        refused,
        "case {case:?}: expected the call naming the pinned parameter to be refused, got {text}"
    );
    assert_eq!(
        text,
        "IllegalArgumentException - Invalid request parameters: cannot set parameter(s): \
         [/stateMachineArn]",
        "case {case:?}: expected the gateway's own refusal, got {text:?}"
    );
    let listed = emulator
        .workflow(
            "ListExecutions",
            "ListExecutions",
            &json!({"stateMachineArn": machine_arn}),
        )
        .await;
    assert_eq!(
        listed["executions"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: expected the refused call to have started nothing, got {listed}"
    );

    // The call the tool DOES offer starts an execution of the pinned state machine.
    let case = "a start of the pinned state machine";
    let (failed, text) = emulator
        .tool_call(
            case,
            &url,
            &qualified("StartExecution"),
            json!({"input": json!({"order": 7}).to_string()}),
        )
        .await;
    assert!(
        !failed,
        "case {case:?}: expected the start to be served, got {text}"
    );
    let started = answered(case, &text);
    let execution_arn = string_of("StartExecution", &started, "executionArn");
    assert!(
        execution_arn.starts_with(&format!("{machine_arn}:").replace(":stateMachine:", ":execution:")),
        "case {case:?}: expected an execution of the pinned state machine, got \
         {execution_arn:?}"
    );
    assert!(
        started.get("startDate").is_some(),
        "case {case:?}: expected the operation's own answer, got {started}"
    );

    // The execution is waiting at its activity task, so a worker is handed its token.
    let claimed = emulator
        .workflow(
            "GetActivityTask",
            "GetActivityTask",
            &json!({"activityArn": activity_arn, "workerName": "w-1"}),
        )
        .await;
    let task_token = string_of("GetActivityTask", &claimed, "taskToken");
    assert_eq!(
        claimed.get("input").and_then(Value::as_str),
        Some(json!({"order": 7}).to_string().as_str()),
        "case \"the task's input\": expected the input the tool call carried, got {claimed}"
    );

    // (case, the tool, the arguments, what the answer must be: served, the service's own
    // failure relayed as a dependency failure, or the tool's own schema refusal)
    //
    // The rows differ along what the connected service does with the call: a reply it
    // refuses, a required member the call leaves out — which the tool refuses before
    // anything is called — a reply it accepts, and a heartbeat on a token the accepted reply
    // has spent.
    type Row = (&'static str, &'static str, Value, Expected);
    let rows: Vec<Row> = vec![
        (
            "a reply whose output is not JSON",
            "SendTaskSuccess",
            json!({"taskToken": task_token.clone(), "output": "not json at all"}),
            Expected::DependencyFailed("InvalidOutput"),
        ),
        (
            "a reply leaving out a member the operation requires",
            "SendTaskSuccess",
            json!({"taskToken": task_token.clone()}),
            Expected::ToolRefused("Missing required field(s): 'output'"),
        ),
        (
            "a reply the service accepts",
            "SendTaskSuccess",
            json!({
                "taskToken": task_token.clone(),
                "output": json!({"approved": true}).to_string(),
            }),
            Expected::Served,
        ),
        (
            "a heartbeat on the token that reply spent",
            "SendTaskHeartbeat",
            json!({"taskToken": task_token.clone()}),
            Expected::DependencyFailed("TaskTimedOut"),
        ),
    ];
    for (case, tool, arguments, expected) in rows {
        let (failed, text) = emulator
            .tool_call(case, &url, &qualified(tool), arguments)
            .await;
        assert_eq!(
            failed,
            expected.is_failure(),
            "case {case:?}: expected isError {}, got {failed} with {text:?}",
            expected.is_failure()
        );
        match expected {
            Expected::Served => {}
            Expected::ToolRefused(carries) => assert!(
                text.contains(carries),
                "case {case:?}: expected the tool's own refusal to carry {carries:?}, got \
                 {text:?}"
            ),
            Expected::DependencyFailed(code) => {
                let (named, separator, detail) = relayed(case, &text);
                assert_eq!(
                    (named.as_str(), separator.as_str()),
                    (DEPENDENCY_FAILED, DEPENDENCY_FAILED_SEPARATOR),
                    "case {case:?}: expected the failed dependency to be named, got {text:?}"
                );
                let carried = answered(case, &detail);
                // The error type is relayed as the service named it, which may qualify the
                // shape by its namespace, so it is read the way a client reads one: the
                // shape name after the last namespace separator.
                let named_shape = carried["errorType"]
                    .as_str()
                    .and_then(|named| named.rsplit('#').next())
                    .unwrap_or_default();
                assert_eq!(
                    named_shape, code,
                    "case {case:?}: expected the service's own error type {code:?}, got \
                     {carried}"
                );
                assert!(
                    carried["errorMessage"]
                        .as_str()
                        .is_some_and(|stated| !stated.is_empty()),
                    "case {case:?}: expected the sentence that service stated, got {carried}"
                );
                assert_eq!(
                    carried["statusCode"],
                    json!(400),
                    "case {case:?}: expected the status that service answered, got {carried}"
                );
                assert_eq!(
                    (&carried["service"], &carried["operation"]),
                    (&json!(CONNECTOR_ID), &json!(tool)),
                    "case {case:?}: expected the call that failed to be named, got {carried}"
                );
            }
        }
    }

    // The accepted reply resumed the execution, which is what a read of it through the
    // connector's own tool reports.
    let case = "the resumed execution";
    let began = Instant::now();
    let described = loop {
        let (failed, text) = emulator
            .tool_call(
                case,
                &url,
                &qualified("DescribeExecution"),
                json!({"executionArn": execution_arn, "includedData": "ALL_DATA"}),
            )
            .await;
        assert!(
            !failed,
            "case {case:?}: expected the read to be served, got {text}"
        );
        let described = answered(case, &text);
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            break described;
        }
        assert!(
            began.elapsed() < DEADLINE,
            "case {case:?}: the execution was still RUNNING after the deadline, last seen as \
             {described}"
        );
        ::tokio::time::sleep(POLL).await;
    };
    assert_eq!(
        described["status"],
        json!("SUCCEEDED"),
        "case {case:?}: expected the accepted reply to have resumed it, got {described}"
    );
    assert_eq!(
        described.get("output").and_then(Value::as_str),
        Some(json!({"approved": true}).to_string().as_str()),
        "case {case:?}: expected the reply's own output, got {described}"
    );
}

/// RULE: the call is made as a session of the GATEWAY'S ROLE, so the connected service's own
/// authorization decides it and its refusal is what the tool reports.
#[tokio::test]
async fn a_connector_tool_call_is_decided_by_the_gateway_roles_own_permissions() {
    let emulator = Emulator::new();
    let machine_arn = string_of(
        "CreateStateMachine",
        &emulator
            .workflow(
                "CreateStateMachine",
                "CreateStateMachine",
                &json!({
                    "name": "scoped",
                    "definition": json!({
                        "StartAt": "Done",
                        "States": {"Done": {"Type": "Pass", "End": true}},
                    })
                    .to_string(),
                    "roleArn": "arn:aws:iam::000000000000:role/StepFunctionsRole",
                    "type": "STANDARD",
                }),
            )
            .await,
        "stateMachineArn",
    );
    // (case, the role's name, the document in force on it, whether the start is served)
    //
    // The rows differ along what the gateway's role may do: every action of the connected
    // service, one other action of it, and nothing at all.
    let rows: Vec<(&str, &str, Option<String>, bool)> = vec![
        (
            "a role allowed every action of the service",
            "AllowedConnectorRole",
            Some(allow(&["states:*"])),
            true,
        ),
        (
            "a role allowed another action of the service",
            "ScopedConnectorRole",
            Some(allow(&["states:DescribeExecution"])),
            false,
        ),
        (
            "a role carrying no document at all",
            "BareConnectorRole",
            None,
            false,
        ),
    ];
    for (case, role, document, served) in rows {
        let role_arn = emulator.given_role(role, document.as_deref());
        let (gateway_id, url) = emulator
            .given_gateway(&role.to_lowercase(), &role_arn)
            .await;
        emulator.settle();
        emulator
            .given_target(
                &gateway_id,
                TARGET,
                json!({
                    "source": {"connectorId": CONNECTOR_ID},
                    "configurations": [{
                        "name": "StartExecution",
                        "parameterValues": {"stateMachineArn": machine_arn},
                    }],
                }),
            )
            .await;
        emulator.settle();
        let (failed, text) = emulator
            .tool_call(case, &url, &qualified("StartExecution"), json!({}))
            .await;
        assert_eq!(
            failed, !served,
            "case {case:?}: expected isError {}, got {failed} with {text:?}",
            !served
        );
        if served {
            assert!(
                answered(case, &text).get("executionArn").is_some(),
                "case {case:?}: expected the started execution, got {text:?}"
            );
        } else {
            let (named, separator, detail) = relayed(case, &text);
            assert_eq!(
                (named.as_str(), separator.as_str()),
                (DEPENDENCY_FAILED, DEPENDENCY_FAILED_SEPARATOR),
                "case {case:?}: expected the failed dependency to be named, got {text:?}"
            );
            let carried = answered(case, &detail);
            assert!(
                carried["errorMessage"]
                    .as_str()
                    .is_some_and(|stated| stated.contains(NOT_AUTHORIZED_CLAUSE)),
                "case {case:?}: expected the service's own refusal, got {carried}"
            );
        }
    }
}
