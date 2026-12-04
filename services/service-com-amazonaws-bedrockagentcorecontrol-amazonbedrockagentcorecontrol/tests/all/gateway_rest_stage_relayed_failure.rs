// SPDX-License-Identifier: CC0-1.0

//! What a gateway relays back through MCP when the REST API STAGE behind one of its tools
//! answered WITHOUT SERVING the call.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > A `tools/call` on a tool of a target configured over a REST API stage that the stage
//! > answered with a status outside the 2xx range is one tool error (`isError` true) whose
//! > single text item is the fixed text an upstream HTTP failure is relayed by — `Client
//! > error: API request failed with status: `, the status the stage answered, ` - ` — and
//! > then the body the stage carried, byte for byte. Only the status and the body vary. The
//! > call is made as a session of the gateway's role named `gateway-session-invocation`, so
//! > that is the principal the stage's own authorization refusal blames.
//!
//! The rows span what the rule generalises over: the status (a client error, a resolution
//! failure, a server error, a gateway error, and — the control — a 2xx, which is SERVED and
//! never relayed) and the body the upstream carried (a JSON document, text that is no JSON
//! at all, and none at all). The authorization case is driven separately, because its
//! status and body are the execute-api gate's own rather than an integration's.
//!
//! Everything about the api is written through API Gateway's own control plane, the gateway
//! role and its inline document live in the IAM store of the SAME shared engine, and every
//! assertion is made over the wire of the URL `CreateGateway` published — so what is checked
//! is what an MCP client of that gateway reads.
//!
//! Sources: `smithy_query(query="shape",
//! shape="ApiGatewayTargetConfiguration,ApiGatewayToolConfiguration,ApiGatewayToolFilter")`
//! for the target configuration this suite writes, and
//! `smithy_query(query="operation", operation="CreateGateway,CreateGatewayTarget")` for the
//! routes and members its setup drives.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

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

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The stage the api under test is deployed to.
const STAGE: &str = "edge";

/// The target's name, which every tool of it is qualified by.
const TARGET: &str = "records";

/// The name of the inline document a gateway role carries.
const POLICY_NAME: &str = "gateway-invoke";

/// The IAM action an invoke of a deployed method asks for.
const INVOKE_ACTION: &str = "execute-api:Invoke";

/// How long a session minted for a tool call may last, which the seeded role admits.
const SESSION_SECONDS: i32 = 3600;

/// The fixed text a gateway relays an upstream HTTP failure of a target by, and the
/// separator the upstream's own body follows the status after.
const RELAYED_PREFIX: &str = "Client error: API request failed with status: ";
/// See [`RELAYED_PREFIX`].
const RELAYED_SEPARATOR: &str = " - ";

/// The session name a gateway invokes a target under its own role with, which is the
/// session-name component of the principal such a call is judged as.
const GATEWAY_SESSION_NAME: &str = "gateway-session-invocation";

/// One method of the api under test: the answer its `MOCK` integration maps every call to.
struct UpstreamMethod {
    /// The case this row stands for.
    case: &'static str,
    /// The resource path the method is put on, under the api's root, which is also its
    /// `operationName` and so its tool name.
    name: &'static str,
    /// The status the method's one integration response maps the call to.
    status: u16,
    /// The body that response's template renders, which the stage answers with.
    body: &'static str,
}

/// The methods the api under test carries, one per answer the stage may give.
///
/// They differ along the status (a client error, a resolution failure, a server error, a
/// gateway error, and a 2xx control) and along the body (a JSON document, text that is no
/// JSON at all, and none at all).
const UPSTREAM_METHODS: &[UpstreamMethod] = &[
    UpstreamMethod {
        case: "a 2xx the stage served the call with",
        name: "served",
        status: 200,
        body: r#"{"records":[]}"#,
    },
    UpstreamMethod {
        case: "a client error the stage answered",
        name: "rejected",
        status: 400,
        body: r#"{"message":"Invalid request body"}"#,
    },
    UpstreamMethod {
        case: "a resolution failure the stage answered",
        name: "absent",
        status: 404,
        body: r#"{"message":"Not Found"}"#,
    },
    UpstreamMethod {
        case: "a server error carrying a body that is no JSON at all",
        name: "broken",
        status: 500,
        body: "the integration is unavailable",
    },
    UpstreamMethod {
        case: "a gateway error carrying no body at all",
        name: "silent",
        status: 502,
        body: "",
    },
];

/// The emulator the rows run against: this service's control plane and MCP surface, and API
/// Gateway beside it on the one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

/// One answer off the wire.
struct Answer {
    status: u16,
    body: Value,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        // `default()` registers no authenticator: the suite exercises routing, the handlers
        // and the authorization decisions rather than this process's SigV4 keys.
        let mut router = MultiServiceRouter::default();
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// A SigV4 credential scope for `signing_name`, naming the access key id the
    /// authorization resolves its principal from.
    fn authorization(signing_name: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/{signing_name}/\
             aws4_request, SignedHeaders=host, Signature=not-verified"
        )
    }

    /// One request through the router.
    async fn dispatch(
        &self,
        method: &str,
        host: &str,
        uri: &str,
        signing_name: &str,
        body: Option<&Value>,
    ) -> Answer {
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let mut request = smithy_server_runtime::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", host)
            .header("authorization", Self::authorization(signing_name));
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

    /// One API Gateway control-plane call, which must answer `expected`.
    async fn api(
        &self,
        what: &str,
        method: &str,
        uri: &str,
        body: Option<&Value>,
        expected: u16,
    ) -> Value {
        let answer = self
            .dispatch(
                method,
                &format!("apigateway.{REGION}.amazonaws.com"),
                uri,
                "apigateway",
                body,
            )
            .await;
        assert_eq!(
            answer.status, expected,
            "setup {what}: expected HTTP {expected}, got {} with {}",
            answer.status, answer.body
        );
        answer.body
    }

    /// One AgentCore control-plane call.
    async fn control(&self, method: &str, uri: &str, body: Option<&Value>) -> Answer {
        self.dispatch(
            method,
            &format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
            uri,
            "bedrock-agentcore",
            body,
        )
        .await
    }

    /// One signed JSON-RPC call to the gateway's published MCP endpoint.
    async fn mcp(&self, case: &str, url: &str, message: &Value) -> Answer {
        let (host, path) = split_url(case, url);
        let request = smithy_server_runtime::http::Request::builder()
            .method("POST")
            .uri(path)
            .header("host", host)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("authorization", Self::authorization("bedrock-agentcore"))
            .body(Bytes::from(message.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        Answer {
            status: response.status().as_u16(),
            body: mcp_message(response.body()),
        }
    }

    /// Stand up an api whose methods are `methods`: a `GET` on `/<name>` per row, behind a
    /// `MOCK` integration whose ONE integration response maps every call to that row's
    /// status and body. Answers the api's id, with [`STAGE`] deployed.
    async fn given_api(&self, name: &str, methods: &[UpstreamMethod]) -> String {
        let api = self
            .api(
                "CreateRestApi",
                "POST",
                "/restapis",
                Some(&json!({"name": name})),
                201,
            )
            .await;
        let api_id = string_of("CreateRestApi", &api, "id");
        let root = string_of("CreateRestApi", &api, "rootResourceId");
        for method in methods {
            let created = self
                .api(
                    "CreateResource",
                    "POST",
                    &format!("/restapis/{api_id}/resources/{root}"),
                    Some(&json!({"pathPart": method.name})),
                    201,
                )
                .await;
            let resource_id = string_of("CreateResource", &created, "id");
            let route = format!("/restapis/{api_id}/resources/{resource_id}/methods/GET");
            self.api(
                "PutMethod",
                "PUT",
                &route,
                Some(&json!({
                    "authorizationType": "AWS_IAM",
                    "operationName": method.name,
                })),
                201,
            )
            .await;
            self.api(
                "PutIntegration",
                "PUT",
                &format!("{route}/integration"),
                Some(&json!({"type": "MOCK"})),
                201,
            )
            .await;
            self.api(
                "PutMethodResponse",
                "PUT",
                &format!("{route}/responses/{}", method.status),
                Some(&json!({})),
                201,
            )
            .await;
            // The integration's ONE response, carrying no selection pattern: it is the
            // integration's default, so every call of the method maps to it.
            let mut response = json!({"statusCode": method.status.to_string()});
            if !method.body.is_empty() {
                response["responseTemplates"] = json!({"application/json": method.body});
            }
            self.api(
                "PutIntegrationResponse",
                "PUT",
                &format!("{route}/integration/responses/{}", method.status),
                Some(&response),
                201,
            )
            .await;
        }
        self.api(
            "CreateDeployment",
            "POST",
            &format!("/restapis/{api_id}/deployments"),
            Some(&json!({"stageName": STAGE})),
            201,
        )
        .await;
        api_id
    }

    /// Record the role `name` as `iam:CreateRole` records it, with `document` in force on it
    /// as `iam:PutRolePolicy` puts one. Answers the role's ARN.
    fn given_role(&self, name: &str, document: &str) -> String {
        let role_arn = format!("arn:aws:iam::{}:role/{name}", ::engine::emulator_account_id());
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
        role_arn
    }

    /// Create an `MCP` gateway whose role is `role_arn`, and answer its `(id, url)`.
    async fn given_gateway(&self, name: &str, role_arn: &str) -> (String, String) {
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

    /// Create the target under test on `gateway_id`, over `api_id`'s [`STAGE`], exposing
    /// every `GET` of the api and invoking it as the gateway's own role.
    async fn given_target(&self, gateway_id: &str, api_id: &str) {
        let answer = self
            .control(
                "POST",
                &format!("/gateways/{gateway_id}/targets/"),
                Some(&json!({
                    "name": TARGET,
                    "targetConfiguration": {"mcp": {"apiGateway": {
                        "restApiId": api_id,
                        "stage": STAGE,
                        "apiGatewayToolConfiguration": {
                            "toolFilters": [{"filterPath": "/*", "methods": ["GET"]}],
                        },
                    }}},
                    "credentialProviderConfigurations": [
                        {"credentialProviderType": "GATEWAY_IAM_ROLE"},
                    ],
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
    fn settle(&self) {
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

    /// Call the tool `tool` of the target and answer `(isError, the one text item)`.
    async fn tool_call(&self, case: &str, url: &str, tool: &str) -> (bool, String) {
        let answer = self
            .mcp(
                case,
                url,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {"name": qualified(tool), "arguments": {}},
                }),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the JSON-RPC exchange to be served, got {} with {}",
            answer.status, answer.body
        );
        let result = &answer.body["result"];
        let items: Vec<String> = result["content"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: a tool result carries content, got {}", answer.body)
            })
            .iter()
            .map(|item| item["text"].as_str().unwrap_or_default().to_string())
            .collect();
        (
            result["isError"].as_bool().unwrap_or_default(),
            items.join("\n"),
        )
    }
}

/// A required string member of a response body.
fn string_of(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("{what} must carry a non-empty {member:?}, got {body}"))
}

/// The qualified name the target's tool `tool` is advertised under.
fn qualified(tool: &str) -> String {
    format!("{TARGET}___{tool}")
}

/// An identity-based document allowing [`INVOKE_ACTION`] on `resource`.
fn allow_invoke(resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": INVOKE_ACTION, "Resource": resource}],
    })
    .to_string()
}

/// RULE: an answer the stage did not serve the call with is relayed as one tool error whose
/// text is the fixed upstream-failure text, the status the stage answered and the body it
/// carried — and a 2xx is served as the body itself, never relayed.
#[tokio::test]
async fn an_answer_outside_the_served_range_is_relayed_under_the_fixed_upstream_failure_text() {
    let emulator = Emulator::new();
    let api_id = emulator.given_api("relayed-failure-api", UPSTREAM_METHODS).await;
    // Every method of the stage may be invoked, so each answer under test is the
    // integration's own rather than the gate's.
    let role_arn = emulator.given_role(
        "RelayGatewayRole",
        &allow_invoke(&format!(
            "arn:aws:execute-api:{REGION}:*:{api_id}/{STAGE}/GET/*"
        )),
    );
    let (gateway_id, url) = emulator.given_gateway("relaygateway", &role_arn).await;
    emulator.settle();
    emulator.given_target(&gateway_id, &api_id).await;
    emulator.settle();

    for method in UPSTREAM_METHODS {
        let case = method.case;
        let (is_error, text) = emulator.tool_call(case, &url, method.name).await;
        if (200..300).contains(&method.status) {
            assert!(
                !is_error,
                "case {case:?}: expected the stage's response, got the tool error {text:?}"
            );
            assert_eq!(
                serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
                serde_json::from_str::<Value>(method.body).unwrap_or(Value::Null),
                "case {case:?}: expected the integration's body {:?}, got {text:?}",
                method.body
            );
            continue;
        }
        let expected = format!(
            "{RELAYED_PREFIX}{}{RELAYED_SEPARATOR}{}",
            method.status, method.body
        );
        assert!(
            is_error,
            "case {case:?}: expected a tool error, got the result {text:?}"
        );
        assert_eq!(
            text, expected,
            "case {case:?}: expected the relayed failure {expected:?}, got {text:?}"
        );
    }
}

/// RULE: the call is made as a session of the gateway's role named
/// `gateway-session-invocation`, so the stage's own authorization refusal is relayed under
/// the same fixed text and blames THAT principal and the method the call named.
#[tokio::test]
async fn a_method_outside_the_roles_policy_is_relayed_as_the_stages_refusal_of_that_session() {
    let emulator = Emulator::new();
    // Two methods, both exposed; the role's document allows only the first.
    let methods: &[UpstreamMethod] = &[
        UpstreamMethod {
            case: "the method the role may invoke",
            name: "open",
            status: 200,
            body: r#"{"records":["open"]}"#,
        },
        UpstreamMethod {
            case: "the method the role may not invoke",
            name: "guarded",
            status: 200,
            body: r#"{"records":["guarded"]}"#,
        },
    ];
    let api_id = emulator.given_api("role-scope-api", methods).await;
    let role_name = "ScopedGatewayRole";
    let role_arn = emulator.given_role(
        role_name,
        &allow_invoke(&format!(
            "arn:aws:execute-api:{REGION}:*:{api_id}/{STAGE}/GET/open"
        )),
    );
    let (gateway_id, url) = emulator.given_gateway("scopedgateway", &role_arn).await;
    emulator.settle();
    emulator.given_target(&gateway_id, &api_id).await;
    emulator.settle();

    // The positive control: the granted method is served, so the role is assumed, effective
    // and scoped.
    let case = "the method the role may invoke";
    let (is_error, text) = emulator.tool_call(case, &url, "open").await;
    assert!(
        !is_error,
        "case {case:?}: expected the stage's response, got the tool error {text:?}"
    );

    let case = "the method the role may not invoke";
    let (is_error, text) = emulator.tool_call(case, &url, "guarded").await;
    assert!(
        is_error,
        "case {case:?}: expected a tool error, got the result {text:?}"
    );
    let relayed = format!("{RELAYED_PREFIX}403{RELAYED_SEPARATOR}");
    let body = text.strip_prefix(&relayed).unwrap_or_else(|| {
        panic!("case {case:?}: expected the relay to open with {relayed:?}, got {text:?}")
    });
    let refusal: Value = serde_json::from_str(body).unwrap_or_else(|error| {
        panic!("case {case:?}: expected the stage's own JSON body, got {body:?} ({error})")
    });
    let stated = refusal["Message"].as_str().unwrap_or_default().to_string();
    let principal = format!(
        "arn:aws:sts::{}:assumed-role/{role_name}/{GATEWAY_SESSION_NAME}",
        ::engine::emulator_account_id()
    );
    // The method the call named, as the refusal reports it: the endpoint masks the account of
    // the resource it names, so only the api, the stage, the verb and the path are asserted.
    let method = format!("{api_id}/{STAGE}/GET/guarded");
    for expected in [
        format!("User: {principal} is not authorized to perform: {INVOKE_ACTION}"),
        format!("on resource: arn:aws:execute-api:{REGION}:"),
        method,
        format!("because no identity-based policy allows the {INVOKE_ACTION} action"),
    ] {
        assert!(
            stated.contains(&expected),
            "case {case:?}: expected the refusal to carry {expected:?}, got {stated:?}"
        );
    }
}
