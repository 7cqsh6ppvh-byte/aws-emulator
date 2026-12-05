// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHEN the bytes of a `RESPONSE_STREAM` function URL's answer reach the
//! client, over the address the URL is published on.
//!
//! RULE: "RESPONSE_STREAM – Your function streams payload results as they become available"
//! (`InvokeMode`), so each write of such a URL's handler reaches the client AS IT HAPPENS,
//! while the handler is still running; a `BUFFERED` URL's answer is withheld until it is
//! complete — "invocation results are available when the payload is complete".
//!
//! Every row proves that by CAUSE rather than by any clock: the handler writes, and then goes
//! no further until the CLIENT has read what it wrote — which the client marks by tagging the
//! function once it has read it. A streamed answer therefore cannot be served at all unless
//! its first bytes reached the client before the run ended, and a buffered one cannot have
//! reached the client before the client itself let the handler finish. Nothing here sleeps for
//! an interval or measures one, so no row depends on how fast the host runs.
//!
//! The rows differ along what the rule generalises over: the invoke mode the URL serves in,
//! whether the handler announced its response ahead of its bytes, and how many writes it made
//! before it waited.
//!
//! WHAT such a URL answers is the other half of the rule, pinned here beside the timing: the
//! answer is read off how the HANDLER answered — the bytes it wrote, shaped by what it
//! announced ahead of them, or the response a value it returned describes — while the invoke
//! mode decides how that answer is DELIVERED.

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

/// The runtime the handler below runs on.
const RUNTIME: &str = "nodejs20.x";

/// The account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The Region the harness addresses this service in.
const REGION: &str = "us-east-1";

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(200);

/// The function's own `Timeout`: generous for a handler that waits for the client, and still
/// an END for a run the client never releases — so a regression is a failed assertion about
/// what was served rather than a test that hangs.
const FUNCTION_TIMEOUT: u64 = 20;

/// A generous ceiling on one read from the published port. No row measures how long anything
/// took; the ceiling only keeps a regression from waiting for ever.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// The tag value the client marks "I have read what you wrote" with; the KEY is the row's own,
/// so one function serves every row.
const RELEASED: &str = "yes";

/// The handler every row runs: it writes, then WAITS until the client has read what it wrote
/// — which the client marks by tagging this function — and writes once more.
///
/// The row is named by the request's own path, so one deployment package serves every row, and
/// the gate is that row's own tag key.
const HANDLER_SOURCE: &str = r#"
const { LambdaClient, ListTagsCommand } = require('@aws-sdk/client-lambda');

const held = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

exports.handler = awslambda.streamifyResponse(async (event, responseStream, context) => {
    const row = String(event.rawPath || '').split('/').pop();
    // The function's own ARN, unqualified: `ListTags` is about the function and not about a
    // version of it, and the invoked ARN may carry a qualifier.
    const arn = context.invokedFunctionArn.split(':').slice(0, 7).join(':');
    const control = new LambdaClient({ region: process.env.AWS_REGION });
    let writing = responseStream;
    if (row === 'announced') {
        writing = awslambda.HttpResponseStream.from(responseStream, {
            statusCode: 201,
            headers: { 'content-type': 'text/plain', 'x-written-by': 'the handler' }
        });
    }
    const writes = row === 'twice' ? 2 : 1;
    for (let index = 0; index < writes; index += 1) {
        writing.write('before-' + index + ';');
    }
    for (;;) {
        const read = await control.send(new ListTagsCommand({ Resource: arn }));
        if (((read.Tags || {})['release-' + row] || '') !== '') {
            break;
        }
        await held(50);
    }
    writing.write('after;');
});
"#;

/// The handler the BUFFERED row runs: it waits at the same gate and then RETURNS the response
/// a buffered URL's answer is read off — "BUFFERED … Invocation results are available when the
/// payload is complete", and what a buffered URL serves is the result the handler returned.
const BUFFERED_HANDLER_SOURCE: &str = r#"
const { LambdaClient, ListTagsCommand } = require('@aws-sdk/client-lambda');

const held = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

exports.handler = async (event, context) => {
    const row = String(event.rawPath || '').split('/').pop();
    const arn = context.invokedFunctionArn.split(':').slice(0, 7).join(':');
    const control = new LambdaClient({ region: process.env.AWS_REGION });
    for (;;) {
        const read = await control.send(new ListTagsCommand({ Resource: arn }));
        if (((read.Tags || {})['release-' + row] || '') !== '') {
            break;
        }
        await held(50);
    }
    return {
        statusCode: 200,
        headers: { 'content-type': 'text/plain' },
        body: 'the whole answer'
    };
};
"#;

/// Create the node function whose package RUNS `source`, and wait out the provisioning
/// window.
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
            "Timeout": FUNCTION_TIMEOUT,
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

/// Let the handler of `row` finish: the mark the client makes once it has read what the
/// handler wrote, which is the gate that row waits on.
async fn release(router: &MultiServiceRouter, case: &str, function: &str, row: &str) {
    let arn = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{function}");
    let mut tags = serde_json::Map::new();
    tags.insert(
        format!("release-{row}"),
        Value::String(RELEASED.to_string()),
    );
    let tagged = control(
        router,
        "POST",
        &format!("/2017-03-31/tags/{}", arn.replace(':', "%3A")),
        &json!({ "Tags": Value::Object(tags) }),
    )
    .await;
    assert_eq!(
        tagged.status,
        204,
        "case {case:?}: TagResource must succeed, got {}",
        tagged.summary()
    );
}

/// One connection to the published address, read as the bytes arrive on it.
struct Dialled {
    stream: tokio::net::TcpStream,
    /// What has been read off the connection and not consumed yet.
    read: Vec<u8>,
}

impl Dialled {
    /// Dial the published address and send one request on it, as a client handed that endpoint
    /// does: a connection in the clear, HTTP/1.1, with the authority it dialled as `Host`.
    async fn asking(case: &str, endpoint: &Endpoint, path: &str) -> Self {
        let authority = &endpoint.host;
        let port = authority
            .rsplit(':')
            .next()
            .and_then(|port| port.parse::<u16>().ok())
            .unwrap_or_else(|| {
                panic!("case {case:?}: the published address {authority:?} carries no port")
            });
        let mut stream = tokio::time::timeout(
            READ_TIMEOUT,
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
        )
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: {authority} did not accept a connection"))
        .unwrap_or_else(|error| {
            panic!("case {case:?}: {authority} refused a connection: {error}")
        });
        let target = format!("{}{path}", endpoint.base_path.trim_end_matches('/'));
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {authority}\r\ncontent-length: 0\r\nconnection: \
             close\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the request was not sent: {error}"));
        Self {
            stream,
            read: Vec::new(),
        }
    }

    /// Read more bytes off the connection, reporting whether it is still open.
    async fn read_more(&mut self, case: &str) -> bool {
        let mut buffer = [0_u8; 4096];
        let read = tokio::time::timeout(READ_TIMEOUT, self.stream.read(&mut buffer))
            .await
            .unwrap_or_else(|_| {
                panic!("case {case:?}: the published address wrote nothing more in time")
            })
            .unwrap_or_else(|error| panic!("case {case:?}: the answer was not read: {error}"));
        self.read.extend_from_slice(&buffer[..read]);
        read > 0
    }

    /// The HEAD of the answer: its status line and headers, read off the connection as it was
    /// written.
    async fn head(&mut self, case: &str) -> Head {
        loop {
            if let Some(at) = self
                .read
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            {
                let head = String::from_utf8_lossy(&self.read[..at]).to_string();
                self.read.drain(..at + 4);
                return Head { written: head };
            }
            assert!(
                self.read_more(case).await,
                "case {case:?}: the connection closed before the answer's head: {:?}",
                String::from_utf8_lossy(&self.read)
            );
        }
    }

    /// The next CHUNK of a chunk-framed body, as RFC 9112 §7.1 frames it — and `None` once the
    /// terminating zero-length chunk has arrived.
    ///
    /// One call returns one chunk, so a body written in chunks is read as the writes that made
    /// it rather than as one buffer.
    async fn chunk(&mut self, case: &str) -> Option<String> {
        loop {
            if let Some(chunk) = self.framed(case) {
                return chunk;
            }
            assert!(
                self.read_more(case).await,
                "case {case:?}: the connection closed inside a chunk-framed body: {:?}",
                String::from_utf8_lossy(&self.read)
            );
        }
    }

    /// The chunk the bytes read so far carry whole, and `None` while they carry none yet.
    fn framed(&mut self, case: &str) -> Option<Option<String>> {
        let read = self.read.clone();
        let at = read
            .windows(2)
            .position(|window| window == b"\r\n")?;
        let announced = String::from_utf8_lossy(&read[..at]).to_string();
        let size = usize::from_str_radix(
            announced.split(';').next().unwrap_or(&announced).trim(),
            16,
        )
        .unwrap_or_else(|error| panic!("case {case:?}: {announced:?} is no chunk size: {error}"));
        if size == 0 {
            self.read.clear();
            return Some(None);
        }
        let from = at + 2;
        if read.len() < from + size + 2 {
            return None;
        }
        let chunk = String::from_utf8_lossy(&read[from..from + size]).to_string();
        self.read.drain(..from + size + 2);
        Some(Some(chunk))
    }

    /// Whether anything is readable on this connection RIGHT NOW, without waiting: the one
    /// reading that can show a `BUFFERED` answer is being withheld, and sound without a clock
    /// because the handler cannot have finished — it is waiting for this client.
    fn anything_readable(&self) -> Option<Vec<u8>> {
        let mut buffer = [0_u8; 4096];
        match self.stream.try_read(&mut buffer) {
            Ok(0) => None,
            Ok(read) => Some(buffer[..read].to_vec()),
            Err(_) => None,
        }
    }

    /// The rest of the body, read until the connection closes.
    async fn rest(&mut self, case: &str) -> String {
        while self.read_more(case).await {}
        String::from_utf8_lossy(&self.read).to_string()
    }
}

/// The head of one answer, as it came off the connection.
struct Head {
    written: String,
}

impl Head {
    /// The status the answer was written under.
    fn status(&self, case: &str) -> u16 {
        self.written
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("case {case:?}: no status line in {:?}", self.written))
    }

    /// The value of the header `name`, however it was cased on the wire.
    fn header(&self, name: &str) -> Option<String> {
        self.written
            .split("\r\n")
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .find(|(carried, _written)| carried.eq_ignore_ascii_case(name))
            .map(|(_carried, written)| written.trim().to_string())
    }
}

/// One streamed row: the path it drives, what the handler writes before it waits, and the
/// status and the announced header the answer carries.
struct Row {
    case: &'static str,
    /// The row's own name, which is the last segment of the path and the gate's tag key.
    row: &'static str,
    /// The chunks the client must read BEFORE it lets the handler finish.
    before: &'static [&'static str],
    /// The status the answer goes out under.
    status: u16,
    /// The header the handler announced, for a row that announced its response.
    announced: Option<(&'static str, &'static str)>,
}

/// RULE: each write of a `RESPONSE_STREAM` URL's handler reaches the client as it happens,
/// before the run has ended — so a handler that waits for the client to read its first bytes
/// still answers them, and the bytes it writes afterwards arrive afterwards.
#[tokio::test]
async fn a_response_stream_url_writes_each_chunk_while_the_handler_is_still_running() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "url-written-live";
    given_function(&router, function, HANDLER_SOURCE).await;
    let endpoint = given_configured_url(&router, function, None, "AWS_IAM", &Value::Null).await;
    given_stream_mode(&router, function).await;

    let rows: &[Row] = &[
        Row {
            case: "a streamed answer that announced nothing",
            row: "plain",
            before: &["before-0;"],
            status: 200,
            announced: None,
        },
        Row {
            case: "a streamed answer of several writes",
            row: "twice",
            before: &["before-0;", "before-1;"],
            status: 200,
            announced: None,
        },
        Row {
            case: "a streamed answer that announced its response",
            row: "announced",
            before: &["before-0;"],
            status: 201,
            announced: Some(("x-written-by", "the handler")),
        },
    ];

    for row in rows {
        let case = row.case;
        let mut dialled = Dialled::asking(case, &endpoint, &format!("/live/{}", row.row)).await;
        // The head and every byte the handler wrote BEFORE it waited, read while the run is
        // still going: the handler is holding at its gate, so an answer withheld until the run
        // ended could not be read here at all.
        let head = dialled.head(case).await;
        let status = head.status(case);
        assert_eq!(
            status, row.status,
            "case {case:?}: expected HTTP {}, got {status} ({:?})",
            row.status, head.written
        );
        let length = head.header("content-length");
        assert_eq!(
            length, None,
            "case {case:?}: a streamed answer announces no length, got content-length \
             {length:?}"
        );
        let framing = head.header("transfer-encoding");
        assert_eq!(
            framing.as_deref(),
            Some("chunked"),
            "case {case:?}: expected a chunk-framed answer, got transfer-encoding {framing:?}"
        );
        if let Some((name, expected)) = row.announced {
            let carried = head.header(name);
            assert_eq!(
                carried.as_deref(),
                Some(expected),
                "case {case:?}: expected the announced header {name:?} to be {expected:?}, got \
                 {carried:?}"
            );
        }
        for expected in row.before {
            let chunk = dialled.chunk(case).await;
            assert_eq!(
                chunk.as_deref(),
                Some(*expected),
                "case {case:?}: expected the chunk {expected:?} before the handler finished, \
                 got {chunk:?}"
            );
        }
        // Only now is the handler let go, so the chunk below cannot have been written before
        // the ones above were read.
        release(&router, case, function, row.row).await;
        let after = dialled.chunk(case).await;
        assert_eq!(
            after.as_deref(),
            Some("after;"),
            "case {case:?}: expected the chunk written after the client read, got {after:?}"
        );
        let ended = dialled.chunk(case).await;
        assert_eq!(
            ended, None,
            "case {case:?}: expected the body to end with the run, got {ended:?}"
        );
    }
}

/// One buffered row: the row it drives, the status its answer carries, and the header the
/// handler announced for a row that announced its response.
struct Buffered {
    case: &'static str,
    /// The row's own name, which is the last segment of the path and the gate's tag key.
    row: &'static str,
    /// The status the answer goes out under.
    status: u16,
    /// The header the handler announced, for a row that announced its response.
    announced: Option<(&'static str, &'static str)>,
}

/// RULE: what a function URL's answer IS comes from how the HANDLER answered — a handler that
/// WROTE answers the bytes it wrote, shaped by what it announced ahead of them — while the
/// URL's `InvokeMode` decides how that answer is DELIVERED. So a `BUFFERED` URL serves a
/// response-streaming handler's bytes too, whole and with their length announced.
///
/// The rows differ along whether the handler announced its response ahead of its bytes.
#[tokio::test]
async fn a_buffered_url_answers_the_bytes_a_streaming_handler_wrote() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "url-buffered-writes";
    given_function(&router, function, HANDLER_SOURCE).await;
    // Left in the mode a URL serves in when no caller configured one, which is `BUFFERED`.
    let endpoint = given_configured_url(&router, function, None, "AWS_IAM", &Value::Null).await;

    // (case, the row, the status, the announced header)
    let rows: &[Buffered] = &[
        Buffered {
            case: "a handler that announced nothing",
            row: "plain",
            status: 200,
            announced: None,
        },
        Buffered {
            case: "a handler that announced its response",
            row: "announced",
            status: 201,
            announced: Some(("x-written-by", "the handler")),
        },
    ];
    for Buffered {
        case,
        row,
        status,
        announced,
    } in rows
    {
        // The gate is open before the request: this row is about WHAT is served, not when.
        release(&router, case, function, row).await;
        let mut dialled = Dialled::asking(case, &endpoint, &format!("/live/{row}")).await;
        let head = dialled.head(case).await;
        let served = head.status(case);
        assert_eq!(
            served, *status,
            "case {case:?}: expected HTTP {status}, got {served} ({:?})",
            head.written
        );
        let body = dialled.rest(case).await;
        assert_eq!(
            body, "before-0;after;",
            "case {case:?}: expected the bytes the handler wrote, got {body:?}"
        );
        let length = head.header("content-length");
        assert_eq!(
            length.as_deref(),
            Some(body.len().to_string().as_str()),
            "case {case:?}: expected the length of the whole body announced, got {length:?}"
        );
        let framing = head.header("transfer-encoding");
        assert_eq!(
            framing, None,
            "case {case:?}: a buffered answer is not chunk-framed, got transfer-encoding \
             {framing:?}"
        );
        if let Some((name, expected)) = announced {
            let carried = head.header(name);
            assert_eq!(
                carried.as_deref(),
                Some(*expected),
                "case {case:?}: expected the announced header {name:?} to be {expected:?}, got \
                 {carried:?}"
            );
        }
    }
}

/// RULE: a `BUFFERED` URL withholds every byte until the payload is complete — the same
/// handler, on a URL serving in the other mode, writes nothing to the client until the run has
/// ended, and its answer announces its length.
#[tokio::test]
async fn a_buffered_url_withholds_every_byte_until_the_run_has_ended() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "url-withheld";
    let case = "a buffered answer";
    given_function(&router, function, BUFFERED_HANDLER_SOURCE).await;
    let endpoint = given_configured_url(&router, function, None, "AWS_IAM", &Value::Null).await;

    let mut dialled = Dialled::asking(case, &endpoint, "/live/plain").await;
    // The handler has written and is now waiting for this client, so nothing of its answer can
    // have been written to the connection: a buffered answer is "available when the payload is
    // complete", and this payload is not. Read without waiting, which is sound exactly because
    // the run cannot end until the mark below is made.
    let early = dialled.anything_readable();
    assert!(
        early.is_none(),
        "case {case:?}: expected nothing written before the run ended, got {:?}",
        early.map(|bytes| String::from_utf8_lossy(&bytes).to_string())
    );
    release(&router, case, function, "plain").await;
    let head = dialled.head(case).await;
    let status = head.status(case);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} ({:?})",
        head.written
    );
    let body = dialled.rest(case).await;
    assert_eq!(
        body, "the whole answer",
        "case {case:?}: expected the whole answer at once, got {body:?}"
    );
    let length = head.header("content-length");
    assert_eq!(
        length.as_deref(),
        Some(body.len().to_string().as_str()),
        "case {case:?}: expected the length of the whole body announced, got {length:?}"
    );
    let framing = head.header("transfer-encoding");
    assert_eq!(
        framing, None,
        "case {case:?}: a buffered answer is not chunk-framed, got transfer-encoding \
         {framing:?}"
    );
}
