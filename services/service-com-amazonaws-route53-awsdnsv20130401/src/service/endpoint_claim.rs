// SPDX-License-Identifier: CC0-1.0

//! Which requests this endpoint is the service OF, decided before anything about a
//! credential is read.
//!
//! # Why a request to this endpoint can name no service
//!
//! The framework resolves a request's routing key from a SigV4 credential scope first, then
//! an `X-Amz-Target`, then a service-naming endpoint host. A request to this service can
//! match none of the three:
//!
//! * it carries no credential scope at all — a client whose credential chain came up empty, a
//!   browser or a probe;
//! * `restXml` publishes no target header: an operation is named by its method and URI; and
//! * a client pointed at this emulator's own address reaches it on a loopback host, which
//!   names no service.
//!
//! Such a request resolves to no key, every service's default claim (the resolved key is my
//! signing name) is false, and the router answers its own `404 UnknownService` in an
//! `awsJson` envelope — a status saying the addressed resource does not exist, in a body no
//! client of a `restXml` service can decode.
//!
//! # The claim this endpoint takes
//!
//! An AWS REST endpoint decides WHICH service a request belongs to from the request's own
//! method and URI, and examines the caller's credentials afterwards — so a request on this
//! endpoint's URI space is this service's whether or not it names it, and a caller it cannot
//! authenticate is answered by THIS service's error channel
//! ([`super::authentication_refusal`]) rather than by the router's.
//!
//! The rule is the tree's own ([`::service_common::anonymous_route_claim`], whose module docs
//! carry it and both of its forms): nothing in the request names a service, AND this
//! service's own model binds a route for its method and URI, read off the generated
//! `ServiceDefinition` the router itself dispatches through. What belongs to this endpoint is
//! only WHICH of the two forms it takes — the one that does not require the route's operation
//! to be served unsigned, because this endpoint signs every operation it publishes
//! (`smithy_query(query="service_info")` lists `sigv4` and the model marks no operation
//! `@optionalAuth`), so the narrower form would claim none of its traffic and the refusal,
//! not the service, is what the claim changes.
//!
//! It is not authentication and it opens no surface: the router authenticates the request it
//! selected (`MultiServiceRouter::dispatch` authenticates between selecting the service and
//! running the operation), so a request claimed here that presents no valid signature for a
//! signed operation is still refused — now with the class AWS names for a caller that
//! presented no credential at all, instead of as a resource that does not exist.

use smithy_server_runtime::ErasedServiceDefinition;

/// Whether this endpoint claims `parts`: the request names no service at all, and
/// `definition`'s model binds a route for its method and URI.
///
/// See the [module docs](self) for why this endpoint takes that form of the shared rule.
#[must_use]
pub fn claims_unattributed_modeled_route(
    parts: &http::request::Parts,
    definition: &dyn ErasedServiceDefinition,
) -> bool {
    ::service_common::anonymous_route_claim::claims_unattributed_modeled_route(parts, definition)
}
