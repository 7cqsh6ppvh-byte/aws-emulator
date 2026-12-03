// SPDX-License-Identifier: CC0-1.0

//! The `cloudfront-js-2.0` runtime: code loaded as an ES MODULE, with the built-in
//! `cloudfront` module over the key value store the function associates — end to end over the
//! wire of both services.
//!
//! **The rules under test.**
//!
//! 1. `FunctionConfig$Runtime` is the enum `FunctionRuntime`, whose values are
//!    `cloudfront-js-1.0` and `cloudfront-js-2.0`. The 2.0 runtime loads the stored code as an
//!    ES MODULE and provides the built-in `cloudfront` module to it, so code that opens with
//!    `import cf from 'cloudfront'` LOADS and the handler it declares is called over the event
//!    object: `TestFunction` then answers 200 with a `TestResult` whose `FunctionOutput`
//!    carries what that handler returned and whose `FunctionErrorMessage` is the empty string
//!    ("if the result of testing the function was an error, this field contains the error
//!    message"). The 1.0 runtime loads the same bytes as a classic script, where `import` is no
//!    statement at all, so that code reports the engine's own parse failure.
//! 2. `cf.kvs()` takes no store identifier: it binds to the function's single
//!    `KeyValueStoreAssociation` ("the configuration for the key value store associations",
//!    each carrying one `KeyValueStoreARN`), and the handle it answers reads the pairs that
//!    store's DATA PLANE holds — the ones `PutKey` wrote — so a value put after the function
//!    was created is the value the run reads. A function that associates no store has none to
//!    bind to, which is what the code's own call then reports.
//! 3. The only module that runtime provides is `cloudfront`: an `import` of anything else
//!    resolves to nothing, which is the run failing rather than a host path being opened.
//! 4. The key value store data plane is reached at a host derived from the `KvsARN` — the SDK's
//!    endpoint resolution prepends the ARN's account id as a leading DNS label to the service
//!    endpoint host — so every call of that data plane is answered whatever host label it
//!    arrives under, including the account-id-prefixed one.
//!
//! The rows differ along what the rules generalise over: WHICH read of the store the code makes
//! (an existence test of a present and of an absent key, a get, a get under each `format` the
//! runtime names, the store's metadata), HOW the code hands over its handler (a declared
//! `handler`, an exported default, a `handler` the module exports itself), WHICH stage runs
//! (the `DEVELOPMENT` one and the `LIVE` one a publish wrote), which runtime the configuration
//! names, and what the code imports.

use std::sync::Arc;

use ::serde_json::Value as Json;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{Answer, ACCOUNT_ID};
use crate::function_lifecycle::{create_function, create_key_value_store, Create};
use crate::function_publish::publish_function;
use crate::function_test_run::{test_function, VIEWER_REQUEST_EVENT};

/// The stage a test that names none runs, and the one a publish writes.
const STAGE_DEVELOPMENT: &str = "DEVELOPMENT";
const STAGE_LIVE: &str = "LIVE";

/// The two values `FunctionRuntime` admits, spelled out here so a wrong constant in the crate
/// cannot make these assertions pass.
const RUNTIME_MODULES: &str = "cloudfront-js-2.0";
const RUNTIME_SCRIPT: &str = "cloudfront-js-1.0";

/// The key the store is seeded with through its own data plane, and the value it holds.
const SEEDED_KEY: &str = "probe";
const SEEDED_VALUE: &str = "present";

/// A second pair, whose value is a JSON document, so the `json` read format is asserted on a
/// value a client really stored.
const DOCUMENT_KEY: &str = "document";
const DOCUMENT_VALUE: &str = r#"{"flag":true,"name":"edge"}"#;

/// A third pair, whose value carries characters outside ASCII, so the `bytes` read format is
/// asserted on a value whose byte form is longer than its text.
const BYTES_KEY: &str = "wide";
const BYTES_VALUE: &str = "a\u{00e9}\u{20ac}\u{1f600}";

/// A key the store holds no value for, so a read of it is the rejection the runtime answers.
const ABSENT_KEY: &str = "absent";

/// The rows that read a key the store does not hold name [`ABSENT_KEY`], asserted so the
/// constant and the code the rows carry cannot drift apart.
#[test]
fn the_absent_key_is_the_one_the_rows_read() {
    assert!(
        run_table()
            .iter()
            .any(|row| row.code.contains(&format!("'{ABSENT_KEY}'"))),
        "expected a row that reads the key the store holds no value for"
    );
}

// ---------------------------------------------------------------------------
// The emulator, and the key value store data plane
// ---------------------------------------------------------------------------

/// A router carrying this service and the key value store DATA PLANE on one engine.
///
/// Both are needed: the store is CREATED through CloudFront's own control plane and WRITTEN
/// through the key value store service's data plane, and what a function reads is what that
/// data plane holds.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_cloudfrontkeyvaluestore_cloudfrontkeyvaluestore::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// The host this emulator is reached at, as a client pinned to its endpoint addresses it.
const ENDPOINT_HOST: &str = "127.0.0.1";

/// The host the SDK's endpoint resolution lands on for a key value store data-plane call: the
/// ARN's 12-digit account id as a leading DNS label on the endpoint host.
fn account_prefixed_host(host: &str) -> String {
    format!("{ACCOUNT_ID}.{host}")
}

/// Percent-encode one URI path segment, exactly as an SDK sends a non-greedy `@httpLabel`: an
/// ARN carries `:` and `/`, both of which must arrive escaped.
fn segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// What one data-plane call answered: the status, the `ETag` it reported and the JSON body.
struct DataPlaneReply {
    status: u16,
    etag: String,
    body: Json,
    raw: String,
}

/// One call of the key value store data plane, addressed to `host`.
async fn data_plane(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    if_match: Option<&str>,
    body: &str,
) -> DataPlaneReply {
    let mut request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/json");
    if let Some(version) = if_match {
        request = request.header("if-match", version);
    }
    let request = request
        .body(::bytes::Bytes::from(body.to_string()))
        .expect("a well-formed data-plane request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let etag = response
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = String::from_utf8_lossy(response.body()).to_string();
    let body = ::serde_json::from_str(&raw).unwrap_or(Json::Null);
    DataPlaneReply {
        status,
        etag,
        body,
        raw,
    }
}

/// `GET /key-value-stores/{KvsARN}` — the data plane's own read of the store.
async fn describe_store(router: &MultiServiceRouter, host: &str, arn: &str) -> DataPlaneReply {
    data_plane(
        router,
        host,
        "GET",
        &format!("/key-value-stores/{}", segment(arn)),
        None,
        "",
    )
    .await
}

/// `PUT /key-value-stores/{KvsARN}/keys/{Key}`, conditional on the version the store is
/// reported under, which is how a client writes one pair.
async fn put_key(
    case: &str,
    router: &MultiServiceRouter,
    host: &str,
    arn: &str,
    key: &str,
    value: &str,
) {
    let described = describe_store(router, host, arn).await;
    assert_eq!(
        described.status, 200,
        "case {case}: the data plane must report the store, got {} {}",
        described.status, described.raw
    );
    let put = data_plane(
        router,
        host,
        "PUT",
        &format!(
            "/key-value-stores/{}/keys/{}",
            segment(arn),
            segment(key)
        ),
        Some(&described.etag),
        &::serde_json::json!({ "Value": value }).to_string(),
    )
    .await;
    assert_eq!(
        put.status, 200,
        "case {case}: PutKey({key}) must be accepted, got {} {}",
        put.status, put.raw
    );
}

// ---------------------------------------------------------------------------
// The runs under test
// ---------------------------------------------------------------------------

/// One run: the code the function was stored with, the runtime its configuration names, whether
/// it associates the store, and what the result must report.
struct Run {
    case: &'static str,
    runtime: &'static str,
    /// Whether the configuration names the key value store this suite seeded.
    associated: bool,
    code: &'static str,
    /// The `request.uri` the returned event object must carry, for a run that returns one.
    uri: Option<&'static str>,
    /// The `(header, value)` pairs the returned request must carry.
    headers: &'static [(&'static str, &'static str)],
    /// A fragment the reported error message must contain, or `None` for a run that must report
    /// no error at all.
    error: Option<&'static str>,
}

/// The code every row that reads the store opens with: the import of the built-in module and
/// the handle its `kvs()` answers, which is the shape AWS documents for a key-value-store read
/// at the edge. Every row below opens with exactly these two lines.
const IMPORT: &str = "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n";

fn run_table() -> Vec<Run> {
    vec![
        Run {
            case: "an existence test of a key the store holds",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    request.headers['x-kvs-probe'] = {\n",
                "        value: (await kvs.exists('probe')) ? 'present' : 'absent',\n",
                "    };\n",
                "    request.uri = '/assoc-ok';\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/assoc-ok"),
            headers: &[("x-kvs-probe", "present")],
            error: None,
        },
        Run {
            case: "an existence test of a key the store does not hold",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    request.headers['x-kvs-probe'] = {\n",
                "        value: (await kvs.exists('absent')) ? 'present' : 'absent',\n",
                "    };\n",
                "    request.uri = '/absent-ok';\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/absent-ok"),
            headers: &[("x-kvs-probe", "absent")],
            error: None,
        },
        Run {
            case: "a get of the value the data plane wrote",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    request.uri = '/' + (await kvs.get('probe'));\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/present"),
            headers: &[],
            error: None,
        },
        Run {
            case: "a get under the json read format",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    const held = await kvs.get('document', { format: 'json' });\n",
                "    request.uri = '/' + held.name;\n",
                "    request.headers['x-flag'] = { value: String(held.flag) };\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/edge"),
            headers: &[("x-flag", "true")],
            error: None,
        },
        Run {
            case: "a read of the store's own metadata",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    const meta = await kvs.meta();\n",
                "    request.headers['x-keys'] = { value: String(meta.keyCount) };\n",
                "    request.uri = '/meta';\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/meta"),
            headers: &[("x-keys", "3")],
            error: None,
        },
        Run {
            case: "a get of a key the store does not hold, which the code catches",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    try {\n",
                "        await kvs.get('absent');\n",
                "        request.uri = '/found';\n",
                "    } catch (error) {\n",
                "        request.uri = '/not-found';\n",
                "    }\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/not-found"),
            headers: &[],
            error: None,
        },
        Run {
            case: "a module that exports its handler as the default",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "export default async function (event) {\n",
                "    const request = event.request;\n",
                "    request.uri = (await kvs.exists('probe')) ? '/exported' : '/empty';\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/exported"),
            headers: &[],
            error: None,
        },
        Run {
            case: "a module that exports the handler it declares",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    const request = event.request;\n",
                "    request.uri = '/declared-and-exported';\n",
                "    return request;\n",
                "}\n",
                "export { handler };\n"
            ),
            uri: Some("/declared-and-exported"),
            headers: &[],
            error: None,
        },
        Run {
            case: "a module that reads nothing of the store at all",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\n",
                "function handler(event) {\n",
                "    const request = event.request;\n",
                "    request.uri = '/no-read';\n",
                "    return request;\n",
                "}\n"
            ),
            uri: Some("/no-read"),
            headers: &[],
            error: None,
        },
        Run {
            case: "the same code under the 1.0 runtime, which is no module",
            runtime: RUNTIME_SCRIPT,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    return event.request;\n",
                "}\n"
            ),
            uri: None,
            headers: &[],
            error: Some("SyntaxError"),
        },
        Run {
            case: "a module importing something this runtime provides no module for",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import fs from 'node:fs';\n",
                "function handler(event) {\n",
                "    return event.request;\n",
                "}\n"
            ),
            uri: None,
            headers: &[],
            error: Some(""),
        },
        Run {
            case: "a module whose function associates no key value store",
            runtime: RUNTIME_MODULES,
            associated: false,
            code: concat!(
                "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
                "async function handler(event) {\n",
                "    return event.request;\n",
                "}\n"
            ),
            uri: None,
            headers: &[],
            error: Some("key value store"),
        },
        Run {
            case: "a module that declares no handler at all",
            runtime: RUNTIME_MODULES,
            associated: true,
            code: concat!(
                "import cf from 'cloudfront';\n",
                "const rewrite = function (event) { return event.request; };\n"
            ),
            uri: None,
            headers: &[],
            error: Some("handler"),
        },
    ]
}

/// The `CreateFunction` request one row sends.
fn create(name: &str, row: &Run, kvs_arn: &str) -> Create {
    Create {
        case: "a module function under test",
        name: name.to_string(),
        comment: "runs as a module".to_string(),
        runtime: row.runtime,
        code: row.code.as_bytes().to_vec(),
        associations: if row.associated {
            vec![kvs_arn.to_string()]
        } else {
            Vec::new()
        },
        tags: Vec::new(),
    }
}

/// Create one row's function and answer the version token of its `DEVELOPMENT` stage.
async fn create_one(case: &str, router: &MultiServiceRouter, name: &str, create: &Create) -> String {
    let answer = create_function(router, &create.xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {case}: the create of {name} must answer 201, got {} with {}",
        answer.status, answer.raw
    );
    answer.header("etag").to_string()
}

/// The event object the returned `FunctionOutput` carries, as the document it is.
fn output_document(case: &str, answer: &Answer) -> Json {
    let text = answer
        .root()
        .find_text("FunctionOutput")
        .unwrap_or_else(|| panic!("case {case}: the result carries no FunctionOutput: {}", answer.raw));
    ::serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case}: expected JSON, got {text:?} ({error})"))
}

/// The error message the result reports, which is the empty string for a run that failed at
/// nothing.
fn error_message(case: &str, answer: &Answer) -> String {
    answer
        .root()
        .find_text("FunctionErrorMessage")
        .unwrap_or_else(|| {
            panic!(
                "case {case}: the result carries no FunctionErrorMessage: {}",
                answer.raw
            )
        })
        .to_string()
}

/// Hold one answered test to what the row says the run must report.
fn assert_run(case: &str, row: &Run, answer: &Answer) {
    assert_eq!(
        answer.status, 200,
        "case {case}: the test must answer HTTP 200, got {} with {}",
        answer.status, answer.raw
    );
    let message = error_message(case, answer);
    match row.error {
        None => {
            assert!(
                message.is_empty(),
                "case {case}: a run that failed at nothing must report no error, got \
                 {message:?}"
            );
            let output = output_document(case, answer);
            let request = output.get("request").unwrap_or_else(|| {
                panic!("case {case}: expected the returned request, got {output}")
            });
            assert_eq!(
                request.get("uri").and_then(Json::as_str),
                row.uri,
                "case {case}: expected the rewritten uri {:?}, got {output}",
                row.uri
            );
            for (header, value) in row.headers {
                let read = request
                    .get("headers")
                    .and_then(|headers| headers.get(*header))
                    .and_then(|held| held.get("value"))
                    .and_then(Json::as_str);
                assert_eq!(
                    read,
                    Some(*value),
                    "case {case}: expected the header {header} to be {value:?}, got {output}"
                );
            }
        }
        Some(fragment) => {
            assert!(
                !message.is_empty(),
                "case {case}: a run that failed must report an error message, got {}",
                answer.raw
            );
            assert!(
                message.contains(fragment),
                "case {case}: expected the reported error to carry {fragment:?}, got \
                 {message:?}"
            );
        }
    }
}

/// A `cloudfront-js-2.0` function's code is loaded as a module with the built-in `cloudfront`
/// module over the store it associates, and the handler it hands over runs; the same code under
/// the 1.0 runtime is a classic script, where its `import` does not parse.
#[tokio::test]
async fn a_module_runtime_function_reads_the_key_value_store_it_associates() {
    let router = emulator();
    let kvs_arn = create_key_value_store(&router, "module_runtime_store").await;
    // The pairs the runs read are written through the store's own DATA PLANE, after the store
    // was created and before each run: what a handle reads is what that plane holds.
    put_key(
        "the seeded store",
        &router,
        ENDPOINT_HOST,
        &kvs_arn,
        SEEDED_KEY,
        SEEDED_VALUE,
    )
    .await;
    put_key(
        "the seeded store",
        &router,
        &account_prefixed_host(ENDPOINT_HOST),
        &kvs_arn,
        DOCUMENT_KEY,
        DOCUMENT_VALUE,
    )
    .await;
    put_key(
        "the seeded store",
        &router,
        ENDPOINT_HOST,
        &kvs_arn,
        BYTES_KEY,
        BYTES_VALUE,
    )
    .await;

    for (index, row) in run_table().into_iter().enumerate() {
        let case = row.case;
        let name = format!("module_run_{index}");
        let created = create(&name, &row, &kvs_arn);
        let etag = create_one(case, &router, &name, &created).await;

        // The DEVELOPMENT stage, which a test naming no stage runs.
        let answer = test_function(
            &router,
            &name,
            None,
            VIEWER_REQUEST_EVENT.as_bytes(),
            &etag,
        )
        .await;
        assert_run(case, &row, &answer);

        // And the stage a PUBLISH wrote, which holds the same configuration and code: the
        // runtime a run is loaded under is the stage's own.
        let published = publish_function(&router, &name, &etag).await;
        assert_eq!(
            published.status, 200,
            "case {case}: the publish of {name} must answer 200, got {} with {}",
            published.status, published.raw
        );
        let answer = test_function(
            &router,
            &name,
            Some(STAGE_LIVE),
            VIEWER_REQUEST_EVENT.as_bytes(),
            &etag,
        )
        .await;
        assert_run(case, &row, &answer);
    }
}

/// A read under the `bytes` format answers the value's OWN bytes — its UTF-8 encoding, which
/// is what the store holds the text as — so a value outside ASCII is read back byte for byte
/// rather than truncated to one byte per character.
///
/// The expectation is computed HERE from the stored value's own encoding, so nothing of the
/// runtime's rendering is restated.
#[tokio::test]
async fn a_bytes_read_answers_the_values_own_utf8_encoding() {
    let router = emulator();
    let kvs_arn = create_key_value_store(&router, "module_bytes_store").await;
    put_key(
        "the seeded store",
        &router,
        ENDPOINT_HOST,
        &kvs_arn,
        BYTES_KEY,
        BYTES_VALUE,
    )
    .await;

    let name = "module_bytes_read";
    let code = concat!(
        "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
        "async function handler(event) {\n",
        "    const request = event.request;\n",
        "    const held = await kvs.get('wide', { format: 'bytes' });\n",
        "    const read = [];\n",
        "    for (let index = 0; index < held.length; index += 1) {\n",
        "        read.push(String(held[index]));\n",
        "    }\n",
        "    request.headers['x-bytes'] = { value: read.join('-') };\n",
        "    request.uri = '/bytes';\n",
        "    return request;\n",
        "}\n"
    );
    let created = Create {
        case: "a module function reading bytes",
        name: name.to_string(),
        comment: "reads bytes".to_string(),
        runtime: RUNTIME_MODULES,
        code: code.as_bytes().to_vec(),
        associations: vec![kvs_arn.clone()],
        tags: Vec::new(),
    };
    let etag = create_one("the bytes read", &router, name, &created).await;

    let answer = test_function(
        &router,
        name,
        Some(STAGE_DEVELOPMENT),
        VIEWER_REQUEST_EVENT.as_bytes(),
        &etag,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "the test must answer HTTP 200, got {} with {}",
        answer.status, answer.raw
    );
    let message = error_message("the bytes read", &answer);
    assert!(
        message.is_empty(),
        "the bytes read must fail at nothing, got {message:?}"
    );
    let expected: String = BYTES_VALUE
        .as_bytes()
        .iter()
        .map(|byte| byte.to_string())
        .collect::<Vec<String>>()
        .join("-");
    let output = output_document("the bytes read", &answer);
    let read = output
        .get("request")
        .and_then(|request| request.get("headers"))
        .and_then(|headers| headers.get("x-bytes"))
        .and_then(|held| held.get("value"))
        .and_then(Json::as_str);
    assert_eq!(
        read,
        Some(expected.as_str()),
        "expected the stored value's own UTF-8 bytes {expected:?}, got {output}"
    );
}

/// A value written to the store AFTER the function was created is what the next run reads: the
/// handle reads the data plane's own record rather than anything captured when the function was
/// stored.
#[tokio::test]
async fn a_run_reads_the_store_as_the_data_plane_holds_it_now() {    let router = emulator();
    let kvs_arn = create_key_value_store(&router, "module_live_store").await;
    let name = "module_live_read";
    let code = concat!(
        "import cf from 'cloudfront';\nconst kvs = cf.kvs();\n",
        "async function handler(event) {\n",
        "    const request = event.request;\n",
        "    request.uri = (await kvs.exists('later')) ? '/' + (await kvs.get('later')) : '/none';\n",
        "    return request;\n",
        "}\n"
    );
    let created = Create {
        case: "a module function reading a later write",
        name: name.to_string(),
        comment: "reads the data plane".to_string(),
        runtime: RUNTIME_MODULES,
        code: code.as_bytes().to_vec(),
        associations: vec![kvs_arn.clone()],
        tags: Vec::new(),
    };
    let etag = create_one("before the write", &router, name, &created).await;

    // Before anything is written, the store holds nothing: the run reads an empty store rather
    // than failing on one the data plane has no record for yet.
    let answer = test_function(
        &router,
        name,
        Some(STAGE_DEVELOPMENT),
        VIEWER_REQUEST_EVENT.as_bytes(),
        &etag,
    )
    .await;
    assert_run(
        "before the write",
        &Run {
            case: "before the write",
            runtime: RUNTIME_MODULES,
            associated: true,
            code,
            uri: Some("/none"),
            headers: &[],
            error: None,
        },
        &answer,
    );

    put_key(
        "after the write",
        &router,
        ENDPOINT_HOST,
        &kvs_arn,
        "later",
        "written",
    )
    .await;

    let answer = test_function(
        &router,
        name,
        Some(STAGE_DEVELOPMENT),
        VIEWER_REQUEST_EVENT.as_bytes(),
        &etag,
    )
    .await;
    assert_run(
        "after the write",
        &Run {
            case: "after the write",
            runtime: RUNTIME_MODULES,
            associated: true,
            code,
            uri: Some("/written"),
            headers: &[],
            error: None,
        },
        &answer,
    );
}

/// The key value store data plane answers every host a client resolves for it — including the
/// account-id-prefixed one the SDK's endpoint resolution derives from the `KvsARN` the control
/// plane handed out — on EVERY operation that plane binds.
///
/// The address a client dials for this plane is the one the service announced: the SDK's
/// endpoint rules build it out of the `KvsARN` CloudFront minted, prepending that ARN's account
/// id to whatever endpoint authority the client was pointed at. So the account id the control
/// plane puts in the ARN has to be a DNS label, and every one of the six operations the data
/// plane binds — `DescribeKeyValueStore`, `GetKey`, `PutKey`, `ListKeys`, `UpdateKeys` and
/// `DeleteKey` (`smithy_query(query="digest")` on the key value store model) — has to be
/// answered at that address and no other, since every one of them takes the same `KvsARN` and
/// resolves the same host.
///
/// The rows span the authorities a client is pointed at, each with and without that prefix.
#[tokio::test]
async fn the_data_plane_answers_every_operation_on_the_account_id_prefixed_host() {
    let router = emulator();
    let kvs_arn = create_key_value_store(&router, "module_host_store").await;
    put_key(
        "the seeded store",
        &router,
        ENDPOINT_HOST,
        &kvs_arn,
        SEEDED_KEY,
        SEEDED_VALUE,
    )
    .await;

    // The account id the SDK takes out of the ARN and prepends has to be a DNS label for the
    // address the rules build to be a host at all.
    let account = kvs_arn.split(':').nth(4).unwrap_or_default();
    assert!(
        account.len() == 12 && account.bytes().all(|byte| byte.is_ascii_digit()),
        "the minted ARN must carry the 12-digit account id the endpoint rules make a DNS label \
         of, got {account:?} in {kvs_arn}"
    );

    // The rows span the host forms a client reaches this data plane under: the endpoint address
    // itself, that address with the ARN's account id prepended as a DNS label (the form an SDK
    // resolves), the service's own published host, and that host account-prefixed.
    let published = "cloudfront-keyvaluestore.us-east-1.amazonaws.com";
    let rows: Vec<(&str, String)> = vec![
        ("the endpoint host itself", ENDPOINT_HOST.to_string()),
        (
            "the endpoint host with the ARN's account id prefixed",
            account_prefixed_host(ENDPOINT_HOST),
        ),
        ("the service's published host", published.to_string()),
        (
            "the published host with the ARN's account id prefixed",
            account_prefixed_host(published),
        ),
    ];
    for (index, (case, host)) in rows.into_iter().enumerate() {
        // DescribeKeyValueStore: the store's own metadata, and the version every mutating call
        // of this plane spends.
        let described = describe_store(&router, &host, &kvs_arn).await;
        assert_eq!(
            described.status, 200,
            "case {case}: the data plane must answer on {host}, got {} {}",
            described.status, described.raw
        );
        assert_eq!(
            described.body.get("KvsARN").and_then(Json::as_str),
            Some(kvs_arn.as_str()),
            "case {case}: the answer must be about the store addressed, got {}",
            described.raw
        );
        assert_eq!(
            described.body.get("ItemCount").and_then(Json::as_i64),
            Some(1),
            "case {case}: the answer must report the pair the data plane holds, got {}",
            described.raw
        );

        // GetKey: the value the seeding write stored.
        let read = data_plane(
            &router,
            &host,
            "GET",
            &key_path(&kvs_arn, SEEDED_KEY),
            None,
            "",
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case}: GetKey must be answered on {host}, got {} {}",
            read.status, read.raw
        );
        assert_eq!(
            read.body.get("Value").and_then(Json::as_str),
            Some(SEEDED_VALUE),
            "case {case}: GetKey must answer the stored value, got {}",
            read.raw
        );

        // PutKey: a pair of this row's own, written under the version the describe reported.
        let key = format!("host-row-{index}");
        let put = data_plane(
            &router,
            &host,
            "PUT",
            &key_path(&kvs_arn, &key),
            Some(&described.etag),
            &::serde_json::json!({ "Value": host }).to_string(),
        )
        .await;
        assert_eq!(
            put.status, 200,
            "case {case}: PutKey must be answered on {host}, got {} {}",
            put.status, put.raw
        );
        assert_eq!(
            put.body.get("ItemCount").and_then(Json::as_i64),
            Some(2),
            "case {case}: PutKey must report the pairs the store now holds, got {}",
            put.raw
        );

        // ListKeys: the pair this row wrote is enumerated beside the seeded one.
        let listed = data_plane(
            &router,
            &host,
            "GET",
            &format!("/key-value-stores/{}/keys", segment(&kvs_arn)),
            None,
            "",
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "case {case}: ListKeys must be answered on {host}, got {} {}",
            listed.status, listed.raw
        );
        let keys: Vec<String> = listed
            .body
            .get("Items")
            .and_then(Json::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("Key").and_then(Json::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            keys.contains(&key) && keys.iter().any(|held| held == SEEDED_KEY),
            "case {case}: ListKeys must enumerate the pairs the store holds, got {keys:?}"
        );

        // UpdateKeys: one batch that writes a pair and deletes the one this row put, answered
        // at the same address and leaving the store at the count it started from.
        let batched = format!("host-batch-{index}");
        let updated = data_plane(
            &router,
            &host,
            "POST",
            &format!("/key-value-stores/{}/keys", segment(&kvs_arn)),
            Some(&put.etag),
            &::serde_json::json!({
                "Puts": [{ "Key": batched, "Value": "batched" }],
                "Deletes": [{ "Key": key }],
            })
            .to_string(),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case}: UpdateKeys must be answered on {host}, got {} {}",
            updated.status, updated.raw
        );
        assert_eq!(
            updated.body.get("ItemCount").and_then(Json::as_i64),
            Some(2),
            "case {case}: UpdateKeys must report the pairs the batch left, got {}",
            updated.raw
        );

        // DeleteKey: the pair the batch wrote is removed, so the store is back to the seeded
        // pair alone and the next row starts where this one did.
        let deleted = data_plane(
            &router,
            &host,
            "DELETE",
            &key_path(&kvs_arn, &batched),
            Some(&updated.etag),
            "",
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {case}: DeleteKey must be answered on {host}, got {} {}",
            deleted.status, deleted.raw
        );
        assert_eq!(
            deleted.body.get("ItemCount").and_then(Json::as_i64),
            Some(1),
            "case {case}: DeleteKey must report the pairs left, got {}",
            deleted.raw
        );
    }
}

/// `/key-value-stores/{KvsARN}/keys/{Key}` with both labels percent-encoded as an SDK sends
/// them.
fn key_path(arn: &str, key: &str) -> String {
    format!(
        "/key-value-stores/{}/keys/{}",
        segment(arn),
        segment(key)
    )
}

/// The import every reading row opens with, asserted so the constant above is the shape the
/// rows really use rather than a comment that can drift from them.
#[test]
fn every_reading_row_opens_with_the_modules_import() {
    for row in run_table() {
        if row.associated && row.runtime == RUNTIME_MODULES && row.code.contains("kvs.") {
            assert!(
                row.code.starts_with(IMPORT),
                "case {}: expected the row to open with the built-in module's import, got \
                 {:?}",
                row.case,
                row.code
            );
        }
    }
}
