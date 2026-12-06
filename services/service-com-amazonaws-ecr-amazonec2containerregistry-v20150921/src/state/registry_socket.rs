// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS one registry of this emulator is reached at — the socket the core opens for it,
//! which is the authority every repository of that registry is PUBLISHED at.
//!
//! # Why a registry has a socket of its own
//!
//! `Repository$repositoryUri` is "The URI for the repository. You can use this URI for
//! container image `push` and `pull` operations": the value is an ADDRESS a container client
//! splits on the first `/`, DIALS what is ahead of that `/` and asks it for the repository the
//! path names. On AWS that authority is the registry's own DNS name
//! (`aws_account_id.dkr.ecr.region.amazonaws.com`), which is both an identity — its labels say
//! WHICH registry holds the repository, and everything that derives a task-definition image, a
//! policy condition or a cross-account check from the value reads them back — and a name a
//! client resolves and reaches that registry at.
//!
//! Both are published here, because the socket this module opens supplies the half the name
//! cannot: the registry's documented labels are written over the ZONE and the PORT of that
//! socket ([`super::published_registry_authority_over`] of [`RegistrySocket::address`]), and
//! the loopback zone RFC 6761 reserves resolves to the interface the core binds its listeners
//! on. So a client that splits the authority off reads the registry out of its labels and a
//! client that dials it reaches the socket serving that very registry — while the zone AWS
//! serves its own registries in is never announced, since it resolves at genuine Amazon ECR.
//! Two registries are published at two different authorities, by their Region label and by
//! their port alike, and a request that arrives on one of them addresses that registry
//! ([`ComAmazonawsEcrAmazonec2containerregistryV20150921State::region_served_at`](super::ComAmazonawsEcrAmazonec2containerregistryV20150921State::region_served_at),
//! `super::dialled_registry_region`).
//! A registry of this emulator belongs to one account ([`super::registry_id`]) and serves one
//! Region, so the Region is what identifies one, and the socket is keyed by it.
//!
//! The socket is opened through the core (`engine.listeners()`), which owns the bind
//! interface, the port range and the connection caps, and every request it accepts is handed
//! to the router serving the call that opened it — so the registry API answers a request that
//! arrived here exactly as it answers one that arrived at the emulator's own front door
//! (`crate::service::registry_v2`), and nothing about a pull is decided twice. Only the
//! registry API's own path space is forwarded; this address is that plane's and nothing else's.
//!
//! Opening one is IDEMPOTENT and changes nothing a caller sees: the first socket a Region's
//! registry is given is kept for as long as the store lives, so a URI a client is holding keeps
//! naming the address that serves it, and every later read of that repository reports the same
//! authority. An emulator whose engine vends no listener at all has no socket to publish, and
//! then the registry's labels are written over the endpoint the caller reached this emulator on
//! ([`super::announced_registry_endpoint`]), which the front door serves the same plane at.
//!
//! That is why a REPORTING operation may open one. A registry is not a resource a caller
//! creates — this account owns one in every Region, which `DescribeRegistry` answers for — so
//! its ADDRESS is owed to whoever asks about it, at the same instant, whether or not anybody had
//! called; and what opening it materialises is this emulator's own serving address rather than
//! anything of the registry's contents. No repository record is touched, nothing is defaulted
//! into one, and the address a later caller reads is the same address: a repository the registry
//! ITSELF minted (a pull through cache mirror, a replication copy) is therefore published
//! exactly where a repository a client created is, which is the property a reader of the member
//! depends on.
//!
//! The record's life is the store's: dropping it closes the port and severs every connection on
//! it.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ::aws_smithy_runtime_api::client::http::HttpConnector;
use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::aws_smithy_types::body::SdkBody;
use ::bytes::Bytes;
use ::emulator_server::{listener_caps, BrowserVerdict, ListenerConn, RemoteOrigins, TlsUpgrader};
use ::http_body_util::{BodyExt as _, Full, Limited};
use ::smithy_server_runtime::EmbeddedEmulator;
use ::tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The scheme a client dials a registry address with: a container client talks to a registry
/// over HTTPS, and this socket terminates that half of its address through the core
/// ([`::service_common::in_band_tls`]), so the one address serves both a request made with TLS
/// and one made in the clear.
///
/// A repository's own URI carries NO scheme — the form AWS publishes the member in carries
/// none, and a container client supplies its own — so this is the scheme a forwarded request is
/// re-addressed under and nothing a published value spells.
const REGISTRY_SCHEME: &str = "https";

/// The SigV4 signing name of this service, under which a registry's own address is recorded as
/// a published data plane ([`::service_common::published_data_planes`]) — so an address this
/// service opened for one of its registries resolves to this service rather than to whatever
/// else reads a path on a host that names no service.
const SIGNING_NAME: &str = "ecr";

/// The address this emulator serves ONE registry's registry API at, and the handle that keeps
/// it open.
pub struct RegistrySocket {
    /// The authority every repository of this registry is PUBLISHED at: this registry's
    /// documented labels over the zone and port of [`RegistrySocket::address`]
    /// ([`super::published_registry_authority_over`]).
    authority: String,
    /// The `host:port` the core reports this socket as dialable at — the address under the
    /// published name, which a client that resolves no name at all reaches it by.
    address: String,
    /// The socket itself. Never read: it is held because dropping it closes the port.
    _listener: ::emulator_server::ResourceListener,
    /// The record of this plane as the one answering at the addresses above, held because
    /// dropping it withdraws them exactly as dropping the listener closes the port.
    _dialable: Option<::service_common::dialable_data_planes::OpenedPlanes>,
}

/// Written by hand rather than derived: a core `ResourceListener` is not `Debug`. The socket is
/// reported by the address it answers on, which is what a reader needs.
impl std::fmt::Debug for RegistrySocket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RegistrySocket")
            .field("authority", &self.authority)
            .field("address", &self.address)
            .finish()
    }
}

impl RegistrySocket {
    /// The authority every repository of this registry is published at.
    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// The `host:port` this socket itself answers at, under that name.
    pub fn address(&self) -> &str {
        &self.address
    }
}

/// The authority every repository of the registry this account owns in `region` is PUBLISHED
/// at: this registry's documented labels over the zone and port of that registry's own socket,
/// opened through the core on first use ([`super::published_registry_authority_over`]).
///
/// The one composer of the value `Repository$repositoryUri` carries
/// (`super::Repo::to_repository`, over [`super::repository_uri`]), so no operation that reports
/// a repository spells the authority a second way: the create, the delete that echoes the
/// removed record and every read report the same authority for one registry.
///
/// An engine that vends no listener at all leaves a registry with no socket to publish, and
/// then the labels are written over the endpoint the CALLER reached this emulator on
/// ([`super::announced_registry_endpoint`]) — the one address such a caller is known to reach,
/// which the front door serves this same plane at, for every registry it holds.
pub async fn published_registry_authority<Eng: Send + Sync + 'static>(
    engine: &Eng,
    state: &::engine::ServiceState<super::ComAmazonawsEcrAmazonec2containerregistryV20150921State>,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> String {
    match ensure_registry_socket(engine, state, ctx.callback(), region).await {
        Some(published) => published,
        None => super::published_registry_authority_over(
            region,
            &super::announced_registry_endpoint(ctx),
        ),
    }
}

/// Every authority this emulator publishes a registry of this account at, and every `host:port`
/// one of those names resolves to — one pair per Region whose registry has a socket of its own,
/// read out of the shared engine.
///
/// The reading for ANOTHER service that has to tell whether a container-image reference a
/// caller brought in addresses a repository of this emulator's registry: such a reference is
/// written on what Amazon ECR published for the repository
/// ([`published_registry_authority`]) or on the address under that name, so the authority it
/// carries is one of these. A service that holds no such reference asks nothing; an engine
/// carrying no registry store answers the empty list, which names no address at all.
#[must_use]
pub fn published_registry_authorities<Eng: Send + Sync + 'static>(engine: &Eng) -> Vec<String> {
    let Some(state) = super::service_state(engine) else {
        return Vec::new();
    };
    let store = state.lock();
    store
        .registry_sockets
        .values()
        .flat_map(|socket| {
            [
                socket.authority().to_string(),
                socket.address().to_string(),
            ]
        })
        .collect()
}

/// The Region of the registry this emulator serves at `authority`, and `None` for an address
/// serving no ONE registry — the emulator's own front door, which answers for every registry it
/// holds — or an engine carrying no registry store at all.
///
/// The other half of the reading above, for a service that has to tell WHICH registry a
/// reference written on a published address names: one of those addresses serves one registry,
/// so a reference carrying it names that registry's Region exactly as the host AWS publishes
/// names it (`super::registry_host_parts`).
#[must_use]
pub fn registry_region_served_at<Eng: Send + Sync + 'static>(
    engine: &Eng,
    authority: &str,
) -> Option<String> {
    let state = super::service_state(engine)?;
    let region = state.lock().region_served_at(authority);
    region
}

/// The most REGISTRIES this service holds an open socket for at once.
///
/// Not an AWS quota: THIS emulator's own ceiling on a store that grows by one bound port per
/// Region a registry of this account has been asked about. The Region comes from the credential
/// scope the request carried (`super::request_region`), so the key space is a caller's to
/// choose and the count is bounded here rather than by what a caller asks for. It is far above
/// the Regions AWS publishes, so no legitimate caller meets it; past it a repository is
/// published on the endpoint the caller reached this emulator on instead
/// ([`published_registry_authority`]), which is the same address an engine vending no listener
/// publishes and which the front door serves the same plane at.
pub const MAX_PUBLISHED_REGISTRY_SOCKETS: usize = 64;

/// The authority the registry of `region` is published at, opening its socket when it has none
/// yet, or `None` for an engine that vends no listener at all and for a Region past
/// [`MAX_PUBLISHED_REGISTRY_SOCKETS`].
///
/// Idempotent: the first socket and the name recorded with it are kept, so a published authority
/// never changes under a client holding a URI composed on it. The store guard is taken and
/// released around the bind rather than held across it, because a lock held across an await
/// would make this future non-`Send`.
pub async fn ensure_registry_socket<Eng: Send + Sync + 'static>(
    engine: &Eng,
    state: &::engine::ServiceState<super::ComAmazonawsEcrAmazonec2containerregistryV20150921State>,
    callback: &EmbeddedEmulator,
    region: &str,
) -> Option<String> {
    let region = region.to_string();
    {
        let store = state.lock();
        if let Some(open) = store.registry_authority(&region) {
            return Some(open.to_string());
        }
        // The ceiling is read BEFORE the bind, so a caller presenting Region after Region
        // cannot make this process hold more ports than this
        // ([`MAX_PUBLISHED_REGISTRY_SOCKETS`]).
        if store.registry_sockets.len() >= MAX_PUBLISHED_REGISTRY_SOCKETS {
            return None;
        }
    }
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    let listeners = shared.listeners();
    // Behind an `Arc`, because the same handler answers at both ends of this plane: the socket
    // the core accepts connections on, and the connections an in-process client opens to the
    // address this registry is published at ([`::service_common::dialable_data_planes`]).
    let handler = Arc::new(RegistryFrontDoor {
        callback: callback.clone(),
        // The core's own TLS server, lent to this plaintext socket so the `https://` a
        // container client dials this address with is terminated by the core rather than here.
        // An emulator that could prepare none serves the request made in the clear alone.
        upgrader: listeners.tls_upgrader().ok(),
    });
    let shared_handler =
        ::service_common::dialable_data_planes::SharedHandler(Arc::clone(&handler));
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one built
    // with no IO driver, which is what a host driving this emulator in process may hand a
    // request — leaves this call without an address of its own instead of taking the request
    // down with it: the join answers `Err` and this answers `None`.
    let opened =
        ::tokio::spawn(async move { listeners.tcp_plaintext(shared_handler).await.ok() }).await;
    let listener = opened.ok().flatten()?;
    let address = ::service_common::data_plane_addressing::listener_authority(&listener);
    // The name a client is handed for this socket: this registry's own labels over the zone and
    // port of the address the core bound, which is what makes the published authority both say
    // which registry holds a repository and resolve to the socket serving it.
    let authority = super::published_registry_authority_over(&region, &address);

    let mut store = state.lock();
    // Another request may have opened one for this registry while this one was binding, or
    // filled the last slot the ceiling admits; keep what is there, so a published authority
    // never changes under a client. Dropping the loser closes its port.
    if let Some(open) = store.registry_authority(&region) {
        return Some(open.to_string());
    }
    if store.registry_sockets.len() >= MAX_PUBLISHED_REGISTRY_SOCKETS {
        return None;
    }
    if let Some(planes) = ::service_common::published_data_planes::PublishedPlanes::of(shared) {
        // Both spellings of the one socket, so an in-process request addressing either the
        // published name or the address under it resolves to this service.
        planes.publish(&authority, SIGNING_NAME);
        planes.publish(&address, SIGNING_NAME);
    }
    // The two addresses this plane answers at: the authority this registry is published at and
    // the `host:port` the core bound its socket on — so a client of this process that opens a
    // connection to either is served this registry's own registry API, with no socket in
    // between.
    let dialable =
        ::service_common::dialable_data_planes::DialablePlanes::of(shared).map(|planes| {
            let plane = ::service_common::dialable_data_planes::served_in_process(handler, None);
            planes.opening([authority.clone(), address.clone()], SIGNING_NAME, &plane)
        });
    store.registry_sockets.insert(
        region,
        RegistrySocket {
            authority: authority.clone(),
            address,
            _listener: listener,
            _dialable: dialable,
        },
    );
    Some(authority)
}

/// Serves one registry's published address: every request addressing the registry API is handed
/// to the router that answered the call which opened this socket, and answered with what that
/// router answered.
struct RegistryFrontDoor {
    /// The emulator the call that opened this socket was served by — the same router, the same
    /// engine, the same state. It is an IN-PROCESS handle: a request this socket accepts is
    /// dispatched inside this process and nothing here dials out, so the only address involved
    /// is the one the core bound.
    callback: EmbeddedEmulator,
    upgrader: Option<TlsUpgrader>,
}

impl ::emulator_server::NativeHandler for RegistryFrontDoor {
    /// One call per accepted connection. The handles are cloned into the connection's own
    /// future, which is what the core's `'static` handler contract asks for.
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let callback = self.callback.clone();
        let upgrader = self.upgrader.clone();
        Box::pin(serve_connection(callback, upgrader, conn))
    }
}

/// Speak HTTP/1.1 on one accepted connection until the client closes it, answering each request
/// from this emulator's router.
///
/// HTTP/1.1 only, as a container client's registry requests and the emulator's own front door
/// both speak: every request is fully buffered, so nothing relies on HTTP/2 streaming. The
/// header-read deadline and the body ceiling are the core's, so a client that dribbles a request
/// line, or sends more than one connection may carry, cannot hold the connection permit the core
/// issued for it.
async fn serve_connection(
    callback: EmbeddedEmulator,
    upgrader: Option<TlsUpgrader>,
    conn: ListenerConn,
) {
    let Some(conn) = ::service_common::in_band_tls::negotiated(conn, upgrader).await else {
        return;
    };
    let io = ::hyper_util::rt::TokioIo::new(conn);
    let service = ::hyper::service::service_fn(move |request: ::http::Request<_>| {
        let callback = callback.clone();
        async move {
            // A panic anywhere behind this address — in the dispatch machinery or in the
            // registry route the forwarded request reaches — is CONTAINED here and answered as
            // the protocol-shaped internal failure, exactly as the endpoint a control call
            // arrives on answers the same request: one client cannot take the connection, the
            // listener or the process down with it.
            let facts = ::emulator_server::RequestFacts::from_request(&request);
            Ok::<_, ::std::convert::Infallible>(
                ::emulator_server::contain_panics(facts, answer(callback, request)).await,
            )
        }
    });
    if let Err(error) = ::hyper::server::conn::http1::Builder::new()
        .timer(::hyper_util::rt::TokioTimer::new())
        .header_read_timeout(request_deadline())
        .serve_connection(io, service)
        .await
    {
        // A connection the client dropped, or a request this emulator could not frame, ends
        // here and takes nothing else with it: the next connection is served normally.
        ::tracing::debug!(%error, "a connection to a published registry address ended before its response");
    }
}

/// How many registry request BODIES this address reads at once: the core's own HTTP in-flight
/// cap, one permit per request, taken before a byte of a body is read and released when the
/// answer is written.
///
/// What one in-flight request may buffer is capped by [`body_ceiling`], so what the bodies in
/// flight hold at once is this count times that ceiling — the product the core's own HTTP
/// listeners bound — rather than the connection count times it. ONE semaphore for every
/// registry address of this service, because a client chooses how many connections exist. A
/// request that finds no permit is shed, which is what the core's own HTTP listener answers such
/// a request.
fn in_flight() -> Arc<Semaphore> {
    static IN_FLIGHT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(IN_FLIGHT.get_or_init(|| Arc::new(Semaphore::new(listener_caps::MAX_HTTP_INFLIGHT))))
}

/// How long one request on this address may take, from its first field byte to the answer: the
/// core's own HTTP request deadline, so this address bounds a request exactly as the core's HTTP
/// listeners do.
fn request_deadline() -> Duration {
    Duration::from_secs(listener_caps::HTTP_REQUEST_DEADLINE_SECS)
}

/// How many bytes of one request this address reads: the core's per-connection ceiling.
fn body_ceiling() -> usize {
    usize::try_from(listener_caps::MAX_BYTES_PER_CONN).unwrap_or(usize::MAX)
}

/// Answer one request to a published registry address from this emulator's router.
async fn answer(
    callback: EmbeddedEmulator,
    request: ::http::Request<::hyper::body::Incoming>,
) -> ::http::Response<Full<Bytes>> {
    let (parts, body) = request.into_parts();
    if let Some(refused) = refused_before_dispatch(&parts) {
        return refused;
    }
    // One permit per request IN FLIGHT, taken BEFORE a byte of the body is read: what the bodies
    // being read hold at once is then the in-flight cap times the ceiling below, rather than the
    // connection cap times it.
    let Ok(permit) = in_flight().try_acquire_owned() else {
        return plain(503, SERVER_BUSY);
    };
    let limited = Limited::new(body, body_ceiling());
    let served = ::tokio::time::timeout(request_deadline(), async move {
        // Held for the whole read and dispatch, and released with it.
        let _permit: OwnedSemaphorePermit = permit;
        let Ok(collected) = limited.collect().await else {
            return plain(413, BODY_TOO_LARGE);
        };
        let Some(forwarded) = forwarded(parts, collected.to_bytes()) else {
            return plain(400, NOT_A_REQUEST);
        };
        match callback.http_connector().call(forwarded).await {
            Ok(response) => {
                let status = response.status().as_u16();
                let mut answer = ::http::Response::builder().status(status);
                for (name, value) in response.headers().iter() {
                    answer = answer.header(name, value);
                }
                // A body this leg cannot frame is answered as an answer this address could not
                // produce rather than as that status with no bytes: an empty 200 would read to a
                // registry client as a manifest or a blob of length zero.
                let Some(body) = response.into_body().bytes().map(<[u8]>::to_vec) else {
                    return plain(502, NOT_SERVED);
                };
                let body = Bytes::from(body);
                answer
                    .body(Full::new(body.clone()))
                    .unwrap_or_else(|_| ::http::Response::new(Full::new(body)))
            }
            // The router is this same process, so this is no answer about a repository; it is
            // reported as an answer this address could not produce.
            Err(_) => plain(502, NOT_SERVED),
        }
    })
    .await;
    served.unwrap_or_else(|_| plain(504, REQUEST_TIMED_OUT))
}

/// The request the router is handed: the same method, path, query, body and fields — the `Host`
/// among them, so this service claims the request by its path exactly as it does at the front
/// door, and the registry the request addressed is read off the address it arrived on.
///
/// `None` for a request that does not render as one at all, which addresses nothing.
fn forwarded(parts: ::http::request::Parts, body: Bytes) -> Option<RtRequest> {
    let host = parts
        .headers
        .get(::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| parts.uri.host())?;
    let query = parts
        .uri
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let uri = format!("{REGISTRY_SCHEME}://{host}{}{query}", parts.uri.path());
    let mut builder = ::http::Request::builder()
        .method(parts.method.clone())
        .uri(uri);
    for (name, value) in parts.headers.iter() {
        // The two framing fields describe a body this leg re-frames itself.
        if name == ::http::header::CONTENT_LENGTH || name == ::http::header::TRANSFER_ENCODING {
            continue;
        }
        builder = builder.header(name, value);
    }
    let built = builder.body(SdkBody::from(body)).ok()?;
    RtRequest::try_from(built).ok()
}

/// The refusals this address decides itself, before any request reaches the router: the
/// transport-safety checks the core applies to its OWN HTTP listeners, taken from the core's own
/// predicates so this address and a core listener decide them alike, and the plane this socket is
/// the address OF. `None` lets the request through to the router.
fn refused_before_dispatch(
    parts: &::http::request::Parts,
) -> Option<::http::Response<Full<Bytes>>> {
    let sent = |name: &str| parts.headers.get(name).and_then(|value| value.to_str().ok());

    // HTTP/1.1 requires a `Host`, and without an authority the rebinding guard cannot be run at
    // all, so a request carrying none is refused rather than served: this fails CLOSED, exactly
    // as the core's own HTTP listener does.
    let Some(host) = sent("host").or_else(|| parts.uri.host()) else {
        return Some(plain(421, HOST_REQUIRED));
    };
    // The hosts this address answers for: an ADDRESS of the interface this emulator's listeners
    // are bound on, which is the interface this socket itself is bound on (the loopback
    // interface by any of its spellings, or the address an operator bound this emulator on), and
    // the NAME this registry is published at — a registry authority of this account in a zone
    // that resolves to that same interface ([`addresses_a_published_registry`]), which is what a
    // client holding a repository's URI dials. Any other host is one somebody else's resolver
    // decides, which is what the rebinding guard refuses.
    if !::emulator_server::is_loopback_host(
        ::service_common::data_plane_addressing::host_only(host),
    ) && !::service_common::data_plane_addressing::host_names_the_bound_interface(host)
        && !addresses_a_published_registry(host)
    {
        return Some(plain(421, HOST_NOT_ALLOWED));
    }
    if ::emulator_server::is_websocket_upgrade(
        sent("connection"),
        sent("upgrade"),
        sent(":protocol"),
    ) {
        return Some(plain(501, NO_WEBSOCKETS));
    }
    if let BrowserVerdict::Forbid(reason) = ::emulator_server::classify_browser_request(
        sent("origin"),
        sent("sec-fetch-site"),
        // This address is the emulator's own, reached from the machine it runs on: the same
        // default a core HTTP listener carries, which admits no remote origin.
        &RemoteOrigins::SameOriginOnly,
        false,
    ) {
        return Some(plain(403, reason));
    }
    // A target that resolves out of the path space the registry API is served under names
    // another path entirely, and the path is the only thing that says which repository and which
    // content must answer.
    let path = parts.uri.path();
    if ::service_common::data_plane_addressing::carries_a_dot_segment(path) {
        return Some(plain(400, NOT_A_REQUEST));
    }
    // This socket is the address of ONE plane: this registry's own registry API. A request
    // addressing anything else is not forwarded at all — the control plane is reached at the
    // emulator's own endpoint.
    if !crate::service::addresses_the_registry_api(path) {
        return Some(plain(404, NO_SUCH_PATH));
    }
    None
}

/// Whether `host` is a NAME this registry is published at: a registry authority of the account
/// this emulator serves ([`super::registry_host_parts`], held to [`super::registry_id`]) written
/// over a zone that resolves to the interface the core binds its listeners on
/// (`service_common::data_plane_addressing::names_the_loopback_interface`, which admits every
/// name RFC 6761 reserves under the loopback zone).
///
/// That is exactly the form [`super::published_registry_authority_over`] composes, so a client
/// that dials what a repository's URI handed it is answered here while a name somebody else's
/// resolver decides, or one naming another account's registry, is refused by the guard above.
fn addresses_a_published_registry(host: &str) -> bool {
    ::service_common::data_plane_addressing::names_the_loopback_interface(host)
        && super::registry_host_parts(host)
            .is_some_and(|parts| parts.registry_id == super::registry_id())
}

/// One answer of this address's own, for a request the router never saw. Plain text rather than
/// a registry error document: which envelope an answer belongs in is the claiming service's to
/// decide, and no service was asked about this one.
fn plain(status: u16, message: &str) -> ::http::Response<Full<Bytes>> {
    let body = Bytes::from(message.to_string());
    ::http::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .header("content-length", body.len().to_string())
        .body(Full::new(body.clone()))
        // Every argument is this function's own, so the builder cannot fail; answer a bare
        // status rather than panicking if it ever does.
        .unwrap_or_else(|_| {
            let mut response = ::http::Response::new(Full::new(body));
            *response.status_mut() = ::http::StatusCode::INTERNAL_SERVER_ERROR;
            response
        })
}

/// What this address answers a request whose `Host` is not the address it serves.
const HOST_NOT_ALLOWED: &str = "This address does not serve that host.\n";

/// What it answers a request that names no host at all, which no HTTP/1.1 request may.
const HOST_REQUIRED: &str = "This address requires the host it is addressed by.\n";

/// What it answers a WebSocket upgrade, which this address does not serve.
const NO_WEBSOCKETS: &str = "This address does not serve WebSocket connections.\n";

/// What it answers a request carrying more than one connection may.
const BODY_TOO_LARGE: &str = "This request is larger than this address accepts.\n";

/// What it answers a request that did not finish within one request deadline.
const REQUEST_TIMED_OUT: &str = "This request took longer than this address allows.\n";

/// What it answers a request that arrived while this address was already reading as many bodies
/// as it reads at once.
const SERVER_BUSY: &str = "This address is serving as many requests as it can. Try again.\n";

/// What it answers a request it could not read as one at all.
const NOT_A_REQUEST: &str = "This request could not be read.\n";

/// What it answers a request addressing something other than the registry API this address is
/// published for.
const NO_SUCH_PATH: &str = "This address serves the registry API of this registry.\n";

/// What it answers a request the router did not answer.
const NOT_SERVED: &str = "This request was not served.\n";
