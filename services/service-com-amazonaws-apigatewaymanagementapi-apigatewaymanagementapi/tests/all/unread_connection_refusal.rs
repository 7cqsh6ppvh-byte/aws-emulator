// SPDX-License-Identifier: CC0-1.0

//! What the three `@connections` operations answer for a connection carried on a LIVE
//! socket, by the state of its client side: one that has STOPPED READING, and one that is
//! GONE. Driven over HTTP through the same `MultiServiceRouter` the production emulator
//! serves with.
//!
//! > **A delivery to a connection whose client side buffer is full is refused with the
//! > modelled `LimitExceededException` — `@httpError(429)` — carrying the sentence API Gateway
//! > words THAT condition in, and nothing is recorded as delivered; the connection stays
//! > open.** The modelled shape declares no members
//! > (`smithy_query(query="shape", shape="LimitExceededException")`), while the endpoint
//! > answers one of the two conditions the shape documents — "the client is sending more than
//! > the allowed number of requests per unit of time or the WebSocket client side buffer is
//! > full" — so the sentence says which, and a sender can tell a full buffer from a connection
//! > that ended (`GoneException`, which has it prune its own record).
//!
//! > **A connection whose SERVING TASK IS GONE no longer exists, so every operation that
//! > addresses it answers the modelled `GoneException` (`@httpError(410)`) — whichever of
//! > them is called, and in whatever order.** A connection is its socket: once nothing
//! > serves that socket the connection has ended, exactly as a `DeleteConnection` ends it,
//! > and `GoneException` is "The connection with the provided id no longer exists" for all
//! > three (the model binds it to each one as a service-common error,
//! > `smithy_query(query="digest")`). A client that is merely not reading has NOT ended its
//! > connection, which is the 429 above.
//!
//! > **`DeleteConnection` ends the channel the task serving the client's socket reads,
//! > whatever any caller has READ about the connection first.** What a read of the registry
//! > answers is a copy of what the record reports, never the record itself, so the registry
//! > keeps the one sender of the connection's push channel: the delete drops it, the serving
//! > task sees its channel end and writes the close frame, and a reader holding what it read
//! > cannot defer that. "Delete the connection with the provided id"
//! > (`smithy_query(query="operation", operation="DeleteConnection")`) is the whole of what
//! > the call does, and for a connection carried on a socket that includes closing it.
//!
//! The rows differ along what the rules generalise over: the size of the payload the refused
//! delivery carried (one byte, a kilobyte, and the modelled maximum); whether the client is
//! reading at all, which is what decides refusal rather than how many payloads were sent;
//! which operation addresses an ended connection FIRST, over every order of the three; how
//! the client side of a connection that is still open is present — reading its socket,
//! holding it without reading, or a connection carried on no socket at all; and how much of
//! the connection a caller has read and is still holding when the delete arrives (nothing,
//! one answer of the read seam, several, and a `GetConnection` served over HTTP first), over
//! an empty queue and a full one.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use engine::InMemoryEngine;

use service_com_amazonaws_apigatewaymanagementapi_apigatewaymanagementapi as mgmt;

use crate::support::{
    as_wire_timestamp, call_with_headers, error_code, error_message, minted, path, register,
    rendered, GONE_STATUS, GONE_TYPE, HOST, NO_MESSAGE,
};

/// The `Data` maximum the model declares, and the queue depth one connection holds, both read
/// from the crate's own constants rather than spelled out here.
const MAX_DATA_BYTES: usize = mgmt::ops::post_to_connection::MAX_DATA_BYTES;
const PUSH_DEPTH: usize = mgmt::state::CONNECTION_PUSH_DEPTH;

/// A registration instant in the past.
fn connected_at() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

/// The identity every connection here is registered with: `GetConnection` reads it back off
/// the record while the connection is still open, so an assertion names what was stored.
const SOURCE_IP: &str = "192.0.2.60";
const USER_AGENT: &str = "unread/1";

/// One connection carried on a LIVE channel, with the receiving end handed back: holding it
/// without reading is a client that has stopped draining its socket, and dropping it is a
/// client whose connection ended.
fn live_connection(
    engine: &Arc<InMemoryEngine>,
    case: &str,
) -> (String, ::tokio::sync::mpsc::Receiver<Vec<u8>>) {
    let registry = mgmt::state::registry(&**engine).expect("the engine carries the registry");
    let connection_id = minted(case);
    let (pushes, pushed) = ::tokio::sync::mpsc::channel(PUSH_DEPTH);
    assert!(
        mgmt::state::open_connection(
            &registry,
            connection_id.clone(),
            mgmt::state::Identity {
                source_ip: SOURCE_IP.to_string(),
                user_agent: Some(USER_AGENT.to_string()),
            },
            connected_at(),
            None,
            Some(mgmt::state::LiveSocket::serving(pushes)),
        ),
        "case {case:?}: the connection must be opened on a live channel"
    );
    (connection_id, pushed)
}

/// Address `connection_id` with one of the three modelled operations, answering the status,
/// the error SHAPE a restJson1 client resolves from `x-amzn-errortype` and the message of
/// what came back (the rendered body, for a success that carries one).
///
/// One request builder for every call in this suite, so no two of them can address the same
/// connection differently; the path is spelled by the shared harness, which percent-encodes
/// the id as a client sends it.
async fn addressed(
    engine: &Arc<InMemoryEngine>,
    method: &str,
    connection_id: &str,
    body: Vec<u8>,
) -> (u16, String, String) {
    let (status, headers, body) =
        call_with_headers(engine, HOST, method, &path(connection_id), body).await;
    let code = error_code(&headers);
    let message = if (200..300).contains(&status) {
        rendered(&body)
    } else {
        error_message(&body)
    };
    (status, code, message)
}

/// Deliver `payload` to `connection_id`, answering the status, the error code and the error
/// message of what came back.
async fn post(
    engine: &Arc<InMemoryEngine>,
    connection_id: &str,
    payload: Vec<u8>,
) -> (u16, String, String) {
    addressed(engine, "POST", connection_id, payload).await
}

/// The sizes a refused delivery's payload is driven at: the smallest, a middling one, and the
/// modelled maximum — the refusal is about the client's buffer, not about the payload.
const REFUSED_PAYLOAD_BYTES: [(&str, usize); 3] = [
    ("one byte", 1),
    ("a kilobyte", 1024),
    ("the modelled maximum", MAX_DATA_BYTES),
];

#[tokio::test]
async fn a_delivery_to_a_client_that_stopped_reading_is_refused_with_the_modelled_429() {
    for (size_case, payload_bytes) in REFUSED_PAYLOAD_BYTES {
        let case = format!("a refused delivery of {size_case}");
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let (connection_id, unread) = live_connection(&engine, &case);

        // Fill the connection's queue: the client is holding its end and reading nothing, so
        // every payload stays waiting.
        for index in 0..PUSH_DEPTH {
            let (status, code, message) = post(&engine, &connection_id, b"x".to_vec()).await;
            assert_eq!(
                status, 200,
                "case {case:?}: payload {index} must still be accepted, got {status} {code} \
                 {message}"
            );
        }

        let before = mgmt::state::connection(&*engine, &connection_id)
            .unwrap_or_else(|| panic!("case {case:?}: the filled connection must be open"));

        let (status, code, message) =
            post(&engine, &connection_id, vec![b'y'; payload_bytes]).await;
        assert_eq!(
            status, 429,
            "case {case:?}: expected the modelled 429, got {status} {code} {message}"
        );
        assert_eq!(
            code, "LimitExceededException",
            "case {case:?}: expected the modelled shape in x-amzn-errortype, got {code:?}"
        );
        assert_eq!(
            message, "Too Many Requests. WebSocket client buffer full",
            "case {case:?}: expected the sentence API Gateway words a full client buffer in, \
             got {message:?}"
        );

        // Nothing of the refused payload was recorded, and the connection is still open: a
        // full buffer is not a connection that ended.
        let stored = mgmt::state::connection(&*engine, &connection_id)
            .unwrap_or_else(|| panic!("case {case:?}: the connection must still be open"));
        assert_eq!(
            stored.delivered_count, PUSH_DEPTH as u64,
            "case {case:?}: expected {PUSH_DEPTH} recorded deliveries, got {}",
            stored.delivered_count
        );
        assert_eq!(
            stored.last_active_at, before.last_active_at,
            "case {case:?}: a refused delivery must not advance LastActiveAt"
        );

        // The client's end is released only here, so every call above was made against a
        // connection that was live and unread.
        drop(unread);
    }
}

/// The CONTROL: the same connection, with its client reading, takes more payloads than its
/// queue holds — so what refuses a delivery is the unread backlog and not the number of
/// deliveries made.
#[tokio::test]
async fn a_client_that_is_reading_is_served_past_the_queue_depth() {
    let case = "a draining client";
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let (connection_id, mut reading) = live_connection(&engine, case);

    let payloads = PUSH_DEPTH + 2;
    for index in 0..payloads {
        let payload = format!("frame-{index}").into_bytes();
        let (status, code, message) = post(&engine, &connection_id, payload.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: payload {index} must be delivered, got {status} {code} {message}"
        );
        let read = reading
            .recv()
            .await
            .unwrap_or_else(|| panic!("case {case:?}: payload {index} must reach the client"));
        assert_eq!(
            read, payload,
            "case {case:?}: the client must read payload {index} as it was sent"
        );
    }

    let stored = mgmt::state::connection(&*engine, &connection_id)
        .unwrap_or_else(|| panic!("case {case:?}: the connection must still be open"));
    assert_eq!(
        stored.delivered_count, payloads as u64,
        "case {case:?}: expected {payloads} recorded deliveries, got {}",
        stored.delivered_count
    );
}

/// Every order the three operations can address ONE connection in. Which of them asks first
/// is exactly what the answer may not depend on, so each order is a row.
const CALL_ORDERS: [[&str; 3]; 6] = [
    ["GET", "POST", "DELETE"],
    ["GET", "DELETE", "POST"],
    ["POST", "GET", "DELETE"],
    ["POST", "DELETE", "GET"],
    ["DELETE", "GET", "POST"],
    ["DELETE", "POST", "GET"],
];

/// What had flowed to the connection before its socket ended: nothing, one payload, and a
/// payload for every slot of its queue — the last leaving the client's buffer FULL as well as
/// its socket ended, which is the one state the two refusals could be confused in.
const DELIVERED_BEFORE: [(&str, usize); 3] = [
    ("no delivery", 0),
    ("one delivery", 1),
    ("a delivery per queue slot", PUSH_DEPTH),
];

/// The payload a call made after the socket ended carries.
const AFTER_THE_END: &[u8] = b"posted after the socket ended";

/// What a call of `method` sends: only `PostToConnection` carries a body.
fn body_for(method: &str) -> Vec<u8> {
    if method == "POST" {
        AFTER_THE_END.to_vec()
    } else {
        Vec::new()
    }
}

#[tokio::test]
async fn every_operation_answers_the_modelled_410_for_a_connection_whose_socket_has_ended() {
    for order in CALL_ORDERS {
        for (traffic, delivered_before) in DELIVERED_BEFORE {
            let first = order[0];
            let case = format!("{first} addressed first after {traffic}");
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let (connection_id, client) = live_connection(&engine, &case);

            for index in 0..delivered_before {
                let (status, code, message) = post(&engine, &connection_id, b"before".to_vec()).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: payload {index} must be delivered while the client is \
                     there, got {status} {code} {message}"
                );
            }

            // The task serving the socket is GONE from here: the connection has ended, and
            // nothing removed its registry record.
            drop(client);

            for method in order {
                let (status, code, message) =
                    addressed(&engine, method, &connection_id, body_for(method)).await;
                assert_eq!(
                    status, GONE_STATUS,
                    "case {case:?}: {method} must answer {GONE_STATUS} for a connection whose \
                     serving task is gone, got {status} {code} {message}"
                );
                assert_eq!(
                    code, GONE_TYPE,
                    "case {case:?}: {method} must name the modelled shape in \
                     x-amzn-errortype, got {code:?}"
                );
                assert_eq!(
                    message, NO_MESSAGE,
                    "case {case:?}: {method} answers the memberless shape, which carries no \
                     sentence, got {message:?}"
                );
            }

            // Once a call that takes the registry mutably has run, the record of the ended
            // connection is gone too: nothing is kept for a connection nothing can reach.
            assert!(
                mgmt::state::connection(&*engine, &connection_id).is_none(),
                "case {case:?}: the record of a connection that ended must not be held once \
                 an operation that writes the registry has addressed it"
            );
        }
    }
}

/// How the CLIENT side of a connection that has NOT ended is present while it is addressed.
#[derive(Debug, Clone, Copy)]
enum ClientSide {
    /// Reading its socket.
    Reading,
    /// Holding its socket without reading it.
    Holding,
    /// No socket at all: the emulator-internal registration seam registers a connection
    /// carried on none, which nothing serves and which nothing can therefore have stopped
    /// serving.
    NoSocket,
}

/// The CONTROL for the rule above: a client that has not gone leaves the connection OPEN, so
/// the three operations answer for it as they always do. Only the end of the socket — or the
/// delete — ends it.
#[tokio::test]
async fn a_connection_whose_client_has_not_gone_is_open_to_every_operation() {
    for client_side in [ClientSide::Reading, ClientSide::Holding, ClientSide::NoSocket] {
        let case = format!("a connection whose client is {client_side:?}");
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let (connection_id, mut client) = match client_side {
            ClientSide::NoSocket => {
                let connection_id = minted(&case);
                register(
                    &engine,
                    &connection_id,
                    SOURCE_IP,
                    USER_AGENT,
                    connected_at(),
                );
                (connection_id, None)
            }
            ClientSide::Reading | ClientSide::Holding => {
                let (connection_id, pushed) = live_connection(&engine, &case);
                (connection_id, Some(pushed))
            }
        };

        let (status, code, body) = addressed(&engine, "GET", &connection_id, Vec::new()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetConnection must report an open connection, got {status} {code} \
             {body}"
        );
        let reported: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        assert_eq!(
            reported
                .get("connectedAt")
                .and_then(serde_json::Value::as_str),
            Some(as_wire_timestamp(connected_at()).as_str()),
            "case {case:?}: connectedAt must render the stored instant, got {reported}"
        );
        assert_eq!(
            reported
                .pointer("/identity/sourceIp")
                .and_then(serde_json::Value::as_str),
            Some(SOURCE_IP),
            "case {case:?}: identity.sourceIp must be the stored one, got {reported}"
        );

        let payload = AFTER_THE_END.to_vec();
        let (status, code, message) = post(&engine, &connection_id, payload.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: PostToConnection must be served, got {status} {code} {message}"
        );
        if let (ClientSide::Reading, Some(reading)) = (client_side, client.as_mut()) {
            let read = reading
                .recv()
                .await
                .unwrap_or_else(|| panic!("case {case:?}: the payload must reach the client"));
            assert_eq!(
                read, payload,
                "case {case:?}: the client must read the payload as it was sent"
            );
        }

        let (status, code, message) = addressed(&engine, "DELETE", &connection_id, Vec::new()).await;
        assert_eq!(
            status, 204,
            "case {case:?}: DeleteConnection must answer its modelled 204, got {status} {code} \
             {message}"
        );

        // And only now is it gone: the delete ended it, and every later call agrees.
        for method in ["GET", "POST", "DELETE"] {
            let (status, code, message) =
                addressed(&engine, method, &connection_id, body_for(method)).await;
            assert_eq!(
                status, GONE_STATUS,
                "case {case:?}: {method} after the delete must answer {GONE_STATUS}, got \
                 {status} {code} {message}"
            );
        }

        // The client's end is released only here, so every call above was made against a
        // client that had not gone.
        drop(client);
    }
}

/// `GetConnection` REPORTS: it answers that a connection whose socket ended no longer exists
/// without changing what a later caller sees, and the record it reported on is dropped by the
/// operations that write the registry — never by the report.
#[tokio::test]
async fn reporting_a_connection_that_ended_changes_nothing_a_later_caller_sees() {
    let case = "a connection whose socket ended, reported twice";
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let (connection_id, client) = live_connection(&engine, case);
    let (status, code, message) = post(&engine, &connection_id, b"while the client was there".to_vec()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the payload sent while the client was there must be delivered, got \
         {status} {code} {message}"
    );
    drop(client);

    let before = mgmt::state::connection(&*engine, &connection_id)
        .unwrap_or_else(|| panic!("case {case:?}: the record of the ended connection is held"));
    for round in 0..2 {
        let (status, code, message) = addressed(&engine, "GET", &connection_id, Vec::new()).await;
        assert_eq!(
            status, GONE_STATUS,
            "case {case:?}: report {round} must answer {GONE_STATUS}, got {status} {code} \
             {message}"
        );
    }
    let after = mgmt::state::connection(&*engine, &connection_id).unwrap_or_else(|| {
        panic!(
            "case {case:?}: a report must not change what a later caller sees, so the record \
             it answered 410 for must still be the registry's own to drop"
        )
    });
    assert_eq!(
        after.delivered_count, before.delivered_count,
        "case {case:?}: expected {} recorded deliveries after the reports, got {}",
        before.delivered_count, after.delivered_count
    );
    assert_eq!(
        after.last_active_at, before.last_active_at,
        "case {case:?}: a report must not advance LastActiveAt"
    );

    // The operation that WRITES the registry is what drops it, and it answers the same 410.
    let (status, code, message) = addressed(&engine, "DELETE", &connection_id, Vec::new()).await;
    assert_eq!(
        status, GONE_STATUS,
        "case {case:?}: DeleteConnection must answer {GONE_STATUS} for a connection that \
         already ended, got {status} {code} {message}"
    );
    assert!(
        mgmt::state::connection(&*engine, &connection_id).is_none(),
        "case {case:?}: the record of the ended connection must be gone once an operation \
         that writes the registry has addressed it"
    );
}

/// How long a row below waits for the serving task's end of a deleted connection's channel to
/// report that channel ENDED.
///
/// A generous ceiling that only an answer which never comes can reach: the channel ends as
/// soon as the delete drops the record, so this bounds nothing a passing run has to wait for
/// — it is what makes a row that would otherwise wait forever fail with its own message.
const CHANNEL_END_DEADLINE: Duration = Duration::from_secs(30);

/// What a caller has READ about a connection, and is still holding, when the delete arrives.
#[derive(Debug, Clone, Copy)]
struct ObservedDelete {
    case: &'static str,
    /// How many answers of the crate's read seam (`mgmt::state::connection`) are held across
    /// the delete.
    observations: usize,
    /// How many payloads were delivered to the connection and left unread in its queue.
    queued: usize,
    /// Whether `GetConnection` reported the connection over HTTP before the delete.
    reported_first: bool,
}

/// The rows: nothing read at all, one answer of the read seam held, several held, a held
/// answer over a queue holding one payload and over one holding a payload per slot, and a
/// `GetConnection` served over HTTP before the read.
///
/// What each varies is how much of the connection a caller is holding when the delete lands —
/// which is exactly what the close of the client's socket may not depend on.
const OBSERVED_DELETES: [ObservedDelete; 6] = [
    ObservedDelete {
        case: "nothing read before the delete",
        observations: 0,
        queued: 0,
        reported_first: false,
    },
    ObservedDelete {
        case: "one answer of the read seam held across the delete",
        observations: 1,
        queued: 0,
        reported_first: false,
    },
    ObservedDelete {
        case: "three answers of the read seam held across the delete",
        observations: 3,
        queued: 0,
        reported_first: false,
    },
    ObservedDelete {
        case: "an answer held over one queued payload",
        observations: 1,
        queued: 1,
        reported_first: false,
    },
    ObservedDelete {
        case: "an answer held over a queued payload per queue slot",
        observations: 1,
        queued: PUSH_DEPTH,
        reported_first: false,
    },
    ObservedDelete {
        case: "reported over HTTP, then read and held",
        observations: 2,
        queued: 2,
        reported_first: true,
    },
];

/// The payload queued at `index` of a row's backlog, so a drained frame names which send it
/// came from.
fn queued_payload(index: usize) -> Vec<u8> {
    format!("queued-{index}").into_bytes()
}

#[tokio::test]
async fn the_delete_ends_the_serving_task_s_channel_whatever_a_caller_has_read() {
    for row in OBSERVED_DELETES {
        let case = row.case;
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        // `serving_end` is the task serving the client's socket: it writes what it reads here
        // and closes that socket when this channel ends.
        let (connection_id, mut serving_end) = live_connection(&engine, case);

        for index in 0..row.queued {
            let (status, code, message) =
                post(&engine, &connection_id, queued_payload(index)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: queued payload {index} must be delivered, got {status} {code} \
                 {message}"
            );
        }

        if row.reported_first {
            let (status, code, body) = addressed(&engine, "GET", &connection_id, Vec::new()).await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetConnection must report the open connection, got {status} \
                 {code} {body}"
            );
        }

        // What a caller READS, kept for the whole of the delete below.
        let mut held = Vec::with_capacity(row.observations);
        for index in 0..row.observations {
            let observed = mgmt::state::connection(&*engine, &connection_id).unwrap_or_else(|| {
                panic!("case {case:?}: read {index} must observe the open connection")
            });
            assert_eq!(
                observed.delivered_count, row.queued as u64,
                "case {case:?}: read {index} must report the {} deliveries made, got {}",
                row.queued, observed.delivered_count
            );
            assert!(
                !observed.ended,
                "case {case:?}: read {index} must observe a connection that has not ended, got \
                 {observed:?}"
            );
            held.push(observed);
        }

        let (status, code, message) = addressed(&engine, "DELETE", &connection_id, Vec::new()).await;
        assert_eq!(
            status, 204,
            "case {case:?}: DeleteConnection must answer its modelled 204, got {status} {code} \
             {message}"
        );

        // The serving task's own end: every payload still queued is there to be written, and
        // then the channel ENDS — which is what has it write the close frame to the client.
        let mut drained: Vec<Vec<u8>> = Vec::new();
        loop {
            let drained_so_far = drained.len();
            let next = ::tokio::time::timeout(CHANNEL_END_DEADLINE, serving_end.recv())
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "case {case:?}: the delete must end the channel the task serving the \
                         socket reads, so that task closes the client's socket; after \
                         {drained_so_far} payload(s) it is still open with {} read answer(s) \
                         held",
                        row.observations
                    )
                });
            match next {
                Some(payload) => drained.push(payload),
                None => break,
            }
        }
        assert_eq!(
            drained.len(),
            row.queued,
            "case {case:?}: the serving task must still read the {} queued payload(s) before \
             the channel ends, got {}",
            row.queued,
            drained.len()
        );
        for (index, payload) in drained.iter().enumerate() {
            assert_eq!(
                payload,
                &queued_payload(index),
                "case {case:?}: queued payload {index} must reach the serving task as it was \
                 sent, got {:?}",
                String::from_utf8_lossy(payload)
            );
        }

        // What was read is still readable and still reports what it read: an observation is a
        // value of the caller's, which is why holding it can hold nothing of the connection
        // open.
        for (index, observed) in held.iter().enumerate() {
            assert_eq!(
                observed.connection_id, connection_id,
                "case {case:?}: read {index} must still name the connection it observed, got \
                 {observed:?}"
            );
            assert_eq!(
                observed.delivered_count, row.queued as u64,
                "case {case:?}: read {index} must still report the {} deliveries it observed, \
                 got {}",
                row.queued, observed.delivered_count
            );
        }

        // And the connection is gone: the registry holds nothing for it, and every operation
        // addressing it answers the modelled 410.
        assert!(
            mgmt::state::connection(&*engine, &connection_id).is_none(),
            "case {case:?}: the deleted connection's record must be gone from the registry"
        );
        for method in ["GET", "POST", "DELETE"] {
            let (status, code, message) =
                addressed(&engine, method, &connection_id, body_for(method)).await;
            assert_eq!(
                status, GONE_STATUS,
                "case {case:?}: {method} after the delete must answer {GONE_STATUS}, got \
                 {status} {code} {message}"
            );
        }

        drop(held);
    }
}
