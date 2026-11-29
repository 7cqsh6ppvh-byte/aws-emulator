// SPDX-License-Identifier: CC0-1.0

//! Holding a READ of a statement until that statement has stopped running, for
//! at most the wait its caller asked for.
//!
//! # The rule this module implements
//!
//! Every operation that reads one statement by `Id` carries `WaitTimeSeconds`,
//! and the model documents it the same way for each of them: "the number of
//! seconds to wait for the SQL statement to complete execution before returning
//! the description" for `DescribeStatement`, and "... before returning the
//! result" for `GetStatementResult` and `GetStatementResultV2`
//! (`smithy_query(query="doc",shape="DescribeStatementRequest",member="WaitTimeSeconds")`).
//! So a caller that names a wait is answered as soon as the statement it
//! addressed has stopped running, and at the latest when that wait is up — which
//! is what lets a client read a statement's outcome, or its rows, in ONE call
//! instead of polling for it.
//!
//! The wait bounds the RESPONSE and nothing else, exactly as it does on the two
//! submit operations ([`super::wait_budget`]): the execution runs on its own, so
//! a caller that named no wait is answered from the record as it stands, and a
//! caller whose wait runs out is answered with what the statement has reached by
//! then — the non-terminal status for a description, and the refusal a result
//! read gives for a statement that has not finished.
//!
//! Nothing here moves a statement: the statement's own execution does, and this
//! only looks at the record until that execution has reported.

use super::*;

/// How long a waiting read sleeps between two looks at the statement.
///
/// This module's OWN pacing and not a duration the service publishes: it decides
/// only how promptly a waiting read notices that the execution has reported,
/// never how long anything takes. Short enough that a read answers as soon as
/// the statement stops, long enough that a waiting request costs the process
/// almost nothing while it waits — the same pacing a statement waiting for
/// another connection's lock is polled at.
const COMPLETION_POLL: Duration = Duration::from_millis(20);

/// Hold this read until the statement `id` addresses has stopped running, for at
/// most the `WaitTimeSeconds` the request carried.
///
/// Answers at once when the caller named no wait, when this service holds no
/// statement under that `Id` — there is nothing to wait for, and the read
/// refuses it as it would without a wait — or when the statement has already
/// reached a terminal status.
pub async fn await_statement_completion<Eng: Send + Sync + 'static>(
    engine: &Eng,
    id: &str,
    wait_time_seconds: Option<i32>,
) {
    let Some(budget) = wait_budget(wait_time_seconds) else {
        return;
    };
    let Some(state) = service_state(engine) else {
        return;
    };
    let deadline = Instant::now() + budget;
    loop {
        {
            let mut store = state.lock();
            // An outcome the engine has already reported is what this read is
            // waiting for, so it is materialised before each look.
            store.materialise_due_transitions();
            match store.statement(id) {
                None => return,
                Some(statement) if statement.status.is_terminal() => return,
                Some(_still_running) => {}
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        tokio::time::sleep(COMPLETION_POLL.min(left)).await;
    }
}
