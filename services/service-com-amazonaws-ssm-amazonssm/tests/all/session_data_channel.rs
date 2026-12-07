// SPDX-License-Identifier: CC0-1.0

//! The DATA CHANNEL a started session's `StreamUrl` names, driven end to end: the handshake it
//! completes, the token it admits, the shell in the node's guest it carries, and the log the
//! session leaves in Amazon S3 when it ends.
//!
//! # The rule under test
//!
//! > `StartSession` answers "a URL and token that can be used to open a WebSocket connection
//! > for sending input and receiving outputs", and that `StreamUrl` is a data channel THIS
//! > emulator serves: a client that opens it and presents that session's `TokenValue` types
//! > into the shell of the target node's own guest and reads back what the node wrote, so what
//! > one line sets is there for the next and the shell exiting ends the session. A token is one
//! > session's: a token no session was handed, another session's, a token presented a second
//! > time while the stream is already being carried, and the token of a session that has been
//! > terminated each open no stream. When the session ends, its log is written to the bucket
//! > its own Session document names, under that bucket's default encryption configuration.
//!
//! # What the rows span
//!
//! The lines a client types (what each writes, and what the line after it then sees), every way
//! a connection can present a token that is not the one its session admits, and — for the log —
//! whether the destination bucket carries a default encryption configuration of its own,
//! whether the document states a key prefix, and whether it names a bucket at all.
//!
//! Nothing is asserted off a state struct: every session is opened through `StartSession`'s own
//! wire call, every byte is read off a real connection to the announced channel framed the way
//! a Session Manager client frames it, and every object is read back through Amazon S3's own
//! front door.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use service_common::session_manager_agent_message::{self as agent_message, AgentMessage};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};

/// How long a case waits for one frame off the channel before failing: generous for a loaded
/// test machine, and bounded so a case nothing answers fails instead of hanging the suite.
const FRAME_DEADLINE: Duration = Duration::from_secs(30);

/// The status a completed opening handshake carries (RFC 6455 §4.1).
const SWITCHING_PROTOCOLS: u16 = 101;

/// The loopback host the core binds a resource listener on by default, and so the only address
/// these cases ever dial.
const LOOPBACK_HOST: &str = "127.0.0.1";

/// The XML namespace a client puts on an Amazon S3 request payload.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The headers Amazon S3 reports a stored object's encryption in.
const SSE_HEADER: &str = "x-amz-server-side-encryption";
/// See [`SSE_HEADER`].
const SSE_KMS_KEY_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";

/// The `ServerSideEncryption` value a bucket that was never configured encrypts an object
/// under: "by default, all buckets have a default encryption configuration that uses
/// server-side encryption with Amazon S3 managed keys (SSE-S3)" (`GetBucketEncryption`).
const SSE_S3: &str = "AES256";

/// The `SessionStatus` a session a client is connected to carries, and the one a session that
/// has ended carries (the modelled `SessionStatus` enum).
const CONNECTED: &str = "Connected";
/// See [`CONNECTED`].
const TERMINATED: &str = "Terminated";

/// The socket a client gets from a completed handshake.
type ClientSocket = tokio_tungstenite::WebSocketStream<TcpStream>;

/// A client of one session's data channel: the socket, and the sequence its own messages stand
/// in — a Session Manager client numbers what it sends.
struct Channel {
    socket: ClientSocket,
    written: i64,
}

impl Channel {
    /// Send one `input_stream_data` message carrying `payload` of `payload_type`, as a client
    /// sends its keystrokes, its terminal size and its handshake answer.
    async fn send(&mut self, case: &str, payload_type: u32, payload: Vec<u8>) {
        let sequence = self.written;
        self.written += 1;
        let message = AgentMessage::new(
            agent_message::INPUT_STREAM_DATA,
            sequence,
            payload_type,
            payload,
            [u8::try_from(sequence % 251).unwrap_or_default(); 16],
            0,
            if sequence == 0 {
                agent_message::FLAG_FIRST
            } else {
                0
            },
        );
        self.socket
            .send(Message::Binary(message.encode().into()))
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the client's message must be sent, got {error}")
            });
    }

    /// Type one command LINE into the session, as a client types it: the characters and the
    /// return that ends the line.
    async fn type_line(&mut self, case: &str, line: &str) {
        self.send(
            case,
            agent_message::PAYLOAD_TYPE_OUTPUT,
            format!("{line}\n").into_bytes(),
        )
        .await;
    }

    /// State the size of the client's terminal, as a client does when its window changes.
    async fn resize(&mut self, case: &str, rows: u32, columns: u32) {
        self.send(
            case,
            agent_message::PAYLOAD_TYPE_SIZE,
            json!({ "cols": columns, "rows": rows })
                .to_string()
                .into_bytes(),
        )
        .await;
    }

    /// The next agent message the channel delivers, or `None` when none arrives within
    /// [`FRAME_DEADLINE`].
    async fn next_message(&mut self, case: &str) -> Option<AgentMessage> {
        match tokio::time::timeout(FRAME_DEADLINE, self.socket.next()).await {
            Ok(Some(Ok(Message::Binary(bytes)))) => Some(
                AgentMessage::decode(&bytes)
                    .unwrap_or_else(|| panic!("case {case:?}: a frame is not an agent message")),
            ),
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => None,
            Ok(Some(Ok(other))) => panic!("case {case:?}: unexpected frame {other:?}"),
            Ok(Some(Err(error))) => panic!("case {case:?}: the channel failed: {error}"),
            Err(_elapsed) => None,
        }
    }

    /// Read the stream until everything it has delivered so far CONTAINS `wanted`, and answer
    /// what was read. The output of a line is written as the line runs, so a case reads until
    /// what it is waiting for is there rather than assuming one message carries it.
    async fn read_until(&mut self, case: &str, wanted: &str) -> String {
        let mut read = String::new();
        while !read.contains(wanted) {
            let Some(message) = self.next_message(case).await else {
                panic!(
                    "case {case:?}: expected the stream to carry {wanted:?}, got {read:?} \
                     before it ended"
                );
            };
            if message.message_type == agent_message::OUTPUT_STREAM_DATA
                && message.payload_type == agent_message::PAYLOAD_TYPE_OUTPUT
            {
                read.push_str(message.payload_text().unwrap_or_default());
            }
        }
        read
    }
}

/// An emulator holding one managed node a session can be opened to, with that node's id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Start one session against `target`, optionally running the Session document `document`, and
/// answer its id, the channel it announced and the token that channel admits.
async fn start_session(
    emulator: &Emulator,
    case: &str,
    target: &str,
    document: Option<&str>,
) -> (String, String, String) {
    let mut request = json!({ "Target": target });
    if let Some(name) = document {
        request["DocumentName"] = json!(name);
    }
    let (status, body) = emulator.ssm(REGION, "StartSession", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartSession must be served, got {status}: {body}"
    );
    let read = |member: &str| {
        body[member]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: StartSession must answer {member}: {body}"))
            .to_string()
    };
    (read("SessionId"), read("StreamUrl"), read("TokenValue"))
}

/// The `Status` this endpoint reports for `session_id`, or `None` when it reports no such
/// session.
async fn session_status(emulator: &Emulator, case: &str, session_id: &str) -> Option<String> {
    for state in ["Active", "History"] {
        let (status, body) = emulator
            .ssm(
                REGION,
                "DescribeSessions",
                &json!({
                    "State": state,
                    "Filters": [{ "key": "SessionId", "value": session_id }],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeSessions({state}) must be served, got {status}: {body}"
        );
        if let Some(reported) = body["Sessions"].as_array().and_then(|found| found.first()) {
            return reported["Status"].as_str().map(str::to_string);
        }
    }
    None
}

/// End `session_id` through this service's own front door.
async fn terminate_session(emulator: &Emulator, case: &str, session_id: &str) {
    let (status, body) = emulator
        .ssm(REGION, "TerminateSession", &json!({ "SessionId": session_id }))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: TerminateSession must be served, got {status}: {body}"
    );
}

/// The port of an announced `StreamUrl`, having checked its host is [`LOOPBACK_HOST`] — so the
/// dial below names that literal and reaches nothing else — and the path it carries.
fn dialled(case: &str, stream_url: &str) -> (u16, String) {
    let rest = stream_url
        .strip_prefix("wss://")
        .unwrap_or_else(|| panic!("case {case:?}: expected a wss:// URL, got {stream_url:?}"));
    let (authority, path) = rest
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected a path, got {stream_url:?}"));
    let (host, port) = authority
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("case {case:?}: expected a host:port, got {authority:?}"));
    assert_eq!(
        host, LOOPBACK_HOST,
        "case {case:?}: a session's channel must be served on this emulator's own loopback \
         listener, got {authority:?}"
    );
    let port = port
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a port, got {authority:?}"));
    (port, format!("/{path}"))
}

/// Open the data channel `stream_url` names and present `token` on it, as a Session Manager
/// client does: the established channel, or `None` when the channel closed instead of carrying
/// the session.
async fn dial(case: &str, stream_url: &str, token: &str) -> Option<Channel> {
    let (port, path) = dialled(case, stream_url);
    // The emulator's own loopback port, named as a literal: a case dials this address and
    // nothing else ([`dialled`] has already held the announced host to it).
    let stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the announced channel must accept a connection, got {error}")
        });
    let (socket, response) =
        tokio_tungstenite::client_async(format!("ws://{LOOPBACK_HOST}:{port}{path}"), stream)
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the opening handshake must complete, got {error}")
            });
    assert_eq!(
        response.status().as_u16(),
        SWITCHING_PROTOCOLS,
        "case {case:?}: a completed handshake must answer 101"
    );
    let mut channel = Channel { socket, written: 0 };
    // The opening message a Session Manager client sends on a data channel, carrying the token
    // the call that minted the session answered.
    channel
        .socket
        .send(Message::Text(
            json!({
                "MessageSchemaVersion": "1.0",
                "RequestId": "00000000-0000-0000-0000-000000000001",
                "TokenValue": token,
                "ClientId": "00000000-0000-0000-0000-000000000002",
                "ClientVersion": "1.2.0.0",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the opening message must be sent, got {error}")
        });
    // The agent states the session it is about to carry; a client answers that handshake and
    // reads the completion, after which the stream itself starts.
    let first = channel.next_message(case).await?;
    if first.message_type == agent_message::CHANNEL_CLOSED {
        return None;
    }
    assert_eq!(
        (first.message_type.as_str(), first.payload_type),
        (
            agent_message::OUTPUT_STREAM_DATA,
            agent_message::PAYLOAD_TYPE_HANDSHAKE_REQUEST
        ),
        "case {case:?}: expected the agent's handshake request first, got {first:?}"
    );
    channel
        .send(
            case,
            agent_message::PAYLOAD_TYPE_HANDSHAKE_RESPONSE,
            json!({
                "ClientVersion": "1.2.0.0",
                "ProcessedClientActions": [{ "ActionType": "SessionType", "ActionStatus": 1 }],
            })
            .to_string()
            .into_bytes(),
        )
        .await;
    Some(channel)
}

/// RULE: the `StreamUrl` a start announces completes a WebSocket handshake on this emulator and
/// then carries the shell of the target node's own guest — each line the client types echoed,
/// run in that guest and answered with what the guest wrote, with what one line left there for
/// the next.
#[tokio::test]
async fn a_started_sessions_stream_url_carries_the_shell_of_the_nodes_guest() {
    let emulator = Emulator::new();
    let case = "the session of a managed node";
    let instance = node(&emulator, case, "session-channel-shell").await;
    let (session_id, stream_url, token) = start_session(&emulator, case, &instance, None).await;

    let mut channel = dial(case, &stream_url, &token)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the session's own token must open its channel"));
    // The prompt the shell writes when it is ready for a line, which is what a client reads
    // before it types.
    let opened = channel.read_until(case, "# ").await;
    assert!(
        opened.contains("# "),
        "case {case:?}: expected the shell's prompt on the stream, got {opened:?}"
    );
    // A client states the size of its terminal; the channel acknowledges it and the session
    // goes on.
    channel.resize(case, 40, 120).await;

    /// One row: what the case is, the line the client types, and what the stream must then
    /// carry.
    ///
    /// The rows differ along what the rule generalises over: a line whose output is its own
    /// argument, one the SHELL computes, and a pair where what the first line left in the
    /// session is what the second reads — which is what makes it one session rather than a
    /// line at a time.
    type Row = (&'static str, &'static str, &'static str);
    let rows: [Row; 4] = [
        ("a line that writes its argument", "echo opened-marker", "opened-marker"),
        (
            "a line the shell computes",
            "echo $((6*7))-marker",
            "42-marker",
        ),
        ("a line that sets a variable", "kept=held-marker", "# "),
        (
            "a line that reads what the line before it set",
            "echo $kept",
            "held-marker",
        ),
    ];
    for (row, typed, wanted) in rows {
        channel.type_line(row, typed).await;
        let read = channel.read_until(row, wanted).await;
        assert!(
            read.contains(typed),
            "case {row:?}: expected the terminal to echo {typed:?}, got {read:?}"
        );
        assert!(
            read.contains(wanted),
            "case {row:?}: expected the stream to carry {wanted:?}, got {read:?}"
        );
    }
    assert_eq!(
        session_status(&emulator, case, &session_id).await.as_deref(),
        Some(CONNECTED),
        "case {case:?}: a session whose stream is being carried is connected"
    );

    // The shell EXITING ends the session: the channel says it is over, and from then on the
    // session is reported as terminated.
    channel.type_line(case, "exit").await;
    let mut closed = false;
    while let Some(message) = channel.next_message(case).await {
        if message.message_type == agent_message::CHANNEL_CLOSED {
            closed = true;
            break;
        }
    }
    assert!(
        closed,
        "case {case:?}: expected the channel to be closed when the shell exited"
    );
    assert_eq!(
        session_status(&emulator, case, &session_id).await.as_deref(),
        Some(TERMINATED),
        "case {case:?}: a session whose shell exited has ended"
    );
}

/// RULE: a session's data channel admits the token THAT session was handed and nothing else —
/// a token no session was handed, another session's, the same token a second time while the
/// stream is already being carried, and the token of a session that has been terminated each
/// open no stream, and are told so ON the channel rather than at the handshake.
#[tokio::test]
async fn a_data_channel_admits_only_the_token_its_own_session_was_handed() {
    let emulator = Emulator::new();
    let case = "the sessions of a managed node";
    let instance = node(&emulator, case, "session-channel-tokens").await;
    let (_, carried_url, carried_token) =
        start_session(&emulator, case, &instance, None).await;
    let (other_id, _, other_token) = start_session(&emulator, case, &instance, None).await;
    let (ended_id, ended_url, ended_token) = start_session(&emulator, case, &instance, None).await;
    terminate_session(&emulator, case, &ended_id).await;

    // The stream of the first session IS carried, which is what makes the "already carried" row
    // below a second connection rather than the first.
    let mut held = dial(case, &carried_url, &carried_token)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the session's own token must open its channel"));
    let opened = held.read_until(case, "# ").await;
    assert!(
        opened.contains("# "),
        "case {case:?}: expected the carried session's prompt, got {opened:?}"
    );

    /// One row: what the case is, the channel dialled and the token presented on it.
    type Row = (&'static str, String, String);
    let rows: [Row; 4] = [
        (
            "a token no session was handed",
            carried_url.clone(),
            "not-a-token-this-endpoint-minted".to_string(),
        ),
        (
            "another session's token",
            carried_url.clone(),
            other_token.clone(),
        ),
        (
            "the same token while the stream is already carried",
            carried_url.clone(),
            carried_token.clone(),
        ),
        (
            "the token of a session that has been terminated",
            ended_url.clone(),
            ended_token.clone(),
        ),
    ];
    for (row, url, token) in rows {
        let refused = dial(row, &url, &token).await;
        assert!(
            refused.is_none(),
            "case {row:?}: expected the channel to be closed rather than carry a session"
        );
    }
    // None of the refusals changed what the endpoint holds of the sessions they named.
    assert_eq!(
        session_status(&emulator, case, &other_id).await.as_deref(),
        Some(CONNECTED),
        "case {case:?}: a session whose token was presented elsewhere is untouched"
    );
    assert_eq!(
        session_status(&emulator, case, &ended_id).await.as_deref(),
        Some(TERMINATED),
        "case {case:?}: a terminated session stays terminated"
    );
}

/// Create the bucket `name` through Amazon S3's own front door, with `encryption` as the
/// default encryption configuration a row configures on it.
async fn bucket(emulator: &Emulator, case: &str, name: &str, encryption: Option<&str>) {
    let location = format!(
        "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
         <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
    );
    let (status, body) = emulator
        .s3("PUT", &format!("/{name}"), &location, "application/xml")
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateBucket must be served, got {status}: {body}"
    );
    if let Some(payload) = encryption {
        let (status, body) = emulator
            .s3(
                "PUT",
                &format!("/{name}?encryption"),
                payload,
                "application/xml",
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutBucketEncryption must be served, got {status}: {body}"
        );
    }
}

/// The Session document a row runs: a `Standard_Stream` preferences document whose `inputs`
/// name the bucket a session's log goes to, and the key prefix when the row states one.
fn preferences_document(bucket: Option<&str>, prefix: Option<&str>) -> String {
    let mut inputs = json!({ "s3EncryptionEnabled": true });
    if let Some(bucket) = bucket {
        inputs["s3BucketName"] = json!(bucket);
    }
    if let Some(prefix) = prefix {
        inputs["s3KeyPrefix"] = json!(prefix);
    }
    json!({
        "schemaVersion": "1.0",
        "description": "Session Manager preferences",
        "sessionType": "Standard_Stream",
        "inputs": inputs,
    })
    .to_string()
}

/// RULE: when a session ENDS, its log — what the client read on the stream — is written to the
/// bucket the session's own Session document names, at the session's id under the key prefix
/// that document states, and under the DESTINATION BUCKET's default encryption configuration.
/// A document that names no bucket leaves no log.
#[tokio::test]
async fn a_session_log_is_written_under_the_destination_buckets_default_encryption() {
    let emulator = Emulator::new();
    let case = "the logged sessions of a managed node";
    let instance = node(&emulator, case, "session-channel-logs").await;

    // The destination buckets: one that was never configured, so it stands on the SSE-S3 base
    // default, and one a row configures explicitly.
    bucket(&emulator, case, "session-logs-default", None).await;
    bucket(
        &emulator,
        case,
        "session-logs-configured",
        Some(
            &format!(
                "<ServerSideEncryptionConfiguration xmlns=\"{S3_XMLNS}\"><Rule>\
                 <ApplyServerSideEncryptionByDefault><SSEAlgorithm>{SSE_S3}</SSEAlgorithm>\
                 </ApplyServerSideEncryptionByDefault><BucketKeyEnabled>false</BucketKeyEnabled>\
                 </Rule></ServerSideEncryptionConfiguration>"
            ),
        ),
    )
    .await;

    /// One row: what the case is, the document it creates and whether the start NAMES it, the
    /// bucket its `inputs` name, the key prefix it states, and the bucket and key prefix the log
    /// must then stand under.
    struct Row {
        case: &'static str,
        document: &'static str,
        /// Whether the start names that document. A row that does not relies on the account's
        /// own preferences document, which is what a session that names none runs under.
        named: bool,
        bucket: Option<&'static str>,
        prefix: Option<&'static str>,
        logged: Option<(&'static str, &'static str)>,
    }
    let rows: [Row; 5] = [
        Row {
            case: "a bucket that was never configured, with no prefix",
            document: "SSM-SessionLogsDefault",
            named: true,
            bucket: Some("session-logs-default"),
            prefix: None,
            logged: Some(("session-logs-default", "")),
        },
        Row {
            case: "a configured bucket, under a stated prefix",
            document: "SSM-SessionLogsConfigured",
            named: true,
            bucket: Some("session-logs-configured"),
            prefix: Some("sessions"),
            logged: Some(("session-logs-configured", "sessions/")),
        },
        Row {
            case: "a prefix written with the separator, which a key carries as stated",
            document: "SSM-SessionLogsPrefixed",
            named: true,
            bucket: Some("session-logs-default"),
            prefix: Some("deep/nested/"),
            logged: Some(("session-logs-default", "deep/nested//")),
        },
        Row {
            case: "a document naming no bucket",
            document: "SSM-SessionLogsUnset",
            named: true,
            bucket: None,
            prefix: None,
            logged: None,
        },
        Row {
            // "SSM-SessionManagerRunShell" is the document Session Manager keeps an account's
            // session preferences in, and a start that names no document runs under them.
            case: "a session naming no document, under the account's own preferences",
            document: "SSM-SessionManagerRunShell",
            named: false,
            bucket: Some("session-logs-configured"),
            prefix: Some("account"),
            logged: Some(("session-logs-configured", "account/")),
        },
    ];

    for row in rows {
        let content = preferences_document(row.bucket, row.prefix);
        let (status, body) = emulator
            .ssm(
                REGION,
                "CreateDocument",
                &json!({
                    "Name": row.document,
                    "DocumentType": "Session",
                    "Content": content,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateDocument must be served, got {status}: {body}",
            row.case
        );
        let named = row.named.then_some(row.document);
        let (session_id, stream_url, token) =
            start_session(&emulator, row.case, &instance, named).await;

        let mut channel = dial(row.case, &stream_url, &token)
            .await
            .unwrap_or_else(|| panic!("case {:?}: the session's channel must open", row.case));
        channel.read_until(row.case, "# ").await;
        let typed = format!("echo logged-{}", row.document);
        channel.type_line(row.case, &typed).await;
        let read = channel
            .read_until(row.case, &format!("logged-{}", row.document))
            .await;
        // The session's log is what its client READ on the stream, so the bytes asserted below
        // are the bytes this client was handed.
        terminate_session(&emulator, row.case, &session_id).await;

        let Some((bucket_name, prefix)) = row.logged else {
            // A document naming no bucket states nowhere to put a log, so no object of this
            // session stands in either bucket.
            for held in ["session-logs-default", "session-logs-configured"] {
                let (status, _) = emulator
                    .s3_head_headers(&format!("/{held}/{session_id}.log"), &[SSE_HEADER])
                    .await;
                assert_eq!(
                    status, 404,
                    "case {:?}: expected no log object in {held}, got HTTP {status}",
                    row.case
                );
            }
            continue;
        };
        let key = format!("{prefix}{session_id}.log");
        let path = format!("/{bucket_name}/{key}");
        let (status, headers) = emulator
            .s3_head_headers(&path, &[SSE_HEADER, SSE_KMS_KEY_HEADER])
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the session's log at {path}, got HTTP {status}",
            row.case
        );
        // The ENCRYPTION the object reports is the destination bucket's own default, read off
        // that bucket rather than stated here — so a log written under anything else fails
        // whatever either bucket is configured with.
        let (_, configured) = emulator
            .s3(
                "GET",
                &format!("/{bucket_name}?encryption"),
                "",
                "application/xml",
            )
            .await;
        let stated = configured
            .split("<SSEAlgorithm>")
            .nth(1)
            .and_then(|rest| rest.split("</SSEAlgorithm>").next())
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the destination bucket must report a default algorithm, got \
                     {configured}",
                    row.case
                )
            });
        assert_eq!(
            headers.first().cloned().flatten().as_deref(),
            Some(stated),
            "case {:?}: expected the log to carry the bucket's own default encryption {stated:?}",
            row.case
        );
        assert_eq!(
            headers.get(1).cloned().flatten(),
            None,
            "case {:?}: a bucket default that names no key leaves the object naming none",
            row.case
        );
        // And the object's BYTES are the session's stream: what the client read is what the log
        // holds.
        let (status, stored) = emulator.s3("GET", &path, "", "application/xml").await;
        assert_eq!(
            status, 200,
            "case {:?}: the stored log must be readable, got HTTP {status}: {stored}",
            row.case
        );
        assert!(
            stored.contains(&typed) && stored.contains(&format!("logged-{}", row.document)),
            "case {:?}: expected the log to hold the stream the client read ({read:?}), got \
             {stored:?}",
            row.case
        );
    }
}
