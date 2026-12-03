// SPDX-License-Identifier: CC0-1.0

//! Serving the two documents a cluster's OIDC provider publishes under the issuer this
//! service announced for it.
//!
//! `Cluster$identity.oidc.issuer` is an address a relying party FETCHES — IAM fetches it to
//! register the cluster's OpenID Connect provider, a consumer of a projected service
//! account token fetches it to verify that token offline, and any describe-cluster-then
//! bootstrap script fetches it first of all. The fetch is ANONYMOUS: it carries no SigV4
//! credential scope, no `X-Amz-Target` and no service-naming host (the issuer names this
//! emulator's own address), so nothing in it names a service and the framework resolves no
//! routing key for it. Unclaimed, such a GET is answered by the router's "no service
//! claimed this request" refusal — a 404 in an AWS error envelope where a client expects
//! provider metadata, which leaves the cluster's OIDC identity unusable while the control
//! plane reports a healthy cluster.
//!
//! So this endpoint claims exactly those two paths and answers them itself:
//!
//! * `/id/<oidc id>/.well-known/openid-configuration` — the OpenID Connect discovery
//!   document of the cluster that announced that id, naming the issuer it announced and
//!   where its key set is ([`crate::state::openid_configuration`]);
//! * `/id/<oidc id>/keys` — that key set, which is the PUBLIC half of the key the
//!   cluster's Kubernetes API server signs projected tokens with, held on the plane that
//!   signs them so one key cannot be published here and used there
//!   ([`crate::state::pod_identity_plane::published_key_set`]).
//!
//! Both carry only public values and AWS serves them unauthenticated, which is what this
//! seam gives: the router consults `override_routing_error` before it authenticates
//! anything, so an anonymous GET reaches each document exactly as it does on AWS. Every
//! other unrouted request keeps the framework's protocol-correct refusal, and a request
//! that DOES name a service is still claimed by its routing key.
//!
//! Reading only: a document is rendered from the stored cluster and the stored key. Nothing
//! is minted, moved or recorded by a fetch.

use crate::state::{self, OidcProviderDocument};

/// Whether this endpoint claims `parts`: an anonymous GET of one of the two documents of a
/// cluster's OIDC provider.
///
/// As narrow as the path shape makes it ([`state::oidc_provider_route`]): the first segment
/// is the one Amazon EKS publishes a cluster's issuer under, the second has the FORM this
/// service mints an OIDC id in, and the third is one of the two documents a provider
/// publishes — so a path addressed to another mounted service is not claimed here, and
/// every other request still needs one of this service's routing keys. The routing key is
/// NOT read: such a fetch is made at whatever address the issuer named, which is this
/// emulator's own — a loopback host, an IP literal or the OIDC host form Amazon EKS
/// publishes — and none of those names this service. A request another service does model
/// this route for is still served by that service, which the router's own disambiguation
/// decides.
#[must_use]
pub fn is_provider_document(parts: &::smithy_server_runtime::http::request::Parts) -> bool {
    parts.method == ::smithy_server_runtime::http::Method::GET
        && state::oidc_provider_route(&parts.uri.to_string()).is_some()
}

/// The document `req` addresses, answered for the cluster that announced the id in its path,
/// or `None` when the request addresses no such document at all — in which case the
/// framework's own refusal stands.
///
/// A path whose id has the form of a cluster's but that NO cluster of this emulator
/// announces IS this route, and is answered `404` for the provider that does not exist
/// rather than left to fall through to the router's "no service claimed this request"
/// refusal: the request did address a provider of this endpoint.
#[must_use]
pub fn answer<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &::aws_smithy_runtime_api::http::Request,
) -> Option<::aws_smithy_runtime_api::http::Response> {
    let (oidc_id, document) = state::oidc_provider_route(req.uri())?;
    let store = state::service_state(engine)?;
    // The issuer the cluster ANNOUNCED and the cluster's own name, read under one lock and
    // nothing else: the rendering below neither reads nor writes this store again.
    let announced = {
        let guard = store.lock();
        guard
            .cluster_announcing_oidc_id(oidc_id)
            .and_then(|record| {
                record
                    .announced_oidc_issuer()
                    .map(|issuer| (record.name.clone(), issuer.to_string()))
            })
    };
    let Some((cluster_name, issuer)) = announced else {
        let refusal = ::serde_json::json!({
            "message": state::oidc_provider_not_found_message(oidc_id),
        });
        return json_response(404, &refusal.to_string());
    };
    let rendered = match document {
        OidcProviderDocument::Discovery => state::openid_configuration(&issuer),
        // The key set lives where the tokens are SIGNED, so it is read from that plane
        // rather than copied here. A cluster whose plane this emulator does not carry
        // publishes no key, and the document says so in the shape a key set has rather
        // than by failing the fetch.
        OidcProviderDocument::KeySet => state::pod_identity_plane::published_key_set(
            state::pod_identity_plane::auth_plane(engine).as_ref(),
            &cluster_name,
        )
        .unwrap_or_else(|| ::serde_json::json!({ "keys": [] })),
    };
    json_response(200, &rendered.to_string())
}

/// A JSON document answered on one of these non-modelled routes: `status` with `body` and
/// the media type a JOSE key set and an OIDC discovery document are served in.
///
/// The shared rendering ([`::service_common::openid_discovery::json_response`]), which every
/// endpoint of this emulator that publishes such a document answers through.
///
/// `None` only for a status that is not a valid HTTP status code, which the literals above
/// are not.
fn json_response(
    status: u16,
    body: &str,
) -> Option<::aws_smithy_runtime_api::http::Response> {
    ::service_common::openid_discovery::json_response(status, body)
}
