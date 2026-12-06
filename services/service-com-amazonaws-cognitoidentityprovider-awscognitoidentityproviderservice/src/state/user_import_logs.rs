// SPDX-License-Identifier: CC0-1.0

//! What a user import job REPORTS about each line of the file it read, and where those
//! reports go: the CloudWatch Logs group the pool's import results are vended under.
//!
//! `CloudWatchLogsRoleArn` is "the role ARN for the Amazon CloudWatch Logging role for the
//! user import job" (`UserImportJobType.CloudWatchLogsRoleArn` in this service's model), and
//! what the job logs through that role is the RESULT OF EACH LINE of the uploaded file: the
//! job's own counters say how many users were imported, skipped and failed
//! (`UserImportJobType.ImportedUsers`, `SkippedUsers`, `FailedUsers`), and its
//! `CompletionMessage` is one word of `^[\w]+$`, so the only place a client can learn WHICH
//! row earned which outcome, and why, is that log. A run that leaves the group empty
//! therefore reports a row-level outcome nowhere at all.
//!
//! The rule, which holds for every job of every pool rather than for one file:
//!
//! * the group is the one Amazon Cognito vends a pool's user-import results under, named for
//!   the pool whose users the job imports ([`user_import_log_group`]), so every job of one
//!   pool reports into one group a client reads the pool's import history from;
//! * the stream is the JOB's own, named for the job itself ([`user_import_log_stream`]), so
//!   one job's lines are read together and two jobs of a pool never interleave;
//! * one log event per DATA LINE of the file, in the order the file carries them, each
//!   naming the line it reports on ([`user_import_log_record`]) — the header row is line 1
//!   ([`FIRST_IMPORT_DATA_LINE`]), as a reader of the file counts lines, so the numbers in
//!   the log address rows of the client's own file;
//! * nothing else is written. A start the preconditions refuse never runs, so it reports no
//!   line — which is what makes a second start of a finished job leave the log exactly as the
//!   first run left it.
//!
//! The write is the one vended-logs write this workspace makes
//! ([`::service_common::cloudwatch_logs::delivered`]): the group and the stream are created
//! and the events go in over CloudWatch Logs' OWN ingest path, through the in-process hop
//! into this emulator's CloudWatch Logs, so a delivered line and `FilterLogEvents`,
//! `DescribeLogStreams` and `GetLogEvents` cannot disagree about it. It is BEST EFFORT, as
//! every vended-logs delivery is: the import has already placed the file's rows, so a
//! CloudWatch Logs that cannot take the events is traced rather than failing a start whose
//! users are already in the pool.

/// The root of the log group Amazon Cognito vends a user pool's import results under.
///
/// A vended group of this service is named for the resource whose records it holds, which
/// for a user import job is the POOL the job imports into: every job of one pool reports
/// into one group, and the job itself is told apart by its own stream
/// ([`user_import_log_stream`]).
const IMPORT_LOG_GROUP_ROOT: &str = "/aws/cognito/userpools";

/// The log group the import results of the pool `user_pool_id`, named `user_pool_name`, are
/// delivered into.
///
/// Every character of it is one CloudWatch Logs holds a log group name of
/// ([`::service_common::cloudwatch_logs::is_log_group_name`]) for a pool named in the
/// character set a group name is read in: a pool id is word characters and one separator,
/// and the root above carries only letters and separators.
#[must_use]
pub fn user_import_log_group(user_pool_id: &str, user_pool_name: &str) -> String {
    format!("{IMPORT_LOG_GROUP_ROOT}/{user_pool_id}/{user_pool_name}")
}

/// The stream of the pool's import group that one job's lines are delivered into: the JOB,
/// named by the id it is addressed by and the name it was created under, which is what tells
/// one import's results from another's in a group every job of the pool reports into.
///
/// Every character of it is one CloudWatch Logs holds a stream name of (`LogStreamName` is
/// `@length(1..512)` with the pattern `^[^:*]*$`): a `UserImportJobIdType` is 1..55 of
/// `^import-[0-9a-zA-Z-]+$` and a `UserImportJobNameType` is 1..128 of `^[\w\s+=,.@-]+$`,
/// neither of which carries either excluded character.
#[must_use]
pub fn user_import_log_stream(job_id: &str, job_name: &str) -> String {
    format!("{job_id}/{job_name}")
}

/// The line number the first DATA record of an import file occupies.
///
/// "This list is the header for the CSV file that determines the users in a user import job"
/// (`GetCSVHeader`): the header is the file's first line, so the first user is on line 2 —
/// the number a client reading its own file sees, which is what makes a reported line number
/// usable at all.
pub const FIRST_IMPORT_DATA_LINE: usize = 2;

/// What one data line of an import file earned, which is both what the job COUNTS it as
/// ([`super::ImportOutcome`]) and what it REPORTS about it ([`user_import_log_record`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowOutcome {
    /// The row became a user of the pool.
    Imported,
    /// The pool already holds the user the row names, so the import created none: an import
    /// creates users, it does not overwrite them.
    Skipped,
    /// The row is not one this pool can place, for this reason.
    Failed(RowFailure),
}

/// WHY a data line of an import file could not be placed, which is what its log line states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowFailure {
    /// The row carries no value for a column the import requires, which the name states.
    MissingRequiredAttribute(String),
    /// The row carries a value the named attribute of this pool cannot hold.
    InvalidAttributeValue(String),
    /// The pool already holds every user it can, so there is nowhere to place the row.
    PoolFull,
    /// The file's header row is not a header of this pool's own import template, so no row
    /// behind it could be read at all.
    UnreadableHeader,
}

/// The marker a reported line opens with, naming the outcome it reports: an import that
/// placed the row, one the pool already held, and one that could not be placed.
const IMPORTED_MARKER: &str = "SUCCEEDED";
const SKIPPED_MARKER: &str = "SKIPPED";
const FAILED_MARKER: &str = "FAILED";

/// The line a job logs about the data line `line` of its file, which earned `outcome`.
///
/// The form is the one an import result is reported in — the outcome in brackets, the line
/// of the file it reports on, and the sentence stating what happened to it — so a client
/// reading the group finds the row it is looking for by its own file's line number and
/// learns why that row did not become a user.
#[must_use]
pub fn user_import_log_record(line: usize, outcome: &RowOutcome) -> String {
    let (marker, detail) = match outcome {
        RowOutcome::Imported => (IMPORTED_MARKER, "The import succeeded.".to_string()),
        RowOutcome::Skipped => (SKIPPED_MARKER, "The user already exists.".to_string()),
        RowOutcome::Failed(failure) => (FAILED_MARKER, failure_detail(failure)),
    };
    format!("[{marker}] Line Number {line} - {detail}")
}

/// The sentence a failed line's report states, one per reason a row cannot be placed.
fn failure_detail(failure: &RowFailure) -> String {
    match failure {
        RowFailure::MissingRequiredAttribute(column) => format!(
            "The user record does not have a value for the required attribute '{column}'."
        ),
        RowFailure::InvalidAttributeValue(column) => {
            format!("The user record has an invalid value for the attribute '{column}'.")
        }
        RowFailure::PoolFull => {
            "The user pool already holds the maximum number of users.".to_string()
        }
        RowFailure::UnreadableHeader => {
            "The file's header row is not a header of this user pool's import template."
                .to_string()
        }
    }
}

/// Put the per-line reports `records` of one job into the pool's import log group
/// `log_group`, in that job's own stream `log_stream`.
///
/// Best effort; see this module's header. A run that reported no line writes nothing, so a
/// group never carries a stream for an import that had nothing to report. Call it with NO
/// state guard held — it awaits.
pub async fn deliver_user_import_log(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group: &str,
    log_stream: &str,
    records: &[String],
) {
    if records.is_empty() {
        return;
    }
    if !::service_common::cloudwatch_logs::delivered(ctx, region, log_group, log_stream, records)
        .await
    {
        ::tracing::warn!(
            %log_group,
            %log_stream,
            lines = records.len(),
            "the per-line results of this user import job could not be delivered to the pool's \
             import log group, so a client reading that group will not see what each row of the \
             file earned",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::CSV_USERNAME_COLUMN;

    /// RULE: a pool's import results are vended under a group named for the pool, and one
    /// job's lines go into a stream named for that job, whatever the pool and the job are
    /// called.
    #[test]
    fn the_group_names_the_pool_and_the_stream_names_the_job() {
        // (case, pool id, pool name, job id, job name)
        let rows: &[(&str, &str, &str, &str, &str)] = &[
            (
                "a pool of the commercial Region form",
                "us-east-1_aBcDeF123",
                "import-pool",
                "import-9f0c1d2e3f",
                "nightly-import",
            ),
            (
                "a pool name carrying the separators a log group name holds",
                "eu-west-2_Zz0011AA",
                "my.pool-name_one",
                "import-0000000001",
                "job name with spaces",
            ),
            (
                "a pool name of a single character",
                "ap-south-1_q",
                "p",
                "import-a",
                "j",
            ),
        ];
        for (case, pool_id, pool_name, job_id, job_name) in rows {
            let group = user_import_log_group(pool_id, pool_name);
            assert_eq!(
                group,
                format!("/aws/cognito/userpools/{pool_id}/{pool_name}"),
                "case {case:?}: the group names the pool, got {group:?}"
            );
            assert!(
                ::service_common::cloudwatch_logs::is_log_group_name(&group),
                "case {case:?}: expected a name CloudWatch Logs holds, got {group:?}"
            );
            let stream = user_import_log_stream(job_id, job_name);
            assert_eq!(
                stream,
                format!("{job_id}/{job_name}"),
                "case {case:?}: the stream names the job, got {stream:?}"
            );
            // Every character of it is one CloudWatch Logs holds a stream name of.
            assert!(
                !stream.is_empty()
                    && stream.len() <= 512
                    && !stream.contains(':')
                    && !stream.contains('*'),
                "case {case:?}: expected a name CloudWatch Logs admits, got {stream:?}"
            );
        }
    }

    /// RULE: every reported line names the line of the file it reports on and the outcome
    /// that line earned, and a failure states the reason the row could not be placed.
    #[test]
    fn a_reported_line_names_its_line_and_its_outcome() {
        // (case, the line of the file, the outcome it earned, the marker the report opens
        // with, the text the report has to carry)
        let rows: &[(&str, usize, RowOutcome, &str, &str)] = &[
            (
                "the first data line, imported",
                FIRST_IMPORT_DATA_LINE,
                RowOutcome::Imported,
                IMPORTED_MARKER,
                "The import succeeded.",
            ),
            (
                "a later line naming a user the pool holds",
                7,
                RowOutcome::Skipped,
                SKIPPED_MARKER,
                "The user already exists.",
            ),
            (
                "a line with no username",
                3,
                RowOutcome::Failed(RowFailure::MissingRequiredAttribute(
                    CSV_USERNAME_COLUMN.to_string(),
                )),
                FAILED_MARKER,
                "required attribute 'cognito:username'",
            ),
            (
                "a line whose attribute value the pool cannot hold",
                4,
                RowOutcome::Failed(RowFailure::InvalidAttributeValue("email".to_string())),
                FAILED_MARKER,
                "invalid value for the attribute 'email'",
            ),
            (
                "a line arriving once the pool is full",
                1_001,
                RowOutcome::Failed(RowFailure::PoolFull),
                FAILED_MARKER,
                "maximum number of users",
            ),
            (
                "every line of a file whose header the pool cannot read",
                2,
                RowOutcome::Failed(RowFailure::UnreadableHeader),
                FAILED_MARKER,
                "import template",
            ),
        ];
        for (case, line, outcome, marker, carried) in rows {
            let record = user_import_log_record(*line, outcome);
            assert!(
                record.starts_with(&format!("[{marker}] Line Number {line} - ")),
                "case {case:?}: expected a report of line {line} marked {marker}, got {record:?}"
            );
            assert!(
                record.contains(carried),
                "case {case:?}: expected the report to state {carried:?}, got {record:?}"
            );
        }
    }
}
