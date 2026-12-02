// SPDX-License-Identifier: CC0-1.0

//! The data plane's own decision, and why it is taken in FRONT of a constraint clause.
//!
//! `PutRumEvents` is authorized against the app monitor its `Id` names: the decision needs
//! that monitor's ARN and its resource-based policy, so an `Id` that resolves to no monitor
//! of the region the request was signed for leaves nothing to establish the grant against
//! and the write is refused as an authorization failure
//! (`crate::ops::put_rum_events::PutRumEvents::write_decision`, the one place that decision
//! is taken).
//!
//! On this route that decision comes FIRST — before any clause about the members the
//! request carries. `Id` targets `AppMonitorId`, whose `@length` and `@pattern` the
//! framework's boundary walk applies in front of the handler, so without this the walk's
//! clause would answer a value that merely cannot BE a minted id, and a caller would be
//! able to tell "that id is impossible" from "that id is not yours" on an endpoint whose
//! refusal is deliberately the same either way. The two are one outcome, so they get one
//! answer: every minted id satisfies those constraints, so a value outside them resolves to
//! no monitor, exactly as a well-formed id no monitor holds does, and the decision the
//! handler would have taken is the answer the gate gives.
//!
//! Nothing here decides anything itself: the operation is asked, and its answer is
//! serialized through the SAME protocol a handler-returned error of that shape goes
//! through, so a denial taken here and one taken in the handler are indistinguishable on
//! the wire. A request the decision ALLOWS is handed back to the caller of this module,
//! which states the constraint refusal it was already going to state.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{Operation, OperationContext, Service};

use crate::ops::put_rum_events::PutRumEvents;

/// The answer to a refused data-plane write, or `None` when `req` is not one of this route's
/// requests or is one the decision allows.
///
/// WHICH operation this is about is the model's answer, not a spelling: the request's routing
/// key is compared with the data-plane operation's own modelled name, so no other operation
/// of this service can reach the decision.
pub(super) fn denial_response<Eng: Send + Sync + 'static>(
    operation: &PutRumEvents<Eng>,
    svc: &dyn Service,
    req: &RtRequest,
    ctx: &OperationContext<'_>,
) -> Option<RtResponse> {
    let key = super::routing_key_name(svc, req)?;
    if key != <PutRumEvents<Eng> as Operation>::NAME {
        return None;
    }
    let protocol = svc.definition().protocol();
    let (id, alias) = addressed_write::<Eng>(protocol, req)?;
    let denial = operation.write_denial(ctx, &id, alias.as_deref())?;
    // The modelled shape, its modelled code and its modelled `@httpError` — the three facts
    // a client branches on, taken from the same constants every other refusal of this class
    // in this service answers with. A value the codec cannot render leaves the caller's own
    // refusal in place rather than inventing an envelope here.
    protocol
        .serialize_error(
            &denial,
            &crate::ops::types::SCHEMA_ACCESS_DENIED_EXCEPTION,
            crate::state::ACCESS_DENIED_ERROR_CODE,
            crate::state::ACCESS_DENIED_STATUS,
        )
        .ok()
}

/// What the decision is taken on: the `Id` the route binds and the `Alias` the batch
/// declares, read from the request the way the operation's own sequence reads them.
///
/// The request is read as the operation's input first, because `Alias` is a body member and
/// the `rum:alias` context key is part of the decision — a grant conditioned on an alias is
/// not withheld from a request that named it. A body no codec can read builds no input, and
/// the `Id` is bound to the URI rather than to the body, so it is still read off the path
/// the route matched ([`addressed_id`]); such a request simply names no alias.
fn addressed_write<Eng: Send + Sync + 'static>(
    protocol: &dyn smithy_server_runtime::ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(String, Option<String>)> {
    match super::read_input::<PutRumEvents<Eng>>(protocol, req) {
        Some(input) => Some((input.id, input.alias)),
        None => addressed_id(req).map(|id| (id, None)),
    }
}

/// The `Id` this request addresses, read off its own path.
///
/// The route is `/appmonitors/{Id}/` — `Id` is this operation's only `@httpLabel` — and a
/// label travels percent-encoded, so it is decoded with the shared reader
/// (`service_common::percent_decode_path_label`) rather than taken raw. Reached only for a
/// request whose routing key the protocol already resolved to this operation, so the path is
/// that route's; `None` keeps the caller's own refusal for anything else.
fn addressed_id(req: &RtRequest) -> Option<String> {
    let path = service_common::uri_path(req.uri());
    let mut segments = path.trim_matches('/').split('/');
    if segments.next()? != "appmonitors" {
        return None;
    }
    let id = segments.next()?;
    segments
        .next()
        .is_none()
        .then(|| service_common::percent_decode_path_label(id))
}
