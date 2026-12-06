// SPDX-License-Identifier: CC0-1.0

//! The two halves of a constraint refusal of this service that the framework's walk cannot
//! state, because neither can be recovered from the violations alone: the COLLECTION a
//! clause about a collection member is about, and the clause a constraint broken by a
//! collection's ELEMENTS is stated at.
//!
//! # The rule
//!
//! A value outside a constraint the model declares is refused before any handler runs, over
//! one clause per violation, each naming the value that was rejected, the member path it sat
//! at and the requirement it failed. The value is the only place the request's own input is
//! reported back, so a client comparing it against what it sent has to see its own input.
//!
//! * A `@length` on a LIST is checked ON THE MEMBER, before the walk descends into the
//!   elements, so the only rendering the framework has for the rejected value is a SUMMARY
//!   of its size — `<n> items` (`vendor/smithy-schema-server/src/constraints.rs`, read-only
//!   from here) — which is not a value any caller sent. AWS states the collection itself
//!   there, as a list renders: `[<element>, <element>, …]`.
//! * A constraint the ELEMENTS broke is reported by the framework once per offending
//!   element, at `<collection>.<position>.member`, naming only the constraint that element
//!   broke; AWS states ONE clause at `<collection>`, quoting the whole list and listing every
//!   requirement the element shape declares, satisfied ones included. So one list breaking an
//!   element constraint is ONE validation error about one member, however many of its
//!   elements broke it.
//!
//! Both are what this service's recorded refusals of a `GrantTokens` list outside the bounds
//! `GrantTokenList` and `GrantTokenType` declare carry.
//!
//! # Why a wrapper
//!
//! [`Service::override_refusal`](smithy_server_runtime::Service::override_refusal) is handed
//! the violations alone and never the request they were found in, nor which operation they
//! refuse, so neither value can be recovered there. [`QuotingSubmittedCollections`] is where
//! they are: a per-operation layer, which has the request and the operation's own input
//! schema.
//!
//! Nothing is re-implemented and no check is repeated in other words: the violations and the
//! submitted collections come from the tree's shared collecting walk
//! (`service_common::validation::refusing_violations_with_mapped_echoes`, which runs the
//! protocol's own deserializer and the framework's own `constraints::validate` and owns every
//! bound on what one clause may quote); the restoring rule, the grouping, the element sets
//! read off the operation's own input schema and the envelope are
//! `service_common::validation_message`'s; each other clause is the framework's own
//! `Violation::message`; and the status and the wire envelope are the framework's own
//! pre-dispatch rendering in this service's protocol envelope
//! ([`super::management_events::JSON_ENVELOPE`], the same value the framework's sequence
//! renders a refusal of these operations through).
//!
//! What this service CHOOSES is stated once here and read by both paths — this layer and the
//! seam above ([`stated_refusal`], which words every refusal neither half applies to): the
//! `@pattern` rendering ([`as_this_service_quotes_it`]) and the members whose value a refusal
//! withholds ([`super::sensitive_members`]).
//!
//! A refusal with NEITHER half is left to the framework's own sequence untouched: this layer
//! answers `None` for it, so every other request — including every request these operations
//! go on to serve — is answered exactly as it was before.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::Schema;
use service_common::validation::{list_of_element, refusing_violations_with_mapped_echoes};
use service_common::validation_message::{
    aws_validation_refusal_over_elements_quoting_withholding,
    aws_validation_refusal_withholding_with, element_constraint_set,
    quoting_the_submitted_collection,
};
use smithy_server_runtime::{
    protocol_error_response_with, BoxFuture, ErasedOperation, Operation, OperationContext,
    Refusal, Refused, Service, Violation,
};

/// The `@pattern` rendering this service's refusals use: the expression as the MODEL writes
/// it, anchors included, which is what this service's recorded refusal of an alias name
/// outside `AliasNameType`'s pattern carries — rather than the unanchoring other services'
/// recordings show. The CHECK always ran the model's pattern as written; this is the quoting
/// alone.
fn as_this_service_quotes_it(pattern: &str) -> String {
    pattern.to_string()
}

/// How this service states a constraint refusal that needs neither the request nor the
/// operation's schema: the shared renderer every service on this protocol uses, with this
/// service's two choices.
///
/// What [`super::EmulatedService::override_refusal`] answers with. The code, the envelope,
/// the member paths and every requirement stay the shared renderer's and the framework's.
pub(super) fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    aws_validation_refusal_withholding_with(
        refusal,
        as_this_service_quotes_it,
        super::sensitive_members::withholds_value,
    )
}

/// One modelled operation of this service, served so that a constraint refusal states both
/// halves above.
///
/// It makes no routing decision and holds no state of its own: the operation it wraps is the
/// audited operation the table already filed for the same key, built from the SAME shared
/// engine, and a request this layer does not refuse is handed to it untouched — so the
/// framework still owns the whole deserialize -> validate -> handle -> serialize sequence and
/// every status, shape and message it answers with.
///
/// The cost is DELIBERATE: the request's body is read twice, here and in the operation's own
/// sequence, because the framework hands no already-built input to an operation.
pub(super) struct QuotingSubmittedCollections<Op> {
    operation: Op,
}

impl<Op> QuotingSubmittedCollections<Op> {
    /// Wrap one operation, already constructed from the shared engine.
    pub(super) fn new(operation: Op) -> Self {
        Self { operation }
    }
}

impl<Op> ErasedOperation for QuotingSubmittedCollections<Op>
where
    Op: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The whole refusal is decided — and every borrow of the service it is decided
            // through taken and dropped — BEFORE the await below.
            if let Some(refused) = quoting_refusal::<Op>(svc, req) {
                return refused;
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The refusal `req` earns from `Op`'s own constraints when one of its clauses is about a
/// COLLECTION whose submitted value could be stated, or about a collection's ELEMENTS — or
/// `None`, which is every other request, including one refused only by clauses this changes
/// nothing about, so the framework's own sequence answers it exactly as before.
fn quoting_refusal<Op: Operation>(svc: &dyn Service, req: &RtRequest) -> Option<RtResponse> {
    // The codec the request is SERVED in: this service answers through a protocol of its
    // own (`super::recorded_response_members`), and a pass that read the request with a
    // different codec would find a different violation set.
    let protocol = svc
        .override_protocol()
        .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
    let (refusing, submitted_lists) = refusing_violations_with_mapped_echoes::<Op>(protocol, req);
    if refusing.is_empty() {
        return None;
    }
    // The schemas an element constraint set is read off: this operation's own input, so the
    // set a clause states is the MODEL's constraints for the member the clause names.
    let input_schemas: [&'static Schema; 1] = [Op::INPUT_SCHEMA];
    // A clause about a collection's own `@length` quotes the collection from the ECHO the
    // collecting walk recorded for that member, in place of the size summary the framework
    // stored for it.
    let mut quoted_a_collection = false;
    let mut violations: Vec<Violation> = Vec::with_capacity(refusing.len());
    for (violation, echo) in refusing {
        let quoted = quoting_the_submitted_collection(violation.clone(), echo);
        if quoted.value != violation.value {
            quoted_a_collection = true;
        }
        violations.push(quoted);
    }
    // A clause stated AT a collection for a constraint its elements broke needs the element
    // set this operation's input declares for that member; where the schema declares none,
    // the framework's per-element clause stands and there is nothing to restate.
    let groups_an_element = violations.iter().any(|violation| {
        list_of_element(&violation.path)
            .is_some_and(|collection| element_constraint_set(&input_schemas, collection).is_some())
    });
    if !quoted_a_collection && !groups_an_element {
        return None;
    }
    let refused = aws_validation_refusal_over_elements_quoting_withholding(
        &Refusal::Invalid(violations.clone()),
        &input_schemas,
        as_this_service_quotes_it,
        // The list the request carried, at the member path the clause is stated at — and
        // nothing at all for a member this service does not disclose the value of, which is
        // the same rule the value half of every other clause follows.
        |member| {
            (!super::sensitive_members::withholds_value(member))
                .then(|| submitted_lists.get(member).cloned())
                .flatten()
        },
        super::sensitive_members::withholds_value,
    )?;
    Some(protocol_error_response_with(
        super::management_events::JSON_ENVELOPE,
        ::aws_smithy_schema_server::ProtocolError::Invalid(violations),
        Some(refused),
    ))
}
