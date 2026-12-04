// SPDX-License-Identifier: CC0-1.0

//! How a connection of this data plane ENDS: the answer it is given before it does, and the
//! orderly close that follows.
//!
//! A socket this plane does not go on carrying — a refused opening handshake, bytes that are
//! no request at all, a session whose frames are over — was until now simply DROPPED. That is
//! not the same thing as closing it, and the difference is one a client sees:
//!
//! * Dropping the connection writes NOTHING, so a client waiting for the answer to the request
//!   it made reads no status line, no fields and no body. It cannot tell a refusal from an
//!   address that serves nothing, which is the one thing an HTTP answer exists to tell it.
//! * Dropping it also closes the socket with whatever the peer sent in the meantime still
//!   UNREAD in it, and a host closing a socket over unread bytes RESETS the connection instead
//!   of ending it. A reset DISCARDS what was already written to the peer — including the answer
//!   this connection just made — and surfaces at the peer as a transport error (a broken pipe,
//!   a connection reset) on its very next read, not as the end of a stream. So a client that
//!   wrote one more byte before reading loses an answer that was already on the wire.
//!
//! What this module does instead, for every connection this plane ends: write the answer, flush
//! it, STATE the close (the TLS close-notify where the connection is encrypted, and the write
//! half of the socket, so the peer reads an end of stream), and only then consume what the peer
//! still has to say — bounded by [`MAX_DISCARDED_BYTES`] and [`DISCARD_BUDGET`], since a peer
//! that keeps writing may not stop — so the socket is finally closed with nothing unread in it.
//!
//! The answer itself is written here as the ordinary HTTP response it is: a connection that is
//! being refused switches no protocol, so there is nothing of RFC 6455 in it — only the status
//! line, the fields the answer carries and its body (RFC 9112 §2.1, §3, §6).

use std::time::Duration;

use ::emulator_server::ListenerConn;
use ::tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// How many bytes of a peer's remaining traffic are consumed before a closing connection gives
/// up on draining it. One message of this plane's own ceiling: enough for the frames a client
/// had already written when the answer reached it, and bounded so a peer that keeps writing
/// cannot hold the connection open.
const MAX_DISCARDED_BYTES: usize = 131_072;

/// How long that draining may take in total. The close has already been stated when it starts,
/// so a peer reading its answer is not waiting on it; this bounds only how long a peer that
/// writes without reading keeps the connection's slot.
const DISCARD_BUDGET: Duration = Duration::from_secs(5);

/// How many bytes are read at a time while draining.
const DISCARD_CHUNK: usize = 4096;

/// The field a server states its intention to close the connection with (RFC 9112 §9.6: "A
/// server that does not support persistent connections MUST send the `close` connection option
/// in every response"), so a client reading the answer knows the end of stream behind it is the
/// server's decision and not a failure.
const CONNECTION_FIELD: &str = "connection";
const CLOSE_OPTION: &str = "close";

/// Write `response` on `conn` as an ordinary HTTP response and end the connection orderly.
///
/// The one answer a connection of this plane gets when it is not going on: see the module docs.
pub(crate) async fn answered(mut conn: ListenerConn, response: ::http::Response<Option<String>>) {
    let bytes = written(&response);
    if let Err(error) = conn.write_all(&bytes).await {
        ::tracing::debug!(%error, "a connection ended before its answer could be written");
    }
    ended(&mut conn).await;
}

/// [`answered`] with an answer of this module's own: a status and a sentence, as plain text.
///
/// Plain text rather than a service envelope, for the reason the HTTP half of this same socket
/// answers such a request in plain text ([`super::endpoint_http`]): which protocol an answer
/// belongs in is the claiming service's to decide, and no service was asked about bytes that
/// name no request.
pub(crate) async fn answered_plain(mut conn: ListenerConn, status: u16, message: &str) {
    let body = message.to_string();
    let built = ::http::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .header(::http::header::CONTENT_LENGTH, body.len())
        .body(Some(body));
    match built {
        Ok(response) => answered(conn, response).await,
        // Every argument is this function's own, so the builder cannot fail; end the
        // connection orderly rather than panicking if it ever does.
        Err(_) => ended(&mut conn).await,
    }
}

/// End `stream` orderly, with nothing more to write on it: flush, state the close, then consume
/// what the peer still sends. See the module docs.
///
/// Takes the stream by reference because the socket a session's frames were carried over is
/// owned by the WebSocket implementation rather than by the caller.
pub(crate) async fn ended<S>(stream: &mut S)
where
    S: AsyncRead + AsyncWrite + Unpin + ?Sized,
{
    let _ = stream.flush().await;
    // The close STATED: for an encrypted connection this is the TLS close-notify, and for every
    // connection it is the write half of the socket, which is the end of stream the peer reads.
    let _ = stream.shutdown().await;
    // And then nothing is left unread, so the socket is not reset on its way out. The peer has
    // already read the end of stream, so it closes its own half and this returns at once; the
    // bounds are for a peer that does not.
    let mut discarded = [0u8; DISCARD_CHUNK];
    let mut left = MAX_DISCARDED_BYTES;
    let deadline = ::tokio::time::Instant::now() + DISCARD_BUDGET;
    while left > 0 {
        match ::tokio::time::timeout_at(deadline, stream.read(&mut discarded)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(read)) => left = left.saturating_sub(read),
        }
    }
}

/// `response` as the bytes of an HTTP/1.1 response: the status line, one field line per field
/// it carries, the blank line that ends the head, and the body behind it (RFC 9112 §2.1).
///
/// The `close` connection option is stated beside the answer's own fields, because this
/// response is the last thing the connection carries ([`CONNECTION_FIELD`]).
fn written(response: &::http::Response<Option<String>>) -> Vec<u8> {
    let status = response.status();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default()
    );
    for (name, value) in response.headers() {
        // A field value that is not readable text is no field line a client can read, so it is
        // left out rather than written as bytes that would end the head early.
        if let Ok(value) = value.to_str() {
            head.push_str(name.as_str());
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
    }
    if !response.headers().contains_key(CONNECTION_FIELD) {
        head.push_str(&format!("{CONNECTION_FIELD}: {CLOSE_OPTION}\r\n"));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    if let Some(body) = response.body() {
        bytes.extend_from_slice(body.as_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row: the answer written, and what a client must find in the bytes of it.
    struct Row {
        case: &'static str,
        status: u16,
        fields: &'static [(&'static str, &'static str)],
        body: Option<&'static str>,
        expected: &'static [&'static str],
    }

    /// The status line, the fields and the body a client reads off one answer.
    #[test]
    fn an_answer_is_written_as_the_http_response_it_is() {
        // The rows span what the writing generalises over: a refusal carrying a body and the
        // fields that frame it, one carrying none, and one that already states the close.
        let cases: &[Row] = &[
            Row {
                case: "a refusal carrying its integration's own body",
                status: 403,
                fields: &[("content-length", "6")],
                body: Some("denied"),
                expected: &[
                    "HTTP/1.1 403 Forbidden\r\n",
                    "content-length: 6\r\n",
                    "connection: close\r\n",
                    "\r\ndenied",
                ],
            },
            Row {
                case: "a refusal with no body at all",
                status: 401,
                fields: &[],
                body: None,
                expected: &["HTTP/1.1 401 Unauthorized\r\n", "connection: close\r\n"],
            },
            Row {
                case: "an answer that states the close itself, which is not stated twice",
                status: 400,
                fields: &[("connection", "close")],
                body: Some("no"),
                expected: &["HTTP/1.1 400 Bad Request\r\n", "connection: close\r\n"],
            },
        ];
        for row in cases {
            let case = row.case;
            let mut builder = ::http::Response::builder().status(row.status);
            for (name, value) in row.fields {
                builder = builder.header(*name, *value);
            }
            let response = builder
                .body(row.body.map(str::to_string))
                .expect("the response builds");
            let bytes = String::from_utf8(written(&response)).expect("text was written");
            for part in row.expected {
                assert!(
                    bytes.contains(part),
                    "case {case:?}: expected {part:?} in the answer, got {bytes:?}"
                );
            }
            assert_eq!(
                bytes.matches("connection: close").count(),
                1,
                "case {case:?}: the close is stated once, got {bytes:?}"
            );
            assert!(
                bytes.ends_with(row.body.unwrap_or("\r\n")),
                "case {case:?}: the body follows the head's blank line, got {bytes:?}"
            );
        }
    }
}
