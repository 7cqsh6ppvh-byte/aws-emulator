// SPDX-License-Identifier: CC0-1.0

//! A `$connect` refusal read on the api's own `wss://` socket, and what it does to the OTHER
//! connections of the same api.
//!
//! The rule these cases are a slice of:
//!
//! > A WEBSOCKET api's socket decides and ANSWERS each opening handshake on the connection it
//! > arrived on, and carries every established connection independently. So a connection
//! > request the `$connect` route's integration refused is answered on ITS connection with
//! > that integration's own status and body and no `Sec-WebSocket-Accept`, after which that
//! > connection alone ends and carries nothing further, while a connection established before
//! > it goes on exchanging frames and a handshake offered after it is still completed.
//!
//! The rows span what the rule generalises over: WHICH refusal the `$connect` integration
//! answered (a client error with a body, one with no body at all, a status of the backend's own
//! upstream with a longer body), WHICH connection is read after it (the one established before
//! it, a fresh one opened after it, and the refused one itself), and WHETHER the refused client
//! had already written bytes behind its handshake — the case that decides whether the answer
//! was still there to read.
//!
//! The suites that own the pieces are not restated: the framing of a refusal's own answer is
//! `websocket_refused_handshake_framing.rs`, which status each class earns is
//! `websocket_connect_backend.rs`, and the TLS half of the one announced address is
//! `websocket_tls_transport.rs` — whose client this suite dials with, because what is added
//! here is the SESSION scope of a refusal over the encrypted transport a client of AWS uses.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::api_lifecycle::call_in_region;
use crate::http_api_backend_dispatch::given_function;
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at_with_trailing, Answered,
};
use crate::websocket_tls_transport::{upgrade_to_tls, ClientStream};

/// The Region every control-plane request below is signed for — the one the Lambda harness
/// creates its functions in.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
const STAGE: &str = "prod";

/// The statuses the cases read: a completed upgrade (RFC 6455 §4.1), and the ones the
/// `$connect` function answers a refused connection request with, under [`ROWS`].
pub(crate) const SWITCHING_PROTOCOLS: u16 = 101;

/// The query-string parameters the `$connect` handler reads its answer off: the status it
/// refuses the connection request with, and the body it refuses it with.
pub(crate) const REFUSE_PARAMETER: &str = "refuse";
pub(crate) const BODY_PARAMETER: &str = "body";

/// One row: the refusal the `$connect` integration answers the connection request with.
struct Row {
    case: &'static str,
    status: u16,
    body: &'static str,
}

/// The rows span what the rule generalises over: WHICH refusal the integration answered — a
/// client error with a body, one with no body at all, and a status of the backend's own
/// upstream with a longer body — since the rule is about the connection the answer is written
/// on and not about the answer.
const ROWS: &[Row] = &[
    Row {
        case: "a refusal carrying the integration's own body",
        status: 403,
        body: "denied",
    },
    Row {
        case: "a refusal with no body at all",
        status: 401,
        body: "",
    },
    Row {
        case: "a refusal naming the backend's own upstream, with a longer body",
        status: 502,
        body: "upstream-refused",
    },
];

/// Waits for a CONDITION — a function's first answer, a frame, the end of a connection — each
/// given generous room so a loaded host still reaches it. Nothing here reads the clock or
/// asserts on elapsed time.
pub(crate) const WARM_UP_BUDGET: Duration = Duration::from_secs(120);
pub(crate) const LOOK_AGAIN: Duration = Duration::from_millis(100);
const REPLY_DEADLINE: Duration = Duration::from_secs(120);
pub(crate) const CLOSE_DEADLINE: Duration = Duration::from_secs(60);

/// The `$connect` handler: it refuses the connection request with the status and the body the
/// handshake's own query string asks it to, and admits it otherwise.
pub(crate) const DENIES_WHEN_ASKED: &str = r#"
def lambda_handler(event, context):
    asked = event.get("queryStringParameters") or {}
    refused = asked.get("refuse")
    if refused:
        return {"statusCode": int(refused), "body": asked.get("body", "")}
    return {"statusCode": 200}
"#;

/// The `$default` handler: it pushes its answer BACK to the connection through the
/// `@connections` endpoint its own event names, the way a WebSocket backend replies.
pub(crate) const PUSHES_BACK: &str = r#"
import json
import boto3


def lambda_handler(event, context):
    ctx = event["requestContext"]
    endpoint = "https://" + ctx["domainName"] + "/" + ctx["stage"]
    client = boto3.client("apigatewaymanagementapi", endpoint_url=endpoint)
    client.post_to_connection(
        ConnectionId=ctx["connectionId"],
        Data=json.dumps({"echoed": event.get("body")}).encode(),
    )
    return {"statusCode": 200}
"#;

/// This service, AWS Lambda and the `@connections` endpoint a backend pushes through, on ONE
/// engine: the reply this suite reads crosses all three.
pub(crate) fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_apigatewaymanagementapi_apigatewaymanagementapi::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// One control-plane create that must answer `201`.
async fn created(emulator: &MultiServiceRouter, what: &str, uri: &str, body: Value) -> Value {
    let (status, answered) = call_in_region(emulator, REGION, "POST", uri, Some(body)).await;
    assert_eq!(
        status, 201,
        "{what} must answer 201, got {status} {answered}"
    );
    answered
}

/// The `host:port` the api's data plane is reached at, read off the `ApiEndpoint` it announced.
pub(crate) async fn given_api(
    emulator: &MultiServiceRouter,
    connect: &str,
    default: &str,
) -> String {
    let api = created(
        emulator,
        "CreateApi",
        "/v2/apis",
        json!({
            "name": "connect-denial-session-scope",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        }),
    )
    .await;
    let api_id = api
        .get("apiId")
        .and_then(Value::as_str)
        .expect("CreateApi answers an apiId")
        .to_string();
    let announced = api
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .expect("CreateApi answers an apiEndpoint")
        .to_string();
    let authority = announced
        .strip_prefix("wss://")
        .unwrap_or_else(|| panic!("a WEBSOCKET api must announce a wss:// socket, got {announced:?}"))
        .to_string();

    for (route_key, function) in [("$connect", connect), ("$default", default)] {
        let integration = created(
            emulator,
            "CreateIntegration",
            &format!("/v2/apis/{api_id}/integrations"),
            json!({
                "integrationType": "AWS_PROXY",
                "integrationUri": function,
                "integrationMethod": "POST"
            }),
        )
        .await;
        let integration_id = integration
            .get("integrationId")
            .and_then(Value::as_str)
            .expect("CreateIntegration answers an integrationId")
            .to_string();
        created(
            emulator,
            "CreateRoute",
            &format!("/v2/apis/{api_id}/routes"),
            json!({ "routeKey": route_key, "target": format!("integrations/{integration_id}") }),
        )
        .await;
    }
    created(
        emulator,
        "CreateStage",
        &format!("/v2/apis/{api_id}/stages"),
        json!({ "stageName": STAGE }),
    )
    .await;
    created(
        emulator,
        "CreateDeployment",
        &format!("/v2/apis/{api_id}/deployments"),
        json!({ "stageName": STAGE }),
    )
    .await;
    authority
}

/// Dial `authority` — the emulator's own loopback listener, which
/// [`crate::websocket_transport_data_plane::dial_loopback`] is the one reading of — and
/// negotiate TLS on it, the half of the one announced address a client of AWS uses.
async fn dial_tls(case: &str, authority: &str) -> ClientStream {
    let stream = crate::websocket_transport_data_plane::dial_loopback(case, authority)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the announced socket {authority:?} must accept a connection, \
                 got {error}"
            )
        });
    upgrade_to_tls(stream).await
}

/// Offer one opening handshake at `query` over a fresh TLS connection and read the answer off
/// the wire, keeping the connection so later bytes can be written to it.
pub(crate) async fn offered(case: &str, authority: &str, query: &str) -> (Answered, ClientStream) {
    offered_with_trailing(case, authority, query, &[]).await
}

/// [`offered`] with `trailing` written on the same connection IMMEDIATELY BEHIND the
/// handshake, before any answer has been read.
///
/// Those bytes are what the endpoint has NOT read when it decides to end the connection, and a
/// host that closes a socket over unread bytes resets it — which discards the answer already
/// written to the peer. So this is the client that reads an answer only if the endpoint ends
/// the connection orderly.
async fn offered_with_trailing(
    case: &str,
    authority: &str,
    query: &str,
    trailing: &[u8],
) -> (Answered, ClientStream) {
    let mut stream = dial_tls(case, authority).await;
    let path = if query.is_empty() {
        format!("/{STAGE}")
    } else {
        format!("/{STAGE}?{query}")
    };
    // `answered_at` reads only as far as the whole answer, so what follows the head on a
    // completed upgrade is still on the connection.
    let answered = answered_at_with_trailing(case, &mut stream, authority, &path, &[], trailing).await;
    (answered, stream)
}

/// One masked RFC 6455 TEXT frame carrying `payload`: a client frame "MUST" be masked
/// (RFC 6455 §5.3), and the mask here is a fixed one because nothing in these cases is about
/// which mask was chosen.
pub(crate) fn client_text_frame(payload: &str) -> Vec<u8> {
    const MASK: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];
    let bytes = payload.as_bytes();
    assert!(
        bytes.len() < 126,
        "this writer states a 7-bit length, so a case's payload stays under 126 bytes"
    );
    let mut frame = vec![0x81, 0x80 | bytes.len() as u8];
    frame.extend_from_slice(&MASK);
    frame.extend(
        bytes
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ MASK[index % 4]),
    );
    frame
}

/// Write one TEXT frame on `stream` and read the TEXT frame the api answers it with, as the
/// payload of that frame.
async fn exchanged(case: &str, stream: &mut ClientStream, payload: &str) -> String {
    stream
        .write_all(&client_text_frame(payload))
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the frame must be sent, got {error}"));
    stream
        .flush()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the frame must be flushed, got {error}"));
    let frame = tokio::time::timeout(REPLY_DEADLINE, read_server_frame(case, stream))
        .await
        .unwrap_or_else(|_elapsed| {
            panic!("case {case:?}: the api must answer {payload:?} on the same connection")
        });
    frame
}

/// Read one server frame off `stream` and answer its payload as text. A server frame is never
/// masked (RFC 6455 §5.1), so the payload follows the two-byte header directly.
async fn read_server_frame(case: &str, stream: &mut ClientStream) -> String {
    let mut header = [0u8; 2];
    stream
        .read_exact(&mut header)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: a frame header must arrive, got {error}"));
    let opcode = header[0] & 0x0f;
    assert_eq!(
        opcode, 0x1,
        "case {case:?}: expected the route's reply as a TEXT frame, got opcode {opcode:#x}"
    );
    let length = match header[1] & 0x7f {
        126 => {
            let mut extended = [0u8; 2];
            stream.read_exact(&mut extended).await.unwrap_or_else(|error| {
                panic!("case {case:?}: the frame's length must arrive, got {error}")
            });
            usize::from(u16::from_be_bytes(extended))
        }
        127 => {
            let mut extended = [0u8; 8];
            stream.read_exact(&mut extended).await.unwrap_or_else(|error| {
                panic!("case {case:?}: the frame's length must arrive, got {error}")
            });
            usize::try_from(u64::from_be_bytes(extended)).expect("a frame this socket's bounds admit")
        }
        short => usize::from(short),
    };
    let mut payload = vec![0u8; length];
    stream
        .read_exact(&mut payload)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the frame's payload must arrive, got {error}"));
    String::from_utf8_lossy(&payload).to_string()
}

/// Everything `stream` carries from here until the peer has finished with it, having checked
/// the peer ENDED the stream rather than resetting it.
pub(crate) async fn read_to_end(case: &str, stream: &mut ClientStream) -> Vec<u8> {
    let mut rest = Vec::new();
    match tokio::time::timeout(CLOSE_DEADLINE, stream.read_to_end(&mut rest)).await {
        Ok(Ok(_)) => rest,
        // A read that fails is the close NOT being stated: a reset, which is what discards an
        // answer already written to this client.
        Ok(Err(error)) => panic!(
            "case {case:?}: a refused connection must be CLOSED rather than reset under the \
             client, got {error} after {rest:?}"
        ),
        Err(_elapsed) => panic!(
            "case {case:?}: a refused connection must END rather than be left open, got \
             {rest:?} and no close"
        ),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connect_refusal_ends_its_own_connection_and_no_other() {
    let case = "a $connect integration that refuses one handshake";
    let (emulator, engine) = emulator();
    let connect =
        given_function(&emulator, &engine, case, "denial-connect", DENIES_WHEN_ASKED).await;
    let default = given_function(&emulator, &engine, case, "denial-default", PUSHES_BACK).await;
    let authority = given_api(&emulator, &connect, &default).await;

    // The connection established BEFORE any refusal, offered until the `$connect` function has
    // answered one: what is waited for is that function's first answer.
    let deadline = Instant::now() + WARM_UP_BUDGET;
    let (answered, mut admitted) = loop {
        let (answered, stream) = offered(case, &authority, "marker=before").await;
        if answered.status == SWITCHING_PROTOCOLS || Instant::now() >= deadline {
            break (answered, stream);
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        answered.status, SWITCHING_PROTOCOLS,
        "case {case:?}: an admitted handshake must switch the protocol, got {} with head {:?} \
         and body {:?}",
        answered.status, answered.head, answered.body
    );
    let echoed = exchanged(case, &mut admitted, r#"{"action":"before"}"#).await;
    assert!(
        echoed.contains("before"),
        "case {case:?}: expected the backend's push for the frame it was sent, got {echoed:?}"
    );

    // The rows: each refusal, and then every OTHER connection of the api read again.
    for (index, row) in ROWS.iter().enumerate() {
        let refused_case = row.case;
        let asked = format!(
            "marker=refused-{index}&{REFUSE_PARAMETER}={}&{BODY_PARAMETER}={}",
            row.status, row.body
        );
        let (refusal, mut refused) = offered(refused_case, &authority, &asked).await;
        assert_eq!(
            refusal.status, row.status,
            "case {refused_case:?}: expected the status the function answered, got {} with head \
             {:?}",
            refusal.status, refusal.head
        );
        assert!(
            !refusal.head.to_ascii_lowercase().contains("sec-websocket-accept"),
            "case {refused_case:?}: a refused handshake carries no accept field, got {:?}",
            refusal.head
        );
        assert_eq!(
            refusal.body, row.body,
            "case {refused_case:?}: expected the integration's own body, got {:?}",
            refusal.body
        );

        // A frame written into the refused connection reaches no route: that connection ended
        // with the refusal, so nothing of the api answers on it.
        let _ = refused.write_all(&client_text_frame(r#"{"action":"refused"}"#)).await;
        let _ = refused.flush().await;
        let rest = read_to_end(refused_case, &mut refused).await;
        assert!(
            rest.is_empty(),
            "case {refused_case:?}: expected nothing more on a refused connection, got {rest:?}"
        );

        // The same refusal, read by a client that had ALREADY written a frame behind its
        // handshake: the answer reaches it whole, and the connection then ends rather than
        // being reset under it.
        let pipelined_case = format!("{refused_case}, with a frame already written behind it");
        let (pipelined, mut pipelined_socket) = offered_with_trailing(
            &pipelined_case,
            &authority,
            &format!(
                "marker=pipelined-{index}&{REFUSE_PARAMETER}={}&{BODY_PARAMETER}={}",
                row.status, row.body
            ),
            &client_text_frame(r#"{"action":"pipelined"}"#),
        )
        .await;
        assert_eq!(
            pipelined.status, row.status,
            "case {pipelined_case:?}: expected the status the function answered, got {} with \
             head {:?}",
            pipelined.status, pipelined.head
        );
        assert_eq!(
            pipelined.body, row.body,
            "case {pipelined_case:?}: expected the integration's own body, got {:?}",
            pipelined.body
        );
        let pipelined_rest = read_to_end(&pipelined_case, &mut pipelined_socket).await;
        assert!(
            pipelined_rest.is_empty(),
            "case {pipelined_case:?}: expected nothing more on a refused connection, got \
             {pipelined_rest:?}"
        );

        // The connection established before the refusal is still served.
        let after = exchanged(
            &format!("the connection admitted before {refused_case:?}"),
            &mut admitted,
            &format!(r#"{{"action":"after-{index}"}}"#),
        )
        .await;
        assert!(
            after.contains(&format!("after-{index}")),
            "case {refused_case:?}: expected the admitted connection to go on round-tripping, \
             got {after:?}"
        );

        // And a handshake offered after the refusal is still completed.
        let fresh_case = format!("a handshake offered after {refused_case:?}");
        let (fresh, mut fresh_socket) =
            offered(&fresh_case, &authority, &format!("marker=fresh-{index}")).await;
        assert_eq!(
            fresh.status, SWITCHING_PROTOCOLS,
            "case {fresh_case:?}: expected a fresh handshake still completed, got {} with head \
             {:?} and body {:?}",
            fresh.status, fresh.head, fresh.body
        );
        let on_fresh = exchanged(
            &fresh_case,
            &mut fresh_socket,
            &format!(r#"{{"action":"fresh-{index}"}}"#),
        )
        .await;
        assert!(
            on_fresh.contains(&format!("fresh-{index}")),
            "case {fresh_case:?}: expected the fresh connection to carry frames, got {on_fresh:?}"
        );
    }
}
