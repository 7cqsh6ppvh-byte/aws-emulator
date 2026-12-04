// SPDX-License-Identifier: CC0-1.0

//! What the `requestContext` of an `AWS_PROXY` event says about the call the stage served.
//!
//! The rule under test, one level above any one request:
//!
//! > The proxy event's `requestContext` reports the FACTS OF THE CALL the stage served, each
//! > read off the request and off the records that resolved it: `protocol` is the HTTP protocol
//! > the request arrived over, and `identity` is who made it — which, for a method that
//! > requires an API key, includes `apiKey`, the key value the request presented, and
//! > `apiKeyId`, the id of the stored key that admitted it. A method that requires no key is
//! > admitted by none, so it reports neither.
//!
//! Why it matters: a handler behind a proxy integration sees the request only through that
//! event. A missing `protocol` makes a handler that logs or branches on it read `None` for
//! every call, and a missing `identity.apiKey`/`apiKeyId` leaves a multi-tenant handler unable
//! to tell WHICH client it is serving — the one fact a key-required method exists to establish.
//!
//! Two services have to agree for the rule to hold — API Gateway holds the api, the stage, the
//! key and the plan; Lambda runs the function that is handed the event — so both are mounted on
//! this suite's own engine, and every assertion is made on the event THE HANDLER RECEIVED,
//! echoed back through the method response.
//!
//! The rows differ along what the rule generalises over: the verb the client sends (a `GET`
//! matched by the method's own verb, a `POST` and a `DELETE` matched by the `ANY` catch-all),
//! whether the resource path is literal or binds a path parameter, whether the request carries
//! a query string, and whether the method requires an API key — with the keyed row asserting
//! the key's own value and id and every other row asserting that neither member is invented.
//!
//! The harness is `pub(crate)` because the sibling suites that drive the same two services over
//! the same wiring reuse it rather than standing a second emulator up their own way
//! ([`crate::lambda_integration_backend_verb`], [`crate::invoke_grant_names_the_deployed_method`]).

use std::io::Write as _;
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the Region every ARN names.
pub(crate) const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
pub(crate) const STAGE: &str = "live";

/// The protocol the emulator's own front door serves a request over, which is what
/// `$context.protocol` reports: "the request protocol, for example, HTTP/1.1".
const PROTOCOL: &str = "HTTP/1.1";

/// The stage variable every row's stage carries, which the authorizer suite reads back out of
/// the event it was handed.
pub(crate) const STAGE_VARIABLE: &str = "shelf";
pub(crate) const STAGE_VARIABLE_VALUE: &str = "front";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. No IAM store is
/// mounted here, so it is a value the create carries rather than a record this suite relies on.
pub(crate) const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The one key type a `UsagePlanKey` takes: "Currently, the valid key type is `API_KEY`"
/// (`smithy_query(query="doc", shape="UsagePlanKey", member="type")`).
const API_KEY_TYPE: &str = "API_KEY";

/// How long one invocation is given, as the function's own `Timeout`.
pub(crate) const FUNCTION_TIMEOUT: u64 = 30;

/// The function the `AWS_PROXY` integrations of this suite name, and the handler it carries.
const FUNCTION: &str = "proxy-event-facts";
pub(crate) const ECHO_HANDLER: &str = "lambda_function.lambda_handler";

/// One answered request: its status, its headers and its body verbatim.
pub(crate) struct Answered {
    pub(crate) status: u16,
    headers: http::HeaderMap,
    pub(crate) body: Bytes,
}

impl Answered {
    /// One response header's value.
    pub(crate) fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// API Gateway and Lambda over ONE shared engine, as `core/router/src/lib.rs` mounts them: the
/// function a proxy integration names is invoked over this same router.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: a control-plane call carries a credential
    // scope so the router can name the target service, and an invoke carries no credential at
    // all, as a client of a published invoke URL sends none.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(std::sync::Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature itself is never checked.
pub(crate) fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
pub(crate) async fn dispatch(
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

/// One API Gateway control-plane call that has to answer `expected`.
pub(crate) async fn apigw(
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
pub(crate) async fn lambda(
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

/// One request to the api's own invoke endpoint — the host
/// `{rest-api-id}.execute-api.{region}.amazonaws.com` — carrying `headers` and `body`.
pub(crate) async fn invoke(
    router: &MultiServiceRouter,
    api: &str,
    verb: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answered {
    dispatch(
        router,
        verb,
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{STAGE}{path}"),
        headers,
        body,
    )
    .await
}

/// The member `name` of a JSON object, as text.
pub(crate) fn member(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup {case:?}: no {name:?} in {body}"))
        .to_string()
}

/// A .zip deployment package holding `source` as `lambda_function.py`, written in memory the
/// way a caller uploads one.
pub(crate) fn package(source: &str) -> Vec<u8> {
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

/// How long this suite waits for another service's clock-owed transition (a created function
/// becoming `Active`), and how often it looks. The span belongs to Lambda, so nothing here
/// sleeps a fixed span on its behalf.
pub(crate) const WAIT: Duration = Duration::from_secs(60);
pub(crate) const LOOK: Duration = Duration::from_millis(50);

/// Poll `GetFunctionConfiguration` until Lambda first reports `function` `Active`.
pub(crate) async fn wait_until_active(router: &MultiServiceRouter, function: &str) {
    let looks = WAIT.as_millis() / LOOK.as_millis().max(1);
    let mut last = Value::Null;
    for _ in 0..looks {
        let reported = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            None,
        )
        .await;
        if reported.json().get("State").and_then(Value::as_str) == Some("Active") {
            return;
        }
        last = reported.json();
        tokio::time::sleep(LOOK).await;
    }
    panic!("setup CreateFunction({function}): never became Active, last read {last}");
}

/// Create one function from `source`, answering its ARN.
pub(crate) async fn created_function(
    router: &MultiServiceRouter,
    name: &str,
    handler: &str,
    source: &str,
) -> String {
    let created = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": handler,
            "Timeout": FUNCTION_TIMEOUT,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)),
            },
        })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "setup CreateFunction({name}): expected HTTP 201 from Lambda, got {} with {:?}",
        created.status,
        created.text()
    );
    let arn = member("CreateFunction", &created.json(), "FunctionArn");
    wait_until_active(router, name).await;
    arn
}

/// Grant `apigateway.amazonaws.com` `lambda:InvokeFunction` on `function`, narrowed by the
/// members `narrowing` names — nothing at all for a grant that admits every caller of it.
pub(crate) async fn grant(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    statement: &str,
    narrowing: &[(&str, &str)],
) {
    let mut request = serde_json::Map::from_iter([
        ("StatementId".to_string(), json!(statement)),
        ("Action".to_string(), json!("lambda:InvokeFunction")),
        ("Principal".to_string(), json!("apigateway.amazonaws.com")),
    ]);
    for (name, value) in narrowing {
        request.insert((*name).to_string(), json!(value));
    }
    let granted = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(Value::Object(request)),
    )
    .await;
    assert_eq!(
        granted.status,
        201,
        "setup AddPermission({case:?}): expected HTTP 201 from Lambda, got {} with {:?}",
        granted.status,
        granted.text()
    );
}

/// Take that statement off `function` again, so the next row starts from the grants it names.
pub(crate) async fn revoke(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    statement: &str,
) {
    let removed = lambda(
        router,
        "DELETE",
        &format!("/2015-03-31/functions/{function}/policy/{statement}"),
        None,
    )
    .await;
    assert_eq!(
        removed.status,
        204,
        "setup RemovePermission({case:?}): expected HTTP 204 from Lambda, got {} with {:?}",
        removed.status,
        removed.text()
    );
}

/// The root resource of `api`.
pub(crate) async fn root_resource(router: &MultiServiceRouter, api: &str) -> String {
    let resources = apigw(
        router,
        "GetResources",
        "GET",
        &format!("/restapis/{api}/resources"),
        None,
        200,
    )
    .await;
    member(
        "GetResources",
        &resources
            .get("item")
            .and_then(|items| items.get(0).cloned())
            .unwrap_or(Value::Null),
        "id",
    )
}

/// A child resource of `parent` named `part`, answering its id.
pub(crate) async fn resource(
    router: &MultiServiceRouter,
    api: &str,
    parent: &str,
    part: &str,
) -> String {
    let created = apigw(
        router,
        &format!("CreateResource({part})"),
        "POST",
        &format!("/restapis/{api}/resources/{parent}"),
        Some(json!({ "pathPart": part })),
        201,
    )
    .await;
    member(&format!("CreateResource({part})"), &created, "id")
}

/// The `uri` an integration names `function`'s invoking action by.
pub(crate) fn invocation_uri(function: &str) -> String {
    format!(
        "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{function}/invocations"
    )
}

/// `PutMethod` and `PutIntegration` for one method of `resource`.
pub(crate) async fn method_with_integration(
    router: &MultiServiceRouter,
    api: &str,
    resource: &str,
    verb: &str,
    method: Value,
    integration: Value,
) {
    apigw(
        router,
        &format!("PutMethod({resource}/{verb})"),
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/{verb}"),
        Some(method),
        201,
    )
    .await;
    apigw(
        router,
        &format!("PutIntegration({resource}/{verb})"),
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/{verb}/integration"),
        Some(integration),
        201,
    )
    .await;
}

/// The handler every row of this suite runs: it answers the proxy response envelope whose body
/// is the `requestContext` it was handed, so what is asserted is the event the function
/// RECEIVED.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps(event.get("requestContext") or {}),
    }
"#;

/// One row: the request the client makes and what the event's `identity` must then carry for
/// the API key.
struct Row {
    case: &'static str,
    verb: &'static str,
    /// The path within the stage, query string included.
    path: &'static str,
    /// Whether the request presents the API key the usage plan associates with the stage.
    keyed: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a GET of a literal path behind a method that requires no key",
        verb: "GET",
        path: "/plain",
        keyed: false,
    },
    Row {
        case: "a POST matched by the ANY catch-all of a parameterised path",
        verb: "POST",
        path: "/things/42?tag=a",
        keyed: false,
    },
    Row {
        case: "a DELETE matched by the same catch-all, carrying no query string",
        verb: "DELETE",
        path: "/things/7",
        keyed: false,
    },
    Row {
        case: "a GET presenting the key a key-required method is admitted by",
        verb: "GET",
        path: "/keyed",
        keyed: true,
    },
];

#[tokio::test]
async fn the_proxy_event_reports_the_protocol_and_the_api_key_of_the_call() {
    let router = emulator();
    let function = created_function(&router, FUNCTION, ECHO_HANDLER, HANDLER_SOURCE).await;
    // The grant names no `SourceArn`, so it admits the invocation from every method of every
    // api: WHICH method may invoke the function is not what these rows vary.
    grant(&router, "every method", FUNCTION, "apigateway-invoke", &[]).await;

    let api = member(
        "CreateRestApi",
        &apigw(
            &router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "proxy-event-call-facts" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(&router, &api).await;
    let plain = resource(&router, &api, &root, "plain").await;
    let keyed = resource(&router, &api, &root, "keyed").await;
    let things = resource(&router, &api, &root, "things").await;
    let one_thing = resource(&router, &api, &things, "{id}").await;
    let integration = json!({
        "type": "AWS_PROXY",
        // `integrationHttpMethod` travels under its `jsonName`, which is what
        // `smithy_query(query="operation", operation="PutIntegration")` reports.
        "httpMethod": "POST",
        "uri": invocation_uri(&function),
    });
    method_with_integration(
        &router,
        &api,
        &plain,
        "GET",
        json!({ "authorizationType": "NONE" }),
        integration.clone(),
    )
    .await;
    method_with_integration(
        &router,
        &api,
        &keyed,
        "GET",
        json!({ "authorizationType": "NONE", "apiKeyRequired": true }),
        integration.clone(),
    )
    .await;
    method_with_integration(
        &router,
        &api,
        &one_thing,
        "ANY",
        json!({ "authorizationType": "NONE" }),
        integration,
    )
    .await;
    apigw(
        &router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({
            "stageName": STAGE,
            "variables": { STAGE_VARIABLE: STAGE_VARIABLE_VALUE },
        })),
        201,
    )
    .await;

    // The key the stage's usage plan associates with it, which the key-required method admits.
    let key = apigw(
        &router,
        "CreateApiKey",
        "POST",
        "/apikeys",
        Some(json!({ "name": "call-facts-key", "enabled": true })),
        201,
    )
    .await;
    let key_id = member("CreateApiKey", &key, "id");
    let key_value = member("CreateApiKey", &key, "value");
    let plan = member(
        "CreateUsagePlan",
        &apigw(
            &router,
            "CreateUsagePlan",
            "POST",
            "/usageplans",
            Some(json!({
                "name": "call-facts-plan",
                "apiStages": [{ "apiId": api, "stage": STAGE }],
            })),
            201,
        )
        .await,
        "id",
    );
    apigw(
        &router,
        "CreateUsagePlanKey",
        "POST",
        &format!("/usageplans/{plan}/keys"),
        Some(json!({ "keyId": key_id, "keyType": API_KEY_TYPE })),
        201,
    )
    .await;

    for row in ROWS {
        let case = row.case;
        let mut headers: Vec<(&str, &str)> = vec![("content-type", "application/json")];
        if row.keyed {
            headers.push(("x-api-key", key_value.as_str()));
        }
        let answered = invoke(&router, &api, row.verb, row.path, &headers, Bytes::new()).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?} ({} {}): expected HTTP 200, got {} with {:?}",
            row.verb,
            row.path,
            answered.status,
            answered.text()
        );
        let reported = answered.json();
        assert_eq!(
            reported.get("protocol").and_then(Value::as_str),
            Some(PROTOCOL),
            "case {case:?}: expected requestContext.protocol {PROTOCOL:?}, got {:?}",
            reported.get("protocol")
        );
        let identity = reported.get("identity").cloned().unwrap_or(Value::Null);
        let expected_key = row.keyed.then(|| key_value.clone());
        let expected_key_id = row.keyed.then(|| key_id.clone());
        assert_eq!(
            identity
                .get("apiKey")
                .and_then(Value::as_str)
                .map(str::to_string),
            expected_key,
            "case {case:?}: expected identity.apiKey {expected_key:?}, got {identity:?}"
        );
        assert_eq!(
            identity
                .get("apiKeyId")
                .and_then(Value::as_str)
                .map(str::to_string),
            expected_key_id,
            "case {case:?}: expected identity.apiKeyId {expected_key_id:?}, got {identity:?}"
        );
        // The address the call came from is reported for every request, which is what says the
        // identity map is the whole of what this api knows about the caller rather than one
        // member of it.
        assert!(
            identity.get("sourceIp").is_some(),
            "case {case:?}: expected identity.sourceIp, got {identity:?}"
        );
    }
}
