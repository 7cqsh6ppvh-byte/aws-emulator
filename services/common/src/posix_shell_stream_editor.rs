// SPDX-License-Identifier: CC0-1.0

//! The STREAM EDITOR a caller-supplied program reads a value out of a line with: `sed`.
//!
//! # The rule this module implements
//!
//! A program that ran a command and wants ONE value out of what that command reported does not
//! read the whole sentence: it edits it down to the value. `sed` is the utility every image
//! these sessions stand for ships for that — "sed is a stream editor … used to perform basic
//! text transformations on an input stream" (GNU sed manual) — and the shape a script uses it
//! in is the substitution whose replacement is a group of its own pattern:
//!
//! ```text
//! code=$(printf '%s' "$reported" | sed -n 's/.*(\(.*\)).*/\1/p')
//! ```
//!
//! A session that performs nothing for that line leaves the program with an EMPTY value where
//! the text it was given held one — and a program whose whole purpose is to carry that value
//! onward then carries nothing, which is indistinguishable from a command that reported nothing
//! at all. So this module performs the utility, over the one input a text filter of such a
//! session reads ([`crate::posix_shell_text_filters`], which invokes it).
//!
//! # What is performed
//!
//! The commands whose output follows from the input alone, each with at most ONE address:
//!
//! * `s/REGEXP/REPLACEMENT/[FLAGS]` — "attempt to match the regular expression against the
//!   pattern space; if successful, replace that portion with the replacement". Its FLAGS are
//!   `g` ("apply the replacement to all matches"), `p` ("if the substitution was made, then
//!   print the new pattern space") and `i`/`I` ("match in a case-insensitive manner"). The
//!   delimiter is the character after the `s`, whichever one the script chose ("the `/`
//!   characters may be uniformly replaced by any other single character"), and the
//!   REPLACEMENT's own forms are the utility's: `&` is "the entire matched portion", `\1`
//!   through `\9` the text of that numbered group, and `\n`, `\t` and `\\` the characters they
//!   spell.
//! * `p` — "print out the pattern space", which is what a script asking for the selected lines
//!   alone writes beside `-n`.
//! * `d` — "delete pattern space", which ends the cycle, so nothing is written for that line.
//! * `q` — "immediately quit the sed script without processing any more input".
//!
//! An address selects which lines a command runs on: a LINE NUMBER, `$` ("the last line of
//! input"), or `/REGEXP/` ("match lines matching the regular expression") — and a command may
//! carry one beside a substitution of its own (`/REGEXP/s/REGEXP/REPLACEMENT/`), where the two
//! patterns are two different patterns. The expression is read as a BASIC regular expression, and as an EXTENDED one under `-E`/`-r` ("use extended
//! regular expressions"), through the ONE translation of those flavours this workspace has
//! ([`crate::posix_shell_text_filters::expression_source`]) and matched by the maintained
//! regular-expression engine — so a pattern written for the utility an image ships matches here
//! what it matches there. `-n` ("suppress automatic printing of pattern space") leaves only
//! what a command prints itself.
//!
//! # What is NOT performed, and what bounds the reading
//!
//! Every other form fails closed, as the invocation that could not be run rather than as an
//! edit of this module's choosing: an address RANGE or a negated address, the line address ZERO
//! ("invalid usage of line address 0"), a replacement naming a GROUP its own pattern does not
//! hold ("invalid reference \N on `s' command's RHS"), the commands that hold a second buffer
//! or branch (`h`, `G`, `b`, `:`), a `{…}` block, a script read from a FILE (`-f`), an edit
//! written back IN PLACE (`-i`, which writes a file rather than a stream), the null-separated
//! form (`-z`), and the numeric occurrence flag of a substitution, whose meaning is an
//! occurrence count this module keeps no state for.
//!
//! The script is caller-supplied text, so the reading of it is bounded in this module and not
//! by the text: a script past [`MAX_SCRIPT_BYTES`] and one holding more than [`MOST_COMMANDS`]
//! commands are read no further, a pattern that compiles past [`MAX_PATTERN_BYTES`] is a
//! command this module performs nothing of, and the walk over the script is ONE pass over its
//! characters — it has no nesting and no recursion, so no depth of the text reaches this
//! process's stack. What the edits PRODUCE is bounded as well as what they read, because a
//! replacement may expand what it matched and one command's pattern space is the next
//! command's: ONE pattern space is bounded by [`MAX_SPACE_BYTES`], and the WHOLE invocation by
//! a single budget ([`MAX_PRODUCED_BYTES`]) that every byte any of its cycles builds or writes
//! is charged against — charged whether the write is made or suppressed (`-n`, `d`), so what is
//! bounded is the PRODUCT of the input's lines and what each line's commands produce, and not
//! either factor on its own. An invocation past any of them is abandoned where it stands,
//! reported as the edit the utility had no room for ([`EDIT_TOO_LARGE`]). What is MATCHED needs
//! no bound of its own: the engine matches in time linear in the input, the input is a
//! session's own file or stream, bounded by that session ([`crate::posix_shell_session`]), and
//! the number of passes over it is bounded by [`MOST_COMMANDS`].

use ::std::sync::OnceLock;

use super::posix_shell_text_filters::expression_source;

/// The utility this module performs, as the name a command line invokes it by.
pub const EDITOR_COMMAND: &str = "sed";

/// Its options that carry a VALUE, which an invocation may write glued to them or as the word
/// after them: the script `-e` names.
pub const VALUE_TAKING_OPTIONS: &[&str] = &["-e", "--expression"];

/// How large a compiled expression one script's pattern may produce, and how large the
/// matcher's own cache may grow for it.
///
/// CHOSEN, not a `sed` limit, for the same reason the selection utility bounds its own
/// ([`crate::posix_shell_text_filters`]): the pattern is caller-supplied text, so what
/// COMPILING one may cost this process is bounded here rather than by the pattern's length.
const MAX_PATTERN_BYTES: usize = 64 * 1024;

/// How many commands ONE script may hold.
///
/// CHOSEN: the script is caller-supplied text, so what one line may ask this module to walk per
/// input line is bounded, far above the one or two commands a script extracting a value writes.
const MOST_COMMANDS: usize = 64;

/// How long the SCRIPT itself may be, in bytes.
///
/// CHOSEN for the same reason: the text arrives from a caller, so the reading of it is bounded
/// before the walk starts rather than by the text's own length.
pub const MAX_SCRIPT_BYTES: usize = 16 * 1024;

/// ONE edit of the pattern space, and the lines it is performed on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Command {
    /// The lines this command runs on, and `None` for one that runs on every line.
    address: Option<Address>,
    /// What it does to the pattern space.
    action: Action,
}

/// Which lines a command runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Address {
    /// A line NUMBER, counted from one.
    Line(usize),
    /// `$`: "the last line of input".
    Last,
    /// `/REGEXP/`: the lines the expression matches, held as the source the engine reads.
    Matching(String),
}

/// What one command does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    /// `s///`: the substitution.
    Substitute(Substitution),
    /// `p`: write the pattern space as it stands.
    Print,
    /// `d`: end this cycle, writing nothing for the line.
    Delete,
    /// `q`: write the pattern space (unless the script was asked for none) and read no more
    /// input.
    Quit,
}

/// One `s///` command: what it matches, what it writes in its place, and its flags.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Substitution {
    /// The pattern, in the syntax the engine reads.
    pattern: String,
    /// `i`/`I`: "match in a case-insensitive manner".
    ignore_case: bool,
    /// `g`: "apply the replacement to all matches".
    global: bool,
    /// `p`: "if the substitution was made, then print the new pattern space".
    print: bool,
    /// The replacement, as the pieces it is made of.
    replacement: Vec<Piece>,
}

/// One piece of a replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    /// Text that stands for itself.
    Text(String),
    /// `&`: "the entire matched portion of the pattern space".
    WholeMatch,
    /// `\1` … `\9`: the text the numbered group matched.
    Group(usize),
}

impl Substitution {
    /// Whether every GROUP this substitution's replacement names is a group `expression` holds:
    /// a reference to one it does not is a script the utility refuses outright ("invalid
    /// reference \\N on `s' command's RHS"), rather than one that writes nothing in its place.
    fn names_only_groups_of(&self, expression: &::regex::Regex) -> bool {
        // `captures_len` counts the whole match as group zero, which `\0` and `&` name.
        let held = expression.captures_len();
        self.replacement.iter().all(|piece| match piece {
            Piece::Group(index) => *index < held,
            Piece::Text(_) | Piece::WholeMatch => true,
        })
    }
}

/// The expressions ONE command needs, compiled: the two are separate, because a command may
/// carry an address that selects lines AND a substitution of its own
/// (`/REGEXP/s/REGEXP/REPLACEMENT/`), and the two patterns are different patterns.
#[derive(Debug, Clone)]
struct Compiled {
    /// The expression the command's `/REGEXP/` address selects lines by, and `None` for a
    /// command whose address is not one (or that carries none).
    address: Option<::regex::Regex>,
    /// The expression its `s///` matches, and `None` for a command that is not one.
    substitution: Option<::regex::Regex>,
}

/// One `sed` invocation: the commands it performs and whether it writes each line itself.
#[derive(Debug, Clone)]
pub struct Script {
    /// `-n`: "suppress automatic printing of pattern space".
    quiet: bool,
    /// The commands, in the order the script wrote them.
    commands: Vec<Command>,
    /// The expressions of those commands, compiled once for the whole run rather than per
    /// input line — filled the first time the script is performed.
    compiled: OnceLock<Vec<Compiled>>,
}

/// Two scripts are the same invocation when they ask for the same thing; what has been
/// COMPILED for one is a cache of that and not part of what it asks ([`Script::compiled`]).
impl PartialEq for Script {
    fn eq(&self, other: &Self) -> bool {
        self.quiet == other.quiet && self.commands == other.commands
    }
}

impl Eq for Script {}

impl Script {
    /// The invocation `options` and `operands` state, beside the ONE file operand it reads
    /// (`None` for an invocation that reads standard input) — and `None` for an option,
    /// command or form this module does not perform (see the module docs).
    ///
    /// The script is the one `-e` named, or the FIRST operand when no option named one, which
    /// is how the utility's own usage reads it.
    #[must_use]
    pub fn read(options: &[String], operands: &[String]) -> Option<(Self, Option<String>)> {
        let mut quiet = false;
        let mut extended = false;
        let mut written: Vec<String> = Vec::new();
        for option in options {
            if let Some(script) = named_script(option) {
                written.push(script.to_string());
                continue;
            }
            if let Some(name) = option.strip_prefix("--") {
                match name {
                    "quiet" | "silent" => quiet = true,
                    "regexp-extended" => extended = true,
                    _ => return None,
                }
                continue;
            }
            // Several valueless flags written as one word, as `-nE` is.
            for flag in option.strip_prefix('-')?.chars() {
                match flag {
                    'n' => quiet = true,
                    'E' | 'r' => extended = true,
                    _ => return None,
                }
            }
        }
        let mut operands = operands.iter();
        if written.is_empty() {
            written.push(operands.next()?.clone());
        }
        let file = operands
            .next()
            .filter(|operand| operand.as_str() != STANDARD_INPUT_OPERAND)
            .cloned();
        // ONE input at a time, like every other filter of such a session.
        if operands.next().is_some() {
            return None;
        }
        let commands = parsed_commands(&written.join("\n"), extended)?;
        let script = Self {
            quiet,
            commands,
            compiled: OnceLock::new(),
        };
        // A pattern the engine cannot read is an invocation this module performs nothing of,
        // rather than one that edits nothing — for the address's own pattern and for the
        // substitution's, each of which the command needs when it carries it. A replacement
        // naming a GROUP its own pattern does not hold is refused the same way: "invalid
        // reference \\N on `s' command's RHS" is the utility's own answer to one, rather than
        // an edit that writes nothing where the script asked for a value.
        let readable = script
            .commands
            .iter()
            .zip(script.expressions())
            .all(|(command, compiled)| {
                let address_read = !matches!(command.address, Some(Address::Matching(_)))
                    || compiled.address.is_some();
                let substitution_read = match (&command.action, compiled.substitution.as_ref()) {
                    (Action::Substitute(substitution), Some(expression)) => {
                        substitution.names_only_groups_of(expression)
                    }
                    (Action::Substitute(_), None) => false,
                    _ => true,
                };
                address_read && substitution_read
            });
        readable.then_some((script, file))
    }

    /// What this invocation writes for `input`.
    ///
    /// One CYCLE per line: the line is the pattern space, the commands whose address selects it
    /// are performed over it in order, and the space is written at the end of the cycle unless
    /// the script was asked for none (`-n`) or a `d` ended the cycle first.
    ///
    /// `Err` is what the utility reports on standard ERROR for an edit it could not hold
    /// ([`EDIT_TOO_LARGE`]): a substitution's replacement may expand what it matched, and one
    /// command's pattern space is the next command's, so the text the edits PRODUCE is bounded
    /// here as well as the text they were given — one pattern space by [`MAX_SPACE_BYTES`], and
    /// the WHOLE invocation by a single budget ([`MAX_PRODUCED_BYTES`]) every byte any cycle
    /// builds or writes is charged against, whether the write is ever made or not. An invocation
    /// past either is abandoned rather than carried on with.
    pub fn performed(&self, input: &str) -> Result<String, String> {
        let lines = lines_of(input);
        let last = lines.len();
        let mut written = String::new();
        // ONE budget for everything this invocation produces, so what bounds the work is the
        // PRODUCT of the cycles and what each produces rather than either on its own.
        let mut produced = Produced::new();
        for (index, line) in lines.iter().enumerate() {
            let mut space = (*line).to_string();
            let mut deleted = false;
            let mut quit = false;
            for (command, compiled) in self.commands.iter().zip(self.expressions()) {
                if !selects(
                    command.address.as_ref(),
                    compiled.address.as_ref(),
                    index + 1,
                    last,
                    &space,
                ) {
                    continue;
                }
                match &command.action {
                    Action::Substitute(substitution) => {
                        let Some(expression) = compiled.substitution.as_ref() else {
                            continue;
                        };
                        let Some((replaced, changed)) =
                            substituted(substitution, expression, &space, &mut produced)
                        else {
                            return Err(EDIT_TOO_LARGE.to_string());
                        };
                        space = replaced;
                        if changed && substitution.print {
                            kept(&mut written, &space, &mut produced)?;
                        }
                    }
                    Action::Print => kept(&mut written, &space, &mut produced)?,
                    Action::Delete => {
                        deleted = true;
                        break;
                    }
                    Action::Quit => {
                        quit = true;
                        break;
                    }
                }
            }
            if !deleted && !self.quiet {
                kept(&mut written, &space, &mut produced)?;
            }
            if quit {
                break;
            }
        }
        Ok(written)
    }

    /// The expressions each command needs, compiled ONCE for the whole run rather than per
    /// input line: its address's own pattern and its substitution's, which are two different
    /// patterns and are held as such ([`Compiled`]).
    fn expressions(&self) -> &[Compiled] {
        self.compiled.get_or_init(|| {
            self.commands
                .iter()
                .map(|command| Compiled {
                    address: match &command.address {
                        // The address's own pattern selects LINES, so what it matches is read
                        // as written: the case-insensitive flag of a substitution is that
                        // substitution's.
                        Some(Address::Matching(pattern)) => expression(pattern, false),
                        _ => None,
                    },
                    substitution: match &command.action {
                        Action::Substitute(substitution) => {
                            expression(&substitution.pattern, substitution.ignore_case)
                        }
                        _ => None,
                    },
                })
                .collect()
        })
    }
}

/// What the utility reports for an edit it could not hold — the text the edits PRODUCED past
/// the bounds this module holds them under, which is the utility's own account of an edit it
/// has no room for ("sed: couldn't re-allocate memory").
pub const EDIT_TOO_LARGE: &str = "sed: couldn't re-allocate memory";

/// How long ONE pattern space may be after an edit, in bytes.
///
/// CHOSEN, and the bound on what the edits PRODUCE rather than on what they were given: a
/// substitution's replacement may expand what it matched (`&` and `\1` each write the matched
/// text again), and one command's pattern space is the next command's, so a script well inside
/// [`MAX_SCRIPT_BYTES`] could otherwise turn one line into an allocation this process has no
/// room for. Far above any line of a session's own bounded files
/// ([`crate::posix_shell_session::Bounds`]), and an edit past it is abandoned
/// ([`EDIT_TOO_LARGE`]) rather than carried on with.
pub const MAX_SPACE_BYTES: usize = 4 * 1024 * 1024;

/// How much ONE invocation may PRODUCE in all, in bytes: every byte any cycle of it builds
/// into a pattern space or writes to standard output, charged against one budget.
///
/// CHOSEN, and the bound the per-space ceiling above cannot give on its own: a fresh pattern
/// space is built for every command of every cycle, so what the work costs is the PRODUCT of
/// the lines and what each line's commands produce — and a script suppressing its output
/// (`-n`, or a `d` closing each cycle) would otherwise perform that product while writing
/// nothing. Far above what a session's own bounded input can legitimately turn into
/// ([`crate::posix_shell_session::Bounds`]), and an invocation that exhausts it is abandoned
/// ([`EDIT_TOO_LARGE`]) rather than carried on with.
pub const MAX_PRODUCED_BYTES: usize = 16 * 1024 * 1024;

/// What is left of one invocation's own [`MAX_PRODUCED_BYTES`].
#[derive(Debug)]
struct Produced {
    /// The bytes still to be had.
    left: usize,
}

impl Produced {
    /// The whole budget, for one invocation.
    fn new() -> Self {
        Self {
            left: MAX_PRODUCED_BYTES,
        }
    }

    /// Take `bytes` of it, and `None` once it is exhausted — weighed BEFORE the bytes are held,
    /// the way a runtime refuses an allocation past a process's limit rather than making it
    /// first.
    fn take(&mut self, bytes: usize) -> Option<()> {
        self.left = self.left.checked_sub(bytes)?;
        Some(())
    }
}

/// Keep `text` as one line of what this invocation wrote, charged against its budget.
fn kept(written: &mut String, text: &str, produced: &mut Produced) -> Result<(), String> {
    // The newline the line is closed by is a byte of the output too.
    if produced.take(text.len().saturating_add(1)).is_none() {
        return Err(EDIT_TOO_LARGE.to_string());
    }
    written.push_str(text);
    written.push('\n');
    Ok(())
}

/// The spelling of standard input among a utility's operands, which is the input it reads
/// anyway.
const STANDARD_INPUT_OPERAND: &str = "-";

/// The script a LONG option named, in either spelling the utility takes it in — and the one a
/// `-e` carried, which the caller has already glued to the option
/// ([`crate::posix_shell_text_filters`]).
fn named_script(option: &str) -> Option<&str> {
    if let Some(script) = option.strip_prefix("--expression=") {
        return Some(script);
    }
    if option.starts_with("--") {
        return None;
    }
    let named = option.strip_prefix("-e")?;
    (!named.is_empty()).then_some(named)
}

/// The expression `pattern` compiles to, and `None` when the engine cannot read it or it
/// compiles past [`MAX_PATTERN_BYTES`].
fn expression(pattern: &str, ignore_case: bool) -> Option<::regex::Regex> {
    ::regex::RegexBuilder::new(pattern)
        .case_insensitive(ignore_case)
        .size_limit(MAX_PATTERN_BYTES)
        .dfa_size_limit(MAX_PATTERN_BYTES)
        .build()
        .ok()
}

/// `input` as the LINES a cycle is performed over: a stream's last newline closes the line
/// before it rather than opening an empty one, and an empty input holds no line at all.
fn lines_of(input: &str) -> Vec<&str> {
    if input.is_empty() {
        return Vec::new();
    }
    input.strip_suffix('\n').unwrap_or(input).split('\n').collect()
}

/// Whether `address` selects the line `number` of an input holding `last` lines, whose pattern
/// space is `space` — and every line for a command carrying none.
fn selects(
    address: Option<&Address>,
    expression: Option<&::regex::Regex>,
    number: usize,
    last: usize,
    space: &str,
) -> bool {
    match address {
        None => true,
        Some(Address::Line(line)) => *line == number,
        Some(Address::Last) => number == last,
        Some(Address::Matching(_)) => {
            expression.is_some_and(|expression| expression.is_match(space))
        }
    }
}

/// `space` with `substitution` applied, and whether anything was replaced — `None` for an edit
/// past [`MAX_SPACE_BYTES`] or past what is left of the invocation's [`MAX_PRODUCED_BYTES`].
///
/// The result is built PIECE BY PIECE, with both bounds weighed before each piece is held,
/// rather than expanded whole and measured afterwards: a replacement may write what it matched
/// several times over (`&` and `\1` each do), so the demand is refused before the bytes are
/// taken, the way a runtime refuses an allocation past a process's limit rather than making it
/// first. EVERY byte built is charged against the invocation's budget, whether this space is
/// ever written or not, which is what bounds the product of the cycles and their expansions.
fn substituted(
    substitution: &Substitution,
    expression: &::regex::Regex,
    space: &str,
    produced: &mut Produced,
) -> Option<(String, bool)> {
    let mut built = String::new();
    let mut changed = false;
    let mut carried = 0;
    for captures in expression.captures_iter(space) {
        let found = captures.get(0)?;
        // What stands between the last match and this one is carried through as it is.
        held(&mut built, space.get(carried..found.start())?, produced)?;
        for piece in &substitution.replacement {
            let text = match piece {
                Piece::Text(text) => text.as_str(),
                Piece::WholeMatch => found.as_str(),
                Piece::Group(index) => captures.get(*index).map_or("", |group| group.as_str()),
            };
            held(&mut built, text, produced)?;
        }
        carried = found.end();
        changed = true;
        // "Replace the first match" is the default; `g` asks for all of them.
        if !substitution.global {
            break;
        }
    }
    held(&mut built, space.get(carried..)?, produced)?;
    Some((built, changed))
}

/// Hold `text` as the next piece of an edit: up to [`MAX_SPACE_BYTES`] in this one pattern
/// space, and out of what is left of the invocation's own budget.
fn held(built: &mut String, text: &str, produced: &mut Produced) -> Option<()> {
    if built.len().saturating_add(text.len()) > MAX_SPACE_BYTES {
        return None;
    }
    produced.take(text.len())?;
    built.push_str(text);
    Some(())
}

/// The commands `text` holds, or `None` for a script carrying a form this module does not
/// perform (see the module docs).
fn parsed_commands(text: &str, extended: bool) -> Option<Vec<Command>> {
    if text.len() > MAX_SCRIPT_BYTES {
        return None;
    }
    let mut words = text.chars().peekable();
    let mut commands: Vec<Command> = Vec::new();
    loop {
        // The separators between two commands, and the comments a script may carry between
        // them: "if the first two characters of the script file are `#n` …" — a comment runs to
        // the end of its line.
        while let Some(character) = words.peek().copied() {
            if character == '#' {
                while words.peek().is_some_and(|held| *held != '\n') {
                    words.next();
                }
                continue;
            }
            if character.is_whitespace() || character == ';' {
                words.next();
                continue;
            }
            break;
        }
        if words.peek().is_none() {
            return Some(commands);
        }
        if commands.len() >= MOST_COMMANDS {
            return None;
        }
        let address = parsed_address(&mut words, extended)?;
        while words.peek().is_some_and(|held| *held == ' ') {
            words.next();
        }
        let action = match words.next()? {
            's' => Action::Substitute(parsed_substitution(&mut words, extended)?),
            'p' => Action::Print,
            'd' => Action::Delete,
            'q' => Action::Quit,
            // Every other command holds a buffer of its own, branches, or opens a block: forms
            // this module performs nothing of.
            _ => return None,
        };
        // Nothing but a separator may follow a command of those.
        if !matches!(&action, Action::Substitute(_)) {
            match words.peek().copied() {
                None => {}
                Some(character) if character == ';' || character.is_whitespace() => {}
                Some(_) => return None,
            }
        }
        commands.push(Command { address, action });
    }
}

/// The address the script wrote before a command, and `None` for a form this module does not
/// perform — a RANGE, a negation, the line address ZERO ("invalid usage of line address 0",
/// which the utility refuses outside a range form this module performs nothing of), or an
/// address whose expression the engine cannot read.
///
/// `Ok(None)` is a command carrying none, which runs on every line; the two are told apart by
/// the nesting, so this answers `Some(None)` for it.
#[allow(clippy::option_option)]
fn parsed_address(
    words: &mut ::std::iter::Peekable<::std::str::Chars<'_>>,
    extended: bool,
) -> Option<Option<Address>> {
    let address = match words.peek().copied() {
        Some(character) if character.is_ascii_digit() => {
            let mut digits = String::new();
            while words.peek().is_some_and(char::is_ascii_digit) {
                digits.push(words.next()?);
            }
            let line: usize = digits.parse().ok()?;
            // Lines are counted from one, so zero names no line at all.
            Some(Address::Line((line > 0).then_some(line)?))
        }
        Some('$') => {
            words.next();
            Some(Address::Last)
        }
        Some('/') => {
            words.next();
            let pattern = delimited(words, '/')?;
            Some(Address::Matching(expression_source(&pattern, extended)?))
        }
        _ => None,
    };
    if address.is_some() {
        // A RANGE and a negated address are forms this module does not perform.
        if words.peek().is_some_and(|held| *held == ',' || *held == '!') {
            return None;
        }
    }
    Some(address)
}

/// The substitution written after an `s`, read off the delimiter it chose.
fn parsed_substitution(
    words: &mut ::std::iter::Peekable<::std::str::Chars<'_>>,
    extended: bool,
) -> Option<Substitution> {
    let delimiter = words.next()?;
    // The delimiter is "any other single character", but one that is part of an expression, of
    // a replacement or of the script's own structure names no delimiter at all.
    if delimiter == '\\' || delimiter == '\n' || delimiter == '&' || delimiter.is_alphanumeric() {
        return None;
    }
    let pattern = delimited(words, delimiter)?;
    let replacement = delimited(words, delimiter)?;
    let mut substitution = Substitution {
        pattern: expression_source(&pattern, extended)?,
        ignore_case: false,
        global: false,
        print: false,
        replacement: parsed_replacement(&replacement),
    };
    while let Some(flag) = words.peek().copied() {
        match flag {
            'g' => substitution.global = true,
            'p' => substitution.print = true,
            'i' | 'I' => substitution.ignore_case = true,
            ';' => break,
            character if character.is_whitespace() => break,
            // The numeric occurrence flag, the `w FILE` that writes one, and `e`, which runs
            // what the space holds: forms this module performs nothing of.
            _ => return None,
        }
        words.next();
    }
    Some(substitution)
}

/// The text up to the next unescaped `delimiter`, with that delimiter consumed — and `None`
/// when the script ended before it.
///
/// An escaped delimiter (`\/` where the delimiter is `/`) is the character itself, as the
/// utility reads one; every other escape is carried through as written, because what reads it
/// is the expression or the replacement this text becomes.
fn delimited(
    words: &mut ::std::iter::Peekable<::std::str::Chars<'_>>,
    delimiter: char,
) -> Option<String> {
    let mut held = String::new();
    loop {
        let character = words.next()?;
        if character == delimiter {
            return Some(held);
        }
        if character == '\\' {
            let escaped = words.next()?;
            if escaped == delimiter {
                held.push(delimiter);
            } else {
                held.push('\\');
                held.push(escaped);
            }
            continue;
        }
        held.push(character);
    }
}

/// `written` as the pieces a replacement is made of: the utility's own forms, and text that
/// stands for itself.
fn parsed_replacement(written: &str) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut text = String::new();
    let mut characters = written.chars();
    while let Some(character) = characters.next() {
        if character == '&' {
            if !text.is_empty() {
                pieces.push(Piece::Text(::std::mem::take(&mut text)));
            }
            pieces.push(Piece::WholeMatch);
            continue;
        }
        if character != '\\' {
            text.push(character);
            continue;
        }
        let Some(escaped) = characters.next() else {
            // A trailing backslash spells nothing, so it is the character itself.
            text.push('\\');
            continue;
        };
        if let Some(group) = escaped.to_digit(10) {
            if !text.is_empty() {
                pieces.push(Piece::Text(::std::mem::take(&mut text)));
            }
            pieces.push(Piece::Group(group as usize));
            continue;
        }
        match escaped {
            'n' => text.push('\n'),
            't' => text.push('\t'),
            // Every other escape spells the character itself, `\&` and `\\` included.
            other => text.push(other),
        }
    }
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `written` as the words a command line hands the utility, with the value-taking options
    /// glued to their value the way the caller hands them over.
    fn invocation(written: &[&str]) -> (Vec<String>, Vec<String>) {
        let mut options: Vec<String> = Vec::new();
        let mut operands: Vec<String> = Vec::new();
        let mut words = written.iter();
        while let Some(word) = words.next() {
            if word.len() > 1 && word.starts_with('-') {
                if VALUE_TAKING_OPTIONS.contains(word) {
                    options.push(format!(
                        "{word}{}",
                        words.next().expect("the option's value")
                    ));
                } else {
                    options.push((*word).to_string());
                }
                continue;
            }
            operands.push((*word).to_string());
        }
        (options, operands)
    }

    /// The script `written` asks for, which must be a form this module performs.
    fn script(written: &[&str]) -> Script {
        let (options, operands) = invocation(written);
        Script::read(&options, &operands)
            .unwrap_or_else(|| panic!("expected {written:?} to be a performed invocation"))
            .0
    }

    /// What `written` writes for `input`, which must be an edit this module could hold.
    fn performed(written: &[&str], input: &str) -> String {
        script(written)
            .performed(input)
            .unwrap_or_else(|reported| panic!("expected {written:?} to be performed: {reported}"))
    }

    /// The sentence the AWS CLI reports a refused call in, which is the text a boot program
    /// reads an error code out of.
    const REPORTED: &str =
        "An error occurred (AccessDenied) when calling the PutObject operation: Access Denied\n";

    /// RULE: a substitution writes the pattern space with the matched portion replaced, and the
    /// replacement's own forms name what was matched.
    #[test]
    fn a_substitution_writes_what_its_replacement_names() {
        // (case, the words the line invoked it with, the input, what it writes)
        let rows: [(&str, &[&str], &str, &str); 9] = [
            (
                "the parenthesised group alone, printed by the flag",
                &["-n", "s/.*(\\(.*\\)).*/\\1/p"],
                REPORTED,
                "AccessDenied\n",
            ),
            (
                "the same under the extended flavour",
                &["-E", "s/.*\\(([A-Za-z]+)\\).*/\\1/"],
                REPORTED,
                "AccessDenied\n",
            ),
            (
                "the script named by an option",
                &["-n", "-e", "s/.*(\\(.*\\)).*/\\1/p"],
                REPORTED,
                "AccessDenied\n",
            ),
            (
                "a delimiter of the script's own choosing",
                &["-n", "s|.*(\\(.*\\)).*|\\1|p"],
                REPORTED,
                "AccessDenied\n",
            ),
            (
                "the whole match, which `&` names",
                &["s/Access[A-Za-z]*/[&]/"],
                "AccessDenied\n",
                "[AccessDenied]\n",
            ),
            (
                "every match, which the global flag asks for",
                &["s/o/0/g"],
                "foo boo\n",
                "f00 b00\n",
            ),
            (
                "the first match alone, which is the default",
                &["s/o/0/"],
                "foo boo\n",
                "f0o boo\n",
            ),
            (
                "a match found without regard to case",
                &["s/accessdenied/seen/I"],
                "AccessDenied\n",
                "seen\n",
            ),
            (
                "a line the pattern does not match, written as it stands",
                &["s/missing/seen/"],
                "AccessDenied\n",
                "AccessDenied\n",
            ),
        ];
        for (case, written, input, expected) in rows {
            let edited = performed(written, input);
            assert_eq!(
                edited, expected,
                "case {case:?}: expected {expected:?}, got {edited:?}"
            );
        }
    }

    /// RULE: an address selects which lines a command runs on, and `-n` leaves only what a
    /// command printed itself.
    #[test]
    fn an_address_selects_the_lines_a_command_runs_on() {
        let input = "first\nsecond\nthird\n";
        // (case, the words, what it writes)
        let rows: [(&str, &[&str], &str); 8] = [
            ("the second line, printed", &["-n", "2p"], "second\n"),
            ("the last line, printed", &["-n", "$p"], "third\n"),
            (
                "the lines an expression matches",
                &["-n", "/ir/p"],
                "first\nthird\n",
            ),
            ("one line deleted", &["2d"], "first\nthird\n"),
            (
                "every line written twice by a print beside the automatic one",
                &["1p"],
                "first\nfirst\nsecond\nthird\n",
            ),
            ("the input cut short", &["2q"], "first\nsecond\n"),
            // An address BESIDE a substitution of its own: the two patterns are different
            // patterns, so the lines the address selects are edited by the substitution's.
            (
                "a substitution on the lines its own address selects",
                &["/ir/s/first/edited/"],
                "edited\nsecond\nthird\n",
            ),
            (
                "a substitution whose address selects no line",
                &["/absent/s/first/edited/"],
                "first\nsecond\nthird\n",
            ),
        ];
        for (case, written, expected) in rows {
            let edited = performed(written, input);
            assert_eq!(
                edited, expected,
                "case {case:?}: expected {expected:?}, got {edited:?}"
            );
        }
    }

    /// RULE: several commands are performed over one pattern space in the order the script
    /// wrote them.
    #[test]
    fn the_commands_of_one_script_are_performed_in_order() {
        let edited = performed(&["-n", "s/^a/A/; s/z$/Z/; p"], "abcz\n");
        assert_eq!(
            edited, "AbcZ\n",
            "expected both substitutions and then the print, got {edited:?}"
        );
    }

    /// RULE: what the edits PRODUCE is bounded as well as what they read — a replacement that
    /// expands what it matched is abandoned where it stands, for one pattern space and for the
    /// invocation as a whole, whether what it produced is written or suppressed.
    #[test]
    fn an_edit_past_the_bytes_one_may_produce_is_abandoned() {
        // Each command writes the whole pattern space several times over, so the space grows by
        // a factor per command: the script is a few bytes and the input one line.
        let doubling = vec!["s/.*/&&&&&&&&/"; MOST_COMMANDS / 2].join(";");
        let reported = script(&[&doubling])
            .performed("grown\n")
            .expect_err("expected the edit to be abandoned rather than held");
        assert_eq!(
            reported, EDIT_TOO_LARGE,
            "expected the utility's own account of an edit it had no room for, got {reported:?}"
        );
        // The SUM over the cycles is bounded too, and charged even where nothing is written: a
        // script whose per-line expansion stays well inside the per-space ceiling and then
        // suppresses its output exhausts the invocation's own budget. Each of the three
        // substitutions writes the space sixteen times over, so one 16-byte line produces about
        // 70 KiB and the budget is gone long before the last line.
        let sixteen_fold = "s/.*/&&&&&&&&&&&&&&&&/";
        let per_line = [sixteen_fold; 3].join(";");
        let lines = "0123456789abcdef\n".repeat(1_024);
        let suppressed = script(&["-n", &per_line])
            .performed(&lines)
            .expect_err("expected the invocation's own budget to be exhausted");
        assert_eq!(
            suppressed, EDIT_TOO_LARGE,
            "expected the same account for a suppressed expansion, got {suppressed:?}"
        );
        // And an edit inside the bounds is performed as written, so they refuse only what they
        // are for.
        let edited = performed(&["s/.*/&&/"], "held\n");
        assert_eq!(
            edited, "heldheld\n",
            "expected an edit inside the bound to be performed, got {edited:?}"
        );
    }

    /// RULE's fail-closed half: an invocation whose form this module does not perform is not
    /// performed at all, rather than answered with an edit of this module's choosing — which
    /// holds for a script that is MALFORMED, TRUNCATED or past the bounds this module reads one
    /// under as much as for a command outside the catalog.
    #[test]
    fn a_form_outside_the_catalog_is_not_performed() {
        // A script past [`MAX_SCRIPT_BYTES`], and one holding more commands than
        // [`MOST_COMMANDS`]: each is read no further rather than walked because the text asked
        // for it.
        let oversized = format!("s/a/{}/", "b".repeat(MAX_SCRIPT_BYTES));
        let too_many = vec!["p"; MOST_COMMANDS + 1].join(";");
        // (case, the words a line invoked it with)
        let rows: [(&str, &[&str]); 19] = [
            ("an edit written back in place", &["-i", "s/a/b/"]),
            ("a script read from a file", &["-f", "edits.sed"]),
            ("the null-separated form", &["-z", "s/a/b/"]),
            ("an option it has none of", &["-x", "s/a/b/"]),
            ("an address range", &["-n", "1,2p"]),
            ("a negated address", &["-n", "1!p"]),
            ("the line address zero", &["-n", "0p"]),
            ("a command holding a second buffer", &["-n", "h"]),
            ("a command that branches", &["-n", "b"]),
            ("a block of commands", &["-n", "/a/{p}"]),
            ("the numeric occurrence flag", &["s/o/0/2"]),
            ("a flag it has none of", &["s/o/0/w out"]),
            ("a substitution whose delimiters are unclosed", &["s/a/b"]),
            ("a substitution truncated after its command", &["s"]),
            ("an expression the engine cannot read", &["-E", "s/a(/b/"]),
            (
                "a replacement naming a group the pattern does not hold",
                &["-n", "s/\\(a\\)/\\2/p"],
            ),
            (
                "a replacement naming a group of ANOTHER command's pattern",
                &["-n", "s/\\(a\\)\\(b\\)/\\1/; s/c/\\2/p"],
            ),
            ("a script past the bytes one is read under", &[&oversized]),
            ("a script past the commands one may hold", &[&too_many]),
        ];
        for (case, written) in rows {
            let (options, operands) = invocation(written);
            let read = Script::read(&options, &operands);
            assert!(
                read.is_none(),
                "case {case:?}: expected {written:?} not to be performed, got {read:?}"
            );
        }
        // And an invocation naming no script at all, which is the one form with no words to
        // table above.
        assert!(
            Script::read(&["-n".to_string()], &[]).is_none(),
            "case \"no script at all\": expected nothing to be performed, got a script"
        );
    }

    /// RULE: the file operand is the ONE input the invocation reads, and `-` is the standard
    /// input it would read anyway.
    #[test]
    fn the_operand_after_the_script_is_the_input_it_reads() {
        // (case, the words, the file it reads)
        let rows: [(&str, &[&str], Option<&str>); 4] = [
            ("no operand at all", &["-n", "1p"], None),
            ("the standard input's own spelling", &["-n", "1p", "-"], None),
            ("a file", &["-n", "1p", "/tmp/reported"], Some("/tmp/reported")),
            (
                "a file beside a script an option named",
                &["-n", "-e", "1p", "/tmp/reported"],
                Some("/tmp/reported"),
            ),
        ];
        for (case, written, expected) in rows {
            let (options, operands) = invocation(written);
            let (_, file) = Script::read(&options, &operands)
                .unwrap_or_else(|| panic!("case {case:?}: expected a performed invocation"));
            assert_eq!(
                file.as_deref(),
                expected,
                "case {case:?}: expected the input {expected:?}, got {file:?}"
            );
        }
    }
}
