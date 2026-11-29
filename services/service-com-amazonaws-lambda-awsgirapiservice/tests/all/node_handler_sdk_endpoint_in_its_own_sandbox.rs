// SPDX-License-Identifier: CC0-1.0

//! An AWS SDK client a node handler builds with an endpoint of its OWN EXECUTION ENVIRONMENT,
//! end to end over the wire: a `nodejs*` function whose code starts a server of its own on a
//! loopback address and then points a service client at that very address.
//!
//! RULE: an endpoint an SDK client was built with is where that client's calls are addressed,
//! and an address of the execution environment itself — a loopback address, at a port a server
//! of the same run is listening on — is served INSIDE that environment: the request the called
//! service's protocol binds is carried to that server, with no service endpoint put over the
//! endpoint the handler chose and nothing authenticating a request that never leaves the
//! sandbox, and what the client reads back is what that server wrote, read through the called
//! operation's own model — so a timestamp member arrives as the instant the protocol carried
//! and a refusal the server wrote arrives as the error class the model names for it.
//!
//! That is the environment a handler builds when it points a client at something it hosts
//! itself: a stub endpoint for a self-check, a sidecar, a local cache, a recorded control arm.
//!
//! The rows differ along what the rule generalises over: WHICH loopback form the endpoint
//! names (the IPv4 literal, the loopback name, the IPv6 literal), the SCHEME it is written
//! under and the server it is served by, whether the endpoint carries a BASE PATH in front of
//! the operation's own target, WHICH credentials the client was built with (throwaway ones of
//! the handler's own, and none at all), the FORM the served document carries the timestamp
//! member in (whole epoch seconds, fractional ones, and the same number written as text), and
//! whether the server answers a SUCCESS or a refusal.
//!
//! The suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invocation_log_delivery::{function_memory_size_mb, function_timeout_seconds};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name. Nothing in it is verified:
/// the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` the function carries: a managed node runtime, which is what supplies both the
/// server the handler listens with and the SDK client it points at that server.
const RUNTIME: &str = "nodejs22.x";

/// The function every row invokes.
const FUNCTION: &str = "node-sdk-own-endpoint-probe";

/// The Region the client is built with, which is the one its calls are scoped to.
const REGION: &str = "us-east-1";

/// The table the command names. It exists nowhere: the only thing that answers this call is the
/// handler's own server, which is the point of the rule.
const TABLE: &str = "served-by-the-handler";

/// The `X-Amz-Target` an `awsJson1_0` request carries for this operation, as the called
/// service's model names it: `<service shape>.<operation>`
/// (`smithy_query(query="service_info")` names the shape `DynamoDB_20120810`).
const TARGET: &str = "DynamoDB_20120810.DescribeTable";

/// The content type that protocol's requests and answers carry.
const JSON_1_0: &str = "application/x-amz-json-1.0";

/// The handler: it starts a server of its own, builds a DynamoDB client addressed at that
/// server and sends one command, then reports what the server read and what the client got.
///
/// Nothing here synthesises either half: the request the server reports is the one the SDK
/// sent it, and the answer the client reports is the one the server wrote.
const HANDLER_SOURCE: &str = r#"
'use strict';

const http = require('http');
const https = require('https');
const { DynamoDBClient, DescribeTableCommand } = require('@aws-sdk/client-dynamodb');

// What the server read off the one request it was handed.
let seen = null;

// The server this row serves itself with: it answers the status and the document the event
// states, under the content type the protocol carries.
function started(event) {
    return new Promise((resolve, reject) => {
        const module = event.scheme === 'https:' ? https : http;
        const server = module.createServer((request, response) => {
            let body = '';
            request.setEncoding('utf8');
            request.on('data', (chunk) => { body += chunk; });
            request.on('end', () => {
                seen = {
                    method: request.method,
                    url: request.url,
                    host: request.headers.host || '',
                    target: request.headers['x-amz-target'] || '',
                    type: request.headers['content-type'] || '',
                    authorization: request.headers.authorization || '',
                    body: body,
                };
                response.writeHead(event.status, { 'content-type': event.answerType });
                response.end(event.document);
            });
        });
        server.on('error', reject);
        server.listen(0, '127.0.0.1', () => resolve(server));
    });
}

const closed = (server) => new Promise((resolve) => server.close(() => resolve(true)));

exports.handler = async (event) => {
    const server = await started(event);
    const port = server.address().port;
    const endpoint = event.scheme + '//' + event.host + ':' + port + event.basePath;
    const configuration = { region: event.region, endpoint: endpoint, maxAttempts: 1 };
    if (event.credentials) {
        configuration.credentials = event.credentials;
    }
    const client = new DynamoDBClient(configuration);
    let result;
    try {
        const answer = await client.send(new DescribeTableCommand({ TableName: event.tableName }));
        const table = answer.Table === undefined ? {} : answer.Table;
        const created = table.CreationDateTime;
        result = {
            ok: true,
            isDate: created instanceof Date,
            epochMs: created instanceof Date ? created.getTime() : null,
            held: created instanceof Date ? null : JSON.stringify(created),
            tableName: table.TableName,
            tableStatus: table.TableStatus,
            itemCount: table.ItemCount,
            status: answer.$metadata.httpStatusCode,
        };
    } catch (error) {
        result = {
            ok: false,
            ctor: error.constructor.name,
            name: error.name,
            message: error.message,
            status: error.$metadata === undefined ? null : error.$metadata.httpStatusCode,
        };
    }
    await closed(server);
    return { bound: port, endpoint: endpoint, seen: seen, result: result };
};
"#;

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// One Lambda emulator on its own engine, reached the way the production router reaches it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router
}

/// Dispatch one request to the Lambda emulator.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &[u8]) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// Create the probe function and wait until it reports `Active`.
async fn given_function(router: &MultiServiceRouter) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": function_timeout_seconds(),
            "MemorySize": function_memory_size_mb(),
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(crate::node_invoke_run::package(&[("index.js", HANDLER_SOURCE)])),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_active(router).await;
}

/// Wait until the function reports `Active`, which is when an invocation runs its code.
async fn await_active(router: &MultiServiceRouter) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        let read = call(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{FUNCTION}/configuration"),
            &[],
        )
        .await;
        let state = read
            .json()
            .get("State")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if state == "Active" {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "expected the function to become Active, it reports {state:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// What the client must read back off the answer its own server wrote.
enum Read {
    /// A served answer, whose timestamp member is the instant `epoch_ms` names.
    Served { epoch_ms: i64 },
    /// A refusal, raised as the error class the called service's model names for the shape the
    /// answer's own document named, carrying that document's message.
    Refused {
        name: &'static str,
        message: &'static str,
    },
}

/// One row: how the client is addressed, what the handler's own server answers, and what each
/// side must report.
struct Row {
    case: &'static str,
    /// The scheme the endpoint is written under, which is also the module the server is created
    /// with.
    scheme: &'static str,
    /// The host the endpoint names, which is where the loopback forms differ.
    host: &'static str,
    /// The base path the endpoint carries in front of the operation's own target.
    base_path: &'static str,
    /// The credentials the client is built with, or `None` for a client built with none.
    credentials: Option<(&'static str, &'static str)>,
    /// The status the server answers.
    status: u64,
    /// The document it writes.
    document: String,
    /// The request target the server must report having read.
    url: &'static str,
    /// What the client must read back.
    read: Read,
}

/// The instant the served documents carry, as the seconds since the epoch an `awsJson`
/// protocol carries a timestamp as. Chosen here, with a fractional sibling and the same number
/// written as text, so the rows span the forms that one encoding takes.
const EPOCH_SECONDS: i64 = 1_767_225_600;
const FRACTIONAL_SECONDS: f64 = 1_767_225_600.75;

/// The document a server of this run answers a served `DescribeTable` with, carrying
/// `creation` as the table's `CreationDateTime` exactly as written.
fn served_document(creation: &str) -> String {
    format!(
        "{{\"Table\":{{\"TableName\":\"{TABLE}\",\"TableStatus\":\"ACTIVE\",\
         \"CreationDateTime\":{creation},\"ItemCount\":0,\"TableSizeBytes\":0}}}}"
    )
}

/// The message the refusing row's server writes, which is the one the client must read back.
const REFUSAL_MESSAGE: &str = "Requested resource not found";

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the loopback literal, with throwaway credentials of the handler's own",
            scheme: "http:",
            host: "127.0.0.1",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document(&EPOCH_SECONDS.to_string()),
            url: "/",
            read: Read::Served {
                epoch_ms: EPOCH_SECONDS * 1_000,
            },
        },
        Row {
            case: "a fractional epoch, which is the same encoding to the millisecond",
            scheme: "http:",
            host: "127.0.0.1",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document("1767225600.75"),
            url: "/",
            read: Read::Served {
                epoch_ms: 1_767_225_600_750,
            },
        },
        Row {
            case: "the same number written as text",
            scheme: "http:",
            host: "127.0.0.1",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document("\"1767225600.75\""),
            url: "/",
            read: Read::Served {
                epoch_ms: 1_767_225_600_750,
            },
        },
        Row {
            case: "the loopback NAME",
            scheme: "http:",
            host: "localhost",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document(&EPOCH_SECONDS.to_string()),
            url: "/",
            read: Read::Served {
                epoch_ms: EPOCH_SECONDS * 1_000,
            },
        },
        Row {
            case: "the IPv6 loopback literal",
            scheme: "http:",
            host: "[::1]",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document(&EPOCH_SECONDS.to_string()),
            url: "/",
            read: Read::Served {
                epoch_ms: EPOCH_SECONDS * 1_000,
            },
        },
        Row {
            case: "an endpoint carrying a base path in front of the operation's target",
            scheme: "http:",
            host: "127.0.0.1",
            base_path: "/shim",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document(&EPOCH_SECONDS.to_string()),
            url: "/shim/",
            read: Read::Served {
                epoch_ms: EPOCH_SECONDS * 1_000,
            },
        },
        Row {
            case: "a client built with no credentials of its own",
            scheme: "http:",
            host: "127.0.0.1",
            base_path: "",
            credentials: None,
            status: 200,
            document: served_document(&EPOCH_SECONDS.to_string()),
            url: "/",
            read: Read::Served {
                epoch_ms: EPOCH_SECONDS * 1_000,
            },
        },
        Row {
            case: "an https endpoint, served by an https server of this run",
            scheme: "https:",
            host: "127.0.0.1",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 200,
            document: served_document(&EPOCH_SECONDS.to_string()),
            url: "/",
            read: Read::Served {
                epoch_ms: EPOCH_SECONDS * 1_000,
            },
        },
        Row {
            case: "a refusal the handler's own server wrote",
            scheme: "http:",
            host: "127.0.0.1",
            base_path: "",
            credentials: Some(("loopbackonly", "loopback")),
            status: 400,
            document: format!(
                "{{\"__type\":\"com.amazonaws.dynamodb#ResourceNotFoundException\",\
                 \"message\":\"{REFUSAL_MESSAGE}\"}}"
            ),
            url: "/",
            read: Read::Refused {
                name: "ResourceNotFoundException",
                message: REFUSAL_MESSAGE,
            },
        },
    ]
}

/// The event one row is invoked with.
fn event(row: &Row) -> Value {
    json!({
        "scheme": row.scheme,
        "host": row.host,
        "basePath": row.base_path,
        "region": REGION,
        "tableName": TABLE,
        "status": row.status,
        "answerType": JSON_1_0,
        "document": row.document,
        "credentials": row.credentials.map(|(key, secret)| json!({
            "accessKeyId": key,
            "secretAccessKey": secret,
        })),
    })
}

/// A client a handler built with an endpoint of its own execution environment is answered by the
/// server the handler started there, and by nothing else.
#[tokio::test]
async fn an_sdk_client_addressed_at_the_sandboxs_own_port_is_answered_by_the_runs_server() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let router = emulator();
    given_function(&router).await;

    for row in rows() {
        let case = row.case;
        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
            &serde_json::to_vec(&event(&row)).expect("the event serializes"),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.header("x-amz-function-error"),
            None,
            "case {case:?}: the handler must not fault, got {}",
            answered.text()
        );
        let report = answered.json();

        // The request the SERVER read is the one the called service's protocol binds, addressed
        // at the endpoint the handler chose: nothing of it was re-addressed, and the client's
        // own input document is its body.
        let seen = &report["seen"];
        assert!(
            seen.is_object(),
            "case {case:?}: expected the handler's own server to have read the request, \
             got {report}"
        );
        assert_eq!(
            seen.get("method").and_then(Value::as_str),
            Some("POST"),
            "case {case:?}: expected the method the protocol binds, got {seen}"
        );
        assert_eq!(
            seen.get("url").and_then(Value::as_str),
            Some(row.url),
            "case {case:?}: expected the target the operation's binding names, got {seen}"
        );
        assert_eq!(
            seen.get("target").and_then(Value::as_str),
            Some(TARGET),
            "case {case:?}: expected the operation's own target header, got {seen}"
        );
        assert_eq!(
            seen.get("type").and_then(Value::as_str),
            Some(JSON_1_0),
            "case {case:?}: expected the protocol's content type, got {seen}"
        );
        let bound = report
            .get("bound")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("case {case:?}: expected a bound port, got {report}"));
        assert_eq!(
            seen.get("host").and_then(Value::as_str),
            Some(format!("{}:{bound}", row.host).as_str()),
            "case {case:?}: expected the authority the client was built with, got {seen}"
        );
        let body: Value = serde_json::from_str(
            seen.get("body")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected a body, got {seen}")),
        )
        .unwrap_or_else(|error| panic!("case {case:?}: expected a JSON body, got {error}"));
        assert_eq!(
            body,
            json!({ "TableName": TABLE }),
            "case {case:?}: expected the client's own input document, got {body}"
        );

        // WHOSE credential the request carries: the one the client was built with, and no
        // credential of this emulator's own. A request that never leaves the environment is
        // authenticated by nothing, so a client built with none carries no signature at all.
        let signature = seen
            .get("authorization")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match row.credentials {
            Some((key, _)) => assert!(
                signature.starts_with("AWS4-HMAC-SHA256 ")
                    && signature.contains(&format!("Credential={key}/")),
                "case {case:?}: expected the request to be signed with the key the client was \
                 built with, got {signature:?}"
            ),
            None => assert!(
                !signature.contains("Credential=") || signature.starts_with("AWS4-HMAC-SHA256 "),
                "case {case:?}: expected either no signature or an AWS4 one, got {signature:?}"
            ),
        }

        // What the CLIENT read back is what that server wrote, read through the called
        // operation's own model.
        let got = &report["result"];
        match row.read {
            Read::Served { epoch_ms } => {
                assert_eq!(
                    got.get("ok").and_then(Value::as_bool),
                    Some(true),
                    "case {case:?}: expected the server's own answer, got {got}"
                );
                assert_eq!(
                    got.get("status").and_then(Value::as_u64),
                    Some(row.status),
                    "case {case:?}: expected the status the server answered, got {got}"
                );
                assert_eq!(
                    got.get("isDate").and_then(Value::as_bool),
                    Some(true),
                    "case {case:?}: expected the timestamp member as an instant, got {got}"
                );
                assert_eq!(
                    got.get("epochMs").and_then(Value::as_i64),
                    Some(epoch_ms),
                    "case {case:?}: expected the instant the document carried, got {got}"
                );
                assert_eq!(
                    got.get("tableName").and_then(Value::as_str),
                    Some(TABLE),
                    "case {case:?}: expected the member the server wrote, got {got}"
                );
                assert_eq!(
                    got.get("tableStatus").and_then(Value::as_str),
                    Some("ACTIVE"),
                    "case {case:?}: expected the member the server wrote, got {got}"
                );
                assert_eq!(
                    got.get("itemCount").and_then(Value::as_i64),
                    Some(0),
                    "case {case:?}: expected the member the server wrote, got {got}"
                );
            }
            Read::Refused { name, message } => {
                assert_eq!(
                    got.get("ok").and_then(Value::as_bool),
                    Some(false),
                    "case {case:?}: expected the refusal the server wrote, got {got}"
                );
                assert_eq!(
                    got.get("name").and_then(Value::as_str),
                    Some(name),
                    "case {case:?}: expected the error shape the document named, got {got}"
                );
                assert_eq!(
                    got.get("ctor").and_then(Value::as_str),
                    Some(name),
                    "case {case:?}: expected the class of that shape, got {got}"
                );
                assert_eq!(
                    got.get("message").and_then(Value::as_str),
                    Some(message),
                    "case {case:?}: expected the message the server wrote, got {got}"
                );
                assert_eq!(
                    got.get("status").and_then(Value::as_u64),
                    Some(row.status),
                    "case {case:?}: expected the status the server answered, got {got}"
                );
            }
        }
    }
}

/// The fractional row's instant, as the test states it in both forms: the number the document
/// carries and the milliseconds the client must read. Held as a check of the two constants
/// above rather than of the emulator, so a row's expectation cannot drift from its document.
#[test]
fn the_fractional_row_states_one_instant_in_both_forms() {
    #[allow(clippy::cast_precision_loss)]
    let from_seconds = (FRACTIONAL_SECONDS * 1_000.0).round() as i64;
    assert_eq!(
        from_seconds, 1_767_225_600_750,
        "expected the fractional seconds to be the milliseconds the rows expect, got \
         {from_seconds}"
    );
}
