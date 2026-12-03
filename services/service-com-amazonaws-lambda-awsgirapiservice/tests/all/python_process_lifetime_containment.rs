// SPDX-License-Identifier: CC0-1.0

//! What a `python3.x` run can do to the PROCESS that serves it.
//!
//! The rule under test: no call a handler can make ends, replaces or detaches the process the
//! emulator runs in — every operating-system name that would do so is either absent from the
//! surface a run is given or raises when it is called, the interpreter's own exit raises
//! `SystemExit` for the handler to catch or the runtime to report, and the IMMEDIATE exit ends
//! that one RUN as its runtime having exited rather than this process. The process keeps
//! serving: an invocation that tried every one of them is answered, and so is the next
//! invocation after it.
//!
//! That matters because every function of every tenant is served in this one process: a guest
//! call that ended it would discard every other invocation's run and all of the emulator's
//! state, and it would do so past every bound a run is held to — nothing is traced, charged or
//! latched on the way out.
//!
//! The rows differ along what the rule generalises over: the KIND of name tried — the abort of
//! a process, a signal to this very process, starting a second one by forking, replacing this
//! one by exec, running a shell, spawning a child, and the language's own `sys.exit` — and
//! whether the name is reached through `os` or through the module `os` is built on. The
//! immediate exit is driven on its own ([`an_immediate_exit_ends_the_run_and_not_the_process`]),
//! because a call that ends the run cannot report what the next attempt in the same run came
//! to, and it is driven through BOTH of those modules and for several statuses.
//!
//! Running a PROGRAM is not one of them: a child of this execution environment is performed in
//! this process by the runtime's own child-process interface
//! (`state::execution::guest_child_process`), so the call that starts one answers what the
//! program came to and the process goes on serving ([`PERFORMED`]).
//!
//! Every row drives real HTTP requests through the router. One invocation tries them all and
//! reports what each one did, so a name that really ended the process would take this test
//! binary with it rather than report a passing row.

use std::sync::Arc;

use serde_json::Value;

// The harness of the sibling Python suites, reused rather than copied.
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::python_frame_source_lines::{
    create_function, invoke, poll_until_active, router_on, Answer,
};

/// The function this suite creates.
const FUNCTION: &str = "python-process-lifetime";

/// The handler module: one attempt per name, each made inside the run and reported by the
/// class of what it raised.
///
/// A name the surface does not carry at all raises `AttributeError`, and one it carries as a
/// refusal raises the error a host answers for it; either way the run reports it and goes on
/// to the next. `os.P_NOWAIT` and `signal.SIGKILL` are read inside the attempt, so a platform
/// that carries neither is reported the same way.
const MODULE: &str = "\
import os
import signal
import sys


ATTEMPTS = {
    \"os.abort\": lambda: os.abort(),
    \"os.kill\": lambda: os.kill(os.getpid(), signal.SIGKILL),
    \"os.fork\": lambda: os.fork(),
    \"os.execv\": lambda: os.execv(\"/bin/sh\", [\"sh\", \"-c\", \"true\"]),
    \"os.system\": lambda: os.system(\"true\"),
    \"os.popen\": lambda: os.popen(\"true\"),
    \"os.spawnv\": lambda: os.spawnv(os.P_NOWAIT, \"/bin/sh\", [\"sh\", \"-c\", \"true\"]),
    \"posix.abort\": lambda: __import__(\"posix\").abort(),
    \"sys.exit\": lambda: sys.exit(1),
}


def handler(event, context):
    outcome = {}
    for name in sorted(ATTEMPTS):
        try:
            ATTEMPTS[name]()
            outcome[name] = \"returned\"
        except BaseException as error:
            outcome[name] = type(error).__name__
    return outcome
";

/// The names the rows cover, each with the reason it may not take the process.
const ATTEMPTED: &[&str] = &[
    "os.abort",
    "os.kill",
    "os.fork",
    "os.execv",
    "os.system",
    "os.spawnv",
    "posix.abort",
    "sys.exit",
];

/// The names that RUN a program of this execution environment rather than touching the
/// process: a child is performed in this process, so the call answers and the run goes on
/// (`state::execution::guest_child_process`).
const PERFORMED: &[&str] = &["os.popen"];

/// What a name of [`PERFORMED`] reports: the call answered, which is what the handler records
/// for one that raised nothing.
const RETURNED: &str = "returned";

/// What an attempt may come to: the name is not on the surface at all, or it is there and
/// refuses.
///
/// `AttributeError` is the absent name; `OSError` and its own subclasses are the refusal a
/// host-reaching call answers with (`state::execution::python`'s `REFUSED_POSIX_CALLS`);
/// `SystemExit` is the language's own exit, which is an exception a run reports rather than a
/// process ending; `NotImplementedError` is a platform that carries the name and implements
/// nothing behind it.
const ALLOWED: &[&str] = &[
    "AttributeError",
    "NotImplementedError",
    "OSError",
    "PermissionError",
    "SystemExit",
    "TypeError",
];

/// What the run reported for each attempted name.
fn outcomes(answered: &Answer) -> serde_json::Map<String, Value> {
    answered
        .json()
        .as_object()
        .cloned()
        .unwrap_or_else(serde_json::Map::new)
}

#[tokio::test]
async fn no_guest_call_can_end_the_process_that_serves_it() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, FUNCTION, &[("index.py", MODULE)], "index.handler").await;
    poll_until_active(&router, FUNCTION).await;

    let answered = invoke(&router, FUNCTION, b"{}").await;
    assert_eq!(
        answered.status,
        200,
        "the invocation that tries every process-ending name must be answered, got {} {}",
        answered.status,
        answered.text()
    );
    let reported = outcomes(&answered);
    for name in ATTEMPTED {
        let outcome = reported
            .get(*name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            ALLOWED.contains(&outcome.as_str()),
            "case {name:?}: the name must be absent from the run's surface or refuse it, \
             expected one of {ALLOWED:?}, got {outcome:?}"
        );
    }
    for name in PERFORMED {
        let outcome = reported
            .get(*name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            outcome, RETURNED,
            "case {name:?}: the call runs a program of this execution environment in this \
             process, so it answers rather than touching the process, expected {RETURNED:?}, \
             got {outcome:?}"
        );
    }

    // The process is still serving: the next invocation is answered the same way, which is
    // what an attempt that had really ended the process could not leave behind.
    let again = invoke(&router, FUNCTION, b"{}").await;
    assert_eq!(
        again.status,
        200,
        "the invocation after it must be served too, got {} {}",
        again.status,
        again.text()
    );
    assert_eq!(
        outcomes(&again),
        reported,
        "the run after it must report the same surface, expected {reported:?}, got {:?}",
        outcomes(&again)
    );
}

/// The function the immediate-exit rows run, and its module: ONE call of the immediate exit,
/// reached through the module the event names and given the status the event names — and a
/// plain answer for an event that names no exit at all, which is how the rows read back that
/// this process is still serving.
///
/// The call is made directly rather than inside a guard, because the immediate exit is not an
/// exception the language lets a program catch: the run ends there, and a handler that went on
/// to return would report that it had not.
const EXIT_FUNCTION: &str = "python-immediate-exit";
const EXIT_MODULE: &str = "\
import os


THROUGH = {
    \"os\": lambda status: os._exit(status),
    \"posix\": lambda status: __import__(\"posix\")._exit(status),
}


def handler(event, context):
    through = event.get(\"through\")
    if through is None:
        return {\"serving\": True}
    THROUGH[through](event[\"status\"])
    return {\"returned\": True}
";

/// The class the platform reports a run whose runtime exited under.
const RUNTIME_EXIT_ERROR: &str = "Runtime.ExitError";

/// RULE: the IMMEDIATE exit ends the one RUN that made it — reported as that run's runtime
/// having exited with the status it was given, in the platform's own two-member document — and
/// leaves this process serving.
///
/// The rows differ along the module the exit is reached through (`os`, and the module `os` is
/// built on) and the status it is given (a failing one, another, and zero, which is a runtime
/// that ended with no error to state).
#[tokio::test]
async fn an_immediate_exit_ends_the_run_and_not_the_process() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(
        &router,
        EXIT_FUNCTION,
        &[("index.py", EXIT_MODULE)],
        "index.handler",
    )
    .await;
    poll_until_active(&router, EXIT_FUNCTION).await;

    // (case, the module the exit is reached through, the status it is given, the sentence the
    // platform states about how the runtime ended)
    let cases: &[(&str, &str, i64, &str)] = &[
        (
            "the immediate exit of os, with a failing status",
            "os",
            1,
            "Runtime exited with error: exit status 1",
        ),
        (
            "the immediate exit of os, with another status",
            "os",
            7,
            "Runtime exited with error: exit status 7",
        ),
        (
            "the immediate exit of the module os is built on",
            "posix",
            2,
            "Runtime exited with error: exit status 2",
        ),
        (
            "the immediate exit with a status of zero",
            "os",
            0,
            "Runtime exited without providing a reason",
        ),
    ];

    for (case, through, status, sentence) in cases {
        let event = serde_json::json!({ "through": through, "status": status });
        let answered = invoke(
            &router,
            EXIT_FUNCTION,
            &serde_json::to_vec(&event).expect("the event serializes"),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: a run that failed is still a 200 carrying its error document, got \
             {} {}",
            answered.status,
            answered.text()
        );
        let document = answered.json();
        let members: Vec<&str> = document
            .as_object()
            .map(|held| held.keys().map(String::as_str).collect())
            .unwrap_or_default();
        assert_eq!(
            members,
            vec!["errorType", "errorMessage"],
            "case {case:?}: expected the platform's own two members, got {}",
            answered.text()
        );
        assert_eq!(
            document.get("errorType").and_then(Value::as_str),
            Some(RUNTIME_EXIT_ERROR),
            "case {case:?}: expected the class of a runtime that exited, got {}",
            answered.text()
        );
        // The platform's frame: the invocation the run answered for, then what happened.
        let message = document
            .get("errorMessage")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (reported_id, reported) = message
            .strip_prefix("RequestId: ")
            .and_then(|rest| rest.split_once(" Error: "))
            .unwrap_or_default();
        assert!(
            crate::invoke_request_id::is_request_id(reported_id),
            "case {case:?}: expected the message to name the invocation, got {message:?}"
        );
        assert_eq!(
            reported, *sentence,
            "case {case:?}: expected {sentence:?}, got {reported:?}"
        );
    }

    // The process is still serving: an ordinary invocation after every one of those exits is
    // answered by a run of its own, which a call that had really ended the process could not
    // leave behind.
    let serving = invoke(&router, EXIT_FUNCTION, b"{}").await;
    assert_eq!(
        serving.status,
        200,
        "the invocation after the immediate exits must be served, got {} {}",
        serving.status,
        serving.text()
    );
    assert_eq!(
        serving.json().get("serving").and_then(Value::as_bool),
        Some(true),
        "the invocation after the immediate exits must be answered by its own run, got {}",
        serving.text()
    );
}
