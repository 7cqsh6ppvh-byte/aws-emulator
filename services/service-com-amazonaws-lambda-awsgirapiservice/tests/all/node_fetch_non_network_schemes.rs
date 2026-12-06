// SPDX-License-Identifier: CC0-1.0

//! The schemes a managed Node.js runtime's GLOBAL `fetch` reads WITHOUT a network: a handler
//! that fetches a `data:` URL gets the bytes that URL carries, and one that fetches
//! `about:blank` gets the empty document.
//!
//! RULE pinned here: `fetch` is defined over more than the network schemes, and a URL whose
//! scheme carries its own data is read where that data already is — in process — rather than
//! dispatched to an HTTP client. So a fetch of a `data:` URL answers `200`, with the URL's own
//! bytes as the body and the media type the URL states as its `Content-Type` (the type the URL
//! standard's data-URL processor computes: the stated one, `text/plain;charset=US-ASCII` for a
//! URL stating none, the data percent-decoded, and base64-decoded as well when the media type
//! ends in `;base64`), and a fetch of `about:blank` answers `200` with no bytes under
//! `text/html;charset=utf-8`. A scheme this runtime cannot read at all stays a network error,
//! which `fetch` rejects as a `TypeError` of `fetch failed`.
//!
//! The rows differ along what the rule generalises over: whether the data is base64 or
//! percent-encoded, which media type (and parameters) the URL states or omits, how the
//! `;base64` marker is spelled and spaced, whether the bytes are text or binary, whether there
//! are any bytes at all, and which non-network scheme the URL names — including the one case
//! the issue cited, a handler that base64-encodes text into a `data:` URL and fetches it back.
//!
//! Every row RETURNS the bytes the fetch read, so what is asserted is a body that was really
//! decoded rather than a shape echoed back.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` this function carries: the newest Node.js runtime the model declares a value
/// for (`smithy_query(query="shape", shape="Runtime")`).
const RUNTIME: &str = "nodejs24.x";

/// The function every row of the table runs in.
const FUNCTION: &str = "fetch-non-network-schemes";

/// Lambda alone: a fetch of these schemes reaches no service and no socket at all.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names Lambda, which is what routes the
/// request. The signature is never checked here.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/lambda/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Lambda `restJson1` call, as its status, headers and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &[u8],
) -> (u16, http::HeaderMap, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).to_string()))
    };
    (parts.status.as_u16(), parts.headers, parsed)
}

/// How long this suite waits for the function to become `Active`: the transition is owed by
/// the CLOCK, so the wait is for that CONDITION and the deadline is generous.
const ACTIVE_BUDGET: Duration = Duration::from_secs(60);

/// How often the wait above looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// Wait until `name` reports `State` `Active`, which is when an invocation reaches it.
async fn await_active(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVE_BUDGET;
    loop {
        let (_status, _headers, read) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &[],
        )
        .await;
        if read["State"].as_str() == Some("Active") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the function {name:?} never became Active within {ACTIVE_BUDGET:?}, got {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// A .zip deployment package holding `source` as `index.mjs`, and nothing else.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.mjs", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// The handler: it fetches every URL the event names through the GLOBAL `fetch` — no import at
/// all — and answers what each fetch read, so one run answers the whole table.
const HANDLER: &str = r#"
// What one fetch came to: the status, the media type the answer carries, the body as text and
// as the hex of its bytes, or the class and message of the rejection it ended in.
const fetched = async (url) => {
    try {
        const answer = await fetch(url);
        const bytes = Buffer.from(await answer.arrayBuffer());
        return {
            status: answer.status,
            ok: answer.ok,
            type: answer.headers.get("content-type"),
            text: bytes.toString("utf8"),
            hex: bytes.toString("hex"),
        };
    } catch (error) {
        return { failed: error.name + ": " + error.message };
    }
};

export const handler = async (event) => {
    const answers = {};
    for (const probe of event.probes) {
        answers[probe.case] = await fetched(probe.url);
    }
    // The case the issue cited: the handler base64-encodes its own input into a `data:` URL
    // and reads it back through the same global fetch, so nothing but its own bytes decide the
    // answer.
    const encoded = Buffer.from(event.roundTrip, "utf8").toString("base64");
    const read = await fetch("data:text/plain;base64," + encoded);
    answers.roundTrip = { text: await read.text(), status: read.status };
    return answers;
};
"#;

/// One row: the URL fetched, and what the fetch must answer for it.
struct Probe {
    case: &'static str,
    url: String,
    /// The media type the answer must carry, or `None` for a row that must be refused.
    media_type: Option<&'static str>,
    /// The bytes the body must hold, which are what the row's own expectations are read off.
    bytes: Vec<u8>,
}

impl Probe {
    /// The hex of the bytes this row's body must hold, as the handler reports them.
    fn hex(&self) -> String {
        self.bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Those same bytes read as text, which is the other reading the handler takes of them.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).to_string()
    }
}

/// The UTF-8 bytes of `text`, which is what a row whose body is text carries.
fn bytes_of(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// The table the rule is asserted over.
fn probes() -> Vec<Probe> {
    let base64_of = |text: &str| base64::engine::general_purpose::STANDARD.encode(text);
    vec![
        Probe {
            // The media type the standard states for a URL naming none:
            // "text/plain;charset=US-ASCII".
            case: "a data URL stating no media type at all",
            url: "data:,hello%20world".to_string(),
            media_type: Some("text/plain;charset=US-ASCII"),
            bytes: bytes_of("hello world"),
        },
        Probe {
            case: "a data URL whose base64 body states a media type",
            url: format!("data:text/plain;base64,{}", base64_of("one invocation")),
            media_type: Some("text/plain"),
            bytes: bytes_of("one invocation"),
        },
        Probe {
            case: "a data URL whose media type carries a parameter",
            url: format!(
                "data:text/plain;charset=utf-8;base64,{}",
                base64_of("parameters kept")
            ),
            media_type: Some("text/plain;charset=utf-8"),
            bytes: bytes_of("parameters kept"),
        },
        Probe {
            case: "a data URL of another media type entirely",
            url: format!("data:application/json;base64,{}", base64_of("{\"n\":21}")),
            media_type: Some("application/json"),
            bytes: bytes_of("{\"n\":21}"),
        },
        Probe {
            // The marker is compared case-insensitively, and trailing whitespace before it is
            // stripped, which is the processor's own reading of the media type.
            case: "a data URL spelling the base64 marker in capitals",
            url: format!("data:text/plain;BASE64,{}", base64_of("shouting")),
            media_type: Some("text/plain"),
            bytes: bytes_of("shouting"),
        },
        Probe {
            // A media type is serialised with its essence lower-cased, whatever case the URL
            // spelled it in.
            case: "a data URL spelling its media type in capitals",
            url: format!("data:TEXT/PLAIN;base64,{}", base64_of("case folded")),
            media_type: Some("text/plain"),
            bytes: bytes_of("case folded"),
        },
        Probe {
            case: "a data URL opening with its own parameter and no type",
            url: "data:;charset=utf-8,plain%20parameterised".to_string(),
            media_type: Some("text/plain;charset=utf-8"),
            bytes: bytes_of("plain parameterised"),
        },
        Probe {
            case: "a data URL whose percent-encoded body is UTF-8 beyond ASCII",
            url: "data:text/plain;charset=utf-8,%E2%9C%93%20done".to_string(),
            media_type: Some("text/plain;charset=utf-8"),
            bytes: bytes_of("✓ done"),
        },
        Probe {
            case: "a data URL carrying binary bytes no text spells",
            url: format!(
                "data:application/octet-stream;base64,{}",
                base64::engine::general_purpose::STANDARD.encode([0u8, 1, 2, 250, 251, 255])
            ),
            media_type: Some("application/octet-stream"),
            bytes: vec![0, 1, 2, 250, 251, 255],
        },
        Probe {
            case: "a data URL carrying no bytes at all",
            url: "data:text/plain;base64,".to_string(),
            media_type: Some("text/plain"),
            bytes: Vec::new(),
        },
        Probe {
            // "about:blank" is the empty document, under the type the standard states for it.
            case: "the empty document of the about scheme",
            url: "about:blank".to_string(),
            media_type: Some("text/html;charset=utf-8"),
            bytes: Vec::new(),
        },
        Probe {
            // A URL of a scheme this runtime reads nothing from is a network error, which is
            // the rejection `fetch` words for every request that could not be made.
            case: "a scheme this runtime reads nothing from",
            url: "ftp://example.invalid/held".to_string(),
            media_type: None,
            bytes: Vec::new(),
        },
        Probe {
            // A data URL with no comma at all names no body: the data-URL processor fails, so
            // the fetch is the same network error.
            case: "a data URL carrying no comma",
            url: "data:text/plain".to_string(),
            media_type: None,
            bytes: Vec::new(),
        },
    ]
}

/// RULE: the global `fetch` of a managed Node.js runtime reads the schemes that carry their own
/// data in process — the `data:` URL's own bytes under the media type it states, and
/// `about:blank` as the empty document — and leaves a scheme it reads nothing from a network
/// error.
#[tokio::test]
async fn a_node_handlers_global_fetch_reads_the_schemes_that_carry_their_own_data() {
    let router = router();
    let (status, _headers, created) = lambda(
        &router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(HANDLER)),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected HTTP 201 from CreateFunction, got {status} ({created})"
    );
    await_active(&router, FUNCTION).await;

    let probes = probes();
    let round_trip = "the text a handler encoded into a data URL itself";
    let event = json!({
        "probes": probes
            .iter()
            .map(|probe| json!({ "case": probe.case, "url": probe.url }))
            .collect::<Vec<Value>>(),
        "roundTrip": round_trip,
    });

    let (status, headers, answers) = lambda(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from Invoke, got {status} ({answers})"
    );
    assert!(
        headers.get("x-amz-function-error").is_none(),
        "expected the run to answer, got the function error {:?} with {answers}",
        headers.get("x-amz-function-error")
    );

    for probe in &probes {
        let held = &answers[probe.case];
        match probe.media_type {
            Some(media_type) => {
                let expected = json!({
                    "status": 200,
                    "ok": true,
                    "type": media_type,
                    "text": probe.text(),
                    "hex": probe.hex(),
                });
                assert_eq!(
                    held, &expected,
                    "case {:?}: expected {expected}, got {held}",
                    probe.case
                );
            }
            None => {
                let failed = held["failed"].as_str();
                assert_eq!(
                    failed,
                    Some("TypeError: fetch failed"),
                    "case {:?}: expected the network-error rejection, got {held}",
                    probe.case
                );
            }
        }
    }

    let round_tripped = &answers["roundTrip"];
    assert_eq!(
        round_tripped,
        &json!({ "text": round_trip, "status": 200 }),
        "case the text a handler encoded itself: expected it read back whole, got \
         {round_tripped}"
    );
}
