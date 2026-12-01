// SPDX-License-Identifier: CC0-1.0

//! The ONE server half of the RTMP(S) INGEST wire, for every service that announces an
//! address an encoder CONTRIBUTES live media to: the handshake, the chunk stream, the AMF0
//! commands a publishing encoder speaks, and the dialects real encoders speak them in.
//!
//! RULE: what identifies a contribution is the KEY the encoder presents, and nothing else
//! about how it framed its conversation. An ingest server therefore admits a publish — and
//! packages the metadata and media that follow it — on whatever MESSAGE STREAM the encoder
//! publishes on (the one a `createStream` handed it, the connection's own stream 0 for an
//! encoder that publishes without reading that answer, or any other id), after whichever
//! commands it announces its intent with that the server has no answer for (`releaseStream`,
//! `FCPublish`), at whatever chunk size it announces for its own chunks, and whatever form
//! it writes its metadata in. A publisher is never turned away over the server's own
//! bookkeeping, nor over a message the server has no reading of: an encoder that completes
//! the handshake and publishes with a key the owning service holds is ingested, and one that
//! presents a key nothing minted is TOLD so on the wire ([`PUBLISH_REFUSED_CODE`]) and
//! changes nothing.
//!
//! The protocol itself is a maintained implementation of it (the `rml_rtmp` crate): its
//! handshake, its chunk reader and writer and its AMF0 messages. What is written here is the
//! SERVER's half of the conversation, which that crate's own session type does not serve —
//! its state machine answers one dialect of it — and which is the same conversation for
//! every ingest plane: what differs per service is only what an admitted publish MEANS to
//! that service's store, which it says for itself ([`Ingest`]).
//!
//! Containment is the core's: it owns the socket, the TLS certificate and key, the bind
//! interface, the port range, the handshake deadline, the per-connection idle timeout and the
//! connection cap. This module reaches no host path, no socket and no credential — it reads
//! the connection it is handed and hands what it read to the owning service — and it retains
//! none of the media it reads, so what one publisher costs is bounded by what that service
//! keeps for it.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use ::emulator_server::{ListenerConn, NativeHandler, TlsUpgrader};
use ::rml_rtmp::chunk_io::{ChunkDeserializer, ChunkSerializer, Packet};
use ::rml_rtmp::handshake::{Handshake, HandshakeProcessResult, PeerType};
use ::rml_rtmp::messages::{PeerBandwidthLimitType, RtmpMessage, UserControlEventType};
use ::rml_rtmp::rml_amf0::Amf0Value;
use ::rml_rtmp::sessions::StreamMetadata;
use ::rml_rtmp::time::RtmpTimestamp;
use ::tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How much of the connection is read at a time.
const READ_BYTES: usize = 16 * 1024;

/// The most bytes of one message this server puts in a single chunk of its own, announced to
/// the publisher as the chunk stream is set up.
///
/// The protocol's own default is 128, which splits even a status message across chunks, so
/// every ingest server of this protocol announces a larger one as it accepts the connection —
/// and an encoder that adopts it for its own chunks tells this server so with an announcement
/// of its own, which is what the reader follows.
const CHUNK_SIZE: u32 = 4096;

/// The largest chunk this server follows a publisher to, when the publisher announces one of
/// its own: the largest message the protocol can carry, which its three-byte message length
/// fixes. A chunk larger than a whole message carries nothing more, so a publisher asking for
/// one is asking this server to read by a number of its own choosing, and is refused.
const MAX_READ_CHUNK_SIZE: u32 = 0x00ff_ffff;

/// How many bytes this server reads before it acknowledges them, announced to the publisher:
/// the window an encoder of this protocol expects to be acknowledged on.
const WINDOW_ACK_SIZE: u32 = 2_500_000;

/// The outbound bandwidth this server asks a publisher to stay inside, announced beside the
/// window.
const PEER_BANDWIDTH: u32 = 2_500_000;

/// What this server reports itself as to an encoder that asks (`fmsVer`): the media-server
/// version string of this protocol, which is the value encoders of it are written against.
const SERVER_VERSION: &str = "FMS/3,0,1,123";

/// The capabilities number that accompanies it, as an ingest server of this protocol reports.
const SERVER_CAPABILITIES: f64 = 31.0;

/// The `level` of a status that reports something went WELL.
const STATUS_LEVEL: &str = "status";

/// The `level` of a status that refuses what the client asked for.
const ERROR_LEVEL: &str = "error";

/// The status an ingest server answers an accepted connection with.
pub const CONNECT_ACCEPTED_CODE: &str = "NetConnection.Connect.Success";

/// The status an ingest server answers an admitted publish with — what tells an encoder it
/// may start sending.
pub const PUBLISH_ACCEPTED_CODE: &str = "NetStream.Publish.Start";

/// The status an ingest server refuses a publish with when the stream name it presented is
/// not one it may publish — RTMP's own code for it, which is what an encoder reports to its
/// operator.
pub const PUBLISH_REFUSED_CODE: &str = "NetStream.Publish.BadName";

/// The status an ingest plane refuses a PLAY request with: it INGESTS, and what it ingested
/// is served back — where it is served back at all — by the address the owning service
/// announces for that.
pub const PLAY_REFUSED_CODE: &str = "NetStream.Play.Failed";

/// Which of the two wires one announced address serves a publisher dialled.
///
/// The encryption of a contribution is negotiated by the protocol itself rather than by the
/// transport ([`crate::in_band_tls`]), so one announced `host:port` serves the `rtmps://` an
/// encoder of AWS dials and the `rtmp://` a cleartext publisher dials, and WHICH it was is a
/// fact about the contribution the owning service may report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// The publisher dialled the address in the clear (`rtmp://`).
    Cleartext,
    /// The publisher opened TLS on it first (`rtmps://`), and everything after that is read
    /// decrypted.
    Encrypted,
}

/// Which of the two media wires one ingested message belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// One audio message.
    Audio,
    /// One video message.
    Video,
}

/// One media message an admitted publisher sent.
#[derive(Debug, Clone, Copy)]
pub struct Media<'a> {
    /// Which wire it belongs to.
    pub kind: MediaKind,
    /// The presentation time the encoder stamped it with, in the milliseconds this protocol
    /// counts.
    pub timestamp: u32,
    /// The message itself, as the encoder packaged it.
    pub payload: &'a [u8],
}

/// What ONE service does with the publishes this wire admits: everything about a contribution
/// that is not the protocol.
///
/// The wire reads the conversation and this says what it MEANS to the owning store — which
/// keys may publish, what an admitted publish brings up, and what its end unwinds — so the
/// protocol is served once for every plane and each service states only its own half.
pub trait Ingest: Send + Sync + 'static {
    /// What one admitted publish is, in the owning service's own vocabulary: the handle its
    /// later calls are made with.
    type Contribution: Clone + Send + Sync + 'static;

    /// Admit a publish that presented `presented` over `wire`, answering the contribution it
    /// brought up, or `None` to refuse it on the wire — in which case nothing is written and
    /// the publisher is told its stream name is not one it may publish.
    ///
    /// `presented` is the stream name AS THE ENCODER PRESENTED IT: a broadcaster configures
    /// `rtmp(s)://<endpoint>/<application>/<key>`, and where an encoder splits the
    /// application off from the key — and what it appends after it — is the encoder's own
    /// business. Which reading of it is a key the store holds is the owning service's, whose
    /// keys they are.
    fn admit(&self, presented: &str, wire: Wire) -> Option<Self::Contribution>;

    /// Record what the publisher's own metadata says it is sending.
    ///
    /// Nothing by default: a service no member of which reports what an encoder says it is
    /// sending keeps nothing for it.
    fn metadata(&self, _contribution: &Self::Contribution, _metadata: &StreamMetadata) {}

    /// Take one ingested media message, answering whether `contribution` is STILL live and
    /// this publisher may keep sending.
    ///
    /// `false` is a publisher the ingest server disconnects, which is what this wire then
    /// does: a publisher left sending bytes into a resource it is no longer part of is
    /// exactly what the call that took it out meant to stop.
    fn media(&self, contribution: &Self::Contribution, media: Media<'_>) -> bool;

    /// Unwind `contribution`, because its publisher has stopped sending.
    fn ended(&self, contribution: &Self::Contribution);

    /// The text beside [`PUBLISH_REFUSED_CODE`]: what the publisher got wrong, in the owning
    /// service's own vocabulary, and nothing about the keys the store does hold.
    fn publish_refused(&self) -> &str;

    /// The text beside [`PLAY_REFUSED_CODE`]: where what this plane ingests is served back,
    /// which is never this address.
    fn play_refused(&self) -> &str;
}

/// The handler the core runs for every connection accepted on an ingest socket.
///
/// Handed to [`::emulator_server::Listeners::tcp_plaintext`], because the encryption of a
/// contribution is negotiated in band: byte 0 says which of the two wires the publisher
/// dialled.
pub struct IngestServer<I> {
    /// What an admitted publish means to the owning service.
    ingest: Arc<I>,
    /// The core's TLS server, for a publisher that dialled `rtmps://`, or `None` on an
    /// emulator that could prepare none — whose plaintext publishers are still served.
    upgrader: Option<TlsUpgrader>,
}

impl<I> IngestServer<I> {
    /// The server half of this wire, serving the publishes `ingest` admits, with `upgrader`
    /// as the core's TLS server for a publisher that opens TLS on the address first.
    #[must_use]
    pub fn new(ingest: Arc<I>, upgrader: Option<TlsUpgrader>) -> Self {
        Self { ingest, upgrader }
    }
}

impl<I: Ingest> NativeHandler for IngestServer<I> {
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let ingest = Arc::clone(&self.ingest);
        let upgrader = self.upgrader.clone();
        Box::pin(async move {
            // The connection with encryption negotiated: `rtmps://` is TLS from the first
            // byte and `rtmp://` is the RTMP handshake from the first byte, so the byte
            // itself says which the publisher dialled — read through the tree's one reading
            // of that negotiation.
            let Some((conn, encrypted)) =
                crate::in_band_tls::negotiated_scheme(conn, upgrader).await
            else {
                return;
            };
            let wire = match encrypted {
                true => Wire::Encrypted,
                false => Wire::Cleartext,
            };
            IngestConnection::new(ingest, wire).serve(conn).await;
        })
    }
}

/// What one message leaves the connection doing: the responses to write, and whether the
/// connection carries on once they are written.
///
/// A refusal is a response: it is written and flushed BEFORE the connection ends, so a
/// publisher learns why it was turned away instead of seeing a bare close.
enum Served {
    /// Write these, and keep serving.
    Serving(Vec<Packet>),
    /// Write these, then end the connection.
    Closing(Vec<Packet>),
}

/// One publisher's connection: the chunk stream it speaks on, and the contribution it has
/// brought up over it.
struct IngestConnection<I: Ingest> {
    /// What an admitted publish means to the owning service.
    ingest: Arc<I>,
    /// Which of the two wires this publisher dialled.
    wire: Wire,
    /// The contribution this connection is publishing, once a publish has been admitted.
    contribution: Option<I::Contribution>,
    /// The INBOUND half of the chunk stream: the publisher's bytes read back into messages.
    reader: ChunkDeserializer,
    /// The OUTBOUND half: this server's messages written back as chunks.
    writer: ChunkSerializer,
    /// When the connection was accepted, which every timestamp this server writes counts
    /// from — the epoch of this connection, as the protocol expects.
    opened: Instant,
    /// The message stream id the next `createStream` on this connection hands out. Ids start
    /// at one, because stream 0 is the connection's own.
    next_stream_id: u32,
    /// How many bytes the publisher asked to be acknowledged every, once it has said.
    window: Option<u32>,
    /// How many bytes have been read since the last acknowledgement this server sent.
    unacknowledged: u32,
}

impl<I: Ingest> IngestConnection<I> {
    /// A connection that has not read a message yet.
    fn new(ingest: Arc<I>, wire: Wire) -> Self {
        Self {
            ingest,
            wire,
            contribution: None,
            reader: ChunkDeserializer::new(),
            writer: ChunkSerializer::new(),
            opened: Instant::now(),
            next_stream_id: 1,
            window: None,
            unacknowledged: 0,
        }
    }

    /// Serve the connection until the publisher stops, the contribution is taken out from
    /// under it, or the wire cannot be read — and unwind what it brought up either way,
    /// because a contribution is live exactly while something is publishing it.
    async fn serve(&mut self, mut conn: ListenerConn) {
        let Some(leftover) = server_handshake(&mut conn).await else {
            return;
        };
        let mut arriving = leftover;
        loop {
            if !self.served(&mut conn, &arriving).await {
                break;
            }
            let mut buffer = [0_u8; READ_BYTES];
            arriving = match conn.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer[..read].to_vec(),
            };
        }
        self.end_contribution();
    }

    /// Read every message `arriving` completed, act on each one, write what it answered, and
    /// say whether the connection carries on.
    ///
    /// `false` ends the connection: the publisher has finished, its contribution has been
    /// taken out from under it, or it asked for something this plane does not serve. A
    /// refusal the publisher is TOLD about is written and flushed before that happens
    /// ([`Served::Closing`]), because the status is the refusal — a bare close says nothing.
    async fn served(&mut self, conn: &mut ListenerConn, arriving: &[u8]) -> bool {
        let mut answers: Vec<Packet> = self.acknowledgement(arriving.len()).into_iter().collect();
        let mut carry_on = true;
        // The bytes are handed to the reader once and then drained message by message, which
        // is how this chunk reader is driven: it holds what it could not complete yet.
        let mut unread: &[u8] = arriving;
        loop {
            let payload = match self.reader.get_next_message(unread) {
                Ok(Some(payload)) => payload,
                Ok(None) => break,
                Err(error) => {
                    ::tracing::debug!(
                        %error,
                        "an RTMP publisher sent chunks this wire could not read"
                    );
                    carry_on = false;
                    break;
                }
            };
            unread = &[];
            let stream = payload.message_stream_id;
            let arrived = payload.timestamp;
            let message = match payload.to_rtmp_message() {
                Ok(message) => message,
                // A message this wire's implementation does not model: the publisher is told
                // nothing about it and the connection carries on, which is what an ingest
                // server does with a message it has no answer for.
                Err(error) => {
                    ::tracing::debug!(
                        %error,
                        "an RTMP publisher sent a message this wire does not read"
                    );
                    continue;
                }
            };
            match self.handle(message, stream, arrived) {
                Served::Serving(packets) => answers.extend(packets),
                Served::Closing(packets) => {
                    answers.extend(packets);
                    carry_on = false;
                    break;
                }
            }
        }
        for packet in answers {
            if conn.write_all(&packet.bytes).await.is_err() {
                return false;
            }
        }
        if conn.flush().await.is_err() {
            return false;
        }
        carry_on
    }

    /// Act on one message the publisher sent.
    fn handle(&mut self, message: RtmpMessage, stream: u32, arrived: RtmpTimestamp) -> Served {
        match message {
            RtmpMessage::Amf0Command {
                command_name,
                transaction_id,
                command_object,
                additional_arguments,
            } => self.command(
                &command_name,
                transaction_id,
                command_object,
                additional_arguments,
                stream,
            ),
            RtmpMessage::Amf0Data { values } => self.data(values),
            RtmpMessage::AudioData { data } => self.media(MediaKind::Audio, arrived.value, &data),
            RtmpMessage::VideoData { data } => self.media(MediaKind::Video, arrived.value, &data),
            // The publisher is about to chunk its messages differently; everything after this
            // is read that way. A size this reader cannot take, or one past the largest
            // message the protocol can carry ([`MAX_READ_CHUNK_SIZE`]), leaves the chunk
            // stream unreadable, so the connection ends rather than carrying on out of step.
            RtmpMessage::SetChunkSize { size } if size > MAX_READ_CHUNK_SIZE => {
                ::tracing::debug!(
                    size,
                    "an RTMP publisher asked for a chunk larger than a whole message"
                );
                Served::Closing(Vec::new())
            }
            RtmpMessage::SetChunkSize { size } => {
                match self.reader.set_max_chunk_size(size as usize) {
                    Ok(()) => Served::Serving(Vec::new()),
                    Err(error) => {
                        ::tracing::debug!(
                            %error,
                            "an RTMP publisher asked for a chunk size this wire cannot read"
                        );
                        Served::Closing(Vec::new())
                    }
                }
            }
            // How often the publisher wants what it sent acknowledged
            // ([`Self::acknowledgement`]).
            RtmpMessage::WindowAcknowledgement { size } => {
                self.window = Some(size);
                Served::Serving(Vec::new())
            }
            // A publisher checking the connection is still there is answered on it.
            RtmpMessage::UserControl {
                event_type: UserControlEventType::PingRequest,
                timestamp,
                ..
            } => Served::Serving(
                self.packet(
                    RtmpMessage::UserControl {
                        event_type: UserControlEventType::PingResponse,
                        stream_id: None,
                        buffer_length: None,
                        timestamp,
                    },
                    0,
                )
                .into_iter()
                .collect(),
            ),
            // Everything else is the wire's own bookkeeping (an abort, an acknowledgement,
            // the bandwidth the peer says it will keep to, another user-control event, a
            // message type this wire does not model), which changes nothing about the
            // contribution.
            _ => Served::Serving(Vec::new()),
        }
    }

    /// Act on one AMF0 command, sent on message stream `stream`.
    fn command(
        &mut self,
        name: &str,
        transaction_id: f64,
        command_object: Amf0Value,
        arguments: Vec<Amf0Value>,
        stream: u32,
    ) -> Served {
        match name {
            "connect" => self.connect(transaction_id, command_object),
            "createStream" => self.create_stream(transaction_id),
            "publish" => self.publish(stream, arguments),
            // The publisher has finished with the stream it was publishing on: the
            // contribution it brought up is over, and the connection with it.
            "deleteStream" | "closeStream" | "FCUnpublish" if self.contribution.is_some() => {
                Served::Closing(Vec::new())
            }
            // This plane INGESTS. What it ingested is served back, where it is served back at
            // all, by another address the owning service announces, so a client asking to
            // play here is told this is not a stream it may play and the connection ends once
            // that status is written.
            "play" => {
                let refused = self.ingest.play_refused().to_string();
                Served::Closing(
                    self.status(ERROR_LEVEL, PLAY_REFUSED_CODE, &refused, stream)
                        .into_iter()
                        .collect(),
                )
            }
            // A command an ingest server has no answer for — the `releaseStream` and
            // `FCPublish` an encoder announces its intent to publish with, a bandwidth check,
            // a close of a stream nothing was publishing on: the publisher is told nothing and
            // the connection carries on, exactly as it does against a server that implements
            // none of them.
            _ => Served::Serving(Vec::new()),
        }
    }

    /// Accept a publisher's connection: the chunk stream and window this server will speak
    /// on, and the status that says the connection is up.
    ///
    /// The APPLICATION the publisher names is not what identifies the contribution — the key
    /// it publishes with is — so every application is admitted, and a connect that names none
    /// at all is admitted too.
    fn connect(&mut self, transaction_id: f64, command_object: Amf0Value) -> Served {
        let properties = match command_object {
            Amf0Value::Object(properties) => properties,
            _ => HashMap::new(),
        };
        let app = match properties.get("app") {
            Some(Amf0Value::Utf8String(app)) => app.trim_end_matches('/').to_string(),
            _ => String::new(),
        };
        // Echoed back on the status, as the protocol expects: the encoding the publisher said
        // it speaks is the encoding it is answered in.
        let object_encoding = match properties.get("objectEncoding") {
            Some(Amf0Value::Number(encoding)) => *encoding,
            _ => 0.0,
        };
        let mut answers = Vec::new();
        answers.extend(self.packet(
            RtmpMessage::WindowAcknowledgement {
                size: WINDOW_ACK_SIZE,
            },
            0,
        ));
        answers.extend(self.packet(
            RtmpMessage::SetPeerBandwidth {
                size: PEER_BANDWIDTH,
                limit_type: PeerBandwidthLimitType::Dynamic,
            },
            0,
        ));
        // The chunk size is announced by the WRITER itself, which is also what records it:
        // every chunk this server writes from here on is sized by it. What the PUBLISHER
        // sends is read at the size the publisher announces, which is the protocol's default
        // until it says otherwise ([`Self::handle`]).
        let timestamp = self.timestamp();
        if let Ok(packet) = self.writer.set_max_chunk_size(CHUNK_SIZE, timestamp) {
            answers.push(packet);
        }
        let mut server = HashMap::new();
        server.insert(
            "fmsVer".to_string(),
            Amf0Value::Utf8String(SERVER_VERSION.to_string()),
        );
        server.insert(
            "capabilities".to_string(),
            Amf0Value::Number(SERVER_CAPABILITIES),
        );
        let mut status = status_properties(
            STATUS_LEVEL,
            CONNECT_ACCEPTED_CODE,
            &format!("Successfully connected on app: {app}"),
        );
        status.insert(
            "objectEncoding".to_string(),
            Amf0Value::Number(object_encoding),
        );
        answers.extend(self.packet(
            RtmpMessage::Amf0Command {
                command_name: "_result".to_string(),
                transaction_id,
                command_object: Amf0Value::Object(server),
                additional_arguments: vec![Amf0Value::Object(status)],
            },
            0,
        ));
        Served::Serving(answers)
    }

    /// Open a message stream for the publisher and answer which one it is.
    ///
    /// The answer is sent on the connection's own stream 0, which is where a client reads it,
    /// and the id is reported for an encoder that publishes on it — one that publishes on
    /// stream 0 regardless is served just the same ([`Self::publish`]). The command object is
    /// NULL and the id the one argument beside it, which is the layout an encoder reads the
    /// answer by.
    fn create_stream(&mut self, transaction_id: f64) -> Served {
        let stream = self.next_stream_id;
        self.next_stream_id = self.next_stream_id.saturating_add(1);
        Served::Serving(
            self.packet(
                RtmpMessage::Amf0Command {
                    command_name: "_result".to_string(),
                    transaction_id,
                    command_object: Amf0Value::Null,
                    additional_arguments: vec![Amf0Value::Number(f64::from(stream))],
                },
                0,
            )
            .into_iter()
            .collect(),
        )
    }

    /// Admit or refuse a publish presenting the key in `arguments`, on message stream
    /// `stream`.
    ///
    /// The key authenticates the publish: a key the owning store holds brings up its own
    /// contribution, and anything else is refused on the wire — the publisher is TOLD its
    /// stream name is not one it may publish (the status is written before the connection
    /// ends), and nothing is written. WHICH message stream it publishes on is not part of
    /// that question: the status is answered on the stream the publish arrived on, so an
    /// encoder that publishes on the stream it was handed and one that publishes on stream 0
    /// are both served.
    ///
    /// A connection carries ONE contribution at a time, so an encoder that publishes AGAIN on
    /// it — a second `publish` on the same stream or on another — stops publishing what it was
    /// publishing first: the contribution it had is unwound before the next one is admitted,
    /// rather than left behind with nothing publishing it. A publish that is then refused ends
    /// the connection, which is where that contribution would have ended anyway.
    fn publish(&mut self, stream: u32, arguments: Vec<Amf0Value>) -> Served {
        let presented = match arguments.into_iter().next() {
            Some(Amf0Value::Utf8String(name)) => name,
            _ => String::new(),
        };
        self.end_contribution();
        let Some(admitted) = self.ingest.admit(&presented, self.wire) else {
            ::tracing::debug!(
                "a publish presenting a key no resource of this store mints was refused"
            );
            let refused = self.ingest.publish_refused().to_string();
            return Served::Closing(
                self.status(ERROR_LEVEL, PUBLISH_REFUSED_CODE, &refused, stream)
                    .into_iter()
                    .collect(),
            );
        };
        self.contribution = Some(admitted);
        let mut answers = Vec::new();
        answers.extend(self.packet(
            RtmpMessage::UserControl {
                event_type: UserControlEventType::StreamBegin,
                stream_id: Some(stream),
                buffer_length: None,
                timestamp: None,
            },
            stream,
        ));
        answers.extend(self.status(
            STATUS_LEVEL,
            PUBLISH_ACCEPTED_CODE,
            "Successfully started publishing",
            stream,
        ));
        Served::Serving(answers)
    }

    /// Hand the owning service what the publisher's own metadata says it is sending.
    ///
    /// An encoder sends it either as the `@setDataFrame` an RTMP publisher wraps its FLV
    /// metadata tag in or as the bare `onMetaData` of that tag, so both are read; the values
    /// themselves are read by the protocol implementation's own reading of them
    /// ([`StreamMetadata`]). Metadata that arrives before a publish was admitted belongs to no
    /// contribution, so it is recorded nowhere and the connection carries on — the publish
    /// that follows is what admits it.
    fn data(&mut self, mut values: Vec<Amf0Value>) -> Served {
        if matches!(values.first(), Some(Amf0Value::Utf8String(name)) if name == "@setDataFrame") {
            values.remove(0);
        }
        if !matches!(values.first(), Some(Amf0Value::Utf8String(name)) if name == "onMetaData") {
            return Served::Serving(Vec::new());
        }
        let Some(contribution) = self.contribution.clone() else {
            return Served::Serving(Vec::new());
        };
        let mut metadata = StreamMetadata::new();
        if let Some(properties) = values
            .into_iter()
            .nth(1)
            .and_then(Amf0Value::get_object_properties)
        {
            metadata.apply_metadata_values(properties);
        }
        self.ingest.metadata(&contribution, &metadata);
        Served::Serving(Vec::new())
    }

    /// Hand the owning service one ingested message, and keep serving only while it says the
    /// contribution is still live.
    ///
    /// Media before an admitted publish belongs to no contribution, so it is handed on
    /// nowhere and the connection carries on.
    fn media(&mut self, kind: MediaKind, timestamp: u32, payload: &[u8]) -> Served {
        let Some(contribution) = self.contribution.clone() else {
            return Served::Serving(Vec::new());
        };
        let still_live = self.ingest.media(
            &contribution,
            Media {
                kind,
                timestamp,
                payload,
            },
        );
        match still_live {
            true => Served::Serving(Vec::new()),
            // The contribution was taken out from under this publisher: the connection is
            // severed, which is what disconnecting an ingest session means on the wire.
            false => Served::Closing(Vec::new()),
        }
    }

    /// The acknowledgement owed for the `read` bytes that just arrived, when the publisher
    /// asked for its window to be acknowledged and this read filled it.
    fn acknowledgement(&mut self, read: usize) -> Option<Packet> {
        let window = self.window?;
        let read = u32::try_from(read).unwrap_or(u32::MAX);
        self.unacknowledged = self.unacknowledged.saturating_add(read);
        if self.unacknowledged < window {
            return None;
        }
        let sequence_number = self.unacknowledged;
        self.unacknowledged = 0;
        self.packet(RtmpMessage::Acknowledgement { sequence_number }, 0)
    }

    /// One `onStatus` the publisher is told something by, on message stream `stream`.
    fn status(
        &mut self,
        level: &str,
        code: &str,
        description: &str,
        stream: u32,
    ) -> Option<Packet> {
        let properties = status_properties(level, code, description);
        self.packet(
            RtmpMessage::Amf0Command {
                command_name: "onStatus".to_string(),
                transaction_id: 0.0,
                command_object: Amf0Value::Null,
                additional_arguments: vec![Amf0Value::Object(properties)],
            },
            stream,
        )
    }

    /// One message written out as the chunks of message stream `stream`, or `None` for a
    /// message that could not be written — in which case the publisher is told nothing about
    /// it rather than the connection carrying a half-written chunk.
    ///
    /// Every chunk header is written out IN FULL: the compressed form of a header stands on
    /// what the peer read before it, and nothing this server sends is large enough for the
    /// saving to be worth an encoder reading a header it has no earlier one for.
    fn packet(&mut self, message: RtmpMessage, stream: u32) -> Option<Packet> {
        let timestamp = self.timestamp();
        let payload = message.into_message_payload(timestamp, stream).ok()?;
        self.writer.serialize(&payload, true, false).ok()
    }

    /// How long this connection has been open, in the milliseconds the protocol's timestamps
    /// count: the epoch every message this server writes carries.
    fn timestamp(&self) -> RtmpTimestamp {
        RtmpTimestamp::new(u32::try_from(self.opened.elapsed().as_millis()).unwrap_or(u32::MAX))
    }

    /// Unwind the contribution this connection brought up, once it is over.
    fn end_contribution(&mut self) {
        let Some(contribution) = self.contribution.take() else {
            return;
        };
        self.ingest.ended(&contribution);
    }
}

/// The AMF0 object one status carries: the level it is reported at, the code that names it and
/// the text beside it — the three members an encoder reads a status by.
fn status_properties(level: &str, code: &str, description: &str) -> HashMap<String, Amf0Value> {
    HashMap::from([
        (
            "level".to_string(),
            Amf0Value::Utf8String(level.to_string()),
        ),
        ("code".to_string(), Amf0Value::Utf8String(code.to_string())),
        (
            "description".to_string(),
            Amf0Value::Utf8String(description.to_string()),
        ),
    ])
}

/// Write `bytes` and flush them, so what was written has reached the publisher rather than a
/// buffer of the connection's.
async fn write_out(conn: &mut ListenerConn, bytes: &[u8]) -> std::io::Result<()> {
    conn.write_all(bytes).await?;
    conn.flush().await
}

/// Run the server half of the RTMP handshake on `conn`, answering the bytes that arrived after
/// it — which belong to the session — or `None` for a client that did not complete one.
async fn server_handshake(conn: &mut ListenerConn) -> Option<Vec<u8>> {
    let mut handshake = Handshake::new(PeerType::Server);
    let mut buffer = [0_u8; READ_BYTES];
    loop {
        let read = match conn.read(&mut buffer).await {
            Ok(0) | Err(_) => return None,
            Ok(read) => read,
        };
        match handshake.process_bytes(&buffer[..read]) {
            // Flushed as it is written, not once the handshake is over: this half of the
            // handshake is what the publisher is waiting for before it writes the rest of its
            // own, so bytes left sitting in a buffer here would leave the two ends each
            // waiting on the other.
            Ok(HandshakeProcessResult::InProgress { response_bytes }) => {
                if !response_bytes.is_empty() && write_out(conn, &response_bytes).await.is_err() {
                    return None;
                }
            }
            Ok(HandshakeProcessResult::Completed {
                response_bytes,
                remaining_bytes,
            }) => {
                if !response_bytes.is_empty() && write_out(conn, &response_bytes).await.is_err() {
                    return None;
                }
                return conn.flush().await.ok().map(|()| remaining_bytes);
            }
            Err(error) => {
                ::tracing::debug!(
                    %error,
                    "an RTMP handshake on an ingest plane was not completed"
                );
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// RULE: the server's half of the handshake REACHES the publisher, whole, before the
    /// publisher answers anything of its own.
    ///
    /// An encoder reads the server's version, its own echo and the server's challenge — every
    /// byte of the server half — before it writes the last packet of its own, so a server that
    /// held part of its half back, or that wrote it into a buffer of the connection's without
    /// flushing it, would leave the encoder and itself each waiting on the other and no
    /// contribution could ever start.
    ///
    /// Driven through [`server_handshake`] over a real connection, from the publisher's end:
    /// what the case reads is what reached the wire.
    #[tokio::test]
    async fn the_server_half_of_the_handshake_reaches_the_publisher_whole() {
        // How many bytes each half of this handshake carries: the version byte and one packet
        // from the client, the version byte and two packets back.
        const CLIENT_HALF: usize = 1 + 1536;
        const SERVER_HALF: usize = 1 + 1536 + 1536;
        // The rows differ along how the publisher's half ARRIVES: all at once, as the version
        // byte and the packet separately, and in small pieces — an encoder's bytes reach a
        // server in whatever writes it makes and whatever segments the network hands over.
        let cases: &[(&str, usize)] = &[
            ("the whole half in one write", CLIENT_HALF),
            ("the version byte on its own", 1),
            ("small pieces", 97),
        ];
        let mut opening = vec![3_u8];
        opening.extend((0..1536).map(|byte| u8::try_from(byte % 251).unwrap_or_default()));
        for (case, piece) in cases {
            // The connection the publisher dials, and the end the server is handed — with the
            // end the server writes into BUFFERED, the way the encryption of an `rtmps://`
            // connection buffers it: what the publisher below reads is only what the server
            // flushed, so a half written and left in the buffer is a half that never reached
            // the wire.
            let (mut publisher, served) = ::tokio::io::duplex(8_192);
            let mut server: ListenerConn = Box::new(::tokio::io::BufWriter::new(served));
            let handshaking = ::tokio::spawn(async move { server_handshake(&mut server).await });
            for arriving in opening.chunks(*piece) {
                publisher
                    .write_all(arriving)
                    .await
                    .unwrap_or_else(|error| panic!("case {case:?}: the client half: {error}"));
            }
            publisher
                .flush()
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: the client half: {error}"));
            // Read the server half BEFORE answering with the last packet of the client's own:
            // a server that waits for that packet first never gets here.
            let mut answered = vec![0_u8; SERVER_HALF];
            ::tokio::time::timeout(Duration::from_secs(30), publisher.read_exact(&mut answered))
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "case {case:?}: expected the whole server half ({SERVER_HALF} bytes) to \
                         reach the publisher before it answers"
                    )
                })
                .unwrap_or_else(|error| panic!("case {case:?}: reading the server half: {error}"));
            assert_eq!(
                answered[0], 3,
                "case {case:?}: the server half opens with this protocol's version, got {}",
                answered[0]
            );
            // Only now does the publisher answer, which is what completes the handshake: the
            // bytes after it belong to the session and are handed back.
            publisher
                .write_all(&answered[1..1 + 1536])
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: the client's last packet: {error}"));
            let leftover = handshaking
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: the handshake task: {error}"));
            assert_eq!(
                leftover,
                Some(Vec::new()),
                "case {case:?}: expected a completed handshake carrying no session bytes, got \
                 {leftover:?}"
            );
        }
    }
}
