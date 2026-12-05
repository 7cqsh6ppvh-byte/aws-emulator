// SPDX-License-Identifier: CC0-1.0

//! What a client of a deployed REST stage gated by a `TOKEN` Lambda authorizer is answered,
//! and what the backing function's own CloudWatch Logs group then shows about whether it ran —
//! on the emulator a customer STARTS, over a real TLS connection, with that process's own
//! request-signature verification on.
//!
//! RULE: **a request to a deployed method whose `authorizationType` is `CUSTOM` is decided by
//! the POLICY the Lambda function of its `Authorizer` returned for the value the request
//! carried at the authorizer's `identitySource`, evaluated against the ARN of the method
//! addressed, and it is answered TERMINALLY on the connection it arrived on: a policy that
//! explicitly DENIES `execute-api:Invoke` on that method earns `403` with API Gateway's
//! explicit-deny sentence and `AccessDeniedException` in `x-amzn-errortype`, and the method's
//! `AWS_PROXY` integration is NEVER performed — so the backend's own log group holds no run of
//! it, which is what makes the refusal observable; a policy that allows it hands the request to
//! the integration, the client is served what that run returned, and the line that run printed
//! is then in that group and stays the only one however many later requests are refused.**
//!
//! `Method$authorizationType` gives `CUSTOM` "for using a custom authorizer" and
//! `Authorizer$authorizerUri` is "the authorizer's Uniform Resource Identifier (URI) … For
//! `TOKEN` or `REQUEST` authorizers, this must be a well-formed Lambda function URI", so the
//! decision is a function's RETURN VALUE; `Authorizer$authorizerResultTtlInSeconds` "if it
//! equals 0, authorization caching is disabled", so every row's own token reaches the function.
//! "By default, Lambda functions send logs to a default log group named
//! `/aws/lambda/<function name>`" (`LoggingConfig$LogGroup`) is where a run of the backend
//! shows up, and that group is not there until a run creates it — which is the emulator's
//! pinned reading of the same destination
//! ([`::service_com_amazonaws_lambda_awsgirapiservice`]'s own
//! `log_group_named_before_it_exists` suite) — so "the backend did not run" reads as a group
//! CloudWatch Logs holds nothing under until the admitted row, and as a group holding exactly
//! that one run afterwards.
//!
//! Why a suite that STARTS the binary, beside the in-process suite of the same rule
//! ([`crate::apigateway_token_authorizer_deny_and_access_log`], over the router this test
//! process assembles with authentication off): the started process is the only place where the
//! front door's own request authentication, the TLS listener, both functions, the api and the
//! log group the evidence is read from are all the ones a customer gets, and a client of a
//! published invoke address holds no credential of this emulator at all. An answer that never
//! arrives there is indistinguishable from one that was allowed, which is the whole security
//! property a custom authorizer exists for — so every row asserts the FIRST answer on the
//! connection, with no retry of the request itself.
//!
//! The rows differ along what the rule generalises over: WHAT the authorizer's function
//! returned for the presented token (an explicit `Deny` for two different tokens, an `Allow`
//! naming the addressed method), and WHETHER the backend's group already holds another
//! request's run when the absence of a run is read — so an absence that only holds because
//! nothing has ever run, and a refusal that leaks a run once the group exists, both fail here.
//! Whichever way a request was answered, the stage also writes ONE access-log record for it
//! into the destination its `accessLogSettings` name — "the Amazon Resource Name (ARN) of the
//! CloudWatch Logs log group" and the `format` it is rendered by — carrying that answer's own
//! status, the request id the answer reported and the STAGE-QUALIFIED path the client
//! addressed, which is asserted after every row beside the backend's group.
//!
//! Nothing here waits a span of its own choosing: a stack settling, a function reaching
//! `Active` and a delivered log record are each waited for by looking again until they hold,
//! against one generous deadline.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::opt_element;

/// The account this emulator serves, which the invoke grant's `SourceArn` carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The stack that archives both inline handlers into packages this emulator can run, and the
/// status it has to reach.
const STACK: &str = "started-token-authorizer-stack";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The role both functions run as, and AWS's own managed execution-role policy for a function —
/// the three CloudWatch Logs writes a run makes.
const EXECUTION_ROLE: &str = "started-token-authorizer-runner";
const BASIC_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// The role API Gateway writes the account's logs as (`Account$cloudwatchRoleArn`).
const CLOUDWATCH_ROLE: &str = "started-token-authorizer-apigw-cloudwatch";

/// The destination the stage's access log is pointed at — a log group of the ACCOUNT's, created
/// here as its owner creates it — and the format each record is rendered by.
const ACCESS_GROUP: &str = "/started/apigw/token-authorizer-access";
const ACCESS_FORMAT: &str = concat!(
    r#"{"requestId":"$context.requestId","path":"$context.path","#,
    r#""status":"$context.status"}"#
);

/// The header API Gateway reports the id of the request it processed in, which the access-log
/// record's `$context.requestId` has to equal.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The two functions: the one the authorizer names, and the one behind the method.
const AUTHORIZER_FUNCTION: &str = "started-token-authorizer";
const BACKEND_FUNCTION: &str = "started-token-authorizer-backend";

/// The stage, the resource path of its one gated method and that method's verb.
const STAGE: &str = "test";
const RESOURCE_PATH: &str = "secure";
const VERB: &str = "GET";

/// The header the authorizer declares as its identity source, and the query parameter each
/// request carries its own marker in.
const TOKEN_HEADER: &str = "Authorization";
const MARKER_PARAMETER: &str = "marker";

/// The token the authorizer's handler allows; every other value it denies.
const ALLOWED_TOKEN: &str = "allow-me";

/// The line the backend prints, which is what a run of it leaves in its own log group.
const BACKEND_MARKER: &str = "BACKEND-INVOKED";

/// What a refused request is answered: `403` with API Gateway's explicit-deny sentence and the
/// class it names in `x-amzn-errortype`.
const FORBIDDEN: u16 = 403;
const EXPLICIT_DENY: &str = "User is not authorized to access this resource with an explicit \
                             deny in an identity-based policy";
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// How CloudWatch Logs refuses a read of a group it holds nothing under, which is how a group
/// no run has created yet reads.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// How long one invocation is given, as each function's own `Timeout`: well past what a run
/// needs on any host, because what is under test is the decision and the evidence, not how fast
/// an interpreter gets through a handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long to wait for work another service owes — a stack reaching `CREATE_COMPLETE`, a
/// function reaching `Active`, a delivered log record — and how long between two looks.
/// Generous on purpose: everything waited for happens in the started process, so a loaded host
/// does not decide the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The authorizer's function: it decides from the token it was handed, naming the method the
/// call addressed as the policy's resource, exactly as AWS's own Lambda-authorizer blueprint
/// does.
const AUTHORIZER_HANDLER: &str = r#"
def handler(event, context):
    token = event.get("authorizationToken") or ""
    effect = "Allow" if token == "allow-me" else "Deny"
    return {
        "principalId": "principal-" + token,
        "policyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Action": "execute-api:Invoke",
                    "Effect": effect,
                    "Resource": event["methodArn"],
                }
            ],
        },
    }
"#;

/// The function behind the method: it PRINTS the marker the request carried, so a run of it is
/// observable in its own log group, and answers the proxy envelope naming it.
const BACKEND_HANDLER: &str = r#"
import json


def handler(event, context):
    parameters = event.get("queryStringParameters") or {}
    marker = parameters.get("marker") or "no-marker"
    print("BACKEND-INVOKED " + marker)
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"ran": marker}),
    }
"#;

/// One row: the value presented at the identity source, and whether the policy the authorizer
/// returned for it admits the call.
struct Row {
    case: &'static str,
    /// What the request carries at the authorizer's identity source.
    presented: &'static str,
    /// Whether the integration is performed, so the backend leaves a line behind.
    runs: bool,
}

/// The rows, in the order they are driven: two refusals before anything has ever run, the one
/// admitted request, and a refusal again once the group holds that run.
const ROWS: &[Row] = &[
    Row {
        case: "a token the authorizer's policy explicitly denies",
        presented: "deny-me",
        runs: false,
    },
    Row {
        case: "another token it denies, before anything has ever run",
        presented: "also-denied",
        runs: false,
    },
    Row {
        case: "the token its policy allows for the addressed method",
        presented: ALLOWED_TOKEN,
        runs: true,
    },
    Row {
        case: "a denied token again, once the group holds another request's run",
        presented: "denied-after-a-run",
        runs: false,
    },
];

/// One signed API Gateway control-plane call that has to answer `expected`, and its body
/// parsed.
fn apigw(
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

/// A required non-empty string member of a response body.
fn as_str(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {member:?}, got {body}"))
}

/// Create the execution role both functions run as, carrying AWS's own managed execution-role
/// policy, and answer its ARN.
fn execution_role(emulator: &Started) -> String {
    let role_arn = created_role(emulator, EXECUTION_ROLE, "lambda.amazonaws.com");
    let (status, text) = emulator.form_call(
        "iam",
        "2010-05-08",
        "AttachRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE),
            ("PolicyArn", BASIC_EXECUTION_POLICY),
        ],
    );
    assert_eq!(
        status, 200,
        "setup: AttachRolePolicy({EXECUTION_ROLE:?}) must answer 200, got {status} with {text}"
    );
    role_arn
}

/// Create the role API Gateway writes the account's logs as, carrying the three log writes a
/// delivery makes as its one inline policy, and answer its ARN.
fn cloudwatch_role(emulator: &Started) -> String {
    let role_arn = created_role(emulator, CLOUDWATCH_ROLE, "apigateway.amazonaws.com");
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["logs:CreateLogGroup", "logs:CreateLogStream", "logs:PutLogEvents"],
            "Resource": "*",
        }],
    })
    .to_string();
    let (status, text) = emulator.form_call(
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", CLOUDWATCH_ROLE),
            ("PolicyName", "logging"),
            ("PolicyDocument", &document),
        ],
    );
    assert_eq!(
        status, 200,
        "setup: PutRolePolicy({CLOUDWATCH_ROLE:?}) must answer 200, got {status} with {text}"
    );
    role_arn
}

/// Create the role `name`, trusting `principal` to assume it, and answer the ARN IAM holds it
/// under.
fn created_role(emulator: &Started, name: &str, principal: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principal },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, text) = emulator.form_call(
        "iam",
        "2010-05-08",
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    assert_eq!(
        status, 200,
        "setup: CreateRole({name:?}) must answer 200, got {status} with {text}"
    );
    opt_element(&text, "Arn")
        .unwrap_or_else(|| panic!("setup: CreateRole({name:?}) must answer an ARN"))
}

/// Deploy the stack declaring both functions — the inline sources are archived into deployment
/// packages by CloudFormation, which is how a function whose handler is written here comes to
/// exist — and answer the ARNs Lambda reports for them, once it reports each `Active`.
fn deployed_functions(emulator: &Started, role_arn: &str) -> (String, String) {
    let declared = |name: &str, source: &str| {
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": name,
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Role": role_arn,
                "Timeout": FUNCTION_TIMEOUT,
                "Code": { "ZipFile": source },
            },
        })
    };
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Authorizer": declared(AUTHORIZER_FUNCTION, AUTHORIZER_HANDLER),
            "Backend": declared(BACKEND_FUNCTION, BACKEND_HANDLER),
        },
    })
    .to_string();
    let (status, text) = emulator.cloudformation(
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", &template)],
    );
    assert_eq!(
        status, 200,
        "setup: CreateStack must be accepted, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    let deadline = Instant::now() + BUDGET;
    let (reported, described) = loop {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", STACK)]);
        assert_eq!(
            status, 200,
            "setup: DescribeStacks must answer 200, got {status} with {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if reported == CREATE_COMPLETE
            || reported.ends_with("_FAILED")
            || reported.contains("ROLLBACK")
            || Instant::now() >= deadline
        {
            break (reported, body);
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    assert_eq!(
        reported, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {reported:?} with {described}; the \
         log:\n{}",
        emulator.log()
    );
    (
        active_function_arn(emulator, AUTHORIZER_FUNCTION),
        active_function_arn(emulator, BACKEND_FUNCTION),
    )
}

/// The ARN Lambda reports for `function`, once it reports the function `Active` — a transition
/// that service owes the clock, looked for rather than slept out.
fn active_function_arn(emulator: &Started, function: &str) -> String {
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
            "setup: GetFunctionConfiguration({function:?}) must answer 200, got {status} with \
             {text}"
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
    as_str("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// The whole api, as a client scripts it: one `CUSTOM`-authorized `GET` whose `TOKEN`
/// authorizer names the authorizer function and whose `AWS_PROXY` integration names the
/// backend, the grants that admit both invocations, and a deployment naming the stage. Answers
/// the api's id.
fn deployed_api(emulator: &Started, authorizer_arn: &str, backend_arn: &str) -> String {
    let api_record = apigw(
        emulator,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "started-token-authorizer-api" })),
        201,
    );
    let api = as_str("CreateRestApi", &api_record, "id");
    let root = as_str("CreateRestApi", &api_record, "rootResourceId");
    let resource = apigw(
        emulator,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": RESOURCE_PATH })),
        201,
    );
    let resource_id = as_str("CreateResource", &resource, "id");
    let authorizer = apigw(
        emulator,
        "CreateAuthorizer",
        "POST",
        &format!("/restapis/{api}/authorizers"),
        Some(json!({
            "name": "token-gate",
            // "A TOKEN authorizer receives the caller's identity in a bearer token"
            // (`AuthorizerType`), handed to the function below as `authorizationToken`.
            "type": "TOKEN",
            "identitySource": format!("method.request.header.{TOKEN_HEADER}"),
            // "If it equals 0, authorization caching is disabled": every row's own token
            // reaches the function, so no row is decided by another's held result.
            "authorizerResultTtlInSeconds": 0,
            "authorizerUri": invocation_uri(authorizer_arn),
        })),
        201,
    );
    let authorizer_id = as_str("CreateAuthorizer", &authorizer, "id");
    let method = format!("/restapis/{api}/resources/{resource_id}/methods/{VERB}");
    apigw(
        emulator,
        "PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "CUSTOM", "authorizerId": authorizer_id })),
        201,
    );
    apigw(
        emulator,
        "PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "AWS_PROXY",
            "httpMethod": "POST",
            "uri": invocation_uri(backend_arn),
        })),
        201,
    );
    // The grant a deployment of a WHOLE api scopes by: `aws:SourceArn` is matched as a
    // pattern, so this one statement admits every stage, method and authorizer of this api.
    for function in [AUTHORIZER_FUNCTION, BACKEND_FUNCTION] {
        let (status, text) = emulator.call(
            "lambda",
            "POST",
            &format!("/2015-03-31/functions/{function}/policy"),
            &[("content-type", "application/json")],
            json!({
                "StatementId": "apigw-invoke",
                "Action": "lambda:InvokeFunction",
                "Principal": "apigateway.amazonaws.com",
                "SourceArn": format!("arn:aws:execute-api:{REGION}:{ACCOUNT}:{api}/*/*"),
            })
            .to_string()
            .into_bytes(),
        );
        assert_eq!(
            status, 201,
            "setup: AddPermission({function:?}) must answer 201, got {status} with {text}"
        );
    }
    apigw(
        emulator,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    );
    api
}

/// The `authorizerUri` / integration `uri` form a Lambda function is named by: "this must be a
/// well-formed Lambda function URI".
fn invocation_uri(function_arn: &str) -> String {
    format!(
        "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{function_arn}/invocations"
    )
}

/// One invoke of the deployed stage as a client of its published address makes it: no
/// credential of this emulator at all, read ONCE — the status, the class the answer names, the
/// id it reports the request under and its body.
fn invoked(
    emulator: &Started,
    api: &str,
    marker: &str,
    presented: &str,
) -> (u16, String, String, String) {
    let url = format!(
        "https://{}/{STAGE}/{RESOURCE_PATH}?{MARKER_PARAMETER}={marker}",
        emulator.authority()
    );
    let host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let response = emulator
        .client()
        .get(&url)
        .header("host", host)
        .header(TOKEN_HEADER, presented)
        .send()
        .unwrap_or_else(|error| panic!("nothing answered at {url}: {error}"));
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let named = header(ERROR_TYPE_HEADER);
    let request_id = header(REQUEST_ID_HEADER);
    let text = response.text().unwrap_or_default();
    (status, named, request_id, text)
}

/// One CloudWatch Logs call over its `awsJson1_1` wire, answered with its status and body.
fn logs(emulator: &Started, operation: &str, body: &Value) -> (u16, String) {
    emulator.call(
        "logs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("Logs_20140328.{operation}")),
        ],
        body.to_string().into_bytes(),
    )
}

/// Point the stage's access log at the destination group, as a client wires one: the account's
/// CloudWatch role — what API Gateway writes the account's logs AS — the destination group
/// itself, and the stage's own `accessLogSettings`.
fn access_logging(emulator: &Started, api: &str) {
    let role_arn = cloudwatch_role(emulator);
    let (status, text) = logs(
        emulator,
        "CreateLogGroup",
        &json!({ "logGroupName": ACCESS_GROUP }),
    );
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup({ACCESS_GROUP:?}) must answer 200, got {status} with {text}"
    );
    apigw(
        emulator,
        "UpdateAccount",
        "PATCH",
        "/account",
        Some(json!({
            "patchOperations": [
                { "op": "replace", "path": "/cloudwatchRoleArn", "value": role_arn },
            ],
        })),
        200,
    );
    apigw(
        emulator,
        "UpdateStage accessLogSettings",
        "PATCH",
        &format!("/restapis/{api}/stages/{STAGE}"),
        Some(json!({
            "patchOperations": [
                {
                    "op": "replace",
                    "path": "/accessLogSettings/destinationArn",
                    "value": format!("arn:aws:logs:{REGION}:{ACCOUNT}:log-group:{ACCESS_GROUP}"),
                },
                { "op": "replace", "path": "/accessLogSettings/format", "value": ACCESS_FORMAT },
            ],
        })),
        200,
    );
}

/// The access-log records the destination group holds, each parsed as the JSON the stage's
/// format renders, in the order CloudWatch Logs reports them.
fn access_records(emulator: &Started) -> Vec<Value> {
    let (status, text) = logs(
        emulator,
        "FilterLogEvents",
        &json!({ "logGroupName": ACCESS_GROUP }),
    );
    if status != 200 {
        return Vec::new();
    }
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str())
                .map(|message| serde_json::from_str(message.trim()).unwrap_or(Value::Null))
                .collect()
        })
        .unwrap_or_default()
}

/// Look at the destination group until it holds `owed` records, or until the budget passes, and
/// answer what it reported last.
fn awaited_access_records(emulator: &Started, owed: usize) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = access_records(emulator);
        if reported.len() >= owed || Instant::now() >= deadline {
            return reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// What a search of the backend's OWN log group answers: the status CloudWatch Logs answered
/// with, its body, and the markers the runs it holds printed.
///
/// The status is part of the reading: a group no run has created is refused rather than
/// answered, so a row that expects no run of the backend at all asserts THAT refusal, and a row
/// after a run asserts the search was answered with exactly the runs it holds.
fn searched_backend_group(emulator: &Started) -> (u16, String, Vec<String>) {
    let group = format!("/aws/lambda/{BACKEND_FUNCTION}");
    let (status, text) = logs(emulator, "FilterLogEvents", &json!({ "logGroupName": group }));
    if status != 200 {
        return (status, text, Vec::new());
    }
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let markers = body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str())
                .filter_map(|message| {
                    message
                        .trim()
                        .strip_prefix(BACKEND_MARKER)
                        .map(|marker| marker.trim().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    (status, text, markers)
}

/// Look at the backend's group until it reports `owed` markers, or until the budget passes, and
/// answer what it reported last.
///
/// A wait on the CONDITION: the delivery of a run's log is another service's work, and this
/// suite is not graded on how fast it happens.
fn awaited_markers(emulator: &Started, owed: usize) -> (u16, String, Vec<String>) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = searched_backend_group(emulator);
        if reported.2.len() >= owed || Instant::now() >= deadline {
            return reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// RULE: on the started emulator, a `TOKEN` authorizer's `Deny` answers `403` at the edge with
/// nothing of the backend run, the token it allows is served the integration's own answer and
/// leaves exactly that one run in the backend's log group, and the stage records every one of
/// those answers in the destination its `accessLogSettings` name.
#[test]
fn a_started_emulator_decides_a_token_authorized_stage_and_shows_whether_the_backend_ran() {
    let emulator = Started::start();
    let role_arn = execution_role(&emulator);
    let (authorizer_arn, backend_arn) = deployed_functions(&emulator, &role_arn);
    let api = deployed_api(&emulator, &authorizer_arn, &backend_arn);
    access_logging(&emulator, &api);

    let mut owed: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let marker = format!("row-{index}");
        let (answered_status, named, request_id, text) =
            invoked(&emulator, &api, &marker, row.presented);
        let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if row.runs {
            assert_eq!(
                answered_status, 200,
                "case {case:?}: expected HTTP 200 from the stage, got {answered_status} with \
                 {text}; the log:\n{}",
                emulator.log()
            );
            assert_eq!(
                answered,
                json!({ "ran": marker }),
                "case {case:?}: expected the integration's own envelope, got {text}"
            );
            owed.push(marker.clone());
        } else {
            assert_eq!(
                answered_status, FORBIDDEN,
                "case {case:?}: expected HTTP {FORBIDDEN} from the gate, got {answered_status} \
                 with {text}; the log:\n{}",
                emulator.log()
            );
            assert_eq!(
                answered.get("Message").and_then(Value::as_str),
                Some(EXPLICIT_DENY),
                "case {case:?}: expected the explicit-deny sentence, got {text}"
            );
            assert_eq!(
                named, ACCESS_DENIED_EXCEPTION,
                "case {case:?}: expected {ERROR_TYPE_HEADER:?} to name \
                 {ACCESS_DENIED_EXCEPTION:?}, got {named:?}"
            );
        }
        // What the backend's own group shows now. Until a run of it has created the group,
        // CloudWatch Logs refuses the search — which is the "nothing ran" this emulator pins
        // for a function nothing has invoked — and from the admitted row on it answers with
        // exactly one line per ADMITTED row, in the order those rows were served. A refused
        // row that reached the integration shows up as a marker nothing owed.
        let (status, body, reported) = awaited_markers(&emulator, owed.len());
        if owed.is_empty() {
            assert!(
                status != 200 && body.contains(NOT_FOUND),
                "case {case:?}: expected the backend's group to be refused {NOT_FOUND} while no \
                 run of it has created one, got {status} with {body}; the log:\n{}",
                emulator.log()
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected a search of the backend's group to be answered once a \
                 run has created it, got {status} with {body}; the log:\n{}",
                emulator.log()
            );
            assert_eq!(
                reported, owed,
                "case {case:?}: expected the backend's group to hold {owed:?}, got {reported:?}; \
                 the log:\n{}",
                emulator.log()
            );
        }
        // However it was answered, the stage wrote ONE record for this request into the
        // destination its `accessLogSettings` name: this answer's own status, the id the answer
        // reported the request under, and the path the client addressed, stage-qualified.
        let records = awaited_access_records(&emulator, index + 1);
        assert_eq!(
            records.len(),
            index + 1,
            "case {case:?}: expected one access-log record per answered request, so {} of them, \
             got {records:?}; the log:\n{}",
            index + 1,
            emulator.log()
        );
        assert!(
            !request_id.is_empty(),
            "case {case:?}: expected the answer to report a request id in \
             {REQUEST_ID_HEADER:?}, got none"
        );
        let record = records.last().cloned().unwrap_or(Value::Null);
        assert_eq!(
            record,
            json!({
                "requestId": request_id,
                "path": format!("/{STAGE}/{RESOURCE_PATH}"),
                "status": answered_status.to_string(),
            }),
            "case {case:?}: expected the record the stage's format renders for this answer, got \
             {record}; the log:\n{}",
            emulator.log()
        );
    }
}
