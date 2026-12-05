// SPDX-License-Identifier: CC0-1.0

//! The access trail this service's state-changing calls leave.
//!
//! Every call of this service that is addressed to a handler which CHANGES stored state
//! records exactly one event for attribution, on the dedicated [`AUDIT_TARGET`] a
//! consumer can select without reading the rest of the emulator's traces: which
//! operation ran, which caller the request presented, which identity store it was
//! addressed to, which resource it named, which attribute paths it asked for, the
//! revision the resource was left at and how the call ended. A handler that only
//! REPORTS records nothing, because it changes nothing to attribute.
//!
//! The rule is about the CLASS of call rather than about any one operation, so the
//! record is opened by [`AuditedCall`] and written when the value goes out of scope
//! rather than spelled at each `return`: that is what makes "exactly one record per
//! state-changing call" hold on every path out of a handler — the early returns and the
//! ones `?` takes included — and what keeps the nine write paths of this crate on one
//! record shape.
//!
//! METADATA ONLY. A user's and a group's text attributes are `@sensitive`, so WHICH
//! attribute a call wrote is recorded and the value it wrote is not; the identifiers
//! (the identity store, the resource, the attribute path) are not sensitive and are what
//! name the thing that changed. The caller is named by the access key id in the
//! request's credential scope, a public identifier of an identity — never a signature, a
//! secret key or a session token, and never the emulator's own credentials. Every
//! request-derived value is written through `Debug`, so a value a caller chose is escaped
//! rather than able to end the line and forge a second record. Nothing here reaches the
//! answer or the store, so a record cannot change what a later caller sees.

use crate::ops::types::AttributeOperation;

/// The target every audit record this service emits carries, so a consumer can select
/// the access trail without reading the rest of the emulator's traces.
pub const AUDIT_TARGET: &str = "emulator::audit";

/// A create minted a resource.
pub const OUTCOME_CREATED: &str = "created";

/// An update applied the change it was asked for.
pub const OUTCOME_UPDATED: &str = "updated";

/// A delete removed the resource it named.
pub const OUTCOME_DELETED: &str = "deleted";

/// The call succeeded and changed nothing: the `@idempotent` delete of a resource this
/// emulator no longer holds, and the update that was asked for no change.
pub const OUTCOME_UNCHANGED: &str = "unchanged";

/// The call ended in a modelled error: the change it asked for was REFUSED, and the
/// store is as it was.
///
/// Also what a record carries for a handler that returned without naming an outcome,
/// because the only paths that do are the refusals: an ATTEMPTED change is recorded like
/// any other, so a refused call is attributable too.
pub const OUTCOME_REFUSED: &str = "refused";

/// The `ResourceType` token naming an identity STORE, for the one operation whose
/// subject is the store itself (`UpdateIdentityStore`).
///
/// The modelled `ResourceType` enum (`crate::ops::types::RESOURCE_TYPE_VALUES`) carries
/// it beside `USER`, `GROUP` and `GROUP_MEMBERSHIP`, which
/// [`crate::state::ResourceKind::resource_type`] answers for the three resources a store
/// holds — so one vocabulary names every subject this trail records.
pub const RESOURCE_TYPE_IDENTITY_STORE: &str = "IDENTITY_STORE";

/// The attribute paths a request's `AttributeOperation`s name, in request order and
/// without repeats.
///
/// Both update operations take `Operations: [{AttributePath, AttributeValue}]`, so the
/// paths a call asked for are read here once for the two of them. A path that appears
/// twice names one attribute however it is spelled — these are SCIM attribute names,
/// which RFC 7643 § 2.1 defines as case-insensitive — so a repeat is dropped and the
/// first spelling the request used is the one recorded.
pub fn requested_attribute_paths(operations: &[AttributeOperation]) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for operation in operations {
        if !paths
            .iter()
            .any(|seen| seen.eq_ignore_ascii_case(&operation.attribute_path))
        {
            paths.push(operation.attribute_path.clone());
        }
    }
    paths
}

/// The one audit record a state-changing call owes, written when the handler returns —
/// WHICHEVER way it returns.
///
/// A handler opens this as its first step, naming the operation, the class of resource
/// it writes and the identity store the request addressed; fills in what the call turned
/// out to touch ([`AuditedCall::resource`], [`AuditedCall::attributes`],
/// [`AuditedCall::revision`]); says how the call ended ([`AuditedCall::ended`]); and the
/// record is emitted as the value goes out of scope. Opened FIRST, so it is dropped LAST
/// — after the state guard, which is taken later — and the record is formatted outside
/// the critical section.
#[derive(Debug)]
pub struct AuditedCall {
    /// The operation that ran, as the framework routed it (`Operation::NAME`).
    operation: &'static str,
    /// The class of resource the call writes, as the modelled `ResourceType` names it.
    resource_type: &'static str,
    /// The access key id the caller presented. See [`AuditedCall::attempt`].
    caller: String,
    /// The identity store the request addressed, as the request named it: the modelled
    /// `IdentityStoreId` member admits both the bare id and the store's ARN, and the
    /// record states which one the call carried.
    identity_store: String,
    /// The resource the call named, once it is known: the id a create minted, or the one
    /// an update or a delete resolved. Empty while a refusal happened before any
    /// resource was in hand.
    resource: String,
    /// The attribute paths the call asked to write, for the operations that take them.
    attributes: Vec<String>,
    /// The revision the resource was left at, for the resources that carry one.
    revision: String,
    /// How the call ended, one of the outcomes above.
    outcome: &'static str,
}

impl AuditedCall {
    /// Open the record of an ATTEMPT to change state through `operation`, against the
    /// identity store `identity_store` names.
    ///
    /// The caller is the access key id in the request's credential scope — a public
    /// identifier that NAMES a caller, never a secret: no signature, no secret key and
    /// no session token is read here. A request that carries no scope is attributed to
    /// the fallback `::emulator_server::extract_akid` answers.
    pub fn attempt(
        operation: &'static str,
        resource_type: &'static str,
        identity_store: &str,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Self {
        Self {
            operation,
            resource_type,
            caller: ::emulator_server::extract_akid(&ctx.parts().headers),
            identity_store: identity_store.to_string(),
            resource: String::new(),
            attributes: Vec::new(),
            revision: String::new(),
            outcome: OUTCOME_REFUSED,
        }
    }

    /// The resource the call named.
    pub fn resource(&mut self, resource: impl Into<String>) {
        self.resource = resource.into();
    }

    /// The attribute paths the call asked to write
    /// ([`requested_attribute_paths`]) — their names, never their values.
    pub fn attributes(&mut self, attributes: Vec<String>) {
        self.attributes = attributes;
    }

    /// The revision the call left the resource at.
    pub fn revision(&mut self, revision: impl Into<String>) {
        self.revision = revision.into();
    }

    /// How the call ended: the change it made, or the no-op it turned out to be.
    pub fn ended(&mut self, outcome: &'static str) {
        self.outcome = outcome;
    }
}

impl Drop for AuditedCall {
    fn drop(&mut self) {
        // The identifiers come from the request, so they are written through `Debug`: a
        // value a caller chose is escaped rather than able to end the line and forge a
        // second record. The operation, the resource class and the outcome are this
        // crate's own tokens.
        ::tracing::info!(
            target: AUDIT_TARGET,
            operation = %self.operation,
            caller = ?self.caller,
            identity_store = ?self.identity_store,
            resource_type = %self.resource_type,
            resource = ?self.resource,
            attributes = ?self.attributes,
            revision = ?self.revision,
            outcome = %self.outcome,
            "identity store state change",
        );
    }
}
