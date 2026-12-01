// SPDX-License-Identifier: CC0-1.0

//! The claim a REST service makes on a request that names NO service at all and addresses a
//! route its own model binds.
//!
//! # Why such a request names no service
//!
//! The framework resolves a request's routing key from a SigV4 credential scope, an
//! `X-Amz-Target` or a service-naming endpoint host. A REST request can match none of the
//! three: it names no target (an operation is named by its method and URI), a client pointed
//! at this emulator's own address reaches it on a loopback host, which names no service, and
//! the request may carry no credential scope at all — an operation whose model lists NO auth
//! scheme is sent unsigned because it is authenticated by something in its own payload, and a
//! caller whose credential chain came up empty sends nothing either way.
//!
//! The request then resolves to no key at all, every service's default claim (the key is my
//! signing name) is false, and the router answers `404 UnknownService` in its own awsJson
//! envelope — a status saying the addressed resource does not exist, in a body no client of a
//! REST-XML or REST-JSON service can decode.
//!
//! # The two claims
//!
//! Both read the same two facts — nothing in the request names a service, AND this service's
//! own model binds a route for the request's method and URI — and differ only in whether the
//! route's operation has to be one the model serves UNSIGNED:
//!
//! * [`claims_anonymous_modeled_route`] requires it, for an endpoint whose reason to claim is
//!   that an operation the model publishes as ANONYMOUS would otherwise be unreachable over
//!   the wire. A route whose operation the model requires a signature for is left alone
//!   there, so an unsigned call to a signed operation keeps reaching whatever the framework's
//!   own routing decides for it;
//! * [`claims_unattributed_modeled_route`] does not, for an endpoint that has to ANSWER such a
//!   request itself — in its own error envelope, with the class its front door names for a
//!   caller that presented no credential — rather than leave it to the router's envelope. That
//!   is how AWS itself dispatches a REST request: the service is decided by the HTTP route,
//!   because the request has no credential to name it by, and the credential is examined
//!   afterwards.
//!
//! Neither opens a surface. `Service::can_handle` only decides WHICH service's model, protocol
//! and envelope answer a request; the router then authenticates the request it selected —
//! `MultiServiceRouter::dispatch` runs its `authenticate` step after `select_service` and
//! before the operation — so with request authentication on (the default) a request claimed
//! here that carries no valid signature for a signed operation is still refused. What the
//! second claim changes is the envelope that refusal is rendered in, never whether there is
//! one.
//!
//! Both are as narrow as the model makes them: a request naming ANOTHER service is that
//! service's, claimed by its routing key exactly as before, and a method and URI this model
//! binds no route for is still nobody's (the router's honest `404`).
//!
//! The route half and the auth half are both read off the service's generated
//! `ServiceDefinition` — the same protocol and routing table the router itself dispatches
//! through ([`crate::modeled_operation`]) and the same
//! [`ErasedOperation::auth_schemes`](smithy_server_runtime::ErasedOperation::auth_schemes)
//! the router's own authentication step reads — so neither claim can drift from the model.
//!
//! A service takes one beside its own routing-key claim, which keeps every request that DOES
//! name a service exactly where it was:
//!
//! ```ignore
//! fn can_handle(&self, parts: &http::request::Parts) -> bool {
//!     ::service_common::routes_to(parts, self.entry.identity().signing_name())
//!         || ::service_common::anonymous_route_claim::claims_anonymous_modeled_route(
//!             parts,
//!             &self.entry,
//!         )
//! }
//! ```
//!
//! # Services still carrying their own copy
//!
//! This rule predates this module in the service crates that needed it before there was
//! anywhere shared to put it — `grep -rln 'fn claims_unattributed_route' services/*/src/`
//! lists them (today: `ssooidc`, whose copy is this module's second form inlined). That copy
//! is to be MIGRATED onto this module; it is left in place only because this change does not
//! own that service's issues and its claim is covered by that crate's own suite. Nothing new
//! should inline the rule again — call this module.
//!
//! # Where the rule is exercised
//!
//! The route half is read through the service's OWN generated protocol and routing table,
//! which exist only in a service crate, so this rule is exercised end to end there rather
//! than unit-tested here — as [`crate::addresses_modeled_route`] is. The anonymous claim's
//! own cover is
//! `services/service-com-amazonaws-signin-signin/tests/all/oauth2_token_acceptance.rs`,
//! which drives the anonymous `POST /v1/token` with no routing signal at all, beside that
//! crate's `operation_reachability.rs`, where every signed row still reaches the service by
//! its routing key. The unattributed claim's is
//! `services/service-com-amazonaws-route53-awsdnsv20130401/tests/all/front_door_authentication.rs`,
//! which drives a credential-less request to that endpoint's own routes with request
//! authentication ON and pins both halves: the refusal it is answered with, and that a route
//! the model does not bind is still claimed by nobody.

use smithy_server_runtime::ErasedServiceDefinition;

/// Whether `definition`'s service claims `parts`: the request names no service at all, and
/// this model binds a route for it whose operation is served unsigned.
///
/// See the [module docs](self) for the rule and for why it is the narrowest one that makes
/// an anonymous operation reachable.
#[must_use]
pub fn claims_anonymous_modeled_route(
    parts: &http::request::Parts,
    definition: &dyn ErasedServiceDefinition,
) -> bool {
    anonymous_modeled_operation(parts, definition).is_some()
}

/// Whether `definition`'s service claims `parts`: the request names no service at all, and
/// this model binds a route for it — whatever auth scheme that route's operation lists.
///
/// The second form in the [module docs](self), for an endpoint that answers such a request in
/// its own error envelope rather than leaving it to the router's. It is not authentication and
/// opens no surface: the router still authenticates the request it selected.
#[must_use]
pub fn claims_unattributed_modeled_route(
    parts: &http::request::Parts,
    definition: &dyn ErasedServiceDefinition,
) -> bool {
    unattributed_modeled_operation(parts, definition).is_some()
}

/// The operation `definition`'s model binds for `parts` when the request names no service
/// and that operation is served unsigned, or `None` in every other case.
///
/// The named half of [`claims_anonymous_modeled_route`], for a service that also has to
/// state WHICH anonymous operation it is serving.
#[must_use]
pub fn anonymous_modeled_operation(
    parts: &http::request::Parts,
    definition: &dyn ErasedServiceDefinition,
) -> Option<String> {
    let operation = unattributed_modeled_operation(parts, definition)?;
    // An EMPTY scheme list is what the model says "served unsigned" with (an empty
    // `@auth`, or `@optionalAuth`); a list with schemes in it, and an operation the table
    // states none for, are both signed as far as this claim is concerned.
    definition
        .routing_table()
        .get(&operation)?
        .auth_schemes()
        .is_some_and(<[_]>::is_empty)
        .then_some(operation)
}

/// The operation `definition`'s model binds for `parts` when the request names no service at
/// all, or `None` in every other case.
///
/// The named half of [`claims_unattributed_modeled_route`], and the half both claims share:
/// the one place "the request names no service AND my model binds this route" is asked.
#[must_use]
pub fn unattributed_modeled_operation(
    parts: &http::request::Parts,
    definition: &dyn ErasedServiceDefinition,
) -> Option<String> {
    if ::emulator_server::resolve_route_key(parts).is_some() {
        // The request names a service. Whichever service that is, this rule does not
        // decide: a request that names one is claimed by its routing key, exactly as
        // before.
        return None;
    }
    crate::modeled_operation(parts, definition)
}
