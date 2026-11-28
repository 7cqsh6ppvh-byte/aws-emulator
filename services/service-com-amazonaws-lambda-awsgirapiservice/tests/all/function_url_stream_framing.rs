// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for how a function URL FRAMES its answer on the connection a client
//! dialled, over the address the URL is published on.
//!
//! RULE: the framing of a function URL's answer is that URL's own `InvokeMode`. A
//! `RESPONSE_STREAM` URL answers bytes that "become available" as the handler writes them, so
//! there is no length to announce when the answer's headers go out: its body is written in
//! chunks and the answer carries NO `Content-Length`. A `BUFFERED` URL's result is complete
//! before the answer is written, so its length is announced and nothing is chunk-framed.
//!
//! Every row drives a real HTTP/1.1 exchange on the published port, against a function whose
//! deployment package RUNS, and reads the answer off the socket as it was written — the head
//! and the framing included. The rows differ along what the rule generalises over: the invoke
//! mode the URL serves in, whether the handler announced its response ahead of its bytes, and
//! how many writes it made.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::function_url_data_plane::{control, given_configured_url, router_on, Endpoint};
use crate::node_invoke_run::package;

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The runtime both handlers below run on.
const RUNTIME: &str = "nodejs20.x";

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(200);

/// A generous ceiling on one exchange on the published port, so a loaded host still finishes:
/// no row measures how long anything took, only what was answered and how it was framed.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(60);

/// The STREAMING handler: it writes from the event's own `rawPath`, so one function serves
/// every streamed row and each answer is the RUN's own bytes.
const STREAMING_HANDLER: &str = r#"
exports.handler = awslambda.streamifyResponse(async (event, responseStream, context) => {
    const path = event.rawPath;
    if (path.endsWith('/shaped')) {
        const shaped = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 201,
            headers: { 'content-type': 'text/plain', 'x-written-by': 'the handler' },
            cookies: ['flavor=oat']
        });
        shaped.write('shaped body');
        return;
    }
    if (path.endsWith('/many')) {
        for (let index = 0; index < 4; index += 1) {
            responseStream.write('chunk-' + index + ';');
        }
        return;
    }
    responseStream.write('part-0;');
    responseStream.write('part-1;');
    responseStream.write('done');
});
"#;

/// The BUFFERED handler: it returns the response a buffered URL's answer is read off.
const BUFFERED_HANDLER: &str = r#"
exports.handler = async (event) => ({
    statusCode: 200,
    headers: { 'content-type': 'text/plain' },
    body: 'buffered body'
});
"#;

/// Create a node function whose package RUNS `source`, and wait out the provisioning window.
async fn given_function(router: &MultiServiceRouter, name: &str, source: &str) {
    let created = control(
        router,
        "POST",
        "/2015-03-31/functions",
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": 20,
            "MemorySize": 512,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&[("index.js", source)])),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must succeed, got {}",
        created.summary()
    );
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
}

/// `UpdateFunctionUrlConfig` putting the URL of `function` into the response-streaming mode.
async fn given_stream_mode(router: &MultiServiceRouter, function: &str) {
    let updated = control(
        router,
        "PUT",
        &format!("/2021-10-31/functions/{function}/url"),
        &json!({ "InvokeMode": "RESPONSE_STREAM" }),
    )
    .await;
    assert_eq!(
        updated.status,
        200,
        "UpdateFunctionUrlConfig on {function:?} must succeed, got {}",
        updated.summary()
    );
}

/// What one exchange on the published address observed, as it came off the connection.
struct Served {
    status: u16,
    /// The head of the answer: its status line and its headers.
    head: String,
    /// The body as the client reassembled it — chunk framing decoded where the answer was
    /// written in chunks.
    body: String,
}

impl Served {
    /// The value of the header `name`, however it was cased on the wire, or `None` for an
    /// answer that carries no header of that name.
    fn header(&self, name: &str) -> Option<String> {
        self.head
            .split("\r\n")
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .find(|(carried, _written)| carried.eq_ignore_ascii_case(name))
            .map(|(_carried, written)| written.trim().to_string())
    }
}

/// Dial the published address and exchange one request on it, as a client handed that endpoint
/// does: a connection in the clear, HTTP/1.1, with the authority it dialled as `Host`.
///
/// The answer is read off the socket RAW, so the framing the server wrote is what is reported:
/// a body written in chunks is decoded here ([`dechunked`]), and nothing else re-frames it.
async fn exchange(case: &str, endpoint: &Endpoint, path: &str) -> Served {
    let authority = &endpoint.host;
    let port = authority
        .rsplit(':')
        .next()
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the published address {authority:?} carries no port to dial")
        });
    let target = format!("{}{path}", endpoint.base_path.trim_end_matches('/'));
    let mut stream = tokio::time::timeout(
        EXCHANGE_TIMEOUT,
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .unwrap_or_else(|_| panic!("case {case:?}: {authority} did not accept a connection"))
    .unwrap_or_else(|error| panic!("case {case:?}: {authority} refused a connection: {error}"));
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\ncontent-length: 0\r\nconnection: \
         close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request was not sent: {error}"));
    let mut answered = Vec::new();
    tokio::time::timeout(EXCHANGE_TIMEOUT, stream.read_to_end(&mut answered))
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: the published address did not answer in time"))
        .unwrap_or_else(|error| panic!("case {case:?}: the answer was not read: {error}"));
    let raw = String::from_utf8_lossy(&answered).to_string();
    let (head, written) = raw
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("case {case:?}: no end of head in {raw:?}"));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: no status line in {raw:?}"));
    let chunked = head
        .split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .any(|(name, value)| {
            name.eq_ignore_ascii_case("transfer-encoding")
                && value.trim().eq_ignore_ascii_case("chunked")
        });
    let body = if chunked {
        dechunked(case, written)
    } else {
        written.to_string()
    };
    Served {
        status,
        head: head.to_string(),
        body,
    }
}

/// The bytes a CHUNK-FRAMED body carries, decoded as RFC 9112 §7.1 frames them: each chunk is
/// its length in hexadecimal, the chunk's own bytes, and a terminating zero-length chunk. A
/// body this cannot read is a body the server did not frame as it announced.
fn dechunked(case: &str, written: &str) -> String {
    let mut rest = written;
    let mut read = String::new();
    loop {
        let (size, after) = rest
            .split_once("\r\n")
            .unwrap_or_else(|| panic!("case {case:?}: no chunk size in {rest:?}"));
        let size = usize::from_str_radix(size.split(';').next().unwrap_or(size).trim(), 16)
            .unwrap_or_else(|error| {
                panic!("case {case:?}: {size:?} is no chunk size: {error}")
            });
        if size == 0 {
            return read;
        }
        assert!(
            after.len() >= size,
            "case {case:?}: a chunk announced {size} bytes, the answer carries {} \
             ({after:?})",
            after.len()
        );
        read.push_str(&after[..size]);
        rest = after[size..]
            .strip_prefix("\r\n")
            .unwrap_or_else(|| panic!("case {case:?}: no end of chunk in {:?}", &after[size..]));
    }
}

/// RULE: a `RESPONSE_STREAM` URL's answer announces no length and is written in chunks, while a
/// `BUFFERED` URL's announces the length of its whole body and is not chunk-framed.
#[tokio::test]
async fn the_invoke_mode_a_url_serves_in_decides_how_its_answer_is_framed() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function(&router, "url-chunked", STREAMING_HANDLER).await;
    given_function(&router, "url-announced", BUFFERED_HANDLER).await;
    let streaming =
        given_configured_url(&router, "url-chunked", None, "AWS_IAM", &Value::Null).await;
    given_stream_mode(&router, "url-chunked").await;
    let buffered =
        given_configured_url(&router, "url-announced", None, "AWS_IAM", &Value::Null).await;

    // (case, the endpoint, the path, whether the answer is chunk-framed, the status, the body)
    let rows: &[(&str, &Endpoint, &str, bool, u16, &str)] = &[
        (
            "a streamed answer that announced nothing",
            &streaming,
            "/plain",
            true,
            200,
            "part-0;part-1;done",
        ),
        (
            "a streamed answer that announced its response",
            &streaming,
            "/shaped",
            true,
            201,
            "shaped body",
        ),
        (
            "a streamed answer of several writes",
            &streaming,
            "/many",
            true,
            200,
            "chunk-0;chunk-1;chunk-2;chunk-3;",
        ),
        (
            "a buffered answer",
            &buffered,
            "/plain",
            false,
            200,
            "buffered body",
        ),
    ];
    for (case, endpoint, path, in_chunks, status, body) in rows {
        let served = exchange(case, endpoint, path).await;
        assert_eq!(
            served.status, *status,
            "case {case:?}: expected HTTP {status}, got {} ({:?})",
            served.status, served.head
        );
        assert_eq!(
            served.body, *body,
            "case {case:?}: expected the body {body:?}, got {:?}",
            served.body
        );
        let length = served.header("content-length");
        let framing = served.header("transfer-encoding");
        if *in_chunks {
            assert_eq!(
                length, None,
                "case {case:?}: a streamed answer announces no length, got \
                 content-length {length:?}"
            );
            assert_eq!(
                framing.as_deref(),
                Some("chunked"),
                "case {case:?}: expected a chunk-framed answer, got \
                 transfer-encoding {framing:?}"
            );
        } else {
            assert_eq!(
                length.as_deref(),
                Some(body.len().to_string().as_str()),
                "case {case:?}: expected the length of the body announced, got {length:?}"
            );
            assert_eq!(
                framing, None,
                "case {case:?}: a buffered answer is not chunk-framed, got \
                 transfer-encoding {framing:?}"
            );
        }
    }

    // The announcement's own headers and cookies still reach the client on a streamed answer:
    // the framing decides the length alone.
    let shaped = exchange("the announced response's headers", &streaming, "/shaped").await;
    for (case, name, expected) in [
        ("the announced media type", "content-type", "text/plain"),
        ("the announced header", "x-written-by", "the handler"),
        ("the announced cookie", "set-cookie", "flavor=oat"),
    ] {
        let carried = shaped.header(name);
        assert_eq!(
            carried.as_deref(),
            Some(expected),
            "case {case:?}: expected {name:?} to be {expected:?}, got {carried:?}"
        );
    }
}
