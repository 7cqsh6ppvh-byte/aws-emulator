// SPDX-License-Identifier: CC0-1.0

//! WHEN a `COGNITO_USER_POOLS`-gated method of a deployed REST stage reaches its verdict, and
//! what that verdict depends on — the question a client asking "was my unauthenticated request
//! refused, or is it still in flight?" is really asking.
//!
//! RULE: **a deployed method whose `authorizationType` is `COGNITO_USER_POOLS` is decided from
//! the api's own deployed records and the key sets the user pools its authorizer's
//! `providerARNs` name publish, and from NOTHING ELSE: a request carrying no token one of those
//! pools signed at the authorizer's `Authorizer$identitySource` is answered — on the first
//! request, with no second look — `401` `{"message":"Unauthorized"}` naming
//! `UnauthorizedException` in `x-amzn-errortype`, whatever state the method's own integration
//! target is in, and a request carrying a token one of them signed is served the integration's
//! own envelope; a pool that is GONE signs nothing, so a token it minted earlier authorizes
//! nobody from then on.**
//!
//! `Method$authorizationType` gives `COGNITO_USER_POOLS` "for using a Cognito user pool",
//! `Authorizer$providerARNs` is "a list of the Amazon Cognito user pool ARNs for the
//! `COGNITO_USER_POOLS` authorizer" and `Authorizer$identitySource` "specifies the request
//! header mapping expression for the custom header holding the authorization token"; "By
//! default, Lambda functions send logs to a default log group named `/aws/lambda/<function
//! name>`" (`LoggingConfig$LogGroup`) is what makes a run of the backend — or its absence —
//! readable through `FilterLogEvents`, which is where a client looks to find out whether the
//! backend ran at all.
//!
//! What the neighbouring assembled-router suites pin, and this one does not repeat:
//! [`crate::apigateway_cognito_user_pools_authorizer`] pins WHICH refusal each class of
//! presented value earns behind a `MOCK` integration,
//! [`crate::apigateway_cognito_authorizer_spares_the_proxy_lambda`] pins that a refused leg
//! leaves the backing function uninvoked as the handler's own SDK call reports it, and
//! [`crate::apigateway_cognito_gate_backend_run_log`] pins the same read where a client reads
//! it, the function's own log group. All three gate a method whose integration target is there
//! and runnable. What only this suite reaches is the INDEPENDENCE in the rule: the refusal is
//! owed by records this emulator already holds, so it is reached without the integration's
//! target being consulted at all — a gated method whose `AWS_PROXY` uri names a function that
//! was never created refuses exactly as the served one does, rather than answering a failure of
//! resolving that target or leaving the caller with no answer — and it stops being owed the
//! moment the pool behind it is deleted.
//!
//! The rows differ along what the rule generalises over: the STATE of the method's integration
//! target (a function that exists, is `Active` and has granted API Gateway its invoke, and a
//! name no function in the account was ever created under), WHAT the request presents at the
//! identity source (nothing at all, the header carrying nothing, a value that is no token
//! behind the RFC 6750 bearer scheme, the pool's own identity token) and the STATE of the pool
//! the authorizer names when the request arrives (held, then deleted). Every row's FIRST answer
//! is asserted, with no retry of the request, because "answered at all" is half of what is
//! under test.
//!
//! The admitted leg of a method whose target is GONE is not driven here: that is the
//! integration's own failure rather than the gate's decision, and this suite is about what the
//! gate owes without its target.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason the sibling Cognito suites do.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::cognito_group_role_mapping::{claims_of, GOOD_PASSWORD};
use crate::query_wire::{form_encode, opt_element};

/// Keep this at or above the size the sibling router suites use.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request here is signed for, and so the Region of the pool's issuer, of the
/// functions and of the api's own invoke host. It is the Region the shared stack-settling helper
/// ([`wait_for_stack_status`]) reads a stack in, so the stack this suite deploys is the one that
/// helper waits for.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which the integration's own uri names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The role the backend runs as, its one inline document, the stack that archives the handler,
/// and the function that stack declares.
const EXECUTION_ROLE: &str = "xsvc-cognito-edge-gate-runner";
const LOGGING_POLICY: &str = "logging";
const STACK: &str = "xsvc-cognito-edge-gate-stack";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const BACKEND_FUNCTION: &str = "xsvc-cognito-edge-gate-backend";

/// The function name the other gated method's `AWS_PROXY` uri names — a name no function in
/// this account is ever created under, which is the integration target whose state the gate
/// must not depend on.
const ABSENT_FUNCTION: &str = "xsvc-cognito-edge-gate-never-created";

/// The stage the api is deployed to, and the two resource paths behind it.
const STAGE: &str = "prod";
const SERVED_PATH: &str = "served";
const ABSENT_PATH: &str = "absent";

/// The header the authorizer's identity source names, and the query parameter every request
/// carries its own marker in — which is what the handler prints, so one log line names the leg
/// that produced it.
const TOKEN_HEADER: &str = "Authorization";
const MARKER_PARAMETER: &str = "marker";

/// What the gate owes a request that authorized nobody: the status, the body's one member and
/// its fixed sentence, and the class the endpoint names it in.
const UNAUTHORIZED: u16 = 401;
const MESSAGE_MEMBER: &str = "message";
const UNAUTHORIZED_MESSAGE: &str = "Unauthorized";
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";
const UNAUTHORIZED_EXCEPTION: &str = "UnauthorizedException";

/// How CloudWatch Logs refuses a read of a group the account does not hold, which is what
/// "nothing ran, so nothing created the group" looks like to a client.
const GROUP_ABSENT_STATUS: u16 = 400;
const GROUP_ABSENT_EXCEPTION: &str = "ResourceNotFoundException";

/// The fixed part of the line the handler prints, which is what a client greps the backend's
/// group for.
const RUN_MARKER: &str = "BACKEND-INVOKED";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run
/// needs on any host, because what is under test is the gate's decision and not how fast an
/// interpreter gets through the handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long to wait for work the clock owes — a stack reaching `CREATE_COMPLETE`, a function
/// reaching `Active`, a run's log reaching its group — and how long between two looks. Generous
/// on purpose: everything waited for happens in this process, so a loaded host does not decide
/// the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the served method fronts: it prints the leg's marker inside the run, so the
/// backend's own log group says which legs reached it, and answers a proxy envelope naming the
/// claims the authorizer published for the token that admitted the request.
const PRINTING_HANDLER: &str = r#"
import json


def handler(event, context):
    parameters = event.get("queryStringParameters") or {}
    marker = parameters.get("marker") or "no-marker"
    print(f"BACKEND-INVOKED {marker}")
    context_members = event.get("requestContext") or {}
    authorizer = context_members.get("authorizer") or {}
    claims = authorizer.get("claims") or {}
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"marker": marker, "sub": claims.get("sub", "")}),
    }
"#;

/// One answered request: its status, its headers and its body verbatim.
struct Answered {
    status: u16,
    headers: http::HeaderMap,
    body: Bytes,
}

impl Answered {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    fn summary(&self) -> String {
        format!("{} {}", self.status, self.text())
    }
}

/// The emulator as it is ASSEMBLED, on one engine: the pool whose key set the gate reads is the
/// pool this suite mints, and the group the backend's run is delivered to is the group this
/// suite reads.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<::engine::InMemoryEngine> = Arc::new(::engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification belongs to the emulator, not to this check: the credential scope
    // is what routes an SDK request, and an invoke of the deployed stage carries none at all,
    // as a client of that URL sends none.
    router.set_request_authentication(false);
    router
}

/// The access key id this emulator publishes, which speaks for the account's own identity.
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// A SigV4 `Authorization` whose credential scope names `signing_name`. The signature itself is
/// never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/{signing_name}/\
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
        headers: parts.headers,
        body,
    }
}

/// One awsQuery call of `service`, answered with its status and its XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> Answered {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    dispatch(
        router,
        "POST",
        &format!("{service}.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization(service)),
        ],
        Bytes::from(body),
    )
    .await
}

/// One awsQuery call that has to be accepted, answered with its XML body.
async fn accepted_query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let answered = query(router, service, version, action, members).await;
    assert_eq!(
        answered.status,
        200,
        "setup: {service} {action} must answer 200, got {}",
        answered.summary()
    );
    answered.text()
}

/// One awsJson1_1 call to the Amazon Cognito user pools service, answered with its status and
/// its parsed body.
async fn cognito_call(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    dispatch(
        router,
        "POST",
        &format!("cognito-idp.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            (
                "x-amz-target",
                &format!("AWSCognitoIdentityProviderService.{operation}"),
            ),
            ("authorization", &authorization("cognito-idp")),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// One such call that must succeed.
async fn cognito(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let answered = cognito_call(router, operation, body).await;
    assert_eq!(
        answered.status,
        200,
        "setup: cognito-idp {operation} must answer 200, got {}",
        answered.summary()
    );
    answered.json()
}

/// One AWS Lambda call over its `restJson1` wire.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answered {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    dispatch(
        router,
        method,
        &format!("lambda.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("lambda")),
        ],
        Bytes::from(payload),
    )
    .await
}

/// One CloudWatch Logs call over its `awsJson1_1` wire.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    dispatch(
        router,
        "POST",
        &format!("logs.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("authorization", &authorization("logs")),
            ("x-amz-target", &format!("Logs_20140328.{operation}")),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// One API Gateway control-plane call that has to answer `expected`.
async fn apigw(
    router: &MultiServiceRouter,
    what: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
        router,
        method,
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::from(payload),
    )
    .await;
    assert_eq!(
        answered.status,
        expected,
        "setup {what:?}: must answer HTTP {expected}, got {}",
        answered.summary()
    );
    answered.json()
}

/// A required string member of a response body.
fn as_str(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {member:?}, got {body}"))
}

/// One claim of a minted token, as a string.
///
/// The compact-JWS reading itself is the sibling suite's ([`claims_of`]), which is the one
/// reader of a minted token's claim set in this target.
fn claim(token: &str, name: &str) -> String {
    let claims = claims_of(token);
    claims
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a minted token must carry a string {name:?} claim, got {claims}"))
        .to_string()
}

/// What one pool's sign-in produced: the pool's id and ARN, and the identity token of the
/// sign-in.
struct Pool {
    id: String,
    arn: String,
    id_token: String,
}

/// Mint one pool, one app client and one confirmed user, and sign that user in the way an
/// administrator does.
async fn pool_with_signed_in_user(
    router: &MultiServiceRouter,
    pool_name: &str,
    username: &str,
) -> Pool {
    let pool = cognito(router, "CreateUserPool", &json!({ "PoolName": pool_name })).await;
    let id = as_str("CreateUserPool", &pool["UserPool"], "Id");
    let arn = as_str("CreateUserPool", &pool["UserPool"], "Arn");
    let client = cognito(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": id,
            "ClientName": format!("{pool_name}-client"),
            // The flow the sign-in below uses, plus the refresh flow AWS requires beside any
            // other `ALLOW_` flow.
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"]
        }),
    )
    .await;
    let client_id = as_str("CreateUserPoolClient", &client["UserPoolClient"], "ClientId");
    cognito(
        router,
        "AdminCreateUser",
        &json!({ "UserPoolId": id, "Username": username }),
    )
    .await;
    cognito(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "Permanent": true
        }),
    )
    .await;
    let signed_in = cognito(
        router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD }
        }),
    )
    .await;
    let result = &signed_in["AuthenticationResult"];
    Pool {
        id,
        arn,
        id_token: as_str("AdminInitiateAuth", result, "IdToken"),
    }
}

/// Create the execution role the backend runs as, carrying the log grants every execution role
/// needs. Answers the role's ARN.
async fn create_execution_role(router: &MultiServiceRouter) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "lambda.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = accepted_query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    let role_arn = opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("setup: CreateRole({EXECUTION_ROLE:?}) must answer an ARN"));
    let logging = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["logs:CreateLogGroup", "logs:CreateLogStream", "logs:PutLogEvents"],
            "Resource": "*",
        }],
    })
    .to_string();
    accepted_query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE),
            ("PolicyName", LOGGING_POLICY),
            ("PolicyDocument", &logging),
        ],
    )
    .await;
    role_arn
}

/// Deploy the stack declaring the backend: the inline source is archived into the deployment
/// package by CloudFormation, which is how a function whose handler is written here comes to
/// exist at all. Answers the ARN Lambda reports for it, once it reports it `Active`.
async fn deploy_function(router: &MultiServiceRouter, role_arn: &str) -> String {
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
                    "Code": { "ZipFile": PRINTING_HANDLER },
                },
            },
        },
    })
    .to_string();
    accepted_query(
        router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", &template)],
    )
    .await;
    let (reached, described) = wait_for_stack_status(router, STACK, CREATE_COMPLETE).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {described}"
    );
    // The invoke the integration makes needs the function RUNNABLE, which is a transition its
    // own service owes: look until it reports it rather than sleeping a span on its behalf.
    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let reported = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{BACKEND_FUNCTION}/configuration"),
            None,
        )
        .await
        .json();
        if reported.get("State").and_then(Value::as_str) == Some("Active")
            || Instant::now() >= deadline
        {
            break reported;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        configuration.get("State").and_then(Value::as_str),
        Some("Active"),
        "setup: Lambda must report {BACKEND_FUNCTION:?} Active, got {configuration}"
    );
    as_str("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// The default log group of the function `name` — "By default, Lambda functions send logs to a
/// default log group named `/aws/lambda/<function name>`".
fn group_of(name: &str) -> String {
    format!("/aws/lambda/{name}")
}

/// The `AWS_PROXY` uri of a method whose integration is the function ARN `function_arn`.
fn proxy_uri(function_arn: &str) -> String {
    format!(
        "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{function_arn}/invocations"
    )
}

/// The ARN of a function of this account by name, which is what an integration's uri carries
/// whether or not such a function was ever created.
fn function_arn_of(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{name}")
}

/// The error shape an answer names, however this protocol carries it: the `x-amzn-errortype`
/// header, else the `__type` member of the document.
fn named_error(answered: &Answered) -> String {
    answered.header(ERROR_TYPE_HEADER).unwrap_or_else(|| {
        answered.json()["__type"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    })
}

/// The messages `FilterLogEvents` reports for `group`, or `None` when the account holds no such
/// group at all — which is what "nothing ran, so nothing created it" looks like to a client.
///
/// ONLY the modelled not-found refusal reads as that absence: any other answer is a failure of
/// the read itself, and letting it read as "the group is not there" would let an absence hold
/// for the wrong reason.
async fn delivered(router: &MultiServiceRouter, group: &str) -> Option<Vec<String>> {
    let answered = logs(router, "FilterLogEvents", &json!({ "logGroupName": group })).await;
    if answered.status != 200 {
        assert!(
            answered.status == GROUP_ABSENT_STATUS
                && named_error(&answered).contains(GROUP_ABSENT_EXCEPTION),
            "a read of {group:?} must either be served or refused {GROUP_ABSENT_EXCEPTION:?} with \
             HTTP {GROUP_ABSENT_STATUS}, got {}",
            answered.summary()
        );
        return None;
    }
    Some(
        answered.json()["events"]
            .as_array()
            .map(|events| {
                events
                    .iter()
                    .map(|event| {
                        event["message"]
                            .as_str()
                            .unwrap_or_default()
                            .trim()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// Every line of `group` that carries [`RUN_MARKER`], which is one per run of the handler.
fn runs(delivered: &[String]) -> Vec<String> {
    delivered
        .iter()
        .filter(|message| message.contains(RUN_MARKER))
        .cloned()
        .collect()
}

/// Look in `group` until a line carrying `wanted` is held, and answer every run line the group
/// then holds. The wait is on the CONDITION — a delivery another service makes — so it polls
/// until it holds rather than sleeping a span.
async fn awaited_run(router: &MultiServiceRouter, group: &str, wanted: &str) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = delivered(router, group).await.unwrap_or_default();
        let lines = runs(&held);
        if lines.iter().any(|line| line.contains(wanted)) || Instant::now() >= deadline {
            return lines;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// WHICH gated method a row addresses, which is the state of the integration target behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// A function that exists, reports `Active` and has granted API Gateway its invoke.
    Served,
    /// A name no function in this account was ever created under.
    NeverCreated,
}

/// WHICH value a row presents at the authorizer's identity source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presented {
    /// No `Authorization` header at all — the unauthenticated leg.
    Nothing,
    /// The header, carrying nothing.
    Empty,
    /// A value that is no token at all, behind the RFC 6750 bearer scheme.
    BearerNotAToken,
    /// The identity token the pool minted for the signed-in user.
    PoolIdToken,
}

/// What the gate owes a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// The authorizer does not admit what the request presented, so it authorized nobody: the
    /// `401` sentence, and no run of any backend.
    Unauthorized,
    /// The authorizer admitted the request: the integration ran and its own envelope is served.
    Served,
}

/// One request to the deployed stage.
struct Row {
    case: &'static str,
    target: Target,
    presented: Presented,
    owed: Owed,
}

/// The rows, in order. Every refused row runs BEFORE the admitted one, so what the backend's
/// group holds at the end names exactly the legs that reached the integration.
const ROWS: &[Row] = &[
    Row {
        case: "no Authorization header at all, on a method whose target was never created",
        target: Target::NeverCreated,
        presented: Presented::Nothing,
        owed: Owed::Unauthorized,
    },
    Row {
        case: "an Authorization header carrying nothing, target never created",
        target: Target::NeverCreated,
        presented: Presented::Empty,
        owed: Owed::Unauthorized,
    },
    Row {
        case: "a value that is no token behind the bearer scheme, target never created",
        target: Target::NeverCreated,
        presented: Presented::BearerNotAToken,
        owed: Owed::Unauthorized,
    },
    Row {
        case: "no Authorization header at all, on a method whose target is runnable",
        target: Target::Served,
        presented: Presented::Nothing,
        owed: Owed::Unauthorized,
    },
    Row {
        case: "an Authorization header carrying nothing, target runnable",
        target: Target::Served,
        presented: Presented::Empty,
        owed: Owed::Unauthorized,
    },
    Row {
        case: "a value that is no token behind the bearer scheme, target runnable",
        target: Target::Served,
        presented: Presented::BearerNotAToken,
        owed: Owed::Unauthorized,
    },
    Row {
        case: "the pool's own identity token, target runnable",
        target: Target::Served,
        presented: Presented::PoolIdToken,
        owed: Owed::Served,
    },
];

/// RULE: a `COGNITO_USER_POOLS`-gated method of a deployed stage reaches its verdict from the
/// deployed api and the pools its authorizer names alone — refusing on the first request
/// whatever state its integration target is in, serving the integration's own envelope for a
/// token one of those pools signed, and refusing that same token once the pool behind it is
/// gone.
#[test]
fn a_cognito_gated_method_refuses_without_consulting_its_integration_target() {
    std::thread::Builder::new()
        .name("apigateway-cognito-edge-gate".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                // The IO and TIME drivers a service's background work needs.
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(suite());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}

async fn suite() {
    let router = emulator();

    // 1. The role and the one function that exists, granted to API Gateway.
    let role_arn = create_execution_role(&router).await;
    let function_arn = deploy_function(&router, &role_arn).await;
    let granted = lambda(
        &router,
        "POST",
        &format!("/2015-03-31/functions/{BACKEND_FUNCTION}/policy"),
        Some(json!({
            "StatementId": "apigw-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
        })),
    )
    .await;
    assert_eq!(
        granted.status,
        201,
        "setup: AddPermission must answer 201, got {}",
        granted.summary()
    );
    // Nothing has run, so neither function's group exists: the absence every refused row is
    // read against starts out as "the group is not there at all".
    for name in [BACKEND_FUNCTION, ABSENT_FUNCTION] {
        let group = group_of(name);
        let held = delivered(&router, &group).await;
        assert!(
            held.is_none(),
            "setup: nothing has run, so {group:?} must not exist yet, got {held:?}"
        );
    }

    // 2. The pool whose tokens the gate admits, and the sign-in that mints one.
    let pool = pool_with_signed_in_user(&router, "edge-gate-pool", "gate-user").await;
    let subject = claim(&pool.id_token, "sub");

    // 3. The api: one authorizer over that pool, and two gated methods differing only in the
    //    state of the integration target their `AWS_PROXY` uri names.
    let api_record = apigw(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "cognito-edge-gated-api" })),
        201,
    )
    .await;
    let api = as_str("CreateRestApi", &api_record, "id");
    let root = as_str("CreateRestApi", &api_record, "rootResourceId");
    let identity_source = format!("method.request.header.{TOKEN_HEADER}");
    let authorizer = apigw(
        &router,
        "CreateAuthorizer",
        "POST",
        &format!("/restapis/{api}/authorizers"),
        Some(json!({
            "name": "pool-gate",
            "type": "COGNITO_USER_POOLS",
            "providerARNs": [pool.arn],
            "identitySource": identity_source,
            "authorizerResultTtlInSeconds": 0,
        })),
        201,
    )
    .await;
    let authorizer_id = as_str("CreateAuthorizer", &authorizer, "id");
    for (path, target_arn) in [
        (SERVED_PATH, function_arn.clone()),
        (ABSENT_PATH, function_arn_of(ABSENT_FUNCTION)),
    ] {
        let resource = apigw(
            &router,
            "CreateResource",
            "POST",
            &format!("/restapis/{api}/resources/{root}"),
            Some(json!({ "pathPart": path })),
            201,
        )
        .await;
        let resource_id = as_str("CreateResource", &resource, "id");
        let method = format!("/restapis/{api}/resources/{resource_id}/methods/GET");
        apigw(
            &router,
            "PutMethod",
            "PUT",
            &method,
            Some(json!({
                "authorizationType": "COGNITO_USER_POOLS",
                "authorizerId": authorizer_id,
            })),
            201,
        )
        .await;
        apigw(
            &router,
            "PutIntegration",
            "PUT",
            &format!("{method}/integration"),
            Some(json!({
                "type": "AWS_PROXY",
                // `integrationHttpMethod` travels under its `jsonName`, which is what
                // `smithy_query(query="operation",operation="PutIntegration")` reports.
                "httpMethod": "POST",
                "uri": proxy_uri(&target_arn),
            })),
            201,
        )
        .await;
        // The gate's decision is taken on PERSISTED records, which is what a read reports.
        let read_method = apigw(&router, "GetMethod", "GET", &method, None, 200).await;
        assert_eq!(
            read_method["authorizationType"].as_str(),
            Some("COGNITO_USER_POOLS"),
            "the stored method on /{path} must be gated by the user pool, got {read_method}"
        );
        assert_eq!(
            read_method["authorizerId"].as_str(),
            Some(authorizer_id.as_str()),
            "the stored method on /{path} must name the authorizer created for it, got \
             {read_method}"
        );
    }
    apigw(
        &router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;

    // 4. The rows: each one's FIRST answer, with no retry of the request.
    let invoke_host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let mut admitted_marker = String::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let marker = format!("leg-{index}");
        let path = match row.target {
            Target::Served => SERVED_PATH,
            Target::NeverCreated => ABSENT_PATH,
        };
        let presented: Option<String> = match row.presented {
            Presented::Nothing => None,
            Presented::Empty => Some(String::new()),
            Presented::BearerNotAToken => Some("Bearer not-a-real-jwt.at.all".to_string()),
            Presented::PoolIdToken => Some(pool.id_token.clone()),
        };
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(value) = presented.as_deref() {
            headers.push((TOKEN_HEADER, value));
        }
        let answered = dispatch(
            &router,
            "GET",
            &invoke_host,
            &format!("/{STAGE}/{path}?{MARKER_PARAMETER}={marker}"),
            &headers,
            Bytes::new(),
        )
        .await;
        match row.owed {
            Owed::Unauthorized => {
                assert_unauthorized(case, &answered);
                // The refusal is the whole answer: no run of the served backend was started by
                // it, which is read where a client reads it.
                let held = delivered(&router, &group_of(BACKEND_FUNCTION)).await;
                let lines = held.as_deref().map(runs).unwrap_or_default();
                assert!(
                    !lines.iter().any(|line| line.contains(&marker)),
                    "case {case:?}: the refused request must leave no run of the backend, got \
                     {lines:?}"
                );
            }
            Owed::Served => {
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: expected the integration's own 200, got {}",
                    answered.summary()
                );
                assert_eq!(
                    answered.json(),
                    json!({ "marker": marker, "sub": subject }),
                    "case {case:?}: expected the handler's envelope naming the admitted token's \
                     subject, got {}",
                    answered.summary()
                );
                admitted_marker = marker;
            }
        }
    }

    // 5. What the integration actually RAN: exactly one run, the admitted leg's, and the group
    //    the never-created target would log to does not exist at all.
    assert!(
        !admitted_marker.is_empty(),
        "the table must drive the admitted leg"
    );
    let served_group = group_of(BACKEND_FUNCTION);
    let lines = awaited_run(&router, &served_group, &admitted_marker).await;
    assert_eq!(
        lines.len(),
        1,
        "exactly one run — the admitted leg's — must have reached the backend, got {lines:?}"
    );
    assert!(
        lines[0].contains(&admitted_marker),
        "the one run must be the admitted leg's, got {lines:?}"
    );
    let looked_again = delivered(&router, &served_group).await.unwrap_or_default();
    assert_eq!(
        runs(&looked_again),
        lines,
        "a second look must read exactly what the first did, got {looked_again:?}"
    );
    let absent_group = group_of(ABSENT_FUNCTION);
    let never_ran = delivered(&router, &absent_group).await;
    assert!(
        never_ran.is_none(),
        "no function of that name exists, so {absent_group:?} must not exist either, got \
         {never_ran:?}"
    );

    // 6. The pool the authorizer names is DELETED: the token it minted earlier authorizes
    //    nobody from then on, and the backend still runs only the one time.
    let deleted = cognito_call(
        &router,
        "DeleteUserPool",
        &json!({ "UserPoolId": pool.id }),
    )
    .await;
    assert_eq!(
        deleted.status,
        200,
        "DeleteUserPool must answer 200, got {}",
        deleted.summary()
    );
    let after_deletion = dispatch(
        &router,
        "GET",
        &invoke_host,
        &format!("/{STAGE}/{SERVED_PATH}?{MARKER_PARAMETER}=after-pool-deletion"),
        &[(TOKEN_HEADER, pool.id_token.as_str())],
        Bytes::new(),
    )
    .await;
    assert_unauthorized(
        "the pool's own identity token once the pool is deleted",
        &after_deletion,
    );
    let after = delivered(&router, &served_group).await.unwrap_or_default();
    assert_eq!(
        runs(&after),
        lines,
        "the refusal after the pool's deletion must leave the backend's one run alone, got \
         {after:?}"
    );
}

/// What every refused row is owed: the status, the fixed body and the class named in the
/// header.
fn assert_unauthorized(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status, UNAUTHORIZED,
        "case {case:?}: expected HTTP {UNAUTHORIZED} from the gate, got {}",
        answered.summary()
    );
    assert_eq!(
        answered.json(),
        json!({ MESSAGE_MEMBER: UNAUTHORIZED_MESSAGE }),
        "case {case:?}: expected the fixed refusal body, got {}",
        answered.summary()
    );
    assert_eq!(
        answered.header(ERROR_TYPE_HEADER).as_deref(),
        Some(UNAUTHORIZED_EXCEPTION),
        "case {case:?}: expected {ERROR_TYPE_HEADER:?} to name {UNAUTHORIZED_EXCEPTION:?}, got \
         {:?}",
        answered.header(ERROR_TYPE_HEADER)
    );
}
