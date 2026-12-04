// SPDX-License-Identifier: CC0-1.0

//! The STATEMENT RECORD one submission keeps: everything the Data API reports
//! about a submitted statement, and the reads and transitions of that record.
//!
//! Moved out of [`super`] whole, so the store's own module holds the stores and
//! this one holds the record each statement of them is.

use super::*;

/// One submitted SQL statement, and everything the Data API reports about it.
///
/// A batch submission is held as one statement too, with one of these per
/// statement it submitted in [`Statement::sub_statements`]: a batch's statement
/// is a statement in its own right — it has its own text, status, outcome and
/// `Id` (`<batch id>:<n>`) and is read back through the same operations — so it
/// is the same type rather than a parallel one.
#[derive(Debug)]
pub struct Statement {
    /// The `Id` minted at submit, a UUID as the `UUID` shape's pattern requires;
    /// for one statement of a batch, that batch's `Id` with the `:<n>` suffix
    /// the same pattern allows.
    pub id: String,
    /// `RedshiftQueryUuid`: the query the cluster ran. A batch is not itself a
    /// query — its statements are, and each one carries its own — so a batch has
    /// none.
    pub query_uuid: Option<String>,
    /// Monotonic submission sequence number. `ListStatements` orders by it and
    /// its pagination cursor names it, so a page boundary survives later
    /// submissions.
    pub seq: u64,
    /// The SQL text as submitted, reported as `QueryString`. Empty for a batch,
    /// whose statements each carry their own text.
    pub(super) sql: String,
    /// The caller's `StatementName`, if any.
    pub statement_name: Option<String>,
    /// The database the statement ran against.
    pub database: Option<String>,
    /// The `DbUser` the caller authenticated as, when using temporary credentials.
    pub db_user: Option<String>,
    /// The `SecretArn` the caller authenticated with, when using Secrets Manager.
    pub secret_arn: Option<String>,
    /// The cluster or workgroup the statement ran against.
    pub target: ConnectionTarget,
    /// Whether this is a batch submission (`IsBatchStatement`), whose statements
    /// are [`Statement::sub_statements`].
    pub is_batch: bool,
    /// How this submission's statements were committed (`ExecutionMode`).
    pub(super) execution_mode: ExecutionMode,
    /// The statements of a batch, in submission order. Empty for a single
    /// statement.
    pub sub_statements: Vec<Statement>,
    /// The status as of the last read.
    pub status: StatementStatus,
    /// The status this statement's execution reported, once it has reported.
    pub(super) terminal_status: StatementStatus,
    /// When that reported transition fell due on the monotonic clock: the
    /// instant the execution finished. `None` while the execution is still
    /// queued or running, which is what SUBMITTED means.
    pub(super) due_at: Option<Instant>,
    /// The wall-clock instant of that transition, reported as `UpdatedAt`.
    pub(super) completed_at: SystemTime,
    /// Abandons this submission's execution at the engine's next progress
    /// callback, so `CancelStatement` stops work that is really running. Dropped
    /// once the execution has reported.
    pub(super) interrupt: Option<Interrupt>,
    /// The engine's own error text, once the statement has FAILED.
    pub(super) error: Option<String>,
    /// `CreatedAt`.
    pub created_at: SystemTime,
    /// `UpdatedAt`.
    pub updated_at: SystemTime,
    /// Measured execution time in nanoseconds, reported as `Duration`.
    pub(super) duration_nanos: i64,
    /// `RedshiftPid`: the connection's backend process id.
    pub redshift_pid: i64,
    /// `RedshiftQueryId`: the identifier the WAREHOUSE generated for the query
    /// this statement ran as, once its execution has reported one. Read through
    /// [`Statement::warehouse_query_id`], which also answers for a query that is
    /// still running, and reported to a caller through
    /// [`Statement::redshift_query_id`].
    pub(super) redshift_query_id: i64,
    /// Whether the statement produced a result set.
    pub(super) has_result_set: bool,
    /// `ResultRows`: rows returned, or rows affected for a DML statement.
    pub(super) result_rows: i64,
    /// `ResultSize`: the size in bytes of the result the statement returned
    /// ([`result_size`]), which is 0 for a statement that returned none.
    pub(super) result_size: i64,
    /// Whether the caller asked for an EventBridge event.
    pub with_event: bool,
    /// The Region the submission was signed for: where the statement ran, and
    /// the Region an event about it is published in.
    pub region: String,
    /// The IAM principal that submitted the statement
    /// ([`statement_events::submitting_principal`]).
    pub principal: String,
    /// The ARN of the warehouse the statement ran on, when this service could
    /// name it: a provisioned cluster's documented ARN, or the ARN the
    /// serverless control plane minted for a workgroup.
    pub resource_arn: Option<String>,
    /// `ResultFormat` as the request SPELLED it: one of the modelled tokens,
    /// defaulted to JSON as the model documents. Read through
    /// [`Statement::reported_result_format`], which is the spelling the API
    /// reports it in.
    pub(super) result_format: String,
    /// The `Parameters` the statement was submitted with.
    pub parameters: Vec<SqlParameter>,
    /// The session the statement ran in, when the caller used one.
    pub session_id: Option<String>,
    /// The `ClientToken` this statement was submitted with, so the idempotency
    /// map can be pruned together with the statement it points at.
    pub(super) client_token: Option<String>,
    /// The rows the statement produced, if any.
    pub(super) result: Option<ResultSet>,
    /// What holding that result costs this process, in bytes: what
    /// [`MAX_RETAINED_RESULT_BYTES`] bounds across the retained history.
    pub(super) retained_bytes: usize,
}

impl Statement {
    /// Materialise the transition this statement's execution reported, if `now`
    /// has reached the instant it finished. Idempotent, and a no-op for a
    /// statement that is already terminal or whose execution has not reported:
    /// a read calls this so that an outcome the engine has produced is reported
    /// even when nothing else has touched the statement since.
    pub(super) fn advance(&mut self, now: Instant) {
        // A batch's statements report through their batch, so one call
        // materialises the whole submission.
        for sub_statement in &mut self.sub_statements {
            sub_statement.advance(now);
        }
        let Some(due_at) = self.due_at else {
            return;
        };
        if self.status.is_terminal() || now < due_at {
            return;
        }
        self.status = self.terminal_status;
        self.updated_at = self.completed_at;
    }

    /// Record what this statement's execution produced: its outcome falls due at
    /// the instant the execution finished, which is `now`.
    pub(super) fn apply(&mut self, mut execution: Execution, now: Instant, now_wall: SystemTime) {
        // The same record either way, written in one place: an execution the
        // caller still holds is what a running batch reports its statements
        // from ([`Self::apply_reported`]), so a field added to [`Execution`]
        // cannot be recorded by one path and forgotten by the other.
        self.apply_reported(&mut execution, now, now_wall);
    }

    /// Write this statement's record from an execution the caller still HOLDS:
    /// what a batch reports for one of its statements while the batch itself is
    /// still running ([`super::batch_progress`]), and what
    /// [`Self::apply`] records a finished submission from.
    ///
    /// The rows the statement produced are MOVED onto the record, so they are
    /// held in one place: the execution the batch goes on to report carries them
    /// no longer, and the submission's own completion leaves this statement as
    /// this call left it.
    pub(super) fn apply_reported(
        &mut self,
        execution: &mut Execution,
        now: Instant,
        now_wall: SystemTime,
    ) {
        self.terminal_status = execution.status;
        self.error = execution.error.clone();
        self.duration_nanos = execution.duration_nanos;
        self.has_result_set = execution.has_result_set;
        self.result_rows = execution.result_rows;
        self.result_size = execution.result_size;
        // The query the warehouse ran it as, taken off the execution before the
        // handle onto that execution is dropped.
        self.redshift_query_id = execution.redshift_query_id;
        self.result = execution.result.take();
        self.retained_bytes = std::mem::take(&mut execution.retained_bytes);
        self.due_at = Some(now);
        self.completed_at = now_wall;
        self.interrupt = None;
        self.advance(now);
    }

    /// What holding this statement's results costs this process: its own, plus
    /// those of the statements of a batch, which are held on it.
    pub(super) fn retained_bytes(&self) -> usize {
        self.sub_statements
            .iter()
            .fold(self.retained_bytes, |total, sub_statement| {
                total.saturating_add(sub_statement.retained_bytes())
            })
    }

    /// The `Error` to report: the engine's own message, and only once the
    /// statement has stopped WITHOUT finishing — a statement that failed carries
    /// the engine's reason, and a cancelled one the cancellation the caller
    /// asked for.
    pub fn error(&self) -> Option<String> {
        match self.status {
            StatementStatus::Failed | StatementStatus::Aborted => self.error.clone(),
            _ => None,
        }
    }

    /// `Duration` — nanoseconds the statement ran. Zero until it stops running.
    pub fn duration_nanos(&self) -> i64 {
        if self.status.is_terminal() {
            self.duration_nanos
        } else {
            0
        }
    }

    /// `HasResultSet`. Not known while the statement is still running, so it is
    /// reported only once the statement is terminal.
    pub fn has_result_set(&self) -> Option<bool> {
        self.status
            .is_terminal()
            .then_some(self.has_result_set && self.status == StatementStatus::Finished)
    }

    /// `ResultRows`. Zero until the statement stops running; -1 (the modelled
    /// "null" marker) when it stopped without producing a count.
    pub fn result_rows(&self) -> i64 {
        match self.status {
            StatementStatus::Submitted | StatementStatus::Picked | StatementStatus::Started => 0,
            StatementStatus::Finished => self.result_rows,
            StatementStatus::Failed | StatementStatus::Aborted => -1,
        }
    }

    /// `RedshiftQueryId`: "the identifier of the query generated by Amazon
    /// Redshift", which is also "available in the query_id column of the
    /// SYS_QUERY_HISTORY system view".
    ///
    /// So it is the identifier the WAREHOUSE gave the query, never a number this
    /// service minted for a submission it accepted, and it is reported only by a
    /// warehouse that numbers its queries that way
    /// ([`ConnectionTarget::reports_warehouse_query_id`]). Everything else
    /// carries the member's modelled default, 0: a statement run on a warehouse
    /// that surfaces no such number, a statement that has not run yet, and a
    /// BATCH, which is not itself a query (its statements are).
    pub fn redshift_query_id(&self) -> i64 {
        if !self.target.reports_warehouse_query_id() {
            return NO_WAREHOUSE_QUERY_ID;
        }
        self.warehouse_query_id()
    }

    /// The identifier the warehouse's own query log holds this statement's query
    /// under, whether or not the Data API surfaces it: read from the execution
    /// while the query is running and from what that execution reported once it
    /// has stopped. A statement the warehouse recorded no query for has none,
    /// and neither has a BATCH, which is not itself a query.
    fn warehouse_query_id(&self) -> i64 {
        if self.is_batch {
            return NO_WAREHOUSE_QUERY_ID;
        }
        if self.redshift_query_id != NO_WAREHOUSE_QUERY_ID {
            return self.redshift_query_id;
        }
        self.interrupt
            .as_ref()
            .map_or(NO_WAREHOUSE_QUERY_ID, Interrupt::redshift_query_id)
    }

    /// `ResultSize`. Same shape as [`Statement::result_rows`]: the size of the
    /// result it returned once it has FINISHED — 0 for one that returned none —
    /// and the modelled null marker for a statement that stopped WITHOUT
    /// finishing, which has no size to report at all.
    pub fn result_size(&self) -> i64 {
        match self.status {
            StatementStatus::Submitted | StatementStatus::Picked | StatementStatus::Started => 0,
            StatementStatus::Finished => self.result_size,
            StatementStatus::Failed | StatementStatus::Aborted => -1,
        }
    }

    /// The result set, readable only once the statement FINISHED.
    pub fn result(&self) -> Option<&ResultSet> {
        match self.status {
            StatementStatus::Finished => self.result.as_ref(),
            _ => None,
        }
    }

    /// The `Id` of the SUBMISSION this statement belongs to: its own for a
    /// statement submitted on its own, and the BATCH's for one statement of a
    /// batch.
    ///
    /// `SubStatementData.Id` documents the `:<n>` suffix positionally — "a
    /// suffix indicates the number of the SQL statement" — so the suffix is an
    /// ADDRESS for reaching one statement of a batch, not the identity that
    /// statement's record reports: a client walking a batch's `SubStatements`
    /// and describing each one correlates the record it gets back to the batch
    /// it belongs to through this.
    pub fn submission_id(&self) -> &str {
        split_batch_member(&self.id).map_or(self.id.as_str(), |(batch_id, _)| batch_id)
    }

    /// Whether this statement has a result a caller may fetch: it ran to
    /// completion AND produced a result set.
    ///
    /// A statement that FAILED or was ABORTED has no result, and neither has a
    /// FINISHED statement that returned no result set (DDL, or DML such as
    /// INSERT) — "no result set" and "an empty result set" are different
    /// answers, so the readers refuse the first instead of serving the second.
    pub fn has_fetchable_result(&self) -> bool {
        self.status == StatementStatus::Finished && self.result.is_some()
    }

    /// `ExecutionMode`. A single `ExecuteStatement` is committed on its own,
    /// which is what the modelled `AUTO_COMMIT` means; a batch reports the mode
    /// it was submitted with.
    pub fn execution_mode(&self) -> &'static str {
        self.execution_mode.as_str()
    }

    /// `ResultFormat`: the format this statement's result is read in, in the
    /// spelling the Data API REPORTS it in — the LOWER-CASE form of the token
    /// the request supplied.
    ///
    /// The model fixes the spelling of the INPUT member only (`ResultFormatString`
    /// is an enum of `JSON` and `CSV`, and it types `ExecuteStatementInput`'s
    /// member as well as every member that reports a statement's format); the
    /// service answers the lower-case form, which is what a client comparing the
    /// member against the reader it should use reads. So the submitted token is
    /// what is accepted and stored, and this is what every reporting member
    /// carries.
    pub fn reported_result_format(&self) -> String {
        self.result_format.to_ascii_lowercase()
    }

    /// Whether this statement's result is read in the CSV form: the format the
    /// request asked for, whatever case it spelled the token in.
    pub fn result_format_is_csv(&self) -> bool {
        self.result_format.eq_ignore_ascii_case("CSV")
    }

    /// `QueryString`: the text of one statement. A batch has no single query
    /// string — its statements are reported as `QueryStrings` and as
    /// `SubStatements` — so it reports none.
    pub fn query_string(&self) -> Option<String> {
        (!self.is_batch).then(|| self.sql.clone())
    }

    /// `QueryStrings`: the texts of a batch's statements, in submission order.
    /// A single statement reports its text as `QueryString` instead.
    pub fn query_strings(&self) -> Option<Vec<String>> {
        self.is_batch.then(|| {
            self.sub_statements
                .iter()
                .map(|sub_statement| sub_statement.sql.clone())
                .collect()
        })
    }

    /// Move this statement along its lifecycle to `reached`, which its own
    /// execution has really got to: PICKED when the submission's turn on its
    /// database is its, STARTED when the engine begins running it.
    ///
    /// Never moves a statement that has already stopped: a caller that cancelled
    /// it, or an execution that has already reported, has the last word.
    pub(super) fn reach(&mut self, reached: StatementStatus, now_wall: SystemTime) {
        if self.status.is_terminal() {
            return;
        }
        self.status = reached;
        self.updated_at = now_wall;
    }

    /// Stop a still-running statement, as `CancelStatement` does. Returns false
    /// when the statement had already stopped, which is not a cancellation.
    ///
    /// The engine itself is abandoned: the execution is told to stop at its next
    /// progress callback, so a cancelled statement's remaining work does not
    /// run and a transaction it had opened is rolled back rather than committed.
    /// Its result set is discarded with it, because an aborted query has no rows
    /// to fetch.
    pub(super) fn cancel(&mut self, now_wall: SystemTime) -> bool {
        if self.status.is_terminal() {
            return false;
        }
        // Cancelling a batch stops every statement of it: they are one
        // submission, and none of them is still running after this call.
        for sub_statement in &mut self.sub_statements {
            sub_statement.cancel(now_wall);
        }
        // The query the warehouse was running for this statement, kept before the
        // handle onto that execution goes: the reason it stopped names that
        // query, and the record keeps reporting it afterwards.
        self.redshift_query_id = self.warehouse_query_id();
        if let Some(interrupt) = self.interrupt.take() {
            interrupt.now();
        }
        self.status = StatementStatus::Aborted;
        self.terminal_status = StatementStatus::Aborted;
        // The query was stopped at the caller's request, which is what the
        // backend reports as the reason it stopped. A batch is not itself a
        // query, so it carries the message of the statement it was running.
        self.error = Some(
            self.sub_statements
                .iter()
                .find_map(Statement::error)
                .unwrap_or_else(|| cancelled_message(self.warehouse_query_id())),
        );
        self.due_at = Some(Instant::now());
        self.completed_at = now_wall;
        self.updated_at = now_wall;
        self.duration_nanos = now_wall
            .duration_since(self.created_at)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_nanos()).ok())
            .unwrap_or(0);
        // The rows the engine produced are discarded: a cancelled statement has
        // no result set to fetch.
        self.result = None;
        self.retained_bytes = 0;
        self.has_result_set = false;
        true
    }
}
