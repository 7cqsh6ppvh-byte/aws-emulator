// SPDX-License-Identifier: CC0-1.0

//! The COMMAND plane of an agent runtime: the shell a caller's command line is performed in
//! when it is sent to one of this plane's runtimes.
//!
//! `InvokeAgentRuntimeCommand` carries "the shell command to execute on the agent runtime.
//! This command is executed in the runtime environment and its output is streamed back to
//! the caller" (`smithy_query(query="doc", shape="InvokeAgentRuntimeCommandRequestBody",
//! member="command")`), so the command is PERFORMED here rather than stored: by the one
//! bounded, session-local POSIX shell this workspace drives for every service whose API
//! carries caller-supplied shell text (`service_common::posix_shell_session`), which
//! tokenizes and parses the line with the POSIX/bash grammar and performs its commands in
//! this process. NO HOST PROCESS IS STARTED — nothing here names `std::process::Command` or
//! any other spawn — no host `PATH` is resolved, no host file is opened and no socket is
//! reached: a command naming a program that session does not provide does not run at all and
//! is reported the way a shell reports that.
//!
//! What the command can reach is the RUNTIME SESSION it runs in and nothing else: the
//! session's own working tree ([`super::RuntimeSessionRecord::command_files`]), handed to the
//! shell before the line runs and taken back out of it afterwards — so a file one command
//! wrote is a file the next command of the same session reads, and no command can see
//! another session's — and the environment variables the deployed runtime version configures
//! ([`super::DeployedAgent::environment`]), which are the environment the runtime gives
//! anything running in it.
//!
//! What the shell answers is what the stream reports: the lines the command wrote to standard
//! output, the lines it wrote to standard error, and the status it exited with — `0` for a
//! command that succeeded, the shell's own status for one that failed, and the status a shell
//! answers for a command it could not run when the program a line names is not one of the
//! shell's own utilities.

use std::collections::BTreeMap;
use std::time::Duration;

use ::service_common::posix_shell_session::{
    stream_text, Bounds, OutputLimits, SessionConfig, ShellSession, Statuses,
};

/// `CommandExecutionStatus`'s value for a command that reached its own end (source:
/// `smithy_query(query="shape", shape="CommandExecutionStatus")`, values COMPLETED |
/// TIMED_OUT).
pub const COMMAND_COMPLETED: &str = "COMPLETED";

/// `CommandExecutionStatus`'s value for a command the runtime ended because it took longer
/// than the invocation allowed it, from the same enum.
pub const COMMAND_TIMED_OUT: &str = "TIMED_OUT";

/// How long a command invocation that asks for no `timeout` is allowed, and the bounds on
/// what one may ask for: "the maximum duration in seconds to wait for the command to
/// complete. If the command execution exceeds this timeout, it will be terminated. Default
/// is 300 seconds. Minimum is 1 second. Maximum is 3600 seconds." (`smithy_query(query="doc",
/// shape="InvokeAgentRuntimeCommandRequestBody", member="timeout")`).
pub const DEFAULT_COMMAND_TIMEOUT_SECONDS: i64 = 300;
/// See [`DEFAULT_COMMAND_TIMEOUT_SECONDS`].
pub const MIN_COMMAND_TIMEOUT_SECONDS: i64 = 1;
/// See [`DEFAULT_COMMAND_TIMEOUT_SECONDS`].
pub const MAX_COMMAND_TIMEOUT_SECONDS: i64 = 3_600;

/// The most lines of one stream a command's answer carries, and the most bytes of one line.
///
/// EMULATOR bounds, not modelled ones: the lines travel in this process's memory on their way
/// to the stream, so what a one-line command can make it hold and send is bounded here rather
/// than by the command.
const MAX_OUTPUT_LINES: usize = 2_048;
/// See [`MAX_OUTPUT_LINES`].
const MAX_OUTPUT_LINE_BYTES: usize = 8 * 1024;

/// How many files the working tree of ONE runtime session holds at once, how many bytes one
/// of them may hold, and how many bytes the whole tree may hold.
///
/// EMULATOR ceilings like the two above: the tree is what a caller's commands write, and it
/// is held in this process's memory between the commands of one session, so what it may grow
/// to is decided here.
const MAX_COMMAND_FILES: usize = 256;
/// See [`MAX_COMMAND_FILES`].
const MAX_COMMAND_FILE_BYTES: usize = 256 * 1024;
/// See [`MAX_COMMAND_FILES`].
const MAX_COMMAND_TREE_BYTES: usize = 4 * 1024 * 1024;

/// How many bytes of MEMORY one command of a runtime session may hold at once.
///
/// An EMULATOR bound for the same reason: the command line is the caller's own, so what
/// performing it can make this process hold is decided here, and a command that would go past
/// it is killed where it stands rather than left to allocate on.
const MAX_COMMAND_MEMORY_BYTES: usize = 8 * 1024 * 1024;

/// What one command invocation produced: the two streams, the status it ended with, whether
/// the runtime ENDED it for taking longer than the invocation allowed, and what the command
/// itself stated it took.
#[derive(Debug, Clone)]
pub struct RuntimeCommandRun {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    /// Whether the command was ended for passing the time the invocation allowed it, which is
    /// what makes the answer's status `TIMED_OUT` rather than `COMPLETED`.
    pub timed_out: bool,
    /// What the command's own `sleep` commands stated it took. No thread waited for it: the
    /// invocation honours it by answering no sooner than the time the command stated, which is
    /// what makes a command that waits take that time.
    pub slept: Duration,
}

impl RuntimeCommandRun {
    /// The `CommandExecutionStatus` this run ended in.
    #[must_use]
    pub fn status(&self) -> &'static str {
        if self.timed_out {
            COMMAND_TIMED_OUT
        } else {
            COMMAND_COMPLETED
        }
    }
}

/// How long one command invocation is allowed: what it asked for, inside the published
/// bounds, and the published default for one that asked for nothing.
#[must_use]
pub fn allowed_command_time(timeout_seconds: Option<i32>) -> Duration {
    let asked = i64::from(timeout_seconds.unwrap_or(0));
    let seconds = if timeout_seconds.is_none() || asked <= 0 {
        DEFAULT_COMMAND_TIMEOUT_SECONDS
    } else {
        asked.clamp(MIN_COMMAND_TIMEOUT_SECONDS, MAX_COMMAND_TIMEOUT_SECONDS)
    };
    Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
}

/// Perform `command` in the runtime session whose working tree is `files`, with `environment`
/// as the environment the runtime gives it, allowing it `allowed` of the time its own waits
/// state it took.
///
/// `files` is left holding the tree as the command left it, so the next command of the same
/// session reads what this one wrote and a removal is gone from it. A file whose bytes are not
/// text is not in the tree at all: a shell reads and writes text, so the tree is text.
pub fn run_runtime_command(
    command: &str,
    environment: &BTreeMap<String, String>,
    files: &mut BTreeMap<String, String>,
    allowed: Duration,
) -> RuntimeCommandRun {
    let mut session = ShellSession::new(
        environment.clone(),
        SessionConfig {
            statuses: Statuses::default(),
            bounds: Bounds {
                // The tree IS the session's working tree, so what it may hold is what that
                // tree may hold; the total time a command may STATE is the longest an
                // invocation may allow one, so the allowance below is what ends it.
                files: MAX_COMMAND_FILES,
                file_bytes: MAX_COMMAND_FILE_BYTES,
                tree_bytes: MAX_COMMAND_TREE_BYTES,
                sleep_seconds: u64::try_from(MAX_COMMAND_TIMEOUT_SECONDS).unwrap_or(0),
                ..Bounds::default()
            },
            output: Some(OutputLimits {
                lines: MAX_OUTPUT_LINES,
                line_bytes: MAX_OUTPUT_LINE_BYTES,
            }),
            memory: Some(MAX_COMMAND_MEMORY_BYTES),
        },
    )
    // The environment this command runs in HAS storage of its own — the session's working
    // tree — so the file utilities are commands the shell performs over that tree.
    .with_file_utilities()
    .allowing_time(allowed);

    for (path, text) in files.iter() {
        session.put_file(path, text);
    }

    let status = session.run(command);
    let exit_code = session.exit_status().unwrap_or(status);
    let timed_out = session.ended_for_time();

    // The tree as the command left it, back into the session's working tree.
    *files = session
        .tree_files()
        .into_iter()
        .map(|(path, contents)| (path.to_string(), contents.to_string()))
        .collect();

    RuntimeCommandRun {
        stdout: stream_text(session.output(), session.output_ends_with_newline()),
        stderr: stream_text(session.errors(), session.errors_end_with_newline()),
        exit_code,
        timed_out,
        slept: session.slept(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the allowance is what the invocation asked for inside the published bounds, and
    /// the published default for one that asked for nothing. Rows cover the default, both
    /// published bounds and one value past each of them.
    #[test]
    fn the_allowance_is_what_the_invocation_asked_for_inside_the_published_bounds() {
        // (case, what the body asked for, the seconds allowed)
        let rows: [(&str, Option<i32>, u64); 6] = [
            ("no timeout at all", None, 300),
            ("the published minimum", Some(1), 1),
            ("the published maximum", Some(3_600), 3_600),
            ("one second past the maximum", Some(3_601), 3_600),
            ("one below the minimum", Some(0), 300),
            ("a value in between", Some(42), 42),
        ];
        for (case, asked, expected) in rows {
            let allowed = allowed_command_time(asked);
            assert_eq!(
                allowed.as_secs(),
                expected,
                "case {case:?}: expected {expected}s, got {allowed:?}"
            );
        }
    }

    /// RULE: the command is performed — what it wrote, the status it exited with and what it
    /// left in the session's tree are the shell's own — and the tree persists across the
    /// commands of one session.
    #[test]
    fn a_command_is_performed_and_its_tree_persists() {
        let environment: BTreeMap<String, String> =
            [("AGENT_STAGE".to_string(), "probe".to_string())]
                .into_iter()
                .collect();
        let mut files: BTreeMap<String, String> = BTreeMap::new();

        let wrote = run_runtime_command(
            "echo \"$AGENT_STAGE\" > stage.txt",
            &environment,
            &mut files,
            allowed_command_time(None),
        );
        assert_eq!(
            (wrote.exit_code, wrote.status()),
            (0, COMMAND_COMPLETED),
            "case \"a redirection of the environment\": got {wrote:?}"
        );
        assert_eq!(
            files.get("stage.txt").map(String::as_str),
            Some("probe\n"),
            "case \"a redirection of the environment\": expected the file in the tree, got \
             {files:?}"
        );

        let read = run_runtime_command(
            "cat stage.txt",
            &environment,
            &mut files,
            allowed_command_time(None),
        );
        assert_eq!(
            (read.exit_code, read.stdout.as_str()),
            (0, "probe\n"),
            "case \"the next command of the session\": got {read:?}"
        );

        // A command naming nothing the shell provides did not run, and says so the way a
        // shell says it.
        let unresolved = run_runtime_command(
            "definitely-not-a-utility",
            &environment,
            &mut files,
            allowed_command_time(None),
        );
        assert_eq!(
            unresolved.exit_code, 127,
            "case \"a command nothing resolved\": got {unresolved:?}"
        );
        assert!(
            !unresolved.stderr.is_empty(),
            "case \"a command nothing resolved\": expected a diagnostic, got {unresolved:?}"
        );
    }

    /// RULE: a command whose own waits state more time than the invocation allows it is ENDED
    /// where it stands, so its status is `TIMED_OUT` and what it wrote after that point was
    /// never written.
    #[test]
    fn a_command_past_its_allowance_is_ended_and_reports_timed_out() {
        let environment = BTreeMap::new();
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        let run = run_runtime_command(
            "echo before; sleep 30; echo after",
            &environment,
            &mut files,
            allowed_command_time(Some(1)),
        );
        assert_eq!(
            run.status(),
            COMMAND_TIMED_OUT,
            "case \"a command past its allowance\": got {run:?}"
        );
        assert_eq!(
            run.stdout, "before\n",
            "case \"a command past its allowance\": expected only what it wrote before, got \
             {run:?}"
        );
    }
}
