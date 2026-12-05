// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-ssmguiconnect-ssmguiconnect` service: how it claims requests and how it words the
//! failures the framework hands back.
//!
//! EDIT THIS FILE. It is emitted once with working defaults and is never
//! regenerated, so a choice made here survives adding another service or
//! re-running the generator.
//!
//! `EmulatedService` is what the router mounts (`EmulatedService::new(engine)`).
//! It wraps the generated [`ServiceDefinition`], which carries the model-derived half
//! of this service — its identity, its wire protocol, and its operation routing
//! table — built from the Smithy model at compile time. You do not edit the
//! entry; you edit the behavioral seams below.
//!
//! Five opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. The default returns `None`, so every request resolves through the
//!   generated routing table. Return `Some(op)` to route one yourself.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. The default returns `None`, keeping the framework's
//!   wording. See the inline note on that method for how to reword.
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! ## Naming the request a response answers
//!
//! Every response this service sends names the request it answered, in BOTH places this
//! service's envelope states that id: the response header this protocol reports it in
//! (`x-amzn-RequestId`, the header the model's own CORS configuration exposes), on a
//! success and on a failure alike, and the `requestId` member of an error BODY, beside the
//! `message` — one id in both. It is a property of the RESPONSE, not of any modelled
//! shape: no output or error shape of this model declares it, so no handler can set it,
//! and the framework's restJson1 renderers write neither.
//!
//! That rule is not stated here: `service_common::query_error_envelope` owns it for every
//! emulated service, and this file only chooses the report this service's envelope takes
//! (the header on every response, plus the error body's own member) and wires it at the
//! two layers every response of this service passes through:
//!
//! * [`RequestIdReportedOperation`] carrying that report, the wrapper
//!   [`Service::override_operation`] hands the router in place of each modelled operation
//!   (inside [`AuditedCall`], see below), covers everything an operation answers — a
//!   success, a modelled error, and a constraint refusal raised while that operation was
//!   being served;
//! * [`RequestIdEnvelopeDefinition::header_and_error_member`], the definition wrapper
//!   [`Service::definition`] hands back, covers a response NO operation produced: a
//!   routing failure, a transport failure detected up front, and a pre-dispatch
//!   authentication refusal.
//!
//! Nothing else about a response changes: the status, the error code, the `message`, the
//! other headers and the modelled body of a success stay as the renderer wrote them.
//!
//! ## The access record a call leaves
//!
//! Every call of a modelled operation leaves exactly one structured access record, so a
//! reader of the emulator's log can attribute it ([`crate::state::audit`]). An operation
//! records the outcome of the branch it returns from; a call answered with none of those
//! branches running is recorded by the layer that ANSWERED it, and this file wires that at
//! the same two layers the report above is wired at, because they are the two layers a
//! response of this service can come from:
//!
//! * [`AuditedCall`], the wrapper [`Service::override_operation`] hands the router around
//!   that report, covers a call the operation was SERVED for — including a request the
//!   framework refused against the model's own constraints before any handler ran;
//! * [`AuditedRefusal`], inside the definition [`Service::definition`] hands back, covers
//!   the call that layer answers with no operation served at all: the pre-dispatch
//!   authentication refusal, and the browser request from another site refused with it.
//!
//! So which LAYER answered a call cannot decide whether that call is attributable.

use service_common::query_error_envelope::{
    with_request_id_header_and_error_member, RequestIdEnvelopeDefinition,
    RequestIdReportedOperation,
};
use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext,
    OperationRoutingTable, Refusal, Refused, ServerHttpProtocol, Service, ServiceIdentity,
    WireProtocol,
};
use std::sync::Arc;

/// The `com-amazonaws-ssmguiconnect-ssmguiconnect` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, with its framework-level error renderers wrapped so a
    /// response no operation produced still names the request it answers, and so the call
    /// this layer answers ahead of every operation still leaves its access record.
    entry: RequestIdEnvelopeDefinition<AuditedRefusal<crate::ServiceDefinition<Eng>>>,
    /// Serves every modelled operation AUDITED, and inside that so each response names
    /// the request it answers. Held, not built per request: `override_operation` returns a
    /// reference to it.
    served: AuditedCall<RequestIdReportedOperation>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: RequestIdEnvelopeDefinition::header_and_error_member(AuditedRefusal::new(
                crate::ServiceDefinition::new(engine),
            )),
            served: AuditedCall::new(RequestIdReportedOperation::new(
                with_request_id_header_and_error_member,
            )),
        }
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry: what
        // is handed back is the shared `RequestIdEnvelopeDefinition`, which reads
        // identity, protocol and the routing table straight off that entry and adds the
        // request-id header and error-body member to the error renderers, over
        // [`AuditedRefusal`], which leaves the access record for the call this layer
        // answers with no operation served (see the module docs).
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => false,
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Return `Some(op)` to serve a request the model's routing key cannot name
        // correctly; `None` (the default) lets the generated routing table resolve
        // it. `req` is the whole request, so a decision that depends on the body —
        // the `Action` form field on a query protocol, say — is reachable here.
        //
        // NOT a re-route: every request is served by the operation this service's own
        // routing table names for it, through the shared `RequestIdReportedOperation`
        // carrying this service's report — the one place every operation's response
        // passes, so no operation can answer without naming the request it answered. A
        // request the table does not answer declines
        // here exactly as it would there, leaving the router's routing-error path
        // unchanged.
        self.entry
            .routes(req)
            .then_some(&self.served as &dyn ErasedOperation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        //
        // SSM GuiConnect does not state a constraint violation in the framework's
        // aggregated `N validation error(s) detected: …` envelope: it answers ONE
        // sentence naming the member path and the bound it broke, and it does not echo
        // the offending value. `crate::state::constraint_message` builds that sentence
        // (and is `None` for a refusal this service words the framework's way, which
        // keeps the default wording). The code travels with it: `ValidationException`
        // is both this service's modeled 400 and what the framework picks on
        // restJson1, so a client branching on the code is unaffected.
        //
        // The call this refuses still leaves its access record: it reached no handler
        // branch, so the record for it is the one [`AuditedCall`] leaves for the call it
        // served (see the module docs). A refusal this service declines to reword is
        // recorded all the same, by whichever of the two layers answered it: an
        // authentication refusal is answered ahead of every operation, where
        // [`AuditedRefusal`] records it.
        match refusal {
            Refusal::Invalid(violations) => {
                crate::state::constraint_message(violations).map(|message| Refused {
                    code: "ValidationException".to_string(),
                    message,
                })
            }
            // An authentication refusal is not this service's to reword.
            _ => None,
        }
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501) through the shared
        // `RequestIdEnvelopeDefinition`, which names the request that failure answers.
        // Return `Some(resp)` to word that routing failure in your own envelope instead.
        let _ = req;
        None
    }

    fn override_framework_error(
        &self,
        error: &aws_smithy_schema_server::ProtocolError,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this on a transport-level failure it detects up front —
        // before (or instead of) naming an operation — such as a malformed
        // `aws-chunked` body. Returning `None` keeps the entry's protocol-correct
        // rendering. Return `Some(resp)` to reword that failure in your own
        // envelope. The error is borrowed, so the default renderer can still
        // consume it on `None`.
        let _ = error;
        None
    }
}

/// Serves a modelled operation of this service AUDITED: the call leaves exactly one
/// structured access record whatever layer answered it.
///
/// The record is a property of SERVING a call rather than of a handler branch. Every
/// branch an operation returns from records its own outcome (`crate::state::audit`), but a
/// request the framework refuses against the model's own constraints BEFORE any handler
/// runs — a member outside a declared bound or pattern, an absent `@required` member, a
/// body that does not deserialize — is answered with none of those branches running, and a
/// refusal nothing recorded is a call nobody can attribute. So the record is wired at the
/// one layer every response of a modelled operation passes through: this wrapper, which
/// serves the call through `crate::state::audited_call` and leaves the record for it when
/// no branch did.
///
/// It stores no operation of its own and makes no routing decision: the call is served by
/// the operation it wraps, so the framework still owns the whole deserialize -> validate
/// -> handle -> serialize sequence and every status, code, message and body it answers
/// with.
struct AuditedCall<O> {
    /// The operation this wrapper serves the call through — for this service the shared
    /// wrapper that names the request each response answers, which in turn delegates to
    /// the operation the generated routing table names for the request.
    inner: O,
}

impl<O: ErasedOperation> AuditedCall<O> {
    /// Serve `inner` audited.
    fn new(inner: O) -> Self {
        Self { inner }
    }
}

impl<O: ErasedOperation> ErasedOperation for AuditedCall<O> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r aws_smithy_runtime_api::http::Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            let served = self.inner.run(svc, req, ctx);
            match operation_named(svc.definition(), req) {
                Some(operation) => crate::state::audited_call(operation, ctx, served).await,
                // No modelled operation to attribute a record to, which is a request this
                // service's routing table does not answer: served exactly as it would have
                // been without this wrapper, leaving that routing failure where it was.
                None => served.await,
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The wrapped operation's own schemes: wrapping a call to audit it must not change
        // which schemes sign it.
        self.inner.auth_schemes()
    }
}

/// The modelled operation this service's own routing table names for `req`, by the name
/// the model gives it — the name an audit record attributes the call to, which is the name
/// a handler of that operation records its own outcome under (`Operation::NAME`).
///
/// Read from the service's own generated routing key, in the protocol the request is
/// SERVED in — the same reading the router dispatched on — so no operation name is restated
/// here and a request the table does not answer resolves to `None`. Taken as the
/// definition rather than the service, so the layer AHEAD of every operation
/// ([`AuditedRefusal`]) names the call it answers exactly as the layer that serves one
/// does.
fn operation_named<'r>(
    definition: &dyn ErasedServiceDefinition,
    req: &'r aws_smithy_runtime_api::http::Request,
) -> Option<&'r str> {
    definition.wire_protocol(req).protocol().routing_key(req).ok()
}

/// The generated entry with the call the layer AHEAD of every operation answers left
/// AUDITED: a request this service's front door refused before the operation it named was
/// run at all.
///
/// The router resolves the operation, then refuses a request whose caller the emulator
/// will not authenticate — and a browser request from another site, refused in the same
/// branch — by rendering that refusal through this definition, with the operation never
/// run. Such a call is therefore answered with none of the branches that record an outcome
/// reached and without [`AuditedCall`] serving it, so this is the one layer that can leave
/// its record ([`crate::state::audit_answered_before_dispatch`]); a refusal nothing
/// recorded is a call nobody can attribute, and for the two state-changing operations the
/// attempt would leave no trace at all.
///
/// Nothing about the response changes: the status, the error code and the message are
/// whatever the wrapped definition rendered, and the record carries the outcome that
/// status names. Every other method is the wrapped definition's own — nothing
/// model-derived is restated here.
struct AuditedRefusal<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> AuditedRefusal<D> {
    /// Wrap `inner`, auditing the refusal it renders ahead of every operation.
    fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for AuditedRefusal<D> {
    fn identity(&self) -> &ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> aws_smithy_runtime_api::http::Response {
        // A request that named no modelled operation is attributable to none, which is the
        // routing failure [`AuditedCall`] leaves where it was for the same reason.
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(
        &self,
        error: aws_smithy_schema_server::ProtocolError,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> aws_smithy_runtime_api::http::Response {
        // A transport-level failure the orchestrator detects up front is answered before
        // the request's operation is named at all, so it is attributable to none either.
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: aws_smithy_schema_server::ProtocolError,
        chosen: Option<Refused>,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> aws_smithy_runtime_api::http::Response {
        let answered = self.inner.refusal_response(error, chosen, req);
        if let Some(operation) = operation_named(&self.inner, req) {
            crate::state::audit_answered_before_dispatch(
                self.inner.identity().signing_name(),
                operation,
                req,
                answered.status().as_u16(),
            );
        }
        // A request that names no modelled operation is attributable to none, exactly as
        // in the two renderers above; the router reaches this one only for a request whose
        // operation it has already resolved, so there is no call left unrecorded here.
        answered
    }

    fn wire_protocol(&self, req: &aws_smithy_runtime_api::http::Request) -> WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}
