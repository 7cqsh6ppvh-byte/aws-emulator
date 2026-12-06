// SPDX-License-Identifier: CC0-1.0

//! What an AWS SAM API event states about the INTEGRATION generated for it, end to end: the
//! stack deploys and API Gateway holds that integration tuned the way the template asked.
//!
//! The rule under test: **the `AWS::Serverless-2016-10-31` transform carries the members an
//! API event states about the integration it generates onto that integration — an `HttpApi`
//! event's `PayloadFormatVersion` ("specifies the format of the payload sent to an HTTP API
//! Lambda integration", `Integration$PayloadFormatVersion`) and either event type's
//! `TimeoutInMillis` ("custom timeout", `Integration$TimeoutInMillis`) — so API Gateway's own
//! read reports exactly the stated value, and the service's default stands only where the
//! event states none.** The defaults that stand are the ones each service documents:
//! `2.0` for an HTTP API's payload format version, 30000 ms for an HTTP API's integration
//! timeout (`IntegerWithLengthBetween50And30000`, range 50..30000) and 29000 ms for a REST
//! API's ("the default value is 29,000 milliseconds").
//!
//! Why it matters: a template pins payload format `1.0` because its handler reads `1.0`
//! fields, and pins a timeout because its backend is slower or faster than the default. An
//! expansion that drops either hands the function a different event shape than AWS does and
//! waits a different span for it.
//!
//! Two crates have to agree for the rule to hold (CloudFormation expands the macro and imports
//! the definition it generates; API Gateway v2 — or API Gateway for a REST api — reads that
//! definition and holds the integrations), so the suite lives here and drives the emulator's
//! own assembled service set.
//!
//! The rows differ along what the rule generalises over: which of the two members the event
//! states (each alone, both, neither), the value stated (both published bounds of the timeout
//! range and a value inside it; both payload format versions), whether the value is written
//! out or comes from a template `Parameter`, whether the api is the implicit one the macro adds
//! or one the template declares, and the API type (`HttpApi` and `Api` events). The last test
//! reads the stated payload format version back off the function the deployed route RUNS.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{elements, form_encode, outputs_of};

/// The Region every request here is signed for, and so the Region the stack's resources
/// belong to.
const REGION: &str = "us-east-1";

/// The macro the AWS Serverless Application Model is published as.
const TRANSFORM: &str = "AWS::Serverless-2016-10-31";

/// The `StackStatus` the rule is stated about.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The logical id of the HTTP api the macro adds for the `HttpApi` events that name none.
const IMPLICIT_HTTP_API: &str = "ServerlessHttpApi";

/// The defaults that stand where an event states nothing: `PayloadFormatVersion`'s own
/// ("Default: 2.0") and the integration timeout each API type documents — 30000 ms for an
/// HTTP api (`Integration$TimeoutInMillis`, whose HTTP-api member is an integer "with a value
/// between [50-30000]") and 29000 ms for a REST one ("the default value is 29,000
/// milliseconds or 29 seconds").
const DEFAULT_PAYLOAD_FORMAT_VERSION: &str = "2.0";
const DEFAULT_HTTP_TIMEOUT: i64 = 30_000;
const DEFAULT_REST_TIMEOUT: i64 = 29_000;

/// The published bounds of an HTTP api's integration timeout, from the range above: a row
/// states each of them, so the rule is read at the edges of what the member admits and not
/// only in the middle.
const SMALLEST_HTTP_TIMEOUT: i64 = 50;
const LARGEST_HTTP_TIMEOUT: i64 = 30_000;

/// How long to wait between polls of a clock-owed transition, and how long to keep looking.
const POLL: Duration = Duration::from_millis(50);
const DEADLINE: Duration = Duration::from_secs(120);

/// One answered request: its status and its body verbatim.
struct Answered {
    status: u16,
    body: Bytes,
}

impl Answered {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The emulator as it is ASSEMBLED, on one engine: the stack's apis and functions are held by
/// the same router every read below reaches.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: a control-plane call carries a credential
    // scope so the router can name the target service, and the invoke of a published endpoint
    // carries none, as a client of a public HTTP api sends none.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        body,
    }
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> Answered {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    dispatch(
        router,
        "POST",
        &format!("cloudformation.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization("cloudformation")),
        ],
        Bytes::from(body),
    )
    .await
}

/// One API Gateway control-plane read, over the wire of whichever of the two services serves
/// it: both sign as `apigateway`, and the path is what names the operation.
async fn apigateway(router: &MultiServiceRouter, case: &str, path: &str) -> Value {
    let answered = dispatch(
        router,
        "GET",
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from GET {path}, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// Deploy one template as a stack, wait for it to settle and answer what `DescribeStacks`
/// then reported — every row's setup.
async fn deployed(router: &MultiServiceRouter, stack: &str, template: &str) -> String {
    let created = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            // The role the transform synthesizes for the function is acknowledged with
            // CAPABILITY_IAM, and the macro itself with CAPABILITY_AUTO_EXPAND.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ],
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup: expected HTTP 200 from CreateStack for {stack}, got {} with {:?}",
        created.status,
        created.text()
    );
    let (reached, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    let failures = if reached == CREATE_COMPLETE {
        Vec::new()
    } else {
        let events = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
        elements(&events.text(), "ResourceStatusReason")
    };
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected {stack} to reach {CREATE_COMPLETE}, got {described} with resource \
         failures {failures:?}"
    );
    described
}

/// The value of one stack output.
fn output(described: &str, name: &str) -> String {
    outputs_of(described)
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("setup: no {name} output in {described}"))
}

/// The integration behind one route of an HTTP api, found the way a client finds it: the route
/// whose `RouteKey` the row states names its integration in its `Target`
/// (`integrations/<IntegrationId>`), and `GetIntegration` reports that integration.
async fn http_integration(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_key: &str,
) -> Value {
    let routes = apigateway(router, case, &format!("/v2/apis/{api_id}/routes")).await;
    let target = routes
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|route| route.get("routeKey").and_then(Value::as_str) == Some(route_key))
        })
        .and_then(|route| route.get("target").and_then(Value::as_str))
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            panic!("case {case:?}: no route {route_key:?} with a target in {routes}")
        });
    let integration_id = target.rsplit('/').next().unwrap_or_default();
    apigateway(
        router,
        case,
        &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
    )
    .await
}

/// One `HttpApi` event and what the integration it generates must then be.
struct HttpRow {
    case: &'static str,
    /// The key the function's `Events` map carries the event under.
    event: &'static str,
    /// The path and method the event routes, and so the route key the api holds it under.
    path: &'static str,
    method: &'static str,
    /// The api the event names, where it names one: `None` for the implicit api.
    api: Option<&'static str>,
    /// `PayloadFormatVersion` as the event states it, where it states one.
    payload_format_version: Option<fn() -> Value>,
    /// `TimeoutInMillis` as the event states it, where it states one.
    timeout_in_millis: Option<i64>,
    /// What API Gateway v2 must then report for that integration.
    expected_payload_format_version: &'static str,
    expected_timeout_in_millis: i64,
}

/// The payload format version a row states as a literal, and the one it states through the
/// template's own `Format` parameter — a value the expansion cannot resolve itself, so it has
/// to survive as the expression that resolves to it.
fn stated_one_zero() -> Value {
    json!("1.0")
}

fn stated_two_zero() -> Value {
    json!("2.0")
}

fn parameterised() -> Value {
    json!({ "Ref": "Format" })
}

/// The logical id of the HTTP api the template declares beside the implicit one, and the name
/// the template gives the function every event routes to — stated, so the invoke below can
/// wait for that function by name.
const DECLARED_HTTP_API: &str = "Declared";
const TUNED_FUNCTION: &str = "tuned-handler";

const HTTP_ROWS: &[HttpRow] = &[
    HttpRow {
        case: "an event that pins payload format 1.0 and a timeout inside the range",
        event: "Pinned",
        path: "/v",
        method: "get",
        api: None,
        payload_format_version: Some(stated_one_zero),
        timeout_in_millis: Some(5_000),
        expected_payload_format_version: "1.0",
        expected_timeout_in_millis: 5_000,
    },
    HttpRow {
        case: "an event that states payload format 2.0 and the smallest timeout the member \
               admits",
        event: "Brief",
        path: "/brief",
        method: "post",
        api: None,
        payload_format_version: Some(stated_two_zero),
        timeout_in_millis: Some(SMALLEST_HTTP_TIMEOUT),
        expected_payload_format_version: "2.0",
        expected_timeout_in_millis: SMALLEST_HTTP_TIMEOUT,
    },
    HttpRow {
        case: "an event that states only the largest timeout the member admits, so the \
               payload format version defaults",
        event: "Patient",
        path: "/patient",
        method: "put",
        api: None,
        payload_format_version: None,
        timeout_in_millis: Some(LARGEST_HTTP_TIMEOUT),
        expected_payload_format_version: DEFAULT_PAYLOAD_FORMAT_VERSION,
        expected_timeout_in_millis: LARGEST_HTTP_TIMEOUT,
    },
    HttpRow {
        case: "an event that states only the payload format version, so the timeout defaults",
        event: "FormatOnly",
        path: "/format-only",
        method: "delete",
        api: None,
        payload_format_version: Some(stated_one_zero),
        timeout_in_millis: None,
        expected_payload_format_version: "1.0",
        expected_timeout_in_millis: DEFAULT_HTTP_TIMEOUT,
    },
    HttpRow {
        case: "an event that states neither, so both defaults stand",
        event: "Plain",
        path: "/plain",
        method: "get",
        api: None,
        payload_format_version: None,
        timeout_in_millis: None,
        expected_payload_format_version: DEFAULT_PAYLOAD_FORMAT_VERSION,
        expected_timeout_in_millis: DEFAULT_HTTP_TIMEOUT,
    },
    HttpRow {
        case: "an event whose payload format version comes from a template parameter, routed \
               through an api the template declares",
        event: "Declared",
        path: "/declared",
        method: "any",
        api: Some(DECLARED_HTTP_API),
        payload_format_version: Some(parameterised),
        timeout_in_millis: Some(9_000),
        expected_payload_format_version: "1.0",
        expected_timeout_in_millis: 9_000,
    },
];

/// The route key an api holds one row's route under: the method it was declared with,
/// upper-cased, and the path — `ANY` for the event that answers every method.
fn route_key(row: &HttpRow) -> String {
    format!("{} {}", row.method.to_ascii_uppercase(), row.path)
}

/// The handler every function here is deployed with: it answers with the `version` member of
/// the event it was handed, which is what the payload format version the integration carries
/// decides.
const HANDLER_SOURCE: &str = r#"
import json


def handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"version": event.get("version")}),
    }
"#;

/// The template the HTTP rows deploy: one function carrying every row's event, the api one of
/// them names, and the parameter one of them reads its payload format version from.
fn http_template() -> String {
    let mut events = json!({});
    for row in HTTP_ROWS {
        let mut properties = json!({ "Path": row.path, "Method": row.method });
        let members = properties
            .as_object_mut()
            .expect("the event's properties are an object");
        if let Some(api) = row.api {
            members.insert("ApiId".to_string(), json!({ "Ref": api }));
        }
        if let Some(version) = row.payload_format_version {
            members.insert("PayloadFormatVersion".to_string(), version());
        }
        if let Some(timeout) = row.timeout_in_millis {
            members.insert("TimeoutInMillis".to_string(), json!(timeout));
        }
        events[row.event] = json!({ "Type": "HttpApi", "Properties": properties });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Transform": TRANSFORM,
        "Parameters": { "Format": { "Type": "String", "Default": "1.0" } },
        "Resources": {
            DECLARED_HTTP_API: {
                "Type": "AWS::Serverless::HttpApi",
                "Properties": { "StageName": "$default" },
            },
            "Handler": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "FunctionName": TUNED_FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "InlineCode": HANDLER_SOURCE,
                    "Events": events,
                },
            },
        },
        "Outputs": {
            "ImplicitApiId": { "Value": { "Ref": IMPLICIT_HTTP_API } },
            "DeclaredApiId": { "Value": { "Ref": DECLARED_HTTP_API } },
            "Endpoint": { "Value": { "Fn::GetAtt": [IMPLICIT_HTTP_API, "ApiEndpoint"] } },
        },
    })
    .to_string()
}

#[tokio::test]
async fn an_http_api_events_payload_format_and_timeout_reach_the_integration_it_generates() {
    let router = emulator();
    let described = deployed(
        &router,
        "sam-httpapi-event-integration-tuning",
        &http_template(),
    )
    .await;
    let implicit = output(&described, "ImplicitApiId");
    let declared = output(&described, "DeclaredApiId");

    for row in HTTP_ROWS {
        let case = row.case;
        let api_id = if row.api.is_some() { &declared } else { &implicit };
        let key = route_key(row);
        let integration = http_integration(&router, case, api_id, &key).await;
        let reported_version = integration
            .get("payloadFormatVersion")
            .and_then(Value::as_str);
        assert_eq!(
            reported_version,
            Some(row.expected_payload_format_version),
            "case {case:?}: expected the integration behind {key:?} to carry payload format \
             version {:?}, got {reported_version:?} in {integration}",
            row.expected_payload_format_version
        );
        let reported_timeout = integration.get("timeoutInMillis").and_then(Value::as_i64);
        assert_eq!(
            reported_timeout,
            Some(row.expected_timeout_in_millis),
            "case {case:?}: expected the integration behind {key:?} to carry a timeout of {} \
             ms, got {reported_timeout:?} in {integration}",
            row.expected_timeout_in_millis
        );
        let reported_type = integration.get("integrationType").and_then(Value::as_str);
        assert_eq!(
            reported_type,
            Some("AWS_PROXY"),
            "case {case:?}: expected the route {key:?} to be served by a Lambda proxy \
             integration, got {reported_type:?} in {integration}"
        );
    }
}

/// One `Api` (REST) event and the timeout the integration it generates must then carry. A REST
/// integration carries no payload format version at all, so a row states none.
struct RestRow {
    case: &'static str,
    event: &'static str,
    path: &'static str,
    timeout_in_millis: Option<i64>,
    expected_timeout_in_millis: i64,
}

/// The smallest timeout a REST integration admits ("custom timeout between 50 and 29,000
/// milliseconds", `Integration$timeoutInMillis`), and the largest.
const SMALLEST_REST_TIMEOUT: i64 = 50;
const LARGEST_REST_TIMEOUT: i64 = 29_000;

const REST_ROWS: &[RestRow] = &[
    RestRow {
        case: "a REST event that states a timeout inside the range",
        event: "Pinned",
        path: "/v",
        timeout_in_millis: Some(5_000),
        expected_timeout_in_millis: 5_000,
    },
    RestRow {
        case: "a REST event that states the smallest timeout the member admits",
        event: "Brief",
        path: "/brief",
        timeout_in_millis: Some(SMALLEST_REST_TIMEOUT),
        expected_timeout_in_millis: SMALLEST_REST_TIMEOUT,
    },
    RestRow {
        case: "a REST event that states the largest timeout the member admits",
        event: "Patient",
        path: "/patient",
        timeout_in_millis: Some(LARGEST_REST_TIMEOUT),
        expected_timeout_in_millis: LARGEST_REST_TIMEOUT,
    },
    RestRow {
        case: "a REST event that states none, so the documented default stands",
        event: "Plain",
        path: "/plain",
        timeout_in_millis: None,
        expected_timeout_in_millis: DEFAULT_REST_TIMEOUT,
    },
];

/// The logical id of the REST api those events are routed through.
const DECLARED_REST_API: &str = "Web";

/// The template the REST rows deploy: one declared `AWS::Serverless::Api` and one function
/// carrying every row's `Api` event.
fn rest_template() -> String {
    let mut events = json!({});
    for row in REST_ROWS {
        let mut properties = json!({
            "Path": row.path,
            "Method": "get",
            "RestApiId": { "Ref": DECLARED_REST_API },
        });
        if let (Some(timeout), Some(members)) = (row.timeout_in_millis, properties.as_object_mut())
        {
            members.insert("TimeoutInMillis".to_string(), json!(timeout));
        }
        events[row.event] = json!({ "Type": "Api", "Properties": properties });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Transform": TRANSFORM,
        "Resources": {
            DECLARED_REST_API: {
                "Type": "AWS::Serverless::Api",
                "Properties": { "StageName": "test" },
            },
            "Handler": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "InlineCode": HANDLER_SOURCE,
                    "Events": events,
                },
            },
        },
        "Outputs": { "ApiId": { "Value": { "Ref": DECLARED_REST_API } } },
    })
    .to_string()
}

/// The id of the resource of `api` whose full path is `path`.
async fn rest_resource_id(
    router: &MultiServiceRouter,
    case: &str,
    api: &str,
    path: &str,
) -> String {
    let page = apigateway(router, case, &format!("/restapis/{api}/resources")).await;
    page.get("item")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("path").and_then(Value::as_str) == Some(path))
        })
        .and_then(|item| item.get("id").and_then(Value::as_str))
        .map(ToString::to_string)
        .unwrap_or_else(|| panic!("case {case:?}: the api holds no resource at {path:?}: {page}"))
}

#[tokio::test]
async fn a_rest_api_events_timeout_reaches_the_integration_it_generates() {
    let router = emulator();
    let described = deployed(
        &router,
        "sam-rest-api-event-integration-tuning",
        &rest_template(),
    )
    .await;
    let api_id = output(&described, "ApiId");

    for row in REST_ROWS {
        let case = row.case;
        let resource = rest_resource_id(&router, case, &api_id, row.path).await;
        let integration = apigateway(
            &router,
            case,
            &format!("/restapis/{api_id}/resources/{resource}/methods/GET/integration"),
        )
        .await;
        let reported = integration.get("timeoutInMillis").and_then(Value::as_i64);
        assert_eq!(
            reported,
            Some(row.expected_timeout_in_millis),
            "case {case:?}: expected the integration of GET {} to carry a timeout of {} ms, \
             got {reported:?} in {integration}",
            row.path,
            row.expected_timeout_in_millis
        );
    }
}

/// `GetFunctionConfiguration` on one function, as a client of the declared name reads it.
async fn function_configuration(router: &MultiServiceRouter, name: &str) -> Answered {
    dispatch(
        router,
        "GET",
        &format!("lambda.{REGION}.amazonaws.com"),
        &format!("/2015-03-31/functions/{name}/configuration"),
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("lambda")),
        ],
        Bytes::new(),
    )
    .await
}

/// Poll `GetFunctionConfiguration` until Lambda first reports the function `Active`. The span
/// is that service's own, so nothing here sleeps a fixed span on its behalf.
async fn wait_until_active(router: &MultiServiceRouter, name: &str) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let reported = function_configuration(router, name).await;
        if reported.json().get("State").and_then(Value::as_str) == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup: Lambda never reported {name} Active; last answer {:?}",
            reported.text()
        );
        tokio::time::sleep(POLL).await;
    }
}

/// An announced `ApiEndpoint` split into the authority a request is addressed to and the path
/// prefix it carries: this emulator announces its own address with the api's id in the path,
/// while the form `Api$ApiEndpoint` documents carries the id in the host and no path at all. A
/// client dials whichever it was handed, which is what this suite does.
fn addressed(endpoint: &str) -> (String, String) {
    let authority_and_path = endpoint
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(endpoint)
        .trim_end_matches('/');
    match authority_and_path.split_once('/') {
        Some((authority, path)) => (authority.to_string(), format!("/{path}")),
        None => (authority_and_path.to_string(), String::new()),
    }
}

/// The payload format version the integration carries is the format the FUNCTION is handed:
/// the event's own `version` member, which the handler answers with. Only the rows whose route
/// the implicit api serves on a timeout generous enough for a run are driven here.
///
/// The emulator boots a multi-thread runtime, and the seam that serves an invoke performs the
/// route's integration as a task of the runtime it is served on, so this drives the router on
/// that same flavour.
#[tokio::test(flavor = "multi_thread")]
async fn the_stated_payload_format_version_is_the_one_the_deployed_route_runs_the_function_on() {
    let router = emulator();
    let described = deployed(
        &router,
        "sam-httpapi-event-payload-format-run",
        &http_template(),
    )
    .await;
    let (authority, prefix) = addressed(&output(&described, "Endpoint"));
    wait_until_active(&router, TUNED_FUNCTION).await;

    for row in HTTP_ROWS
        .iter()
        .filter(|row| row.api.is_none() && row.expected_timeout_in_millis >= 5_000)
    {
        let case = row.case;
        let path = format!("{prefix}{}", row.path);
        let served = dispatch(
            &router,
            &row.method.to_ascii_uppercase(),
            &authority,
            &path,
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(
            served.status,
            200,
            "case {case:?}: expected HTTP 200 from {} {authority}{path}, got {} with {:?}",
            row.method.to_ascii_uppercase(),
            served.status,
            served.text()
        );
        let answered = served.json();
        let reported = answered.get("version").and_then(Value::as_str);
        assert_eq!(
            reported,
            Some(row.expected_payload_format_version),
            "case {case:?}: expected the function to have been handed a {:?} event, got \
             {reported:?} in {answered}",
            row.expected_payload_format_version
        );
    }
}
