// SPDX-License-Identifier: CC0-1.0

//! The quarantine of the workload a registry record describes.
//!
//! Quarantining is a step the service takes against the WORKLOAD a record describes rather
//! than against the record's content: "the service denies invocations of the workload and
//! stops its active sessions". It is therefore held beside the record's lifecycle status and
//! not in it — a record goes on being a `DRAFT` or an `APPROVED` record while its workload
//! is quarantined — and a record that is not quarantined has no quarantine status at all
//! ("a record without a quarantine status is not quarantined").
//!
//! Both operations that move it are asynchronous, so each leaves the quarantine in the
//! transient status the model documents for it and the clock owes it the next one:
//! `QUARANTINING` becomes `QUARANTINED`, and `UNQUARANTINING` leaves the record with no
//! quarantine status. Nothing sleeps for either; the next caller that touches the state
//! applies whichever step was already due.

use std::time::Instant;

use ::aws_smithy_types::DateTime;

use super::DueTransition;

/// `QuarantineStatus` while a requested quarantine is being applied: "the quarantine is in
/// progress. Call `GetRegistryRecord` until the status is `QUARANTINED`."
pub const QUARANTINE_QUARANTINING: &str = "QUARANTINING";
/// `QuarantineStatus` of a workload in quarantine: "the service denies invocations of the
/// workload and has stopped its active sessions."
pub const QUARANTINE_QUARANTINED: &str = "QUARANTINED";
/// `QuarantineStatus` while a quarantine is being lifted: "the service is lifting the
/// quarantine. When it finishes, the record no longer has a quarantine status."
pub const QUARANTINE_UNQUARANTINING: &str = "UNQUARANTINING";

/// What a quarantine's clock-owed step turns it into. The whole catalogue a quarantine can
/// report is `crate::ops::types::QUARANTINE_STATUS_VALUES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineTransition {
    /// `QUARANTINING` -> `QUARANTINED`: the quarantine has been applied.
    Quarantined,
    /// `UNQUARANTINING` -> no quarantine status at all: the quarantine has been lifted.
    Lifted,
}

/// The quarantine a registry record's workload is under, as the operation that asked for it
/// stored it. A record holds one only while it is quarantined: the whole value is dropped
/// when a lift finishes, which is what makes the record's quarantine members absent again.
#[derive(Debug)]
pub struct Quarantine {
    /// The `QuarantineStatus` the quarantine is in.
    pub status: String,
    /// The reason the request gave for the quarantine, which a read of the record reports
    /// back.
    pub reason: String,
    /// The instant the quarantine was asked for, which the asking call answers.
    pub requested_at: DateTime,
    /// The instant the quarantine took EFFECT, or `None` while it is still being applied:
    /// the member a read reports is documented as "the timestamp when the workload was
    /// quarantined", and a workload that is still being quarantined has no such instant yet.
    pub quarantined_at: Option<DateTime>,
    /// The account that asked for the quarantine.
    pub by: String,
    /// The step the clock owes this quarantine, or `None` once it has settled.
    pub pending: Option<DueTransition<QuarantineTransition>>,
}

impl Quarantine {
    /// The quarantine a `QuarantineRegisteredWorkload` request starts, asked for at `at` by
    /// account `by`.
    ///
    /// "The operation is asynchronous, so call `GetRegistryRecord` to check the quarantine
    /// status": it starts in `QUARANTINING` and the clock owes it `QUARANTINED`.
    pub fn requested(reason: String, by: String, at: DateTime) -> Self {
        Self {
            status: QUARANTINE_QUARANTINING.to_string(),
            reason,
            requested_at: at,
            quarantined_at: None,
            by,
            pending: Some(DueTransition::after_async_span(
                QuarantineTransition::Quarantined,
            )),
        }
    }

    /// Start lifting this quarantine, which is also asynchronous: it goes into
    /// `UNQUARANTINING` and the clock owes the record its quarantine status being dropped
    /// altogether.
    pub fn lift(&mut self) {
        self.status = QUARANTINE_UNQUARANTINING.to_string();
        self.pending = Some(DueTransition::after_async_span(QuarantineTransition::Lifted));
    }

    /// Settle this quarantine at `QUARANTINED`, in effect as of `at`.
    pub fn settle_quarantined(&mut self, at: DateTime) {
        self.status = QUARANTINE_QUARANTINED.to_string();
        self.quarantined_at = Some(at);
        self.pending = None;
    }

    /// When the step this quarantine is waiting for becomes due, so the caller that armed it
    /// can tell the state to wake for it.
    pub fn due_at(&self) -> Option<Instant> {
        self.pending.as_ref().map(|pending| pending.due_at)
    }

    /// Whether a quarantine in this status accepts a lift. Only a quarantine that has been
    /// applied does: the other two statuses report a step of this service's own that is
    /// still in flight.
    pub fn accepts_lift(&self) -> bool {
        self.status == QUARANTINE_QUARANTINED
    }
}

/// How this service refuses a quarantine of a workload whose record already carries a
/// quarantine status: the record's ARN and the status it is in. The ONE place this sentence
/// is written.
pub fn already_quarantined_message(record_arn: &str, status: &str) -> String {
    format!(
        "The workload that registry record {record_arn} describes is in quarantine status \
         {status}; it cannot be quarantined again"
    )
}

/// How this service refuses a lift for a record that carries no quarantine status at all —
/// "a record without a quarantine status is not quarantined", so there is no quarantine to
/// lift. The one variable part is the record's ARN.
pub fn not_quarantined_message(record_arn: &str) -> String {
    format!("The workload that registry record {record_arn} describes is not quarantined")
}

/// How this service refuses a lift asked for while a quarantine step of its own is still in
/// flight: the record's ARN, the quarantine status it is in, and the status a lift is made
/// from.
pub fn not_liftable_message(record_arn: &str, status: &str) -> String {
    format!(
        "The workload that registry record {record_arn} describes is in quarantine status \
         {status}; a quarantine is lifted once it is {QUARANTINE_QUARANTINED}"
    )
}
