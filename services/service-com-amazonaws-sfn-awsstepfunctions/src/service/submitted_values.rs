// SPDX-License-Identifier: CC0-1.0

//! The value half of a constraint refusal, as the REQUEST carried it — the half the
//! framework's walk cannot state.
//!
//! # The rule
//!
//! A value outside a constraint the model declares is refused before any handler runs,
//! over one clause per violation, each naming the value that was rejected, the member
//! path it sat at and the requirement it failed. The value is the only place the
//! request's own input is reported back, so a client comparing it against what it sent
//! has to see what it sent. Two things stand in the way, and both are properties of the
//! framework's rendering rather than of this service:
//!
//! * a value longer than the framework's own echo ceiling reaches a violation ELIDED —
//!   a byte-bounded prefix followed by `... [<n> bytes]`
//!   (`vendor/smithy-schema-server/src/constraints.rs`) — which is text no caller sent,
//!   where AWS quotes the submitted value WHOLE, however long it was; and
//! * a `@length` on a list is checked ON THE MEMBER, before the validating walk descends
//!   into its elements, so the only rendering the framework has for the rejected value
//!   there is a SUMMARY of its size (`<n> items`), where AWS states the elements the
//!   member held (`[<element>, …]`, each structure element as
//!   `<ShapeName>(<member>=<value>, …)`).
//!
//! The shared restoring rules
//! ([`::service_common::validation_message::quoting_the_whole_submitted_value`] and
//! [`::service_common::validation_message::quoting_the_submitted_collection`], the latter
//! reached through [`super::submitted_collections`], which states the model fact it needs)
//! are what this layer applies; the one case [`super::validation`] can already answer on
//! its own is the EMPTY collection, which the walk's `0 items` summary determines
//! completely.
//!
//! # Why a wrapper
//!
//! [`Service::override_refusal`] is handed the violations ALONE and never the request
//! they were found in, so neither the elided value nor the list's elements can be
//! recovered there. This is the layer that has the request: a per-operation wrapper,
//! which can re-read it. Every operation of this service is served through it
//! ([`super::management_events::audited_table`]), because every operation of this
//! service declares at least one length-bounded member and so can earn an elided clause
//! — the fidelity cannot be per-operation when the rule is not.
//!
//! # Why not the tree's shared wrapper
//!
//! `service_common::quoted_refusals` and `service_common::submitted_collections` carry
//! wrappers of the same shape, and a service whose refusal they can RENDER uses one of
//! those. Neither renders this service's: they word the refusal from the framework's
//! clause over each violation, where this service states a float member's value in its
//! modelled type, an enum value set in its own order, a `@pattern` requirement
//! unanchored, a `@sensitive` member's clause without its value and the clauses of ONE
//! member with the pattern first ([`super::validation`]) — and they restore ONE of the
//! two halves above, so a refusal breaking a collection's `@length` and quoting a long
//! value at once would lose a half. The wrapper here therefore makes no wording decision
//! at all: it hands the restated violations to that one seam.
//!
//! Nothing is re-implemented and no check is repeated in other words: the violations and
//! the renderings come from the tree's shared collecting walk
//! ([`::service_common::validation::refusing_violations_with_declared_echoes_over`],
//! which runs the protocol's own deserializer and the framework's own
//! `constraints::validate` and owns every bound on what one clause may quote), the
//! restoring rules are the shared ones named above, the wording is
//! [`super::validation::refused`] (so the clauses, the envelope, the member paths, the
//! requirements and the withholding are stated in one place), and the status and the wire
//! envelope come from the framework's refusal channel.
//!
//! A refusal no clause of which is restated is left to that channel untouched: the
//! request is handed to the wrapped operation, which owns deserialize -> validate ->
//! handle -> serialize and every modelled error, and the refusal it raises is worded
//! exactly as it was before. The cost is DELIBERATE and is the one every such wrapper in
//! the tree states: an accepted request's body is read twice, here and in the operation's
//! own sequence, because the framework hands no already-built input to an operation.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::service_common::validation_message::quoting_the_whole_submitted_value;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, Refusal, Service, Violation,
};

use super::submitted_collections::{quoting_the_collection, MAX_ECHO_POSITIONS};

/// One modelled operation, served so that every constraint clause of its refusals quotes
/// the value the request carried: a long value WHOLE, and a collection member's `@length`
/// clause as the elements that member held.
pub(super) struct QuotingSubmittedValues<Op> {
    operation: Op,
    /// Restates the violations of one request against the input schema of the operation
    /// BEHIND this wrapper — `Op`'s own, or (for an operation already wrapped in another
    /// layer, which is no longer an [`Operation`]) the one named to [`Self::over`].
    restate: Restate,
}

/// How a wrapper restates the clauses that refuse one request: the collecting walk bound
/// to one operation's input schema, followed by the two restoring rules
/// ([`quoting_submitted_values`]).
type Restate =
    fn(&dyn ::smithy_server_runtime::ServerHttpProtocol, &RtRequest) -> Option<Vec<Violation>>;

impl<Op: Operation> QuotingSubmittedValues<Op> {
    /// Wrap one operation, already constructed from the shared engine.
    pub(super) fn new(operation: Op) -> Self {
        Self {
            operation,
            restate: quoting_submitted_values::<Op>,
        }
    }
}

impl<Op> QuotingSubmittedValues<Op> {
    /// Wrap an operation that is already wrapped in another layer — so it is an
    /// [`ErasedOperation`] but no longer an [`Operation`] — naming the operation `S` whose
    /// input schema its violations are collected against.
    ///
    /// This service's data plane is served that way: its row is filed behind the data-event
    /// delivery ([`super::data_events`]), and a clause of ITS refusals quotes the submitted
    /// value exactly as every other row's does.
    pub(super) fn over<S: Operation>(operation: Op) -> Self {
        Self {
            operation,
            restate: quoting_submitted_values::<S>,
        }
    }
}

impl<Op> ErasedOperation for QuotingSubmittedValues<Op>
where
    Op: ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The protocol is read, used and dropped inside this one statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the
            // await below would make this future non-`Send`. It is the protocol this
            // service SERVES with (`override_protocol`), so the re-read sees the same
            // body the operation's own sequence does.
            let restated = match svc.override_protocol() {
                Some(protocol) => (self.restate)(protocol, req),
                None => (self.restate)(svc.definition().protocol(), req),
            };
            if let Some(violations) = restated {
                if let Some(stated) =
                    super::validation::refused(&Refusal::Invalid(violations.clone()))
                {
                    return svc.definition().refusal_response(
                        ::aws_smithy_schema_server::ProtocolError::Invalid(violations),
                        Some(stated),
                        req,
                    );
                }
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not
    /// change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The violations `req` earns from `Op`'s own modelled constraints, with the value half of
/// each clause put back as the request carried it — or `None` when no clause of the
/// refusal states one, which is every refusal this layer changes nothing about and every
/// request that breaks no constraint at all.
///
/// Both restoring rules are applied to every violation, and each is a no-op for a clause
/// it is not about: the whole-value rule touches only a clause whose stored text IS the
/// framework's elision of the submitted value, and the collection rule only one whose
/// stored text is the walk's size summary of a collection. So the two cannot contend for
/// the same clause, and a refusal that earns one of each has both halves stated.
fn quoting_submitted_values<Op: Operation>(
    protocol: &dyn ::smithy_server_runtime::ServerHttpProtocol,
    req: &RtRequest,
) -> Option<Vec<Violation>> {
    let found = ::service_common::validation::refusing_violations_with_declared_echoes_over::<Op>(
        protocol,
        req,
        MAX_ECHO_POSITIONS,
    );
    let mut restated_a_clause = false;
    let mut violations: Vec<Violation> = Vec::with_capacity(found.len());
    for (violation, echo) in found {
        let quoted = quoting_the_whole_submitted_value(
            quoting_the_collection(violation.clone(), &echo),
            &echo,
        );
        if quoted.value != violation.value {
            restated_a_clause = true;
        }
        violations.push(quoted);
    }
    restated_a_clause.then_some(violations)
}
