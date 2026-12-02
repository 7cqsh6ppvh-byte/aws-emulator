// SPDX-License-Identifier: CC0-1.0

//! What a query that was OVERTAKEN by another committed write is answered with, and the
//! transactions this service is rolling back when it answers.
//!
//! A query that writes is evaluated over the data it read and commits what it wrote on
//! top of that data. A run this emulator could not carry to completion
//! ([`super::QueryFailure::Unfinished`]) has committed nothing, so while it is still in
//! flight another query's write can land on the same graph — and that write is now the
//! committed one. The query that lost the race cannot be applied on top of it, so its
//! transaction is rolled back and it is refused as the concurrent modification it is
//! (`ConflictException`, 409, the modelled reason `CONCURRENT_MODIFICATION` —
//! `smithy_query(query="shape",shape="ConflictExceptionReason")`), which a client retries.
//!
//! The sentence carries ONE value: how many transactions this service is rolling back at
//! the instant it is worded. It is a fact about the SERVICE and is counted from its own
//! state ([`super::ComAmazonawsNeptunegraphAmazonneptunegraphState::begin_rollback`]) —
//! never a constant — so a caller reading it twice reads what the store held each time.

use std::time::{Duration, Instant};

use crate::ops::types::ConflictException;

use super::{ComAmazonawsNeptunegraphAmazonneptunegraphState as Store, QUERY_RUN_SPAN};

/// The modelled `ConflictExceptionReason` for a query another committed write overtook.
///
/// The enum carries exactly this one value
/// (`crate::ops::types::CONFLICT_EXCEPTION_REASON_VALUES`,
/// `smithy_query(query="shape",shape="ConflictExceptionReason")`), and this is the
/// condition it names, so it is the one conflict of this service that fills the member in.
const CONCURRENT_MODIFICATION_REASON: &str = "CONCURRENT_MODIFICATION";

/// How long a rolled-back transaction is rolling back for.
///
/// Rolling a transaction back is work the clock owes, so it is settled a span after the
/// refusal that started it rather than instantly — the same span this service gives the
/// run of a query it accepted ([`QUERY_RUN_SPAN`]), because both are the one kind of work
/// this data plane owes the clock.
pub const ROLLBACK_SPAN: Duration = QUERY_RUN_SPAN;

impl Store {
    /// Start rolling back the transaction of the query being refused at `now`, and answer
    /// how many transactions this service is rolling back once it is counted in.
    ///
    /// The ones whose rollback the clock has already made due are dropped first, so the
    /// count is of the transactions that are rolling back AT `now` and the list cannot
    /// grow without bound. The transaction being refused is one of them — it is rolling
    /// back because of this refusal — so the count is never zero.
    pub fn begin_rollback(&mut self, now: Instant) -> usize {
        self.rolling_back.retain(|due| *due > now);
        self.rolling_back.push(now + ROLLBACK_SPAN);
        self.rolling_back.len()
    }
}

/// The modelled `ConflictException` for a query a committed write overtook, with the
/// `transactions` this service is rolling back as its one value.
///
/// Fixed text apart from that count: what failed, what to do about it, and how many
/// transactions are rolling back right now.
#[must_use]
pub fn concurrent_modification_conflict(transactions: usize) -> ConflictException {
    ConflictException {
        message: format!(
            "Operation failed due to conflicting concurrent operations (please retry), \
             {transactions} transactions are currently rolling back."
        ),
        reason: Some(CONCURRENT_MODIFICATION_REASON.to_string()),
    }
}
