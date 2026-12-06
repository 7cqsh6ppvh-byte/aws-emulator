// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DIRECTORY ENTRIES a handler's own filesystem reads hand it.
//!
//! RULE: the entries `os.scandir` yields in the managed Python runtime are `os.DirEntry`
//! objects, so every attribute and method that interface has at the runtime's Python version
//! is on them — `name`, `path`, `__fspath__`, `inode()`, `is_dir()`, `is_file()`,
//! `is_symlink()`, `stat()` and, since Python 3.12, `is_junction()` — and a handler that walks
//! a directory with the standard library (the way `os.walk`, `shutil` and every temp-file
//! cleanup do) touches them without the environment raising. A junction is a Windows reparse
//! point, so on the Linux the managed runtimes are `is_junction()` is False for every entry.
//!
//! The rows differ along what the rule generalises over: WHICH directory is scanned (the
//! writable ephemeral storage, a directory the handler made under it, the read-only deployment
//! package root), and what the entry IS (a file, a directory).
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invoke_request_id::{is_host_bound, one_invocation_stream_at_a_time};
use crate::node_invoke_run::package;

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`.
/// Nothing in it is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` the function of this suite is configured with: `is_junction` is on
/// `os.DirEntry` from Python 3.12 on.
const RUNTIME: &str = "python3.12";

/// The `Timeout` the function carries, in seconds — sized for this test binary's own
/// scheduling and not for the handler's work, which is immediate.
const FUNCTION_TIMEOUT_SECONDS: i32 = 25;

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(150);

/// How many times a row re-drives its invocation while the answer reports one of this test
/// binary's own host bounds rather than a run.
const HOST_BOUND_ATTEMPTS: usize = 4;

/// The handler: it writes a directory and two files under its ephemeral storage, then reports
/// the WHOLE `os.DirEntry` surface of every entry of the directory the event names, and walks
/// the ephemeral storage the way the standard library does.
const PROBE_SOURCE: &str = r#"
import os

_TMP = "/tmp"


def _facts(entry):
    """Every member `os.DirEntry` publishes, read off one entry."""
    return {
        "name": entry.name,
        "path": entry.path,
        "fspath": os.fspath(entry),
        "is_dir": entry.is_dir(),
        "is_file": entry.is_file(),
        "is_symlink": entry.is_symlink(),
        "is_junction": entry.is_junction(),
        "inode": entry.inode(),
        "size": entry.stat().st_size,
        "type": type(entry).__name__,
    }


def _written(base):
    os.makedirs(base + "/nested", exist_ok=True)
    with open(base + "/one.txt", "w") as writing:
        writing.write("first")
    with open(base + "/nested/two.txt", "w") as writing:
        writing.write("second")


def handler(event, context):
    base = _TMP + "/" + event["directory"]
    _written(base)
    scanned = {}
    for where in event["scan"]:
        resolved = where.replace("$TMP", _TMP).replace("$BASE", base).replace(
            "$TASK_ROOT", os.environ["LAMBDA_TASK_ROOT"]
        )
        with os.scandir(resolved) as entries:
            scanned[where] = sorted(
                (_facts(entry) for entry in entries), key=lambda facts: facts["name"]
            )
    walked = []
    for root, directories, files in os.walk(base):
        for name in sorted(directories) + sorted(files):
            walked.append(os.path.relpath(os.path.join(root, name), base))
    return {"scanned": scanned, "walked": sorted(walked)}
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

/// Create the probe function and wait out the provisioning window the create documents.
async fn given_function(router: &MultiServiceRouter, name: &str) {
    let archive = package(&[("index.py", PROBE_SOURCE), ("notes.txt", "shipped")]);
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
            "MemorySize": 256,
            "Code": { "ZipFile": base64::engine::general_purpose::STANDARD.encode(archive) },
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

/// What the handler returned for `event`, or `None` when the run was ended by a bound this
/// whole test binary shares rather than by anything the case asked for.
async fn answered(router: &MultiServiceRouter, name: &str, event: &Value) -> Option<Value> {
    let uri = format!("{FUNCTIONS_URI}/{name}/invocations");
    let body = serde_json::to_vec(event).expect("the event serializes");
    let mut answer = call(router, "POST", &uri, &body).await;
    for _ in 1..HOST_BOUND_ATTEMPTS {
        if !is_host_bound(answer.status, &answer.text()) {
            break;
        }
        answer = call(router, "POST", &uri, &body).await;
    }
    if is_host_bound(answer.status, &answer.text()) {
        return None;
    }
    assert_eq!(
        answer.status,
        200,
        "the invocation must be served, got {} {}",
        answer.status,
        answer.text()
    );
    assert_eq!(
        answer.header("x-amz-function-error"),
        None,
        "the handler must return rather than raise, got {}",
        answer.text()
    );
    Some(answer.json())
}

/// Every member `os.DirEntry` publishes at the runtime's Python version, which every entry has
/// to carry: the attributes, the predicates — `is_junction()` among them, since Python 3.12 —
/// `inode()` and `stat()`.
const DIR_ENTRY_MEMBERS: &[&str] = &[
    "name",
    "path",
    "fspath",
    "is_dir",
    "is_file",
    "is_symlink",
    "is_junction",
    "inode",
    "size",
];

/// RULE: every entry of every directory a handler scans carries the whole `os.DirEntry`
/// surface, and no entry of a Linux filesystem is a junction.
#[tokio::test]
async fn every_scanned_entry_carries_the_whole_dir_entry_surface() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function(&router, "dir-entry-probe").await;

    // The directories one run scans: the writable ephemeral storage, the directory the handler
    // made under it, and the read-only deployment package root.
    let scanned_at: &[&str] = &["$TMP", "$BASE", "$BASE/nested", "$TASK_ROOT"];
    let Some(reported) = answered(
        &router,
        "dir-entry-probe",
        &json!({ "directory": "entries", "scan": scanned_at }),
    )
    .await
    else {
        return;
    };

    for where_scanned in scanned_at {
        let entries = reported["scanned"][*where_scanned]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {where_scanned:?}: expected the entries, got {reported}")
            })
            .clone();
        assert!(
            !entries.is_empty(),
            "case {where_scanned:?}: expected at least one entry, got {reported}"
        );
        for entry in &entries {
            let name = entry["name"].as_str().unwrap_or_default().to_string();
            for member in DIR_ENTRY_MEMBERS {
                assert!(
                    entry.get(*member).is_some_and(|value| !value.is_null()),
                    "case {where_scanned:?} entry {name:?}: expected {member} to be reported, \
                     got {entry}"
                );
            }
            assert_eq!(
                entry["is_junction"],
                json!(false),
                "case {where_scanned:?} entry {name:?}: expected is_junction() to be false, got \
                 {entry}"
            );
            assert_eq!(
                entry["path"], entry["fspath"],
                "case {where_scanned:?} entry {name:?}: expected os.fspath to be the entry's \
                 path, got {entry}"
            );
            assert_eq!(
                entry["is_symlink"],
                json!(false),
                "case {where_scanned:?} entry {name:?}: expected is_symlink() to be false, got \
                 {entry}"
            );
            assert_ne!(
                entry["is_dir"], entry["is_file"],
                "case {where_scanned:?} entry {name:?}: an entry is a directory or a file, got \
                 {entry}"
            );
        }
    }

    // The entry KINDS: the directory the handler made and the file it wrote, each reported as
    // what it is, with the written file's own size.
    let base = reported["scanned"]["$BASE"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let kind_of = |name: &str| -> Value {
        base.iter()
            .find(|entry| entry["name"] == json!(name))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let nested = kind_of("nested");
    assert_eq!(
        (nested["is_dir"].clone(), nested["is_file"].clone()),
        (json!(true), json!(false)),
        "case \"a directory entry\": expected a directory, got {nested}"
    );
    let file = kind_of("one.txt");
    assert_eq!(
        (file["is_dir"].clone(), file["is_file"].clone(), file["size"].clone()),
        (json!(false), json!(true), json!("first".len())),
        "case \"a file entry\": expected the written file, got {file}"
    );

    // And the walk the standard library drives off those same entries reaches what was
    // written, which is the pattern a handler listing its ephemeral storage uses.
    assert_eq!(
        reported["walked"],
        json!(["nested", "nested/two.txt", "one.txt"]),
        "case \"the walk over the ephemeral storage\": expected what the handler wrote, got {}",
        reported["walked"]
    );
}
