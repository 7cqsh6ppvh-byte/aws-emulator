// SPDX-License-Identifier: CC0-1.0

//! The tools a gateway target over an API GATEWAY REST API STAGE contributes to its
//! gateway's MCP surface, and what a `tools/call` on one of them reaches.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > A gateway target configured over a REST API stage contributes one tool per OPERATION
//! > OF THAT API its `apiGatewayToolConfiguration` exposes — a method whose resource path
//! > and verb a `toolFilter` selects and whose definition names an `operationId` (the
//! > method's own `operationName`), plus every method a `toolOverride` names explicitly —
//! > listed under `<targetName>___<operationId>` (or the override's own `name`), with one
//! > string property per parameter the api's definition declares for the operation. A
//! > `tools/call` on such a tool makes THAT method's request at the stage, as a session of
//! > the gateway's role, and reports what the stage answered: the integration's response,
//! > or — for a method the role may not invoke — the stage's own refusal, as a tool error
//! > relaying its status and its body under the fixed upstream-failure text.
//!
//! What that relay reads as for every non-2xx answer a stage may give, and the session name
//! the call is made under, are pinned in `gateway_rest_stage_relayed_failure.rs`.
//!
//! The rows span what the rule generalises over: the filter form (an exact path, a wildcard
//! path, a path no filter names), the verb (one a filter admits and one it does not), the
//! name the tool takes (the method's `operationId`, an override's `name`, and a method that
//! has neither, which contributes nothing), the parameters the method declares (none, and a
//! required path-template parameter), and — for the calls — whether the gateway's role is
//! allowed `execute-api:Invoke` on the method the tool names.
//!
//! Everything about the api is written through API Gateway's own control plane
//! (`CreateRestApi`, `CreateResource`, `PutMethod`, `PutIntegration`, `PutMethodResponse`,
//! `PutIntegrationResponse`, `CreateDeployment`), the role and its document live in the IAM
//! store of the SAME shared engine, and every assertion is made over the wire of the URL
//! `CreateGateway` published — so what is checked is what an MCP client of that gateway
//! sees.
//!
//! Sources: `smithy_query(query="shape",
//! shape="ApiGatewayTargetConfiguration,ApiGatewayToolConfiguration,ApiGatewayToolFilter,ApiGatewayToolOverride,RestApiMethod")`
//! for the configuration the target carries, and
//! `smithy_query(query="operation", operation="CreateGateway,CreateGatewayTarget")` for the
//! routes and members the setup drives.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::{
    state, EmulatedService,
};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::Role;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;

use crate::gateway_mcp_endpoint::{mcp_message, split_url};

/// The Region every request here is signed for, and so the Region of the api's methods and
/// of the method ARN the gateway role's document names.
const REGION: &str = "us-west-2";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The target's name, which every tool of it is qualified by.
const TARGET: &str = "inventory";

/// The name of the inline document the gateway role carries.
const POLICY_NAME: &str = "gateway-invoke";

/// The IAM action an invoke of a deployed method asks for.
const INVOKE_ACTION: &str = "execute-api:Invoke";

/// The clause IAM closes an authorization failure with when no readable identity-based
/// document allows the action, which is what a refused tool call must carry.
const NO_IDENTITY_POLICY_CLAUSE: &str =
    "because no identity-based policy allows the execute-api:Invoke action";

/// The sentence IAM opens an authorization failure with.
const NOT_AUTHORIZED_CLAUSE: &str = "is not authorized to perform: execute-api:Invoke";

/// How long a session minted for a tool call may last, which the seeded role admits.
const SESSION_SECONDS: i32 = 3600;

/// The fixed text a gateway relays an upstream HTTP failure of a target by, and the
/// separator the upstream's own body follows the status after.
const RELAYED_FAILURE_PREFIX: &str = "Client error: API request failed with status: ";
/// See [`RELAYED_FAILURE_PREFIX`].
const RELAYED_FAILURE_SEPARATOR: &str = " - ";

/// One method of the api under test, and what it contributes.
struct ApiMethod {
    /// The resource path the method is put on, under the api's root.
    path: &'static str,
    verb: &'static str,
    /// The method's `operationName`, exported as the definition's `operationId`; `None` for
    /// a method that declares none.
    operation_name: Option<&'static str>,
    /// The body the method's `MOCK` integration answers with, which is what proves a call
    /// reached it.
    served: &'static str,
}

/// The methods the api under test carries.
///
/// They differ along what the projection generalises over: the filter that selects them (an
/// exact path, a wildcard path, none at all), the verb, whether the definition names an
/// `operationId`, whether an override names the method, and the parameters the resource's
/// own path template declares.
const API_METHODS: &[ApiMethod] = &[
    ApiMethod {
        path: "/inventory",
        verb: "GET",
        operation_name: Some("listInventory"),
        served: r#"{"served":"listInventory"}"#,
    },
    ApiMethod {
        path: "/inventory",
        verb: "POST",
        operation_name: Some("putInventory"),
        served: r#"{"served":"putInventory"}"#,
    },
    ApiMethod {
        path: "/orders/open",
        verb: "GET",
        operation_name: Some("listOpenOrders"),
        served: r#"{"served":"listOpenOrders"}"#,
    },
    ApiMethod {
        path: "/items/{itemId}",
        verb: "GET",
        operation_name: Some("getItem"),
        served: r#"{"served":"getItem"}"#,
    },
    // No `operationName` and no override: the definition names no operation, so no tool
    // name exists for it.
    ApiMethod {
        path: "/audits",
        verb: "GET",
        operation_name: None,
        served: r#"{"served":"audits"}"#,
    },
    // No `operationName`, but an override names it explicitly.
    ApiMethod {
        path: "/metrics",
        verb: "GET",
        operation_name: None,
        served: r#"{"served":"metrics"}"#,
    },
    // Named by the definition, but no filter selects it.
    ApiMethod {
        path: "/reports",
        verb: "GET",
        operation_name: Some("listReports"),
        served: r#"{"served":"listReports"}"#,
    },
];

/// The filters the target under test is configured with: an exact path admitting two verbs,
/// and two wildcard paths.
fn tool_filters() -> Value {
    json!([
        {"filterPath": "/inventory", "methods": ["GET", "POST"]},
        {"filterPath": "/orders/*", "methods": ["GET"]},
        {"filterPath": "/items/*", "methods": ["GET"]},
        {"filterPath": "/audits", "methods": ["GET"]},
    ])
}

/// The override the target under test is configured with: a method the definition names no
/// operation for, exposed under a name and a description of the caller's own.
fn tool_overrides() -> Value {
    json!([{
        "name": "metrics",
        "description": "the stage's metrics",
        "path": "/metrics",
        "method": "GET",
    }])
}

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
        // `default()` registers no authenticator: the suite exercises routing, the
        // handlers and the authorization decisions rather than this process's SigV4 keys.
        let mut router = MultiServiceRouter::default();
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// A SigV4 credential scope for `signing_name`, naming `access_key_id` — which is what
    /// the authorization resolves its principal from.
    fn authorization(signing_name: &str, access_key_id: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential={access_key_id}/20240101/{REGION}/{signing_name}/\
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
        let mut request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", host)
            .header(
                "authorization",
                Self::authorization(signing_name, "AKIDEXAMPLE"),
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

    /// Stand up the api under test: every method of [`API_METHODS`] behind a `MOCK`
    /// integration. Answers the api's id. The stage is NOT deployed here.
    async fn given_rest_api(&self, name: &str) -> String {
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
        // One resource per path segment, created parent first, so a nested path is reachable.
        let mut resources: BTreeMap<String, String> = BTreeMap::new();
        resources.insert(String::new(), root);
        for method in API_METHODS {
            let mut parent = String::new();
            let mut walked = String::new();
            for segment in method.path.split('/').filter(|part| !part.is_empty()) {
                let path = format!("{walked}/{segment}");
                if !resources.contains_key(&path) {
                    let parent_id = resources
                        .get(&parent)
                        .expect("the parent resource was created first")
                        .clone();
                    let created = self
                        .api(
                            "CreateResource",
                            "POST",
                            &format!("/restapis/{api_id}/resources/{parent_id}"),
                            Some(&json!({"pathPart": segment})),
                            201,
                        )
                        .await;
                    resources.insert(path.clone(), string_of("CreateResource", &created, "id"));
                }
                parent = path.clone();
                walked = path;
            }
        }
        for method in API_METHODS {
            let resource_id = resources
                .get(method.path)
                .expect("every method's resource was created");
            let route =
                format!("/restapis/{api_id}/resources/{resource_id}/methods/{}", method.verb);
            let mut put = json!({"authorizationType": "AWS_IAM"});
            if let Some(operation_name) = method.operation_name {
                put["operationName"] = json!(operation_name);
            }
            self.api("PutMethod", "PUT", &route, Some(&put), 201).await;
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
                &format!("{route}/responses/200"),
                Some(&json!({})),
                201,
            )
            .await;
            self.api(
                "PutIntegrationResponse",
                "PUT",
                &format!("{route}/integration/responses/200"),
                Some(&json!({"responseTemplates": {"application/json": method.served}})),
                201,
            )
            .await;
        }
        api_id
    }

    /// Deploy the api to [`STAGE`], which is what makes its methods serve.
    async fn given_deployment(&self, api_id: &str) {
        self.api(
            "CreateDeployment",
            "POST",
            &format!("/restapis/{api_id}/deployments"),
            Some(&json!({"stageName": STAGE})),
            201,
        )
        .await;
    }

    /// Record the role `name` as `iam:CreateRole` records it, with `document` in force on
    /// it as `iam:PutRolePolicy` puts one — `None` for a role carrying no document at all.
    /// Answers the role's ARN.
    fn given_role(&self, name: &str, document: Option<&str>) -> String {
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

    /// Create the target under test on `gateway_id`, over the api `api_id`'s [`STAGE`].
    async fn given_target(&self, gateway_id: &str, api_id: &str, overrides: bool) {
        let mut configuration = json!({
            "restApiId": api_id,
            "stage": STAGE,
            "apiGatewayToolConfiguration": {"toolFilters": tool_filters()},
        });
        if overrides {
            configuration["apiGatewayToolConfiguration"]["toolOverrides"] = tool_overrides();
        }
        let answer = self
            .control(
                "POST",
                &format!("/gateways/{gateway_id}/targets/"),
                Some(&json!({
                    "name": TARGET,
                    "targetConfiguration": {"mcp": {"apiGateway": configuration}},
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

    /// The tool names the gateway at `url` advertises, sorted.
    async fn advertised(&self, case: &str, url: &str) -> Vec<String> {
        let answer = self
            .mcp(case, url, &rpc(1, "tools/list", json!({})))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected tools/list to be served, got {} with {}",
            answer.status, answer.body
        );
        let mut names: Vec<String> = answer.body["result"]["tools"]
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

    /// The whole `tools/list` result of the gateway at `url`.
    async fn tools(&self, case: &str, url: &str) -> Value {
        self.mcp(case, url, &rpc(1, "tools/list", json!({})))
            .await
            .body["result"]
            .clone()
    }
}

/// A JSON-RPC request object.
fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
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

/// An identity-based document allowing `INVOKE_ACTION` on `resource`.
///
/// The ACCOUNT field is written as the wildcard IAM admits, so the document names the
/// method without this suite restating the account contract.
fn allow_invoke(resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": INVOKE_ACTION, "Resource": resource}],
    })
    .to_string()
}

/// The `isError` flag and the text items of a `tools/call` result.
fn tool_result(case: &str, answer: &Answer) -> (bool, String) {
    let result = &answer.body["result"];
    let items: Vec<String> = result["content"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: a tool result carries content, got {}", answer.body))
        .iter()
        .map(|item| item["text"].as_str().unwrap_or_default().to_string())
        .collect();
    (
        result["isError"].as_bool().unwrap_or_default(),
        items.join("\n"),
    )
}

/// What a row of the call table expects of the answer.
enum Expected {
    /// The stage served the call, with the body its integration answers.
    Served(&'static str),
    /// The stage refused the call: the relayed `403`, carrying the IAM authorization
    /// sentence and naming the method.
    NotAuthorized,
    /// The tool's own schema refuses the call, naming the member it requires.
    MissingMember(&'static str),
    /// The gateway serves no such tool: a JSON-RPC error rather than a result.
    UnknownTool,
}

/// RULE: the tools a REST-API-stage target contributes are the operations of that api its
/// configuration exposes, named `<targetName>___<operationId>` — or by an override's own
/// name — and nothing else is listed.
#[tokio::test]
async fn a_rest_api_stage_target_advertises_one_tool_per_exposed_operation() {
    let emulator = Emulator::new();
    let api_id = emulator.given_rest_api("tool-projection-api").await;
    emulator.given_deployment(&api_id).await;
    let role_arn = emulator.given_role("ProjectionGatewayRole", None);
    let (gateway_id, url) = emulator.given_gateway("projectiongateway", &role_arn).await;
    emulator.settle();
    emulator.given_target(&gateway_id, &api_id, true).await;
    emulator.settle();

    let case = "every exposed operation";
    let advertised = emulator.advertised(case, &url).await;
    let mut expected: Vec<String> = [
        // Selected by the exact-path filter, both verbs.
        "listInventory",
        "putInventory",
        // Selected by a wildcard filter, on a nested resource.
        "listOpenOrders",
        // Selected by a wildcard filter, on a resource with a path parameter.
        "getItem",
        // Named by an override, which no filter selects and whose method names no
        // operationId.
        "metrics",
    ]
    .iter()
    .map(|tool| qualified(tool))
    .collect();
    expected.sort();
    assert_eq!(
        advertised, expected,
        "case {case:?}: expected exactly {expected:?}, got {advertised:?}"
    );

    // The two methods that contribute nothing, each for its own reason.
    for (case, absent) in [
        ("a method no filter selects", "listReports"),
        ("a filtered method the definition names no operation for", "audits"),
    ] {
        let name = qualified(absent);
        assert!(
            !advertised.contains(&name),
            "case {case:?}: expected no tool named {name:?}, got {advertised:?}"
        );
    }

    // A tool's input is the parameters the definition declares for the operation: the
    // resource path template's own, which are required, and none for a method that declares
    // none. Its description is the override's where one states it.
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
    let with_parameter = entry(&qualified("getItem"));
    assert_eq!(
        with_parameter["inputSchema"],
        json!({
            "type": "object",
            "properties": {"itemId": {"type": "string"}},
            "required": ["itemId"],
        }),
        "case {case:?}: expected the path template's parameter, got {with_parameter}"
    );
    let without_parameters = entry(&qualified("listInventory"));
    assert_eq!(
        without_parameters["inputSchema"],
        json!({"type": "object", "properties": {}, "required": []}),
        "case {case:?}: expected no parameter at all, got {without_parameters}"
    );
    let overridden = entry(&qualified("metrics"));
    assert_eq!(
        overridden["description"],
        json!("the stage's metrics"),
        "case {case:?}: expected the override's description, got {overridden}"
    );
    assert!(
        without_parameters.get("description").is_none(),
        "case {case:?}: a method the api describes nowhere carries no description, got \
         {without_parameters}"
    );

    // Listing changes nothing a later caller sees.
    let again = emulator.advertised("a second listing", &url).await;
    assert_eq!(
        again, advertised,
        "case \"a second listing\": expected the same tools, got {again:?}"
    );
}

/// RULE: a `tools/call` on such a tool makes the method's own request at the stage, as a
/// session of the gateway's role, and reports what the stage answered.
#[tokio::test]
async fn a_tool_call_makes_the_methods_request_at_the_stage_as_the_gateway_role() {
    let emulator = Emulator::new();
    let api_id = emulator.given_rest_api("tool-call-api").await;
    emulator.given_deployment(&api_id).await;
    // The role may invoke every GET of this stage and nothing else, so the `POST` method's
    // tool is advertised and its call refused.
    let role_arn = emulator.given_role(
        "CallGatewayRole",
        Some(&allow_invoke(&format!(
            "arn:aws:execute-api:{REGION}:*:{api_id}/{STAGE}/GET/*"
        ))),
    );
    let (gateway_id, url) = emulator.given_gateway("callgateway", &role_arn).await;
    emulator.settle();
    emulator.given_target(&gateway_id, &api_id, true).await;
    emulator.settle();

    // (case, the tool called, the arguments, what the gateway owes the call)
    let rows: Vec<(&str, &str, Value, Expected)> = vec![
        (
            "a method the role may invoke",
            "listInventory",
            json!({}),
            Expected::Served(r#"{"served":"listInventory"}"#),
        ),
        (
            "a method on a nested resource",
            "listOpenOrders",
            json!({}),
            Expected::Served(r#"{"served":"listOpenOrders"}"#),
        ),
        (
            "a method whose path template the call fills",
            "getItem",
            json!({"itemId": "7"}),
            Expected::Served(r#"{"served":"getItem"}"#),
        ),
        (
            "a tool an override named",
            "metrics",
            json!({}),
            Expected::Served(r#"{"served":"metrics"}"#),
        ),
        (
            "a method the role may not invoke",
            "putInventory",
            json!({}),
            Expected::NotAuthorized,
        ),
        (
            "a call leaving out the parameter the tool requires",
            "getItem",
            json!({}),
            Expected::MissingMember("itemId"),
        ),
        (
            "a method no filter exposed",
            "listReports",
            json!({}),
            Expected::UnknownTool,
        ),
    ];
    for (index, (case, tool, arguments, expected)) in rows.into_iter().enumerate() {
        let name = qualified(tool);
        let answer = emulator
            .mcp(
                case,
                &url,
                &rpc(
                    index as u64 + 1,
                    "tools/call",
                    json!({"name": name, "arguments": arguments}),
                ),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the JSON-RPC exchange to be served, got {} with {}",
            answer.status, answer.body
        );
        match expected {
            Expected::Served(served) => {
                let (is_error, text) = tool_result(case, &answer);
                assert!(
                    !is_error,
                    "case {case:?}: expected the stage's response, got the tool error {text:?}"
                );
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
                    serde_json::from_str::<Value>(served).unwrap_or(Value::Null),
                    "case {case:?}: expected the integration's body {served}, got {text:?}"
                );
            }
            Expected::NotAuthorized => {
                let (is_error, text) = tool_result(case, &answer);
                assert!(
                    is_error,
                    "case {case:?}: expected a tool error, got the result {text:?}"
                );
                let relayed = format!("{RELAYED_FAILURE_PREFIX}403{RELAYED_FAILURE_SEPARATOR}");
                assert!(
                    text.starts_with(&relayed),
                    "case {case:?}: expected the relay to open with {relayed:?}, got {text:?}"
                );
                for clause in [NOT_AUTHORIZED_CLAUSE, NO_IDENTITY_POLICY_CLAUSE] {
                    assert!(
                        text.contains(clause),
                        "case {case:?}: expected the refusal to carry {clause:?}, got {text:?}"
                    );
                }
                assert!(
                    text.contains(&api_id),
                    "case {case:?}: expected the refusal to name the method ARN of api \
                     {api_id:?}, got {text:?}"
                );
            }
            Expected::MissingMember(member) => {
                let (is_error, text) = tool_result(case, &answer);
                assert!(
                    is_error,
                    "case {case:?}: expected a tool error, got the result {text:?}"
                );
                assert!(
                    text.contains(&format!("'{member}'")),
                    "case {case:?}: expected the refusal to name the member {member:?}, got \
                     {text:?}"
                );
            }
            Expected::UnknownTool => {
                assert_eq!(
                    (
                        answer.body["error"]["code"].clone(),
                        answer.body["error"]["message"].clone(),
                    ),
                    (json!(-32602), json!(format!("Unknown tool: {name}"))),
                    "case {case:?}: expected the JSON-RPC error for a tool this gateway does \
                     not serve, got {}",
                    answer.body
                );
                assert!(
                    answer.body["result"].is_null(),
                    "case {case:?}: a refused call carries no result, got {}",
                    answer.body
                );
            }
        }
    }
}

/// RULE: the tools are projected from the api AS IT STANDS, so a target contributes nothing
/// until the stage it names is deployed, and the operations of that stage from then on.
#[tokio::test]
async fn a_target_advertises_nothing_until_the_stage_it_names_is_deployed() {
    let emulator = Emulator::new();
    let api_id = emulator.given_rest_api("deployment-order-api").await;
    let role_arn = emulator.given_role("DeploymentGatewayRole", None);
    let (gateway_id, url) = emulator.given_gateway("deploymentgateway", &role_arn).await;
    emulator.settle();
    emulator.given_target(&gateway_id, &api_id, false).await;
    emulator.settle();

    let before = emulator.advertised("the stage is not deployed yet", &url).await;
    assert!(
        before.is_empty(),
        "case \"the stage is not deployed yet\": expected no tool at all, got {before:?}"
    );

    emulator.given_deployment(&api_id).await;
    let after = emulator.advertised("the stage is deployed", &url).await;
    let mut expected: Vec<String> = ["listInventory", "putInventory", "listOpenOrders", "getItem"]
        .iter()
        .map(|tool| qualified(tool))
        .collect();
    expected.sort();
    assert_eq!(
        after, expected,
        "case \"the stage is deployed\": expected exactly {expected:?}, got {after:?}"
    );
}
