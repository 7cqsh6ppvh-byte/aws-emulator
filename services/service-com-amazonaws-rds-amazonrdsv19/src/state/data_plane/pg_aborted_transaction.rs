// SPDX-License-Identifier: CC0-1.0

//! The ABORTED transaction of a PostgreSQL session: what a statement that failed inside a
//! transaction block leaves behind, and what every later statement of that block is answered
//! with.
//!
//! PostgreSQL marks the whole transaction as aborted on ANY statement error: from then on
//! "the transaction is aborted and all commands ignored until the end of the transaction
//! block", so every further command is refused with SQLSTATE `25P02`
//! (`in_failed_sql_transaction`) and the sentence `current transaction is aborted, commands
//! ignored until end of transaction block`. It is the single rule a client that deliberately
//! provokes an error inside a transaction branches on, and it holds until the transaction ENDS
//! — a `ROLLBACK`, or a `ROLLBACK TO SAVEPOINT`, which "cancels all commands executed after
//! the savepoint" and leaves the transaction usable again.
//!
//! A `COMMIT` of an aborted transaction does not commit: PostgreSQL rolls it back and reports
//! the command as a `ROLLBACK`, which is what a driver reads out of the command tag.
//!
//! The flag belongs to the SESSION, like the transaction it is about: it is set where a
//! statement of that session failed inside a transaction ([`AbortedTransaction::abort`]) and
//! cleared where the transaction it belongs to ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::sql_engine::{EngineError, EngineErrorKind, InstanceDatabase, ResultSet};
use super::wire_session::{SessionFacts, StatementAnswer};
use super::EngineWire;

/// Whether the transaction a session has open is ABORTED, shared with that session's own
/// statements.
#[derive(Debug, Clone, Default)]
pub struct AbortedTransaction(Arc<AtomicBool>);

impl AbortedTransaction {
    /// Mark the transaction aborted, which a statement that failed inside one does.
    pub fn abort(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Mark it usable again, which the end of the transaction does.
    pub fn clear(&self) {
        self.0.store(false, Ordering::SeqCst);
    }

    /// Whether it is aborted.
    #[must_use]
    pub fn aborted(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// What PostgreSQL answers every command of an aborted transaction block with.
pub const ABORTED_SENTENCE: &str =
    "current transaction is aborted, commands ignored until end of transaction block";

/// The refusal that condition carries: SQLSTATE `25P02`, `in_failed_sql_transaction`.
#[must_use]
pub fn refusal() -> EngineError {
    EngineError::new(EngineErrorKind::InFailedTransaction, ABORTED_SENTENCE)
}

/// Note that `error` aborted the transaction the session has open, where it has one.
///
/// Called for every statement a session's own statements end in a failure: on the PostgreSQL
/// wire a failure INSIDE a transaction block aborts it, and a failure of a statement that is
/// its own transaction aborts nothing — there is no block for a later command to be refused
/// for.
pub fn note_failure(database: &InstanceDatabase, facts: &SessionFacts, error: &EngineError) {
    if facts.wire != EngineWire::Postgres {
        return;
    }
    // The refusal of a command BECAUSE the transaction is already aborted leaves it exactly as
    // it was, which it already is.
    if error.kind == EngineErrorKind::InFailedTransaction {
        return;
    }
    if database.in_transaction(facts.connection_id) {
        facts.aborted.abort();
    }
}

/// What a statement sent while the session's transaction is aborted is answered with.
///
/// `Ok(None)` means the statement is not refused for this and runs as it would have: either the
/// transaction is not aborted, or the statement is one that ENDS the aborted block — a
/// `ROLLBACK`, or a `ROLLBACK TO SAVEPOINT`, each of which leaves the transaction usable again
/// and is then served by the path that serves it normally.
///
/// `Ok(Some(..))` is the one statement whose own answer this decides: a `COMMIT` of an aborted
/// transaction, which PostgreSQL rolls back and reports as a `ROLLBACK`.
pub fn in_an_aborted_transaction(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    words: &[String],
) -> Result<Option<StatementAnswer>, EngineError> {
    if facts.wire != EngineWire::Postgres || !facts.aborted.aborted() {
        return Ok(None);
    }
    let first = words.first().map(String::as_str).unwrap_or_default();
    let second = words.get(1).map(String::as_str).unwrap_or_default();
    match (first, second) {
        // The statements that END the block, and the one that cancels the commands after a
        // savepoint: each leaves the transaction usable again.
        ("ROLLBACK" | "ABORT", _) => {
            facts.aborted.clear();
            Ok(None)
        }
        // A `COMMIT` of an aborted transaction commits nothing: the transaction is rolled back
        // and the command reported as the `ROLLBACK` it was.
        ("COMMIT" | "END", _) => {
            facts.aborted.clear();
            if database.in_transaction(facts.connection_id) {
                database.rollback_transaction(facts.connection_id)?;
            }
            Ok(Some(StatementAnswer::new(
                "ROLLBACK",
                ResultSet::changed(0, 0),
            )))
        }
        _ => Err(refusal()),
    }
}

/// Note that the session's transaction has ENDED, whichever statement ended it: the flag
/// belongs to that transaction, so the next one starts usable.
pub fn note_transaction_ended(facts: &SessionFacts) {
    facts.aborted.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the flag is the transaction's own — set where a statement failed inside one and
    /// cleared where it ends.
    #[test]
    fn the_flag_is_set_by_a_failure_and_cleared_by_the_end_of_the_transaction() {
        let aborted = AbortedTransaction::default();
        assert!(
            !aborted.aborted(),
            "a fresh transaction is not aborted, got aborted"
        );
        aborted.abort();
        assert!(aborted.aborted(), "a failure aborts it, got not aborted");
        // Shared with the session's own statements: a clone is the same flag.
        let shared = aborted.clone();
        assert!(shared.aborted(), "the clone is the same flag");
        shared.clear();
        assert!(
            !aborted.aborted(),
            "the end of the transaction clears it, got aborted"
        );
    }

    /// RULE: the refusal every command of an aborted block is answered with carries
    /// PostgreSQL's own condition and sentence.
    #[test]
    fn the_refusal_carries_the_condition_a_client_branches_on() {
        let refusal = refusal();
        assert_eq!(
            refusal.kind,
            EngineErrorKind::InFailedTransaction,
            "expected the in-failed-transaction condition, got {refusal:?}"
        );
        assert_eq!(
            refusal.message, ABORTED_SENTENCE,
            "expected PostgreSQL's own sentence, got {:?}",
            refusal.message
        );
    }
}
