// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH Lambda invocation RESOURCE an `AWS_PROXY` integration's `uri`
//! may name.
//!
//! The rule under test: an `AWS_PROXY` integration's `uri` names the Lambda data-plane path of
//! the function-invoking action, and Lambda publishes that action at TWO resources over the
//! same `FunctionName` — `/{version}/functions/{function}/invocations`, which asks for the
//! answer buffered, and `/{version}/functions/{function}/response-streaming-invocations`,
//! which asks for it delivered as a stream. A `uri` naming either resource therefore names the
//! function the method invokes, and the answer that run produced becomes the method response
//! the same way for both: a returned proxy document is that response, an answer the handler
//! WROTE is relayed as the announcement ahead of its first byte describes it (so it passes the
//! stage at sizes one buffered payload could not carry), and an answer that describes no
//! response at all earns the `502` with the fixed `{"message": "Internal server error"}` body.
//!
//! The rows span what the rule generalises over: the invocation RESOURCE the `uri` names, and —
//! for each of them — the FORM of the function's answer (an announced prelude, a streamed body
//! past the quota one buffered payload carries, an announcement that describes no response, and
//! a returned document) and the SIZE of what it carries.
//!
//! Only a suite that mounts both services can pin this: the function and the run are AWS
//! Lambda's, and the api, the stage and the integration whose `uri` names the resource are API
//! Gateway's.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for and every ARN names.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
const STAGE: &str = "test";

/// The function every method of the api is integrated with.
const FUNCTION: &str = "invocation-resource-handler";

/// The role a created function names. No IAM store is mounted here, so it is a value the
/// create carries rather than a record this suite relies on.
const ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// The runtime a handler that may answer either way runs on, and the handler its package
/// declares.
const RUNTIME: &str = "nodejs20.x";
const HANDLER: &str = "index.handler";

/// How long this suite waits for the clock-owed transition of a created function, and how
/// often it looks. The span is the other service's own, so nothing here sleeps it out.
const WAIT: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(100);

/// The status and body API Gateway answers when the integration's backend answered something
/// it cannot turn into a response, serialized as API Gateway serializes a body it renders
/// ITSELF (a space after the member separator).
const BAD_GATEWAY: (u16, &str) = (502, r#"{"message": "Internal server error"}"#);

/// One mebibyte, the size of each chunk the sized row writes.
const MEBIBYTE: usize = 1024 * 1024;

/// How many of them that row writes: past the 10,485,760-byte payload quota of a REST API, so
/// a body this size reaches the caller only because the announced stream is relayed.
const LARGE_CHUNKS: usize = 11;

/// The two resources Lambda publishes the function-invoking action at, as an integration `uri`
/// names them — the api version of each paired with its own last segment (source:
/// `smithy_query(query="operation", operation="Invoke,InvokeWithResponseStream")` of the
/// Lambda model, whose `http` bindings are
/// `POST /2015-03-31/functions/{FunctionName}/invocations` and
/// `POST /2021-11-15/functions/{FunctionName}/response-streaming-invocations`).
const BUFFERED_RESOURCE: (&str, &str) = ("2015-03-31", "invocations");
const STREAMING_RESOURCE: (&str, &str) = ("2021-11-15", "response-streaming-invocations");

/// The handler every row runs. It answers from the event's own `path`, so ONE function serves
/// every row and each answer is that run's own bytes.
const HANDLER_SOURCE: &str = r#"
exports.handler = awslambda.streamifyResponse(async (event, responseStream, context) => {
    var path = event.path;
    var case_ = path.slice(path.lastIndexOf('/') + 1);
    if (case_.indexOf('sized-') === 0) {
        var chunks = Number(case_.slice('sized-'.length));
        var sized = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 200,
            headers: { 'content-type': 'text/plain' }
        });
        var chunk = 'x'.repeat(1024 * 1024);
        for (var written = 0; written < chunks; written += 1) {
            sized.write(chunk);
        }
        return;
    }
    if (case_ === 'shaped') {
        var described = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 201,
            headers: { 'content-type': 'text/plain', 'x-written-by': 'the handler' }
        });
        described.write('first ');
        described.write('second');
        return;
    }
    if (case_ === 'malformed') {
        var unusable = awslambda.HttpResponseStream.from(responseStream, { statusCode: 7 });
        unusable.write('unusable');
        return;
    }
    // Every other case: the answer is a RETURNED proxy response document, written to the
    // stream as the one document it is, which is what a handler that returns one answers.
    responseStream.write(JSON.stringify({
        statusCode: 202,
        headers: { 'content-type': 'application/json', 'x-returned-by': 'the handler' },
        body: '{"returned":true}'
    }));
});
"#;

/// The header the prelude and the returned document declare beside the content type.
const WRITTEN_BY: (&str, &str) = ("x-written-by", "the handler");
const RETURNED_BY: (&str, &str) = ("x-returned-by", "the handler");

/// The two services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts
/// them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: the control-plane calls carry a credential
    // scope so the router can name the target service, and the invokes carry no credential at
    // all, as a client of a published invoke URL sends none.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(engine),
    );
    router
}

/// One response as it left the emulator.
struct Answered {
    status: u16,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl Answered {
    /// The body as text, for the rows whose answer is a document.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body parsed as JSON, or `Null` for one that is not.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The FIRST value the response carries under the header `name`.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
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
        headers: parts
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    name.to_string(),
                    String::from_utf8_lossy(value.as_bytes()).to_string(),
                )
            })
            .collect(),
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
        answered.status,
        expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// One AWS Lambda call over its `restJson1` wire, answering its status and parsed body.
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

/// One request to the deployed stage, carrying no credential at all, as a client of a public
/// method sends none.
async fn invoke(router: &MultiServiceRouter, api: &str, path: &str) -> Answered {
    dispatch(
        router,
        "GET",
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{STAGE}{path}"),
        &[],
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
            .start_file("index.js", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// The member `name` of a JSON object, as text.
fn member(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup {case:?}: no {name:?} in {body}"))
        .to_string()
}

/// Poll `GetFunctionConfiguration` until Lambda first reports the function `Active`.
///
/// The span a created function spends `Pending` is that service's own, so nothing here sleeps
/// a fixed span on its behalf: the condition is looked at again until it holds.
async fn wait_until_active(router: &MultiServiceRouter) {
    let looks = WAIT.as_millis() / LOOK.as_millis().max(1);
    let mut last = Value::Null;
    for _ in 0..looks {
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
        last = configuration;
        tokio::time::sleep(LOOK).await;
    }
    panic!("setup CreateFunction: the function never became Active, last read {last}");
}

/// The `uri` of an `AWS_PROXY` integration to `function_arn` at `resource` — the api version
/// and the last segment of one of Lambda's two invocation resources.
fn integration_uri(function_arn: &str, resource: (&str, &str)) -> String {
    let (version, invocation) = resource;
    format!(
        "arn:aws:apigateway:{REGION}:lambda:path/{version}/functions/{function_arn}/{invocation}"
    )
}

/// What the whole setup answers with: the api id of the deployed api, which has one
/// `/{resource}/{case}` method per invocation resource, both in front of the same function.
async fn deployed(router: &MultiServiceRouter) -> String {
    let (status, function) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            // The largest `MemorySize` a run of this emulator is given, because the sized row
            // below writes a body of several mebibytes.
            "MemorySize": 512,
            "Timeout": 30,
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
    let function_arn = member("CreateFunction", &function, "FunctionArn");

    let api = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "lambda-proxy-invocation-resource" })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &api, "id");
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
        .map(|item| member("GetResources", item, "id"))
        .expect("the api's root resource");

    for resource in [BUFFERED_RESOURCE, STREAMING_RESOURCE] {
        let parent = apigw(
            router,
            "CreateResource",
            "POST",
            &format!("/restapis/{api}/resources/{root}"),
            Some(json!({ "pathPart": resource.1 })),
            201,
        )
        .await;
        let parent = member("CreateResource", &parent, "id");
        let leaf = apigw(
            router,
            "CreateResource",
            "POST",
            &format!("/restapis/{api}/resources/{parent}"),
            Some(json!({ "pathPart": "{case}" })),
            201,
        )
        .await;
        let leaf = member("CreateResource", &leaf, "id");
        apigw(
            router,
            "PutMethod",
            "PUT",
            &format!("/restapis/{api}/resources/{leaf}/methods/GET"),
            Some(json!({ "authorizationType": "NONE" })),
            201,
        )
        .await;
        let uri = integration_uri(&function_arn, resource);
        apigw(
            router,
            "PutIntegration",
            "PUT",
            &format!("/restapis/{api}/resources/{leaf}/methods/GET/integration"),
            Some(json!({ "type": "AWS_PROXY", "httpMethod": "POST", "uri": uri })),
            201,
        )
        .await;
        // The record the stage serves this method through is the one the create stored: read
        // back, so what the rows below exercise is a `uri` the api holds rather than one this
        // suite only sent.
        let stored = apigw(
            router,
            "GetIntegration",
            "GET",
            &format!("/restapis/{api}/resources/{leaf}/methods/GET/integration"),
            None,
            200,
        )
        .await;
        assert_eq!(
            member("GetIntegration", &stored, "uri"),
            uri,
            "setup GetIntegration: expected the stored uri {uri:?}, got {stored}"
        );
    }

    // "Grants a principal permission to use a function" (`AddPermission`): the grant that
    // admits the invocation this api makes, whichever resource its `uri` names.
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        Some(json!({
            "StatementId": "apigateway-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": format!(
                "arn:aws:execute-api:{REGION}:{account}:{api}/*/*/*",
                account = engine::emulator_account_id(),
            ),
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission: expected HTTP 201, got {status} with {granted}"
    );

    let deployment = apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "description": "the snapshot the stage serves" })),
        201,
    )
    .await;
    let deployment = member("CreateDeployment", &deployment, "id");
    apigw(
        router,
        "CreateStage",
        "POST",
        &format!("/restapis/{api}/stages"),
        Some(json!({ "stageName": STAGE, "deploymentId": deployment })),
        201,
    )
    .await;

    wait_until_active(router).await;
    api
}

/// What a row's body must be.
enum Expected {
    /// Exactly this text.
    Text(&'static str),
    /// Exactly this many bytes, every one of them the byte the handler wrote.
    Bytes(usize),
}

/// One row: the case within the method, and the response the function's answer must become.
struct Row {
    case: &'static str,
    /// The one path segment the api's `{case}` resource binds.
    path: &'static str,
    status: u16,
    body: Expected,
    content_type: &'static str,
    /// The header the answer declared beside the content type, where it declared one.
    header: Option<(&'static str, &'static str)>,
}

const ROWS: &[Row] = &[
    Row {
        case: "an announced prelude naming a status, a content type and a header",
        path: "shaped",
        status: 201,
        body: Expected::Text("first second"),
        content_type: "text/plain",
        header: Some(WRITTEN_BY),
    },
    Row {
        case: "an announced body past the payload quota of a REST API",
        path: "sized-11",
        status: 200,
        body: Expected::Bytes(LARGE_CHUNKS * MEBIBYTE),
        content_type: "text/plain",
        header: None,
    },
    Row {
        case: "an announcement that describes no response",
        path: "malformed",
        status: BAD_GATEWAY.0,
        body: Expected::Text(BAD_GATEWAY.1),
        content_type: "application/json",
        header: None,
    },
    Row {
        case: "a returned proxy response document",
        path: "returned",
        status: 202,
        body: Expected::Text(r#"{"returned":true}"#),
        content_type: "application/json",
        header: Some(RETURNED_BY),
    },
];

/// RULE: a `uri` naming EITHER resource Lambda publishes the function-invoking action at names
/// the function the method invokes, and the answer that run produced becomes the method
/// response the same way for both.
#[tokio::test]
async fn either_lambda_invocation_resource_names_the_function_the_method_invokes() {
    let router = emulator();
    let api = deployed(&router).await;

    for resource in [BUFFERED_RESOURCE, STREAMING_RESOURCE] {
        for row in ROWS {
            let case = format!("the {} resource, {}", resource.1, row.case);
            let answered = invoke(&router, &api, &format!("/{}/{}", resource.1, row.path)).await;
            assert_eq!(
                answered.status,
                row.status,
                "case {case:?}: expected HTTP {}, got {} with {:?}",
                row.status,
                answered.status,
                answered.text().chars().take(200).collect::<String>()
            );
            assert_eq!(
                answered.header("content-type"),
                Some(row.content_type),
                "case {case:?}: expected the content type {:?}, got {:?}",
                row.content_type,
                answered.header("content-type")
            );
            match row.body {
                Expected::Text(expected) => assert_eq!(
                    answered.text(),
                    expected,
                    "case {case:?}: expected the body {expected:?}, got {:?}",
                    answered.text()
                ),
                Expected::Bytes(expected) => {
                    assert_eq!(
                        answered.body.len(),
                        expected,
                        "case {case:?}: expected {expected} bytes of body, got {}",
                        answered.body.len()
                    );
                    assert!(
                        answered.body.iter().all(|byte| *byte == b'x'),
                        "case {case:?}: expected the bytes the handler wrote, got other bytes"
                    );
                }
            }
            let declared = row.header.map(|(_, value)| value);
            let carried = row.header.and_then(|(name, _)| answered.header(name));
            assert_eq!(
                carried, declared,
                "case {case:?}: expected the answer's own header to carry {declared:?}, got \
                 {carried:?}"
            );
        }
    }
}
