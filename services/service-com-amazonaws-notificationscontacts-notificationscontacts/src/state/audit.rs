// SPDX-License-Identifier: CC0-1.0

//! The attribution trail this service's state-changing calls leave.
//!
//! Every call of this service that CHANGES stored state records exactly one event for
//! attribution, on the dedicated [`AUDIT_TARGET`] a consumer can select without reading
//! the rest of the emulator's traces. The record is metadata about the CALL — which
//! operation ran, which identity the request presented, how the call ended, and how many
//! channel associations it dropped from the sibling store — and never the contact's own
//! data: no contact ARN, no email address, no tag key or value, and no activation code.
//! None of it reaches the answer or the store, so a record cannot change what a later
//! caller sees.
//!
//! The rule is about the CLASS of call rather than about any one operation: a handler
//! that changes stored state records, a handler that only reports does not. So the record
//! is opened by [`AuditedCall`] rather than written at each `return`, which is what makes
//! "exactly one record per state-changing call" hold on every path out of a handler —
//! the early returns and the ones `?` takes included.

/// The target every audit record this service emits carries.
pub const AUDIT_TARGET: &str = "emulator::audit";

/// The outcome of a call that ended in a modelled error: the change it was asked for was
/// REFUSED.
///
/// It says how the call ended, not that nothing moved — a refusal may still have spent
/// something the attempt itself consumes (an activation attempt against an outstanding
/// token, say) before the error was answered.
///
/// Also what a record carries for a handler that returned without naming an outcome,
/// because the only paths that do are the refusals: an ATTEMPTED change is recorded like
/// any other, so a refused call is attributable too.
pub const OUTCOME_REFUSED: &str = "refused";

/// The outcome of a call that could not reach this service's store at all.
pub const OUTCOME_UNAVAILABLE: &str = "unavailable";

/// `CreateEmailContact` minted a contact.
pub const OUTCOME_CREATED: &str = "created";

/// `DeleteEmailContact` removed a contact.
pub const OUTCOME_DELETED: &str = "deleted";

/// `ActivateEmailContact` moved a contact's status to active.
pub const OUTCOME_ACTIVATED: &str = "activated";

/// `ActivateEmailContact` was the no-op repeat of the call that had already activated
/// the contact: a success that changed nothing.
pub const OUTCOME_ALREADY_ACTIVE: &str = "already-active";

/// `SendActivationCode` persisted a new activation code on a contact.
pub const OUTCOME_CODE_ISSUED: &str = "code-issued";

/// `TagResource` wrote a contact's tag set.
pub const OUTCOME_TAGGED: &str = "tagged";

/// `UntagResource` removed keys from a contact's tag set.
pub const OUTCOME_UNTAGGED: &str = "untagged";

/// The one audit record a state-changing call owes, written when the handler returns —
/// WHICHEVER way it returns.
///
/// A handler opens this before it does any work, naming the operation and the request it
/// is serving, says how the call ended ([`AuditedCall::ended`]), and the record is written
/// when the value goes out of scope.
#[derive(Debug)]
pub struct AuditedCall {
    /// The operation that ran, as the framework routed it.
    operation: &'static str,
    /// The access key id the caller presented. See [`AuditedCall::attempt`].
    akid: String,
    /// How the call ended, one of the outcomes above.
    outcome: &'static str,
    /// How many channel associations the call dropped from the sibling User
    /// Notifications store. Only a delete of a contact drops any, so every other
    /// state-changing call of this service records zero.
    associations_removed: usize,
}

impl AuditedCall {
    /// Open the record of an ATTEMPT to change state through `operation`.
    ///
    /// The identity is the access key id in the request's credential scope — a public
    /// identifier that NAMES a caller, never a secret: no signature, no secret key and no
    /// session token is read here, and the emulator's own credentials are not touched.
    /// A request that carries no scope is attributed to the fallback
    /// `::emulator_server::extract_akid` answers.
    pub fn attempt(operation: &'static str, parts: &::http::request::Parts) -> Self {
        Self {
            operation,
            akid: ::emulator_server::extract_akid(&parts.headers),
            outcome: OUTCOME_REFUSED,
            associations_removed: 0,
        }
    }

    /// How the call ended: the change it made, or the no-op it turned out to be.
    pub fn ended(&mut self, outcome: &'static str) {
        self.outcome = outcome;
    }

    /// How many channel associations this call dropped from the sibling store.
    pub fn removed_associations(&mut self, count: usize) {
        self.associations_removed = count;
    }
}

impl Drop for AuditedCall {
    fn drop(&mut self) {
        // The identity comes from the request, so it is written through `Debug`: a value a
        // caller chose is escaped rather than able to end the line and forge a second
        // record. Everything else is this handler's own.
        ::tracing::info!(
            target: AUDIT_TARGET,
            operation = %self.operation,
            akid = ?self.akid,
            outcome = %self.outcome,
            associations_removed = self.associations_removed,
            "state-changing operation"
        );
    }
}
