// SPDX-License-Identifier: CC0-1.0

//! The ROUTE that answers at an app authorization's published consent address.
//!
//! An `oauth2` app authorization reports `authUrl` for a person to FOLLOW, and
//! this emulator publishes that address on its own endpoint
//! ([`crate::state::oauth_consent_url`]). This module is the other half of that
//! address: the operation that serves a fetch of it, and the answer itself — the
//! page of the stored authorization the path names
//! ([`crate::state::oauth_consent_page`]), and a not-found page for a path naming
//! an authorization this emulator does not hold.
//!
//! The fetch names no modelled operation: a consent URL is opened by whatever
//! browser, probe or test holds it, exactly as AWS serves the application's own
//! consent host. So the claim is on the PATH this service itself minted, and the
//! answer is a web page rather than a modelled API envelope.
//!
//! ## How this surface authenticates its caller
//!
//! Through the emulator's own front door, like every other surface this service
//! serves. The page is served by [`ConsentPage`], an operation the service names
//! from [`Service::override_operation`](smithy_server_runtime::Service::override_operation):
//! the router resolves the operation and then verifies the request against the
//! schemes that operation declares BEFORE running it, so this path is checked
//! exactly as a request to a modelled operation is.
//! [`ConsentPage::auth_schemes`] names this service's own SigV4 scheme, because
//! the routing key of such a request names no modelled operation to read the
//! schemes from. The address the create call hands out is query-presigned
//! through the emulator's own signer, so a person following the link presents
//! that signature, its expiry and the path it was signed for — the credential a
//! consent link carries, since whoever opens it holds none of their own.
//!
//! Two further constraints the page itself keeps, so the address decides what it
//! serves and the request decides nothing:
//!
//! * the record is looked up by the WHOLE pair the path carries — the app bundle
//!   and, inside that bundle alone, the authorization — and the located record
//!   must itself report that same address ([`published_address`]); there is no
//!   broader lookup to fall back to, so a path pairing one tenant's bundle with
//!   another's authorization, or naming an authorization whose `authType` has no
//!   consent step to publish an address for, resolves to nothing;
//! * everything the page states comes from the located record
//!   ([`crate::state::oauth_consent_page`]) and nothing from the request, and a
//!   path that resolves to no record is answered with a page that names no
//!   stored resource at all — so a fetch neither enumerates what this emulator
//!   holds nor reports anything of a record it did not address. The page carries
//!   no credential material either: what a create call supplied is not part of
//!   the record.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{http, BoxFuture, ErasedOperation, OperationContext, Service};

/// The status a fetch of a published consent address is answered under: the page
/// of an authorization this emulator holds, and a page saying there is none for
/// every other address of that shape — nothing is invented for an authorization
/// that was never created, or that a delete has removed.
const PAGE_FOUND: u16 = 200;
const PAGE_NOT_FOUND: u16 = 404;

/// The scheme a fetch of this surface is verified under: this service's own, as
/// the model declares it for every operation of it, named here because the
/// routing key of such a request names no modelled operation to read it from.
const CONSENT_AUTH_SCHEMES: &[&str] = &["aws.auth#sigv4"];

/// Whether `parts` addresses the consent page of an app authorization this
/// service publishes: a `GET` (or the `HEAD` that asks only what is there) of
/// exactly the path [`crate::state::oauth_consent_path`] mints.
///
/// Used by `can_handle` for a request that resolved no routing key of its own,
/// so a fetch that carries no credential at all still reaches this service — and
/// is refused by the router's authentication — rather than being answered as an
/// unknown service.
pub fn claimed(parts: &http::request::Parts) -> bool {
    (parts.method == http::Method::GET || parts.method == http::Method::HEAD)
        && crate::state::oauth_consent_route(&parts.uri.to_string()).is_some()
}

/// The consent page of one app authorization, as an operation the router can
/// authenticate and run.
///
/// Holds the SAME shared engine the generated entry threads into every
/// operation, so the page is rendered out of the one store the modelled
/// operations read and write.
pub struct ConsentPage<Eng> {
    engine: Arc<Eng>,
}

impl<Eng> ConsentPage<Eng> {
    /// Construct from the shared engine, like every operation in this crate.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// Whether `req` addresses a consent page, and so a request this operation
    /// serves rather than one the routing table resolves.
    pub fn serves(req: &RtRequest) -> bool {
        matches!(req.method(), "GET" | "HEAD")
            && crate::state::oauth_consent_route(req.uri()).is_some()
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for ConsentPage<Eng> {
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // Naming this service's own scheme is what makes the router verify the
        // request — the signature in the query of the URL this service handed
        // out — before this operation runs. NEVER an empty list: that would
        // serve the page to anyone who can reach the emulator.
        Some(CONSENT_AUTH_SCHEMES)
    }

    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            match self.page(req) {
                Some(response) => response,
                // Only a status this cannot render reaches here, which neither
                // of the two above is: answered as the framework answers a
                // request it could not serve rather than guessed at.
                None => svc.definition().routing_error_response(req),
            }
        })
    }
}

impl<Eng: Send + Sync + 'static> ConsentPage<Eng> {
    /// The consent page a fetch of `req` renders.
    ///
    /// A READ of the store: opening the page changes nothing a later caller
    /// sees, so it states the status the authorization already reports rather
    /// than moving it. The consent step's own outcome is what
    /// `ConnectAppAuthorization` carries.
    ///
    /// The lookup is the whole pair the address carries and nothing else, and
    /// the located record must be the one that PUBLISHED that address (see the
    /// module docs): every other path of the same shape is answered as not
    /// found, with a page naming no stored resource.
    fn page(&self, req: &RtRequest) -> Option<RtResponse> {
        let body_wanted = match req.method() {
            "GET" => true,
            // Unreachable: the service names this operation only for a request
            // [`Self::serves`] admits.
            _ => false,
        };
        let page = crate::state::oauth_consent_route(req.uri())
            .zip(crate::state::service_state(&*self.engine))
            .and_then(|((app_bundle_id, authorization_id), state)| {
                let now = ::std::time::SystemTime::now();
                let store = state.lock();
                store
                    .app_bundles
                    .get(app_bundle_id)
                    .and_then(|bundle| bundle.app_authorizations.get(authorization_id))
                    .filter(|authorization| {
                        published_address(authorization, app_bundle_id, authorization_id)
                    })
                    .map(|authorization| crate::state::oauth_consent_page(authorization, now))
            });
        let status = if page.is_some() {
            PAGE_FOUND
        } else {
            PAGE_NOT_FOUND
        };
        let document = page.unwrap_or_else(crate::state::oauth_consent_not_found_page);
        served_page(
            status,
            crate::state::OAUTH_CONSENT_MEDIA_TYPE,
            &document,
            body_wanted,
        )
    }
}

/// Whether `record` is the authorization that PUBLISHED the consent address the
/// pair `(app_bundle_id, authorization_id)` spells — the one record whose page
/// that address serves.
///
/// The record reports the address it was minted with
/// (`AppAuthorization$authUrl`, composed over
/// [`crate::state::oauth_consent_path`] of its own two ids and then signed), so
/// reading that address back through the same inverse reader the route uses and
/// comparing the pair is what says the fetch is of THAT record's address rather
/// than of another path of the same shape. `false` for a record that publishes
/// no consent address at all — an `authType` whose credential needs no consent
/// step has none — which leaves such an authorization with no page here.
fn published_address(
    record: &crate::state::AppAuthorizationRecord,
    app_bundle_id: &str,
    authorization_id: &str,
) -> bool {
    record
        .auth_url
        .as_deref()
        .and_then(crate::state::oauth_consent_route)
        == Some((app_bundle_id, authorization_id))
}

/// The response a fetch of the consent page is served in: `document` as a web
/// page of `media_type`, under `status`, with the body omitted for the `HEAD`
/// that asks only what is there (`body_wanted` false) while still reporting the
/// page's own size.
///
/// `None` only when `status` is not a status code at all, which neither of the
/// two statuses above is.
fn served_page(
    status: u16,
    media_type: &str,
    document: &str,
    body_wanted: bool,
) -> Option<RtResponse> {
    let body = if body_wanted {
        document.as_bytes().to_vec()
    } else {
        Vec::new()
    };
    let mut response = RtResponse::new(
        aws_smithy_runtime_api::http::StatusCode::try_from(status).ok()?,
        ::aws_smithy_types::body::SdkBody::from(body),
    );
    let headers = response.headers_mut();
    headers.insert("content-type", media_type.to_string());
    // The size of the page itself, which is what a `HEAD` of it reports with no
    // body.
    headers.insert("content-length", document.len().to_string());
    // The page is served from this emulator's own origin, so the type it
    // announces is the only type it may be treated as.
    headers.insert("x-content-type-options", "nosniff");
    Some(response)
}
