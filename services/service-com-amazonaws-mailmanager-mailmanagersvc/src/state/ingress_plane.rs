// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS a sender delivers mail to an ingress endpoint at, and the SMTP socket that
//! answers there.
//!
//! RULE: an address a service PUBLISHES for a wire protocol is an address this emulator ANSWERS
//! that protocol on, reachable by a client that runs outside this process.
//! `GetIngressPointResponse$ARecord` is "the DNS A Record that identifies your ingress endpoint.
//! Configure your DNS Mail Exchange (MX) record with this value to route emails to Mail Manager"
//! — a value whose whole purpose is to be RESOLVED and then DIALLED: a client takes it once the
//! endpoint is `ACTIVE`, points its MX record at it and submits mail. So this service opens a
//! socket of the EMULATOR's own through the core
//! ([`::emulator_server::Listeners::tcp_plaintext`], which owns the socket, the bind interface,
//! the port range, the TLS, the handshake deadline, the idle timeout and the connection caps),
//! and publishes, as the endpoint's `ARecord`, the `host:port` of that socket — so the value a
//! caller is handed is the address a sender dials, whether that sender holds a socket of its own
//! or runs in this process ([`::service_common::dialable_data_planes`], the tree's one register
//! of the planes it has opened).
//!
//! WHICH of this machine's addresses that is, is the one shared reading of it
//! ([`::service_common::data_plane_addressing::published_listener_authority`]): the single
//! address the core bound the socket on, which is the only address such a socket accepts a
//! connection at — and, where the core took EVERY address of the machine, the address the
//! caller reached this emulator at, because every one of them answers and none of them names
//! the bind. The port is the socket's own either way: an endpoint receives on a socket of its
//! own, never on the port the control plane was called at.
//!
//! ONE socket PER ENDPOINT, because the address is what tells one endpoint's mail from another's:
//! AWS gives each ingress endpoint its own A record, the rule set and traffic policy that decide
//! a delivery are the endpoint's, and an `OPEN` endpoint authenticates nobody — so there would be
//! nothing on a shared socket to say which endpoint a connection was delivering to. The socket is
//! opened by `CreateIngressPoint`, the call that has to be able to tell a client where to send
//! mail, and the handle lives on the store entry for exactly as long as the endpoint does: see
//! [`ComAmazonawsMailmanagerMailmanagersvcState::ingress_planes`].
//!
//! The plaintext listener is the one this protocol needs: SMTP is GREETING-FIRST and negotiates
//! its encryption IN BAND (`STARTTLS`, RFC 3207), so the conversation itself owns the first bytes
//! in both directions, and the core's own TLS server is LENT to it
//! ([`::emulator_server::Listeners::tls_upgrader`]) — this service never touches a certificate or
//! a key.
//!
//! An endpoint this emulator could open NO socket for publishes no address and reports
//! [`INGRESS_POINT_STATUS_FAILED`] rather than `ACTIVE`: an endpoint whose provisioning produced
//! no address is not one a sender can deliver to, and saying it was ready would be a status no
//! provisioning produced.

use super::*;

/// The service that opened the socket, as the register of the planes this emulator serves in
/// process names it: this service's own SigV4 signing name, because Mail Manager is the Amazon
/// SES feature whose resources live in SES's namespace.
pub const SIGNING_NAME: &str = "ses";

/// The socket one ingress endpoint receives mail on, and the address it is published at.
///
/// Dropping it closes the port and severs every connection on it, so it is held on the store for
/// exactly as long as the endpoint it belongs to.
pub struct IngressPlane {
    /// The `host:port` the core says the socket is dialable at, which is what the control plane
    /// publishes as the endpoint's `ARecord`.
    a_record: String,
    /// The socket itself. Never read: it is held because dropping it closes the port.
    _listener: ::emulator_server::ResourceListener,
    /// The record that resolves this plane for an in-process client opening a connection to the
    /// published address. Never read: it is held because dropping it withdraws that address,
    /// exactly as dropping the listener closes the port. `None` on an engine that vends no such
    /// register.
    _planes: Option<::service_common::dialable_data_planes::OpenedPlanes>,
}

/// Written by hand rather than derived: a core listener handle carries no `Debug`, and what is
/// diagnosable about this record is where it answers.
impl std::fmt::Debug for IngressPlane {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IngressPlane")
            .field("a_record", &self.a_record)
            .finish_non_exhaustive()
    }
}

impl IngressPlane {
    /// The `host:port` of the SOCKET this endpoint receives on, which is both what the control
    /// plane publishes and where every sender dials it.
    #[must_use]
    pub fn a_record(&self) -> &str {
        &self.a_record
    }
}

/// Open the socket the ingress endpoint `ingress_point_id` receives mail on and answer the
/// address it is published at, or `None` when this engine vends no listener surface or the core
/// could not bind — in which case the endpoint has no address, which is reported as the failed
/// provisioning it is.
///
/// Idempotent and it disturbs no connection: an endpoint that already has a socket keeps it, so
/// a published `ARecord` never changes under a client. The store guard is taken and released
/// around the bind rather than held across it, because a lock held across an await would make
/// this future non-`Send`.
///
/// `provisioning_request` is the parts of the call that is provisioning this endpoint, which is
/// what says which address of this emulator its caller reaches it at — one half of the address
/// the endpoint is published at where the core bound every address of the machine.
pub async fn ensure_ingress_plane<Eng: Send + Sync + 'static>(
    engine: &Eng,
    state: &::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    ingress_point_id: &str,
    provisioning_request: &::http::request::Parts,
) -> Option<String> {
    if let Some(open) = state.lock().ingress_planes.get(ingress_point_id) {
        return Some(open.a_record().to_string());
    }
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    let listeners = shared.listeners();
    let handler = ::std::sync::Arc::new(ingress_smtp::IngressSmtp::new(
        state.clone(),
        ingress_point_id.to_string(),
        // The core's own TLS server, lent to this plaintext socket so a `STARTTLS` negotiation is
        // terminated by the core rather than here. An emulator that could prepare none serves
        // the senders that submit in the clear alone.
        listeners.tls_upgrader().ok(),
    ));
    // ONE handler at both ends of this endpoint's address: the core's socket, and a connection an
    // in-process client opens to that same address. Byte 0 is the handler's on both, because the
    // encryption of an SMTP submission is negotiated by the protocol itself rather than by the
    // transport.
    let served = ::service_common::dialable_data_planes::served_in_process(
        ::std::sync::Arc::clone(&handler),
        None,
    );
    let listening = ::service_common::dialable_data_planes::SharedHandler(handler);
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one built with
    // no IO driver, which is what a host driving this emulator in process may hand a request —
    // leaves this call without an address instead of taking the request down with it.
    let opened = ::tokio::spawn(async move { listeners.tcp_plaintext(listening).await.ok() }).await;
    let listener = opened.ok().flatten()?;
    // The address a sender is told to deliver to, read through the one shared reading of it: the
    // address the core bound this socket on, or — for a bind that took every address of the
    // machine — the address the call that provisioned this endpoint reached this emulator at, on
    // the port the core assigned the socket.
    let a_record = ::service_common::data_plane_addressing::published_listener_authority(
        &listener,
        provisioning_request,
    );
    // Both ends of the socket's own address answer for an in-process sender: the address this
    // endpoint PUBLISHES, which is what such a sender reads off the control plane, and the one
    // the core says the listener is dialable at, which is where the socket itself is.
    let dialable = ::service_common::data_plane_addressing::listener_authority(&listener);
    let mut answering = vec![a_record.clone()];
    if dialable != a_record {
        answering.push(dialable);
    }
    let registered = ::service_common::dialable_data_planes::DialablePlanes::of(engine)
        .map(|planes| planes.opening(answering, SIGNING_NAME, &served));
    if registered.is_none() {
        // An engine that vends no register leaves an in-process sender to the socket itself,
        // which is a deployment fact worth being able to read off a log rather than an absence
        // that looks like a successful record.
        ::tracing::debug!(
            %a_record,
            "this engine vends no register of open planes: an ingress endpoint's address is \
             reachable at the socket alone"
        );
    }
    let mut store = state.lock();
    // Another call may have opened one while this one was binding; keep the first, so a published
    // address never changes under a client. Dropping the loser closes its own port.
    if let Some(open) = store.ingress_planes.get(ingress_point_id) {
        return Some(open.a_record().to_string());
    }
    store.ingress_planes.insert(
        ingress_point_id.to_string(),
        IngressPlane {
            a_record: a_record.clone(),
            _listener: listener,
            _planes: registered,
        },
    );
    drop(store);
    ::tracing::info!(
        %ingress_point_id,
        %a_record,
        "opened the SMTP socket an ingress endpoint receives mail on: this is the address it \
         publishes as its ARecord"
    );
    Some(a_record)
}
