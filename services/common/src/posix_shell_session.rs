// SPDX-License-Identifier: CC0-1.0

//! The ONE bounded, session-local POSIX/bash SHELL SESSION every emulated service that has
//! to perform caller-supplied shell text drives.
//!
//! # What this module is
//!
//! Several emulated APIs carry a shell PROGRAM as a caller-supplied member: a build's
//! command lines, a container's `command`, a notebook instance's lifecycle hook. What the
//! client observes is what running that program produced — a status, the lines it wrote, the
//! variables it left behind — so a service that only STORES the text has implemented nothing.
//!
//! The grammar is not read here: a line is tokenized and parsed by `brush-parser`, the
//! POSIX/bash tokenizer and grammar, exactly as this workspace reads caller-supplied SQL
//! with `sqlparser` and caller-supplied YAML with `yaml-rust2`. That parser builds a syntax
//! tree and runs nothing, so the and-or lists, pipelines, assignments and quoting of a
//! program are the shell's own rather than something scanned out of the text. Word expansion
//! is read from the same parser's word pieces.
//!
//! # Why the grammar and not an engine
//!
//! The one maintained shell ENGINE this grammar has — `brush-core`, the executing half of
//! the same project — is deliberately not a dependency, and what follows is not a
//! reimplementation of it. An engine's whole purpose is to run what the shell language can
//! express: it resolves a command name against the host's `PATH` and starts a host PROCESS
//! for it, opens the host files a redirection names, and expands a command substitution by
//! starting that command as one. A host process and a host file are exactly the primitives
//! this module has none of, and the crate exposes no seam to replace them with an in-memory
//! volume or an in-process dispatcher — its command resolution and its redirections go
//! straight to the host through the standard library — so there is no configuration of it
//! that could be confined here: taking it would hand a caller's program the developer's
//! machine.
//!
//! What this module does instead is narrower than a shell by construction, and it is not an
//! implementation of the shell LANGUAGE: there is no evaluator for the language's values or
//! its expansions beyond the forms named here, and none is approximated. It PERFORMS a fixed
//! catalog of session-local utilities ([`BUILT_IN_COMMANDS`]) over the real grammar's tree,
//! beside the programs the caller's own environment declares it provides
//! ([`EnvironmentPrograms`]) — and, for a session that works over a tree, the grammar's
//! control flow around those same commands — and every other command, and every command FORM
//! and expansion it does not perform, fails closed with the status a shell answers for a
//! command it cannot run ([`Statuses::could_not_run`]). There is therefore no language subset
//! to keep in step with a specification: a command either names one of those, or it did not
//! run. A command whose NAME nothing resolved is where the shell's own command search ends
//! with nothing, so it is reported the way a shell reports that: the diagnostic naming the
//! command on standard error, beside the status
//! ([`ShellSession::command_not_found`]).
//!
//! # What a session provides
//!
//! It runs IN THIS PROCESS. It has no process to start, no network to reach, no HOST
//! filesystem and no host environment: the utilities it provides are the ones whose whole
//! effect is inside the session itself — its output, its status, its variables and the files
//! it holds itself. The variables it starts with are the ones its caller hands it, because
//! those are the environment the program is given.
//!
//! # The working tree
//!
//! A program's commands write FILES — a build writes the file its artifacts name, a hook
//! writes the configuration it was given — so a session holds a tree of its own: an output
//! redirection (`> path`, `>> path`) collects what the command wrote and keeps it under that
//! path in this session, and `cat` reads a path back out of it. The tree is session-local
//! memory, keyed by the path the program named and bounded like everything else
//! ([`Bounds::files`], [`Bounds::file_bytes`], [`Bounds::tree_bytes`]); no host file is
//! opened, created or read.
//!
//! A caller whose environment HAS storage of its own — a build container's source directory,
//! which the service seeds and then takes the produced files back out of — declares that
//! ([`ShellSession::with_file_utilities`]), and the file utilities ([`VOLUME_COMMANDS`]) are
//! then commands the session performs over that same tree. It is still the one tree above:
//! a path is a key, nothing holds a directory entry, and nothing reaches a host path.
//!
//! # The forms a session that works over a tree performs
//!
//! A program written against storage is written as a SCRIPT, so a session that was given a
//! tree — a machine's ([`ShellSession::in_volume`]) or its own working one — also performs
//! the grammar's own control flow over the commands inside it: `if`/`elif`/`else`, `while`,
//! `until` and `for`, a brace group, a `case` clause and a SUBSHELL — with the standard
//! output of the whole compound command redirected where it carries such a redirection. Each
//! of those runs the same catalog this module performs and needs no primitive beyond it, each
//! command inside spends the same budget ([`Bounds::commands`]), and that budget is what ends
//! a loop with no end of its own. It performs the grammar's FUNCTION DEFINITION over the same
//! catalog ([`ShellSession::define_function`]): a program that writes `name() { … }` and then
//! names it is one whose body runs in the session that defined it, with that invocation's words
//! as its positional parameters and `return` to end it, which is how a script that reads one
//! value several times is written. A compound command redirecting another descriptor is a form
//! no session performs, and a command a session did not run says why
//! ([`ShellSession::not_performed`]).
//!
//! Such a session also performs the redirections that name a FILE of that tree: standard
//! ERROR to one (`2> path`, `2>> path`) and standard INPUT from one (`< path`), beside the
//! here-document and here-string forms that reach the same descriptor `<` does. Each of them
//! is a read or a write of the one tree above — the very thing a program with storage is
//! written round, which is why a script that collects what a command reported into a file and
//! carries that file somewhere is performed as written rather than refused. A session with NO
//! tree at all has no file to open, so for it these stay forms it performs nothing of.
//!
//! # A session that runs in a MACHINE's tree
//!
//! One kind of caller-supplied program is the program of a MACHINE the emulator holds — an
//! instance's boot script — and such a program's whole purpose is to read and write that
//! machine: it keeps a counter on a volume, writes a line to a console device and reads an
//! identity the kernel published to it. A caller that holds the machine hands the session
//! that machine's tree ([`ShellSession::in_volume`], [`super::posix_shell_volume`]) — which
//! then replaces the session's own, because the program's files are the machine's, not this
//! session's — and a session that HAS one performs the forms a program inside a machine is
//! written in, over that tree and nothing else:
//!
//! * the file utilities ([`VOLUME_COMMANDS`]) beside the session-local catalog, which name
//!   what the tree holds as well as change it;
//! * the WORKING DIRECTORY of the session, which `cd` changes and `pwd` writes: a path a
//!   program names without a directory is resolved against it ([`ShellSession::at`]), which is
//!   how a script written for a machine names a file it put somewhere;
//! * the redirections that reach the tree's other descriptors — standard error to a file or a
//!   DEVICE, and standard input from one — which every session with a tree performs (above),
//!   over whatever tree it has; and the standard output of a whole COMPOUND
//!   command, which is how such a script writes one file out of several lines;
//! * arithmetic expansion ([`super::posix_shell_arithmetic`]), which is how such a program
//!   computes what it writes — performed by every session that works over a tree;
//! * the command the machine's INIT SYSTEM is asked to run as a transient unit
//!   ([`TRANSIENT_UNIT_WRAPPER`]), which is how a program started from inside a machine is left
//!   running past the command that started it.
//!
//! None of that reaches a host path, a process or a socket: the tree is in memory, every
//! entry of it was put there by the service that owns the machine, and a path it does not
//! hold resolves to nothing. A session constructed WITHOUT one performs none of the forms
//! above that are a MACHINE's own, and every other redirection form (another file descriptor,
//! a duplication onto one) is one no session performs.
//!
//! # The programs the ENVIRONMENT provides
//!
//! A shell's own utilities are not the only commands a program names: the rest are programs
//! the environment the session runs in has installed, and which ones those are is the
//! caller's fact, not this module's — a build environment installs what its build
//! specification selected, and a session with nothing installed provides nothing beyond the
//! catalog. A caller that has such programs hands this session an
//! [`EnvironmentPrograms`], which is asked for a command the catalog does not name and
//! answers either what the program it provides for it came to — the status it exited with and
//! what it wrote on EACH of its two streams ([`ProgramStreams`]) — or `None` for a name it
//! provides none for, and `None` is the same closed failure as before. Nothing here
//! resolves a command against a host `PATH`, and an [`EnvironmentPrograms`] is handed no way
//! to reach a process, a file or the host: it answers out of what its own caller holds, the
//! FILES of this session's own tree ([`ProgramFiles`]), which is what a program whose work is
//! to carry a file somewhere reads and writes — still the one tree above, where a path is a
//! key and no host path is reachable — and the VARIABLES this session holds, which are the
//! environment the command runs with ([`ProgramInvocation`]), the way a program a shell runs
//! is given the shell's own environment.
//!
//! # The programs the TREE holds
//!
//! The other half of the shell's own COMMAND SEARCH, for a session that works over a tree: a
//! name the catalogs do not hold and the environment provides no program for is looked for IN
//! THAT TREE ([`ShellSession::performed_tree_program`]) — the file a name carrying a slash
//! points at, or the first directory of the session's own `PATH` holding a file of that name —
//! and what is found is performed as a SCRIPT in this session, with the operands as its
//! positional parameters, the way `sh FILE ARG…` is and under the same budget. That is how a
//! program a caller's environment really ships (an executable under a Lambda layer's
//! `/opt/bin`, a script an earlier command installed) is run by its own name, at the top level
//! of a line and inside a nested program alike.
//!
//! The search is over the TREE and over nothing else: there is no host `PATH` here, no host
//! file is opened for it, and a session given no tree resolves no program this way at all. A
//! file whose own interpreter line names another program needs THAT interpreter, which is a
//! program the environment has to provide like any other; where it provides none, the search
//! ends with nothing and nothing runs.
//!
//! # Pipelines, and the filters that read what one wrote
//!
//! A pipeline CONNECTS its commands: "the standard output of the first command shall be
//! connected to the standard input of the second command", so what the last command of a
//! pipeline wrote is what the pipeline wrote, and every stage before it wrote to the stage
//! after it rather than to the session. That is what makes a program's own computation
//! observable: the bytes one command produced are the bytes the next one counts, digests or
//! selects from. A stage that redirects its own standard output sends it to the file instead,
//! as the shell does, and so passes nothing on; what one stage may pass to the next is bounded
//! by [`Bounds::substitution_bytes`], and a stage past that bound ends the pipeline rather than
//! leaving the stage after it to answer for a stream nothing produced.
//!
//! The commands that READ that input are the text filters ([`TEXT_FILTER_COMMANDS`], whose
//! catalog, options and output forms are stated in
//! [`super::posix_shell_text_filters`]), `awk` ([`super::posix_shell_awk`], which runs the
//! PROGRAM its invocation carries over that input) and `cat` with no file operand: each answers
//! out of ONE
//! input — the file it was given, the stage before it, or the file standard input was
//! redirected from — and writes what it computed over it. A caller whose own ENVIRONMENT
//! provides a program of that name keeps it: the environment is asked first, and the filter is
//! only what a session whose environment provides none falls back to. Nothing else here reads
//! standard input: there is no terminal behind it, so a filter with no input at all is a
//! command that could not run — and `awk`, whose program may read no input at all, reads an
//! empty one.
//!
//! # Command substitution
//!
//! `$(…)` is a command whose OUTPUT is a word of another command, so EVERY session performs
//! it the way the shell specifies — it is the shell's own form rather than a machine's: the
//! substituted text is read by the same grammar and performed in this session, and what it
//! wrote, with trailing newlines removed, is the word. It is performed in a SUBSHELL: the
//! variables it sets and an `exit` it performs do not reach the session that substituted it,
//! rolled back off a log of what it CHANGED rather than off a copy of the store. Performing
//! one spends a command of the same budget before anything else — so how many a line may open
//! is bounded whatever their text performs — the commands inside it spend their own, what it
//! captures is bounded by [`Bounds::substitution_bytes`], how many one session performs by
//! [`Bounds::substitutions`], and how deeply they may nest by
//! [`Bounds::substitution_depth`]: a substituted command is no wider, and no cheaper, than a
//! command written on the line itself, and the catalogs and the environment's programs are
//! all it can name either.
//!
//! # Bounds
//!
//! Every bound is the emulator's, held in code the program cannot reach, and every one of
//! them is a field of [`Bounds`]: how many commands one run performs (latched — past it a
//! line performs nothing, and performing a command substitution spends one too), how long a
//! line may be and how deeply it may nest (checked WITHOUT parsing, which is what keeps the
//! grammar's own recursion in range), how much one word and one line may expand to, how many
//! variables and how many bytes of them the session holds — which holds for the variables it
//! is HANDED exactly as for the ones its program sets — and, for a caller that KEEPS what the
//! program wrote ([`OutputLimits`]), how many lines and how many bytes per line it may keep.
//!
//! # The MEMORY the caller's environment gives the program, and the TIME it allows it
//!
//! Two limits are NOT ones of those: the memory the environment the program runs in has
//! ([`SessionConfig::memory`]). That is the caller's own fact — the memory a container's
//! declaration states for it — and it is a HARD limit the way such a declaration is: a
//! program whose values would take what it holds past that much is KILLED where it stands
//! ([`ShellSession::killed_for_memory`], the status [`KILLED_BY_MEMORY_STATUS`]), so nothing
//! of it after that point is performed and what it had already written is the whole of what
//! it produced. The demand is weighed BEFORE the bytes are held, the way a runtime refuses an
//! allocation past a process's limit rather than making it first. A caller whose environment
//! states no such limit leaves it absent, and the bounds above are then the only ceilings.
//!
//! The other is how long that environment ALLOWS the program to take
//! ([`ShellSession::allowing_time`]) — a deadline the caller's own API gave the work. It is
//! measured against the time the program's own commands STATE they took
//! ([`ShellSession::slept`]), because that is this module's account of how long a program took
//! at all, and a program that passes it is ENDED where it stands
//! ([`ShellSession::ended_for_time`], the status [`ENDED_FOR_TIME_STATUS`]), with the same
//! reading as the kill above: the lines it had written are exactly what it produced, it reached
//! neither its own end nor a status of its own, and the time it states it took is that
//! allowance — so a caller that HONOURS the stated duration waits for the allowance and never
//! for the wait the program asked for past it.
//!
//! # The services that drive it
//!
//! * `service-com-amazonaws-codebuild-codebuild-20161006`'s `state::build_shell` performs a
//!   buildspec's command lines for an exit status and keeps no output, which is this module
//!   with [`OutputLimits`] absent, and hands it the programs of the runtimes that build
//!   installed as its [`EnvironmentPrograms`];
//! * `service-com-amazonaws-sagemaker-sagemaker`'s `state::notebook_lifecycle_hook` performs
//!   a notebook instance's lifecycle hook and keeps its output, which it publishes to that
//!   hook's CloudWatch Logs stream.
//! * `service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore`'s
//!   `state::code_interpreter_shell` performs a code interpreter session's `executeCommand`
//!   and `startCommandExecution` programs over that session's own workspace, and reports the
//!   two streams separately ([`ShellSession::output`], [`ShellSession::errors`]) because its
//!   API carries a member for each.
//!
//! # The other session, and what the two SHARE
//!
//! `service-com-amazonaws-ecs-amazonec2containerservicev20141113`'s `state::container_shell`
//! performs a container's program as a PROCESS: it loops, waits, installs signal handlers and
//! delivers each line as it is written, which this session does none of — it is driven
//! SYNCHRONOUSLY by callers that perform a whole program while holding their own store's lock
//! (`…lambdamicrovms…::state::guest_machine::in_volume` hands this session a machine's tree
//! from inside that guard, and `…ec2…::state::guest_console` performs a boot script the same
//! way), so the walk over the grammar's tree cannot be the same function in both until those
//! callers no longer need a synchronous one.
//!
//! What IS the same is everything that needs no await, and it lives in ONE place rather than
//! in two copies:
//!
//! * the FILES both sessions work over and the utilities that work over them — the seam, `cat`,
//!   `ls`, `mkdir`, `touch`, `rm`, `sync`, the `test` questions about a file, and the
//!   redirections of the three standard streams ([`super::posix_shell_files`]);
//! * the TEXT FILTERS ([`super::posix_shell_text_filters`]), and the `awk` language
//!   ([`super::posix_shell_awk`]);
//! * the `test` questions about values alone ([`value_test_answer`]);
//! * the in-memory TREE a machine's files are held in ([`super::posix_shell_volume`]).
//!
//! Nothing new should restate any of those — call these modules. A new session needs only its
//! own walk, and only where the one here cannot serve it.

use std::collections::BTreeMap;

use super::posix_shell_arithmetic::{self, ArithmeticVariables};
use super::posix_shell_awk::{performed as awk_performed, AwkInvocation, AWK_COMMAND};
use super::posix_shell_files::{
    self, AppliedRedirect, FileRefusal, HereInput, Redirections, ShellFiles,
};
use super::posix_shell_text_filters::{Filter, STANDARD_INPUT_LABEL, TEXT_FILTER_COMMANDS};
use super::posix_shell_volume::{
    MountFacts as ShellMountFacts, MountedTree as ShellMountedTree, ShellVolume,
};

/// The commands a session provides, as their names.
///
/// Each one's whole effect is inside the session, which is why it can be performed in
/// process: `echo` writes a line of the program's output, `cat` writes a file this session
/// holds, `true`, `false` and `:` answer a status, `exit` ends the session,
/// `export`/`unset` change its variables, and `set` changes the OPTIONS the commands after
/// it are performed under ([`ShellOption`]) — which is what a script's own first line does.
/// A command that is not one of these is either a
/// TEXT FILTER ([`TEXT_FILTER_COMMANDS`]) or a file utility ([`VOLUME_COMMANDS`]) this
/// session performs, or it needs a program, which is the environment's to provide
/// ([`EnvironmentPrograms`]) and not the shell's, and is answered as a command that could not
/// be run when the environment provides none of that name.
pub const BUILT_IN_COMMANDS: &[&str] = &[
    "echo",
    "cat",
    "true",
    "false",
    ":",
    "exit",
    "export",
    "unset",
    SET_COMMAND,
    BREAK_COMMAND,
    CONTINUE_COMMAND,
    RETURN_COMMAND,
    SEQUENCE_COMMAND,
    EXPRESSION_COMMAND,
];

/// The built-ins that leave the enclosing LOOP: `break` — "exit from the smallest enclosing
/// for, while, or until loop" — and `continue`, which goes on with "the next iteration of the
/// smallest enclosing" one. Each takes an optional count of enclosing loops to leave, and
/// neither is a command of its own: what it does is change which command runs NEXT
/// ([`ShellSession::run_loop_control`]), which is why a session holds it rather than the
/// command answering out of it.
const BREAK_COMMAND: &str = "break";
const CONTINUE_COMMAND: &str = "continue";

/// The built-in that leaves the enclosing FUNCTION: `return` — "exit the function … with the
/// exit status n" — which is how a function written as "answer this, or stop here" ends. Like
/// the two above it is not a command of its own: what it does is change which command runs next
/// ([`ShellSession::run_return`]).
const RETURN_COMMAND: &str = "return";

/// What a shell says about a `return` performed where no function is running, which is the one
/// thing that built-in cannot do: there is no function for it to return from.
const RETURN_OUTSIDE_A_FUNCTION: &str = "can only `return' from a function or sourced script";

/// The utility that writes a SEQUENCE of numbers — "print numbers from FIRST to LAST, in steps
/// of INCREMENT" — which is what a program written as "try this a few times" iterates over
/// (`for i in $(seq 6)`). Its whole effect is the lines it writes, which is why every session
/// performs it ([`ShellSession::run_sequence`]).
const SEQUENCE_COMMAND: &str = "seq";

/// The utility that writes the VALUE of the expression its ARGUMENTS make: "expr — evaluate
/// arguments as an expression", which is how a program written for a shell with no arithmetic
/// expansion of its own computes one (`total=$(expr $total + $i)`). Its whole effect is the
/// line it writes and the status it answers, which is why every session performs it
/// ([`ShellSession::run_expression`]).
const EXPRESSION_COMMAND: &str = "expr";

/// The words of that expression which are OPERATORS rather than values: the arithmetic ones and
/// the grouping a program writes around them.
///
/// Every other word of the expression has to be an integer: a word that is neither is an
/// expression this utility does not evaluate — its STRING operators (`:` and the ones that
/// compare or join strings) are forms whose value does not follow from arithmetic at all — so
/// the invocation answers the status the utility answers for one rather than a number read out
/// of a word that is not one.
const EXPRESSION_OPERATORS: &[&str] = &["+", "-", "*", "/", "%", "(", ")"];

/// The built-in utility that changes the OPTIONS the shell performs the rest of the program
/// under ([`ShellOption`]), which is what a script's own first line does.
const SET_COMMAND: &str = "set";

/// What one program of the environment a session runs in answered: the status it exited
/// with and the lines it wrote.
#[derive(Debug, Clone)]
pub struct ProgramOutcome {
    /// The status the program exited with, which is the status the command carrying it
    /// answers.
    pub status: i32,
    /// The lines the program wrote, in the order it wrote them.
    pub output: Vec<String>,
}

/// The programs the ENVIRONMENT a session runs in provides, beyond the shell's own
/// utilities ([`BUILT_IN_COMMANDS`]).
///
/// A session asks this for a command whose name the catalog does not hold. An
/// implementation answers only out of state its own caller holds and out of the FILES of the
/// session's tree it is handed ([`ProgramFiles`]) — there is no process to start, no host
/// `PATH` to resolve against and no file of the host to open here — and answers `None`
/// for every name it provides no program for, which the session then reports as a command
/// it could not run.
pub trait EnvironmentPrograms: ::std::fmt::Debug + Send + Sync {
    /// What this environment's program `name` answers for `arguments`, or `None` when this
    /// environment provides no program called `name` — or performs nothing of that
    /// invocation of it.
    ///
    /// `files` is the tree of the session the command was written in: the files a program
    /// carrying one somewhere reads its source out of and writes its destination into. A
    /// program whose work touches no file leaves it alone.
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome>;

    /// [`Self::run`] for a program that reads STANDARD INPUT: `standard_input` is what the
    /// stage before it in a pipeline wrote, or the file an input redirection named, and
    /// `None` when the command was given neither.
    ///
    /// This is the form the session asks, so a program that reads its input (a login taking
    /// a password on standard input, a filter) overrides it; the default performs the
    /// invocation without reading one, which is what a program that ignores standard input
    /// does. A name this answers `None` for leaves the input in place for the utility the
    /// session falls back to.
    fn run_with_input(
        &self,
        name: &str,
        arguments: &[String],
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let _ = standard_input;
        self.run(name, arguments, files)
    }

    /// [`Self::run_with_input`] for one whole INVOCATION: the form the session ASKS, which
    /// carries the environment the command runs with ([`ProgramInvocation::environment`]) and
    /// is answered on both of the program's streams ([`ProgramStreams`]).
    ///
    /// A program that reads the variables the session holds, or that writes a diagnostic of
    /// its own, overrides this; the default performs the invocation through
    /// [`Self::run_with_input`] and reports what it answered as standard output alone, which
    /// is what a program that reads no environment and writes no diagnostic does.
    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.run_with_input(
            invocation.name,
            invocation.arguments,
            invocation.standard_input,
            files,
        )
        .map(|outcome| ProgramStreams {
            status: outcome.status,
            output: outcome.output,
            errors: Vec::new(),
        })
    }

    /// Whether the program `name` with `arguments` RUNS ON once it has started, rather than
    /// returning to the shell that ran it: a server started in the FOREGROUND does not return,
    /// so it holds the program that started it — nothing written after it is performed, and the
    /// session ends with the status this invocation answered.
    ///
    /// `false` by default, which is what a program that runs to its end does. It is asked only
    /// of an environment that PERFORMED the invocation, so a catalog answers it for its own
    /// programs alone.
    fn runs_on(&self, name: &str, arguments: &[String]) -> bool {
        let _ = (name, arguments);
        false
    }

    /// Whether the program `name` with `arguments` ends what it writes with a LINE
    /// TERMINATOR, which is what a program that writes lines does — and what the session
    /// therefore does with the last of [`ProgramStreams::output`].
    ///
    /// `false` is a program whose output is the BYTES it was asked to produce rather than
    /// lines of text: a transfer whose destination is the command's own standard output
    /// writes the payload verbatim, so nothing is added after the last byte of it and the
    /// command written after it continues on the same line. Such a program states what it
    /// wrote in [`ProgramStreams::output`] as the pieces its payload splits into on a line
    /// terminator, so a payload that DOES end with one still ends with it.
    ///
    /// `true` by default, which is what every program that writes lines does. It is asked
    /// only of an environment that PERFORMED the invocation, so a catalog answers it for
    /// its own programs alone.
    fn writes_trailing_newline(&self, name: &str, arguments: &[String]) -> bool {
        let _ = (name, arguments);
        true
    }
}

/// ONE invocation of a program the environment provides, as the session performs it.
///
/// It carries everything of the command that is not the session itself: the name it was
/// written with, the words after it, what it reads on standard input, and the VARIABLES the
/// session holds — which is the environment a program the shell runs is given, so an
/// interpreter or a utility that reads one is answered by what the lines before it set.
#[derive(Debug)]
pub struct ProgramInvocation<'a> {
    /// The name the command was written with ([`EnvironmentPrograms::run`]'s `name`).
    pub name: &'a str,
    /// The words after it.
    pub arguments: &'a [String],
    /// What the stage before it in a pipeline wrote, the text a here-document carries, or the
    /// file standard input was redirected from — `None` when the command was given none.
    pub standard_input: Option<&'a str>,
    /// The DIRECTORY the session is in, which is what a path the command names without one is
    /// resolved against — and what a program whose own default is "the directory I was started
    /// in" is started in.
    pub working_directory: &'a str,
    /// The variables the session holds, which are the environment this invocation runs with.
    pub environment: &'a BTreeMap<String, String>,
}

/// What one program answered on BOTH of its streams
/// ([`EnvironmentPrograms::run_invocation`]).
#[derive(Debug, Clone, Default)]
pub struct ProgramStreams {
    /// The status the program exited with, which is the status the command carrying it
    /// answers.
    pub status: i32,
    /// The lines it wrote to standard output, in the order it wrote them.
    pub output: Vec<String>,
    /// The lines it wrote to standard ERROR, in the order it wrote them — taken by the
    /// session's error stream, apart from the output above, so what a program reported it
    /// could not do is not part of what it wrote.
    pub errors: Vec<String>,
}

/// The programs of TWO environments over one session, asked in order.
///
/// What an environment provides is not always held in one place: a machine has the programs
/// its own owner installed in it, and a caller that reaches into that machine may supply the
/// ones only IT can — a program whose answers come from state the machine's owner cannot read.
/// This layers the two without either having to know the other's names: a command is asked of
/// the FIRST catalog, and of the second only where the first provides no program of that name,
/// so the machine's own program wins a name they both carry.
#[derive(Debug)]
pub struct LayeredPrograms {
    /// Asked first: the environment whose own programs these are.
    own: Box<dyn EnvironmentPrograms>,
    /// Asked for a name the first provides nothing for.
    supplied: Box<dyn EnvironmentPrograms>,
}

/// The two catalogs as one, `own` taking precedence ([`LayeredPrograms`]).
#[must_use]
pub fn layered(
    own: Box<dyn EnvironmentPrograms>,
    supplied: Box<dyn EnvironmentPrograms>,
) -> Box<dyn EnvironmentPrograms> {
    Box::new(LayeredPrograms { own, supplied })
}

impl EnvironmentPrograms for LayeredPrograms {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        self.own
            .run(name, arguments, files)
            .or_else(|| self.supplied.run(name, arguments, files))
    }

    fn run_with_input(
        &self,
        name: &str,
        arguments: &[String],
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        self.own
            .run_with_input(name, arguments, standard_input, files)
            .or_else(|| {
                self.supplied
                    .run_with_input(name, arguments, standard_input, files)
            })
    }

    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.own
            .run_invocation(invocation, files)
            .or_else(|| self.supplied.run_invocation(invocation, files))
    }

    /// Either catalog's answer: the names the two provide are each catalog's own, so a program
    /// that runs on is one of them answering for a program of its own.
    fn runs_on(&self, name: &str, arguments: &[String]) -> bool {
        self.own.runs_on(name, arguments) || self.supplied.runs_on(name, arguments)
    }

    /// The same: a program whose output is bytes rather than lines is one of the two
    /// catalogs answering for a program of its own, so either saying so is the answer.
    fn writes_trailing_newline(&self, name: &str, arguments: &[String]) -> bool {
        self.own.writes_trailing_newline(name, arguments)
            && self.supplied.writes_trailing_newline(name, arguments)
    }
}

/// The value `word` carries for one of the options `names`, in either spelling an option takes
/// it in: joined to the option (`-tnfs4`, `--types=nfs4`) or as the next word.
///
/// The ONE reading of an option word for the PROGRAMS an environment provides
/// ([`EnvironmentPrograms`]), so two of them cannot read the same option grammar two ways:
/// `None` when `word` is not one of those options at all, and `Some(None)` for one written
/// with no value after it — the command's own usage failure, and so an invocation the program
/// performs nothing of.
///
/// `words` is the rest of the command's words, advanced only where the value is the next one.
#[must_use]
pub fn program_option_value<'a>(
    word: &str,
    words: &mut impl Iterator<Item = &'a String>,
    names: &[&str],
) -> Option<Option<String>> {
    for name in names {
        if word == *name {
            return Some(words.next().cloned());
        }
        if let Some(joined) = word.strip_prefix(name) {
            // `--name=value` carries its separator; `-nvalue` does not.
            let joined = joined.strip_prefix('=').unwrap_or(joined);
            if !joined.is_empty() {
                return Some(Some(joined.to_string()));
            }
        }
    }
    None
}

/// The FILES of the tree a session works over, as the ENVIRONMENT's own programs reach them.///
/// It is the same tree the session's redirections write and its `cat` reads — a machine's
/// where it was given one, and the session's own otherwise — so a program hands a file the
/// commands around it wrote on, and leaves one they read back. A path is a KEY of that tree:
/// nothing here opens, creates or removes a path of the host.
pub trait ProgramFiles {
    /// What reading `path` answers in that tree, or `None` when it holds no file there.
    fn read(&self, path: &str) -> Option<String>;

    /// The BYTES that file holds, for a program whose files are not text — an agent carrying an
    /// object onto the machine, which is bytes whatever is in it.
    ///
    /// A file of a tree IS bytes ([`super::posix_shell_volume::ShellVolume::read_bytes`]), so a
    /// session whose tree holds them answers them here; the default is the bytes of the text
    /// above, which is what a tree holding text holds.
    fn read_bytes(&self, path: &str) -> Option<Vec<u8>> {
        self.read(path).map(String::into_bytes)
    }

    /// Write `contents` at `path`, replacing what the tree holds there.
    ///
    /// `false` is a write that did not happen — a path the tree does not accept, an entry it
    /// will not let a program write, or a write past one of its bounds — which the program
    /// reports as its own failure.
    fn write(&mut self, path: &str, contents: &str) -> bool;

    /// Write `bytes` at `path`, the counterpart of [`Self::read_bytes`]: what a program that
    /// carries an object onto the machine writes, whatever is in it.
    ///
    /// The default writes bytes that ARE text as that text and answers `false` for any other —
    /// a tree that holds text has nowhere to put them, which the program reports as its own
    /// failure.
    fn write_bytes(&mut self, path: &str, bytes: &[u8]) -> bool {
        match ::std::str::from_utf8(bytes) {
            Ok(text) => self.write(path, text),
            Err(_) => false,
        }
    }

    /// Remove the file at `path`, answering whether there was one to remove — what a program
    /// that MOVES a file does to the one it carried away.
    fn remove(&mut self, path: &str) -> bool;

    /// The names directly under the DIRECTORY `path` names (the tree's root for the empty
    /// path), each once and in path order — what a program that LISTS a directory answers.
    ///
    /// The default is empty, which is what a tree that holds no directory entry of its own
    /// answers for every path: an environment whose programs list a directory is one whose
    /// session implements this.
    fn entries_in(&self, path: &str) -> Vec<String> {
        let _ = path;
        Vec::new()
    }

    /// Make `path` a directory of that tree, with every directory above it, answering
    /// whether the tree now has it — what a program that INSTALLS something has to do for
    /// the directories what it installs ships, so the commands around it can write files
    /// under them.
    ///
    /// The default is `false`, which is "this tree has no directory to make": an environment
    /// whose programs make one is one whose session implements this.
    fn make_directories(&mut self, path: &str) -> bool {
        let _ = path;
        false
    }

    /// Mount the filesystem `tree` at `path` in that tree, so every path under it is a path
    /// of that filesystem from now on — what a program that MOUNTS one does.
    ///
    /// The filesystem is another component's, held by whoever owns it, and the program that
    /// mounts it is the one that could resolve it ([`super::posix_shell_volume::MountedTree`]).
    /// `false` is a mount that did not happen, which the program reports as its own failure.
    ///
    /// The default is `false`, which is "nothing can be mounted into this tree": a session
    /// whose tree takes a mount is one that implements this.
    fn mount(&mut self, path: &str, tree: super::posix_shell_volume::MountedTree) -> bool {
        let _ = (path, tree);
        false
    }

    /// Take the filesystem mounted at `path` away again, answering whether one was mounted
    /// there. The default is `false`, as [`Self::mount`]'s is.
    fn unmount(&mut self, path: &str) -> bool {
        let _ = path;
        false
    }

    /// What is mounted AT `path` exactly, and `None` for a path that is not a mount point —
    /// what a program LISTING the mounts of the machine answers out of.
    fn mounted_at(&self, path: &str) -> Option<super::posix_shell_volume::MountFacts> {
        let _ = path;
        None
    }

    /// What filesystem `path` lies ON, and `None` for a path on the tree's own storage —
    /// what a program reporting the FILESYSTEM of a path answers out of.
    fn file_system_at(&self, path: &str) -> Option<super::posix_shell_volume::MountFacts> {
        let _ = path;
        None
    }

    /// How many bytes the tree's OWN storage holds now, as one of its files accounts for its
    /// path and its contents — what a program reporting how FULL the filesystem is reports,
    /// and `None` for a tree that keeps no account of them.
    ///
    /// It counts the files a program may write and not the ones the service SEALED into the
    /// tree: a published seed is the service's own, not the machine's storage, which is the
    /// same reading the owner of the tree takes of it when the run is over
    /// ([`ShellSession::tree_files`]).
    fn stored_byte_count(&self) -> Option<usize> {
        None
    }
}

/// The commands a session whose tree is a MACHINE's — or its own WORKING tree
/// ([`ShellSession::with_file_utilities`]) — provides on top of [`BUILT_IN_COMMANDS`], as
/// their names.
///
/// Each one's whole effect is inside the session and the tree it works over: `printf` writes
/// one line of output, `mkdir`, `touch` and `rm` change the tree, `cp` and `mv` duplicate and
/// rename what it holds, `sync` flushes what was written to it (nothing is pending in a tree a
/// write reaches at once, so it writes nothing
/// and succeeds), `tee` writes what it reads
/// into the files it names and passes it on, `ls` names what the tree
/// holds, `test` (and its `[`
/// spelling) answers a question about it, `sh` performs a program in this same session —
/// `sh -c PROGRAM` the text it was given and `sh FILE` the script the TREE holds at that
/// path, which is how a machine's init system runs one line and how a script left in the
/// tree is run — `.` (with its bash `source` spelling) performs the commands of a file the
/// tree holds in this same session, which is how a program reads a file of assignments the
/// environment published to it, `mktemp` makes an entry of the tree under a name nothing else
/// holds and writes that name ([`posix_shell_files::TEMPORARY_COMMAND`]), and `sleep` states
/// the TIME the program took
/// ([`ShellSession::slept`]). A session given neither tree provides none of them: a
/// directory, a removal, a nested program and a file to read commands from are what an
/// environment with storage of its own has, and such a session's tree is only the files its
/// redirections left.
///
/// Every utility the shared file-utility reader performs over a session's tree
/// ([`posix_shell_files::FILE_COMMANDS`]) is named here or among [`BUILT_IN_COMMANDS`]: a
/// name it performs and no catalog holds would be resolved as a PROGRAM and reported as a
/// command the shell could not find, however completely this module implements it.
pub const VOLUME_COMMANDS: &[&str] = &[
    "printf",
    "mkdir",
    "touch",
    "rm",
    posix_shell_files::COPY_COMMAND,
    posix_shell_files::MOVE_COMMAND,
    SYNC_COMMAND,
    TEE_COMMAND,
    LIST_COMMAND,
    "test",
    "[",
    "sh",
    "bash",
    ".",
    "source",
    "sleep",
    posix_shell_files::TEMPORARY_COMMAND,
];

/// The command of [`VOLUME_COMMANDS`] that FLUSHES what was written to the tree, performed by
/// the shared file-utility reader like the other utilities that work over it.
const SYNC_COMMAND: &str = "sync";

/// The commands only a session working over a MACHINE's tree provides
/// ([`ShellSession::in_volume`]), as their names: `cd` changes the DIRECTORY the paths a
/// program names without one are resolved against — "cd: change the working directory" — and
/// `pwd` writes it.
///
/// They are not among [`VOLUME_COMMANDS`] because a session whose tree is its OWN
/// ([`ShellSession::with_file_utilities`]) has no directory to be in: such a tree keys a file
/// by the path the program named, so neither command is one that session performs, and a name
/// its own environment provides a program for stays that program's.
pub const MACHINE_TREE_COMMANDS: &[&str] = &[CHANGE_DIRECTORY, PRINT_DIRECTORY];

/// The command of [`MACHINE_TREE_COMMANDS`] that changes the working directory, and the one
/// that writes it.
const CHANGE_DIRECTORY: &str = "cd";
const PRINT_DIRECTORY: &str = "pwd";

/// The variable a shell publishes the working directory in: "PWD … shall be set by the cd
/// utility", beside the one it publishes the directory before it in, which is what `cd -`
/// changes back to.
const WORKING_DIRECTORY_VARIABLE: &str = "PWD";
const PREVIOUS_DIRECTORY_VARIABLE: &str = "OLDPWD";

/// The variable `cd` with no operand changes to: "if no directory operand is given and the
/// HOME environment variable is set to a non-empty value, the cd utility shall behave as if
/// the directory named in the HOME variable was specified".
const HOME_VARIABLE: &str = "HOME";

/// The operand `cd` takes for the directory the session was in BEFORE the last one.
const PREVIOUS_DIRECTORY_OPERAND: &str = "-";

/// The command of [`VOLUME_COMMANDS`] that writes what it READS into the files it names: a
/// program's own way of putting a document somewhere, beside a redirection.
const TEE_COMMAND: &str = "tee";

/// The one command of [`VOLUME_COMMANDS`] that only READS the tree, and so the one an
/// environment's own program for that name takes precedence over
/// ([`ShellSession::run_built_in`]): a caller whose storage has its own catalog of names
/// answers `ls` out of that catalog.
const LIST_COMMAND: &str = "ls";

/// How many numbers ONE invocation of [`SEQUENCE_COMMAND`] writes.
///
/// The EMULATOR's number: the operands are a caller's text, so what one of them can make this
/// process build is bounded here rather than by the numbers it was given. Far above the few a
/// retry loop iterates over and far below what would cost this process anything noticeable.
const MAX_SEQUENCE_NUMBERS: usize = 4_096;

/// The variable a shell publishes the FIELD SEPARATORS in, which is what the result of an
/// expansion performed on an unquoted word is split on.
const FIELD_SEPARATOR_VARIABLE: &str = "IFS";

/// The separators a word's expansions are split on when the session publishes none of its own:
/// "if IFS is not set, the shell shall behave as if the value of IFS is <space>, <tab> and
/// <newline>" (POSIX, IFS).
const DEFAULT_FIELD_SEPARATORS: &str = " \t\n";

/// What the expression `arguments` make comes to, or `None` for one [`EXPRESSION_COMMAND`] does
/// not evaluate ([`EXPRESSION_OPERATORS`]).
///
/// The words are JOINED and read by the grammar this workspace reads an arithmetic expansion
/// with, so one evaluator answers both — and the joined text is held to `bounds` first
/// ([`within_parse_bounds`]), which is what keeps the grammar's own recursion in range over text
/// a program's expansions materialised. The expression carries no variable: a program's own
/// values reach this utility already expanded, and a word that is not an integer is refused
/// above rather than read as a name.
fn expression_value(arguments: &[String], bounds: &Bounds) -> Option<i64> {
    if arguments.is_empty() {
        return None;
    }
    for word in arguments {
        if !EXPRESSION_OPERATORS.contains(&word.as_str()) && word.parse::<i64>().is_err() {
            return None;
        }
    }
    let written = arguments.join(" ");
    if !within_parse_bounds(&written, bounds) {
        return None;
    }
    let expression = ::brush_parser::arithmetic::parse(&written).ok()?;
    posix_shell_arithmetic::evaluate(&expression, MOST_ARITHMETIC_DEPTH, &mut NoVariables)
}

/// The variables an [`EXPRESSION_COMMAND`] expression reads, which are none: its words reach it
/// already expanded by the shell that ran it.
#[derive(Debug)]
struct NoVariables;

impl ArithmeticVariables for NoVariables {
    fn arithmetic_value(&self, _name: &str) -> Option<String> {
        None
    }

    fn set_arithmetic_value(&mut self, _name: &str, _value: i64) -> bool {
        false
    }
}

/// What expanding ONE word of a command line came to: the text of it, and where the expansion
/// of the program's own operands put a FIELD BOUNDARY inside it.
///
/// Every expansion but one contributes TEXT to the field being built, so a word carrying them
/// comes to the one field it is written as. The exception is the expansion of the operands
/// (`$@`), which "initially produc[es] one field for each" of them (POSIX, Special Parameters):
/// the first operand continues the field being built, each one after it starts a field of its
/// own, and the last is left open so that text written after the expansion continues it. A word
/// nothing was written into at all is NO field — which is what that expansion of a program given
/// no operands comes to.
#[derive(Debug, Default, Clone)]
struct ExpandedWord {
    /// The fields written so far, in order; empty until something is written.
    fields: Vec<String>,
}

impl ExpandedWord {
    /// Write `text` into the field being built, starting one where nothing has been written
    /// yet: a quoted empty string is a field, which is what the empty argument is written as.
    fn written_text(&mut self, text: &str) {
        if self.fields.is_empty() {
            self.fields.push(String::new());
        }
        if let Some(field) = self.fields.last_mut() {
            field.push_str(text);
        }
    }

    /// Write the program's OPERANDS: one field each, the first continuing the field being built
    /// and the last left open for whatever the word writes after them. No operand at all writes
    /// nothing, so a word that is nothing but this expansion comes to no field.
    fn written_operands(&mut self, operands: &[String]) {
        let Some((first, rest)) = operands.split_first() else {
            return;
        };
        self.written_text(first);
        for operand in rest {
            self.fields.push(operand.clone());
        }
    }

    /// Write what one piece of the word came to.
    fn take(&mut self, addition: Addition) {
        match addition {
            Addition::Text(text) => self.written_text(&text),
            Addition::Operands(operands) => self.written_operands(&operands),
            Addition::Fields(word) => {
                let mut fields = word.fields.into_iter();
                if let Some(first) = fields.next() {
                    self.written_text(&first);
                }
                for field in fields {
                    self.fields.push(field);
                }
            }
        }
    }

    /// How many bytes of text this word holds, which is what an expansion bound is spent on.
    fn bytes(&self) -> usize {
        self.fields.iter().map(String::len).sum()
    }

    /// This word as ONE value: its fields joined by one space, which is what a context that
    /// takes no field — an assignment, a redirection target, a pattern — reads.
    fn joined(&self) -> String {
        self.fields.join(" ")
    }

    /// The fields this word came to.
    fn fields(self) -> Vec<String> {
        self.fields
    }
}

/// What ONE piece of a word contributes to it ([`ExpandedWord::take`]).
#[derive(Debug, Clone)]
enum Addition {
    /// Text, which continues the field being built.
    Text(String),
    /// The program's own operands, one field each.
    Operands(Vec<String>),
    /// What a quoted sequence inside the word came to, which carries its own boundaries.
    Fields(ExpandedWord),
}

impl Addition {
    /// How many bytes of text this piece adds.
    fn bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Operands(operands) => operands.iter().map(String::len).sum(),
            Self::Fields(word) => word.bytes(),
        }
    }
}

/// Whether the result of expanding `text` is SPLIT into fields: a word is split when it carries
/// an expansion and none of that expansion is quoted.
///
/// "The shell shall … treat as a field … the results of expansions", and a quoted expansion
/// is one field however many separators its value carries — which is what `"$held"` is written
/// for. A word carrying no expansion at all is one field too: the grammar has already split the
/// line into words, so the separators inside such a word were quoted when it was read. The test
/// is therefore made on the word AS WRITTEN, before anything of it is expanded, and it is
/// deliberately conservative: a word mixing a quoted piece with an unquoted expansion is left as
/// the one field it is today rather than split on a guess about which of its bytes came from
/// which piece.
fn splits_into_fields(text: &str) -> bool {
    text.contains(['$', '`']) && !text.contains(['"', '\''])
}

/// How deeply ONE arithmetic expansion's expression is walked.
///
/// Not the depth a WORD's pieces are walked to ([`Bounds::word_depth`]): an expression a program
/// BUILDS out of a column of values carries one term per value — summing what `seq` wrote is a
/// hundred of them (`$(( $(seq 1 100 | tr '\n' +)0 ))`) — and evaluating it costs a level of
/// recursion per operator, so what it needs is a bound on the EXPRESSION rather than on the
/// nesting of a quoted word. The EMULATOR's own number, far above the terms such an expression
/// carries and far below what the stack a session's run is performed on holds; the TEXT the
/// expression is read out of is bounded before it is parsed at all
/// ([`within_parse_bounds`]).
const MOST_ARITHMETIC_DEPTH: usize = 1_024;

/// The commands that only change HOW the command after them is run, and are therefore not
/// commands of their own: `nohup` — "invoke a utility immune to hangups", whose operands are
/// "the utility to be invoked" and its arguments — and `setsid`, which runs one in a session
/// of its own. This session has no signal to block and no session to lead, so the command
/// such a wrapper names IS the command performed, with the wrapper's remaining words as its
/// own ([`ShellSession::run_simple_command`]). A wrapper naming no utility runs nothing.
const COMMAND_WRAPPERS: &[&str] = &["nohup", "setsid"];

/// The command that runs another one AS ANOTHER USER: `sudo` — "execute a command as another
/// user", whose operands after its own options are "the command to run and any arguments".
///
/// It is a wrapper of the same kind ([`COMMAND_WRAPPERS`]) with options of its own, which is
/// why it is read apart from them: the words it consumes are its own and not the command's.
/// The session has one identity and nothing to escalate — an agent delivering a script to a
/// machine runs it as the superuser already — so the command it names IS the command
/// performed, with the words after it as that command's own
/// ([`ShellSession::run_simple_command`]). A `sudo` naming no utility at all runs nothing,
/// which is its own usage failure.
const PRIVILEGE_WRAPPER: &str = "sudo";

/// The options of [`PRIVILEGE_WRAPPER`] whose VALUE is the next word, so both words are the
/// wrapper's own rather than the command's (`sudo(8)`: the user, group, prompt, host, role,
/// type, chroot, directory and timeout a command may be run under, and the user a password is
/// read for). The `--option=value` spelling of each is one word and needs no entry.
const PRIVILEGE_WRAPPER_VALUE_OPTIONS: &[&str] = &[
    "-u", "--user", "-g", "--group", "-p", "--prompt", "-h", "--host", "-r", "--role", "-t",
    "--type", "-R", "--chroot", "-D", "--chdir", "-T", "--command-timeout", "-C", "--close-from",
    "-U", "--other-user",
];

/// The options of [`PRIVILEGE_WRAPPER`] that name the USER the command is to run as, and the
/// one identity a session has: an agent's script runs as the superuser, which is the identity
/// the command the wrapper names is performed with. An invocation naming ANOTHER user asks for
/// an identity this session does not have, so it is one the wrapper performs nothing of rather
/// than one performed as the identity it has.
const PRIVILEGE_WRAPPER_USER_OPTIONS: &[&str] = &["-u", "--user", "-U", "--other-user"];

/// See [`PRIVILEGE_WRAPPER_USER_OPTIONS`].
const SUPERUSER: &str = "root";

/// The command that runs another one FOR A WHILE: `timeout` — "start COMMAND, and kill it if
/// still running after DURATION", whose operands are that duration, "the command to run and
/// any arguments".
///
/// It is a wrapper of the same kind as [`COMMAND_WRAPPERS`] with a duration of its own, so the
/// command it names IS the command performed ([`ShellSession::run_simple_command`]) — nothing
/// this session performs waits on anything outside it, and the only time a command here takes
/// is the time it STATES ([`ShellSession::run_sleep`]). What the duration then decides is
/// whether that command ran out of it: one that did is reported as this wrapper ended it
/// ([`TIMED_OUT_STATUS`]) rather than as the command's own answer. A `timeout` naming no
/// duration, or no utility, runs nothing.
///
/// So the duration is measured against the time the commands under it STATED, which is the
/// only time there is to spend here: a command that states none runs to its own end whatever
/// the duration says, and is held instead by the session's command budget
/// ([`Bounds::commands`]) — as is a command that states more than one session may
/// ([`Bounds::sleep_seconds`]).
const DURATION_WRAPPER: &str = "timeout";

/// The options of [`DURATION_WRAPPER`] whose VALUE is the next word, so both words are the
/// wrapper's own rather than the command's (`timeout(1)`: the signal it sends and the further
/// duration after which it sends `KILL`). The `--option=value` spelling of each is one word and
/// needs no entry.
const DURATION_WRAPPER_VALUE_OPTIONS: &[&str] = &["-s", "--signal", "-k", "--kill-after"];

/// The option of [`DURATION_WRAPPER`] that keeps the COMMAND's own answer for a command the
/// duration ran out on: "--preserve-status: exit with the same status as COMMAND, even when the
/// command times out".
const PRESERVE_STATUS_OPTION: &str = "--preserve-status";

/// What [`DURATION_WRAPPER`] answers for a command it ended: "if the command times out, and
/// --preserve-status is not specified, then exit with status 124" (`timeout(1)`).
const TIMED_OUT_STATUS: i32 = 124;

/// The command that runs another one AS A TRANSIENT UNIT of the machine's init system:
/// `systemd-run` — "create and start a transient .service or .scope unit and run the specified
/// COMMAND in it", which is how a program started from inside a machine is left RUNNING past
/// the command that started it (a server it leaves listening) or is held to a property the init
/// system enforces.
///
/// It is a wrapper of the same kind as [`COMMAND_WRAPPERS`] with options of its own, which is
/// why it is read apart from them: the words it consumes are its own, and the command it names
/// IS the command performed, with the words after it as that command's own
/// ([`ShellSession::run_simple_command`]). One naming no command at all runs nothing, which is
/// its own usage failure.
///
/// What differs from the wrappers above is what the INVOCATION answers for that command, which
/// is the unit's own contract: a transient SERVICE is started and left to run, so the
/// invocation answers whether it STARTED rather than what the command inside it came to, and
/// what that command writes reaches the init system's journal rather than this session's
/// streams. An invocation that WAITS for the unit answers the command's own status
/// ([`TRANSIENT_UNIT_WAITING_OPTIONS`]), and one that CONNECTS the unit's streams to the caller
/// — a scope, which runs the command in the caller's own context — writes what the command
/// wrote ([`TRANSIENT_UNIT_CONNECTED_OPTIONS`]).
///
/// Only a session that works in a MACHINE's tree performs it: the init system is part of a
/// machine, as the forms of [`ShellSession::in_volume`] are, and a session that is not in one
/// has no init system to hand a job to.
///
/// What the unit the job ran under is CALLED is not reported: the name the init system mints
/// for an invocation that names none, and the resources it accounts to a unit that has ended,
/// are values of that one run, so nothing of them is invented here.
const TRANSIENT_UNIT_WRAPPER: &str = "systemd-run";

/// The special built-in that REPLACES the session with the command it names: "the `exec`
/// utility shall open, close, and/or copy file descriptors as specified by any redirections as
/// part of the command. If `exec` is specified with command, it shall replace the shell with
/// command without creating a new process."
///
/// So a command written with it IS the command performed, with the words after it as that
/// command's own — the same reading the wrappers above are given
/// ([`ShellSession::run_simple_command`]) — and what the program wrote AFTER it is not
/// performed at all: the session WAS that command, so it ends with the status that command
/// answered ([`ShellSession::exit_status`]). A container's or a script's own command uses it
/// exactly for that, handing its one process to the program it ends on.
///
/// `exec` with NO command is the other form: "if `exec` is specified without command, any
/// redirections shall take effect in the current shell execution environment" — a change to the
/// streams of the session ITSELF, which this session performs nothing of, so such an invocation
/// is reported as a command form that was not performed rather than silently dropping the
/// redirections it was asked to make. With neither a command nor a redirection there is nothing
/// to perform and nothing to drop, which is the no-op any shell answers.
const EXEC_COMMAND: &str = "exec";

/// The options of [`EXEC_COMMAND`] whose VALUE is the next word: `-a name` passes `name` as the
/// zeroth argument of the command, which is the command's own argument vector rather than
/// anything this session reads. The `-c` and `-l` options carry no value and are dropped with
/// the wrapper's other words.
const EXEC_VALUE_OPTIONS: &[&str] = &["-a"];

/// Whether `redirections` asks for nothing at all, which is what tells a bare [`EXEC_COMMAND`]
/// that performs nothing from one that was asked to change the session's own streams.
fn redirects_nothing(redirections: &Redirections) -> bool {
    redirections.out.is_none()
        && redirections.error.is_none()
        && redirections.input.is_none()
        && redirections.input_text.is_none()
        && !redirections.error_to_out
        && !redirections.out_to_error
}

/// The options of [`TRANSIENT_UNIT_WRAPPER`] whose VALUE is the next word, so both words are
/// the wrapper's own rather than the command's (`systemd-run(1)`: the unit, the properties, the
/// description, the slice, the service type, the identity, the niceness, the working directory,
/// the environment, the schedules a timer is made for and the manager the job is sent to). The
/// `--option=value` spelling of each is one word and needs no entry.
const TRANSIENT_UNIT_VALUE_OPTIONS: &[&str] = &[
    "-u",
    "--unit",
    "-p",
    "--property",
    "--description",
    "--slice",
    "--service-type",
    "--uid",
    "--gid",
    "--nice",
    "--working-directory",
    "-E",
    "--setenv",
    "--expand-environment",
    "--on-active",
    "--on-boot",
    "--on-startup",
    "--on-unit-active",
    "--on-unit-inactive",
    "--on-calendar",
    "--timer-property",
    "--path-property",
    "--socket-property",
    "-H",
    "--host",
    "-M",
    "--machine",
];

/// The options of [`TRANSIENT_UNIT_WRAPPER`] that make the invocation WAIT for the unit, and so
/// answer the status the command inside it ended on: `--wait` — "synchronously wait for the
/// transient service to terminate", which propagates what it exited with — and the three forms
/// that run the command in the caller's own place rather than as a service left running
/// (`--scope`, `--pty`, `--pipe`, and the shell `--shell` starts, which is a pty).
const TRANSIENT_UNIT_WAITING_OPTIONS: &[&str] = &[
    "--wait", "--scope", "-t", "--pty", "-P", "--pipe", "-S", "--shell",
];

/// The options of [`TRANSIENT_UNIT_WRAPPER`] that CONNECT the unit's streams to the caller, so
/// what the command wrote is what the invocation wrote: a `--scope`, whose command runs in the
/// caller's own context, and the two that attach its streams (`--pty`, `--pipe`, `--shell`).
/// Every other invocation leaves the command's output to the journal.
const TRANSIENT_UNIT_CONNECTED_OPTIONS: &[&str] =
    &["--scope", "-t", "--pty", "-P", "--pipe", "-S", "--shell"];

/// The SECONDS a duration word states — `None` for a word that states no duration at all, or
/// one no finite number of seconds can hold.
///
/// One reading for both utilities that take one, which spell it the same way: `sleep`'s time
/// operand and the DURATION of [`DURATION_WRAPPER`] are "a floating point number with an
/// optional suffix: `s` for seconds (the default), `m` for minutes, `h` for hours or `d` for
/// days". What is checked is the SCALED value, which is the one answered: a word near the top
/// of the range states no duration once its suffix is applied to it.
fn stated_seconds(operand: &str) -> Option<f64> {
    let (value, unit) = match operand.chars().next_back() {
        Some(suffix @ ('s' | 'm' | 'h' | 'd')) => (
            &operand[..operand.len().saturating_sub(suffix.len_utf8())],
            suffix,
        ),
        _ => (operand, 's'),
    };
    let stated = value.parse::<f64>().ok()?;
    let factor = match unit {
        'm' => 60.0,
        'h' => 3_600.0,
        'd' => 86_400.0,
        _ => 1.0,
    };
    let seconds = stated * factor;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// The commands an assignment written before them persists in the session for: POSIX's
/// special built-in utilities, for which "variable assignments specified with special
/// built-in utilities remain in effect after the built-in completes". For every other command
/// an assignment before it is that command's environment alone.
const PERSISTING_COMMANDS: &[&str] = &[":", ".", "exit", "export", "unset", SET_COMMAND];

/// One OPTION of the shell a program's `set` command turns on or off, out of the options
/// whose effect this session performs.
///
/// Each is an option POSIX gives `set`, and each changes how the commands AFTER it are
/// performed rather than doing anything itself — which is why a session holds them
/// ([`ShellOptions`]) instead of the command answering out of them. An option whose effect
/// this session does not perform is not here, and `set` fails closed for it like every other
/// form no session performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellOption {
    /// `-e`, `-o errexit`: "when this option is on, when any command fails … the shell
    /// immediately shall exit".
    ErrExit,
    /// `-u`, `-o nounset`: "the shell shall write a message to standard error when it tries
    /// to expand a variable that is not set and immediately exit".
    NoUnset,
    /// `-o pipefail`: the status of a pipeline is the last command in it that failed, and
    /// zero for one in which none did.
    PipeFail,
}

/// The letter `set` names an option by, for the options that have one: `-e` and `-u`.
/// `pipefail` is named only by `-o`, which is how the shell spells it.
fn option_lettered(letter: char) -> Option<ShellOption> {
    match letter {
        'e' => Some(ShellOption::ErrExit),
        'u' => Some(ShellOption::NoUnset),
        _ => None,
    }
}

/// The option `set -o NAME` names, for the options this session performs.
fn option_named(name: &str) -> Option<ShellOption> {
    match name {
        "errexit" => Some(ShellOption::ErrExit),
        "nounset" => Some(ShellOption::NoUnset),
        "pipefail" => Some(ShellOption::PipeFail),
        _ => None,
    }
}

/// The letter that names an option by its long NAME instead ([`option_named`]): the word
/// after the one carrying it, wherever in a group of letters it stands — `set -o pipefail`
/// and `set -uo pipefail` are the same option.
const LONG_OPTION_LETTER: char = 'o';

/// Which of those options are ON in a session right now — all of them off for a session
/// whose program has not turned one on, which is how a shell starts.
#[derive(Debug, Clone, Copy, Default)]
struct ShellOptions {
    /// See [`ShellOption::ErrExit`].
    errexit: bool,
    /// See [`ShellOption::NoUnset`].
    nounset: bool,
    /// See [`ShellOption::PipeFail`].
    pipefail: bool,
}

/// What the shell writes for the expansion of a variable it holds none of while
/// [`ShellOption::NoUnset`] is on, beside ending the program on a non-zero status:
/// `<name>: parameter not set`, under the name the shell writes its diagnostics with
/// ([`SHELL_NAME`]).
const PARAMETER_NOT_SET: &str = "parameter not set";

/// What a shell writes about a command NAME its search resolved nothing for, and the name it
/// writes its own diagnostics under ([`ShellSession::command_not_found`]): a shell prefixes
/// one with the name it was invoked as, and this session is the `sh` a program's command
/// lines are performed by.
const COMMAND_NOT_FOUND: &str = "command not found";
/// See [`COMMAND_NOT_FOUND`].
const SHELL_NAME: &str = "sh";

/// What a shell writes about a WORD whose expansion it cannot perform
/// ([`ShellSession::not_performed`]): `<word>: bad substitution`, which is what a shell says
/// about a substitution it does not understand.
const BAD_SUBSTITUTION: &str = "bad substitution";

/// What this session writes about a REDIRECTION it performs no form of, an ASSIGNMENT it
/// cannot make, and a command FORM it performs nothing of: each is a command that did not run,
/// so each says so ([`ShellSession::not_performed`]). A shell performs all three, so there is
/// no shell wording to take: these are this session's own, written in the one shape a shell's
/// diagnostics take.
const REDIRECTION_NOT_PERFORMED: &str = "this redirection is not performed";

/// See [`REDIRECTION_NOT_PERFORMED`].
const ASSIGNMENT_NOT_PERFORMED: &str = "this assignment is not performed";

/// See [`REDIRECTION_NOT_PERFORMED`].
const COMMAND_FORM_NOT_PERFORMED: &str = "this command form is not performed";

/// What this session writes about a PROGRAM past the bounds a parse of one is given
/// ([`within_parse_bounds`]) and about one reached after the command budget is spent
/// ([`Bounds::commands`]): each is a program that did not run, so each says so. The emulator's
/// own wording, for the emulator's own bounds.
const PAST_PARSE_BOUNDS: &str = "this program is past the bounds this shell reads one in";

/// See [`PAST_PARSE_BOUNDS`].
const COMMAND_BUDGET_SPENT: &str = "this program has spent the commands one program may run";

/// What a shell writes about a program it could not PARSE, beside the status it exits with for
/// one ([`Statuses::syntax_error`]).
const SYNTAX_ERROR: &str = "syntax error";

/// How a diagnostic names a COMPOUND command this session performs no form of — the control
/// flow a shell grammar admits beyond the forms [`ShellSession::run_compound`] performs.
const COMPOUND_FORM: &str = "this compound command";

/// Whether the shell PATTERN `pattern` matches `value`, as a `case` clause compares them — and
/// `None` for a pattern this comparison does not READ, which is a command that did not run.
///
/// The comparison is this workspace's one wildcard match
/// ([`crate::iam_authorization::wildcard_match`], case-sensitive as a shell's is), which reads
/// two of the three constructs a `case` pattern is written with: `*` for any run of characters
/// and `?` for one. The third is the BRACKET EXPRESSION (`[abc]`, `[!a-z]`, `[0-9]`), which
/// that match does not read — so a pattern carrying one is answered `None` rather than compared
/// as the literal text it is not: a `case` that silently took another branch for a pattern it
/// did not understand would answer a question nothing decided.
///
/// The pattern arrives EXPANDED, so a wildcard that reached it through a quote is read as the
/// wildcard it spells.
///
/// It is PUBLIC because two sessions of this workspace compare a `case` pattern — this one and
/// the container shell of Amazon ECS — and one comparison is what keeps them from answering
/// differently about the same pattern.
#[must_use]
pub fn case_pattern_matches(pattern: &str, value: &str) -> Option<bool> {
    if pattern.contains(BRACKET_EXPRESSION_OPEN) {
        return None;
    }
    Some(crate::iam_authorization::wildcard_match(
        pattern, value, true,
    ))
}

/// What opens a BRACKET EXPRESSION in a shell pattern, which is the construct
/// [`case_pattern_matches`] does not read.
const BRACKET_EXPRESSION_OPEN: char = '[';

/// How a diagnostic names a `case` PATTERN the comparison above does not read.
const PATTERN_NOT_PERFORMED: &str = "this pattern is not performed";

/// What a shell writes about the FILE a redirection named and could not be opened or written
/// ([`ShellSession::cannot_create`]): `cannot create <path>`, the words a shell says it in,
/// followed by the path the redirection named.
const CANNOT_CREATE: &str = "cannot create";

/// The diagnostic for a WORD this session could not expand: the word as the program wrote it,
/// then what a shell says about a substitution it does not understand
/// ([`BAD_SUBSTITUTION`]).
fn bad_substitution(word: &str) -> String {
    format!("{word}: {BAD_SUBSTITUTION}")
}

/// How many bytes of a command a diagnostic NAMES it by ([`shown_command`]).
///
/// The command is a caller's text, and a diagnostic is kept for the caller to read, so what
/// one of them can make this process hold is bounded here. Wide enough for the whole of an
/// ordinary command line.
const MAX_SHOWN_COMMAND_BYTES: usize = 512;

/// One command as the program wrote it — its name, then its words — for a diagnostic that has
/// to name it, cut on a character boundary at [`MAX_SHOWN_COMMAND_BYTES`].
fn shown_command(name: Option<&str>, words: &[String]) -> String {
    let mut written = String::new();
    for part in name.into_iter().chain(words.iter().map(String::as_str)) {
        if !written.is_empty() {
            written.push(' ');
        }
        written.push_str(part);
        if written.len() >= MAX_SHOWN_COMMAND_BYTES {
            break;
        }
    }
    let mut cut = written.len().min(MAX_SHOWN_COMMAND_BYTES);
    while cut > 0 && !written.is_char_boundary(cut) {
        cut -= 1;
    }
    written.truncate(cut);
    written
}

/// The variable a shell searches a command NAME in the directories of: "PATH … shall be used
/// … to effect command interpretation". Searched over the TREE a session works over and over
/// nothing else ([`ShellSession::performed_tree_program`]).
const SEARCH_PATH_VARIABLE: &str = "PATH";

/// The names a NESTED shell of this session is invoked under, which is also the whole of what
/// a resolved program's interpreter line may name: a program of this environment is performed
/// by this session, so a file asking for another interpreter asks for a program the
/// environment has to provide.
///
/// Shared with the callers that resolve a program before handing a line to a session, for the
/// reason [`command_base_name`] is.
pub const NESTED_SHELL_NAMES: &[&str] = &["sh", "bash"];

/// The last component of `path`, which is the name a program is known by.
///
/// Shared with the callers that resolve a program themselves before handing a line to a
/// session (`…lambda…::state::execution::guest_child_process`), so one reading of a program's
/// name serves both.
#[must_use]
pub fn command_base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The interpreter a script's own first line names (`#!/bin/sh`, `#!/usr/bin/env bash`), and
/// `None` for a file that names none — which is a file a shell runs itself.
///
/// The program `env` RUNS the one named after it, so the name read through it is that one.
/// Shared for the reason [`command_base_name`] is: a caller that decides whether it can run a
/// program at all reads its interpreter line the same way the session does.
#[must_use]
pub fn script_interpreter(text: &str) -> Option<String> {
    let line = text.lines().next()?.strip_prefix("#!")?.trim();
    let mut words = line.split_whitespace();
    let first = words.next()?;
    if command_base_name(first) == "env" {
        // `env NAME=VALUE … PROGRAM`: the program is the first word that is neither an
        // assignment nor an option of `env` itself.
        return words
            .find(|word| !word.contains('=') && !word.starts_with('-'))
            .map(str::to_string);
    }
    Some(first.to_string())
}

/// One stream of a finished session as the BYTES it wrote: the session keeps what a command
/// wrote as the LINES of it ([`ShellSession::output`], [`ShellSession::errors`]), so the stream
/// is those lines separated by the newlines between them, closed by one only when the program's
/// own last write was — `ends_with_newline`, which the session answers for each of its two
/// streams ([`ShellSession::output_ends_with_newline`],
/// [`ShellSession::errors_end_with_newline`]). A session that wrote nothing wrote no bytes at
/// all.
///
/// The ONE reading of that for every caller whose API reports a stream's bytes rather than its
/// lines, so two of them cannot differ about it: what such a member carries is what the program
/// wrote, and nothing terminates its last line for it.
#[must_use]
pub fn stream_text(lines: &[String], ends_with_newline: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut written = lines.join("\n");
    if ends_with_newline {
        written.push('\n');
    }
    written
}

/// Hold `line` to `limit` bytes, cut on a character boundary — the ONE ceiling one line of a
/// kept stream is held to, applied wherever a line of it is written
/// ([`ShellSession::output`], [`ShellSession::errors`]).
fn within_line_bytes(line: &mut String, limit: usize) {
    if line.len() <= limit {
        return;
    }
    let mut cut = limit;
    while cut > 0 && !line.is_char_boundary(cut) {
        cut -= 1;
    }
    line.truncate(cut);
}

/// What a shell adds to a signal number to report the status of a command a signal ended:
/// "the exit status of a command that terminated because it received a signal shall be
/// reported as greater than 128" — 128 plus the signal's number.
pub const EXIT_SIGNAL_BASE: i32 = 128;

/// The number of the signal a runtime KILLS a process with, which no handler can intercept:
/// `SIGKILL` is signal 9.
pub const SIGKILL_NUMBER: i32 = 9;

/// The status a program ends with when the environment it runs in KILLED it for using more
/// memory than that environment gives it ([`SessionConfig::memory`]): the kill is a
/// `SIGKILL`, so the status is [`EXIT_SIGNAL_BASE`] plus [`SIGKILL_NUMBER`].
pub const KILLED_BY_MEMORY_STATUS: i32 = EXIT_SIGNAL_BASE + SIGKILL_NUMBER;

/// The number of the signal a runtime ENDS a process with when it asks it to stop:
/// `SIGTERM` is signal 15.
pub const SIGTERM_NUMBER: i32 = 15;

/// The status a program ends with when the environment it runs in ENDED it for taking longer
/// than that environment allows it ([`SessionConfig::allowed_time`]): the end is a `SIGTERM`,
/// so the status is [`EXIT_SIGNAL_BASE`] plus [`SIGTERM_NUMBER`].
pub const ENDED_FOR_TIME_STATUS: i32 = EXIT_SIGNAL_BASE + SIGTERM_NUMBER;

/// The statuses a session answers with, so a service whose API reports a status reports the
/// one a shell answers for its own condition.
#[derive(Debug, Clone, Copy)]
pub struct Statuses {
    /// The status of a command that ran to success.
    pub success: i32,
    /// The status of a command that ran and answered failure, which is what the `false`
    /// utility is specified to do ("exit with a status code indicating failure").
    pub failure: i32,
    /// The status a shell reports for a line it could not parse — what `sh` is specified to
    /// exit with on a syntax error it detects.
    pub syntax_error: i32,
    /// The status a shell reports when "the utility to be executed could not be found",
    /// which is what a session answers for every command it provides no program for, for a
    /// command form it does not perform, and for a line past its bounds.
    pub could_not_run: i32,
}

impl Default for Statuses {
    /// The statuses POSIX gives those four conditions.
    fn default() -> Self {
        Self {
            success: 0,
            failure: 1,
            syntax_error: 2,
            could_not_run: 127,
        }
    }
}

/// How much one session may do. Every field is the EMULATOR'S number, not a modelled one:
/// the programs are caller-supplied text, so what one of them can cost is bounded here.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    /// How many commands one session performs before it is given up on. Latched: past it a
    /// line performs nothing at all.
    pub commands: usize,
    /// The longest line a session reads.
    pub command_bytes: usize,
    /// How many grouping indicators or reserved words one line may carry before the session
    /// gives up on reading it — what keeps the grammar's own recursion in range, since a
    /// parser descends once per nested group.
    pub nesting: usize,
    /// How many bytes one word's expansion may produce.
    pub expansion_bytes: usize,
    /// How many bytes ONE line's expansions may materialise at once, which is their SUM.
    pub line_expansion_bytes: usize,
    /// How many bytes of variables one session may hold at once.
    pub session_bytes: usize,
    /// How many variables one session may hold at once, so neither a few long values nor
    /// very many short ones grow the store without a stated ceiling.
    pub session_variables: usize,
    /// How deeply a word's expansion is walked, applied to the pieces a quoted word nests.
    pub word_depth: usize,
    /// How many command substitutions and `sh -c` programs one session performs, which is
    /// what bounds the work a program can reach by nesting one inside another. Each one
    /// also spends a command of [`Bounds::commands`].
    pub substitutions: usize,
    /// How deeply those substitutions and nested `sh -c` programs may nest, which is what
    /// keeps this module's own recursion in range.
    pub substitution_depth: usize,
    /// How many bytes ONE substitution may capture before it has no value at all, which is
    /// also what ONE stage of a pipeline may pass to the stage after it.
    pub substitution_bytes: usize,
    /// How many files one session's own tree holds at once.
    pub files: usize,
    /// How many bytes ONE of those files may hold, which is also how much of a redirected
    /// command's output is collected for it.
    pub file_bytes: usize,
    /// How many bytes the whole tree may hold at once, so neither a few large files nor very
    /// many small ones grow it without a stated ceiling.
    pub tree_bytes: usize,
    /// How many seconds of `sleep` one session may state in total ([`ShellSession::slept`]),
    /// so a caller that honours that time is never asked for an unbounded wait.
    pub sleep_seconds: u64,
}

impl Default for Bounds {
    /// Bounds far above any real program of the kinds these services carry, and far below
    /// what would cost the host anything noticeable.
    fn default() -> Self {
        Self {
            commands: 1_000,
            command_bytes: 16 * 1024,
            nesting: 64,
            expansion_bytes: 64 * 1024,
            line_expansion_bytes: 256 * 1024,
            session_bytes: 1024 * 1024,
            session_variables: 4_096,
            word_depth: 32,
            substitutions: 256,
            substitution_depth: 8,
            substitution_bytes: 64 * 1024,
            files: 256,
            file_bytes: 256 * 1024,
            tree_bytes: 4 * 1024 * 1024,
            sleep_seconds: 300,
        }
    }
}

/// How much of what a program WROTE a session keeps, for a caller that reports it.
///
/// A caller that reports no output leaves this absent, and then nothing is kept at all: the
/// bytes a command writes are not delivered anywhere, so a session that is not asked for
/// them does not grow with them.
#[derive(Debug, Clone, Copy)]
pub struct OutputLimits {
    /// How many lines one session keeps. Past it a line is not kept at all.
    pub lines: usize,
    /// How many bytes ONE kept line may carry. A longer line is TRUNCATED on a character
    /// boundary rather than dropped, so what the program wrote is still reported.
    pub line_bytes: usize,
}

/// What a session is constructed with: its statuses, its bounds, whether it keeps what
/// the program wrote, and how much MEMORY the environment it runs in gives it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionConfig {
    /// See [`Statuses`].
    pub statuses: Statuses,
    /// See [`Bounds`].
    pub bounds: Bounds,
    /// See [`OutputLimits`]; `None` keeps no output.
    pub output: Option<OutputLimits>,
    /// How many BYTES of memory the environment this program runs in gives it.
    ///
    /// The CALLER's own fact rather than a bound of this module's — the memory a container's
    /// declaration states for it — and a HARD one: a program whose values would take what it
    /// holds past this much is KILLED where it stands
    /// ([`ShellSession::killed_for_memory`]), because that is what a runtime holding such a
    /// limit does to a process that goes past it. `None` for a caller whose environment
    /// states no such limit, which is held to [`Bounds`] alone.
    pub memory: Option<usize>,
}

/// The characters that open a nested group in a line, counted by [`within_parse_bounds`]: a
/// subshell or command substitution, a brace group or expansion, a bracket expression, and
/// the older command-substitution spelling.
const NESTING_INDICATORS: [char; 4] = ['(', '{', '[', '`'];

/// The reserved WORDS that open or close a nested command in a line, counted by
/// [`within_parse_bounds`] beside [`NESTING_INDICATORS`]: the shell's compound commands nest
/// through these rather than through any character, so counting characters alone would leave
/// the grammar's recursion unbounded for a line of `if … then …`. The words that CLOSE one
/// are counted too, which can only make the count higher — an over-count refuses a line and
/// never admits one.
const NESTING_WORDS: [&str; 16] = [
    "if", "then", "elif", "else", "fi", "while", "until", "for", "select", "case", "esac", "in",
    "do", "done", "function", "time",
];

/// The characters a reserved word may be glued to in a line: the shell's own separators and
/// operators. A word is counted when it stands between any of these (or whitespace), so
/// `:;if` carries an `if` exactly as `: ; if` does.
const WORD_SEPARATORS: [char; 10] = [';', '&', '|', '(', ')', '{', '}', '<', '>', '!'];

/// The path a session's tree keys a file by, for the path a program named — `None` when the
/// program named no path at all.
///
/// A relative path is what a program's commands write, and `./name` and `name` are the same
/// file to them, so the one spelling that differs only in that prefix is folded into it.
/// Nothing else about the path is interpreted: it is a key in this session's own tree, never
/// a path on the host.
fn file_path(named: &str) -> Option<String> {
    let trimmed = named.trim();
    let folded = trimmed.strip_prefix("./").unwrap_or(trimmed);
    (!folded.is_empty()).then(|| folded.to_string())
}

/// Whether `line` is inside the bounds a parse is given: its size, and how many nested
/// commands it opens — through a grouping character or a reserved word.
///
/// Checked WITHOUT parsing, which is the point: the parser is what the nesting bound
/// protects. The count can only be higher than the depth a parse descends to, never lower,
/// so it refuses a program and never admits one; a caller that hands this session a whole
/// SCRIPT therefore states the bound for a script's worth of groups, and sizes the stack its
/// run is performed on for that bound (`…ec2…::state::guest_commands`).
///
/// It is deliberately a COUNT and not a measured depth: a depth would have to be measured
/// through the program's quoting and its here-documents to stay an upper bound on what the
/// parse descends to, and a measure that is not an upper bound is no bound at all — a closing
/// character of a quoted word would leave a group it never entered, and a program could then
/// hold the measure near zero while nesting without end.
fn within_parse_bounds(line: &str, bounds: &Bounds) -> bool {
    if line.len() > bounds.command_bytes {
        return false;
    }
    let grouped = line
        .chars()
        .filter(|character| NESTING_INDICATORS.contains(character))
        .count();
    let worded = line
        .split(|character: char| character.is_whitespace() || WORD_SEPARATORS.contains(&character))
        .filter(|word| NESTING_WORDS.contains(word))
        .count();
    grouped.saturating_add(worded) <= bounds.nesting
}

/// What one command SUBSTITUTION, or one redirected command, has captured so far.
#[derive(Debug, Default)]
struct Capture {
    /// The bytes the commands inside it wrote to standard output.
    text: String,
    /// How many of those bytes it may hold: what a file may hold for a redirected command
    /// ([`Bounds::file_bytes`]), and what a substitution may be worth
    /// ([`Bounds::substitution_bytes`]).
    limit: usize,
    /// Set once it went past that limit, in which case the write did not happen at all and
    /// the substitution has no value rather than a clipped one.
    overflowed: bool,
}

/// The session one caller-supplied program runs in: the variables its commands see and
/// change, what its `echo` commands wrote (when the caller keeps output), the files its
/// redirections left behind, and how much running is left in its budget.
#[derive(Debug)]
pub struct ShellSession {
    config: SessionConfig,
    /// The variables this session holds, which is what a word's parameter expansion resolves
    /// against and what a caller reads an exported variable from.
    variables: BTreeMap<String, String>,
    /// How many bytes those variables' names and values come to, kept as they are written
    /// rather than recomputed, so the session-bytes check costs one addition however many
    /// variables the session holds.
    held_bytes: usize,
    /// How many more bytes the line being run may expand to, reset for each line.
    expansion_left: usize,
    /// How many more commands this session may perform.
    commands_left: usize,
    /// The status `exit` ended this session with, once a command asked for one: every later
    /// line is then not performed at all, the way a shell stops at `exit`.
    exit_status: Option<i32>,
    /// What the program wrote, one entry per performed command that wrote a line, kept only
    /// when the configuration asks for it.
    output: Vec<String>,
    /// What the program's commands reported they could not do, one entry per line, kept
    /// under the same limits as [`Self::output`] and for the same callers: a service whose
    /// API reports the two streams SEPARATELY ([`Self::errors`]) reads this one, and nothing
    /// is kept at all for a session whose configuration asks for no output.
    errors: Vec<String>,
    /// Whether the last write KEPT on standard output ended with a newline, and the same for
    /// standard error.
    ///
    /// The lines alone cannot say: a program that wrote `value\n` and one that wrote `value`
    /// (`printf '%s' value`, `echo -n value`) keep the same one line, and a caller whose API
    /// is the FILE those writes came to — a container's log, read as the bytes it holds —
    /// answers the two differently. False for a stream nothing was kept on, which holds no
    /// bytes at all.
    output_ended_line: bool,
    /// See [`Self::output_ended_line`].
    errors_ended_line: bool,
    /// The programs the environment this session runs in provides, asked for a command
    /// neither catalog names; `None` for a session whose environment provides none.
    programs: Option<Box<dyn EnvironmentPrograms>>,
    /// The tree this session's commands read and write when it runs in a MACHINE's one
    /// ([`Self::in_volume`]) — `None` for a session whose tree is its own
    /// ([`Self::files`]), which performs neither the file utilities nor the forms that reach
    /// a machine's other descriptors.
    volume: Option<ShellVolume>,
    /// The command substitutions being captured, innermost last: while one is open, what a
    /// command writes to standard output is ITS value rather than the session's output.
    captures: Vec<Capture>,
    /// How many captures are open at the one a COMPOUND command's `2>&1` applies to, where
    /// such a command is running ([`Self::run_redirected_compound`]): while that is the
    /// innermost capture, the diagnostics of the commands inside that compound command reach
    /// it beside their output. `None` while no such command is running.
    errors_into_capture: Option<usize>,
    /// For each command substitution being performed, innermost last, what the session's
    /// variable store has to be put back to when it ends: the value it held for each name the
    /// substituted commands touched, before they did. A substitution is a SUBSHELL, and this
    /// is what rolls one back — which costs what it changed rather than a copy of the store.
    substitution_undo: Vec<BTreeMap<String, Option<String>>>,
    /// The status of the last command substitution performed for the simple command being
    /// run, which is the status of a command that has no command name at all.
    last_substitution_status: Option<i32>,
    /// How many more substitutions and `sh -c` programs this session performs.
    substitutions_left: usize,
    /// How many `sh -c` programs are running inside one another right now, counted beside
    /// the captures above as the DEPTH this module's own recursion is bounded by.
    nested_programs: usize,
    /// The files this session's own tree holds, keyed by the path a redirection named — the
    /// tree of a session that was given no machine's.
    files: BTreeMap<String, String>,
    /// Set for a session whose own tree is the WORKING tree of the environment its program
    /// runs in ([`Self::with_file_utilities`]), which is what makes the file utilities
    /// ([`VOLUME_COMMANDS`]) commands this session performs over that tree.
    working_tree: bool,
    /// How many bytes that tree comes to, kept as it is written.
    tree_bytes: usize,
    /// Set when a write to the file a redirection named did not happen, which is what makes
    /// the command carrying it answer as one that could not be run.
    redirect_failed: bool,
    /// Set when a DIAGNOSTIC was written for the command being performed, so a command that
    /// could not be run and said nothing is still reported
    /// ([`ShellSession::run_simple_command`]). Snapshotted and restored around each command,
    /// the way [`Self::redirect_failed`] is: what a command nested inside one said is its own.
    said_why: bool,
    /// Set when a PROGRAM really ran for the command being performed — one the environment
    /// provides ([`ShellSession::performed_environment_program`]) or one the tree holds
    /// ([`ShellSession::performed_tree_program`]) — so the status it exited with is ITS answer
    /// and never read as a command this session performed nothing of, whatever that status is.
    /// Snapshotted and restored around each command, as [`Self::said_why`] is.
    ran_a_program: bool,
    /// What the stage BEFORE the command being performed wrote, which is that command's
    /// standard input — `None` for a command that is not reading one stage of a pipeline.
    /// Held by [`ShellSession::run_pipeline`] for the one command it belongs to, and taken by
    /// the first command that reads it, the way a stream is consumed by whoever reads it.
    piped_input: Option<String>,
    /// How long this session's `sleep` commands have stated the program took.
    slept: ::std::time::Duration,
    /// The directory the paths a program names WITHOUT one are resolved against, which `cd`
    /// is what changes ([`Self::run_change_directory`]). The root of the tree for a session
    /// nothing has changed it in, and never read for a session whose tree is its own: such a
    /// tree keys a file by the path a program named.
    working_directory: String,
    /// The shell OPTIONS this session performs the program under, which its own `set`
    /// commands turn on and off ([`Self::run_set`]).
    options: ShellOptions,
    /// How many enclosing commands are TESTING the status of what they run right now — the
    /// condition of an `if`, a `while` or an `until` — which is where [`ShellOption::ErrExit`]
    /// does not end the program: "the shell shall not exit if the command that fails is part
    /// of the … condition of a while, until or if statement".
    tested_status: usize,
    /// Whether the pipeline whose status the and-or list being performed answers with was
    /// written with `!`, which is the other place that option does not end the program: the
    /// status of such a pipeline is one the program itself is reading.
    negated_pipeline: bool,
    /// Set for a caller that reports standard output and standard ERROR as members of its own,
    /// which keeps a diagnostic off the console this session keeps
    /// ([`Self::reporting_both_streams`]).
    separate_errors: bool,
    /// Set for a caller whose API is ONE stream carrying both descriptors of the program, in
    /// the order it wrote them — a container's own log file among them
    /// ([`Self::reporting_one_stream`]). A session given a MACHINE's tree keeps its
    /// diagnostics that way anyway, because a console is one stream.
    console_stream: bool,
    /// How many COMPOUND commands are being performed inside one another right now, which is
    /// what bounds this module's own recursion over the grammar's control flow
    /// ([`Self::run_compound`]).
    compound_depth: usize,
    /// How many LOOPS are being performed inside one another right now, which is what decides
    /// whether `break` and `continue` have a loop to leave at all.
    loop_depth: usize,
    /// The loop the program asked to leave, and how many enclosing loops it is leaving —
    /// `None` while no `break` or `continue` is in flight. Set by those built-ins and taken by
    /// the loop that honours it ([`Self::run_loop_control`]).
    loop_control: Option<LoopControl>,
    /// The status of the most recent PIPELINE this session performed, which is what `$?`
    /// expands to ([`Self::expand_parameter`]). Zero before the first one, which is the status
    /// a shell reads before it has run anything.
    last_status: i32,
    /// The POSITIONAL PARAMETERS the program was given ([`Self::with_arguments`]): the name it
    /// was invoked under (`$0`) and the operands after it (`$1`, `$2`, …), which is what a
    /// caller that runs a SCRIPT with arguments hands it. Empty for a program invoked with
    /// none, where every one of them expands to nothing.
    positional: Vec<String>,
    /// How many ARITHMETIC expansions are being resolved inside one another right now, which is
    /// what bounds that path's own recursion ([`Self::expand_arithmetic`]).
    ///
    /// It is counted here rather than taken from the word's remaining depth because resolving
    /// one starts a new WORD — the expression's own text, whose expansions are resolved before
    /// the arithmetic is parsed — and a new word is given the whole word budget again. Without
    /// this, an expression nesting `$((…))` inside itself would restart the only counter that
    /// bounds the walk, so the recursion a single program text could drive would be bounded by
    /// the length of that text alone.
    arithmetic_depth: usize,
    /// How many commands of this program named something NOTHING resolved — see
    /// [`Self::unresolved_commands`].
    unresolved_commands: usize,
    /// How many bytes of memory the environment this session runs in gives the program
    /// ([`SessionConfig::memory`]), once the environment the session STARTS with is in place:
    /// those variables are the environment the program is given rather than something it
    /// allocated, so the limit is armed after they are held and applies to what the program
    /// itself would hold on top of them.
    memory_limit: Option<usize>,
    /// Set when the environment KILLED the program for going past that limit, after which no
    /// command of it is performed — see [`Self::killed_for_memory`].
    memory_killed: bool,
    /// Set when the environment ENDED the program for taking longer than it allows
    /// ([`ShellSession::allowing_time`]), after which no command of it is performed — see
    /// [`Self::ended_for_time`].
    ended_for_time: bool,
    /// How long the environment this session runs in ALLOWS the program to take
    /// ([`ShellSession::allowing_time`]) — `None` for a caller that allows it whatever time
    /// its own words state.
    allowed_time: Option<::std::time::Duration>,
    /// The FUNCTIONS the program itself defined, by the name each is called by: "the function
    /// shall be defined within the current shell execution environment", so a definition this
    /// program performed is a command every later command of it can name
    /// ([`Self::run_function`]). Held as the body the grammar read, shared rather than copied
    /// per call.
    functions: BTreeMap<String, ::std::sync::Arc<::brush_parser::ast::FunctionBody>>,
    /// Set when a `return` ended the function being performed, which is what tells the
    /// function's own invocation apart from an `exit` that ends the whole program
    /// ([`Self::run_function`]).
    returned: bool,
    /// How many FUNCTIONS are being performed inside one another right now, which is what
    /// bounds a function that calls itself ([`Self::run_function`]).
    function_depth: usize,
}

/// What a `break` or a `continue` asked for: which of the two it was, and how many enclosing
/// loops it leaves.
#[derive(Debug, Clone, Copy)]
struct LoopControl {
    /// Whether the loops being left go on to their next iteration (`continue`) or end
    /// (`break`).
    goes_on: bool,
    /// How many enclosing loops this leaves — "the n-th enclosing loop", at least one.
    levels: usize,
}

/// The FILES of the tree this session works over, handed to the ENVIRONMENT's programs
/// while one of them runs ([`ShellSession::run_environment_program`]).
///
/// It reaches the one tree the session's own commands read and write ([`ShellSession::read_path`],
/// [`ShellSession::write_path`]) and nothing else of the session.
struct SessionFiles<'a> {
    session: &'a mut ShellSession,
}

impl ProgramFiles for SessionFiles<'_> {
    fn read(&self, path: &str) -> Option<String> {
        self.session.read_path(path)
    }

    fn read_bytes(&self, path: &str) -> Option<Vec<u8>> {
        self.session.read_path_bytes(path)
    }

    fn write(&mut self, path: &str, contents: &str) -> bool {
        self.session.write_path(path, contents, false)
    }

    fn write_bytes(&mut self, path: &str, bytes: &[u8]) -> bool {
        self.session.write_path_bytes(path, bytes, false)
    }

    fn remove(&mut self, path: &str) -> bool {
        self.session.tree_remove_file(path)
    }

    fn entries_in(&self, path: &str) -> Vec<String> {
        self.session.tree_entry_names(path)
    }

    fn make_directories(&mut self, path: &str) -> bool {
        self.session.tree_make_directories(path)
    }

    fn mount(&mut self, path: &str, tree: ShellMountedTree) -> bool {
        self.session.tree_mount(path, tree)
    }

    fn unmount(&mut self, path: &str) -> bool {
        self.session.tree_unmount(path)
    }

    fn mounted_at(&self, path: &str) -> Option<ShellMountFacts> {
        self.session.tree_mounted_at(path)
    }

    fn file_system_at(&self, path: &str) -> Option<ShellMountFacts> {
        self.session.tree_file_system_at(path)
    }

    fn stored_byte_count(&self) -> Option<usize> {
        Some(self.session.tree_stored_bytes())
    }
}

/// The same files, as the SEAM the shared file utilities reach them through
/// ([`posix_shell_files::ShellFiles`]) — so what `cat`, `ls`, `mkdir`, `touch` and `rm` do and
/// SAY is written once for every session in this workspace, and what differs is only where
/// the files are.
///
/// A refusal is reported as the error the tree's answer stands for: this tree answers a write
/// or a removal with whether it happened, so a path it will not take one for is the
/// `No such file or directory` a session has always reported for it — except a path a program
/// may only READ, which is the read-only filesystem it is
/// ([`super::posix_shell_volume::ShellVolume::is_read_only`]). It keeps no mode, owner
/// or modification time, so it reports no [`posix_shell_files::FileEntry`] — which is what
/// makes a long listing a form these sessions do not perform.
impl ShellFiles for SessionFiles<'_> {
    fn read(&self, path: &str) -> Result<String, FileRefusal> {
        self.session.read_path(path).ok_or(FileRefusal::NotFound)
    }

    fn write(&mut self, path: &str, text: &str, append: bool) -> Result<(), FileRefusal> {
        if self.session.write_path(path, text, append) {
            Ok(())
        } else if self.session.tree_is_read_only(path) {
            Err(FileRefusal::ReadOnly)
        } else {
            Err(FileRefusal::NotFound)
        }
    }

    fn make_directories(&mut self, path: &str) -> Result<(), FileRefusal> {
        if self.session.tree_make_directories(path) {
            Ok(())
        } else if self.session.tree_is_read_only(path) {
            Err(FileRefusal::ReadOnly)
        } else {
            Err(FileRefusal::NotFound)
        }
    }

    fn remove_file(&mut self, path: &str) -> Result<(), FileRefusal> {
        if self.session.tree_holds_directory(path) {
            return Err(FileRefusal::IsADirectory);
        }
        if self.session.tree_is_read_only(path) {
            return Err(FileRefusal::ReadOnly);
        }
        if self.session.tree_remove_file(path) {
            Ok(())
        } else {
            Err(FileRefusal::NotFound)
        }
    }

    fn exists(&self, path: &str) -> bool {
        self.session.tree_holds(path)
    }

    fn is_file(&self, path: &str) -> bool {
        self.session.tree_holds_file(path)
    }

    fn is_directory(&self, path: &str) -> bool {
        self.session.tree_holds_directory(path)
    }

    fn writable(&self, path: &str) -> bool {
        // What `-w` asks is whether a write would be performed, and the write paths above
        // refuse a read-only entry: so a path of a read-only filesystem is held and not
        // writable, and every other path this tree accepts is both.
        self.session.tree_holds(path) && !self.session.tree_is_read_only(path)
    }

    fn entry_names(&self, path: &str) -> Vec<String> {
        self.session.tree_entry_names(path)
    }

    fn keeps_directories(&self) -> bool {
        // A session's OWN tree keys a file by its whole path and holds no directory entry, so
        // every directory above a file exists already; a MACHINE's tree holds them.
        self.session.volume.is_some()
    }
}

impl ShellSession {
    /// A session holding `variables`, with the whole command budget `config` allows left,
    /// whose environment provides no program beyond the catalog.
    ///
    /// The store's ceilings ([`Bounds::session_variables`], [`Bounds::session_bytes`]) hold
    /// for the variables a session STARTS with exactly as they do for the ones its program
    /// sets, so a caller handing it more than a session may hold hands it what fits: the rest
    /// are not in the environment the program is given.
    #[must_use]
    pub fn new(variables: BTreeMap<String, String>, config: SessionConfig) -> Self {
        let mut session = Self {
            variables: BTreeMap::new(),
            held_bytes: 0,
            expansion_left: config.bounds.line_expansion_bytes,
            commands_left: config.bounds.commands,
            exit_status: None,
            output: Vec::new(),
            errors: Vec::new(),
            output_ended_line: false,
            errors_ended_line: false,
            programs: None,
            volume: None,
            captures: Vec::new(),
            errors_into_capture: None,
            substitution_undo: Vec::new(),
            last_substitution_status: None,
            substitutions_left: config.bounds.substitutions,
            nested_programs: 0,
            files: BTreeMap::new(),
            working_tree: false,
            tree_bytes: 0,
            redirect_failed: false,
            said_why: false,
            ran_a_program: false,
            piped_input: None,
            slept: ::std::time::Duration::ZERO,
            working_directory: super::posix_shell_volume::ROOT.to_string(),
            options: ShellOptions::default(),
            tested_status: 0,
            negated_pipeline: false,
            separate_errors: false,
            console_stream: false,
            compound_depth: 0,
            loop_depth: 0,
            loop_control: None,
            last_status: 0,
            positional: Vec::new(),
            arithmetic_depth: 0,
            unresolved_commands: 0,
            memory_limit: None,
            memory_killed: false,
            ended_for_time: false,
            allowed_time: None,
            functions: BTreeMap::new(),
            returned: false,
            function_depth: 0,
            config,
        };
        for (name, value) in variables {
            if !session.set_variable(name, value) {
                break;
            }
        }
        // The memory the environment gives the program is a limit on what the PROGRAM holds,
        // so it is armed once the environment the session starts with is in place (see
        // [`Self::memory_limit`]). What those variables hold is accounted for all the same:
        // the program's own values are weighed on top of them.
        session.memory_limit = config.memory;
        session
    }

    /// [`Self::new`] for a session whose environment provides `programs` as well: a command
    /// the catalog does not name is asked of them before it is reported as one this session
    /// could not run.
    #[must_use]
    pub fn with_programs(
        variables: BTreeMap<String, String>,
        config: SessionConfig,
        programs: Box<dyn EnvironmentPrograms>,
    ) -> Self {
        Self {
            programs: Some(programs),
            ..Self::new(variables, config)
        }
    }

    /// A session holding `variables` that runs IN `volume`: a MACHINE's tree, which replaces
    /// the session's own as what its commands read and write, and the whole of what they can
    /// reach. See the module docs for the forms a session with one performs.
    #[must_use]
    pub fn in_volume(
        variables: BTreeMap<String, String>,
        config: SessionConfig,
        volume: ShellVolume,
    ) -> Self {
        Self {
            volume: Some(volume),
            ..Self::new(variables, config)
        }
    }

    /// The tree this session ran in, with everything its program wrote to it — `None` for a
    /// session that was given none. The caller keeps what it holds beside the machine, so
    /// the next run of a program on that machine reads what this one wrote.
    #[must_use]
    pub fn into_volume(self) -> Option<ShellVolume> {
        self.volume
    }

    /// This session with its OWN tree declared the WORKING tree of the environment the
    /// program runs in, so the file utilities ([`VOLUME_COMMANDS`]) are commands it performs
    /// over that tree.
    ///
    /// What a caller declares with this is that its environment HAS storage of its own — a
    /// build container's source directory, say — rather than only the files a redirection
    /// leaves behind. That tree keys a file by the whole path the program named and holds no
    /// directory entry of its own, so a directory of it exists exactly as long as a file
    /// under it does: `mkdir` has nothing to make and answers success (it fails only where a
    /// FILE already holds that path), `test -d` answers for a path some file lies under, and
    /// a write never needs the directory above it to have been made first. The forms that
    /// reach a MACHINE's other descriptors are not these: they stay a session given a
    /// machine's tree ([`Self::in_volume`]).
    #[must_use]
    pub fn with_file_utilities(mut self) -> Self {
        self.working_tree = true;
        self
    }

    /// This session with `programs` as the programs the ENVIRONMENT it runs in provides, for
    /// a caller that constructed it some other way than [`Self::with_programs`] — a session
    /// running in a MACHINE's tree ([`Self::in_volume`]) whose machine also has programs
    /// installed in it.
    ///
    /// The same seam [`Self::with_programs`] fills: a command neither catalog names is asked
    /// of `programs` before it is reported as one this session could not run.
    #[must_use]
    pub fn with_environment_programs(mut self, programs: Box<dyn EnvironmentPrograms>) -> Self {
        self.programs = Some(programs);
        self
    }

    /// The POSITIONAL PARAMETERS the program is given: `arguments[0]` is the name it was
    /// invoked under, which `$0` expands to, and the operands after it are `$1`, `$2` and so
    /// on — what a caller that runs a SCRIPT with operands hands it.
    ///
    /// A session given none holds none, and then every positional parameter expands to
    /// nothing, which is what an unset parameter expands to. `$@` expands to ONE FIELD PER
    /// operand, so a program given its caller's operands through it receives exactly those
    /// operands however many blanks, quotes or metacharacters they carry
    /// ([`Self::expand_parameter_addition`]); `$*` is the operands joined by one space, which
    /// is what that form is for.
    #[must_use]
    pub fn with_arguments(mut self, arguments: Vec<String>) -> Self {
        self.positional = arguments;
        self
    }

    /// This session with `text` as the STANDARD INPUT the program was given: the bytes the
    /// caller handed it, which the first command that reads standard input reads.
    ///
    /// It is a stream, so it is consumed by whoever reads it: the first command of a pipeline
    /// reads it ([`Self::run_pipeline`]), a command that reads none leaves it for whatever
    /// reads next, and a command whose own input is redirected reads that file instead.
    #[must_use]
    pub fn with_standard_input(mut self, text: String) -> Self {
        self.piped_input = Some(text);
        self
    }

    /// This session with `path` as the DIRECTORY its program starts in, which is what the
    /// paths it names without one are resolved against ([`Self::at`]) — the working directory
    /// the caller started the program in.
    ///
    /// Only a session that works over a tree resolves a path against it; for one whose tree is
    /// its own a path is a key, so there is nothing for this to change.
    #[must_use]
    pub fn in_directory(mut self, path: &str) -> Self {
        if let Some(resolved) = super::posix_shell_volume::resolved_path(path) {
            self.working_directory = resolved;
        }
        self
    }

    /// This session for a caller whose API reports the two streams SEPARATELY — one member
    /// for what the program wrote and one for what it reported it could not do.
    ///
    /// A session given a MACHINE's tree keeps a diagnostic on the console as well as in
    /// [`Self::errors`], because a console is where a machine's own diagnostics are read and
    /// the one stream a console carries is both of them. A caller that reports the two as
    /// members of its own reads them apart ([`Self::output`], [`Self::errors`]), so for it a
    /// diagnostic is NOT part of what the program wrote: this keeps it off the console, the
    /// way the two descriptors of a program are separate streams.
    #[must_use]
    pub fn reporting_both_streams(mut self) -> Self {
        self.separate_errors = true;
        self
    }

    /// This session keeping a diagnostic on the ONE stream the caller reads, beside what the
    /// program wrote to standard output and in the ORDER it wrote them.
    ///
    /// What a caller declares with this is that its API is a stream carrying both
    /// descriptors of the program rather than two of its own: a container's LOG FILE is one
    /// such stream — "the log file of the container" holds what it wrote on either
    /// descriptor, which is why a client reading it sees a diagnostic where the program
    /// wrote it rather than after everything else. A session given a MACHINE's tree is such
    /// a caller already, because a console is one stream.
    #[must_use]
    pub fn reporting_one_stream(mut self) -> Self {
        self.console_stream = true;
        self
    }

    /// Put `contents` at `path` in the tree this session reads and writes, the way the
    /// environment seeds a file its program is to find there — a source archive the build
    /// unpacked, a cached path it restored.
    ///
    /// `false` is a seed that did not happen, under [`Self::write_path`]'s rule: a path the
    /// tree does not accept, or a write past one of the tree's bounds.
    pub fn put_file(&mut self, path: &str, contents: &str) -> bool {
        self.write_path(path, contents, false)
    }

    /// The files the tree this session works over holds, as `(path, contents)` in path
    /// order — what the caller takes back out of a finished run: the files a build's
    /// commands produced, which are what its artifacts and its cache are selected from.
    #[must_use]
    pub fn tree_files(&self) -> Vec<(&str, &str)> {
        match &self.volume {
            Some(volume) => volume.stored_files().collect(),
            None => self
                .files
                .iter()
                .map(|(path, contents)| (path.as_str(), contents.as_str()))
                .collect(),
        }
    }

    /// How many bytes the files above come to, as one of them accounts for its path and its
    /// contents — what a program of the tree's owner reports as the storage IN USE
    /// ([`ProgramFiles::stored_byte_count`]).
    #[must_use]
    pub fn tree_stored_bytes(&self) -> usize {
        self.tree_files()
            .iter()
            .map(|(path, contents)| path.len().saturating_add(contents.len()))
            .sum()
    }

    /// Forget that a program ended this session with `exit`, so the next line runs.    ///
    /// For a caller that hands this session SEVERAL programs over one tree — a phase's
    /// command list and then the block that runs after it — where an `exit` ends the program
    /// that performed it and not the ones the caller runs next.
    pub fn clear_exit(&mut self) {
        self.exit_status = None;
    }

    /// The tree this session runs in, for a caller reading what the program has written to
    /// it so far.
    #[must_use]
    pub fn volume(&self) -> Option<&ShellVolume> {
        self.volume.as_ref()
    }

    /// The value this session holds for `name`, or `None` when it holds none.
    #[must_use]
    pub fn variable(&self, name: &str) -> Option<&str> {
        self.variables.get(name).map(String::as_str)
    }

    /// The status `exit` ended this session with, or `None` while nothing has.
    #[must_use]
    pub fn exit_status(&self) -> Option<i32> {
        self.exit_status
    }

    /// Whether the environment this session runs in KILLED the program for using more memory
    /// than that environment gives it ([`SessionConfig::memory`]).
    ///
    /// For a caller whose API reports WHY a program ended: a killed program did not end on its
    /// own, so what it was doing when the kill landed was never finished — only what it had
    /// already written is what it produced. The status such a program ends with is
    /// [`KILLED_BY_MEMORY_STATUS`].
    #[must_use]
    pub fn killed_for_memory(&self) -> bool {
        self.memory_killed
    }

    /// KILL the program: it asked for more memory than the environment it runs in gives it, so
    /// the environment ends it where it stands — nothing of it is performed from here on, and
    /// the status it ends with is the one a killed process ends with
    /// ([`KILLED_BY_MEMORY_STATUS`]).
    ///
    /// A kill is not a command's failure and no handler of the program sees it: the latch is
    /// the one `exit` sets, which is what makes every later line of the program unperformed.
    fn kill_for_memory(&mut self) {
        self.memory_killed = true;
        self.exit_status = Some(KILLED_BY_MEMORY_STATUS);
    }

    /// Whether the environment this session runs in ENDED the program for taking longer than
    /// that environment allows it ([`Self::allowing_time`]).
    ///
    /// For a caller that reports what the program DID: the lines it had written when the
    /// allowance ran out are all it ever wrote ([`Self::output`]), and the program never
    /// reached its own end, so the status it carries is the one the end gave it
    /// ([`ENDED_FOR_TIME_STATUS`]) and not one of its own.
    #[must_use]
    pub fn ended_for_time(&self) -> bool {
        self.ended_for_time
    }

    /// END the program: its own account of how long it has taken passed the time the
    /// environment it runs in allows it, so that environment stops it where it stands —
    /// nothing of it from here on is performed, and the status it ends with is the one a
    /// process its runtime stopped carries ([`ENDED_FOR_TIME_STATUS`]).
    ///
    /// Like a kill, this is not a command's failure and no handler of the program sees it: the
    /// latch is the one `exit` sets.
    pub(super) fn end_for_time(&mut self) {
        self.ended_for_time = true;
        self.exit_status = Some(ENDED_FOR_TIME_STATUS);
    }

    /// How long the environment this session runs in allows the program to take
    /// ([`Self::allowing_time`]).
    pub(super) fn allowed_time(&self) -> Option<::std::time::Duration> {
        self.allowed_time
    }

    /// ALLOW this session's program `allowed` of the time its own waits STATE it took
    /// ([`Self::slept`]), which is what says how long a program took here.
    ///
    /// The CALLER's own fact rather than a bound of this module's — a deadline its API gave the
    /// work, such as the duration a request allows one attempt of a job — and a HARD one, like
    /// the memory a caller's environment gives the program ([`SessionConfig::memory`]): a
    /// program whose stated time passes it is ENDED where it stands
    /// ([`Self::ended_for_time`]), so nothing of it after that point is performed, what it
    /// wrote is exactly what it had written when the allowance ran out, and the time it states
    /// it took is that allowance — the wait it asked for beyond the deadline is time it never
    /// reached. A session this is not called on is held to [`Bounds::sleep_seconds`] alone.
    #[must_use]
    pub fn allowing_time(mut self, allowed: ::std::time::Duration) -> Self {
        self.allowed_time = Some(allowed);
        self
    }

    /// How many commands of this program named something NOTHING resolved: no utility of this
    /// session's own catalogs, no program of the environment it runs in and no file of the
    /// tree it works over, so the command did not run at all
    /// ([`Self::command_not_found`] is where each is counted).
    ///
    /// For a caller that has to know whether what its program DID is the whole of what it
    /// asked for: a count of nothing means every command of it was performed here, and any
    /// count above that means the program asked for something this environment provides
    /// nothing of — whose effect, whatever the program wanted of it, is held nowhere. A
    /// caller reporting state the program may have changed reads this to tell what it holds
    /// from what it merely did not see.
    #[must_use]
    pub fn unresolved_commands(&self) -> usize {
        self.unresolved_commands
    }

    /// The lines this session's `echo` commands wrote, in the order they wrote them. Empty
    /// for a session whose configuration keeps no output.
    #[must_use]
    pub fn output(&self) -> &[String] {
        &self.output
    }

    /// [`Self::output`], taking the lines rather than borrowing them.
    #[must_use]
    pub fn into_output(self) -> Vec<String> {
        self.output
    }

    /// The lines kept so far, TAKEN out of this session: what it has written since the last
    /// time they were taken.
    ///
    /// For a caller that reads a session's output AS IT IS WRITTEN rather than once at the
    /// end — an INTERACTIVE session, whose client reads back what each line it typed wrote
    /// before it types the next. Taking them is also what keeps such a session inside the
    /// ceiling its configuration states ([`OutputLimits::lines`]): the ceiling then bounds
    /// what is held BETWEEN two reads, which is the memory one client can pin, rather than
    /// the whole of a session nobody closes.
    pub fn take_output(&mut self) -> Vec<String> {
        ::std::mem::take(&mut self.output)
    }

    /// [`Self::take_output`] for standard ERROR.
    pub fn take_errors(&mut self) -> Vec<String> {
        ::std::mem::take(&mut self.errors)
    }

    /// The lines this session's commands wrote to standard ERROR, in the order they wrote
    /// them — what a command reported it could not do.
    ///
    /// For a caller whose API reports the two streams as members of its own: a session given
    /// a MACHINE's tree keeps a diagnostic on its console ([`Self::output`]) as well, because
    /// that is where a guest's diagnostics are read, and for every other session this is the
    /// only place one is kept. Empty for a session whose configuration keeps no output, and
    /// for one whose commands reported nothing.
    #[must_use]
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Whether the last write kept on standard output ended with a NEWLINE, for a caller
    /// whose API is the file those writes came to ([`Self::output_ended_line`]).
    #[must_use]
    pub fn output_ends_with_newline(&self) -> bool {
        self.output_ended_line
    }

    /// [`Self::output_ends_with_newline`] for standard ERROR.
    #[must_use]
    pub fn errors_end_with_newline(&self) -> bool {
        self.errors_ended_line
    }

    /// How long this session's `sleep` commands stated the program took
    /// ([`Self::run_sleep`]).
    ///
    /// No thread waited for it: a caller whose API reports how long a command took, or
    /// converges a submitted task on it, is the one that honours this.
    #[must_use]
    pub fn slept(&self) -> ::std::time::Duration {
        self.slept
    }


    /// Perform one LINE of the program and answer the status the shell answered for it.
    ///
    /// A line that does not parse is the shell's own syntax error
    /// ([`Statuses::syntax_error`]); a line outside the bounds this parse is given
    /// ([`within_parse_bounds`]), or one reached after the command budget is spent, is a
    /// line this session did not perform at all, which is reported as a command it could
    /// not run ([`Statuses::could_not_run`]) rather than as one that succeeded.
    pub fn run(&mut self, line: &str) -> i32 {
        // Each line gets the whole expansion budget: the words of one line are live at the
        // same instant, and the words of the line before it are not.
        self.expansion_left = self.config.bounds.line_expansion_bytes;
        self.run_program(line)
    }

    /// [`Self::run`] without resetting the line's expansion budget: what a command
    /// substitution and an `sh -c` program are performed through, so the whole of one line
    /// — the commands nested inside it included — shares the one budget.
    fn run_program(&mut self, line: &str) -> i32 {
        if !within_parse_bounds(line, &self.config.bounds) {
            return self.not_performed(PAST_PARSE_BOUNDS, &Redirections::default());
        }
        if self.commands_left == 0 {
            return self.not_performed(COMMAND_BUDGET_SPENT, &Redirections::default());
        }
        let Ok(tokens) = ::brush_parser::tokenize_str(line) else {
            let _ = self.write_stderr(
                &format!("{SHELL_NAME}: {SYNTAX_ERROR}\n"),
                &Redirections::default(),
            );
            return self.config.statuses.syntax_error;
        };
        let options = ::brush_parser::ParserOptions::default();
        let Ok(program) = ::brush_parser::parse_tokens(&tokens, &options) else {
            let _ = self.write_stderr(
                &format!("{SHELL_NAME}: {SYNTAX_ERROR}\n"),
                &Redirections::default(),
            );
            return self.config.statuses.syntax_error;
        };
        let mut status = self.config.statuses.success;
        for complete_command in &program.complete_commands {
            for item in &complete_command.0 {
                status = self.run_and_or_list(&item.0);
                if self.exit_status.is_some() {
                    return status;
                }
            }
        }
        status
    }

    /// Perform an and-or list: its first pipeline, then each later pipeline only when the
    /// operator before it says so — `&&` runs the next on a zero status, `||` on a non-zero
    /// one — and answer the status of the last pipeline that ran.
    ///
    /// The status of the WHOLE list is what [`ShellOption::ErrExit`] reads: a pipeline the
    /// operator after it tests is one "part of an AND-OR list other than the last", which that
    /// option passes over, so the check belongs here rather than at each pipeline.
    fn run_and_or_list(&mut self, list: &::brush_parser::ast::AndOrList) -> i32 {
        let mut status = self.run_pipeline(&list.first);
        // Whether the status is the one the LAST pipeline of the list answered. A pipeline the
        // operator after it short-circuited is a status the list itself tested — "part of an
        // AND-OR list other than the last" — which [`ShellOption::ErrExit`] passes over.
        let mut from_last = list.additional.is_empty();
        let count = list.additional.len();
        for (index, next) in list.additional.iter().enumerate() {
            if self.exit_status.is_some() {
                break;
            }
            let (pipeline, runs) = match next {
                ::brush_parser::ast::AndOr::And(pipeline) => {
                    (pipeline, status == self.config.statuses.success)
                }
                ::brush_parser::ast::AndOr::Or(pipeline) => {
                    (pipeline, status != self.config.statuses.success)
                }
            };
            if runs {
                status = self.run_pipeline(pipeline);
            }
            from_last = runs && index.saturating_add(1) == count;
        }
        if from_last {
            self.exit_on_failure(status);
        }
        status
    }

    /// End the program on `status` when [`ShellOption::ErrExit`] is on and this list's status
    /// is not one the program itself is reading: "when any command fails … the shell
    /// immediately shall exit", other than inside the condition of an `if`, a `while` or an
    /// `until` ([`Self::tested_status`]) and other than a pipeline written with `!`
    /// ([`Self::negated_pipeline`]).
    ///
    /// A program that has already ended keeps the status it ended with.
    fn exit_on_failure(&mut self, status: i32) {
        if !self.options.errexit
            || self.tested_status > 0
            || self.negated_pipeline
            || self.exit_status.is_some()
            || status == self.config.statuses.success
        {
            return;
        }
        self.exit_status = Some(status);
    }

    /// Perform `list` as a status this program is READING rather than acting on — the
    /// condition of an `if`, a `while` or an `until` — so a command that fails inside it does
    /// not end the program under [`ShellOption::ErrExit`].
    fn run_tested_list(&mut self, list: &::brush_parser::ast::CompoundList) -> i32 {
        self.tested_status = self.tested_status.saturating_add(1);
        let status = self.run_compound_list(list);
        self.tested_status = self.tested_status.saturating_sub(1);
        status
    }

    /// Perform a pipeline and answer its status: "the exit status of a pipeline shall be the
    /// exit status of the last command", negated when the pipeline is written with `!`.
    ///
    /// Every command of the pipeline is performed, in order, because each answers its own
    /// status, and each is CONNECTED to the one after it: what a stage writes to standard
    /// output is the standard input of the next stage ([`Self::standard_input`]) rather than
    /// what the session keeps, so only the LAST stage's output is the pipeline's. A stage
    /// whose own standard output is redirected writes to that file and passes nothing on, the
    /// way the shell's redirection takes precedence over the pipe.
    ///
    /// A stage that wrote more than [`Bounds::substitution_bytes`] ends the pipeline: the bytes
    /// the pipe could not carry are bytes the stage after it would have read, so the pipeline
    /// answers the failure of the write that did not happen rather than running the rest of it
    /// over an empty stream — a stage past the bound must not be able to make a later stage
    /// answer for input nothing produced.
    ///
    /// Under [`ShellOption::PipeFail`] the status is "the value of the last (rightmost)
    /// command to exit with a non-zero status, or zero if all commands exit successfully"
    /// instead — read before a `!` negates it, the way the shell reads it.
    fn run_pipeline(&mut self, pipeline: &::brush_parser::ast::Pipeline) -> i32 {
        let status = self.performed_pipeline(pipeline);
        // "?: Expands to the decimal exit status of the most recent pipeline" — which is this
        // one, from here until the next pipeline runs.
        self.last_status = status;
        status
    }

    /// [`Self::run_pipeline`] itself, around which that status is recorded.
    fn performed_pipeline(&mut self, pipeline: &::brush_parser::ast::Pipeline) -> i32 {
        let mut status = self.config.statuses.success;
        // The rightmost stage that failed, which is the pipeline's status under
        // [`ShellOption::PipeFail`].
        let mut failed: Option<i32> = None;
        let last = pipeline.seq.len().saturating_sub(1);
        // What the stage before the one being performed wrote.
        let mut upstream: Option<String> = None;
        for (index, command) in pipeline.seq.iter().enumerate() {
            // Every stage but the last writes to the stage after it, which is what collects
            // its output here instead of the session.
            let connected = index < last;
            if connected {
                self.captures.push(Capture {
                    limit: self.config.bounds.substitution_bytes,
                    ..Capture::default()
                });
            }
            // The input belongs to this one command: whatever the command around this
            // pipeline was reading is put back after it. The FIRST stage is the one exception,
            // because its standard input IS the session's own — what the caller handed the
            // program ([`Self::with_standard_input`]), or what the command around this
            // pipeline was reading — so that stream is left exactly where it is: a stage that
            // reads it takes it, and one that reads none leaves it for whatever reads next.
            if index == 0 {
                status = self.run_command(command);
            } else {
                let held_input = ::std::mem::replace(&mut self.piped_input, upstream.take());
                status = self.run_command(command);
                self.piped_input = held_input;
            }
            if status != self.config.statuses.success {
                failed = Some(status);
            }
            if connected {
                let captured = self.captures.pop().unwrap_or_default();
                if captured.overflowed {
                    // Not a pipeline that ran, so not one a `!` negates either.
                    self.negated_pipeline = false;
                    return self.config.statuses.failure;
                }
                upstream = Some(captured.text);
            }
            if self.exit_status.is_some() {
                break;
            }
        }
        if self.options.pipefail {
            status = failed.unwrap_or(self.config.statuses.success);
        }
        if pipeline.bang {
            status = if status == self.config.statuses.success {
                self.config.statuses.failure
            } else {
                self.config.statuses.success
            };
        }
        // Which the and-or list around it reads, because the status of a pipeline the program
        // itself negated is not one [`ShellOption::ErrExit`] ends the program for.
        self.negated_pipeline = pipeline.bang;
        status
    }

    /// Perform one command of a pipeline.
    ///
    /// A SIMPLE command is the form every session performs. The grammar's COMPOUND
    /// commands — the control flow a program is written with — are performed over this
    /// same catalog by a session that works over a tree ([`Self::run_compound`]), because
    /// they need no primitive beyond the commands inside them, and so is the output
    /// REDIRECTION of a whole compound command ([`Self::run_redirected_compound`]), which
    /// is how a script writes one file from several commands. A FUNCTION DEFINITION is
    /// performed by such a session too ([`Self::define_function`]): its body is a compound
    /// command of that same catalog, and defining one runs nothing of it. Every other form a
    /// shell grammar admits — an extended test, a compound command redirecting another
    /// descriptor — is one this session does not perform, and a command that did not run
    /// answers as one that could not be run rather than as one that succeeded.
    ///
    /// EVERY command spends one of [`Bounds::commands`] here, whatever form it takes and
    /// whether or not this session performs it: that budget is latched, so it is what ends
    /// a loop with no end of its own, and a form that answered without running would
    /// otherwise let a loop iterate for nothing.
    fn run_command(&mut self, command: &::brush_parser::ast::Command) -> i32 {
        if self.commands_left == 0 {
            return self.not_performed(COMMAND_BUDGET_SPENT, &Redirections::default());
        }
        self.commands_left = self.commands_left.saturating_sub(1);
        match command {
            ::brush_parser::ast::Command::Simple(simple) => self.run_simple_command(simple),
            ::brush_parser::ast::Command::Compound(compound, redirections)
                if self.works_over_a_tree() =>
            {
                match redirections {
                    None => self.run_compound(compound),
                    Some(list) => self.run_redirected_compound(compound, &list.0),
                }
            }
            ::brush_parser::ast::Command::Function(definition) if self.works_over_a_tree() => {
                self.define_function(definition)
            }
            _ => self.not_performed(COMMAND_FORM_NOT_PERFORMED, &Redirections::default()),
        }
    }

    /// DEFINE the function `definition` names, which is the whole of what performing a function
    /// definition does: "the function shall be defined within the current shell execution
    /// environment" and "the function definition command shall … execute no commands", so the
    /// body is kept for the invocations that come after it and the definition itself answers
    /// success.
    ///
    /// A definition REPLACES the one the program made before it under the same name, the way a
    /// shell's does. A body carrying a REDIRECTION of its own is a form this session performs
    /// nothing of, so it defines nothing either: nothing is kept that an invocation would then
    /// perform differently from what the program wrote.
    ///
    /// How many functions a program may define is bounded like everything else a session holds
    /// ([`Bounds::session_variables`]): a definition past that is one this session does not
    /// perform, and what the bodies themselves come to is the program's own text, which is
    /// bounded before any of it is read ([`Bounds::command_bytes`]).
    fn define_function(&mut self, definition: &::brush_parser::ast::FunctionDefinition) -> i32 {
        if definition.body.1.is_some() {
            return self.not_performed(COMMAND_FORM_NOT_PERFORMED, &Redirections::default());
        }
        if !self.functions.contains_key(&definition.fname.value)
            && self.functions.len() >= self.config.bounds.session_variables
        {
            return self.not_performed(COMMAND_FORM_NOT_PERFORMED, &Redirections::default());
        }
        self.functions.insert(
            definition.fname.value.clone(),
            ::std::sync::Arc::new(definition.body.clone()),
        );
        self.config.statuses.success
    }

    /// Perform the FUNCTION `name` names, with `arguments` as the positional parameters its
    /// body reads.
    ///
    /// "The function shall be executed in the current shell execution environment": the
    /// variables it sets, the directory it changes to and the files it writes are the program's
    /// own, which is what a function that collects a value into a variable is written for. What
    /// it does NOT share is the positional parameters — "the operands to the function shall be
    /// the positional parameters for the duration of the function's execution" — so `$1` and
    /// the ones after it are the words this invocation carried, `$0` stays the name the program
    /// itself was invoked under, and the program's own operands are back in place once the
    /// function has answered, whatever it answered.
    ///
    /// A `return` ends the body with the status it names ([`RETURN_COMMAND`]), which is what the
    /// invocation then answers; an `exit` inside the body ends the whole program, as it does
    /// anywhere else. A function that answers neither answers "the exit status of the last
    /// command executed in the body".
    ///
    /// How deeply functions may call one another is bounded ([`Bounds::nesting`], the bound the
    /// control flow inside them is read under): a function that calls itself without end spends
    /// that depth and then the command budget, so it ends rather than spending the stack of the
    /// thread performing it.
    ///
    /// The invocation's own STANDARD OUTPUT is redirected the way any command's is: what the
    /// whole invocation wrote is collected and written to the file when it has finished
    /// ([`Self::run_simple_command`] opens that redirection before the command is resolved at
    /// all), so `collect > PATH` leaves the body's output in that file. An invocation redirecting
    /// any OTHER descriptor — its diagnostics, its standard input, a duplication between the two
    /// — is a form this session performs nothing of: the commands inside the body each write and
    /// read through their own redirections, so nothing of such an invocation is performed and it
    /// SAYS so, rather than answering success for a file nothing wrote or a body that read
    /// nothing.
    fn run_function(
        &mut self,
        body: &::brush_parser::ast::FunctionBody,
        arguments: &[String],
        redirections: &Redirections,
    ) -> i32 {
        if !redirects_nothing(redirections) {
            return self.not_performed(REDIRECTION_NOT_PERFORMED, redirections);
        }
        if self.function_depth >= self.config.bounds.nesting {
            return self.not_performed(PAST_PARSE_BOUNDS, redirections);
        }
        let mut positional = vec![self.positional.first().cloned().unwrap_or_default()];
        positional.extend(arguments.iter().cloned());
        let held = ::std::mem::replace(&mut self.positional, positional);
        let held_exit = self.exit_status;
        self.function_depth = self.function_depth.saturating_add(1);
        let status = self.run_compound(&body.0);
        self.function_depth = self.function_depth.saturating_sub(1);
        self.positional = held;
        // A `return` ends the FUNCTION and not the program around it, so what ended the body is
        // put back where it was and the status that `return` named is this invocation's.
        if ::std::mem::take(&mut self.returned) {
            self.exit_status = held_exit;
        }
        status
    }

    /// Perform a compound command whose STANDARD OUTPUT is redirected: `{ …; } > PATH`,
    /// and the `>> PATH` form that adds to what the file holds — with the DUPLICATION of
    /// standard error onto it (`2>&1`) beside them, which is how a script writes a transcript
    /// of several commands into one file.
    ///
    /// "The redirection applies to the compound command as a whole", so what every command
    /// inside it wrote is ONE write of that file — which is how a script that builds a file
    /// out of several lines writes it, rather than appending to it once per line. The write
    /// happens when the compound command has finished, the way a redirected simple command's
    /// does ([`Self::run_simple_command`]), and a write the tree will not take leaves the
    /// tree as it was and answers as a command that could not be run.
    ///
    /// With `2>&1` the DIAGNOSTICS of the commands inside it reach that same file, in the order
    /// they were written beside the output: the duplication applies to the whole compound
    /// command, so a command inside it that wrote nothing but a diagnostic is still part of the
    /// transcript — unless that command redirected its own standard error, which is its own
    /// redirection and takes precedence. A compound command redirecting ANOTHER descriptor is a
    /// form this session does not perform; NOTHING of such a command is performed, so none of
    /// its redirections takes effect either and the diagnostic goes where this session's
    /// diagnostics go rather than into a file a redirection this command never performed named.
    fn run_redirected_compound(
        &mut self,
        compound: &::brush_parser::ast::CompoundCommand,
        redirects: &[::brush_parser::ast::IoRedirect],
    ) -> i32 {
        let mut redirections = Redirections::default();
        for redirect in redirects {
            if !self.apply_redirect(redirect, &mut redirections) {
                return self.not_performed(REDIRECTION_NOT_PERFORMED, &Redirections::default());
            }
        }
        let Some((path, append)) = redirections.out.take() else {
            return self.not_performed(REDIRECTION_NOT_PERFORMED, &Redirections::default());
        };
        // `2>&1`: the diagnostics of the commands inside go to the same file as their output.
        let errors_too = ::std::mem::take(&mut redirections.error_to_out);
        if redirections != Redirections::default() {
            // Another descriptor was redirected beside standard output, which is not a
            // form performed here.
            return self.not_performed(REDIRECTION_NOT_PERFORMED, &Redirections::default());
        }
        // The refused-write flag is this command's own, exactly as it is for a redirected
        // simple command: one held for a command still running is restored after it.
        let outer_refused = ::std::mem::replace(&mut self.redirect_failed, false);
        self.captures.push(Capture {
            limit: self.config.bounds.file_bytes,
            ..Capture::default()
        });
        // The duplication is remembered against THIS capture, so a command substitution opened
        // inside the compound command captures its own command's output alone and the
        // diagnostics written while it is open are not swept into it.
        let held_errors = ::std::mem::replace(
            &mut self.errors_into_capture,
            errors_too.then_some(self.captures.len()),
        );
        let status = self.run_compound(compound);
        self.errors_into_capture = held_errors;
        let captured = self.captures.pop().unwrap_or_default();
        if captured.overflowed || !self.write_path(&path, &captured.text, append) {
            self.redirect_failed = true;
            self.cannot_create(&path);
        }
        if ::std::mem::replace(&mut self.redirect_failed, outer_refused) {
            return self.config.statuses.could_not_run;
        }
        status
    }

    /// Whether this session works over a TREE — a machine's ([`Self::in_volume`]) or its
    /// own working one ([`Self::with_file_utilities`]) — which is what makes its caller's
    /// program a script of an environment with storage rather than one command line.
    fn works_over_a_tree(&self) -> bool {
        self.volume.is_some() || self.working_tree
    }

    /// Perform a COMPOUND command: the control flow the grammar reads, over the commands
    /// inside it.
    ///
    /// `if`/`elif`/`else` runs the branch whose condition answered success, `while` and
    /// `until` repeat their body while their condition answers success (or failure), a brace
    /// group runs its list in this session, a `case` clause runs the list of the first pattern
    /// its word matches ([`Self::run_case_clause`]) and a SUBSHELL runs its list in an
    /// environment of its own ([`Self::run_subshell`]). Every command inside — this compound
    /// command itself included ([`Self::run_command`]) — spends the session's own command
    /// budget, which is what bounds a loop: each iteration performs at least its condition,
    /// so once the budget is gone the loop answers as a command that could not run rather
    /// than iterating again.
    ///
    /// Every other compound form is one this session does not perform — a form needing a
    /// process of its own — and such a command SAYS so ([`Self::not_performed`]) beside the
    /// status a shell gives a command it could not run.
    ///
    /// How deeply they may NEST is bounded here, by the same bound a parse of the program is
    /// given ([`Bounds::nesting`]): performing one costs this module a chain of calls per
    /// level — the compound command, its list, its and-or lists, its pipelines and the
    /// commands inside them — so a program nesting one inside another without end would spend
    /// the stack of the thread performing it rather than a budget. A compound command past
    /// that depth is one this session does not perform, which is the same closed failure
    /// every other form it cannot perform answers with.
    ///
    /// It is the BELT under the parse bound rather than the first thing a program meets: that
    /// bound counts every grouping character and reserved word of the program
    /// ([`within_parse_bounds`]), and a compound command carries several of each per level, so
    /// a program that would nest this deep is refused before it is read at all. What this
    /// bound answers for is a session whose caller states the parse bound for a whole SCRIPT's
    /// worth of groups, where the count a flat script spends says nothing about the depth any
    /// one line of it reaches.
    fn run_compound(&mut self, compound: &::brush_parser::ast::CompoundCommand) -> i32 {
        use ::brush_parser::ast::CompoundCommand as Compound;
        if self.compound_depth >= self.config.bounds.nesting {
            return self.not_performed(PAST_PARSE_BOUNDS, &Redirections::default());
        }
        self.compound_depth = self.compound_depth.saturating_add(1);
        let status = match compound {
            Compound::BraceGroup(group) => self.run_compound_list(&group.list),
            Compound::IfClause(clause) => self.run_if_clause(clause),
            Compound::WhileClause(clause) => self.run_while_clause(clause, true),
            Compound::UntilClause(clause) => self.run_while_clause(clause, false),
            Compound::ForClause(clause) => self.run_for_clause(clause),
            Compound::CaseClause(clause) => self.run_case_clause(clause),
            Compound::Subshell(subshell) => self.run_subshell(&subshell.list),
            // A form this session performs nothing of, which the program is TOLD about: a
            // command that did not run says why.
            _ => self.not_performed(
                &format!("{COMPOUND_FORM}: {COMMAND_FORM_NOT_PERFORMED}"),
                &Redirections::default(),
            ),
        };
        self.compound_depth = self.compound_depth.saturating_sub(1);
        status
    }

    /// Perform a SUBSHELL — `( LIST )` — which is the list performed in an environment of its
    /// own.
    ///
    /// "The compound-list shall be executed in a subshell environment … Variable assignments
    /// and built-in commands that affect the environment shall not remain in effect after the
    /// list finishes": the commands are the session's own, so what a subshell gives them is
    /// an environment the LIST cannot leave behind — the variables it set or removed are put
    /// back off the undo log it records ([`Self::record_for_rollback`], which costs what it
    /// changed rather than a copy of the store), and so are the directory it changed to and
    /// the options it turned on. What it WROTE does remain: a subshell shares the two streams
    /// and the filesystem of the shell that started it, which is what makes
    /// `( cd /tmp && … ) > file` the idiom it is.
    ///
    /// An `exit` inside it ends the SUBSHELL and not the program around it — "exit … shall
    /// exit the subshell" — so the status the program goes on with is the one that `exit`
    /// named, exactly as it is for a command substitution ([`Self::expand_substitution`]).
    fn run_subshell(&mut self, list: &::brush_parser::ast::CompoundList) -> i32 {
        self.substitution_undo.push(BTreeMap::new());
        let held_bytes = self.held_bytes;
        let held_directory = self.working_directory.clone();
        let held_options = self.options;
        let held_exit = self.exit_status.take();
        let status = self.run_compound_list(list);
        // An `exit` of the subshell is the subshell's own end, and the status it named is what
        // the program around it reads.
        let exited = self.exit_status.take();
        self.exit_status = held_exit;
        // The environment the list ran in is gone with it; what it wrote is not.
        for (name, held) in self.substitution_undo.pop().unwrap_or_default() {
            match held {
                Some(value) => self.variables.insert(name, value),
                None => self.variables.remove(&name),
            };
        }
        self.held_bytes = held_bytes;
        self.working_directory = held_directory;
        self.options = held_options;
        exited.unwrap_or(status)
    }

    /// Perform a `case WORD in PATTERN) LIST;; … esac`: the list of the FIRST item one of
    /// whose patterns the word matches, and success for a `case` no pattern of which matched —
    /// "the exit status of case shall be zero if no patterns are matched".
    ///
    /// The word and every pattern are EXPANDED first, as the shell expands them, and the
    /// comparison is the shell's own pattern match ([`case_pattern_matches`]). A pattern that
    /// comparison does not read is a `case` this session performs nothing of: it answers as a
    /// command that could not be run and SAYS so, rather than taking another branch for a
    /// pattern nothing decided. Each item spends a step of the command budget before its
    /// patterns are compared, the way a loop iteration does, so what a program with many items
    /// can ask for is bounded.
    fn run_case_clause(&mut self, clause: &::brush_parser::ast::CaseClauseCommand) -> i32 {
        let Some(value) = self.expand_word(&clause.value.value) else {
            return self.not_performed(
                &bad_substitution(&clause.value.value),
                &Redirections::default(),
            );
        };
        for item in &clause.cases {
            if self.commands_left == 0 {
                return self.not_performed(COMMAND_BUDGET_SPENT, &Redirections::default());
            }
            self.commands_left = self.commands_left.saturating_sub(1);
            for pattern in &item.patterns {
                let Some(expanded) = self.expand_word(&pattern.value) else {
                    return self
                        .not_performed(&bad_substitution(&pattern.value), &Redirections::default());
                };
                let Some(matched) = case_pattern_matches(&expanded, &value) else {
                    return self.not_performed(
                        &format!("{expanded}: {PATTERN_NOT_PERFORMED}"),
                        &Redirections::default(),
                    );
                };
                if !matched {
                    continue;
                }
                return match &item.cmd {
                    // An item with no list of its own runs nothing, which is the status
                    // POSIX gives it.
                    None => self.config.statuses.success,
                    Some(list) => self.run_compound_list(list),
                };
            }
        }
        self.config.statuses.success
    }

    /// Perform a list of and-or lists — the body of a compound command — and answer the
    /// status of the last one that ran.
    ///
    /// A `break` or `continue` the body performed ends the list where it stands: what runs next
    /// is for the enclosing LOOP to decide ([`Self::run_loop_control`]), so the lists between
    /// that command and the loop — the branches of an `if`, a brace group — stop too, exactly
    /// as the program's own `exit` stops them.
    fn run_compound_list(&mut self, list: &::brush_parser::ast::CompoundList) -> i32 {
        let mut status = self.config.statuses.success;
        for item in &list.0 {
            status = self.run_and_or_list(&item.0);
            if self.exit_status.is_some() || self.loop_control.is_some() {
                return status;
            }
        }
        status
    }

    /// `if LIST; then LIST; elif LIST; then LIST; else LIST; fi`: the branch whose
    /// condition answered success, and success for an `if` no branch of which ran, which is
    /// the status POSIX gives it ("exit status of zero if no condition is true").
    fn run_if_clause(&mut self, clause: &::brush_parser::ast::IfClauseCommand) -> i32 {
        let condition = self.run_tested_list(&clause.condition);
        if self.exit_status.is_some() {
            return condition;
        }
        if condition == self.config.statuses.success {
            return self.run_compound_list(&clause.then);
        }
        for otherwise in clause.elses.iter().flatten() {
            match otherwise.condition.as_ref() {
                // An `elif`, which is its own condition and its own branch.
                Some(condition) => {
                    let answered = self.run_tested_list(condition);
                    if self.exit_status.is_some() {
                        return answered;
                    }
                    if answered == self.config.statuses.success {
                        return self.run_compound_list(&otherwise.body);
                    }
                }
                // The `else` branch, which runs when no condition before it did.
                None => return self.run_compound_list(&otherwise.body),
            }
        }
        self.config.statuses.success
    }

    /// `while LIST; do LIST; done`, and `until`, which is the same with the condition read
    /// the other way round. The status is the last body that ran, and success for a loop
    /// whose body never did.
    fn run_while_clause(
        &mut self,
        clause: &::brush_parser::ast::WhileOrUntilClauseCommand,
        while_success: bool,
    ) -> i32 {
        let mut status = self.config.statuses.success;
        self.loop_depth = self.loop_depth.saturating_add(1);
        loop {
            // The budget is what ends a loop that has no end of its own, and a loop cut
            // off by it did not run to its own end: it answers as a command that could
            // not run rather than as the body that last succeeded.
            if self.commands_left == 0 {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return self.config.statuses.could_not_run;
            }
            let condition = self.run_tested_list(&clause.0);
            if self.exit_status.is_some() {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return condition;
            }
            if (condition == self.config.statuses.success) != while_success {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return status;
            }
            status = self.run_compound_list(&clause.1.list);
            if self.exit_status.is_some() {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return status;
            }
            match self.taken_loop_control() {
                Some(true) => continue,
                Some(false) => break,
                None => {}
            }
        }
        self.loop_depth = self.loop_depth.saturating_sub(1);
        status
    }

    /// What the `break` or `continue` the body just performed means FOR THIS LOOP:
    /// `Some(true)` to go on with its next iteration, `Some(false)` to end it, and `None` when
    /// the body performed neither — or when the one it performed is leaving an OUTER loop too,
    /// which is left in flight for that loop to take and makes this one end where it stands.
    fn taken_loop_control(&mut self) -> Option<bool> {
        let control = self.loop_control?;
        if control.levels > 1 {
            // "the n-th enclosing loop": this loop is one of the ones being left, and the
            // rest of them is the enclosing loop's to honour.
            self.loop_control = Some(LoopControl {
                levels: control.levels - 1,
                ..control
            });
            return Some(false);
        }
        self.loop_control = None;
        Some(control.goes_on)
    }

    /// Perform `break` or `continue`: leave the enclosing loops the argument names — one by
    /// default — so what runs next is that loop's next iteration or the command after it.
    ///
    /// "If n is greater than the number of enclosing loops, the outermost enclosing loop shall
    /// be used", and one performed where there is no loop at all changes nothing and answers
    /// success. A count that is not a positive integer is the command's own usage failure.
    fn run_loop_control(&mut self, name: &str, arguments: &[String]) -> i32 {
        let levels = match arguments.first() {
            Some(written) => match written.parse::<usize>() {
                Ok(levels) if levels >= 1 => levels,
                _ => return self.config.statuses.failure,
            },
            None => 1,
        };
        if self.loop_depth == 0 {
            return self.config.statuses.success;
        }
        self.loop_control = Some(LoopControl {
            goes_on: name == CONTINUE_COMMAND,
            levels: levels.min(self.loop_depth),
        });
        self.config.statuses.success
    }

    /// Perform `return`: leave the enclosing FUNCTION with the status the argument names — the
    /// status of the last command of the body by default — so what runs next is the command
    /// after the invocation.
    ///
    /// "Return from a function" is what it is for, so one performed where NO function is
    /// running returns from nothing: the shell SAYS so, in its own words for that usage failure
    /// ([`RETURN_OUTSIDE_A_FUNCTION`]), and the program goes on. The body is ended the way `exit`
    /// ends a program — every enclosing list of it stops where it stands — and the function's own
    /// invocation is what puts that back ([`Self::run_function`]), which is what makes this
    /// `return` and not `exit`.
    ///
    /// A status that is not a number a shell can read is its own usage failure, and the
    /// function still ends, exactly as `exit` answers one.
    fn run_return(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        if self.function_depth == 0 {
            let _ = self.write_stderr(
                &format!("{SHELL_NAME}: {RETURN_COMMAND}: {RETURN_OUTSIDE_A_FUNCTION}\n"),
                redirections,
            );
            return self.config.statuses.failure;
        }
        let status = match arguments.first() {
            Some(argument) => match argument.parse::<i64>() {
                Ok(status) => i32::try_from(status.rem_euclid(256))
                    .unwrap_or(self.config.statuses.failure),
                Err(_) => self.config.statuses.failure,
            },
            None => self.last_status,
        };
        self.returned = true;
        self.exit_status = Some(status);
        status
    }

    /// `for NAME in WORD…; do LIST; done`: the body once per FIELD its words come to, with the
    /// loop's variable holding that field. A `for` with no word list at all iterates over
    /// nothing here — there are no positional parameters for it to take.
    ///
    /// The fields are not the words as written: an unquoted expansion is SPLIT
    /// ([`Self::expanded_fields`]), so `for i in $(seq 1 100)` iterates once per number that
    /// command wrote, and a word whose expansion came to nothing contributes no iteration at
    /// all.
    fn run_for_clause(&mut self, clause: &::brush_parser::ast::ForClauseCommand) -> i32 {
        let mut status = self.config.statuses.success;
        let Some(values) = clause.values.as_ref() else {
            return status;
        };
        self.loop_depth = self.loop_depth.saturating_add(1);
        let mut fields: Vec<String> = Vec::new();
        for word in values {
            let Some(expanded) = self.expanded_fields(&word.value) else {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return self.config.statuses.could_not_run;
            };
            fields.extend(expanded);
        }
        for value in fields {
            if !self.set_variable(clause.variable_name.clone(), value) {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return self.config.statuses.could_not_run;
            }
            if self.commands_left == 0 {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return self.config.statuses.could_not_run;
            }
            status = self.run_compound_list(&clause.body.list);
            if self.exit_status.is_some() {
                self.loop_depth = self.loop_depth.saturating_sub(1);
                return status;
            }
            match self.taken_loop_control() {
                Some(true) => continue,
                Some(false) => break,
                None => {}
            }
        }
        self.loop_depth = self.loop_depth.saturating_sub(1);
        status
    }

    /// The FIELDS one word of a command line comes to: what it expands to, SPLIT the way a
    /// shell splits the result of an expansion it performed on an unquoted word — "the shell
    /// shall treat as a field … the results of expansions" (POSIX, Field Splitting).
    ///
    /// A word carrying no expansion at all is one field: the grammar has already split the line
    /// into words, so the blanks inside such a word are quoted ones. A word whose expansion is
    /// QUOTED is one field too — "the result shall be one field" — which is what `"$held"` is
    /// written for. The separators are the ones the session publishes
    /// ([`FIELD_SEPARATOR_VARIABLE`]), and the blanks a shell starts with where it publishes
    /// none: a run of them is one separator and leading or trailing ones leave no field, which
    /// is how a shell splits on blanks — so an expansion that came to nothing, or to blanks
    /// alone, contributes no field.
    ///
    /// The one expansion that comes to SEVERAL fields of its own is the program's own operands
    /// ([`ExpandedWord`]): `"$@"` is one field per operand whatever each carries, which is how
    /// a command line hands a program exactly the operands its caller was given.
    fn expanded_fields(&mut self, text: &str) -> Option<Vec<String>> {
        let expanded = self.expanded_word(text)?;
        if !splits_into_fields(text) {
            return Some(expanded.fields());
        }
        let separators = self
            .variable(FIELD_SEPARATOR_VARIABLE)
            .map_or_else(|| DEFAULT_FIELD_SEPARATORS.to_string(), str::to_string);
        // "If the value of IFS is null, no field splitting shall be performed."
        if separators.is_empty() {
            return Some(expanded.fields());
        }
        Some(
            expanded
                .fields()
                .iter()
                .flat_map(|field| {
                    field
                        .split(|character| separators.contains(character))
                        .filter(|part| !part.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<String>>()
                })
                .collect(),
        )
    }

    /// Perform a simple command: its variable assignments and its redirections, then the
    /// command its first word names with the words after it as its arguments, with what it
    /// writes going to the file a redirection names.
    ///
    /// A command with no word at all is the assignment form — "the variable assignments
    /// shall affect the current execution environment" — which is how a program sets a
    /// variable a caller later reads. An assignment written BEFORE a command word affects
    /// that command's environment alone, and persists in the session only for the special
    /// built-in utilities POSIX keeps it for ([`PERSISTING_COMMANDS`]); since every word is
    /// expanded before the assignments are applied, a command that does not keep them sees
    /// the value either way.
    ///
    /// An output redirection writes what the command wrote into the tree this session reads
    /// and writes ([`Self::apply_redirect`]); the other descriptors a machine's program
    /// redirects are performed only by a session that was given a machine's tree. Any other
    /// prefix or suffix item is a redirection form or a substitution this session does not
    /// perform, and the command is then not run.
    ///
    /// The file a redirection names is written whatever the command answered, the way a
    /// shell opens it before it resolves the command at all: a command this session has no
    /// utility for leaves the file it redirected to behind, empty — and so does one that wrote
    /// nothing to the stream the redirection took.
    fn run_simple_command(&mut self, simple: &::brush_parser::ast::SimpleCommand) -> i32 {
        // The command budget was spent for this command by [`Self::run_command`], which
        // spends it for every form.
        // The status of a command with no command name is the status of the last command
        // substitution ITS OWN words performed, so what an earlier command's words
        // substituted is not read here.
        self.last_substitution_status = None;
        let mut assignments: Vec<(String, String)> = Vec::new();
        let mut words: Vec<String> = Vec::new();
        let mut redirections = Redirections::default();
        let prefix = simple.prefix.as_ref().map(|prefix| &prefix.0);
        let suffix = simple.suffix.as_ref().map(|suffix| &suffix.0);
        // The PREFIX: the words before the command name, where an assignment is an assignment
        // — "the variable assignments shall affect the current execution environment".
        for item in prefix.into_iter().flatten() {
            match item {
                ::brush_parser::ast::CommandPrefixOrSuffixItem::Word(word) => {
                    let Some(expanded) = self.expanded_fields(&word.value) else {
                        return self.not_performed(&bad_substitution(&word.value), &redirections);
                    };
                    words.extend(expanded);
                }
                ::brush_parser::ast::CommandPrefixOrSuffixItem::AssignmentWord(assignment, _) => {
                    let Some(pair) = self.assignment_of(assignment) else {
                        return self.not_performed(ASSIGNMENT_NOT_PERFORMED, &redirections);
                    };
                    assignments.push(pair);
                }
                ::brush_parser::ast::CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                    if !self.apply_redirect(redirect, &mut redirections) {
                        return self.not_performed(REDIRECTION_NOT_PERFORMED, &redirections);
                    }
                }
                _ => return self.not_performed(COMMAND_FORM_NOT_PERFORMED, &redirections),
            }
        }
        // The SUFFIX: the words AFTER the command name, where a word of the `NAME=VALUE` form
        // is an ARGUMENT and nothing else — "assignment to a variable shall occur only in the
        // command prefix". The grammar still reports such a word as an assignment word,
        // because that is the form the utilities that take one read their operands in
        // (`export NAME=VALUE`), so what it reaches the command as is the word itself: an
        // option value carrying an `=` (`-o key=value`) is one of the command's own words, not
        // a variable this session sets.
        //
        // An assignment word is ONE word whatever its value expands to: an assignment's value
        // is not field split — "the assignment shall be subject to tilde expansion, parameter
        // expansion, command substitution, arithmetic expansion, and quote removal" and to
        // nothing else — so `export NAME=$(…)` exports the whole of what that command wrote,
        // the way the utilities that take an assignment read one.
        for item in suffix.into_iter().flatten() {
            match item {
                ::brush_parser::ast::CommandPrefixOrSuffixItem::Word(word) => {
                    let Some(expanded) = self.expanded_fields(&word.value) else {
                        return self.not_performed(&bad_substitution(&word.value), &redirections);
                    };
                    words.extend(expanded);
                }
                // An ASSIGNMENT-form word is not split: "the fields … that are the result of
                // expansions in an assignment are not field split", which is what makes
                // `export NAME="$(…)"` and `export NAME=$(…)` the one value they both are.
                ::brush_parser::ast::CommandPrefixOrSuffixItem::AssignmentWord(_, word) => {
                    let Some(expanded) = self.expand_word(&word.value) else {
                        return self.not_performed(&bad_substitution(&word.value), &redirections);
                    };
                    words.push(expanded);
                }
                ::brush_parser::ast::CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                    if !self.apply_redirect(redirect, &mut redirections) {
                        return self.not_performed(REDIRECTION_NOT_PERFORMED, &redirections);
                    }
                }
                _ => return self.not_performed(COMMAND_FORM_NOT_PERFORMED, &redirections),
            }
        }
        let name = match simple.word_or_name.as_ref() {
            Some(word) => match self.expanded_fields(&word.value) {
                // A name word that splits into several fields is the command its FIRST field
                // names, with the fields after it as that command's own first words — which is
                // what a program held in a variable (`$held --now`) is run as.
                Some(mut fields) if !fields.is_empty() => {
                    let named = fields.remove(0);
                    for (at, field) in fields.into_iter().enumerate() {
                        words.insert(at, field);
                    }
                    Some(named)
                }
                // A name whose expansion came to no field at all leaves the command's own
                // first WORD as its name, the way a shell runs `$empty --now`: the words of a
                // command line are its fields, and the first of them is the command.
                Some(_) => {
                    if words.is_empty() {
                        None
                    } else {
                        Some(words.remove(0))
                    }
                }
                None => return self.not_performed(&bad_substitution(&word.value), &redirections),
            },
            None => None,
        };
        // A command invoked through a WRAPPER that only changes how it is run
        // ([`COMMAND_WRAPPERS`]) is that command: the wrapper's first remaining word is the
        // command name and the rest are its words. One naming no utility at all runs
        // nothing, which is the wrapper's own failure.
        let mut name = name;
        // The duration a [`DURATION_WRAPPER`] bounds the command by, and whether it was asked
        // to keep that command's own answer.
        let mut bounded: Option<::std::time::Duration> = None;
        let mut preserve_status = false;
        // Whether the command is one the init system was asked to run as a TRANSIENT UNIT
        // ([`TRANSIENT_UNIT_WRAPPER`]), and what that invocation asked of the unit: whether it
        // waits for it, and whether the unit's streams are connected to the caller.
        let mut transient = false;
        let mut waits = false;
        let mut connected = false;
        // Whether the session was REPLACED by this command ([`EXEC_COMMAND`]), which is what
        // ends it once the command has answered: nothing the program wrote after it runs.
        let mut replaced = false;
        loop {
            match name.as_deref() {
                Some(wrapper) if COMMAND_WRAPPERS.contains(&wrapper) => {}
                // The special built-in that REPLACES the session with the command it names
                // ([`EXEC_COMMAND`]): its own options are its words, and the command after
                // them is the command performed.
                Some(EXEC_COMMAND) => {
                    replaced = true;
                    while let Some(first) = words.first().cloned() {
                        if !first.starts_with('-') {
                            break;
                        }
                        words.remove(0);
                        // `--` ends the built-in's own options: the word after it is the
                        // command, whatever it starts with.
                        if first == "--" {
                            break;
                        }
                        if EXEC_VALUE_OPTIONS.contains(&first.as_str()) && !words.is_empty() {
                            words.remove(0);
                        }
                    }
                    // The form that names NO command changes the session's OWN streams, which
                    // this session performs nothing of — and with no redirection either there
                    // is nothing to perform at all.
                    if words.is_empty() {
                        return if redirects_nothing(&redirections) {
                            self.config.statuses.success
                        } else {
                            self.not_performed(COMMAND_FORM_NOT_PERFORMED, &redirections)
                        };
                    }
                }
                // The duration wrapper carries OPTIONS and then the DURATION it bounds the
                // command by ([`DURATION_WRAPPER`]), so those words are its own.
                Some(DURATION_WRAPPER) => {
                    while let Some(first) = words.first().cloned() {
                        if !first.starts_with('-') {
                            break;
                        }
                        words.remove(0);
                        if first == PRESERVE_STATUS_OPTION {
                            preserve_status = true;
                        }
                        // `--` ends the wrapper's own options: the word after it is the
                        // duration, whatever it starts with.
                        if first == "--" {
                            break;
                        }
                        if DURATION_WRAPPER_VALUE_OPTIONS.contains(&first.as_str())
                            && !words.is_empty()
                        {
                            words.remove(0);
                        }
                    }
                    if words.is_empty() {
                        return self.config.statuses.could_not_run;
                    }
                    let stated = words.remove(0);
                    // A duration this wrapper cannot read, or one no span can hold, is its own
                    // usage failure: nothing of the command it was to bound is performed.
                    let Some(limit) = stated_seconds(&stated)
                        .and_then(|seconds| ::std::time::Duration::try_from_secs_f64(seconds).ok())
                    else {
                        return self.config.statuses.could_not_run;
                    };
                    // "A duration of 0 disables the associated timeout", so such a wrapper
                    // bounds the command by nothing at all.
                    if !limit.is_zero() {
                        bounded = Some(bounded.map_or(limit, |held| held.min(limit)));
                    }
                }
                // The privilege wrapper carries OPTIONS of its own before the command it
                // names ([`PRIVILEGE_WRAPPER`]), so those words are dropped here rather than
                // taken for the command's name or its arguments.
                Some(PRIVILEGE_WRAPPER) => {
                    while let Some(first) = words.first().cloned() {
                        if !first.starts_with('-') {
                            break;
                        }
                        words.remove(0);
                        // `--` ends the wrapper's own options: the word after it is the
                        // command, whatever it starts with.
                        if first == "--" {
                            break;
                        }
                        if PRIVILEGE_WRAPPER_VALUE_OPTIONS.contains(&first.as_str())
                            && !words.is_empty()
                        {
                            let value = words.remove(0);
                            // An invocation asking for an identity this session does not have
                            // performs nothing ([`PRIVILEGE_WRAPPER_USER_OPTIONS`]).
                            if PRIVILEGE_WRAPPER_USER_OPTIONS.contains(&first.as_str())
                                && value != SUPERUSER
                            {
                                return self.config.statuses.could_not_run;
                            }
                        }
                    }
                }
                // The transient-unit wrapper carries OPTIONS of its own before the command it
                // names ([`TRANSIENT_UNIT_WRAPPER`]), and those options are also what the
                // invocation asks of the unit, so they are read here rather than taken for the
                // command's name or its arguments. A session that is not in a machine's tree
                // has no init system, so the name resolves like any other there.
                Some(TRANSIENT_UNIT_WRAPPER) if self.volume.is_some() => {
                    transient = true;
                    while let Some(first) = words.first().cloned() {
                        if !first.starts_with('-') {
                            break;
                        }
                        words.remove(0);
                        if TRANSIENT_UNIT_WAITING_OPTIONS.contains(&first.as_str()) {
                            waits = true;
                        }
                        if TRANSIENT_UNIT_CONNECTED_OPTIONS.contains(&first.as_str()) {
                            connected = true;
                        }
                        // `--` ends the wrapper's own options: the word after it is the
                        // command, whatever it starts with.
                        if first == "--" {
                            break;
                        }
                        if TRANSIENT_UNIT_VALUE_OPTIONS.contains(&first.as_str())
                            && !words.is_empty()
                        {
                            words.remove(0);
                        }
                    }
                }
                _ => break,
            }
            if words.is_empty() {
                return self.config.statuses.could_not_run;
            }
            name = Some(words.remove(0));
        }
        let persists = name
            .as_deref()
            .is_none_or(|name| PERSISTING_COMMANDS.contains(&name));
        if persists {
            for (name, value) in assignments {
                if !self.set_variable(name, value) {
                    return self.not_performed(ASSIGNMENT_NOT_PERFORMED, &redirections);
                }
            }
        }
        // What a redirected command writes is collected for the file and written when the
        // command has finished, the way a shell's own redirection is one write of what the
        // command produced: a write the tree will not take then leaves the tree as it was.
        //
        // The refused-write flag is this command's own: a command nested inside it (a
        // substitution, an `sh -c` program) answers for its own refused write, and the one
        // held for a command still running is restored after it rather than consumed by the
        // nested one.
        let outer_refused = ::std::mem::replace(&mut self.redirect_failed, false);
        // Whether anything has been SAID about this command, and whether a PROGRAM really ran
        // for it, kept the same way: what a command nested inside this one said, and what it
        // ran, is that command's own.
        let outer_said = ::std::mem::replace(&mut self.said_why, false);
        let outer_ran = ::std::mem::replace(&mut self.ran_a_program, false);
        // A redirection of standard ERROR is OPENED here, before the command is resolved at
        // all: `2> PATH` truncates the file it names and `2>> PATH` creates it, so the file is
        // there — empty — for a command that wrote no diagnostic, which is what a probe that
        // collects a command's diagnostics into a file and reads it back afterwards finds. From
        // here on every write to that stream ADDS to the file, so a command that reports two
        // diagnostics leaves both rather than only the last.
        if let Some((path, append)) = redirections.error.clone() {
            if !self.write_path(&path, "", append) {
                self.redirect_failed = true;
                self.cannot_create(&path);
            }
            redirections.error = Some((path, true));
        }
        let redirected = redirections.out.take();
        if redirected.is_some() {
            self.captures.push(Capture {
                limit: self.config.bounds.file_bytes,
                ..Capture::default()
            });
        }
        // What a transient unit nothing CONNECTED writes goes to the init system's journal
        // rather than to this session's streams ([`TRANSIENT_UNIT_WRAPPER`]), so what the
        // command inside it writes is collected and dropped — which is also what a redirection
        // of such an invocation finds: the file is opened and the unit's output never reaches
        // it. A DIAGNOSTIC this session writes for a command it performed nothing of is not a
        // line the program wrote, so it stays where this session's diagnostics go: a caller is
        // never left unable to tell a command this emulator does not have from one that ran.
        let journalled = transient && !connected;
        if journalled {
            self.captures.push(Capture {
                limit: self.config.bounds.file_bytes,
                ..Capture::default()
            });
        }
        // What the command took before it ran, so a wrapper that bounds it by a duration can
        // tell whether it ran out of that duration ([`DURATION_WRAPPER`]).
        let taken_before = self.slept;
        // The command as the program wrote it, for the one diagnostic that has to name it
        // below — read here, while its name is still in hand.
        let written = shown_command(name.as_deref(), &words);
        let status = match name {
            Some(name) => self.run_built_in(&name, &words, &redirections),
            // Nothing but assignments, or a redirection alone: they have been applied, which
            // is the whole command. "If there is no command name, but the command contained a
            // command substitution, the command shall complete with the exit status of the
            // last command substitution performed."
            None => self
                .last_substitution_status
                .take()
                .unwrap_or(self.config.statuses.success),
        };
        if journalled {
            let _ = self.captures.pop();
        }
        // A command the wrapper's duration ran out on is one the wrapper ENDED, so it answers
        // the status that says so rather than what the command itself came to.
        let status = match bounded {
            Some(limit) if !preserve_status && self.slept.saturating_sub(taken_before) > limit => {
                TIMED_OUT_STATUS
            }
            _ => status,
        };
        // A transient unit nothing asked to WAIT for is left running, so the invocation answers
        // whether the init system STARTED it rather than what the command inside it came to —
        // the status `systemd-run` answers for a job it handed over
        // ([`TRANSIENT_UNIT_WRAPPER`]).
        let status = if transient && !waits {
            self.config.statuses.success
        } else {
            status
        };
        if let Some((path, append)) = redirected {
            // The file a redirection names is written whatever the command answered, the way
            // a shell opens it before it resolves the command at all: a command this session
            // has no utility for leaves that file behind, empty.
            let captured = self.captures.pop().unwrap_or_default();
            if captured.overflowed || !self.write_path(&path, &captured.text, append) {
                self.redirect_failed = true;
                self.cannot_create(&path);
            }
        }
        if ::std::mem::replace(&mut self.redirect_failed, outer_refused) {
            // A write the tree would not take did not happen, so the command did not do what
            // it was asked: reported as one that could not be run rather than as one that
            // wrote the file.
            self.said_why = outer_said;
            self.ran_a_program = outer_ran;
            let status = self.config.statuses.could_not_run;
            return self.ended_if_replaced(replaced, status);
        }
        // A command that could not be run and SAID NOTHING about it is still a command a
        // caller has to be able to tell from one that ran: the shell says what it was asked
        // for and performed nothing of. Every command that answered that status with a
        // diagnostic of its own — a name nothing resolved, a utility's own usage failure, a
        // file the tree would not take — has already said why ([`Self::said_why`]); and a
        // PROGRAM that ran answers for its own status, whatever it is ([`Self::ran_a_program`]),
        // so nothing is said about a program that chose to exit with this very status.
        let said = ::std::mem::replace(&mut self.said_why, outer_said);
        let ran = ::std::mem::replace(&mut self.ran_a_program, outer_ran);
        if status == self.config.statuses.could_not_run && !said && !ran {
            let status = self.not_performed(
                &format!("{written}: {COMMAND_FORM_NOT_PERFORMED}"),
                &redirections,
            );
            return self.ended_if_replaced(replaced, status);
        }
        self.ended_if_replaced(replaced, status)
    }

    /// `status`, with the session ENDED on it where the command that answered it REPLACED the
    /// session ([`EXEC_COMMAND`]).
    ///
    /// "It shall replace the shell with command", so there is no shell left to run what the
    /// program wrote after it: the session ends with the status that command answered. A
    /// command `exec` could not run ends it too, which is what a non-interactive shell does
    /// with one — and a status an `exit` of the command itself already ended the session with
    /// is the one it ends with.
    fn ended_if_replaced(&mut self, replaced: bool, status: i32) -> i32 {
        if replaced && self.exit_status.is_none() {
            self.exit_status = Some(status);
        }
        status
    }

    /// One redirection of a simple command, recorded in `redirections` — `false` for a form
    /// this session does not perform.
    ///
    /// WHICH forms are read is the shared reading of a redirection node
    /// ([`AppliedRedirect::of`]); which of them this SESSION performs is its own: every
    /// session performs the output redirections of standard output and the duplication of one
    /// standard stream onto the other, while standard error to a FILE and standard input from
    /// one are reads and writes of a TREE, so a session that works over one performs them
    /// ([`Self::works_over_a_tree`]) — a machine's ([`Self::in_volume`]) or its own working one
    /// ([`Self::with_file_utilities`]) — and a session with no tree at all, which has no file
    /// to open, performs nothing of them.
    ///
    /// A session that works over a tree also performs the HERE-DOCUMENT and HERE-STRING
    /// forms, which reach the descriptor a `<` does: `<<WORD` — with `<<-WORD`
    /// stripping the leading tabs off each of its lines — and `<<<WORD` are the command's
    /// standard input, which is how a program written against storage writes a document it was
    /// given into a file. A document whose delimiter was QUOTED (`<<'WORD'`) is taken
    /// literally, and an unquoted one is expanded, as the shell specifies.
    fn apply_redirect(
        &mut self,
        redirect: &::brush_parser::ast::IoRedirect,
        redirections: &mut Redirections,
    ) -> bool {
        let tree = self.works_over_a_tree();
        if let Some(here) = HereInput::of(redirect) {
            // A here-document reaches the descriptor a `<` does, so it is a form a session
            // that works over a tree performs.
            if !tree {
                return false;
            }
            // WHICH forms carry text, and what the shell does to each, is the shared reading
            // ([`HereInput`]); what is this session's own is the EXPANSION, and whether the
            // text is expanded at all is the delimiter's own question, which that reading
            // answers. WHAT is expanded is that reading's too: a document's body keeps its own
            // quoting ([`HereInput::expanded_source`]).
            let text = if here.requires_expansion {
                match self.expand_word(&here.expanded_source()) {
                    Some(expanded) => expanded,
                    None => return false,
                }
            } else {
                here.written.to_string()
            };
            here.record(&text, redirections);
            return true;
        }
        let ::brush_parser::ast::IoRedirect::File(descriptor, kind, target) = redirect else {
            return false;
        };
        let expanded = match target {
            ::brush_parser::ast::IoFileRedirectTarget::Duplicate(word)
            | ::brush_parser::ast::IoFileRedirectTarget::Filename(word) => {
                match self.expand_word(&word.value) {
                    Some(expanded) => expanded,
                    None => return false,
                }
            }
            _ => return false,
        };
        let Some(applied) = AppliedRedirect::of(*descriptor, kind, &expanded) else {
            return false;
        };
        if !tree
            && matches!(
                applied,
                AppliedRedirect::Input(_) | AppliedRedirect::Error(..)
            )
        {
            return false;
        }
        applied.record(redirections);
        true
    }

    /// Perform the program the ENVIRONMENT this session runs in provides for `name`, when it
    /// provides one ([`EnvironmentPrograms`]).
    ///
    /// What that program answered is what the command answers, and each line it wrote is
    /// written the way a command writes one — so a redirection takes it, a command
    /// substitution captures it, and nothing else keeps it. A name the environment provides
    /// no program for is where the shell's own COMMAND SEARCH ends with nothing: the command
    /// did not run, and that is reported the way a shell reports it
    /// ([`Self::command_not_found`]).
    ///
    /// The program is handed this session's own FILES ([`ProgramFiles`]), so a program whose
    /// work is to carry a file somewhere reads the one the commands around it wrote and
    /// leaves the one they read back. The programs are taken OFF the session while it runs
    /// and put back after, which is what lets it be handed the session's tree at the same
    /// time; the VARIABLES the session holds travel the same way, because they are the
    /// environment the program runs with ([`ProgramInvocation::environment`]) and the tree
    /// is reached through the session itself. Nothing else of the session is reachable from
    /// it.
    ///
    /// What the program wrote on EACH of its two streams is written where that stream goes
    /// ([`ProgramStreams`]): its output to standard output, and a diagnostic of its own to
    /// standard error, so what a caller reads as the program's output is what the program
    /// wrote there and nothing else.
    fn run_environment_program(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> i32 {
        if let Some(status) = self.performed_environment_program(name, arguments, redirections) {
            return status;
        }
        // The other half of the shell's own command search: a PROGRAM the tree this session
        // works over holds at that name ([`Self::performed_tree_program`]).
        if let Some(status) = self.performed_tree_program(name, arguments, redirections) {
            return status;
        }
        self.command_not_found(name, redirections)
    }

    /// Perform the PROGRAM the tree this session works over holds for the command `name`, as
    /// the shell's own COMMAND SEARCH resolves one — `None` when nothing resolved.
    ///
    /// "If the command name contains at least one slash, the shell shall execute the named
    /// utility", resolved against the directory the session is in; a name with no slash is
    /// searched for "using the PATH environment variable", in the order it names its
    /// directories, and the first directory holding a FILE of that name is the one that
    /// provides it. The search is over the TREE this session works over and over nothing else:
    /// there is no host `PATH` here, and a session given no tree resolves no program this way
    /// at all.
    ///
    /// What is found is performed as a SCRIPT in this session, with the operands as its
    /// positional parameters — exactly as `sh FILE ARG…` is ([`Self::run_nested_program`]),
    /// under the same budget and the same depth — because a program is run BY a shell here and
    /// there is no process to execute one in. That is also what a shell does with a file it
    /// could not execute itself: "the shell shall execute [it] as a shell script".
    ///
    /// A file whose own interpreter line names another program is a program of THAT
    /// interpreter, and the interpreter is a program this environment has to provide like any
    /// other: when it provides none, the search ends with nothing and that is reported for the
    /// interpreter the file names ([`Self::command_not_found`]), because nothing ran.
    fn performed_tree_program(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> Option<i32> {
        if !self.works_over_a_tree() {
            return None;
        }
        let path = if name.contains('/') {
            name.to_string()
        } else {
            self.searched_program_path(name)?
        };
        let text = self.read_path(&path)?;
        if let Some(interpreter) = script_interpreter(&text) {
            if !NESTED_SHELL_NAMES.contains(&command_base_name(&interpreter)) {
                let named = interpreter.clone();
                return Some(self.command_not_found(&named, redirections));
            }
        }
        let mut named = vec![path];
        named.extend(arguments.iter().cloned());
        // A program the TREE holds ran, so the status it ends on is its own answer
        // ([`Self::ran_a_program`]).
        let status = self.run_script_text(&text, named);
        self.ran_a_program = true;
        Some(status)
    }

    /// The path of the first directory of this session's `PATH` that holds a FILE called
    /// `name`, and `None` when none of them does — the shell's own path search.
    fn searched_program_path(&self, name: &str) -> Option<String> {
        let published = self.variable(SEARCH_PATH_VARIABLE)?.to_string();
        published
            .split(':')
            .filter(|directory| !directory.is_empty())
            .map(|directory| format!("{}/{name}", directory.trim_end_matches('/')))
            .find(|path| self.tree_holds_file(path))
    }

    /// Perform `text` as a program of this session, with `arguments` as its positional
    /// parameters — what a nested shell ([`Self::run_nested_program`]) and a resolved program
    /// ([`Self::performed_tree_program`]) are both performed through, and the ONE place either
    /// of them spends what running a program costs.
    ///
    /// The budget and the depth are read here and CHARGED here, around the run
    /// ([`Bounds::substitutions`], [`Bounds::substitution_depth`]): every level of a program
    /// that runs a program spends one of each, so a program that invokes itself — a script
    /// running `sh` on its own path, a program of the tree whose name resolves back to itself —
    /// is ended by that bound, with the status a command that could not run answers, rather
    /// than by this module's own recursion.
    fn run_script_text(&mut self, text: &str, arguments: Vec<String>) -> i32 {
        if self.substitutions_left == 0
            || self.nesting_depth() >= self.config.bounds.substitution_depth
        {
            return self.config.statuses.could_not_run;
        }
        self.substitutions_left = self.substitutions_left.saturating_sub(1);
        self.nested_programs = self.nested_programs.saturating_add(1);
        // The nested program reads ITS own operands, and the program around it reads the ones
        // it was given once the nested one has ended.
        let held = ::std::mem::replace(&mut self.positional, arguments);
        let status = self.run_program(text);
        self.positional = held;
        self.nested_programs = self.nested_programs.saturating_sub(1);
        status
    }

    /// What this session answers for a command NAME nothing resolved: no utility of its own
    /// catalogs and no program of its environment.
    ///
    /// The shell's command search found nothing to run, and a shell says so: "if the search
    /// is unsuccessful, the shell shall write an error message and the exit status shall be
    /// 127". The diagnostic names the command and goes to standard ERROR — where a
    /// redirection of that stream takes it, and where the session keeps it for a caller that
    /// reports the two streams — beside that status ([`Statuses::could_not_run`]). A bare
    /// status with nothing written for it would leave a caller unable to tell a command this
    /// environment does not have from one that ran and wrote nothing.
    fn command_not_found(&mut self, name: &str, redirections: &Redirections) -> i32 {
        self.unresolved_commands = self.unresolved_commands.saturating_add(1);
        let _ = self.write_stderr(
            &format!("{SHELL_NAME}: {name}: {COMMAND_NOT_FOUND}\n"),
            redirections,
        );
        self.config.statuses.could_not_run
    }

    /// What this session answers for a command it did NOT RUN because the command carries a
    /// form this session performs nothing of: `detail` on standard error, and the status a
    /// shell gives a command it could not run.
    ///
    /// A command that did not run says WHY, exactly as one whose name resolved to nothing does
    /// ([`Self::command_not_found`]): a non-zero status with nothing written for it would leave
    /// the caller unable to tell a command this session performs no form of from one that ran
    /// and wrote nothing, which is the whole of what such a caller has to go on. The diagnostic
    /// goes where the command's diagnostics go, so a redirection of that stream takes it.
    fn not_performed(&mut self, detail: &str, redirections: &Redirections) -> i32 {
        // ... unless the program is already OVER: an expansion that ended it has written its
        // own diagnostic ([`Self::refuse_unset_parameter`]), and a command that did not run
        // reports one reason, not two.
        if self.exit_status.is_none() {
            let _ = self.write_stderr(&format!("{SHELL_NAME}: {detail}\n"), redirections);
        }
        self.config.statuses.could_not_run
    }

    /// The diagnostic for the FILE a redirection named and the tree would not take, written
    /// where a shell writes it: on the session's own standard error, because the stream the
    /// file was to take is the one that could not be written.
    ///
    /// Said in the words a shell says it in — "cannot create &lt;path&gt;" — and the command
    /// answers the status it gives one it could not run, which the caller of this sets.
    fn cannot_create(&mut self, path: &str) {
        let text = format!("{SHELL_NAME}: {CANNOT_CREATE} {path}\n");
        // Where a diagnostic goes is stated once ([`Self::write_error_stream`]); the file the
        // redirection named is deliberately bypassed, which the default redirections express —
        // it is the file that could not be written.
        let _ = self.write_error_stream(&text, &Redirections::default());
    }

    /// [`Self::run_environment_program`], answering `None` when this environment provides no
    /// program of that name at all — which is what lets a caller fall back to a utility this
    /// session performs itself, rather than shadowing the environment's own program with it.
    fn performed_environment_program(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> Option<i32> {
        let programs = self.programs.take()?;
        // What the command would READ on standard input, left in place while the program is
        // asked: a name this environment provides no program for falls back to a utility of
        // this session, which reads that same input.
        let input = self.peeked_standard_input(redirections);
        // The variables are the ENVIRONMENT this invocation runs with, taken off the session
        // while it runs and put back after for the same reason the programs are: the session
        // itself is handed over as the program's tree, and nothing of it is reachable from
        // the program besides those files. A program changes none of them — a variable one
        // sets is its own process's — so what goes back is what came off.
        let environment = ::std::mem::take(&mut self.variables);
        // The directory the session is IN, which a program resolves its own relative paths
        // against: a copy, because the session itself is handed over as the program's tree.
        let working_directory = self.working_directory.clone();
        let answered = {
            let invocation = ProgramInvocation {
                name,
                arguments,
                standard_input: input.as_deref(),
                working_directory: &working_directory,
                environment: &environment,
            };
            let mut files = SessionFiles { session: self };
            programs.run_invocation(&invocation, &mut files)
        };
        // Whether the program this environment performed RUNS ON rather than returning
        // ([`EnvironmentPrograms::runs_on`]), and whether what it wrote ends with a line
        // terminator at all ([`EnvironmentPrograms::writes_trailing_newline`]) — both read
        // while its catalog is still in hand.
        let runs_on = programs.runs_on(name, arguments);
        let trailing_newline = programs.writes_trailing_newline(name, arguments);
        self.variables = environment;
        self.programs = Some(programs);
        let outcome = answered?;
        // A program of the environment RAN, so the status it exited with is its own answer
        // ([`Self::ran_a_program`]).
        self.ran_a_program = true;
        // The program performed the invocation, so the stream it was handed is consumed: a
        // stream is read by whoever reads it, and nothing after this command reads it twice.
        let _ = self.standard_input(redirections);
        // The LAST piece of what a program writing BYTES wrote ends where the payload ends:
        // nothing is added after it, so the command written after it continues on the same
        // line, which is what a transfer onto standard output leaves behind.
        let last = outcome.output.len().saturating_sub(1);
        for (index, line) in outcome.output.iter().enumerate() {
            let written = if trailing_newline || index != last {
                format!("{line}\n")
            } else {
                line.clone()
            };
            if !self.write_stdout(&written, redirections) {
                return Some(self.config.statuses.failure);
            }
        }
        // What the program reported it could not do goes where a command's diagnostics go,
        // which is not where its output goes.
        for line in outcome.errors {
            if !self.write_stderr(&format!("{line}\n"), redirections) {
                return Some(self.config.statuses.failure);
            }
        }
        // A program that does not RETURN holds the program that started it: nothing written
        // after it is performed, so the session ends here with the status this invocation
        // answered — the way a shell whose foreground server is still running performs nothing
        // more of its script ([`EnvironmentPrograms::runs_on`]).
        if runs_on {
            self.exit_status = Some(outcome.status);
        }
        Some(outcome.status)
    }

    /// What the command being performed would read from STANDARD INPUT, WITHOUT consuming it
    /// ([`Self::standard_input`] is the reading that does).
    fn peeked_standard_input(&self, redirections: &Redirections) -> Option<String> {
        if let Some(text) = redirections.input_text.clone() {
            return Some(text);
        }
        match redirections.input.as_deref() {
            Some(path) => self.read_path(path),
            None => self.piped_input.clone(),
        }
    }

    /// One assignment of a simple command as the name and value it sets, or `None` when it
    /// is a form this session does not perform — an array assignment, an appending
    /// assignment, or a value whose expansion it cannot resolve.
    fn assignment_of(
        &mut self,
        assignment: &::brush_parser::ast::Assignment,
    ) -> Option<(String, String)> {
        if assignment.append {
            return None;
        }
        let ::brush_parser::ast::AssignmentName::VariableName(name) = &assignment.name else {
            return None;
        };
        let ::brush_parser::ast::AssignmentValue::Scalar(value) = &assignment.value else {
            return None;
        };
        Some((name.clone(), self.expand_word(&value.value)?))
    }

    /// Set `name` to `value` in this session, unless it is already holding
    /// [`Bounds::session_bytes`] or [`Bounds::session_variables`] — `false` is then a
    /// command this session did not perform, which is what its caller reports.
    ///
    /// A value that would take what this session holds past the MEMORY its environment gives
    /// the program ([`SessionConfig::memory`]) is a different answer: the program asked its
    /// environment for memory that environment does not have, so the program is KILLED rather
    /// than left to carry on without the value ([`Self::kill_for_memory`]). The demand is
    /// weighed BEFORE the bytes are held, the way a runtime refuses an allocation past a
    /// process's limit rather than making it first.
    ///
    /// A change made while a command substitution is open is recorded on that substitution's
    /// undo log first ([`OpenSubstitution`]), so it can be rolled back when the subshell
    /// ends.
    fn set_variable(&mut self, name: String, value: String) -> bool {
        let displaced = self
            .variables
            .get(&name)
            .map(|held| name.len().saturating_add(held.len()));
        if displaced.is_none() && self.variables.len() >= self.config.bounds.session_variables {
            return false;
        }
        let would_hold = self
            .held_bytes
            .saturating_sub(displaced.unwrap_or(0))
            .saturating_add(name.len())
            .saturating_add(value.len());
        if self.memory_limit.is_some_and(|limit| would_hold > limit) {
            self.kill_for_memory();
            return false;
        }
        if would_hold > self.config.bounds.session_bytes {
            return false;
        }
        self.record_for_rollback(&name);
        self.held_bytes = would_hold;
        self.variables.insert(name, value);
        true
    }

    /// Remove `name` from this session, with the bytes it held.
    fn unset_variable(&mut self, name: &str) {
        self.record_for_rollback(name);
        if let Some(value) = self.variables.remove(name) {
            self.held_bytes = self
                .held_bytes
                .saturating_sub(name.len().saturating_add(value.len()));
        }
    }

    /// Record what the innermost open command substitution has to put `name` back to, when
    /// one is open and has not recorded it already — the FIRST touch is the one that names
    /// the value to go back to.
    fn record_for_rollback(&mut self, name: &str) {
        let held = self.variables.get(name).cloned();
        if let Some(undo) = self.substitution_undo.last_mut() {
            undo.entry(name.to_string()).or_insert(held);
        }
    }

    /// Write `text` to the program's standard OUTPUT, as one write of a command: to the
    /// path a redirection names, to the command substitution being captured, or — when
    /// neither — to what the session keeps for its caller.
    ///
    /// `false` is a write that did not happen, which is the failure the command performing
    /// it reports: a redirection the tree refused, or a capture past
    /// [`Bounds::substitution_bytes`].
    fn write_stdout(&mut self, text: &str, redirections: &Redirections) -> bool {
        if redirections.out_to_error {
            // `1>&2`: this command's output goes where its diagnostics go.
            return self.write_error_stream(text, redirections);
        }
        self.write_stream(redirections.out.clone(), text)
    }

    /// Write `text` to the program's standard ERROR, which is where a command reports what
    /// it could not do.
    ///
    /// With a redirection of its own it goes to the file or device that names, and NOT to
    /// where standard output is going: standard error is not what a command substitution
    /// captures, and not what a redirection of standard output takes. With none, it reaches
    /// what the session keeps only for a session given a MACHINE's tree, whose console is
    /// where a guest's diagnostics are read; for every other session a diagnostic is not part
    /// of what the program wrote, so nothing keeps it.
    fn write_stderr(&mut self, text: &str, redirections: &Redirections) -> bool {
        // Something was said about the command being performed, so the shell does not have to
        // say anything for it itself ([`Self::said_why`]).
        self.said_why = true;
        if redirections.error_to_out {
            // `2>&1`: this command's diagnostics go where its output goes, so they are what
            // a redirection takes, what a substitution captures and what the caller reads as
            // standard output.
            return self.write_stream(redirections.out.clone(), text);
        }
        self.write_error_stream(text, redirections)
    }

    /// [`Self::write_stderr`]'s write to the ERROR stream itself, with no duplication
    /// applied: the file or device a redirection of standard error names, and otherwise what
    /// the session keeps.
    ///
    /// The file was already opened by the command carrying that redirection
    /// ([`Self::run_simple_command`]), so this ADDS to it: the diagnostics one command writes
    /// are one file's content, in the order it wrote them.
    fn write_error_stream(&mut self, text: &str, redirections: &Redirections) -> bool {
        // Something was said about the command being performed ([`Self::said_why`]).
        self.said_why = true;
        if let Some((path, append)) = redirections.error.clone() {
            if !self.write_path(&path, text, append) {
                self.redirect_failed = true;
                return false;
            }
            return true;
        }
        // A COMPOUND command that duplicated standard error onto its own redirected output
        // takes the diagnostics of the commands inside it ([`Self::run_redirected_compound`]),
        // so they reach the file that redirection names beside their output.
        if self.errors_into_capture == Some(self.captures.len()) {
            return self.write_stream(None, text);
        }
        // Kept for the caller that reports the two streams separately ([`Self::errors`]),
        // and ALSO on the console of a session given a machine's tree, which is where a
        // guest's diagnostics are read — unless the caller reports the two as members of its
        // own ([`Self::reporting_both_streams`]), for which they are separate streams.
        self.keep_error(text);
        if (self.volume.is_some() || self.console_stream) && !self.separate_errors {
            self.keep_output(text);
        }
        true
    }

    /// [`Self::write_stdout`]'s and [`Self::write_stderr`]'s one write.
    fn write_stream(&mut self, target: Option<(String, bool)>, text: &str) -> bool {
        if let Some((path, append)) = target {
            if !self.write_path(&path, text, append) {
                self.redirect_failed = true;
                return false;
            }
            return true;
        }
        if let Some(capture) = self.captures.last_mut() {
            if capture.text.len().saturating_add(text.len()) > capture.limit {
                capture.overflowed = true;
                return false;
            }
            capture.text.push_str(text);
            return true;
        }
        self.keep_output(text);
        true
    }

    /// Keep `text` for the caller, one entry per LINE of it: a console and a log are read
    /// by the line, so a command that wrote several lines is kept as several.
    ///
    /// Nothing is kept for a session whose configuration asks for no output. A line past
    /// [`OutputLimits::line_bytes`] is truncated on a character boundary, and a line past
    /// [`OutputLimits::lines`] is not kept at all.
    fn keep_output(&mut self, text: &str) {
        let Some(limits) = self.config.output else {
            return;
        };
        if text.is_empty() {
            // Nothing was written, so there is no line to keep: a command that wrote no
            // bytes at all is not one that wrote an empty line.
            return;
        }
        // Whether the bytes this write ended with a newline, which the lines below cannot
        // say ([`Self::output_ended_line`]) — recorded only for a write at least one line of
        // which is KEPT, so a write the line ceiling drops entirely says nothing about what
        // the stream holds.
        let ends_line = text.ends_with('\n');
        let mut pieces = text.strip_suffix('\n').unwrap_or(text).split('\n');
        // A write that did NOT end with a line terminator left the stream MID-LINE: a
        // stream is bytes, and the line it holds is finished only by that terminator — so
        // the first piece of this write CONTINUES the line the write before it left open
        // rather than starting another one. That is what a program writing a value with no
        // terminator (`printf '%s' value`) and the command after it leave on ONE line, and
        // what a reader of the stream's bytes then sees.
        if !self.output_ended_line && !self.output.is_empty() {
            if let Some(piece) = pieces.next() {
                if let Some(held) = self.output.last_mut() {
                    held.push_str(piece);
                    within_line_bytes(held, limits.line_bytes);
                }
                self.output_ended_line = ends_line;
            }
        }
        for piece in pieces {
            if self.output.len() >= limits.lines {
                return;
            }
            let mut line = piece.to_string();
            within_line_bytes(&mut line, limits.line_bytes);
            self.output.push(line);
            self.output_ended_line = ends_line;
        }
    }

    /// [`Self::keep_output`] for standard ERROR, into the lines [`Self::errors`] answers
    /// with and under the same limits.
    fn keep_error(&mut self, text: &str) {
        let Some(limits) = self.config.output else {
            return;
        };
        if text.is_empty() {
            return;
        }
        // See [`Self::errors_ended_line`]: recorded only for a write at least one line of
        // which is KEPT.
        let ends_line = text.ends_with('\n');
        let mut pieces = text.strip_suffix('\n').unwrap_or(text).split('\n');
        // The same reading of a write that left the stream mid-line as [`Self::keep_output`]
        // takes of standard output: the piece after it continues that line.
        if !self.errors_ended_line && !self.errors.is_empty() {
            if let Some(piece) = pieces.next() {
                if let Some(held) = self.errors.last_mut() {
                    held.push_str(piece);
                    within_line_bytes(held, limits.line_bytes);
                }
                self.errors_ended_line = ends_line;
            }
        }
        for piece in pieces {
            if self.errors.len() >= limits.lines {
                return;
            }
            let mut line = piece.to_string();
            within_line_bytes(&mut line, limits.line_bytes);
            self.errors.push(line);
            self.errors_ended_line = ends_line;
        }
    }

    /// Perform the command `name` with `arguments`, when it is one this session provides —
    /// [`BUILT_IN_COMMANDS`], and [`VOLUME_COMMANDS`] too for a session given a MACHINE's
    /// tree.
    ///
    /// `echo` writes a line of the program's output, without its newline when it is given
    /// `-n`. `cat` writes each file the tree holds for the paths it was given. `true` and
    /// `:` answer success and `false` answers failure, which is the whole of what those
    /// utilities do. `exit` ends the session with the status its argument names, defaulting
    /// to success, and a status outside 0..=255 is taken modulo 256 the way a shell takes an
    /// exit status. `export` sets the variables its `NAME=VALUE` arguments name and `unset`
    /// removes them. The machine commands are [`Self::run_volume_command`]'s, and a command
    /// neither catalog names is the ENVIRONMENT's to provide
    /// ([`Self::run_environment_program`]).
    fn run_built_in(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> i32 {
        // A FUNCTION the program itself defined is what its name resolves to, ahead of every
        // utility of the catalogs: a definition makes that name a command of this program
        // ([`Self::define_function`]), which is the whole point of writing one.
        if let Some(body) = self.functions.get(name).cloned() {
            return self.run_function(&body, arguments, redirections);
        }
        // The catalogs are what this session provides: a command outside them needs a
        // program, which is the environment's to provide and not the shell's.
        if !BUILT_IN_COMMANDS.contains(&name) {
            // The text filters answer out of ONE input — a file, or what the stage before them
            // wrote — so they need no tree of the environment's and every session performs
            // them. The ENVIRONMENT's own program for that name comes FIRST: a caller whose
            // environment provides `wc` has its own catalog for it, and this must not shadow
            // it; the filter is what a session whose environment provides none falls back to.
            if TEXT_FILTER_COMMANDS.contains(&name) {
                if let Some(status) =
                    self.performed_environment_program(name, arguments, redirections)
                {
                    return status;
                }
                return self.run_text_filter(name, arguments, redirections);
            }
            // `awk` reads ONE input the same way, and runs the program it was given over it, so
            // every session performs it too — behind the ENVIRONMENT's own program for that
            // name, for the same reason the filters above are.
            if name == AWK_COMMAND {
                if let Some(status) =
                    self.performed_environment_program(name, arguments, redirections)
                {
                    return status;
                }
                return self.run_awk(arguments, redirections);
            }
            // The commands about the DIRECTORY the session is in, which only a session
            // working over a machine's tree provides ([`MACHINE_TREE_COMMANDS`]).
            if self.volume.is_some() && MACHINE_TREE_COMMANDS.contains(&name) {
                return match name {
                    CHANGE_DIRECTORY => self.run_change_directory(arguments, redirections),
                    _ => self.run_print_directory(redirections),
                };
            }
            if (self.volume.is_some() || self.working_tree) && VOLUME_COMMANDS.contains(&name) {
                // `ls` NAMES what the tree holds rather than changing it, and an environment
                // whose storage has its own catalog provides its own program for that name —
                // which this must not shadow, the same precedence the text filters above
                // take. The file utility is what a session whose environment provides none
                // falls back to.
                if name == LIST_COMMAND {
                    if let Some(status) =
                        self.performed_environment_program(name, arguments, redirections)
                    {
                        return status;
                    }
                }
                return self.run_volume_command(name, arguments, redirections);
            }
            return self.run_environment_program(name, arguments, redirections);
        }
        match name {
            "echo" => {
                let (words, newline) = match arguments.split_first() {
                    Some((first, rest)) if first == "-n" => (rest, false),
                    _ => (arguments, true),
                };
                let text = if newline {
                    format!("{}\n", words.join(" "))
                } else {
                    words.join(" ")
                };
                if self.write_stdout(&text, redirections) {
                    self.config.statuses.success
                } else {
                    self.config.statuses.failure
                }
            }
            "cat" => self.run_files_command(name, arguments, redirections),
            "true" | ":" => self.config.statuses.success,
            "false" => self.config.statuses.failure,
            "exit" => {
                let status = match arguments.first() {
                    Some(argument) => match argument.parse::<i64>() {
                        Ok(status) => {
                            i32::try_from(status.rem_euclid(256)).unwrap_or(self.config.statuses.failure)
                        }
                        // A status a shell cannot read is its own usage failure, and the
                        // session still ends.
                        Err(_) => self.config.statuses.failure,
                    },
                    None => self.config.statuses.success,
                };
                self.exit_status = Some(status);
                status
            }
            "export" => {
                for argument in arguments {
                    // `export NAME=VALUE` sets it; `export NAME` marks a variable this
                    // session already holds, and marking one it does not hold sets nothing.
                    if let Some((name, value)) = argument.split_once('=') {
                        if !self.set_variable(name.to_string(), value.to_string()) {
                            return self.config.statuses.could_not_run;
                        }
                    }
                }
                self.config.statuses.success
            }
            "unset" => {
                for argument in arguments {
                    self.unset_variable(argument);
                }
                self.config.statuses.success
            }
            SET_COMMAND => self.run_set(arguments, redirections),
            BREAK_COMMAND | CONTINUE_COMMAND => self.run_loop_control(name, arguments),
            RETURN_COMMAND => self.run_return(arguments, redirections),
            SEQUENCE_COMMAND => self.run_sequence(arguments, redirections),
            EXPRESSION_COMMAND => self.run_expression(arguments, redirections),
            _ => self.config.statuses.could_not_run,
        }
    }

    /// How deeply one program is running inside another right now: the substitutions being
    /// captured and the nested shells around them, which are the two ways a program here
    /// runs another.
    fn nesting_depth(&self) -> usize {
        self.captures.len().saturating_add(self.nested_programs)
    }

    /// `word` with its expansions resolved, or `None` when it carries an expansion this
    /// session cannot resolve.
    ///
    /// The pieces come from `brush-parser`'s word parser, so what is quoted, what is a
    /// parameter expansion and what is literal text is the shell's own reading of the word.
    /// A parameter this session holds nothing for expands to nothing, which is what an unset
    /// parameter expands to. A BACKSLASH "shall preserve the literal value of the following
    /// character" (POSIX, "Escape Character"), which is what makes a word a maintained quoter
    /// wrote read back as the word it quoted. A command substitution is performed by every
    /// session
    /// ([`Self::expand_substitution`]); an arithmetic expansion is resolved only by a session
    /// that runs in a volume ([`Self::expand_arithmetic`]), so for a session with no tree —
    /// and for a tilde prefix whichever session carries it, there is no home directory here —
    /// the word has no expansion and the command carrying it is not run. Nor has a word that
    /// expands past [`Bounds::expansion_bytes`], or one whose expansion would take the line
    /// past [`Bounds::line_expansion_bytes`]. Nor has a word whose own text is outside the
    /// bounds a PARSE is given ([`within_parse_bounds`]): the word parser descends once per
    /// nested group, exactly as the program parser and the arithmetic parser do, so the same
    /// guard those paths apply is what keeps its recursion in range — which matters for text an
    /// earlier expansion MATERIALISED, since that text was never read when the line was.
    fn expand_word(&mut self, word: &str) -> Option<String> {
        Some(self.expanded_word(word)?.joined())
    }

    /// [`Self::expand_word`] with the FIELD BOUNDARIES the expansion of the program's own
    /// operands put inside the word kept ([`ExpandedWord`]), which is what the words of a
    /// command line are read through ([`Self::expanded_fields`]).
    fn expanded_word(&mut self, word: &str) -> Option<ExpandedWord> {
        if !within_parse_bounds(word, &self.config.bounds) {
            return None;
        }
        let options = ::brush_parser::ParserOptions::default();
        let pieces = ::brush_parser::word::parse(word, &options).ok()?;
        let expanded = self.expand_pieces(&pieces, self.config.bounds.word_depth, false)?;
        self.expansion_left = self.expansion_left.checked_sub(expanded.bytes())?;
        Some(expanded)
    }

    /// [`Self::expand_word`]'s walk over the pieces a word parsed into, with `depth` levels
    /// of quoting left: a word nested past [`Bounds::word_depth`] has no expansion here, so
    /// this walk's own recursion stays in range whatever the word nests.
    ///
    /// `quoted` says whether these pieces are the inside of a DOUBLE-quoted sequence, which is
    /// what decides what an escape preserves: outside double quotes a backslash preserves the
    /// literal value of the character after it, and inside them it does so only for the
    /// characters that are still special there ([`escaped`]).
    fn expand_pieces(
        &mut self,
        pieces: &[::brush_parser::word::WordPieceWithSource],
        depth: usize,
        quoted: bool,
    ) -> Option<ExpandedWord> {
        let depth = depth.checked_sub(1)?;
        let mut expanded = ExpandedWord::default();
        for piece in pieces {
            let addition = match &piece.piece {
                ::brush_parser::word::WordPiece::Text(text)
                | ::brush_parser::word::WordPiece::SingleQuotedText(text) => {
                    Addition::Text(text.clone())
                }
                ::brush_parser::word::WordPiece::DoubleQuotedSequence(inner) => {
                    let inner = inner.clone();
                    // A double-quoted sequence carrying NOTHING is a field of its own — the
                    // empty argument `""` is written for — while one whose pieces came to no
                    // field at all contributes none, which is what `"$@"` of a program given
                    // no operands expands to.
                    if inner.is_empty() {
                        Addition::Text(String::new())
                    } else {
                        Addition::Fields(self.expand_pieces(&inner, depth, true)?)
                    }
                }
                ::brush_parser::word::WordPiece::EscapeSequence(text) => {
                    Addition::Text(escaped(text, quoted))
                }
                ::brush_parser::word::WordPiece::ParameterExpansion(parameter) => {
                    self.expand_parameter_addition(parameter)?
                }
                ::brush_parser::word::WordPiece::CommandSubstitution(program)
                | ::brush_parser::word::WordPiece::BackquotedCommandSubstitution(program) => {
                    let program = program.clone();
                    Addition::Text(self.expand_substitution(&program)?)
                }
                ::brush_parser::word::WordPiece::ArithmeticExpression(expression) => {
                    let text = expression.value.clone();
                    Addition::Text(self.expand_arithmetic(&text)?)
                }
                ::brush_parser::word::WordPiece::AnsiCQuotedText(_)
                | ::brush_parser::word::WordPiece::GettextDoubleQuotedSequence(_)
                | ::brush_parser::word::WordPiece::TildeExpansion(_) => return None,
            };
            if expanded.bytes().saturating_add(addition.bytes())
                > self.config.bounds.expansion_bytes
            {
                return None;
            }
            expanded.take(addition);
        }
        Some(expanded)
    }

    /// The value of a command SUBSTITUTION: what the commands inside it wrote to standard
    /// output, "with one or more trailing newline characters removed", as the shell
    /// specifies.
    ///
    /// The commands run in THIS session — the same variables, the same tree, the same
    /// budget, the same catalogs and the same environment programs — so a substitution
    /// cannot reach anything its session cannot. It is a SUBSHELL: an `exit` inside one ends
    /// the substitution rather than the session, and the variables it set or removed are put
    /// back off the undo log it recorded ([`Self::record_for_rollback`]), which costs what it
    /// changed rather than a copy of the store.
    ///
    /// Its own cost comes out of the same budgets: performing one spends a command of
    /// [`Bounds::commands`] before anything else — so how many a line may open is bounded
    /// whatever the text they carry performs — and the commands inside it spend their own.
    ///
    /// `None` is a substitution with no value: one past [`Bounds::substitutions`],
    /// [`Bounds::substitution_depth`] or the command budget does not run, and one whose
    /// output went past [`Bounds::substitution_bytes`] has no value rather than a clipped
    /// one.
    fn expand_substitution(&mut self, program: &str) -> Option<String> {
        if self.substitutions_left == 0
            || self.commands_left == 0
            || self.nesting_depth() >= self.config.bounds.substitution_depth
        {
            return None;
        }
        self.substitutions_left = self.substitutions_left.saturating_sub(1);
        self.commands_left = self.commands_left.saturating_sub(1);
        self.captures.push(Capture {
            limit: self.config.bounds.substitution_bytes,
            ..Capture::default()
        });
        self.substitution_undo.push(BTreeMap::new());
        let held_exit = self.exit_status.take();
        let held_negated = self.negated_pipeline;
        let held_bytes = self.held_bytes;
        let status = self.run_program(program);
        self.exit_status = held_exit;
        // What the commands INSIDE the substitution were written with is no part of how the
        // command around it is read: the status this substitution answers is the word's.
        self.negated_pipeline = held_negated;
        for (name, held) in self.substitution_undo.pop().unwrap_or_default() {
            match held {
                Some(value) => self.variables.insert(name, value),
                None => self.variables.remove(&name),
            };
        }
        // The store is back to what it was, so what it holds is back to what it held.
        self.held_bytes = held_bytes;
        // The LAST substitution performed is the one a command with no command name answers
        // with, so this replaces what a substitution performed earlier in the same command
        // left.
        self.last_substitution_status = Some(status);
        let capture = self.captures.pop()?;
        if capture.overflowed {
            return None;
        }
        Some(capture.text.trim_end_matches('\n').to_string())
    }

    /// The value of an ARITHMETIC expansion (`$((…))`): the number its expression comes to
    /// in this session.
    ///
    /// The text's own parameter expansions are resolved first — `$((count + 1))` and
    /// `$(($count + 1))` are both written — and then the expression is parsed by
    /// `brush-parser`'s arithmetic grammar and evaluated over this session's variables
    /// ([`super::posix_shell_arithmetic`]).
    ///
    /// `None` is an expansion with no value: a session that was given no machine's tree does
    /// not perform the form, and neither does an expression past the bound a parse is given
    /// ([`within_parse_bounds`], applied both to the text as written and to the text the
    /// expansion materialised), one nested past [`Bounds::word_depth`] inside another
    /// arithmetic expansion ([`Self::arithmetic_depth`]), one that does not parse, one this
    /// module does not evaluate, or one whose arithmetic has no answer (a division by zero, an
    /// overflow).
    fn expand_arithmetic(&mut self, text: &str) -> Option<String> {
        if !self.works_over_a_tree() {
            return None;
        }
        // The text AS WRITTEN is read under the bound a parse is given before anything is
        // expanded, so an expression that nests past it costs no recursion at all.
        if !within_parse_bounds(text, &self.config.bounds)
            || self.arithmetic_depth >= self.config.bounds.word_depth
        {
            return None;
        }
        // Resolving one is a level of NESTING of its own: the expression's own text is
        // expanded as a word, and an `$((…))` inside it is resolved here again — which is the
        // recursion this count bounds, since each of those words is given the word budget
        // afresh.
        self.arithmetic_depth = self.arithmetic_depth.saturating_add(1);
        let value = self.arithmetic_value(text);
        self.arithmetic_depth = self.arithmetic_depth.saturating_sub(1);
        value
    }

    /// [`Self::expand_arithmetic`] once its bounds are spent: the expression's own expansions
    /// resolved, then parsed and evaluated.
    fn arithmetic_value(&mut self, text: &str) -> Option<String> {
        let resolved = self.expand_word(text).unwrap_or_else(|| text.to_string());
        // The expansion above can have MATERIALISED text far longer and far more deeply
        // nested than the line itself — a variable's value expands inside the expression —
        // so the same bound a line is read under is applied to it as well: a parser costs a
        // level of recursion per nested group, and that recursion is what this keeps in range.
        if !within_parse_bounds(&resolved, &self.config.bounds) {
            return None;
        }
        let expression = ::brush_parser::arithmetic::parse(&resolved).ok()?;
        let value =
            posix_shell_arithmetic::evaluate(&expression, MOST_ARITHMETIC_DEPTH, self)?;
        Some(value.to_string())
    }

    /// What ONE parameter expansion contributes to the word carrying it: the fields of it, for
    /// the expansion that is about the program's own OPERANDS, and the value of it for every
    /// other form ([`Self::expand_parameter`]).
    ///
    /// `$@` is "the positional parameters, starting from one, initially producing one field for
    /// each" (POSIX, Special Parameters), so each operand is a field of its own whatever blanks,
    /// quotes or metacharacters it carries — which is how a program a command line starts
    /// receives exactly the operands its caller was given, and how `"$@"` of a program given
    /// none expands to no field at all. `$*` is the operands joined, which is the other form and
    /// is resolved as a value.
    fn expand_parameter_addition(
        &mut self,
        parameter: &::brush_parser::word::ParameterExpr,
    ) -> Option<Addition> {
        if let ::brush_parser::word::ParameterExpr::Parameter {
            parameter:
                ::brush_parser::word::Parameter::Special(
                    ::brush_parser::word::SpecialParameter::AllPositionalParameters {
                        concatenate: false,
                    },
                ),
            indirect: false,
        } = parameter
        {
            // The operands, which are the positional parameters after the name the program
            // was invoked under.
            return Some(Addition::Operands(
                self.positional.iter().skip(1).cloned().collect(),
            ));
        }
        Some(Addition::Text(self.expand_parameter(parameter)?))
    }

    /// The value a parameter expansion resolves to in this session.
    ///
    /// The plain form (`$NAME`, `${NAME}`) is the variable's value, empty when the session
    /// holds none, and the default-value form (`${NAME:-WORD}`) is that value or the default
    /// the expansion names. A POSITIONAL parameter (`$1`, `${11}`) is the operand the program
    /// was given at that position ([`Self::with_arguments`]), and the special parameters a
    /// program reads its own operands through are the three that are about them: `$#` is how
    /// many it was given, `$*` is those operands joined by one space, and `$@` is resolved
    /// before this as the fields it is ([`Self::expand_parameter_addition`]) — the value read
    /// here for it is the same joining, which is what a context that takes no field reads.
    /// `$?` is resolved beside them — "the
    /// decimal exit status of the most recent pipeline", which is how a script reads whether
    /// the command before it succeeded. The forms that COMPUTE from the value a variable holds —
    /// its length, and the value with a prefix or a suffix matching a pattern removed — are this
    /// workspace's one reading of them ([`crate::posix_shell_parameter_expansion`]); every other
    /// form — a substring, a replacement, an indirection, another special parameter — is one
    /// this session does not resolve.
    ///
    /// While [`ShellOption::NoUnset`] is on, the plain form of a variable this session holds
    /// NONE of is an error instead: "the shell shall write a message to standard error …
    /// and … exit", which is the diagnostic ([`PARAMETER_NOT_SET`]) and the non-zero status
    /// the program then ends on. The default-value form names what to use for an unset
    /// variable, so it is not one.
    fn expand_parameter(
        &mut self,
        parameter: &::brush_parser::word::ParameterExpr,
    ) -> Option<String> {
        match parameter {
            ::brush_parser::word::ParameterExpr::Parameter {
                parameter: ::brush_parser::word::Parameter::Named(name),
                indirect: false,
            } => match self.variable(name) {
                Some(value) => Some(value.to_string()),
                None if self.options.nounset => {
                    let name = name.clone();
                    self.refuse_unset_parameter(&name);
                    None
                }
                None => Some(String::new()),
            },
            // `$0` is the name the program was invoked under and `$1` onwards are its
            // operands, which is how a script reads what it was called with.
            ::brush_parser::word::ParameterExpr::Parameter {
                parameter: ::brush_parser::word::Parameter::Positional(position),
                indirect: false,
            } => Some(self.positional_parameter(*position)),
            ::brush_parser::word::ParameterExpr::Parameter {
                parameter: ::brush_parser::word::Parameter::Special(special),
                indirect: false,
            } => self.special_parameter(special),
            ::brush_parser::word::ParameterExpr::UseDefaultValues {
                parameter: ::brush_parser::word::Parameter::Named(name),
                indirect: false,
                default_value,
                ..
            } => {
                let held = self.variable(name).unwrap_or_default();
                if held.is_empty() {
                    Some(default_value.clone().unwrap_or_default())
                } else {
                    Some(held.to_string())
                }
            }
            // The forms that compute from the value a variable holds, read by this workspace's
            // one reading of them — so a program's own arithmetic over its text is performed
            // here the same way the other session of this workspace performs it.
            other => crate::posix_shell_parameter_expansion::computed(other, |name| {
                self.variable(name).map(str::to_string)
            }),
        }
    }

    /// The operand at `position` of what this program was invoked with, empty for a position
    /// it was given nothing at — which is what an unset parameter expands to.
    fn positional_parameter(&self, position: u32) -> String {
        self.positional
            .get(position as usize)
            .cloned()
            .unwrap_or_default()
    }

    /// The value of one of the SPECIAL parameters that are about the program's own operands or
    /// about what this session has done, and `None` for every other one — a parameter this
    /// session does not resolve, so the command carrying it is not run.
    ///
    /// `$#` is "the number of positional parameters", which is the operands and not the name
    /// the program was invoked under; `$*` is those operands joined by one space, and so is the
    /// value read here for `$@`, whose own expansion into FIELDS happens before this
    /// ([`Self::expand_parameter_addition`]); and `$?` is "the decimal exit status
    /// of the most recent pipeline" this session performed.
    fn special_parameter(
        &self,
        special: &::brush_parser::word::SpecialParameter,
    ) -> Option<String> {
        match special {
            ::brush_parser::word::SpecialParameter::PositionalParameterCount => {
                Some(self.positional.len().saturating_sub(1).to_string())
            }
            ::brush_parser::word::SpecialParameter::AllPositionalParameters { .. } => {
                Some(self.positional.iter().skip(1).cloned().collect::<Vec<_>>().join(" "))
            }
            ::brush_parser::word::SpecialParameter::ShellName => {
                Some(self.positional.first().cloned().unwrap_or_default())
            }
            ::brush_parser::word::SpecialParameter::LastExitStatus => {
                Some(self.last_status.to_string())
            }
            _ => None,
        }
    }

    /// Report the expansion of the unset variable `name` and END the program, which is what a
    /// non-interactive shell does for one while [`ShellOption::NoUnset`] is on.
    ///
    /// The diagnostic goes to standard error — where this session keeps it for the caller
    /// that reports that stream — and the status the program ends on is the failure a shell
    /// exits with for it.
    fn refuse_unset_parameter(&mut self, name: &str) {
        let _ = self.write_stderr(
            &format!("{SHELL_NAME}: {name}: {PARAMETER_NOT_SET}\n"),
            &Redirections::default(),
        );
        if self.exit_status.is_none() {
            self.exit_status = Some(self.config.statuses.failure);
        }
    }
}

/// The variables an arithmetic expansion of this session reads and assigns: the session's
/// own, under the session's own bounds — an assignment the session will not take (it is at
/// [`Bounds::session_bytes`] or [`Bounds::session_variables`]) is one the expansion could
/// not perform.
impl ArithmeticVariables for ShellSession {
    fn arithmetic_value(&self, name: &str) -> Option<String> {
        self.variable(name).map(str::to_string)
    }

    fn set_arithmetic_value(&mut self, name: &str, value: i64) -> bool {
        self.set_variable(name.to_string(), value.to_string())
    }
}

/// The characters a backslash still escapes INSIDE double quotes: a backslash "shall retain
/// its special meaning as an escape character … only when followed by one of" these, or by a
/// newline (POSIX, "Double-Quotes"). Before any other character it is a character of the word
/// itself and stays in it.
pub const DOUBLE_QUOTED_ESCAPES: [&str; 4] = ["$", "`", "\"", "\\"];

/// What a BACKSLASH escape in a word preserves, with `quoted` saying whether the escape stands
/// inside a double-quoted sequence.
///
/// "A backslash that is not quoted shall preserve the literal value of the following
/// character" (POSIX, "Escape Character"), so the backslash goes and the character stays —
/// which is what makes a word a maintained quoter wrote (the single quote written as a quoted
/// escape between two quoted runs, the form every POSIX quoter writes one as) read back as
/// exactly the word it quoted. The one exception is a backslash before a newline, which is a
/// line continuation and preserves nothing. Inside double quotes only the characters that are
/// still special there are escaped ([`DOUBLE_QUOTED_ESCAPES`]).
///
/// `pub` because it is the reading of an escape for every service that performs caller-supplied
/// shell text, not this session's alone: the Amazon ECS container shell
/// (`service-com-amazonaws-ecs-amazonec2containerservicev20141113`, `state::container_shell`)
/// still carries its own copy of the same reading, which PREDATES this one and is to be
/// MIGRATED onto this in the change that owns that service — exactly as
/// [`crate::catalog_table_rows`] records for the readings it gathered. Nothing NEW should
/// restate it.
#[must_use]
pub fn escaped(text: &str, quoted: bool) -> String {
    let preserved = text.strip_prefix('\\').unwrap_or(text);
    if preserved == "\n" {
        return String::new();
    }
    if quoted && !DOUBLE_QUOTED_ESCAPES.contains(&preserved) {
        return format!("\\{preserved}");
    }
    preserved.to_string()
}

/// What the `test` utility (and its `[ ... ]` spelling) answers for the questions that are
/// about VALUES alone — the whole of the utility that needs nothing but its arguments — or
/// `None` for a form this does not answer, which includes every question about a file.
///
/// POSIX's `test` "evaluate[s] expression" and answers it as a status, and these are the
/// primaries whose answer is a property of the words themselves: an expression of no
/// arguments is false, one of a single argument is true when that argument is not the empty
/// string, `-z`/`-n` ask whether a string is empty or not, `=`/`!=` compare two strings, and
/// `-eq`/`-ne`/`-lt`/`-le`/`-gt`/`-ge` compare two integers (`==` is the equality spelling
/// bash also takes). A primary about a FILE (`-e`, `-f`, `-d`, `-s`, `-r`, `-w`) is a
/// question about a tree, so it is the caller's to answer where it holds one and unanswerable
/// — `None` — where it holds none.
///
/// Shared because the reading is the same wherever the utility is performed: a session with
/// a tree of its own answers the file primaries itself and falls back to this
/// ([`ShellSession::test_answer`]), and a session with no tree at all has only these.
pub fn value_test_answer(arguments: &[String]) -> Option<bool> {
    match arguments {
        [] => Some(false),
        [value] => Some(!value.is_empty()),
        [operator, value] => match operator.as_str() {
            "-z" => Some(value.is_empty()),
            "-n" => Some(!value.is_empty()),
            _ => None,
        },
        [left, operator, right] => match operator.as_str() {
            "=" | "==" => Some(left == right),
            "!=" => Some(left != right),
            "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                let left = left.trim().parse::<i64>().ok()?;
                let right = right.trim().parse::<i64>().ok()?;
                Some(match operator.as_str() {
                    "-eq" => left == right,
                    "-ne" => left != right,
                    "-lt" => left < right,
                    "-le" => left <= right,
                    "-gt" => left > right,
                    _ => left >= right,
                })
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests;

/// The UTILITIES this session performs itself ([`BUILT_IN_COMMANDS`], [`VOLUME_COMMANDS`] and
/// the text filters), each over this session's own streams and its own tree — moved out of
/// this file so each one stays inside this project's own length limit; the commands themselves
/// are unchanged, and [`ShellSession::run_built_in`] is still what dispatches to them.
mod utilities;
/// The ONE TREE this session works over, as the session reaches it: resolving a path a program
/// named, reading and writing a file of it, and the questions about what it holds — moved out
/// of this file for the reason above; the paths, the bounds and the failures are unchanged.
mod tree;
