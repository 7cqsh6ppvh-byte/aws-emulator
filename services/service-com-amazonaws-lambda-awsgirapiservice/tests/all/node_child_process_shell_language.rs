// SPDX-License-Identifier: CC0-1.0

//! What a node handler that SHELLS OUT is answered, over the wire: a `nodejs*` function whose
//! module body imports `child_process` and whose handler hands a COMMAND LINE to it, the shape
//! every handler that drives a bundled tool takes.
//!
//! RULE: a managed runtime's execution environment is an ordinary POSIX sandbox with a shell at
//! `/bin/sh`, so an entry point that takes a command line hands that line to that shell, which
//! PERFORMS the forms of the shell language — expansion, substitution, pipelines, redirections,
//! lists — and what the entry point answers is the output that shell computed and the status it
//! came to; a line whose status is non-zero is thrown as node throws one, carrying that status
//! and what the child had already written.
//!
//! The rows of the first table differ along WHICH form of the shell language computes the
//! answer — arithmetic expansion, a variable the line sets, a command substitution, a pipeline
//! through a utility of the sandbox, a redirection read back, an and-or list — and along how
//! the shell itself was named: the default one the command form uses, the one at its own path,
//! and the one on the environment's `PATH`. The rows of the second table differ along WHERE the
//! non-zero status came from (a command that answers one, the line ending itself, a name the
//! environment has no program for) and along whether the child had written anything before it.
//!
//! The last test is what holds a line whose own text states no end: the bounds are this HOST's,
//! so such a line ends as a child that came to something, with the output a caller keeps bounded
//! — never as a run that went on.
//!
//! What this suite is about is the SHELL LANGUAGE dimension; the sibling suite
//! [`crate::node_child_process_module`] spans the others — which entry point is called, how a
//! program is resolved, how a child that never started is reported, and what a caller's own
//! `maxBuffer` takes — so the recorded `echo $((6*7))` line and the `sh -c` form appear in both,
//! as each table's anchor row.
//!
//! This suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call, Answer};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::node_invoke_run::package;

/// Where `CreateFunction` is bound, and where a function is invoked.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` these functions carry: a managed node release, which is what supplies the
/// child-process module.
const RUNTIME: &str = "nodejs22.x";

/// The header `Invoke` signals a run that failed in.
const FUNCTION_ERROR_HEADER: &str = "x-amz-function-error";

/// The handler both tables run, shaped the way a handler that shells out is written: the module
/// is imported at MODULE SCOPE, the call is wrapped so a failure is reported rather than raised,
/// and everything it answers is read off what the entry point returned or threw.
const SHELLING_HANDLER: &str = r#"
'use strict';

const { execSync, execFileSync } = require('child_process');

exports.handler = async (event) => {
    try {
        const produced = event.file
            ? execFileSync(event.file, event.args || [])
            : execSync(event.command);
        return { stdout: produced.toString() };
    } catch (error) {
        const written = error.stdout;
        return {
            error: error.name,
            message: error.message,
            status: error.status === undefined ? null : error.status,
            stdout: written === undefined || written === null ? null : written.toString(),
        };
    }
};
"#;

/// Lambda alone, mounted the way the production router mounts it.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Create the node function `name` running [`SHELLING_HANDLER`] and wait until Lambda reports it
/// `Active`, which is when a client may invoke it.
async fn given_function(router: &MultiServiceRouter, case: &str, name: &str) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": 30,
            "MemorySize": 512,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&[("index.js", SHELLING_HANDLER)])),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// `Invoke` the function synchronously with `event`: the answer must be the HTTP 200 a run that
/// completed is answered with, and what it carries is the handler's own value.
async fn invoked(router: &MultiServiceRouter, case: &str, name: &str, event: &Value) -> Value {
    let answer: Answer = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        event,
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
        answer.status,
        answer.text()
    );
    assert_eq!(
        answer.header(FUNCTION_ERROR_HEADER),
        None,
        "case {case:?}: expected no function-error signal, got {:?} with {}",
        answer.header(FUNCTION_ERROR_HEADER),
        answer.text()
    );
    answer.json()
}

/// One row of the first table: what the handler hands the child-process module, and what the
/// shell computed for it.
struct Computed {
    case: &'static str,
    /// The command LINE a row that takes one states; empty where the row names a file instead.
    command: &'static str,
    /// The FILE a row names, with its operands — the shell itself, named at its own path or on
    /// the environment's `PATH`.
    file: &'static str,
    args: &'static [&'static str],
    /// The bytes the line wrote to standard output, which is what the entry point answers.
    stdout: &'static str,
}

/// Every form below is the shell language's own, and every utility a line names is one the
/// sandbox has installed in the directories its documented `PATH` carries.
fn computed_rows() -> Vec<Computed> {
    vec![
        // The form the recorded behaviour is about: the shell performs the arithmetic itself.
        Computed {
            case: "arithmetic expansion through the shell the command form uses",
            command: "echo $((6*7))",
            file: "",
            args: &[],
            stdout: "42\n",
        },
        Computed {
            case: "arithmetic over other operands, operators and grouping",
            command: "echo $(( (2 + 3) * 4 - 5 ))",
            file: "",
            args: &[],
            stdout: "15\n",
        },
        Computed {
            case: "a variable the line sets, expanded into a later word",
            command: "greeting=hello; echo \"$greeting world\"",
            file: "",
            args: &[],
            stdout: "hello world\n",
        },
        Computed {
            case: "a command substitution whose output becomes a word",
            command: "echo \"lines=$(seq 4 | wc -l)\"",
            file: "",
            args: &[],
            stdout: "lines=4\n",
        },
        Computed {
            case: "a pipeline, whose last stage is what the line wrote",
            command: "echo lambda | tr a-z A-Z",
            file: "",
            args: &[],
            stdout: "LAMBDA\n",
        },
        Computed {
            case: "a redirection the same line then reads back",
            command: "echo stored > /tmp/note.txt; cat /tmp/note.txt",
            file: "",
            args: &[],
            stdout: "stored\n",
        },
        Computed {
            case: "an and-or list choosing by the status of the command before it",
            command: "false || echo fallback",
            file: "",
            args: &[],
            stdout: "fallback\n",
        },
        // The same line, with the shell named as a program of the sandbox rather than taken as
        // the command form's default.
        Computed {
            case: "the same line handed to the shell at its own path",
            command: "",
            file: "/bin/sh",
            args: &["-c", "echo $((6*7))"],
            stdout: "42\n",
        },
        Computed {
            case: "the same line handed to the shell by its name on the environment's PATH",
            command: "",
            file: "sh",
            args: &["-c", "echo $((6*7))"],
            stdout: "42\n",
        },
    ]
}

/// A command line a handler shells out with is performed by the environment's shell, and what
/// the entry point answers is the output that shell computed.
#[tokio::test]
async fn a_command_line_answers_what_the_environments_shell_computed() {
    let _stream = one_invocation_stream_at_a_time().await;
    let router = router();
    let function = "shell-language-results";
    given_function(&router, "the shelling handler", function).await;

    for row in computed_rows() {
        let case = row.case;
        let payload = invoked(
            &router,
            case,
            function,
            &json!({ "command": row.command, "file": row.file, "args": row.args }),
        )
        .await;
        assert_eq!(
            payload.get("error"),
            None,
            "case {case:?}: expected the call to return what the shell wrote, got {payload}"
        );
        assert_eq!(
            payload["stdout"],
            json!(row.stdout),
            "case {case:?}: expected the shell's own output {:?}, got {payload}",
            row.stdout
        );
    }
}

/// One row of the second table: a line that comes to a non-zero status, and what the entry point
/// throws for it.
struct Failed {
    case: &'static str,
    command: &'static str,
    /// The status the shell came to, which the thrown error carries.
    status: i64,
    /// What the child had written before it failed, carried on that same error.
    stdout: &'static str,
}

/// The statuses below are the shell's own: the status of the last command of the line, the one
/// the line ended itself with, and "the exit status shall be 127" a shell answers for a command
/// name it could not resolve.
fn failed_rows() -> Vec<Failed> {
    vec![
        Failed {
            case: "a line whose last command answers a non-zero status",
            command: "false",
            status: 1,
            stdout: "",
        },
        Failed {
            case: "a line that ends itself with a status of its own",
            command: "exit 3",
            status: 3,
            stdout: "",
        },
        Failed {
            case: "a line that had already written when it failed",
            command: "echo partial; exit 4",
            status: 4,
            stdout: "partial\n",
        },
        Failed {
            case: "a line naming a command this environment has no program for",
            command: "absent-tool-of-no-layer",
            status: 127,
            stdout: "",
        },
    ]
}

/// A line that came to a non-zero status is thrown the way node throws one: the message names
/// the command that failed, and the error carries that status and what the child had written.
#[tokio::test]
async fn a_command_line_that_failed_is_thrown_with_the_status_it_came_to() {
    let _stream = one_invocation_stream_at_a_time().await;
    let router = router();
    let function = "shell-language-failures";
    given_function(&router, "the shelling handler", function).await;

    for row in failed_rows() {
        let case = row.case;
        let payload = invoked(
            &router,
            case,
            function,
            &json!({ "command": row.command, "file": "", "args": [] }),
        )
        .await;
        assert_eq!(
            payload["error"],
            json!("Error"),
            "case {case:?}: expected the entry point to throw, got {payload}"
        );
        assert_eq!(
            payload["status"],
            json!(row.status),
            "case {case:?}: expected the status {} the shell came to, got {payload}",
            row.status
        );
        let message = payload["message"].as_str().unwrap_or_default();
        let named = format!("Command failed: {}", row.command);
        assert!(
            message.starts_with(&named),
            "case {case:?}: expected a message opening {named:?}, got {message:?}"
        );
        assert_eq!(
            payload["stdout"],
            json!(row.stdout),
            "case {case:?}: expected the error to carry {:?} on standard output, got {payload}",
            row.stdout
        );
    }
}

/// One row of the third table: a line whose own text states no end, and nothing about where it
/// stops — that is this host's to say.
struct Unbounded {
    case: &'static str,
    /// The command line, built where a row needs it longer than it is readable.
    command: String,
}

/// How many lines of one stream a child's output keeps, over which a program that wrote more
/// keeps the first of it. Source: the kept-output ceiling the execution environment gives one
/// child (`state::execution::guest_child_process`'s `MAX_CHILD_OUTPUT_LINES`), which is this
/// host's number and not the program's.
const KEPT_OUTPUT_LINES: usize = 1_024;

/// How deeply one child's program may nest, past which the line is not performed at all. Source:
/// the same module's `MAX_CHILD_PROGRAM_NESTING`.
const PROGRAM_NESTING: usize = 256;

fn unbounded_rows() -> Vec<Unbounded> {
    vec![
        Unbounded {
            case: "a loop whose own text states no end",
            command: "while true; do echo x; done".to_string(),
        },
        Unbounded {
            case: "a loop that writes what it computed each turn and tests nothing",
            command: "while :; do echo \"$((1+1))\"; done".to_string(),
        },
        Unbounded {
            case: "a program nesting more groups than one child may carry",
            command: format!(
                "{}echo deep{}",
                "( ".repeat(PROGRAM_NESTING + 64),
                " )".repeat(PROGRAM_NESTING + 64)
            ),
        },
    ]
}

/// A line that states no end of its own is ENDED by this host: the invocation is answered with
/// what the child came to, and the stream the caller is handed carries at most what the host
/// keeps rather than what the line would have written.
///
/// Each row would never be answered at all if those budgets were the program's to spend, so the
/// answer arriving — with no function-error signal, which is what a run that outlived its
/// `Timeout` is reported with — is what this table is for.
#[tokio::test]
async fn a_line_that_states_no_end_is_ended_by_this_hosts_own_bounds() {
    let _stream = one_invocation_stream_at_a_time().await;
    let router = router();
    let function = "shell-language-bounds";
    given_function(&router, "the shelling handler", function).await;

    for row in unbounded_rows() {
        let case = row.case;
        let payload = invoked(
            &router,
            case,
            function,
            &json!({ "command": row.command, "file": "", "args": [] }),
        )
        .await;
        // Either channel is an end: what the child wrote, or the status it was thrown with.
        assert!(
            payload["stdout"].is_string() || payload["status"].is_i64(),
            "case {case:?}: expected the call to end with what the child came to, got {payload}"
        );
        let kept = payload["stdout"].as_str().unwrap_or_default().lines().count();
        assert!(
            kept <= KEPT_OUTPUT_LINES,
            "case {case:?}: expected at most {KEPT_OUTPUT_LINES} kept lines, got {kept}"
        );
    }
}
