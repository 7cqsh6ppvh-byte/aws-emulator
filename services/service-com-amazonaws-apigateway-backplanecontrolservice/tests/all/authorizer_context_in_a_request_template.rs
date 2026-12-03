// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `CUSTOM` authorizer PUBLISHES to the INTEGRATION REQUEST
//! template of the call it decided.
//!
//! THE RULE UNDER TEST: every key of the `context` map a Lambda authorizer returns is a value
//! of the call under `$context.authorizer.<key>`, and it is bound BEFORE the integration is
//! performed — so the integration REQUEST template renders from it, exactly as the integration
//! response template does. That is what lets an authorizer decide what the backend is asked
//! for: a `MOCK` whose request template branches on an authorizer's value answers the status
//! that branch names.
//!
//! The rows span what the rule generalises over: WHICH value the authorizer published for the
//! caller (one the template's branch matches and one it does not), and a key the authorizer
//! published NOTHING under — which is an absent value of the call rather than a template the
//! stage cannot render, so the template's own no-match branch is what decides.
//!
//! Only a suite mounting both services can pin this: the authorizer's decision is AWS Lambda's
//! return value and the api, the stage, the authorizer record and the method are API Gateway's.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for and every ARN names.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The function the authorizer names, and the handler its package declares.
const FUNCTION: &str = "tier-authorizer";
const HANDLER: &str = "lambda_function.lambda_handler";

/// The role the created function names. No IAM store is mounted here, so it is a value the
/// create carries rather than a record this suite relies on.
const ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// The header the authorizer declares as its identity source.
const IDENTITY_HEADER: &str = "authorization";

/// The path the custom-authorized methods sit on, one per authorizer TYPE: the two Lambda
/// authorizer types differ in the EVENT their function is handed, and the rule holds for both.
const ROUTES: [(&str, &str); 2] = [("tiered", "TOKEN"), ("tiered-request", "REQUEST")];

/// How long this suite waits for the clock-owed transition Lambda owes a created function, and
/// how often it looks. Generous on purpose, so a loaded host never decides the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The authorizer's function: it allows the invoked method and publishes the caller's TIER in
/// the `context` map of its result, which is the value the method's request template branches
/// on. The token reaches it as the `authorizationToken` of a `TOKEN` event and as a header of a
/// `REQUEST` one, so the one function serves both types. The token `plain` publishes no `tier`
/// at all, so the row presenting it reads a key the authorizer published nothing under.
const HANDLER_SOURCE: &str = r#"
def lambda_handler(event, context):
    token = event.get("authorizationToken")
    if token is None:
        headers = event.get("headers") or {}
        for name, value in headers.items():
            if name.lower() == "authorization":
                token = value
    token = token or ""
    published = {} if token == "plain" else {"tier": token}
    return {
        "principalId": "principal-" + token,
        "policyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Action": "execute-api:Invoke",
                    "Effect": "Allow",
                    "Resource": event["methodArn"],
                }
            ],
        },
        "context": published,
    }
"#;

/// The integration REQUEST template of the method: it branches on what the authorizer
/// published for this caller and names the integration response the call maps to, so WHICH
/// status the client is answered with is what the authorizer's value decided.
const REQUEST_TEMPLATE: &str = "#if($context.authorizer.tier == 'gold')\
                                {\"statusCode\": 202, \"label\": \"gold-context\"}\
                                #{else}\
                                {\"statusCode\": 200, \"label\": \"context-unmatched\"}\
                                #end";

/// The integration RESPONSE template both responses carry: it reads the label the request
/// template rendered, which is what the client reads back.
const RESPONSE_TEMPLATE: &str = "{\"label\":\"$input.path('$.label')\",\
                                 \"principal\":\"$context.authorizer.principalId\"}";

/// One answered request: its status and its body verbatim.
struct Answered {
    status: u16,
    body: Bytes,
}

impl Answered {
    /// The body as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as JSON, `Null` when it is not JSON at all.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The two services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: the control-plane calls carry a credential
    // scope so the router can name the target service, and the invokes carry no credential at
    // all, as a client of a published invoke URL sends none.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(engine),
    );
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

/// One API Gateway control-plane call that has to be accepted with `expected`.
async fn apigw(
    router: &MultiServiceRouter,
    case: &str,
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
        answered.status, expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// One AWS Lambda call over its `restJson1` wire.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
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
    .await;
    (answered.status, answered.json())
}

/// One request to the api's own invoke endpoint, carrying `token` as the identity source the
/// authorizer declares and no credential at all.
async fn invoke_as(
    router: &MultiServiceRouter,
    api: &str,
    route: &str,
    token: &str,
) -> Answered {
    dispatch(
        router,
        "GET",
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{STAGE}/{route}"),
        &[(IDENTITY_HEADER, token)],
        Bytes::new(),
    )
    .await
}

/// A .zip deployment package holding `source` as the module the handler names, written in
/// memory the way a caller uploads one.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// A required string member of a response body.
fn as_str(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {case:?}: expected a {member:?} in {body}"))
}

/// Look until Lambda first reports the function `Active`, which is that service's own
/// clock-owed transition.
async fn wait_until_active(router: &MultiServiceRouter) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (_, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            None,
        )
        .await;
        if configuration.get("State").and_then(Value::as_str) == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup CreateFunction: expected Lambda to report {FUNCTION:?} Active, got \
             {configuration}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Stand the authorizer's function and the api up, and deploy the api to [`STAGE`]; answers
/// the api's id.
async fn deployed(router: &MultiServiceRouter) -> String {
    let (status, function) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: expected HTTP 201, got {status} with {function}"
    );
    let function_arn = as_str("CreateFunction", &function, "FunctionArn");

    let api = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "authorizer-context-request-template" })),
        201,
    )
    .await;
    let api = as_str("CreateRestApi", &api, "id");
    let resources = apigw(
        router,
        "GetResources",
        "GET",
        &format!("/restapis/{api}/resources"),
        None,
        200,
    )
    .await;
    let root = resources
        .get("item")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .map(|item| as_str("GetResources", item, "id"))
        .expect("the api's root resource");

    let authorizers: Vec<(&str, String)> = {
        let mut created = Vec::new();
        for (route, kind) in ROUTES {
            let authorizer = apigw(
                router,
                "CreateAuthorizer",
                "POST",
                &format!("/restapis/{api}/authorizers"),
                Some(json!({
                    "name": format!("{route}-authorizer"),
                    "type": kind,
                    "authorizerUri": format!(
                        "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/\
                         {function_arn}/invocations"
                    ),
                    "identitySource": format!("method.request.header.{IDENTITY_HEADER}"),
                    "authorizerResultTtlInSeconds": 0,
                })),
                201,
            )
            .await;
            created.push((route, as_str("CreateAuthorizer", &authorizer, "id")));
        }
        created
    };
    // "Grants a principal permission to use a function", scoped by `SourceArn` to the
    // authorizer whose function the stage invokes.
    for (route, authorizer) in &authorizers {
        let (status, granted) = lambda(
            router,
            "POST",
            &format!("/2015-03-31/functions/{FUNCTION}/policy"),
            Some(json!({
                "StatementId": format!("apigateway-invoke-{route}"),
                "Action": "lambda:InvokeFunction",
                "Principal": "apigateway.amazonaws.com",
                "SourceArn": format!(
                    "arn:aws:execute-api:{REGION}:{account}:{api}/authorizers/{authorizer}",
                    account = engine::emulator_account_id(),
                ),
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "setup AddPermission({route}): expected HTTP 201, got {status} with {granted}"
        );
    }

    for (route, authorizer) in &authorizers {
        let resource = apigw(
            router,
            "CreateResource",
            "POST",
            &format!("/restapis/{api}/resources/{root}"),
            Some(json!({ "pathPart": route })),
            201,
        )
        .await;
        let resource = as_str("CreateResource", &resource, "id");
        apigw(
            router,
            "PutMethod",
            "PUT",
            &format!("/restapis/{api}/resources/{resource}/methods/GET"),
            Some(json!({ "authorizationType": "CUSTOM", "authorizerId": authorizer })),
            201,
        )
        .await;
        apigw(
            router,
            "PutIntegration",
            "PUT",
            &format!("/restapis/{api}/resources/{resource}/methods/GET/integration"),
            Some(json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": REQUEST_TEMPLATE },
                "passthroughBehavior": "NEVER",
            })),
            201,
        )
        .await;
        for status in ["200", "202"] {
            apigw(
                router,
                "PutMethodResponse",
                "PUT",
                &format!(
                    "/restapis/{api}/resources/{resource}/methods/GET/responses/{status}"
                ),
                Some(json!({})),
                201,
            )
            .await;
            apigw(
                router,
                "PutIntegrationResponse",
                "PUT",
                &format!(
                    "/restapis/{api}/resources/{resource}/methods/GET/integration/responses/\
                     {status}"
                ),
                Some(json!({
                    "statusCode": status,
                    "responseTemplates": { "application/json": RESPONSE_TEMPLATE },
                })),
                201,
            )
            .await;
        }
    }
    let deployment = apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
    let _ = as_str("CreateDeployment", &deployment, "id");
    wait_until_active(router).await;
    api
}

/// RULE: the `context` an authorizer publishes is a value of the call the INTEGRATION REQUEST
/// template renders from, so the branch that template takes — and therefore the status and the
/// body the client reads — is what the authorizer's own value decided.
#[tokio::test]
async fn the_authorizers_published_context_decides_the_request_templates_branch() {
    let router = emulator();
    let api = deployed(&router).await;

    /// One row: the token presented, and the status and label the call earns.
    struct Row {
        case: &'static str,
        token: &'static str,
        status: u16,
        label: &'static str,
    }
    // Rows differ along WHAT the authorizer published for the caller: a value the template's
    // branch matches, another value, and no value at all under that key — each driven through
    // both authorizer TYPES, whose functions are handed different events.
    let rows: &[Row] = &[
        Row {
            case: "the value the request template branches on",
            token: "gold",
            status: 202,
            label: "gold-context",
        },
        Row {
            case: "another value under the same key",
            token: "silver",
            status: 200,
            label: "context-unmatched",
        },
        Row {
            case: "a key the authorizer published nothing under",
            token: "plain",
            status: 200,
            label: "context-unmatched",
        },
    ];
    for (route, kind) in ROUTES {
        for row in rows {
            let case = format!("{} through a {kind} authorizer", row.case);
            let answered = invoke_as(&router, &api, route, row.token).await;
            assert_eq!(
                answered.status, row.status,
                "case {case:?}: expected HTTP {}, got {} with {:?}",
                row.status,
                answered.status,
                answered.text()
            );
            let body = answered.json();
            assert_eq!(
                body.get("label").and_then(Value::as_str),
                Some(row.label),
                "case {case:?}: expected the label {:?}, got {body}",
                row.label
            );
            // The principal the authorizer named is published beside its own values, so the
            // response template reads the same publication the request template did.
            assert_eq!(
                body.get("principal").and_then(Value::as_str),
                Some(format!("principal-{}", row.token).as_str()),
                "case {case:?}: expected the principal the authorizer named, got {body}"
            );
        }
    }
}
