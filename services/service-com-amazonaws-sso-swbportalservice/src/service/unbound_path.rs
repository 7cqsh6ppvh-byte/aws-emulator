// SPDX-License-Identifier: CC0-1.0

//! The path namespace this service OWNS, and what it answers for a path inside it that no
//! `@http` binding names.
//!
//! A REST service is addressed by its URI path space: the first segment of every one of its
//! `@http` bindings (`/assignment/…`, `/federation/…`, `/logout`) belongs to this service
//! and to no other, so a request under one of those segments is this service's request
//! whether or not the (method, path) pair it carries is one the model binds. That is the
//! only thing that can attribute such a request here — every portal operation is
//! `@optionalAuth` with an empty `@auth`, so an SDK sends it unsigned, `restJson1` carries
//! no `X-Amz-Target`, and the endpoint a client is pointed at is ordinarily not a service's
//! published host — and claiming it is what lets a path the model does not bind be answered
//! by the service that owns the path rather than by the router's cross-service "no target
//! service" envelope, which names an error no restJson1 client can resolve onto anything
//! this model declares and is rendered in a protocol this service never speaks.
//!
//! What such a request is answered with is the model's own not-found error — the 404
//! `ResourceNotFoundException` all four bound operations declare — worded, as AWS words
//! it, with the full URL of the request as RECEIVED: the scheme it was dialled over, the
//! host it was addressed to, and the request target that matched nothing. Every part of
//! that sentence comes off the request in hand ([`requested_url`]); nothing about any one
//! environment is written down here, so the same unbound path reports whatever address the
//! client actually reached this emulator at.
//!
//! The namespace is derived from [`super::ROUTES`] rather than restated, so a route the
//! table gains widens the claim with it and the two cannot disagree about which paths are
//! this service's.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{OperationError, ServerHttpProtocol};

/// The fixed text AWS words this refusal with, ahead of the one variable part: the URL of
/// the request that matched nothing.
const NOT_FOUND_MESSAGE_PREFIX: &str = "Could not find resource for full path: ";

/// The two schemes a URL addressing this emulator can be dialled over, as the tree's
/// shared reading of a forwarded scheme recognises them
/// (`service_common::data_plane_addressing::forwarded_scheme`, which cannot be called here
/// because this seam is handed a runtime-API request rather than an `http::HeaderMap`).
const SCHEMES: [&str; 2] = ["https", "http"];

/// The scheme a request that states none was dialled over: the emulator serves its data
/// endpoint over TLS, as every AWS endpoint is reached over.
const DIALLED_SCHEME: &str = "https";

/// Whether `path` is in the URI path space this service's model publishes: its first
/// segment is the first segment of one of the `@http` bindings in [`super::ROUTES`].
///
/// A whole first segment, never a prefix of one, and never the deeper segments: `/assignment`
/// is this service's namespace, so `/assignment/anything` is its request, while
/// `/assignments` and `/Assignment` are segments of nobody's. What follows the first segment
/// is deliberately unconstrained — that is the half the model binds, and a path inside the
/// namespace that binds nothing is exactly the request [`not_found_response`] answers.
///
/// Both halves read the first segment through the tree's shared reading of it
/// (`service_common::data_plane_addressing::first_segment`), so the namespace is the model's
/// own paths split the one way this tree splits a path.
pub(super) fn addresses_path_namespace(path: &str) -> bool {
    let Some(segment) = first_segment(path) else {
        return false;
    };
    super::ROUTES
        .iter()
        .any(|(_, route, _)| first_segment(route) == Some(segment))
}

/// The first path segment of `path`, or `None` for a path that names none.
fn first_segment(path: &str) -> Option<&str> {
    ::service_common::data_plane_addressing::first_segment(path).map(|(segment, _)| segment)
}

/// This service's modelled not-found refusal for `req`, already rendered as a wire response
/// in `protocol`'s envelope: the 404 `ResourceNotFoundException` every bound operation
/// declares, carrying the URL `req` itself addressed.
///
/// The status and the `__type` come from the model rather than from a literal here —
/// `ResourceNotFoundException` carries its own `@httpError` and is an error of all four
/// bound operations, so one modelled value states the refusal for every path, exactly as
/// `crate::state::unauthorized_response` states the authentication one. The carrier variant
/// is arbitrary for the same reason it is there: the variant is only how the modelled SHAPE
/// is reached, and every value on the wire comes off that shape.
///
/// `None` only if the protocol cannot serialize the error, which it cannot fail to do for a
/// shape of this service's own model; the caller then leaves the framework's own answer in
/// place rather than inventing one.
pub(super) fn not_found_response(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<RtResponse> {
    let refusal = crate::ops::list_accounts::ListAccountsErrorModeled::ResourceNotFoundException(
        crate::ops::types::ResourceNotFoundException {
            message: Some(format!(
                "{NOT_FOUND_MESSAGE_PREFIX}{}",
                requested_url(req)
            )),
        },
    );
    protocol
        .serialize_error(
            refusal.as_serializable(),
            refusal.variant_schema(),
            refusal.shape_name(),
            refusal.http_status(),
        )
        .ok()
}

/// The full URL of the request as RECEIVED: the scheme it was dialled over
/// ([`dialled_scheme`]), the authority it was addressed to, and its request target's path
/// and query.
///
/// The authority is the tree's shared reading of which host a request was SENT TO
/// (`service_common::data_plane_addressing::addressed_authority`: an absolute-form request
/// target's own authority, else the `Host` header, as RFC 9112 orders them), so this
/// sentence names the endpoint the client reached and not one written down here. A request
/// that names no host at all addresses no authority, and the URL is then its target alone —
/// which is all of the URL such a request carries.
fn requested_url(req: &RtRequest) -> String {
    let target = req.uri();
    let path_and_query = target
        .parse::<::http::Uri>()
        .ok()
        .and_then(|uri| {
            uri.path_and_query()
                .map(|path_and_query| path_and_query.as_str().to_string())
        })
        .unwrap_or_else(|| target.to_string());
    match ::service_common::data_plane_addressing::addressed_authority(
        target,
        req.headers().get(::http::header::HOST.as_str()),
    ) {
        Some(authority) => format!("{}://{authority}{path_and_query}", dialled_scheme(req)),
        None => path_and_query,
    }
}

/// The scheme `req` was dialled over: the one an absolute-form request target states, else
/// the one a forwarding front end states the client dialled IT over — the only statement of
/// that which survives the hop, carried in the field the tree already reads it from — else
/// [`DIALLED_SCHEME`].
fn dialled_scheme(req: &RtRequest) -> &'static str {
    let stated = req
        .uri()
        .split_once("://")
        .map(|(scheme, _)| scheme)
        .or_else(|| {
            req.headers()
                .get(::service_common::data_plane_addressing::FORWARDED_PROTO_HEADER)
                // A chain of front ends appends to that field, and the client's own hop is
                // at its head.
                .and_then(|stated| stated.split(',').map(str::trim).next())
        });
    stated
        .and_then(|stated| {
            SCHEMES
                .into_iter()
                .find(|scheme| stated.eq_ignore_ascii_case(scheme))
        })
        .unwrap_or(DIALLED_SCHEME)
}
