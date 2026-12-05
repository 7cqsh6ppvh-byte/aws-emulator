// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-emrcontainers-awschicagowebservice` service: how it claims requests and how it words the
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
//!   generated routing table. This service returns the SAME operation the generated
//!   table would, wrapped so a refusal before the handler is worded the way this
//!   service words one (see below).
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
//! ## Where a boundary refusal is worded
//!
//! [`validation`] holds the WORDS of a request refused before any handler ran, and
//! [`chosen_refusal`] is the one place this service picks them: the tagging layer's sentence
//! for an unusable `resourceArn` first, then that module's for every constrained member.
//!
//! One half of a clause this service states needs the REQUEST — the collection quoted at a
//! member whose ELEMENTS broke a constraint, which no violation carries — and
//! [`Service::override_refusal`] is handed the violations alone. So every modelled operation
//! is served wrapped in [`AsThisServiceStates`], which collects the violations the
//! framework's own walk finds together with the lists the request carried and words them
//! through that same one place; `override_refusal` answers the refusals that reach the
//! framework's own walk anyway, with no collection to quote.

mod validation;

use std::collections::HashMap;
use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, Operation, OperationContext, OperationRoutingTable, Refusal,
    Refused, ServerHttpProtocol, Service, Violation,
};

/// The `com-amazonaws-emrcontainers-awschicagowebservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// The same modelled operations the generated table holds, each wrapped in
    /// [`AsThisServiceStates`] so a request refused before its handler runs is worded the
    /// way this service words one. Keyed by the routing key the protocol resolves — the key
    /// the generated table uses — and built from the SAME shared engine, so a wrapped
    /// operation reads and writes the one store.
    stated: OperationRoutingTable,
}

/// Wire one `crate::ops::<module>::<Operation>` per line into `table`, each wrapped in
/// [`AsThisServiceStates`] and keyed by its operation shape name — the routing key
/// `ServerHttpProtocol::routing_key` resolves and the generated table is keyed by.
macro_rules! wrap_operations {
    ($table:expr, $engine:expr, $($module:ident :: $operation:ident),+ $(,)?) => {
        $(
            $table.add_operation(
                stringify!($operation),
                ::std::boxed::Box::new(AsThisServiceStates::new(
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
        // EVERY operation this crate serves (one per file in `src/ops/`), because the rule
        // the wrapper applies is the SERVICE's and not one operation's: an operation whose
        // input declares no constraint simply never has a violation to word. An operation
        // added later is added here as well, or it answers a refusal in the framework's
        // wording rather than this service's.
        wrap_operations!(
            stated,
            engine,
            cancel_job_run::CancelJobRun,
            create_job_template::CreateJobTemplate,
            create_managed_endpoint::CreateManagedEndpoint,
            create_security_configuration::CreateSecurityConfiguration,
            create_virtual_cluster::CreateVirtualCluster,
            delete_job_template::DeleteJobTemplate,
            delete_managed_endpoint::DeleteManagedEndpoint,
            delete_security_configuration::DeleteSecurityConfiguration,
            delete_virtual_cluster::DeleteVirtualCluster,
            describe_job_run::DescribeJobRun,
            describe_job_template::DescribeJobTemplate,
            describe_managed_endpoint::DescribeManagedEndpoint,
            describe_security_configuration::DescribeSecurityConfiguration,
            describe_virtual_cluster::DescribeVirtualCluster,
            get_managed_endpoint_session_credentials::GetManagedEndpointSessionCredentials,
            list_job_runs::ListJobRuns,
            list_job_templates::ListJobTemplates,
            list_managed_endpoints::ListManagedEndpoints,
            list_security_configurations::ListSecurityConfigurations,
            list_tags_for_resource::ListTagsForResource,
            list_virtual_clusters::ListVirtualClusters,
            start_job_run::StartJobRun,
            tag_resource::TagResource,
            untag_resource::UntagResource,
            update_virtual_cluster::UpdateVirtualCluster,
        );
        Self {
            entry: crate::ServiceDefinition::new(engine),
            stated,
        }
    }
}

/// How this service words the refusal `refusal`, with `lists` holding the collections the
/// request carried for the one clause that quotes one — the ONE place that choice is made, so
/// a refusal the framework's own walk hands over and one the wrapper below collects cannot be
/// worded two ways.
///
/// The tagging layer comes first: the three `/tags/{resourceArn}` operations share one route
/// answered by the resource-tagging layer in front of this service, and that layer refuses a
/// resource reference it cannot act on with its OWN code and one fixed sentence — the same
/// code and sentence the handlers give a reference the constraint admits that resolves to
/// nothing ([`crate::state::resource_arn_refusal`]), so the two halves of one refusal class
/// cannot drift apart. Every other constrained member is worded by [`validation`].
fn chosen_refusal(refusal: &Refusal, lists: &HashMap<String, String>) -> Option<Refused> {
    if let Some(tagging) = crate::state::resource_arn_refusal(refusal) {
        return Some(tagging);
    }
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    validation::refusal(violations, lists)
}

/// One modelled operation, served so that a request refused BEFORE its handler runs is worded
/// the way this service words one — a constraint broken by a collection's elements stated at
/// that collection, quoting the collection the request carried.
///
/// Nothing else is re-implemented. A request this wrapper does not refuse is handed to the
/// generated [`ErasedOperation::run`], which owns deserialize -> validate -> handle ->
/// serialize, telemetry and every modelled error. The violations come from the framework's own
/// machinery ([`stated_refusal`]), so this cannot refuse a request the framework's own walk
/// would accept, nor accept one it would refuse. The cost is that a request it does not refuse
/// is read twice, once here and once in the operation's own sequence, because the framework
/// hands no already-built input to an operation.
struct AsThisServiceStates<O> {
    operation: O,
}

impl<O> AsThisServiceStates<O> {
    /// Wrap one operation, already constructed from the shared engine.
    fn new(operation: O) -> Self {
        Self { operation }
    }
}

/// This service's answer to every modelled constraint `req` breaks, for the operation `O`:
/// the violations the framework's own walk finds, and the wording [`chosen_refusal`] gives
/// them. `None` when the request breaks none — and for a failure that is NOT a refusal (a body
/// the codec cannot read at all, a member of the wrong type), which the framework's own walk
/// answers in its own envelope.
///
/// The collecting half is the tree's shared one
/// (`service_common::validation::refusing_violations_with_lists`): one read of the request
/// yields the framework's own violations (the protocol's deserializer for an absent
/// `@required` member, `constraints::validate` over the built input) plus the lists the
/// request carried — the value a clause stated AT a collection member quotes, which no
/// violation carries. Nothing is re-checked here and no second copy of that walk lives in this
/// crate.
fn stated_refusal<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let (violations, lists) =
        ::service_common::validation::refusing_violations_with_lists::<O>(protocol, req);
    let stated = chosen_refusal(&Refusal::Invalid(violations.clone()), &lists)?;
    Some((violations, stated))
}

impl<O> ErasedOperation for AsThisServiceStates<O>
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
            // The definition is read, used and dropped inside this one statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused = {
                let definition = svc.definition();
                stated_refusal::<O>(definition.protocol(), req).map(|(violations, stated)| {
                    definition.refusal_response(
                        ProtocolError::Invalid(violations),
                        Some(stated),
                        req,
                    )
                })
            };
            if let Some(answer) = refused {
                return answer;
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
        // and the operation it names is the one served — wrapped in [`AsThisServiceStates`]
        // so a request refused before its handler runs is worded the way this service words
        // one. A key the model does not name resolves to `None` here exactly as it does in
        // the generated table, so the router's routing-error path is unchanged.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.stated.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it. Returning `None` keeps the framework's default
        // wording.
        //
        // The words are [`chosen_refusal`]'s, the one place this service picks them, so a
        // refusal reaching this seam reads exactly like one [`AsThisServiceStates`] collected
        // — except for the one half this seam cannot have: no request is at hand here, so a
        // clause about a collection states no value rather than a value the caller never sent.
        chosen_refusal(refusal, &HashMap::new())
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
