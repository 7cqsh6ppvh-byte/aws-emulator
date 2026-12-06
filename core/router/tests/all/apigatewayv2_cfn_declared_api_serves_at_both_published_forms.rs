// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack that declares an HTTP api RESOURCE BY RESOURCE — the execution
//! role, the function, the invoke permission and the `AWS::ApiGatewayV2::{Api,Integration,Route,
//! Stage}` family, with no serverless transform at all — publishes, and what a client that was
//! handed that address is served at it. Driven on an emulator a client STARTED, over a real
//! socket.
//!
//! RULE: **the value `Api$ApiEndpoint` carries is "the URI of the API … The stage name is
//! TYPICALLY APPENDED to this URI to form a complete path to a deployed API stage", so an api
//! whose stack reached its terminal status serves its route at that address BOTH ways — with the
//! route path appended to the published URI, which is how the stage that serves the api's root
//! (`$default`, "the stage that serves an api's root") is reached, and with that stage's own name
//! appended first — and what is served there is decided by the api's own records: the route's
//! integration answers the actual request, the api's `CorsConfiguration` decides the
//! `Access-Control-*` answer of a preflight, and an api the stack no longer holds serves nothing
//! at the address it published (`404` `{"message":"Not Found"}`).**
//!
//! `Api$ApiEndpoint` and `Api$CorsConfiguration` are modelled (`smithy_query(query="shape",
//! shape="Api")`); the statuses and envelopes of the `execute-api` data plane are recorded
//! behaviour, since that plane is not modelled in Smithy.
//!
//! Three crates have to agree for any of it to hold — CloudFormation makes the create and the
//! update, IAM holds the execution role the template names, AWS Lambda runs the route's function
//! and API Gateway v2 mints the api, publishes the address and serves the stage — so the suite
//! lives here rather than in any one of them, and it runs on a STARTED emulator because the
//! position under test is a client holding nothing but the address the stack published.
//!
//! The rows span what the rule generalises over: which of the two published spellings of the
//! stage's address the request is made at (the bare published URI, and the one with the root
//! stage's own name appended), the request made there (the actual `GET` and the `OPTIONS`
//! preflight), and the phase of the stack the same address is dialled in (the api declared with a
//! CORS configuration, the configuration dropped in place, and the api replaced by another
//! declaration).
//!
//! What the sibling suite `crate::apigatewayv2_cfn_cors_removal_and_api_replacement` pins and this
//! one does not restate: the decoration's own members, and the same phases over a template whose
//! function is declared by the serverless transform. What is added here is the resource-by-resource
//! declaration (the role, the function and the permission written out), the SECOND published
//! spelling of the stage's address, and that the address of a replaced api stops serving.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{opt_element, outputs_of};

/// The account every ARN the template writes names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The origin the api's configuration admits, and the `MaxAge` it carries — inside the modelled
/// `range` of `Cors$MaxAge` (-1..86400).
const ALLOWED_ORIGIN: &str = "https://app.example.com";
const MAX_AGE: i64 = 300;

/// The route the stack declares, the path within the stage that matches it, and the name of the
/// stage that serves the api's root.
const ROUTE_KEY: &str = "GET /a";
const ROUTE_PATH: &str = "/a";
const DEFAULT_STAGE: &str = "$default";

/// The marker the function answers with: an answer carrying it is the route's integration
/// answering rather than the gateway deciding.
const MARKER: &str = "served-by-the-declared-function";

/// The statuses the data plane answers here: the function's own, the gateway's own preflight, and
/// the endpoint's own answer for a request no route of a served deployment matches.
const SERVED: u16 = 200;
const PREFLIGHT: u16 = 204;
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// How long the suite waits for work the emulator owes — a stack settling, an address settling on
/// what it serves — and how long between two looks. Generous on purpose, so a loaded host never
/// decides the outcome; nothing here asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the template states inline, the way a template carries one: it answers its own
/// marker and the route key the event reports, both from the event the gateway built, so an answer
/// carrying them is the function's own.
const HANDLER_SOURCE: &str = r#"import json
import os


def handler(event, context):
    body = {
        "marker": os.environ["MARKER"],
        "routeKey": event["requestContext"]["routeKey"],
        "rawPath": event["rawPath"],
        "stage": event["requestContext"]["stage"],
    }
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps(body),
    }
"#;

/// Which phase of the deployment a template states, named as the stack's own parameter states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The api declares a CORS configuration.
    Cors,
    /// The same api, with the configuration dropped.
    NoCors,
    /// The route repointed at a SECOND api declaration, which replaces the api it left.
    Replaced,
}

impl Phase {
    /// The value the stack's `Phase` parameter carries.
    fn stated(self) -> &'static str {
        match self {
            Self::Cors => "cors",
            Self::NoCors => "nocors",
            Self::Replaced => "replaced",
        }
    }

    /// The logical id of the api declaration the route points at in this phase.
    fn api_logical(self) -> &'static str {
        match self {
            Self::Cors | Self::NoCors => "Api",
            Self::Replaced => "ReplacementApi",
        }
    }
}

/// The template one phase of the stack carries: the execution role, the function, the invoke
/// permission and the api family, with the CORS configuration behind the stack's own condition.
fn template(stack: &str, phase: Phase) -> String {
    let logical = phase.api_logical();
    let api_properties = json!({
        "Name": format!("{stack}-{}", logical.to_lowercase()),
        "ProtocolType": "HTTP",
        "Description": "declared resource by resource",
        "CorsConfiguration": {
            "Fn::If": [
                "DeclaresCors",
                {
                    "AllowOrigins": [ALLOWED_ORIGIN],
                    "AllowMethods": ["GET"],
                    "AllowHeaders": ["content-type"],
                    "MaxAge": MAX_AGE,
                },
                { "Ref": "AWS::NoValue" },
            ],
        },
    });
    let mut resources = json!({
        "Role": {
            "Type": "AWS::IAM::Role",
            "Properties": {
                "RoleName": format!("{stack}-role"),
                "AssumeRolePolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": { "Service": "lambda.amazonaws.com" },
                        "Action": "sts:AssumeRole",
                    }],
                },
            },
        },
        "Backend": {
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": format!("{stack}-fn"),
                "Role": { "Fn::GetAtt": ["Role", "Arn"] },
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Timeout": 30,
                "Code": { "ZipFile": HANDLER_SOURCE },
                "Environment": { "Variables": { "MARKER": MARKER } },
            },
        },
        "Integration": {
            "Type": "AWS::ApiGatewayV2::Integration",
            "Properties": {
                "ApiId": { "Ref": logical },
                "IntegrationType": "AWS_PROXY",
                "IntegrationUri": { "Fn::GetAtt": ["Backend", "Arn"] },
                "IntegrationMethod": "POST",
                "PayloadFormatVersion": "2.0",
            },
        },
        "Route": {
            "Type": "AWS::ApiGatewayV2::Route",
            "Properties": {
                "ApiId": { "Ref": logical },
                "RouteKey": ROUTE_KEY,
                "Target": { "Fn::Join": ["/", ["integrations", { "Ref": "Integration" }]] },
            },
        },
        "Stage": {
            "Type": "AWS::ApiGatewayV2::Stage",
            "Properties": {
                "ApiId": { "Ref": logical },
                "StageName": DEFAULT_STAGE,
                "AutoDeploy": true,
            },
        },
        "InvokePermission": {
            "Type": "AWS::Lambda::Permission",
            "Properties": {
                "FunctionName": { "Fn::GetAtt": ["Backend", "Arn"] },
                "Action": "lambda:InvokeFunction",
                "Principal": "apigateway.amazonaws.com",
                "SourceArn": {
                    "Fn::Sub": format!(
                        "arn:aws:execute-api:${{AWS::Region}}:{ACCOUNT}:${{{logical}}}/*/*"
                    ),
                },
            },
        },
    });
    resources[logical] = json!({
        "Type": "AWS::ApiGatewayV2::Api",
        "Properties": api_properties,
    });
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {
            "Phase": { "Type": "String", "Default": "cors" },
        },
        "Conditions": {
            "DeclaresCors": { "Fn::Equals": [{ "Ref": "Phase" }, "cors"] },
        },
        "Resources": resources,
        "Outputs": {
            "ApiId": { "Value": { "Ref": logical } },
            "ApiEndpoint": { "Value": { "Fn::GetAtt": [logical, "ApiEndpoint"] } },
        },
    })
    .to_string()
}

/// Deploy one phase with `action` (`CreateStack` or `UpdateStack`), wait for the terminal status
/// `expected`, and answer the outputs it published.
fn deployed(
    emulator: &Started,
    case: &str,
    action: &str,
    stack: &str,
    phase: Phase,
    expected: &str,
) -> BTreeMap<String, String> {
    let body = template(stack, phase);
    let (status, accepted) = emulator.cloudformation(
        action,
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Parameters.member.1.ParameterKey", "Phase"),
            ("Parameters.member.1.ParameterValue", phase.stated()),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_NAMED_IAM"),
        ],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must be accepted, got {status} with {accepted}; the log:\n{}",
        emulator.log()
    );
    let (reported, described) = settled_stack(emulator, case, stack);
    assert_eq!(
        reported, expected,
        "case {case:?}: the stack must reach {expected}, got {reported:?} with {described}; the \
         log:\n{}",
        emulator.log()
    );
    outputs_of(&described)
}

/// Wait until the stack leaves every `_IN_PROGRESS` status, and answer `(that status, the
/// description)` — the condition a client that deployed a stack waits for.
fn settled_stack(emulator: &Started, case: &str, stack: &str) -> (String, String) {
    let giving_up_at = Instant::now() + BUDGET;
    let mut reported = String::new();
    let mut described = String::new();
    while Instant::now() < giving_up_at {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", stack)]);
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks must answer 200, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if !reported.ends_with("_IN_PROGRESS") && !reported.is_empty() {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    (reported, described)
}

/// The value `name` the stack published.
fn output(outputs: &BTreeMap<String, String>, case: &str, name: &str) -> String {
    outputs
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack must output {name:?}, got {outputs:?}"))
}

/// One signed API Gateway v2 control-plane call, answered as `(status, parsed body)`.
fn apigatewayv2(emulator: &Started, method: &str, path: &str) -> (u16, Value) {
    let (status, text) = emulator.call("apigateway", method, path, &[], Vec::new());
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// What one request to a published address was answered with.
#[derive(Debug, Clone)]
struct Answered {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answered {
    /// The `message` the gateway's own refusals carry, or the empty string for another answer.
    fn message(&self) -> String {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .as_ref()
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The value of the field `name`, matched the way a field name is (case-insensitively, RFC
    /// 9110 §5.1).
    fn field(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(field, _)| field.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// One member of the JSON body the function returns.
    fn member(&self, name: &str) -> Option<String> {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|body| {
                body.get(name)
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
    }

    /// Whether the body is the one the route's function returns.
    fn carries_the_functions_body(&self) -> bool {
        self.member("marker").as_deref() == Some(MARKER)
    }

    /// Every `Access-Control-*` field the answer carries.
    fn decoration(&self) -> Vec<(String, String)> {
        let mut named: Vec<(String, String)> = self
            .headers
            .iter()
            .filter(|(field, _)| field.to_ascii_lowercase().starts_with("access-control-"))
            .map(|(field, value)| (field.to_ascii_lowercase(), value.clone()))
            .collect();
        named.sort();
        named
    }
}

/// One request a CLIENT of the published stage makes, with no credential at all.
fn requested(emulator: &Started, url: &str, method: &str, headers: &[(&str, &str)]) -> Answered {
    let mut request = emulator.client().request(
        reqwest::Method::from_bytes(method.as_bytes()).expect("a usable method"),
        url,
    );
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send().unwrap_or_else(|error| {
        panic!(
            "nothing answered at {url}: {error}; the log:\n{}",
            emulator.log()
        )
    });
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    Answered {
        status,
        headers,
        body: response.text().unwrap_or_default(),
    }
}

/// Look until the request answers `status`, and answer the last answer seen: the CONDITION a
/// freshly deployed stage owes, rather than a span of time.
fn settled(
    emulator: &Started,
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    status: u16,
) -> Answered {
    let deadline = Instant::now() + BUDGET;
    loop {
        let answered = requested(emulator, url, method, headers);
        if answered.status == status || Instant::now() >= deadline {
            return answered;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// The browser fields a CORS PREFLIGHT carries (Fetch, "CORS-preflight request").
fn preflight_fields(origin: &str) -> Vec<(&str, &str)> {
    vec![
        ("origin", origin),
        ("access-control-request-method", "GET"),
        ("access-control-request-headers", "content-type"),
    ]
}

/// The two spellings of one route's address a client composes out of a published `ApiEndpoint`:
/// the route path appended to it, and the root stage's own name appended first.
fn addresses(endpoint: &str) -> [(&'static str, String); 2] {
    [
        ("the route path appended to the published URI", format!("{endpoint}{ROUTE_PATH}")),
        (
            "the root stage's own name appended to the published URI",
            format!("{endpoint}/{DEFAULT_STAGE}{ROUTE_PATH}"),
        ),
    ]
}

/// RULE: a stack that declares the api resource by resource serves its `$default` stage's route at
/// both spellings of the address it published, decorates the answer and the preflight from the
/// api's own `CorsConfiguration` while it declares one, keeps serving the same api in place once
/// the configuration is dropped, and serves nothing at the address of an api a later phase
/// replaced.
#[test]
fn a_resource_by_resource_stack_serves_its_default_stage_at_the_address_it_published() {
    let emulator = Started::start();
    let stack = "apigwv2-cfn-declared-api";

    // ---- Phase 1: the api is declared with a CORS configuration. ----
    let case = "the api the stack declared resource by resource";
    let outputs = deployed(
        &emulator,
        case,
        "CreateStack",
        stack,
        Phase::Cors,
        "CREATE_COMPLETE",
    );
    let api_id = output(&outputs, case, "ApiId");
    let endpoint = output(&outputs, case, "ApiEndpoint");
    assert!(
        endpoint.starts_with("https://"),
        "case {case:?}: the stack must publish an https address a client dials, got {endpoint:?}"
    );

    // Both spellings of the stage's address are served by the route's own integration, and the
    // event the function answers from names the route and the stage that served it.
    for (spelling, url) in addresses(&endpoint) {
        let served = settled(&emulator, &url, "GET", &[("origin", ALLOWED_ORIGIN)], SERVED);
        assert!(
            served.status == SERVED && served.carries_the_functions_body(),
            "case {case:?} / {spelling}: {url} must be served by the route's function, got \
             {served:?}; the log:\n{}",
            emulator.log()
        );
        assert_eq!(
            (
                served.member("routeKey").unwrap_or_default(),
                served.member("stage").unwrap_or_default()
            ),
            (ROUTE_KEY.to_string(), DEFAULT_STAGE.to_string()),
            "case {case:?} / {spelling}: the event must name the matched route and the serving \
             stage, got {served:?}"
        );
        assert_eq!(
            served.field("access-control-allow-origin"),
            Some(ALLOWED_ORIGIN),
            "case {case:?} / {spelling}: the served answer must echo the admitted origin, got \
             {served:?}"
        );
        // And the preflight the gateway answers itself, from the same configuration.
        let preflight = settled(
            &emulator,
            &url,
            "OPTIONS",
            &preflight_fields(ALLOWED_ORIGIN),
            PREFLIGHT,
        );
        assert_eq!(
            (
                preflight.status,
                preflight.field("access-control-allow-origin")
            ),
            (PREFLIGHT, Some(ALLOWED_ORIGIN)),
            "case {case:?} / {spelling}: the preflight must be answered from the api's own \
             configuration, got {preflight:?}; the log:\n{}",
            emulator.log()
        );
        assert_eq!(
            preflight.field("access-control-max-age"),
            Some(MAX_AGE.to_string().as_str()),
            "case {case:?} / {spelling}: the preflight must carry the configured MaxAge, got \
             {preflight:?}"
        );
    }

    // ---- Phase 2: the configuration is dropped, in place. ----
    let case = "the same api once its CORS configuration is dropped";
    let outputs = deployed(
        &emulator,
        case,
        "UpdateStack",
        stack,
        Phase::NoCors,
        "UPDATE_COMPLETE",
    );
    assert_eq!(
        output(&outputs, case, "ApiId"),
        api_id,
        "case {case:?}: dropping the configuration must keep the same api, got {outputs:?}"
    );
    for (spelling, url) in addresses(&endpoint) {
        let served = settled(&emulator, &url, "GET", &[("origin", ALLOWED_ORIGIN)], SERVED);
        assert!(
            served.status == SERVED && served.carries_the_functions_body(),
            "case {case:?} / {spelling}: {url} must still be served by the route's function, got \
             {served:?}; the log:\n{}",
            emulator.log()
        );
        assert_eq!(
            served.decoration(),
            Vec::new(),
            "case {case:?} / {spelling}: nothing decorates an answer once the configuration is \
             gone, got {served:?}"
        );
        let fell_through = settled(
            &emulator,
            &url,
            "OPTIONS",
            &preflight_fields(ALLOWED_ORIGIN),
            NOT_FOUND,
        );
        assert_eq!(
            (fell_through.status, fell_through.message().as_str()),
            (NOT_FOUND, NOT_FOUND_MESSAGE),
            "case {case:?} / {spelling}: the preflight must stop being answered, got \
             {fell_through:?}; the log:\n{}",
            emulator.log()
        );
    }

    // ---- Phase 3: the route is repointed at another api declaration, which replaces the api. ----
    let case = "the api the route was repointed at";
    let outputs = deployed(
        &emulator,
        case,
        "UpdateStack",
        stack,
        Phase::Replaced,
        "UPDATE_COMPLETE",
    );
    let replacement = output(&outputs, case, "ApiId");
    assert_ne!(
        replacement, api_id,
        "case {case:?}: repointing the route must deploy a NEW api, got {outputs:?}"
    );
    let (status, refused) = apigatewayv2(&emulator, "GET", &format!("/v2/apis/{api_id}"));
    assert_eq!(
        status, NOT_FOUND,
        "case {case:?}: GetApi on the api the update removed must be refused {NOT_FOUND}, got \
         {status} with {refused}; the log:\n{}",
        emulator.log()
    );
    // The address the replaced api published serves nothing of it any more...
    for (spelling, url) in addresses(&endpoint) {
        let gone = settled(&emulator, &url, "GET", &[], NOT_FOUND);
        assert_eq!(
            (gone.status, gone.message().as_str()),
            (NOT_FOUND, NOT_FOUND_MESSAGE),
            "case {case:?} / {spelling}: the address of a replaced api must serve nothing, got \
             {gone:?}; the log:\n{}",
            emulator.log()
        );
        assert!(
            !gone.carries_the_functions_body(),
            "case {case:?} / {spelling}: nothing of the route's function may answer there, got \
             {gone:?}"
        );
    }
    // ...while the replacement serves the same route at both spellings of ITS own address.
    let (status, read) = apigatewayv2(&emulator, "GET", &format!("/v2/apis/{replacement}"));
    assert_eq!(
        status, SERVED,
        "case {case:?}: GetApi on the replacement must answer {SERVED}, got {status} with {read}"
    );
    let replacement_endpoint = read
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    for (spelling, url) in addresses(&replacement_endpoint) {
        let served = settled(&emulator, &url, "GET", &[], SERVED);
        assert!(
            served.status == SERVED && served.carries_the_functions_body(),
            "case {case:?} / {spelling}: the replacement's own address must be served by the \
             route's function, got {served:?}; the log:\n{}",
            emulator.log()
        );
    }
}
