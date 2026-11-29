// SPDX-License-Identifier: CC0-1.0

//! A deployed REST stage whose `AWS_PROXY` function answers by WRITING its response, as a
//! CLIENT OF THE RUNNING EMULATOR reaches it: over a real TLS connection to the started
//! binary, with no credential at all, which is the position every client of a published
//! invoke address is in.
//!
//! RULE: **a Lambda handler may deliver its answer AS A STREAM, announcing what the response
//! is ahead of its first byte — the runtime's `awslambda.HttpResponseStream.from(stream,
//! metadata)` writes the metadata document followed by the eight NUL bytes that end it — and
//! an `AWS_PROXY` integration RELAYS that answer: the prelude's `statusCode` and `headers`
//! are the status and the headers the caller is served, every byte after the terminator is the
//! body, and what the stream carries is relayed rather than buffered, so it passes the stage
//! whatever the quota ONE buffered payload is. An answer whose prelude describes no response,
//! and one that announced no prelude at all, each earn the `502` with the fixed
//! `{"message": "Internal server error"}` body API Gateway answers an unusable backend answer
//! with.**
//!
//! Why a suite that starts the binary: the in-process suite over this plane
//! (`service-com-amazonaws-apigateway-backplanecontrolservice`'s
//! `stage_lambda_proxy_response_stream`) pins the relay with two services mounted on one
//! engine. What only the started process shows is that the whole estate serves such an
//! answer end to end — the api, the function and the run that writes the stream, over the one
//! front door, with request-signature verification on and a body of several mebibytes crossing
//! a real socket.
//!
//! The rows differ along what the rule generalises over: the FORM of the prelude (a status and
//! a content type, a prelude naming no status), whether a prelude was announced at all, a
//! prelude that describes no response, and the SIZE of the streamed body — one under every
//! buffered quota and one past them all.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::opt_element;

/// The account this emulator serves, which the grant's `SourceArn` carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The stack this suite deploys, and the status it waits for.
const STACK: &str = "started-streamed-proxy";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The function the template declares, named so the suite addresses it without reading the
/// stack's resources back.
const FUNCTION: &str = "started-streamed-proxy-handler";

/// The stage the api is deployed to, and the verb every row sends.
const STAGE: &str = "test";
const VERB: &str = "GET";

/// How long one invocation is given, as its own `Timeout`, and the memory it is configured
/// for — the largest a run of this emulator is given, because one row writes several
/// mebibytes.
const FUNCTION_TIMEOUT: u64 = 120;
const FUNCTION_MEMORY: u64 = 512;

/// How long to wait for work the emulator owes — a stack settling, a function reaching
/// `Active` — and how long between two looks. Generous on purpose, so a loaded host never
/// decides the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// One mebibyte, the size of each chunk the sized row writes.
const MEBIBYTE: usize = 1024 * 1024;

/// How many of them that row writes: past the 10,485,760-byte payload quota of a REST API and
/// past the 6 MB quota one buffered Lambda response carries, so a body this size reaches the
/// caller only because the stream is relayed.
const LARGE_CHUNKS: usize = 11;

/// The body and the fixed sentence API Gateway answers an unusable backend answer with,
/// serialized as API Gateway serializes a body it renders itself (a space after the member
/// separator).
const BAD_GATEWAY_BODY: &str = r#"{"message": "Internal server error"}"#;

/// The media type a streamed answer that announced none carries: what a stream delivers is
/// opaque, so nothing is claimed about what its bytes are.
const STREAMED_CONTENT_TYPE: &str = "application/octet-stream";

/// The handler every row runs: it writes from the event's own `path`, so ONE function serves
/// every row and each answer is that run's own bytes.
const HANDLER_SOURCE: &str = r#"
exports.handler = awslambda.streamifyResponse(async (event, responseStream, context) => {
    var path = event.path;
    if (path === '/shaped') {
        var described = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 201,
            headers: { 'content-type': 'text/plain', 'x-written-by': 'the handler' }
        });
        described.write('first ');
        described.write('second');
        return;
    }
    if (path === '/nostatus') {
        var announced = awslambda.HttpResponseStream.from(responseStream, {
            headers: { 'x-written-by': 'the handler' }
        });
        announced.write('no status announced');
        return;
    }
    if (path === '/malformed') {
        var unusable = awslambda.HttpResponseStream.from(responseStream, { statusCode: 7 });
        unusable.write('unusable');
        return;
    }
    if (path === '/raw') {
        responseStream.write('bytes with nothing announced');
        return;
    }
    var shaped = awslambda.HttpResponseStream.from(responseStream, {
        statusCode: 200,
        headers: { 'content-type': 'text/plain' }
    });
    var chunk = 'x'.repeat(1024 * 1024);
    for (var written = 0; written < Number(event.queryStringParameters.chunks); written += 1) {
        shaped.write(chunk);
    }
});
"#;

/// The template the suite deploys: the streaming handler, archived into a deployment package
/// by CloudFormation.
fn template() -> String {
    json!({
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": {
            "Streamer": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": "nodejs20.x",
                    "Handler": "index.handler",
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY,
                    "InlineCode": HANDLER_SOURCE,
                },
            },
        },
    })
    .to_string()
}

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

/// A required string member of a response body.
fn as_str(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {member:?}, got {body}"))
}

/// Create the stack and wait until it reports `CREATE_COMPLETE`.
fn deploy(emulator: &Started) {
    let body = template();
    let (status, text) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &body),
            // A template declaring a macro is acknowledged with CAPABILITY_AUTO_EXPAND, and
            // the role the transform synthesizes for the function with CAPABILITY_IAM.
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
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", STACK)]);
        assert_eq!(
            status, 200,
            "setup: DescribeStacks must answer 200, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if reported == CREATE_COMPLETE
            || reported.ends_with("_FAILED")
            || reported.contains("ROLLBACK")
        {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    assert_eq!(
        reported, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {reported:?} with {described}; the \
         log:\n{}",
        emulator.log()
    );
}

/// The ARN Lambda reports for the function, once it reports it `Active`.
fn active_function_arn(emulator: &Started) -> String {
    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let (status, text) = emulator.call(
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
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
        "setup: Lambda must report the function Active, got {configuration}"
    );
    as_str("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// One row: the path within the stage the client asks for, and what the stream the handler
/// wrote must become.
struct Row {
    case: &'static str,
    /// The single path segment the api's `{case}` resource binds, and the query the handler
    /// reads its chunk count from.
    path: &'static str,
    status: u16,
    /// The body the caller must be served: its exact text, or its exact SIZE for the row whose
    /// body is mebibytes of one byte.
    body: Expected,
    content_type: &'static str,
    /// The header the prelude declared beside the content type, where it declared one.
    written_by: bool,
}

/// What a row's body must be.
enum Expected {
    /// Exactly this text.
    Text(&'static str),
    /// Exactly this many bytes, every one of them the byte the handler wrote.
    Bytes(usize),
}

/// The header the preludes above declare beside the content type.
const WRITTEN_BY_HEADER: &str = "x-written-by";
const WRITTEN_BY_VALUE: &str = "the handler";

const ROWS: &[Row] = &[
    Row {
        case: "a prelude naming a status and a content type",
        path: "shaped?chunks=0",
        status: 201,
        body: Expected::Text("first second"),
        content_type: "text/plain",
        written_by: true,
    },
    Row {
        case: "a prelude naming no status, so the response is the inferred one",
        path: "nostatus?chunks=0",
        status: 200,
        body: Expected::Text("no status announced"),
        content_type: STREAMED_CONTENT_TYPE,
        written_by: true,
    },
    Row {
        case: "a streamed body past every buffered quota",
        path: "sized?chunks=11",
        status: 200,
        body: Expected::Bytes(LARGE_CHUNKS * MEBIBYTE),
        content_type: "text/plain",
        written_by: false,
    },
    Row {
        case: "a streamed body under every buffered quota",
        path: "sized?chunks=1",
        status: 200,
        body: Expected::Bytes(MEBIBYTE),
        content_type: "text/plain",
        written_by: false,
    },
    Row {
        case: "a prelude that describes no response",
        path: "malformed?chunks=0",
        status: 502,
        body: Expected::Text(BAD_GATEWAY_BODY),
        content_type: "application/json",
        written_by: false,
    },
    Row {
        case: "a write that announced no prelude at all",
        path: "raw?chunks=0",
        status: 502,
        body: Expected::Text(BAD_GATEWAY_BODY),
        content_type: "application/json",
        written_by: false,
    },
];

/// RULE: the running emulator relays a streamed answer of an `AWS_PROXY` integration as the
/// prelude describes it, at every size, and refuses an answer that describes no response.
#[test]
fn a_started_emulator_relays_a_streamed_proxy_answer_to_an_unsigned_client() {
    let emulator = Started::start();
    deploy(&emulator);
    let function_arn = active_function_arn(&emulator);

    let api_record = apigw(
        &emulator,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "started-streamed-proxy-api" })),
        201,
    );
    let api = as_str("CreateRestApi", &api_record, "id");
    let root = as_str("CreateRestApi", &api_record, "rootResourceId");
    let resource = apigw(
        &emulator,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": "{case}" })),
        201,
    );
    let resource_id = as_str("CreateResource", &resource, "id");
    let method = format!("/restapis/{api}/resources/{resource_id}/methods/{VERB}");
    apigw(
        &emulator,
        "PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE" })),
        201,
    );
    apigw(
        &emulator,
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
    // "Grants a principal permission to use a function" (`AddPermission`): the grant that
    // admits the invocation this api makes, narrowed to the methods of this api.
    let (status, text) = emulator.call(
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        &[("content-type", "application/json")],
        json!({
            "StatementId": "apigw-streamed-proxy",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": format!("arn:aws:execute-api:{REGION}:{ACCOUNT}:{api}/*/{VERB}/*"),
        })
        .to_string()
        .into_bytes(),
    );
    assert_eq!(
        status, 201,
        "setup: AddPermission must answer 201, got {status} with {text}"
    );
    apigw(
        &emulator,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    );

    for row in ROWS {
        let case = row.case;
        let answered = emulator
            .client()
            .get(format!(
                "https://{}/_aws/execute-api/{api}/{STAGE}/{}",
                emulator.authority(),
                row.path
            ))
            .send()
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the started emulator must answer the invoke: {error}")
            });
        let status = answered.status().as_u16();
        let content_type = answered
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let written_by = answered
            .headers()
            .get(WRITTEN_BY_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let body = answered.bytes().unwrap_or_default();
        assert_eq!(
            status,
            row.status,
            "case {case:?}: expected HTTP {}, got {status} with {:?}; the log:\n{}",
            row.status,
            String::from_utf8_lossy(&body[..body.len().min(200)]),
            emulator.log()
        );
        assert_eq!(
            content_type, row.content_type,
            "case {case:?}: expected the content type {:?}, got {content_type:?}",
            row.content_type
        );
        match row.body {
            Expected::Text(expected) => assert_eq!(
                String::from_utf8_lossy(&body),
                expected,
                "case {case:?}: expected the body {expected:?}, got {:?}",
                String::from_utf8_lossy(&body)
            ),
            Expected::Bytes(expected) => {
                assert_eq!(
                    body.len(),
                    expected,
                    "case {case:?}: expected {expected} bytes of body, got {}",
                    body.len()
                );
                assert!(
                    body.iter().all(|byte| *byte == b'x'),
                    "case {case:?}: expected the bytes the handler wrote, got other bytes"
                );
            }
        }
        let expected_written_by = if row.written_by { WRITTEN_BY_VALUE } else { "" };
        assert_eq!(
            written_by, expected_written_by,
            "case {case:?}: expected {WRITTEN_BY_HEADER:?} to carry {expected_written_by:?}, got \
             {written_by:?}"
        );
    }
}
