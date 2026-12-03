// SPDX-License-Identifier: CC0-1.0

//! The SOCKET an HTTP api's OWN endpoint is served on: the address whose WHOLE path space is
//! that one api's invoke path.
//!
//! WHY an api's data plane is served on a socket of this service's own rather than at this
//! emulator's front door — which fields a client reads off an answer, and who writes their
//! names — is [`crate::state::invoke_plane_transport`]'s to state, and the socket this module
//! opens is held there beside the account's shared one. This module OPENS it and says where a
//! request accepted on it goes; nothing else here.
//!
//! WHY an api needs an address of its OWN beside the shared plane is what an ARTIFACT of the api
//! can carry. The shared plane names the api in the PATH
//! (`/_aws/execute-api/{api-id}`), which composes for a value a client APPENDS to —
//! `Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to this URI to
//! form a complete path to a deployed API stage" — and composes for nothing else. An exported
//! OpenAPI document's Server Object is not such a value: a reader of it dials the url's authority
//! and appends only the document's own base-path variable, so every segment of that url has to be
//! the API's. An address that serves exactly ONE api needs no segment to say whose request it is,
//! and this is that address: the api's own endpoint, the same reading a WEBSOCKET api's endpoint
//! already follows ([`crate::state::websocket_transport`], where the socket an api is served on
//! IS that api's whole endpoint).
//!
//! The transport itself is not written again: encryption is negotiated in band
//! ([`::service_common::in_band_tls`]), because the address is published for the `https` an HTTP
//! api is invoked over ("clients can invoke your API with the default
//! https://{api_id}.execute-api.{region}.amazonaws.com endpoint",
//! `Api$DisableExecuteApiEndpoint`) and the handshake's first byte is the only thing on the
//! connection that tells a TLS client from a plaintext one; and the request is then read, bounded
//! and handed to this emulator's own router by the ONE HTTP endpoint every core-owned socket of
//! this service shares ([`super::websocket::endpoint_http`]), which is also where the canonical
//! field-name spelling this address exists for is written.
//!
//! What is this socket's own is WHICH requests it answers for: every request on it is an invoke
//! of THE ONE api it was opened for. It is re-addressed onto that api's reserved data-plane
//! endpoint ([`invoke_target`]) — the path this emulator's front door and the shared plane serve
//! the same api at — so the stage, the deployment, the route, its authorization and its
//! integration are decided by the same records, by [`super::invoke`], however the api was
//! addressed. Appending `/{stage}/{route-path}` to this address is therefore the complete invoke
//! path, with no segment of this emulator's own in between, which is what makes the address one an
//! exported definition can advertise whole.
//!
//! The api is read PER REQUEST, by the id its record is stored under, so a `DeleteApi` decides
//! the next request on an already-open connection: an api the account no longer holds serves
//! nothing here, and dropping the handle this socket's life hangs off
//! ([`crate::state::invoke_plane_transport::InvokePlaneTransport::forget_own_endpoint`]) closes
//! the port.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ::emulator_server::{ListenerConn, NativeHandler, TlsUpgrader};
use ::smithy_server_runtime::EmbeddedEmulator;

use super::websocket::endpoint_http::{Addressed, Readdress};

/// The status and sentence this address refuses a request it cannot place on its own api with:
/// the one the `execute-api` endpoint space answers an address that reaches no api of the
/// account with (`super::data_plane`), so this socket refuses such a request exactly as the
/// endpoint space it belongs to does.
const FORBIDDEN: u16 = super::data_plane::FORBIDDEN_STATUS;
const FORBIDDEN_MESSAGE: &str = super::data_plane::FORBIDDEN_MESSAGE;

/// The `host:port` the api `api_id` is served at ON ITS OWN, opening the socket on first use —
/// or `None` when this emulator opens none, in which case the caller advertises the endpoint
/// form `Api$ApiEndpoint` documents instead (`crate::state::execute_api_endpoint`).
///
/// A socket is opened only where this emulator PUBLISHES a dialable address at all: a process
/// that is served on a port (`served_base`, the base URL `OperationContext::endpoint` reports)
/// hands out addresses a client then dials. An emulator driven IN PROCESS is served on no port
/// at all (`smithy_server_runtime::UNSERVED_URL_BASE`): it answers every request its embedder
/// hands it and nobody dials anything, so no port is bound for one.
///
/// Opening the address changes no api and is idempotent: the first socket an api gets is kept,
/// so one api is advertised at one address for as long as the store lives and a client may keep
/// a document it was handed. One socket per api, and an account holds at most
/// [`crate::state::MAX_APIS`] apis, so what this opens is bounded by that quota and each handle
/// is dropped — closing its port — when its api is deleted
/// ([`crate::state::invoke_plane_transport::InvokePlaneTransport::forget_own_endpoint`]), as is
/// the one a create or import refused after opening it. What the api
/// itself REPORTS is untouched — the record, its `ApiEndpoint` and every other member read
/// exactly as they did before — so a reporting operation may publish this address without
/// changing what a later caller sees. The store guard is taken and released around the bind
/// rather than held across it, because a lock held across an await would make this future
/// non-`Send`.
///
/// `callback` is the in-process transport a request accepted there is served over — the handle
/// the operation that opened the socket was given (`OperationContext::callback`) — kept for the
/// socket's whole life, because a request arriving on it is answered by this emulator's own
/// router.
pub async fn ensure_published<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: &EmbeddedEmulator,
    served_base: &str,
    api_id: &str,
) -> Option<String> {
    crate::state::served_endpoint_authority(served_base)?;
    let state = crate::state::service_state(engine)?;
    let existing = state.lock().invoke_plane_transport.own_endpoint(api_id);
    if existing.is_some() {
        return existing;
    }
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    let listeners = shared.listeners();
    let handler = ApiOwnEndpoint {
        api_id: api_id.to_string(),
        callback: callback.clone(),
        // The core's own TLS server, lent to this plaintext socket so the `https` half of the
        // address is terminated by the core rather than here. An emulator that could prepare
        // none serves the request made in the clear alone.
        upgrader: listeners.tls_upgrader().ok(),
    };
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one built
    // with no IO driver, which is what a host driving this emulator in process may hand a
    // request — leaves this call without an address instead of taking the request down with it.
    // A bind that FAILED is recorded, so it is told apart from the deliberate case above, where
    // this emulator publishes no dialable address at all and nothing was asked of the core.
    let opened = ::tokio::spawn(async move { listeners.tcp_plaintext(handler).await }).await;
    let listener = match opened {
        Ok(Ok(listener)) => Arc::new(listener),
        Ok(Err(error)) => {
            ::tracing::warn!(
                %api_id,
                %error,
                "the socket an HTTP api's own endpoint is served on could not be opened"
            );
            return None;
        }
        Err(error) => {
            ::tracing::warn!(
                %api_id,
                %error,
                "the socket an HTTP api's own endpoint is served on could not be opened on this \
                 runtime"
            );
            return None;
        }
    };

    let mut store = state.lock();
    // Another call may have opened one for this api while this one was binding; keep the first,
    // so an advertised address never changes under a client. Dropping the loser closes its port.
    if let Some(published) = store.invoke_plane_transport.own_endpoint(api_id) {
        return Some(published);
    }
    // The socket and the engine-wide record of who answers at it are handed over TOGETHER: an
    // address this service opened resolves to this service, so the one register such a reader
    // looks in is told who answers there (`::service_common::published_data_planes`) — and
    // because this socket is ONE api's, that record is withdrawn with the port when the api
    // goes ([`crate::state::invoke_plane_transport::OwnEndpoint`]), rather than outliving it.
    //
    // LOCK ORDER: this service's own store first and that shared register second, the order
    // every publisher of a data-plane address takes them in; nothing holds the register while
    // taking a service store, so the order cannot invert.
    let authority = store.invoke_plane_transport.remember_own_endpoint(
        api_id,
        listener,
        ::service_common::published_data_planes::PublishedPlanes::of(shared),
    );
    ::tracing::info!(
        %api_id,
        %authority,
        "opened the socket an HTTP api's own endpoint is served on"
    );
    Some(authority)
}

/// The handler the core hands each connection accepted on ONE api's own endpoint.
///
/// It carries the id of the api this address IS, the in-process transport a request is served
/// over and the core's own TLS server; nothing else, because nothing else about such a
/// connection is this module's.
struct ApiOwnEndpoint {
    /// The api every request on this socket is an invoke of: the address is that api's whole
    /// endpoint, so the id is the socket's rather than anything the request carries.
    api_id: String,
    /// The emulator the call that opened this socket was served by — the same router, the same
    /// engine, the same state. It is an IN-PROCESS handle: a request this socket accepts is
    /// dispatched inside this process and nothing here dials out, so the only address involved
    /// is the one the core bound.
    callback: EmbeddedEmulator,
    upgrader: Option<TlsUpgrader>,
}

impl NativeHandler for ApiOwnEndpoint {
    /// One call per accepted connection. The handles are cloned into the connection's own
    /// future, which is what the core's `'static` handler contract asks for.
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let api_id = self.api_id.clone();
        let callback = self.callback.clone();
        let upgrader = self.upgrader.clone();
        Box::pin(async move {
            let Some(conn) = ::service_common::in_band_tls::negotiated(conn, upgrader).await
            else {
                return;
            };
            let readdress: Readdress =
                Arc::new(move |parts: &::http::request::Parts| invoke_target(&api_id, parts));
            super::websocket::endpoint_http::serve_readdressed(
                callback,
                conn,
                Some(readdress),
                // Every request this address serves is an invoke of one api of this account —
                // the address is that api's own endpoint — so a request a browser sent from
                // another site is served here and recorded as having been, and the api's own
                // `CorsConfiguration` decides the decoration of the answer.
                super::websocket::endpoint_http::Arrival::ApiDataPlane,
            )
            .await;
        })
    }
}

/// Where a request `parts` addresses goes on the api `api_id`'s own endpoint: that api's
/// reserved data-plane endpoint on this emulator's front door, with the path the client asked
/// for carried under it and the query string carried on unchanged.
///
/// The WHOLE path space of this address is the api's invoke path, because the address serves
/// that api and nothing else: a client that dialled it writes `/{stage}/{route-path}` and
/// nothing of this emulator's own, which is what lets an exported definition advertise the
/// authority alone.
///
/// The invoke path is carried under the api's own path as the api READS it: the segments that
/// address nothing are resolved away first ([`super::invoke::addressed_path`]), because `.`/`..`
/// and a repeated separator are syntax of the target rather than text a route key is matched
/// against, and that resolution cannot climb past the invoke path's own root.
///
/// Composed through the one statement of that re-addressing every socket of this service shares
/// (`super::data_plane::readdressed_within`), which reads the rendered target back and refuses
/// one that does not stay UNDER the api's own path — including a dot segment that appears only
/// once the path's escapes are decoded, which no reader of this plane resolves. That is the one
/// thing a path the CLIENT chose must not be able to do, and refusing it here is what makes
/// every address of one api answer alike.
///
/// A request whose `Host` names neither this emulator nor this api's own endpoint is refused
/// before any of that ([`addresses_this_api`]), which keeps the core's DNS-rebinding guard
/// binding on this address.
fn invoke_target(api_id: &str, parts: &::http::request::Parts) -> Addressed {
    if !addresses_this_api(api_id, parts) {
        return Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE);
    }
    let query = parts
        .uri
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    super::data_plane::readdressed_within(
        super::data_plane::Readdressing {
            label: crate::state::EXECUTE_API_LABEL,
            resource_id: api_id,
            within: &super::invoke::addressed_path(parts.uri.path()),
            query: &query,
        },
        (FORBIDDEN, FORBIDDEN_MESSAGE),
    )
}

/// Whether the `Host` of `parts` is one this address may answer: an ADDRESS of this emulator —
/// which is what this socket advertises and what a client holding an exported document dials —
/// or THIS api's own `execute-api` endpoint in a zone a name of that form can only lead back to
/// this process in.
///
/// This is the core's DNS-rebinding guard, kept binding on a socket that serves every request it
/// accepts by RE-ADDRESSING it: the shared endpoint applies the core's own `Host` allowlist only
/// to a request handed on AS SENT ([`super::websocket::endpoint_http`]), and the exemption for a
/// re-addressed one is written for a socket that stands for a name of the CALLER's own — a custom
/// domain, whose host no allowlist of this emulator's addresses could hold. This socket is not
/// that: it advertises this emulator's own `host:port`
/// ([`crate::state::invoke_plane_transport::announced_own_endpoint`]), so admitting only names
/// that lead back here loses nothing and keeps a page on a name somebody else's resolver points at
/// this port from being served an api's data.
///
/// The two admissible classes are the ones the SHARED plane admits, read the same way, so the two
/// addresses of one api cannot drift on it: an address of the interface this emulator's listeners
/// are bound on (`service_common::data_plane_addressing::names_the_loopback_interface` and
/// `host_names_the_bound_interface`, the tree's one reading of that question — the loopback
/// interface by any of its spellings, every name RFC 6761 reserves under it, and the address an
/// operator bound), and the api's documented endpoint through the shared plane's own reading of
/// such a host ([`super::invoke_plane_socket::addressed_api_id`], which admits only the zone AWS
/// publishes it in and the loopback zone RFC 6761 reserves). A request naming NO host names
/// nothing a resolver could point here and is admitted; one naming another api's endpoint is
/// refused, because this address is one api's whole endpoint and answers for no other.
fn addresses_this_api(api_id: &str, parts: &::http::request::Parts) -> bool {
    use ::service_common::data_plane_addressing as addressing;

    let Some(host) = parts
        .headers
        .get(::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| parts.uri.host())
    else {
        return true;
    };
    // The name itself: without the port, the root dot a name may end with, and the brackets an
    // IPv6 literal carries in an authority — so what is judged is the address it names.
    let named = addressing::host_only(host).trim_end_matches('.');
    let addressed = named.trim_start_matches('[').trim_end_matches(']');
    if named.is_empty()
        || addressing::names_the_loopback_interface(addressed)
        || addressing::host_names_the_bound_interface(addressed)
    {
        return true;
    }
    super::invoke_plane_socket::addressed_api_id(parts).as_deref() == Some(api_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host a re-addressed request names this emulator's own front door by — the one every
    /// core-owned socket of this service re-addresses at.
    const SERVICE_ENDPOINT: &str = super::super::data_plane::SERVICE_ENDPOINT_HOST;

    /// The api every row of the table below is the address of.
    const API_ID: &str = "abc1230000";

    fn parts(target: &str) -> ::http::request::Parts {
        ::http::Request::builder()
            .method("GET")
            .uri(target)
            .body(())
            .expect("the test request is well formed")
            .into_parts()
            .0
    }

    /// RULE: every request on an api's own endpoint is placed on THAT api, with the path the
    /// client wrote carried under the api's reserved data-plane endpoint and nothing of the
    /// emulator's own addressing read out of it — and a target whose own syntax would leave
    /// that endpoint is refused here, with no service asked about it.
    #[test]
    fn a_request_on_an_apis_own_endpoint_is_placed_on_that_api() {
        // The rows span what the reading generalises over: the api's root, a stage segment, a
        // stage and a route path under it, a trailing separator, a query string, the dot
        // segments an api resolves away itself, the path that names the reserved data-plane
        // marker (which is route path text here, because this address carries no addressing of
        // the emulator's own), and the escaped dot segments no reader of this plane resolves.
        let served: &[(&str, &str)] = &[
            ("/", "/"),
            ("/prod", "/prod"),
            ("/prod/orders/7", "/prod/orders/7"),
            ("/prod/", "/prod/"),
            ("/prod/orders?limit=2", "/prod/orders?limit=2"),
            ("/prod/./orders", "/prod/orders"),
            ("/prod/items/../orders", "/prod/orders"),
            ("/prod//orders", "/prod/orders"),
            ("/_aws/execute-api/other", "/_aws/execute-api/other"),
        ];
        for (target, within) in served {
            let addressed = invoke_target(API_ID, &parts(target));
            let expected = Addressed::At {
                uri: format!(
                    "https://{SERVICE_ENDPOINT}/{}/{}/{API_ID}{within}",
                    crate::state::LOCAL_ENDPOINT_PREFIX,
                    crate::state::EXECUTE_API_LABEL
                ),
                host: SERVICE_ENDPOINT.to_string(),
            };
            assert_eq!(
                addressed, expected,
                "case {target:?}: expected the request placed on {API_ID:?} as {expected:?}, \
                 got {addressed:?}"
            );
        }
        let refused: &[&str] = &[
            "/%2e/orders",
            "/%2e%2e/v2/apis",
            "/prod/%2e%2e/%2e%2e/v2/apis",
        ];
        for target in refused {
            let addressed = invoke_target(API_ID, &parts(target));
            assert_eq!(
                addressed,
                Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE),
                "case {target:?}: expected the endpoint's own refusal, got {addressed:?}"
            );
        }
    }

    /// A request carrying `host`, for the host table below.
    fn parts_at(host: &str) -> ::http::request::Parts {
        let mut builder = ::http::Request::builder().method("GET").uri("/prod/orders");
        if !host.is_empty() {
            builder = builder.header(::http::header::HOST, host);
        }
        builder
            .body(())
            .expect("the test request is well formed")
            .into_parts()
            .0
    }

    /// RULE: this address answers a request whose `Host` is an ADDRESS of this emulator — the one
    /// it advertises — or THIS api's own documented `execute-api` endpoint in a zone such a name
    /// can only lead back to this process in, and refuses every other name, so a name somebody
    /// else's resolver points at this port is served no api's data.
    #[test]
    fn only_a_host_that_leads_back_here_is_answered() {
        // The rows span what the reading generalises over: the address this socket advertises,
        // with and without a port and as a bracketed IPv6 literal, the loopback NAME, the api's
        // own documented endpoint and its FIPS spelling, the same endpoint written over the
        // loopback zone, a request carrying no host at all — against ANOTHER api's endpoint, a
        // name in a zone nobody reserves, the same labels under somebody else's zone, and this
        // service's own control-plane host, which is not an api's endpoint.
        let cases: &[(&str, bool)] = &[
            ("127.0.0.1:34567", true),
            ("127.0.0.1", true),
            ("[::1]:34567", true),
            ("localhost:34567", true),
            ("abc1230000.execute-api.us-west-2.amazonaws.com", true),
            ("abc1230000.execute-api-fips.us-west-2.amazonaws.com", true),
            ("abc1230000.execute-api.us-west-2.localhost", true),
            ("abc1230000.execute-api.us-west-2.amazonaws.com:34567", true),
            ("", true),
            ("zzz9990000.execute-api.us-west-2.amazonaws.com", false),
            ("abc1230000.execute-api.us-west-2.attacker.example.com", false),
            ("abc1230000.execute-api.amazonaws.com", false),
            ("rebound.example.com", false),
            ("apigateway.us-west-2.amazonaws.com", false),
        ];
        for (host, answered) in cases {
            let addressed = invoke_target(API_ID, &parts_at(host));
            let refused = addressed == Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE);
            assert_eq!(
                !refused, *answered,
                "case {host:?}: expected answered={answered}, got {addressed:?}"
            );
        }
    }
}
