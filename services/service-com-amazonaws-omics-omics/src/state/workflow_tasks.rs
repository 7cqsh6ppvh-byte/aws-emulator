// SPDX-License-Identifier: CC0-1.0

//! The TASKS a run performs: what one call of a task does in this process, and the record
//! `ListRunTasks` and `GetRunTask` serve for it.
//!
//! A WDL task is a `command` — shell text — plus the inputs it is given and the outputs it
//! declares. Performing one here means exactly that: the command's placeholders are
//! substituted from the task's own scope ([`super::workflow_expressions`]), the resulting
//! script is performed by the ONE bounded, in-process POSIX shell session this workspace
//! performs caller-supplied shell text with ([`::service_common::posix_shell_session`]), and
//! the task's `output` declarations are then carried out over what that command LEFT — the
//! files it wrote and the two streams it wrote to, which its execution directory holds under
//! the names the standard library's `stdout` and `stderr` give them.
//!
//! No process is started, no host path is opened and no container is pulled: the session
//! runs in this process over a tree of its own, and a command naming anything that session
//! provides no program for is a command that did not run — which is reported as work this
//! emulator did not carry out rather than as a task that succeeded.

use std::collections::BTreeMap;
use std::time::Duration;

use ::service_common::posix_shell_session::{
    stream_text, Bounds, OutputLimits, SessionConfig, ShellSession, Statuses,
};
use ::wdl_ast::v1::{CommandPart, StrippedCommandPart, TaskDefinition};
use ::wdl_ast::AstToken;

use super::workflow_expressions::{
    Budget, Evaluator, FileSpace, Performed, Scope, Unperformed, TASK_STDERR_PATH,
    TASK_STDOUT_PATH,
};
use super::workflow_values::WdlValue;

/// The `TaskStatus` a task of a run still in flight carries, from the modelled `TaskStatus`
/// enum: the run is running, so the tasks it performed are reported as running until the run
/// itself has stopped.
pub const TASK_STATUS_RUNNING: &str = "RUNNING";

/// The `TaskStatus` of a task whose command ran to success and whose outputs were carried
/// out, from the same enum.
pub const TASK_STATUS_COMPLETED: &str = "COMPLETED";

/// The `TaskStatus` of a task whose command ran and ended with a status its definition does
/// not admit, from the same enum.
pub const TASK_STATUS_FAILED: &str = "FAILED";

/// `TaskStatus$failureReason` of a task whose command ended with a non-zero status.
///
/// Inside the modelled `TaskFailureReason` length (1..64). Which task it was, and which
/// status it ended with, are in the task's `statusMessage`, which carries no length bound.
pub const TASK_COMMAND_FAILED_REASON: &str = "The task command ended with a non-zero status.";

/// The most commands ONE task's script may perform.
///
/// The EMULATOR's bound: the script is caller-supplied text, so what one task can cost this
/// process is stated here. Latched by the session itself, so a loop with no end of its own
/// stops at it.
pub const MAX_TASK_COMMANDS: usize = 256;

/// The longest a single task's script may run for.
///
/// The EMULATOR's bound, checked by the session against its own clock: a script past it is
/// ENDED where it stands, so nothing of it after that point is performed. Nothing sleeps for
/// it — it is a deadline, not a wait.
pub const MAX_TASK_COMMAND_TIME: Duration = Duration::from_secs(2);

/// The most bytes ONE task's rendered script may carry, so a declaration cannot build an
/// unbounded program for the session to read.
pub const MAX_TASK_COMMAND_BYTES: usize = 64 * 1024;

/// How many lines of a task's streams are kept, and how many bytes one of them may carry:
/// what a task's outputs are read out of, so the text a `read_string(stdout())` answers is
/// bounded like everything else here.
pub const TASK_OUTPUT_LIMITS: OutputLimits = OutputLimits {
    lines: 256,
    line_bytes: 8 * 1024,
};

/// How many BYTES of memory the environment one task's command runs in gives it.
///
/// The EMULATOR's bound, and a HARD one: the session KILLS a script whose values would take
/// it past this much, which is what keeps a command that grows a value geometrically — a
/// file appended to itself once per command — from growing this process instead.
pub const MAX_TASK_MEMORY_BYTES: usize = 8 * 1024 * 1024;

/// How many files one task's execution directory may hold.
///
/// The EMULATOR's bounds on the tree a task's command writes into, stated here rather than
/// left to the session's own defaults because this tree is COPIED OUT of the session to
/// carry the task's outputs, so what it holds is what this process holds twice.
pub const MAX_TASK_FILES: usize = 64;

/// How many bytes ONE file of that directory may hold.
pub const MAX_TASK_FILE_BYTES: usize = 256 * 1024;

/// How many bytes the WHOLE of that directory may hold, which is also the most that is
/// copied out of the session for the task's outputs to be read from.
pub const MAX_TASK_TREE_BYTES: usize = 1024 * 1024;

/// One task a run really performed: every member `GetRunTask` reports and `ListRunTasks`
/// lists for it.
#[derive(Debug, Clone, Default)]
pub struct RunTask {
    /// The decimal numeric id, as the modelled `TaskId` (`^[0-9]+$`) describes it.
    pub task_id: String,
    pub uuid: String,
    /// The task's name: the name its definition carries, or the call's alias where the
    /// workflow gave it one — which is how a workflow names two calls of one task apart.
    pub name: String,
    /// The terminal `TaskStatus` the performance established, reported once the RUN has
    /// stopped; until then the task is reported [`TASK_STATUS_RUNNING`].
    pub settled_status: String,
    /// The CPU count the task's `runtime`/`requirements` section declared, inside the
    /// modelled `@range(min: 1)`; `None` when it declared none.
    pub cpus: Option<i32>,
    /// The memory in gibibytes the same section declared, inside the modelled
    /// `@range(min: 1)`; `None` when it declared none.
    pub memory: Option<i32>,
    /// The GPU count the same section declared, inside the modelled `@range(min: 0)`.
    pub gpus: Option<i32>,
    /// What is reported about this task; `None` when there is nothing to say about it.
    pub status_message: Option<String>,
    /// Why the task did not succeed, inside the modelled `TaskFailureReason` length.
    pub failure_reason: Option<String>,
}

impl RunTask {
    /// The `TaskStatus` to report for this task while the run it belongs to holds
    /// `run_status`.
    ///
    /// A task is a step of the run: while the run is still running its tasks are running,
    /// and the status the performance settled on is reported once the run has stopped. A
    /// run that has not reached `RUNNING` reports no tasks at all
    /// ([`super::Run::reported_tasks`]), so there is no earlier state to report here.
    pub fn reported_status(&self, run_status: &str) -> String {
        if super::is_terminal_run_status(run_status) {
            self.settled_status.clone()
        } else {
            TASK_STATUS_RUNNING.to_string()
        }
    }
}

/// One performed task: its record, and the outputs its `output` section produced.
#[derive(Debug, Clone)]
pub struct PerformedTask {
    pub task: RunTask,
    /// The task's outputs, which the workflow reads by the call's name.
    pub outputs: BTreeMap<String, WdlValue>,
}

/// Perform one call of `definition`, with `supplied` the inputs the call named.
///
/// In order: the task's inputs are settled (the call's value, else the declaration's own
/// default, else a required input nothing supplied, which is work this emulator cannot carry
/// out); its private declarations are carried out; its command is rendered and performed;
/// and its outputs are carried out over what that command left.
///
/// `Err` is work that was not carried out at all — a form this emulator does not perform, a
/// command nothing resolved, a bound spent. A task whose command RAN and ended with a status
/// its definition does not admit is `Ok` with a [`TASK_STATUS_FAILED`] record: that task was
/// carried out, and it failed.
pub fn perform_task(
    definition: &TaskDefinition,
    supplied: &Scope,
    budget: &mut Budget,
    task_id: String,
    uuid: String,
    name: String,
) -> Performed<PerformedTask> {
    let mut scope: Scope = Scope::new();
    if let Some(inputs) = definition.input() {
        for declaration in inputs.declarations() {
            budget.spend()?;
            let declared = declaration.name().text().to_string();
            if let Some(value) = supplied.get(&declared) {
                scope.insert(declared, value.clone());
                continue;
            }
            match declaration.expr() {
                Some(expr) => {
                    let value = Evaluator {
                        scope: &scope,
                        files: None,
                        budget,
                    }
                    .value(&expr)?;
                    scope.insert(declared, value);
                }
                // An unbound declaration of an optional type is the absent value; one of a
                // required type is an input the call had to supply.
                None if declaration.ty().is_optional() => {
                    scope.insert(declared, WdlValue::None);
                }
                None => {
                    return Err(Unperformed::new("a task input nothing supplied"));
                }
            }
        }
    }
    for declaration in definition.declarations() {
        budget.spend()?;
        let value = Evaluator {
            scope: &scope,
            files: None,
            budget,
        }
        .value(&declaration.expr())?;
        scope.insert(declaration.name().text().to_string(), value);
    }

    let requirements = declared_requirements(definition, &scope, budget)?;
    let script = render_command(definition, &scope, budget)?;
    let performed = perform_command(&script, &scope)?;

    let mut task = RunTask {
        task_id,
        uuid,
        name,
        settled_status: TASK_STATUS_COMPLETED.to_string(),
        cpus: requirements.cpus,
        memory: requirements.memory,
        gpus: requirements.gpus,
        status_message: None,
        failure_reason: None,
    };
    // A command naming something the session resolved nothing for did not run at all, so
    // nothing is reported about it as if it had.
    if performed.unresolved > 0 {
        return Err(Unperformed::new("a command nothing here provides"));
    }
    if performed.status != 0 {
        task.settled_status = TASK_STATUS_FAILED.to_string();
        task.failure_reason = Some(TASK_COMMAND_FAILED_REASON.to_string());
        task.status_message = Some(format!(
            "The command of task {} ended with status {}.",
            task.name, performed.status
        ));
        return Ok(PerformedTask {
            task,
            outputs: BTreeMap::new(),
        });
    }

    let mut outputs = BTreeMap::new();
    if let Some(section) = definition.output() {
        for declaration in section.declarations() {
            budget.spend()?;
            let value = Evaluator {
                scope: &scope,
                files: Some(&performed.files),
                budget,
            }
            .value(&declaration.expr())?;
            outputs.insert(declaration.name().text().to_string(), value);
        }
    }
    Ok(PerformedTask { task, outputs })
}

/// The compute a task's `runtime` or `requirements` section declared, as the run task
/// members report it.
#[derive(Debug, Clone, Copy, Default)]
struct DeclaredRequirements {
    cpus: Option<i32>,
    memory: Option<i32>,
    gpus: Option<i32>,
}

/// Read the task's declared compute out of whichever of the two sections it carries.
///
/// `runtime` is the `version 1.0`/`1.1` form and `requirements` the `1.2` one; both state
/// the same keys for these three (`cpu`, `memory`, `gpu`), so both are read. A memory value
/// is either a number of gibibytes or the string form the language allows ("4 GB"), whose
/// leading number is what the reported member carries.
fn declared_requirements(
    definition: &TaskDefinition,
    scope: &Scope,
    budget: &mut Budget,
) -> Performed<DeclaredRequirements> {
    let mut declared = DeclaredRequirements::default();
    let mut items: Vec<(String, ::wdl_ast::v1::Expr)> = Vec::new();
    if let Some(section) = definition.runtime() {
        for item in section.items() {
            items.push((item.name().text().to_string(), item.expr()));
        }
    }
    if let Some(section) = definition.requirements() {
        for item in section.items() {
            items.push((item.name().text().to_string(), item.expr()));
        }
    }
    for (name, expr) in &items {
        budget.spend()?;
        // A requirement this emulator reports nothing for is not performed: the value is
        // only read for the three members the task record carries.
        if !matches!(name.as_str(), "cpu" | "memory" | "gpu" | "gpuCount") {
            continue;
        }
        let value = Evaluator {
            scope,
            files: None,
            budget,
        }
        .value(expr)?;
        let count = whole_number(&value);
        match name.as_str() {
            "cpu" => declared.cpus = count.map(|count| count.max(1)),
            "memory" => declared.memory = count.map(|count| count.max(1)),
            _ => declared.gpus = count.map(|count| count.max(0)),
        }
    }
    Ok(declared)
}

/// The whole number a declared requirement states: a number, or the leading number of the
/// string form the language allows for memory.
fn whole_number(value: &WdlValue) -> Option<i32> {
    match value {
        WdlValue::Int(number) => i32::try_from(*number).ok(),
        WdlValue::Float(number) => Some(number.ceil() as i32),
        WdlValue::String(text) => {
            let digits: String = text
                .trim()
                .chars()
                .take_while(|character| character.is_ascii_digit())
                .collect();
            digits.parse().ok()
        }
        _ => None,
    }
}

/// The script one task's `command` section states, with every placeholder substituted.
///
/// The section's own leading-whitespace stripping is the parser's
/// (`CommandSection::strip_whitespace`), which is what makes a heredoc command indented
/// inside the document read as the program its author wrote. A section that cannot be
/// stripped — one whose placeholders sit where the parser cannot settle the indentation — is
/// read part by part instead.
fn render_command(
    definition: &TaskDefinition,
    scope: &Scope,
    budget: &mut Budget,
) -> Performed<String> {
    let section = definition
        .command()
        .ok_or_else(|| Unperformed::new("a task with no command section"))?;
    let mut script = String::new();
    match section.strip_whitespace() {
        Some(parts) => {
            for part in parts {
                budget.spend()?;
                match part {
                    StrippedCommandPart::Text(text) => script.push_str(&text),
                    StrippedCommandPart::Placeholder(placeholder) => {
                        let text = Evaluator {
                            scope,
                            files: None,
                            budget,
                        }
                        .command_placeholder(&placeholder)?;
                        script.push_str(&text);
                    }
                }
                if script.len() > MAX_TASK_COMMAND_BYTES {
                    return Err(Unperformed::new("a command longer than one run may build"));
                }
            }
        }
        None => {
            let heredoc = section.is_heredoc();
            for part in section.parts() {
                budget.spend()?;
                match part {
                    CommandPart::Text(text) => text.unescape_to(heredoc, &mut script),
                    CommandPart::Placeholder(placeholder) => {
                        let text = Evaluator {
                            scope,
                            files: None,
                            budget,
                        }
                        .command_placeholder(&placeholder)?;
                        script.push_str(&text);
                    }
                }
                if script.len() > MAX_TASK_COMMAND_BYTES {
                    return Err(Unperformed::new("a command longer than one run may build"));
                }
            }
        }
    }
    Ok(script)
}

/// What performing one task's script came to.
struct PerformedCommand {
    /// The status the script ended with: the status of its last line, or of the first line
    /// that failed.
    status: i32,
    /// How many of its commands named something nothing resolved.
    unresolved: usize,
    /// The task's execution directory afterwards: the files the script wrote, beside its two
    /// collected streams.
    files: FileSpace,
}

/// Perform `script` in one bounded, in-process shell session.
///
/// The session is given the task's own declarations as its variables, which is the
/// environment a task's command is run with, and the file utilities over its own tree, which
/// is the execution directory the command writes into. Its lines are performed in order and
/// the first one that fails ENDS the script, which is how a task's command script is run;
/// the status that line ended with is the task's.
///
/// EVERY dimension of it is bounded: how many commands it performs, how long it may run,
/// how much of its streams is kept, how much memory the environment gives it
/// ([`MAX_TASK_MEMORY_BYTES`], which the session enforces by killing a script that goes past
/// it) and how large the tree it writes may grow. `Err` when the directory it left is past
/// what one task may carry out of the session — a task whose files this process will not
/// hold is work that was not carried out, not a task that succeeded.
fn perform_command(script: &str, scope: &Scope) -> Performed<PerformedCommand> {
    let variables: BTreeMap<String, String> = scope
        .iter()
        .filter_map(|(name, value)| value.text().map(|text| (name.clone(), text)))
        .collect();
    let config = SessionConfig {
        statuses: Statuses::default(),
        bounds: Bounds {
            commands: MAX_TASK_COMMANDS,
            files: MAX_TASK_FILES,
            file_bytes: MAX_TASK_FILE_BYTES,
            tree_bytes: MAX_TASK_TREE_BYTES,
            ..Bounds::default()
        },
        output: Some(TASK_OUTPUT_LIMITS),
        memory: Some(MAX_TASK_MEMORY_BYTES),
    };
    let mut session = ShellSession::new(variables, config)
        .with_file_utilities()
        .reporting_both_streams()
        .allowing_time(MAX_TASK_COMMAND_TIME);
    let mut status = 0;
    for line in script.lines() {
        if line.trim().is_empty() {
            continue;
        }
        status = session.run(line);
        if status != 0 {
            break;
        }
    }
    let mut files = FileSpace::default();
    let mut copied = 0usize;
    for (path, contents) in session.tree_files() {
        copied += path.len() + contents.len();
        if copied > MAX_TASK_TREE_BYTES {
            return Err(Unperformed::new("more files than one task may leave"));
        }
        files.files.insert(path.to_string(), contents.to_string());
    }
    // Each stream is collected into the execution directory as the BYTES the command wrote
    // to it, which are terminated by a newline only when the command's own last write to
    // that stream was: the session answers that for each of its two streams, so what
    // `read_string(stdout())` and `read_lines(stdout())` are carried out over is the text
    // the command really left.
    files.files.insert(
        TASK_STDOUT_PATH.to_string(),
        stream_text(session.output(), session.output_ends_with_newline()),
    );
    files.files.insert(
        TASK_STDERR_PATH.to_string(),
        stream_text(session.errors(), session.errors_end_with_newline()),
    );
    Ok(PerformedCommand {
        status,
        unresolved: session.unresolved_commands(),
        files,
    })
}
