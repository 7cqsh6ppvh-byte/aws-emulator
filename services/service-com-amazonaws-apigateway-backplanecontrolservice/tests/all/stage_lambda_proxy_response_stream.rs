// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a deployed `AWS_PROXY` method whose function answers by WRITING its
//! response rather than by returning one.
//!
//! The rule under test: a handler may deliver its answer AS A STREAM, and such an answer
//! announces what the response is ahead of its first byte — the runtime's
//! `awslambda.HttpResponseStream.from(stream, metadata)` writes the metadata document
//! followed by the eight NUL bytes that end it. A deployed method whose integration is of
//! type `AWS_PROXY` relays that answer: the prelude's `statusCode`, `headers` and `cookies`
//! are the status and the headers the caller is served, every byte after the terminator is
//! the body, and what a stream carries is relayed rather than buffered — so it passes the
//! stage whatever the quota ONE PAYLOAD of a REST API is (10,485,760 bytes) and whatever the
//! quota one buffered Lambda response is (`InvokeMode`: "BUFFERED … The maximum payload size
//! is 6 MB" against "RESPONSE_STREAM … The maximum response payload size is 200 MB"). An
//! answer that announced a prelude describing no response at all earns the method the same
//! `502` with the fixed `{"message": "Internal server error"}` body that a returned document
//! which is no proxy response earns.
//!
//! The rows span what the rule generalises over: the FORM of the prelude (a status, a status
//! it names none of, headers, cookies, a prelude that describes no response), whether the
//! write announced a prelude at all, and the SIZE of the streamed body — under both published
//! quotas, past the buffered Lambda one and under the api's, and past both.
//!
//! Only a suite that mounts both services can pin this: the function and the run that writes
//! the stream are AWS Lambda's, and the api, the stage and the integration that relays it are
//! API Gateway's.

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
const FUNCTION: &str = "stream-handler";

/// The role a created function names. No IAM store is mounted here, so it is a value the
/// create carries rather than a record this suite relies on.
const ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// The runtime a response-streaming handler runs on, and the handler its package declares.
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

/// One mebibyte, the size of each chunk the sized rows write.
const MEBIBYTE: usize = 1024 * 1024;

/// The media type a streamed answer that announced none carries: what a stream delivers is
/// opaque, so nothing is claimed about what its bytes are.
const STREAMED_CONTENT_TYPE: &str = "application/octet-stream";

/// The handler every row runs. It writes from the event's own `path`, so ONE function serves
/// every row and each answer is that run's own bytes.
const HANDLER_SOURCE: &str = r#"
var SIZED = '/stream/sized-';

exports.handler = awslambda.streamifyResponse(async (event, responseStream, context) => {
    var path = event.path;
    if (path.indexOf(SIZED) === 0) {
        var chunks = Number(path.slice(SIZED.length));
        var shaped = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 200,
            headers: { 'content-type': 'text/plain' }
        });
        var chunk = 'x'.repeat(1024 * 1024);
        for (var written = 0; written < chunks; written += 1) {
            shaped.write(chunk);
        }
        return;
    }
    if (path === '/stream/shaped') {
        var described = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 201,
            headers: { 'content-type': 'text/plain', 'x-written-by': 'the handler' },
            cookies: ['first=1', 'second=2; Path=/']
        });
        described.write('first ');
        described.write('second');
        return;
    }
    if (path === '/stream/nostatus') {
        var announced = awslambda.HttpResponseStream.from(responseStream, {
            headers: { 'x-written-by': 'the handler' }
        });
        announced.write('no status announced');
        return;
    }
    if (path === '/stream/malformed') {
        var unusable = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 7
        });
        unusable.write('unusable');
        return;
    }
    if (path === '/stream/raw') {
        responseStream.write('bytes with nothing announced');
        return;
    }
    // Every other path: a handler that writes nothing at all.
});
"#;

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
        self.header_values(name).into_iter().next()
    }

    /// Every value the response carries under the header `name`, in order.
    fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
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

/// What the whole setup answers with: the api id of the deployed api, whose `/stream/{case}`
/// methods are in front of the streaming function.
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
            // The largest `MemorySize` a run of this emulator is given, because the sized
            // rows below write a body of several mebibytes.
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
        Some(json!({ "name": "lambda-proxy-response-stream" })),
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

    let parent = apigw(
        router,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": "stream" })),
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
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("/restapis/{api}/resources/{leaf}/methods/GET/integration"),
        Some(json!({
            "type": "AWS_PROXY",
            "httpMethod": "POST",
            "uri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/\
                 {function_arn}/invocations"
            ),
        })),
        201,
    )
    .await;

    // "Grants a principal permission to use a function" (`AddPermission`): the grant that
    // admits the invocation this api makes.
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        Some(json!({
            "StatementId": "apigateway-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": format!(
                "arn:aws:execute-api:{REGION}:{account}:{api}/*/*/stream/*",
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

/// RULE: the prelude a streamed answer announced itself with is the method response's status
/// and headers, and the bytes after its terminator are the body — one row per form a prelude
/// takes, plus the two forms of answer that describe no response at all.
#[tokio::test]
async fn a_streamed_answer_is_relayed_as_the_prelude_describes_it() {
    let router = emulator();
    let api = deployed(&router).await;

    /// One row: the path it calls at the deployed stage, and the response the stream the
    /// handler wrote must become.
    struct Row {
        case: &'static str,
        path: &'static str,
        status: u16,
        /// The body the caller must be served, verbatim.
        body: &'static str,
        /// The media type the response must carry.
        content_type: &'static str,
        /// The headers the response must carry, each with every value under that name.
        headers: &'static [(&'static str, &'static [&'static str])],
    }

    let rows: &[Row] = &[
        Row {
            case: "a prelude naming a status, headers and cookies",
            path: "/stream/shaped",
            status: 201,
            body: "first second",
            content_type: "text/plain",
            headers: &[
                ("x-written-by", &["the handler"]),
                ("set-cookie", &["first=1", "second=2; Path=/"]),
            ],
        },
        Row {
            case: "a prelude naming no status, so the response is the inferred one",
            path: "/stream/nostatus",
            status: 200,
            body: "no status announced",
            content_type: STREAMED_CONTENT_TYPE,
            headers: &[("x-written-by", &["the handler"])],
        },
        Row {
            case: "a prelude that describes no response",
            path: "/stream/malformed",
            status: BAD_GATEWAY.0,
            body: BAD_GATEWAY.1,
            content_type: "application/json",
            headers: &[],
        },
        Row {
            case: "a write that announced no prelude at all",
            path: "/stream/raw",
            status: BAD_GATEWAY.0,
            body: BAD_GATEWAY.1,
            content_type: "application/json",
            headers: &[],
        },
        Row {
            case: "a handler that wrote nothing at all",
            path: "/stream/silent",
            status: BAD_GATEWAY.0,
            body: BAD_GATEWAY.1,
            content_type: "application/json",
            headers: &[],
        },
    ];

    for row in rows {
        let answered = invoke(&router, &api, row.path).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {}, got {} with {:?}",
            row.case,
            row.status,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.text(),
            row.body,
            "case {:?}: expected the body {:?}, got {:?}",
            row.case,
            row.body,
            answered.text()
        );
        assert_eq!(
            answered.header("content-type"),
            Some(row.content_type),
            "case {:?}: expected the content type {:?}, got {:?}",
            row.case,
            row.content_type,
            answered.header("content-type")
        );
        for (name, expected) in row.headers {
            let actual = answered.header_values(name);
            assert_eq!(
                actual, *expected,
                "case {:?}: expected the header {name} as {expected:?}, got {actual:?}",
                row.case
            );
        }
    }
}

/// RULE: what a streamed answer carries is RELAYED rather than buffered, so it reaches the
/// caller whole at every size — under both published quotas, past the buffered Lambda one and
/// under the api's payload quota, and past both.
#[tokio::test]
async fn a_streamed_body_reaches_the_caller_whole_past_the_buffered_quotas() {
    let router = emulator();
    let api = deployed(&router).await;

    // (case, how many mebibytes the handler writes)
    let rows: &[(&str, usize)] = &[
        ("under both published quotas", 1),
        (
            "past the 6 MB quota one buffered Lambda response carries, under the api's",
            7,
        ),
        (
            "past the 10,485,760-byte payload quota of a REST API as well",
            11,
        ),
    ];

    for (case, mebibytes) in rows {
        let answered = invoke(&router, &api, &format!("/stream/sized-{mebibytes}")).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200 for a {mebibytes} MiB streamed body, got {} with \
             {:?}",
            answered.status,
            answered.text().chars().take(200).collect::<String>()
        );
        assert_eq!(
            answered.header("content-type"),
            Some("text/plain"),
            "case {case:?}: expected the prelude's content type, got {:?}",
            answered.header("content-type")
        );
        assert_eq!(
            answered.body.len(),
            mebibytes * MEBIBYTE,
            "case {case:?}: expected {} bytes of body, got {}",
            mebibytes * MEBIBYTE,
            answered.body.len()
        );
        assert!(
            answered.body.iter().all(|byte| *byte == b'x'),
            "case {case:?}: expected the bytes the handler wrote, got other bytes"
        );
    }
}
