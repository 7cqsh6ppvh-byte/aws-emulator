// SPDX-License-Identifier: CC0-1.0

//! The SOCKET a custom domain name is reached on, and which api stage a request made there
//! is served by.
//!
//! `CreateDomainName` mints an address a client DIALS: "the domain name associated with the
//! regional endpoint for this custom domain name" (`DomainNameConfiguration$
//! ApiGatewayDomainName`) is the value a caller points its own DNS record at, and what a
//! client then sends a request to. An `ApiMapping` of that domain name says what answers
//! there — "the API mapping key" and the `{ApiId, Stage}` it binds — so a request to the
//! domain, optionally under a mapping key, is served exactly as the api's own `execute-api`
//! endpoint serves it.
//!
//! A name under API Gateway's own zone resolves to nothing on the machine this emulator runs
//! on, so each domain name is given a socket of the EMULATOR's own
//! ([`crate::state::domain_name_transport`]) and publishes the `host:port` that socket
//! answers on. This module is the handler the core hands each connection accepted there:
//!
//! 1. encryption is negotiated in band, because the address is published for `https` callers
//!    and the handshake's first bytes have to be read by this socket to tell a TLS client
//!    from a plaintext one ([`::service_common::in_band_tls`] states that reading);
//!
//!    a TLS connection is terminated HERE, under the certificate Certificate Manager holds
//!    for the `CertificateArn` the addressed endpoint names: "an AWS-managed certificate that
//!    will be used by the edge-optimized endpoint for this domain name. AWS Certificate
//!    Manager is the only supported source" (`DomainNameConfiguration$CertificateArn`), so
//!    the certificate a client of the custom domain is presented is that one and no other.
//!    The core's own TLS server presents the EMULATOR's certificate and takes no other
//!    ([`::emulator_server::TlsUpgrader`]), so it serves only the connections this address
//!    has no certificate of the account's for — a certificate ACM issued rather than one a
//!    caller imported key material for, and one whose material the directory no longer
//!    holds. Nothing is invented for those.
//!
//!    The material is read from the ONE shared directory the certificate's owner writes
//!    ([`::service_common::acm_certificate_key_material`]) and never leaves this process: it
//!    is held in memory, used to answer a handshake, and named in no log. It is read PER
//!    CONNECTION, off the record this socket serves, so a `CertificateArn` an
//!    `UpdateDomainName` swapped is presented on the next handshake; and WHICH certificate is
//!    presented follows the name the `ClientHello` asks for (RFC 6066 §3), through the one
//!    selection every presenting service of this tree shares
//!    ([`::service_common::acm_certificate_termination`]);
//! 2. the request is read, bounded and handed on by the one HTTP endpoint both core-owned
//!    sockets of this service share ([`super::websocket::endpoint_http`]);
//! 3. before it is handed on, it is RE-ADDRESSED: an invoke is addressed at this emulator's own
//!    front door with THIS RECORD'S NAME carried in the reserved path namespace and the path
//!    and query the client sent left exactly as they arrived ([`addressed_target`]) — the same
//!    addressing a client that resolves no such name writes for itself. The record's own
//!    statement of what answers under it — the routing rule whose conditions the request meets,
//!    or the api mapping whose base path its path begins with, as the record's `RoutingMode`
//!    admits ([`super::domain_name_routing`]) — decides the api and stage, which is what makes
//!    the answer the stage's own, with its routes, authorizers, throttles, CORS configuration
//!    and integrations all applied by [`super::invoke`]. A request the record answers nothing
//!    for reaches no api at all and is refused `403`, the status API Gateway's front door turns
//!    such a request away with.
//!
//! The record's statements are read PER REQUEST, so a rule or a mapping created or deleted
//! after the connection was opened decides the next request on it; and the domain name is read
//! by the KEY its record is stored under, which never changes, so the socket always serves the
//! record a client dialled the address of.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ::emulator_server::{ListenerConn, NativeHandler, TlsUpgrader};
use ::service_common::acm_certificate_key_material::{
    CertificateKeyMaterial, CertificateKeyMaterialDirectory,
};
use ::service_common::in_band_tls::{Prefixed, TLS_RECORD_FIRST_BYTE};
use ::smithy_server_runtime::EmbeddedEmulator;
use ::tokio::io::AsyncReadExt as _;

use super::websocket::endpoint_http::{Addressed, Readdress};
use crate::state::ComAmazonawsApigatewayv2Apigatewayv2State as ServiceStore;

// WHICH statement of the record answers a request — a routing rule of it or one of its api
// mappings, as its `RoutingMode` admits. A child of THIS module because the api-mapping half
// of that reading ([`matching_mapping`]) lives here and both front doors of a custom domain
// name already ask it here; its file sits beside this one rather than in a directory of its
// own, which is what the path says.
#[path = "domain_name_routing.rs"]
pub(in crate::service) mod routing;

/// The status API Gateway's front door turns a request away with when it reaches no api of
/// the account — here, a path no api mapping of the domain name answers to — and the sentence
/// it carries, which is the one every refusal of this service's data planes carries
/// (`super::data_plane::FORBIDDEN_MESSAGE`).
const FORBIDDEN: u16 = super::data_plane::FORBIDDEN_STATUS;
const FORBIDDEN_MESSAGE: &str = super::data_plane::FORBIDDEN_MESSAGE;

/// The status a request whose `Host` is not the name this address was published for is
/// answered with — the status for a request that reached a server unwilling to answer for the
/// authority it named (RFC 9110 §15.5.22) — and the sentence beside it.
const MISDIRECTED_REQUEST: u16 = 421;
const NOT_THIS_DOMAIN_NAME: &str = "Misdirected Request";

/// How long the whole PRE-REQUEST phase on this address may take — the first byte a client
/// sends, and the TLS handshake that byte begins — matching the deadline the core puts on a
/// handshake its own TLS server runs: a client that completes TCP and then sends nothing, or
/// stalls part way through the handshake, cannot hold the connection permit the core issued
/// for it.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);

/// How many DISTINCT certificates ONE connection loads key material for.
///
/// A connection presents one certificate, chosen by the name the `ClientHello` asked for, so
/// what this bounds is the SELECTION the choice is made over: the loading a single connection
/// costs is capped by a constant rather than by how many configuration entries a caller sent.
/// It is the shared ceiling on how many certificates ONE resource can reference at all
/// ([`::service_common::acm_certificate_associations::MAX_CERTIFICATES_PER_RESOURCE`], the
/// ceiling this service already resolves a request's certificates under), so no certificate a
/// domain name can actually hold is left out of the selection.
const MAX_CERTIFICATES_PRESENTED: usize =
    ::service_common::acm_certificate_associations::MAX_CERTIFICATES_PER_RESOURCE;

/// Open the socket `domain_name` is reached on, answering the socket itself and the
/// `host:port` it landed on — the address that record publishes as its `ApiGatewayDomainName`.
///
/// The core owns the socket, the interface, the port and the connection caps; this hands it
/// the handler and answers the HANDLE, which the caller remembers on this service's own store
/// once the record is written ([`crate::state::domain_name_transport`]) — so a create that is
/// refused after this point leaves nothing listening and displaces no socket another domain
/// name holds. Dropping the handle closes the port. `Err` when this service was mounted on an
/// engine with no listener surface, or when the core could not bind: the caller then falls
/// back to the name API Gateway's own zone would carry, which no client on this machine
/// resolves.
///
/// `callback` is the in-process transport a request accepted there is served over — the handle
/// the operation that mints the domain name is given (`OperationContext::callback`), kept for
/// the socket's whole life because a request arriving on it is served by this emulator's own
/// front door.
pub async fn open_for_domain_name<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: EmbeddedEmulator,
    domain_name: &str,
) -> Result<Opened, String> {
    let shared = (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .ok_or_else(|| "this emulator's engine has no listener surface".to_string())?;
    let state = crate::state::service_state(engine)
        .ok_or_else(|| "this emulator's engine does not carry this service's store".to_string())?;
    let listeners = shared.listeners();
    let handler = DomainNameSocket {
        state: state.clone(),
        domain_name: domain_name.to_string(),
        callback,
        // The shared directory the key material of the certificate this domain name PRESENTS
        // lives in: that certificate is Certificate Manager's resource, in that service's
        // store, which this one cannot see.
        key_material: crate::state::domain_name_transport::certificate_key_material_directory(
            engine,
        ),
        // The core's own TLS server, for a client that dialled `https` where this address has
        // no certificate of the account's to present. A core that cannot prepare it leaves
        // this `None`, and such a client is then refused at the first byte rather than being
        // answered in the clear.
        upgrader: listeners.tls_upgrader().ok(),
    };
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one built
    // with no IO driver, which is what a host that drives this emulator in process may hand a
    // request — leaves this create without an address of its own instead of taking the request
    // down with it.
    let opened = ::tokio::spawn(async move { listeners.tcp_plaintext(handler).await }).await;
    let listener = match opened {
        Ok(Ok(listener)) => Arc::new(listener),
        Ok(Err(error)) => {
            return Err(format!(
                "the custom domain name's socket could not be opened: {error}"
            ))
        }
        Err(error) => {
            return Err(format!(
                "the custom domain name's socket could not be opened on this runtime: {error}"
            ))
        }
    };
    let authority = crate::state::domain_name_transport::authority_of(&listener);
    ::tracing::info!(
        %domain_name,
        %authority,
        "opened the socket a custom domain name is reached on"
    );
    Ok(Opened {
        authority,
        listener,
    })
}

/// The socket one custom domain name is reached on, before the record that owns it is written:
/// the address it landed on, and the handle whose life is that record's.
pub struct Opened {
    /// The `host:port` a client dials, which is what the record publishes.
    pub authority: String,
    /// The listener itself. Dropping it closes the port, which is what a create refused after
    /// the socket was opened does.
    pub listener: Arc<::emulator_server::ResourceListener>,
}

/// The handler the core hands each connection accepted on ONE custom domain name's socket.
///
/// It carries the shared store (so every request reads the records the control plane writes),
/// the key the domain name is stored under, and the in-process transport the request is served
/// over.
struct DomainNameSocket {
    state: ::engine::ServiceState<ServiceStore>,
    domain_name: String,
    callback: EmbeddedEmulator,
    /// The shared directory the serving material of an imported Certificate Manager
    /// certificate lives in, and `None` on an engine that carries none.
    key_material: Option<::engine::ServiceState<CertificateKeyMaterialDirectory>>,
    upgrader: Option<TlsUpgrader>,
}

impl NativeHandler for DomainNameSocket {
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        // Owned clones before the future: the core's handler contract hands back a `'static`
        // future, so nothing may borrow `&self` across it.
        let state = self.state.clone();
        let domain_name = self.domain_name.clone();
        let callback = self.callback.clone();
        let upgrader = self.upgrader.clone();
        let key_material = self.key_material.clone();
        Box::pin(async move {
            let Some(conn) =
                negotiated(conn, &state, &domain_name, key_material.as_ref(), upgrader).await
            else {
                return;
            };
            let readdress: Readdress = Arc::new(move |parts: &::http::request::Parts| {
                invoke_target(&state, &domain_name, parts)
            });
            super::websocket::endpoint_http::serve_readdressed(
                callback,
                conn,
                Some(readdress),
                // Every request this address serves is an invoke of an api of this account:
                // the api mapping the request's base path matches names the api and the stage
                // ([`invoke_target`]) and a path no mapping answers is refused above, so a
                // request a browser sent from another site is served here and recorded as
                // having been, and the api's own `CorsConfiguration` decides the decoration of
                // the answer.
                super::websocket::endpoint_http::Arrival::ApiDataPlane,
            )
            .await;
        })
    }
}

/// The connection with encryption negotiated: terminated HERE under the certificate the
/// record's addressed endpoint names, handed to the core's own TLS server when this address
/// holds no material for any certificate the record names, and read as it stands when the
/// client sent its request in the clear.
///
/// `None` when there is nothing to serve on the connection: a client that sent nothing, a TLS
/// handshake that was not completed, and a TLS connection on an emulator with no certificate
/// to present and no TLS server of its own prepared.
///
/// The protocol versions are the library's defaults, TLS 1.2 and TLS 1.3. `SecurityPolicy` is
/// a MINIMUM — the service serves a domain name under
/// [`crate::state::ENFORCED_SECURITY_POLICY`] only, and every version negotiated here is at
/// or above it — so no record's policy admits a version this address would refuse.
async fn negotiated(
    mut conn: ListenerConn,
    state: &::engine::ServiceState<ServiceStore>,
    domain_name: &str,
    key_material: Option<&::engine::ServiceState<CertificateKeyMaterialDirectory>>,
    upgrader: Option<TlsUpgrader>,
) -> Option<ListenerConn> {
    // ONE deadline over the whole pre-request phase, taken before the first read: a client
    // that completes TCP and then sends nothing — or stalls part way through the handshake —
    // cannot hold the connection permit the core issued for it for longer than this. The
    // discriminator read is inside it, because an accepted connection that never sends a byte
    // is exactly the stall this bound exists for, and the key loading the certificate
    // selection needs is too (how many certificates it loads at all is capped by
    // [`MAX_CERTIFICATES_PRESENTED`]).
    let deadline = ::tokio::time::Instant::now() + HANDSHAKE_DEADLINE;
    let mut first = [0u8; 1];
    match ::tokio::time::timeout_at(deadline, conn.read(&mut first)).await {
        Ok(Ok(1)) => {}
        _ => return None,
    }
    let prefixed: ListenerConn = Box::new(Prefixed::new(first.to_vec(), conn));
    if first[0] != TLS_RECORD_FIRST_BYTE {
        return Some(prefixed);
    }
    let certificates = presented_certificates(state, domain_name, key_material);
    let Some(config) =
        ::service_common::acm_certificate_termination::server_config(&certificates, &[], None)
    else {
        // No certificate of the account's to present: the connection is served by the core's
        // own TLS server, under the emulator's own certificate. Nothing is invented for it.
        let upgrader = upgrader?;
        // ALPN `None`: a client of this address offers `http/1.1` or nothing, and what follows
        // is HTTP/1.1 either way. Under the SAME deadline, so a handshake the core's server
        // drives is bounded exactly like one this address drives itself.
        return match ::tokio::time::timeout_at(deadline, upgrader.accept(prefixed, None)).await {
            Ok(Ok((upgraded, _negotiated))) => Some(upgraded),
            Ok(Err(error)) => {
                ::tracing::debug!(
                    %error,
                    "a TLS handshake on a custom domain name's own address was not completed \
                     by the core's TLS server"
                );
                None
            }
            Err(_timed_out) => None,
        };
    };
    let acceptor = ::tokio_rustls::TlsAcceptor::from(config);
    match ::tokio::time::timeout_at(deadline, acceptor.accept(prefixed)).await {
        Ok(Ok(stream)) => Some(Box::new(stream) as ListenerConn),
        Ok(Err(error)) => {
            ::tracing::debug!(
                %error,
                "a TLS handshake on a custom domain name's own address was not completed"
            );
            None
        }
        Err(_timed_out) => None,
    }
}

/// The serving material of each certificate the record `domain_name` names, in the order its
/// `DomainNameConfigurations` name them, each certificate only once and at most
/// [`MAX_CERTIFICATES_PRESENTED`] of them, skipping every certificate this emulator holds no
/// material for.
///
/// Empty for a record this store no longer holds, for one whose endpoints name no certificate,
/// and for certificates Certificate Manager ISSUED rather than ones a caller imported key
/// material for — no private key for those exists anywhere here.
///
/// The work ONE connection costs is therefore capped by a constant rather than by how many
/// configuration entries the caller sent: a list naming the same certificate many times loads
/// it once, and a longer list than a domain name can reference at all is cut to the ceiling.
///
/// LOCK ORDER: this service's own store first and the shared directory second, which is the
/// order that directory documents; neither is held while the handshake runs.
fn presented_certificates(
    state: &::engine::ServiceState<ServiceStore>,
    domain_name: &str,
    key_material: Option<&::engine::ServiceState<CertificateKeyMaterialDirectory>>,
) -> Vec<Arc<CertificateKeyMaterial>> {
    let certificate_arns: Vec<String> = {
        let store = state.lock();
        let Some(record) = store.domain_names.get(domain_name) else {
            return Vec::new();
        };
        let mut seen: ::std::collections::BTreeSet<&str> = ::std::collections::BTreeSet::new();
        record
            .configurations
            .iter()
            .filter_map(|endpoint| endpoint.certificate_arn.as_deref())
            .filter(|arn| seen.insert(arn))
            .take(MAX_CERTIFICATES_PRESENTED)
            .map(str::to_string)
            .collect()
    };
    let Some(directory) = key_material else {
        return Vec::new();
    };
    let directory = directory.lock();
    certificate_arns
        .iter()
        .filter_map(|arn| directory.material(arn))
        .collect()
}

/// Where a request `parts` addresses goes on the custom domain name `domain_name`: the stage
/// its api mapping names, addressed at this emulator's own front door, with the query string
/// the client sent carried on unchanged.
///
/// Two things are refused here, and nothing else is:
///
/// * a `Host` this socket does not stand for ([`addressed_to_this_domain_name`]). The address
///   is published for ONE domain name, and what a client sends as `Host` is the name it
///   resolved — so the name this socket serves, and the loopback address the socket itself
///   landed on, are the two fields it answers for;
/// * a request no statement of the record answers ([`addressed_target`]), which reaches no
///   api of the account.
fn invoke_target(
    state: &::engine::ServiceState<ServiceStore>,
    domain_name: &str,
    parts: &::http::request::Parts,
) -> Addressed {
    if !addressed_to_this_domain_name(domain_name, parts) {
        return Addressed::Refused(MISDIRECTED_REQUEST, NOT_THIS_DOMAIN_NAME);
    }
    let store = state.lock();
    let Some(record) = store.domain_names.get(domain_name) else {
        return Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE);
    };
    addressed_target(
        record,
        &parts.uri,
        &parts.headers,
        // Which PLANE of this service the selected statement's api belongs to, read off the
        // same store the record came from: an HTTP api's routes are served by
        // [`super::invoke`], and a WEBSOCKET api's handshake by its own transport
        // ([`super::websocket`]).
        &|api_id: &str| {
            store
                .apis
                .get(api_id)
                .is_some_and(|api| api.protocol_type == crate::state::HTTP_PROTOCOL_TYPE)
        },
    )
}

/// Whether the `Host` of `parts` names what this socket stands for: the domain name it was
/// opened for (a wildcard record standing for one label under its own suffix included, as
/// `DomainName$DomainName` admits one), or the loopback address the socket landed on — which
/// is what a client that was handed the published `host:port` sends.
///
/// This is the socket's OWN reading of the field the core's HTTP listeners run an allowlist of
/// the emulator's own addresses over: a custom domain name exists to be addressed by a name of
/// the CUSTOMER's choosing, which no allowlist of this emulator's addresses can hold, so the
/// name this address was published for is what the field is checked against instead.
///
/// A DNS name is compared case-insensitively (RFC 4343) and without the port, which names the
/// address rather than the name.
fn addressed_to_this_domain_name(domain_name: &str, parts: &::http::request::Parts) -> bool {
    let host = parts
        .headers
        .get(::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| parts.uri.host())
        .map(::service_common::data_plane_addressing::host_only)
        .unwrap_or_default();
    if host.is_empty() {
        return false;
    }
    ::emulator_server::is_loopback_host(host) || host_names_domain_name(domain_name, host)
}

/// Whether `host` is the name the record `domain_name` stands for: the name itself, compared
/// case-insensitively as a DNS name is (RFC 4343), or ONE label under the suffix of a wildcard
/// record — `*.example.com` is the name `shop.example.com` resolves, and `a.b.example.com` is
/// not under it (`DomainName$DomainName` admits a wildcard name).
///
/// `pub(super)` because both front doors of a custom domain name ask it: this socket, of the
/// one record its address was published for, and the data plane that looks a record up by the
/// host a request addressed ([`super::invoke::custom_domain_arrival`]). `host` is a host with
/// no userinfo or port.
pub(super) fn host_names_domain_name(domain_name: &str, host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.eq_ignore_ascii_case(domain_name) {
        return true;
    }
    // A wildcard domain name stands for ONE label under its own suffix: `*.example.com` is the
    // name `shop.example.com` resolves, and `a.b.example.com` is not under it.
    let Some(suffix) = domain_name.strip_prefix(WILDCARD_LABEL) else {
        return false;
    };
    if suffix.is_empty() {
        return false;
    }
    let under = host.to_ascii_lowercase();
    let suffix = suffix.to_ascii_lowercase();
    under
        .strip_suffix(&suffix)
        .and_then(|label| label.strip_suffix('.'))
        .is_some_and(|label| !label.is_empty() && !label.contains('.'))
}

/// The leading label a wildcard custom domain name stands for every single label with.
const WILDCARD_LABEL: &str = "*.";

/// The record of `records` that `host` names, MOST SPECIFIC first, or `None` for a host no
/// record of the account stands for.
///
/// An account may hold both a record NAMED the host and a wildcard record that also stands for
/// it (`DomainName$DomainName` admits a wildcard name), and the name itself is what a client
/// resolving that host reaches: a wildcard record stands for the labels nothing else is named
/// for. Without that order the record a request reaches would follow the order the store keys
/// its records in, which is no statement about addressing at all.
///
/// WHICH host stands for a record at all is [`host_names_domain_name`], the one reading every
/// front door of a custom domain name makes; this is the one statement of which RECORD a host
/// reaches when more than one stands for it, shared by the data plane's own arrival
/// ([`super::invoke::custom_domain_arrival`]) and by the `@connections` endpoint reading
/// ([`super::connections_endpoint`]). `host` is a host with no userinfo or port.
pub(in crate::service) fn record_named_by_host<'s>(
    records: &'s ::std::collections::BTreeMap<String, crate::state::DomainName>,
    host: &str,
) -> Option<&'s crate::state::DomainName> {
    // A DNS name is compared case-insensitively (RFC 4343) and without the root's trailing dot,
    // exactly as the shared reading above compares one.
    let named = host.trim_end_matches('.');
    // ONE pass over the records the control plane wrote: the record NAMED the host answers as
    // soon as it is seen, and the first record that merely STANDS FOR the host is held in case
    // none is named it.
    let mut covering = None;
    for record in records.values() {
        if record.domain_name.eq_ignore_ascii_case(named) {
            return Some(record);
        }
        if covering.is_none() && host_names_domain_name(&record.domain_name, host) {
            covering = Some(record);
        }
    }
    covering
}

/// Where a request addressed at `target` goes on the record `record`: the PURE reading the
/// socket's decision above is made of, so what a request is re-addressed at is decided in one
/// place.
///
/// An INVOKE OF AN HTTP API this record answers is re-addressed at this emulator's own front
/// door with the record's own NAME carried in the reserved path namespace and the path and
/// query the client sent left exactly as they arrived ([`readdressed_at_the_carried_name`]):
/// that is the SAME addressing a client that resolves no such name writes to this emulator's
/// endpoint ([`super::invoke::custom_domain_arrival`]), so one reading of the record resolves
/// every front door of a custom domain name, and the path the client wrote reaches the api with
/// nothing consumed out of it — which is what the integration's event reports as the request's
/// path ([`super::invoke::reported_path`]).
///
/// TWO kinds of request are placed at the API ENDPOINT the selected statement names instead,
/// because neither is an invoke of an HTTP api's route and the plane that answers each reads
/// that addressing rather than the carried name:
///
/// * the `@connections` space, whose operations are ApiGatewayManagementApi's, published on the
///   COMPLETE path to a deployed stage ("the stage name is typically appended to this URI to
///   form a complete path to a deployed API stage", `Api$ApiEndpoint`) — the addressing that
///   service resolves a stage from (`super::connections_endpoint`);
/// * a statement naming an api of ANOTHER plane of this service — a WEBSOCKET api, whose
///   handshake its own transport serves ([`super::websocket`], which resolves a stage path and
///   knows nothing of a carried name) — and a statement naming an api the account no longer
///   holds, which resolves to nothing wherever it is placed. `api_serves_http` is what says
///   which of the two an api id names.
///
/// `Refused` for a request no statement of the record answers, and for one whose target does
/// not render as a request UNDER the endpoint it is placed at — the one thing a path the CLIENT
/// chose must not be able to leave.
///
/// WHICH statement answers — a routing rule of the record or one of its api mappings, as its
/// `RoutingMode` admits — is the one reading both front doors of a custom domain name share
/// ([`routing::target`]), and a rule's conditions are read from the
/// request's own headers as well as its path, so `headers` are the ones the client sent. For an
/// invoke it is read HERE to decide whether this address answers the request at all; which api
/// and stage it names is read again, off the same records, by the plane that serves it.
fn addressed_target(
    record: &crate::state::DomainName,
    target: &::http::Uri,
    headers: &dyn routing::MatchedHeaders,
    api_serves_http: &dyn Fn(&str) -> bool,
) -> Addressed {
    let Some(served) = routing::target(record, target.path(), headers) else {
        return Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE);
    };
    let query = target
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let http_invoke = api_serves_http(served.api_id)
        && !super::data_plane::addresses_connections_under_a_base_path(target.path());
    if !http_invoke {
        // The path WITHIN the api that the statement selects — the stage it names, then what
        // the client carried under the base path — read through the ONE statement of that
        // composition both front doors of a custom domain name share
        // ([`super::invoke::custom_domain_arrival::invoke_path`]).
        let within_api =
            super::invoke::custom_domain_arrival::invoke_path(served.stage, served.under);
        return super::data_plane::readdressed_within(
            super::data_plane::Readdressing {
                label: crate::state::EXECUTE_API_LABEL,
                resource_id: served.api_id,
                within: &within_api,
                query: &query,
            },
            (FORBIDDEN, FORBIDDEN_MESSAGE),
        );
    }
    readdressed_at_the_carried_name(&record.domain_name, target.path(), &query)
}

/// The request re-addressed at this emulator's own front door under the custom domain name
/// `name` CARRIED IN THE PATH — `/{namespace}/{name}{path}` — with the `path` and `query` the
/// client sent carried under it unchanged.
///
/// The namespace is the one every data plane of this tree is addressed through
/// ([`crate::state::LOCAL_ENDPOINT_PREFIX`]), and the segment behind it names the RECORD, which
/// is how the plane that serves the request resolves it
/// ([`super::invoke::custom_domain_arrival`]). Carrying the name there rather than in the
/// authority is what keeps the client's own path the record's: a path that would otherwise name
/// a plane of this emulator — its control-plane route space, or the namespace itself — is read
/// under the record that answers for it, exactly as the same path is on the address this socket
/// stands for.
///
/// It READS BACK off the rendered target, exactly as the re-addressing under an api's own
/// reserved endpoint does (`super::data_plane::readdressed_within`, whose three guards this
/// shares): the rendered path has to be the endpoint itself or a path under its own `/`, which
/// is the assertion that nothing the client carried moved the request to another record,
/// another plane of this process or another service.
fn readdressed_at_the_carried_name(name: &str, path: &str, query: &str) -> Addressed {
    super::data_plane::readdressed_at_carried_host(
        super::data_plane::CarriedHost {
            host: name,
            within: path,
            query,
        },
        (FORBIDDEN, FORBIDDEN_MESSAGE),
    )
}

/// The api mapping of `record` that answers `path`, and the path left UNDER its base path.
///
/// "After the custom domain name is created, you can map an API to it" and the mapping key is
/// the base path a request carries after the host, so the LONGEST base path that is a prefix
/// of the request's path — on a segment boundary, since a base path is made of path segments
/// and is not a string prefix — is the mapping that serves it, and the mapping carrying NO key
/// (`ApiMapping::base_path`, the empty path) answers every path no other mapping claims.
///
/// A path carrying a DOT SEGMENT (`.` or `..`) answers to no mapping: such a segment is a
/// relative reference, and a remainder that could climb back out of the base path would select
/// an api the mapping does not name. The reading is the tree's one
/// (`service_common::data_plane_addressing::carries_a_dot_segment`), which resolves the
/// escapes before it splits the path, so a separator hidden in an escape is seen too.
///
/// `pub(super)` because BOTH front doors of a custom domain name read its mappings: this
/// socket, which re-addresses the request it accepted, and the data plane that resolves a
/// request addressed to the domain NAME at this emulator's own endpoint
/// ([`super::invoke::custom_domain_arrival`]). One reading, so the two cannot disagree about
/// which mapping answers a path.
pub(super) fn matching_mapping<'r, 'p>(
    record: &'r crate::state::DomainName,
    path: &'p str,
) -> Option<(&'r crate::state::ApiMapping, &'p str)> {
    if ::service_common::data_plane_addressing::carries_a_dot_segment(path) {
        return None;
    }
    let requested = path.trim_start_matches('/');
    let mut best: Option<(&crate::state::ApiMapping, &str)> = None;
    for mapping in record.api_mappings.values() {
        let base = mapping.base_path().trim_matches('/');
        if base.is_empty() {
            continue;
        }
        let Some(under) = requested.strip_prefix(base) else {
            continue;
        };
        let remainder = match under.strip_prefix('/') {
            Some(remainder) => remainder,
            // The path IS the base path, with nothing under it.
            None if under.is_empty() => under,
            // A longer segment that merely starts with the base path is a different path.
            None => continue,
        };
        if best.is_none_or(|(held, _)| held.base_path().trim_matches('/').len() < base.len()) {
            best = Some((mapping, remainder));
        }
    }
    best.or_else(|| {
        record
            .api_mappings
            .values()
            .find(|mapping| mapping.base_path().trim_matches('/').is_empty())
            .map(|mapping| (mapping, requested))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One mapping of a domain name, as the store holds one.
    fn mapping(key: Option<&str>, api_id: &str, stage: &str) -> crate::state::ApiMapping {
        crate::state::ApiMapping {
            api_mapping_id: format!("map-{}", key.unwrap_or("root")),
            api_id: api_id.to_string(),
            api_mapping_key: key.map(str::to_string),
            stage: stage.to_string(),
        }
    }

    /// A domain name holding `mappings`.
    fn domain(mappings: Vec<crate::state::ApiMapping>) -> crate::state::DomainName {
        crate::state::DomainName {
            domain_name_arn: "arn:aws:apigateway:us-east-1::/domainnames/api.example.com"
                .to_string(),
            api_gateway_domain_name: "127.0.0.1:0".to_string(),
            region: "us-east-1".to_string(),
            domain_name_id: "abcdefghij".to_string(),
            domain_name: "api.example.com".to_string(),
            configurations: Vec::new(),
            mutual_tls_authentication: None,
            routing_mode: crate::state::DEFAULT_ROUTING_MODE.to_string(),
            tags: Default::default(),
            migration_due_at: None,
            api_mappings: mappings
                .into_iter()
                .map(|mapping| (mapping.api_mapping_id.clone(), mapping))
                .collect(),
            api_mapping_id_seed: 0,
            routing_rules: Default::default(),
            routing_rule_id_seed: 0,
        }
    }

    /// Every api of the rows below is an HTTP api, which is the plane the carried name is read
    /// by: `addressed_target` asks this for the api the selected statement names.
    fn serves_http(_api_id: &str) -> bool {
        true
    }

    #[test]
    fn a_request_the_record_answers_is_readdressed_under_its_name_with_the_clients_own_path() {
        let record = domain(vec![
            mapping(None, "rootapi0000", "prod"),
            mapping(Some("shop"), "shopapi0000", "live"),
            mapping(Some("shop/eu"), "euapi000000", "$default"),
        ]);
        // The rows span what the rule generalises over: the root mapping, a one-segment key,
        // a two-segment key that is longer than another that also matches, the key itself
        // with nothing under it, a segment that merely starts with a key, a query string, a
        // path that would name a PLANE of this emulator on any other host, and a path with a
        // dot segment in it — plainly and hidden in an escape. Every served row is re-addressed
        // under the record's own name carrying the CLIENT's path, whichever statement of the
        // record answered it.
        let cases: [(&str, &str, bool); 11] = [
            ("the root mapping", "/items", true),
            ("a one-segment key", "/shop/items", true),
            ("the longer of two matching keys", "/shop/eu/items", true),
            ("the key with nothing under it", "/shop", true),
            ("a segment that merely starts with a key", "/shopping/items", true),
            ("the domain root itself", "/", true),
            ("a query string under a key", "/shop/items?colour=red", true),
            // A mapping key or a path of the CLIENT's that spells this service's own
            // control-plane route space, or the namespace the name is carried in, is a path of
            // the record all the same: carrying the name ahead of it is what keeps it so.
            ("a path in this service's control-plane space", "/v2/apis", true),
            ("a path in the carried namespace", "/_aws/execute-api/other", true),
            ("a path carrying a dot segment", "/shop/../items", false),
            (
                // The shared reading resolves the escapes before it splits the path, so a
                // separator hidden in one is seen too.
                "a dot segment hidden in an escape",
                "/shop/%2e%2e%2fitems",
                false,
            ),
        ];
        for (case, target, served) in cases {
            let uri = ::http::Uri::try_from(target).expect("the row's target is a URI");
            let addressed =
                addressed_target(&record, &uri, &::http::HeaderMap::new(), &serves_http);
            let expected = if served {
                Addressed::At {
                    uri: format!(
                        "https://{}/{}/{}{target}",
                        super::super::data_plane::SERVICE_ENDPOINT_HOST,
                        crate::state::LOCAL_ENDPOINT_PREFIX,
                        record.domain_name,
                    ),
                    host: super::super::data_plane::SERVICE_ENDPOINT_HOST.to_string(),
                }
            } else {
                Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE)
            };
            assert_eq!(
                addressed, expected,
                "case {case:?}: expected {expected:?}, got {addressed:?}"
            );
        }
    }

    /// RULE: a request that is not an invoke of an HTTP api's route is placed at the API
    /// ENDPOINT the selected statement names — the complete path to the deployed stage — because
    /// that is the addressing the plane answering it reads: the `@connections` space, which is
    /// ApiGatewayManagementApi's, and a statement naming an api of another plane of this service
    /// (a WEBSOCKET api, or one the account no longer holds).
    #[test]
    fn a_request_no_http_route_answers_is_readdressed_at_the_api_endpoint_the_statement_names() {
        let record = domain(vec![
            mapping(None, "rootapi0000", "prod"),
            mapping(Some("shop"), "shopapi0000", "live"),
        ]);
        // The rows span the two kinds: a `@connections` call under the root mapping and under a
        // mapping key, each on an HTTP api, and an ordinary path whose statement names an api
        // this plane does not serve.
        let cases: [(&str, &str, bool, &str); 3] = [
            (
                "a connection id under the root mapping",
                "/@connections/abc",
                true,
                "rootapi0000/prod/@connections/abc",
            ),
            (
                "a connection id under a mapping key",
                "/shop/@connections/abc",
                true,
                "shopapi0000/live/@connections/abc",
            ),
            (
                "a statement naming an api of another plane",
                "/shop/items",
                false,
                "shopapi0000/live/items",
            ),
        ];
        for (case, target, http, under) in cases {
            let uri = ::http::Uri::try_from(target).expect("the row's target is a URI");
            let addressed = addressed_target(&record, &uri, &::http::HeaderMap::new(), &|_| http);
            let expected = Addressed::At {
                uri: format!(
                    "https://{}/{}/{}/{under}",
                    super::super::data_plane::SERVICE_ENDPOINT_HOST,
                    crate::state::LOCAL_ENDPOINT_PREFIX,
                    crate::state::EXECUTE_API_LABEL,
                ),
                host: super::super::data_plane::SERVICE_ENDPOINT_HOST.to_string(),
            };
            assert_eq!(
                addressed, expected,
                "case {case:?}: expected {expected:?}, got {addressed:?}"
            );
        }
    }

    /// RULE: the name a request is carried under is the record's own, whatever host the client
    /// stated — the socket stands for ONE record, and the name it stands for is the one the
    /// plane that serves the request resolves the record by.
    #[test]
    fn the_name_a_request_is_carried_under_is_the_records_own() {
        // The rows span the names a record can carry, the second of which no client can state
        // as the authority of a request at all: a wildcard record stands for a single label
        // under its suffix, and the name itself is what resolves the record.
        for (case, name) in [
            ("a name of its own", "api.example.com"),
            ("a wildcard record", "*.example.com"),
        ] {
            let mut record = domain(vec![mapping(None, "rootapi0000", "prod")]);
            record.domain_name = name.to_string();
            // Under both fields a client of the published address sends: the name a caller
            // pointed at the address, and the loopback address the socket landed on.
            for stated in [name, "127.0.0.1:34567"] {
                let mut headers = ::http::HeaderMap::new();
                headers.insert(
                    ::http::header::HOST,
                    ::http::HeaderValue::from_str(stated)
                        .expect("the row's host is a field value"),
                );
                let uri = ::http::Uri::try_from("/items").expect("the row's target is a URI");
                let addressed = addressed_target(&record, &uri, &headers, &serves_http);
                assert_eq!(
                    addressed,
                    Addressed::At {
                        uri: format!(
                            "https://{}/{}/{name}/items",
                            super::super::data_plane::SERVICE_ENDPOINT_HOST,
                            crate::state::LOCAL_ENDPOINT_PREFIX,
                        ),
                        host: super::super::data_plane::SERVICE_ENDPOINT_HOST.to_string(),
                    },
                    "case {case:?} under Host {stated:?}: expected the request carried under \
                     {name:?}, got {addressed:?}"
                );
            }
        }
    }

    /// RULE: a host more than one record of the account stands for reaches the record NAMED it,
    /// not a wildcard record that also covers it.
    #[test]
    fn the_record_a_host_names_is_the_most_specific_one() {
        let mut records = ::std::collections::BTreeMap::new();
        for name in ["*.example.com", "shop.example.com"] {
            let mut record = domain(vec![mapping(None, "rootapi0000", "prod")]);
            record.domain_name = name.to_string();
            records.insert(name.to_string(), record);
        }
        // The rows span what the reading generalises over: the host a record is NAMED (which
        // the wildcard record beside it also stands for), another case of that name, that name
        // with the root's trailing dot, a label only the wildcard stands for, the wildcard's own
        // suffix, and two labels under it.
        let cases: [(&str, &str, Option<&str>); 6] = [
            (
                "the host a record is named",
                "shop.example.com",
                Some("shop.example.com"),
            ),
            (
                "another case of that name",
                "SHOP.Example.COM",
                Some("shop.example.com"),
            ),
            (
                "that name with the root's trailing dot",
                "shop.example.com.",
                Some("shop.example.com"),
            ),
            (
                "a label only the wildcard stands for",
                "eu.example.com",
                Some("*.example.com"),
            ),
            ("the wildcard's own suffix", "example.com", None),
            ("two labels under the wildcard", "a.b.example.com", None),
        ];
        for (case, host, expected) in cases {
            let found =
                record_named_by_host(&records, host).map(|record| record.domain_name.as_str());
            assert_eq!(
                found, expected,
                "case {case:?}: expected the host {host:?} to name {expected:?}, got {found:?}"
            );
        }
    }

    #[test]
    fn a_domain_name_with_no_mapping_serves_nothing() {
        let record = domain(Vec::new());
        for (case, path) in [("the domain root", "/"), ("a path under it", "/items")] {
            let target = ::http::Uri::try_from(path).expect("the row's target is a URI");
            let addressed =
                addressed_target(&record, &target, &::http::HeaderMap::new(), &serves_http);
            assert_eq!(
                addressed,
                Addressed::Refused(FORBIDDEN, FORBIDDEN_MESSAGE),
                "case {case:?}: a domain name with no mapping reaches no api, got {addressed:?}"
            );
        }
    }

    #[test]
    fn only_the_name_this_address_was_published_for_is_answered_for() {
        // The rows span the fields a client sends: the domain name itself, its spelling in
        // another case and with a port, the loopback address the socket landed on, a name of
        // another domain name, and the two forms a wildcard record stands for.
        let cases: [(&str, &str, &str, bool); 9] = [
            ("the domain name itself", "api.example.com", "api.example.com", true),
            ("another case of it", "api.example.com", "API.Example.COM", true),
            ("it with a port", "api.example.com", "api.example.com:8443", true),
            ("the address the socket landed on", "api.example.com", "127.0.0.1:34567", true),
            ("another domain name", "api.example.com", "other.example.com", false),
            ("a name that merely ends with it", "api.example.com", "evilapi.example.com", false),
            ("one label under a wildcard record", "*.example.com", "shop.example.com", true),
            ("two labels under it", "*.example.com", "a.shop.example.com", false),
            ("the wildcard's own suffix", "*.example.com", "example.com", false),
        ];
        for (case, domain_name, host, expected) in cases {
            let parts = ::http::Request::builder()
                .uri("/items")
                .header(::http::header::HOST, host)
                .body(())
                .expect("the row's request builds")
                .into_parts()
                .0;
            let actual = addressed_to_this_domain_name(domain_name, &parts);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {domain_name:?} to answer for {host:?}: {expected}, \
                 got {actual}"
            );
        }
        // And a request naming no host at all names no domain name either.
        let parts = ::http::Request::builder()
            .uri("/items")
            .body(())
            .expect("the request builds")
            .into_parts()
            .0;
        assert!(
            !addressed_to_this_domain_name("api.example.com", &parts),
            "case {:?}: a request naming no host names no domain name",
            "no host at all"
        );
    }
}
