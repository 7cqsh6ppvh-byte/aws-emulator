// SPDX-License-Identifier: CC0-1.0

//! The DATA CHANNEL a Session Manager session's stream is carried over: the opening handshake
//! this plane completes, the agent messages it then exchanges, and the shell in the managed
//! node's guest they are carried to and from.
//!
//! A session cannot be served through the emulator's front door: that door serves ONE buffered
//! request per call and refuses a protocol upgrade, so the channel is served on a socket the
//! core lends this service for it ([`crate::state::session_data_channel`] opens it and owns its
//! lifetime) and the `StreamUrl` a start announces is that socket's own address.
//!
//! # What this module does with a connection, in order
//!
//! 1. ENCRYPTION, negotiated in band: the connection's first byte says whether the client
//!    dialled `wss://` or `ws://`, and the TLS half is the core's own server
//!    ([`::service_common::in_band_tls`]), so this crate never touches a key or a certificate.
//! 2. The HANDSHAKE, whose request line names the SESSION on the data-channel path
//!    ([`crate::state::session_data_channel::session_id_from_data_channel_path`]). A handshake
//!    naming no session is refused; the TOKEN is not read here, because it travels in band —
//!    the first message a Session Manager client sends on the channel is the one that opens it.
//! 3. The channel's OPENING MESSAGE, the JSON a client sends with the `TokenValue` its
//!    `StartSession` or `ResumeSession` answered. A token that is not the one that session was
//!    last handed, a session that has been terminated, and a session whose stream is already
//!    being carried are each closed on the channel rather than refused at the handshake, which
//!    is where a client looks for them.
//! 4. The STREAM. The agent states the session it is about to carry (the handshake its own
//!    protocol carries) and the shell's PROMPT, which is what says the session is ready for a
//!    line. From then on every message the client sends is one of three things: the keystrokes
//!    of the line it typed, the SIZE of its terminal, or its answer to that handshake.
//!    Keystrokes are echoed as a terminal echoes them and each completed line is run in the
//!    node's own guest ([`::service_com_amazonaws_ec2_amazonec2::state::GuestShell`], the
//!    interactive form of the session a delivered command's script runs in), whose output goes
//!    back as the stream's own messages — so what the client reads is what the node wrote.
//! 5. The CLOSE. The session is OVER when the stream is: a shell that EXITED, a client that
//!    closed the connection and a session nothing typed into for its idle span each leave
//!    nothing for a later connection to re-establish — the shell on the node's end of the
//!    channel IS the session — so the record is ended and the session's log is delivered then
//!    ([`crate::state::session_logging`]).
//!
//! Every decision is read from this service's own store under one lock, never held across an
//! await, and the session's own shell runs where the connection does: nothing of a session
//! outlives the channel carrying it.

use ::std::pin::Pin;
use ::std::sync::{Arc, Mutex, PoisonError};
use ::std::time::{Duration, Instant, SystemTime};

use ::emulator_server::{ListenerConn, NativeHandler, TlsUpgrader};
use ::futures_util::{SinkExt as _, StreamExt as _};
use ::service_common::session_manager_agent_message as agent_message;
use ::service_common::session_manager_agent_message::AgentMessage;
use ::tokio::io::{AsyncRead, AsyncWrite};
use ::tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use ::tokio_tungstenite::tungstenite::Message;

/// The largest MESSAGE this channel reads from a client, in bytes.
///
/// Stated here rather than left to the WebSocket implementation's default, so the bound a
/// caller's bytes are buffered under is citable: one message carries the keystrokes of a typed
/// line, a terminal size or a handshake answer, and this is far above all three while keeping
/// one local client from buffering the host's memory.
const MAX_MESSAGE_BYTES: usize = 256 * 1024;

/// The largest single FRAME it reads, under the same rule.
const MAX_FRAME_BYTES: usize = MAX_MESSAGE_BYTES;

/// How many bytes may wait on the WRITE side of one connection before the implementation stops
/// buffering: four messages' worth, so a client that has stopped reading cannot pin more than
/// the output a few of its own lines came to.
const MAX_WRITE_BUFFER_BYTES: usize = 4 * MAX_MESSAGE_BYTES;

/// The explicit size bounds every connection of this channel is read and written under.
fn socket_limits() -> ::tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    ::tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES))
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_WRITE_BUFFER_BYTES)
}

/// How long the channel waits for the client's opening message before giving up on the
/// connection. THIS NUMBER IS THE EMULATOR'S: a client that completed the handshake and then
/// said nothing holds a connection, and the opening message is the first thing a Session
/// Manager client sends.
const OPENING_MESSAGE_WAIT: Duration = Duration::from_secs(30);

/// How long a session nothing is typed into is carried before the connection is given up.
///
/// "idleSessionTimeout — the amount of time of inactivity you want to allow before a session
/// ends … The default is 20 minutes" (the Session Manager preferences document), which is the
/// span a session this emulator carries is given too.
const IDLE_SESSION_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// How long one read of the connection waits before the channel looks at the SESSION again.
///
/// A session can be ended from somewhere else entirely — `TerminateSession` on this service's
/// front door — and a connection blocked on a frame would not notice. So the read is a bounded
/// wait rather than an open one: nothing sleeps for this span, and a frame that arrives inside
/// it is read the instant it does.
const FRAME_WAIT: Duration = Duration::from_secs(1);

/// How many bytes of a typed LINE this channel holds before the line is run as it stands. THIS
/// NUMBER IS THE EMULATOR'S: a client that types without ever pressing return would otherwise
/// grow this buffer without end. Far above any command line.
const MAX_TYPED_LINE_BYTES: usize = 64 * 1024;

/// The member a client's opening message carries its session token in, as
/// `StartSessionResponse$TokenValue` is spelled.
const TOKEN_VALUE_MEMBER: &str = "TokenValue";

/// The agent version this channel reports in its handshake request. The handshake states who is
/// on the node's end of the channel, and what is on it here is this emulator's own session
/// rather than a released Systems Manager agent, so the version it reports says so.
const AGENT_VERSION: &str = "aws-emulator";

/// The session type the handshake states: a start with no document "launches a shell to the
/// managed node", and a Session document of `Standard_Stream` is that same interactive shell —
/// the session type a Session Manager client carries it as.
const SESSION_TYPE: &str = "Standard_Stream";

/// The action a handshake asks the client to take, which is to agree the session type.
const SESSION_TYPE_ACTION: &str = "SessionType";

/// What a terminal writes to end a line: an interactive session is carried over a terminal,
/// which ends every line with both characters.
const TERMINAL_NEWLINE: &str = "\r\n";

/// The prompt the session writes when it is ready for a line. `PS1`'s default for the
/// superuser the agent's session runs as, which is what a client reads before it types.
const SHELL_PROMPT: &str = "# ";

/// The handler the core hands each connection accepted on the sessions' data channel.
///
/// It carries the shared ENGINE rather than this service's store alone, because the guest the
/// stream reaches is the service that owns instances' own, and the in-process callback its AWS
/// calls are made over.
pub struct SessionSocket<Eng> {
    engine: Arc<Eng>,
    #[allow(dead_code)]
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    upgrader: Option<TlsUpgrader>,
}

impl<Eng> SessionSocket<Eng> {
    /// The socket handler over `engine`, with the core's TLS server for the `wss://` half of
    /// the announced address.
    #[must_use]
    pub fn new(
        engine: Arc<Eng>,
        callback: ::smithy_server_runtime::EmbeddedEmulator,
        upgrader: Option<TlsUpgrader>,
    ) -> Self {
        Self {
            engine,
            callback,
            upgrader,
        }
    }
}

impl<Eng: Send + Sync + 'static> NativeHandler for SessionSocket<Eng> {
    /// One call per accepted connection. The handles are cloned into the connection's own
    /// future, which is what the core's `'static` handler contract asks for.
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn ::std::future::Future<Output = ()> + Send>> {
        let engine = Arc::clone(&self.engine);
        let upgrader = self.upgrader.clone();
        Box::pin(async move {
            serve_connection(engine, upgrader, conn).await;
        })
    }
}

/// How a handshake this channel does not complete is answered: an HTTP status and the sentence
/// the client reads with it.
#[derive(Debug, Clone)]
struct Refusal {
    /// The HTTP status the handshake is refused with.
    status: u16,
    /// The sentence the client reads with it.
    message: &'static str,
}

impl Refusal {
    /// The refusal as the RFC 6455 implementation writes it. A status the `http` crate cannot
    /// build is answered as the internal failure it is.
    fn rendered(&self) -> ErrorResponse {
        ::http::Response::builder()
            .status(self.status)
            .header("content-type", "application/json")
            .body(Some(
                ::serde_json::json!({ "message": self.message }).to_string(),
            ))
            .unwrap_or_else(|_| {
                ::http::Response::builder()
                    .status(500)
                    .body(None)
                    .expect("500 with no body builds")
            })
    }
}

/// What a handshake whose path names no session is answered with.
const NO_SESSION_ON_THE_PATH: &str = "The request does not name a data channel of a session.";

/// What a handshake a browser made from another site is answered with.
const CROSS_SITE: &str = "This endpoint does not serve cross-site requests.";

/// Serve one accepted connection: negotiate encryption, complete (or refuse) the handshake,
/// then carry the session the path names until either side ends it.
// The handshake callback's `Err` is the REFUSAL RESPONSE the WebSocket implementation writes
// (`http::Response<Option<String>>`), which is that dependency's own signature and is large by
// the `http` crate's measure. Boxing it is not available: the callback's type is the one
// `accept_hdr_async_with_config` takes.
#[allow(clippy::result_large_err)]
async fn serve_connection<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    upgrader: Option<TlsUpgrader>,
    conn: ListenerConn,
) {
    let Some(conn) = ::service_common::in_band_tls::negotiated(conn, upgrader).await else {
        return;
    };
    // Which session the connection is for is read inside the handshake callback the
    // implementation calls with the request it parsed, so nothing here reads or replays the
    // handshake's own bytes.
    let addressed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let naming = Arc::clone(&addressed);
    let decide = move |request: &HandshakeRequest,
                       response: HandshakeResponse|
     -> Result<HandshakeResponse, ErrorResponse> {
        match admission(request) {
            Ok(session_id) => {
                *naming.lock().unwrap_or_else(PoisonError::into_inner) = Some(session_id);
                Ok(response)
            }
            Err(refusal) => {
                ::tracing::debug!(
                    status = refusal.status,
                    message = refusal.message,
                    "refusing a session data-channel handshake"
                );
                Err(refusal.rendered())
            }
        }
    };
    let socket = match ::tokio_tungstenite::accept_hdr_async_with_config(
        conn,
        decide,
        Some(socket_limits()),
    )
    .await
    {
        Ok(socket) => socket,
        Err(error) => {
            // Either the refusal above (already written to the client by the handshake) or a
            // client that did not complete the handshake at all.
            ::tracing::debug!(%error, "a session data channel was not opened");
            return;
        }
    };
    let Some(session_id) = addressed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
    carry_session(engine, session_id, socket).await;
}

/// Which SESSION this opening handshake is for, or the refusal it earns.
///
/// The browser check the core applies to every request on one of its own HTTP listeners is
/// applied first, because an opening handshake is a request a page can make to a loopback port
/// without a CORS preflight. It is read against the address the handshake was ADDRESSED to
/// ([`::service_common::data_plane_addressing::self_origin_handshake_verdict`]): a Session
/// Manager client states, as the `Origin` of its handshake, the very address it dialled, and a
/// page of another site cannot.
fn admission(request: &HandshakeRequest) -> Result<String, Refusal> {
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    if let ::emulator_server::BrowserVerdict::Forbid(reason) =
        ::service_common::data_plane_addressing::self_origin_handshake_verdict(
            header("origin"),
            header("sec-fetch-site"),
            header(::http::header::HOST.as_str()).unwrap_or_default(),
        )
    {
        ::tracing::info!(%reason, "refusing a data-channel handshake a browser made cross-site");
        return Err(Refusal {
            status: 403,
            message: CROSS_SITE,
        });
    }
    crate::state::session_data_channel::session_id_from_data_channel_path(request.uri().path())
        .map(str::to_string)
        .ok_or(Refusal {
            status: 400,
            message: NO_SESSION_ON_THE_PATH,
        })
}

/// Carry one session over an established connection: admit it on the token its opening message
/// presents, run the node's shell for the lines the client types, and end when either side
/// does.
async fn carry_session<Eng: Send + Sync + 'static, S>(
    engine: Arc<Eng>,
    session_id: String,
    socket: ::tokio_tungstenite::WebSocketStream<S>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some(state) = crate::state::service_state(&*engine) else {
        return;
    };
    let (mut outgoing, mut incoming) = socket.split();
    let mut stream = Stream::new(&session_id);

    // The channel's opening message, which carries the token the session was last handed.
    let opened = match ::tokio::time::timeout(OPENING_MESSAGE_WAIT, incoming.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => presented_token(text.as_str()),
        Ok(Some(Ok(Message::Binary(bytes)))) => {
            ::std::str::from_utf8(&bytes).ok().and_then(presented_token)
        }
        _ => None,
    };
    let admitted = opened
        .and_then(|token| state.lock().admit_session_data_channel(&session_id, &token));
    let Some(admitted) = admitted else {
        // A token that is not this session's, a session that has been terminated and one
        // already being carried are each told so ON the channel: that is where a client looks
        // for them.
        ::tracing::info!(
            %session_id,
            "a data-channel connection presented no token this session admits"
        );
        let _ = outgoing
            .send(Message::Binary(stream.channel_closed().into()))
            .await;
        let _ = outgoing.close().await;
        return;
    };
    let region = admitted.region.clone();

    // The shell INSIDE the node's guest, built with no guard of this store held: the guest is
    // the service that owns instances' own, so that store is what hands one back. HELD as an
    // option because each line is performed OFF this connection's worker
    // ([`run_typed_line`]), which takes the shell for the length of that line.
    let Some(shell) = guest_shell(&*engine, &admitted.target) else {
        ::tracing::info!(
            %session_id,
            "nothing of this session's node is left to carry its stream"
        );
        state
            .lock()
            .release_session_data_channel(&region, &session_id);
        let _ = outgoing
            .send(Message::Binary(stream.channel_closed().into()))
            .await;
        let _ = outgoing.close().await;
        return;
    };

    // The agent states the session it is about to carry. A client that answers it is sent the
    // completion before the stream starts; one that does not is carried all the same, because
    // what it then sends is the stream itself.
    if outgoing
        .send(Message::Binary(stream.handshake_request().into()))
        .await
        .is_err()
    {
        state
            .lock()
            .release_session_data_channel(&region, &session_id);
        return;
    }

    let mut shell = Some(shell);
    let mut typed = String::new();
    let mut exited = false;
    let mut last_frame = Instant::now();
    // The shell in the guest is UP, and the first thing it writes is its prompt: that is what
    // says the session is ready for a line, and it is on the session's stream whether or not
    // the client ever types into it — which is why a session nobody typed into still has a log
    // of its own.
    if !write_to_client(
        &state,
        &mut stream,
        &mut outgoing,
        &region,
        &session_id,
        SHELL_PROMPT,
    )
    .await
    {
        state
            .lock()
            .release_session_data_channel(&region, &session_id);
        return;
    }
    loop {
        // A session can be ended from this service's own front door while its stream is being
        // carried, and such a session is one this connection carries no further.
        if !state
            .lock()
            .session(&region, &session_id)
            .is_some_and(crate::state::sessions::SessionRecord::is_resumable)
        {
            break;
        }
        let arrived = ::tokio::time::timeout(FRAME_WAIT, incoming.next()).await;
        let frame = match arrived {
            Ok(Some(Ok(frame))) => frame,
            // A client that closed and a connection that failed end the stream.
            Ok(_) => break,
            Err(_elapsed) => {
                if last_frame.elapsed() >= IDLE_SESSION_TIMEOUT {
                    break;
                }
                continue;
            }
        };
        last_frame = Instant::now();
        let bytes = match frame {
            Message::Binary(bytes) => bytes.to_vec(),
            Message::Text(text) => text.as_str().as_bytes().to_vec(),
            Message::Close(_) => break,
            // Ping, Pong and Frame are the protocol's own: the implementation answers a ping
            // itself and no agent message is carried in one.
            _ => continue,
        };
        let Some(message) = AgentMessage::decode(&bytes) else {
            ::tracing::debug!(%session_id, "a frame that is not an agent message was read");
            continue;
        };
        // Every message a client sends is acknowledged, as the channel's own protocol
        // acknowledges one.
        if message.message_type == agent_message::INPUT_STREAM_DATA
            && outgoing
                .send(Message::Binary(stream.acknowledge(&message).into()))
                .await
                .is_err()
        {
            break;
        }
        if message.message_type == agent_message::CHANNEL_CLOSED {
            break;
        }
        if message.message_type != agent_message::INPUT_STREAM_DATA {
            continue;
        }
        let mut written = String::new();
        match message.payload_type {
            agent_message::PAYLOAD_TYPE_HANDSHAKE_RESPONSE => {
                // The client agreed the session type, so the agent says the handshake is
                // COMPLETE: the stream itself has already started, which is what the prompt
                // above says.
                if outgoing
                    .send(Message::Binary(stream.handshake_complete().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            agent_message::PAYLOAD_TYPE_SIZE => {
                // The size of the CLIENT's terminal. The session on the node's end is a shell
                // reading its input rather than a terminal of a stated size, so there is
                // nothing of the node for this to change — and the acknowledgement above is
                // what the client waits for.
            }
            agent_message::PAYLOAD_TYPE_OUTPUT => {
                let Some(text) = message.payload_text() else {
                    continue;
                };
                // A terminal ECHOES what is typed into it, so the client reads its own line
                // back before the output of running it.
                written.push_str(&echoed(text));
                typed.push_str(&normalised(text));
            }
            // Every other payload is one this channel does not carry: an encryption challenge
            // for a session this emulator seals none of, a flag about a port nothing forwards.
            _ => continue,
        }
        // Each COMPLETE line is a line the shell reads; what is left over waits for the rest of
        // it, exactly as a shell reading its input waits.
        while let Some(end) = typed.find('\n') {
            let line: String = typed.drain(..=end).collect();
            let Some(ran) =
                run_typed_line(&mut shell, line.trim_end_matches('\n').to_string()).await
            else {
                // The line outran the span one line is given, or the work performing it is
                // gone: there is no shell left to carry the session further.
                exited = true;
                break;
            };
            written.push_str(&delivered(&ran));
            if ran.ended {
                exited = true;
                break;
            }
            written.push_str(SHELL_PROMPT);
        }
        if !exited && typed.len() > MAX_TYPED_LINE_BYTES {
            // A client typing without end is not held: the line it has typed so far is run as
            // it stands, which is what the bound above is for.
            let line = ::std::mem::take(&mut typed);
            match run_typed_line(&mut shell, line).await {
                Some(ran) => {
                    written.push_str(&delivered(&ran));
                    exited = ran.ended;
                }
                None => exited = true,
            }
        }
        if !written.is_empty()
            && !write_to_client(
                &state,
                &mut stream,
                &mut outgoing,
                &region,
                &session_id,
                &written,
            )
            .await
        {
            break;
        }
        if exited {
            // The shell EXITED, so the session it was is over: the channel says so and the
            // record is ended from here.
            let _ = outgoing
                .send(Message::Binary(stream.channel_closed().into()))
                .await;
            break;
        }
    }

    // What the shell left is the NODE's storage, kept through the store that owns the guest,
    // with no guard of this store held. A shell the span above took from this connection is one
    // nothing of this process holds any more, so there is nothing of it to keep.
    if let Some(shell) = shell {
        keep_guest_shell(&*engine, shell);
    }
    {
        let mut store = state.lock();
        store.release_session_data_channel(&region, &session_id);
        // The session is OVER, whichever side ended the stream. "Permanently ends a session and
        // closes the data connection between the Session Manager client and SSM Agent on the
        // managed node" is what the end of a session is, and the connection carrying this one is
        // what the session WAS: the shell on the node's end of it is the session, so a shell
        // that exited, a client that closed the connection and a session nothing typed into for
        // its idle span each leave nothing for a later connection to re-establish.
        if let Some(session) = store.session_mut(&region, &session_id) {
            session.terminate(SystemTime::now());
        }
    }
    // A session that is over has its LOG delivered to the bucket its preferences document
    // names — with no guard of this store held, because the write is the object store's.
    crate::state::session_logging::deliver_session_log(&*engine, &region, &session_id);
    let _ = outgoing.close().await;
    ::tracing::info!(%session_id, "a Session Manager session's data channel is closed");
}

/// How long ONE typed line may take before the connection carrying it is given up.
///
/// THIS NUMBER IS THE EMULATOR'S. A line is caller-supplied text, performed by the guest's own
/// shell, and a session's command budget bounds how MUCH one line may do but not how long it
/// takes — so the connection's own side of it is bounded in wall clock here: a line that outruns
/// this is one the client is not held waiting for, and the session is over. Far above any line a
/// client types, which is performed in memory and spends no clock of this host waiting.
const MAX_TYPED_LINE_RUNTIME: Duration = Duration::from_secs(60);

/// Perform one typed `line` in `shell`, OFF the worker serving this connection, and answer what
/// it came to — `None` for a line the session did not finish inside
/// [`MAX_TYPED_LINE_RUNTIME`], which leaves no shell to carry the session further.
///
/// The guest's shell is SYNCHRONOUS and CPU-bound (the service that owns the guest performs a
/// line on a thread of its own and joins it), so the line is performed on the blocking pool
/// rather than on this connection's worker: a line a client typed cannot hold the asynchronous
/// runtime, and the wait for it is bounded so a timeout and a shutdown can land on this task.
/// The shell is TAKEN for the length of the line and handed back with it, because the work that
/// performs it owns it.
async fn run_typed_line(
    shell: &mut Option<::service_com_amazonaws_ec2_amazonec2::state::GuestShell>,
    line: String,
) -> Option<::service_com_amazonaws_ec2_amazonec2::state::GuestShellLine> {
    let mut taken = shell.take()?;
    let performed = ::tokio::task::spawn_blocking(move || {
        let ran = taken.run_typed_line(&line);
        (taken, ran)
    });
    match ::tokio::time::timeout(MAX_TYPED_LINE_RUNTIME, performed).await {
        Ok(Ok((returned, ran))) => {
            *shell = Some(returned);
            Some(ran)
        }
        // The line outran the span above, or the work performing it ended without answering.
        // The shell it was performed in is not handed back, so what that line left the guest is
        // not kept: a session nothing can be typed into is over.
        _ => None,
    }
}

/// Write `written` to the client as one message of the session's output, and keep it as part of
/// that session's LOG — answering whether the client took it.
///
/// ONE place both happen, because what the client READS is what the session logs: a byte on the
/// stream that the log does not hold, or the other way round, would make the two accounts of one
/// session disagree. What is KEPT is bounded by the bytes a session's log holds
/// ([`crate::state::sessions::MAX_SESSION_LOG_BYTES`], applied by `append_session_log`), so a
/// client that keeps typing cannot grow this process's memory; the log is written to its bucket
/// ONCE, when the session ends ([`crate::state::session_logging::deliver_session_log`]), rather
/// than per message.
async fn write_to_client<S>(
    state: &::engine::ServiceState<crate::state::ComAmazonawsSsmAmazonssmState>,
    stream: &mut Stream,
    outgoing: &mut ::futures_util::stream::SplitSink<
        ::tokio_tungstenite::WebSocketStream<S>,
        Message,
    >,
    region: &str,
    session_id: &str,
    written: &str,
) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    state.lock().append_session_log(region, session_id, written);
    outgoing
        .send(Message::Binary(stream.output(written).into()))
        .await
        .is_ok()
}

/// The interactive shell in the guest of the node `target` names, or `None` when that service
/// holds no running, booted guest to carry a stream to.
///
/// The moves the clock already owed that instance — its launch reaching `running` and its
/// guest's first boot — were due at their own instants whether or not anybody called, so they
/// are materialised through that service's own one-stop materialiser before a shell is built in
/// the guest they bring up.
fn guest_shell<Eng: Send + Sync + 'static>(
    engine: &Eng,
    target: &str,
) -> Option<::service_com_amazonaws_ec2_amazonec2::state::GuestShell> {
    let ec2 = ::service_com_amazonaws_ec2_amazonec2::state::service_state(engine)?;
    let mut store = ec2.lock();
    store.materialize_due_transitions();
    store.prepare_instance_guest_shell(target)
}

/// Keep what one session's shell left on the machine it ran in, through the store that owns
/// that guest.
fn keep_guest_shell<Eng: Send + Sync + 'static>(
    engine: &Eng,
    shell: ::service_com_amazonaws_ec2_amazonec2::state::GuestShell,
) {
    if let Some(ec2) = ::service_com_amazonaws_ec2_amazonec2::state::service_state(engine) {
        ec2.lock().commit_instance_guest_shell(shell);
    }
}

/// The `TokenValue` a client's opening message presents, and `None` for a message that is not
/// one — a body that is not an object, or one carrying no token.
fn presented_token(text: &str) -> Option<String> {
    let body: ::serde_json::Value = ::serde_json::from_str(text).ok()?;
    body.get(TOKEN_VALUE_MEMBER)?
        .as_str()
        .map(::std::string::ToString::to_string)
}

/// `text` with every line ending written as a terminal writes one ([`TERMINAL_NEWLINE`]).
fn normalised(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// What a terminal ECHOES for `text`: the characters themselves, with each line ending written
/// as the terminal writes one.
fn echoed(text: &str) -> String {
    normalised(text).replace('\n', TERMINAL_NEWLINE)
}

/// What one typed line wrote, as the stream delivers it: the lines of both of the shell's
/// streams in the order a terminal shows them — what the program wrote, then what it reported
/// it could not do — each ended the way a terminal ends a line.
fn delivered(ran: &::service_com_amazonaws_ec2_amazonec2::state::GuestShellLine) -> String {
    ran.output
        .iter()
        .chain(ran.errors.iter())
        .map(|line| format!("{line}{TERMINAL_NEWLINE}"))
        .collect()
}

/// The agent's own side of one channel: the sequence its messages stand in, and the ids they
/// carry.
///
/// A stream's messages are NUMBERED, so a client reads them in the order the agent wrote them,
/// and the first one carries the flag that says where the sequence starts.
struct Stream {
    /// What this session is, which its message ids are derived from.
    session_id: String,
    /// How many messages this side has written.
    written: i64,
}

impl Stream {
    /// The agent's side of the channel carrying `session_id`, with nothing written yet.
    fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            written: 0,
        }
    }

    /// One message of this stream, taking the next sequence number.
    fn message(&mut self, message_type: &str, payload_type: u32, payload: Vec<u8>) -> Vec<u8> {
        let sequence = self.written;
        self.written += 1;
        let flags = if sequence == 0 {
            agent_message::FLAG_FIRST
        } else {
            0
        };
        let created = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        AgentMessage::new(
            message_type,
            sequence,
            payload_type,
            payload,
            agent_message::message_id(&self.session_id, sequence),
            u64::try_from(created).unwrap_or(u64::MAX),
            flags,
        )
        .encode()
    }

    /// The handshake request: what is on the node's end of this channel, and the session it is
    /// about to carry.
    fn handshake_request(&mut self) -> Vec<u8> {
        let payload = ::serde_json::json!({
            "AgentVersion": AGENT_VERSION,
            "RequestedClientActions": [{
                "ActionType": SESSION_TYPE_ACTION,
                "ActionParameters": { "SessionType": SESSION_TYPE },
            }],
        })
        .to_string();
        self.message(
            agent_message::OUTPUT_STREAM_DATA,
            agent_message::PAYLOAD_TYPE_HANDSHAKE_REQUEST,
            payload.into_bytes(),
        )
    }

    /// The handshake COMPLETION, which is what says the stream itself starts next.
    ///
    /// It carries how long the handshake took and the message the customer reads with it; the
    /// span is this channel's own and the message is empty, because there is nothing about the
    /// session a client has to be told before its stream.
    fn handshake_complete(&mut self) -> Vec<u8> {
        let payload = ::serde_json::json!({
            "HandshakeTimeToComplete": 0,
            "CustomerMessage": "",
        })
        .to_string();
        self.message(
            agent_message::OUTPUT_STREAM_DATA,
            agent_message::PAYLOAD_TYPE_HANDSHAKE_COMPLETE,
            payload.into_bytes(),
        )
    }

    /// One message of the session's OUTPUT.
    fn output(&mut self, text: &str) -> Vec<u8> {
        self.message(
            agent_message::OUTPUT_STREAM_DATA,
            agent_message::PAYLOAD_TYPE_OUTPUT,
            text.as_bytes().to_vec(),
        )
    }

    /// The acknowledgement of `message`, naming the message it acknowledges exactly as the
    /// channel's protocol names one.
    fn acknowledge(&mut self, message: &AgentMessage) -> Vec<u8> {
        let payload = ::serde_json::json!({
            "AcknowledgedMessageType": message.message_type,
            "AcknowledgedMessageId": message.message_id_text(),
            "AcknowledgedMessageSequenceNumber": message.sequence_number,
            "IsSequentialMessage": true,
        })
        .to_string();
        self.message(
            agent_message::ACKNOWLEDGE,
            agent_message::PAYLOAD_TYPE_OUTPUT,
            payload.into_bytes(),
        )
    }

    /// The message that says this channel is over.
    fn channel_closed(&mut self) -> Vec<u8> {
        let payload = ::serde_json::json!({
            "MessageType": agent_message::CHANNEL_CLOSED,
            "SessionId": self.session_id,
        })
        .to_string();
        self.message(
            agent_message::CHANNEL_CLOSED,
            agent_message::PAYLOAD_TYPE_OUTPUT,
            payload.into_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a client's opening message presents, read off the member the channel's protocol
    /// carries it in. The rows span a well-formed message, one carrying other members beside
    /// it, and the forms that present no token at all.
    #[test]
    fn the_token_a_client_presents_is_read_off_its_opening_message() {
        let rows: [(&str, &str, Option<&str>); 5] = [
            (
                "the message a client sends",
                r#"{"TokenValue":"abc"}"#,
                Some("abc"),
            ),
            (
                "the whole message a client sends",
                r#"{"MessageSchemaVersion":"1.0","RequestId":"r","TokenValue":"t","ClientId":"c"}"#,
                Some("t"),
            ),
            ("a message carrying no token", r#"{"ClientId":"c"}"#, None),
            ("a token that is not text", r#"{"TokenValue":7}"#, None),
            ("a body that is not an object", "[]", None),
        ];
        for (case, body, expected) in rows {
            assert_eq!(
                presented_token(body).as_deref(),
                expected,
                "case {case:?}: expected {expected:?} off {body}"
            );
        }
    }

    /// What a terminal echoes and what it delivers each end a line the way a terminal ends one,
    /// whichever ending the other side wrote. The rows span the three line endings a client can
    /// type and text carrying none.
    #[test]
    fn a_terminal_ends_every_line_the_way_a_terminal_ends_one() {
        let rows: [(&str, &str, &str); 4] = [
            ("a line ended with a newline", "ls\n", "ls\r\n"),
            ("a line ended with a return", "ls\r", "ls\r\n"),
            ("a line ended with both", "ls\r\n", "ls\r\n"),
            ("text ending no line", "ls", "ls"),
        ];
        for (case, typed, expected) in rows {
            assert_eq!(
                echoed(typed),
                expected,
                "case {case:?}: expected {expected:?} echoed for {typed:?}"
            );
        }
        let ran = ::service_com_amazonaws_ec2_amazonec2::state::GuestShellLine {
            output: vec!["one".to_string(), "two".to_string()],
            errors: vec!["not found".to_string()],
            status: 0,
            ended: false,
        };
        assert_eq!(
            delivered(&ran),
            "one\r\ntwo\r\nnot found\r\n",
            "every line a session wrote is delivered ended as a terminal ends one"
        );
    }

    /// Two messages of one stream never share an id or a sequence number, and the first one
    /// carries the flag that says where the sequence starts.
    #[test]
    fn a_stream_numbers_its_messages_and_flags_the_first() {
        let mut stream = Stream::new("a-session");
        let first = AgentMessage::decode(&stream.output("one"))
            .expect("the message a stream writes reads back");
        let second = AgentMessage::decode(&stream.output("two"))
            .expect("the message a stream writes reads back");
        assert_eq!(
            (first.sequence_number, first.flags),
            (0, agent_message::FLAG_FIRST),
            "expected the first message to open the sequence, got {first:?}"
        );
        assert_eq!(
            (second.sequence_number, second.flags),
            (1, 0),
            "expected the second message to follow it, got {second:?}"
        );
        assert_ne!(
            first.message_id, second.message_id,
            "expected two messages of one stream to carry distinct ids"
        );
    }
}
