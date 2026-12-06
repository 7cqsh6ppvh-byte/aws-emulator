// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-scheduler-awschronosservice` service: how it claims requests and how it words the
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
//!   generated routing table. Return `Some(op)` to route one yourself. Taken here
//!   twice: every modelled operation is served through this service's own table of
//!   wrapped operations, and a request that left out a `@required` query-bound member is
//!   handed to the operation whose route it addressed ([`required_query_route`]).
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
//! ## This service's edited seam: how a broken constraint is stated
//!
//! EventBridge Scheduler words a constraint refusal FROM THE REQUEST — the member path, the
//! value as submitted, and the requirement as the service itself states it (a `@pattern`
//! without the `^` / `$` anchors a model spells the whole-string match with, an enum value
//! set as this service's own validator lists it). Two parts of that sentence the framework
//! cannot produce on its own, and both need the REQUEST:
//!
//! - the value a clause echoes. The framework's constraint walk stores a long one ELIDED (a
//!   256-byte prefix plus `... [<n> bytes]`, a marker AWS never emits) and a COLLECTION as a
//!   summary of its size (`<n> items`, text no caller sent), because a clause interpolates
//!   whatever is stored and a caller controls the length;
//! - the LIST a clause is stated at when one of its ELEMENTS broke a constraint: the walk
//!   reports such a violation at the element, where AWS reports it at the list and quotes the
//!   whole list, which no violation carries.
//!
//! Neither is recoverable from the violations alone, which is all
//! [`Service::override_refusal`] is ever handed.
//!
//! A third part is not about the value but about WHICH constraints were evaluated: the
//! framework's walk compiles a `@pattern` with an engine that has no look-around and treats
//! one it cannot compile as satisfied, so a member declaring such an expression is held to
//! its bounds alone. That expression is applied over the same request
//! ([`crate::state::unapplied_source_violations`]) and its clause is stated TOGETHER with the
//! ones the walk found, so one member's every constraint is accounted for in one counted
//! refusal.
//!
//! A fourth part is the ORDER two clauses about ONE member are stated in, which this service
//! records per position rather than per constraint class ([`clause_order`]): the operation
//! whose request was refused is known here and nowhere further down, so the sequence is
//! settled on this seam, over the violations, before any clause is worded.
//!
//! [`StatedPerOperation`] is where they come from: each modelled operation is served wrapped
//! in it, the wrapper asks `service_common::validation` for the framework's OWN violations
//! against that operation's input schema — with how a clause may state each value, and the
//! lists the request carried — and [`validation`] turns them into the sentence.
//! `override_refusal` states a refusal that reaches the centralized walk anyway through that
//! same module, so the wording lives in ONE place.
//!
//! The refusals a HANDLER words — a schedule that is not there, a group being deleted, an
//! expression that is not a schedule — are not here: they are built by the shared helpers in
//! [`crate::state`] so every operation states them one way.
//!
//! ## And WHICH member of the body carries it
//!
//! The sentence is only half of the answer: a modelled error of this `restJson1` service
//! carries its text under the member its model declares, `Message`, while the framework's own
//! pre-handler renderer writes it into the synthetic member `message`. [`error_detail`] states
//! that one fact, and [`StatedPerOperation`] applies it to every response it answers with, so
//! a refusal and a handler's error report their text in the SAME member.

mod clause_order;
mod error_detail;
mod required_query_route;
pub(crate) mod validation;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, Operation, OperationContext, OperationRoutingTable, Refusal,
    Refused, ServerHttpProtocol, Service, Violation,
};
use std::sync::Arc;

/// The `com-amazonaws-scheduler-awschronosservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// The same modelled operations the generated table holds, each wrapped in
    /// [`StatedPerOperation`] so a refused request is worded the way this service words it.
    /// Keyed by the routing key the protocol resolves — the key the generated table uses —
    /// and built from the SAME shared engine, so a wrapped operation reads and writes the
    /// one store.
    stated: OperationRoutingTable,
}

/// Wire one `crate::ops::<module>::<Operation>` per line into `table`, each wrapped in
/// [`StatedPerOperation`] and keyed by its operation shape name — the routing key
/// `ServerHttpProtocol::routing_key` resolves and the generated table is keyed by.
macro_rules! wrap_operations {
    ($table:expr, $engine:expr, $($module:ident :: $operation:ident),+ $(,)?) => {
        $(
            $table.add_operation(
                stringify!($operation),
                ::std::boxed::Box::new(StatedPerOperation::new(
                    crate::ops::$module::$operation::new(::std::sync::Arc::clone(&$engine)),
                )) as ::std::boxed::Box<dyn ErasedOperation>,
            );
        )+
    };
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        let mut stated = OperationRoutingTable::new();
        // EVERY modelled operation (12 of them, one per file in `src/ops/`), because the
        // rule is the service's and not one operation's: an operation whose input declares
        // no constraint simply never has a violation to state, which the wrapper reads off
        // that operation's own input schema. An operation added later is added here as
        // well, or it answers a refusal in the framework's wording rather than this
        // service's; `tests` below fails when one is missing.
        wrap_operations!(
            stated,
            engine,
            create_schedule::CreateSchedule,
            create_schedule_group::CreateScheduleGroup,
            delete_schedule::DeleteSchedule,
            delete_schedule_group::DeleteScheduleGroup,
            get_schedule::GetSchedule,
            get_schedule_group::GetScheduleGroup,
            list_schedule_groups::ListScheduleGroups,
            list_schedules::ListSchedules,
            list_tags_for_resource::ListTagsForResource,
            tag_resource::TagResource,
            untag_resource::UntagResource,
            update_schedule::UpdateSchedule,
        );
        Self {
            entry: crate::ServiceDefinition::new(Arc::clone(&engine)),
            stated,
        }
    }
}

/// One modelled operation, served so that a refused request is stated the way this service
/// states it: the value as submitted rather than the framework's elided rendering.
///
/// Nothing else is re-implemented. A request this wrapper does not refuse is handed to the
/// generated [`ErasedOperation::run`], which owns deserialize -> validate -> handle ->
/// serialize, telemetry and every modelled error. The violations come from the framework's
/// own machinery ([`stated_refusal`]), so this cannot refuse a request the framework's own
/// walk would accept, nor accept one it would refuse. The cost is that a request this
/// wrapper does not refuse is read twice, once here and once in the operation's own
/// sequence, because the framework hands no already-built input to an operation. The
/// structurally right place for the collecting half is the frozen crate — handing a handler,
/// or `override_refusal`, the input it already built — which
/// `services/common/src/validation.rs` records as the core seam this re-read exists only
/// until.
struct StatedPerOperation<O> {
    operation: O,
}

impl<O> StatedPerOperation<O> {
    /// Wrap one operation, already constructed from the shared engine.
    fn new(operation: O) -> Self {
        Self { operation }
    }
}

/// The member POSITIONS the collecting walk may visit while rendering the value a clause
/// quotes, stated by this service rather than taken from the shared walk's own default.
///
/// A COLLECTION renders only when every one of its children was walked, so the ceiling has
/// to cover the largest collection this MODEL admits: `TagList`, `TagKeyList` and
/// `SageMakerPipelineParameterList` each declare `@length max 200`
/// (`smithy_query(query="shape", shape="com.amazonaws.scheduler#TagList")`), and their
/// richest element (`Tag`, `SageMakerPipelineParameter`) declares two members — so a request
/// carrying ONE element past that maximum occupies `201 * (1 + 2) + 1` = 604 positions.
/// Rounded up to leave room for the other members of the same request. A model constant, not
/// a request-sized one: past it the shared walk keeps the framework's own count summary,
/// which is the fail-safe direction.
const MAX_RENDERED_POSITIONS: usize = 1024;

/// This service's answer to every modelled constraint `req` breaks, for the operation `O`:
/// the violations the framework's own walk finds, the ones whose expression that walk cannot
/// apply, and the wording [`validation`] gives them. `None` when the request breaks none —
/// and for a failure that is NOT a refusal (a body the codec cannot read at all, a member of
/// the wrong type), which the framework's own walk answers in its own envelope.
///
/// The collecting half is the tree's shared one,
/// `service_common::validation::refusing_violations_with_mapped_echoes_over`: ONE read of the
/// request yields the framework's own violations (the protocol's deserializer for an absent
/// `@required` member, `constraints::validate` over the built input), how a clause can state
/// the value each is about, and every list of scalars the request carried. Nothing is
/// re-checked here, and no second copy of that walk lives in this crate.
///
/// The echo is what the clause's value half is restored FROM, through the two shared
/// restoring rules: the framework's walk stores a COLLECTION as a count summary of its size
/// (`<n> items`, text no caller sent) and ELIDES a long scalar behind a marker naming its
/// byte count, and AWS quotes the value the member held either way. Each rule touches only
/// its own clause, so the two compose rather than overlap.
///
/// ONE member's every constraint is accounted for on this one pass, which is what makes the
/// count a message states the count of what the request actually broke: a `@pattern` the
/// walk DECLARES and cannot compile is applied over the same request
/// ([`crate::state::unapplied_source_violations`]) and stated together with the clauses the
/// walk did find (`service_common::unapplied_patterns::stated_together_keeping_clause_order`),
/// which places the members as the operation's input shape declares them and leaves the
/// clauses about ONE member as they were collected. The sequence of two clauses about one
/// member is then this service's own recorded one ([`clause_order`]), which is the collected
/// order — the bound requirement before the expression requirement — for every position but
/// the ones recorded the other way round. A later layer could not account for the expression
/// at all: the bound alone has already refused such a request, so the clause about the
/// expression would never be reached.
fn stated_refusal<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let (refused, lists) =
        service_common::validation::refusing_violations_with_mapped_echoes_over::<O>(
            protocol,
            req,
            MAX_RENDERED_POSITIONS,
        );
    let walked: Vec<Violation> = refused
        .into_iter()
        .map(|(violation, echo)| {
            let quoted = service_common::validation_message::quoting_the_submitted_collection(
                violation,
                echo.clone(),
            );
            service_common::validation_message::quoting_the_whole_submitted_value(quoted, &echo)
        })
        .collect();
    let collected = service_common::unapplied_patterns::stated_together_keeping_clause_order(
        O::INPUT_SCHEMA,
        walked,
        crate::state::unapplied_source_violations::<O>(protocol, req),
    );
    let violations = clause_order::in_recorded_clause_order(O::NAME, collected);
    let stated = validation::refusal(&violations, Some(O::INPUT_SCHEMA), &lists)?;
    Some((violations, stated))
}

impl<O> ErasedOperation for StatedPerOperation<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The definition is read, used and dropped inside each statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused = stated_refusal::<O>(svc.definition().protocol(), req);
            // Rendered in its OWN statement, for the reason the read above gives: the
            // definition is not `Sync`, so it may not be alive at the await below.
            let rendered = refused.map(|(violations, stated)| {
                svc.definition()
                    .refusal_response(ProtocolError::Invalid(violations), Some(stated), req)
            });
            // EVERY answer this wrapper gives passes through the member rule, not only the
            // refusal rendered just above: the framework's own walk refuses a request this
            // collector cannot see in that same synthetic envelope, while a modelled error a
            // handler serialized already carries the modelled member and is left untouched.
            let answered = match rendered {
                Some(resp) => resp,
                None => self.operation.run(svc, req, ctx).await,
            };
            error_detail::with_modelled_message_member(answered)
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry.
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
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // and the operation it names is the one served — wrapped in `StatedPerOperation` so
        // a refused request is worded the way this service words it. A key the model does
        // not name resolves to `None` here exactly as it does in the generated table, so
        // the router's routing-error path is unchanged — except for the ONE class of
        // request whose route the framework withholds although this model binds it to
        // exactly one operation: one leaving out a `@required` query-bound member, which is
        // that operation's request and is refused as such ([`required_query_route`]).
        match self.entry.protocol().routing_key(req) {
            Ok(key) => self.stated.get(key),
            Err(_) => required_query_route::addressed_operation(&self.stated, req),
        }
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent required
        // member, or a value outside a declared bound) to let this service reword it. It is
        // handed the violations ALONE — no request — so it cannot echo the value the caller
        // submitted (the walk stores it elided); `StatedPerOperation` answers a modelled
        // operation's refusals before this walk is reached, with the request in hand. A
        // refusal that gets here anyway is still stated by this service, through the SAME
        // module, so the wording cannot differ between the two paths — it just has only the
        // violations to state from.
        //
        // An authentication refusal (HTTP 403) is not an input-constraint failure and keeps
        // the framework's wording.
        match refusal {
            Refusal::Invalid(violations) => {
                // An EMPTY collection is the one value this layer can still quote without
                // the request: the walk's own summary states the size, and a size of zero
                // determines the collection completely (`[]` / `{}`). Every other summary
                // needs the request's own elements and keeps the framework's text.
                let violations: Vec<Violation> = violations
                    .iter()
                    .cloned()
                    .map(
                        service_common::validation_message::quoting_an_empty_submitted_collection,
                    )
                    .collect();
                validation::refusal(&violations, None, &std::collections::HashMap::new())
            }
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
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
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

#[cfg(test)]
mod tests {
    //! The one thing about the wiring above that a wire test cannot see: that the
    //! hand-maintained `wrap_operations!` list is the WHOLE surface.

    use super::*;

    /// This service's Smithy model, as it ships beside this crate.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-scheduler-awschronosservice.json"
    );

    /// RULE applied to the whole surface: every operation the model declares is served
    /// behind [`StatedPerOperation`], under the same key the generated routing table is
    /// keyed by.
    ///
    /// The names come from the MODEL rather than from a second hand list, so an operation
    /// added to the model and not to `wrap_operations!` fails here instead of silently
    /// answering a refusal in the framework's wording — and a key spelled differently from
    /// the generated table's fails here instead of silently never being reached by
    /// `override_operation`.
    #[test]
    fn every_modelled_operation_is_served_with_this_services_refusal_wording() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");
        let operations: Vec<&str> = shapes
            .iter()
            .filter(|(_, shape)| shape["type"] == "operation")
            .filter_map(|(id, _)| id.rsplit('#').next())
            .collect();
        assert_eq!(
            operations.len(),
            12,
            "case the model's surface: expected this service's 12 operations, got \
             {operations:?}"
        );

        let service = EmulatedService::new(Arc::new(engine::InMemoryEngine::new()));
        for operation in operations {
            assert!(
                service.entry.routing_table().get(operation).is_some(),
                "case {operation}: the generated table keys an operation by its shape \
                 name; this one resolved to nothing, so the wrapper's key spelling is wrong"
            );
            assert!(
                service.stated.get(operation).is_some(),
                "case {operation}: every modelled operation is served behind \
                 StatedPerOperation; this one is missing from wrap_operations!, so it \
                 answers a refusal in the framework's wording instead of this service's"
            );
        }
    }
}
