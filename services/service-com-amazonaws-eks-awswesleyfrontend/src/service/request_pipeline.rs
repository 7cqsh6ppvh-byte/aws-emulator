// SPDX-License-Identifier: CC0-1.0

//! What this service does with a request BEFORE a handler runs, in the order it does it:
//! the IAM authorization decision, then the pre-dispatch contracts, then the modelled
//! operation the routing key names.
//!
//! The order is the one AWS keeps. A request is authorized at the IAM layer first
//! ([`super::authorization`]) — a caller that may not perform the action is refused
//! `AccessDeniedException` whatever else is wrong with the request, and nothing it asked
//! for is read or written — and only then does the service judge the request itself: the
//! tag contract and the precedence layer, each of which answers a request its own way
//! (see [`super::tag_contract`] and [`super::precedence`]). A request neither claims is
//! served by the generated operation exactly as it always was.
//!
//! It is ONE [`ErasedOperation`] rather than three decisions in
//! [`smithy_server_runtime::Service::override_operation`], because that seam is handed no
//! request context: the authorization decision needs the credential store the context
//! carries ([`smithy_server_runtime::OperationContext::credential_store`]), which is
//! reachable only once the claimed operation RUNS. So the seam claims this layer for every
//! request the routing table serves and this layer takes the decision and then hands the
//! request on — so the layers below keep answering exactly what they answered before, for
//! every caller.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext, Refused,
    ServerHttpProtocol, Service,
};

use crate::ops::types::{AccessDeniedException, SCHEMA_ACCESS_DENIED_EXCEPTION};

use super::{precedence, tag_contract};

/// The error code the model pins on `AccessDeniedException`, which is also its shape name.
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// The status the model pins on `AccessDeniedException`: `@httpError 403`
/// (`smithy_query(query="operation",operation="RegisterCluster",…)`).
const ACCESS_DENIED_STATUS: u16 = 403;

/// The pre-dispatch sequence of this service, holding the layers it runs in order.
///
/// Holds the shared engine, because the authorization decision is made from the IAM and STS
/// stores of that engine, and the two contract answerers, because
/// [`ErasedOperation::run`] hands the request to whichever of them claims it and each must
/// be a borrow that outlives the call.
pub struct RequestPipeline<Eng> {
    engine: Arc<Eng>,
    /// Answers a `TagResource` / `UntagResource` request the model's own tag contract
    /// refuses, in the error channel those two operations declare (see
    /// [`tag_contract`]).
    refused_tag_request: tag_contract::RefusedTagRequest,
    /// Answers a request whose own addressing, authorization or cluster its operation
    /// judges BEFORE the body — the `@httpLabel` cluster name, the pass-role
    /// authorization of a role it hands Amazon EKS, the page size it asks for, a value
    /// this API does not define, or the cluster it is addressed to (see
    /// [`precedence`]).
    precedence_first: precedence::PrecedenceFirst<Eng>,
}

impl<Eng: Send + Sync + 'static> RequestPipeline<Eng> {
    /// Build the sequence from the shared engine — the same one every operation of this
    /// service is constructed from, never a store of its own.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            refused_tag_request: tag_contract::RefusedTagRequest::new(),
            precedence_first: precedence::PrecedenceFirst::new(Arc::clone(&engine)),
            engine,
        }
    }

    /// The authorization refusal this request earns, or `None` when IAM permits it (and for
    /// every operation and caller the gate does not decide — see
    /// [`super::authorization`]).
    ///
    /// The decision is taken on the request alone, BEFORE the body is bound to the
    /// operation's input shapes: a request whose resource is named in a body this service
    /// cannot bind names no resource at all, which is a refusal rather than a decision
    /// skipped (see [`super::authorization::JudgedResource`]).
    fn authorization_refusal(
        &self,
        key: &str,
        body: &dyn ServerHttpProtocol,
        req: &RtRequest,
        ctx: &OperationContext<'_>,
        definition: &dyn ErasedServiceDefinition,
    ) -> Option<RtResponse> {
        // A resource ARN names a resource of one Region, so it is built in the Region the
        // request is signed for — the same key every handler reads.
        let region = crate::state::request_region(ctx.parts());
        let judged = super::authorization::judged_resource(key, body, req, &region)?;
        let denied = super::authorization::authorize(&*self.engine, ctx, key, &judged).err()?;
        Some(access_denied_response(definition, req, &denied))
    }

    /// Which pre-dispatch contract claims this request, or `None` when none does and the
    /// modelled operation serves it.
    ///
    /// The ORDER is the one this sequence keeps, and it is stated here once: the contract
    /// that rewords a refusal of a named operation, then the precedence layer.
    fn contract<'pipeline>(
        &'pipeline self,
        key: &str,
        body: &dyn ServerHttpProtocol,
        req: &RtRequest,
    ) -> Option<&'pipeline dyn ErasedOperation> {
        // A tag request the model's own tag contract refuses is claimed so that the
        // refusal is stated in the error code the CALLED operation declares (see
        // [`tag_contract`]).
        if tag_contract::refusal_for(key, body, req).is_some() {
            return Some(&self.refused_tag_request as &dyn ErasedOperation);
        }
        // A request sent to an operation that answers its own addressing (the
        // `@httpLabel` cluster name, the page size), the pass-role authorization of a
        // role it hands Amazon EKS, a value this API does not define, or the cluster it
        // is addressed to BEFORE it judges the body (see [`precedence`]) — including the
        // add-on `resolveConflicts` refusal, which that layer answers after the cluster
        // (see [`super::resolve_conflicts_contract`]).
        if precedence::has_a_question(key, body, req) {
            return Some(&self.precedence_first as &dyn ErasedOperation);
        }
        None
    }
}

impl<Eng: Send + Sync + 'static> std::fmt::Debug for RequestPipeline<Eng> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestPipeline").finish_non_exhaustive()
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for RequestPipeline<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // WHETHER THIS REQUEST ONLY REPORTS, which decides whether it answers from
            // the SETTLED record. Every asynchronous move of this service is owed at an
            // instant stored on the record, and this emulator compresses the minutes
            // Amazon EKS takes into one span — far shorter than the interval any client
            // polls at — so a read that answers "not yet" for a move the clock already
            // owes costs a polling client a whole poll interval per transition. A
            // reporting call waits the remainder of that span out instead and
            // materialises what is then due (see [`crate::state::settle_owed_moves`],
            // taken below on the request this layer serves), which is why the first read
            // FOLLOWING an accepting call observes the move the call started.
            //
            // A request that MUTATES does not wait: the accepting call's own response
            // reports the transient status the model requires of it, and every state
            // gate this service judges a mutation by still sees the transient record a
            // caller acting straight after that call left behind.
            //
            // The service's model-derived half is read inside this block and not held
            // past it, for the reason the dispatch block below states.
            let settles = {
                let definition = svc.definition();
                definition
                    .protocol()
                    .routing_key(req)
                    .ok()
                    .and_then(|key| reports_only(key, req).then(|| waits_for(key)))
            };

            // The service's model-derived half is read inside this block and not held past
            // it: `&dyn ErasedServiceDefinition` is not `Sync`, and the future returned
            // here is `Send`. Only the operation this layer hands the request to — which is
            // `Send + Sync` — crosses the await below.
            let served = {
                let definition = svc.definition();
                let protocol = definition.protocol();
                // The body is read with the codec dispatch reads one with (see
                // [`crate::service::body_codec`]).
                let body = super::body_codec(svc, definition);
                match protocol.routing_key(req).ok() {
                    // A request that names no operation of this service — but a
                    // request whose method and path DO name one and whose query
                    // string omits a parameter that operation requires resolves no
                    // routing key either, because a required query binding is part
                    // of the route: that one is this operation's own request, so it
                    // is answered with the parameter refusal it earns rather than
                    // with the answer a request naming no operation gets (see
                    // [`super::required_query_contract`]).
                    None => Ok(super::required_query_contract::refusal_response(
                        definition, body, req,
                    )
                    .unwrap_or_else(|| definition.routing_error_response(req))),
                    Some(key) => {
                        match self.authorization_refusal(key, body, req, ctx, definition) {
                            Some(response) => Ok(response),
                            None => match self
                                .contract(key, body, req)
                                .or_else(|| definition.routing_table().get(key))
                            {
                                Some(operation) => Err(operation),
                                None => Ok(definition.routing_error_response(req)),
                            },
                        }
                    }
                }
            };
            match served {
                Ok(response) => response,
                Err(operation) => {
                    // The settlement above, taken only for a request this layer is
                    // about to SERVE: a request it refused — unauthorized, naming no
                    // operation, or answered by a pre-dispatch contract — reads
                    // nothing, so there is nothing for it to settle and nothing for
                    // it to wait on.
                    if let Some(waits_for) = settles {
                        crate::state::settle_owed_moves(&*self.engine, waits_for).await;
                    }
                    operation.run(svc, req, ctx).await
                }
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", so this layer
        // cannot weaken the schemes the model declares for it.
        None
    }
}

/// The operations of this service that only REPORT and that the model does NOT bind
/// to `GET`.
///
/// Whether a request waits out the moves this service's clock owes
/// ([`crate::state::settle_owed_moves`]) is decided by what its operation DOES, not
/// by its name: every reporting operation of this API is bound to `GET`
/// (`smithy_query(query="digest",
/// model_path="services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json")`
/// lists every operation's http binding), so the method decides — except these two,
/// which carry a request body and are therefore bound to `POST` while still only
/// reporting: `DescribeIdentityProviderConfig`
/// (`POST /clusters/{clusterName}/identity-provider-configs/describe`) and
/// `ListInsights` (`POST /clusters/{clusterName}/insights`).
const REPORTING_OPERATIONS_OUTSIDE_GET: &[&str] =
    &["DescribeIdentityProviderConfig", "ListInsights"];

/// Whether the request named by the routing key `key` only REPORTS — see
/// [`REPORTING_OPERATIONS_OUTSIDE_GET`].
fn reports_only(key: &str, req: &RtRequest) -> bool {
    req.method().eq_ignore_ascii_case("GET")
        || REPORTING_OPERATIONS_OUTSIDE_GET.contains(&key)
}

/// The operations that report a CLUSTER's own record, and whose answer therefore CARRIES the
/// status a cluster takes while an update runs on it.
///
/// Amazon EKS states that status as one its clients read — `UpdateClusterConfig`: "Cluster
/// updates are asynchronous... During an update, the cluster status moves to UPDATING... When
/// the update is complete... the cluster status moves to Active" — so these reads answer the
/// record as it stands rather than waiting an update's completion out
/// ([`crate::state::WaitsFor`]). Every other reporting call still waits, including
/// `DescribeUpdate` and `ListUpdates`, which report the update's own progress, and the reads
/// of the resources an update's completion writes.
const CLUSTER_STATUS_REPORTS: &[&str] = &["DescribeCluster", "ListClusters"];

/// Which of the moves this service's clock owes the request named by `key` waits out.
fn waits_for(key: &str) -> crate::state::WaitsFor {
    if CLUSTER_STATUS_REPORTS.contains(&key) {
        crate::state::WaitsFor::EveryMoveButAClusterUpdate
    } else {
        crate::state::WaitsFor::EveryOwedMove
    }
}

/// The authorization refusal as a response in this service's own protocol envelope,
/// serialized through the same protocol call the framework's error tail makes — the same
/// rendering [`precedence`] gives the pass-role denial, so a refusal worded here and one
/// worded there are indistinguishable on the wire.
///
/// FAIL CLOSED: where the modelled envelope cannot be rendered at all, the same code and
/// message are answered through the service's framework-refusal envelope instead, so a
/// denied request can never fall through to a handler.
fn access_denied_response(
    definition: &dyn ErasedServiceDefinition,
    req: &RtRequest,
    denied: &AccessDeniedException,
) -> RtResponse {
    let message = denied.message.clone().unwrap_or_default();
    definition
        .protocol()
        .serialize_error(
            denied,
            &SCHEMA_ACCESS_DENIED_EXCEPTION,
            ACCESS_DENIED_EXCEPTION,
            ACCESS_DENIED_STATUS,
        )
        .ok()
        .unwrap_or_else(|| {
            definition.refusal_response(
                ProtocolError::Invalid(Vec::new()),
                Some(Refused {
                    code: ACCESS_DENIED_EXCEPTION.to_string(),
                    message,
                }),
                req,
            )
        })
}
