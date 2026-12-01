// SPDX-License-Identifier: CC0-1.0

//! The address an HTTP api PUBLISHES, dialled the way an ordinary HTTP/1.1 client dials one:
//! several requests over ONE connection, each framed so the client knows where the answer ends.
//!
//! RULE: **the value `Api$ApiEndpoint` carries is an address a client DIALS with whatever HTTP
//! library it has — "the URI of the API … the stage name is typically appended to this URI to
//! form a complete path to a deployed API stage" — so every request made there is answered on
//! the connection it arrived on, over the PERSISTENT connection HTTP/1.1 defaults to (RFC 9112
//! §9.3: a connection is reused unless `Connection: close` says otherwise), and every answer
//! states where it ends, whether the route's integration produced it or the gateway refused the
//! request itself.**
//!
//! Why this suite exists beside `published_invoke_socket_front_door`, which drives the same
//! address: that suite sends `Connection: close` and reads each answer to end-of-file, one
//! request per connection, so it cannot see either half of what a stock client needs — that a
//! second request on the same connection is answered at all, and that each answer's own framing
//! (`Content-Length`, or the chunked encoding) ends where the body does. A client holding a
//! connection pool — which is what every HTTP library hands a caller who read `ApiEndpoint` and
//! polls it — stops at the first answer that does not say where it ends.
//!
//! The rows span what the rule generalises over: the request's method, whether it carries a body,
//! the form the invoke URL is built in (the published endpoint on its own and with the stage name
//! appended), whether the answer is the integration's or the gateway's own refusal, and the
//! position of the request in the sequence the one connection carries. The same table is driven
//! over both halves of the one published address — a client that sent its requests in the clear
//! and one that negotiated the `https` the value publishes first — because the encryption is
//! negotiated in band.

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::custom_domain_mapping_invoke::ANSWER_DEADLINE;
use crate::http_api_backend_dispatch::{control, given_api, given_function, lambda_integration};
use crate::published_invoke_socket_front_door::{dialable_port, served_emulator};
use crate::websocket_tls_transport::upgrade_to_tls;

/// The handler every route below fronts, and the body it answers: a 200 carrying the marker is
/// the function's own answer rather than anything the gateway decided.
const ANSWERS_THE_MARKER: &str = "def lambda_handler(event, context):\n\
     \x20   return {'statusCode': 200, 'body': 'served-by-the-function'}\n";
const SERVED: u16 = 200;
const MARKER: &str = "served-by-the-function";

/// The status and sentence the gateway answers a request its api serves no route for.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The reserved stage that serves the api's root, reached with no stage segment at all as well
/// as with its name spelled out.
const DEFAULT_STAGE: &str = "$default";

/// One request of the sequence one connection carries, and what the api owes it.
struct Row {
    case: &'static str,
    method: &'static str,
    /// The path, relative to the published endpoint's own base path.
    path: String,
    /// What the client sends after the fields, or the empty string for a request with no body.
    body: &'static str,
    expected: u16,
    /// The body the answer carries: the function's marker, or the gateway's own sentence.
    expected_body: Expected,
}

/// What an answer's body is asserted to be.
#[derive(Debug, PartialEq, Eq)]
enum Expected {
    /// Exactly what the route's function returned.
    TheFunctions,
    /// The gateway's own `{"message": …}` envelope, wording this sentence.
    Refusal(&'static str),
}

/// The sequence one connection carries: it mixes the forms a client builds the invoke URL in, a
/// request with a body, and the gateway's own refusal — with a served request after the refusal,
/// so an answer that ended the connection early is caught.
fn rows(base: &str) -> Vec<Row> {
    vec![
        Row {
            case: "the published endpoint on its own, first on the connection",
            method: "GET",
            path: format!("{base}/hit"),
            body: "",
            expected: SERVED,
            expected_body: Expected::TheFunctions,
        },
        Row {
            case: "the published endpoint with the stage name appended, on the same connection",
            method: "GET",
            path: format!("{base}/{DEFAULT_STAGE}/hit"),
            body: "",
            expected: SERVED,
            expected_body: Expected::TheFunctions,
        },
        Row {
            case: "a request carrying a body, on the same connection",
            method: "POST",
            path: format!("{base}/hit"),
            body: "{\"sent\":\"by the client\"}",
            expected: SERVED,
            expected_body: Expected::TheFunctions,
        },
        Row {
            case: "a path the api serves no route for, on the same connection",
            method: "GET",
            path: format!("{base}/served-by-no-route"),
            body: "",
            expected: NOT_FOUND,
            expected_body: Expected::Refusal(NOT_FOUND_MESSAGE),
        },
        Row {
            case: "a served route again, after the refusal, on the same connection",
            method: "GET",
            path: format!("{base}/hit"),
            body: "",
            expected: SERVED,
            expected_body: Expected::TheFunctions,
        },
    ]
}

/// What one answer read off a persistent connection carries.
#[derive(Debug)]
struct Answered {
    status: u16,
    body: String,
}

/// An api whose two routes front one `AWS_PROXY` integration, with the `$default` stage
/// auto-deploying: the address it published, split into the authority a client dials and the base
/// path the api is named under.
///
/// The emulator and its engine are answered with it, because the published port's life is the
/// store's: a caller holds them for as long as it dials the address.
async fn published(
    case: &str,
) -> (
    smithy_server_runtime::MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    String,
    String,
) {
    let (emulator, engine) = served_emulator();
    let function = given_function(
        &emulator,
        &engine,
        case,
        "persistent-connection-backend",
        ANSWERS_THE_MARKER,
    )
    .await;
    let (api_id, announced) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "2.0"),
        "GET /hit",
        json!({ "stageName": DEFAULT_STAGE, "autoDeploy": true }),
    )
    .await;
    // A second route over the same integration, so the row that sends a body is served by the
    // function rather than refused for the method.
    let (status, integrations) = control(
        &emulator,
        "GET",
        &format!("/v2/apis/{api_id}/integrations"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetIntegrations answered {status} {integrations}"
    );
    let integration_id = integrations
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("integrationId"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the api must hold its integration"))
        .to_string();
    let (status, route) = control(
        &emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": "POST /hit",
            "target": format!("integrations/{integration_id}")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute answered {status} {route}"
    );
    // `given_api` answers the published value with its scheme removed, which is the authority
    // and the base path the api is named under.
    let (authority, base) = announced.split_once('/').unwrap_or_else(|| {
        panic!("case {case:?}: the published endpoint must name the api in its path, got {announced:?}")
    });
    let (authority, base) = (authority.to_string(), format!("/{base}"));
    (emulator, engine, authority, base)
}

/// Drive the whole sequence over one connection the caller opened, and assert each answer.
async fn served_over_one_connection<Conn>(transport: &str, mut conn: Conn, authority: &str, base: &str)
where
    Conn: AsyncRead + AsyncWrite + Unpin,
{
    for row in rows(base) {
        let case = format!("{transport}: {}", row.case);
        // No `Connection: close`: HTTP/1.1 keeps the connection open unless a party says
        // otherwise, which is what a client holding a connection pool sends.
        let mut wire = format!(
            "{} {} HTTP/1.1\r\nHost: {authority}\r\n",
            row.method, row.path
        );
        if !row.body.is_empty() {
            wire.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                row.body.len()
            ));
        }
        wire.push_str("\r\n");
        wire.push_str(row.body);
        tokio::time::timeout(ANSWER_DEADLINE, conn.write_all(wire.as_bytes()))
            .await
            .unwrap_or_else(|_| panic!("case {case:?}: the request was not written in time"))
            .unwrap_or_else(|error| panic!("case {case:?}: the request was not written: {error}"));
        let answered = read_one_answer(&case, &mut conn).await;
        assert_eq!(
            answered.status, row.expected,
            "case {case:?}: expected {}, got {answered:?}",
            row.expected
        );
        match row.expected_body {
            Expected::TheFunctions => assert_eq!(
                answered.body, MARKER,
                "case {case:?}: expected the function's own body {MARKER:?}, got {answered:?}"
            ),
            Expected::Refusal(sentence) => {
                let message = serde_json::from_str::<Value>(&answered.body)
                    .ok()
                    .as_ref()
                    .and_then(|body| body.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                assert_eq!(
                    message, sentence,
                    "case {case:?}: expected the gateway to word the refusal {sentence:?}, got \
                     {answered:?}"
                );
            }
        }
    }
}

/// Read ONE answer off a connection that stays open: the head, and then exactly the body the
/// answer's own framing says follows it — `Content-Length` bytes, or the chunked encoding's
/// chunks. An answer that states no end at all leaves this reading waiting, which is what a
/// stock client does, and the deadline names the case that stalled.
async fn read_one_answer<Conn>(case: &str, conn: &mut Conn) -> Answered
where
    Conn: AsyncRead + AsyncWrite + Unpin,
{
    let mut raw: Vec<u8> = Vec::new();
    let head_end = loop {
        if let Some(at) = find_head_end(&raw) {
            break at;
        }
        read_more(case, conn, &mut raw).await;
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a status line, got {head:?}"));
    let fields: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let field = |name: &str| {
        fields
            .iter()
            .find(|(field, _value)| field == name)
            .map(|(_field, value)| value.as_str())
    };
    let chunked = field("transfer-encoding").is_some_and(|value| value.contains("chunked"));
    let length: Option<usize> = field("content-length").and_then(|value| value.parse().ok());
    assert!(
        chunked || length.is_some(),
        "case {case:?}: an answer read on a connection that stays open must state where it \
         ends, got the head {head:?}"
    );
    let mut rest = raw[head_end + 4..].to_vec();
    let body = if chunked {
        read_chunked(case, conn, &mut rest).await
    } else {
        let length = length.unwrap_or_default();
        while rest.len() < length {
            read_more(case, conn, &mut rest).await;
        }
        rest.truncate(length);
        rest
    };
    Answered {
        status,
        body: String::from_utf8_lossy(&body).to_string(),
    }
}

/// Where the head ends: the empty line that closes it.
fn find_head_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|window| window == b"\r\n\r\n")
}

/// Read more of the connection onto `into`, failing the case rather than hanging for ever.
async fn read_more<Conn>(case: &str, conn: &mut Conn, into: &mut Vec<u8>)
where
    Conn: AsyncRead + AsyncWrite + Unpin,
{
    let mut chunk = [0u8; 4096];
    let read = tokio::time::timeout(ANSWER_DEADLINE, conn.read(&mut chunk))
        .await
        .unwrap_or_else(|_| {
            panic!("case {case:?}: the answer did not arrive within {ANSWER_DEADLINE:?}")
        })
        .unwrap_or_else(|error| panic!("case {case:?}: the connection was not read: {error}"));
    assert!(
        read > 0,
        "case {case:?}: the connection ended before the answer did"
    );
    into.extend_from_slice(&chunk[..read]);
}

/// The body of an answer framed with the chunked transfer encoding (RFC 9112 §7.1), decoded off
/// `rest` and whatever more of the connection it takes.
async fn read_chunked<Conn>(case: &str, conn: &mut Conn, rest: &mut Vec<u8>) -> Vec<u8>
where
    Conn: AsyncRead + AsyncWrite + Unpin,
{
    let mut body: Vec<u8> = Vec::new();
    loop {
        let line_end = loop {
            if let Some(at) = rest.windows(2).position(|window| window == b"\r\n") {
                break at;
            }
            read_more(case, conn, rest).await;
        };
        let size = String::from_utf8_lossy(&rest[..line_end])
            .split(';')
            .next()
            .and_then(|size| usize::from_str_radix(size.trim(), 16).ok())
            .unwrap_or_else(|| panic!("case {case:?}: expected a chunk size, got {rest:?}"));
        rest.drain(..line_end + 2);
        // The last chunk is empty, and what follows it is the trailer section this reading does
        // not need: the body is whole once that chunk arrives.
        if size == 0 {
            return body;
        }
        while rest.len() < size + 2 {
            read_more(case, conn, rest).await;
        }
        body.extend_from_slice(&rest[..size]);
        rest.drain(..size + 2);
    }
}

/// RULE: every request of the sequence is answered over the ONE connection a client that sent no
/// `Connection: close` holds, in the clear — the half of the published address a client that does
/// not verify a self-signed certificate dials.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_holding_one_connection_is_answered_on_it() {
    let case = "requests over one plaintext connection to the published address";
    let (_emulator, _engine, authority, base) = published(case).await;
    let port = dialable_port(case, &authority);
    let conn = tokio::time::timeout(
        ANSWER_DEADLINE,
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .unwrap_or_else(|_| panic!("case {case:?}: {authority} did not accept a connection in time"))
    .unwrap_or_else(|error| panic!("case {case:?}: {authority} refused a connection: {error}"));
    served_over_one_connection("in the clear", conn, &authority, &base).await;
}

/// RULE: the same sequence over the `https` the published value states, on one encrypted
/// connection — the scheme `Api$ApiEndpoint` publishes and the one a stock client reads off it.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_negotiated_tls_is_answered_on_one_connection_too() {
    let case = "requests over one encrypted connection to the published address";
    let (_emulator, _engine, authority, base) = published(case).await;
    let port = dialable_port(case, &authority);
    let conn = tokio::time::timeout(
        ANSWER_DEADLINE,
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .unwrap_or_else(|_| panic!("case {case:?}: {authority} did not accept a connection in time"))
    .unwrap_or_else(|error| panic!("case {case:?}: {authority} refused a connection: {error}"));
    let encrypted = upgrade_to_tls(conn).await;
    served_over_one_connection("over TLS", encrypted, &authority, &base).await;
}
