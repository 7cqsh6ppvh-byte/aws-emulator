// SPDX-License-Identifier: CC0-1.0

//! A WEBSOCKET api whose WHOLE estate — the api, its integration, its routes, the route
//! response that makes each of them two-way, the deployment and the stage that serves it — is
//! declared by a CloudFormation template, driven over a real socket.
//!
//! The rule under test:
//!
//! > **A resource an `AWS::ApiGatewayV2::*` declaration creates is the SAME resource that
//! > type's own create API makes, so a stage a stack deployed serves exactly what the same
//! > calls made directly would: the deployment a `AWS::ApiGatewayV2::Deployment` releases
//! > freezes the routes and integrations the api holds when the stack creates it, the stage
//! > that names that deployment through `DeploymentId` serves them, and a frame on that
//! > stage's socket is dispatched to the route the api's `RouteSelectionExpression` selects
//! > for it — the `$default` route where it selects nothing the api holds — and answered the
//! > body that route's integration returned.**
//!
//! `Api$RouteSelectionExpression` is "the route selection expression for the API"
//! (`$request.body.action` for messages naming their route in an `action` member),
//! `Route$RouteKey` gives `$default` as a WebSocket api's catch-all, and "to define a two-way
//! route, create a route response" (`CreateRouteResponse`) is what carries the integration's
//! answer back to the client that sent the frame.
//!
//! Four crates have to agree for that to hold — CloudFormation makes every create and orders
//! them, IAM holds the execution role the declared function names, Lambda holds that function
//! and RUNS it, and API Gateway v2 owns the socket and the dispatch — so the suite lives here
//! rather than in any one of them. Nothing asserted below is a value this emulator fills in:
//! every reply is a document the FUNCTION built out of the event the gateway handed it, so a
//! frame dispatched to the wrong route, or to no route at all, is read as a wrong or missing
//! reply.
//!
//! The rows span what the dispatch generalises over: a frame whose `action` names a route the
//! template declared (two of them, so one route answering every frame fails the row), and one
//! naming nothing the api holds, which the catch-all serves.
//!
//! What the sibling suites own and this one does not restate: the same socket's `$connect` /
//! `$disconnect` lifecycle over a DIRECTLY created api
//! ([`crate::apigatewayv2_websocket_lifecycle_watcher_push`], whose client this suite drives),
//! and the handshake statuses of a CFN-deployed MOCK estate
//! ([`crate::cloudformation_websocket_action_dispatch`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigatewayv2_websocket_lifecycle_watcher_push::Client;
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::outputs_of;
use crate::sns_lambda_subscription_permission_boundary::{
    cloudformation, iam, lambda, trust_policy, ACCOUNT, CREATE_COMPLETE, LOOK_INTERVAL,
};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The stack this suite deploys, and the stage its template declares.
const STACK: &str = "cfn-ws-route-dispatch";
const STAGE: &str = "prod";

/// The execution role the declared function names, created in IAM first so the template names
/// a role that service really holds.
const ROLE_NAME: &str = "cfn-ws-dispatch-exec";

/// The one function every route of the api fronts, under the name the template gives it.
const FUNCTION_NAME: &str = "cfn-ws-dispatch-handler";

/// The expression the api selects a route by: the one AWS documents for a WebSocket api whose
/// messages name their route in an `action` member.
const SELECTION_EXPRESSION: &str = "$request.body.action";

/// The three routes the template declares: the two actions and the catch-all every other
/// message is served by.
const PING_ROUTE: &str = "ping";
const SEND_MESSAGE_ROUTE: &str = "sendMessage";
const DEFAULT_ROUTE: &str = "$default";

/// The service principal a gateway invokes a route's function as, and the action it performs:
/// without this grant — which the template declares as an `AWS::Lambda::Permission` — the
/// invocation is never made.
const GATEWAY_PRINCIPAL: &str = "apigateway.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// How long a case waits for the function to report itself invocable: generous, because these
/// cases run beside every other suite of the workspace and a loaded host starts a runtime far
/// slower than an idle one. It bounds no behaviour asserted on below — what is waited for is
/// the CONDITION that Lambda reports the function ready.
const READY_BUDGET: Duration = Duration::from_secs(120);

/// The handler every route fronts, inline in the template exactly as a synthesised app carries
/// one: it reports the route the gateway dispatched the frame to and the action the frame
/// named, and returns that record as its body, which a two-way route relays back down the
/// socket the frame came from.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    reported = event.get("requestContext") or {}
    try:
        sent = json.loads(event.get("body") or "{}")
    except ValueError:
        sent = {}
    record = {
        "fn": context.function_name,
        "routeKey": reported.get("routeKey"),
        "eventType": reported.get("eventType"),
        "connectionId": reported.get("connectionId"),
        "action": sent.get("action"),
    }
    return {"statusCode": 200, "body": json.dumps(record)}
"#;

/// CloudFormation, IAM, AWS Lambda and API Gateway v2 over ONE engine, as
/// `core/router/src/lib.rs` mounts them: the stack's creates, the role it names, the function
/// its routes front and the socket the api is served on are all this one emulator's.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: a control-plane call carries a credential
    // scope so the router can name the target service, and the handshake below carries none,
    // as a WebSocket client of a published endpoint sends none.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(engine),
    );
    router
}

/// The template the stack is deployed from: the function and the grant that lets the gateway
/// invoke it, the WEBSOCKET api, ONE `AWS_PROXY` integration of that function, the three
/// routes over it each with the route response that makes it two-way, the deployment released
/// once those exist, and the stage that names it.
fn template() -> String {
    let mut resources = json!({
        "Handler": {
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": FUNCTION_NAME,
                "Role": format!("arn:aws:iam::{ACCOUNT}:role/{ROLE_NAME}"),
                "Runtime": "python3.12",
                "Handler": "index.lambda_handler",
                "Timeout": 30,
                "Code": { "ZipFile": HANDLER_SOURCE },
            },
        },
        "InvokePermission": {
            "Type": "AWS::Lambda::Permission",
            "Properties": {
                "FunctionName": { "Fn::GetAtt": ["Handler", "Arn"] },
                "Action": INVOKE_ACTION,
                "Principal": GATEWAY_PRINCIPAL,
            },
        },
        "Api": {
            "Type": "AWS::ApiGatewayV2::Api",
            "Properties": {
                "Name": format!("{STACK}-socket"),
                "ProtocolType": "WEBSOCKET",
                "RouteSelectionExpression": SELECTION_EXPRESSION,
            },
        },
        "Integration": {
            "Type": "AWS::ApiGatewayV2::Integration",
            "Properties": {
                "ApiId": { "Ref": "Api" },
                "IntegrationType": "AWS_PROXY",
                "IntegrationUri": { "Fn::GetAtt": ["Handler", "Arn"] },
                "IntegrationMethod": "POST",
            },
        },
    });
    let mut released_after: Vec<String> = Vec::new();
    for (logical, route_key) in declared_routes() {
        let route = format!("{logical}Route");
        let response = format!("{logical}RouteResponse");
        resources[&route] = json!({
            "Type": "AWS::ApiGatewayV2::Route",
            "Properties": {
                "ApiId": { "Ref": "Api" },
                "RouteKey": route_key,
                "Target": { "Fn::Join": ["/", ["integrations", { "Ref": "Integration" }]] },
            },
        });
        resources[&response] = json!({
            "Type": "AWS::ApiGatewayV2::RouteResponse",
            "Properties": {
                "ApiId": { "Ref": "Api" },
                "RouteId": { "Ref": route },
                "RouteResponseKey": "$default",
            },
        });
        released_after.push(route);
        released_after.push(response);
    }
    // A deployment "is an immutable representation of an API" (the `Deployment` shape's own
    // doc), so the template releases it only once every route and route response of the api
    // exists — which is what `DependsOn` states and what a real template carries.
    resources["Deployment"] = json!({
        "Type": "AWS::ApiGatewayV2::Deployment",
        "DependsOn": released_after,
        "Properties": { "ApiId": { "Ref": "Api" } },
    });
    resources["Stage"] = json!({
        "Type": "AWS::ApiGatewayV2::Stage",
        "Properties": {
            "ApiId": { "Ref": "Api" },
            "StageName": STAGE,
            "DeploymentId": { "Ref": "Deployment" },
        },
    });
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            "ApiId": { "Value": { "Ref": "Api" } },
            "ApiEndpoint": { "Value": { "Fn::GetAtt": ["Api", "ApiEndpoint"] } },
        },
    })
    .to_string()
}

/// The routes the template declares: the logical id each is declared under and its `RouteKey`.
fn declared_routes() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Ping", PING_ROUTE),
        ("SendMessage", SEND_MESSAGE_ROUTE),
        ("Default", DEFAULT_ROUTE),
    ]
}

/// Create the execution role the template names, where IAM holds it: trusted by Lambda, which
/// is what lets that service be handed the role at all. The handler calls no other service, so
/// the role carries no identity policy.
async fn execution_role(router: &MultiServiceRouter) {
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", ROLE_NAME),
            ("AssumeRolePolicyDocument", &trust_policy()),
        ],
    )
    .await;
}

/// Poll `GetFunctionConfiguration` until Lambda first reports the function `Active` — "the
/// function is ready to be invoked" (`FunctionConfiguration$State`) — with no update in
/// flight. The spans are that service's own, so nothing here sleeps a fixed span on its behalf.
async fn wait_until_invocable(router: &MultiServiceRouter, case: &str) {
    let deadline = Instant::now() + READY_BUDGET;
    loop {
        let (_status, read) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION_NAME}/configuration"),
            None,
        )
        .await;
        let active = read.get("State").and_then(Value::as_str) == Some("Active");
        let settled = read
            .get("LastUpdateStatus")
            .and_then(Value::as_str)
            .is_none_or(|status| status != "InProgress");
        if active && settled {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: Lambda never reported {FUNCTION_NAME} invocable, last read {read}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Deploy the stack and answer the outputs it published, having waited for it to report itself
/// complete.
async fn deployed(router: &MultiServiceRouter, case: &str) -> BTreeMap<String, String> {
    cloudformation(
        router,
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", &template())],
    )
    .await;
    let (status, described) = wait_for_stack_status(router, STACK, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {status} with {described}"
    );
    outputs_of(&described)
}

/// One row: the frame a client sends, and the route the api has to dispatch it to.
struct Row {
    case: &'static str,
    /// The message, as a client writes it on the socket.
    message: &'static str,
    /// The `routeKey` the serving route's own event reports.
    route_key: &'static str,
    /// The `action` the frame named, which the handler echoes out of the body it was handed.
    action: Option<&'static str>,
}

/// The rows span what the dispatch generalises over: a frame naming either of the two declared
/// action routes, one naming a route the api does not hold, and one naming no action at all —
/// both of the last two served by the catch-all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a frame whose action names the ping route",
            message: r#"{"action":"ping"}"#,
            route_key: PING_ROUTE,
            action: Some(PING_ROUTE),
        },
        Row {
            case: "a frame whose action names the sendMessage route",
            message: r#"{"action":"sendMessage"}"#,
            route_key: SEND_MESSAGE_ROUTE,
            action: Some(SEND_MESSAGE_ROUTE),
        },
        Row {
            case: "a frame whose action names no route of the api",
            message: r#"{"action":"nope"}"#,
            route_key: DEFAULT_ROUTE,
            action: Some("nope"),
        },
        Row {
            case: "a frame naming no action at all",
            message: r#"{"greeting":"hello"}"#,
            route_key: DEFAULT_ROUTE,
            action: None,
        },
    ]
}

/// RULE: the stage a stack deployed serves the routes the stack created, and each frame is
/// dispatched to the route the api's `RouteSelectionExpression` selects for it.
///
/// On the MULTI-THREADED flavour, as the sibling suite that drives this socket is: the api's
/// own listener task, the runtime of the function its routes front and this test's client all
/// have to make progress at the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stack_declared_websocket_api_dispatches_each_frame_to_its_own_route() {
    let case = "a WEBSOCKET api declared entirely by a CloudFormation template";
    let router = emulator();
    execution_role(&router).await;
    let outputs = deployed(&router, case).await;
    let announced = outputs
        .get("ApiEndpoint")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no ApiEndpoint: {outputs:?}"));
    wait_until_invocable(&router, case).await;

    let mut client = Client::open(case, &announced, &format!("/{STAGE}")).await;
    for row in rows() {
        let case = row.case;
        client.send(case, row.message).await;
        let replied = client.record(case, "the two-way route's reply").await;
        for (member, expected) in [
            ("fn", Some(FUNCTION_NAME)),
            ("routeKey", Some(row.route_key)),
            ("eventType", Some("MESSAGE")),
            ("action", row.action),
        ] {
            let actual = replied.get(member).and_then(Value::as_str);
            assert_eq!(
                actual, expected,
                "case {case:?}: the reply must report {member} {expected:?}, got {actual:?} \
                 ({replied})"
            );
        }
        let connection_id = replied.get("connectionId").and_then(Value::as_str);
        assert!(
            connection_id.is_some_and(|id| !id.is_empty()),
            "case {case:?}: the reply must report the connection id the handshake minted, got \
             {connection_id:?} ({replied})"
        );
    }
    client.close(case).await;

    // The api the stack created is the one API Gateway v2 holds, under the id the stack
    // published: the socket above is that api's own data plane.
    let api_id = outputs
        .get("ApiId")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no ApiId: {outputs:?}"));
    let (status, api) = apigatewayv2(&router, "GET", &format!("/v2/apis/{api_id}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetApi for {api_id:?}, got {status} {api}"
    );
    assert_eq!(
        api.get("apiEndpoint").and_then(Value::as_str),
        Some(announced.as_str()),
        "case {case:?}: expected the published ApiEndpoint to be the address that service \
         announces, got {api}"
    );
}

/// One API Gateway v2 read over its restJson1 wire, as `(status, parsed body)`.
async fn apigatewayv2(router: &MultiServiceRouter, method: &str, uri: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("apigateway.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/apigateway\
                 /aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}
