// SPDX-License-Identifier: CC0-1.0

//! A handler that MULTIPLEXES its connections, which is how every maintained client library
//! drives a socket: it registers the socket with the waiting interface, waits for the socket to
//! have something, and reads it without blocking.
//!
//! RULE: a socket this runtime hands a handler is watched by a DESCRIPTOR of this runtime's own
//! table, so `select`, `poll`, `epoll` and the selector the standard library builds out of them
//! take it and report its readiness from the connection behind it; a wait on such a socket ends
//! when the plane at the other end writes, because that plane is served beside the invocation;
//! and a call on a socket a program put in non-blocking mode answers at once with what has
//! arrived, or raises `BlockingIOError`, instead of waiting.
//!
//! That is the whole of what a client library needs of a socket, and what it cannot do without:
//! a library that registers its connections with a selector cannot use a socket the selector
//! refuses, and one that reads non-blockingly until the read says "nothing more" cannot use a
//! socket whose read waits instead.
//!
//! The rows differ along what the rule generalises over: WHICH multiplexer the program uses
//! (`select`, a `poll` object, an `epoll` object, and the selector the standard library picks
//! for this platform), whether the socket is in blocking or non-blocking mode, what the plane
//! answers, a socket connected to nothing, a plane that never writes, and the end of file a
//! plane closing its end leaves.
//!
//! Everything here goes through the real seam: the plane is a protocol handler of this emulator,
//! recorded in the register a service publishes an address in
//! (`service_common::dialable_data_planes`), and nothing of the protocol is short-circuited.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::synchronous_invoke_run::package;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The module and attribute the package below carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The function the rows are invoked on.
const FUNCTION: &str = "multiplexing-plane-client";

/// The service the planes below are recorded as served by, which is what a diagnosis of a
/// connection names.
const SERVED_BY: &str = "rds";

/// The address the answering plane is published at, and the one the silent plane is.
const ANSWERING_ADDRESS: &str = "127.0.0.1:57101";
/// See [`ANSWERING_ADDRESS`].
const SILENT_ADDRESS: &str = "127.0.0.1:57102";

/// An address of this machine no plane of this emulator answers at, which the row for a socket
/// connected to nothing never connects to — it is only ever watched.
const UNSERVED_ADDRESS: &str = "127.0.0.1:57103";

/// How long past a due instant this suite waits before calling.
const SLACK: Duration = Duration::from_millis(150);

/// The function's own `Timeout`, which bounds every wait one of its invocations makes.
///
/// Generous: what is under test is WHETHER a wait ends when the plane writes, never how fast a
/// host gets there, so no row may be decided by this limit.
const FUNCTION_TIMEOUT: u32 = 120;

/// How long a row's wait for the plane's answer is given, in seconds.
///
/// Generous for a plane served in this process — the answer is written as soon as the request
/// line is read — so a row that reports nothing became ready reports a wait that never ends
/// rather than a host that was slow.
const WAIT_SECONDS: f64 = 10.0;

/// How long the row whose plane NEVER writes waits before reporting that nothing became ready.
/// It is the one wait here that has to be spent in full, so it is short — but never sub-second.
const IDLE_WAIT_SECONDS: f64 = 1.0;

/// A PLANE of this emulator: a line protocol that answers what it was sent, and closes its end
/// when the line asks it to.
///
/// It answers only what it was really sent, and only once it has been sent a whole line — so a
/// client that waits before it asks waits for something that has not been written yet, and the
/// wait it makes after asking is ended by this plane's own write.
struct LineProtocol;

/// The line that asks the plane to answer and then CLOSE its end, which is the end of file a
/// client reads afterwards.
const CLOSING_LINE: &str = "bye";

impl emulator_server::NativeHandler for LineProtocol {
    fn serve(
        &self,
        conn: emulator_server::ListenerConn,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let mut conn = conn;
            loop {
                let mut asked = Vec::new();
                let mut byte = [0_u8; 1];
                loop {
                    match conn.read(&mut byte).await {
                        Ok(1) if byte[0] == b'\n' => break,
                        Ok(1) if asked.len() < 256 => asked.push(byte[0]),
                        // A line past what this plane reads, and the client's own end of file.
                        _ => return,
                    }
                }
                let line = String::from_utf8_lossy(&asked).to_string();
                let answer = format!("answered {line}\n");
                if conn.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
                if conn.flush().await.is_err() || line == CLOSING_LINE {
                    return;
                }
            }
        })
    }
}

/// A plane that TAKES the bytes and answers nothing: what a client waiting on a connection
/// nothing has been written to is waiting for.
struct SilentProtocol;

impl emulator_server::NativeHandler for SilentProtocol {
    fn serve(
        &self,
        mut conn: emulator_server::ListenerConn,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let mut taken = [0_u8; 1024];
            while conn.read(&mut taken).await.unwrap_or_default() > 0 {}
        })
    }
}

/// Lambda on an engine whose register holds both planes, and the records that keep them open for
/// as long as the test runs.
fn router_with_planes() -> (
    MultiServiceRouter,
    Vec<service_common::dialable_data_planes::OpenedPlanes>,
) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let planes = service_common::dialable_data_planes::DialablePlanes::of(&*engine)
        .expect("the engine vends the register");
    let answering =
        service_common::dialable_data_planes::served_in_process(Arc::new(LineProtocol), None);
    let silent =
        service_common::dialable_data_planes::served_in_process(Arc::new(SilentProtocol), None);
    let opened = vec![
        planes.opening([ANSWERING_ADDRESS.to_string()], SERVED_BY, &answering),
        planes.opening([SILENT_ADDRESS.to_string()], SERVED_BY, &silent),
    ];
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, opened)
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Lambda `restJson1` call, as its status, headers and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &[u8],
) -> (u16, http::HeaderMap, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("authorization", authorization("lambda"))
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).to_string()))
    };
    (parts.status.as_u16(), parts.headers, parsed)
}

/// The handler every row runs: it drives a socket the way a client library does — a descriptor
/// registered with a multiplexer, a wait for the socket to have something, and reads that do not
/// block — and reports what it observed.
const HANDLER_SOURCE: &str = r#"
import select
import selectors
import socket


def _connect(event):
    """A socket connected to the address the event names, in the mode the event asks for."""
    sock = socket.socket()
    sock.settimeout(event["wait"])
    sock.connect((event["host"], event["port"]))
    if not event.get("blocking", True):
        sock.setblocking(False)
    return sock


def _refused(call):
    """The NAME of the error `call` raised, or an empty string when it raised none."""
    try:
        call()
    except BaseException as failed:
        return type(failed).__name__
    return ""


def _read(sock):
    """Everything standing on the socket, read the way the program's own mode allows."""
    if sock.getblocking():
        return sock.recv(256)
    taken = b""
    while True:
        try:
            piece = sock.recv(256)
        except BlockingIOError:
            break
        if not piece:
            break
        taken += piece
    return taken


def _awaited(sock, which, seconds):
    """The descriptors the multiplexer `which` reports ready for a read, waiting `seconds`."""
    if which == "select":
        readable, _writable, _exceptional = select.select([sock], [], [], seconds)
        return [entry.fileno() for entry in readable]
    if which == "poll":
        poller = select.poll()
        poller.register(sock, select.POLLIN)
        return [number for number, _events in poller.poll(int(seconds * 1000))]
    if which == "epoll":
        poller = select.epoll()
        poller.register(sock, select.EPOLLIN)
        try:
            return [number for number, _events in poller.poll(seconds)]
        finally:
            poller.close()
    selector = selectors.DefaultSelector()
    selector.register(sock, selectors.EVENT_READ)
    try:
        return [key.fd for key, _events in selector.select(seconds)]
    finally:
        selector.close()


def _descriptors(event):
    """What descriptors this runtime's sockets hold, and whether a selector takes one."""
    fresh = socket.socket()
    connected = _connect(event)
    selector = selectors.DefaultSelector()
    registered = _refused(lambda: selector.register(connected, selectors.EVENT_READ))
    watched = sorted(key.fd for key in selector.get_map().values())
    selector.close()
    answered = {
        "fresh": fresh.fileno(),
        "connected": connected.fileno(),
        "distinct": fresh.fileno() != connected.fileno(),
        "registered": registered,
        "watched": watched,
        "watched_is_connected": watched == [connected.fileno()],
    }
    connected.close()
    fresh.close()
    answered["after_close"] = connected.fileno()
    return answered


def _multiplex(event):
    """Ask the plane, wait for it the way a client library waits, and read its answer."""
    sock = _connect(event)
    try:
        answered = {"watched": sock.fileno()}
        if not sock.getblocking():
            answered["before_the_answer"] = _refused(lambda: sock.recv(256))
        sock.sendall(event["send"].encode("utf-8") + b"\n")
        answered["ready"] = _awaited(sock, event["multiplexer"], event["wait"])
        answered["answer"] = _read(sock).decode("utf-8").strip()
        return answered
    finally:
        sock.close()


def _idle(event):
    """A connection nothing has been written to: the wait is spent and nothing is ready."""
    sock = _connect(event)
    try:
        return {
            "watched": sock.fileno(),
            "ready": _awaited(sock, event["multiplexer"], event["wait"]),
            "read": _refused(lambda: sock.recv(256)),
        }
    finally:
        sock.close()


def _unconnected(event):
    """A socket connected to nothing is watchable, and never ready."""
    sock = socket.socket()
    sock.setblocking(False)
    try:
        return {
            "watched": sock.fileno(),
            "ready": _awaited(sock, event["multiplexer"], event["wait"]),
            "read": _refused(lambda: sock.recv(256)),
        }
    finally:
        sock.close()


def _end_of_file(event):
    """The end of file the plane closing its end leaves, as the multiplexer reports it."""
    sock = _connect(event)
    try:
        sock.sendall(event["send"].encode("utf-8") + b"\n")
        first = _awaited(sock, event["multiplexer"], event["wait"])
        answer = _read(sock).decode("utf-8").strip()
        second = _awaited(sock, event["multiplexer"], event["wait"])
        return {
            "watched": sock.fileno(),
            "ready": first,
            "answer": answer,
            "ready_at_the_end": second,
            "end_of_file": sock.recv(256) == b"",
        }
    finally:
        sock.close()


_CASES = {
    "descriptors": _descriptors,
    "multiplex": _multiplex,
    "idle": _idle,
    "unconnected": _unconnected,
    "end_of_file": _end_of_file,
}


def lambda_handler(event, context):
    return _CASES[event["case"]](event)
"#;

/// Create the function and wait out its provisioning window.
async fn create_function(router: &MultiServiceRouter) {
    let (status, _headers, created) = lambda(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: expected HTTP 201 from CreateFunction, got {status} ({created})"
    );
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
}

/// Invoke the function and answer with the payload it produced.
async fn invoke(router: &MultiServiceRouter, case: &str, event: &Value) -> Value {
    let (status, headers, payload) = lambda(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Invoke, got {status} ({payload})"
    );
    assert_eq!(
        headers.get("x-amz-function-error"),
        None,
        "case {case:?}: the handler must run to completion, got {payload}"
    );
    payload
}

/// The event one row drives, over the address and in the mode it names.
fn event(case: &str, multiplexer: &str, address: &str, blocking: bool, wait: f64) -> Value {
    let (host, port) = address
        .rsplit_once(':')
        .expect("the published address carries a port");
    json!({
        "case": case,
        "multiplexer": multiplexer,
        "host": host,
        "port": port.parse::<u32>().expect("the port is a number"),
        "blocking": blocking,
        "wait": wait,
        "send": "ping",
    })
}

/// Every multiplexer a program on this platform can reach: the three of the waiting interface,
/// and the selector the standard library picks out of them.
const MULTIPLEXERS: [&str; 4] = ["select", "poll", "epoll", "selectors"];

/// RULE: a socket of this runtime is watched by a descriptor of this runtime's own table, which
/// is what a selector registers — and the descriptor is this socket's own, distinct from every
/// other, and given up when the socket is closed.
#[tokio::test]
async fn a_socket_of_this_runtime_is_watched_by_a_descriptor_a_selector_takes() {
    let case = "the descriptor a socket is watched by";
    let (router, _opened) = router_with_planes();
    create_function(&router).await;
    let answered = invoke(
        &router,
        case,
        &event(
            "descriptors",
            "selectors",
            ANSWERING_ADDRESS,
            true,
            WAIT_SECONDS,
        ),
    )
    .await;
    for named in ["fresh", "connected"] {
        let held = answered[named].as_i64().unwrap_or(-1);
        assert!(
            held > 2,
            "case {case:?} {named}: expected a descriptor past the three standard streams, got \
             {held} ({answered})"
        );
    }
    assert_eq!(
        answered["distinct"],
        json!(true),
        "case {case:?}: two sockets must not be watched by one descriptor, got {answered}"
    );
    assert_eq!(
        answered["registered"],
        json!(""),
        "case {case:?}: the platform's own selector must take this runtime's socket, got \
         {answered}"
    );
    assert_eq!(
        answered["watched_is_connected"],
        json!(true),
        "case {case:?}: the selector must watch the socket's own descriptor, got {answered}"
    );
    assert_eq!(
        answered["after_close"],
        json!(-1),
        "case {case:?}: a closed socket must report no descriptor, got {answered}"
    );
}

/// RULE: a wait on a socket of this runtime ends when the plane at the other end writes, and the
/// socket the wait reported ready is the one the answer is then read off — whichever multiplexer
/// the program waits with, and in either blocking mode.
#[tokio::test]
async fn a_wait_on_a_socket_ends_when_its_plane_writes() {
    let (router, _opened) = router_with_planes();
    create_function(&router).await;
    for multiplexer in MULTIPLEXERS {
        for blocking in [true, false] {
            let case = format!("{multiplexer} on a {} socket", mode(blocking));
            let answered = invoke(
                &router,
                &case,
                &event(
                    "multiplex",
                    multiplexer,
                    ANSWERING_ADDRESS,
                    blocking,
                    WAIT_SECONDS,
                ),
            )
            .await;
            let watched = answered["watched"].clone();
            assert_eq!(
                answered["ready"],
                json!([watched]),
                "case {case:?}: expected the wait to report the socket ready, got {answered}"
            );
            assert_eq!(
                answered["answer"],
                json!("answered ping"),
                "case {case:?}: expected the plane's own answer, got {answered}"
            );
            if !blocking {
                assert_eq!(
                    answered["before_the_answer"],
                    json!("BlockingIOError"),
                    "case {case:?}: a non-blocking read with nothing arrived must not wait, got \
                     {answered}"
                );
            }
        }
    }
}

/// RULE: nothing is reported ready that is not — a connection nothing has been written to, and a
/// socket connected to nothing at all, are both watchable and neither becomes ready.
#[tokio::test]
async fn a_socket_nothing_has_arrived_on_is_never_reported_ready() {
    let (router, _opened) = router_with_planes();
    create_function(&router).await;
    let rows: [(&str, &str, &str); 2] = [
        ("a plane that never writes", "idle", SILENT_ADDRESS),
        (
            "a socket connected to nothing",
            "unconnected",
            UNSERVED_ADDRESS,
        ),
    ];
    for (case, asked, address) in rows {
        for multiplexer in MULTIPLEXERS {
            let case = format!("{case} watched with {multiplexer}");
            let answered = invoke(
                &router,
                &case,
                &event(asked, multiplexer, address, false, IDLE_WAIT_SECONDS),
            )
            .await;
            assert_eq!(
                answered["ready"],
                json!([]),
                "case {case:?}: expected nothing to be reported ready, got {answered}"
            );
            let read = answered["read"].as_str().unwrap_or_default();
            assert!(
                read == "BlockingIOError" || read == "OSError",
                "case {case:?}: expected the read to answer at once rather than wait, got \
                 {answered}"
            );
        }
    }
}

/// RULE: the end of file a plane closing its end leaves IS something for a read, so a wait
/// reports the socket ready and the read that follows answers empty.
#[tokio::test]
async fn the_end_of_file_a_plane_leaves_is_reported_ready() {
    let (router, _opened) = router_with_planes();
    create_function(&router).await;
    for multiplexer in MULTIPLEXERS {
        let case = format!("the end of file watched with {multiplexer}");
        let mut asked = event(
            "end_of_file",
            multiplexer,
            ANSWERING_ADDRESS,
            false,
            WAIT_SECONDS,
        );
        asked["send"] = json!(CLOSING_LINE);
        let answered = invoke(&router, &case, &asked).await;
        let watched = answered["watched"].clone();
        assert_eq!(
            answered["ready"],
            json!([watched]),
            "case {case:?}: expected the answer to make the socket ready, got {answered}"
        );
        assert_eq!(
            answered["answer"],
            json!(format!("answered {CLOSING_LINE}")),
            "case {case:?}: expected the plane's own answer, got {answered}"
        );
        assert_eq!(
            answered["ready_at_the_end"],
            json!([watched]),
            "case {case:?}: expected the closed end to be reported ready, got {answered}"
        );
        assert_eq!(
            answered["end_of_file"],
            json!(true),
            "case {case:?}: expected the read after it to answer empty, got {answered}"
        );
    }
}

/// How a row's socket mode reads in a case name.
fn mode(blocking: bool) -> &'static str {
    match blocking {
        true => "blocking",
        false => "non-blocking",
    }
}
