// SPDX-License-Identifier: CC0-1.0

//! The PROCESS NAMESPACE a container's processes live in, and the listing a program inside the
//! container reads them back with.
//!
//! # The rule this module implements
//!
//! A container that is running is a container whose processes exist: the program its image was
//! exec'd with is the first process of its namespace, every utility that program forks is a
//! process beside it while it runs, and a program that reads the process table sees exactly the
//! processes of the namespace it is in — its own among them.
//!
//! WHICH namespace a container's processes live in is what the task definition's `pidMode`
//! decides: "the process namespace to use for the containers in the task ... If `host` is
//! specified, all containers within the tasks that specified the `host` PID mode on the same
//! container instance share the same process namespace with the host Amazon EC2 instance. If
//! `task` is specified, all containers within the specified task share the same process
//! namespace. If no value is specified, the The default is a private namespace for each
//! container" (`TaskDefinition$pidMode`). So the namespace is keyed by the container INSTANCE
//! for `host`, by the TASK for `task` and by the CONTAINER itself for a definition that states
//! none ([`pid_namespace_key`]) — which is what makes the sidecar the member's own
//! documentation names ("monitoring sidecars might need `pidMode` to access information about
//! other containers running in the same task") see its siblings' processes, and a container of
//! a definition stating no `pidMode` see only its own.
//!
//! What the namespace holds is only what this emulator really runs: the sessions it is
//! performing for the containers of that namespace ([`super::container_shell`]) and the
//! utilities those sessions are running right now. A process leaves the table when it ends, so
//! what a listing writes is the set of processes that were there when it ran. The HOST's own
//! processes are not among them for a `host`-mode namespace: this emulator runs no host, so it
//! holds none of its processes and invents none.
//!
//! # Bounds
//!
//! A namespace numbers its processes from [`INIT_PID`] and wraps at
//! [`PROCESS_NAMESPACE_PID_MAX`], holds at most [`MAX_PROCESSES_PER_NAMESPACE`] of them at
//! once, and keeps at most [`MAX_PROCESS_ARGS_BYTES`] of each one's command line.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The process id the FIRST process of a namespace takes: the init process of a PID namespace
/// is PID 1, which for a container of a private namespace is the program its image was exec'd
/// with.
pub const INIT_PID: i64 = 1;

/// The parent reported for a process whose parent is OUTSIDE this namespace — a container's own
/// first process, whose parent is the runtime that started the container — which is what
/// `/proc` reports for one: PID 0 is no process of the namespace.
///
/// It is also what a session that is not in the table itself reports as the parent of what it
/// runs ([`super::container_shell`]): a parent id that is not in the namespace says that, where
/// one belonging to another process would not.
pub const OUTSIDE_PARENT_PID: i64 = 0;

/// The value at which a namespace's process ids WRAP AROUND, so the highest id a process takes
/// is one below it.
///
/// Linux publishes it as `/proc/sys/kernel/pid_max`: "this file specifies the value at which
/// PIDs wrap around ... the default value for this file, 32768, results in the same range of
/// PIDs as on earlier kernels" (proc(5)), so a namespace of a container this emulator runs
/// numbers its processes in the range a program inside a container reads them in.
pub const PROCESS_NAMESPACE_PID_MAX: i64 = 32_768;

/// The id allocation goes back to once it has wrapped: the low ids belong to the processes that
/// started with the namespace, so a wrap does not land on them while they are still running.
const FIRST_WRAPPED_PID: i64 = 300;

/// How many processes ONE namespace holds at once. THIS NUMBER IS THE EMULATOR'S, not a limit
/// of the service: every process in it is a session or a utility this process is really
/// running, and the sessions a task's containers run hold a handful between them, so this is
/// far above what a container of this emulator reaches. A fork past it is not recorded, and the
/// listing then writes the processes that are.
pub const MAX_PROCESSES_PER_NAMESPACE: usize = 512;

/// How many bytes of ONE process's command line a namespace keeps. THIS NUMBER IS THE
/// EMULATOR'S: the line is a word of a program a caller declared, so without a ceiling the
/// table's size would be a caller's. A longer line is kept clipped at a character boundary,
/// exactly as a listing of a long command line is written clipped.
const MAX_PROCESS_ARGS_BYTES: usize = 4096;

/// `PidMode`'s `host` value: the namespace "all containers within the tasks that specified the
/// `host` PID mode on the same container instance share ... with the host Amazon EC2 instance"
/// ([`pid_namespace_key`]). Spelled once here, which the registration's own Fargate rule reads.
pub const PID_MODE_HOST: &str = "host";

/// `PidMode`'s `task` value: "if `task` is specified, all containers within the specified task
/// share the same process namespace."
pub const PID_MODE_TASK: &str = "task";

/// ONE process of a namespace, as a listing writes it.
#[derive(Debug, Clone)]
pub struct ProcessRow {
    /// Its process id, unique inside the namespace while it runs.
    pid: i64,
    /// The process that forked it, and [`OUTSIDE_PARENT_PID`] for one whose parent is outside
    /// this namespace.
    parent_pid: i64,
    /// Its command line: the argument vector it was exec'd with, as the words of that vector
    /// separated by spaces, which is how a process's arguments are written back.
    args: String,
}

impl ProcessRow {
    /// Its process id.
    #[must_use]
    pub fn pid(&self) -> i64 {
        self.pid
    }

    /// The process that forked it.
    #[must_use]
    pub fn parent_pid(&self) -> i64 {
        self.parent_pid
    }

    /// Its command line.
    #[must_use]
    pub fn args(&self) -> &str {
        &self.args
    }
}

/// The processes of ONE namespace, by their process ids.
#[derive(Debug, Default)]
struct NamespaceProcesses {
    /// The id allocation starts looking at, which is one past the last id it handed out.
    next_pid: i64,
    /// The processes that are running right now.
    rows: BTreeMap<i64, ProcessRow>,
}

impl NamespaceProcesses {
    /// The next process id free in this namespace, and `None` for one whose ids are all taken.
    ///
    /// Ids are handed out in order and WRAP at [`PROCESS_NAMESPACE_PID_MAX`], skipping the ones
    /// still in use, which is how a kernel allocates them.
    fn allocate_pid(&mut self) -> Option<i64> {
        let mut candidate = self.next_pid.max(INIT_PID);
        for _ in 0..PROCESS_NAMESPACE_PID_MAX {
            if candidate >= PROCESS_NAMESPACE_PID_MAX {
                candidate = FIRST_WRAPPED_PID;
            }
            if !self.rows.contains_key(&candidate) {
                self.next_pid = candidate.saturating_add(1);
                return Some(candidate);
            }
            candidate = candidate.saturating_add(1);
        }
        None
    }
}

/// A handle onto ONE process namespace, shared by every session whose container is in it: what
/// one container's program forks is what another container of the same namespace lists.
///
/// Cloning it is another handle onto the SAME namespace, which is how the containers that share
/// one are given it ([`pid_namespace_key`]).
#[derive(Debug, Clone, Default)]
pub struct ContainerPidNamespace {
    processes: Arc<Mutex<NamespaceProcesses>>,
}

impl ContainerPidNamespace {
    /// The processes, with a lock poisoned by an earlier panic taken rather than propagated: the
    /// namespace outlives the one session that was forking into it, so one failed command does
    /// not take the table with it.
    fn processes(&self) -> MutexGuard<'_, NamespaceProcesses> {
        self.processes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Put a process running `command_line` into this namespace, forked by `parent_pid`, and
    /// answer the entry that holds it there — dropping the entry is that process ENDING.
    ///
    /// `None` when the namespace is already holding as many processes as it may
    /// ([`MAX_PROCESSES_PER_NAMESPACE`]): nothing is recorded for a process this emulator did
    /// not make room for, rather than an id standing for nothing.
    pub fn fork(&self, command_line: &str, parent_pid: i64) -> Option<ProcessEntry> {
        let mut processes = self.processes();
        if processes.rows.len() >= MAX_PROCESSES_PER_NAMESPACE {
            return None;
        }
        let pid = processes.allocate_pid()?;
        processes.rows.insert(
            pid,
            ProcessRow {
                pid,
                parent_pid,
                args: clipped_command_line(command_line),
            },
        );
        Some(ProcessEntry {
            processes: Arc::clone(&self.processes),
            pid,
        })
    }

    /// Put the FIRST process of a container into this namespace: its parent is the runtime that
    /// started the container, which is outside the namespace ([`OUTSIDE_PARENT_PID`]).
    pub fn start_container_process(&self, command_line: &str) -> Option<ProcessEntry> {
        self.fork(command_line, OUTSIDE_PARENT_PID)
    }

    /// The processes of this namespace right now, in process-id order — what a program reading
    /// the process table inside a container of it sees.
    #[must_use]
    pub fn listing(&self) -> Vec<ProcessRow> {
        self.processes().rows.values().cloned().collect()
    }
}

/// `command_line` clipped to [`MAX_PROCESS_ARGS_BYTES`] at a character boundary.
fn clipped_command_line(command_line: &str) -> String {
    let mut clipped = MAX_PROCESS_ARGS_BYTES.min(command_line.len());
    while clipped > 0 && !command_line.is_char_boundary(clipped) {
        clipped -= 1;
    }
    command_line[..clipped].to_string()
}

/// ONE process, while it is running: dropping it is that process ending, which is what takes it
/// out of the namespace's table.
#[derive(Debug)]
pub struct ProcessEntry {
    /// The table it is in, held so the process leaves it however the session performing it ends.
    processes: Arc<Mutex<NamespaceProcesses>>,
    /// The id it was given.
    pid: i64,
}

impl ProcessEntry {
    /// Its process id — the parent of everything it forks.
    #[must_use]
    pub fn pid(&self) -> i64 {
        self.pid
    }

    /// REPLACE what this process is running with `command_line`, keeping its id: "the `exec`
    /// utility shall ... replace the shell with command without creating a new process", so a
    /// program that exec's one is the SAME process running a different command line.
    pub fn exec_into(&self, command_line: &str) {
        let mut processes = self
            .processes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(row) = processes.rows.get_mut(&self.pid) {
            row.args = clipped_command_line(command_line);
        }
    }
}

impl Drop for ProcessEntry {
    fn drop(&mut self) {
        let mut processes = self
            .processes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        processes.rows.remove(&self.pid);
    }
}

/// The command line a process exec'd with the argument vector `argv` runs under: the words of
/// the vector separated by spaces, which is how a process's arguments are written back to a
/// program that reads them.
#[must_use]
pub fn command_line_of(argv: &[String]) -> String {
    argv.join(" ")
}

/// The key the namespace of one container is held under, which is what decides WHICH containers
/// share one ([`TaskDefinition$pidMode`], quoted in this module's header): the container
/// instance for `host`, the task for `task`, and the container itself for a definition that
/// states neither.
///
/// A `host`-mode container of a task this store holds no container instance for — the launch
/// type that has none — shares its task's namespace instead: the instance whose namespace it
/// would join is not there to share.
#[must_use]
pub fn pid_namespace_key(
    pid_mode: Option<&str>,
    task_arn: &str,
    container_instance_arn: Option<&str>,
    container_arn: &str,
) -> String {
    match pid_mode.map(str::trim) {
        Some(PID_MODE_HOST) => match container_instance_arn {
            Some(instance_arn) => format!("host:{instance_arn}"),
            None => format!("task:{task_arn}"),
        },
        Some(PID_MODE_TASK) => format!("task:{task_arn}"),
        _ => format!("container:{container_arn}"),
    }
}

/// The FIELD of a process one `-o` format name asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessField {
    /// Its process id.
    Pid,
    /// The id of the process that forked it.
    ParentPid,
    /// The name of the program it is running, which is what `/proc/[pid]/comm` holds: "the
    /// command name associated with the process" (proc(5)), the executable's own name without
    /// its path and without the arguments after it.
    Name,
    /// Its whole command line, arguments and all.
    Args,
}

impl ProcessField {
    /// The field one name of a `-o` format list asks for, and `None` for a name outside the
    /// fields a namespace of this emulator holds a value for — which makes the invocation one
    /// the container does not perform rather than a column nothing backs.
    fn named(name: &str) -> Option<Self> {
        match name {
            "pid" => Some(Self::Pid),
            "ppid" => Some(Self::ParentPid),
            "comm" => Some(Self::Name),
            "args" | "cmd" | "command" => Some(Self::Args),
            _ => None,
        }
    }

    /// The TITLE a listing writes this field's column under, which is the title `ps` gives it.
    fn title(self) -> &'static str {
        match self {
            Self::Pid => "PID",
            Self::ParentPid => "PPID",
            Self::Name | Self::Args => "COMMAND",
        }
    }

    /// Whether the column is written right-aligned, which is how the numeric ones are written.
    fn numeric(self) -> bool {
        matches!(self, Self::Pid | Self::ParentPid)
    }

    /// What this field of `process` is written as.
    fn written(self, process: &ProcessRow) -> String {
        match self {
            Self::Pid => process.pid.to_string(),
            Self::ParentPid => process.parent_pid.to_string(),
            Self::Name => process_name(&process.args),
            Self::Args => process.args.clone(),
        }
    }

    /// How many bytes that is, which is what the column it stands in has to be wide enough for —
    /// answered WITHOUT materialising the cell, so sizing a listing's columns copies none of the
    /// command lines it will write ([`process_listing`]).
    fn written_length(self, process: &ProcessRow) -> usize {
        match self {
            Self::Args => process.args.len(),
            _ => self.written(process).len(),
        }
    }
}

/// How many bytes of a process's NAME the kernel holds, which is what a listing of that field
/// writes: `/proc/[pid]/comm` holds "the command name ... this value is limited in size to
/// `TASK_COMM_LEN` (16, including the terminating null byte)" (proc(5)), so fifteen of them.
const MAX_PROCESS_NAME_BYTES: usize = 15;

/// The NAME of the program the command line `args` runs: its first word without the directories
/// in front of it, clipped the way the kernel holds one ([`MAX_PROCESS_NAME_BYTES`]).
fn process_name(args: &str) -> String {
    let program = args.split_whitespace().next().unwrap_or_default();
    let name = program.rsplit('/').next().unwrap_or(program);
    let mut clipped = MAX_PROCESS_NAME_BYTES.min(name.len());
    while clipped > 0 && !name.is_char_boundary(clipped) {
        clipped -= 1;
    }
    name[..clipped].to_string()
}

/// The option character that names the FORMAT a listing is written in: "the `-o` option allows
/// the output format to be specified ... write information according to the format specification
/// given in `format`" (POSIX, `ps`), as a comma- or space-separated list of field names given in
/// the rest of the same word or in the word after it.
const FORMAT_FLAG: char = 'o';

/// The option characters that ask for EVERY process, which is what a listing of a container's
/// namespace writes either way: "write information for all processes" (POSIX, `ps -e`), and the
/// spelling `-A` of the same selection.
const ALL_PROCESSES_FLAGS: [char; 2] = ['e', 'A'];

/// How many COLUMNS one listing may be asked for. THIS NUMBER IS THE EMULATOR'S, not a limit of
/// the utility: the format is a word of a program a CALLER declared, and one `-o` list — or a
/// line of repeated `-o` options — names as many columns as that word has room for, so without a
/// ceiling the width of a listing, and the bytes it comes to, would be a caller's. Far above the
/// fields a namespace of this emulator holds a value for ([`ProcessField`]), so no invocation
/// naming each of them, or a handful of them over again, is refused by it. Past it the invocation
/// is one this container does not write, exactly as a format naming a field it holds no value for
/// is.
const MAX_PROCESS_LISTING_FIELDS: usize = 16;

/// How many bytes one listing may come to. THIS NUMBER IS THE EMULATOR'S, and it is what a
/// listing of a FULL namespace costs with each process written once: every process this namespace
/// may hold ([`MAX_PROCESSES_PER_NAMESPACE`]) at the longest command line one of them may carry
/// ([`MAX_PROCESS_ARGS_BYTES`]), with the row of titles above them and the separator one column
/// ends with — so the one-column listing of a full namespace of longest command lines is admitted
/// rather than refused for the bytes of its own header.
///
/// It is weighed BEFORE a byte of the listing is built, off the columns and the processes the
/// invocation would write, so the allocation never happens rather than being cut short; an
/// invocation that would go past it — many command-line columns over a namespace holding many
/// processes — is one this container does not write.
const MAX_PROCESS_LISTING_BYTES: usize =
    (MAX_PROCESSES_PER_NAMESPACE + 1) * (MAX_PROCESS_ARGS_BYTES + 1);

/// The FIELDS a `ps` invocation's `arguments` ask for, in the order its format names them, and
/// `None` for an invocation asking for a form, a field or a width this container does not write
/// (see [`process_listing`]).
fn listed_fields(arguments: &[String]) -> Option<Vec<ProcessField>> {
    let mut fields: Vec<ProcessField> = Vec::new();
    let mut words = arguments.iter();
    while let Some(word) = words.next() {
        let flags = word.strip_prefix('-').filter(|flags| !flags.is_empty())?;
        for (at, flag) in flags.char_indices() {
            if ALL_PROCESSES_FLAGS.contains(&flag) {
                continue;
            }
            if flag != FORMAT_FLAG {
                return None;
            }
            // The format is the rest of this word, and the word after it when this one ends
            // with the option.
            let listed = match flags
                .get(at.saturating_add(1)..)
                .filter(|rest| !rest.is_empty())
            {
                Some(rest) => rest,
                None => words.next()?.as_str(),
            };
            for name in listed.split([',', ' ']).filter(|name| !name.is_empty()) {
                if fields.len() >= MAX_PROCESS_LISTING_FIELDS {
                    return None;
                }
                fields.push(ProcessField::named(name)?);
            }
            break;
        }
    }
    if fields.is_empty() {
        // Every other format states columns this emulator holds no value for — the controlling
        // terminal of a process, the processor time it has used — so an invocation that names
        // none is one this container does not perform.
        return None;
    }
    Some(fields)
}

/// What `ps` with `arguments` writes for the processes `processes`, and `None` for an invocation
/// asking for a form or a field this container does not report — which is a command that did not
/// run rather than a listing nothing backs.
///
/// The format is the one the invocation names: "the `-o` option allows the output format to be
/// specified ... the format specification given in `format`" (POSIX, `ps`), with each column
/// written under the title `ps` gives it and the numeric ones right-aligned. Options may be
/// grouped behind one `-`, as the utility conventions allow for the ones taking no argument. The
/// SELECTION is every process of the namespace the program reading it is in, which is what a
/// `ps` inside a container writes: the processes outside its namespace are not there to be
/// listed, and an invocation NAMING processes (an operand, a process-id list) asks about ones
/// this listing does not select.
///
/// Both of the listing's own sizes are the emulator's and are weighed BEFORE anything is built:
/// how many columns one may be asked for ([`MAX_PROCESS_LISTING_FIELDS`]) and how many bytes it
/// may come to ([`MAX_PROCESS_LISTING_BYTES`]). Inside them one listing is a bounded piece of
/// work — a handful of columns over the processes one namespace holds — assembled one row at a
/// time, so what is held at once is the listing and the row being written rather than every cell
/// of it.
#[must_use]
pub fn process_listing(arguments: &[String], processes: &[ProcessRow]) -> Option<String> {
    let fields = listed_fields(arguments)?;
    // Each column is as wide as the widest value in it, the title included, measured without
    // materialising the cells ([`ProcessField::written_length`]).
    let widths: Vec<usize> = fields
        .iter()
        .map(|field| {
            processes
                .iter()
                .map(|process| field.written_length(process))
                .chain([field.title().len()])
                .max()
                .unwrap_or_default()
        })
        .collect();
    // What the whole listing would come to: every column's width and the space after it, over the
    // processes and the one row of titles above them.
    let line = widths
        .iter()
        .map(|width| width.saturating_add(1))
        .fold(0_usize, usize::saturating_add);
    let would_write = line.saturating_mul(processes.len().saturating_add(1));
    if would_write > MAX_PROCESS_LISTING_BYTES {
        return None;
    }
    let titles: Vec<String> = fields
        .iter()
        .map(|field| field.title().to_string())
        .collect();
    let mut written = String::new();
    write_listing_row(&mut written, &fields, &widths, &titles);
    for process in processes {
        let cells: Vec<String> = fields
            .iter()
            .map(|field| field.written(process))
            .collect();
        write_listing_row(&mut written, &fields, &widths, &cells);
    }
    Some(written)
}

/// Write ONE row of a listing — `cells`, each in the column `widths` sizes it to, the numeric
/// ones right-aligned — and end the line.
fn write_listing_row(
    written: &mut String,
    fields: &[ProcessField],
    widths: &[usize],
    cells: &[String],
) {
    let mut line = String::new();
    for (column, cell) in cells.iter().enumerate() {
        if column > 0 {
            line.push(' ');
        }
        let width = widths.get(column).copied().unwrap_or_default();
        let numeric = fields.get(column).is_some_and(|field| field.numeric());
        if numeric {
            for _ in cell.len()..width {
                line.push(' ');
            }
            line.push_str(cell);
        } else {
            line.push_str(cell);
            for _ in cell.len()..width {
                line.push(' ');
            }
        }
    }
    written.push_str(line.trim_end());
    written.push('\n');
}
