// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS a load balancer is reached at, and the socket that answers there.
//!
//! `LoadBalancer$DNSName` is "the public DNS name of the load balancer", and it is the
//! address a CLIENT is handed: a client takes that name and sends its traffic to it. Two
//! things are therefore true of the value at once, and the publication below is both.
//!
//! RULE: the value published is an ADDRESS THE CLIENT THAT WAS HANDED IT CAN ADDRESS, which
//! on this machine is the `host:port` of a socket of this LOAD BALANCER's own, opened through
//! the core (`engine.listeners().tcp_plaintext(..)`, which owns the socket, the bind interface
//! and the port range) and published as the core reports it
//! ([`LoadBalancerEndpoint::authority`]). Two values that would be dialled by nobody are
//! therefore NOT published:
//!
//! * a NAME of the form Elastic Load Balancing gives a load balancer of that family and
//!   scheme ([`super::load_balancer_dns_name`]), written over the `amazonaws.com` zone AWS
//!   serves or over the zone a resolver answers with the interface the core binds
//!   ([`announced_zone`]): the first resolves nowhere near this process, or worse at genuine
//!   AWS infrastructure, and a client out of this process may address only a host that names
//!   the interface this emulator is bound on
//!   (`::service_common::data_plane_addressing::host_names_the_bound_interface`, the core's own
//!   reading, which admits a loopback address and the literal `localhost` and no name under
//!   that zone), so a request carrying such a name as its host reaches no socket of this
//!   emulator at all;
//! * ONE host of this emulator's own — the address its API is served at — which would be the
//!   published address of EVERY load balancer at once, leaving nothing in a request addressed
//!   there to say which load balancer a client was handed it for.
//!
//! A PORT therefore travels in the value, because the address has to be dialable as it
//! stands: the core assigns the port of every socket it opens, so an address of one of them
//! without its port names nothing. The same `host:port` is what this emulator SERVES the load
//! balancer at (the record's `served_authority`) — what its nodes announce and what its own
//! access-log records name it by — so the address a client is handed and the address a node
//! announces are ONE value rather than two.
//!
//! A load balancer of an engine that vends no listener at all has no socket to publish, and
//! then the NAME this service would have minted is published instead
//! ([`super::load_balancer_dns_name`]): a value of the modelled shape, naming the load
//! balancer and nothing of AWS's own zone, for an emulator that can hand out no dialable
//! address of any kind.
//!
//! That address is served at BOTH ends: the connections the core accepts on the socket, and
//! the connections a client INSIDE this emulator opens to the same `host:port`
//! ([`::service_common::dialable_data_planes`]) — a function, an instance or a task of the
//! emulated network. One handler serves both, so a load balancer answers the same request
//! however the connection reached it; and because such a client STATES the address it opens
//! the connection from, that is the address the load balancer HAS for it — what a
//! `source-ip` condition is evaluated against, what an `append` of `X-Forwarded-For` adds,
//! and the `client:port` of its own access-log record.
//!
//! Only a load balancer whose listeners carry the traffic a client sends gets one. Those
//! listeners are the Application family's, which answer the client's own request, and the
//! Network family's, which hand the connection they accept to what their target group
//! selects; BOTH SCHEMES get one. `Scheme` decides which clients may reach the load balancer
//! in a real network — an internet-facing one's "nodes … have public IP addresses", while an
//! internal one's "have only private IP addresses", so "internal load balancers can route
//! requests only from clients with access to the VPC for the load balancer" — and in this
//! emulator every such client reaches a load balancer at the one address this emulator serves
//! it on, so both schemes are served at an address of this emulator's own. A Gateway Load
//! Balancer is no exception: `DNSName` is the address a client is handed whatever the family,
//! so its listeners are reached at an address of this emulator's own too; only a load balancer
//! of an engine that vends no listeners at all publishes a minted name instead, having no
//! socket to name.
//!
//! The socket is the ADDRESS, not the data plane: everything a request is answered BY — the
//! listener it reached, the rules, the web ACL in front of the load balancer and the target
//! it forwards to — stays in [`crate::service::data_plane`], which serves the same request
//! however it was addressed. What the socket itself owns is the TRANSPORT: which listener a
//! connection reached, and the TLS termination an HTTPS or TLS listener performs under the
//! certificate ACM holds for it ([`crate::service::listener_socket`]).
//!
//! The socket's life is the load balancer's: the handle is held on the store under the load
//! balancer's ARN, and dropping it (the delete) closes the port and severs every connection
//! in flight on it.
//!
//! A client INSIDE this emulator that dials the published address reaches the plane through
//! the register of dialable addresses, which resolves every spelling of the interface the core
//! bound on the port a plane was opened at
//! ([`::service_common::dialable_data_planes::DialablePlanes::dialable`]), so the address
//! recorded there is the socket's own and the published value names it.
//!
//! WHICH KINDS of connection that address accepts is the load balancer's own LISTENERS to say,
//! and it is stated beside the address ([`ListenerKinds`]): a connection in the clear reaches a
//! listener that terminates no TLS and an encrypted one reaches a listener that does, so a kind
//! this load balancer holds no listener for is a connection nothing accepts there. A client of
//! this emulator that knows the kind it is about to open — an origin fetch addressed `http://`
//! or `https://` — reads that statement and is told the connection cannot be made, instead of
//! being answered by a listener it never reached.

use std::sync::{Arc, OnceLock};

use ::smithy_server_runtime::{EmbeddedEmulator, OperationContext};

/// The DNS ZONE this emulator may announce a name of its own in, for the request in `ctx` —
/// the zone the name a load balancer publishes is written over
/// ([`super::load_balancer_dns_name`]).
///
/// The workspace's one reading of that question
/// ([`::service_common::data_plane_addressing::announced_zone_of_authority`]), applied to the
/// address this request reached this emulator at: the loopback zone — which a resolver answers
/// with the interface the core binds its listeners on — for a request that reached an address,
/// the reached name itself for a request that reached one of this emulator's own names, and
/// never a zone AWS publishes its own endpoints in.
///
/// An emulator reached on no endpoint of its own has no address to read a zone off, and binds
/// every listener it opens on the loopback interface, so the zone a resolver answers with that
/// interface is the one such a load balancer's name sits in
/// ([`::service_common::data_plane_addressing::LOOPBACK_ZONE`]).
#[must_use]
pub fn announced_zone(ctx: &OperationContext<'_>) -> String {
    use ::service_common::data_plane_addressing as addressing;

    let base = ctx.endpoint();
    let reached = addressing::reached_emulator_endpoint_of_parts(ctx.parts())
        .or_else(|| addressing::served_endpoint_authority(base.as_str()));
    match reached {
        Some(authority) => addressing::announced_zone_of_authority(&authority),
        None => addressing::LOOPBACK_ZONE.to_string(),
    }
}

/// One load balancer's own address: where it answers, and the handle that keeps it open.
///
/// Dropping it closes the port, so the record is held for exactly as long as the load
/// balancer it belongs to.
pub struct LoadBalancerEndpoint {
    /// The `host:port` of the socket this load balancer is served on — the address its
    /// published name resolves to.
    authority: String,
    /// The load balancer this socket serves, published to the handler once the create that
    /// opened the socket has minted the ARN. A connection that arrives before then is
    /// served no load balancer.
    load_balancer: Arc<OnceLock<String>>,
    /// The register an in-process client of this emulator resolves an address in, held so the
    /// name the create goes on to PUBLISH can be recorded there too
    /// ([`LoadBalancerEndpoint::publishes`]). `None` on an engine that vends no register.
    planes: Option<::service_common::dialable_data_planes::DialablePlanes>,
    /// What a connection to either spelling of this address is served by, held for the same
    /// reason: the record of the published name is opened on the very plane the socket's own
    /// address was.
    plane: ::std::sync::Arc<dyn ::service_common::dialable_data_planes::DialablePlane>,
    /// The listener itself. Never read: it is held because dropping it closes the port.
    _listener: ::emulator_server::ResourceListener,
    /// The record that says this emulator SERVES the socket's own `host:port`, for a client of
    /// its own ([`::service_common::dialable_data_planes`]). Never read: it is held because
    /// dropping it withdraws the address, exactly as dropping the listener closes the port.
    _dialable: Option<::service_common::dialable_data_planes::OpenedPlanes>,
    /// The same record for the NAME the load balancer publishes, once the create has composed
    /// it ([`LoadBalancerEndpoint::publishes`]). Never read, and held for the same reason.
    _published: Option<::service_common::dialable_data_planes::OpenedPlanes>,
}

impl std::fmt::Debug for LoadBalancerEndpoint {
    /// Everything about this record that is not a live socket: the address it answers on
    /// and the load balancer it serves. `ResourceListener` is not `Debug`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadBalancerEndpoint")
            .field("authority", &self.authority)
            .field("load_balancer", &self.load_balancer.get())
            .finish()
    }
}

impl LoadBalancerEndpoint {
    /// The `host:port` this emulator SERVES the load balancer at: the address its socket
    /// answers on, which is the address its published name resolves to.
    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// What the load balancer PUBLISHES as its `DNSName`: the `host:port` of this socket,
    /// which is the address the client that was handed it opens a connection to.
    ///
    /// The same value as [`Self::authority`], read under the name the control plane publishes
    /// it as, because the address a client is handed and the address this emulator serves the
    /// load balancer at are ONE value here (see the module docs).
    pub fn published_address(&self) -> &str {
        &self.authority
    }

    /// Bind this socket to the load balancer it was opened for, once the create that opened
    /// it has minted the ARN. Called once; a second call changes nothing.
    pub fn serves(&self, load_balancer_arn: &str) {
        let _ = self.load_balancer.set(load_balancer_arn.to_string());
    }

    /// Record `published` — the value the create composed for this load balancer's `DNSName`
    /// ([`LoadBalancerEndpoint::published_name`]) — as an address this emulator SERVES, so a
    /// client of the emulator's own that dials the very value the control plane handed it is
    /// resolved by it rather than answered as a client of an address nothing listens at.
    ///
    /// The socket's own `host:port` stays recorded beside it: the two are spellings of ONE
    /// address, and both are withdrawn with this record when the load balancer is deleted.
    pub fn publishes(&mut self, published: &str) {
        self._published = self.planes.as_ref().map(|planes| {
            planes.opening([published.to_string()], super::SERVICE_NAMESPACE, &self.plane)
        });
    }
}

/// Which kinds of connection ONE load balancer's published address accepts, read from this
/// service's own records on every question.
///
/// `LoadBalancer$DNSName` is the address a client dials, and what answers there are the load
/// balancer's LISTENERS: a connection in the clear reaches a listener that terminates no TLS
/// and an encrypted one reaches a listener that does
/// ([`crate::service::listener_socket::listener_reached`], the one reading of that question).
/// A kind the load balancer holds no listener for is a connection nothing accepts at that
/// address, so a client of this emulator that knows which kind it is about to open is told so
/// rather than being answered by a listener it never reached
/// ([`::service_common::dialable_data_planes::AcceptsConnections`]).
struct ListenerKinds {
    /// The load balancer this socket serves, published once the create that opened it has
    /// minted the ARN. Before then the address accepts nothing: there is no load balancer to
    /// read listeners off.
    load_balancer: Arc<OnceLock<String>>,
    /// The ONE shared store the control plane writes, so the answer is the listener
    /// configuration a create, a modify or a delete has just persisted.
    state: ::engine::ServiceState<super::ComAmazonawsElasticloadbalancingv2ElasticloadbalancingV10State>,
}

impl ::service_common::dialable_data_planes::AcceptsConnections for ListenerKinds {
    fn accepts_connection(&self, encrypted: bool) -> bool {
        let Some(load_balancer_arn) = self.load_balancer.get() else {
            return false;
        };
        let store = self.state.lock();
        let Some(record) = store.load_balancers.get(load_balancer_arn) else {
            return false;
        };
        crate::service::listener_socket::listener_reached(&store, record, encrypted).is_some()
    }
}

/// Open the socket one load balancer is served on, and report the address it answers at —
/// or `None` when this engine vends no listeners, in which case the caller publishes the
/// load balancer's name with no port beside it.
///
/// `callback` is the handle into the emulator this request is running within
/// (`ctx.callback()`), which is how a request the socket accepts reaches the data plane: the
/// socket is not a second emulator, it is a second ADDRESS of this one.
pub async fn open_load_balancer_endpoint<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: EmbeddedEmulator,
) -> Option<LoadBalancerEndpoint> {
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    let load_balancer: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
    let listeners = shared.listeners();
    let handler = Arc::new(crate::service::listener_socket::ListenerSocket::new(
        Arc::clone(&load_balancer),
        shared.state::<super::ComAmazonawsElasticloadbalancingv2ElasticloadbalancingV10State>(),
        super::certificate_key_material_directory(engine),
        callback,
        // The core's own TLS server, for a TLS connection whose listener names no
        // certificate this emulator holds key material for. The account's own certificates
        // are served by the handler itself, which is the only way the certificate ACM holds
        // can be the one presented.
        listeners.tls_upgrader().ok(),
    ));
    // The SAME handler serves both ends of the address: the connections the core accepts on
    // the socket, and the ones a client INSIDE this emulator opens to it below.
    let served = Arc::clone(&handler);
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one
    // built with no IO driver, which is what a host that drives this emulator in process
    // may hand a request — leaves this create without an address of its own instead of
    // taking the request down with it: the join answers `Err`, this answers `None`, and the
    // caller publishes the load balancer's name with no port beside it.
    let opened = ::tokio::spawn(async move {
        listeners
            .tcp_plaintext(::service_common::dialable_data_planes::SharedHandler(handler))
            .await
            .ok()
    })
    .await;
    let listener = opened.ok().flatten()?;
    let authority = ::service_common::data_plane_addressing::listener_authority(&listener);
    // The address is recorded as one this emulator SERVES, so a client of the emulator's
    // own — the one an INTERNAL load balancer exists for, a function or an instance inside
    // the emulated network — reaches this load balancer's listeners by the very value the
    // control plane published, instead of being answered as a client of an address nothing
    // listens at. Such a client STATES the address it opens the connection from, which is
    // what the load balancer then has for it: the address a `source-ip` condition is
    // evaluated against and the `client:port` of its access-log record
    // ([`crate::service::listener_socket`]). The plane reads byte 0 itself, exactly as it
    // does on the socket, so the record carries no TLS upgrader of its own.
    //
    // The socket's own `host:port` is recorded here and the NAME the create goes on to
    // compose is recorded beside it ([`LoadBalancerEndpoint::publishes`]): the two are
    // spellings of ONE address, and a client is resolved by whichever of them it holds.
    let planes = ::service_common::dialable_data_planes::DialablePlanes::of(engine);
    // Which kinds of connection that address accepts is the load balancer's own listeners to
    // say ([`ListenerKinds`]), so a client that dials a kind this load balancer has no
    // listener for is answered as one dialling a port nothing listens on — rather than by
    // whichever listener it does have.
    let accepts = Arc::new(ListenerKinds {
        load_balancer: Arc::clone(&load_balancer),
        state: shared.state::<super::ComAmazonawsElasticloadbalancingv2ElasticloadbalancingV10State>(),
    });
    let plane = ::service_common::dialable_data_planes::served_in_process_accepting(
        served, None, accepts,
    );
    let dialable = planes
        .as_ref()
        .map(|planes| planes.opening([authority.clone()], super::SERVICE_NAMESPACE, &plane));
    Some(LoadBalancerEndpoint {
        authority,
        load_balancer,
        planes,
        plane,
        _listener: listener,
        _dialable: dialable,
        _published: None,
    })
}

/// The SHARED certificate key-material directory in the shared engine: call it with a
/// handler's `&*self.engine`.
///
/// What an HTTPS or TLS listener PRESENTS is the certificate Certificate Manager holds for
/// its `Certificates[].CertificateArn` — that service's resource, in that service's store,
/// which this one cannot see. The material a handshake needs (the leaf, its chain and the
/// private key that matches it) is held in ONE directory under one shared type
/// ([`::service_common::acm_certificate_key_material::CertificateKeyMaterialDirectory`]),
/// written by the service that holds the certificate and read here. The engine keys state
/// by TYPE, so a copy of its own in this service's state would be invisible to the writer.
///
/// `None` on an engine carrying no directory: a TLS connection is then served by the core's
/// own TLS server, under the emulator's own certificate, rather than refused.
pub fn certificate_key_material_directory<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<
    ::engine::ServiceState<
        ::service_common::acm_certificate_key_material::CertificateKeyMaterialDirectory,
    >,
> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(
            ::engine::InMemoryEngine::state::<
                ::service_common::acm_certificate_key_material::CertificateKeyMaterialDirectory,
            >,
        )
}
