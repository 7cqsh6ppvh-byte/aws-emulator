// SPDX-License-Identifier: CC0-1.0

//! The TEXT FILTERS a shell session performs: the utilities that write what they computed
//! from their input.
//!
//! # The rule this module implements
//!
//! A command of a build container, a managed node or a guest machine is written against the
//! text utilities the image provides, and each of them answers out of ONE input — the file it
//! was given, or its standard input — and writes what it computed over it. So what a pipeline
//! of them comes to follows from the bytes that went in and from nothing else: a digest is the
//! digest of those bytes, a count is their count, and a selection is the part of them the
//! option names.
//!
//! The utilities here are the ones whose whole effect is that computation, with the output
//! form each of them is specified to write:
//!
//! * `wc -c` / `-m` / `-l` / `-w` — the bytes, characters, newlines or words of its input, "one
//!   count only" when a single option selects one, and the name of the file after the count
//!   when it was given one;
//! * `cut -c LIST` / `-f LIST [-d DELIM]` — "select portions of each line of a file", the
//!   characters or the delimited fields the list names, one output line per input line;
//! * `head -n COUNT` / `-c COUNT` — "the first COUNT lines of each file", ten lines when no
//!   count is given, written in any of the forms the count is given in (`-n COUNT`, `-nCOUNT`,
//!   `--lines=COUNT`, and the obsolescent `-COUNT`) — or "the first NUM bytes of each file" for
//!   the invocation that names BYTES instead (`-c NUM`, `-cNUM`, `--bytes=NUM`), which is how a
//!   program reads a stated number of bytes off something that is not lines at all;
//! * `tail -n COUNT` / `-c COUNT` — "the last COUNT lines of each file", ten lines when no count
//!   is given, which is the other end of the same selection `head` makes, and the last NUM bytes
//!   for the invocation that names bytes;
//! * `sort [-r] [-u] [-n] [-f] [-b]` — "write sorted concatenation of all FILE(s)": the lines
//!   of its input in order, "reverse[d]" by `-r`, with "only the first of an equal run" kept by
//!   `-u`, compared "according to string numerical value" by `-n`, with "lower case folded to
//!   upper case" by `-f` and with leading blanks ignored by `-b`. The order with no option at
//!   all is the byte order of the lines, which is the collating sequence of the C locale an
//!   image's own `sort` uses when nothing else is published to it;
//! * `uniq [-c] [-d] [-u] [-i]` — "filter adjacent matching lines": one line per run of equal
//!   ADJACENT lines, each "prefix[ed] with the number of occurrences" by `-c`, narrowed to the
//!   runs that repeat by `-d` or to the lines that do not by `-u`, and compared without regard
//!   to case by `-i`;
//! * `tr [-c] [-d] [-s] SET1 [SET2]` — "translate, squeeze, and/or delete characters from
//!   standard input": each character SET1 names written as the one at its position in SET2,
//!   "delete[d]" by `-d` and with repeats of the characters a set names "replace[d] … with a
//!   single occurrence" by `-s`, and with `-c` matching "the complement of SET1" instead of the
//!   characters it names — which is how a program keeps only the characters it wants
//!   (`tr -dc 0-9.`). A set is written as the utility writes one: its literal characters, a
//!   `a-z` range, the `\n`/`\t`/`\r`/`\\` escapes, and the `[:class:]` character classes;
//! * `md5sum` / `sha1sum` / `sha224sum` / `sha256sum` / `sha384sum` / `sha512sum` — the digest
//!   of its input under the algorithm the utility is named for, written as the lowercase
//!   hexadecimal digest, two spaces and the name of what was read (`-` for standard input).
//!   The whole message-digest family coreutils ships is performed, because which of them a
//!   command line digests with is the command's choice and every one of them follows from the
//!   input's bytes alone — in the PLAIN form alone: an invocation naming an option (the `-c`
//!   check mode, which reads a digest list and compares it, and the flags that change the form
//!   of what is written) is not performed, as this module's closing paragraphs say;
//! * `base64` / `base64 -d` — "Base64 encode or decode FILE, or standard input, to standard
//!   output": the encoding wrapped after [`DEFAULT_BASE64_WRAP`] characters, or after the
//!   `-w COLS` an invocation names (`0` disabling the wrapping), and the decoding of its
//!   input, which "ignores" the line breaks an encoding wrote and, under `-i`, every other
//!   character outside the Base64 alphabet. Input that is no Base64 encoding at all is the
//!   utility's own [`BASE64_INVALID_INPUT`] failure.
//! * `grep [OPTION…] PATTERN [FILE]` — "print lines that match patterns": the lines of its
//!   input the pattern matches, inverted by `-v`, counted by `-c`, numbered by `-n`, reduced
//!   to the matching part by `-o`, written nowhere at all by `-q`, and matched without regard
//!   to case by `-i`. Its STATUS is the selection it made — "the exit status is 0 if a line is
//!   selected, 1 if no lines were selected" ([`Selection::selected`]) — which is what an
//!   `if grep …` of a program branches on. The pattern is matched by the maintained
//!   regular-expression engine rather than by anything written here: as a BASIC expression by
//!   default, as an EXTENDED one under `-E` ("interpret PATTERNS as extended regular
//!   expressions") and as a literal string under `-F` ("interpret PATTERNS as fixed strings").
//! * `paste [-s] [-d LIST]` — "merge lines of files": its input unchanged, or, under `-s`
//!   ("paste one file at a time instead of in parallel"), ALL of its lines on one line joined
//!   by the delimiters `-d LIST` names, cycling through them ("reuse characters from LIST
//!   instead of TABs") — which is how a program turns a column of values into one expression
//!   (`seq 1 100 | paste -sd+`);
//! * `od [-A BASE] [-t TYPE] [-N COUNT] [-j SKIP] [-v]` — "dump files in octal and other
//!   formats": the BYTES of its input, written as the numbers the type string names (`x`
//!   hexadecimal, `o` octal, `u` unsigned decimal, `d` signed decimal, each over units of 1, 2,
//!   4 or 8 bytes, and `c` the characters themselves), [`DUMP_BYTES_PER_LINE`] bytes to a line,
//!   each line led by the OFFSET of its first byte in the base `-A` names (`n` leaving the
//!   offsets out altogether) and closed by the offset the input ended at. `-N` reads "only COUNT
//!   bytes", `-j` skips "BYTES input bytes first", and without `-v` a line equal to the one
//!   before it is written as one `*` — the utility's own "output … duplicate lines as `*`". This
//!   is how a program renders bytes that are no text as text (`od -An -tx1 | tr -d ' '` is the
//!   hexadecimal of what it read), so an identifier a program composes out of what its random
//!   device yields is written with it;
//! * `bc` — "an arbitrary precision calculator language": the VALUE of each expression line of
//!   its input, one per line. The expression is read and evaluated by the one evaluator this
//!   workspace has for such an expression ([`crate::posix_shell_arithmetic`], over the grammar
//!   `brush-parser` reads one with), whose operators, precedence and integer semantics are the
//!   ones this language has at its own default scale ("scale … initial value … 0"), and whose
//!   variables are the ones the input itself assigns.
//! * `sed [-n] [-E] [-e SCRIPT] SCRIPT` — "a stream editor … used to perform basic text
//!   transformations on an input stream": each line of its input as the script's commands leave
//!   it. Which commands those are, which addresses select them and what a substitution's
//!   replacement may name are stated beside this module ([`crate::posix_shell_stream_editor`]),
//!   since a script of them is a language of its own; this module only invokes it over the ONE
//!   input a filter reads.
//!
//! The option spellings and the output forms above are each utility's own, from the GNU
//! coreutils manual (`wc`, `cut`, `head`, `tail`, `sort`, `uniq`, `tr`, `sha2 utilities`,
//! `base64`) — which is what the images these sessions stand for carry — and POSIX for `wc`,
//! `cut`, `head`, `tail`, `sort`, `uniq` and `tr`.
//!
//! # What is NOT performed
//!
//! Only forms whose output follows from the input alone, and ONE input at a time:
//!
//! * a `wc` with no count option writes three counts in a width it computes from the files it
//!   read, so that form is not performed rather than written in a width of this module's
//!   choosing;
//! * several file operands at once are not performed either: `wc` then writes a `total` line,
//!   `head` writes a header per file, `grep` prefixes every line with the file it came from,
//!   and all of them pad — none of which follows from one input;
//! * a `grep` asking for the lines AROUND a match, for the files rather than the lines, or for
//!   a walk of a directory is not performed either, none of which follows from one input;
//! * a `sort` asked to compare by a KEY of each line (`-k`, with its own field separator) or
//!   to check an order rather than write one (`-c`) is not performed, nor is one asked for an
//!   order this module computes nothing for (a human-readable, version or random order): each
//!   of those is a comparison beyond the line's own bytes and its numeric value;
//! * a `tr` asked for the COMPLEMENT of a set it TRANSLATES into another (`-c` with two sets,
//!   whose output follows from the whole character repertoire of the locale rather than from
//!   the sets written), for a truncated SET2 (`-t`), or carrying
//!   a set this module does not read (an escape or a class outside the ones above, a `[:class:]`
//!   in SET2 that is not `[:lower:]` or `[:upper:]`, which is the only place the utility itself
//!   admits one) is not performed either;
//! * a `paste` of SEVERAL files at once is not performed: what such an invocation writes is one
//!   line per line of every file read together, which does not follow from one input;
//! * a line of `bc` whose meaning is not the one the shared evaluator gives it — the
//!   exponentiation operator, which that evaluator reads as another operator entirely — and one
//!   carrying anything beyond an expression (a function, a statement, an assignment to the
//!   scale, a comment) is reported as the utility's own syntax error
//!   ([`CALCULATOR_SYNTAX_ERROR`]) rather than answered with a number nothing evaluated;
//! * every other utility, option and operand form answers as a command the session could not
//!   run ([`Filter::read`] answering `None`), which is the fail-closed default the session's
//!   own catalog keeps.
//!
//! A session's streams and files carry TEXT, so a `base64 -d` whose bytes are not text writes
//! none of them and fails ([`BASE64_UNDECODABLE_BYTES`]) rather than writing something other
//! than what the input decodes to.
//!
//! This module computes over the text it is handed: it opens nothing, reads no path of the
//! host, and holds nothing between calls. WHERE the input comes from — a file of the session's
//! tree or the stage before it in a pipeline — is the session's to resolve
//! ([`crate::posix_shell_session`]).

use ::sha2::Digest;

/// The utilities this module performs, as the names a command line invokes them by. A session
/// hands a command whose name is one of these to [`Filter::read`].
pub const TEXT_FILTER_COMMANDS: &[&str] = &[
    "wc",
    "cut",
    "head",
    "tail",
    "sort",
    "uniq",
    TRANSLATE_COMMAND,
    // The message-digest family, each entry of [`DIGEST_COMMANDS`]; the invariant that the two
    // lists name the same utilities is under test
    // ([`tests::every_digest_utility_is_one_the_session_invokes`]).
    "md5sum",
    "sha1sum",
    "sha224sum",
    "sha256sum",
    "sha384sum",
    "sha512sum",
    "base64",
    GREP_COMMAND,
    PASTE_COMMAND,
    CALCULATOR_COMMAND,
    DUMP_COMMAND,
    EDITOR_COMMAND,
];

/// The utility of [`TEXT_FILTER_COMMANDS`] that EDITS each line of its input — the stream
/// editor, whose commands and whose own reading of them live beside this module
/// ([`super::posix_shell_stream_editor`]), since a script of them is a language of its own.
pub use super::posix_shell_stream_editor::EDITOR_COMMAND;

/// The utility of [`TEXT_FILTER_COMMANDS`] that writes the BYTES of its input as numbers: "od —
/// dump files in octal and other formats".
///
/// A session's streams and files carry TEXT, so the bytes it dumps are that text's own bytes —
/// which is what the utility reads off anything it is handed.
const DUMP_COMMAND: &str = "od";

/// How many bytes of its input one line of a dump covers: "16 bytes per output line" is the
/// width the utility writes, whatever the type each of them is written in.
pub const DUMP_BYTES_PER_LINE: usize = 16;

/// How many digits the OFFSET leading a dump's line is written in: the width the utility writes
/// one in, in whichever base was asked for.
const DUMP_OFFSET_DIGITS: usize = 7;

/// What the utility writes in place of a line equal to the one before it, where the invocation
/// did not ask for every line: "output … duplicate lines as `*`".
const DUMP_DUPLICATE_LINE: &str = "*";

/// The utility of [`TEXT_FILTER_COMMANDS`] that writes the lines of its input as ONE line:
/// "paste — merge lines of files".
const PASTE_COMMAND: &str = "paste";

/// The utility of [`TEXT_FILTER_COMMANDS`] that writes the VALUE of each expression line of its
/// input: "bc — an arbitrary precision calculator language".
const CALCULATOR_COMMAND: &str = "bc";

/// The utility of [`TEXT_FILTER_COMMANDS`] whose operands are the character SETS it works
/// over rather than a file: "tr … reads from standard input", so it never names one.
const TRANSLATE_COMMAND: &str = "tr";

/// The utility of [`TEXT_FILTER_COMMANDS`] whose STATUS is the selection it made, which is
/// the one a program's `if` branches on.
const GREP_COMMAND: &str = "grep";

/// Which count a `wc` invocation asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Count {
    /// `-c`: "the number of bytes".
    Bytes,
    /// `-m`: "the number of characters".
    Characters,
    /// `-l`: "the number of newlines".
    Lines,
    /// `-w`: "the number of words", a word being "a nonempty sequence of characters delimited
    /// by white space".
    Words,
}

/// Which digest a checksum invocation writes: the message-digest utilities coreutils ships,
/// each named for the algorithm it computes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Digester {
    /// `md5sum`.
    Md5,
    /// `sha1sum`.
    Sha1,
    /// `sha224sum`.
    Sha224,
    /// `sha256sum`.
    Sha256,
    /// `sha384sum`.
    Sha384,
    /// `sha512sum`.
    Sha512,
}

/// Each digest utility by the name a command line invokes it under, which is also the whole
/// list of them this module performs.
const DIGEST_COMMANDS: [(&str, Digester); 6] = [
    ("md5sum", Digester::Md5),
    ("sha1sum", Digester::Sha1),
    ("sha224sum", Digester::Sha224),
    ("sha256sum", Digester::Sha256),
    ("sha384sum", Digester::Sha384),
    ("sha512sum", Digester::Sha512),
];

/// What one `cut` invocation selects out of each line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Portion {
    /// `-c LIST`: the characters the list names.
    Characters(Ranges),
    /// `-f LIST [-d DELIM]`: the delimited fields the list names.
    Fields {
        /// The fields selected.
        ranges: Ranges,
        /// The delimiter, which is a TAB when none was given.
        delimiter: char,
    },
}

/// What one `base64` invocation asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Base64Work {
    /// `-d`/`--decode`: "decode data" rather than encode it.
    decode: bool,
    /// `-i`/`--ignore-garbage`: "when decoding, ignore non-alphabet characters".
    ignore_garbage: bool,
    /// `-w`/`--wrap=COLS`: "wrap encoded lines after COLS character", and `0` to "disable line
    /// wrapping".
    wrap: usize,
}

/// What one `grep` invocation selects, and how it writes it.
///
/// The pattern is held as the SOURCE the regular-expression engine reads, translated once out
/// of the expression flavour the invocation asked for ([`grep_pattern`]); it is compiled when
/// the invocation is performed, over the input it was handed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GrepWork {
    /// The pattern, in the syntax the engine reads.
    pattern: String,
    /// `-i`/`--ignore-case`: "ignore case distinctions in patterns and data".
    ignore_case: bool,
    /// `-v`/`--invert-match`: "select non-matching lines".
    invert: bool,
    /// `-c`/`--count`: "print only a count of selected lines per FILE".
    count: bool,
    /// `-q`/`--quiet`/`--silent`: "suppress all normal output", leaving only the status.
    quiet: bool,
    /// `-o`/`--only-matching`: "print only the matched (non-empty) parts of a matching line".
    only_matching: bool,
    /// `-n`/`--line-number`: "print line number with output lines".
    line_number: bool,
}

/// How one `sort` invocation compares the lines of its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SortWork {
    /// `-r`/`--reverse`: "reverse the result of comparisons".
    reverse: bool,
    /// `-u`/`--unique`: "output only the first of an equal run".
    unique: bool,
    /// `-n`/`--numeric-sort`: "compare according to string numerical value".
    numeric: bool,
    /// `-f`/`--ignore-case`: "fold lower case to upper case characters".
    fold_case: bool,
    /// `-b`/`--ignore-leading-blanks`: "ignore leading blanks".
    ignore_blanks: bool,
}

/// What one `uniq` invocation writes about the runs of adjacent equal lines it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UniqWork {
    /// `-c`/`--count`: "prefix lines by the number of occurrences".
    count: bool,
    /// `-d`/`--repeated`: "only print duplicate lines, one for each group".
    repeated: bool,
    /// `-u`/`--unique`: "only print unique lines".
    unique: bool,
    /// `-i`/`--ignore-case`: "ignore differences in case when comparing".
    ignore_case: bool,
}

/// What one `tr` invocation does to each character of its input, in the order the utility
/// does it: a translation, a deletion, and then a squeeze of the repeats a set names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TranslateWork {
    /// The characters SET1 names and the one each is written as, which is the character at
    /// the same position of SET2 — `None` for an invocation that translates nothing.
    translate: Option<(Vec<char>, Vec<char>)>,
    /// `-d SET1`: the characters "delete[d]" rather than written.
    delete: Option<Vec<char>>,
    /// `-s SET`: the characters whose repeats are "replace[d] … with a single occurrence".
    squeeze: Option<Vec<char>>,
    /// `-c`: whether SET1 is matched by "the complement of SET1" rather than by the characters
    /// it names — so `tr -dc 0-9.` deletes every character that is NOT a digit or a point.
    ///
    /// It qualifies SET1 alone, which is [`Self::delete`] for every deleting form and
    /// [`Self::squeeze`] for the one form that squeezes SET1 itself; a complemented
    /// TRANSLATION is a form this module does not perform at all (see the module docs), so
    /// this is never set beside [`Self::translate`].
    complement: bool,
}

/// The work one invocation of a text filter performs over ONE input.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Work {
    /// `wc`, counting one way.
    Count(Count),
    /// `cut`, selecting one portion of each line.
    Cut(Portion),
    /// `head`, keeping the first lines or the first bytes.
    Head(Extent),
    /// `tail`, keeping the last lines or the last bytes.
    Tail(Extent),
    /// `sort`, writing the lines of its input in order.
    Sort(SortWork),
    /// `uniq`, writing one line per run of adjacent equal lines.
    Uniq(UniqWork),
    /// `tr`, writing each character of its input as the sets say.
    Translate(TranslateWork),
    /// One of the message-digest utilities ([`DIGEST_COMMANDS`]).
    Digest(Digester),
    /// `base64`, encoding or decoding.
    Base64(Base64Work),
    /// `grep`, selecting the lines its pattern matches.
    Grep(GrepWork),
    /// `paste`, writing the lines of its input as one line.
    Paste(PasteWork),
    /// `bc`, writing the value of each expression line of its input.
    Calculate,
    /// `od`, writing the bytes of its input as numbers.
    Dump(DumpWork),
    /// `sed`, writing each line of its input as the script's commands leave it.
    Edit(super::posix_shell_stream_editor::Script),
}

/// What one `od` invocation writes, and over which bytes of its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DumpWork {
    /// `-A BASE`/`--address-radix=BASE`: "decide how file offsets are printed", and `None` for
    /// the `n` that asks for no offsets at all.
    offsets: Option<DumpBase>,
    /// `-t TYPE`/`--format=TYPE`: the form each unit is written in.
    unit: DumpUnit,
    /// `-N COUNT`/`--read-bytes=COUNT`: "limit dump to COUNT input bytes", and `None` for an
    /// invocation that dumps all of them.
    count: Option<usize>,
    /// `-j SKIP`/`--skip-bytes=SKIP`: "skip BYTES input bytes first".
    skip: usize,
    /// `-v`/`--output-duplicates`: "do not use `*` to mark line suppression".
    every_line: bool,
}

/// The base a number of a dump is written in — the offsets', and the units' own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DumpBase {
    /// `o`: octal.
    Octal,
    /// `d`: decimal.
    Decimal,
    /// `x`: hexadecimal.
    Hexadecimal,
}

/// The form one UNIT of a dump is written in: the base, over a unit of that many bytes, or the
/// characters of the input themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DumpUnit {
    /// `-t x1`, `-t o2`, `-t u4`, `-t d8` …: the unsigned value of each unit in that base, or
    /// its signed value for `d`.
    Numbers {
        /// The base the unit's value is written in.
        base: DumpBase,
        /// Whether the value is read as a signed one (`d`) rather than an unsigned one.
        signed: bool,
        /// How many bytes one unit covers: 1, 2, 4 or 8.
        size: usize,
    },
    /// `-t c`: "printable characters or backslash escapes".
    Characters,
}

/// What one `paste` invocation writes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PasteWork {
    /// `-s`/`--serial`: "paste one file at a time instead of in parallel", which for ONE input
    /// is all of its lines written as one line.
    serial: bool,
    /// `-d LIST`/`--delimiters=LIST`: "reuse characters from LIST instead of TABs", cycled
    /// through as the lines are joined. Empty for the invocation that asked for no delimiter at
    /// all (`-d ''`), whose lines are joined by nothing.
    delimiters: Vec<char>,
}

/// What one invocation of a filter came to: what it writes to standard output, and the
/// SELECTION its status follows from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// What the utility writes to standard output, which may be nothing at all.
    pub written: String,
    /// Whether the utility SELECTED anything, for the utility whose status says so: "the exit
    /// status is 0 if a line is selected, 1 if no lines were selected" (`grep`). `None` for
    /// every utility whose status is success whenever it could compute at all.
    pub selected: Option<bool>,
}

impl Selection {
    /// A utility that wrote `written` and whose status does not report a selection.
    fn wrote(written: String) -> Self {
        Self {
            written,
            selected: None,
        }
    }
}

/// One invocation of a text filter: the work it performs, and the file it reads when it names
/// one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// What this invocation computes.
    work: Work,
    /// The file operand, and `None` for an invocation that reads standard input.
    file: Option<String>,
}

/// How much of its input `head` or `tail` keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extent {
    /// `-n COUNT`: that many LINES of it.
    Lines(usize),
    /// `-c NUM`: that many BYTES of it ("print the first NUM bytes of each file", `head`; the
    /// last NUM for `tail`).
    Bytes(usize),
}

/// How many lines `head` writes when the invocation names no count: "head will print the first
/// 10 lines". `tail` defaults to the same count, written from the other end: "print the last 10
/// lines".
const DEFAULT_HEAD_LINES: usize = 10;

/// The delimiter `cut -f` takes when the invocation names none: "the default is TAB".
const DEFAULT_FIELD_DELIMITER: char = '\t';

/// How many characters an ENCODING is wrapped after when the invocation names no width:
/// "wrap encoded lines after COLS character (default 76)".
pub const DEFAULT_BASE64_WRAP: usize = 76;

/// What `base64` writes to standard error for input that is no Base64 encoding: "base64:
/// invalid input".
pub const BASE64_INVALID_INPUT: &str = "base64: invalid input";

/// What a `base64 -d` writes to standard error when what its input decodes to is not text,
/// which a session's streams and files carry (see the module docs).
pub const BASE64_UNDECODABLE_BYTES: &str =
    "base64: the input decodes to bytes that are not text";

/// What the output names for an input read from standard input, as a checksum utility writes
/// it.
pub const STANDARD_INPUT_LABEL: &str = "-";

impl Filter {
    /// The invocation `name` with `arguments` performs, or `None` for a utility, option or
    /// operand form this module does not perform (see the module docs).
    #[must_use]
    pub fn read(name: &str, arguments: &[String]) -> Option<Self> {
        // The options that carry a VALUE take it either glued to them (`-c1-64`) or as the
        // word after them (`-c 1-64`), and a utility takes both spellings; the second form is
        // folded into the first here, so what follows reads one shape — and a delimiter that
        // is a space or a digit is that option's value rather than an operand.
        let value_taking = value_taking_options(name);
        let mut options: Vec<String> = Vec::new();
        let mut operands: Vec<String> = Vec::new();
        let mut taken = arguments.iter();
        while let Some(argument) = taken.next() {
            if argument.len() > 1 && argument.starts_with('-') {
                if value_taking.contains(&argument.as_str()) {
                    // An option whose value the invocation never wrote is not a form the
                    // utility performs either.
                    options.push(format!("{argument}{}", taken.next()?));
                } else {
                    options.push(argument.clone());
                }
                continue;
            }
            operands.push(argument.clone());
        }
        // `grep` reads its OWN operands: the first of them is the pattern unless an option
        // carried one, and the file comes after it.
        if name == GREP_COMMAND {
            return grep_filter(&options, &operands);
        }
        // So does the stream editor, whose first operand is the script unless an option
        // carried one, and whose input comes after it.
        if name == EDITOR_COMMAND {
            let (script, file) =
                super::posix_shell_stream_editor::Script::read(&options, &operands)?;
            return Some(Self {
                work: Work::Edit(script),
                file,
            });
        }
        // So does `tr`, whose operands are the character SETS it works over: it reads standard
        // input and never a file.
        if name == TRANSLATE_COMMAND {
            return Some(Self {
                work: Work::Translate(translate_work(&options, &operands)?),
                file: None,
            });
        }
        // ONE input at a time: several files make an output this module does not write (see the
        // module docs), and `-` is the spelling for the standard input it would read anyway.
        let file = match operands.len() {
            0 => None,
            1 => operands
                .first()
                .filter(|operand| operand.as_str() != STANDARD_INPUT_LABEL)
                .cloned(),
            _ => return None,
        };
        let work = match name {
            "wc" => Work::Count(count_of(&options)?),
            "cut" => Work::Cut(portion_of(&options)?),
            "head" => Work::Head(head_extent(&options)?),
            "tail" => Work::Tail(head_extent(&options)?),
            "sort" => Work::Sort(sort_work(&options)?),
            "uniq" => Work::Uniq(uniq_work(&options)?),
            "base64" => Work::Base64(base64_work(&options)?),
            PASTE_COMMAND => Work::Paste(paste_work(&options)?),
            CALCULATOR_COMMAND => {
                // Its options carry nothing about what it computes, so what they decide is
                // only whether the invocation is one this utility performs at all.
                calculator_performs(&options)?;
                Work::Calculate
            }
            DUMP_COMMAND => Work::Dump(dump_work(&options)?),
            // The message-digest utilities, which differ only in the algorithm each is named
            // for. Every one of them is performed in the ONE form whose output follows from its
            // input alone: the plain digest of what it read. An invocation carrying an option —
            // the check mode that READS a digest list and compares it (`-c`), a different output
            // form (`--tag`), a mode flag (`-b`/`--text`) or one that silences part of what it
            // writes (`--quiet`/`--status`) — is a form this module performs nothing of, and is
            // refused rather than answered with a plain digest the invocation did not ask for.
            _ => {
                let digester = digester_named(name)?;
                if !options.is_empty() {
                    return None;
                }
                Work::Digest(digester)
            }
        };
        Some(Self { work, file })
    }

    /// The file this invocation reads, and `None` for one that reads standard input.
    #[must_use]
    pub fn file(&self) -> Option<&str> {
        self.file.as_deref()
    }

    /// What this invocation writes to standard output for `input`, which was read from
    /// `label` — the file's own name, or [`STANDARD_INPUT_LABEL`] for standard input — beside
    /// the selection its status follows from ([`Selection`]).
    ///
    /// `Err` is what the utility writes to standard ERROR for an input it cannot compute over,
    /// which is a failed invocation rather than one that wrote nothing.
    pub fn perform(&self, label: &str, input: &str) -> Result<Selection, String> {
        Ok(match &self.work {
            Work::Count(count) => {
                let counted = counted(*count, input);
                // The count alone for standard input; the count and the file's name for a file
                // operand, which is the form the utility writes for one.
                Selection::wrote(match self.file.as_deref() {
                    Some(_) => format!("{counted} {label}\n"),
                    None => format!("{counted}\n"),
                })
            }
            Work::Cut(portion) => Selection::wrote(cut_lines(portion, input)),
            Work::Head(extent) => Selection::wrote(head_of(*extent, input)),
            Work::Tail(extent) => Selection::wrote(tail_of(*extent, input)),
            Work::Sort(work) => Selection::wrote(sorted(*work, input)),
            Work::Uniq(work) => Selection::wrote(uniq_lines(*work, input)),
            Work::Translate(work) => Selection::wrote(translated(work, input)),
            Work::Digest(digester) => {
                Selection::wrote(format!("{}  {label}\n", digest_of(*digester, input)))
            }
            Work::Base64(work) => Selection::wrote(base64_performed(*work, input)?),
            Work::Grep(work) => grep_performed(work, input)?,
            Work::Paste(work) => Selection::wrote(pasted(work, input)),
            Work::Calculate => Selection::wrote(calculated(label, input)?),
            Work::Dump(work) => Selection::wrote(dumped(*work, input.as_bytes())),
            Work::Edit(script) => Selection::wrote(script.performed(input)?),
        })
    }
}

/// The options of `name` that carry a VALUE, which an invocation may write glued to them or
/// as the word after them ([`Filter::read`] folds the second spelling into the first).
fn value_taking_options(name: &str) -> &'static [&'static str] {
    match name {
        // `cut`'s lists and its delimiter.
        "cut" => &["-c", "-f", "-d"],
        // `head`'s and `tail`'s line count, and the byte count they take instead.
        "head" | "tail" => &["-n", "-c", "--bytes"],
        // `base64`'s wrapping width.
        "base64" => &["-w", "--wrap"],
        // `grep`'s pattern, for the invocation that names it with an option rather than as its
        // first operand.
        GREP_COMMAND => &["-e", "--regexp"],
        // `paste`'s delimiter list.
        PASTE_COMMAND => &["-d", "--delimiters"],
        // `od`'s address base, its type string, and the bytes it reads and skips.
        DUMP_COMMAND => &["-A", "-t", "-N", "-j"],
        // The stream editor's script, for the invocation that names it with an option rather
        // than as its first operand.
        EDITOR_COMMAND => super::posix_shell_stream_editor::VALUE_TAKING_OPTIONS,
        // `wc`'s counts and the checksum utilities take none.
        _ => &[],
    }
}

/// The count a `wc` invocation's options select, or `None` when they select none or more than
/// one — the forms whose output does not follow from one input (see the module docs).
fn count_of(options: &[String]) -> Option<Count> {
    let mut selected = None;
    for option in options {
        let count = match option.as_str() {
            "-c" | "--bytes" => Count::Bytes,
            "-m" | "--chars" => Count::Characters,
            "-l" | "--lines" => Count::Lines,
            "-w" | "--words" => Count::Words,
            _ => return None,
        };
        if selected.is_some_and(|held| held != count) {
            return None;
        }
        selected = Some(count);
    }
    selected
}

/// What `wc` answers for `input` under `count`.
fn counted(count: Count, input: &str) -> usize {
    match count {
        Count::Bytes => input.len(),
        Count::Characters => input.chars().count(),
        // "the number of newlines", which is what the utility counts — a last line with no
        // newline after it is not counted.
        Count::Lines => input.matches('\n').count(),
        Count::Words => input.split_whitespace().count(),
    }
}

/// The portion a `cut` invocation's options select, or `None` for an invocation that selects
/// none, selects both kinds at once, or carries an option this module does not perform.
///
/// Every option here carries its value glued to it ([`Filter::read`]).
fn portion_of(options: &[String]) -> Option<Portion> {
    let mut characters = None;
    let mut fields = None;
    let mut delimiter = None;
    for option in options {
        if let Some(list) = non_empty(option.strip_prefix("-c")) {
            characters = Some(ranges_of(list)?);
            continue;
        }
        if let Some(list) = non_empty(option.strip_prefix("-f")) {
            fields = Some(ranges_of(list)?);
            continue;
        }
        if let Some(written) = non_empty(option.strip_prefix("-d")) {
            // One character, which is what the utility's delimiter is.
            let mut written = written.chars();
            let only = written.next()?;
            if written.next().is_some() {
                return None;
            }
            delimiter = Some(only);
            continue;
        }
        return None;
    }
    match (characters, fields) {
        (Some(ranges), None) if delimiter.is_none() => Some(Portion::Characters(ranges)),
        (None, Some(ranges)) => Some(Portion::Fields {
            ranges,
            delimiter: delimiter.unwrap_or(DEFAULT_FIELD_DELIMITER),
        }),
        _ => None,
    }
}

/// `value` when an option carried one, and `None` for an option that is not this one or that
/// carried nothing.
fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

/// How much of its input a `head` or `tail` invocation keeps, or `None` for an option form this
/// module does not perform.
///
/// The count is written in any of the forms the utility takes it in: `-n COUNT`, `-nCOUNT`,
/// `--lines=COUNT`, and the obsolescent `-COUNT` — "`-NUM` … same as `-n NUM`" (the GNU
/// coreutils manual), which is how a script written `tail -1` names one line. An invocation that
/// names BYTES instead takes its count the same ways (`-c NUM`, `-cNUM`, `--bytes=NUM`), and one
/// naming both kinds at once is a form the utility performs nothing of.
///
/// A count written with a SIGN is not read as a count: `-n +COUNT` means "begin at line
/// COUNT" to `tail` and "all but the last COUNT" to `head`, neither of which is the count of
/// the lines kept.
fn head_extent(options: &[String]) -> Option<Extent> {
    let mut extent: Option<Extent> = None;
    for option in options {
        let read = if let Some(value) = option
            .strip_prefix("--bytes=")
            .or_else(|| option.strip_prefix("--bytes"))
            .or_else(|| option.strip_prefix("-c"))
        {
            Extent::Bytes(written_count(value)?)
        } else if let Some(value) = option
            .strip_prefix("-n")
            .or_else(|| option.strip_prefix("--lines="))
            .or_else(|| option.strip_prefix("--lines"))
        {
            Extent::Lines(written_count(value)?)
        } else {
            // The obsolescent form, whose digits follow the one dash: an option that is not
            // digits at all is no count, and so no form this module performs.
            Extent::Lines(written_count(option.strip_prefix('-')?)?)
        };
        // One kind at a time: an invocation naming lines AND bytes writes neither selection.
        if extent.is_some_and(|held| held != read) {
            return None;
        }
        extent = Some(read);
    }
    Some(extent.unwrap_or(Extent::Lines(DEFAULT_HEAD_LINES)))
}

/// The count `written` states, or `None` when it states none (see [`head_extent`] on a sign).
fn written_count(written: &str) -> Option<usize> {
    let written = non_empty(Some(written))?.trim();
    if written.starts_with('+') || written.starts_with('-') {
        return None;
    }
    written.parse::<usize>().ok()
}

/// What a `base64` invocation's options ask for, or `None` for an option form this module does
/// not perform.
///
/// The width option carries its value glued to it ([`Filter::read`] folds the spelling that
/// writes it as the next word into that one), written either way GNU writes it (`-w COLS`,
/// `--wrap=COLS`).
fn base64_work(options: &[String]) -> Option<Base64Work> {
    let mut work = Base64Work {
        decode: false,
        ignore_garbage: false,
        wrap: DEFAULT_BASE64_WRAP,
    };
    for option in options {
        match option.as_str() {
            "-d" | "--decode" => work.decode = true,
            "-i" | "--ignore-garbage" => work.ignore_garbage = true,
            _ => {
                let written = option
                    .strip_prefix("--wrap")
                    .map(|rest| rest.strip_prefix('=').unwrap_or(rest))
                    .or_else(|| option.strip_prefix("-w"))
                    .filter(|written| !written.is_empty())?;
                work.wrap = written.trim().parse::<usize>().ok()?;
            }
        }
    }
    Some(work)
}

/// What a `base64` invocation writes for `input`, and the standard-error line of one whose
/// input it cannot compute over.
fn base64_performed(work: Base64Work, input: &str) -> Result<String, String> {
    if work.decode {
        return base64_decoded(work, input);
    }
    Ok(base64_encoded(work, input))
}

/// The Base64 encoding of `input`, wrapped as the invocation asks.
///
/// "Wrap encoded lines after COLS character", so every line but the last is exactly that wide
/// and each is ended by the newline the utility writes; a width of `0` disables the wrapping
/// and the whole encoding is one line. An EMPTY input encodes to nothing, so nothing is
/// written for it — not even a line ending.
fn base64_encoded(work: Base64Work, input: &str) -> String {
    use ::base64::Engine as _;

    let encoded = ::base64::engine::general_purpose::STANDARD.encode(input.as_bytes());
    if encoded.is_empty() {
        return String::new();
    }
    if work.wrap == 0 || encoded.len() <= work.wrap {
        return format!("{encoded}\n");
    }
    // The encoding is Base64 alphabet, so it is ASCII and a byte boundary is a character
    // boundary.
    let mut written = String::with_capacity(encoded.len() + encoded.len() / work.wrap + 1);
    for line in encoded.as_bytes().chunks(work.wrap) {
        written.push_str(&String::from_utf8_lossy(line));
        written.push('\n');
    }
    written
}

/// What `input` decodes to, or the standard-error line of a decode that could not be made.
///
/// The line breaks an encoding wrote are not data, so they are not decoded as any: GNU's own
/// decoder ignores them, and `-i` ("ignore non-alphabet characters") extends that to every
/// character outside the alphabet. What is left has to be a Base64 encoding — anything else is
/// [`BASE64_INVALID_INPUT`] — and what it decodes to has to be text, which is what a session's
/// streams and files carry ([`BASE64_UNDECODABLE_BYTES`]).
fn base64_decoded(work: Base64Work, input: &str) -> Result<String, String> {
    use ::base64::Engine as _;

    let held: String = input
        .chars()
        .filter(|character| {
            if work.ignore_garbage {
                is_base64_alphabet(*character)
            } else {
                *character != '\n' && *character != '\r'
            }
        })
        .collect();
    let decoded = ::base64::engine::general_purpose::STANDARD
        .decode(held.as_bytes())
        .map_err(|_| BASE64_INVALID_INPUT.to_string())?;
    String::from_utf8(decoded).map_err(|_| BASE64_UNDECODABLE_BYTES.to_string())
}

/// Whether `character` is one of the Base64 alphabet or its padding, which is what a decode
/// reads and what `-i` keeps of its input (RFC 4648 table 1 and the `=` pad).
fn is_base64_alphabet(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '+' | '/' | '=')
}

/// The flavour of regular expression a `grep` invocation's pattern is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavour {
    /// The default: "interpret PATTERNS as basic regular expressions".
    Basic,
    /// `-E`: "interpret PATTERNS as extended regular expressions".
    Extended,
    /// `-F`: "interpret PATTERNS as fixed strings".
    Fixed,
}

/// The characters a BASIC regular expression gives no special meaning to, and which the
/// engine's own syntax does: a basic pattern that carries one carries it as a literal, so it is
/// escaped before the engine reads it.
const LITERAL_IN_BASIC: [char; 7] = ['+', '?', '|', '(', ')', '{', '}'];

/// The escapes a BASIC regular expression gives the meaning the engine gives the character
/// ITSELF, as `(the character the escape spells, what the engine reads for it)`.
///
/// They are the other half of [`LITERAL_IN_BASIC`]: such an expression holds each of those
/// characters as a literal and gives its ESCAPED spelling the special meaning an extended
/// expression gives the bare character — "in basic regular expressions the meta-characters `?`,
/// `+`, `{`, `|`, `(`, and `)` lose their special meaning; instead use the backslashed versions
/// `\?`, `\+`, `\{`, `\|`, `\(`, and `\)`" (GNU grep manual, "Basic vs Extended Regular
/// Expressions", which is the grep the images these sessions stand for carry). So a pattern
/// written for that grep — `grep -o '[0-9]\+'` — matches here what it matches there.
const BASIC_ESCAPES: [(char, char); 7] = [
    ('(', '('),
    (')', ')'),
    ('{', '{'),
    ('}', '}'),
    ('|', '|'),
    ('+', '+'),
    ('?', '?'),
];

/// The `grep` invocation `options` and `operands` state, or `None` for an option, operand or
/// combination this module does not perform (see the module docs).
///
/// The pattern is the one an option named (`-e PATTERN`, `--regexp=PATTERN`), or the FIRST
/// operand when no option named one — which is how the utility's own usage reads it — and the
/// one file operand after it is the input.
fn grep_filter(options: &[String], operands: &[String]) -> Option<Filter> {
    let mut work = GrepWork {
        pattern: String::new(),
        ignore_case: false,
        invert: false,
        count: false,
        quiet: false,
        only_matching: false,
        line_number: false,
    };
    let mut flavour = Flavour::Basic;
    let mut written: Option<String> = None;
    for option in options {
        if let Some(pattern) = long_pattern(option) {
            // ONE pattern: several of them select out of one input in a way this module does
            // not write.
            if written.replace(pattern.to_string()).is_some() {
                return None;
            }
            continue;
        }
        if let Some(name) = option.strip_prefix("--") {
            match name {
                "ignore-case" => work.ignore_case = true,
                "invert-match" => work.invert = true,
                "count" => work.count = true,
                "quiet" | "silent" => work.quiet = true,
                "only-matching" => work.only_matching = true,
                "line-number" => work.line_number = true,
                "extended-regexp" => flavour = Flavour::Extended,
                "fixed-strings" => flavour = Flavour::Fixed,
                "basic-regexp" => flavour = Flavour::Basic,
                _ => return None,
            }
            continue;
        }
        // Several valueless flags written as one word, as `-qv` is.
        for flag in option.strip_prefix('-')?.chars() {
            match flag {
                'i' => work.ignore_case = true,
                'v' => work.invert = true,
                'c' => work.count = true,
                'q' => work.quiet = true,
                'o' => work.only_matching = true,
                'n' => work.line_number = true,
                'E' => flavour = Flavour::Extended,
                'F' => flavour = Flavour::Fixed,
                'G' => flavour = Flavour::Basic,
                _ => return None,
            }
        }
    }
    // "print only the matched parts of a matching line" has nothing to write for a line that
    // was selected because it did NOT match, so the two together are not a form the utility
    // performs.
    if work.only_matching && work.invert {
        return None;
    }
    let mut operands = operands.iter();
    let pattern = match written {
        Some(pattern) => pattern,
        None => operands.next()?.clone(),
    };
    work.pattern = grep_pattern(&pattern, flavour)?;
    let file = operands
        .next()
        .filter(|operand| operand.as_str() != STANDARD_INPUT_LABEL)
        .cloned();
    // ONE input at a time, like every other utility here.
    if operands.next().is_some() {
        return None;
    }
    // A pattern the engine cannot read is an invocation this module performs nothing of,
    // rather than one that selects nothing.
    grep_expression(&work)?;
    Some(Filter {
        work: Work::Grep(work),
        file,
    })
}

/// The pattern a LONG option named, in either spelling the utility takes it in — and the one a
/// `-e` carried, which [`Filter::read`] has already glued to the option.
fn long_pattern(option: &str) -> Option<&str> {
    if let Some(pattern) = option.strip_prefix("--regexp=") {
        return Some(pattern);
    }
    if option.starts_with("--") {
        return None;
    }
    non_empty(option.strip_prefix("-e"))
}

/// `written` as the pattern source the engine reads, in the flavour a `-E` selects and the
/// basic one every utility of this family reads by default — the ONE translation of those two
/// flavours this workspace has, shared with the stream editor beside this module
/// ([`super::posix_shell_stream_editor`]), so a pattern written for either utility matches the
/// same text under both.
#[must_use]
pub fn expression_source(written: &str, extended: bool) -> Option<String> {
    grep_pattern(
        written,
        if extended {
            Flavour::Extended
        } else {
            Flavour::Basic
        },
    )
}

/// `written` as the pattern source the engine reads, for the flavour the invocation asked for,
/// or `None` for a pattern this module does not perform.
///
/// A FIXED string is escaped whole, so every character of it matches itself. An EXTENDED
/// expression is what the engine reads already. A BASIC one differs from it in exactly the
/// characters above, each way round: the ones it holds as literals are escaped
/// ([`LITERAL_IN_BASIC`]), and the ESCAPED spelling of each of them is the one that carries the
/// meaning ([`BASIC_ESCAPES`]).
fn grep_pattern(written: &str, flavour: Flavour) -> Option<String> {
    match flavour {
        Flavour::Fixed => Some(::regex::escape(written)),
        Flavour::Extended => Some(written.to_string()),
        Flavour::Basic => {
            let mut source = String::with_capacity(written.len());
            let mut characters = written.chars();
            while let Some(character) = characters.next() {
                if character == '\\' {
                    let Some(escaped) = characters.next() else {
                        // A trailing backslash escapes nothing, so it is the character itself.
                        source.push_str(r"\\");
                        continue;
                    };
                    match BASIC_ESCAPES
                        .iter()
                        .find(|(spelled, _)| *spelled == escaped)
                    {
                        // The escaped spelling of a character this flavour holds as a literal
                        // is the one that carries the meaning, so the engine reads the
                        // character itself for it.
                        Some((_, reads_as)) => source.push(*reads_as),
                        // Every other escape a basic expression and the engine agree on
                        // (`\.`, `\*`, `\\`) is carried through as written.
                        None => {
                            source.push(character);
                            source.push(escaped);
                        }
                    }
                    continue;
                }
                if LITERAL_IN_BASIC.contains(&character) {
                    source.push('\\');
                }
                source.push(character);
            }
            Some(source)
        }
    }
}

/// How large a compiled expression one `grep` pattern may produce, and how large the matcher's
/// own cache may grow for it.
///
/// CHOSEN, not a `grep` limit: the pattern is caller-supplied text, so what COMPILING one may
/// cost this process is bounded here rather than by the pattern's own length — a pattern past
/// it is one this module does not perform. The matching side needs no bound of its own: the
/// engine matches in time linear in the input, and the input is a session's file or stream,
/// bounded by that session ([`crate::posix_shell_session`]).
const MAX_PATTERN_BYTES: usize = 64 * 1024;

/// The expression `work`'s pattern compiles to, and `None` when the engine cannot read it or it
/// compiles past [`MAX_PATTERN_BYTES`].
fn grep_expression(work: &GrepWork) -> Option<::regex::Regex> {
    ::regex::RegexBuilder::new(&work.pattern)
        .case_insensitive(work.ignore_case)
        .size_limit(MAX_PATTERN_BYTES)
        .dfa_size_limit(MAX_PATTERN_BYTES)
        .build()
        .ok()
}

/// What a `grep` invocation writes for `input`, and the selection its status follows from.
///
/// "Print lines that match patterns": a line is SELECTED when the pattern matches it, or — for
/// `-v` — when it does not, and what is written is the selected lines themselves, their count
/// (`-c`), the matching parts alone (`-o`), each prefixed by its line number (`-n`), or nothing
/// at all (`-q`). The status is the selection, whatever was written.
fn grep_performed(work: &GrepWork, input: &str) -> Result<Selection, String> {
    let expression = grep_expression(work).ok_or_else(|| {
        format!(
            "{GREP_COMMAND}: {}: Invalid regular expression",
            work.pattern
        )
    })?;
    let mut written = String::new();
    let mut selected = 0_usize;
    for (index, line) in lines_of(input).iter().enumerate() {
        if expression.is_match(line) == work.invert {
            continue;
        }
        selected = selected.saturating_add(1);
        if work.quiet || work.count {
            continue;
        }
        let number = index.saturating_add(1);
        if work.only_matching {
            // "print only the matched (non-empty) parts of a matching line, with each such
            // part on a separate output line".
            for found in expression.find_iter(line).filter(|found| !found.is_empty()) {
                if work.line_number {
                    written.push_str(&format!("{number}:"));
                }
                written.push_str(found.as_str());
                written.push('\n');
            }
            continue;
        }
        if work.line_number {
            written.push_str(&format!("{number}:"));
        }
        written.push_str(line);
        written.push('\n');
    }
    if work.count && !work.quiet {
        written = format!("{selected}\n");
    }
    Ok(Selection {
        written,
        selected: Some(selected > 0),
    })
}

/// The positions one `cut` list names, as the ranges it is written with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ranges(Vec<(usize, Option<usize>)>);

impl Ranges {
    /// Whether the position `index` — ONE-based, as the utility's lists are written — is
    /// selected.
    fn holds(&self, index: usize) -> bool {
        self.0
            .iter()
            .any(|(low, high)| index >= *low && high.is_none_or(|high| index <= high))
    }
}

/// The ranges `list` names — `N`, `N-M`, `-M` and `N-`, separated by commas — or `None` for a
/// list this module does not read.
fn ranges_of(list: &str) -> Option<Ranges> {
    let mut ranges = Vec::new();
    for written in list.split(',') {
        let written = written.trim();
        if written.is_empty() {
            return None;
        }
        let range = match written.split_once('-') {
            // `N`: that one position.
            None => {
                let only = written.parse::<usize>().ok()?;
                (only, Some(only))
            }
            // `-M`: from the first position through M.
            Some(("", high)) => (1, Some(high.parse::<usize>().ok()?)),
            // `N-`: from N through the end of the line.
            Some((low, "")) => (low.parse::<usize>().ok()?, None),
            // `N-M`.
            Some((low, high)) => (low.parse::<usize>().ok()?, Some(high.parse::<usize>().ok()?)),
        };
        // A position is one-based, and a range whose end is before its start names nothing the
        // utility would select.
        if range.0 == 0 || range.1.is_some_and(|high| high < range.0) {
            return None;
        }
        ranges.push(range);
    }
    (!ranges.is_empty()).then_some(Ranges(ranges))
}

/// Every line of `input`, without the newline that ended it — a last line with no newline is
/// still a line.
fn lines_of(input: &str) -> Vec<&str> {
    if input.is_empty() {
        return Vec::new();
    }
    input
        .strip_suffix('\n')
        .unwrap_or(input)
        .split('\n')
        .collect()
}

/// The delimiter `paste` joins lines with when the invocation names none: "instead of TABs" is
/// what `-d` replaces, so a TAB is the one it uses.
const DEFAULT_PASTE_DELIMITER: char = '\t';

/// What one `paste` invocation asks for, or `None` for an option form it does not perform.
///
/// The letters are read one by one, because that is how the utility reads them: `-sd+` carries
/// the two `-s` and `-d +` ask for, and the list a `d` takes is the rest of its own word
/// ([`Filter::read`] has already folded the spelling that writes it as the next word).
fn paste_work(options: &[String]) -> Option<PasteWork> {
    let mut serial = false;
    let mut delimiters: Option<Vec<char>> = None;
    for option in options {
        if option == "--serial" {
            serial = true;
            continue;
        }
        if let Some(list) = option.strip_prefix("--delimiters") {
            delimiters = Some(delimiter_list(list.strip_prefix('=').unwrap_or(list))?);
            continue;
        }
        let mut letters = option.strip_prefix('-')?.chars();
        while let Some(letter) = letters.next() {
            match letter {
                's' => serial = true,
                'd' => {
                    let list: String = letters.by_ref().collect();
                    delimiters = Some(delimiter_list(&list)?);
                }
                _ => return None,
            }
        }
    }
    Some(PasteWork {
        serial,
        delimiters: delimiters.unwrap_or_else(|| vec![DEFAULT_PASTE_DELIMITER]),
    })
}

/// The characters a `-d LIST` names, with the escapes the utility reads: `\n`, `\t`, `\\` and
/// `\0`, which is "empty string (not a null character)" and so names no delimiter at all.
///
/// `None` for a list carrying an escape the utility does not read, which is a form this module
/// does not perform.
fn delimiter_list(list: &str) -> Option<Vec<char>> {
    let mut delimiters: Vec<char> = Vec::new();
    let mut characters = list.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            delimiters.push(character);
            continue;
        }
        match characters.next()? {
            'n' => delimiters.push('\n'),
            't' => delimiters.push('\t'),
            '\\' => delimiters.push('\\'),
            '0' => {}
            _ => return None,
        }
    }
    Some(delimiters)
}

/// What `paste` writes for `input`: its lines unchanged, or all of them on ONE line joined by
/// the delimiters the invocation named, cycling through them as the utility does.
///
/// A list naming no delimiter at all joins the lines with nothing, and an input holding no line
/// has nothing to write.
fn pasted(work: &PasteWork, input: &str) -> String {
    let lines = lines_of(input);
    if !work.serial {
        // One input read "in parallel" is one column, so every line is its own output line.
        return lines.iter().map(|line| format!("{line}\n")).collect();
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut written = String::new();
    for (at, line) in lines.iter().enumerate() {
        if at > 0 && !work.delimiters.is_empty() {
            let cycled = at.saturating_sub(1) % work.delimiters.len();
            if let Some(delimiter) = work.delimiters.get(cycled) {
                written.push(*delimiter);
            }
        }
        written.push_str(line);
    }
    written.push('\n');
    written
}

/// The options `bc` is invoked with that it performs: the one that keeps its own banner off its
/// output, which this utility never writes anyway, and the one that asks for the standard
/// warnings.
///
/// `None` for every other option — including the one that loads the MATH LIBRARY (`-l`), which
/// changes the scale every expression is computed at and defines functions of its own.
fn calculator_performs(options: &[String]) -> Option<()> {
    options
        .iter()
        .all(|option| CALCULATOR_OPTIONS.contains(&option.as_str()))
        .then_some(())
}

/// Those options: "-q, --quiet  Do not print the normal GNU bc welcome" and
/// "-s, --standard  Process exactly the POSIX bc language", which is the language below.
const CALCULATOR_OPTIONS: &[&str] = &["-q", "--quiet", "-s", "--standard"];

/// What `bc` writes to standard error for a line it does not evaluate, and the label it names
/// the input by when it was read from standard input: "(standard_in) 1: syntax error" is the
/// whole of what the utility writes for one.
pub const CALCULATOR_SYNTAX_ERROR: &str = "syntax error";
const CALCULATOR_INPUT_LABEL: &str = "(standard_in)";

/// The operator this language gives a meaning the shared evaluator does not: in this language
/// `^` is "the exponentiation operator" and in the shell's arithmetic it is the bitwise
/// exclusive or, so a line carrying it is not a line that evaluator can be asked about.
const EXPONENTIATION_OPERATOR: char = '^';

/// How many levels of ONE expression are evaluated, and how many bytes of a line are read as
/// one.
///
/// Both are the EMULATOR's own numbers: the input is caller-supplied text, and reading and
/// evaluating an expression costs a level of recursion per operator in it, so what one line can
/// make this process spend is bounded here rather than by the text. Far above the terms a
/// program sums a column of values into (`seq 1 100 | paste -sd+ | bc`) and far below what
/// would cost this process anything noticeable.
const MOST_CALCULATOR_DEPTH: usize = 1_024;
const MOST_CALCULATOR_LINE_BYTES: usize = 4_096;

/// The character a nested GROUP of that language opens with, and how many of them ONE line may
/// carry.
///
/// READING an expression costs the grammar a level of recursion per group the line nests, and
/// that happens before any depth the EVALUATION is bounded by applies — so the groups are
/// counted here, WITHOUT parsing, the way the shared session counts them for a line of a program
/// ([`crate::posix_shell_session`]). A count of the opening characters can only be higher than
/// the depth a parse descends to and never lower, so it refuses a line and never admits one, and
/// it is the same number that session holds a line to.
const CALCULATOR_GROUP_INDICATOR: char = '(';
const MOST_CALCULATOR_GROUPS: usize = 64;

/// How many variables ONE run of it holds, for the same reason.
const MOST_CALCULATOR_VARIABLES: usize = 64;

/// The variables one run of `bc` holds: the ones its own input assigned, which is the whole of
/// the state such a run has.
#[derive(Debug, Default)]
struct CalculatorVariables(::std::collections::BTreeMap<String, String>);

impl crate::posix_shell_arithmetic::ArithmeticVariables for CalculatorVariables {
    fn arithmetic_value(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }

    fn set_arithmetic_value(&mut self, name: &str, value: i64) -> bool {
        if !self.0.contains_key(name) && self.0.len() >= MOST_CALCULATOR_VARIABLES {
            return false;
        }
        self.0.insert(name.to_string(), value.to_string());
        true
    }
}

/// What `bc` writes for `input`, which was read from `label`: the value of each expression line
/// of it, one per line.
///
/// A line that only ASSIGNS writes nothing — an assignment is a statement of this language
/// rather than an expression whose value is written — and a blank line writes nothing either.
/// `Err` is the utility's own syntax error, naming the line it was read at, which is what it
/// writes for a line this module does not evaluate.
fn calculated(label: &str, input: &str) -> Result<String, String> {
    let named = if label == STANDARD_INPUT_LABEL {
        CALCULATOR_INPUT_LABEL.to_string()
    } else {
        label.to_string()
    };
    let mut variables = CalculatorVariables::default();
    let mut written = String::new();
    for (at, line) in lines_of(input).iter().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let number = at.saturating_add(1);
        let Some(value) = evaluated_expression(line, &mut variables) else {
            return Err(format!("{named} {number}: {CALCULATOR_SYNTAX_ERROR}\n"));
        };
        if let Some(value) = value {
            written.push_str(&format!("{value}\n"));
        }
    }
    Ok(written)
}

/// What an `od` invocation's options ask for, or `None` for an option or a type string this
/// utility performs none of.
///
/// The spellings are the utility's own: the base of the offsets (`-A o|d|x|n`), the type string
/// (`-t x1`, with the one-letter shorthands `-b`, `-c`, `-d`, `-o` and `-x` the utility
/// documents for the common ones), the bytes read and skipped (`-N`, `-j`), and `-v`. A type
/// string naming SEVERAL types writes several lines per block, which does not follow from one
/// input the way every other form here does, so it is not performed.
fn dump_work(options: &[String]) -> Option<DumpWork> {
    // "Output format … default is `-t oS`": octal units of two bytes, with octal offsets.
    let mut work = DumpWork {
        offsets: Some(DumpBase::Octal),
        unit: DumpUnit::Numbers {
            base: DumpBase::Octal,
            signed: false,
            size: 2,
        },
        count: None,
        skip: 0,
        every_line: false,
    };
    let mut named_unit = false;
    for option in options {
        let (name, value) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (option.as_str(), None),
        };
        match (name, value) {
            ("-v" | "--output-duplicates", None) => work.every_line = true,
            ("-b", None) => work.unit = dump_unit("o1")?,
            ("-c", None) => work.unit = dump_unit("c")?,
            ("-d", None) => work.unit = dump_unit("u2")?,
            ("-o", None) => work.unit = dump_unit("o2")?,
            ("-x", None) => work.unit = dump_unit("x2")?,
            ("--format", Some(stated)) => {
                work.unit = dump_unit(&stated)?;
                named_unit = true;
            }
            ("--address-radix", Some(stated)) => work.offsets = dump_offsets(&stated)?,
            ("--read-bytes", Some(stated)) => work.count = Some(stated.parse().ok()?),
            ("--skip-bytes", Some(stated)) => work.skip = stated.parse().ok()?,
            _ => {
                // The short options whose value the invocation glued to them, which is the one
                // shape `Filter::read` folds both spellings into.
                if let Some(stated) = option.strip_prefix("-t") {
                    if named_unit {
                        return None;
                    }
                    work.unit = dump_unit(stated)?;
                    named_unit = true;
                    continue;
                }
                if let Some(stated) = option.strip_prefix("-A") {
                    work.offsets = dump_offsets(stated)?;
                    continue;
                }
                if let Some(stated) = option.strip_prefix("-N") {
                    work.count = Some(stated.parse().ok()?);
                    continue;
                }
                if let Some(stated) = option.strip_prefix("-j") {
                    work.skip = stated.parse().ok()?;
                    continue;
                }
                return None;
            }
        }
    }
    Some(work)
}

/// The base the offsets `stated` asks for, `None` for the `n` that asks for none — and no base
/// at all for a value this utility has none for.
fn dump_offsets(stated: &str) -> Option<Option<DumpBase>> {
    match stated {
        // "n — none; do not print offsets at all".
        "n" | "none" => Some(None),
        _ => Some(Some(dump_base(stated)?)),
    }
}

/// The base `stated` names: "o for octal, d for decimal, x for hexadecimal".
fn dump_base(stated: &str) -> Option<DumpBase> {
    match stated {
        "o" | "octal" => Some(DumpBase::Octal),
        "d" | "decimal" => Some(DumpBase::Decimal),
        "x" | "hex" | "hexadecimal" => Some(DumpBase::Hexadecimal),
        _ => None,
    }
}

/// The unit the type string `stated` names — one type, whose letter is the form and whose
/// digits are the bytes one unit covers — and `None` for a type string this utility performs
/// none of.
fn dump_unit(stated: &str) -> Option<DumpUnit> {
    let mut letters = stated.chars();
    let letter = letters.next()?;
    let digits: String = letters.collect();
    if letter == 'c' {
        // "c — printable characters or backslash escapes", which carries no size.
        return digits.is_empty().then_some(DumpUnit::Characters);
    }
    let (base, signed) = match letter {
        'x' => (DumpBase::Hexadecimal, false),
        'o' => (DumpBase::Octal, false),
        'u' => (DumpBase::Decimal, false),
        'd' => (DumpBase::Decimal, true),
        _ => return None,
    };
    // "SIZE … bytes per integer", written as the number itself or as one of the letters the
    // utility documents for the sizes of C's own integers.
    let size = match digits.as_str() {
        "" | "4" | "I" | "L" => 4,
        "1" | "C" => 1,
        "2" | "S" => 2,
        "8" => 8,
        _ => return None,
    };
    Some(DumpUnit::Numbers { base, signed, size })
}

/// What `od` writes for the `bytes` it read, under `work`.
///
/// The bytes are the input's own ([`DUMP_COMMAND`]): the part of them `-j` and `-N` select,
/// written [`DUMP_BYTES_PER_LINE`] to a line behind the offset of the line's first byte, and
/// closed by the offset the dump ended at — "the last line is the offset of the end of the
/// input".
fn dumped(work: DumpWork, bytes: &[u8]) -> String {
    let from = work.skip.min(bytes.len());
    let selected = &bytes[from..];
    let selected = match work.count {
        Some(count) => &selected[..count.min(selected.len())],
        None => selected,
    };
    let mut written = String::new();
    let mut previous: Option<String> = None;
    let mut suppressing = false;
    for (block, line) in selected.chunks(DUMP_BYTES_PER_LINE).enumerate() {
        let units = dumped_line(work.unit, line);
        let at = from + block * DUMP_BYTES_PER_LINE;
        if !work.every_line && previous.as_deref() == Some(units.as_str()) {
            if !suppressing {
                written.push_str(&format!("{DUMP_DUPLICATE_LINE}\n"));
                suppressing = true;
            }
            continue;
        }
        suppressing = false;
        previous = Some(units.clone());
        match work.offsets {
            Some(base) => written.push_str(&format!("{}{units}\n", dumped_offset(base, at))),
            None => written.push_str(&format!("{units}\n")),
        }
    }
    // The offset the input ended at, which the utility writes on a line of its own — and
    // nothing at all for the invocation that asked for no offsets.
    if let Some(base) = work.offsets {
        written.push_str(&format!(
            "{}\n",
            dumped_offset(base, from + selected.len()).trim_end()
        ));
    }
    written
}

/// The OFFSET leading a line of the dump, in `base`, in the width the utility writes one in
/// ([`DUMP_OFFSET_DIGITS`]).
fn dumped_offset(base: DumpBase, at: usize) -> String {
    match base {
        DumpBase::Octal => format!("{at:0digits$o}", digits = DUMP_OFFSET_DIGITS),
        DumpBase::Decimal => format!("{at:0digits$}", digits = DUMP_OFFSET_DIGITS),
        DumpBase::Hexadecimal => format!("{at:0digits$x}", digits = DUMP_OFFSET_DIGITS),
    }
}

/// The units of ONE line of the dump: each one behind a space, in the width its form is written
/// in, which is what lines the columns of the dump up — a value in a base carrying every digit
/// of its unit and a decimal value right-aligned.
///
/// A unit the line has not enough bytes left for is completed with zero bytes, which is what
/// the utility reads for the end of an input that does not fill one.
fn dumped_line(unit: DumpUnit, line: &[u8]) -> String {
    let mut written = String::new();
    match unit {
        DumpUnit::Characters => {
            for byte in line {
                written.push_str(&format!(" {:>3}", dumped_character(*byte)));
            }
        }
        DumpUnit::Numbers { base, signed, size } => {
            for group in line.chunks(size) {
                let mut held = [0_u8; 8];
                held[..group.len()].copy_from_slice(group);
                let value = u64::from_le_bytes(held);
                let width = dumped_unit_width(base, signed, size);
                let number = dumped_number(base, signed, size, value);
                // A number written in a BASE carries every digit of its unit (" 0a" for a
                // byte of ten), and one written as a decimal value is right-aligned in its
                // column — which is how each of them is padded to the width above.
                if signed || base == DumpBase::Decimal {
                    written.push_str(&format!(" {number:>width$}"));
                } else {
                    written.push_str(&format!(" {number:0>width$}"));
                }
            }
        }
    }
    written
}

/// One unit's value, as the form its base and its signedness ask for.
fn dumped_number(base: DumpBase, signed: bool, size: usize, value: u64) -> String {
    if signed {
        // The unit's bits read as a signed value of that many bytes, which is what `d` writes.
        let bits = u32::try_from(size * 8).unwrap_or(64);
        let signed_value = if bits >= 64 {
            i64::from_ne_bytes(value.to_ne_bytes())
        } else {
            let shift = 64 - bits;
            i64::from_ne_bytes((value << shift).to_ne_bytes()) >> shift
        };
        return signed_value.to_string();
    }
    match base {
        DumpBase::Octal => format!("{value:o}"),
        DumpBase::Decimal => value.to_string(),
        DumpBase::Hexadecimal => format!("{value:x}"),
    }
}

/// How wide one unit's column is: the digits the widest value of that size takes in that base,
/// which is the width the utility pads every unit to.
fn dumped_unit_width(base: DumpBase, signed: bool, size: usize) -> usize {
    let bits = u32::try_from(size * 8).unwrap_or(64);
    if signed {
        // The widest signed value of that size, with room for its sign.
        let widest = 1_i128 << (bits - 1);
        return format!("-{widest}").len();
    }
    let widest = (1_u128 << bits) - 1;
    match base {
        DumpBase::Octal => format!("{widest:o}").len(),
        DumpBase::Decimal => widest.to_string().len(),
        DumpBase::Hexadecimal => format!("{widest:x}").len(),
    }
}

/// One byte as the `c` type writes it: "printable characters or backslash escapes" — the escape
/// the utility spells a control character with, the character itself where it is printable, and
/// the byte's octal value otherwise.
fn dumped_character(byte: u8) -> String {
    for (value, escape) in DUMP_CHARACTER_ESCAPES {
        if byte == value {
            return escape.to_string();
        }
    }
    if byte.is_ascii_graphic() || byte == b' ' {
        return char::from(byte).to_string();
    }
    format!("{byte:03o}")
}

/// The escapes the `c` type writes a control character with, as the utility spells them.
const DUMP_CHARACTER_ESCAPES: [(u8, &str); 8] = [
    (0, "\\0"),
    (7, "\\a"),
    (8, "\\b"),
    (9, "\\t"),
    (10, "\\n"),
    (11, "\\v"),
    (12, "\\f"),
    (13, "\\r"),
];

/// The value of ONE line of that language: `Some(Some(value))` for an expression, `Some(None)`
/// for a line that only assigns — which writes nothing — and `None` for a line this module does
/// not evaluate.
fn evaluated_expression(line: &str, variables: &mut CalculatorVariables) -> Option<Option<i64>> {
    if line.len() > MOST_CALCULATOR_LINE_BYTES || line.contains(EXPONENTIATION_OPERATOR) {
        return None;
    }
    // The groups the line nests, counted before anything parses it
    // ([`MOST_CALCULATOR_GROUPS`]).
    if line.matches(CALCULATOR_GROUP_INDICATOR).count() > MOST_CALCULATOR_GROUPS {
        return None;
    }
    let parsed = ::brush_parser::arithmetic::parse(line).ok()?;
    let value =
        crate::posix_shell_arithmetic::evaluate(&parsed, MOST_CALCULATOR_DEPTH, variables)?;
    let assigns = matches!(parsed, ::brush_parser::ast::ArithmeticExpr::Assignment(_, _));
    Some((!assigns).then_some(value))
}

/// `cut`'s selection out of each line of `input`, each written on its own line — which the
/// utility ends with a newline whether or not the input's last line carried one.
fn cut_lines(portion: &Portion, input: &str) -> String {
    let mut written = String::new();
    for line in lines_of(input) {
        match portion {
            Portion::Characters(ranges) => {
                for (index, character) in line.chars().enumerate() {
                    if ranges.holds(index.saturating_add(1)) {
                        written.push(character);
                    }
                }
            }
            Portion::Fields {
                ranges,
                delimiter,
            } => {
                let fields: Vec<&str> = line.split(*delimiter).collect();
                // "Lines with no delimiters are passed through untouched", which is the
                // utility's default without `-s`.
                if fields.len() == 1 {
                    written.push_str(line);
                } else {
                    let selected: Vec<&str> = fields
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| ranges.holds(index.saturating_add(1)))
                        .map(|(_, field)| *field)
                        .collect();
                    written.push_str(&selected.join(&delimiter.to_string()));
                }
            }
        }
        written.push('\n');
    }
    written
}

/// The first lines or bytes of `input` the invocation keeps.
fn head_of(extent: Extent, input: &str) -> String {
    match extent {
        Extent::Lines(lines) => first_lines(lines, input),
        Extent::Bytes(bytes) => first_bytes(bytes, input),
    }
}

/// The last lines or bytes of it.
fn tail_of(extent: Extent, input: &str) -> String {
    match extent {
        Extent::Lines(lines) => last_lines(lines, input),
        Extent::Bytes(bytes) => last_bytes(bytes, input),
    }
}

/// The first `bytes` bytes of `input`, cut on a character boundary.
///
/// A session's streams and files carry TEXT, so what a utility writes is text as well: a cut
/// inside a character would be neither the bytes the invocation named nor text, so the cut falls
/// back to the boundary before it — which, for the single-byte characters a payload read off a
/// device comes to, is exactly the count named.
fn first_bytes(bytes: usize, input: &str) -> String {
    let mut cut = bytes.min(input.len());
    while cut > 0 && !input.is_char_boundary(cut) {
        cut -= 1;
    }
    input[..cut].to_string()
}

/// ... and the last `bytes` bytes of it, cut the same way.
fn last_bytes(bytes: usize, input: &str) -> String {
    let mut from = input.len().saturating_sub(bytes);
    while from < input.len() && !input.is_char_boundary(from) {
        from = from.saturating_add(1);
    }
    input[from..].to_string()
}

/// The first `lines` lines of `input`, each with the newline it carried.
fn first_lines(lines: usize, input: &str) -> String {
    let mut written = String::new();
    let ends_with_newline = input.ends_with('\n');
    let held = lines_of(input);
    let kept = held.len().min(lines);
    for (index, line) in held.iter().take(lines).enumerate() {
        written.push_str(line);
        // The last line keeps a newline only if the input's own last line did.
        if index + 1 < kept || ends_with_newline {
            written.push('\n');
        }
    }
    written
}

/// The last `lines` lines of `input`, each with the newline it carried.
fn last_lines(lines: usize, input: &str) -> String {
    let mut written = String::new();
    let ends_with_newline = input.ends_with('\n');
    let held = lines_of(input);
    let skipped = held.len().saturating_sub(lines);
    let kept = held.len().saturating_sub(skipped);
    for (index, line) in held.iter().skip(skipped).enumerate() {
        written.push_str(line);
        // The last line keeps a newline only if the input's own last line did.
        if index + 1 < kept || ends_with_newline {
            written.push('\n');
        }
    }
    written
}

/// How a `sort` invocation's options say its lines are compared, or `None` for an option form
/// this module does not perform (see the module docs).
fn sort_work(options: &[String]) -> Option<SortWork> {
    let mut work = SortWork {
        reverse: false,
        unique: false,
        numeric: false,
        fold_case: false,
        ignore_blanks: false,
    };
    for option in options {
        if let Some(name) = option.strip_prefix("--") {
            match name {
                "reverse" => work.reverse = true,
                "unique" => work.unique = true,
                "numeric-sort" => work.numeric = true,
                "ignore-case" => work.fold_case = true,
                "ignore-leading-blanks" => work.ignore_blanks = true,
                _ => return None,
            }
            continue;
        }
        // Several valueless flags written as one word, as `-nr` is.
        for flag in option.strip_prefix('-')?.chars() {
            match flag {
                'r' => work.reverse = true,
                'u' => work.unique = true,
                'n' => work.numeric = true,
                'f' => work.fold_case = true,
                'b' => work.ignore_blanks = true,
                _ => return None,
            }
        }
    }
    Some(work)
}

/// The lines of `input` in the order `work` compares them in, each ended by a newline — the
/// utility writes a sorted FILE, so its last line is terminated whether or not the input's
/// was.
fn sorted(work: SortWork, input: &str) -> String {
    let mut lines = lines_of(input);
    if work.unique {
        // "Output only the first of an equal run": the run is what the COMPARISON made equal,
        // so the last-resort comparison below is not applied — a line it would have ordered
        // after an equal one is a line this invocation does not write at all.
        lines.sort_by(|left, right| sort_ordering(work, left, right));
        lines.dedup_by(|left, right| {
            sort_ordering(work, left, right) == ::std::cmp::Ordering::Equal
        });
    } else {
        // Lines the comparison makes equal are then compared as the bytes they are, which is
        // the utility's own last-resort comparison and what makes one input one order.
        lines.sort_by(|left, right| {
            sort_ordering(work, left, right)
                .then_with(|| reversed(work, left.as_bytes().cmp(right.as_bytes())))
        });
    }
    let mut written = String::new();
    for line in lines {
        written.push_str(line);
        written.push('\n');
    }
    written
}

/// How `work` orders `left` against `right`: the comparison its options ask for, reversed
/// where the invocation asked for the reverse.
fn sort_ordering(work: SortWork, left: &str, right: &str) -> ::std::cmp::Ordering {
    let left_key = sort_key(work, left);
    let right_key = sort_key(work, right);
    let ordering = if work.numeric {
        // "Compare according to string numerical value", which is the value the line begins
        // with.
        numeric_value(&left_key).total_cmp(&numeric_value(&right_key))
    } else {
        left_key.as_bytes().cmp(right_key.as_bytes())
    };
    reversed(work, ordering)
}

/// `ordering` as `-r` ("reverse the result of comparisons") leaves it.
fn reversed(work: SortWork, ordering: ::std::cmp::Ordering) -> ::std::cmp::Ordering {
    if work.reverse {
        return ordering.reverse();
    }
    ordering
}

/// The part of `line` a comparison reads: the whole line, without the leading blanks `-b`
/// ignores and folded to upper case where `-f` folds it ("fold lower case to upper case
/// characters", which is the direction the utility folds in).
fn sort_key(work: SortWork, line: &str) -> ::std::borrow::Cow<'_, str> {
    let held = if work.ignore_blanks {
        line.trim_start_matches([' ', '\t'])
    } else {
        line
    };
    if work.fold_case {
        return ::std::borrow::Cow::Owned(held.to_uppercase());
    }
    ::std::borrow::Cow::Borrowed(held)
}

/// The numeric value `text` BEGINS with — leading blanks, an optional sign, digits and one
/// decimal point — and zero for text that begins with no number at all, which is the value
/// the utility compares such a line by.
fn numeric_value(text: &str) -> f64 {
    let held = text.trim_start();
    let mut end = 0;
    let mut point = false;
    for (index, character) in held.char_indices() {
        let read = match character {
            '-' | '+' => index == 0,
            '.' => !::std::mem::replace(&mut point, true),
            digit => digit.is_ascii_digit(),
        };
        if !read {
            break;
        }
        end = index.saturating_add(character.len_utf8());
    }
    held.get(..end)
        .and_then(|number| number.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// What a `uniq` invocation's options ask for, or `None` for an option form this module does
/// not perform.
fn uniq_work(options: &[String]) -> Option<UniqWork> {
    let mut work = UniqWork {
        count: false,
        repeated: false,
        unique: false,
        ignore_case: false,
    };
    for option in options {
        if let Some(name) = option.strip_prefix("--") {
            match name {
                "count" => work.count = true,
                "repeated" => work.repeated = true,
                "unique" => work.unique = true,
                "ignore-case" => work.ignore_case = true,
                _ => return None,
            }
            continue;
        }
        for flag in option.strip_prefix('-')?.chars() {
            match flag {
                'c' => work.count = true,
                'd' => work.repeated = true,
                'u' => work.unique = true,
                'i' => work.ignore_case = true,
                _ => return None,
            }
        }
    }
    Some(work)
}

/// The width `uniq -c` writes the number of occurrences in before the line itself, which is
/// the field the utility writes it in, followed by one space.
const UNIQ_COUNT_WIDTH: usize = 7;

/// One line per RUN of adjacent equal lines of `input` — "filter adjacent matching lines".
///
/// WHICH runs are written is what the options narrow: every run by default, the ones that
/// repeat under `-d`, the lines that do not repeat under `-u`, and none at all under both,
/// since no line is both repeated and unique. `-c` writes the number of occurrences before
/// each line it writes.
fn uniq_lines(work: UniqWork, input: &str) -> String {
    let mut runs: Vec<(&str, usize)> = Vec::new();
    for line in lines_of(input) {
        match runs.last_mut() {
            Some((held, count)) if uniq_equal(work, held, line) => {
                *count = count.saturating_add(1);
            }
            _ => runs.push((line, 1)),
        }
    }
    let mut written = String::new();
    for (line, count) in runs {
        let repeated = count > 1;
        let wanted = match (work.repeated, work.unique) {
            (true, true) => false,
            (true, false) => repeated,
            (false, true) => !repeated,
            (false, false) => true,
        };
        if !wanted {
            continue;
        }
        if work.count {
            written.push_str(&format!(
                "{count:>width$} {line}\n",
                width = UNIQ_COUNT_WIDTH
            ));
            continue;
        }
        written.push_str(line);
        written.push('\n');
    }
    written
}

/// Whether `uniq` reads `left` and `right` as the same line: the same characters, folded
/// where `-i` ("ignore differences in case when comparing") folds them.
fn uniq_equal(work: UniqWork, left: &str, right: &str) -> bool {
    if work.ignore_case {
        // Folded character by character, so a long line costs no allocation.
        return left
            .chars()
            .flat_map(char::to_uppercase)
            .eq(right.chars().flat_map(char::to_uppercase));
    }
    left == right
}

/// How many characters one `tr` SET may expand to. CHOSEN, not a `tr` limit: a set is
/// caller-supplied text and a range in it expands to every character between its ends, so
/// what expanding one may cost this process is bounded here — a set past it is one this
/// module does not perform.
const MAX_SET_CHARACTERS: usize = 64 * 1024;

/// The two classes a translation's SET2 may name, which are the only ones the utility itself
/// admits there: "when translating, the only character classes that may appear in SET2 are
/// `upper` and `lower`".
const CASE_CLASSES: [&str; 2] = ["lower", "upper"];

/// What a `tr` invocation does, or `None` for an option or operand form this module does not
/// perform (see the module docs).
///
/// WHICH operand is which is the utility's own usage: `tr SET1 SET2` translates, `tr -d SET1`
/// deletes, `tr -s SET` squeezes, `tr -s SET1 SET2` translates and then squeezes SET2, and
/// `tr -d SET1 SET2` deletes SET1 and squeezes SET2 — the one form that takes two sets with
/// `-d`. `-c` qualifies SET1 of whichever of those the invocation asked for, except a
/// TRANSLATION, which is a form this module performs nothing of under it (see the module docs).
fn translate_work(options: &[String], operands: &[String]) -> Option<TranslateWork> {
    let mut delete = false;
    let mut squeeze = false;
    let mut complement = false;
    for option in options {
        if let Some(name) = option.strip_prefix("--") {
            match name {
                "delete" => delete = true,
                "squeeze-repeats" => squeeze = true,
                "complement" => complement = true,
                _ => return None,
            }
            continue;
        }
        for flag in option.strip_prefix('-')?.chars() {
            match flag {
                'd' => delete = true,
                's' => squeeze = true,
                // "-c, -C, --complement: use the complement of SET1".
                'c' | 'C' => complement = true,
                _ => return None,
            }
        }
    }
    // Every form names SET1; a second operand is SET2 of a TRANSLATION only where the
    // invocation translates, and the set whose repeats are squeezed otherwise.
    let translating = !delete && operands.len() == 2;
    let first = expanded_set(operands.first()?, false)?;
    let second = match operands.get(1) {
        Some(written) => Some(expanded_set(written, translating)?),
        None => None,
    };
    if operands.len() > 2 {
        return None;
    }
    let work = match (delete, squeeze, second) {
        (false, false, Some(second)) => TranslateWork {
            translate: Some(mapping(first, second)?),
            delete: None,
            squeeze: None,
            complement,
        },
        (false, true, None) => TranslateWork {
            translate: None,
            delete: None,
            squeeze: Some(first),
            complement,
        },
        (false, true, Some(second)) => TranslateWork {
            translate: Some(mapping(first, second.clone())?),
            delete: None,
            squeeze: Some(second),
            complement,
        },
        (true, false, None) => TranslateWork {
            translate: None,
            delete: Some(first),
            squeeze: None,
            complement,
        },
        (true, true, Some(second)) => TranslateWork {
            translate: None,
            delete: Some(first),
            squeeze: Some(second),
            complement,
        },
        // A translation needs two sets and a deletion alone takes one: every other
        // combination names more or fewer sets than the work it asked for.
        _ => return None,
    };
    // The complement of a set this module TRANSLATES from would have to be written in the
    // order of the whole character repertoire the utility's locale holds, which is not the
    // sets the invocation wrote: that form is performed by nothing here.
    if work.complement && work.translate.is_some() {
        return None;
    }
    Some(work)
}

/// SET1 and the character each of its own is written as: the one at the same position of
/// SET2, which is "extended by repeating its last character" where SET2 is the shorter of
/// the two (the utility's own default), while the characters of a longer SET2 past SET1's end
/// translate nothing. `None` for an empty SET2, which translates nothing at all.
fn mapping(from: Vec<char>, to: Vec<char>) -> Option<(Vec<char>, Vec<char>)> {
    let last = *to.last()?;
    let mut written = to;
    written.truncate(from.len());
    while written.len() < from.len() {
        written.push(last);
    }
    Some((from, written))
}

/// The characters `written` names, in the order it names them: its literal characters, a
/// `a-z` range as every character from one end through the other, the escapes a set is
/// written with, and the `[:class:]` character classes.
///
/// `in_set2` says this is the SET2 of a translation, where only the case classes are read
/// ([`CASE_CLASSES`]). `None` is a set this module does not read — an escape or a class
/// outside those, a range whose end is before its start, or an expansion past
/// [`MAX_SET_CHARACTERS`].
fn expanded_set(written: &str, in_set2: bool) -> Option<Vec<char>> {
    let held: Vec<char> = written.chars().collect();
    let mut characters: Vec<char> = Vec::new();
    let mut index = 0;
    while let Some(character) = held.get(index).copied() {
        if characters.len() > MAX_SET_CHARACTERS {
            return None;
        }
        // `[:class:]`, which stands for the characters of that class.
        if character == '[' && held.get(index + 1) == Some(&':') {
            let mut end = index + 2;
            while end + 1 < held.len()
                && !(held.get(end) == Some(&':') && held.get(end + 1) == Some(&']'))
            {
                end += 1;
            }
            if end + 1 >= held.len() {
                return None;
            }
            let name: String = held.get(index + 2..end)?.iter().collect();
            characters.extend(character_class(&name, in_set2)?);
            index = end + 2;
            continue;
        }
        if character == '\\' {
            let escaped = *held.get(index + 1)?;
            characters.push(match escaped {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '\\' => '\\',
                // Every other escape is one this module does not read, rather than one it
                // reads as the character after the backslash.
                _ => return None,
            });
            index += 2;
            continue;
        }
        // `FIRST-LAST`: every character from one end through the other. A `-` with no
        // character after it is the literal the utility reads it as.
        if held.get(index + 1) == Some(&'-') {
            if let Some(last) = held.get(index + 2).copied() {
                if last < character {
                    return None;
                }
                for value in character as u32..=last as u32 {
                    characters.push(char::from_u32(value)?);
                }
                index += 3;
                continue;
            }
        }
        characters.push(character);
        index += 1;
    }
    (characters.len() <= MAX_SET_CHARACTERS).then_some(characters)
}

/// The characters of the `[:class:]` `name` names, in the order the class holds them, or
/// `None` for a class this module does not expand — and for any class but a case one in the
/// SET2 of a translation.
///
/// The members are the class's own in the C locale, which is what an image's utilities read
/// a set against when nothing else is published to them.
fn character_class(name: &str, in_set2: bool) -> Option<Vec<char>> {
    if in_set2 && !CASE_CLASSES.contains(&name) {
        return None;
    }
    let characters: Vec<char> = match name {
        "lower" => ('a'..='z').collect(),
        "upper" => ('A'..='Z').collect(),
        "digit" => ('0'..='9').collect(),
        "alpha" => ('A'..='Z').chain('a'..='z').collect(),
        "alnum" => ('0'..='9').chain('A'..='Z').chain('a'..='z').collect(),
        // "All horizontal or vertical whitespace", in the order the C locale holds it.
        "space" => vec!['\t', '\n', '\u{b}', '\u{c}', '\r', ' '],
        // "All horizontal whitespace".
        "blank" => vec!['\t', ' '],
        // "All punctuation characters": the printable characters that are neither
        // alphanumeric nor the space.
        "punct" => (0x21_u8..=0x7e)
            .map(char::from)
            .filter(|character| !character.is_ascii_alphanumeric())
            .collect(),
        _ => return None,
    };
    Some(characters)
}

/// What `tr` writes for `input`: each of its characters translated, deleted and squeezed, in
/// the order the utility does those — "copy the standard input to the standard output with
/// substitution or deletion of selected characters".
///
/// The sets are read into LOOKUPS once per invocation rather than scanned once per character of
/// the input. Both halves are a caller's — the sets are its arguments, expanded as far as
/// [`MAX_SET_CHARACTERS`] allows, and the input is whatever the stage before it wrote — so a
/// per-character scan would cost their PRODUCT, which is what one command could then make this
/// process spend. What it costs here is the length of the input, with a logarithmic lookup per
/// character whatever the sets come to.
fn translated(work: &TranslateWork, input: &str) -> String {
    let deleted: ::std::collections::BTreeSet<char> =
        work.delete.iter().flatten().copied().collect();
    let squeezed: ::std::collections::BTreeSet<char> =
        work.squeeze.iter().flatten().copied().collect();
    // "Use the complement of SET1" qualifies SET1 alone: the deleted set where the invocation
    // deletes, and the squeezed one where SET1 is itself the set whose repeats are squeezed.
    let complemented_delete = work.complement && work.delete.is_some();
    let complemented_squeeze = work.complement && work.delete.is_none();
    // The character each one SET1 names is written as: the one at the same position of SET2,
    // and the character itself where SET2 is shorter. A character SET1 names twice is written
    // as its FIRST position says, which is the position the utility's own left-to-right reading
    // of the sets finds.
    let mut mapped: ::std::collections::BTreeMap<char, char> =
        ::std::collections::BTreeMap::new();
    if let Some((from, to)) = &work.translate {
        for (index, held) in from.iter().enumerate() {
            mapped
                .entry(*held)
                .or_insert_with(|| to.get(index).copied().unwrap_or(*held));
        }
    }
    let mut written = String::new();
    let mut last: Option<char> = None;
    for character in input.chars() {
        if work.delete.is_some() && (deleted.contains(&character) != complemented_delete) {
            continue;
        }
        let character = mapped.get(&character).copied().unwrap_or(character);
        // "Replace each sequence of a repeated character that is listed in the last specified
        // SET with a single occurrence of that character."
        if last == Some(character)
            && work.squeeze.is_some()
            && (squeezed.contains(&character) != complemented_squeeze)
        {
            continue;
        }
        written.push(character);
        last = Some(character);
    }
    written
}

/// The digest utility `name` invokes, and `None` for a name that is no digest utility.
fn digester_named(name: &str) -> Option<Digester> {
    DIGEST_COMMANDS
        .iter()
        .find(|(command, _)| *command == name)
        .map(|(_, digester)| *digester)
}

/// The lowercase hexadecimal digest of `input` under `digester`'s own algorithm, computed by
/// the maintained implementation of it rather than by anything written here.
fn digest_of(digester: Digester, input: &str) -> String {
    let bytes = input.as_bytes();
    match digester {
        Digester::Md5 => {
            let mut hasher = ::md5::Md5::new();
            hasher.update(bytes);
            ::hex::encode(hasher.finalize())
        }
        Digester::Sha1 => {
            let mut hasher = ::sha1::Sha1::new();
            hasher.update(bytes);
            ::hex::encode(hasher.finalize())
        }
        Digester::Sha224 => {
            let mut hasher = ::sha2::Sha224::new();
            hasher.update(bytes);
            ::hex::encode(hasher.finalize())
        }
        Digester::Sha256 => {
            let mut hasher = ::sha2::Sha256::new();
            hasher.update(bytes);
            ::hex::encode(hasher.finalize())
        }
        Digester::Sha384 => {
            let mut hasher = ::sha2::Sha384::new();
            hasher.update(bytes);
            ::hex::encode(hasher.finalize())
        }
        Digester::Sha512 => {
            let mut hasher = ::sha2::Sha512::new();
            hasher.update(bytes);
            ::hex::encode(hasher.finalize())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One invocation, as a command line's words.
    fn words(arguments: &[&str]) -> Vec<String> {
        arguments.iter().map(|word| (*word).to_string()).collect()
    }

    /// RULE: every message-digest utility the module computes a digest for is one a command
    /// line can invoke, and every digest name a command line can invoke resolves to one — so a
    /// pipeline's digest stage is never a name the session takes and then computes nothing for.
    #[test]
    fn every_digest_utility_is_one_the_session_invokes() {
        for (name, digester) in DIGEST_COMMANDS {
            assert!(
                TEXT_FILTER_COMMANDS.contains(&name),
                "case {name:?}: expected the session's catalog to invoke it, got \
                 {TEXT_FILTER_COMMANDS:?}"
            );
            let resolved = digester_named(name);
            assert_eq!(
                resolved,
                Some(digester),
                "case {name:?}: expected it to resolve to {digester:?}, got {resolved:?}"
            );
            let read = Filter::read(name, &words(&[]));
            assert!(
                matches!(
                    read.as_ref().map(|filter| &filter.work),
                    Some(Work::Digest(_))
                ),
                "case {name:?}: expected a digest invocation to be read, got {read:?}"
            );
        }
    }

    /// RULE: a filter writes what it computed over its ONE input, in the output form its own
    /// utility is specified to write.
    ///
    /// The rows differ along what the rule generalises over: which utility, which option, how
    /// the option's value is written, what the input holds and whether it came from a file or
    /// from standard input. The digests are of the input bytes, so each row's expectation is
    /// computed the same way the utility's own specification states — see the per-row note.
    #[test]
    fn a_filter_writes_what_it_computed() {
        // (case, the utility, its arguments, the label, the input, what it writes)
        /// One row: the case, the utility, its arguments, the label the input was read from,
        /// the input itself, and what the filter writes for it.
        type Row = (
            &'static str,
            &'static str,
            Vec<String>,
            &'static str,
            &'static str,
            String,
        );
        let rows: Vec<Row> = vec![
            (
                "wc -c counts the bytes of standard input",
                "wc",
                words(&["-c"]),
                STANDARD_INPUT_LABEL,
                "abcdef",
                "6\n".to_string(),
            ),
            (
                "wc -c counts bytes, not characters",
                "wc",
                words(&["-c"]),
                STANDARD_INPUT_LABEL,
                "héllo",
                "6\n".to_string(),
            ),
            (
                "wc -m counts characters",
                "wc",
                words(&["-m"]),
                STANDARD_INPUT_LABEL,
                "héllo",
                "5\n".to_string(),
            ),
            (
                "wc -l counts newlines",
                "wc",
                words(&["-l"]),
                STANDARD_INPUT_LABEL,
                "one\ntwo\nthree",
                "2\n".to_string(),
            ),
            (
                "wc -w counts words",
                "wc",
                words(&["-w"]),
                STANDARD_INPUT_LABEL,
                "  one   two\tthree\n",
                "3\n".to_string(),
            ),
            (
                "wc names the file it read",
                "wc",
                words(&["-c", "notes.txt"]),
                "notes.txt",
                "abc",
                "3 notes.txt\n".to_string(),
            ),
            (
                "cut -c with a glued range",
                "cut",
                words(&["-c1-3"]),
                STANDARD_INPUT_LABEL,
                "abcdef",
                "abc\n".to_string(),
            ),
            (
                "cut -c with the range as the next word",
                "cut",
                words(&["-c", "2-4"]),
                STANDARD_INPUT_LABEL,
                "abcdef",
                "bcd\n".to_string(),
            ),
            (
                "cut -c with an open range and a list",
                "cut",
                words(&["-c1,4-"]),
                STANDARD_INPUT_LABEL,
                "abcdef",
                "adef\n".to_string(),
            ),
            (
                "cut -c runs over every line",
                "cut",
                words(&["-c1"]),
                STANDARD_INPUT_LABEL,
                "abc\ndef\n",
                "a\nd\n".to_string(),
            ),
            (
                "cut -f with a delimiter",
                "cut",
                words(&["-d", ":", "-f2"]),
                STANDARD_INPUT_LABEL,
                "one:two:three\n",
                "two\n".to_string(),
            ),
            (
                "cut -f passes a line with no delimiter through",
                "cut",
                words(&["-d:", "-f2"]),
                STANDARD_INPUT_LABEL,
                "undelimited\n",
                "undelimited\n".to_string(),
            ),
            (
                "cut -f defaults to a tab delimiter",
                "cut",
                words(&["-f2"]),
                STANDARD_INPUT_LABEL,
                "one\ttwo\n",
                "two\n".to_string(),
            ),
            (
                "cut -f with a space delimiter written as the word after the option",
                "cut",
                words(&["-d", " ", "-f2"]),
                STANDARD_INPUT_LABEL,
                "one two\n",
                "two\n".to_string(),
            ),
            (
                "head keeps ten lines by default",
                "head",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n",
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n".to_string(),
            ),
            (
                "head -n keeps the count it names",
                "head",
                words(&["-n", "2"]),
                STANDARD_INPUT_LABEL,
                "1\n2\n3\n",
                "1\n2\n".to_string(),
            ),
            (
                "head -n keeps a last line with no newline as it was",
                "head",
                words(&["-n2"]),
                STANDARD_INPUT_LABEL,
                "1\n2",
                "1\n2".to_string(),
            ),
            (
                "head -COUNT is the same count, written the obsolescent way",
                "head",
                words(&["-2"]),
                STANDARD_INPUT_LABEL,
                "1\n2\n3\n",
                "1\n2\n".to_string(),
            ),
            (
                "tail -COUNT is the same count from the other end",
                "tail",
                words(&["-1"]),
                STANDARD_INPUT_LABEL,
                "1\n2\n3\n",
                "3\n".to_string(),
            ),
            (
                "head --lines=COUNT is the same count, written long",
                "head",
                words(&["--lines=2"]),
                STANDARD_INPUT_LABEL,
                "1\n2\n3\n",
                "1\n2\n".to_string(),
            ),
            (
                // The digest of no bytes at all, which is the published SHA-256 of the empty
                // input.
                "sha256sum of standard input",
                "sha256sum",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  -\n"
                    .to_string(),
            ),
            (
                // "abc", whose SHA-256 is the vector published with the algorithm.
                "sha256sum names the file it read",
                "sha256sum",
                words(&["payload.txt"]),
                "payload.txt",
                "abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  \
                 payload.txt\n"
                    .to_string(),
            ),
            (
                // "abc", whose SHA-512 is the other vector published with the algorithm.
                "sha512sum of standard input",
                "sha512sum",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "abc",
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a8\
                 36ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f  -\n"
                    .to_string(),
            ),
            (
                // "abc", whose MD5 is the vector the algorithm's own test suite publishes
                // (RFC 1321 appendix A.5).
                "md5sum of standard input",
                "md5sum",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "abc",
                "900150983cd24fb0d6963f7d28e17f72  -\n".to_string(),
            ),
            (
                // The same suite's digest of no bytes at all.
                "md5sum names the file it read",
                "md5sum",
                words(&["payload.txt"]),
                "payload.txt",
                "",
                "d41d8cd98f00b204e9800998ecf8427e  payload.txt\n".to_string(),
            ),
            (
                // "abc", whose SHA-1 is the vector published with the algorithm.
                "sha1sum of standard input",
                "sha1sum",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "abc",
                "a9993e364706816aba3e25717850c26c9cd0d89d  -\n".to_string(),
            ),
            (
                // "abc", whose SHA-224 is the vector published with the algorithm.
                "sha224sum of standard input",
                "sha224sum",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "abc",
                "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7  -\n".to_string(),
            ),
            (
                // "abc", whose SHA-384 is the vector published with the algorithm.
                "sha384sum of standard input",
                "sha384sum",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "abc",
                "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc\
                 2358baeca134c825a7  -\n"
                    .to_string(),
            ),
            (
                // The vectors RFC 4648 section 10 publishes for the Base64 alphabet, which
                // are the encodings of these inputs.
                "base64 of standard input",
                "base64",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "foobar",
                "Zm9vYmFy\n".to_string(),
            ),
            (
                // "fo" pads to one `=`, which is what the alphabet's padding rule gives.
                "base64 of an input that pads",
                "base64",
                words(&["payload.txt"]),
                "payload.txt",
                "fo",
                "Zm8=\n".to_string(),
            ),
            (
                // "wrap encoded lines after COLS character": 60 bytes of input encode to 80
                // characters, so the default width writes 76 of them and then the rest.
                "base64 wrapped at the default width",
                "base64",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh\nYWFh\n"
                    .to_string(),
            ),
            (
                // "-w, --wrap=COLS ... Use 0 to disable line wrapping."
                "base64 with the wrapping disabled",
                "base64",
                words(&["-w", "0"]),
                STANDARD_INPUT_LABEL,
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh\n"
                    .to_string(),
            ),
            (
                "base64 with a wrapping width written as one word",
                "base64",
                words(&["--wrap=4"]),
                STANDARD_INPUT_LABEL,
                "foobar",
                "Zm9v\nYmFy\n".to_string(),
            ),
            (
                "base64 of nothing at all",
                "base64",
                words(&[]),
                STANDARD_INPUT_LABEL,
                "",
                String::new(),
            ),
            (
                "base64 -d of an encoding",
                "base64",
                words(&["-d"]),
                STANDARD_INPUT_LABEL,
                "Zm9vYmFy",
                "foobar".to_string(),
            ),
            (
                // The line breaks an encoding wrote are not data, and neither is the newline
                // the stage before a decode ended its output with.
                "base64 --decode of a wrapped encoding",
                "base64",
                words(&["--decode"]),
                STANDARD_INPUT_LABEL,
                "Zm9v\nYmFy\n",
                "foobar".to_string(),
            ),
            (
                "base64 -d of a file",
                "base64",
                words(&["-d", "encoded.txt"]),
                "encoded.txt",
                "RlJPTSBzY3JhdGNo\n",
                "FROM scratch".to_string(),
            ),
            (
                // "-i, --ignore-garbage: when decoding, ignore non-alphabet characters".
                "base64 -d -i of an encoding carrying garbage",
                "base64",
                words(&["-d", "-i"]),
                STANDARD_INPUT_LABEL,
                "Zm9v*Ym Fy",
                "foobar".to_string(),
            ),
        ];
        for (case, name, arguments, label, input, expected) in rows {
            let filter = Filter::read(name, &arguments)
                .unwrap_or_else(|| panic!("case {case:?}: expected {name} {arguments:?} to be a \
                                           form this module performs"));
            let written = filter.perform(label, input).unwrap_or_else(|refusal| {
                panic!("case {case:?}: expected an output, got the refusal {refusal:?}")
            });
            assert_eq!(
                written.written, expected,
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
        }
    }

    /// RULE: `paste -s` writes the lines of its input as ONE line, joined by the delimiters the
    /// invocation named, and `bc` writes the value of each expression line of its input.
    ///
    /// The rows span what the rule generalises over: how the delimiter list is written, how many
    /// delimiters it names, how many lines the input holds, and the operators an expression
    /// carries.
    #[test]
    fn lines_are_merged_and_expressions_are_evaluated() {
        // (case, the utility, its arguments, the input, what it writes)
        let rows: Vec<(&str, &str, Vec<String>, String, String)> = vec![
            (
                "paste -sd+ joins the lines with the delimiter",
                PASTE_COMMAND,
                words(&["-sd+"]),
                "1\n2\n3\n".to_string(),
                "1+2+3\n".to_string(),
            ),
            (
                "the delimiter written as the next word",
                PASTE_COMMAND,
                words(&["-s", "-d", ","]),
                "a\nb\n".to_string(),
                "a,b\n".to_string(),
            ),
            (
                "the long option spellings",
                PASTE_COMMAND,
                words(&["--serial", "--delimiters=:"]),
                "a\nb\nc".to_string(),
                "a:b:c\n".to_string(),
            ),
            (
                // "reuse characters from LIST instead of TABs": the list is cycled through.
                "several delimiters, cycled through",
                PASTE_COMMAND,
                words(&["-s", "-d", ",;"]),
                "a\nb\nc\nd\n".to_string(),
                "a,b;c,d\n".to_string(),
            ),
            (
                "no delimiter at all",
                PASTE_COMMAND,
                words(&["-s", "-d", ""]),
                "a\nb\n".to_string(),
                "ab\n".to_string(),
            ),
            (
                "a TAB when the invocation names none",
                PASTE_COMMAND,
                words(&["-s"]),
                "a\nb\n".to_string(),
                "a\tb\n".to_string(),
            ),
            (
                "one line is that line",
                PASTE_COMMAND,
                words(&["-sd+"]),
                "7\n".to_string(),
                "7\n".to_string(),
            ),
            (
                "no input at all",
                PASTE_COMMAND,
                words(&["-sd+"]),
                String::new(),
                String::new(),
            ),
            (
                // One input read in parallel is one column, so every line stays its own.
                "paste without -s writes its input as it stands",
                PASTE_COMMAND,
                words(&[]),
                "a\nb\n".to_string(),
                "a\nb\n".to_string(),
            ),
            (
                "bc evaluates a sum",
                CALCULATOR_COMMAND,
                words(&[]),
                "1+2+3\n".to_string(),
                "6\n".to_string(),
            ),
            (
                // The column of values a program sums, as the pipeline that writes it does:
                // `seq 1 100 | paste -sd+ | bc`.
                "bc evaluates the whole sum of a column",
                CALCULATOR_COMMAND,
                words(&[]),
                format!(
                    "{}\n",
                    (1..=100)
                        .map(|number: i64| number.to_string())
                        .collect::<Vec<String>>()
                        .join("+")
                ),
                "5050\n".to_string(),
            ),
            (
                "bc respects precedence and grouping",
                CALCULATOR_COMMAND,
                words(&["-q"]),
                "2+3*4\n(2+3)*4\n".to_string(),
                "14\n20\n".to_string(),
            ),
            (
                // "scale … initial value … 0", so a quotient is the integer one.
                "bc divides at its own default scale",
                CALCULATOR_COMMAND,
                words(&[]),
                "7/2\n7%2\n".to_string(),
                "3\n1\n".to_string(),
            ),
            (
                // An assignment is a statement of that language, so it writes nothing, and the
                // variable it set is there for the lines after it.
                "bc keeps the variables its input assigns",
                CALCULATOR_COMMAND,
                words(&[]),
                "x = 6\nx * 7\n".to_string(),
                "42\n".to_string(),
            ),
            (
                "bc writes nothing for a blank line",
                CALCULATOR_COMMAND,
                words(&[]),
                "\n\n4-1\n".to_string(),
                "3\n".to_string(),
            ),
        ];
        for (case, name, arguments, input, expected) in rows {
            let filter = Filter::read(name, &arguments).unwrap_or_else(|| {
                panic!("case {case:?}: expected {name} {arguments:?} to be a form this module \
                        performs")
            });
            let written = filter
                .perform(STANDARD_INPUT_LABEL, &input)
                .unwrap_or_else(|refusal| {
                    panic!("case {case:?}: expected an output, got the refusal {refusal:?}")
                });
            assert_eq!(
                written.written, expected,
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
        }
    }

    /// RULE: a line `bc` does not evaluate is reported as that utility's own syntax error,
    /// naming the line it was read at, rather than answered with a number nothing evaluated.
    #[test]
    fn a_line_the_calculator_does_not_evaluate_is_its_own_syntax_error() {
        // (case, the input, the line the error names)
        let rows: [(&str, &str, usize); 4] = [
            ("a line that is no expression", "hello there\n", 1),
            (
                "the operator whose meaning differs",
                "1+1\n2^3\n",
                2,
            ),
            ("a statement of the language", "print 2\n", 1),
            ("an assignment to the scale", "scale=2; 1/3\n", 1),
        ];
        for (case, input, line) in rows {
            let filter = Filter::read(CALCULATOR_COMMAND, &words(&[]))
                .unwrap_or_else(|| panic!("case {case:?}: the utility is performed"));
            let refusal = filter
                .perform(STANDARD_INPUT_LABEL, input)
                .err()
                .unwrap_or_else(|| panic!("case {case:?}: expected the utility's own refusal"));
            assert_eq!(
                refusal,
                format!("{CALCULATOR_INPUT_LABEL} {line}: {CALCULATOR_SYNTAX_ERROR}\n"),
                "case {case:?}: expected the syntax error naming line {line}, got {refusal:?}"
            );
        }

        // A line nesting more groups than one may carry is not read at all: the count is taken
        // before anything parses it, so the depth a parse would descend to is never reached.
        // (case, how many groups the line nests, whether the utility evaluates it)
        let nested: [(&str, usize, bool); 2] = [
            ("inside the bound", MOST_CALCULATOR_GROUPS, true),
            ("past it", MOST_CALCULATOR_GROUPS + 1, false),
        ];
        for (case, groups, evaluated) in nested {
            let input = format!("{}7{}\n", "(".repeat(groups), ")".repeat(groups));
            let filter = Filter::read(CALCULATOR_COMMAND, &words(&[]))
                .unwrap_or_else(|| panic!("case {case:?}: the utility is performed"));
            let answered = filter.perform(STANDARD_INPUT_LABEL, &input);
            assert_eq!(
                answered.is_ok(),
                evaluated,
                "case {case:?}: expected evaluated == {evaluated} for {groups} groups, got \
                 {answered:?}"
            );
        }
    }

    /// RULE: a utility, option or operand form whose output does not follow from ONE input is
    /// not performed at all.
    #[test]
    fn a_form_outside_the_catalog_is_not_performed() {
        // (case, the utility, its arguments)
        let rows: Vec<(&str, &str, Vec<String>)> = vec![
            ("wc with no count option", "wc", words(&[])),
            ("wc with two different counts", "wc", words(&["-c", "-l"])),
            ("wc with an option it has none of", "wc", words(&["-L"])),
            ("two file operands", "wc", words(&["-c", "one", "two"])),
            ("cut with no list", "cut", words(&["-d:"])),
            ("cut selecting both kinds at once", "cut", words(&["-c1", "-f1"])),
            ("cut with a list that names nothing", "cut", words(&["-c0"])),
            ("cut with a reversed range", "cut", words(&["-c4-2"])),
            ("cut with a list that is not one", "cut", words(&["-cone"])),
            ("cut with a multi-character delimiter", "cut", words(&["-d::", "-f1"])),
            ("an option whose value was never written", "cut", words(&["-c"])),
            ("head with a count that is not one", "head", words(&["-n", "two"])),
            ("head with a byte count that is not one", "head", words(&["-c", "two"])),
            ("head naming lines and bytes at once", "head", words(&["-c", "2", "-n", "3"])),
            ("tail with a count that is not one", "tail", words(&["-n", "two"])),
            // `-n +COUNT` is a POSITION, not a count of the lines kept.
            ("tail from a position rather than a count", "tail", words(&["-n", "+2"])),
            ("sort with an option it has none of", "sort", words(&["-k2"])),
            ("sort checking an order rather than writing one", "sort", words(&["-c"])),
            ("uniq with an option it has none of", "uniq", words(&["-w3"])),
            ("tr with no set at all", "tr", words(&[])),
            ("tr translating with one set", "tr", words(&["a-z"])),
            ("tr deleting two sets", "tr", words(&["-d", "a", "b"])),
            ("tr with more sets than any form takes", "tr", words(&["a", "b", "c"])),
            ("tr complementing a set it translates from", "tr", words(&["-c", "a-z", "A-Z"])),
            ("tr with a reversed range", "tr", words(&["z-a", "A-Z"])),
            ("tr with an escape it does not read", "tr", words(&[r"\d", "x"])),
            (
                // "When translating, the only character classes that may appear in SET2 are
                // `upper` and `lower`."
                "tr translating into a class the utility admits nowhere",
                "tr",
                words(&["[:space:]", "[:digit:]"]),
            ),
            ("tr with an unterminated class", "tr", words(&["[:upper", "x"])),
            ("base64 with an option it has none of", "base64", words(&["-x"])),
            // A digest utility is performed in the plain form alone: the check mode reads a
            // digest list and compares it, and the other options change the form of what it
            // writes — none of which is the digest of one input.
            ("a digest asked to check a list", "md5sum", words(&["-c"])),
            ("a digest asked for a different output form", "sha1sum", words(&["--tag"])),
            ("a digest with an option it has none of", "sha256sum", words(&["-x"])),
            ("a digest asked to write only a status", "sha512sum", words(&["--status"])),
            ("base64 with a width that is not one", "base64", words(&["-w", "wide"])),
            ("paste with an option it has none of", PASTE_COMMAND, words(&["-z"])),
            (
                "paste with an escape its list does not read",
                PASTE_COMMAND,
                words(&["-s", "-d", r"\d"]),
            ),
            (
                // "-l, --mathlib  Define the standard math library": it changes the scale every
                // expression is computed at and defines functions of its own.
                "bc asked for the math library",
                CALCULATOR_COMMAND,
                words(&["-l"]),
            ),
            // A LANGUAGE rather than a filter: its output follows from a program, which is
            // not one input.
            ("a utility this module has none of", "awk", words(&["{print}"])),
        ];
        for (case, name, arguments) in rows {
            let read = Filter::read(name, &arguments);
            assert!(
                read.is_none(),
                "case {case:?}: expected {name} {arguments:?} not to be performed, got {read:?}"
            );
        }
    }

    /// RULE: an input no Base64 encoding decodes from is the utility's own failure, and an
    /// encoding ROUND-TRIPS: what an encode wrote decodes back to the very bytes it read,
    /// whatever width it was wrapped at.
    ///
    /// The refusal rows differ along how the input breaks the alphabet; the round-trip rows
    /// along the input's length (which decides the padding), the characters it carries and
    /// the wrapping width, so a line break in the middle of an encoding is covered too.
    #[test]
    fn a_base64_decode_answers_the_bytes_an_encode_read_or_fails() {
        // (case, the arguments, the input, the standard-error line it writes)
        let refused: Vec<(&str, Vec<String>, &str, &str)> = vec![
            (
                "a character outside the alphabet",
                words(&["-d"]),
                "Zm9v*YmFy",
                BASE64_INVALID_INPUT,
            ),
            (
                "an encoding one character short of a quantum",
                words(&["-d"]),
                "Zm9vYmFyZ",
                BASE64_INVALID_INPUT,
            ),
            (
                // A session's streams and files carry text, so bytes that are none are not
                // written as something else: `/w==` decodes to the byte 0xff, which is no
                // UTF-8 sequence.
                "an encoding of bytes that are not text",
                words(&["-d"]),
                "/w==",
                BASE64_UNDECODABLE_BYTES,
            ),
        ];
        for (case, arguments, input, expected) in refused {
            let filter = Filter::read("base64", &arguments)
                .unwrap_or_else(|| panic!("case {case:?}: expected a performed form"));
            let answered = filter.perform(STANDARD_INPUT_LABEL, input);
            assert_eq!(
                answered.as_ref().err().map(String::as_str),
                Some(expected),
                "case {case:?}: expected the refusal {expected:?}, got {answered:?}"
            );
        }

        // (case, the input, the wrapping width the encode is asked for)
        let round_tripped: Vec<(&str, &str, Vec<String>)> = vec![
            ("one byte, which pads twice", "a", words(&[])),
            ("two bytes, which pad once", "ab", words(&[])),
            ("three bytes, which do not pad", "abc", words(&[])),
            (
                "a whole Dockerfile, wrapped at the default width",
                "FROM scratch\nARG BODY\nENV BODY=$BODY\nEXPOSE 80\nCMD [\"serve\"]\n",
                words(&[]),
            ),
            (
                "the same text with the wrapping disabled",
                "FROM scratch\nARG BODY\nENV BODY=$BODY\nEXPOSE 80\nCMD [\"serve\"]\n",
                words(&["-w0"]),
            ),
            (
                "text wrapped at a width that splits every quantum",
                "the quick brown fox jumps over the lazy dog",
                words(&["--wrap", "5"]),
            ),
            ("text outside ASCII", "héllo wörld — ⚙", words(&[])),
        ];
        for (case, input, arguments) in round_tripped {
            let encoder = Filter::read("base64", &arguments)
                .unwrap_or_else(|| panic!("case {case:?}: expected a performed encode"));
            let encoded = encoder
                .perform(STANDARD_INPUT_LABEL, input)
                .unwrap_or_else(|refusal| panic!("case {case:?}: expected an encoding, got {refusal:?}"))
                .written;
            let decoder = Filter::read("base64", &words(&["-d"]))
                .unwrap_or_else(|| panic!("case {case:?}: expected a performed decode"));
            let decoded = decoder
                .perform(STANDARD_INPUT_LABEL, &encoded)
                .unwrap_or_else(|refusal| panic!("case {case:?}: expected a decoding, got {refusal:?}"))
                .written;
            assert_eq!(
                decoded, input,
                "case {case:?}: expected {input:?} back from {encoded:?}, got {decoded:?}"
            );
        }
    }

    /// RULE: a file operand is the input the filter reads, and `-` names standard input — so a
    /// session knows which to hand it.
    #[test]
    fn the_operand_names_where_the_input_comes_from() {
        // (case, the utility, its arguments, the file it reads)
        let rows: Vec<(&str, &str, Vec<String>, Option<&str>)> = vec![
            ("no operand at all", "sha256sum", words(&[]), None),
            (
                "the standard-input spelling",
                "sha256sum",
                words(&["-"]),
                None,
            ),
            (
                "a file operand",
                "sha256sum",
                words(&["tree/file.txt"]),
                Some("tree/file.txt"),
            ),
            (
                "a file operand after an option",
                "cut",
                words(&["-c1", "file.txt"]),
                Some("file.txt"),
            ),
            (
                "an option whose value is the next word is not an operand",
                "cut",
                words(&["-c", "1-2"]),
                None,
            ),
        ];
        for (case, name, arguments, expected) in rows {
            let filter = Filter::read(name, &arguments)
                .unwrap_or_else(|| panic!("case {case:?}: expected a performed form"));
            let file = filter.file();
            assert_eq!(
                file, expected,
                "case {case:?}: expected {expected:?}, got {file:?}"
            );
        }
    }

    /// The text a `grep` case is run over: lines that differ in case, in what they hold after
    /// the colon, and in the spacing a JSON document writes around one.
    const SELECTED_FROM: &str = "\"isMaster\": true\n\
                                 \"instanceId\": \"i-0a1b2c3d\"\n\
                                 ISMASTER keyword\n\
                                 \"isMaster\":false\n\
                                 a+b literal\n";

    /// RULE: `grep` writes the lines of its ONE input the pattern selects, in the form its
    /// options ask for, and its STATUS is the selection it made — zero when a line was
    /// selected, one when none was.
    ///
    /// The rows differ along what the rule generalises over: which option selects or writes
    /// (none, `-q`, `-c`, `-v`, `-i`, `-o`, `-n`), the flavour the pattern is read in (basic,
    /// `-E`, `-F`), where the pattern comes from (the first operand, `-e`, `--regexp=`),
    /// whether anything matched at all, and the input the lines come from.
    #[test]
    fn grep_selects_the_lines_its_pattern_matches() {
        // (case, arguments, input, what is written, whether a line was selected)
        let rows: Vec<(&str, Vec<String>, &str, &str, bool)> = vec![
            (
                // The idiom the Amazon EMR documentation reads a node's role with.
                "a basic pattern whose `*` quantifies the space before a value",
                words(&["-q", "\"isMaster\": *true"]),
                SELECTED_FROM,
                "",
                true,
            ),
            (
                "the same pattern over a document that holds the other value",
                words(&["-q", "\"isMaster\": *true"]),
                "\"isMaster\": false\n",
                "",
                false,
            ),
            (
                "a pattern selecting two lines, written as they were read",
                words(&["isMaster"]),
                SELECTED_FROM,
                "\"isMaster\": true\n\"isMaster\":false\n",
                true,
            ),
            (
                "-c counts the selected lines instead of writing them",
                words(&["-c", "isMaster"]),
                SELECTED_FROM,
                "2\n",
                true,
            ),
            (
                "-c of a pattern nothing matches counts none",
                words(&["-c", "isWorker"]),
                SELECTED_FROM,
                "0\n",
                false,
            ),
            (
                "-v selects the lines the pattern does not match",
                words(&["-v", "isMaster"]),
                "\"isMaster\": true\nkept\n",
                "kept\n",
                true,
            ),
            (
                "-i matches without regard to case",
                words(&["-i", "ismaster"]),
                SELECTED_FROM,
                "\"isMaster\": true\nISMASTER keyword\n\"isMaster\":false\n",
                true,
            ),
            (
                "-o writes only the part that matched",
                words(&["-o", "\"i[a-zA-Z]*\""]),
                "\"instanceId\": \"i-0a1b2c3d\"\n",
                "\"instanceId\"\n",
                true,
            ),
            (
                "-n prefixes each selected line with its number",
                words(&["-n", "isMaster"]),
                SELECTED_FROM,
                "1:\"isMaster\": true\n4:\"isMaster\":false\n",
                true,
            ),
            (
                // `(` and `|` are literal in a basic expression and special in an extended
                // one, which is the whole difference the flavour makes.
                "-E reads the pattern as an extended expression",
                words(&["-E", "(isMaster|instanceId)"]),
                "\"instanceId\": \"i-1\"\n",
                "\"instanceId\": \"i-1\"\n",
                true,
            ),
            (
                // The GNU basic-expression escapes, which are what a script written for the
                // grep an image ships reads a figure out of another program's output with.
                "a basic pattern whose `\\+` quantifies the digits of a figure",
                words(&["-o", r"[0-9]\+ bytes"]),
                "16777216 bytes (17 MB, 16 MiB) copied, 0.04 s, 389 MB/s\n",
                "16777216 bytes\n",
                true,
            ),
            (
                "a basic pattern whose `\\|` is an alternation inside a `\\(` group",
                words(&["-o", r"\(isMaster\|instanceId\)"]),
                "\"instanceId\": \"i-1\"\n",
                "instanceId\n",
                true,
            ),
            (
                "a basic pattern whose `\\{n\\}` repeats",
                words(&["-o", r"i-[0-9a-z]\{8\}"]),
                "\"instanceId\": \"i-0a1b2c3d\"\n",
                "i-0a1b2c3d\n",
                true,
            ),
            (
                "a basic pattern whose `\\?` makes a character optional",
                words(&["-o", r"colou\?r"]),
                "color and colour\n",
                "color\ncolour\n",
                true,
            ),
            (
                "a basic pattern holds `+` as a literal",
                words(&["a+b"]),
                SELECTED_FROM,
                "a+b literal\n",
                true,
            ),
            (
                "-F holds every character of the pattern as a literal",
                words(&["-F", "\"isMaster\": true"]),
                SELECTED_FROM,
                "\"isMaster\": true\n",
                true,
            ),
            (
                "-F of a pattern whose metacharacters match nothing literally",
                words(&["-F", "is.*Master"]),
                SELECTED_FROM,
                "",
                false,
            ),
            (
                "the pattern named by -e rather than by the first operand",
                words(&["-e", "instanceId"]),
                SELECTED_FROM,
                "\"instanceId\": \"i-0a1b2c3d\"\n",
                true,
            ),
            (
                "the pattern named by --regexp=",
                words(&["--regexp=instanceId"]),
                SELECTED_FROM,
                "\"instanceId\": \"i-0a1b2c3d\"\n",
                true,
            ),
            (
                "an empty input selects nothing",
                words(&["isMaster"]),
                "",
                "",
                false,
            ),
            (
                "a last line with no newline is still a line",
                words(&["isMaster"]),
                "\"isMaster\": true",
                "\"isMaster\": true\n",
                true,
            ),
        ];
        for (case, arguments, input, expected, selected) in rows {
            let filter = Filter::read("grep", &arguments).unwrap_or_else(|| {
                panic!("case {case:?}: expected grep {arguments:?} to be a performed form")
            });
            let performed = filter
                .perform(STANDARD_INPUT_LABEL, input)
                .unwrap_or_else(|refusal| {
                    panic!("case {case:?}: expected an output, got the refusal {refusal:?}")
                });
            assert_eq!(
                performed.written, expected,
                "case {case:?}: expected {expected:?} written, got {performed:?}"
            );
            assert_eq!(
                performed.selected,
                Some(selected),
                "case {case:?}: expected the selection {selected:?}, got {performed:?}"
            );
        }
    }

    /// RULE's fail-closed half: a `grep` form whose output or whose MEANING does not follow
    /// from one input and one engine-readable pattern is not performed at all.
    #[test]
    fn a_grep_form_outside_the_catalog_is_not_performed() {
        // (case, the arguments)
        let rows: Vec<(&str, Vec<String>)> = vec![
            ("no pattern at all", words(&[])),
            ("-o and -v together", words(&["-o", "-v", "isMaster"])),
            ("two file operands", words(&["isMaster", "one", "two"])),
            ("an option it has none of", words(&["-r", "isMaster"])),
            ("the lines around a match", words(&["-A2", "isMaster"])),
            ("the files rather than the lines", words(&["-l", "isMaster"])),
            ("a cluster carrying an option it has none of", words(&["-qr", "isMaster"])),
            ("two patterns", words(&["-e", "one", "-e", "two"])),
            ("an extended pattern the engine cannot read", words(&["-E", "("])),
            ("a pattern option whose value was never written", words(&["-e"])),
        ];
        for (case, arguments) in rows {
            let read = Filter::read("grep", &arguments);
            assert!(
                read.is_none(),
                "case {case:?}: expected grep {arguments:?} not to be performed, got {read:?}"
            );
        }
    }

    /// RULE: a standard text utility of an image's own coreutils whose output follows from ONE
    /// input writes what it computed over that input, in the output form its own utility is
    /// specified to write — so a command line that pipes one into another comes to what those
    /// computations come to.
    ///
    /// The rows differ along what the rule generalises over: which utility is invoked
    /// (`sort`, `uniq`, `tail`, `tr`), which option it carries and how it is written (a flag,
    /// a cluster, a long name, a value glued to its option or the word after it), what the
    /// input holds (ordered and unordered lines, equal lines, numbers, mixed case, leading
    /// blanks, characters outside ASCII, a last line with no newline, no input at all) and
    /// which set form a translation names (literal characters, a range, a class, an escape).
    #[test]
    fn the_coreutils_text_utilities_write_what_they_computed() {
        /// One row: the case, the utility, its arguments, its input, and what it writes.
        type Row = (
            &'static str,
            &'static str,
            Vec<String>,
            &'static str,
            &'static str,
        );
        let rows: Vec<Row> = vec![
            (
                "sort writes the lines in order",
                "sort",
                words(&[]),
                "pear\napple\nfig\n",
                "apple\nfig\npear\n",
            ),
            (
                "sort with no option compares the lines as the bytes they are",
                "sort",
                words(&[]),
                "10\n9\n100\n",
                "10\n100\n9\n",
            ),
            (
                "sort -n compares according to numerical value",
                "sort",
                words(&["-n"]),
                "10\n9\n100\n",
                "9\n10\n100\n",
            ),
            (
                "sort -n reads a signed and a fractional value",
                "sort",
                words(&["--numeric-sort"]),
                "1.5\n-2\n1.25\n",
                "-2\n1.25\n1.5\n",
            ),
            (
                "sort -n gives a line beginning with no number the value zero",
                "sort",
                words(&["-n"]),
                "3\nnot-a-number\n-1\n",
                "-1\nnot-a-number\n3\n",
            ),
            (
                "sort -r reverses the result of the comparison",
                "sort",
                words(&["-r"]),
                "apple\npear\nfig\n",
                "pear\nfig\napple\n",
            ),
            (
                "sort -nr as one cluster",
                "sort",
                words(&["-nr"]),
                "2\n10\n",
                "10\n2\n",
            ),
            (
                "sort -u keeps only the first of an equal run",
                "sort",
                words(&["-u"]),
                "b\na\nb\na\n",
                "a\nb\n",
            ),
            (
                "sort -u reads the run from the comparison it was asked for",
                "sort",
                words(&["-fu"]),
                "a\nA\n",
                "a\n",
            ),
            (
                "sort -f folds lower case to upper case",
                "sort",
                words(&["-f"]),
                "b\nA\na\nB\n",
                "A\na\nB\nb\n",
            ),
            (
                "sort -b ignores the leading blanks but writes the line as it read it",
                "sort",
                words(&["-b"]),
                "  pear\napple\n",
                "apple\n  pear\n",
            ),
            (
                "sort ends its last line whether or not the input's was ended",
                "sort",
                words(&[]),
                "pear\napple",
                "apple\npear\n",
            ),
            ("sort of no input at all writes nothing", "sort", words(&[]), "", ""),
            (
                "uniq writes one line per run of adjacent equal lines",
                "uniq",
                words(&[]),
                "a\na\nb\na\n",
                "a\nb\na\n",
            ),
            (
                "uniq -c prefixes each line with the number of occurrences",
                "uniq",
                words(&["-c"]),
                "a\na\nb\n",
                "      2 a\n      1 b\n",
            ),
            (
                "uniq -d writes only the runs that repeat",
                "uniq",
                words(&["-d"]),
                "a\na\nb\n",
                "a\n",
            ),
            (
                "uniq -u writes only the lines that do not repeat",
                "uniq",
                words(&["--unique"]),
                "a\na\nb\n",
                "b\n",
            ),
            (
                "uniq -d and -u together write nothing, since no line is both",
                "uniq",
                words(&["-du"]),
                "a\na\nb\n",
                "",
            ),
            (
                "uniq -i ignores differences in case when comparing",
                "uniq",
                words(&["-i"]),
                "a\nA\nb\n",
                "a\nb\n",
            ),
            (
                "tail keeps the last ten lines by default",
                "tail",
                words(&[]),
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n",
                "2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n",
            ),
            (
                "tail -n keeps the count it names",
                "tail",
                words(&["-n", "1"]),
                "1\n2\n3\n",
                "3\n",
            ),
            (
                "tail -n glued to its option, over fewer lines than it asks for",
                "tail",
                words(&["-n5"]),
                "1\n2\n",
                "1\n2\n",
            ),
            (
                "tail keeps a last line with no newline as it was",
                "tail",
                words(&["-n2"]),
                "1\n2\n3",
                "2\n3",
            ),
            (
                "tr writes each character of SET1 as the one at its position in SET2",
                "tr",
                words(&["abc", "xyz"]),
                "cab\n",
                "zxy\n",
            ),
            (
                "tr extends a shorter SET2 by repeating its last character",
                "tr",
                words(&["abc", "x"]),
                "cab\n",
                "xxx\n",
            ),
            (
                "tr translates a RANGE of characters",
                "tr",
                words(&["a-z", "A-Z"]),
                "héllo world\n",
                "HéLLO WORLD\n",
            ),
            (
                "tr translates one character CLASS into the other",
                "tr",
                words(&["[:lower:]", "[:upper:]"]),
                "abc\n",
                "ABC\n",
            ),
            (
                "tr -d deletes the characters its set names",
                "tr",
                words(&["-d", "[:digit:]"]),
                "a1b22c\n",
                "abc\n",
            ),
            (
                "tr -s replaces a repeated character with a single occurrence",
                "tr",
                words(&["-s", " "]),
                "a   b  c\n",
                "a b c\n",
            ),
            (
                "tr -s squeezes SET2 after translating into it",
                "tr",
                words(&["-s", "a-z", "A-Z"]),
                "aab\n",
                "AB\n",
            ),
            (
                "tr -d and -s delete the one set and squeeze the other",
                "tr",
                words(&["-d", "-s", "a", "b"]),
                "aabb\n",
                "b\n",
            ),
            (
                // The form a program keeps only the characters it wants with.
                "tr -dc deletes every character its set does NOT name",
                "tr",
                words(&["-dc", "0-9."]),
                " 25.5%\n",
                "25.5",
            ),
            (
                "tr -d -c written apart complements the same set",
                "tr",
                words(&["-d", "-c", "[:digit:]"]),
                "6144 1M-blocks\n",
                "61441",
            ),
            (
                "tr -sc squeezes the repeats of every character its set does not name",
                "tr",
                words(&["-sc", "0-9"]),
                "1  2\t\t3\n",
                "1 2\t3\n",
            ),
            (
                "tr reads the escape a set is written with",
                "tr",
                words(&[r"\n", " "]),
                "a\nb\n",
                "a b ",
            ),
        ];
        for (case, name, arguments, input, expected) in rows {
            let filter = Filter::read(name, &arguments).unwrap_or_else(|| {
                panic!("case {case:?}: expected {name} {arguments:?} to be a performed form")
            });
            let performed = filter
                .perform(STANDARD_INPUT_LABEL, input)
                .unwrap_or_else(|refusal| {
                    panic!("case {case:?}: expected an output, got the refusal {refusal:?}")
                });
            assert_eq!(
                performed.written, expected,
                "case {case:?}: expected {expected:?} written, got {:?}",
                performed.written
            );
        }
    }

    /// RULE: `od` writes the BYTES of its input as the numbers its type names, behind the
    /// offset of each line's first byte — over a table of the forms a program dumps bytes in.
    #[test]
    fn a_dump_writes_the_bytes_of_its_input() {
        // (case, arguments, input, what it writes)
        let rows: [(&str, &[&str], &str, &str); 9] = [
            (
                "hexadecimal bytes with no offsets, the form a program reads an identifier out of",
                &["-An", "-tx1"],
                "AB",
                " 41 42\n",
            ),
            (
                "the offsets the utility writes by default",
                &["-tx1"],
                "AB",
                "0000000 41 42\n0000002\n",
            ),
            (
                "a byte under sixteen, which carries every digit of its unit",
                &["-An", "-tx1"],
                "A\nB",
                " 41 0a 42\n",
            ),
            (
                "octal bytes",
                &["-An", "-to1"],
                "AB",
                " 101 102\n",
            ),
            (
                "unsigned decimal bytes",
                &["-An", "-tu1"],
                "AB",
                "  65  66\n",
            ),
            (
                "the characters themselves",
                &["-An", "-tc"],
                "A\nB",
                "   A  \\n   B\n",
            ),
            (
                "hexadecimal offsets",
                &["-Ax", "-tx1"],
                "AB",
                "0000000 41 42\n0000002\n",
            ),
            (
                "only the bytes the invocation asked for",
                &["-An", "-tx1", "-N1"],
                "ABC",
                " 41\n",
            ),
            (
                "the bytes after the ones it skipped",
                &["-An", "-tx1", "-j1"],
                "ABC",
                " 42 43\n",
            ),
        ];
        for (case, arguments, input, expected) in rows {
            let filter = Filter::read(DUMP_COMMAND, &words(arguments))
                .unwrap_or_else(|| panic!("case {case:?}: expected {arguments:?} performed"));
            let written = filter
                .perform(STANDARD_INPUT_LABEL, input)
                .unwrap_or_else(|refusal| panic!("case {case:?}: refused with {refusal:?}"))
                .written;
            assert_eq!(
                written, expected,
                "case {case:?}: expected {expected:?} written, got {written:?}"
            );
        }
    }

    /// RULE's other half: a dump of a line equal to the one before it is written as one `*`
    /// unless every line was asked for, and a form this utility performs none of is performed
    /// by nothing.
    #[test]
    fn a_dump_suppresses_a_repeated_line_and_refuses_what_it_performs_none_of() {
        let repeated = "A".repeat(3 * DUMP_BYTES_PER_LINE);
        let filter = Filter::read(DUMP_COMMAND, &words(&["-An", "-tx1"]))
            .expect("the dump is performed");
        let written = filter
            .perform(STANDARD_INPUT_LABEL, &repeated)
            .expect("the dump writes")
            .written;
        assert_eq!(
            written.lines().filter(|line| *line == DUMP_DUPLICATE_LINE).count(),
            1,
            "expected the repeated lines written as one {DUMP_DUPLICATE_LINE:?}, got {written:?}"
        );
        let every = Filter::read(DUMP_COMMAND, &words(&["-An", "-tx1", "-v"]))
            .expect("the dump is performed")
            .perform(STANDARD_INPUT_LABEL, &repeated)
            .expect("the dump writes")
            .written;
        assert_eq!(
            every.lines().count(),
            3,
            "expected every line written under -v, got {every:?}"
        );
        // (case, the arguments)
        let refused: [(&str, &[&str]); 4] = [
            ("a type this utility has none of", &["-tz1"]),
            ("a unit size it has none of", &["-tx3"]),
            ("an address base it has none of", &["-Aq"]),
            ("an option it does not read", &["-w16"]),
        ];
        for (case, arguments) in refused {
            let read = Filter::read(DUMP_COMMAND, &words(arguments));
            assert!(
                read.is_none(),
                "case {case:?}: expected nothing performed of it, got {read:?}"
            );
        }
    }

    /// The seed the generated inputs of the invariant below are built from. Fixed, so a
    /// failure names the one input that broke the invariant and is reproducible from this
    /// file alone.
    const SORT_SEED: u64 = 0x5DEE_CE66_D11D_2000;

    /// How many generated inputs the invariant below is checked over. Bounded: nothing is
    /// written anywhere, so the cost of a case is its own comparison.
    const SORT_CASES: usize = 64;

    /// RULE's invariant half: whatever `sort` is asked to compare by, what it writes is the
    /// lines it READ, each of them once over, in an order no two neighbours break.
    ///
    /// Checked over generated inputs rather than a table: the invariant is about every input,
    /// and the orders (`-n`, `-f`, `-b`, `-r`) are what it has to hold under.
    #[test]
    fn sort_writes_its_own_lines_in_an_order_no_neighbours_break() {
        // A small linear congruential generator, so the inputs are varied and the file alone
        // reproduces them (the constants are Numerical Recipes').
        let mut state = SORT_SEED;
        let mut next = move || {
            state = state
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            (state >> 16) as usize
        };
        let shapes: [&[&str]; 4] = [&[], &["-n"], &["-f", "-b"], &["-nr"]];
        for case in 0..SORT_CASES {
            let arguments = words(shapes[case % shapes.len()]);
            let lines: Vec<String> = (0..(next() % 8 + 1))
                .map(|_| match next() % 4 {
                    0 => format!("{}", next() % 100),
                    1 => format!("  {}", next() % 10),
                    2 => format!("Line{}", next() % 5),
                    _ => format!("line{}", next() % 5),
                })
                .collect();
            let input = format!("{}\n", lines.join("\n"));
            let filter = Filter::read("sort", &arguments)
                .unwrap_or_else(|| panic!("case {case}: expected sort {arguments:?} performed"));
            let written = filter
                .perform(STANDARD_INPUT_LABEL, &input)
                .unwrap_or_else(|refusal| panic!("case {case}: refused with {refusal:?}"))
                .written;
            let answered: Vec<&str> = lines_of(&written);
            let mut held = lines.clone();
            held.sort();
            let mut came_back: Vec<String> = answered.iter().map(|line| (*line).to_string()).collect();
            came_back.sort();
            assert_eq!(
                came_back, held,
                "case {case} (seed {SORT_SEED:#x}, sort {arguments:?}): expected the lines of \
                 {input:?} back, got {written:?}"
            );
            let work = sort_work(&arguments)
                .unwrap_or_else(|| panic!("case {case}: expected sort {arguments:?} performed"));
            for pair in answered.windows(2) {
                let ordering = sort_ordering(work, pair[0], pair[1]);
                assert!(
                    ordering != ::std::cmp::Ordering::Greater,
                    "case {case} (seed {SORT_SEED:#x}, sort {arguments:?}): {:?} must not come \
                     before {:?} in {written:?}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }
}
