// SPDX-License-Identifier: CC0-1.0

//! WHERE one command's three standard streams go, as the session performing it writes them:
//! the file a redirection named, the command substitution being captured, the duplication of
//! one standard stream onto the other, and — with none of those — what the session keeps for
//! its caller.
//!
//! One place, so every command of a session writes its output and its diagnostics the same
//! way, and so the ORDER a command's redirections were written in is read in exactly one spot
//! ([`Redirections::error_to_out_file`]).

use super::*;

impl ShellSession {
    /// Write `text` to the program's standard OUTPUT, as one write of a command: to the
    /// path a redirection names, to the command substitution being captured, or — when
    /// neither — to what the session keeps for its caller.
    ///
    /// `false` is a write that did not happen, which is the failure the command performing
    /// it reports: a redirection the tree refused, or a capture past
    /// [`Bounds::substitution_bytes`].
    pub(super) fn write_stdout(&mut self, text: &str, redirections: &Redirections) -> bool {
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
    pub(super) fn write_stderr(&mut self, text: &str, redirections: &Redirections) -> bool {
        // Something was said about the command being performed, so the shell does not have to
        // say anything for it itself ([`Self::said_why`]).
        self.said_why = true;
        if redirections.error_to_out {
            // `2>&1`: this command's diagnostics go where its output goes, so they are what
            // a redirection takes, what a substitution captures and what the caller reads as
            // standard output. A duplication written before this command's own redirection of
            // standard output points at the stream BELOW the capture that redirection opened
            // ([`Self::diagnostics_below_capture`]).
            if self.diagnostics_below_capture == Some(self.captures.len()) {
                return match self.captures.len().checked_sub(2) {
                    Some(below) => self.write_capture(below, text),
                    None => {
                        self.keep_output(text);
                        true
                    }
                };
            }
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
    pub(super) fn write_error_stream(&mut self, text: &str, redirections: &Redirections) -> bool {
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
    pub(super) fn write_stream(&mut self, target: Option<(String, bool)>, text: &str) -> bool {
        if let Some((path, append)) = target {
            if !self.write_path(&path, text, append) {
                self.redirect_failed = true;
                return false;
            }
            return true;
        }
        match self.captures.len().checked_sub(1) {
            Some(innermost) => self.write_capture(innermost, text),
            None => {
                self.keep_output(text);
                true
            }
        }
    }

    /// [`Self::write_stream`]'s write into the capture `index` names, which is a write past
    /// that capture's bound when it does not fit in it.
    pub(super) fn write_capture(&mut self, index: usize, text: &str) -> bool {
        let Some(capture) = self.captures.get_mut(index) else {
            self.keep_output(text);
            return true;
        };
        if capture.text.len().saturating_add(text.len()) > capture.limit {
            capture.overflowed = true;
            return false;
        }
        capture.text.push_str(text);
        true
    }

    /// Keep `text` for the caller, one entry per LINE of it: a console and a log are read
    /// by the line, so a command that wrote several lines is kept as several.
    ///
    /// Nothing is kept for a session whose configuration asks for no output. A line past
    /// [`OutputLimits::line_bytes`] is truncated on a character boundary, and a line past
    /// [`OutputLimits::lines`] is not kept at all.
    pub(super) fn keep_output(&mut self, text: &str) {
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
    pub(super) fn keep_error(&mut self, text: &str) {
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
}
