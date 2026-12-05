// SPDX-License-Identifier: CC0-1.0

//! The ROUTE that answers at a domain's announced endpoint, and WHAT a caller has to present
//! to be answered the domain.
//!
//! A domain reports `domainEndpointUrl` and `customEndpointUrls` for a caller to OPEN, and
//! this emulator announces each of them on a host whose LEFTMOST LABEL is the domain's own
//! identity, over the one zone this service publishes its domain endpoints in
//! ([`crate::state::domain_endpoint_url`], [`crate::state::custom_endpoint_urls`]). This
//! module is the other half of those addresses: the claim that says a fetch of one is this
//! service's to answer, and the answer itself.
//!
//! WHO is answered the domain. A domain endpoint is not an anonymous page: the session a
//! browser reaches a domain through is authenticated and domain-scoped — "The code is
//! exchanged for an authenticated, domain-scoped session and can be used only once"
//! (`smithy_query(query="operation",operation="CreateOneTimeDeepLinkCode")`). So a fetch is
//! answered the stored domain only when it PRESENTS a credential
//! ([`carries_sigv4_credential`]), which `crate::service` names as an operation so the router
//! VERIFIES that credential before anything is read; a fetch presenting none is answered
//! [`refusal`]'s challenge instead — one page, carrying nothing of the store and identical for
//! every address of this shape, so an anonymous caller learns neither a domain's contents nor
//! whether this emulator holds one.
//!
//! The fetch names no modelled operation: a domain endpoint is opened by whatever browser,
//! probe or test holds the URL, so the claim is on the ADDRESS this service itself minted and
//! the answer is a web page rather than a modelled API envelope.
//!
//! An address is claimed in the two ways a domain endpoint is addressed:
//!
//! * by HOST — the identity label an announced endpoint carries, under the one zone this
//!   service publishes its domain endpoints in, at the root of that host
//!   ([`crate::state::domain_endpoint_host_route`]). The framework resolves no service from
//!   such a host, so nothing else would claim the request; it is claimed only when THIS store
//!   holds the domain the label names, so a host belonging to anything else is left alone.
//! * by PATH — the reserved data-plane namespace and this service's own plane segment
//!   ([`crate::state::domain_endpoint_route`]), which is how a client configured with one
//!   local endpoint, resolving no name beside it, reaches the same page. That path binds no
//!   modelled operation and names this service's plane explicitly, so a path naming a domain
//!   this emulator does not hold is answered here too rather than read as another plane's.

use smithy_server_runtime::http;

use crate::state::DomainEndpointRoute;

/// The scheme an AWS API call's credential is presented under.
const SIGV4_SCHEME: &str = "AWS4-HMAC-SHA256";

/// The query parameter a presigned URL carries its signature in.
const PRESIGNED_SIGNATURE_PARAMETER: &str = "X-Amz-Signature=";

/// The status a fetch presenting no credential is answered with: the status this service's
/// own `AccessDeniedException` carries (`smithy_query(query="operation",operation="GetDomain")`),
/// which is what a caller the domain admits nothing to is told.
const DOMAIN_ENDPOINT_FORBIDDEN_STATUS: u16 = 403;

/// Whether `parts` addresses a domain endpoint this service publishes: a `GET` (or the `HEAD`
/// that asks only what is there) of an address this service answers a domain at.
///
/// Read by `Service::can_handle`, so a fetch of an announced address reaches this service
/// instead of the front door's `UnknownService`. Claiming is ADDRESSING and nothing else —
/// what the caller is then answered depends on the credential it presents ([`answer`],
/// [`refusal`]).
pub fn claims_parts<Eng: Send + Sync + 'static>(
    engine: &Eng,
    parts: &http::request::Parts,
) -> bool {
    if parts.method != http::Method::GET && parts.method != http::Method::HEAD {
        return false;
    }
    let host = parts
        .headers
        .get(::http::header::HOST)
        .and_then(|value| value.to_str().ok());
    claims(engine, &parts.uri.to_string(), host)
}

/// [`claims_parts`] for the runtime-API request the serving seams are handed, resolved by the
/// same rule.
pub fn claims_request<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &aws_smithy_runtime_api::http::Request,
) -> bool {
    if req.method() != "GET" && req.method() != "HEAD" {
        return false;
    }
    claims(engine, req.uri(), req.headers().get("host"))
}

/// Whether a request addressing `uri` with the `Host` header `host` addresses an endpoint of
/// this service, by either addressing.
fn claims<Eng: Send + Sync + 'static>(engine: &Eng, uri: &str, host: Option<&str>) -> bool {
    // A path under this service's own plane is this service's whichever domain it names: the
    // namespace and the plane segment say so, so an address naming no stored domain is
    // answered here rather than by another plane.
    if crate::state::domain_endpoint_route(uri).is_some() {
        return true;
    }
    match host_addressed_route(uri, host) {
        // A HOST is claimed only when this store holds the domain its label names: the label
        // belongs to whatever the client dialled until a domain of this service answers for
        // it.
        Some(route) => serves_a_domain(engine, route),
        None => false,
    }
}

/// Whether `req` PRESENTS a SigV4 credential, which is what decides whether the router
/// verifies a signature before this address is served.
///
/// The credential's own scheme in the `Authorization` header, or a presigned URL's signature —
/// the two ways a client presents one. Whether it VERIFIES is the router's decision, which
/// `crate::service` reaches by naming a presenting fetch as an operation.
pub fn carries_sigv4_credential(req: &aws_smithy_runtime_api::http::Request) -> bool {
    req.headers().get("authorization").is_some_and(|value| {
        value
            .get(..SIGV4_SCHEME.len())
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case(SIGV4_SCHEME))
    }) || req
        .uri()
        .split(['?', '&'])
        .any(|parameter| parameter.starts_with(PRESIGNED_SIGNATURE_PARAMETER))
}

/// The domain endpoint the HOST of a request addresses, for a request addressed to the root
/// of that host — the one page an announced endpoint serves.
fn host_addressed_route<'r>(
    uri: &'r str,
    host: Option<&'r str>,
) -> Option<DomainEndpointRoute<'r>> {
    if !crate::state::addresses_the_endpoint_root(::service_common::request_path(uri)) {
        return None;
    }
    let authority = ::service_common::data_plane_addressing::addressed_authority(uri, host)?;
    crate::state::domain_endpoint_host_route(authority)
}

/// Whether this store holds the domain `route` addresses — a pure READ of the store.
fn serves_a_domain<Eng: Send + Sync + 'static>(
    engine: &Eng,
    route: DomainEndpointRoute<'_>,
) -> bool {
    crate::state::service_state(engine).is_some_and(|state| {
        let store = state.lock();
        store.domain_at_endpoint(route).is_some()
    })
}

/// The page a fetch of `req` renders for a caller whose credential the router verified, or
/// `None` when `req` addresses no domain endpoint of this service — which leaves the request
/// to the answer it would otherwise get.
///
/// A pure READ of the store: opening a domain endpoint changes nothing a later caller sees,
/// so the page states what `GetDomain` already reports about the same domain.
pub fn answer<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &aws_smithy_runtime_api::http::Request,
) -> Option<aws_smithy_runtime_api::http::Response> {
    let body_wanted = body_wanted(req)?;
    let state = crate::state::service_state(engine)?;
    let page = match crate::state::domain_endpoint_route(req.uri()) {
        // The local path addressing names this service's plane, so every address of that shape
        // is answered here: the stored domain's page, or the page saying there is none.
        Some(route) => {
            let store = state.lock();
            store
                .domain_at_endpoint(route)
                .map(crate::state::domain_endpoint_page)
        }
        None => {
            let route = host_addressed_route(req.uri(), req.headers().get("host"))?;
            let store = state.lock();
            // A host is this service's address only while a domain answers for its label, so
            // a host naming none is left to the answer it would otherwise get.
            Some(crate::state::domain_endpoint_page(
                store.domain_at_endpoint(route)?,
            ))
        }
    };
    // The endpoint of a domain this emulator holds, and a page saying there is none for every
    // other address of this shape: nothing is invented for a domain that was never created or
    // whose deletion has completed.
    let status = if page.is_some() { 200u16 } else { 404 };
    let document = page.unwrap_or_else(crate::state::domain_endpoint_not_found_page);
    page_response(status, &document, body_wanted)
}

/// The answer a fetch of a domain endpoint that presents NO credential gets, or `None` for a
/// request addressing no endpoint of this service.
///
/// The challenge: the status a caller the domain admits nothing to is told
/// ([`DOMAIN_ENDPOINT_FORBIDDEN_STATUS`]) and the one page that says so
/// ([`crate::state::domain_endpoint_authentication_required_page`]). Nothing of the store
/// reaches it and the same answer is given for every address of this shape, so an anonymous
/// caller reads neither a domain nor whether this emulator holds one.
pub fn refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &aws_smithy_runtime_api::http::Request,
) -> Option<aws_smithy_runtime_api::http::Response> {
    let body_wanted = body_wanted(req)?;
    if !claims_request(engine, req) {
        return None;
    }
    page_response(
        DOMAIN_ENDPOINT_FORBIDDEN_STATUS,
        &crate::state::domain_endpoint_authentication_required_page(),
        body_wanted,
    )
}

/// Whether the answer to `req` carries the page in its body: a `GET` asks for it and the
/// `HEAD` that asks only what is there does not. `None` for every other method, which
/// addresses no endpoint of this service.
fn body_wanted(req: &aws_smithy_runtime_api::http::Request) -> Option<bool> {
    match req.method() {
        "GET" => Some(true),
        "HEAD" => Some(false),
        _ => None,
    }
}

/// One page, served from this emulator's own origin: the document, its own length — which is
/// what a `HEAD` of it reports with no body — and the one type it may be treated as.
fn page_response(
    status: u16,
    document: &str,
    body_wanted: bool,
) -> Option<aws_smithy_runtime_api::http::Response> {
    let body = if body_wanted {
        document.as_bytes().to_vec()
    } else {
        Vec::new()
    };
    let mut response = aws_smithy_runtime_api::http::Response::new(
        aws_smithy_runtime_api::http::StatusCode::try_from(status).ok()?,
        ::aws_smithy_types::body::SdkBody::from(body),
    );
    let headers = response.headers_mut();
    headers.insert("content-type", crate::state::DOMAIN_ENDPOINT_MEDIA_TYPE);
    // The size of the page itself, which is what a `HEAD` of it reports with no body.
    headers.insert("content-length", document.len().to_string());
    // The page is served from this emulator's own origin, so the type it announces is the
    // only type it may be treated as.
    headers.insert("x-content-type-options", "nosniff");
    Some(response)
}
