// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PERMISSIONS a deployment package's content carries inside the
//! execution environment: `CreateFunction` (`POST /2015-03-31/functions`) with a `Code.ZipFile`
//! whose entries record Unix modes of their own, then `Invoke`
//! (`POST /2015-03-31/functions/{FunctionName}/invocations`) over the router.
//!
//! The rule under test: the content a function's archive is unpacked into the execution
//! environment from is materialised with the permissions the RUNTIME sets — every regular file
//! and every directory of it reporting `0o755`, readable and executable by the non-root user a
//! function runs as — whatever mode the archive's own entry recorded for it, while the mount
//! itself stays read-only, so a write under it is refused for the filesystem being read-only
//! and not for the permissions of the entry.
//!
//! The read-back column of the tables below is that rule and not one archive's bits: the
//! observed behaviour of the service is that an entry stored executable for everyone, one
//! stored with the mode a build leaves under the usual mask, one stored readable only by its
//! owner and one stored with NO permission bit at all are all materialised the same way, read
//! back `0o755`, and are all readable and runnable from the handler — so the mode an entry
//! reads back is a function of the environment it was materialised into and not of what the
//! archive recorded. An implementation that carried the recorded bits through instead would
//! answer `0o644`, `0o400` and `0o000` here, which is what these rows are there to catch.
//!
//! Every row drives real HTTP requests through the router, and the rows differ along what the
//! rule generalises over: the mode the archive records for an entry (executable for everyone,
//! the mode a build leaves under the usual mask, owner-only, read-only, write-only, no
//! permission at all, and no recorded mode whatsoever), whether the entry is a file the archive
//! names or a directory only implied by a nested path, how deep it is nested, and which
//! language's runtime reads it back.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invoke_request_id::{is_host_bound, one_invocation_stream_at_a_time};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`.
/// Nothing in it is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` the Python rows are configured with.
const PYTHON_RUNTIME: &str = "python3.12";

/// The `Runtime` the JavaScript rows are configured with.
const NODE_RUNTIME: &str = "nodejs20.x";

/// The directory a function's own code is extracted into.
const TASK_ROOT: &str = "/var/task";

/// The permissions every entry of the package reports once it has been materialised, as the
/// handler spells a mode.
const MATERIALISED_MODE: &str = "0o755";

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(150);

/// The `Timeout` every function this suite creates carries, in seconds. Sized the way the
/// sibling suites that RUN handlers size theirs: it has to cover this test binary's own
/// scheduling, not the handler's work, which is immediate.
const FUNCTION_TIMEOUT_SECONDS: i32 = 25;

/// How many times a row re-drives its invocation while the answer reports one of this test
/// binary's own host bounds rather than a run.
const HOST_BOUND_ATTEMPTS: usize = 4;

/// One row of a materialisation table: an entry's archive-relative path, its text, the Unix
/// mode the archive RECORDS for it — `None` for an entry stored with no mode at all — and the
/// mode the entry READS BACK once the environment has materialised it.
type Entry<'a> = (&'a str, &'a str, Option<u32>, &'a str);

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

/// The base64 of an archive holding `entries`, each stored under the Unix mode its row
/// records — which is what a caller uploads in a `Code.ZipFile`.
fn zip_file(entries: &[Entry<'_>]) -> String {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for (name, source, mode, _reads_back) in entries {
            let mut options: zip::write::FileOptions<'_, '_, ()> =
                zip::write::FileOptions::default();
            if let Some(mode) = mode {
                options = options.unix_permissions(*mode);
            }
            writer.start_file(*name, options).expect("the entry starts");
            writer
                .write_all(source.as_bytes())
                .expect("the entry's bytes");
        }
        writer.finish().expect("a finished archive");
    }
    base64::engine::general_purpose::STANDARD.encode(buffer.into_inner())
}

/// Create a function holding `entries` under `runtime`, and wait out the provisioning window
/// the create documents.
async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    runtime: &str,
    handler: &str,
    entries: &[Entry<'_>],
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": runtime,
            "Handler": handler,
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "MemorySize": 256,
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

/// What one case answered, or `None` when the run was ended by a bound this whole test binary
/// shares rather than by anything the case asked for.
async fn answered(
    router: &MultiServiceRouter,
    name: &str,
    case: &str,
    event: &Value,
) -> Option<Value> {
    let mut answer = invoke_once(router, name, event).await;
    for _ in 1..HOST_BOUND_ATTEMPTS {
        if !is_host_bound(answer.status, &answer.text()) {
            break;
        }
        answer = invoke_once(router, name, event).await;
    }
    if is_host_bound(answer.status, &answer.text()) {
        return None;
    }
    assert_eq!(
        answer.status,
        200,
        "case {case}: expected 200, got {} {}",
        answer.status,
        answer.text()
    );
    let failure = answer.header("x-amz-function-error");
    assert_eq!(
        failure, None,
        "case {case}: the handler reports each reading itself, so the invocation carries no \
         function error, got {failure:?} with {}",
        answer.text()
    );
    Some(answer.json())
}

/// The handler of the Python function: it reports what the environment's own filesystem says
/// about each entry of the package — the permissions it carries, whether it can be read and
/// executed, what a write to it answers, and what running it came to.
const PYTHON_PROBE: &str = r#"
import os
import stat
import subprocess


def _mode(path):
    try:
        return oct(stat.S_IMODE(os.stat(path).st_mode))
    except OSError as error:
        return "errno %s" % (error.errno,)


def _reach(path):
    return {
        "readable": os.access(path, os.R_OK),
        "executable": os.access(path, os.X_OK),
    }


def _written(path):
    try:
        with open(path, "w") as stream:
            stream.write("x")
    except OSError as error:
        return error.errno
    return "wrote"


def _ran(path):
    try:
        done = subprocess.run([path], capture_output=True, text=True)
    except OSError as error:
        return {"error": type(error).__name__}
    return {"status": done.returncode, "out": done.stdout.strip()}


def handler(event, context):
    read = {"not_root": os.getuid() != 0, "modes": {}, "reach": {}, "written": {}, "ran": {}}
    for path in event["modes"]:
        read["modes"][path] = _mode(path)
    for path in event["reach"]:
        read["reach"][path] = _reach(path)
    for path in event["written"]:
        read["written"][path] = _written(path)
    for path in event["ran"]:
        read["ran"][path] = _ran(path)
    return read
"#;

/// The handler of the JavaScript function: the same reading of the permissions, through the
/// filesystem module a node handler reads its files with.
const NODE_PROBE: &str = r#"
const fs = require('fs');

exports.handler = async (event) => {
    const modes = {};
    for (const path of event.modes) {
        try {
            modes[path] = '0o' + (fs.statSync(path).mode & 0o777).toString(8);
        } catch (error) {
            modes[path] = String(error.code);
        }
    }
    return { modes };
};
"#;

/// The errno a write to a read-only filesystem answers, which is what a write under the task
/// root answers whatever permissions the entry carries.
const EROFS: i64 = 30;

/// The Python table: one row per mode class the rule is read over — recorded mode in, mode
/// read back out — plus a nested path whose directories the archive never names.
const PYTHON_PACKAGE: &[Entry<'_>] = &[
    ("index.py", PYTHON_PROBE, Some(0o644), MATERIALISED_MODE),
    (
        "exec.sh",
        "#!/bin/sh\necho exec-marker\n",
        Some(0o755),
        MATERIALISED_MODE,
    ),
    (
        "plain.sh",
        "#!/bin/sh\necho plain-marker\n",
        Some(0o644),
        MATERIALISED_MODE,
    ),
    (
        "owner_only.sh",
        "#!/bin/sh\necho owner-marker\n",
        Some(0o600),
        MATERIALISED_MODE,
    ),
    (
        "no_bits.sh",
        "#!/bin/sh\necho no-bits-marker\n",
        Some(0o000),
        MATERIALISED_MODE,
    ),
    (
        "read_only.txt",
        "a file stored read-only\n",
        Some(0o400),
        MATERIALISED_MODE,
    ),
    (
        "write_only.txt",
        "a file stored write-only\n",
        Some(0o200),
        MATERIALISED_MODE,
    ),
    (
        "unrecorded.txt",
        "an entry stored with no mode\n",
        None,
        MATERIALISED_MODE,
    ),
    (
        "nested/dir/data.txt",
        "a nested file\n",
        Some(0o600),
        MATERIALISED_MODE,
    ),
];

/// The JavaScript table, over the files a node runtime mounts: the same mode classes under
/// the suffixes that runtime loads, read back the same way.
const NODE_PACKAGE: &[Entry<'_>] = &[
    ("index.js", NODE_PROBE, Some(0o644), MATERIALISED_MODE),
    (
        "tool.js",
        "module.exports = 1;\n",
        Some(0o755),
        MATERIALISED_MODE,
    ),
    ("data.json", "{\"k\":1}\n", Some(0o600), MATERIALISED_MODE),
    ("locked.json", "{\"k\":2}\n", Some(0o000), MATERIALISED_MODE),
    ("unrecorded.json", "{\"k\":3}\n", None, MATERIALISED_MODE),
    (
        "nested/dir/table.json",
        "{\"rows\":[]}\n",
        Some(0o400),
        MATERIALISED_MODE,
    ),
];

/// The *.sh entries of the Python package and the marker each one prints when it runs: the
/// observed behaviour of the service is that a packaged program runs whatever mode its archive
/// entry recorded — the one stored with no permission bit at all included — because the
/// permissions it is materialised with, and not the archive's, are what the environment
/// enforces.
const SCRIPTS: &[(&str, &str)] = &[
    ("exec.sh", "exec-marker"),
    ("plain.sh", "plain-marker"),
    ("owner_only.sh", "owner-marker"),
    ("no_bits.sh", "no-bits-marker"),
];

/// The directories of the Python package and the mode each reads back: the task root itself,
/// and the two a nested entry's path implies without the archive ever naming them — a
/// directory nothing recorded a mode for at all.
const DIRECTORIES: &[(&str, &str)] = &[
    (TASK_ROOT, MATERIALISED_MODE),
    ("/var/task/nested", MATERIALISED_MODE),
    ("/var/task/nested/dir", MATERIALISED_MODE),
];

/// The paths under the task root a write is attempted at: an entry the archive stored
/// writable for its owner, one it stored with no permission at all, and a name the package
/// does not hold.
const WRITTEN: &[&str] = &[
    "/var/task/write_only.txt",
    "/var/task/no_bits.sh",
    "/var/task/made-by-the-handler.txt",
];

/// Every path of a package, under the task root it is extracted into.
fn mounted(entries: &[Entry<'_>]) -> Vec<String> {
    entries
        .iter()
        .map(|(path, _, _, _)| format!("{TASK_ROOT}/{path}"))
        .collect()
}

/// The whole rule, driven END TO END as one test: the two tables below are real
/// `CreateFunction` and `Invoke` requests over the router.
///
/// One test and one stream of invocations, the way the sibling runtime suites are built: the
/// memory bound a run is stopped on is read from the WHOLE process and this binary runs its
/// suites in parallel, so fewer interpreters in flight at once is fewer runs stopped for
/// memory belonging to another suite. A case whose run was stopped by one of those shared
/// bounds says nothing about the rule and is left out of the reading — but not every one can
/// be: a test that read neither table is a test that asserted nothing, so it fails rather
/// than passing silently.
#[tokio::test]
async fn a_packages_entries_are_materialised_with_the_runtimes_own_permissions() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let mut read = a_python_run_reads_every_packaged_entry_at_the_materialised_mode(&router).await;
    read += a_node_run_reads_every_packaged_entry_at_the_materialised_mode(&router).await;
    assert!(
        read > 0,
        "expected at least one of the tables above to be answered by a run, got {read}: every \
         invocation reported a bound this whole test binary shares, so nothing of the rule was \
         read"
    );
}

/// The Python table: every file and every directory of the package reports the materialised
/// mode, each is readable and executable, each packaged program runs, and a write under the
/// task root is refused for the mount being read-only.
///
/// Answers how many tables a run answered.
async fn a_python_run_reads_every_packaged_entry_at_the_materialised_mode(
    router: &MultiServiceRouter,
) -> usize {
    let name = "package-modes-python";
    create_function(router, name, PYTHON_RUNTIME, "index.handler", PYTHON_PACKAGE).await;
    let files = mounted(PYTHON_PACKAGE);
    let mut asked: Vec<String> = files.clone();
    asked.extend(DIRECTORIES.iter().map(|(path, _)| (*path).to_string()));
    let scripts: Vec<String> = SCRIPTS
        .iter()
        .map(|(path, _)| format!("{TASK_ROOT}/{path}"))
        .collect();
    let event = json!({
        "modes": asked,
        "reach": files,
        "written": WRITTEN,
        "ran": scripts,
    });
    let case = "a python run over its own package";
    let Some(document) = answered(router, name, case, &event).await else {
        return 0;
    };
    assert_eq!(
        document["not_root"],
        json!(true),
        "case {case}: the user a function runs as must not be root, so the permissions \
         genuinely decide access, got {document}"
    );
    for (path, source, mode, reads_back) in PYTHON_PACKAGE {
        let at = format!("{TASK_ROOT}/{path}");
        let actual = &document["modes"][&at];
        assert_eq!(
            actual,
            &json!(reads_back),
            "case {case}, entry {path:?} stored with mode {mode:?}: expected it to read back \
             {reads_back}, got {actual:?}"
        );
        let reach = &document["reach"][&at];
        assert_eq!(
            reach,
            &json!({"readable": true, "executable": true}),
            "case {case}, entry {path:?} stored with mode {mode:?} ({} bytes): expected it to \
             be readable and executable, got {reach:?}",
            source.len()
        );
    }
    for (path, reads_back) in DIRECTORIES {
        let actual = &document["modes"][*path];
        assert_eq!(
            actual,
            &json!(reads_back),
            "case {case}, directory {path:?}: expected it to read back {reads_back}, got \
             {actual:?}"
        );
    }
    for path in WRITTEN {
        let actual = &document["written"][*path];
        assert_eq!(
            actual,
            &json!(EROFS),
            "case {case}, write at {path:?}: the mount is read-only, so the write is refused \
             with errno {EROFS} whatever the entry's permissions are, got {actual:?}"
        );
    }
    for (path, marker) in SCRIPTS {
        let actual = &document["ran"][format!("{TASK_ROOT}/{path}")];
        assert_eq!(
            actual,
            &json!({"status": 0, "out": marker}),
            "case {case}, program {path:?}: a packaged program is executable whatever mode the \
             archive recorded, so it runs and prints {marker:?}, got {actual:?}"
        );
    }
    1
}

/// The JavaScript table: the same reading through the node runtime's own filesystem module.
///
/// Answers how many tables a run answered.
async fn a_node_run_reads_every_packaged_entry_at_the_materialised_mode(
    router: &MultiServiceRouter,
) -> usize {
    let name = "package-modes-node";
    create_function(router, name, NODE_RUNTIME, "index.handler", NODE_PACKAGE).await;
    let mut asked: Vec<String> = mounted(NODE_PACKAGE);
    asked.extend(DIRECTORIES.iter().map(|(path, _)| (*path).to_string()));
    let case = "a node run over its own package";
    let Some(document) = answered(router, name, case, &json!({"modes": asked})).await else {
        return 0;
    };
    for (path, _, mode, reads_back) in NODE_PACKAGE {
        let at = format!("{TASK_ROOT}/{path}");
        let actual = &document["modes"][&at];
        assert_eq!(
            actual,
            &json!(reads_back),
            "case {case}, entry {path:?} stored with mode {mode:?}: expected it to read back \
             {reads_back}, got {actual:?}"
        );
    }
    for (path, reads_back) in DIRECTORIES {
        let actual = &document["modes"][*path];
        assert_eq!(
            actual,
            &json!(reads_back),
            "case {case}, directory {path:?}: expected it to read back {reads_back}, got \
             {actual:?}"
        );
    }
    1
}
