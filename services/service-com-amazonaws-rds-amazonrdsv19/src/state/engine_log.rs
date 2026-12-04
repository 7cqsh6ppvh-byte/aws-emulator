// SPDX-License-Identifier: CC0-1.0

//! The DB instance log files `DescribeDBLogFiles` lists and `DownloadDBLogFilePortion`
//! serves.
//!
//! What a file holds is what was written to it: the lifecycle lines THIS SERVICE keeps for a
//! DB instance — one per event it actually performed on that instance (the create it
//! accepted, each status the clock then made due) — and the lines the instance's own ENGINE
//! wrote while serving sessions on its endpoint, each rendered the way that engine writes one
//! ([`super::data_plane::log_export`]). That is real, stored state — a line appears only
//! because the service or the engine did the thing it records — and it is what the two log
//! operations report: the file's size is the size of those lines, and its last-written time is
//! the instant of the last one.
//!
//! An instance has the log files its engine's own RDS log configuration writes, which is a
//! set per engine family ([`published_log_files`]): the engine's log ([`log_file_name`]), the
//! generation RDS is currently writing where that engine's log ROTATES into one, and the
//! generations it retains; the MySQL family also has the GENERAL QUERY LOG, a file of its own
//! that carries the statements the server ran while `general_log` was on
//! ([`MYSQL_GENERAL_LOG_FILE`]). A file nothing has written to is not one the instance has.
//!
//! Each log lives ON the DB instance record, so it is removed with the instance and is
//! bounded by [`MAX_LOG_ENTRIES`] lines of at most [`MAX_LOG_LINE_LEN`] characters each.

/// How many lines one instance's log keeps. A DB instance's lifecycle produces a line per
/// accepted change, and a caller can drive those without limit, so the log is a ring: past
/// this many lines the oldest goes, exactly as a real engine log rotates.
pub const MAX_LOG_ENTRIES: usize = 64;

/// The longest log line this service writes. Every line is built from a status or an
/// identifier this service already bounds, so this is a backstop rather than a filter.
pub const MAX_LOG_LINE_LEN: usize = 256;

/// The file the MySQL family's GENERAL QUERY LOG is written to, as Amazon RDS names it in
/// `DescribeDBLogFiles`.
///
/// Source: the per-engine log files Amazon RDS publishes in "Monitoring Amazon RDS log
/// files" — the MySQL general query log is `general/mysql-general.log`, beside the
/// `error/mysql-error.log` of the same engine ([`log_file_name`]). A separate file because
/// that is what it is on the server: the statements the engine ran are not entries of its
/// error log.
pub const MYSQL_GENERAL_LOG_FILE: &str = "general/mysql-general.log";

/// One line of a DB instance's log: when this service recorded it, and the line itself.
#[derive(Debug, Clone)]
pub struct LogEntry {
    /// When the event this line records happened.
    pub at: ::aws_smithy_types::DateTime,
    /// The line as a client downloading the file reads it.
    pub line: String,
}

/// A DB instance's log: the lines this service and its engine have recorded for it, oldest
/// first.
#[derive(Debug, Clone, Default)]
pub struct InstanceLog {
    /// The lines, oldest first, at most [`MAX_LOG_ENTRIES`] of them.
    pub entries: Vec<LogEntry>,
}

impl InstanceLog {
    /// Record one line of this SERVICE's own: the instant it happened, then what happened,
    /// which is how a line of a lifecycle event reads.
    pub fn record(&mut self, text: impl Into<String>) {
        let at = super::now_as_wire_timestamp();
        let instant = at
            .fmt(::aws_smithy_types::date_time::Format::DateTime)
            .unwrap_or_else(|_| at.as_secs_f64().to_string());
        let text: String = text.into();
        self.push(at, format!("{instant} {text}"));
    }

    /// Record one line the ENGINE wrote, which already carries the prefix that engine writes
    /// in front of a line (its instant, the session it was written for, the severity) — so
    /// the file holds the line as the engine wrote it rather than one this service re-stamped
    /// ([`super::data_plane::log_export::rendered`]).
    pub fn record_engine_line(&mut self, line: impl Into<String>) {
        self.push(super::now_as_wire_timestamp(), line.into());
    }

    /// Append one line, dropping the oldest when the log is full.
    fn push(&mut self, at: ::aws_smithy_types::DateTime, line: String) {
        let mut line = line;
        line.truncate(
            line.char_indices()
                .nth(MAX_LOG_LINE_LEN)
                .map_or(line.len(), |(offset, _)| offset),
        );
        self.entries.push(LogEntry { at, line });
        if self.entries.len() > MAX_LOG_ENTRIES {
            self.entries.remove(0);
        }
    }

    /// The file's lines as a client downloading it reads them.
    pub fn lines(&self) -> Vec<String> {
        self.whole().lines()
    }

    /// `DescribeDBLogFilesDetails$Size`: "The size, in bytes, of the log file" — the size
    /// of the lines above, each with its newline, so it cannot disagree with what a
    /// download returns.
    pub fn size(&self) -> i64 {
        self.whole().size()
    }

    /// `DescribeDBLogFilesDetails$LastWritten`: "A POSIX timestamp when the last log entry
    /// was written", which Amazon RDS reports in MILLISECONDS, or `None` for a log with no
    /// lines yet.
    pub fn last_written(&self) -> Option<i64> {
        self.whole().last_written()
    }

    /// Every line of this log as ONE file: what a log whose engine writes a single file
    /// holds, and what the engine's own log file holds where that log also rotates
    /// ([`published_log_files`]).
    pub fn whole(&self) -> LogFileView<'_> {
        LogFileView {
            entries: &self.entries,
        }
    }

    /// The lines of this log that fall in the hour `hour` BEGAN, where `hour` is an instant
    /// inside it, as one rotated generation of the file.
    ///
    /// The entries are kept oldest first, so one hour's lines are a contiguous run of them:
    /// the generation is a window over the stored log rather than a copy of it, which is what
    /// keeps a rotated file's size and last-written time those of the lines it really holds.
    fn hour(&self, hour: i64) -> LogFileView<'_> {
        let first = self
            .entries
            .iter()
            .position(|entry| entry_hour(entry) == hour);
        let Some(first) = first else {
            return LogFileView { entries: &[] };
        };
        let past = self.entries[first..]
            .iter()
            .position(|entry| entry_hour(entry) != hour)
            .map_or(self.entries.len(), |offset| first + offset);
        LogFileView {
            entries: &self.entries[first..past],
        }
    }

    /// The hours this log holds lines in, oldest first: one rotated generation each.
    fn hours(&self) -> Vec<i64> {
        let mut hours: Vec<i64> = Vec::new();
        for entry in &self.entries {
            let hour = entry_hour(entry);
            if hours.last() != Some(&hour) {
                hours.push(hour);
            }
        }
        hours
    }
}

/// ONE log FILE of a DB instance: the lines of the instance's stored log that this file holds
/// — every one of them for the engine's own log, and one hour's run for a rotated generation
/// ([`published_log_files`]).
///
/// A window over the stored lines, never a copy, so what `DescribeDBLogFiles` reports about a
/// file and what `DownloadDBLogFilePortion` serves from it are the same lines.
#[derive(Debug, Clone, Copy)]
pub struct LogFileView<'a> {
    /// The entries this file holds, oldest first.
    entries: &'a [LogEntry],
}

impl LogFileView<'_> {
    /// The file's lines as a client downloading it reads them.
    pub fn lines(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.line.clone())
            .collect()
    }

    /// `DescribeDBLogFilesDetails$Size`: "The size, in bytes, of the log file" — the size of
    /// the lines above, each with its newline, so it cannot disagree with what a download
    /// returns.
    pub fn size(&self) -> i64 {
        let bytes: usize = self
            .entries
            .iter()
            .map(|entry| entry.line.len() + "\n".len())
            .sum();
        i64::try_from(bytes).unwrap_or(i64::MAX)
    }

    /// `DescribeDBLogFilesDetails$LastWritten`: "A POSIX timestamp when the last log entry
    /// was written", which Amazon RDS reports in MILLISECONDS, or `None` for a file with no
    /// lines yet.
    pub fn last_written(&self) -> Option<i64> {
        self.entries
            .last()
            .map(|entry| (entry.at.as_secs_f64() * 1_000.0) as i64)
    }

    /// Whether anything has been written to this file at all. A file nothing has written to
    /// is not one the instance HAS, so it is not reported or served.
    pub fn is_written(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Where line `line_index` of this file STARTS, as a byte offset from its beginning, or
    /// `None` when the file has no such line boundary (a `line_index` past its last line).
    ///
    /// `line_index` equal to the number of lines is the boundary at the END of the file,
    /// which is a position of it: it is where the next line will be written. The offset
    /// counts each line with its newline, the way a download serves them, so it is an offset
    /// into the bytes a caller reads rather than into some other rendering
    /// ([`LogFileView::size`]).
    pub fn byte_offset_of(&self, line_index: usize) -> Option<u64> {
        let bytes: usize = self
            .entries
            .get(..line_index)?
            .iter()
            .map(|entry| entry.line.len() + "\n".len())
            .sum();
        u64::try_from(bytes).ok()
    }
}

/// The `Marker` that names the BEGINNING of a log file:
/// `DownloadDBLogFilePortionMessage$Marker` is "the pagination token provided in the previous
/// request or \"0\"", and "if Marker is specified as \"0\", then the specified number of lines
/// from the beginning of the log file are returned".
pub const LOG_PORTION_START_MARKER: &str = "0";

/// The `Marker` a `DownloadDBLogFilePortion` hands back for the position it stopped at: the
/// POSITION in the file written as two decimal integers joined by a colon — the number of
/// lines of the file already served, and the byte offset those lines end at.
///
/// Amazon RDS issues this token as a position inside the log file in that `<digits>:<digits>`
/// form rather than as an ordinal of the pages a caller happened to ask for, which is what
/// lets a client store it between runs and resume a tail from exactly where it stopped. Both
/// halves are of the one position, so a token can be CHECKED against the file it names a
/// position in ([`parse_log_portion_marker`]) instead of being trusted.
#[must_use]
pub fn log_portion_marker(line_index: usize, byte_offset: u64) -> String {
    format!("{line_index}:{byte_offset}")
}

/// The position a `Marker` names — its line index and its byte offset — or `None` for a value
/// that is no position at all.
///
/// A value is of the form when it is two non-empty runs of decimal digits joined by a single
/// colon; one whose digits name a number larger than any file position is read as the largest
/// one, so it stays a well-formed position (a file simply does not hold it) rather than
/// becoming unreadable. Whether the position is one of a GIVEN file is a separate question,
/// answered by [`LogFileView::byte_offset_of`].
#[must_use]
pub fn parse_log_portion_marker(value: &str) -> Option<(u64, u64)> {
    /// One half of the token: a non-empty run of decimal digits, saturated at the largest
    /// position rather than rejected when it names a bigger number than that.
    fn position(digits: &str) -> Option<u64> {
        let decimal = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        decimal.then(|| digits.parse::<u64>().unwrap_or(u64::MAX))
    }
    let (line_index, byte_offset) = value.split_once(':')?;
    Some((position(line_index)?, position(byte_offset)?))
}

/// How Amazon RDS words `DBLogFileNotFoundFault`: the fixed sentence "DBLog File: `<name>` is
/// not found on the DB instance", whose one variable part is the log file name the request
/// asked for.
///
/// The sentence names the FILE and not the instance: the fault is reached only once the
/// instance itself has resolved, so what the caller has to act on is the name of the file the
/// instance does not have — a log file that has rotated away reads the same way as one that
/// was never written.
#[must_use]
pub fn db_log_file_not_found_message(log_file_name: &str) -> String {
    format!("DBLog File: {log_file_name} is not found on the DB instance")
}

/// The hour of the wall clock a log entry was written in, counted from the epoch: the
/// generation an hourly rotation puts that line in.
fn entry_hour(entry: &LogEntry) -> i64 {
    (entry.at.as_secs_f64() / SECONDS_PER_HOUR as f64).floor() as i64
}

/// How many seconds one hourly generation covers.
const SECONDS_PER_HOUR: i64 = 60 * 60;

/// How many hours of the clock a day has, which an hourly generation's own suffix counts
/// within: the MySQL family's retained generations are suffixed with the HOUR OF DAY they
/// hold (`error/mysql-error-running.log.0` through `.23`), not with a running count.
const HOURS_PER_DAY: i64 = 24;

/// The log FILES a DB instance running `engine` has, given the engine's own log and the
/// general query log it may also have written.
///
/// One set per engine family, as Amazon RDS publishes it in "Monitoring Amazon RDS log files"
/// (Amazon RDS User Guide) and lists it through `DescribeDBLogFiles`:
///
/// * the MySQL family (MySQL, MariaDB and Aurora MySQL) has the ERROR LOG
///   `error/mysql-error.log` and, beside it, the file the server is currently writing,
///   `error/mysql-error-running.log`, which "is flushed every 5 minutes" and is "rotated
///   every hour", the rotated generations being retained for 24 hours under the hour of day
///   they hold (`error/mysql-error-running.log.0` through `.23`). So such an instance has more
///   than one describable log file from the moment its engine has logged a line. The error log
///   and the running file hold the SAME lines while those lines are within the current
///   generation, because the error log is what the running file is flushed into — which is why
///   each file's size and last-written time are those of the lines IT holds rather than a
///   partition of the log, exactly as the two files report on Amazon RDS.
/// * every other engine family has the ONE log file its own page names
///   ([`log_file_name`]): this service publishes one name for it, so one file is what the
///   instance has.
///
/// The MySQL family's general query log is a file of its own either way
/// ([`MYSQL_GENERAL_LOG_FILE`]).
///
/// Each entry is a window over the lines the instance really logged, and a file nothing has
/// written to is left out — "a DB log file for the DB instance" is a file that exists.
pub fn published_log_files<'a>(
    engine: &str,
    log: &'a InstanceLog,
    general_query_log: &'a InstanceLog,
) -> Vec<(String, LogFileView<'a>)> {
    let mut files: Vec<(String, LogFileView<'a>)> =
        vec![(log_file_name(engine).to_string(), log.whole())];
    if rotates_hourly(engine) {
        let hours = log.hours();
        for (index, hour) in hours.iter().enumerate() {
            // The generation the server is writing NOW is the file without a suffix; the ones
            // behind it are the retained generations, each named for the hour of day it holds.
            let name = match index + 1 == hours.len() {
                true => MYSQL_RUNNING_LOG_FILE.to_string(),
                false => format!(
                    "{MYSQL_RUNNING_LOG_FILE}.{}",
                    hour.rem_euclid(HOURS_PER_DAY)
                ),
            };
            files.push((name, log.hour(*hour)));
        }
    }
    if general_query_log.whole().is_written() {
        files.push((
            MYSQL_GENERAL_LOG_FILE.to_string(),
            general_query_log.whole(),
        ));
    }
    files.retain(|(_, file)| file.is_written());
    files.sort_by(|(left, _), (right, _)| left.cmp(right));
    files
}

/// Whether the log of an instance running `engine` is one Amazon RDS ROTATES into a
/// generation file of its own, so the instance has those generations beside the engine's log.
///
/// Source: the MySQL family's own page (see [`published_log_files`]), which is where the
/// generation file this service publishes a name for is documented
/// ([`MYSQL_RUNNING_LOG_FILE`]).
fn rotates_hourly(engine: &str) -> bool {
    log_file_name(engine) == MYSQL_ERROR_LOG_FILE
}

/// The file the MySQL family's server is CURRENTLY writing its error log into, as Amazon RDS
/// names it in `DescribeDBLogFiles`; see [`published_log_files`] for the rotation it names.
pub const MYSQL_RUNNING_LOG_FILE: &str = "error/mysql-error-running.log";

/// The MySQL family's ERROR LOG, the name [`log_file_name`] gives that family.
const MYSQL_ERROR_LOG_FILE: &str = "error/mysql-error.log";

/// The name of the log file a DB instance running `engine` writes.
///
/// Source: the per-engine log files Amazon RDS publishes in "Monitoring Amazon RDS log
/// files" (Amazon RDS User Guide) and lists through `DescribeDBLogFiles` — the MySQL and
/// MariaDB error log `error/mysql-error.log`, the PostgreSQL one under `error/`, the SQL
/// Server `log/ERRORLOG`, the Oracle alert log under `trace/` and the Db2 `db2diag.log`.
/// An engine this table does not carry gets the neutral name below rather than another
/// engine's: the file is this service's own log either way (see the module docs).
pub fn log_file_name(engine: &str) -> &'static str {
    /// The published names, matched on the prefix of the `Engine` value, longest-matching
    /// family first.
    const PUBLISHED: &[(&str, &str)] = &[
        ("aurora-mysql", "error/mysql-error.log"),
        ("aurora-postgresql", "error/postgresql.log"),
        ("mariadb", "error/mysql-error.log"),
        ("mysql", "error/mysql-error.log"),
        ("postgres", "error/postgresql.log"),
        ("custom-sqlserver", "log/ERRORLOG"),
        ("sqlserver", "log/ERRORLOG"),
        ("custom-oracle", "trace/alert.log"),
        ("oracle", "trace/alert.log"),
        ("db2", "db2diag.log"),
    ];

    PUBLISHED
        .iter()
        .find(|(family, _)| engine.starts_with(family))
        .map_or("error/engine.log", |(_, name)| *name)
}
