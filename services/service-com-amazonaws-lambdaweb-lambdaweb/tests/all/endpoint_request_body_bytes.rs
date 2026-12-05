// SPDX-License-Identifier: CC0-1.0

//! The BYTES a published endpoint carries, in both directions.
//!
//! RULE: an HTTP body is BYTES. "Your code listens on a network port and handles requests
//! directly … You can use familiar Node.js web frameworks" (`LambdaWeb`), and a Node.js
//! server is handed the bytes its client sent — "if no encoding is set, the data will be
//! passed as a `Buffer`" — so the body the revision's code is handed at a published address
//! is the bytes the client sent, byte for byte, whatever those bytes are, and the body the
//! code writes is served as the bytes it wrote. Nothing is transcoded on the way through: a
//! request body that is not UTF-8 (a JPEG, a gzip member, a UTF-16 document, a lone
//! continuation byte) reaches the code unchanged, and the `content-length` the code reads
//! beside it states the length of the body it was actually handed.
//!
//! The rows span what the rule generalises over: the byte VALUES (ASCII, multi-byte UTF-8,
//! bytes that are no UTF-8 at all, NUL, every value a byte takes) and the SIZE (empty, a few
//! bytes, more than one block of the host seam carries). Each body is reported back by the
//! code itself — its length, its hex and what its own `Buffer` codecs make of it — and echoed
//! back raw, so a client that reads the same bytes back read them out of the run.

use serde_json::{json, Value};

use service_com_amazonaws_lambdaweb_lambdaweb::state::endpoint_plane::serve_request;
use service_com_amazonaws_lambdaweb_lambdaweb::state::service_state;

use super::endpoint_data_plane::{is_the_saturation_answer, poll_until_the_build_settles};
use super::revision_build_outcome::{archive, create_bucket, stage_object, BUCKET};
use super::web_function_endpoint::poll_until_active;
use super::web_function_lifecycle::{build_config, role_arn, Emulator};

/// The region every request here signs with.
const REGION: &str = "us-east-1";

/// The key the application below is staged under.
const BYTES_KEY: &str = "request-body-bytes.zip";

/// A deployment package whose server reads the request body as the BYTES it is and reports
/// what it was handed: the byte length, the hex of every byte, whether its codecs round-trip
/// those bytes, and the `content-length` the request stated. `/echo` answers with the body it
/// was handed and `/png` with bytes of its own, so both directions of the seam are read off
/// the run rather than from anything this emulator assembled.
fn byte_reporting_application() -> Vec<u8> {
    archive(&[(
        "index.js",
        br#"
const http = require('http');
http.createServer((req, res) => {
  const chunks = [];
  req.on('data', (chunk) => { chunks.push(chunk); });
  req.on('end', () => {
    const body = Buffer.concat(chunks);
    if (req.url === '/echo') {
      res.writeHead(200, { 'content-type': 'application/octet-stream' });
      res.end(body);
      return;
    }
    if (req.url === '/png') {
      res.writeHead(200, { 'content-type': 'image/png' });
      res.end(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff, 0x7f]));
      return;
    }
    if (req.url === '/text') {
      res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8' });
      res.write('a text response ');
      res.end('in two writes: \u00e9\u2615');
      return;
    }
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({
      length: body.length,
      hex: body.toString('hex'),
      isBuffer: Buffer.isBuffer(body),
      contentLength: req.headers['content-length'] || '',
      roundTrip: {
        base64: Buffer.from(body.toString('base64'), 'base64').equals(body),
        base64url: Buffer.from(body.toString('base64url'), 'base64url').equals(body),
        hex: Buffer.from(body.toString('hex'), 'hex').equals(body),
        latin1: Buffer.from(body.toString('latin1'), 'latin1').equals(body),
      },
    }));
  });
}).listen(Number(process.env.PORT) || 8080);
"#,
    )])
}

/// Create a function publishing one `ApplicationManaged` endpoint that serves the package
/// above, and wait until that address serves the code's own answers.
async fn serving_endpoint(name: &str) -> Emulator {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(&emulator, BYTES_KEY, byte_reporting_application()).await;
    let created = emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({
                "functionName": name,
                "revisionConfig": {
                    "buildConfig": build_config("nodejs24.x", BUCKET, BYTES_KEY, None),
                    "serviceConfig": {
                        "executionRoleArn": role_arn(name),
                        "environmentVariables": {},
                    },
                },
                "endpointConfig": {
                    "endpointName": "ep",
                    "endpointType": "HomeRegion",
                    "authType": "ApplicationManaged",
                },
            })),
        )
        .await;
    assert_eq!(
        created.status, 202,
        "CreateWebFunction {name}: expected 202, got {} {:?}",
        created.status, created.body
    );
    poll_until_active(&emulator, name, "ep").await;
    // The revision's build settles on the CLOCK as well, and an address whose revision is
    // still building has no code to serve yet: the wait is for that condition, through the
    // one poll this crate's data-plane suites share.
    poll_until_the_build_settles(&emulator, name).await;
    let answered = served(&emulator, name, "/report", Vec::new()).await;
    assert_eq!(
        answered.status(),
        200,
        "the address of {name}/ep must serve the revision's code, got {} {:?}",
        answered.status(),
        String::from_utf8_lossy(answered.body())
    );
    emulator
}

/// One `POST` of `body` to `uri` at the published address, answered by the decision the
/// core's listener serves there.
///
/// The request states its own `content-length`, as a client sending a body does, so what the
/// code reads in that header is checkable against the body it was handed.
async fn served(
    emulator: &Emulator,
    function_name: &str,
    uri: &str,
    body: Vec<u8>,
) -> ::http::Response<Vec<u8>> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let request = ::http::Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/octet-stream")
            .header("content-length", body.len().to_string())
            .body(body.clone())
            .expect("a well-formed request");
        let state = service_state(&**emulator.engine()).expect("this service's store");
        let answered = serve_request(&state, function_name, "ep", &request).await;
        // The emulator's own saturation answer is not the endpoint's decision, and its own
        // sentence tells the client to ask again: this suite does.
        if !is_the_saturation_answer(&answered) || std::time::Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// The bodies the request table carries: the case and the bytes the client sends.
fn request_bodies() -> Vec<(&'static str, Vec<u8>)> {
    let mut rows: Vec<(&'static str, Vec<u8>)> = vec![
        ("no body at all", Vec::new()),
        ("ASCII text", b"{\"id\":7}".to_vec()),
        (
            "text whose characters are multi-byte UTF-8",
            "h\u{e9}llo w\u{f6}rld \u{2014} \u{2615}".as_bytes().to_vec(),
        ),
        (
            "the JPEG start-of-image marker, which is not UTF-8",
            vec![0xff, 0xd8, 0xff, 0xe0],
        ),
        (
            "a gzip member header, which carries NUL bytes",
            vec![0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03],
        ),
        ("a lone UTF-8 continuation byte", vec![0x80]),
        (
            "an overlong UTF-8 sequence, which no decoder accepts",
            vec![0xc0, 0x80, 0xe0, 0x80, 0x80],
        ),
        ("every byte value, once each", (0..=255u8).collect()),
        (
            "a UTF-16LE document, which is half NUL bytes",
            "hello".encode_utf16().flat_map(u16::to_le_bytes).collect(),
        ),
    ];
    // Longer than the one block the host seam carries a body across in, so the blocks are
    // joined in the order the bytes were sent rather than only within one of them.
    rows.push((
        "more bytes than one block of the seam carries",
        (0..5_000u32).map(|at| u8::try_from(at % 256).unwrap_or(0)).collect(),
    ));
    rows
}

/// The JSON an answer carries, or a panic naming what came back instead.
fn reported(case: &str, answer: &::http::Response<Vec<u8>>) -> Value {
    assert_eq!(
        answer.status(),
        200,
        "case {case:?}: expected the code's own 200, got {} {:?}",
        answer.status(),
        String::from_utf8_lossy(answer.body())
    );
    ::serde_json::from_slice(answer.body()).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the report the code wrote, got {:?} ({error})",
            String::from_utf8_lossy(answer.body())
        )
    })
}

/// RULE, in both directions: the body the revision's code is handed is the bytes the client
/// sent, byte for byte, with the `content-length` it reads stating the length of that same
/// body; and the body the code wrote is the body the client is served, byte for byte, with
/// the answer stating its length.
///
/// One function serves the whole table: a published address is one of this process's web
/// function runs, and every case is a request to it rather than a resource of its own.
#[tokio::test]
async fn an_endpoint_carries_a_body_byte_for_byte_in_both_directions() {
    let name = "request-body-bytes";
    let emulator = serving_endpoint(name).await;
    for (case, body) in request_bodies() {
        // What the CODE was handed, reported by the code itself.
        let answer = served(&emulator, name, "/report", body.clone()).await;
        let read = reported(case, &answer);
        let member = |field: &str| read.get(field).cloned().unwrap_or(Value::Null);
        assert_eq!(
            member("hex"),
            json!(::hex::encode(&body)),
            "case {case:?}: expected the code to be handed {} bytes of {}, got {read:?}",
            body.len(),
            ::hex::encode(&body)
        );
        assert_eq!(
            member("length"),
            json!(body.len()),
            "case {case:?}: expected a body of {} bytes, got {read:?}",
            body.len()
        );
        assert_eq!(
            member("contentLength"),
            json!(body.len().to_string()),
            "case {case:?}: expected the stated content-length beside a body of {} bytes, \
             got {read:?}",
            body.len()
        );
        assert_eq!(
            member("isBuffer"),
            json!(true),
            "case {case:?}: expected the body to reach the code as a Buffer, got {read:?}"
        );
        assert_eq!(
            member("roundTrip"),
            json!({ "base64": true, "base64url": true, "hex": true, "latin1": true }),
            "case {case:?}: expected the code's own codecs to round-trip the bytes, \
             got {read:?}"
        );

        // ... and what the CLIENT is served when the code answers with those same bytes.
        let echoed = served(&emulator, name, "/echo", body.clone()).await;
        assert_eq!(
            echoed.status(),
            200,
            "case {case:?}: expected the code's own 200, got {} {:?}",
            echoed.status(),
            String::from_utf8_lossy(echoed.body())
        );
        assert_eq!(
            ::hex::encode(echoed.body()),
            ::hex::encode(&body),
            "case {case:?}: expected the echoed body to be the bytes sent"
        );
        assert_eq!(
            echoed
                .headers()
                .get("content-length")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default(),
            body.len().to_string(),
            "case {case:?}: expected the answer to state the length of the body it carries, \
             got {:?}",
            echoed.headers()
        );
    }

    // Bytes of the code's own, which no request carried: the response side stands on its own.
    let answer = served(&emulator, name, "/png", Vec::new()).await;
    assert_eq!(
        ::hex::encode(answer.body()),
        "89504e470d0a1a0a00ff7f",
        "expected the bytes the code wrote, got {:?}",
        answer.body()
    );

    // A response written as TEXT, in two writes, is still served as the UTF-8 of that text.
    let answer = served(&emulator, name, "/text", Vec::new()).await;
    assert_eq!(
        String::from_utf8_lossy(answer.body()),
        "a text response in two writes: \u{e9}\u{2615}",
        "expected the text the code wrote, got {:?}",
        String::from_utf8_lossy(answer.body())
    );
}
