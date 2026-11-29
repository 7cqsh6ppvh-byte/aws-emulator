// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SIZE a file of a mount has in a `python3.x` execution
//! environment: `PublishLayerVersion` (`POST /2018-10-31/layers/{LayerName}/versions`) then
//! `CreateFunction` with that layer and `Invoke` (`POST
//! /2015-03-31/functions/{FunctionName}/invocations`) over the router.
//!
//! The rule under test: a mount's content is extracted WHOLE, so a file of the deployment
//! package or of a layer is at its own path under its mount at the size the archive carried —
//! `os.path.getsize` answers that size and a read answers all of those bytes — for every size
//! up to the ceiling the service itself publishes for what a function's files come to
//! unzipped. Nothing is held cut short, so a handler reading a large asset a layer ships reads
//! the asset and not a prefix of it.
//!
//! The rows differ along what the rule generalises over: how large the file is (a small one,
//! one at the per-entry ceiling this emulator used to hold, one just past it, one well past
//! it), which mount it is on (a layer's content and the function's own package), and whether
//! its bytes are text or no text at all.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invoke_request_id::is_host_bound;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where `PublishLayerVersion` is bound.
const LAYERS_URI: &str = "/2018-10-31/layers";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`.
/// Nothing in it is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` the function of this suite is configured with.
const RUNTIME: &str = "python3.12";

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(150);

/// The `Timeout` the function carries, in seconds: sized for this test binary's own
/// scheduling and not for the handler's work, which is immediate.
const FUNCTION_TIMEOUT_SECONDS: i32 = 25;

/// How much memory the function is configured for: enough for the handler to hold every file
/// of the table in memory at once, which is what reading them all back takes.
const FUNCTION_MEMORY_MB: i32 = 512;

/// How many times a row re-drives its invocation while the answer reports one of this test
/// binary's own host bounds rather than a run.
const HOST_BOUND_ATTEMPTS: usize = 4;

/// The per-entry ceiling this emulator used to read an archive's entries within, which is the
/// size class the rows below straddle: an entry at it was read whole and one past it was held
/// cut short.
const FORMER_ENTRY_CEILING: usize = 8 * 1024 * 1024;

/// The first and the last four bytes of every file this suite writes, so a read that answered
/// a PREFIX of a file is a read whose last bytes are not these.
const HEAD: &[u8] = b"HEAD";

/// See [`HEAD`].
const TAIL: &[u8] = b"TAIL";

/// The handler every row is read through: what the environment reports for one path of its own
/// mounts — the size of the file there, and the whole of what a read of it answers.
const PROBE_SOURCE: &str = "import os\n\n\n\
     def handler(event, context):\n    \
         report = {}\n    \
         for path in event['paths']:\n        \
             try:\n            \
                 size = os.path.getsize(path)\n        \
             except OSError as error:\n            \
                 report[path] = {'error': type(error).__name__}\n            \
                 continue\n        \
             with open(path, 'rb') as stream:\n            \
                 held = stream.read()\n        \
             report[path] = {\n            \
                 'size': size,\n            \
                 'read': len(held),\n            \
                 'head': list(held[:4]),\n            \
                 'tail': list(held[-4:]),\n        \
             }\n    \
         return report\n";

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

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one request.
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

/// A .zip archive holding `entries` as the BYTES each of them carries, written in memory: how a
/// caller uploads an archive shipping text and files that are no text at all together.
fn archive(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        for (name, bytes) in entries {
            writer.start_file(*name, options).expect("the entry starts");
            std::io::Write::write_all(&mut writer, bytes).expect("the entry's bytes");
        }
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// The base64 an archive holding `entries` travels as, which is what a `ZipFile` member carries.
fn zip_file(entries: &[(&str, Vec<u8>)]) -> String {
    base64::engine::general_purpose::STANDARD.encode(archive(entries))
}

/// Publish one layer version holding `entries`, answering its version ARN.
async fn publish_layer(
    router: &MultiServiceRouter,
    name: &str,
    entries: &[(&str, Vec<u8>)],
) -> String {
    let published = call(
        router,
        "POST",
        &format!("{LAYERS_URI}/{name}/versions"),
        &serde_json::to_vec(&json!({
            "Content": { "ZipFile": zip_file(entries) },
            "CompatibleRuntimes": [RUNTIME],
        }))
        .expect("the publish body serializes"),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "PublishLayerVersion {name:?} must succeed, got {} {}",
        published.status,
        published.text()
    );
    published.json()["LayerVersionArn"]
        .as_str()
        .expect("the published version's ARN")
        .to_string()
}

/// Create a `python3.12` function holding `entries` with the layer versions `layers` names, and
/// wait out the provisioning window the create documents.
async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    entries: &[(&str, Vec<u8>)],
    layers: &[String],
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "MemorySize": FUNCTION_MEMORY_MB,
            "Layers": layers,
            "Code": { "ZipFile": zip_file(entries) },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must succeed, got {} {}",
        created.status,
        created.text()
    );
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
}

/// One `Invoke` request on the function `name` names.
async fn invoke_once(router: &MultiServiceRouter, name: &str, event: &Value) -> Answer {
    call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        &serde_json::to_vec(event).expect("the event serializes"),
    )
    .await
}

/// What the probe answered, re-driving the invocation while the answer reports a bound this
/// whole test binary shares rather than a run of the handler.
async fn answered(router: &MultiServiceRouter, name: &str, event: &Value) -> Value {
    let mut answer = invoke_once(router, name, event).await;
    for _ in 1..HOST_BOUND_ATTEMPTS {
        if !is_host_bound(answer.status, &answer.text()) {
            break;
        }
        answer = invoke_once(router, name, event).await;
    }
    assert!(
        !is_host_bound(answer.status, &answer.text()),
        "every invocation reported a bound this whole test binary shares, so nothing of the \
         rule was read: {} {}",
        answer.status,
        answer.text()
    );
    assert_eq!(
        answer.status,
        200,
        "expected 200 from the probe, got {} {}",
        answer.status,
        answer.text()
    );
    let failure = answer.header("x-amz-function-error");
    assert_eq!(
        failure, None,
        "the probe reports each path itself, so the invocation carries no function error, got \
         {failure:?} with {}",
        answer.text()
    );
    answer.json()
}

/// `bytes` of content `length` long, whose first and last four bytes are [`HEAD`] and
/// [`TAIL`]: a read that answered only part of the file does not end in those four.
fn content(length: usize, filler: u8) -> Vec<u8> {
    let mut held = vec![filler; length];
    held[..HEAD.len()].copy_from_slice(HEAD);
    let tail = held.len() - TAIL.len();
    held[tail..].copy_from_slice(TAIL);
    held
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_of_a_mount_is_extracted_whole_whatever_size_it_is() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // One row per size class the rule spans, and per mount a file can be on: a small file, one
    // exactly at the per-entry ceiling this emulator used to read within, one a byte past it,
    // one well past it whose bytes are no text at all, and one of the function's OWN package
    // past it as well.
    let rows: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "a small text file of a layer",
            "data/small.txt",
            content(64, b'a'),
        ),
        (
            "a layer's file at the former per-entry ceiling",
            "data/at-the-ceiling.txt",
            content(FORMER_ENTRY_CEILING, b'b'),
        ),
        (
            "a layer's file one byte past it",
            "data/past-the-ceiling.txt",
            content(FORMER_ENTRY_CEILING + 1, b'c'),
        ),
        (
            "a layer's file well past it, whose bytes are no text",
            "assets/blob.bin",
            content(FORMER_ENTRY_CEILING + 4 * 1024 * 1024, 0xfe),
        ),
    ];
    let layer_entries: Vec<(&str, Vec<u8>)> = rows
        .iter()
        .map(|(_, path, bytes)| (*path, bytes.clone()))
        .collect();
    let layer = publish_layer(&router, "large-content", &layer_entries).await;

    // The function's own package carries a large file too, so the rule is read on both mounts.
    let own_path = "data/own-large.txt";
    let own = content(FORMER_ENTRY_CEILING + 1024, b'd');
    let package_entries: Vec<(&str, Vec<u8>)> = vec![
        ("index.py", PROBE_SOURCE.as_bytes().to_vec()),
        (own_path, own.clone()),
    ];
    create_function(
        &router,
        "large-content",
        &package_entries,
        std::slice::from_ref(&layer),
    )
    .await;

    // Every path of the table, in one invocation: the environment is one filesystem, so what
    // it reports for each of its files is read in one pass over it.
    let mut expected: Vec<(&str, String, Vec<u8>)> = rows
        .iter()
        .map(|(case, path, bytes)| (*case, format!("/opt/{path}"), bytes.clone()))
        .collect();
    expected.push((
        "the function's own package file past the former ceiling",
        format!("/var/task/{own_path}"),
        own,
    ));
    let paths: Vec<String> = expected
        .iter()
        .map(|(_, path, _)| path.clone())
        .collect();
    let report = answered(
        &router,
        "large-content",
        &json!({ "paths": paths }),
    )
    .await;

    for (case, path, bytes) in &expected {
        let read = report.get(path).cloned().unwrap_or(Value::Null);
        let head: Vec<Value> = bytes[..HEAD.len()]
            .iter()
            .map(|byte| json!(byte))
            .collect();
        let tail: Vec<Value> = bytes[bytes.len() - TAIL.len()..]
            .iter()
            .map(|byte| json!(byte))
            .collect();
        assert_eq!(
            read,
            json!({
                "size": bytes.len(),
                "read": bytes.len(),
                "head": head,
                "tail": tail,
            }),
            "case {case:?} at {path}: expected the whole {} bytes the archive carried, got \
             {read}",
            bytes.len()
        );
    }
}
