// SPDX-License-Identifier: CC0-1.0

//! The CODE an `InlineCode` flow node carries, RUN — and the value its last expression came
//! to, which is what the node hands on.
//!
//! Inline code is the one kind of work a flow node delegates to NOTHING outside the flow
//! service: the node's configuration carries the program itself
//! (`InlineCodeFlowNodeConfiguration`'s `code` and `language`, whose one value is
//! [`PYTHON_3`]), so the program is really executed here and the node's output is whatever it
//! computed. Nothing is synthesised for it: a program that raises produces no value and fails
//! the node.
//!
//! # The engine is NOT this module's
//!
//! No second execution substrate is introduced here. The interpreter is
//! [`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::python`] — the one
//! contained RustPython this workspace already holds for running caller-supplied Python,
//! driven exactly as the Amazon Bedrock AgentCore code interpreter and the Amazon EMR
//! notebook plane drive it. Everything that CONTAINS and BOUNDS a run therefore lives in
//! that one module and is maintained once: its native modules are an allow-list with no
//! socket, subprocess, memory-map, native-library or thread module in it, its `posix` is
//! that crate's own with every host-reaching call refused, every way of opening a HOST file
//! is taken away before any program code runs, and the deadline, traced-step, memory,
//! recursion and output bounds are enforced in host code the program cannot reach —
//! including the latch that makes a stopped run's answer that stop whatever the program
//! catches.
//!
//! What this module adds is the flow node's own wiring, and nothing else:
//!
//! * the KERNEL ([`KERNEL_SOURCE`]) — ordinary Python, handed to the interpreter as the
//!   module the run resolves: it binds the values that arrived at the node under the names
//!   the node's own inputs carry, executes the node's code against that one namespace, and
//!   answers with what its LAST EXPRESSION evaluated to;
//! * the host-side bounds around the run: it happens on a thread of its own with the stack a
//!   run of caller-supplied code is given, under a ceiling on how many such runs this
//!   process stands an interpreter up for at once, and this call waits for its answer no
//!   longer than every span the engine spends on one run — standing the interpreter up,
//!   reading the program's imports, then the program's own wall clock — and a grace on top of
//!   them; past that the run has been given up on, its thread keeps its slot until it really
//!   ends, and the node is failed rather than left waiting.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ::serde_json::Value;

use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::package::PackageModule;
use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::python::{
    self, Budget, Completion,
};
use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    ENVIRONMENT_BUILD_SPAN, INIT_PHASE_LIMIT,
};

/// The `SupportedLanguages` value an inline-code node's configuration names, and the only one
/// the build-time model declares (`smithy_query(query="shape",shape="SupportedLanguages")` ->
/// Python_3).
pub const PYTHON_3: &str = "Python_3";

/// The module the kernel is handed to the interpreter as, and the entry point it resolves in
/// it.
const KERNEL_MODULE: &str = "flow_inline_code.py";

/// See [`KERNEL_MODULE`].
const KERNEL_HANDLER: &str = "flow_inline_code.run";

/// The member of the kernel's answer that carries what the code's last expression came to.
const COMPUTED_MEMBER: &str = "value";

/// The stack the thread one run happens on is given.
///
/// CHOSEN: the interpreter is recursive over the program's own syntax, so a run needs more
/// stack than a request thread carries; it is the same order as the stack this emulator gives
/// any other run of caller-supplied code.
const RUN_STACK_BYTES: usize = 16 * 1024 * 1024;

/// How long the code of one node may run for.
///
/// An EMULATOR bound, not an AWS one: the code runs in this process, so a loop with no exit
/// would otherwise hold a thread for ever. Long enough for any value a node of a flow
/// computes.
const RUN_WALL_CLOCK: Duration = Duration::from_secs(5);

/// How much longer than its own wall clock a run is waited for before it is given up on.
///
/// CHOSEN: a run stops at the next event its interpreter delivers after the deadline, and the
/// interpreter is then finalized, so the answer of a stopped run arrives a little after its
/// wall clock rather than at it.
const RUN_GRACE: Duration = Duration::from_secs(5);

/// How long this call waits for the thread one run happens on before it gives up on it.
///
/// DERIVED, not chosen: the code's own span is only the last of the spans the engine spends on
/// one run. Before a line of it is read, the interpreter it runs in is built
/// ([`ENVIRONMENT_BUILD_SPAN`]) and the kernel's own imports are read in it
/// ([`INIT_PHASE_LIMIT`]) — work this emulator does on whatever host it is running on, which
/// the engine charges to neither the code's span nor any bound of its own.
const RUN_HOST_WAIT: Duration = ENVIRONMENT_BUILD_SPAN
    .saturating_add(INIT_PHASE_LIMIT)
    .saturating_add(RUN_WALL_CLOCK)
    .saturating_add(RUN_GRACE);

/// How many inline-code nodes this process runs an interpreter for at once.
///
/// Each run holds an interpreter, a thread with [`RUN_STACK_BYTES`] of stack and whatever its
/// code allocated, so what every flow running at once can make this process hold is bounded
/// here rather than by how many flows a client starts.
const MAX_RUNS_AT_ONCE: usize = 2;

/// How long a node waits for one of those slots before its run is reported as one nothing ran.
const SLOT_WAIT: Duration = Duration::from_secs(30);

/// Why the code of an inline-code node produced no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineCodeFailure {
    /// The code RAN and came to no value: it raised, or one of the run's bounds stopped it.
    Ran,
    /// Nothing of the code ran at all — no interpreter could be stood up for it, no slot came
    /// free, or the thread it was on was given up on — with the reason as the detail.
    NotRun(String),
}

/// The slots the inline-code runs of this process share.
fn run_slots() -> &'static Arc<::tokio::sync::Semaphore> {
    static SLOTS: OnceLock<Arc<::tokio::sync::Semaphore>> = OnceLock::new();
    SLOTS.get_or_init(|| Arc::new(::tokio::sync::Semaphore::new(MAX_RUNS_AT_ONCE)))
}

/// Run `code` with `inputs` bound under their own names and answer what its LAST EXPRESSION
/// evaluated to.
///
/// Nothing of the run happens on the async executor and nothing of it happens under a state
/// guard of this service: the interpreter is synchronous and CPU-bound, so it runs on a thread
/// of its own and this call awaits its answer under a ceiling.
pub async fn evaluate(code: &str, inputs: &[(String, Value)]) -> Result<Value, InlineCodeFailure> {
    let event = run_event(code, inputs)?;
    let waited = ::tokio::time::timeout(
        SLOT_WAIT,
        Arc::clone(run_slots()).acquire_owned(),
    )
    .await;
    let Ok(Ok(slot)) = waited else {
        return Err(InlineCodeFailure::NotRun(format!(
            "this emulator runs the code of at most {MAX_RUNS_AT_ONCE} nodes at once, and none \
             of those slots came free"
        )));
    };
    let (sender, receiver) = ::tokio::sync::oneshot::channel();
    let spawned = ::std::thread::Builder::new()
        .name("bedrock-flow-inline-code".to_string())
        .stack_size(RUN_STACK_BYTES)
        .spawn(move || {
            // The slot this run holds goes back where the THREAD ends rather than where the
            // caller stops waiting: the interpreter and what its code allocated live exactly
            // as long as this thread does.
            let _slot = slot;
            let modules = vec![PackageModule {
                path: KERNEL_MODULE.to_string(),
                source: KERNEL_SOURCE.to_string(),
            }];
            let finished = python::run(&python::Run {
                modules: &modules,
                handler: KERNEL_HANDLER,
                // The code sees no variable of this process and none of another flow: an
                // inline-code node is configured with none of its own.
                environment: &BTreeMap::new(),
                // The instruction set the environment the code runs in has. A node names
                // none, so it is the one the engine's own runtime reports when none is named.
                architecture:
                    ::service_com_amazonaws_lambda_awsgirapiservice::state::DEFAULT_ARCHITECTURE,
                event: Some(&event),
                request_id: "",
                invoked_function_arn: "",
                client_context: None,
                tenant_id: None,
                // No Amazon Cognito identity: the run is this service's own, made by no
                // identity a pool vended credentials to.
                cognito_identity: None,
                budget: run_budget(),
                // The code reaches no other service of this emulator: this run is given no
                // seam to dispatch an AWS call on.
                aws: None,
                // It is no Lambda durable execution's run either, so it takes no step of one
                // and checkpoints nothing onto one.
                durable: None,
                // And it mounts no file system: a flow node's code is handed the values that
                // arrived at the node and nothing else.
                file_systems: &[],
            });
            let _ = sender.send(finished.completion);
        });
    if spawned.is_err() {
        return Err(InlineCodeFailure::NotRun(
            "the code could not be given a thread to run on".to_string(),
        ));
    }
    let Ok(Ok(completion)) = ::tokio::time::timeout(RUN_HOST_WAIT, receiver).await else {
        // The run was given up on, or its thread ended without reporting: its thread keeps its
        // slot until it really ends, and the node is failed now. Nothing is known about what
        // the code came to, so no bound of its own is reported for it.
        return Err(InlineCodeFailure::NotRun(
            "the code was given up on: none of its answer was read".to_string(),
        ));
    };
    match completion {
        Completion::Returned(answer) => computed(&answer),
        // The engine's LATCH: a run whose budget was spent came to no value whatever the code
        // went on to return or catch, and a code that raised produced none either.
        Completion::Raised { .. } | Completion::Stopped(_) => Err(InlineCodeFailure::Ran),
        Completion::Internal(reason) => Err(InlineCodeFailure::NotRun(reason)),
        Completion::Streamed { .. } => Err(InlineCodeFailure::NotRun(
            "the code's answer was not the one the kernel reports".to_string(),
        )),
    }
}

/// What the kernel ANSWERED: the value the code's last expression came to.
fn computed(answer: &str) -> Result<Value, InlineCodeFailure> {
    let Ok(answered) = ::serde_json::from_str::<Value>(answer) else {
        // The kernel's answer carries whatever the code computed, so an answer that is not
        // JSON is a value no flow could carry on: the node produced none.
        return Err(InlineCodeFailure::Ran);
    };
    answered.get(COMPUTED_MEMBER).cloned().ok_or_else(|| {
        InlineCodeFailure::NotRun("the code's answer could not be read".to_string())
    })
}

/// How many traced events one run may spend, how much memory it may add to this process, how
/// much of its output is kept, how large its answer may be and how deep it may recurse.
///
/// Every one of them is the EMULATOR's: the code of a node is caller-supplied, so what one
/// node of one run may cost is stated here and enforced by the engine inside the run, in host
/// code the code cannot reach.
fn run_budget() -> Budget {
    Budget {
        wall_clock: RUN_WALL_CLOCK,
        steps: 20_000_000,
        memory_bytes: 256 * 1024 * 1024,
        // A node's code is handed no filesystem, so what it could write to one is the
        // smallest storage the engine serves rather than a share of this process.
        ephemeral_bytes: 1024 * 1024,
        log_bytes: 64 * 1024,
        // The answer is the ONE value the node hands on, so this is what bounds what a node
        // can make a flow carry.
        response_bytes: 1024 * 1024,
        recursion_limit: 2_000,
    }
}

/// The EVENT one run is handed: the node's code, and the values that arrived at the node under
/// the names its own inputs carry.
fn run_event(code: &str, inputs: &[(String, Value)]) -> Result<String, InlineCodeFailure> {
    let bound: ::serde_json::Map<String, Value> = inputs.iter().cloned().collect();
    ::serde_json::to_string(&::serde_json::json!({
        "code": code,
        "inputs": bound,
    }))
    .map_err(|error| {
        InlineCodeFailure::NotRun(format!(
            "the values that arrived at the node could not be handed to its code: {error}"
        ))
    })
}

/// The KERNEL one run resolves: the program that binds the values that arrived at the node,
/// executes the node's own code against them and answers with what its LAST EXPRESSION
/// evaluated to.
///
/// Ordinary Python, the way every module this workspace supplies that interpreter is. It is
/// NOT the containment — that is the engine's, in host code the code cannot reach — it is the
/// NODE: one namespace carrying the arriving values under the names the node's inputs declare,
/// and the value of the code's last expression as the one thing the node produces. A code
/// whose last statement is not an expression computes nothing, which is the absent value this
/// answers with; an exception it raises is left to travel, so the engine reports the run as
/// the raise it was.
const KERNEL_SOURCE: &str = r#"
"""The node one inline-code run happens in."""

import ast


def _split(source):
    """The code before the node's LAST EXPRESSION, and that expression's own source.

    The expression is the value of the node, so it is evaluated rather than executed; what
    precedes it is executed first, against the same namespace. A body whose last statement is
    not an expression computes no value, and the whole of it is executed.
    """
    body = list(ast.parse(source).body)
    if not body:
        return source, None
    last = body[-1]
    if not isinstance(last, ast.Expr):
        return source, None
    lines = source.splitlines(True)
    start = max((last.lineno or 1) - 1, 0)
    end = getattr(last, "end_lineno", None) or len(lines)
    head = "".join(lines[:start])
    tail = "".join(lines[start:end]).strip()
    return head, tail


def run(event, context):
    namespace = {"__name__": "__main__"}
    for name, value in (event.get("inputs") or {}).items():
        namespace[name] = value
    head, expression = _split(event.get("code") or "")
    if head.strip():
        exec(compile(head, "<inlineCode>", "exec"), namespace)
    value = None
    if expression:
        value = eval(compile(expression, "<inlineCode>", "eval"), namespace)
    return {"value": value}
"#;
