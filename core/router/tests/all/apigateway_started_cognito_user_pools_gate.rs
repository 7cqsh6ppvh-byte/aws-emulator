// SPDX-License-Identifier: CC0-1.0

//! The `COGNITO_USER_POOLS` gate of a deployed REST stage as a CLIENT OF THE RUNNING EMULATOR
//! reaches it: over a real TLS connection to the STARTED binary, with the request-signature
//! verification that process enforces switched on, and with nothing but a bearer value — or
//! nothing at all — at the authorizer's identity source.
//!
//! RULE: **a request to a deployed method whose `authorizationType` is `COGNITO_USER_POOLS` is
//! decided at the edge, before its integration, and is answered TERMINALLY on the connection it
//! arrived on — the FIRST request through a freshly deployed stage included. A value at the
//! authorizer's `Authorizer$identitySource` that is not a token signed by one of the user pools
//! its `providerARNs` name authorized nobody, so the request is answered `401` with the fixed
//! body `{"message":"Unauthorized"}` and the `UnauthorizedException` class in
//! `x-amzn-errortype`, and the method's `AWS_PROXY` function is never run — which is observable
//! as no run of it reaching that function's own log group; a token such a pool minted reaches
//! the integration, which runs exactly once, and the client is served the envelope that run
//! returned.**
//!
//! `Method$authorizationType` gives `COGNITO_USER_POOLS` "for using a Cognito user pool",
//! `Authorizer$providerARNs` is "a list of the Amazon Cognito user pool ARNs for the
//! `COGNITO_USER_POOLS` authorizer" and `Authorizer$identitySource` "specifies the request header
//! mapping expression for the custom header holding the authorization token"; "By default, Lambda
//! functions send logs to a default log group named `/aws/lambda/<function name>`"
//! (`LoggingConfig$LogGroup`) is what makes a run of the backend — or its absence — readable
//! through `FilterLogEvents`, which is where a client looks to find out whether the backend ran.
//!
//! Why a suite that STARTS the binary, beside the in-process suites of the same rule
//! ([`crate::apigateway_cognito_gate_backend_run_log`] over the assembled router, and the
//! `service-com-amazonaws-apigateway-backplanecontrolservice` crate's own
//! `stage_cognito_gate_on_the_served_wire` over a served socket): a client of a published invoke
//! address holds no credential of this emulator at all, and the started process is the only place
//! where the front door's own request authentication, the TLS listener, the api, the pool that
//! minted the token, the function and the log group its run lands in are all the ones a customer
//! gets. An answer that never arrives there is indistinguishable from one that was allowed, which
//! is the whole security property the gate exists for — so every row below asserts the FIRST
//! answer on the connection, with no retry of the request itself.
//!
//! The rows differ along what the rule generalises over: WHAT the request presents at the identity
//! source (nothing at all, the header carrying nothing, a value that is no token, that same value
//! behind the RFC 6750 bearer scheme, three segments that are no pool's token, the identity token
//! the named pool minted, and that token behind the bearer scheme), HOW the client addresses the
//! stage (every addressing of a deployed stage this data plane claims — the api's own
//! `{api-id}.execute-api.{region}.amazonaws.com` host, and, for a client that resolves that host
//! nowhere and so carries in the PATH what it cannot carry in the host, the reserved
//! `/_aws/execute-api/{api-id}/{stage}/{path}` prefix, the api id ahead of the stage, and the
//! stage alone), and WHETHER the backend's group already holds another request's run when an
//! absence is read — so an absence that only holds because nothing has ever run fails on the
//! later rows.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::opt_element;

/// The account this emulator serves, which the grant's `SourceArn` carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The stack that archives the inline handler into a deployment package, and the status it must
/// reach.
const STACK: &str = "started-cognito-gate-stack";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The role the function runs as, and the function itself.
const EXECUTION_ROLE: &str = "started-cognito-gate-runner";
const BACKEND_FUNCTION: &str = "started-cognito-gate-backend";

/// AWS's own managed execution-role policy for a function that writes nothing but its log —
/// `logs:CreateLogGroup`, `logs:CreateLogStream` and `logs:PutLogEvents` — ATTACHED rather than
/// written out here, because that is what a deployment of a Lambda-backed api grants its role.
const BASIC_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// The stage the api is deployed to, the resource path of its one gated method, and the verb
/// every row sends.
const STAGE: &str = "test";
const RESOURCE_PATH: &str = "secure";
const VERB: &str = "GET";

/// The pool whose tokens the method accepts, the app client the sign-in is made through, the user
/// who signs in, and the permanent password that sign-in uses — a value written for this suite and
/// used nowhere else, which satisfies a pool's default password policy.
const POOL_NAME: &str = "started-cognito-gate-pool";
const USERNAME: &str = "started-gate-user";
const GOOD_PASSWORD: &str = "Str0ng-Passw0rd!";

/// The header the authorizer declares as its identity source, and the query parameter every
/// request carries its own marker in — which is what the handler prints, so one logged line names
/// the row that produced it.
const TOKEN_HEADER: &str = "Authorization";
const MARKER_PARAMETER: &str = "marker";

/// What the gate owes a request that authorized nobody: the status, the body's one member and its
/// fixed sentence, and the class the endpoint names it in.
const UNAUTHORIZED: u16 = 401;
const MESSAGE_MEMBER: &str = "message";
const UNAUTHORIZED_MESSAGE: &str = "Unauthorized";
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";
const UNAUTHORIZED_EXCEPTION: &str = "UnauthorizedException";

/// The line the backend prints, which is what a run of it leaves in its own log group.
const BACKEND_MARKER: &str = "BACKEND-INVOKED";

/// A value that is no token at all, as a client presenting a string it took for one sends it, and
/// three segments that are not the base64url JSON of a compact JWS.
const NOT_A_TOKEN: &str = "not-a-real-jwt.at.all";
const THREE_SEGMENTS: &str = "aaa.bbb.ccc";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run needs
/// on any host, because what is under test is the gate's decision rather than how fast an
/// interpreter gets through the handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long work another service's clock owes — a stack settling, a function reaching `Active`, a
/// run's log reaching its group — is waited for, and how long between two looks. Generous on
/// purpose, and on the CONDITION rather than on a span, so a loaded host never decides the
/// outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The handler the gated method fronts. It PRINTS the marker the request carried — so a run of it
/// leaves that line in its own log group — and answers a proxy envelope naming that same marker,
/// so a run is observable to the client too.
const BACKEND_HANDLER: &str = r#"
import json


def handler(event, context):
    marker = (event.get("queryStringParameters") or {}).get("marker") or "no-marker"
    print("BACKEND-INVOKED " + marker)
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"marker": marker}),
    }
"#;

/// What a row presents at the authorizer's identity source.
#[derive(Debug, Clone, Copy)]
enum Presented {
    /// No `Authorization` header at all.
    Nothing,
    /// The header, carrying nothing.
    Empty,
    /// A value that is no token.
    NotAToken,
    /// That same value behind the RFC 6750 bearer scheme.
    BearerNotAToken,
    /// Three segments that are no pool's token.
    ThreeSegments,
    /// The identity token the named pool minted for the signed-in user.
    IdToken,
    /// That same token behind the bearer scheme.
    BearerIdToken,
}

/// How a row addresses the deployed stage — the four addressings of one this data plane claims.
#[derive(Debug, Clone, Copy)]
enum Addressing {
    /// The api's own `{api-id}.execute-api.{region}.amazonaws.com` host, whose first label names
    /// the api.
    OwnHost,
    /// The reserved data-plane prefix, which names the api in the path a client that resolves that
    /// host nowhere dials this emulator at.
    ReservedPrefix,
    /// The api id as the first path segment, ahead of the stage.
    ApiIdSegment,
    /// The stage alone, on a host that names no service.
    StageSegment,
}

/// One request to the deployed stage: what it presents, how it addresses the stage, and whether
/// the gate hands it to the integration.
struct Row {
    case: &'static str,
    presented: Presented,
    addressed: Addressing,
    /// Whether the method's function RUNS for this row.
    runs: bool,
}

/// The table, in order. The refusals are driven BOTH before anything has ever run and again once
/// the backend's group holds another request's run, so an absence that only holds because the
/// group is empty fails on the later rows.
const ROWS: &[Row] = &[
    Row {
        case: "no Authorization header at all, as the first request through the fresh stage",
        presented: Presented::Nothing,
        addressed: Addressing::ReservedPrefix,
        runs: false,
    },
    Row {
        case: "an Authorization header carrying nothing",
        presented: Presented::Empty,
        addressed: Addressing::ReservedPrefix,
        runs: false,
    },
    Row {
        case: "a value that is no token",
        presented: Presented::NotAToken,
        addressed: Addressing::ApiIdSegment,
        runs: false,
    },
    Row {
        case: "that same value behind the bearer scheme",
        presented: Presented::BearerNotAToken,
        addressed: Addressing::StageSegment,
        runs: false,
    },
    Row {
        case: "the identity token the named pool minted",
        presented: Presented::IdToken,
        addressed: Addressing::ReservedPrefix,
        runs: true,
    },
    Row {
        case: "no Authorization header, now that the group holds another run",
        presented: Presented::Nothing,
        addressed: Addressing::OwnHost,
        runs: false,
    },
    Row {
        case: "three segments that are no pool's token, on the api's own host",
        presented: Presented::ThreeSegments,
        addressed: Addressing::OwnHost,
        runs: false,
    },
    Row {
        case: "a value that is no token, addressed by the stage alone",
        presented: Presented::NotAToken,
        addressed: Addressing::StageSegment,
        runs: false,
    },
    Row {
        case: "the minted token, addressed by the api id ahead of the stage",
        presented: Presented::IdToken,
        addressed: Addressing::ApiIdSegment,
        runs: true,
    },
    Row {
        case: "the minted token behind the bearer scheme, on the api's own host",
        presented: Presented::BearerIdToken,
        addressed: Addressing::OwnHost,
        runs: true,
    },
];

/// One signed API Gateway control-plane call that has to answer `expected`, and its body parsed.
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

/// One signed Amazon Cognito user pools call over its `awsJson1_1` wire, which must succeed.
fn cognito(emulator: &Started, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.rpc(
        "cognito-idp",
        &format!("AWSCognitoIdentityProviderService.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    assert_eq!(
        status, 200,
        "setup cognito-idp {operation}: must answer 200, got {status} with {text}"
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

/// What one pool's sign-in produced: the pool's ARN and the identity token of that sign-in.
struct SignedIn {
    pool_arn: String,
    id_token: String,
}

/// Mint one pool, one app client and one confirmed user, and sign that user in — so the token the
/// admitted rows present is one the pool ITSELF minted and signed.
fn signed_in_user(emulator: &Started) -> SignedIn {
    let pool = cognito(emulator, "CreateUserPool", &json!({ "PoolName": POOL_NAME }));
    let pool_id = as_str("CreateUserPool", &pool["UserPool"], "Id");
    let pool_arn = as_str("CreateUserPool", &pool["UserPool"], "Arn");
    let client = cognito(
        emulator,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": pool_id,
            "ClientName": format!("{POOL_NAME}-client"),
            // The flow the sign-in below uses, plus the refresh flow AWS requires beside any
            // other `ALLOW_` flow.
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    );
    let client_id = as_str("CreateUserPoolClient", &client["UserPoolClient"], "ClientId");
    cognito(
        emulator,
        "AdminCreateUser",
        &json!({ "UserPoolId": pool_id, "Username": USERNAME }),
    );
    cognito(
        emulator,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": pool_id,
            "Username": USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    );
    let authenticated = cognito(
        emulator,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    );
    let id_token = as_str(
        "AdminInitiateAuth",
        &authenticated["AuthenticationResult"],
        "IdToken",
    );
    SignedIn {
        pool_arn,
        id_token,
    }
}

/// Create the execution role the function runs as, carrying AWS's own managed execution-role
/// policy — the three log writes a run makes — and answer the role's ARN.
fn execution_role(emulator: &Started) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "lambda.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, text) = emulator.form_call(
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE),
            ("AssumeRolePolicyDocument", &trust),
        ],
    );
    assert_eq!(
        status, 200,
        "setup: CreateRole({EXECUTION_ROLE:?}) must answer 200, got {status} with {text}"
    );
    let role_arn = opt_element(&text, "Arn")
        .unwrap_or_else(|| panic!("setup: CreateRole({EXECUTION_ROLE:?}) must answer an ARN"));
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

/// Deploy the stack declaring the function — the inline source is archived into the deployment
/// package by CloudFormation, which is how a function whose handler is written here comes to
/// exist — and answer the ARN Lambda reports for it, once it reports it `Active`.
fn deployed_function(emulator: &Started, role_arn: &str) -> String {
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Backend": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": BACKEND_FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": role_arn,
                    "Timeout": FUNCTION_TIMEOUT,
                    "Code": { "ZipFile": BACKEND_HANDLER },
                },
            },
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
    // The invoke an admitted row's integration makes needs the function RUNNABLE, which is a
    // transition its own service owes: look until it reports it rather than sleeping on its
    // behalf.
    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let (status, text) = emulator.call(
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{BACKEND_FUNCTION}/configuration"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration must answer 200, got {status} with {text}"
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
        "setup: Lambda must report {BACKEND_FUNCTION:?} Active, got {configuration}"
    );
    as_str("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// The whole api, as a client scripts it: one `COGNITO_USER_POOLS`-gated `GET` whose `AWS_PROXY`
/// integration names the function, the grant that admits its invocation, and a deployment naming
/// the stage. Answers the api's id.
fn deployed_api(emulator: &Started, pool_arn: &str, function_arn: &str) -> String {
    let api_record = apigw(
        emulator,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "started-cognito-gate-api" })),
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
            "name": "pool-gate",
            "type": "COGNITO_USER_POOLS",
            // "A list of the Amazon Cognito user pool ARNs for the COGNITO_USER_POOLS
            // authorizer" (`Authorizer$providerARNs`): the one pool whose tokens this gate
            // accepts.
            "providerARNs": [pool_arn],
            // "The identity source for which authorization is requested"
            // (`Authorizer$identitySource`): the request header the token travels in.
            "identitySource": format!("method.request.header.{TOKEN_HEADER}"),
            // "If it equals 0, authorization caching is disabled": every row's own value is
            // evaluated, so one row cannot be decided by another's held result.
            "authorizerResultTtlInSeconds": 0,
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
        Some(json!({
            "authorizationType": "COGNITO_USER_POOLS",
            "authorizerId": authorizer_id,
        })),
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
            "uri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{function_arn}/\
                 invocations"
            ),
        })),
        201,
    );
    // The grant a deployment of a WHOLE api scopes by: `aws:SourceArn` is matched as a pattern,
    // so this one statement admits every stage and every method of this api.
    let (status, text) = emulator.call(
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{BACKEND_FUNCTION}/policy"),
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
        "setup: AddPermission must answer 201, got {status} with {text}"
    );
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

/// One invoke of the deployed stage as a client of a published address makes it: no credential of
/// this emulator at all, read ONCE — the status, the class the answer names and its body.
fn invoked(emulator: &Started, host: &str, path: &str, token: Option<&str>) -> (u16, String, String) {
    let url = format!("https://{}{path}", emulator.authority());
    let mut request = emulator.client().get(&url).header("host", host);
    if let Some(presented) = token {
        request = request.header(TOKEN_HEADER, presented);
    }
    let response = request
        .send()
        .unwrap_or_else(|error| panic!("nothing answered at {url} for host {host:?}: {error}"));
    let status = response.status().as_u16();
    let named = response
        .headers()
        .get(ERROR_TYPE_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let text = response.text().unwrap_or_default();
    (status, named, text)
}

/// Every marker a run of the backend printed, in the order its own log group reports them.
///
/// A group no run has created yet is not served at all, which reads here as the no runs it is: any
/// other refusal would read the same, so the markers a run leaves are what the rows assert on
/// rather than the read's own status.
fn ran_markers(emulator: &Started) -> Vec<String> {
    let group = format!("/aws/lambda/{BACKEND_FUNCTION}");
    let (status, text) = emulator.call(
        "logs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", "Logs_20140328.FilterLogEvents"),
        ],
        json!({ "logGroupName": group }).to_string().into_bytes(),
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
                .filter_map(|message| {
                    message
                        .trim()
                        .strip_prefix(BACKEND_MARKER)
                        .map(|marker| marker.trim().to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look at the backend's group until it reports `owed` markers, or until the budget passes, and
/// answer what it reported last.
///
/// A wait on the CONDITION: the delivery of a run's log is another service's work, and this suite
/// is not graded on how fast it happens.
fn awaited_markers(emulator: &Started, owed: usize) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = ran_markers(emulator);
        if reported.len() >= owed || Instant::now() >= deadline {
            return reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// RULE: the running emulator decides a `COGNITO_USER_POOLS`-gated method of a deployed stage at
/// the edge and answers every request terminally — `401` with the `Unauthorized` envelope and no
/// run of the backend for a value no named pool signed, the integration's own answer for a token
/// one of them minted.
#[test]
fn a_started_emulator_answers_every_request_to_a_pool_gated_rest_stage() {
    let emulator = Started::start();
    let role_arn = execution_role(&emulator);
    let function_arn = deployed_function(&emulator, &role_arn);
    let signed_in = signed_in_user(&emulator);
    let api = deployed_api(&emulator, &signed_in.pool_arn, &function_arn);

    let bearer_token = format!("Bearer {}", signed_in.id_token);
    let bearer_not_a_token = format!("Bearer {NOT_A_TOKEN}");
    let mut owed: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let marker = format!("row-{index}");
        let presented: Option<&str> = match row.presented {
            Presented::Nothing => None,
            Presented::Empty => Some(""),
            Presented::NotAToken => Some(NOT_A_TOKEN),
            Presented::BearerNotAToken => Some(&bearer_not_a_token),
            Presented::ThreeSegments => Some(THREE_SEGMENTS),
            Presented::IdToken => Some(&signed_in.id_token),
            Presented::BearerIdToken => Some(&bearer_token),
        };
        let tail = format!("/{STAGE}/{RESOURCE_PATH}?{MARKER_PARAMETER}={marker}");
        let (host, path) = match row.addressed {
            Addressing::OwnHost => (
                format!("{api}.execute-api.{REGION}.amazonaws.com"),
                tail.clone(),
            ),
            Addressing::ReservedPrefix => (
                emulator.authority(),
                format!("/_aws/execute-api/{api}{tail}"),
            ),
            Addressing::ApiIdSegment => (emulator.authority(), format!("/{api}{tail}")),
            Addressing::StageSegment => (emulator.authority(), tail.clone()),
        };
        let (status, named, text) = invoked(&emulator, &host, &path, presented);
        let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if row.runs {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from the stage, got {status} with {text}; the \
                 log:\n{}",
                emulator.log()
            );
            assert_eq!(
                answered,
                json!({ MARKER_PARAMETER: marker }),
                "case {case:?}: expected the integration's own envelope, got {text}"
            );
            owed.push(marker.clone());
        } else {
            assert_eq!(
                status, UNAUTHORIZED,
                "case {case:?}: expected HTTP {UNAUTHORIZED} from the gate, got {status} with \
                 {text}; the log:\n{}",
                emulator.log()
            );
            assert_eq!(
                answered.get(MESSAGE_MEMBER).and_then(Value::as_str),
                Some(UNAUTHORIZED_MESSAGE),
                "case {case:?}: expected {MESSAGE_MEMBER:?} to state {UNAUTHORIZED_MESSAGE:?}, \
                 got {text}"
            );
            assert_eq!(
                named, UNAUTHORIZED_EXCEPTION,
                "case {case:?}: expected {ERROR_TYPE_HEADER:?} to name \
                 {UNAUTHORIZED_EXCEPTION:?}, got {named:?}"
            );
        }
        // What the backend's own group holds now: exactly one line per ADMITTED row so far, in
        // the order those rows were served. A refused row that reached the integration shows up
        // as a marker nothing owed.
        let reported = awaited_markers(&emulator, owed.len());
        assert_eq!(
            reported, owed,
            "case {case:?}: expected the backend's group to hold {owed:?}, got {reported:?}; the \
             log:\n{}",
            emulator.log()
        );
    }
}
