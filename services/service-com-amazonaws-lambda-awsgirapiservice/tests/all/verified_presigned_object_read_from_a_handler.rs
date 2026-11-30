// SPDX-License-Identifier: CC0-1.0

//! A presigned object read fetched from INSIDE a running function by the runtime's OWN HTTP
//! client, on an emulator that VERIFIES request signatures.
//!
//! RULE: a presigned URL carries its credential among its own query parameters, and WHERE a
//! credential travels is a protocol concern rather than a property of the operation it
//! addresses or of the client that fetches it — so a presigned read whose signature verifies
//! under the named key's secret, fetched inside the window it asks for, is served the answer
//! the addressed operation gives (the object's exact bytes with its stored media type, and that
//! operation's own `NoSuchKey` for a key the bucket does not hold), whichever HTTP client in
//! the function reads it; a signature that does not verify is refused HTTP 403
//! `SignatureDoesNotMatch`, a credential naming a key this emulator issued nothing for
//! `InvalidAccessKeyId`, and a window that has passed `AccessDenied` — each with the fixed
//! sentence S3 words that one condition in, so a caller can tell the three apart.
//!
//! Handing a presigned URL to code that holds no credential of its own is the documented way
//! to give a handler object access, so the function below carries no object permission at all:
//! the URL is what grants the read.
//!
//! Two tables span what the rule generalises over. The CLIENT table varies which HTTP client
//! inside the function reads the URL — a `python3.12` handler using `http.client`, a
//! `nodejs22.x` handler using `node:https`, and the same runtime's global `fetch` — crossed
//! with the stored object (how many segments its key has, and which media type it was stored
//! under). The CREDENTIAL table varies what the URL's own credential says: a signature that
//! verifies, one character of that signature altered, a credential naming a key this emulator
//! never issued, a window that has already passed, a URL signed for another method, and a URL
//! that verifies for a key the bucket does not hold.
//!
//! Every signature a row carries is computed HERE, by this suite's own reading of the published
//! derivation ([`string_to_sign`]) — the client's half of it — so what is driven is a URL a
//! client's signer and this emulator both compute the same signature for.
//!
//! The suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]), and it drives the router
//! with request authentication ON, so the presigned URL a handler follows is verified exactly
//! as the same URL fetched from outside this process is.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The base URL this emulator is reached at — the endpoint a presigned URL of it is minted
/// against, which names no service of its own.
const BASE: &str = "https://127.0.0.1:9297";

/// The Region every signed call below is signed for.
const REGION: &str = "us-east-1";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. It carries no
/// object permission: the presigned URL is what grants the read.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// Where `CreateFunction`, the configuration read and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The bucket every row of this suite addresses.
const BUCKET: &str = "presigned-handler-reads";

/// A key the bucket never holds, which one row's URL verifies for.
const ABSENT_KEY: &str = "never-stored.txt";

/// The code and the fixed sentence S3 answers a signature that did not verify. Spelled out
/// here rather than imported, so a wording regression fails this suite.
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";
/// See [`SIGNATURE_MISMATCH_CODE`].
const SIGNATURE_MISMATCH_MESSAGE: &str =
    "The request signature we calculated does not match the signature you provided. Check your \
     key and signing method.";

/// The code and sentence a credential naming a key this emulator holds nothing for is refused
/// with.
const UNKNOWN_KEY_CODE: &str = "InvalidAccessKeyId";
/// See [`UNKNOWN_KEY_CODE`].
const UNKNOWN_KEY_MESSAGE: &str = "The AWS Access Key Id you provided does not exist in our records.";

/// The code and sentence a URL whose window has passed is refused with.
const EXPIRED_CODE: &str = "AccessDenied";
/// See [`EXPIRED_CODE`].
const EXPIRED_MESSAGE: &str = "Request has expired";

/// The code and sentence a read of a key the bucket does not hold answers.
const NO_SUCH_KEY_CODE: &str = "NoSuchKey";
/// See [`NO_SUCH_KEY_CODE`].
const NO_SUCH_KEY_MESSAGE: &str = "The specified key does not exist.";

/// An access key id this emulator never issued.
const UNISSUED_ACCESS_KEY_ID: &str = "AKIDNOTISSUEDBYTHISEMULATOR";

/// How long this suite waits for a function to report `Active` — the transition the CLOCK owes
/// — and how often it looks again. Generous, so a loaded host delays the setup instead of
/// deciding the outcome; the wait is on that CONDITION rather than on a span.
const ACTIVE_BUDGET: Duration = Duration::from_secs(60);
/// See [`ACTIVE_BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// A window open for far longer than this suite can take to send its requests, so no row's
/// answer depends on how fast the host runs.
const OPEN_WINDOW: Duration = Duration::from_secs(60 * 60);

/// How far in the PAST the one expired row's window ended.
const CLOSED_WINDOW: Duration = Duration::from_secs(60 * 60);

/// The objects this suite stores, each as (case, key, bytes, media type): the rows differ in
/// how many segments the key has and in the media type the object was stored under, which is
/// the one a served read reports.
const STORED: [(&str, &str, &str, &str); 2] = [
    (
        "a key of one segment, stored as text",
        "object.txt",
        "the bytes a presigned GET answers",
        "text/plain",
    ),
    (
        "a key of several segments, stored as json",
        "fetch/2026/report.json",
        "{\"report\": \"nested\"}",
        "application/json",
    ),
];

/// The `python3.12` handler: it fetches the URL it is handed with the standard library's own
/// HTTP client and reports what came back.
///
/// Nothing here synthesises an answer: every field reported is read off the response the client
/// handed the handler.
const PYTHON_HANDLER: &str = r#"
import http.client
from urllib.parse import urlsplit


def lambda_handler(event, context):
    address = urlsplit(event["url"])
    target = address.path
    if address.query:
        target = "%s?%s" % (target, address.query)
    connection = http.client.HTTPSConnection(address.netloc)
    try:
        connection.request("GET", target)
        answered = connection.getresponse()
        body = answered.read()
        return {
            "status": answered.status,
            "contentType": answered.getheader("content-type"),
            "body": body.decode("utf-8"),
        }
    except Exception as error:
        return {"failed": str(error)}
    finally:
        connection.close()
"#;

/// The `nodejs22.x` handler that fetches with the `node:https` client.
const NODE_HTTPS_HANDLER: &str = r#"
'use strict';

const https = require('https');

exports.handler = async (event) => new Promise((resolve) => {
    const sending = https.get(event.url, (response) => {
        let text = '';
        response.setEncoding('utf8');
        response.on('data', (chunk) => { text += chunk; });
        response.on('end', () => resolve({
            status: response.statusCode,
            contentType: response.headers['content-type'] || null,
            body: text,
        }));
    });
    sending.on('error', (error) => resolve({ failed: String(error && error.message) }));
});
"#;

/// The `nodejs22.x` handler that fetches with the runtime's GLOBAL fetch.
const NODE_FETCH_HANDLER: &str = r#"
'use strict';

exports.handler = async (event) => {
    try {
        const response = await fetch(event.url);
        return {
            status: response.status,
            ok: response.ok,
            contentType: response.headers.get('content-type'),
            body: await response.text(),
        };
    } catch (error) {
        return { failed: String(error && error.message) };
    }
};
"#;

/// What a dispatched request answered.
struct Answered {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answered {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn summary(&self) -> String {
        format!("{} {}", self.status, String::from_utf8_lossy(&self.body))
    }
}

/// AWS Lambda and Amazon S3 over ONE shared engine, as `core/router/src/lib.rs` mounts them,
/// on a router that VERIFIES every request signature and is reached at [`BASE`]: a handler's
/// own outbound request is carried back into this same router, so the bytes it reads are the
/// bytes this suite stored and the credential its URL carries is verified there.
fn authenticating_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(BASE).expect("the test base URL must parse"),
    );
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(engine),
    ));
    router
}

/// The key pair this emulator process publishes: the credential a client signs with, the one
/// this emulator verifies against, and the one a presigned URL below is signed with.
fn published_keys() -> (String, String) {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    (keys.access_key_id.clone(), keys.secret_access_key.clone())
}

/// One request SigV4-signed with those keys for `signing_name`, by the workspace's own signer.
async fn signed(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    content_type: Option<&str>,
    payload: Vec<u8>,
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("{BASE}{uri}"));
    if let Some(content_type) = content_type {
        builder = builder.header("content-type", content_type);
    }
    let mut request = builder.body(payload).expect("the test request must build");
    let (key_id, secret) = published_keys();
    ::service_common::in_process_sigv4::sign_in_process_request_as(
        &mut request,
        signing_name,
        REGION,
        &key_id,
        &secret,
    )
    .await
    .expect("the test request must sign");
    let (parts, body) = request.into_parts();
    let response = router
        .dispatch(http::Request::from_parts(parts, bytes::Bytes::from(body)))
        .await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// One signed CONTROL-plane call to AWS Lambda.
async fn control(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answered {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    signed(router, "lambda", method, uri, Some("application/json"), payload).await
}

/// One signed call to Amazon S3's REST surface, path-style on this emulator's own endpoint.
async fn object_store(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    content_type: Option<&str>,
    payload: &[u8],
) -> Answered {
    signed(router, "s3", method, uri, content_type, payload.to_vec()).await
}

/// The characters a path keeps as they are: the unreserved set plus the `/` separator, which is
/// how a client writes a key into a URL.
const PATH_ENCODE_SET: &::percent_encoding::AsciiSet = &::percent_encoding::NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The characters a query parameter's value keeps: the unreserved set alone, so the `+`, `/`
/// and `=` of a base64 signature all travel percent-encoded.
const QUERY_ENCODE_SET: &::percent_encoding::AsciiSet = &PATH_ENCODE_SET.add(b'/');

/// `text` percent-encoded as a path.
fn encoded_path(text: &str) -> String {
    ::percent_encoding::utf8_percent_encode(text, PATH_ENCODE_SET).to_string()
}

/// `text` percent-encoded as a query parameter's value.
fn encoded_value(text: &str) -> String {
    ::percent_encoding::utf8_percent_encode(text, QUERY_ENCODE_SET).to_string()
}

/// The string the signature of a presigned request covers: "HTTP-VERB + "\n" + Content-MD5 +
/// "\n" + Content-Type + "\n" + Expires + "\n" + CanonicalizedAmzHeaders +
/// CanonicalizedResource" (Amazon S3 API Reference, *REST Authentication*), with the `Expires`
/// of a query credential standing in for the `Date` a header-signed request carries.
///
/// A fetch of such a URL sends no `Content-MD5`, no `Content-Type` and no `x-amz-` header, so
/// those lines are empty; `resource` is the path-style address the URL names.
fn string_to_sign(method: &str, resource: &str, expires: u64) -> String {
    format!("{method}\n\n\n{expires}\n{resource}")
}

/// The signature `string_to_sign` has under `secret`: "the HMAC-SHA1 of the UTF-8 encoding of
/// the StringToSign, base64-encoded" (same section).
fn signature_for(secret: &str, string_to_sign: &str) -> String {
    use ::hmac::Mac as _;

    let mut mac = <::hmac::Hmac<::sha1::Sha1> as ::hmac::Mac>::new_from_slice(secret.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(string_to_sign.as_bytes());
    ::base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

/// One presigned URL in this presentation: the credential trio appended to [`BASE`] and the
/// object's path-style address, which is also the resource the signature names.
struct Presigned {
    /// The URL a client hands out.
    url: String,
    /// The signature it carries, so a row can alter it.
    signature: String,
}

/// The URL for `method` on `key`, signed with `signer` (an access key id and the secret the
/// signature is computed under) and valid until `expires` seconds past the epoch.
fn presigned(signer: (&str, &str), method: &str, key: &str, expires: u64) -> Presigned {
    let (access_key_id, secret) = signer;
    let resource = format!("/{BUCKET}/{}", encoded_path(key));
    let signature = signature_for(secret, &string_to_sign(method, &resource, expires));
    let url = format!(
        "{BASE}{resource}?AWSAccessKeyId={}&Signature={}&Expires={expires}",
        encoded_value(access_key_id),
        encoded_value(&signature),
    );
    Presigned { url, signature }
}

/// `presigned`'s URL with its signature replaced by `signature`, which is how a row drives a
/// URL whose signature does not verify. Every other query pair is left byte-identical.
fn with_signature(presigned: &Presigned, signature: &str) -> String {
    presigned.url.replace(
        &format!("Signature={}", encoded_value(&presigned.signature)),
        &format!("Signature={}", encoded_value(signature)),
    )
}

/// `signature` with its first character altered, as a client tampering with a handed-out URL
/// does. The replacement always differs from the character it replaces.
fn tampered(signature: &str) -> String {
    let mut characters: Vec<char> = signature.chars().collect();
    characters[0] = match characters[0] {
        'A' => 'B',
        _ => 'A',
    };
    characters.into_iter().collect()
}

/// The instant a window runs to, `ahead` past this clock.
fn window_until(ahead: Duration) -> u64 {
    (SystemTime::now() + ahead)
        .duration_since(UNIX_EPOCH)
        .expect("the clock must be after the epoch")
        .as_secs()
}

/// The instant a window ended, `behind` before this clock.
fn window_ended(behind: Duration) -> u64 {
    SystemTime::now()
        .checked_sub(behind)
        .expect("the clock must be well past the epoch")
        .duration_since(UNIX_EPOCH)
        .expect("the clock must be after the epoch")
        .as_secs()
}

/// The text of the first `<tag>` element of an XML body, or `None` for a body carrying none —
/// which is how a row reads the `<Code>` and `<Message>` of S3's error document.
fn element(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// Create the bucket and store every object of [`STORED`] under its own media type, through
/// Amazon S3's own signed API.
async fn given_objects(router: &MultiServiceRouter) {
    let created = object_store(router, "PUT", &format!("/{BUCKET}"), None, b"").await;
    assert_eq!(
        created.status,
        200,
        "setup: the bucket must be created, got {}",
        created.summary()
    );
    for (case, key, body, media_type) in STORED {
        let stored = object_store(
            router,
            "PUT",
            &format!("/{BUCKET}/{}", encoded_path(key)),
            Some(media_type),
            body.as_bytes(),
        )
        .await;
        assert_eq!(
            stored.status,
            200,
            "setup {case:?}: the object must be stored, got {}",
            stored.summary()
        );
    }
}

/// One in-function HTTP client under test: the function that holds it, and the package it runs.
struct Client {
    case: &'static str,
    name: &'static str,
    runtime: &'static str,
    handler: &'static str,
    package: Vec<u8>,
}

/// The three clients a handler reads a presigned URL with. Each one is a real client of the
/// runtime it belongs to, so what the rows span is the client rather than one wrapper.
fn clients() -> Vec<Client> {
    vec![
        Client {
            case: "a python3.12 handler using http.client.HTTPSConnection",
            name: "presigned-reader-http-client",
            runtime: "python3.12",
            handler: "lambda_function.lambda_handler",
            package: crate::synchronous_invoke_run::package(PYTHON_HANDLER),
        },
        Client {
            case: "a nodejs22.x handler using node:https get",
            name: "presigned-reader-node-https",
            runtime: "nodejs22.x",
            handler: "index.handler",
            package: crate::node_invoke_run::package(&[("index.js", NODE_HTTPS_HANDLER)]),
        },
        Client {
            case: "a nodejs22.x handler using the global fetch",
            name: "presigned-reader-global-fetch",
            runtime: "nodejs22.x",
            handler: "index.handler",
            package: crate::node_invoke_run::package(&[("index.js", NODE_FETCH_HANDLER)]),
        },
    ]
}

/// Create the function `client` describes.
async fn given_function(router: &MultiServiceRouter, client: &Client) {
    let created = control(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": client.name,
            "Role": ROLE,
            "Runtime": client.runtime,
            "Handler": client.handler,
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(&client.package),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {:?}: expected HTTP 201 from CreateFunction, got {}",
        client.case,
        created.summary()
    );
}

/// Wait until Lambda reports `name` `Active`, looking again until the generous deadline passes
/// — which is what a client's own waiter does, because a function cannot be invoked before the
/// state the clock owes has arrived.
async fn await_active(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVE_BUDGET;
    loop {
        let reported = control(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            reported.status,
            200,
            "case {case:?}: expected Lambda to hold the function, got {}",
            reported.summary()
        );
        if reported.json()["State"] == json!("Active") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the function never became Active: {}",
            reported.summary()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Invoke `name` with the URL `url` and answer the document the handler returned.
async fn fetched_by(router: &MultiServiceRouter, case: &str, name: &str, url: &str) -> Value {
    let answered = control(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        &json!({ "url": url }),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from Invoke, got {}",
        answered.summary()
    );
    assert_eq!(
        answered.headers.get("x-amz-function-error"),
        None,
        "case {case:?}: the handler must not fault, got {}",
        answered.summary()
    );
    let reported = answered.json();
    assert_eq!(
        reported.get("failed"),
        None,
        "case {case:?}: the fetch must reach this emulator, got {reported}"
    );
    reported
}

/// The body the handler reported reading.
fn read_body(case: &str, reported: &Value) -> String {
    reported
        .get("body")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the handler to report the bytes it read: {reported}")
        })
}

/// A presigned read whose signature verifies is served the object's own bytes and stored media
/// type to EVERY in-function HTTP client — the credential travels in the query, which is no
/// property of the client reading it.
#[tokio::test]
async fn every_in_function_http_client_reads_a_verified_presigned_object() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    given_objects(&router).await;

    let clients = clients();
    // Created together, so the provisioning window every one of them owes runs once.
    for client in &clients {
        given_function(&router, client).await;
    }

    let (access_key_id, secret) = published_keys();
    let signer = (access_key_id.as_str(), secret.as_str());
    let until = window_until(OPEN_WINDOW);
    for client in &clients {
        await_active(&router, client.case, client.name).await;
        for (stored, key, body, media_type) in STORED {
            let case = format!("{}: {stored}", client.case);
            let url = presigned(signer, "GET", key, until).url;
            let reported = fetched_by(&router, &case, client.name, &url).await;
            assert_eq!(
                reported.get("status").and_then(Value::as_u64),
                Some(200),
                "case {case:?}: a presigned read inside its window must serve the object, got \
                 {reported}"
            );
            assert_eq!(
                read_body(&case, &reported),
                body,
                "case {case:?}: expected the stored bytes, got {reported}"
            );
            assert_eq!(
                reported.get("contentType").and_then(Value::as_str),
                Some(media_type),
                "case {case:?}: expected the object's stored media type, got {reported}"
            );
        }
    }

    // The bytes the handlers read are the object store's own: the same reads through that
    // service's own signed API answer the same bytes, so nothing above was synthesised.
    for (case, key, body, _) in STORED {
        let read = object_store(
            &router,
            "GET",
            &format!("/{BUCKET}/{}", encoded_path(key)),
            None,
            b"",
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the stored object must be readable, got {}",
            read.summary()
        );
        assert_eq!(
            String::from_utf8_lossy(&read.body),
            body,
            "case {case:?}: expected the stored bytes from the store's own read"
        );
    }
}

/// One credential a presigned URL carries, and what the fetch of it must answer.
struct Row {
    case: &'static str,
    url: String,
    status: u64,
    /// The bytes the fetch must answer, for a row that is served.
    body: Option<&'static str>,
    /// The `<Code>` and `<Message>` the answer must carry, for a row that is refused.
    refusal: Option<(&'static str, &'static str)>,
}

/// The credential table: what each row's URL says, and what that earns it.
fn rows(signer: (&str, &str)) -> Vec<Row> {
    let (_, secret) = signer;
    let until = window_until(OPEN_WINDOW);
    let (served_key, served_body) = (STORED[0].1, STORED[0].2);
    let verifying = presigned(signer, "GET", served_key, until);
    let signed_for_a_put = presigned(signer, "PUT", served_key, until);
    let unissued = presigned((UNISSUED_ACCESS_KEY_ID, secret), "GET", served_key, until);
    let closed = presigned(signer, "GET", served_key, window_ended(CLOSED_WINDOW));
    let absent = presigned(signer, "GET", ABSENT_KEY, until);
    vec![
        Row {
            case: "a signature that verifies, inside the window it asks for",
            url: verifying.url.clone(),
            status: 200,
            body: Some(served_body),
            refusal: None,
        },
        Row {
            case: "one character of that signature altered",
            url: with_signature(&verifying, &tampered(&verifying.signature)),
            status: 403,
            body: None,
            refusal: Some((SIGNATURE_MISMATCH_CODE, SIGNATURE_MISMATCH_MESSAGE)),
        },
        Row {
            case: "a URL signed for another method than the one it is fetched with",
            url: signed_for_a_put.url,
            status: 403,
            body: None,
            refusal: Some((SIGNATURE_MISMATCH_CODE, SIGNATURE_MISMATCH_MESSAGE)),
        },
        Row {
            case: "a credential naming a key this emulator never issued",
            url: unissued.url,
            status: 403,
            body: None,
            refusal: Some((UNKNOWN_KEY_CODE, UNKNOWN_KEY_MESSAGE)),
        },
        Row {
            case: "a window that has already passed",
            url: closed.url,
            status: 403,
            body: None,
            refusal: Some((EXPIRED_CODE, EXPIRED_MESSAGE)),
        },
        Row {
            case: "a URL that verifies for a key the bucket does not hold",
            url: absent.url,
            status: 404,
            body: None,
            refusal: Some((NO_SUCH_KEY_CODE, NO_SUCH_KEY_MESSAGE)),
        },
    ]
}

/// What a presigned read is served or refused with is decided by the CREDENTIAL its URL
/// carries, and the handler reads that decision itself: the object for a signature that
/// verifies inside its window, and each of S3's own codes and sentences for the conditions that
/// refuse one.
#[tokio::test]
async fn a_presigned_read_from_a_handler_is_judged_by_the_credential_it_carries() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    given_objects(&router).await;

    let client = Client {
        case: "the credential table",
        name: "presigned-credential-reader",
        runtime: "nodejs22.x",
        handler: "index.handler",
        package: crate::node_invoke_run::package(&[("index.js", NODE_FETCH_HANDLER)]),
    };
    given_function(&router, &client).await;
    await_active(&router, client.case, client.name).await;

    let (access_key_id, secret) = published_keys();
    for row in rows((access_key_id.as_str(), secret.as_str())) {
        let case = row.case;
        let reported = fetched_by(&router, case, client.name, &row.url).await;
        assert_eq!(
            reported.get("status").and_then(Value::as_u64),
            Some(row.status),
            "case {case:?}: expected the status this credential earns, got {reported}"
        );
        let body = read_body(case, &reported);
        if let Some(expected) = row.body {
            assert_eq!(
                body, expected,
                "case {case:?}: expected the stored bytes, got {reported}"
            );
        }
        if let Some((code, message)) = row.refusal {
            assert_eq!(
                element(&body, "Code").as_deref(),
                Some(code),
                "case {case:?}: expected the code a client branches on, got {body:?}"
            );
            assert_eq!(
                element(&body, "Message").as_deref(),
                Some(message),
                "case {case:?}: expected the sentence S3 words this condition in, got {body:?}"
            );
            assert_ne!(
                body, served_bytes(),
                "case {case:?}: a refused read serves no stored byte"
            );
        }
    }
}

/// The bytes a served row answers, which no refused row may carry.
fn served_bytes() -> String {
    STORED[0].2.to_string()
}
