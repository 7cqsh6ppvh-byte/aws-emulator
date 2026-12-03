// SPDX-License-Identifier: CC0-1.0

//! The TRANSPORT an HTTP api's data plane is PUBLISHED on: the core-owned socket this
//! emulator answers an api's `ApiEndpoint` at.
//!
//! `Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to this
//! URI to form a complete path to a deployed API stage" — an address a CLIENT DIALS with
//! whatever HTTP library it has, not a label it reads. What such a client takes out of the
//! answer is the body AND the fields that say what the body IS, the media type under the name
//! `Content-Type` among them; a client that reads a response's field names as RECEIVED finds
//! a field only under the spelling that was written on the wire.
//!
//! WHO WRITES THAT NAME is the transport, not the handler. A response's field names are held
//! normalised to lower case by the time any handler of this emulator has stated them, so what
//! reaches a client is whatever the HTTP/1.1 encoder serving the connection writes — and the
//! encoder behind this emulator's own front door writes those normalised bytes. An api whose
//! clients are arbitrary HTTP clients therefore cannot be published there.
//!
//! So an HTTP api's data plane is published on a socket of this service's own, which the CORE
//! owns ([`::emulator_server::Listeners::tcp_plaintext`] — the same bind interface
//! (`EMULATOR_BIND_ADDRESS`, loopback unless the operator says otherwise), port range,
//! connection caps, idle timeout and teardown as every other data plane this emulator
//! publishes), served by an HTTP/1.1 server this service configures
//! ([`crate::service::invoke_plane_socket`]) with the encoder's canonical field-name spelling
//! set. A client handed an `ApiEndpoint` on that address reads the media type, the version and
//! every other field of the answer under the name its specification states.
//!
//! ONE socket serves every HTTP api of the account, because the api is named by the PATH: the
//! endpoint announced on it carries the api's own id behind the reserved data-plane marker
//! (`/_aws/execute-api/{api-id}`), which is the addressing this emulator's front door serves
//! an api's data plane at, so a request arriving here is placed on the api its path names and
//! answered by the same records
//! ([`crate::service::invoke_plane_socket`]). That socket also answers for the api's own
//! `execute-api` host for a client that resolves it ([`crate::state::execute_api_host_in_zone`],
//! the addressing `Api$ApiEndpoint` documents), placing such a request on the api its leading
//! label names, exactly as the front door does. The socket is opened by the first api create
//! that needs one (there is nothing to serve before then) and is never re-opened, so a URL a
//! client is holding keeps naming the address that serves it; its life is the store's, and
//! dropping the store closes the port.
//!
//! The address announced is not a NAME: what is published is the `host:port` the core's
//! listener landed on — an address literal on the interface the core binds — with the api's
//! own id behind the reserved data-plane path ([`crate::state::LOCAL_ENDPOINT_PREFIX`], the
//! addressing this socket and this emulator's front door both serve). A client DIALS the
//! published value as it stands, and nothing on the machine this emulator runs on resolves a
//! name this service invented, so a name of its own is announced nowhere — exactly as this
//! service's other core-owned addresses are published
//! ([`super::websocket_transport::announced_endpoint`] for a WebSocket api,
//! `crate::state::portal_preview_url` for a portal's site).
//!
//! ## The api's OWN endpoint, beside the shared plane
//!
//! Naming the api in the PATH composes for a value a client APPENDS to — `Api$ApiEndpoint`, "the
//! stage name is typically appended to this URI" — and composes for nothing else. An artifact
//! that states ONE AUTHORITY and no path of this emulator's own, which is what an exported
//! OpenAPI document's Server Object is, has no segment to spend on saying which api the request
//! is for: a reader of it dials the authority and appends only the document's own base path. So
//! an api that must be advertised in such an artifact is given a socket of its own
//! ([`InvokePlaneTransport::own_endpoint`], opened by
//! [`crate::service::api_endpoint_socket::ensure_published`]) whose WHOLE path space is that one
//! api's invoke path, and the artifact names that address ([`announced_own_endpoint`]) — the same
//! reading a WEBSOCKET api's endpoint already follows, where the socket an api is served on IS
//! that api's whole endpoint.

use std::collections::BTreeMap;
use std::sync::Arc;

use ::emulator_server::ResourceListener;
use ::service_common::published_data_planes::PublishedPlanes;

/// The `host:port` a core listener is addressed by — re-exported from the one registry every
/// kind of core-owned socket of this service shares, so a caller of this module reads an
/// address the same way the WEBSOCKET transport does.
pub use super::listener_registry::authority_of;

/// The key the ONE socket of this plane is registered under: the plane is the account's, not
/// one api's, so the registry that keys a socket by its record holds this one under a name of
/// the plane itself.
const PLANE_KEY: &str = "http-api-data-plane";

/// The socket this service publishes every HTTP api's data plane on.
///
/// A field of [`crate::state::ComAmazonawsApigatewayv2Apigatewayv2State`] rather than a store
/// of its own, for the reason the WebSocket transport is one
/// ([`crate::state::websocket_transport`]): the records that say which apis exist and the
/// address those apis announce are read under ONE lock and cannot drift apart.
#[derive(Debug, Default)]
pub struct InvokePlaneTransport {
    /// The listener itself, held in the registry both other kinds of core-owned socket of this
    /// service are kept in ([`super::listener_registry`]). Holding the handle is what keeps the
    /// port open.
    listeners: super::listener_registry::ListenerRegistry,
    /// The socket each api's OWN endpoint is served on, keyed by `ApiId`: the address whose
    /// WHOLE PATH SPACE is that one api's invoke path ([`crate::service::api_endpoint_socket`]),
    /// which is the address an artifact that states ONE authority and no path of its own can
    /// name. Each entry holds the api's socket and the engine-wide record of who answers at its
    /// address, so forgetting the api closes the port AND withdraws the record
    /// ([`OwnEndpoint`]) — an api's socket is the api's, unlike the account's shared plane,
    /// whose record lives as long as the store does.
    own_endpoints: BTreeMap<String, OwnEndpoint>,
}

/// One api's OWN endpoint: the address it is served at, the engine-wide record that says which
/// service answers there, and the handle whose life the port's is.
pub struct OwnEndpoint {
    /// The `host:port` a client dials, which is what an artifact of the api advertises.
    authority: String,
    /// The engine-wide record of which service answers at [`Self::authority`]
    /// (`service_common::published_data_planes`), withdrawn when this handle is dropped.
    /// `None` on an engine that vends none.
    published: Option<PublishedPlanes>,
    /// The listener itself. Never read: it is held because dropping it closes the port.
    _listener: Arc<ResourceListener>,
}

/// Withdraws the engine-wide record WITH the port: the listener closes when this handle is
/// dropped, so nothing answers at that address any more and a client that dials it must not be
/// routed as though something did — the idiom every service that publishes a per-resource
/// address follows (`service_com_amazonaws_lambda_awsgirapiservice::state::function_url_endpoint`).
impl Drop for OwnEndpoint {
    fn drop(&mut self) {
        if let Some(published) = &self.published {
            published.withdraw(&self.authority);
        }
    }
}

/// By hand, because a `ResourceListener` is a live socket and carries no `Debug` of its own:
/// what is diagnosable about an endpoint is the address it announced.
impl std::fmt::Debug for OwnEndpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OwnEndpoint")
            .field("authority", &self.authority)
            .finish_non_exhaustive()
    }
}

impl InvokePlaneTransport {
    /// The `host:port` this plane is published at, or `None` while no socket has been opened
    /// for it.
    pub fn published(&self) -> Option<String> {
        self.listeners.authority(PLANE_KEY)
    }

    /// Remember the listener this plane is published on, and answer the `host:port` it landed
    /// on — the authority every api's `ApiEndpoint` is then announced over.
    pub fn remember_listener(&mut self, listener: Arc<ResourceListener>) -> String {
        self.listeners.remember(PLANE_KEY, listener)
    }

    /// The `host:port` `api_id`'s OWN endpoint is served at, or `None` while no socket has been
    /// opened for that api.
    pub fn own_endpoint(&self, api_id: &str) -> Option<String> {
        self.own_endpoints
            .get(api_id)
            .map(|endpoint| endpoint.authority.clone())
    }

    /// Remember the listener `api_id`'s own endpoint is served on, RECORD that this service
    /// answers at the address it landed on, and answer that `host:port` — the authority an
    /// artifact of that api advertises it at ([`announced_own_endpoint`]).
    ///
    /// The record and the port are acquired together here and released together in
    /// [`OwnEndpoint`]'s `Drop`, so no address this service published can outlive the socket
    /// answering at it: nobody can read a service off a `host:port`, so the one register such a
    /// reader looks in (`service_common::published_data_planes`) must say nothing about an
    /// address that has gone.
    ///
    /// Any socket this api already held is dropped FIRST, before the new address is recorded, so
    /// the old handle's withdrawal cannot take the record the new one just published — which is
    /// what a port the operating system has handed out a second time would otherwise do.
    pub fn remember_own_endpoint(
        &mut self,
        api_id: &str,
        listener: Arc<ResourceListener>,
        published: Option<PublishedPlanes>,
    ) -> String {
        self.own_endpoints.remove(api_id);
        let authority = authority_of(&listener);
        if let Some(published) = &published {
            published.publish(&authority, crate::ROUTE_KEY);
        }
        self.own_endpoints.insert(
            api_id.to_string(),
            OwnEndpoint {
                authority: authority.clone(),
                published,
                _listener: listener,
            },
        );
        authority
    }

    /// Close the socket `api_id`'s own endpoint was served on, and withdraw the engine-wide
    /// record of it — what an api being DELETED does to its address, and what a create or import
    /// REFUSED after the socket was opened does to the one it opened. Dropping the handle
    /// ([`OwnEndpoint`]) closes the port, severs every connection that was open on it and
    /// forgets the address, so the one an api's artifacts advertised stops answering and stops
    /// being named as this service's.
    ///
    /// The account's shared plane socket is NOT this api's and stays open: every other api of
    /// the account is still published on it.
    pub fn forget_own_endpoint(&mut self, api_id: &str) {
        self.own_endpoints.remove(api_id);
    }
}

/// The address an api's OWN endpoint socket is dialled at: the scheme the api's `ProtocolType`
/// is invoked over ([`crate::state::execute_api_scheme`]) over the `host:port` that socket
/// landed on, and NO path at all.
///
/// The counterpart of [`announced_endpoint`] for an artifact that can carry no path of this
/// emulator's own. `Api$ApiEndpoint` is a value "the stage name is typically appended to", so an
/// api named in the PATH of a shared address still composes; an exported OpenAPI document's
/// Server Object is not that — a reader of it dials the url's authority and appends only the
/// document's own base path, so every segment of the url is the API's. An address serving
/// exactly ONE api needs no segment to say whose request it is, which is why that artifact names
/// this socket ([`crate::service::api_endpoint_socket`], which serves the whole path space of
/// this address as that api's invoke path).
///
/// `authority` is the `host:port` the core's listener reports ([`authority_of`]), carried over
/// unchanged, so the value is dialable as it stands.
pub fn announced_own_endpoint(authority: &str, protocol_type: &str) -> String {
    format!(
        "{}://{authority}",
        crate::state::execute_api_scheme(protocol_type)
    )
}

/// The `ApiEndpoint` an HTTP api announces on the socket this plane is published at: the
/// address that socket landed on, with the api's own id behind the reserved data-plane path
/// ([`crate::state::api_data_plane_endpoint`], the one place that spells an announced URI over
/// an address of this emulator).
///
/// `Api$ApiEndpoint` is "The URI of the API, of the form
/// `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically appended to this
/// URI to form a complete path to a deployed API stage" — a value whose whole purpose is that
/// a client DIALS it. AWS's own form is a NAME, and AWS answers for it; a name of this
/// emulator's own minting is answered for by no resolver on the machine it runs on, so what is
/// published is the socket's own address and the api is named in the path under it — the path
/// this socket serves ([`crate::service::invoke_plane_socket`]) and the one this emulator's
/// front door serves the same api at. Appending `/{stage}/{route-path}` to the value is still
/// the complete invoke path.
///
/// `authority` is the `host:port` the core's listener reports ([`authority_of`]), carried over
/// unchanged: the port is the one this plane answers on, and the host is the address the core
/// bound, so the value is dialable as it stands.
pub fn announced_endpoint(authority: &str, api_id: &str) -> String {
    crate::state::api_data_plane_endpoint(authority, api_id, crate::state::HTTP_PROTOCOL_TYPE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the endpoint announced on this plane's socket is the HTTP api scheme over the
    /// ADDRESS that socket landed on — a `host[:port]` a client dials as given, never a name
    /// this emulator minted — with the api named behind the reserved data-plane path.
    #[test]
    fn an_announced_endpoint_names_the_api_under_the_address_its_socket_landed_on() {
        // The rows span what the reading generalises over: the address a core listener
        // reports (an IPv4 literal, a bracketed IPv6 one, a loopback name, an operator's own
        // name, and one carrying no port at all) and the api id.
        let cases: &[(&str, &str, &str)] = &[
            (
                "127.0.0.1:34567",
                "abc1230000",
                "https://127.0.0.1:34567/_aws/execute-api/abc1230000",
            ),
            (
                "[::1]:8443",
                "zzz9990000",
                "https://[::1]:8443/_aws/execute-api/zzz9990000",
            ),
            (
                "localhost:9297",
                "0123456789",
                "https://localhost:9297/_aws/execute-api/0123456789",
            ),
            (
                "127.0.0.42:41",
                "mixedcase00",
                "https://127.0.0.42:41/_aws/execute-api/mixedcase00",
            ),
            (
                "127.0.0.1",
                "abc1230000",
                "https://127.0.0.1/_aws/execute-api/abc1230000",
            ),
        ];
        for (authority, api_id, expected) in cases {
            let announced = announced_endpoint(authority, api_id);
            assert_eq!(
                announced, *expected,
                "case {authority:?}: expected {expected:?}, got {announced:?}"
            );
            // The authority a client dials is the address the socket landed on, carried over
            // unchanged: a published address is dialled AS GIVEN, so no label of it is this
            // service's to mint.
            let dialled = announced
                .split_once("://")
                .map(|(_scheme, rest)| rest.split('/').next().unwrap_or_default())
                .unwrap_or_default();
            assert_eq!(
                dialled, *authority,
                "case {authority:?}: expected the socket's own address, got {dialled:?}"
            );
            // And the api is recoverable from the path, which is where this form names it, so
            // appending the stage name reaches a deployed stage of THIS api.
            let path = announced
                .split_once("://")
                .and_then(|(_scheme, rest)| rest.find('/').map(|at| rest[at..].to_string()))
                .unwrap_or_default();
            assert_eq!(
                path,
                format!(
                    "/{}/{}/{api_id}",
                    crate::state::LOCAL_ENDPOINT_PREFIX,
                    crate::state::EXECUTE_API_LABEL
                ),
                "case {authority:?}: expected the api behind the reserved data-plane path, got \
                 {path:?}"
            );
        }
    }

    /// RULE: the address an api's OWN endpoint socket is advertised at is the scheme that api
    /// is dialled over, the `host:port` its socket landed on, and NO path at all — so a reader
    /// that appends one base path to it addresses the api and nothing of this emulator's own.
    #[test]
    fn an_own_endpoint_is_the_sockets_address_with_no_path_of_the_emulators_own() {
        // The rows span what the reading generalises over: the address a core listener reports
        // (an IPv4 literal, a bracketed IPv6 one, a loopback name, and one carrying no port at
        // all) and the two values `ProtocolType` holds, whose schemes differ.
        let cases: &[(&str, &str, &str)] = &[
            (
                "127.0.0.1:34567",
                crate::state::HTTP_PROTOCOL_TYPE,
                "https://127.0.0.1:34567",
            ),
            (
                "[::1]:8443",
                crate::state::HTTP_PROTOCOL_TYPE,
                "https://[::1]:8443",
            ),
            (
                "localhost:9297",
                crate::state::HTTP_PROTOCOL_TYPE,
                "https://localhost:9297",
            ),
            (
                "127.0.0.1",
                crate::state::HTTP_PROTOCOL_TYPE,
                "https://127.0.0.1",
            ),
            (
                "127.0.0.1:34567",
                crate::state::WEBSOCKET_PROTOCOL_TYPE,
                "wss://127.0.0.1:34567",
            ),
        ];
        for (authority, protocol_type, expected) in cases {
            let announced = announced_own_endpoint(authority, protocol_type);
            assert_eq!(
                announced, *expected,
                "case {authority:?} / {protocol_type}: expected {expected:?}, got {announced:?}"
            );
            // The whole value is the scheme and the address: appending a base path to it names
            // a path of the API's, because no segment of this emulator's own stands in between.
            let after_scheme = announced
                .split_once("://")
                .map(|(_scheme, rest)| rest)
                .unwrap_or_default();
            assert_eq!(
                after_scheme, *authority,
                "case {authority:?} / {protocol_type}: expected the socket's own address and no \
                 path, got {after_scheme:?}"
            );
        }
    }
}
