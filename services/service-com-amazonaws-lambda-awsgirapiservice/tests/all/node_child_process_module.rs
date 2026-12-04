// SPDX-License-Identifier: CC0-1.0

//! The `child_process` module a managed node runtime supplies, end to end over the wire:
//! Lambda and Amazon DynamoDB on one engine, a `nodejs*` function whose MODULE BODY imports
//! the child-process entry points — the shape every bundled custom-resource provider takes,
//! since the installer such a bundle carries imports them at module scope — and what each of
//! those entry points reports when it is called.
//!
//! RULE: a managed runtime's execution environment is an ordinary POSIX sandbox with a shell
//! and the usual utilities in its system directories, and a layer's own executables under
//! `/opt/bin`, so an entry point of that runtime's child-process module RUNS one program of
//! that environment and reports what it came to — its exit status, its two streams and the
//! files it left on the writable storage — through that entry point's own channel; a program
//! the environment does not have, or one this emulator has no engine for, starts no child at
//! all and is reported as node reports a spawn that did not start, with no process id, status,
//! signal or output invented for it.
//!
//! The rows of the first table differ along what the rule generalises over: WHICH entry point
//! is called, whether it is the synchronous or the asynchronous form, whether the program is a
//! command LINE or a file with operands, how the program is named (its path, its bare name on
//! the environment's `PATH`, the shell it is handed to), what the caller asked its streams to
//! be answered as, and what the caller piped it. The rows of the second table differ along
//! WHICH entry point, HOW each reports a child that did not start (thrown, carried in a
//! result, handed to a callback, emitted on the child), which file would have been executed,
//! and whether what was named is a program this environment does not have at all or one it has
//! and this emulator performs nothing of. The third table is what a caller TAKES of the
//! output: its own `maxBuffer`, over which a stream is truncated and the overflow reported on
//! that entry point's own channel.
//!
//! The last test is the consequence the rule exists for: a handler shaped like the provider a
//! CDK custom resource deploys — module-scope child-process import, an attempt to install the
//! latest SDK, the fallback to the SDK the runtime itself supplies, and then the API call the
//! resource was declared for — runs to completion, and the write it made is read back through
//! the owning service's own API.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the one the function runs in.
const REGION: &str = "us-east-1";

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` these functions carry: a managed node release, which is what supplies the
/// module under test.
const RUNTIME: &str = "nodejs22.x";

/// How often this suite looks again for a status the CLOCK owes, and how long it keeps looking
/// — generous, because what is waited for is a condition and not a span.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const ACTIVE_DEADLINE: Duration = Duration::from_secs(60);

/// The interpreter a managed node runtime runs, which is the file a `fork` would execute.
const INTERPRETER: &str = "/var/lang/bin/node";

/// Lambda and Amazon DynamoDB over ONE shared engine, as `core/router/src/lib.rs` mounts them:
/// the handler's SDK call is dispatched back into this same router, so the table it writes is
/// the table this suite reads.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Amazon DynamoDB call that must answer 200.
async fn dynamodb(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("dynamodb.{REGION}.amazonaws.com"))
        .header("authorization", authorization("dynamodb"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("DynamoDB_20120810.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    assert_eq!(
        parts.status.as_u16(),
        200,
        "case {case:?}: expected HTTP 200 from DynamoDB {operation}, got {} with {parsed}",
        parts.status.as_u16()
    );
    parsed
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
        .header("authorization", authorization("lambda"))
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

/// A .zip deployment package holding `source` as `index.js` — one CommonJS module, and nothing
/// else: no `node_modules`, so every module it imports is the runtime's to supply.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer.start_file("index.js", options).expect("the entry starts");
        writer.write_all(source.as_bytes()).expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// Create a node function whose code is `source` and wait until Lambda reports it `Active` —
/// which is what a client's own waiter does: "you can't invoke or modify a function" until the
/// state the clock owes has arrived.
async fn create_function(router: &MultiServiceRouter, case: &str, name: &str, source: &str) {
    let (status, _headers, created) = lambda(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": 20,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from CreateFunction, got {status} ({created})"
    );
    let deadline = std::time::Instant::now() + ACTIVE_DEADLINE;
    loop {
        let (status, _headers, reported) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            b"",
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Lambda to hold the function, got {status} ({reported})"
        );
        if reported["State"] == json!("Active") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the function never became Active: {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `Invoke` the function synchronously with `event`, answering the `FunctionError` signal the
/// response carried and the payload the run produced.
async fn invoke(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    event: &Value,
) -> (Option<String>, Value) {
    let (status, headers, payload) = lambda(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Invoke, got {status} ({payload})"
    );
    let signal = headers
        .get("x-amz-function-error")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    (signal, payload)
}

/// The handler both tables run: its MODULE BODY imports the child-process entry points, and
/// the event names which one to call and how. What it reports is read off what that entry
/// point answered and off the child object it was given — nothing here states a status, a
/// stream or a code of its own.
const ENTRY_POINT_HANDLER: &str = r#"
'use strict';

// At MODULE SCOPE, which is where a bundle states the import of the installer it carries: a
// runtime that supplied no such module would fail HERE, before the handler ever ran.
const child_process = require('child_process');
const {
    ChildProcess,
    exec,
    execFile,
    execFileSync,
    execSync,
    fork,
    spawn,
    spawnSync,
} = child_process;
const { Buffer } = require('buffer');

function reported(error) {
    if (error === null || error === undefined) {
        return null;
    }
    const held = (value) => (value === undefined ? null : value);
    return {
        message: error.message,
        code: held(error.code),
        errno: held(error.errno),
        syscall: held(error.syscall),
        path: held(error.path),
        spawnargs: held(error.spawnargs),
        status: held(error.status),
        isError: error instanceof Error,
    };
}

// One stream as this handler reports it: the text it carried, whichever form the entry point
// answered it in.
function text(value) {
    if (value === null || value === undefined) {
        return null;
    }
    return Buffer.isBuffer(value) ? value.toString('utf8') : String(value);
}

// What the child reported about itself once it was over: an identity only a child that ran
// has, and the streams only a child that started holds.
function held(answer, child) {
    answer.pid = child.pid === undefined ? 'undefined' : typeof child.pid;
    answer.streams = [child.stdin, child.stdout, child.stderr].every((one) => one === null);
    answer.spawnfile = child.spawnfile;
    answer.isChildProcess = child instanceof ChildProcess;
}

exports.handler = async (event) => {
    const answer = {
        loaded: true,
        names: {
            ChildProcess: typeof ChildProcess,
            exec: typeof exec,
            execFile: typeof execFile,
            execFileSync: typeof execFileSync,
            execSync: typeof execSync,
            fork: typeof fork,
            spawn: typeof spawn,
            spawnSync: typeof spawnSync,
        },
    };
    const options = event.options || {};
    if (event.form === 'names') {
        answer.outcome = 'names';
        return answer;
    }
    if (event.form === 'execSync' || event.form === 'execFileSync') {
        try {
            const out = event.form === 'execSync'
                ? execSync(event.command, options)
                : execFileSync(event.file, event.args, options);
            answer.outcome = 'returned';
            answer.isBuffer = Buffer.isBuffer(out);
            answer.stdout = text(out);
        } catch (error) {
            answer.outcome = 'threw';
            answer.reported = reported(error);
            answer.stdout = text(error.stdout);
            answer.stderr = text(error.stderr);
        }
        return answer;
    }
    if (event.form === 'spawnSync') {
        const result = spawnSync(event.file, event.args, options);
        answer.outcome = 'result';
        answer.status = result.status;
        answer.signal = result.signal;
        answer.isBuffer = Buffer.isBuffer(result.stdout);
        answer.stdout = text(result.stdout);
        answer.stderr = text(result.stderr);
        answer.pid = result.pid === undefined ? 'undefined' : typeof result.pid;
        answer.reported = reported(result.error);
        return answer;
    }
    if (event.form === 'exec' || event.form === 'execFile') {
        answer.outcome = 'callback';
        await new Promise((resolve) => {
            const seen = (error, stdout, stderr) => {
                answer.reported = reported(error);
                answer.isBuffer = Buffer.isBuffer(stdout);
                answer.stdout = text(stdout);
                answer.stderr = text(stderr);
                resolve();
            };
            if (event.form === 'exec') {
                exec(event.command, options, seen);
            } else {
                execFile(event.file, event.args, options, seen);
            }
        });
        return answer;
    }
    // The asynchronous forms: the caller is handed the child, attaches its handlers to it,
    // and — where the row says so — writes the child's standard input itself.
    answer.outcome = 'event';
    const child = event.form === 'fork'
        ? fork(event.file, event.args, options)
        : spawn(event.file, event.args, options);
    let out = '';
    let errors = '';
    if (child.stdout !== null) {
        child.stdout.on('data', (chunk) => { out += chunk.toString(); });
    }
    if (child.stderr !== null) {
        child.stderr.on('data', (chunk) => { errors += chunk.toString(); });
    }
    const written = typeof event.input === 'string' ? event.input : '';
    if (written !== '' && child.stdin !== null) {
        child.stdin.write(written);
        child.stdin.end();
    }
    await new Promise((resolve) => {
        child.on('error', (error) => {
            answer.reported = reported(error);
        });
        child.on('exit', (code, signal) => {
            answer.exited = { code: code, signal: signal };
        });
        child.on('close', (code, signal) => {
            answer.closed = { code: code, signal: signal };
            held(answer, child);
            resolve();
        });
    });
    answer.stdout = out;
    answer.stderr = errors;
    answer.killed = child.kill();
    return answer;
};
"#;

/// The names every row asserts the module exports, whatever it then calls.
const NAMES: &[&str] = &[
    "ChildProcess",
    "exec",
    "execFile",
    "execFileSync",
    "execSync",
    "fork",
    "spawn",
    "spawnSync",
];

/// Assert the import itself succeeded and the module's whole surface is there, which is what
/// every row of both tables shares.
fn imported(case: &str, signal: &Option<String>, payload: &Value) {
    assert_eq!(
        *signal, None,
        "case {case:?}: expected the handler to run to completion, got {signal:?} with {payload}"
    );
    assert_eq!(
        payload["loaded"],
        json!(true),
        "case {case:?}: expected the module to have been imported at module scope, got {payload}"
    );
    for name in NAMES {
        assert_eq!(
            payload["names"][*name],
            json!("function"),
            "case {case:?}: expected the module to export {name:?}, got {payload}"
        );
    }
}

/// One row of the first table: which entry point the handler calls, with what, and what the
/// program it ran came to.
struct Ran {
    case: &'static str,
    form: &'static str,
    /// The command line a row that takes one states.
    command: &'static str,
    /// The file and arguments a row that names a program states.
    file: &'static str,
    args: &'static [&'static str],
    /// The options the row passes, as the handler is given them.
    options: Value,
    /// What the caller writes to the child's standard input, for a row that writes it.
    input: &'static str,
    /// How the answer arrives: `names`, `returned`, `result`, `callback` or `event`.
    outcome: &'static str,
    /// The exit status the program came to.
    status: i64,
    /// What it wrote to standard output.
    stdout: &'static str,
    /// Whether that stream is answered as BYTES, which is what an entry point answers where
    /// the caller asked for no encoding.
    bytes: bool,
}

/// Every program below is one the execution environment really has: a utility of its system
/// directories (source: the sandbox's own `/bin` and `/usr/bin`, which are what the documented
/// `PATH` names), or a command line its own shell performs.
fn ran_rows() -> Vec<Ran> {
    vec![
        Ran {
            case: "the module's own names, with nothing called",
            form: "names",
            command: "",
            file: "",
            args: &[],
            options: json!({}),
            input: "",
            outcome: "names",
            status: 0,
            stdout: "",
            bytes: false,
        },
        // The call the recorded behaviour is about: a command line, synchronously, through the
        // default shell — which performs the arithmetic expansion itself.
        Ran {
            case: "a command line run synchronously through the default shell",
            form: "execSync",
            command: "echo $((6*7))",
            file: "",
            args: &[],
            options: json!({}),
            input: "",
            outcome: "returned",
            status: 0,
            stdout: "42\n",
            bytes: true,
        },
        Ran {
            case: "the same command line answered in the encoding the caller asked for",
            form: "execSync",
            command: "echo $((6*7))",
            file: "",
            args: &[],
            options: json!({ "encoding": "utf8" }),
            input: "",
            outcome: "returned",
            status: 0,
            stdout: "42\n",
            bytes: false,
        },
        Ran {
            case: "the same command line through the shell the options name",
            form: "execSync",
            command: "echo $((6*7))",
            file: "",
            args: &[],
            options: json!({ "shell": "/bin/bash" }),
            input: "",
            outcome: "returned",
            status: 0,
            stdout: "42\n",
            bytes: true,
        },
        Ran {
            case: "a utility of the sandbox named by its path, synchronously",
            form: "execFileSync",
            command: "",
            file: "/bin/echo",
            args: &["hello", "world"],
            options: json!({}),
            input: "",
            outcome: "returned",
            status: 0,
            stdout: "hello world\n",
            bytes: true,
        },
        Ran {
            case: "the same utility named by its bare name, found on the environment's PATH",
            form: "execFileSync",
            command: "",
            file: "echo",
            args: &["bare"],
            options: json!({}),
            input: "",
            outcome: "returned",
            status: 0,
            stdout: "bare\n",
            bytes: true,
        },
        // The environment's own shell, started as a child the way a program that builds its own
        // command line starts one.
        Ran {
            case: "a shell spawned synchronously, whose result carries what it came to",
            form: "spawnSync",
            command: "",
            file: "sh",
            args: &["-c", "echo nested"],
            options: json!({}),
            input: "",
            outcome: "result",
            status: 0,
            stdout: "nested\n",
            bytes: true,
        },
        Ran {
            case: "a utility spawned synchronously, reading what its caller piped it",
            form: "spawnSync",
            command: "",
            file: "wc",
            args: &["-l"],
            options: json!({ "input": "one\ntwo\n" }),
            input: "",
            outcome: "result",
            status: 0,
            stdout: "2\n",
            bytes: true,
        },
        // The asynchronous forms answer their streams as TEXT, which is what those default to.
        Ran {
            case: "a command line with a callback",
            form: "exec",
            command: "echo asynchronous",
            file: "",
            args: &[],
            options: json!({}),
            input: "",
            outcome: "callback",
            status: 0,
            stdout: "asynchronous\n",
            bytes: false,
        },
        Ran {
            case: "a utility with arguments and a callback",
            form: "execFile",
            command: "",
            file: "echo",
            args: &["with", "a", "callback"],
            options: json!({}),
            input: "",
            outcome: "callback",
            status: 0,
            stdout: "with a callback\n",
            bytes: false,
        },
        Ran {
            case: "a utility spawned asynchronously, reported on the child itself",
            form: "spawn",
            command: "",
            file: "echo",
            args: &["evented"],
            options: json!({}),
            input: "",
            outcome: "event",
            status: 0,
            stdout: "evented\n",
            bytes: false,
        },
        // `options.shell` makes the program and its arguments ONE command line.
        Ran {
            case: "a program spawned asynchronously through a shell",
            form: "spawn",
            command: "",
            file: "echo",
            args: &["through", "a", "shell"],
            options: json!({ "shell": true }),
            input: "",
            outcome: "event",
            status: 0,
            stdout: "through a shell\n",
            bytes: false,
        },
        Ran {
            case: "a utility spawned asynchronously, reading what its caller wrote to it",
            form: "spawn",
            command: "",
            file: "wc",
            args: &["-l"],
            options: json!({}),
            input: "one\ntwo\nthree\n",
            outcome: "event",
            status: 0,
            stdout: "3\n",
            bytes: false,
        },
    ]
}

/// Every entry point of `child_process` runs one program of this execution environment and
/// reports what it came to through its own channel.
#[tokio::test]
async fn every_child_process_entry_point_runs_a_program_of_this_environment() {
    let router = router();
    let function = "child-process-runner";
    create_function(
        &router,
        "the module imported at module scope",
        function,
        ENTRY_POINT_HANDLER,
    )
    .await;
    for row in ran_rows() {
        let case = row.case;
        let (signal, payload) = invoke(
            &router,
            case,
            function,
            &json!({
                "form": row.form,
                "command": row.command,
                "file": row.file,
                "args": row.args,
                "options": row.options,
                "input": row.input,
            }),
        )
        .await;
        imported(case, &signal, &payload);
        assert_eq!(
            payload["outcome"],
            json!(row.outcome),
            "case {case:?}: expected the answer to arrive as {:?}, got {payload}",
            row.outcome
        );
        if row.outcome == "names" {
            continue;
        }
        assert_eq!(
            payload["reported"],
            Value::Null,
            "case {case:?}: expected the program to have run with nothing reported against it, \
             got {payload}"
        );
        assert_eq!(
            payload["stdout"],
            json!(row.stdout),
            "case {case:?}: expected the program's own output, got {payload}"
        );
        if row.outcome != "event" {
            assert_eq!(
                payload["isBuffer"],
                json!(row.bytes),
                "case {case:?}: expected the stream to be answered as bytes={}, got {payload}",
                row.bytes
            );
        }
        match row.outcome {
            "result" => {
                assert_eq!(
                    payload["status"],
                    json!(row.status),
                    "case {case:?}: expected the status the program exited with, got {payload}"
                );
                assert_eq!(
                    payload["signal"],
                    Value::Null,
                    "case {case:?}: nothing signalled the child, got {payload}"
                );
                assert_eq!(
                    payload["pid"],
                    json!("number"),
                    "case {case:?}: expected a child that ran to report an id, got {payload}"
                );
            }
            "event" => {
                assert_eq!(
                    payload["exited"],
                    json!({ "code": row.status, "signal": Value::Null }),
                    "case {case:?}: expected the child to exit with its own status, got {payload}"
                );
                assert_eq!(
                    payload["closed"],
                    json!({ "code": row.status, "signal": Value::Null }),
                    "case {case:?}: expected the child to close with that status, got {payload}"
                );
                assert_eq!(
                    payload["streams"],
                    json!(false),
                    "case {case:?}: expected a child that started to hold its streams, got \
                     {payload}"
                );
                assert_eq!(
                    payload["pid"],
                    json!("number"),
                    "case {case:?}: expected a child that ran to report an id, got {payload}"
                );
                assert_eq!(
                    payload["isChildProcess"],
                    json!(true),
                    "case {case:?}: expected the child to be a ChildProcess, got {payload}"
                );
            }
            _ => {}
        }
    }
}

/// One row of the second table: which entry point the handler calls, with what, how the
/// failure it reports is expected to arrive, and which file would have been executed.
struct Refused {
    case: &'static str,
    form: &'static str,
    /// The file and arguments the row names.
    file: &'static str,
    args: &'static [&'static str],
    /// How the failure arrives: `threw`, `result`, `callback` or `event`.
    outcome: &'static str,
    /// The file the failure names as the one that would have been executed.
    path: &'static str,
    /// The arguments it names beside that file.
    spawnargs: &'static [&'static str],
    /// The syscall the failure names, which is also what opens its message.
    syscall: &'static str,
    /// The code of the failure: the file that is not there for a name this environment has no
    /// program for, and the system call that is not there for a program it HAS and this
    /// emulator performs nothing of.
    code: &'static str,
    /// The number beside that code, as node carries it: negated.
    errno: i64,
}

/// The two codes a call that started no child is reported with, and the numbers beside them.
const NOT_FOUND: &str = "ENOENT";
const NOT_FOUND_ERRNO: i64 = -2;
const NO_ENGINE: &str = "ENOSYS";
const NO_ENGINE_ERRNO: i64 = -38;

fn refused_rows() -> Vec<Refused> {
    vec![
        // The installer a bundled custom-resource provider carries: a program the sandbox
        // really has and this emulator performs nothing of.
        Refused {
            case: "a program the sandbox has and no engine performs, named by its path",
            form: "execFileSync",
            file: "/usr/bin/npm",
            args: &["install", "@aws-sdk/client-s3"],
            outcome: "threw",
            path: "/usr/bin/npm",
            spawnargs: &["install", "@aws-sdk/client-s3"],
            syscall: "spawnSync /usr/bin/npm",
            code: NO_ENGINE,
            errno: NO_ENGINE_ERRNO,
        },
        // The one synchronous entry point that does NOT throw: what did not start is carried
        // in the result it answers with.
        Refused {
            case: "the same program spawned synchronously, whose result carries the failure",
            form: "spawnSync",
            file: "npm",
            args: &["--version"],
            outcome: "result",
            path: "npm",
            spawnargs: &["--version"],
            syscall: "spawnSync npm",
            code: NO_ENGINE,
            errno: NO_ENGINE_ERRNO,
        },
        // A name NOTHING of this environment provides: the command search ends with nothing,
        // which is the file that is not there rather than a capability refusal.
        Refused {
            case: "a layer path holding no program at all",
            form: "execFileSync",
            file: "/opt/bin/absent-tool",
            args: &[],
            outcome: "threw",
            path: "/opt/bin/absent-tool",
            spawnargs: &[],
            syscall: "spawnSync /opt/bin/absent-tool",
            code: NOT_FOUND,
            errno: NOT_FOUND_ERRNO,
        },
        Refused {
            case: "a bare name nothing on the environment's PATH provides",
            form: "spawnSync",
            file: "absent-tool",
            args: &["--once"],
            outcome: "result",
            path: "absent-tool",
            spawnargs: &["--once"],
            syscall: "spawnSync absent-tool",
            code: NOT_FOUND,
            errno: NOT_FOUND_ERRNO,
        },
        Refused {
            case: "a program with arguments and a callback",
            form: "execFile",
            file: "git",
            args: &["status", "--short"],
            outcome: "callback",
            path: "git",
            spawnargs: &["status", "--short"],
            syscall: "spawn git",
            code: NO_ENGINE,
            errno: NO_ENGINE_ERRNO,
        },
        Refused {
            case: "a program spawned asynchronously, reported on the child itself",
            form: "spawn",
            file: "python3",
            args: &["-c", "print(1)"],
            outcome: "event",
            path: "python3",
            spawnargs: &["-c", "print(1)"],
            syscall: "spawn python3",
            code: NO_ENGINE,
            errno: NO_ENGINE_ERRNO,
        },
        // A fork runs the node interpreter itself on the module it names, which is the one
        // program of this environment this emulator has no engine for.
        Refused {
            case: "a module forked, which would run the interpreter itself",
            form: "fork",
            file: "./worker.js",
            args: &["--once"],
            outcome: "event",
            path: INTERPRETER,
            spawnargs: &["./worker.js", "--once"],
            syscall: "spawn /var/lang/bin/node",
            code: NO_ENGINE,
            errno: NO_ENGINE_ERRNO,
        },
    ]
}

/// An entry point naming a program this environment does not run starts no child at all, and
/// reports that through its own channel with nothing about a run invented for it.
#[tokio::test]
async fn an_entry_point_naming_a_program_this_environment_does_not_run_reports_no_child() {
    let router = router();
    let function = "child-process-refusals";
    create_function(
        &router,
        "the module imported at module scope",
        function,
        ENTRY_POINT_HANDLER,
    )
    .await;
    for row in refused_rows() {
        let case = row.case;
        let (signal, payload) = invoke(
            &router,
            case,
            function,
            &json!({
                "form": row.form,
                "command": "",
                "file": row.file,
                "args": row.args,
                "options": json!({}),
                "input": "",
            }),
        )
        .await;
        imported(case, &signal, &payload);
        assert_eq!(
            payload["outcome"],
            json!(row.outcome),
            "case {case:?}: expected the failure to arrive as {:?}, got {payload}",
            row.outcome
        );
        let reported = &payload["reported"];
        assert_eq!(
            reported["code"],
            json!(row.code),
            "case {case:?}: expected the code of the failure, got {payload}"
        );
        assert_eq!(
            reported["errno"],
            json!(row.errno),
            "case {case:?}: expected the negated number beside the code, got {payload}"
        );
        assert_eq!(
            reported["syscall"],
            json!(row.syscall),
            "case {case:?}: expected the failing syscall to name the file, got {payload}"
        );
        assert_eq!(
            reported["message"],
            json!(format!("{} {}", row.syscall, row.code)),
            "case {case:?}: expected the message node words a spawn failure with, got {payload}"
        );
        assert_eq!(
            reported["path"],
            json!(row.path),
            "case {case:?}: expected the file that would have been executed, got {payload}"
        );
        assert_eq!(
            reported["spawnargs"],
            json!(row.spawnargs),
            "case {case:?}: expected the arguments it would have been executed with, got \
             {payload}"
        );
        assert_eq!(
            reported["isError"],
            json!(true),
            "case {case:?}: expected the failure to be an Error, got {payload}"
        );
        match row.outcome {
            // Nothing ran, so there is no status, no signal and no output to report.
            "result" => {
                for absent in ["status", "signal", "stdout", "stderr"] {
                    assert_eq!(
                        payload[absent],
                        Value::Null,
                        "case {case:?}: expected no {absent} for a child that did not start, \
                         got {payload}"
                    );
                }
                assert_eq!(
                    payload["pid"],
                    json!("undefined"),
                    "case {case:?}: expected no process id, got {payload}"
                );
            }
            // The callback is handed the failure and the empty output of each stream, which
            // is what a node program reads off one.
            "callback" => {
                for empty in ["stdout", "stderr"] {
                    assert_eq!(
                        payload[empty],
                        json!(""),
                        "case {case:?}: expected no {empty} for a child that did not start, got \
                         {payload}"
                    );
                }
            }
            // A synchronous form throws, and the failure asserted above is the whole of what
            // it reports.
            "threw" => {}
            // The child emits the failure and then closes with no code and no signal, and
            // holds none of the three streams a started child has.
            _ => {
                assert_eq!(
                    payload["closed"],
                    json!({ "code": Value::Null, "signal": Value::Null }),
                    "case {case:?}: expected the child to close with no code and no signal, got \
                     {payload}"
                );
                assert_eq!(
                    payload["exited"],
                    Value::Null,
                    "case {case:?}: nothing started, so nothing exited, got {payload}"
                );
                assert_eq!(
                    payload["streams"],
                    json!(true),
                    "case {case:?}: expected a child that did not start to hold no streams, got \
                     {payload}"
                );
                assert_eq!(
                    payload["pid"],
                    json!("undefined"),
                    "case {case:?}: expected no process id, got {payload}"
                );
                assert_eq!(
                    payload["spawnfile"],
                    json!(row.path),
                    "case {case:?}: expected the child to report the file it was built for, got \
                     {payload}"
                );
                assert_eq!(
                    payload["isChildProcess"],
                    json!(true),
                    "case {case:?}: expected the child to be a ChildProcess, got {payload}"
                );
                assert_eq!(
                    payload["killed"],
                    json!(false),
                    "case {case:?}: nothing was started, so no signal is delivered, got \
                     {payload}"
                );
            }
        }
    }
}

/// One row of the third table: the entry point, the ceiling the caller takes and what it is
/// answered of the stream.
struct Bounded {
    case: &'static str,
    form: &'static str,
    command: &'static str,
    options: Value,
    /// How the answer arrives: `returned`, `threw` or `callback`.
    outcome: &'static str,
    /// Whether the stream went over the ceiling the caller took.
    over: bool,
    /// What the caller reads of the stream, whole or cut to that ceiling.
    stdout: &'static str,
}

/// The error node reports for a stream larger than its caller takes, and the code beside it.
const OVER_MESSAGE: &str = "stdout maxBuffer length exceeded";
const OVER_CODE: &str = "ERR_CHILD_PROCESS_STDIO_MAXBUFFER";

/// RULE: what a caller takes of a child's output is its own `maxBuffer` ("the largest amount of
/// data in bytes allowed on stdout or stderr. If exceeded, the child process is terminated and
/// any output is truncated") — a stream over it is cut to it and the overflow is reported
/// through that entry point's own channel, and a stream inside it is answered whole.
///
/// The rows differ along the entry point, the channel the overflow arrives on and whether the
/// stream is over the ceiling at all: the program writes the same lines in each.
#[tokio::test]
async fn a_stream_larger_than_the_caller_takes_is_truncated_and_reported() {
    let rows = [
        Bounded {
            case: "a synchronous call whose output is over the ceiling it took",
            form: "execSync",
            command: "seq 1 100",
            options: json!({ "maxBuffer": 10 }),
            outcome: "threw",
            over: true,
            stdout: "",
        },
        Bounded {
            case: "a call with a callback whose output is over the ceiling it took",
            form: "exec",
            command: "seq 1 100",
            options: json!({ "maxBuffer": 10 }),
            outcome: "callback",
            over: true,
            // The first ten bytes of the lines the program wrote, which is what a truncated
            // stream carries.
            stdout: "1\n2\n3\n4\n5\n",
        },
        Bounded {
            case: "the same output inside the ceiling the caller took",
            form: "execSync",
            command: "seq 1 100",
            options: json!({ "maxBuffer": 65536, "encoding": "utf8" }),
            outcome: "returned",
            over: false,
            stdout: "1\n2\n3\n4\n5\n",
        },
    ];
    let router = router();
    let function = "child-process-bounded";
    create_function(
        &router,
        "the module imported at module scope",
        function,
        ENTRY_POINT_HANDLER,
    )
    .await;
    for row in rows {
        let case = row.case;
        let (signal, payload) = invoke(
            &router,
            case,
            function,
            &json!({
                "form": row.form,
                "command": row.command,
                "file": "",
                "args": [],
                "options": row.options,
                "input": "",
            }),
        )
        .await;
        imported(case, &signal, &payload);
        assert_eq!(
            payload["outcome"],
            json!(row.outcome),
            "case {case:?}: expected the answer to arrive as {:?}, got {payload}",
            row.outcome
        );
        if row.over {
            assert_eq!(
                payload["reported"]["code"],
                json!(OVER_CODE),
                "case {case:?}: expected the code node reports for an overrun stream, got \
                 {payload}"
            );
            assert_eq!(
                payload["reported"]["message"],
                json!(OVER_MESSAGE),
                "case {case:?}: expected the message node words it with, got {payload}"
            );
        } else {
            assert_eq!(
                payload["reported"],
                Value::Null,
                "case {case:?}: a stream inside the ceiling is nothing to report, got {payload}"
            );
        }
        let read = payload["stdout"].as_str().unwrap_or_default();
        if row.outcome == "callback" {
            assert_eq!(
                read, row.stdout,
                "case {case:?}: expected the stream cut to the ceiling, got {read:?}"
            );
        } else if !row.over {
            assert!(
                read.starts_with(row.stdout) && read.ends_with("100\n"),
                "case {case:?}: expected the whole of what the program wrote, got {read:?}"
            );
        }
    }
}

/// The handler of the fourth test: a child writes to the one writable directory and to a
/// read-only mount, and the handler reads both back through its own filesystem.
const WRITING_HANDLER: &str = r#"
'use strict';

const { execSync } = require('child_process');
const fs = require('fs');

exports.handler = async (event) => {
    const answer = {};
    // What the child left on the ephemeral storage is what the handler reads afterwards.
    execSync('echo left-by-the-child > ' + event.path);
    answer.read = fs.readFileSync(event.path, 'utf8');
    // The child reads what the HANDLER wrote, too: one filesystem, both ways.
    fs.writeFileSync(event.other, 'written-by-the-handler\n');
    answer.piped = execSync('cat ' + event.other).toString();
    // A path the child spelled with a `.` segment is the SAME file of this storage as its
    // canonical spelling, which is where the handler reads it back.
    execSync('echo spelled > /tmp/./spelled-by-the-child.txt');
    answer.spelled = fs.readFileSync('/tmp/spelled-by-the-child.txt', 'utf8');
    // A write to a read-only mount fails for the child exactly as it fails for the handler,
    // and the status says so.
    try {
        execSync('echo overwritten > /var/task/index.js');
        answer.readOnly = 'exited 0';
    } catch (error) {
        answer.readOnly = String(error.status);
    }
    answer.unchanged = fs.readFileSync('/var/task/index.js', 'utf8').indexOf('execSync') >= 0;
    return answer;
};
"#;

/// A child runs over the FILESYSTEM of this execution environment: what it writes under the
/// one writable directory is what the handler reads afterwards, what the handler wrote is what
/// the child reads, and a write to a read-only mount fails for the child as it does for the
/// handler.
#[tokio::test]
async fn a_child_runs_over_the_filesystem_of_this_execution_environment() {
    let router = router();
    let case = "a child writing the ephemeral storage";
    let function = "child-process-writer";
    create_function(&router, case, function, WRITING_HANDLER).await;
    let (signal, payload) = invoke(
        &router,
        case,
        function,
        &json!({ "path": "/tmp/left-by-the-child.txt", "other": "/tmp/from-the-handler.txt" }),
    )
    .await;
    assert_eq!(
        signal, None,
        "case {case:?}: expected the handler to run to completion, got {signal:?} with {payload}"
    );
    assert_eq!(
        payload["read"],
        json!("left-by-the-child\n"),
        "case {case:?}: expected the handler to read the file the child left, got {payload}"
    );
    assert_eq!(
        payload["piped"],
        json!("written-by-the-handler\n"),
        "case {case:?}: expected the child to read the file the handler wrote, got {payload}"
    );
    assert_eq!(
        payload["spelled"],
        json!("spelled\n"),
        "case {case:?}: expected the file the child wrote under a `.` segment to be the one the \
         handler reads at its canonical path, got {payload}"
    );
    assert_ne!(
        payload["readOnly"],
        json!("exited 0"),
        "case {case:?}: expected the write to the read-only mount to fail the child, got \
         {payload}"
    );
    assert_eq!(
        payload["unchanged"],
        json!(true),
        "case {case:?}: expected the read-only mount to be unchanged, got {payload}"
    );
}

/// The handler the fourth table runs: the shape a bundled custom-resource provider takes.
///
/// Its module body imports the child-process entry point its SDK installer uses, the handler
/// tries that install, falls back to the SDK the runtime itself supplies when the install does
/// not succeed, and then makes the API call the resource was declared for — reading the
/// client's own resolved configuration the way a v3 consumer reads it.
const PROVIDER_HANDLER: &str = r#"
'use strict';

const { execSync } = require('child_process');
const { existsSync } = require('fs');

// The SDK an installer-carrying provider calls with: the latest release where it could be
// installed, and the one the runtime supplies otherwise.
async function loadAwsSdk(packageName, installLatestAwsSdk, loader) {
    const load = (specifier) => (loader === 'require'
        ? Promise.resolve(require(specifier))
        : import(specifier));
    try {
        if (!installLatestAwsSdk) {
            return { sdk: await load(packageName), installed: 'not-asked-for' };
        }
        execSync(
            'HOME=/tmp npm install ' + packageName + ' --omit=dev --no-save --prefix /tmp'
        );
        return { sdk: await load('/tmp/node_modules/' + packageName), installed: 'installed' };
    } catch (error) {
        // The fallback the installer takes, which is why the import must not fail.
        return { sdk: await load(packageName), installed: String(error.status) };
    }
}

exports.handler = async (event) => {
    const loaded = await loadAwsSdk(event.package, event.installLatestAwsSdk, event.loader);
    const entries = Object.entries(loaded.sdk);
    const client = entries.find(([name]) => name.endsWith('Client') && name !== 'Client');
    const wanted = (event.action.charAt(0).toUpperCase() + event.action.slice(1) + 'Command')
        .toLowerCase();
    const command = entries.find(([name]) => name.toLowerCase() === wanted);
    const calling = new client[1]({ apiVersion: event.apiVersion, region: event.region });
    const answered = await calling.send(new command[1](event.parameters));
    return {
        installed: loaded.installed,
        installedPackage: existsSync('/tmp/node_modules/' + event.package),
        client: client[0],
        command: command[0],
        apiVersion: calling.config.apiVersion,
        regionProvider: typeof calling.config.region,
        region: await calling.config.region().catch(() => 'unresolved'),
        status: answered.$metadata.httpStatusCode,
    };
};
"#;

/// One row of the fourth table: whether the provider was asked to install the latest SDK, and
/// how it loads the package.
struct ProviderRow {
    case: &'static str,
    install_latest: bool,
    loader: &'static str,
    /// The key the item it writes carries, so each row's write is its own.
    key: &'static str,
    /// What the row expects the install attempt to have come to.
    installed: &'static str,
}

/// The status a shell gives a command its own search found nothing for: "if the command name
/// is not found, the exit status shall be 127" — which is what the installer's command line
/// comes to in an execution environment with no such program installed.
const NOT_FOUND_STATUS: &str = "127";

fn provider_rows() -> Vec<ProviderRow> {
    vec![
        ProviderRow {
            case: "a provider asked to install the latest SDK, loading with require",
            install_latest: true,
            loader: "require",
            key: "installed-require",
            installed: NOT_FOUND_STATUS,
        },
        ProviderRow {
            case: "a provider asked to install the latest SDK, loading with a dynamic import",
            install_latest: true,
            loader: "import",
            key: "installed-import",
            installed: NOT_FOUND_STATUS,
        },
        ProviderRow {
            case: "a provider that was not asked to install anything, loading with require",
            install_latest: false,
            loader: "require",
            key: "preinstalled-require",
            installed: "not-asked-for",
        },
        ProviderRow {
            case: "a provider that was not asked to install anything, loading with an import",
            install_latest: false,
            loader: "import",
            key: "preinstalled-import",
            installed: "not-asked-for",
        },
    ]
}

/// The table the provider-shaped handler seeds, as its own declaration states it.
const TABLE: &str = "child-process-provider-items";

/// A handler shaped like a bundled custom-resource provider — module-scope child-process
/// import, an install attempt, the fallback to the runtime's own SDK — runs to completion and
/// the write it makes is held by the owning service.
#[tokio::test]
async fn a_provider_shaped_handler_falls_back_to_the_runtime_sdk_and_writes_through_it() {
    let router = router();
    let case = "the provider-shaped handler";
    dynamodb(
        &router,
        case,
        "CreateTable",
        &json!({
            "TableName": TABLE,
            "KeySchema": [{ "AttributeName": "id", "KeyType": "HASH" }],
            "AttributeDefinitions": [{ "AttributeName": "id", "AttributeType": "S" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let function = "child-process-provider";
    create_function(&router, case, function, PROVIDER_HANDLER).await;
    // "You can perform read and write operations only on an ACTIVE table", so the write waits
    // for the status the clock owes rather than racing it.
    let deadline = std::time::Instant::now() + ACTIVE_DEADLINE;
    loop {
        let described = dynamodb(&router, case, "DescribeTable", &json!({ "TableName": TABLE })).await;
        if described["Table"]["TableStatus"] == json!("ACTIVE") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the table never became ACTIVE: {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    for row in provider_rows() {
        let case = row.case;
        let (signal, payload) = invoke(
            &router,
            case,
            function,
            &json!({
                "package": "@aws-sdk/client-dynamodb",
                "installLatestAwsSdk": row.install_latest,
                "loader": row.loader,
                "action": "putItem",
                "apiVersion": "2012-08-10",
                "region": REGION,
                "parameters": {
                    "TableName": TABLE,
                    "Item": {
                        "id": { "S": row.key },
                        "status": { "S": "active" },
                    },
                },
            }),
        )
        .await;
        assert_eq!(
            signal, None,
            "case {case:?}: expected the provider-shaped handler to run to completion, got \
             {signal:?} with {payload}"
        );
        assert_eq!(
            payload["installed"],
            json!(row.installed),
            "case {case:?}: expected the install attempt to come to {:?}, got {payload}",
            row.installed
        );
        // Nothing was installed, so nothing is there: the fallback is the runtime's own SDK.
        assert_eq!(
            payload["installedPackage"],
            json!(false),
            "case {case:?}: nothing was installed, so no package is on the filesystem, got \
             {payload}"
        );
        assert_eq!(
            payload["client"],
            json!("DynamoDBClient"),
            "case {case:?}: expected the client the package exports, got {payload}"
        );
        assert_eq!(
            payload["command"],
            json!("PutItemCommand"),
            "case {case:?}: expected the command class of the declared action, got {payload}"
        );
        // A v3 client's resolved configuration: the options it was built with, with the
        // Region normalised into the provider `await client.config.region()` reads.
        assert_eq!(
            payload["apiVersion"],
            json!("2012-08-10"),
            "case {case:?}: expected the client to report the apiVersion it was built with, got \
             {payload}"
        );
        assert_eq!(
            payload["regionProvider"],
            json!("function"),
            "case {case:?}: expected config.region to be the provider a v3 client normalises it \
             into, got {payload}"
        );
        assert_eq!(
            payload["region"],
            json!(REGION),
            "case {case:?}: expected the provider to answer the Region the client was built \
             with, got {payload}"
        );
        assert_eq!(
            payload["status"],
            json!(200),
            "case {case:?}: expected the API call to have been answered, got {payload}"
        );
        // What the TABLE holds, read where a client reads it: a handler that answered without
        // doing the work fails here.
        let read = dynamodb(
            &router,
            case,
            "GetItem",
            &json!({ "TableName": TABLE, "Key": { "id": { "S": row.key } } }),
        )
        .await;
        assert_eq!(
            read["Item"]["status"],
            json!({ "S": "active" }),
            "case {case:?}: expected the item the provider wrote to be on the table, got {read}"
        );
    }
}
