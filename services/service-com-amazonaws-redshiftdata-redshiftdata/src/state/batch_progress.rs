// SPDX-License-Identifier: CC0-1.0

//! The progress a BATCH makes through its statements, reported while the batch
//! is still running.
//!
//! A batch is one submission of several statements, run serially on one
//! connection ([`super::run_batch_on`]), and each of those statements is a
//! statement in its own right: it has its own text, its own `Id` and its own
//! status, and `DescribeStatement` reports all of them as `SubStatements`. So
//! what a caller polling a running batch has to be able to see is WHICH
//! statement the batch has reached — the statements it has finished report
//! FINISHED, the one the engine is running reports STARTED, and the ones it has
//! not reached yet report SUBMITTED. A client that waits for a given statement
//! of a batch, or cancels the batch once it reaches one, reads exactly that.
//!
//! The execution runs on a blocking pool with its database's lock held and the
//! state lock released, so it cannot write to the record itself: it reports
//! through this, which takes the state lock for each transition and releases it
//! again — the same order every execution takes the two locks in, and never the
//! other way round.
//!
//! Only what the engine has really done is reported: a statement is STARTED
//! because the engine has begun running it, and terminal because the engine has
//! finished with it, carrying the outcome that execution produced. Nothing here
//! anticipates a statement, and the statement the submission's own completion
//! records ([`ComAmazonawsRedshiftdataRedshiftdataState::complete`]) is the same
//! statement with the same outcome.

use super::*;

/// Where one running batch reports the progress it makes: its own store and its
/// `Id`.
///
/// Held by the execution, which has no request and no borrow of the store, so it
/// carries the handle onto it.
pub struct BatchProgress {
    /// This service's own store on the engine the batch runs on.
    store: ::engine::ServiceState<ComAmazonawsRedshiftdataRedshiftdataState>,
    /// The `Id` of the batch whose statements are being reported.
    id: String,
}

impl BatchProgress {
    /// Where the batch recorded under `id` reports its progress, or `None` when
    /// `engine` holds no store for this service — in which case the execution
    /// reports nothing instead of reporting it somewhere else.
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng, id: &str) -> Option<Self> {
        Some(Self {
            store: service_state(engine)?,
            id: id.to_string(),
        })
    }

    /// The engine has begun running the statement at `index` of this batch.
    pub(super) fn started(&self, index: usize) {
        let now_wall = SystemTime::now();
        let mut store = self.store.lock();
        if let Some(sub_statement) = store.sub_statement_mut(&self.id, index) {
            sub_statement.reach(StatementStatus::Started, now_wall);
        }
    }

    /// The engine has finished with the statement at `index`, which produced
    /// `execution`.
    ///
    /// The outcome is moved onto the record — the rows it produced included — so
    /// a caller reading that statement reads what the engine really produced for
    /// it, and the submission's own completion does not apply it a second time.
    ///
    /// A statement whose outcome the WAREHOUSE's catalogue has still to decide
    /// is not reported here: what it did is applied where that catalogue lives,
    /// as the batch completes, and the statement reports what the catalogue
    /// answered.
    pub(super) fn stopped(&self, index: usize, execution: &mut Execution) {
        if !execution.catalogue.is_empty() {
            return;
        }
        let now = Instant::now();
        let now_wall = SystemTime::now();
        let mut store = self.store.lock();
        let Some(sub_statement) = store.sub_statement_mut(&self.id, index) else {
            return;
        };
        if sub_statement.status.is_terminal() {
            return;
        }
        sub_statement.apply_reported(execution, now, now_wall);
        execution.reported = true;
    }
}

impl ComAmazonawsRedshiftdataRedshiftdataState {
    /// The statement at `index` of the batch recorded under `id`, for the
    /// execution running that batch to report on.
    ///
    /// `None` for a submission this store no longer holds, one that is not a
    /// batch, one that has already stopped — a batch a caller cancelled has the
    /// last word over its statements — and an index past the statements it was
    /// submitted with.
    fn sub_statement_mut(&mut self, id: &str, index: usize) -> Option<&mut Statement> {
        let statement = self.statements.get_mut(id)?;
        if !statement.is_batch || statement.status.is_terminal() {
            return None;
        }
        statement.sub_statements.get_mut(index)
    }
}
