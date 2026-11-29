// SPDX-License-Identifier: CC0-1.0

//! What an HTTP api's OWN documented `execute-api` host answers on a STARTED emulator, while the
//! api's `DisableExecuteApiEndpoint` is set and once it is cleared again.
//!
//! RULE: **an api's default endpoint is the api's own HOST — "the URI of the API, of the form
//! `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically appended to this
//! URI to form a complete path to a deployed API stage" (`Api$ApiEndpoint`) — so a request that
//! arrives under that host is resolved to the api its leading label names and answered from that
//! api's own records, in every spelling of the host that names it: the route's `AWS_PROXY`
//! function RUNS and answers the client, and while "clients can invoke your API by using the
//! default execute-api endpoint" is turned off ("to require that clients use a custom domain name
//! to invoke your API, disable the default endpoint", `Api$DisableExecuteApiEndpoint`) the SAME
//! host serves NOTHING of the api — `404` `{"message":"Not Found"}`, decided before the route's
//! integration is reached, so the function is not invoked for it — while a twin api over the same
//! function keeps being served in the same instant; clearing the member puts the host back to
//! being served by the function.**
//!
//! The statuses and envelopes the `execute-api` data plane answers are recorded behaviour: that
//! data plane is not modelled in Smithy. What the model fixes is the SHAPE of the host the api
//! announces (`Api$ApiEndpoint`, quoted above) and the member that turns it off
//! (`Api$DisableExecuteApiEndpoint`, `UpdateApi`/`GetApi`).
//!
//! Three crates have to agree for any of it to hold — CloudFormation archives the inline handler
//! into a deployment package this emulator can run, AWS Lambda holds the function and RUNS it,
//! API Gateway v2 mints the api and resolves the request to the stage, the route and its
//! integration — so the suite lives here; and it is driven on a STARTED emulator because the
//! position under test is a client that was handed the api's documented URL and dials it over a
//! real socket, carrying the api's own host and no credential at all, answered by the binary
//! rather than by an in-process router.
//!
//! The rows span what the rule generalises over: the SPELLING of the api's own endpoint host — the
//! documented name, the same name with the port the client dialled written into it, an upper-case
//! spelling (a DNS name is case-insensitive, RFC 4343), the `execute-api-fips` variant label AWS
//! publishes the endpoint under, and the same name written over the loopback zone a client that
//! rewrote it so that it resolves to this machine uses — against the one api of each pair the
//! member is set on and the twin it is not.
//!
//! What the owning crates' own suites pin and this one does not restate: the addressings and both
//! protocols of the disabled endpoint in process
//! (`services/service-com-amazonaws-apigatewayv2-apigatewayv2/tests/all/disabled_execute_api_endpoint.rs`)
//! and the same transition at the address the control plane PUBLISHES
//! (`apigatewayv2_published_endpoint_enforcements_on_a_started_emulator`). What is added here is
//! the api's own `execute-api` host over a real socket, with the route's function actually
//! running.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::opt_element;

/// The account this emulator serves, which each grant's `SourceArn` names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The status the function answers with and the body it returns: an answer carrying them is the
/// FUNCTION's own rather than one the gateway decided.
const SERVED: u16 = 200;
const MARKER: &str = "served-by-the-execute-api-host-function";

/// The gateway's own answer for an address an api serves nothing at, which is what every request
/// to an api whose default endpoint is turned off gets.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The reserved stage "that serves an api's root", reached with no stage segment at all.
const DEFAULT_STAGE: &str = "$default";

/// The route both apis carry, and the path within the stage a client asks for.
const ROUTE_KEY: &str = "GET /hit";
const ROUTE_PATH: &str = "/hit";

/// How long one invocation of the function is given, as its own `Timeout`.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long to wait for work the emulator owes — a stack settling, a function reaching `Active`,
/// a host settling on what it answers, a log line arriving — and how long between two looks.
/// Generous on purpose, so a loaded host never decides the outcome; nothing here asserts on
/// elapsed time.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How many consecutive identical answers make a SETTLED answer: a client that polls an address
/// reads one answer more than once before it believes it, which is what tells an address that has
/// taken a change from one that happened to answer once.
const SETTLED_SAMPLES: usize = 3;

/// The handler both apis front: it answers the marker its own environment names, and RECORDS the
/// nonce of the request it was given, so a request the gateway refused is shown not to have
/// reached the backend by the absence of its nonce from the function's own log.
const ANSWERS_THE_MARKER: &str = r#"import os


def handler(event, context):
    nonce = (event.get("queryStringParameters") or {}).get("nonce") or "none"
    print("handled %s" % nonce)
    return {"statusCode": 200, "body": os.environ["MARKER"]}
"#;

/// The template the function is deployed by: CloudFormation archives the inline source into a
/// deployment package this emulator can run, and the function's environment names the marker.
fn template(function: &str) -> String {
    json!({
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": {
            "Backend": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "FunctionName": function,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Timeout": FUNCTION_TIMEOUT,
                    "InlineCode": ANSWERS_THE_MARKER,
                    "Environment": { "Variables": { "MARKER": MARKER } },
                },
            },
        },
    })
    .to_string()
}

/// Deploy the function as a stack of its own and answer the ARN Lambda reports for it, once it
/// reports it `Active` — "the function is ready to be invoked"
/// (`FunctionConfiguration$State`), which is the condition this waits on.
fn given_function(emulator: &Started, stack: &str, function: &str) -> String {
    let body = template(function);
    let (status, text) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ],
    );
    assert_eq!(
        status, 200,
        "setup: CreateStack must be accepted, got {status} with {text}; the log:\n{}",
        emulator.log()
    );

    let deadline = Instant::now() + BUDGET;
    let mut reported = String::new();
    let mut described = String::new();
    while Instant::now() < deadline {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", stack)]);
        assert_eq!(
            status, 200,
            "setup: DescribeStacks must answer 200, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if reported == "CREATE_COMPLETE"
            || reported.ends_with("_FAILED")
            || reported.contains("ROLLBACK")
        {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    assert_eq!(
        reported, "CREATE_COMPLETE",
        "setup: the stack must reach CREATE_COMPLETE, got {reported:?} with {described}; the \
         log:\n{}",
        emulator.log()
    );

    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let (status, text) = emulator.call(
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration({function:?}) must answer 200, got {status} {text}"
        );
        let reported: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if reported.get("State").and_then(Value::as_str) == Some("Active")
            || Instant::now() >= deadline
        {
            break reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    assert_eq!(
        configuration.get("State").and_then(Value::as_str),
        Some("Active"),
        "setup: Lambda must report {function:?} Active, got {configuration}"
    );
    member("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// One signed API Gateway v2 control-plane call that has to answer `expected`, parsed.
fn apigatewayv2(
    emulator: &Started,
    what: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let (status, text) = emulator.call(
        "apigateway",
        method,
        path,
        &[("content-type", "application/json")],
        payload.into_bytes(),
    );
    assert_eq!(
        status, expected,
        "setup {what:?}: must answer HTTP {expected}, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// A required string member of an answer.
fn member(what: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {name:?}, got {body}"))
}

/// Grant `apigateway.amazonaws.com` the invocation of `function`, narrowed to every stage, method
/// and path of `api_id` — the grant a client makes beside each api it fronts a route with.
fn grant(emulator: &Started, function: &str, api_id: &str) {
    let source_arn = format!("arn:aws:execute-api:{REGION}:{ACCOUNT}:{api_id}/*/*");
    let (status, text) = emulator.call(
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        &[("content-type", "application/json")],
        json!({
            "StatementId": format!("may-invoke-{api_id}"),
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": source_arn,
        })
        .to_string()
        .into_bytes(),
    );
    assert_eq!(
        status, 201,
        "setup: AddPermission({function:?}, {source_arn:?}) must answer 201, got {status} {text}"
    );
}

/// An HTTP api whose `GET /hit` route fronts one `AWS_PROXY` integration over `function_arn`,
/// deployed to the reserved stage that serves the api's root, granted the invocation of that
/// function.
fn given_api(emulator: &Started, name: &str, function: &str, function_arn: &str) -> String {
    let api = apigatewayv2(
        emulator,
        "CreateApi",
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
        201,
    );
    let api_id = member("CreateApi", &api, "apiId");
    grant(emulator, function, &api_id);

    let integration = apigatewayv2(
        emulator,
        "CreateIntegration",
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function_arn,
            "integrationMethod": "POST",
            "payloadFormatVersion": "2.0",
        })),
        201,
    );
    let integration_id = member("CreateIntegration", &integration, "integrationId");
    apigatewayv2(
        emulator,
        "CreateRoute",
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": ROUTE_KEY,
            "target": format!("integrations/{integration_id}"),
        })),
        201,
    );
    apigatewayv2(
        emulator,
        "CreateStage",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": DEFAULT_STAGE, "autoDeploy": true })),
        201,
    );
    api_id
}

/// Set `DisableExecuteApiEndpoint` on `api_id` and read the member back off `GetApi`, so each leg
/// starts from a value a client can read.
fn set_disabled(emulator: &Started, api_id: &str, disabled: bool) {
    // WHICH success status this PATCH answers is the owning crate's own subject, not this
    // suite's: what matters here is that the update succeeded and the member is readable.
    let (status, text) = emulator.call(
        "apigateway",
        "PATCH",
        &format!("/v2/apis/{api_id}"),
        &[("content-type", "application/json")],
        json!({ "disableExecuteApiEndpoint": disabled })
            .to_string()
            .into_bytes(),
    );
    assert!(
        (200..300).contains(&status),
        "setup: UpdateApi must succeed, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    let updated: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(
        updated.get("disableExecuteApiEndpoint"),
        Some(&json!(disabled)),
        "setup: UpdateApi must report the member it was given, got {updated}"
    );
    let fetched = apigatewayv2(
        emulator,
        "GetApi",
        "GET",
        &format!("/v2/apis/{api_id}"),
        None,
        200,
    );
    assert_eq!(
        fetched.get("disableExecuteApiEndpoint"),
        Some(&json!(disabled)),
        "setup: GetApi must report disableExecuteApiEndpoint={disabled}, got {fetched}"
    );
}

/// One row: a spelling of an api's own `execute-api` host, and the name a case reports it by.
struct HostSpelling {
    case: &'static str,
    /// The `Host` a client dialling this emulator under that spelling carries, built from the
    /// api's id, the Region it lives in and the port this emulator answers on.
    host: fn(&str, &str) -> String,
}

/// The spellings a client of the api's documented endpoint addresses it by. Every one of them
/// names the SAME api: its leading label is the api's id, the label behind it is the endpoint's
/// (`execute-api`, or one of the variant spellings AWS publishes), and the label behind that is
/// the Region (`Api$ApiEndpoint`).
const HOST_SPELLINGS: &[HostSpelling] = &[
    HostSpelling {
        case: "the documented host",
        host: |api_id, _port| format!("{api_id}.execute-api.{REGION}.amazonaws.com"),
    },
    HostSpelling {
        case: "the documented host with the dialled port written into it",
        host: |api_id, port| format!("{api_id}.execute-api.{REGION}.amazonaws.com:{port}"),
    },
    HostSpelling {
        case: "the documented host in upper case, a DNS name being case-insensitive",
        host: |api_id, _port| {
            format!("{api_id}.execute-api.{REGION}.amazonaws.com").to_ascii_uppercase()
        },
    },
    HostSpelling {
        case: "the execute-api-fips variant label AWS publishes the endpoint under",
        host: |api_id, _port| format!("{api_id}.execute-api-fips.{REGION}.amazonaws.com"),
    },
    HostSpelling {
        case: "the same name written over the loopback zone, as a client that rewrote it sends",
        host: |api_id, _port| format!("{api_id}.execute-api.{REGION}.localhost"),
    },
];

/// What one request to an api's own endpoint host was answered with.
#[derive(Debug, Clone)]
struct Answered {
    status: u16,
    body: String,
}

impl Answered {
    /// The `message` the gateway's own refusals carry, or the empty string for a body that is not
    /// one of them.
    fn message(&self) -> String {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .as_ref()
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// Whether the body is the one the route's function returns.
    fn carries_the_functions_body(&self) -> bool {
        self.body == MARKER
    }
}

/// One unsigned `GET /hit?nonce=…` carrying `host` as its own `Host`, dialled at this emulator's
/// address — the position a client handed the api's documented URL is in: it has that name and
/// nothing else, and the connection goes to the one address this emulator answers on.
fn get(emulator: &Started, host: &str, nonce: &str) -> Answered {
    let (status, body) = emulator.unsigned(
        host,
        "GET",
        &format!("{ROUTE_PATH}?nonce={nonce}"),
        &[],
        Vec::new(),
    );
    Answered { status, body }
}

/// Look until `host` answers `status` SETTLED — [`SETTLED_SAMPLES`] consecutive answers of that
/// status — and answer the last one seen, so a case asserts on the CONDITION rather than on how
/// fast this host runs. Each look carries a nonce of its own, so one line of the function's log
/// names one request.
fn settled(emulator: &Started, host: &str, label: &str, status: u16) -> Answered {
    let deadline = Instant::now() + BUDGET;
    let mut look = 0usize;
    let mut last = get(emulator, host, &format!("{label}-0"));
    let mut run = usize::from(last.status == status);
    while run < SETTLED_SAMPLES && Instant::now() < deadline {
        std::thread::sleep(LOOK_AGAIN);
        look += 1;
        last = get(emulator, host, &format!("{label}-{look}"));
        run = if last.status == status { run + 1 } else { 0 };
    }
    last
}

/// The nonce of the one request a case asserts the backend never saw.
fn refused_nonce(index: usize) -> String {
    format!("refused-{index}")
}

/// Everything the function has logged, once it holds the line for `nonce` — a request the case
/// already knows the backend served. Waiting for THAT line is what makes a later absence an
/// absence rather than a race.
fn log_once_it_holds(emulator: &Started, function: &str, nonce: &str) -> String {
    let line = format!("handled {nonce}");
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = emulator.logged(function);
        if held.contains(&line) || Instant::now() >= deadline {
            assert!(
                held.contains(&line),
                "expected the function's log to hold {line:?} for the request it served, got \
                 {held}; the log:\n{}",
                emulator.log()
            );
            return held;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// RULE: every spelling of an api's own `execute-api` host is resolved to that api and answered
/// from its records — served by the route's function, refused `404` `{"message":"Not Found"}`
/// without reaching that function while `DisableExecuteApiEndpoint` is set (the twin api over the
/// same function serving in the same instant), and served again once the member is cleared.
#[test]
fn an_apis_own_execute_api_host_answers_from_its_records_in_every_spelling() {
    let emulator = Started::start();
    let function = "apigwv2-execute-api-host";
    let arn = given_function(&emulator, "apigwv2-execute-api-host-stack", function);
    let target = given_api(&emulator, "execute-api-host-target", function, &arn);
    let twin = given_api(&emulator, "execute-api-host-twin", function, &arn);
    let authority = emulator.authority();
    let port = authority
        .rsplit_once(':')
        .map(|(_host, port)| port.to_string())
        .unwrap_or_else(|| panic!("the emulator's authority {authority:?} names a port"));

    // Both apis are served by the same function under every spelling of their own endpoint host.
    for (index, row) in HOST_SPELLINGS.iter().enumerate() {
        let case = row.case;
        for (label, api_id) in [("target", &target), ("twin", &twin)] {
            let host = (row.host)(api_id, &port);
            let answered = settled(&emulator, &host, &format!("s{index}-{label}"), SERVED);
            assert_eq!(
                answered.status, SERVED,
                "case {case:?}: expected the {label} api served {SERVED} at {host:?}, got \
                 {answered:?}; the log:\n{}",
                emulator.log()
            );
            assert!(
                answered.carries_the_functions_body(),
                "case {case:?}: expected the {label} api answered by the function itself at \
                 {host:?}, got {answered:?}"
            );
        }
    }

    // The target turns its own default endpoint off. Nothing of either api is redeployed.
    set_disabled(&emulator, &target, true);
    for (index, row) in HOST_SPELLINGS.iter().enumerate() {
        let case = row.case;
        let host = (row.host)(&target, &port);
        let refused = settled(&emulator, &host, &format!("d{index}-target"), NOT_FOUND);
        assert_eq!(
            refused.status, NOT_FOUND,
            "case {case:?}: expected {NOT_FOUND} at {host:?} while the default endpoint is off, \
             got {refused:?}; the log:\n{}",
            emulator.log()
        );
        assert_eq!(
            refused.message(),
            NOT_FOUND_MESSAGE,
            "case {case:?}: expected the {NOT_FOUND_MESSAGE:?} envelope at {host:?}, got \
             {refused:?}"
        );
        assert!(
            !refused.carries_the_functions_body(),
            "case {case:?}: a refusal carries nothing of the function behind the route, got \
             {refused:?}"
        );

        // The twin over the same function answers in the same instant.
        let twin_host = (row.host)(&twin, &port);
        let served = settled(&emulator, &twin_host, &format!("d{index}-twin"), SERVED);
        assert_eq!(
            served.status, SERVED,
            "case {case:?}: expected the twin api still served at {twin_host:?}, got {served:?}; \
             the log:\n{}",
            emulator.log()
        );
        assert!(
            served.carries_the_functions_body(),
            "case {case:?}: expected the twin's answer from the function itself, got {served:?}"
        );
    }

    // ONE refused request is followed by a served one, and the function's log — caught up to the
    // served request's own line — holds nothing of the refused one: the gateway answered it before
    // the route's integration was reached.
    let refused_at = (HOST_SPELLINGS[0].host)(&target, &port);
    let refused_known_by = refused_nonce(0);
    let refused = get(&emulator, &refused_at, &refused_known_by);
    assert_eq!(
        refused.status, NOT_FOUND,
        "the refused request must still be answered {NOT_FOUND}, got {refused:?}"
    );
    let served_known_by = "after-the-refusal";
    let served = get(&emulator, &(HOST_SPELLINGS[0].host)(&twin, &port), served_known_by);
    assert_eq!(
        served.status, SERVED,
        "the twin must serve the request that follows the refused one, got {served:?}; the \
         log:\n{}",
        emulator.log()
    );
    let held = log_once_it_holds(&emulator, function, served_known_by);
    assert!(
        !held.contains(&format!("handled {refused_known_by}")),
        "a refused request never reaches the route's function, so its log must hold no line for \
         {refused_known_by:?}, got {held}"
    );

    // Clearing the member puts every spelling of the same host back to being served, with no
    // redeployment of the stage.
    set_disabled(&emulator, &target, false);
    for (index, row) in HOST_SPELLINGS.iter().enumerate() {
        let case = row.case;
        let host = (row.host)(&target, &port);
        let restored = settled(&emulator, &host, &format!("r{index}-target"), SERVED);
        assert_eq!(
            restored.status, SERVED,
            "case {case:?}: expected {host:?} served {SERVED} again once the member is cleared, \
             got {restored:?}; the log:\n{}",
            emulator.log()
        );
        assert!(
            restored.carries_the_functions_body(),
            "case {case:?}: expected the restored host answered by the function, got {restored:?}"
        );
    }
}
