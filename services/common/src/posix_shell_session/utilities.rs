// SPDX-License-Identifier: CC0-1.0

//! The UTILITIES the shared shell session performs ITSELF: the expression evaluator, the
//! options a program sets, the file utilities over the session's own tree, the text filters,
//! the directory it is in, `sleep`, `tee`, `printf`, `seq`, `test`, a nested `sh` program and
//! the `.` that reads one — moved out of the session's own file so each file stays inside this
//! project's own length limit; the commands themselves are unchanged.
//!
//! Each one's whole effect is inside the session and the tree it works over, which is what
//! makes it a command this process can perform at all ([`super::BUILT_IN_COMMANDS`],
//! [`super::VOLUME_COMMANDS`]), and [`ShellSession::run_built_in`] is what dispatches a
//! command name to the one that answers it.

use super::*;

impl ShellSession {
    /// Perform `expr`: write the VALUE of the expression its arguments make.
    ///
    /// The words are the expression — the shell has already expanded and split them — and what
    /// they come to is computed by the one evaluator this workspace has for such an expression
    /// ([`super::posix_shell_arithmetic`]), whose operators and integer semantics are this
    /// utility's own. The value is written on one line, and the status is the utility's: "0 if
    /// the expression is neither null nor 0", 1 when it is, and the status it answers an
    /// expression it cannot evaluate with ("2 — invalid expression") — a word that is neither an
    /// integer nor one of [`EXPRESSION_OPERATORS`], an expression past the bounds a program's
    /// text is read under, one the grammar does not read, and one with no value at all, a
    /// division by zero among them.
    ///
    /// The words are a program's own text, so the text they make is held to the SAME bounds a
    /// line of that program is read under ([`within_parse_bounds`]) before anything parses it:
    /// reading an expression costs the grammar a level of recursion per group it nests, and that
    /// recursion is what those bounds keep in range.
    pub(super) fn run_expression(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let Some(value) = expression_value(arguments, &self.config.bounds) else {
            return self.config.statuses.syntax_error;
        };
        if !self.write_stdout(&format!("{value}\n"), redirections) {
            return self.config.statuses.failure;
        }
        if value == 0 {
            return self.config.statuses.failure;
        }
        self.config.statuses.success
    }

    /// Perform `set`: turn the shell OPTIONS its words name on (`-`) or off (`+`), for the
    /// options whose effect this session performs ([`ShellOption`]).
    ///
    /// `set` with no word at all writes "the names and values of all shell variables", which
    /// is what the utility does when it is given none. Every other FORM is one no session
    /// performs — an option whose effect it does not perform, a positional-parameter
    /// assignment, `set --` — and fails closed as a command that could not be run, with no
    /// option changed: the words are read first and applied only once every one of them is an
    /// option this session performs, so a program is never left half-way between two sets of
    /// options.
    pub(super) fn run_set(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        if arguments.is_empty() {
            let written: String = self
                .variables
                .iter()
                .map(|(name, value)| format!("{name}={value}\n"))
                .collect();
            return if self.write_stdout(&written, redirections) {
                self.config.statuses.success
            } else {
                self.config.statuses.failure
            };
        }
        let mut changes: Vec<(ShellOption, bool)> = Vec::new();
        let mut words = arguments.iter();
        while let Some(word) = words.next() {
            // `-` turns the options its letters name on and `+` turns them off, which is the
            // way round the utility is specified.
            let (on, letters) = match (word.strip_prefix('-'), word.strip_prefix('+')) {
                (Some(letters), _) => (true, letters),
                (_, Some(letters)) => (false, letters),
                _ => return self.config.statuses.could_not_run,
            };
            if letters.is_empty() {
                return self.config.statuses.could_not_run;
            }
            for letter in letters.chars() {
                // `o` names the option by its long NAME, which is the word after this one —
                // wherever in the group the letter stands, so `-uo pipefail` sets both the
                // option its letter names and the one its name does. It is the only spelling
                // some options have.
                if letter == LONG_OPTION_LETTER {
                    let Some(option) = words.next().and_then(|named| option_named(named)) else {
                        return self.config.statuses.could_not_run;
                    };
                    changes.push((option, on));
                    continue;
                }
                let Some(option) = option_lettered(letter) else {
                    return self.config.statuses.could_not_run;
                };
                changes.push((option, on));
            }
        }
        for (option, on) in changes {
            match option {
                ShellOption::ErrExit => self.options.errexit = on,
                ShellOption::NoUnset => self.options.nounset = on,
                ShellOption::PipeFail => self.options.pipefail = on,
            }
        }
        self.config.statuses.success
    }

    /// Perform one of the commands a session working over a TREE provides
    /// ([`VOLUME_COMMANDS`]) — a machine's ([`Self::in_volume`]) or its own working one
    /// ([`Self::with_file_utilities`]) — over that tree and nothing else.
    ///
    /// `printf` writes its format with its arguments substituted. `mkdir` makes a
    /// directory (`-p` makes the ones above it too), `touch` makes an empty file where the
    /// tree holds none, and `rm` removes a file (`-f` passes over one that is not there).
    /// `sync` flushes the tree, which has nothing pending in it.
    /// `ls` writes the names the tree holds at the paths it was given ([`Self::run_list`]).
    /// `tee` writes what it READS into each file it names and passes it on
    /// ([`Self::run_tee`]).
    /// `test`, and its `[` spelling, answers a question about the tree or about two values.
    /// `sh -c` performs a program in THIS session, which is how a machine's init system
    /// runs one line of a script, `sh FILE` performs the script the tree holds at that path
    /// in the same way, `.` performs the commands of a file the tree holds in it
    /// ([`Self::run_dot`]), and `sleep` states the TIME the program took
    /// ([`Self::slept`]).
    pub(super) fn run_volume_command(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> i32 {
        match name {
            // The utilities that work over the session's FILES are the shared reading of them
            // ([`super::posix_shell_files`]), performed over this session's own tree.
            name if posix_shell_files::FILE_COMMANDS.contains(&name) => {
                self.run_files_command(name, arguments, redirections)
            }
            "printf" => self.run_printf(arguments, redirections),
            TEE_COMMAND => self.run_tee(arguments, redirections),
            "test" | "[" => self.run_test(name, arguments),
            "sh" | "bash" => self.run_nested_program(arguments, redirections),
            "." | "source" => self.run_dot(arguments, redirections),
            "sleep" => self.run_sleep(arguments, redirections),
            _ => self.config.statuses.could_not_run,
        }
    }

    /// Perform `cd`: change the directory the paths a program names without one are resolved
    /// against ([`Self::at`]).
    ///
    /// The operand is resolved against the directory the session is in now, so a relative
    /// operand walks from there, and the change happens only for a directory the tree HOLDS:
    /// a path it holds a file at is not a directory and a path it holds nothing at is not
    /// there, each reported in the wording the utility reports it in and leaving the session
    /// where it was. An invocation with no operand changes to the directory `HOME` names, and
    /// changes nothing at all for a session whose environment publishes none — "the default
    /// behavior is implementation-defined and no further action shall be taken"; `cd -`
    /// changes back to the directory before this one and writes it, as a shell does.
    ///
    /// A session whose tree is its own performs none of this: such a tree keys a file by the
    /// path a program named and holds no directory to be in.
    pub(super) fn run_change_directory(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        if self.volume.is_none() {
            return self.config.statuses.could_not_run;
        }
        let operand = arguments
            .iter()
            .map(String::as_str)
            .find(|word| *word == PREVIOUS_DIRECTORY_OPERAND || !word.starts_with('-'));
        let previous = operand == Some(PREVIOUS_DIRECTORY_OPERAND);
        let named = match operand {
            Some(PREVIOUS_DIRECTORY_OPERAND) => match self
                .variable(PREVIOUS_DIRECTORY_VARIABLE)
                .map(str::to_string)
            {
                Some(held) => held,
                None => {
                    let _ = self.write_stderr(
                        &format!("{CHANGE_DIRECTORY}: {PREVIOUS_DIRECTORY_VARIABLE} not set\n"),
                        redirections,
                    );
                    return self.config.statuses.failure;
                }
            },
            Some(named) => named.to_string(),
            None => match self
                .variable(HOME_VARIABLE)
                .filter(|held| !held.is_empty())
                .map(str::to_string)
            {
                Some(home) => home,
                None => return self.config.statuses.success,
            },
        };
        let target = self.at(&named);
        if self.tree_holds_file(&target) {
            let _ = self.write_stderr(
                &format!("{CHANGE_DIRECTORY}: {named}: Not a directory\n"),
                redirections,
            );
            return self.config.statuses.failure;
        }
        if !self.tree_holds_directory(&target) {
            let _ = self.write_stderr(
                &format!("{CHANGE_DIRECTORY}: {named}: No such file or directory\n"),
                redirections,
            );
            return self.config.statuses.failure;
        }
        let left = ::std::mem::replace(&mut self.working_directory, target.clone());
        let _ = self.set_variable(PREVIOUS_DIRECTORY_VARIABLE.to_string(), left);
        let _ = self.set_variable(WORKING_DIRECTORY_VARIABLE.to_string(), target.clone());
        if previous && !self.write_stdout(&format!("{target}\n"), redirections) {
            return self.config.statuses.failure;
        }
        self.config.statuses.success
    }

    /// Perform `pwd`: write the directory this session is in — "write the absolute pathname of
    /// the current working directory".
    pub(super) fn run_print_directory(&mut self, redirections: &Redirections) -> i32 {
        if self.volume.is_none() {
            return self.config.statuses.could_not_run;
        }
        let written = format!("{}\n", self.working_directory);
        if self.write_stdout(&written, redirections) {
            self.config.statuses.success
        } else {
            self.config.statuses.failure
        }
    }

    /// Perform one of the FILE utilities ([`posix_shell_files::FILE_COMMANDS`]) over this
    /// session's tree, and write what it produced through this session's own streams.
    ///
    /// WHAT each utility does and SAYS is the shared reading of it; what the session adds is
    /// where its files are ([`SessionFiles`]) and where its two streams go. `cat` with no
    /// operand reads STANDARD INPUT, which only the session can resolve — the file one was
    /// redirected from, or what the stage before it in a pipeline wrote.
    pub(super) fn run_files_command(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> i32 {
        let reads_input = name == "cat" && !posix_shell_files::names_an_operand(arguments);
        let input = if reads_input {
            match self.read_standard_input(name, redirections) {
                Ok(input) => Some(input),
                Err(status) => return status,
            }
        } else {
            None
        };
        let performed = {
            let mut files = SessionFiles { session: self };
            posix_shell_files::perform_file_command(
                name,
                arguments,
                &mut files,
                input.as_deref(),
            )
        };
        let Some(outcome) = performed else {
            return self.config.statuses.could_not_run;
        };
        if !outcome.errors.is_empty() {
            let _ = self.write_stderr(&outcome.errors, redirections);
        }
        if !outcome.output.is_empty() && !self.write_stdout(&outcome.output, redirections) {
            return self.config.statuses.failure;
        }
        if outcome.succeeded {
            self.config.statuses.success
        } else {
            self.config.statuses.failure
        }
    }

    /// Perform one of the TEXT FILTERS ([`TEXT_FILTER_COMMANDS`]) over its one input: the file
    /// it names, or standard input.
    ///
    /// What it writes is what [`super::posix_shell_text_filters`] computed over those bytes —
    /// a digest, a count, a selection — and nothing of the invocation is interpreted here. An
    /// option or operand form that module does not perform is a command this session could not
    /// run, a file the tree holds none of is reported the way the file utilities report one,
    /// and a filter with no input at all could not run either: there is no terminal behind
    /// standard input here.
    pub(super) fn run_text_filter(
        &mut self,
        name: &str,
        arguments: &[String],
        redirections: &Redirections,
    ) -> i32 {
        let Some(filter) = Filter::read(name, arguments) else {
            return self.config.statuses.could_not_run;
        };
        let (label, input) = match filter.file() {
            Some(path) => match self.read_path(path) {
                Some(held) => (path.to_string(), held),
                None => {
                    let _ = self.write_stderr(
                        &format!("{name}: {path}: No such file or directory\n"),
                        redirections,
                    );
                    return self.config.statuses.failure;
                }
            },
            None => match self.read_standard_input(name, redirections) {
                Ok(input) => (STANDARD_INPUT_LABEL.to_string(), input),
                Err(status) => return status,
            },
        };
        let written = match filter.perform(&label, &input) {
            Ok(performed) => performed,
            // An input the utility cannot compute over: what it writes about it goes to
            // standard error, and nothing is written to standard output.
            Err(refusal) => {
                let _ = self.write_stderr(&format!("{refusal}\n"), redirections);
                return self.config.statuses.failure;
            }
        };
        if !self.write_stdout(&written.written, redirections) {
            return self.config.statuses.failure;
        }
        // The status of a utility that reports a SELECTION is that selection
        // ([`super::posix_shell_text_filters::Selection`]), which is what an `if` around such
        // a command branches on; every other one answers success for an input it computed
        // over.
        if written.selected == Some(false) {
            return self.config.statuses.failure;
        }
        self.config.statuses.success
    }

    /// `awk`: run the PROGRAM the invocation carries over its one input — the file it named, or
    /// standard input.
    ///
    /// The program's text and the input are read out of this session (its tree, the stage before
    /// it in a pipeline), and what the program MEANS is the language implementation's
    /// ([`super::super::posix_shell_awk`]), whose containment and bounds are stated there. An
    /// invocation or a program that module performs nothing of is a command this session could
    /// not run; a program it ran answers on both streams with the status it exited with.
    pub(super) fn run_awk(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let Some(invocation) = AwkInvocation::read(arguments) else {
            return self.config.statuses.could_not_run;
        };
        // `-f progfile` reads the program out of a file of this session's tree, exactly as a
        // file operand's input is read below.
        let program = match (invocation.program_file(), invocation.program()) {
            (Some(path), _) => match self.read_path(path) {
                Some(held) => held,
                None => {
                    let _ = self.write_stderr(
                        &format!("{AWK_COMMAND}: can't open file {path}\n"),
                        redirections,
                    );
                    return self.config.statuses.failure;
                }
            },
            (None, Some(program)) => program.to_string(),
            (None, None) => return self.config.statuses.could_not_run,
        };
        let input = match invocation.input_file() {
            Some(path) => match self.read_path(path) {
                Some(held) => held,
                None => {
                    let _ = self.write_stderr(
                        &format!("{AWK_COMMAND}: can't open file {path}\n"),
                        redirections,
                    );
                    return self.config.statuses.failure;
                }
            },
            None => match self.read_standard_input(AWK_COMMAND, redirections) {
                Ok(input) => input,
                // There is no terminal behind standard input here, so a program given none
                // reads NOTHING AT ALL: an empty input, which is also what a program with only
                // a `BEGIN` action reads. A redirection naming a file the tree holds nothing at
                // is the utility's own failure and keeps it.
                Err(status) if status == self.config.statuses.could_not_run => String::new(),
                Err(status) => return status,
            },
        };
        let Some(run) = awk_performed(&invocation, &program, &input) else {
            return self.config.statuses.could_not_run;
        };
        if !run.errors.is_empty() {
            let _ = self.write_stderr(&run.errors, redirections);
        }
        if !run.output.is_empty() && !self.write_stdout(&run.output, redirections) {
            return self.config.statuses.failure;
        }
        run.status
    }

    /// `sleep`: the time the program asked to take, added to what this session has slept
    /// ([`Self::slept`]).
    ///
    /// No thread waits for it. This session performs a program's commands in process and
    /// has no clock of its own to spend, so what a `sleep` states is the TIME THE PROGRAM
    /// TOOK: the caller whose API reports a duration, or converges a submitted task on one,
    /// honours it, and a caller that reports no duration performs the sleep in no time at
    /// all. What one program may ask for in total is bounded ([`Bounds::sleep_seconds`]).
    ///
    /// "The sleep utility shall suspend execution for at least the integral number of
    /// seconds specified by the time operand": a time this command cannot read is the
    /// utility's own usage failure, and so is a missing operand.
    ///
    /// A wait that takes the program past the time the environment it runs in ALLOWS it
    /// ([`ShellSession::allowing_time`]) is where that environment ENDS it: the program
    /// never comes back from this wait, so nothing after it is performed and what it had
    /// written before it is all it ever wrote.
    pub(super) fn run_sleep(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let Some(operand) = arguments.iter().find(|argument| !argument.starts_with('-')) else {
            let _ = self.write_stderr("sleep: missing operand\n", redirections);
            return self.config.statuses.failure;
        };
        let Some(seconds) = stated_seconds(operand) else {
            let _ = self.write_stderr(
                &format!("sleep: invalid time interval '{operand}'\n"),
                redirections,
            );
            return self.config.statuses.failure;
        };
        let asked = ::std::time::Duration::try_from_secs_f64(seconds)
            .unwrap_or(::std::time::Duration::ZERO);
        let ceiling = ::std::time::Duration::from_secs(self.config.bounds.sleep_seconds);
        self.slept = self.slept.saturating_add(asked).min(ceiling);
        if let Some(allowed) = self
            .allowed_time()
            .filter(|allowed| self.slept > *allowed)
        {
            // The program got no further than this allowance, so that is the time it took:
            // the wait it asked for beyond the deadline is time it never reached.
            self.slept = allowed;
            self.end_for_time();
            return super::ENDED_FOR_TIME_STATUS;
        }
        self.config.statuses.success
    }

    /// `tee`: "copy standard input to each OUTPUT FILE and also to standard output".
    ///
    /// What it reads is its standard input ([`Self::read_standard_input`]) — a here-document,
    /// a file an input redirection named, or what the stage before it in a pipeline wrote —
    /// and it is written into every file operand, from the start or APPENDED for `-a`
    /// ("append the output to the files"), and then passed on. A write the tree will not take
    /// is reported in the utility's own wording and the command answers failure, without
    /// stopping the files after it.
    pub(super) fn run_tee(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let append = arguments
            .iter()
            .any(|argument| argument == "-a" || argument == "--append");
        let paths: Vec<String> = arguments
            .iter()
            .filter(|argument| !argument.starts_with('-'))
            .cloned()
            .collect();
        let input = match self.read_standard_input(TEE_COMMAND, redirections) {
            Ok(input) => input,
            Err(status) => return status,
        };
        let mut status = self.config.statuses.success;
        for path in paths {
            if !self.write_path(&path, &input, append) {
                let _ = self.write_stderr(
                    &format!("{TEE_COMMAND}: {path}: Cannot write to file\n"),
                    redirections,
                );
                status = self.config.statuses.failure;
            }
        }
        if !self.write_stdout(&input, redirections) {
            status = self.config.statuses.failure;
        }
        status
    }

    /// `printf`: the format with its arguments substituted, on standard output.
    ///
    /// What one format writes is the workspace's one reading of a `printf` format
    /// ([`crate::posix_shell_printf::printf_formatted`]) — its conversions with the flags, the
    /// field width and the precision each states, reused while arguments remain — so a
    /// program that renders a value writes the same text whichever session performs it. A
    /// format carrying a conversion or an escape that reading performs nothing of writes
    /// NOTHING and answers failure: the utility ran and refused the format.
    pub(super) fn run_printf(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let Some((format, rest)) = arguments.split_first() else {
            let _ = self.write_stderr("printf: usage: printf format [arguments]\n", redirections);
            return self.config.statuses.failure;
        };
        let Some(text) = crate::posix_shell_printf::printf_formatted(format, rest) else {
            let _ = self.write_stderr(
                &format!("printf: {format}: invalid format\n"),
                redirections,
            );
            return self.config.statuses.failure;
        };
        if self.write_stdout(&text, redirections) {
            self.config.statuses.success
        } else {
            self.config.statuses.failure
        }
    }

    /// `seq`: the numbers from the first operand to the last, in steps of the increment
    /// between them, one per line — "seq LAST", "seq FIRST LAST" and "seq FIRST INCREMENT
    /// LAST", which is the form a program written as "try this a few times" iterates over.
    ///
    /// `-s` writes a separator of its own between the numbers instead of a line ending, and
    /// `-w` pads them with leading zeros to a common width, as the utility does. A sequence
    /// that does not reach its last number writes nothing and answers success, which is what
    /// `seq 5 1` does.
    ///
    /// How many numbers one invocation writes is bounded by [`MAX_SEQUENCE_NUMBERS`], the
    /// emulator's own number: the operands are a caller's text, so a sequence past it is one
    /// this command does not perform rather than output this process holds. A non-integer
    /// operand, and an option this command does not read, are the same closed failure: nothing
    /// is written.
    pub(super) fn run_sequence(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let mut separator: Option<String> = None;
        let mut equal_width = false;
        let mut operands: Vec<i64> = Vec::new();
        let mut words = arguments.iter();
        while let Some(word) = words.next() {
            if word == "--" {
                for operand in words.by_ref() {
                    match operand.parse::<i64>() {
                        Ok(number) => operands.push(number),
                        Err(_) => return self.config.statuses.could_not_run,
                    }
                }
                break;
            }
            // A negative number is an operand, not an option, which is what makes the
            // leading-dash test a test of the WHOLE word.
            if word.parse::<i64>().is_ok() {
                operands.push(word.parse::<i64>().unwrap_or_default());
                continue;
            }
            if word == "-s" || word == "--separator" {
                match words.next() {
                    Some(given) => separator = Some(given.clone()),
                    None => return self.config.statuses.could_not_run,
                }
                continue;
            }
            if let Some(given) = word
                .strip_prefix("--separator=")
                .or_else(|| word.strip_prefix("-s"))
            {
                separator = Some(given.to_string());
                continue;
            }
            if word == "-w" || word == "--equal-width" {
                equal_width = true;
                continue;
            }
            // Anything else — an option this command does not read, and an operand that is no
            // integer — is an invocation it performs nothing of.
            return self.config.statuses.could_not_run;
        }
        let (first, increment, last) = match operands.as_slice() {
            [last] => (1, 1, *last),
            [first, last] => (*first, 1, *last),
            [first, increment, last] => (*first, *increment, *last),
            _ => return self.config.statuses.could_not_run,
        };
        if increment == 0 {
            return self.config.statuses.could_not_run;
        }
        let mut numbers: Vec<i64> = Vec::new();
        let mut at = first;
        while (increment > 0 && at <= last) || (increment < 0 && at >= last) {
            if numbers.len() >= MAX_SEQUENCE_NUMBERS {
                return self.config.statuses.could_not_run;
            }
            numbers.push(at);
            match at.checked_add(increment) {
                Some(next) => at = next,
                None => break,
            }
        }
        let width = if equal_width {
            numbers
                .iter()
                .map(|number| number.to_string().len())
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let written: Vec<String> = numbers
            .iter()
            .map(|number| format!("{:0>width$}", number.to_string()))
            .collect();
        // The sequence ends with a line ending whichever separator the invocation named, which
        // is what the utility writes.
        let text = match written.is_empty() {
            true => String::new(),
            false => format!(
                "{}\n",
                written.join(separator.as_deref().unwrap_or("\n"))
            ),
        };
        if self.write_stdout(&text, redirections) {
            self.config.statuses.success
        } else {
            self.config.statuses.failure
        }
    }

    /// `test` / `[`: the question its arguments ask, answered as a status — success for
    /// true, failure for false.    ///
    /// The questions answered are the ones a boot script asks: whether the tree holds a
    /// path (`-e`), a file (`-f`), a directory (`-d`) or a file with something in it
    /// (`-s`), whether a string is empty (`-z`) or not (`-n`), whether two strings are
    /// equal (`=`, `!=`), and how two integers compare (`-eq`, `-ne`, `-lt`, `-le`, `-gt`,
    /// `-ge`). A single argument is true when it is not empty. A form outside that set is
    /// one this command does not answer, which is reported as a command that could not run
    /// rather than as a false answer.
    pub(super) fn run_test(&mut self, name: &str, arguments: &[String]) -> i32 {
        let mut arguments = arguments.to_vec();
        if name == "[" {
            // The `[` spelling is the same utility, and its last argument is the closing
            // bracket rather than part of the question.
            if arguments.last().map(String::as_str) != Some("]") {
                return self.config.statuses.could_not_run;
            }
            arguments.pop();
        }
        let negated = arguments.first().map(String::as_str) == Some("!");
        if negated {
            arguments.remove(0);
        }
        let Some(answer) = self.test_answer(&arguments) else {
            return self.config.statuses.could_not_run;
        };
        if answer != negated {
            self.config.statuses.success
        } else {
            self.config.statuses.failure
        }
    }

    /// [`Self::run_test`]'s reading of the question, or `None` for a form it does not
    /// answer.
    ///
    /// The questions about a FILE are the shared reading of them
    /// ([`posix_shell_files::file_test_answer`]) over this session's own tree, and the
    /// questions about VALUES are the same wherever the utility is performed
    /// ([`value_test_answer`]).
    pub(super) fn test_answer(&mut self, arguments: &[String]) -> Option<bool> {
        let answered = {
            let files = SessionFiles { session: self };
            posix_shell_files::file_test_answer(arguments, &files)
        };
        answered.or_else(|| value_test_answer(arguments))
    }

    /// `sh -c PROGRAM` (and `bash -c`), and `sh FILE`: the program performed in THIS
    /// session, under the same bounds and against the same tree and variables.
    ///
    /// `sh FILE` is the other way a program of an environment with storage is written — a
    /// script the commands before it left in the tree — so the text performed is read out of
    /// the SAME tree ([`Self::read_path`]) and nothing else: no host path is opened for it,
    /// and a path the tree holds no file for is reported the way a shell reports a script it
    /// cannot open, with the status it exits with.
    ///
    /// It counts against the same budget and the same DEPTH a command substitution does
    /// ([`Bounds::substitutions`], [`Bounds::substitution_depth`]): a nested shell is the
    /// other way one program can run another, so what bounds this module's own recursion has
    /// to count both. That accounting is [`Self::run_script_text`]'s, which is the ONE place a
    /// program of this session runs another — it checks the budget and the depth and CHARGES
    /// them around the run, so a program that invokes itself (a script running `sh` on its own
    /// path) ends on that bound rather than on this module's own recursion.
    ///
    /// Any other invocation — a login shell, an interactive one, an option this session has
    /// nothing to apply — needs something this session does not have, so it is a command that
    /// could not run.
    ///
    /// One invocation is not such a case: a shell invoked with NO operand at all. "If there
    /// are no operands and the -c option is not specified, the -s option shall be assumed" —
    /// the shell reads its commands from STANDARD INPUT — so the text it is given there is the
    /// program it performs: the here-document, the file an input redirection names, or what the
    /// stage before it in a pipeline wrote ([`Self::standard_input`]). A session handed none of
    /// those has an input already at end of file, so no command of it runs and the status is
    /// the one a shell that executed none exits with: "the exit status shall be that of the
    /// last command executed", or success where no command was. It is the program a minimal
    /// image whose own command is a shell declares, so a container of one ends exactly as it
    /// does on a node with no terminal attached.
    pub(super) fn run_nested_program(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let Some((first, rest)) = arguments.split_first() else {
            // The program is this shell's own standard input, which the budget and the
            // depth are charged around exactly as they are for an `sh -c` program.
            return match self.standard_input(redirections) {
                Some(program) => self.run_script_text(&program, vec![SHELL_NAME.to_string()]),
                None => self.config.statuses.success,
            };
        };
        // The POSITIONAL PARAMETERS the nested program is given, which is what the operands
        // after the program are: `sh -c PROGRAM NAME ARG…` names the program text, then the
        // NAME that program is invoked under and the arguments after it, and `sh FILE ARG…`
        // gives the script its own path as the name it was invoked under.
        let (program, nested_arguments) = if first == "-c" {
            match rest.split_first() {
                Some((program, operands)) => {
                    // The FIRST operand after the program text is the NAME the program was
                    // invoked under — `$0` — and the ones after it are its `$1`, `$2`, …; an
                    // invocation that names none leaves the shell's own name as `$0`.
                    let mut named = Vec::with_capacity(operands.len().max(1));
                    if operands.is_empty() {
                        named.push(SHELL_NAME.to_string());
                    } else {
                        named.extend(operands.iter().cloned());
                    }
                    (program.clone(), named)
                }
                None => return self.config.statuses.could_not_run,
            }
        } else if first.starts_with('-') {
            return self.config.statuses.could_not_run;
        } else {
            match self.read_path(first) {
                Some(text) => {
                    let mut named = vec![first.clone()];
                    named.extend(rest.iter().cloned());
                    (text, named)
                }
                None => {
                    let _ = self.write_stderr(
                        &format!("sh: {first}: No such file or directory\n"),
                        redirections,
                    );
                    return self.config.statuses.could_not_run;
                }
            }
        };
        // The budget and the depth are checked and CHARGED where the nested program is run
        // ([`Self::run_script_text`]), so there is no second reading of them here to fall out
        // of step with it.
        self.run_script_text(&program, nested_arguments)
    }

    /// `. FILE` (and its bash `source` spelling): the commands of a file the tree holds,
    /// performed in THIS session.
    ///
    /// The dot utility is specified to "execute commands from the file in the current
    /// environment", so the variables the file's own assignments set are the session's once
    /// it has run — which is how a program reads a file of assignments the environment
    /// published to it, a distribution's release file or a tool's profile script. The file
    /// is read out of the tree this session works over and out of nothing else: there is no
    /// search path here, and no host path, so a path the tree holds no file for is one this
    /// utility could not read — reported on standard error, with the status the utility
    /// answers for a file it could not read rather than with the file's own.
    ///
    /// It runs another program in this session, so it spends the same budget and counts
    /// against the same DEPTH an `sh -c` program does ([`Self::run_nested_program`]): a file
    /// that sources itself is bounded by them.
    pub(super) fn run_dot(&mut self, arguments: &[String], redirections: &Redirections) -> i32 {
        let Some(path) = arguments.first() else {
            let _ = self.write_stderr(".: filename argument required\n", redirections);
            return self.config.statuses.failure;
        };
        let Some(contents) = self.read_path(path) else {
            let _ = self.write_stderr(
                &format!(".: {path}: No such file or directory\n"),
                redirections,
            );
            return self.config.statuses.failure;
        };
        if self.substitutions_left == 0
            || self.nesting_depth() >= self.config.bounds.substitution_depth
        {
            return self.config.statuses.could_not_run;
        }
        self.substitutions_left = self.substitutions_left.saturating_sub(1);
        self.nested_programs = self.nested_programs.saturating_add(1);
        let status = self.run_program(&contents);
        self.nested_programs = self.nested_programs.saturating_sub(1);
        status
    }
}
