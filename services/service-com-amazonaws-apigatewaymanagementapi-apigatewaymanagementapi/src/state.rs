// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-apigatewaymanagementapi-apigatewaymanagementapi service:
//! the WebSocket **connection registry** every operation of this service reads.
//!
//! # The registry is the whole service
//!
//! `ApiGatewayManagementApi` models exactly three operations — `PostToConnection`,
//! `GetConnection` and `DeleteConnection` — and all three address one WebSocket
//! connection by its id. Two refusals come out of this state, split along the ENCODING of
//! the id the request sent:
//!
//! * a `ConnectionId` that is not of the shape API Gateway ISSUES
//!   ([`is_well_formed_connection_id`]) identifies no connection anywhere, so it is
//!   refused as an invalid `ConnectionId` (HTTP 400 `BadRequestException`,
//!   [`invalid_connection_id`]) from the value alone — before the registry is consulted
//!   at all;
//! * an id OF that shape which the
//!   [`connections`](ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState::connections)
//!   registry does not hold for the endpoint the request was addressed at is
//!   `GoneException` ("The connection with the provided id no longer exists"), **so a
//!   missing `connections` entry for an id of that shape is the single source of truth for
//!   that error** — whether the id was never issued, or issued and since closed.
//!
//! WHY the split matters: a caller that pushes to a connection prunes its own record of
//! that connection when it is told 410, so the 410 has to mean "this connection ended" and
//! nothing else, and it is the answer for an id API Gateway could have issued that nothing
//! here holds — one a sibling process minted, one a client kept across a restart. A value
//! API Gateway's own encoding could never have produced is a defect in the request instead,
//! and the 400 says so in a sentence ([`invalid_connection_id_message`]) where the modelled
//! `GoneException` is memberless and can carry no sentence at all.
//!
//! # One endpoint's connections
//!
//! A connection belongs to the api whose data-plane ENDPOINT minted it, and AWS publishes
//! these three operations on that same endpoint
//! (`https://{api-id}.execute-api.{region}.amazonaws.com/{stage}/@connections/{id}`), so a
//! request reaching one api's endpoint addresses only the connections established there:
//! another api's live connection id is `GoneException` on it. [`Connection::endpoint`]
//! records where a connection was established and
//! [`endpoints`](ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState::endpoints)
//! which addresses are such endpoints; a request that arrived at an address that is no
//! api's endpoint addresses the registry as a whole.
//!
//! # The STAGE an endpoint serves
//!
//! That same endpoint carries the api's STAGE in its path, and a stage no api has deployed
//! serves nothing at all: such a request is refused `403 ForbiddenException` before any of
//! the above is read. Which stages are deployed is API Gateway V2's record, so the reading
//! is asked for through [`connections_endpoint_authority`] and
//! [`crate::service`] performs it before it dispatches a request.
//!
//! # The registration seam, and the rule it follows
//!
//! None of the three modeled operations CREATES a connection: in real AWS a
//! connection comes into being when a client completes a WebSocket handshake
//! against the API's own invoke endpoint — a data-plane event this management API
//! never serves. This emulator therefore registers a connection through exactly one
//! seam, [`register_connection`], which an emulator-internal caller (a test, or a
//! future WebSocket data plane for the API that owns the connection) calls on the
//! shared engine.
//!
//! The rule, stated once so no handler has to re-decide it:
//!
//! * A connection exists **only** after [`register_connection`] registered it, and
//!   stops existing the moment it ENDS: either `DeleteConnection` removes it, or the task
//!   serving the socket it is carried on is gone ([`Connection::has_ended`]) — a connection
//!   IS its socket, so a client whose socket ended it ended as surely as a delete did, and
//!   from then on its id names a connection that no longer exists. Both halves are read in
//!   ONE place,
//!   [`ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState::connection_at`],
//!   so all three operations answer the same question the same way and which answer a
//!   caller gets never depends on which operation it called first. There is deliberately
//!   NO auto-registration on first reference: auto-registration would make
//!   `GetConnection` answer 200 for an id that never existed, which is the one
//!   answer the real service never gives. An id of the shape API Gateway issues that no
//!   connection owns is `GoneException`, which is the answer the real service does give.
//! * `ConnectedAt` is fixed when the connection is registered and never moves
//!   again — re-registering an id that is already present changes nothing.
//! * `LastActiveAt` moves only when data actually flows to the connection, i.e. on a
//!   successful `PostToConnection`. `GetConnection` reports the registry and must
//!   not alter what a later caller sees, so it never bumps it.

use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

use ::base64::Engine as _;
use ::tokio::sync::mpsc::{error::TrySendError, Sender};

pub use crate::ops::types::Identity;

/// How many bytes a `ConnectionId` carries before base64: 11, which is what encodes to the
/// 16-character single-padded token API Gateway's `@connections` endpoints mint and address
/// a connection by.
///
/// The model declares no syntax for the member — `ConnectionId` targets `__string` with
/// `@httpLabel` and `@required`, no `@pattern` and no `@length`
/// (`smithy_query(query="shape", shape="GetConnectionRequest")`) — so the shape comes from
/// what the service MINTS, and it lives here beside the registry so the ids this emulator
/// mints (`service_com_amazonaws_apigatewayv2_apigatewayv2::state::websocket_transport`)
/// and the ids these operations accept cannot drift apart.
pub const CONNECTION_ID_BYTES: usize = 11;

/// Where API Gateway's connection-id encoding carries its FORMAT marker: the 9th of the
/// [`CONNECTION_ID_BYTES`] bytes a `ConnectionId` decodes to.
pub const CONNECTION_ID_FORMAT_OFFSET: usize = 8;

/// The value that byte carries in every `ConnectionId` API Gateway hands out.
///
/// A connection id is not an arbitrary token: it is a fixed-width encoded value, and every
/// id AWS issues decodes to 11 bytes whose [`CONNECTION_ID_FORMAT_OFFSET`]th is this
/// marker — the documented `L0SM9cOFyjUCIhA=` and each id a recorded `@connections` caller
/// addressed alike (ids of the SAME encoding family that are not connection ids, such as the
/// `RequestID` an AWS error envelope carries, hold a different value there, which is what
/// makes the byte a format marker rather than payload). A value whose decoding does not
/// carry it could not have been produced by that encoding, so it names no connection: see
/// [`is_well_formed_connection_id`], which is what the three operations read off the value,
/// and [`connection_id_for`], which is how an id is MINTED so the two cannot disagree.
///
/// The model declares no syntax for the member, so the marker is READ OFF the ids AWS hands
/// out rather than from a published rule: it is an inference from every connection id
/// observed so far, and an id AWS issues whose format byte is something else would be
/// refused here where AWS answers `GoneException`. Revisit this constant, not the split it
/// decides, if such an id is ever recorded.
pub const CONNECTION_ID_FORMAT_MARKER: u8 = 0x02;

/// Whether `connection_id` is a connection identifier of the shape API Gateway issues:
/// standard base64, padded, decoding to exactly [`CONNECTION_ID_BYTES`] bytes that carry
/// [`CONNECTION_ID_FORMAT_MARKER`] at [`CONNECTION_ID_FORMAT_OFFSET`].
///
/// This is the whole of what the three operations read off the VALUE: a token of that shape
/// may name a connection (and is `GoneException` when it names none — it could have been
/// issued by another process, or by this one before a restart), while anything else — a
/// single character, text that is not base64, an unpadded token, a 200-character one, a
/// token of 11 bytes whose format marker is absent — could never have been issued, so it is
/// refused as an invalid `ConnectionId` before the registry is consulted.
///
/// Decoded by the maintained base64 implementation rather than by a hand-written alphabet
/// or length rule, so padding and the alphabet are that crate's to decide.
pub fn is_well_formed_connection_id(connection_id: &str) -> bool {
    ::base64::engine::general_purpose::STANDARD
        .decode(connection_id)
        .is_ok_and(|bytes| {
            bytes.len() == CONNECTION_ID_BYTES
                && bytes
                    .get(CONNECTION_ID_FORMAT_OFFSET)
                    .is_some_and(|marker| *marker == CONNECTION_ID_FORMAT_MARKER)
        })
}

/// The `ConnectionId` that carries `token`: its bytes, with API Gateway's format marker
/// stamped where the encoding carries it, rendered as the 16-character single-padded base64
/// token an `@connections` endpoint hands out.
///
/// The one place an id is BUILT, so every id this emulator issues is one
/// [`is_well_formed_connection_id`] accepts. A `token` shorter than
/// [`CONNECTION_ID_BYTES`] is zero-filled and a longer one truncated, so the answer is a
/// well-formed id whatever the caller had to mix it from.
pub fn connection_id_for(token: &[u8]) -> String {
    let mut bytes = [0u8; CONNECTION_ID_BYTES];
    let carried = token.len().min(CONNECTION_ID_BYTES);
    if let (Some(slots), Some(carried_bytes)) =
        (bytes.get_mut(..carried), token.get(..carried))
    {
        slots.copy_from_slice(carried_bytes);
    }
    if let Some(marker) = bytes.get_mut(CONNECTION_ID_FORMAT_OFFSET) {
        *marker = CONNECTION_ID_FORMAT_MARKER;
    }
    ::base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The ENDPOINT a request was addressed at, read off the request's own `parts`.
///
/// What it is FOR: which api's connections a `@connections` request addresses is decided by
/// the endpoint it reached (see this module's docs), and the authority is what the request
/// carries that address in.
///
/// WHO owns the reading: `service_common::data_plane_addressing`, which every plane that
/// resolves its own resource from a request's addressing asks — not this crate. This is the
/// adapter that hands it the two fields an already parsed `::http` request carries them in,
/// and [`crate::service`]'s own seam is the adapter for the runtime-API request shape, so the
/// endpoint the stage authority judges and the one the handlers scope connections to is one
/// answer about one request.
pub fn addressed_at(parts: &::http::request::Parts) -> Option<String> {
    ::service_common::data_plane_addressing::addressed_authority_of(
        parts.uri.authority().map(::http::uri::Authority::as_str),
        parts
            .headers
            .get(::http::header::HOST)
            .and_then(|value| value.to_str().ok()),
    )
    .map(str::to_string)
}

/// How many pushed payloads one LIVE connection's channel holds before a delivery to it is
/// refused.
///
/// An EMULATOR resource bound, not an AWS limit: a payload queued for a connection is bytes
/// the emulator holds on behalf of a client that is not reading them, so the depth is capped
/// and a delivery past it is refused rather than growing the process. Deep enough that a
/// caller sending a handful of payloads in a row never sees a refusal, and shallow enough
/// that the bytes one stalled connection can pin stay small (its product with the modelled
/// per-payload maximum, [`crate::ops::post_to_connection::MAX_DATA_BYTES`]).
pub const CONNECTION_PUSH_DEPTH: usize = 64;

/// The one sender of a LIVE connection's push channel: what a payload posted to that
/// connection is handed to, and what the task serving the client's socket reads the other end
/// of.
///
/// Deliberately NOT `Clone`, and owned by the registry alone. A client's socket is closed by
/// the END of this channel, which is what the serving task sees when the last sender of it is
/// dropped — so a second sender held anywhere else would be a connection the registry has
/// deleted whose client still holds an open socket, and a delete that answered its modelled
/// 204 without closing anything. A type that cannot be copied is what makes that
/// unrepresentable: a caller that reads a connection gets an observation of its reportable
/// fields ([`Connection::observed`]), which carries no way to write to the socket and no way
/// to keep it open.
#[derive(Debug)]
pub struct LiveSocket(Sender<Vec<u8>>);

impl LiveSocket {
    /// The registry's handle on the socket a task is serving: the sender of the channel that
    /// task reads, handed over by the data plane that completed the handshake and keeps no
    /// copy of it ([`open_connection`]).
    pub fn serving(pushes: Sender<Vec<u8>>) -> Self {
        Self(pushes)
    }

    /// Whether the task serving this socket is GONE, so nothing can be written to the client
    /// any more.
    fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    /// Hand `payload` to the serving task without ever waiting: it is queued for the client,
    /// or refused because the queue is full or the task is gone.
    fn try_send(&self, payload: Vec<u8>) -> Result<(), TrySendError<Vec<u8>>> {
        self.0.try_send(payload)
    }
}

/// What an emulator-internal caller OBSERVES about a registered connection: a copy of every
/// field of the record that reports something about the connection, and nothing that can
/// write to its socket or keep it open.
///
/// The answer of the read seam ([`connection`]), and deliberately not the record itself: the
/// record owns the one sender of the connection's push channel ([`LiveSocket`]), whose
/// dropping is what closes the client's socket when the connection is deleted, so a read that
/// copied the whole record would hand out a second sender and leave a deleted connection's
/// socket open for as long as the reader kept the value.
#[derive(Debug, Clone)]
pub struct ConnectionObservation {
    /// The `ConnectionId` the observed record is keyed by.
    pub connection_id: String,
    /// The observed record's `ConnectedAt`.
    pub connected_at: SystemTime,
    /// The observed record's `LastActiveAt`.
    pub last_active_at: SystemTime,
    /// The caller identity the connection was registered with.
    pub identity: Identity,
    /// The payloads the record retained when it was observed, in send order.
    pub messages: Vec<Vec<u8>>,
    /// How many payloads had been delivered to the connection in total.
    pub delivered_count: u64,
    /// How many bytes had been delivered to the connection in total.
    pub delivered_bytes: u64,
    /// The api ENDPOINT the connection was established at.
    pub endpoint: Option<String>,
    /// Whether the connection had already ENDED when it was observed
    /// ([`Connection::has_ended`]).
    pub ended: bool,
}

/// One registered WebSocket connection: everything the three modeled operations
/// read or write about it.
///
/// `identity` reuses the modeled `Identity` shape (`SourceIp` / `UserAgent`) rather
/// than a second copy of those two members, so `GetConnection` returns the stored
/// record instead of rebuilding it.
///
/// Deliberately NOT `Clone`: the record owns the connection's [`LiveSocket`], and that sole
/// ownership is what the close of the client's socket rests on. A caller that wants to read
/// what is held for a connection takes an observation of it instead
/// ([`Connection::observed`]).
#[derive(Debug)]
pub struct Connection {
    /// The `ConnectionId` (`@httpLabel`) value this record is keyed by.
    pub connection_id: String,
    /// When [`register_connection`] registered this connection. Serialized as
    /// `ConnectedAt`; never updated afterwards.
    pub connected_at: SystemTime,
    /// When data last flowed to this connection (a successful `PostToConnection`),
    /// or `connected_at` while none has. Serialized as `LastActiveAt`.
    pub last_active_at: SystemTime,
    /// The caller identity recorded for the connection at registration.
    pub identity: Identity,
    /// The most recently delivered `Data` payloads, in send order — a BOUNDED
    /// observation window, not a transcript.
    ///
    /// No modelled operation reads a connection's payloads, so this exists only for an
    /// emulator-internal caller ([`connection`]) to see what was delivered. Keeping
    /// every payload would let a caller grow shared engine state without limit (one
    /// `PostToConnection` may carry up to the modelled 131072 bytes, and the only
    /// release would be a `DeleteConnection` the same caller chooses to send), so
    /// [`Connection::push_delivered`] evicts the oldest entries until BOTH
    /// [`MAX_RETAINED_MESSAGES`] and [`MAX_RETAINED_BYTES`] hold. That caps the
    /// product of payload size and message count, which is what makes the store
    /// bounded.
    pub messages: Vec<Vec<u8>>,
    /// How many payloads `PostToConnection` has delivered to this connection in total,
    /// including ones [`Connection::messages`] has since evicted. A counter, so it
    /// stays exact without retaining bytes.
    pub delivered_count: u64,
    /// Total bytes delivered to this connection, including evicted payloads. Saturating,
    /// for the same reason.
    pub delivered_bytes: u64,
    /// The data-plane ENDPOINT this connection was established at — the `host:port` the
    /// api's own socket landed on, which is the address that api's `ApiEndpoint` announces
    /// and the one its `@connections` calls are made at.
    ///
    /// A request that reached THAT endpoint addresses this connection; one that reached
    /// another api's endpoint does not (see this module's docs). `None` for a connection
    /// registered at no endpoint, which is the emulator-internal registration seam
    /// ([`register_connection`]).
    pub endpoint: Option<String>,
    /// The LIVE socket this connection is carried on, when it is carried on one: the
    /// channel the api's own WebSocket data plane serves the connection over
    /// ([`open_connection`]). `None` for a connection registered without one, which is the
    /// emulator-internal registration seam ([`register_connection`]).
    ///
    /// What makes a `PostToConnection` a DELIVERY rather than a record: a payload handed to
    /// this channel is written to the client's socket by the task serving it. Holding the
    /// only sender here is also what closes that socket when the connection is deleted —
    /// dropping the record drops the sender, and the serving task sees its channel end.
    ///
    /// That sole holding is an invariant the close rests on, so it is enforced rather than
    /// stated: the field is private and [`LiveSocket`] is not `Clone`, so no read of a record
    /// — in this crate or outside it — can copy the sender out and keep a deleted
    /// connection's socket open.
    live: Option<LiveSocket>,
}

/// Why a payload could not be handed to a connection's live socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryRefused {
    /// The connection's channel is full: the client has stopped reading and
    /// [`CONNECTION_PUSH_DEPTH`] payloads are already waiting.
    Backlogged,
    /// The task serving the connection is gone, so the connection no longer exists.
    Closed,
}

/// How many delivered payloads one connection retains for inspection.
///
/// An EMULATOR retention bound, not an AWS limit: AWS retains nothing a caller can read
/// back, so there is no documented duration or depth to honour here. Chosen large enough
/// that a caller can see the recent traffic it sent and small enough that the retained
/// bytes per connection are bounded by `MAX_RETAINED_BYTES` below.
pub const MAX_RETAINED_MESSAGES: usize = 16;

/// Total bytes of delivered payloads one connection retains for inspection (1 MiB).
///
/// The other half of the bound: with a per-payload maximum of 131072 bytes
/// (`crate::ops::post_to_connection::MAX_DATA_BYTES`), the retained bytes per connection
/// can never exceed this, however many posts arrive. Also an emulator bound, not an AWS
/// limit.
pub const MAX_RETAINED_BYTES: usize = 1024 * 1024;

impl Connection {
    /// Whether this connection has ENDED: it is carried on a socket whose serving task is
    /// gone, so nothing can be written to the client any more.
    ///
    /// The liveness half of the existence rule this module's docs state, asked here rather
    /// than by each handler: a connection that has ended no longer exists, exactly as one
    /// `DeleteConnection` removed no longer exists, so every operation that addresses it
    /// answers `GoneException`. `false` for a connection carried on no socket (the
    /// emulator-internal registration seam, [`register_connection`]), which nothing is
    /// serving and nothing can therefore have stopped serving.
    pub fn has_ended(&self) -> bool {
        self.live.as_ref().is_some_and(LiveSocket::is_closed)
    }

    /// What a caller that READS this connection observes about it: a copy of every reportable
    /// field, and nothing that writes to the client's socket or keeps it open.
    ///
    /// The whole of what leaves the registry on a read ([`connection`]). Its answer is a
    /// value of its own, so a caller may hold it for as long as it likes: the connection's
    /// [`LiveSocket`] stays where it belongs, and a `DeleteConnection` that drops the record
    /// closes the client's socket whoever is holding an observation of it.
    pub fn observed(&self) -> ConnectionObservation {
        ConnectionObservation {
            connection_id: self.connection_id.clone(),
            connected_at: self.connected_at,
            last_active_at: self.last_active_at,
            identity: self.identity.clone(),
            messages: self.messages.clone(),
            delivered_count: self.delivered_count,
            delivered_bytes: self.delivered_bytes,
            endpoint: self.endpoint.clone(),
            ended: self.has_ended(),
        }
    }

    /// Hand `payload` to the task serving this connection's LIVE socket, or say why it could
    /// not be: the channel is full (the client is not reading), closed (the connection has
    /// ended), or absent (this connection is carried on no socket, so a delivery is recorded
    /// and nothing is written).
    ///
    /// Never blocks and never waits, so a caller of `PostToConnection` is not held up by a
    /// client that stopped reading.
    pub fn deliver(&self, payload: Vec<u8>) -> Result<(), DeliveryRefused> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        match live.try_send(payload) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(DeliveryRefused::Backlogged),
            Err(TrySendError::Closed(_)) => Err(DeliveryRefused::Closed),
        }
    }

    /// Record one delivered payload: count it, add its bytes, keep it in the bounded
    /// observation window, and evict the oldest retained payloads until both
    /// [`MAX_RETAINED_MESSAGES`] and [`MAX_RETAINED_BYTES`] hold again.
    ///
    /// The counters are never evicted, so what was delivered stays exactly reportable
    /// while the retained bytes stay bounded.
    pub fn push_delivered(&mut self, payload: Vec<u8>) {
        self.delivered_count = self.delivered_count.saturating_add(1);
        self.delivered_bytes = self
            .delivered_bytes
            .saturating_add(payload.len() as u64);
        self.messages.push(payload);

        let mut retained_bytes: usize = self.messages.iter().map(Vec::len).sum();
        while self.messages.len() > MAX_RETAINED_MESSAGES
            || (retained_bytes > MAX_RETAINED_BYTES && self.messages.len() > 1)
        {
            retained_bytes -= self.messages.remove(0).len();
        }
    }
}

/// Per-service state for com-amazonaws-apigatewaymanagementapi-apigatewaymanagementapi. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState {
    /// The connection registry, keyed by `ConnectionId`.
    pub connections: HashMap<String, Connection>,
    /// Every address that is a data-plane ENDPOINT of an api whose connections this
    /// registry holds — the `host:port` each WebSocket api's own socket landed on, told to
    /// this registry by the data plane that opened it ([`serve_connections_at`]).
    ///
    /// What it is FOR: a request that reached one of these addresses addresses exactly the
    /// connections established THERE ([`Connection::endpoint`]), so another api's live
    /// connection id is `GoneException` on it. An address that is in no entry here is no
    /// api's endpoint, and a request that reached it addresses the registry as a whole.
    pub endpoints: BTreeSet<String>,
}

impl ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState {
    /// The connection `connection_id` names for a request that reached the address
    /// `addressed_at` ([`addressed_at`]), or `None` when it names none there — which is
    /// `GoneException` for each of the three operations.
    ///
    /// The ONE place the existence rule this module's docs state is read: a record is a
    /// connection this request addresses only while it is reached through the endpoint it
    /// was established at AND has not ended ([`Connection::has_ended`]). A connection whose
    /// serving task is gone is answered for here rather than re-decided per handler, so a
    /// `GetConnection`, a `PostToConnection` and a `DeleteConnection` of the same id over
    /// the same state cannot disagree about whether it exists.
    pub fn connection_at(
        &self,
        connection_id: &str,
        addressed_at: Option<&str>,
    ) -> Option<&Connection> {
        let endpoint = self.endpoint_addressed(addressed_at);
        self.connections
            .get(connection_id)
            .filter(|connection| addressable(connection, endpoint))
    }

    /// [`Self::connection_at`] for a caller that WRITES to the connection it resolved.
    ///
    /// Reaching a connection in order to write to it is also where the records of
    /// connections that have ENDED are dropped ([`Self::forget_ended_connections`]): such a
    /// connection stopped existing when its socket did, so nothing is kept for it.
    pub fn connection_at_mut(
        &mut self,
        connection_id: &str,
        addressed_at: Option<&str>,
    ) -> Option<&mut Connection> {
        self.forget_ended_connections();
        let endpoint = self.endpoint_addressed(addressed_at).map(str::to_string);
        self.connections
            .get_mut(connection_id)
            .filter(|connection| addressable(connection, endpoint.as_deref()))
    }

    /// Forget the connection `connection_id` names at `addressed_at`, answering whether one
    /// was there to forget. The removal is what makes it gone.
    ///
    /// A connection that has already ENDED is not one there was to forget: it stopped
    /// existing when its socket did, so this answers `false` for it — `GoneException`, the
    /// same answer every other operation gives for it — and its record goes all the same.
    ///
    /// Removing the record is also what CLOSES the client's socket: the record owns the one
    /// sender of the connection's push channel, so dropping it here ends that channel and the
    /// task serving the socket writes its close frame. Nothing a reader of the registry holds
    /// can defer that, because a read copies what a record reports and never the record
    /// ([`Connection::observed`]).
    pub fn remove_connection_at(
        &mut self,
        connection_id: &str,
        addressed_at: Option<&str>,
    ) -> bool {
        self.forget_ended_connections();
        if self.connection_at(connection_id, addressed_at).is_none() {
            return false;
        }
        self.connections.remove(connection_id).is_some()
    }

    /// Drop the record of every connection that has ENDED, answering how many went.
    ///
    /// Not a decision of its own: a connection whose serving task is gone already stopped
    /// existing ([`Connection::has_ended`]), so every operation already answers
    /// `GoneException` for it whether or not its record is still held. This is what keeps
    /// the registry from holding records of connections nothing can reach, and it runs on
    /// the paths that already take the registry mutably — never on a read, which must not
    /// change what a later caller sees.
    pub fn forget_ended_connections(&mut self) -> usize {
        let held = self.connections.len();
        self.connections
            .retain(|_, connection| !connection.has_ended());
        held.saturating_sub(self.connections.len())
    }

    /// The api ENDPOINT the address `addressed_at` is, or `None` when that address is no
    /// api's endpoint — in which case the whole registry is addressed. See
    /// [`Self::endpoints`].
    fn endpoint_addressed<'a>(&self, addressed_at: Option<&'a str>) -> Option<&'a str> {
        addressed_at.filter(|address| self.endpoints.contains(*address))
    }
}

/// Whether `connection` is one the request addressing it can reach: it still EXISTS (the
/// task serving its socket has not gone, [`Connection::has_ended`]) and it is reached
/// through the api endpoint `endpoint`.
///
/// The whole of the existence rule, in one predicate both lookups above apply.
fn addressable(connection: &Connection, endpoint: Option<&str>) -> bool {
    !connection.has_ended() && reachable_at(connection, endpoint)
}

/// Whether `connection` is addressable through the api endpoint `endpoint`: a connection is
/// reached through the endpoint it was established at, and an address that is no api's
/// endpoint (`None`) reaches every connection the registry holds.
fn reachable_at(connection: &Connection, endpoint: Option<&str>) -> bool {
    match endpoint {
        Some(endpoint) => connection.endpoint.as_deref() == Some(endpoint),
        None => true,
    }
}

/// The sentence the three `@connections` operations refuse a `ConnectionId` that is not a
/// connection identifier at all with: fixed text, then the `ConnectionId` the request sent,
/// verbatim.
///
/// One wording for all three, because the refusal is about the request's own
/// `ConnectionId` (`@httpLabel`) and not about what the operation would have done with
/// the connection.
pub fn invalid_connection_id_message(connection_id: &str) -> String {
    format!("Invalid connectionId: {connection_id}")
}

/// The refusal for a `ConnectionId` that is not of the shape API Gateway ISSUES, as the
/// error channel of any of the three operations.
///
/// A value that could never have been issued ([`is_well_formed_connection_id`]: the shape,
/// and the format marker API Gateway's own encoding stamps into every id) is not a
/// connection identifier at all, so it is a bad request (HTTP 400 `BadRequestException`)
/// rather than a connection that is gone: HTTP 410 `GoneException` is "The connection with
/// the provided id no longer exists", which says the id could have named one. A caller
/// branches on the two differently — the 410 says "stop writing to this connection" and has
/// it prune its own record of the connection, the 400 says "this request is wrong" — so a
/// value that could never have named a connection answered 410 would have the caller delete
/// a record it should keep. The 400 also carries a sentence, which the memberless
/// `GoneException` cannot.
pub fn invalid_connection_id<E>(connection_id: &str) -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::bad_request(invalid_connection_id_message(connection_id))
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>)
}

/// The SHARED cell naming who judges the `@connections` ENDPOINT a request was addressed
/// through: call it with a handler's `&*self.engine`.
///
/// These operations are served on the owning api's own invoke endpoint, so a request carries
/// that api's stage in its path, and whether a stage is DEPLOYED is API Gateway V2's record
/// — a store this service cannot read, since that service depends on this one for the
/// registry above. So the owner of stages installs its own reading into this cell
/// ([`::service_common::execute_api_connections_endpoint`]) and
/// [`crate::service`] asks it before it dispatches a request.
///
/// LOCK ORDER: this cell is released before the reading it holds is called, and nothing here
/// holds the registry while asking, so this service's store and the owner's are never held
/// together.
///
/// Answer `None` for an engine that carries no state at all: nothing judges the addressing,
/// which is how an emulator the owner of stages is not mounted in reads.
pub fn connections_endpoint_authority<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<
    ::engine::ServiceState<
        ::service_common::execute_api_connections_endpoint::ConnectionsEndpointAuthority,
    >,
> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(
            ::engine::InMemoryEngine::state::<
                ::service_common::execute_api_connections_endpoint::ConnectionsEndpointAuthority,
            >,
        )
}

/// The answer for a request whose engine does not carry this service's registry at
/// all — [`service_state`] returned `None`, so there is no state to compute any
/// response from.
///
/// This service models only client errors (403/410/429), none of which describes "the
/// store is not there", and answering one of them would tell the caller something
/// false about its own request. It renders as HTTP 501 instead, with wording of its
/// own: it is deliberately NOT
/// [`Scaffolded::not_implemented`](crate::scaffolded::Scaffolded::not_implemented),
/// whose message is the machine-readable "this operation is still a stub" record.
pub fn registry_unavailable<E>(operation: &str) -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::NotImplemented(crate::scaffolded::NotImplemented {
        message: format!(
            "the engine serving {operation} does not carry this service's connection registry"
        ),
    })
}

/// Register a WebSocket connection, the one seam that makes a connection exist.
///
/// `connected_at` is the instant the handshake completed; it becomes the record's
/// `ConnectedAt` and its initial `LastActiveAt`. Returns `true` when the connection
/// was registered, and `false` without touching anything when `connection_id` is not of
/// the shape this service mints ([`is_well_formed_connection_id`]), when the id is already
/// registered (so `ConnectedAt` cannot be reset) or when `engine` does not carry this
/// service's state.
///
/// Registers a connection carried on NO socket and reached through no api endpoint: what a
/// `PostToConnection` to it does is recorded and nothing is written. A connection the api's
/// own WebSocket data plane is carrying one for is opened through [`open_connection`]
/// instead, which is handed the endpoint that api is reached at and the channel that makes a
/// post a real delivery.
pub fn register_connection<Eng: Send + Sync + 'static>(
    engine: &Eng,
    connection_id: impl Into<String>,
    identity: Identity,
    connected_at: SystemTime,
) -> bool {
    let Some(state) = service_state(engine) else {
        return false;
    };
    open_connection(&state, connection_id, identity, connected_at, None, None)
}

/// Remember that `authority` — a `host:port` — is the data-plane ENDPOINT of an api whose
/// connections this registry holds, so a `@connections` request that reaches it addresses
/// exactly the connections established there.
///
/// Called by the data plane that opened the socket, with the address that socket landed on.
/// See [`ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState::endpoints`].
pub fn serve_connections_at(
    state: &::engine::ServiceState<ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>,
    authority: &str,
) {
    state.lock().endpoints.insert(authority.to_string());
}

/// Register a WebSocket connection on the state handle itself, with the api ENDPOINT it was
/// established at and the LIVE socket it is carried on when it is carried on one.
///
/// This is the seam the WEBSOCKET data plane of the api that owns the connection calls when
/// its handshake completes: it holds the api's records and this registry under the one
/// shared engine, so it hands the channel over rather than registering an id nothing can
/// deliver to. Handing it OVER is the whole of it: `live` is a [`LiveSocket`], so the
/// registry becomes the only holder of the connection's sender and the caller keeps no copy
/// of it. `endpoint` and `live` are `None` for the emulator-internal registration
/// ([`register_connection`]).
///
/// Returns `true` when the connection was registered, and `false` without touching anything
/// when `connection_id` is not of the shape this service issues (such an id addresses no
/// connection, so registering one would hold a record no caller could reach) or when the id
/// is already registered, so `ConnectedAt` cannot be reset.
pub fn open_connection(
    state: &::engine::ServiceState<ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>,
    connection_id: impl Into<String>,
    identity: Identity,
    connected_at: SystemTime,
    endpoint: Option<String>,
    live: Option<LiveSocket>,
) -> bool {
    let connection_id = connection_id.into();
    if !is_well_formed_connection_id(&connection_id) {
        return false;
    }
    let mut guard = state.lock();
    if guard.connections.contains_key(&connection_id) {
        return false;
    }
    guard.connections.insert(
        connection_id.clone(),
        Connection {
            connection_id,
            connected_at,
            last_active_at: connected_at,
            identity,
            messages: Vec::new(),
            delivered_count: 0,
            delivered_bytes: 0,
            endpoint,
            live,
        },
    );
    true
}

/// Forget a connection that has ENDED, answering whether it was registered.
///
/// The other half of [`open_connection`], called by the data plane that was carrying the
/// connection when the socket closes: from here on the id names a connection that no longer
/// exists, which is `GoneException` for each of the three modelled operations.
pub fn close_connection(
    state: &::engine::ServiceState<ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>,
    connection_id: &str,
) -> bool {
    state.lock().connections.remove(connection_id).is_some()
}

/// This service's registry on the shared engine, as the handle the two seams above take.
///
/// `pub` because the data plane that carries a connection reaches the registry once, when
/// its socket opens, and then holds the handle for the life of that socket.
pub fn registry<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>>
{
    service_state(engine)
}

/// What the registry holds for `connection_id`, as an observation of its reportable fields
/// ([`Connection::observed`]), or `None` when no such connection is registered.
///
/// The read side of the seam: it is how an emulator-internal caller observes what
/// `PostToConnection` delivered, since the service models no operation that returns
/// a connection's messages. A RAW registry read, deliberately: it answers what is held for
/// the id, where the three modelled operations answer whether the connection EXISTS
/// (`ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState::connection_at`), so
/// an internal caller can still read the account of a connection that has since ended.
///
/// It copies what the record REPORTS and never the record itself, so holding its answer
/// observes a connection without owning any part of it: the connection's one
/// [`LiveSocket`] stays in the registry, which is what lets a `DeleteConnection` close the
/// client's socket while a reader still holds what it read.
pub fn connection<Eng: Send + Sync + 'static>(
    engine: &Eng,
    connection_id: &str,
) -> Option<ConnectionObservation> {
    service_state(engine)?
        .lock()
        .connections
        .get(connection_id)
        .map(Connection::observed)
}
