// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack that REMOVES an HTTP api's `CorsConfiguration` in place, and then
//! REPOINTS its route at another api, does to the data plane a client is dialling — driven on an
//! emulator a client STARTED, over a real socket, at the address the stack published.
//!
//! RULE: **an HTTP api's `Access-Control-*` answer is decided by the api's CURRENT
//! `CorsConfiguration` and by nothing else, whichever call last changed it — so a stack update
//! that merely drops the property is an in-place change of the SAME api (`CorsConfiguration` is a
//! member of `UpdateApi`, and the removal is the service's own `DeleteCorsConfiguration`): the
//! `ApiId` is kept, `GetApi` stops reporting the configuration, the actual request keeps being
//! served by the route's integration with no `Access-Control-*` field at all, and the preflight
//! the gateway used to answer itself falls through to route matching, which answers the
//! endpoint's own `404` `{"message":"Not Found"}` with no such field either. An update that
//! repoints the route at ANOTHER api declaration replaces the route and removes the api it left,
//! so that api's id resolves to nothing: `GetApi` on it is refused `NotFoundException`.**
//!
//! `Api$CorsConfiguration` is a `Cors` — "represents a CORS configuration. Supported only for
//! HTTP APIs" — whose `MaxAge` is "the number of seconds that the browser should cache preflight
//! request results" (`@range` -1..86400); `DeleteCorsConfiguration` is `DELETE
//! /v2/apis/{ApiId}/cors`, "deletes a CORS configuration". The statuses and envelopes of the
//! execute-api data plane are recorded behaviour: that plane is not modelled in Smithy.
//!
//! Three crates have to agree for any of it to hold — CloudFormation makes the create, the
//! in-place update and the replacement, AWS Lambda runs the route's function, and API Gateway v2
//! mints the api, publishes the address, serves the stage and decides the decoration — so the
//! suite lives here rather than in any one of them; and it is driven on a STARTED emulator
//! because the position under test is a client that was handed the stack's published endpoint and
//! has to make a CONNECTION to it with no credential at all.
//!
//! The rows span what the rule generalises over: the browser fields the request carries (none, the
//! origin the configuration admits, and an origin it does not), the request the fields are carried
//! on (the actual `GET` and the `OPTIONS` preflight), and the phase of the stack the same address
//! is dialled in (CORS declared, CORS dropped in place, the api replaced). The recorded case — the
//! allow-listed origin on the `GET` and on the preflight, either side of the in-place removal — is
//! among them.
//!
//! What the sibling suites pin and this one does not restate: the decoration itself against a
//! directly created api
//! (`crate::apigatewayv2_published_endpoint_enforcements_on_a_started_emulator`), and that a
//! stack's published endpoint is dialable at all
//! (`crate::cloudformation_published_api_endpoint_is_dialled_on_a_started_emulator`). What is
//! added here is the CloudFormation leg of the configuration's LIFETIME: dropped in place, and
//! then carried off with the api itself.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{opt_element, outputs_of};

/// The origin the api's configuration admits, and one it does not.
const ALLOWED_ORIGIN: &str = "https://app.example.com";
const FOREIGN_ORIGIN: &str = "https://other.example.test";

/// The `MaxAge` the configuration carries, inside the modelled range of `Cors$MaxAge` (-1..86400).
const MAX_AGE: i64 = 300;

/// The route the stack declares and the path within the `$default` stage that matches it.
const ROUTE_KEY: &str = "GET /a";
const ROUTE_PATH: &str = "/a";

/// The marker the function answers with: a `200` carrying it is the route's integration answering.
const MARKER: &str = "served-by-the-functions-own-body";

/// The statuses the data plane answers here: the function's own, the gateway's own preflight, and
/// the endpoint's own answer for a request no route of the served deployment matches.
const SERVED: u16 = 200;
const PREFLIGHT: u16 = 204;
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// How long the suite waits for work the emulator owes — a stack settling, an address settling on
/// what it serves — and how long between two looks. Generous on purpose, so a loaded host never
/// decides the outcome; nothing here asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the stack declares inline, as a synthesised app carries one: it answers its own
/// marker, the route key it was given and the payload format version of the event, so an answer
/// carrying them is the function's own.
const HANDLER_SOURCE: &str = "import json, os\n\
     def handler(event, context):\n    \
     body = {'marker': os.environ['MARKER'], 'routeKey': event.get('routeKey'),\n            \
     'version': event.get('version')}\n    \
     return {'statusCode': 200, 'headers': {'content-type': 'application/json'},\n            \
     'body': json.dumps(body)}\n";

/// Which phase of the deployment a template states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The api carries a `CorsConfiguration`.
    Cors,
    /// The same api, with the configuration DROPPED and the description changed — the in-place
    /// modification under test.
    NoCors,
    /// The route repointed at ANOTHER api declaration, which replaces the route and leaves the
    /// api it pointed at to be removed.
    Replaced,
}

/// The logical id the api is declared under in each phase: the first two phases state the same
/// api, and the third states a different declaration altogether, which is what repoints the route.
fn api_logical(phase: Phase) -> &'static str {
    match phase {
        Phase::Cors | Phase::NoCors => "Api",
        Phase::Replaced => "ApiNext",
    }
}

/// The template one phase of the stack carries.
fn template(stack: &str, phase: Phase) -> String {
    let logical = api_logical(phase);
    let mut api = json!({
        "Type": "AWS::ApiGatewayV2::Api",
        "Properties": {
            "Name": format!("{stack}-{}", logical.to_lowercase()),
            "ProtocolType": "HTTP",
            "Description": match phase {
                Phase::Cors => "the api while its CORS configuration is declared",
                Phase::NoCors => "the api once its CORS configuration is dropped",
                Phase::Replaced => "the api the route was repointed at",
            },
        },
    });
    if phase == Phase::Cors {
        api["Properties"]["CorsConfiguration"] = json!({
            "AllowOrigins": [ALLOWED_ORIGIN],
            "AllowMethods": ["GET"],
            "MaxAge": MAX_AGE,
        });
    }
    let resources = json!({
        "Backend": {
            "Type": "AWS::Serverless::Function",
            "Properties": {
                "FunctionName": format!("{stack}-fn"),
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Timeout": 30,
                "InlineCode": HANDLER_SOURCE,
                "Environment": { "Variables": { "MARKER": MARKER } },
            },
        },
        logical: api,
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
                "StageName": "$default",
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
                        "arn:aws:execute-api:${{AWS::Region}}:${{AWS::AccountId}}:${{{logical}}}/*/*"
                    ),
                },
            },
        },
    });
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": resources,
        "Outputs": {
            "ApiId": { "Value": { "Ref": logical } },
            "ApiEndpoint": { "Value": { "Fn::GetAtt": [logical, "ApiEndpoint"] } },
        },
    })
    .to_string()
}

/// Wait until the stack reaches a terminal status, and answer `(that status, the description)`.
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
        if reported.ends_with("_COMPLETE") || reported.ends_with("_FAILED") {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    (reported, described)
}

/// Plan one phase of the stack as a change set, wait until the plan is offered for execution,
/// and answer the described plan — the path a client that REVIEWS a change before applying it
/// takes.
fn planned(emulator: &Started, case: &str, stack: &str, plan: &str, phase: Phase) -> String {
    let body = template(stack, phase);
    let (status, accepted) = emulator.cloudformation(
        "CreateChangeSet",
        &[
            ("StackName", stack),
            ("ChangeSetName", plan),
            ("ChangeSetType", "UPDATE"),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChangeSet must be accepted, got {status} with {accepted}; the \
         log:\n{}",
        emulator.log()
    );
    let giving_up_at = Instant::now() + BUDGET;
    let mut described = String::new();
    let mut reported = (String::new(), String::new());
    while Instant::now() < giving_up_at {
        let (status, body) = emulator.cloudformation(
            "DescribeChangeSet",
            &[("StackName", stack), ("ChangeSetName", plan)],
        );
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeChangeSet must answer 200, got {status} with {body}"
        );
        reported = (
            opt_element(&body, "Status").unwrap_or_default(),
            opt_element(&body, "ExecutionStatus").unwrap_or_default(),
        );
        described = body;
        if reported.0.ends_with("_COMPLETE") || reported.0.ends_with("_FAILED") {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    assert_eq!(
        (reported.0.as_str(), reported.1.as_str()),
        ("CREATE_COMPLETE", "AVAILABLE"),
        "case {case:?}: the plan must be offered for execution, got {described}; the log:\n{}",
        emulator.log()
    );
    described
}

/// What one planned change says about one resource: the action it takes and whether it replaces
/// the resource — the two fields a client reviewing a plan reads.
fn planned_change(described: &str, logical: &str) -> Option<(String, String)> {
    crate::query_wire::nested_members_of(described)
        .into_iter()
        .filter_map(|change| crate::query_wire::block_of(change, "ResourceChange"))
        .find(|change| opt_element(change, "LogicalResourceId").as_deref() == Some(logical))
        .map(|change| {
            (
                opt_element(change, "Action").unwrap_or_default(),
                opt_element(change, "Replacement").unwrap_or_default(),
            )
        })
}

/// Execute the plan and wait for the stack's terminal status.
fn executed(emulator: &Started, case: &str, stack: &str, plan: &str, expected: &str) -> String {
    let (status, accepted) = emulator.cloudformation(
        "ExecuteChangeSet",
        &[("StackName", stack), ("ChangeSetName", plan)],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: ExecuteChangeSet must be accepted, got {status} with {accepted}; the \
         log:\n{}",
        emulator.log()
    );
    let (reported, described) = settled_stack(emulator, case, stack);
    assert_eq!(
        reported, expected,
        "case {case:?}: the executed plan must leave the stack {expected}, got {reported:?} with \
         {described}; the log:\n{}",
        emulator.log()
    );
    described
}

/// Deploy one phase of the stack with `action` (`CreateStack` or `UpdateStack`), wait for the
/// terminal status `expected`, and answer the outputs it published.
fn deployed(
    emulator: &Started,
    case: &str,
    action: &str,
    stack: &str,
    phase: Phase,
    expected: &str,
) -> std::collections::BTreeMap<String, String> {
    let body = template(stack, phase);
    let (status, accepted) = emulator.cloudformation(
        action,
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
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

/// The value `name` the stack published.
fn output(outputs: &std::collections::BTreeMap<String, String>, case: &str, name: &str) -> String {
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

/// What one request to the published address was answered with.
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

    /// The value of the field `name`, matched the way a field name is (case-insensitively,
    /// RFC 9110 §5.1).
    fn field(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(field, _)| field.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether the body is the one the route's function returns.
    fn carries_the_functions_body(&self) -> bool {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|body| {
                body.get("marker")
                    .and_then(Value::as_str)
                    .map(|marker| marker == MARKER)
            })
            .unwrap_or(false)
    }

    /// Every `Access-Control-*` field the answer carries — the only Origin-dependent difference
    /// there may be between two answers.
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

/// One request a CLIENT of the published stage makes: dialled at the address the stack published,
/// carrying whatever browser fields the case sends and no credential at all.
fn requested(
    emulator: &Started,
    endpoint: &str,
    method: &str,
    headers: &[(&str, &str)],
) -> Answered {
    let url = format!("{endpoint}{ROUTE_PATH}");
    let mut request = emulator.client().request(
        reqwest::Method::from_bytes(method.as_bytes()).expect("a usable method"),
        &url,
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

/// The browser fields a CORS PREFLIGHT carries: the origin it is made from and the method, and the
/// header, the user agent is asking about (Fetch, "CORS-preflight request").
fn preflight_fields(origin: &str) -> Vec<(&str, &str)> {
    vec![
        ("origin", origin),
        ("access-control-request-method", "GET"),
        ("access-control-request-headers", "content-type"),
    ]
}

/// Look until the request `method` with `headers` at `endpoint` answers `status`, and answer the
/// last answer seen: the condition the deployment owes, rather than a span.
fn settled(
    emulator: &Started,
    endpoint: &str,
    method: &str,
    headers: &[(&str, &str)],
    status: u16,
) -> Answered {
    let deadline = Instant::now() + BUDGET;
    loop {
        let answered = requested(emulator, endpoint, method, headers);
        if answered.status == status || Instant::now() >= deadline {
            return answered;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// RULE: the api's CURRENT `CorsConfiguration` decides the `Access-Control-*` answer — so a stack
/// update that drops it changes the SAME api in place (same `ApiId`, `GetApi` reporting none, the
/// `GET` still served bare and the preflight falling through to the endpoint's own `404`), and an
/// update that repoints the route at another api declaration leaves the old api's id resolving to
/// nothing.
#[test]
fn a_stack_that_drops_cors_turns_it_off_in_place_and_then_replaces_the_api() {
    let emulator = Started::start();
    let stack = "apigwv2-cfn-cors-removal";

    // ---- Phase 1: the api carries a CORS configuration. ----
    let case = "the api while its CORS configuration is declared";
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
        "case {case:?}: the stack must publish an https endpoint a client dials, got {endpoint:?}"
    );

    // The actual request is served by the route's own function, and the allow-listed origin is
    // echoed back on that answer.
    let served = settled(
        &emulator,
        &endpoint,
        "GET",
        &[("origin", ALLOWED_ORIGIN)],
        SERVED,
    );
    assert!(
        served.status == SERVED && served.carries_the_functions_body(),
        "case {case:?}: the Origin-bearing GET must be served by the route's function, got \
         {served:?}; the log:\n{}",
        emulator.log()
    );
    assert_eq!(
        served.field("access-control-allow-origin"),
        Some(ALLOWED_ORIGIN),
        "case {case:?}: the served answer must echo the admitted origin, got {served:?}"
    );
    // An origin the configuration does not hold is served the same body with no decoration at
    // all, and a request carrying no origin is served the same way.
    for (what, fields) in [
        ("an origin the allowlist does not hold", vec![("origin", FOREIGN_ORIGIN)]),
        ("no browser field at all", Vec::new()),
    ] {
        let answered = requested(&emulator, &endpoint, "GET", &fields);
        assert!(
            answered.status == SERVED && answered.carries_the_functions_body(),
            "case {case:?} / {what}: must be served by the route's function, got {answered:?}"
        );
        assert_eq!(
            answered.decoration(),
            Vec::new(),
            "case {case:?} / {what}: must carry no Access-Control-* field, got {answered:?}"
        );
    }

    // The preflight no route matches is the gateway's own, out of the api's configuration.
    let preflight = settled(
        &emulator,
        &endpoint,
        "OPTIONS",
        &preflight_fields(ALLOWED_ORIGIN),
        PREFLIGHT,
    );
    assert_eq!(
        preflight.status, PREFLIGHT,
        "case {case:?}: the preflight must be answered {PREFLIGHT} by the gateway, got \
         {preflight:?}; the log:\n{}",
        emulator.log()
    );
    assert_eq!(
        preflight.field("access-control-allow-origin"),
        Some(ALLOWED_ORIGIN),
        "case {case:?}: the preflight must echo the admitted origin, got {preflight:?}"
    );
    assert!(
        preflight
            .field("access-control-allow-methods")
            .is_some_and(|methods| methods.split(',').any(|method| method.trim() == "GET")),
        "case {case:?}: the preflight must allow the method it asked about, got {preflight:?}"
    );
    assert_eq!(
        preflight.field("access-control-max-age"),
        Some(MAX_AGE.to_string().as_str()),
        "case {case:?}: the preflight must carry the configured MaxAge, got {preflight:?}"
    );

    // ---- Phase 2: the configuration is DROPPED, in place. ----
    let case = "the api once its CORS configuration is dropped";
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
    let (status, read) = apigatewayv2(&emulator, "GET", &format!("/v2/apis/{api_id}"));
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi must still answer 200, got {status} with {read}"
    );
    assert_eq!(
        read.get("corsConfiguration"),
        None,
        "case {case:?}: GetApi must report no CORS configuration, got {read}"
    );

    // The preflight stops being answered: nothing of the api matches an OPTIONS request, so it
    // falls through to the endpoint's own refusal, carrying no decoration.
    let fell_through = settled(
        &emulator,
        &endpoint,
        "OPTIONS",
        &preflight_fields(ALLOWED_ORIGIN),
        NOT_FOUND,
    );
    assert_eq!(
        fell_through.status, NOT_FOUND,
        "case {case:?}: the preflight must stop being answered and fall through to \
         {NOT_FOUND}, got {fell_through:?}; the log:\n{}",
        emulator.log()
    );
    assert_eq!(
        fell_through.message(),
        NOT_FOUND_MESSAGE,
        "case {case:?}: the fall-through must carry the endpoint's own sentence, got \
         {fell_through:?}"
    );
    assert_eq!(
        fell_through.decoration(),
        Vec::new(),
        "case {case:?}: the fall-through must carry no Access-Control-* field, got \
         {fell_through:?}"
    );
    // ...while the actual request keeps being served, now with no decoration at all.
    for (what, fields) in [
        ("the admitted origin", vec![("origin", ALLOWED_ORIGIN)]),
        ("an origin the allowlist never held", vec![("origin", FOREIGN_ORIGIN)]),
        ("no browser field at all", Vec::new()),
    ] {
        let answered = requested(&emulator, &endpoint, "GET", &fields);
        assert!(
            answered.status == SERVED && answered.carries_the_functions_body(),
            "case {case:?} / {what}: must still be served by the route's function, got \
             {answered:?}; the log:\n{}",
            emulator.log()
        );
        assert_eq!(
            answered.decoration(),
            Vec::new(),
            "case {case:?} / {what}: must carry no Access-Control-* field once the configuration \
             is gone, got {answered:?}"
        );
    }

    // ---- Phase 3: the route is repointed at another api, which replaces it. ----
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
    // The new api serves the same route, at the address IT published.
    let (status, read) = apigatewayv2(&emulator, "GET", &format!("/v2/apis/{replacement}"));
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi on the replacement must answer 200, got {status} with {read}"
    );
    let endpoint = read
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let served = settled(&emulator, &endpoint, "GET", &[], SERVED);
    assert!(
        served.status == SERVED && served.carries_the_functions_body(),
        "case {case:?}: the replacement's own address must be served by the route's function, got \
         {served:?}; the log:\n{}",
        emulator.log()
    );
    assert_eq!(
        served.decoration(),
        Vec::new(),
        "case {case:?}: the replacement declares no configuration, so nothing decorates its \
         answers, got {served:?}"
    );
}

/// RULE (the same rule, applied the way a client that REVIEWS a change applies it): a plan that
/// drops the configuration previews as an in-place `Modify` of the api alone, and EXECUTING it
/// makes the same change the direct update makes — the preflight stops being answered and the
/// `GET` keeps being served bare; a plan that repoints the route previews the route's replacement
/// and the api's removal, and executing it leaves the old api's id resolving to nothing.
#[test]
fn a_reviewed_plan_that_drops_cors_applies_it_to_the_api_the_stack_already_has() {
    let emulator = Started::start();
    let stack = "apigwv2-cfn-cors-plan";

    let case = "the plan's starting point: the api with its CORS configuration";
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
    let preflight = settled(
        &emulator,
        &endpoint,
        "OPTIONS",
        &preflight_fields(ALLOWED_ORIGIN),
        PREFLIGHT,
    );
    assert_eq!(
        preflight.status, PREFLIGHT,
        "case {case:?}: the preflight must be answered {PREFLIGHT} before the plan, got \
         {preflight:?}; the log:\n{}",
        emulator.log()
    );

    // ---- The reviewed plan that drops the configuration: an in-place Modify of the api. ----
    let case = "the reviewed plan that drops the CORS configuration";
    let plan = "drop-the-cors-configuration";
    let described = planned(&emulator, case, stack, plan, Phase::NoCors);
    assert_eq!(
        planned_change(&described, api_logical(Phase::NoCors)),
        Some(("Modify".to_string(), "False".to_string())),
        "case {case:?}: dropping the configuration must preview as an in-place Modify of the \
         api, got {described}"
    );
    executed(&emulator, case, stack, plan, "UPDATE_COMPLETE");
    let (status, read) = apigatewayv2(&emulator, "GET", &format!("/v2/apis/{api_id}"));
    assert_eq!(
        (status, read.get("corsConfiguration")),
        (200, None),
        "case {case:?}: the executed plan must leave the SAME api with no CORS configuration, \
         got {status} with {read}"
    );
    let fell_through = settled(
        &emulator,
        &endpoint,
        "OPTIONS",
        &preflight_fields(ALLOWED_ORIGIN),
        NOT_FOUND,
    );
    assert_eq!(
        (fell_through.status, fell_through.message().as_str()),
        (NOT_FOUND, NOT_FOUND_MESSAGE),
        "case {case:?}: the preflight must stop being answered once the executed plan dropped \
         the configuration, got {fell_through:?}; the log:\n{}",
        emulator.log()
    );
    assert_eq!(
        fell_through.decoration(),
        Vec::new(),
        "case {case:?}: the fall-through must carry no Access-Control-* field, got \
         {fell_through:?}"
    );
    let served = requested(&emulator, &endpoint, "GET", &[("origin", ALLOWED_ORIGIN)]);
    assert!(
        served.status == SERVED && served.carries_the_functions_body(),
        "case {case:?}: the GET must keep being served by the route's function, got {served:?}; \
         the log:\n{}",
        emulator.log()
    );
    assert_eq!(
        served.decoration(),
        Vec::new(),
        "case {case:?}: the served answer must carry no Access-Control-* field, got {served:?}"
    );

    // ---- The reviewed plan that repoints the route: the route replaced, the api removed. ----
    let case = "the reviewed plan that repoints the route at another api";
    let plan = "repoint-the-route";
    let described = planned(&emulator, case, stack, plan, Phase::Replaced);
    assert_eq!(
        planned_change(&described, "Route"),
        Some(("Modify".to_string(), "True".to_string())),
        "case {case:?}: repointing the route must preview as a replacement of the route, got \
         {described}"
    );
    assert_eq!(
        planned_change(&described, api_logical(Phase::Cors)).map(|(action, _)| action),
        Some("Remove".to_string()),
        "case {case:?}: the api the route no longer names must preview as removed, got \
         {described}"
    );
    assert_eq!(
        planned_change(&described, api_logical(Phase::Replaced)).map(|(action, _)| action),
        Some("Add".to_string()),
        "case {case:?}: the api the route is repointed at must preview as added, got {described}"
    );
    let described = executed(&emulator, case, stack, plan, "UPDATE_COMPLETE");
    let replacement = output(&outputs_of(&described), case, "ApiId");
    assert_ne!(
        replacement, api_id,
        "case {case:?}: the executed plan must leave a NEW api, got {described}"
    );
    let (status, refused) = apigatewayv2(&emulator, "GET", &format!("/v2/apis/{api_id}"));
    assert_eq!(
        status, NOT_FOUND,
        "case {case:?}: GetApi on the api the plan removed must be refused {NOT_FOUND}, got \
         {status} with {refused}; the log:\n{}",
        emulator.log()
    );
}
