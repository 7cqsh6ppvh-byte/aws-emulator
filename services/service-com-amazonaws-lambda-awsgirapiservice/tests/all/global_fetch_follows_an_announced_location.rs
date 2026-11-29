// SPDX-License-Identifier: CC0-1.0

//! The WHATWG `fetch` a managed node runtime defines as a GLOBAL, used to follow an address
//! this service ANNOUNCED for a caller to download later — end to end over the wire, on an
//! emulator that verifies request signatures.
//!
//! RULE: a managed node 18-or-later runtime defines the fetch API (`fetch` and the
//! `Request`/`Response`/`Headers` types it works in) on the global object before a handler's
//! first module is evaluated, and that global is a REAL request client, so a handler that
//! fetches an address this emulator announced for a later download reads back the serving
//! answer itself — its status, its headers and exactly the bytes the store holds — and an
//! address the front door refuses comes back as that refusal rather than as a missing API.
//! Every such address is therefore one this emulator answers on: it is reached on its own
//! endpoint alone, and no production AWS hostname resolves to it.
//!
//! The rows differ along what the rule generalises over: WHICH operation announced the address
//! (`PublishLayerVersion`, `GetLayerVersion`, `GetLayerVersionByArn`, `GetFunction`), WHICH
//! store the object is held in (a layer version's archive, a function's deployment package),
//! which layer and which VERSION of it is addressed — the newest among them — the size of the
//! object, and whether the handler passes the address as a string or as a `Request` object.
//! Beside them: the same address with one digit of its signature rewritten, which the front
//! door refuses, and the address of an object the store no longer holds, which the download
//! plane answers as the object it does not hold. A second table drives one of those fetches on
//! every managed node runtime, because the global belongs to the release rather than to one
//! identifier.
//!
//! The suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]), and it drives the
//! `MultiServiceRouter` with request authentication ON — the `--auth on` path a developer runs
//! the emulator on — so the presigned address a handler follows is verified exactly as the same
//! address fetched from outside this process is.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The base URL this emulator is reached at, which every announced address leads back to: the
/// loopback address a customer of the emulator dials, carrying the port it is bound on.
const BASE: &str = "https://127.0.0.1:9297";

/// The authority every request below is addressed to, which is that base URL's own.
const AUTHORITY: &str = "127.0.0.1:9297";

/// The Region every call is signed for.
const REGION: &str = "us-east-1";

/// The signing name the emulator verifies a request to this service under.
const SIGNING_NAME: &str = "lambda";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// Where `CreateFunction`, `GetFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the layer operations are bound.
const LAYERS_URI: &str = "/2018-10-31/layers";

/// The `Runtime` the first table's function carries: one managed node release, whose global
/// surface is what supplies the client under test.
const RUNTIME: &str = "nodejs22.x";

/// Every managed node runtime identifier of the model's `Runtime` enum
/// (`smithy_query(query="shape", shape="Runtime")`), each of which is a Node 18-or-later
/// release and so defines the fetch API as a global.
const MANAGED_NODE_RUNTIMES: &[&str] = &["nodejs18.x", "nodejs20.x", "nodejs22.x", "nodejs24.x"];

/// The query field a presigned address carries its signature in.
const SIGNATURE_FIELD: &str = "X-Amz-Signature";

/// The media type the download plane serves these objects under: both stores hold .zip
/// archives.
const ARCHIVE_MEDIA_TYPE: &str = "application/zip";

/// How long this suite waits for a function to become `Active`, and how often it looks again:
/// the transition is owed by the CLOCK, so the wait is for that CONDITION and the deadline is
/// generous — a loaded host may take far longer than an idle one.
const ACTIVE_BUDGET: Duration = Duration::from_secs(60);

/// How often that wait looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler: it reads the fetch API off its own global object at MODULE scope, fetches the
/// address it is handed with that global — as a string, or as a `Request` carrying headers —
/// and reports what came back off the `Response` it was given.
///
/// Nothing here synthesises an answer: every field reported is read off the response object the
/// client handed the handler, and the bytes are the ones it read.
const HANDLER_SOURCE: &str = r#"
'use strict';

// At MODULE scope: a runtime that defined these only later would report 'undefined' here.
const atModuleScope = {
    fetch: typeof fetch,
    Request: typeof Request,
    Response: typeof Response,
    Headers: typeof Headers,
};

exports.handler = async (event) => {
    const reported = { globals: atModuleScope };
    if (typeof fetch !== 'function') {
        return reported;
    }
    let response;
    try {
        response = event.viaRequestObject
            ? await fetch(new Request(event.url, {
                method: 'GET',
                headers: new Headers({ accept: '*/*' }),
            }))
            : await fetch(event.url);
    } catch (error) {
        reported.failed = String(error && error.message);
        reported.cause = String(error && error.cause && error.cause.message);
        return reported;
    }
    const bytes = Buffer.from(await response.arrayBuffer());
    reported.isResponse = response instanceof Response;
    reported.status = response.status;
    reported.ok = response.ok;
    reported.contentType = response.headers.get('content-type');
    reported.contentLength = response.headers.get('content-length');
    reported.answeredFor = response.url;
    reported.length = bytes.length;
    reported.bodyBase64 = bytes.toString('base64');
    return reported;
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

/// This service on its own engine, on a router that VERIFIES every request signature and is
/// reached at [`BASE`] — the endpoint every address it announces has to lead back to.
fn authenticating_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(BASE).expect("the test base URL must parse"),
    );
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// The keys this emulator process publishes, which a caller signs with and the emulator
/// verifies against.
fn published_keys() -> (String, String) {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    (keys.access_key_id.clone(), keys.secret_access_key.clone())
}

/// One CONTROL-plane call, SigV4-signed with those keys by the workspace's own signer.
async fn control(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answered {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{AUTHORITY}{uri}"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("the test request must build");
    let (key_id, secret) = published_keys();
    ::service_common::in_process_sigv4::sign_in_process_request_as(
        &mut request,
        SIGNING_NAME,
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

/// Archive bytes of a given length, differing per `seed` so two objects never carry the same
/// content.
fn object_bytes(seed: usize, length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| u8::try_from((index * 7 + seed * 53 + 11) % 251).unwrap_or_default())
        .collect()
}

/// A base64 blob member, as `restJson1` carries one in a JSON body.
fn blob(bytes: &[u8]) -> Value {
    Value::String(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// The member of an answer at `pointer`, as the answered string.
fn member(case: &str, answered: &Answered, pointer: &str) -> String {
    answered
        .json()
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a string at {pointer}, got {}",
                answered.summary()
            )
        })
}

/// Percent-encode the characters an ARN carries that a query string would otherwise read as
/// structure.
fn encoded(value: &str) -> String {
    value.replace('%', "%25").replace(':', "%3A")
}

/// `url` with the first digit of its signature rewritten: still a hex signature of the same
/// width, and not the signature of this address. Every other query pair is left
/// byte-identical, so the only thing that differs from the announced address is the signature.
fn tampered_signature(url: &str) -> String {
    let (before, query) = url.split_once('?').unwrap_or((url, ""));
    let rewritten: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((field, value)) if field == SIGNATURE_FIELD => {
                let mut digits = value.chars();
                let first = digits.next().unwrap_or('0');
                let flipped = if first == '0' { '1' } else { '0' };
                format!("{field}={flipped}{}", digits.as_str())
            }
            _ => pair.to_string(),
        })
        .collect();
    format!("{before}?{}", rewritten.join("&"))
}

/// Create the node function `name` out of [`HANDLER_SOURCE`] and wait until Lambda reports it
/// `Active` — which is what a client's own waiter does, because a function cannot be invoked
/// until the state the clock owes has arrived.
async fn given_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    runtime: &str,
    package: &[u8],
) {
    let created = control(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": runtime,
            "Handler": "index.handler",
            "Timeout": 60,
            "Code": { "ZipFile": blob(package) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected HTTP 201 from CreateFunction, got {}",
        created.summary()
    );
}

/// Wait until Lambda reports `name` `Active`, looking again until the generous deadline passes.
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

/// Invoke `name` with the address `url`, and answer the document the handler returned.
async fn fetched_by(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    url: &str,
    via_request_object: bool,
) -> Value {
    let answered = control(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        &json!({ "url": url, "viaRequestObject": via_request_object }),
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
    for (global, kind) in [
        ("fetch", "function"),
        ("Request", "function"),
        ("Response", "function"),
        ("Headers", "function"),
    ] {
        assert_eq!(
            reported["globals"][global],
            json!(kind),
            "case {case:?}: expected the {global} global to be a {kind} at module scope, got {}",
            reported["globals"][global]
        );
    }
    reported
}

/// The bytes the handler reported reading, decoded.
fn read_bytes(case: &str, reported: &Value) -> Vec<u8> {
    let encoded = reported["bodyBase64"].as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected the handler to report the bytes it read, got {reported}")
    });
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap_or_else(|_| panic!("case {case:?}: the reported bytes must decode: {reported}"))
}

/// One announced address under test: how it was announced, the address itself, the bytes the
/// store holds for the object it names, and how the handler passes it to `fetch`.
struct Row {
    case: &'static str,
    url: String,
    bytes: Vec<u8>,
    via_request_object: bool,
}

/// Publish two versions of one layer, a version of a second layer and the function's own
/// deployment package, and answer the address each read announces for them.
async fn announced(router: &MultiServiceRouter, function: &str, package: &[u8]) -> Vec<Row> {
    let first = object_bytes(1, 333);
    let second = object_bytes(2, 512);
    let other = object_bytes(3, 64);

    let published = control(
        router,
        "POST",
        &format!("{LAYERS_URI}/global-fetch-layer/versions"),
        &json!({ "Content": { "ZipFile": blob(&first) } }),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "PublishLayerVersion must succeed, got {}",
        published.summary()
    );
    let published_location = member("the published archive", &published, "/Content/Location");

    let republished = control(
        router,
        "POST",
        &format!("{LAYERS_URI}/global-fetch-layer/versions"),
        &json!({ "Content": { "ZipFile": blob(&second) } }),
    )
    .await;
    assert_eq!(
        republished.status,
        201,
        "the second PublishLayerVersion must succeed, got {}",
        republished.summary()
    );
    let newest = republished.json()["Version"].as_i64().unwrap_or_default();
    let newest_arn = member("the newest version", &republished, "/LayerVersionArn");

    let read_first = control(
        router,
        "GET",
        &format!("{LAYERS_URI}/global-fetch-layer/versions/1"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read_first.status,
        200,
        "GetLayerVersion must succeed, got {}",
        read_first.summary()
    );
    let read_newest = control(
        router,
        "GET",
        &format!("{LAYERS_URI}/global-fetch-layer/versions/{newest}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read_newest.status,
        200,
        "GetLayerVersion of the newest version must succeed, got {}",
        read_newest.summary()
    );
    let by_arn = control(
        router,
        "GET",
        &format!(
            "{LAYERS_URI}?find=LayerVersion&Arn={}",
            encoded(&newest_arn)
        ),
        &Value::Null,
    )
    .await;
    assert_eq!(
        by_arn.status,
        200,
        "GetLayerVersionByArn must succeed, got {}",
        by_arn.summary()
    );

    let other_published = control(
        router,
        "POST",
        &format!("{LAYERS_URI}/global-fetch-other-layer/versions"),
        &json!({ "Content": { "ZipFile": blob(&other) } }),
    )
    .await;
    assert_eq!(
        other_published.status,
        201,
        "the other layer's PublishLayerVersion must succeed, got {}",
        other_published.summary()
    );

    let read_function = control(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{function}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read_function.status,
        200,
        "GetFunction must succeed, got {}",
        read_function.summary()
    );

    vec![
        Row {
            case: "the location PublishLayerVersion announced for the archive it stored",
            url: published_location,
            bytes: first.clone(),
            via_request_object: false,
        },
        Row {
            case: "the same version's location, announced by GetLayerVersion",
            url: member("the first version", &read_first, "/Content/Location"),
            bytes: first,
            via_request_object: true,
        },
        Row {
            case: "the NEWEST version's location, announced by GetLayerVersion",
            url: member("the newest version", &read_newest, "/Content/Location"),
            bytes: second.clone(),
            via_request_object: false,
        },
        Row {
            case: "the newest version's location, announced by GetLayerVersionByArn",
            url: member("by arn", &by_arn, "/Content/Location"),
            bytes: second,
            via_request_object: true,
        },
        Row {
            case: "another layer's own version, whose archive is a different size",
            url: member("the other layer", &other_published, "/Content/Location"),
            bytes: other,
            via_request_object: false,
        },
        Row {
            case: "a function's deployment package, announced by GetFunction",
            url: member("the package", &read_function, "/Code/Location"),
            bytes: package.to_vec(),
            via_request_object: false,
        },
    ]
}

/// A handler that follows an announced download address with the runtime's own global `fetch`
/// reads back the serving answer itself — the stored bytes, under the store's own status and
/// headers — whichever operation announced it and whichever store holds the object; an address
/// whose signature does not verify comes back as that refusal, and an object the store no
/// longer holds as the answer for one it does not hold.
#[tokio::test]
async fn a_handler_follows_an_announced_download_location_with_the_global_fetch() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    let function = "global-fetch-follower";
    let package = crate::node_invoke_run::package(&[("index.js", HANDLER_SOURCE)]);
    given_function(&router, "the follower", function, RUNTIME, &package).await;
    await_active(&router, "the follower", function).await;
    let rows = announced(&router, function, &package).await;

    for row in &rows {
        let case = row.case;
        assert!(
            row.url.starts_with(BASE),
            "case {case:?}: an announced address is one this emulator answers on, got {:?}",
            row.url
        );
        let reported = fetched_by(&router, case, function, &row.url, row.via_request_object).await;
        assert_eq!(
            reported["isResponse"],
            json!(true),
            "case {case:?}: expected the fetch to answer a Response, got {reported}"
        );
        assert_eq!(
            reported["status"],
            json!(200),
            "case {case:?}: expected the serving status, got {reported}"
        );
        assert_eq!(
            reported["ok"],
            json!(true),
            "case {case:?}: expected a served answer to be ok, got {reported}"
        );
        assert_eq!(
            reported["contentType"],
            json!(ARCHIVE_MEDIA_TYPE),
            "case {case:?}: expected the stored object's media type, got {reported}"
        );
        assert_eq!(
            reported["contentLength"],
            json!(row.bytes.len().to_string()),
            "case {case:?}: expected the object's own length, got {reported}"
        );
        assert_eq!(
            reported["answeredFor"],
            json!(row.url),
            "case {case:?}: expected the Response to name the address fetched, got {reported}"
        );
        assert_eq!(
            read_bytes(case, &reported),
            row.bytes,
            "case {case:?}: expected the {} stored bytes, got {} ({})",
            row.bytes.len(),
            reported["length"],
            reported["status"]
        );
    }

    // The same address with one digit of its signature rewritten: the front door refuses it,
    // and that refusal is what the handler reads — no stored byte is served to it.
    let newest = rows
        .iter()
        .find(|row| row.case.starts_with("the NEWEST"))
        .expect("the table announces the newest version's location");
    let case = "one digit of the signature rewritten";
    let reported = fetched_by(&router, case, function, &tampered_signature(&newest.url), false).await;
    assert_eq!(
        reported["status"],
        json!(403),
        "case {case:?}: expected the front door's refusal, got {reported}"
    );
    assert_eq!(
        reported["ok"],
        json!(false),
        "case {case:?}: a refused fetch is not ok, got {reported}"
    );
    assert_ne!(
        read_bytes(case, &reported),
        newest.bytes,
        "case {case:?}: a refused fetch serves no stored byte"
    );

    // An object the store no longer holds: the address stays the one that was announced, and
    // the download plane answers it as the object it does not hold.
    let other = rows
        .iter()
        .find(|row| row.case.starts_with("another layer"))
        .expect("the table announces the other layer's location");
    let deleted = control(
        &router,
        "DELETE",
        &format!("{LAYERS_URI}/global-fetch-other-layer/versions/1"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        deleted.status,
        204,
        "DeleteLayerVersion must succeed, got {}",
        deleted.summary()
    );
    let case = "the address of an object the store no longer holds";
    let reported = fetched_by(&router, case, function, &other.url, false).await;
    assert_eq!(
        reported["status"],
        json!(404),
        "case {case:?}: expected the download plane's own refusal, got {reported}"
    );
    assert_eq!(
        reported["ok"],
        json!(false),
        "case {case:?}: a refused fetch is not ok, got {reported}"
    );
    assert_ne!(
        read_bytes(case, &reported),
        other.bytes,
        "case {case:?}: a deleted object serves no stored byte"
    );
}

/// Every managed node runtime defines the fetch API as a global and fetches with it: the
/// global belongs to the Node release the identifier names, so one row per identifier.
#[tokio::test]
async fn every_managed_node_runtime_fetches_with_its_global_fetch() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    let package = crate::node_invoke_run::package(&[("index.js", HANDLER_SOURCE)]);
    let archive = object_bytes(4, 128);
    let published = control(
        &router,
        "POST",
        &format!("{LAYERS_URI}/global-fetch-per-runtime/versions"),
        &json!({ "Content": { "ZipFile": blob(&archive) } }),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "PublishLayerVersion must succeed, got {}",
        published.summary()
    );
    let location = member("the archive every runtime fetches", &published, "/Content/Location");

    // Created together, so the provisioning window every one of them owes runs once.
    let named: Vec<(&str, String)> = MANAGED_NODE_RUNTIMES
        .iter()
        .map(|runtime| (*runtime, format!("global-fetch-{}", runtime.replace('.', "-"))))
        .collect();
    for (runtime, name) in &named {
        given_function(&router, runtime, name, runtime, &package).await;
    }
    for (runtime, name) in &named {
        await_active(&router, runtime, name).await;
        let reported = fetched_by(&router, runtime, name, &location, false).await;
        assert_eq!(
            reported["status"],
            json!(200),
            "case {runtime:?}: expected the serving status, got {reported}"
        );
        assert_eq!(
            read_bytes(runtime, &reported),
            archive,
            "case {runtime:?}: expected the {} stored bytes, got {}",
            archive.len(),
            reported["length"]
        );
    }
}
