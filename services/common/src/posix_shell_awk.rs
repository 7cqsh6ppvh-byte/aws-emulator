// SPDX-License-Identifier: CC0-1.0

//! The `awk` utility a shell session performs: the PATTERN-ACTION LANGUAGE its program is
//! written in, run over one input.
//!
//! # The rule this module implements
//!
//! "The awk utility shall execute programs written in the awk programming language, which is
//! specialized for textual data manipulation" (POSIX, `awk`), and every image a command line of
//! this emulator runs on — a cluster node, a managed node, a build container — ships it beside
//! the other text utilities ([`crate::posix_shell_text_filters`]). So a command line that
//! invokes it is one that image really performs, and what it writes follows from its program and
//! from the bytes of its input and from nothing else: `awk '{print $1}'` writes the first field
//! of each record, `awk -F, '$2 > 10 {n++} END {print n}'` writes what it counted.
//!
//! The program is read and run by a maintained POSIX awk implementation (the `awk` crate's own
//! lexer, parser and interpreter) rather than by a pattern-action evaluator written here: the
//! language is a language, so what a caller's program MEANS is decided by an implementation of
//! it.
//!
//! # What a program may be, and what one run can therefore cost
//!
//! The implementation has no step hook, no allocation seam and no way to be interrupted, and a
//! thread of this process cannot be stopped from outside it. A bound that only watches such a
//! run is therefore no bound at all — so what is bounded here is the PROGRAM: this module runs
//! the forms whose whole work follows from the program's own text and the bytes of its input,
//! and nothing else. The catalogue is an ALLOW-LIST ([`allowed_statement`],
//! [`allowed_expression`], [`ALLOWED_FUNCTIONS`]), so a form it does not name — however the
//! language spells it, and whatever a later release of the implementation adds — is not run:
//! [`performed`] answers `None`, which the session reports as a command it could not run and the
//! step then reports as work that was not run. Nothing a caller can write makes the list longer.
//!
//! What the list leaves out, and why:
//!
//! * the ITERATION forms (`while`, `do … while`, `for`, `for (… in …)`) and any FUNCTION of the
//!   program's own, so the statements one record costs are the statements the program is written
//!   with — a program with neither cannot repeat anything the input does not, so it cannot
//!   diverge, and the only repetition left is the one over records, which the input bounds;
//! * every construct that reaches outside the program — `system()`, a `print`/`printf`
//!   redirected to a file or piped to a command, a `getline` from a file or a command, and the
//!   `ARGV`/`ARGC`/`ENVIRON` arrays, through which a program chooses a file for the interpreter
//!   to open or reads the environment of this process;
//! * every way of building a value LONGER than the values it was given — a concatenation
//!   standing anywhere in a value that is STORED, however it is handed on (so no name can
//!   accumulate), the functions whose result is not bounded by their arguments (`sprintf`,
//!   `sub`, `gsub`), and a `printf` field width that is taken from a value or wider than
//!   [`MAX_FORMAT_FIELD`]. A concatenation is run where its result is WRITTEN, which the output
//!   ceiling bounds;
//! * every way of holding MORE than one value under a name: an array of the program is where a
//!   value outlives the record that built it once per KEY, and the keys come from the input, so
//!   a write to one — a `split` of a value into one among them — is not a form this utility
//!   runs; a name holds ONE value, bounded by the longest value there is;
//! * every way of resizing the RECORD, or of changing how the run itself works, rather than
//!   holding a value: a write to a field the program's own text does not state, or further than
//!   [`MAX_FIELD_INDEX`], and a write to one of the LANGUAGE's own variables other than the four
//!   that hold the text they are given — wherever it is written, a `-v` option included
//!   ([`allowed_target`], [`assignable`]) — because the field count, and the format every number
//!   is rendered through, are not the length of anything the program was given.
//!
//! So the whole of one run is bounded by the sizes this module states: at most
//! [`MAX_PROGRAM_NODES`] of the program's own parts are evaluated per record, each over values
//! no longer than the longest there is — a record of the input ([`MAX_INPUT_BYTES`]), a literal
//! of the program ([`MAX_PROGRAM_BYTES`]) or a value the invocation assigned
//! ([`MAX_ASSIGNED_BYTES`]) — and the names of the program hold one such value each, so what one
//! run can be holding is at most `MAX_PROGRAM_NODES × MAX_INPUT_BYTES` bytes however many
//! records it reads, and what it writes is at most [`MAX_OUTPUT_BYTES`]. Each of those ceilings
//! lives in host code no program reaches, and each is applied BEFORE the interpreter is built:
//! the program's text ([`MAX_PROGRAM_BYTES`], which is also what bounds the depth of the parse,
//! since a level of it costs at least one byte of text), its parts ([`MAX_PROGRAM_NODES`]), its
//! input ([`MAX_INPUT_BYTES`]) and what the invocation assigns ([`MAX_ASSIGNED_BYTES`]).
//!
//! Two ceilings stand behind those as the run goes, for the unforeseen rather than the foreseen:
//! the DEADLINE ([`RUN_DEADLINE`]), read where the interpreter reads its next record and where
//! it writes, and the ceiling on what it may write ([`MAX_OUTPUT_BYTES`]) — the interpreter
//! reports a refused read or write as the end of the run, which is how either reaches a program
//! that is still running. The run is performed on a thread of its own, sized for the parse's
//! depth, and a run still going past that deadline is given up on ([`RUN_ABANDON_GRACE`]) rather
//! than answered with a status nothing produced; such a run is COUNTED until its thread ends,
//! and past [`MAX_ABANDONED_RUNS`] of them no program is run at all. A run that PANICKED has
//! ended too, so it is answered as an invocation this utility performs nothing of and the count
//! it held is given back: one caller's program cannot cost a later one the utility.
//!
//! The host facts the implementation itself reads are the two it needs to RENDER a time — the
//! locale a month or a day name is written in, and the zone abbreviation of this host — and
//! whether the process's own output is a terminal, which decides nothing here because both of
//! the run's streams are the ones handed to it below. No byte of a caller's program or of its
//! input reaches any of them.

use ::std::io::{BufRead, Cursor, Read, Write};
use ::std::sync::atomic::{AtomicUsize, Ordering};
use ::std::sync::{Arc, Mutex};
use ::std::time::{Duration, Instant};

use ::awk::ast::{Expr, Pattern, Program, Rule, Stmt};

/// The name a command line invokes this utility by.
pub const AWK_COMMAND: &str = "awk";

/// How many bytes of PROGRAM text one invocation may carry.
///
/// CHOSEN: far above the programs a command line is written with, which are counted in tens of
/// bytes. It is also what bounds the DEPTH of the parse — a level of the grammar costs at least
/// one byte of text, so no program inside this size can descend further than this many levels —
/// and the stack the run is performed on is sized for that ([`RUN_STACK_BYTES`]).
const MAX_PROGRAM_BYTES: usize = 4 * 1024;

/// How many PARTS of the program — statements, expressions, the operands of each — one
/// invocation may carry ([`allowed_statement`] counts them as it reads them).
///
/// CHOSEN, and the second half of what bounds one run: with no iteration form and no function of
/// its own, a program evaluates at most this many of its parts per record, and joins at most
/// this many values into one it writes.
const MAX_PROGRAM_NODES: usize = 256;

/// The stack one run is performed on, sized for [`MAX_PROGRAM_BYTES`] levels of the parse and of
/// the walks over its tree with room to spare, because a stack a walk runs out of is not a bound
/// a run can report.
const RUN_STACK_BYTES: usize = 32 * 1024 * 1024;

/// How many bytes of INPUT one run may read. CHOSEN: above what a session's own files and
/// pipelines carry ([`crate::posix_shell_session`] keeps a bounded amount of what a command
/// wrote), and bounded because it is the other factor in what one run costs.
const MAX_INPUT_BYTES: usize = 64 * 1024;

/// How many bytes one run may WRITE, on each of its two streams. CHOSEN: above what a session
/// keeps of what a command wrote, and the ceiling a program that writes without end meets.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// How many bytes a value the INVOCATION assigns may carry: each `-v name=value` and the `-F`
/// separator. CHOSEN: far above a separator or a prefix a command line passes a program, and
/// bounded because such a value is one a name of the program then holds.
const MAX_ASSIGNED_BYTES: usize = 1024;

/// The widest field a `printf` FORMAT may ask for. CHOSEN: wider than any column a report is
/// laid out in, and bounded because a field width is a multiplier on what one conversion writes.
const MAX_FORMAT_FIELD: usize = 1024;

/// How many digits a field width or a precision of such a format may be written with: enough for
/// [`MAX_FORMAT_FIELD`], so a run of digits no number can hold is answered as the width past
/// that ceiling it is rather than as one nothing read.
const MAX_FORMAT_DIGITS: usize = 4;

/// The furthest FIELD of the record a program may write to, and so how many fields a write of
/// one resizes the record to hold at most. CHOSEN: far above the columns a record of a report or
/// a listing carries.
const MAX_FIELD_INDEX: f64 = 128.0;

/// The variables the LANGUAGE itself owns rather than the program: POSIX's own (`ARGC`, `ARGV`,
/// `CONVFMT`, `ENVIRON`, `FILENAME`, `FNR`, `FS`, `NF`, `NR`, `OFMT`, `OFS`, `ORS`, `RLENGTH`,
/// `RS`, `RSTART` and `SUBSEP`) beside the two this implementation adds. Setting one of them
/// changes how the RUN itself works rather than holding a value, so only the ones below may be
/// set at all.
const LANGUAGE_VARIABLES: [&str; 18] = [
    "ARGC",
    "ARGIND",
    "ARGV",
    "CONVFMT",
    "ENVIRON",
    "FILENAME",
    "FNR",
    "FS",
    "IGNORECASE",
    "NF",
    "NR",
    "OFMT",
    "OFS",
    "ORS",
    "RLENGTH",
    "RS",
    "RSTART",
    "SUBSEP",
];

/// The variables of [`LANGUAGE_VARIABLES`] a program or an invocation may SET: the four that
/// hold the TEXT they are given — the field separator, the two output separators and the
/// subscript separator — so each is bounded by the value it was handed.
///
/// Every other one is left out: `NF` resizes the record, `CONVFMT` and `OFMT` are the formats
/// every number is rendered through (a width in one of them is a multiplier no `printf` format
/// of the program carries, so none of the ceilings here would see it), `ARGV`/`ARGC` choose a
/// file for the interpreter to open, `ENVIRON` is this process's environment, and the rest are
/// what the run REPORTS about itself (the record counts, the match positions, the file name).
const ASSIGNABLE_LANGUAGE_VARIABLES: [&str; 4] = ["FS", "OFS", "ORS", "SUBSEP"];

/// How long one run may take. CHOSEN: a bound on what one command of a command line costs, far
/// above the time a run inside the sizes above takes.
const RUN_DEADLINE: Duration = Duration::from_secs(2);

/// How long after its deadline a run is still waited for, so a run that ended right at its
/// bound is still read rather than being reported as one that did not finish.
const RUN_ABANDON_GRACE: Duration = Duration::from_millis(500);

/// How many abandoned runs this process carries at once before no further program is run.
/// CHOSEN: a run inside the sizes above cannot diverge, so this is the ceiling on the
/// unforeseen; the count is released when the run's own thread ends.
const MAX_ABANDONED_RUNS: usize = 2;

/// The runs that passed their deadline and are still going ([`MAX_ABANDONED_RUNS`]).
static ABANDONED_RUNS: AtomicUsize = AtomicUsize::new(0);

/// The names of the language's own arrays through which a program would reach THIS PROCESS: the
/// operand list (whose entries the interpreter opens as files) and the environment of the
/// process. A program naming one of them is not run.
const UNREACHED_NAMES: [&str; 3] = ["ARGV", "ARGC", "ENVIRON"];

/// The FUNCTIONS of the language a program may call: the ones whose result is bounded by the
/// values they are given, which reach nothing outside the run, and which write nothing of their
/// own.
///
/// SOURCE: POSIX's `awk` — the string functions `index`, `length`, `substr`, `tolower` and
/// `toupper`, the arithmetic functions `atan2`, `cos`, `exp`, `int`, `log`, `rand`, `sin`, `sqrt`
/// and `srand`, the matching function `match`, and the time functions `systime`, `mktime` and
/// `strftime` (which write a time in the format they are given).
///
/// Every other function of the language is left out, each for a reason this module's header
/// states: `system` runs a command of this host, `getline` reads a file or a command of it,
/// `sprintf`, `sub` and `gsub` build a value whose length does not follow from the values they
/// were given, and `split` WRITES what it was given into an array of the program, which is the
/// one place a value outlives the record it came from.
const ALLOWED_FUNCTIONS: [&str; 17] = [
    "index",
    "length",
    "substr",
    "tolower",
    "toupper",
    "atan2",
    "cos",
    "exp",
    "int",
    "log",
    "rand",
    "sin",
    "sqrt",
    "srand",
    "match",
    "systime",
    "mktime",
];

/// `strftime`, the one of [`ALLOWED_FUNCTIONS`] whose result is bounded by its FORMAT rather than
/// by a value, and so is checked the way a `printf` format is.
const TIME_FORMAT_FUNCTION: &str = "strftime";

/// The status this utility exits with when its program could not be read: "if an error occurs …
/// the awk utility shall exit with a non-zero status" — the status awk reports a program it
/// could not run with.
const PROGRAM_FAILED: i32 = 2;

/// ONE invocation of the utility, as the words of a command line wrote it.
///
/// `awk [-F ERE] [-v assignment]… program [operand…]` and the `-f progfile` form of it, which
/// carries the program in a FILE of the session's tree instead of in a word.
#[derive(Debug, Clone)]
pub struct AwkInvocation {
    /// The program, where it was written as a word.
    program: Option<String>,
    /// The file the program is read out of, where the invocation named one (`-f`).
    program_file: Option<String>,
    /// What `-F` set the field separator to.
    field_separator: Option<String>,
    /// The `-v name=value` assignments, in the order they were written: they are in force
    /// before the program's `BEGIN` runs, which is what distinguishes them from the assignment
    /// an OPERAND makes (one this utility performs nothing of).
    assignments: Vec<(String, String)>,
    /// The one file operand, where the invocation named one; every other invocation reads
    /// standard input.
    input_file: Option<String>,
}

/// What one run of the utility came to: the status it exited with and what it wrote on each of
/// its two streams.
#[derive(Debug, Clone)]
pub struct AwkRun {
    pub status: i32,
    pub output: String,
    pub errors: String,
}

impl AwkInvocation {
    /// The invocation `arguments` are, and `None` for a form this utility performs nothing of —
    /// an option it does not take, no program at all, or more than one file operand.
    #[must_use]
    pub fn read(arguments: &[String]) -> Option<Self> {
        let mut invocation = Self {
            program: None,
            program_file: None,
            field_separator: None,
            assignments: Vec::new(),
            input_file: None,
        };
        let mut words = arguments.iter();
        let mut operands: Vec<String> = Vec::new();
        while let Some(word) = words.next() {
            if invocation.program.is_some() || invocation.program_file.is_some() {
                // Past the program every word is an operand, however it is spelled.
                operands.push(word.clone());
                continue;
            }
            match word.as_str() {
                "--" => {
                    if let Some(program) = words.next() {
                        invocation.program = Some(program.clone());
                    }
                    continue;
                }
                _ if !word.starts_with('-') || word == "-" => {
                    invocation.program = Some(word.clone());
                    continue;
                }
                _ => {}
            }
            // `-F ERE`, `-v assignment` and `-f progfile`, in either spelling an option takes
            // its value in: joined to the option, or as the next word.
            let separator = crate::posix_shell_session::program_option_value(
                word,
                &mut words,
                &["-F", "--field-separator"],
            );
            if let Some(value) = separator {
                invocation.field_separator = Some(value?);
                continue;
            }
            if let Some(value) =
                crate::posix_shell_session::program_option_value(word, &mut words, &["-v"])
            {
                let assignment = value?;
                let (name, value) = assignment.split_once('=')?;
                if !assignable(name) {
                    return None;
                }
                invocation
                    .assignments
                    .push((name.to_string(), value.to_string()));
                continue;
            }
            if let Some(value) = crate::posix_shell_session::program_option_value(
                word,
                &mut words,
                &["-f", "--file"],
            ) {
                // One program file: a second one would be another program altogether.
                if invocation.program_file.is_some() {
                    return None;
                }
                invocation.program_file = Some(value?);
                continue;
            }
            // An option this utility does not take changes what it does, so the invocation is
            // not this one.
            return None;
        }
        for operand in operands {
            // "An operand that begins with an underscore or alphabetic character … shall specify
            // a variable assignment rather than a pathname", and such an assignment "shall occur
            // just prior to [the operand] being processed" — after `BEGIN`, unlike a `-v` one.
            // That instant is not one this utility performs, so an invocation carrying such an
            // operand is not this invocation rather than one whose assignment stands too early.
            match operand.split_once('=') {
                Some((name, _)) if assignable(name) => return None,
                _ => {
                    if invocation.input_file.is_some() {
                        return None;
                    }
                    invocation.input_file = Some(operand);
                }
            }
        }
        (invocation.program.is_some() || invocation.program_file.is_some()).then_some(invocation)
    }

    /// The file the program is read out of, where the invocation named one.
    #[must_use]
    pub fn program_file(&self) -> Option<&str> {
        self.program_file.as_deref()
    }

    /// The file the input is read out of, where the invocation named one; every other
    /// invocation reads standard input.
    #[must_use]
    pub fn input_file(&self) -> Option<&str> {
        self.input_file.as_deref()
    }

    /// The program this invocation runs, where it was written as a word.
    #[must_use]
    pub fn program(&self) -> Option<&str> {
        self.program.as_deref()
    }
}

/// Whether `name` is a name a `-v` option may assign: the language's own identifier, a name of
/// the PROGRAM's rather than one the language owns ([`assignable_name`], which is what also
/// decides the places the program itself writes), and not one of the arrays through which a
/// program would reach this process.
fn assignable(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && name
            .chars()
            .all(|letter| letter == '_' || letter.is_ascii_alphanumeric())
        && !UNREACHED_NAMES.contains(&name)
        && assignable_name(name)
}

/// Whether `name` is a name a value may be STORED under, wherever the store is written — a `-v`
/// option, an operand, or an assignment of the program: a name of the program's own, or one of
/// the language's that holds the text it is given ([`ASSIGNABLE_LANGUAGE_VARIABLES`]).
fn assignable_name(name: &str) -> bool {
    !LANGUAGE_VARIABLES.contains(&name) || ASSIGNABLE_LANGUAGE_VARIABLES.contains(&name)
}

/// What `invocation`'s program came to over `input`, and `None` for a program this utility
/// performs nothing of: one past the sizes this module states, one carrying a form the
/// allow-list does not name, or one given up on (this module's header).
///
/// `program` is the program's text — the word the invocation carried, or what the file it named
/// holds, which is the session's to read.
#[must_use]
pub fn performed(invocation: &AwkInvocation, program: &str, input: &str) -> Option<AwkRun> {
    if program.len() > MAX_PROGRAM_BYTES || input.len() > MAX_INPUT_BYTES {
        return None;
    }
    // The values the INVOCATION assigns are values a name of the program then holds, so they are
    // held to a size of their own.
    let assigned = invocation
        .field_separator
        .iter()
        .map(String::len)
        .chain(
            invocation
                .assignments
                .iter()
                .map(|(name, value)| name.len().saturating_add(value.len())),
        )
        .max()
        .unwrap_or_default();
    if assigned > MAX_ASSIGNED_BYTES {
        return None;
    }
    if ABANDONED_RUNS.load(Ordering::SeqCst) >= MAX_ABANDONED_RUNS {
        return None;
    }
    performed_on_a_thread(invocation, program, input)
}

/// Read, screen and run the program on a THREAD of its own — sized for the depth the program's
/// own text allows the parse, which is why the parse happens there too — and answer what it came
/// to, giving up on a run still going past its deadline (this module's header).
fn performed_on_a_thread(
    invocation: &AwkInvocation,
    program: &str,
    input: &str,
) -> Option<AwkRun> {
    let program = program.to_string();
    let input = input.to_string();
    let separator = invocation.field_separator.clone();
    let assignments = invocation.assignments.clone();
    let shared = Arc::new(Mutex::new(Shared::default()));
    let written = Arc::clone(&shared);
    let deadline = Instant::now() + RUN_DEADLINE;
    let (sender, receiver) = ::std::sync::mpsc::channel();
    let spawned = ::std::thread::Builder::new()
        .name(AWK_COMMAND.to_string())
        .stack_size(RUN_STACK_BYTES)
        .spawn(move || {
            // A PANIC of the implementation on some program is answered as an invocation this
            // utility performs nothing of: the run has still ended, so its answer is recorded
            // and the count a caller took is given back here — one caller's program cannot cost
            // a later one the utility by leaving a slot held for a thread that is already gone.
            let answer = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {
                answered(
                    &program,
                    &input,
                    separator.as_deref(),
                    &assignments,
                    &written,
                    deadline,
                )
            }))
            .unwrap_or(RunAnswer::NotPerformed);
            // The run has ENDED, so a caller that gave up on it stops counting it: the count and
            // the end are read and written under the one guard, so a run that ended while its
            // caller was giving up on it is counted by neither of them twice, and the count a
            // caller took is given back here however long the run took.
            let mut held = locked(&written);
            held.answer = Some(answer);
            if ::std::mem::take(&mut held.counted) {
                ABANDONED_RUNS.fetch_sub(1, Ordering::SeqCst);
            }
            drop(held);
            let _ = sender.send(());
        });
    if spawned.is_err() {
        return None;
    }
    let waited = RUN_DEADLINE.saturating_add(RUN_ABANDON_GRACE);
    let _ = receiver.recv_timeout(waited);
    let mut held = locked(&shared);
    match held.answer {
        Some(RunAnswer::Status(status)) => Some(AwkRun {
            status,
            output: held.output.clone(),
            errors: held.errors.clone(),
        }),
        // A form the allow-list does not name: the invocation is one this utility performs
        // nothing of.
        Some(RunAnswer::NotPerformed) => None,
        // Or the run was given up on: it is COUNTED until its thread ends, and the invocation is
        // answered as one that did not finish rather than with a status nothing produced.
        None => {
            held.counted = true;
            ABANDONED_RUNS.fetch_add(1, Ordering::SeqCst);
            None
        }
    }
}

/// What the run came to, once it has: the status the program exited with, or that the program
/// was not one this utility runs.
#[derive(Debug, Clone, Copy)]
enum RunAnswer {
    NotPerformed,
    Status(i32),
}

/// What one run has come to so far: what it wrote on each of its two streams, what it came to
/// once it has ended, and whether a caller that gave up on it is counting it
/// ([`ABANDONED_RUNS`]).
#[derive(Debug, Default)]
struct Shared {
    output: String,
    errors: String,
    answer: Option<RunAnswer>,
    counted: bool,
}

/// `shared` as this thread may read it, recovering a guard a panicking run left poisoned.
fn locked(shared: &Arc<Mutex<Shared>>) -> ::std::sync::MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(::std::sync::PoisonError::into_inner)
}

/// Read the program, screen it against the allow-list, and run what it is: the whole of one
/// run, performed on the thread [`performed_on_a_thread`] gave it.
///
/// The interpreter is given the input as its standard input and NO operand, so the one place it
/// reads from is the text handed in here: `ARGV` carries no file name, which is what it would
/// otherwise open.
fn answered(
    program: &str,
    input: &str,
    separator: Option<&str>,
    assignments: &[(String, String)],
    written: &Arc<Mutex<Shared>>,
    deadline: Instant,
) -> RunAnswer {
    let (functions, Program::Rules(rules)) = match ::awk::parser::parse_full(program) {
        Ok(read) => read,
        // A program the language's own parser rejects is a program this utility RAN and
        // reported on: the diagnostic is the parser's and the status is awk's own.
        Err(diagnostic) => {
            locked(written)
                .errors
                .push_str(&format!("{AWK_COMMAND}: {diagnostic}\n"));
            return RunAnswer::Status(PROGRAM_FAILED);
        }
    };
    // A function of the program's own is a form the allow-list does not name, so a program that
    // defines one is not run at all.
    let mut parts = MAX_PROGRAM_NODES;
    if !functions.is_empty() || !rules.iter().all(|rule| allowed_rule(rule, &mut parts)) {
        return RunAnswer::NotPerformed;
    }
    let mut interpreter = ::awk::Interp::new(Vec::new(), rules);
    // No operand: the run reads the text below and opens nothing.
    interpreter.set_args(AWK_COMMAND, &[]);
    interpreter.input = Box::new(Records {
        records: Cursor::new(input.as_bytes().to_vec()),
        deadline,
    });
    interpreter.stdout = Box::new(Bounded {
        streams: Arc::clone(written),
        errors: false,
        deadline,
    });
    interpreter.stderr = Box::new(Bounded {
        streams: Arc::clone(written),
        errors: true,
        deadline,
    });
    if let Some(separator) = separator {
        interpreter.set_var("FS", ::awk::Value::str(::awk::value::unescape(separator)));
    }
    for (name, value) in assignments {
        interpreter.set_var(name, ::awk::Value::str(::awk::value::unescape(value)));
    }
    RunAnswer::Status(interpreter.run(&[]))
}

/// The INPUT of one run: the text it was handed, read a record at a time by the interpreter's
/// own main loop — which is where the run's DEADLINE is read, because that loop is the one place
/// a program that writes nothing comes back to this module.
#[derive(Debug)]
struct Records {
    records: Cursor<Vec<u8>>,
    deadline: Instant,
}

impl Read for Records {
    fn read(&mut self, bytes: &mut [u8]) -> ::std::io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(::std::io::Error::other("the program took longer than it may"));
        }
        self.records.read(bytes)
    }
}

impl BufRead for Records {
    fn fill_buf(&mut self) -> ::std::io::Result<&[u8]> {
        if Instant::now() >= self.deadline {
            return Err(::std::io::Error::other("the program took longer than it may"));
        }
        self.records.fill_buf()
    }

    fn consume(&mut self, taken: usize) {
        self.records.consume(taken);
    }
}

/// One of the run's two streams: what it writes is kept here, bounded by what one run may write
/// and by the instant the run must be done by.
///
/// A write past either is an ERROR, which is how the bound reaches a program that is still
/// running: the interpreter reports a failed write as a runtime error and the run ends.
#[derive(Debug)]
struct Bounded {
    streams: Arc<Mutex<Shared>>,
    /// Whether this is the ERROR stream rather than the output one.
    errors: bool,
    deadline: Instant,
}

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> ::std::io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(::std::io::Error::other("the program took longer than it may"));
        }
        let text = String::from_utf8_lossy(bytes);
        let mut streams = locked(&self.streams);
        let stream = if self.errors {
            &mut streams.errors
        } else {
            &mut streams.output
        };
        if stream.len().saturating_add(text.len()) > MAX_OUTPUT_BYTES {
            return Err(::std::io::Error::other("the program wrote more than it may"));
        }
        stream.push_str(&text);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> ::std::io::Result<()> {
        Ok(())
    }
}

/// Whether one RULE of the program is one this utility runs, spending a part of `parts` for each
/// part of it that it reads.
fn allowed_rule(rule: &Rule, parts: &mut usize) -> bool {
    rule.pattern
        .as_ref()
        .is_none_or(|pattern| allowed_pattern(pattern, parts))
        && rule
            .action
            .as_ref()
            .is_none_or(|action| allowed_statement(action, parts))
}

/// Whether one PATTERN is one this utility runs. A pattern is read rather than stored, so a
/// concatenation may stand in one.
fn allowed_pattern(pattern: &Pattern, parts: &mut usize) -> bool {
    match pattern {
        Pattern::Begin | Pattern::End | Pattern::Regex(_) => true,
        Pattern::Expr(expression) => allowed_expression(expression, Value::Read, parts),
        Pattern::Range(from, to) => {
            allowed_expression(from, Value::Read, parts)
                && allowed_expression(to, Value::Read, parts)
        }
    }
}

/// What the value of an expression is for: READ by the program, or STORED under a name of it.
///
/// A value that is stored is a value the program can build on, so it is where this module does
/// not run a concatenation: a name that can hold a longer value than it was given is a name that
/// can hold one longer than any ceiling here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    Read,
    Stored,
}

/// Whether one STATEMENT is one this utility runs, spending a part of `parts` for it.
///
/// Written as an exhaustive match of the language's statements, so a statement form this module
/// does not account for is a build failure here rather than a program this utility runs without
/// having read it.
fn allowed_statement(statement: &Stmt, parts: &mut usize) -> bool {
    if *parts == 0 {
        return false;
    }
    *parts -= 1;
    match statement {
        Stmt::Block(statements) => statements
            .iter()
            .all(|statement| allowed_statement(statement, parts)),
        Stmt::Expr(expression) => allowed_expression(expression, Value::Read, parts),
        Stmt::If(condition, then, otherwise) => {
            allowed_expression(condition, Value::Read, parts)
                && allowed_statement(then, parts)
                && otherwise
                    .as_ref()
                    .is_none_or(|branch| allowed_statement(branch, parts))
        }
        // The ITERATION forms, which are what lets a program repeat work the input does not
        // bound: a program carrying one is not run (this module's header).
        Stmt::While(_, _) | Stmt::DoWhile(_, _) | Stmt::For(_, _, _, _) | Stmt::ForIn(_, _, _) => {
            false
        }
        Stmt::Break | Stmt::Continue | Stmt::Next | Stmt::Nextfile | Stmt::Empty => true,
        Stmt::Exit(value) | Stmt::Return(value) => value
            .as_ref()
            .is_none_or(|value| allowed_expression(value, Value::Read, parts)),
        Stmt::Delete(array, subscript) => {
            reachable_name(array)
                && subscript
                    .as_ref()
                    .is_none_or(|one| allowed_expression(one, Value::Read, parts))
        }
        // A `print` or `printf` WRITES what it joins, which is what the output ceiling bounds; a
        // `printf` is bounded by its format as well, and one REDIRECTED to a file or piped to a
        // command writes somewhere this utility does not.
        Stmt::Print(values, redirect) => {
            redirect.is_none()
                && values
                    .iter()
                    .all(|value| allowed_expression(value, Value::Read, parts))
        }
        Stmt::Printf(values, redirect) => {
            let Some((format, rest)) = values.split_first() else {
                return false;
            };
            redirect.is_none()
                && bounded_format(format)
                && rest
                    .iter()
                    .all(|value| allowed_expression(value, Value::Read, parts))
        }
        // A `getline` of any form reads something this utility does not hand the run: the next
        // record is the main loop's to read.
        Stmt::Getline(_, _) => false,
    }
}

/// Whether one EXPRESSION is one this utility runs, spending a part of `parts` for it.
///
/// Exhaustive for the same reason [`allowed_statement`] is. `value` says whether what this
/// expression comes to is READ or STORED ([`Value`]).
fn allowed_expression(expression: &Expr, value: Value, parts: &mut usize) -> bool {
    if *parts == 0 {
        return false;
    }
    *parts -= 1;
    match expression {
        Expr::Num(_) | Expr::Str(_) | Expr::Regex(_) => true,
        Expr::Var(name) => reachable_name(name),
        // A field a program READS answers out of the record the input holds — a field past the
        // ones that record carries is the empty value, which is what the row "a field far past
        // the ones the record holds" pins — so the index it is read at is any expression.
        Expr::Field(inner) => allowed_expression(inner, Value::Read, parts),
        // The forms that WRITE what they read: the record a field of them belongs to is resized
        // to hold what they write, so where they write is read as a target.
        Expr::PostInc(inner) | Expr::PostDec(inner) | Expr::PreInc(inner) | Expr::PreDec(inner) => {
            allowed_target(inner, parts)
        }
        // The arithmetic forms: a number, whatever they are given.
        Expr::Neg(inner) | Expr::Not(inner) => allowed_expression(inner, Value::Read, parts),
        Expr::Index(array, subscript) => {
            allowed_expression(array, Value::Read, parts)
                && allowed_expression(subscript, Value::Read, parts)
        }
        Expr::Sublist(subscripts) => subscripts
            .iter()
            .all(|subscript| allowed_expression(subscript, Value::Read, parts)),
        // A plain assignment STORES what the right-hand side comes to, so that side is read
        // under [`Value::Stored`]; the compound ones store a number.
        Expr::Assign(target, stored) => {
            allowed_target(target, parts) && allowed_expression(stored, Value::Stored, parts)
        }
        Expr::PlusAssign(target, stored)
        | Expr::MinusAssign(target, stored)
        | Expr::MulAssign(target, stored)
        | Expr::DivAssign(target, stored)
        | Expr::ModAssign(target, stored)
        | Expr::PowAssign(target, stored) => {
            allowed_target(target, parts) && allowed_expression(stored, Value::Read, parts)
        }
        Expr::Add(left, right)
        | Expr::Sub(left, right)
        | Expr::Mul(left, right)
        | Expr::Div(left, right)
        | Expr::Mod(left, right)
        | Expr::Pow(left, right)
        | Expr::Lt(left, right)
        | Expr::Le(left, right)
        | Expr::Gt(left, right)
        | Expr::Ge(left, right)
        | Expr::Eq(left, right)
        | Expr::Ne(left, right)
        | Expr::Match(left, right)
        | Expr::NoMatch(left, right)
        | Expr::And(left, right)
        | Expr::Or(left, right) => {
            allowed_expression(left, Value::Read, parts)
                && allowed_expression(right, Value::Read, parts)
        }
        // A CONCATENATION is longer than the values it joins, so it is run where its result is
        // written and not where a name would keep it.
        Expr::Concat(left, right) => {
            value == Value::Read
                && allowed_expression(left, Value::Read, parts)
                && allowed_expression(right, Value::Read, parts)
        }
        Expr::Ternary(condition, then, otherwise) => {
            allowed_expression(condition, Value::Read, parts)
                && allowed_expression(then, value, parts)
                && allowed_expression(otherwise, value, parts)
        }
        Expr::Call(name, arguments) => {
            if !ALLOWED_FUNCTIONS.contains(&name.as_str()) && name.as_str() != TIME_FORMAT_FUNCTION
            {
                return false;
            }
            // The one allowed function whose result follows from a FORMAT rather than from a
            // value it was given is bounded the way a `printf` is.
            if name.as_str() == TIME_FORMAT_FUNCTION
                && !arguments.first().is_some_and(bounded_format)
            {
                return false;
            }
            // Each of these functions answers out of the values it was given, so a value of ITS
            // is stored exactly where the call's own is: a concatenation cannot be handed to one
            // of them to be stored under a name.
            arguments
                .iter()
                .all(|argument| allowed_expression(argument, value, parts))
        }
        Expr::InArray(subscript, array) => {
            allowed_expression(subscript, Value::Read, parts) && reachable_name(array)
        }
    }
}

/// Whether `name` is a name of the PROGRAM's own rather than one of the arrays through which it
/// would reach this process ([`UNREACHED_NAMES`]).
fn reachable_name(name: &str) -> bool {
    !UNREACHED_NAMES.contains(&name)
}

/// Whether a place a program WRITES is one this utility runs: a name a value may be stored under
/// ([`assignable_name`]), or a FIELD of the record the index of which the program's own text
/// states and no further than the fields a record carries ([`MAX_FIELD_INDEX`]).
///
/// Three kinds of place are left out. A field the program's text does not state, and the
/// variables of the LANGUAGE that are not among the four that hold text, are where a write
/// changes the run rather than holding a value: `$1000000000 = "x"` and `NF = 1000000000` are
/// both a record of a thousand million fields, and `OFMT = "%2000000000f"` is a width every
/// number is then rendered through — none of them the length of anything the program was given,
/// and so bounded by none of the sizes above. An ARRAY of the program is where a value outlives
/// the record that built it once per KEY, and the keys come from the input, so a write to one is
/// the one way a program could hold more than the input it was given; a name holds ONE value,
/// which is why a write to a name is bounded by the longest value there is.
fn allowed_target(target: &Expr, parts: &mut usize) -> bool {
    if *parts == 0 {
        return false;
    }
    *parts -= 1;
    match target {
        Expr::Var(name) => reachable_name(name) && assignable_name(name),
        Expr::Field(index) => matches!(
            **index,
            Expr::Num(number) if (0.0..=MAX_FIELD_INDEX).contains(&number)
        ),
        // Every other form: a place this utility does not write.
        _ => false,
    }
}

/// Whether a FORMAT is one whose rendering is bounded by the values it is given: a literal, with
/// no field width or precision taken from a value (`*`) and none wider than
/// [`MAX_FORMAT_FIELD`].
///
/// A field width is a multiplier on what one conversion writes — "the result of the conversion
/// shall be padded" to it — so a width a program can write without a value to fill it is a value
/// longer than anything it was given.
fn bounded_format(format: &Expr) -> bool {
    let Expr::Str(text) = format else {
        return false;
    };
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character != '%' {
            continue;
        }
        // The flags, the field width and the precision of ONE conversion specification, read up
        // to the conversion character itself.
        let mut field = String::new();
        while let Some(next) = characters.peek().copied() {
            match next {
                '0'..='9' => {
                    field.push(next);
                    characters.next();
                }
                '-' | '+' | ' ' | '#' | '\'' => {
                    characters.next();
                }
                // The precision follows the width, so what stood before it is read as the width
                // and the rest of the number is read as the precision.
                '.' => {
                    characters.next();
                    if !bounded_field(&field) {
                        return false;
                    }
                    field.clear();
                }
                // A width or a precision taken from a VALUE, which no text of the format bounds.
                '*' => return false,
                _ => break,
            }
        }
        if !bounded_field(&field) {
            return false;
        }
    }
    true
}

/// Whether one field WIDTH or PRECISION of such a format is inside [`MAX_FORMAT_FIELD`].
///
/// A run of digits no number of this host can hold is the widest field of all, so it is answered
/// as one past that ceiling rather than as the zero a reading of it answers nothing for.
fn bounded_field(field: &str) -> bool {
    field.is_empty()
        || (field.len() <= MAX_FORMAT_DIGITS
            && field
                .parse::<usize>()
                .ok()
                .is_some_and(|width| width <= MAX_FORMAT_FIELD))
}

#[cfg(test)]
mod tests {
    use super::{performed, AwkInvocation, AWK_COMMAND};

    /// The invocation `words` are.
    fn invocation(words: &[&str]) -> Option<AwkInvocation> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_string()).collect();
        AwkInvocation::read(&words)
    }

    /// RULE: a program of the forms this utility runs is run by the language's own
    /// implementation over the bytes of its input, so what it writes follows from the program and
    /// the input.
    ///
    /// The rows span what the rule generalises over: the fields a record is split into, the
    /// separator the split is made on, a variable set from outside the program, the phases of a
    /// program (a rule, `BEGIN`, `END`), a pattern that selects records, a function of the
    /// language, a `printf` format, and the status a program chooses.
    #[test]
    fn a_program_writes_what_it_computed_over_its_input() {
        // (case, the program's words, the input, what it writes, the status it exits with)
        let rows: [(&str, &[&str], &str, &str, i32); 12] = [
            (
                "the first field of each record",
                &["{print $1}"],
                "12  24  s3://one\n7  14  s3://two\n",
                "12\n7\n",
                0,
            ),
            (
                "a field of a record split on a separator the option named",
                &["-F", ",", "{print $2}"],
                "a,b,c\nd,e,f\n",
                "b\ne\n",
                0,
            ),
            (
                "the records counted in END",
                &["END {print NR}"],
                "one\ntwo\nthree\n",
                "3\n",
                0,
            ),
            (
                "a sum over a field",
                &["{total += $2} END {print total}"],
                "a 2\nb 3\nc 4\n",
                "9\n",
                0,
            ),
            (
                "only the records a pattern selects",
                &["$2 > 2 {print $1}"],
                "a 2\nb 3\nc 4\n",
                "b\nc\n",
                0,
            ),
            (
                "a variable set from outside the program",
                &["-v", "prefix=s3://", "BEGIN {print prefix \"bucket\"}"],
                "",
                "s3://bucket\n",
                0,
            ),
            (
                "the record a function of the language measures",
                &["{print length($0), toupper($1)}"],
                "ab cd\n",
                "5 AB\n",
                0,
            ),
            (
                "a field of the record the program writes",
                &["{$2 = \"two\"; print}"],
                "one x\n",
                "one two\n",
                0,
            ),
            (
                "a field far past the ones the record holds, which it is READ out of",
                &["{print $999999999 \"|\" $1}"],
                "a b\n",
                "|a\n",
                0,
            ),
            (
                "a part of a field",
                &["{print substr($1, 2, 3)}"],
                "abcdef\n",
                "bcd\n",
                0,
            ),
            (
                "the format a report is laid out in",
                &["{printf \"%-4s|%6.2f\\n\", $1, $2}"],
                "ab 1.5\n",
                "ab  |  1.50\n",
                0,
            ),
            (
                "the status the program chose",
                &["BEGIN {print \"stopping\"; exit 3}"],
                "",
                "stopping\n",
                3,
            ),
        ];
        for (case, words, input, expected, status) in rows {
            let read = invocation(words)
                .unwrap_or_else(|| panic!("case {case:?}: expected {words:?} to be an invocation"));
            let program = read
                .program()
                .unwrap_or_else(|| panic!("case {case:?}: expected a program"))
                .to_string();
            let run = performed(&read, &program, input)
                .unwrap_or_else(|| panic!("case {case:?}: expected the program to be run"));
            assert_eq!(
                run.output, expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                run.output
            );
            assert_eq!(
                run.status, status,
                "case {case:?}: expected status {status}, got {}",
                run.status
            );
        }
    }

    /// RULE: the forms this utility runs are an ALLOW-LIST, so a program carrying any other form
    /// is one it performs nothing of — whichever form that is.
    ///
    /// The rows span every reason a form is left off that list: it reaches outside the program (a
    /// host command, a host file, the operand list, this process's environment), it repeats work
    /// the input does not bound (each iteration form, a function of the program's own), or it
    /// builds a value longer than the values it was given (a concatenation a name keeps, the
    /// functions whose result its arguments do not bound, a field width no text bounds).
    #[test]
    fn a_program_outside_the_forms_this_utility_runs_is_not_run() {
        let rows: [(&str, &str); 29] = [
            ("the system function", "BEGIN {system(\"id\")}"),
            ("a print to a file", "{print > \"/tmp/out\"}"),
            ("a print appended to a file", "{print >> \"/tmp/out\"}"),
            ("a print piped to a command", "{print $0 | \"sh\"}"),
            ("a printf to a file", "{printf \"%s\", $0 > \"/tmp/out\"}"),
            (
                "a getline from a file",
                "BEGIN {getline line < \"/etc/hosts\"}",
            ),
            ("a getline from a command", "BEGIN {\"id\" | getline line}"),
            ("a getline of the next record", "{getline; print}"),
            (
                "the operand list",
                "BEGIN {ARGV[1] = \"/etc/hosts\"; ARGC = 2}",
            ),
            (
                "the environment of the process",
                "BEGIN {print ENVIRON[\"HOME\"]}",
            ),
            ("a while loop", "BEGIN {while (1) i++}"),
            ("a do-while loop", "BEGIN {do {i++} while (1)}"),
            ("a counting for loop", "BEGIN {for (i = 0; i >= 0; i++) j++}"),
            ("a loop over an array", "{a[NR] = $0} END {for (k in a) print k}"),
            (
                "a function of the program's own",
                "function f(n) {return n + 1} BEGIN {print f(1)}",
            ),
            (
                "a concatenation a name keeps",
                "BEGIN {s = \"x\"; s = s s; print s}",
            ),
            ("a function whose result its arguments do not bound", "{print sprintf(\"%s%s\", $0, $0)}"),
            ("a field width no text of the format bounds", "{printf \"%*s\\n\", 1000000, $1}"),
            (
                "a field width no number of this host holds",
                "{printf \"%99999999999999999999s\\n\", $1}",
            ),
            (
                "a precision no number of this host holds",
                "{printf \"%.99999999999999999999f\\n\", $1}",
            ),
            (
                "a write to a field further than a record carries",
                "{$999999999 = \"x\"; print}",
            ),
            (
                "a write to a field the program's own text does not state",
                "{$NF = \"x\"; print}",
            ),
            ("a write to the field count", "BEGIN {NF = 1000000000}"),
            ("an increment of the field count", "{NF++; print}"),
            (
                "a write to the format every number is rendered through",
                "BEGIN {OFMT = \"%2000000000f\"; print 1.5}",
            ),
            (
                "a write to the format a number is stored as",
                "BEGIN {CONVFMT = \"%2000000000f\"; x = 1.5 \"\"; print x}",
            ),
            (
                "a concatenation a name keeps through a function of the language",
                "BEGIN {s = \"x\"; s = substr(s s, 1, 100); print s}",
            ),
            ("a write to an array of the program", "{a[NR] = $0} END {print a[1]}"),
            ("a value split into an array of the program", "{split($0, parts); print parts[1]}"),
        ];
        for (case, program) in rows {
            let read = invocation(&[program])
                .unwrap_or_else(|| panic!("case {case:?}: expected an invocation"));
            let run = performed(&read, program, "one\n");
            assert!(
                run.is_none(),
                "case {case:?}: expected {AWK_COMMAND} to perform nothing of {program:?}, got \
                 {run:?}"
            );
        }
    }

    /// RULE: an option this utility does not take changes what it does, so an invocation
    /// carrying one is not this invocation — and an invocation with no program at all is none.
    #[test]
    fn only_the_invocations_the_utility_performs_are_read() {
        let refused: [(&str, &[&str]); 8] = [
            ("no program at all", &[]),
            (
                "an option it does not take",
                &["-W", "interactive", "{print}"],
            ),
            ("a separator with no value", &["-F"]),
            ("two file operands", &["{print}", "one.txt", "two.txt"]),
            (
                "an assignment of the operand list",
                &["-v", "ARGV=one", "{print}"],
            ),
            (
                "an assignment of the record's field count",
                &["-v", "NF=1000000000", "{print}"],
            ),
            (
                "an assignment of the format every number is rendered through",
                &["-v", "OFMT=%2000000000f", "BEGIN {print 1.5}"],
            ),
            (
                "an assignment an operand makes, which stands after BEGIN",
                &["{print}", "prefix=s3://", "one.txt"],
            ),
        ];
        for (case, words) in refused {
            let read = invocation(words);
            assert!(
                read.is_none(),
                "case {case:?}: expected {words:?} to be no invocation of {AWK_COMMAND}"
            );
        }
        let (case, words) = ("a program and one file operand", &["{print}", "one.txt"]);
        let read = invocation(words)
            .unwrap_or_else(|| panic!("case {case:?}: expected {words:?} to be an invocation"));
        assert_eq!(
            read.input_file(),
            Some("one.txt"),
            "case {case:?}: expected the file operand to be read"
        );
    }

    /// RULE: a program the language's own parser rejects is a program this utility RAN and
    /// reported on, which is a non-zero status and a diagnostic rather than silence.
    #[test]
    fn a_program_that_does_not_parse_is_reported() {
        let program = "BEGIN {print";
        let read = invocation(&[program]).expect("an invocation");
        let run = performed(&read, program, "").expect("the utility reports it");
        assert_ne!(run.status, 0, "an unparseable program fails, got {run:?}");
        assert!(
            run.errors.starts_with(AWK_COMMAND),
            "the diagnostic is the utility's own, got {:?}",
            run.errors
        );
        assert!(
            run.output.is_empty(),
            "nothing is written to standard output, got {:?}",
            run.output
        );
    }

    /// RULE: what one run costs is bounded by the sizes this module states, in code the program
    /// cannot reach, so a program or an input past one of them is not run and a program that
    /// writes without end is stopped.
    ///
    /// The rows span the three sizes a program can ask past: its own text, its parts, and its
    /// input.
    #[test]
    fn a_run_is_bounded_whatever_the_program_asks_for() {
        // (case, the program, the input)
        let refused: [(&str, String, String); 3] = [
            (
                "a program past the text one invocation carries",
                format!("BEGIN {{x = \"{}\"}}", "y".repeat(super::MAX_PROGRAM_BYTES)),
                String::new(),
            ),
            (
                "a program of more parts than one run evaluates",
                format!(
                    "BEGIN {{print {}}}",
                    vec!["$1"; super::MAX_PROGRAM_NODES].join(" ")
                ),
                String::new(),
            ),
            (
                "an input past what one run reads",
                "{print $1}".to_string(),
                "line\n".repeat(super::MAX_INPUT_BYTES / 5 + 1),
            ),
        ];
        for (case, program, input) in refused {
            let read = invocation(&[program.as_str()])
                .unwrap_or_else(|| panic!("case {case:?}: expected an invocation"));
            let run = performed(&read, &program, &input);
            assert!(
                run.is_none(),
                "case {case:?}: expected the run to be refused, got a status of {:?}",
                run.map(|run| run.status)
            );
        }

        // A value the INVOCATION assigns is a value a name of the program then holds, so it is
        // held to a size of its own.
        let case = "a value the invocation assigns past the size one carries";
        let assigned = format!("prefix={}", "y".repeat(super::MAX_ASSIGNED_BYTES));
        let read = invocation(&["-v", assigned.as_str(), "BEGIN {print prefix}"])
            .unwrap_or_else(|| panic!("case {case:?}: expected an invocation"));
        let run = performed(&read, "BEGIN {print prefix}", "");
        assert!(
            run.is_none(),
            "case {case:?}: expected the run to be refused, got {run:?}"
        );

        // A program with no iteration form writes at most what its own parts write per record, so
        // the ceiling on what it may write is met by the records of its input rather than by a
        // loop: the run is stopped at that ceiling and does not succeed.
        let case = "a program that writes more than one run may";
        let program = "{print $0 $0 $0 $0 $0}";
        let read = invocation(&[program]).expect("an invocation");
        let record = "x".repeat(1000) + "\n";
        let input = record.repeat(60);
        let run = performed(&read, program, &input).expect("the utility reports it");
        assert_ne!(
            run.status, 0,
            "case {case:?}: a run stopped at its bound did not succeed, got status {}",
            run.status
        );
        assert!(
            run.output.len() <= super::MAX_OUTPUT_BYTES,
            "case {case:?}: expected at most {} bytes written, got {}",
            super::MAX_OUTPUT_BYTES,
            run.output.len()
        );
    }
}
