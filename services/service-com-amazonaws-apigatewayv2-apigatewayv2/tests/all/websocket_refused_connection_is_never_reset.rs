// SPDX-License-Identifier: CC0-1.0

//! What a client finds on the connection its handshake was REFUSED on after it has read the
//! refusal: a socket still being read, rather than one that resets under it.
//!
//! The rule these cases are a slice of:
//!
//! > A connection this data plane has answered and closed goes on CONSUMING whatever its peer
//! > still writes until that peer closes its own half of the socket. A client is free to read
//! > its answer and only then write again — the frame it had queued, bytes it pushes into the
//! > socket it was just refused on, its own close — and bytes written to a socket this end has
//! > stopped reading are what RESET the connection, which reaches that client as a transport
//! > error on its very next read instead of the end of stream behind its answer. So the answer
//! > stays readable and the connection ends, however much the client writes behind it and
//! > however long it waits before doing so.
//!
//! WHY a client is affected by a bound it never sees: a reset discards what was already written
//! to the peer and surfaces there as a broken pipe or a connection reset, so a refusal the
//! gateway had already written — the `$connect` integration's own status and body, the one thing
//! that tells an admitted connection from a refused one — is destroyed by this end giving up on
//! reading rather than by anything the client did wrong.
//!
//! The cases span what the rule generalises over: HOW MUCH the client writes behind the answer
//! ([`ROWS`]: a frame, a frame at this plane's own frame quota, a message at its per-message
//! ceiling, and a payload far past both — past what the kernel's own socket buffers absorb,
//! which is what lets a client observe whether the peer is still reading at all), and HOW LONG
//! it waits before writing (the second test, which keeps using the connection over a window far
//! longer than any fixed interval a drain could stop at).
//!
//! The pieces are shared rather than restated: the deployed api, its `$connect` function, the
//! TLS client and the raw-wire reader of a refusal are
//! `websocket_connect_denial_is_connection_scoped.rs`'s, whose rule — a refusal is answered on
//! its own connection and ends that connection alone — this suite continues on the transport.

use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;

use crate::http_api_backend_dispatch::given_function;
use crate::websocket_connect_denial_is_connection_scoped::{
    client_text_frame, emulator, given_api, offered, read_to_end, BODY_PARAMETER,
    DENIES_WHEN_ASKED, LOOK_AGAIN, PUSHES_BACK, REFUSE_PARAMETER, WARM_UP_BUDGET,
};
use crate::websocket_connect_identity_source_socket_answer::Answered;
use crate::websocket_tls_transport::ClientStream;

/// The refusal the `$connect` function answers every case below with: a client error carrying
/// the integration's own body, which is the class a connection request is refused in.
const REFUSED_STATUS: u16 = 403;
const REFUSED_BODY: &str = "denied";

/// How long the second test goes on using the refused connection. Generous on purpose: what it
/// has to outlast is any fixed interval this end could stop reading at, and nothing here reads
/// the clock for an assertion — every assertion is on the writes.
const KEEPS_WRITING_FOR: Duration = Duration::from_secs(12);

/// How many bytes of a payload are handed to one write, so a case that writes more than the
/// socket buffers hold is written in pieces the way a client writes a stream of frames.
const WRITE_CHUNK: usize = 16 * 1024;

/// One row: how many bytes the client writes behind the answer it has already read.
struct Row {
    case: &'static str,
    bytes: usize,
}

/// The rows span the SIZE the rule generalises over. The two middle sizes are this plane's own
/// published bounds — the 32 KiB frame quota an API Gateway WebSocket api carries, and the
/// 128 KiB per-message ceiling it enforces, which is also the modelled maximum of a payload
/// pushed the other way (`PostToConnection$Data`, `@length(max: 131072)`) — and the last is far
/// past both, and past what the kernel's socket buffers absorb, so the client can only finish
/// writing it if the peer is still reading.
const ROWS: &[Row] = &[
    Row {
        case: "one frame written behind the answer",
        bytes: 8,
    },
    Row {
        case: "a frame at this plane's own frame quota",
        bytes: 32 * 1024,
    },
    Row {
        case: "a message at this plane's per-message ceiling",
        bytes: 131_072,
    },
    Row {
        case: "more than the socket buffers hold, so only a peer still reading takes it",
        bytes: 8 * 1024 * 1024,
    },
];

/// The query string that has the `$connect` function refuse the connection request with
/// [`REFUSED_STATUS`] and [`REFUSED_BODY`], under the marker `marker`.
fn denied(marker: &str) -> String {
    format!("marker={marker}&{REFUSE_PARAMETER}={REFUSED_STATUS}&{BODY_PARAMETER}={REFUSED_BODY}")
}

/// One masked RFC 6455 TEXT frame carrying `bytes` payload bytes: a client frame "MUST" be
/// masked (RFC 6455 §5.3), and the length is written in the form that length needs (§5.2). The
/// mask is a fixed one because nothing in these cases is about which mask was chosen.
fn client_frame_of(bytes: usize) -> Vec<u8> {
    const MASK: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];
    let mut frame = vec![0x81];
    if bytes < 126 {
        frame.push(0x80 | u8::try_from(bytes).expect("a length under 126 is one byte"));
    } else if let Ok(short) = u16::try_from(bytes) {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&short.to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        let long = u64::try_from(bytes).expect("a length this case writes");
        frame.extend_from_slice(&long.to_be_bytes());
    }
    frame.extend_from_slice(&MASK);
    frame.extend(
        (0..bytes).map(|index| (b'a' + u8::try_from(index % 26).unwrap_or(0)) ^ MASK[index % 4]),
    );
    frame
}

/// Offer one denied handshake over TLS, looking again until the `$connect` function's own
/// refusal is what comes back — what is waited for is that function's first answer.
async fn refused_handshake(case: &str, authority: &str, marker: &str) -> (Answered, ClientStream) {
    let deadline = Instant::now() + WARM_UP_BUDGET;
    loop {
        let (answered, stream) = offered(case, authority, &denied(marker)).await;
        if answered.status == REFUSED_STATUS || Instant::now() >= deadline {
            return (answered, stream);
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Assert the answer the client read is the `$connect` integration's own refusal.
fn answered_the_integrations_refusal(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status, REFUSED_STATUS,
        "case {case:?}: expected the status the integration answered, got {} with head {:?}",
        answered.status, answered.head
    );
    assert_eq!(
        answered.body, REFUSED_BODY,
        "case {case:?}: expected the integration's own body, got {:?}",
        answered.body
    );
    assert!(
        !answered
            .head
            .to_ascii_lowercase()
            .contains("sec-websocket-accept"),
        "case {case:?}: a refused handshake carries no accept field, got {:?}",
        answered.head
    );
}

/// RULE: a refused connection goes on consuming whatever the client writes behind the answer it
/// has read, however much that is, and then ends — the answer is never reset away.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_connection_consumes_whatever_the_client_writes_behind_its_answer() {
    let setup = "a $connect integration that refuses the handshake";
    let (emulated, engine) = emulator();
    let connect = given_function(
        &emulated,
        &engine,
        setup,
        "refusal-drain-connect",
        DENIES_WHEN_ASKED,
    )
    .await;
    let default = given_function(
        &emulated,
        &engine,
        setup,
        "refusal-drain-default",
        PUSHES_BACK,
    )
    .await;
    let authority = given_api(&emulated, &connect, &default).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (answered, mut refused) =
            refused_handshake(case, &authority, &format!("written-{index}")).await;
        answered_the_integrations_refusal(case, &answered);

        // The bytes the client writes AFTER reading its answer: every write has to be taken,
        // because a socket this end stopped reading is one that resets the client instead.
        let written = client_frame_of(row.bytes);
        for (piece, bytes) in written.chunks(WRITE_CHUNK).enumerate() {
            refused.write_all(bytes).await.unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: a refused connection must go on being read while the client \
                     writes behind its answer — piece {piece} of {} bytes was not taken: {error}",
                    row.bytes
                )
            });
        }
        refused.flush().await.unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the client's {} bytes must flush, got {error}",
                row.bytes
            )
        });

        // And the connection ENDS: the close was stated behind the answer, so what is read now
        // is the end of stream and nothing else — never a transport failure.
        let rest = read_to_end(case, &mut refused).await;
        assert!(
            rest.is_empty(),
            "case {case:?}: expected nothing more on a refused connection, got {rest:?}"
        );
    }
}

/// RULE, on the other axis: the connection is still being read however LONG the client waits
/// before it writes, so a client that does other work and comes back to the socket is not reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_connection_is_still_read_when_the_client_comes_back_to_it() {
    let setup = "a $connect integration that refuses the handshake";
    let (emulated, engine) = emulator();
    let connect = given_function(
        &emulated,
        &engine,
        setup,
        "refusal-linger-connect",
        DENIES_WHEN_ASKED,
    )
    .await;
    let default = given_function(
        &emulated,
        &engine,
        setup,
        "refusal-linger-default",
        PUSHES_BACK,
    )
    .await;
    let authority = given_api(&emulated, &connect, &default).await;

    let case = "a client that keeps coming back to the connection it was refused on";
    let (answered, mut refused) = refused_handshake(case, &authority, "lingering").await;
    answered_the_integrations_refusal(case, &answered);

    // One frame per look, over a window far longer than any fixed interval this end could stop
    // reading at. What is asserted is that every write is taken; no case here asserts on
    // elapsed time.
    let until = Instant::now() + KEEPS_WRITING_FOR;
    let mut writes = 0usize;
    while Instant::now() < until {
        tokio::time::sleep(LOOK_AGAIN).await;
        refused
            .write_all(&client_text_frame(r#"{"action":"late"}"#))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: a refused connection must still be read when the client \
                     comes back to it — write {writes} was not taken: {error}"
                )
            });
        writes += 1;
    }
    assert!(
        writes > 0,
        "case {case:?}: the case must have written at least once, got {writes} writes"
    );
    let rest = read_to_end(case, &mut refused).await;
    assert!(
        rest.is_empty(),
        "case {case:?}: expected nothing more on a refused connection, got {rest:?}"
    );
}
