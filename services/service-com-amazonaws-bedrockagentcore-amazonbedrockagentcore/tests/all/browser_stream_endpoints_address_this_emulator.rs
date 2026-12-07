// SPDX-License-Identifier: CC0-1.0

//! WHERE a browser session's stream endpoints are addressed, driven end to end over the wire.
//!
//! THE RULE under test:
//!
//! > `AutomationStream$streamEndpoint` is the endpoint a client "establish[es] a WebSocket
//! > connection to … for sending commands and receiving responses" and
//! > `LiveViewStream$streamEndpoint` the one it connects to "to receive visual updates"
//! > (`smithy_query(query="shape",shape="AutomationStream,LiveViewStream")`), so both are
//! > DIALLED: what they carry is the address THIS emulator is SERVED at — the authority of the
//! > base `OperationContext::endpoint` reports, host and port together — under the session's own
//! > path, with the `wss` automation scheme and the `https` live-view scheme. A name AWS serves
//! > resolves at genuine AWS infrastructure rather than here, so none is published while this
//! > process has an address of its own; an emulator served at NO address falls back to this
//! > service's own regional endpoint name, which is the truth about such a deployment.
//!
//! The rows span what the rule generalises over: the base this emulator is served at (the
//! loopback socket the core binds, another loopback address and port, the bracketed IPv6
//! loopback socket, a base carrying no port, and no base at all), crossed with the endpoint the
//! calling client states it reached — one of AWS's own hosts, the emulator's own socket and no
//! host at all — because an endpoint a request states is the caller's own claim about where it
//! dialled and settles nothing about what this process bound.
//!
//! Each row starts a session, reads it back through `GetBrowserSession` and patches its stream
//! through `UpdateBrowserStream`, since all three operations report a `BrowserSessionStream` and
//! none of them may announce a different authority.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as agentcorecontrol;

/// The browser tool the service itself provides, held by every account without anything
/// creating it (source: `smithy_query(query="shape",shape="BrowserId")` on the control plane's
/// model, whose pattern reserves this id as its first alternative).
const SYSTEM_BROWSER: &str = "aws.browser.v1";

/// This service's `endpointPrefix`, which is the first label of the regional endpoint name a
/// session's streams fall back to (source:
/// `smithy_query(query="service_info")` on this service's model).
const ENDPOINT_PREFIX: &str = "bedrock-agentcore";

/// `BrowserStreamEndpoint`'s published bounds, which both stream endpoints target (source:
/// `smithy_query(query="shape",shape="BrowserStreamEndpoint")`, length 10..512).
const ENDPOINT_MIN_LEN: usize = 10;
const ENDPOINT_MAX_LEN: usize = 512;

/// The Region every call below is signed for, which is the one the fallback name carries.
const SIGNED_REGION: &str = "us-west-2";

/// One row: the base this emulator is served at, and the authority its sessions' streams are
/// then addressed on — spelled out per row rather than recomputed from the implementation's own
/// reading.
struct ServedAt {
    case: &'static str,
    /// The base the emulator reports as its own endpoint, or `None` for a process served on no
    /// port at all, which reports the unserved base
    /// (`smithy_server_runtime::UNSERVED_URL_BASE`).
    base: Option<&'static str>,
    /// The authority both stream endpoints carry.
    published: &'static str,
}

fn served_addresses() -> Vec<ServedAt> {
    vec![
        ServedAt {
            case: "served on the loopback socket the core binds",
            base: Some("https://127.0.0.1:9297"),
            published: "127.0.0.1:9297",
        },
        ServedAt {
            // Another address of the same interface on a port a client cannot predict: the
            // port is kept, because that is the half of the address a client cannot assume.
            case: "served on another loopback address and port",
            base: Some("https://127.3.2.1:34427"),
            published: "127.3.2.1:34427",
        },
        ServedAt {
            case: "served on the bracketed IPv6 loopback socket",
            base: Some("https://[::1]:38001"),
            published: "[::1]:38001",
        },
        ServedAt {
            case: "served under the name RFC 6761 reserves for that interface",
            base: Some("https://localhost:41125"),
            published: "localhost:41125",
        },
        ServedAt {
            // `https` fixes the port at 443, so the authority carries none either rather than
            // one invented for it.
            case: "served on the loopback interface with no port stated",
            base: Some("https://127.0.0.1"),
            published: "127.0.0.1",
        },
    ]
}

/// The endpoints a calling client states it reached, each of which settles nothing about what
/// this process bound: one of AWS's own hosts, the emulator's own socket, and no host at all.
const STATED_HOSTS: [Option<&str>; 3] = [
    Some("bedrock-agentcore.us-west-2.amazonaws.com"),
    Some("127.0.0.1:44003"),
    None,
];

/// One emulator served at `base`, with the AgentCore CONTROL plane mounted beside this service
/// because it owns the browsers a session runs on.
fn emulator_served_at(base: Option<&str>) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature itself is not what these cases are about; the credential scope still
    // routes each request to this service.
    router.set_request_authentication(false);
    if let Some(base) = base {
        router.set_url_base(
            smithy_server_runtime::EndpointUrl::parse(base).expect("the base URL must parse"),
        );
    }
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcorecontrol::EmulatedService::new(Arc::clone(&engine)));
    router
}

/// Send one request, stating `host` as the endpoint the client reached, and answer the status
/// and parsed body.
async fn send_addressed(
    router: &MultiServiceRouter,
    host: Option<&str>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |value| {
        bytes::Bytes::from(value.to_string())
    });
    let mut builder = http::Request::builder()
        .method(method)
        .uri(path)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{SIGNED_REGION}/{ENDPOINT_PREFIX}/aws4_request, \
                 SignedHeaders=host, Signature=0"
            ),
        )
        .header("content-type", "application/json");
    if let Some(host) = host {
        builder = builder.header("host", host);
    }
    let request = builder.body(payload).expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The string at `pointer` of `body`, or a panic naming the case.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// Assert the two stream endpoints of `body` are the session's own paths on `authority`, with
/// the scheme each stream is connected over, and inside the modelled endpoint length.
fn assert_streams_on(case: &str, body: &Value, authority: &str, session_id: &str) {
    let session_path = format!("browser-streams/{SYSTEM_BROWSER}/sessions/{session_id}");
    for (stream, pointer, expected) in [
        (
            "automationStream",
            "/streams/automationStream/streamEndpoint",
            format!("wss://{authority}/{session_path}/automation"),
        ),
        (
            "liveViewStream",
            "/streams/liveViewStream/streamEndpoint",
            format!("https://{authority}/{session_path}/live-view"),
        ),
    ] {
        let reported = text(case, body, pointer);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the {stream} endpoint {expected:?}, got {reported:?}"
        );
        let length = reported.chars().count();
        assert!(
            (ENDPOINT_MIN_LEN..=ENDPOINT_MAX_LEN).contains(&length),
            "case {case:?}: expected the {stream} endpoint within \
             {ENDPOINT_MIN_LEN}..{ENDPOINT_MAX_LEN} characters, got {length} in {reported:?}"
        );
    }
}

#[tokio::test]
async fn every_stream_endpoint_is_addressed_on_the_address_this_emulator_is_served_at() {
    for served in served_addresses() {
        for stated in STATED_HOSTS {
            let case = format!("{}, stating {stated:?}", served.case);
            let router = emulator_served_at(served.base);
            let (status, started) = send_addressed(
                &router,
                stated,
                "PUT",
                &format!("/browsers/{SYSTEM_BROWSER}/sessions/start"),
                Some(json!({"sessionTimeoutSeconds": 600})),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from StartBrowserSession, got {status} {started}"
            );
            let session_id = text(&case, &started, "/sessionId");
            assert_streams_on(
                &format!("{case}: StartBrowserSession"),
                &started,
                served.published,
                &session_id,
            );

            // The reader reports the endpoints the start materialised, whatever endpoint the
            // read itself is addressed at: the record is what it answers.
            for reader in STATED_HOSTS {
                let (status, read) = send_addressed(
                    &router,
                    reader,
                    "GET",
                    &format!(
                        "/browsers/{SYSTEM_BROWSER}/sessions/get?sessionId={session_id}"
                    ),
                    None,
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200 from GetBrowserSession, got {status} {read}"
                );
                assert_streams_on(
                    &format!("{case}: GetBrowserSession read at {reader:?}"),
                    &read,
                    served.published,
                    &session_id,
                );
            }

            // The third operation that carries a `BrowserSessionStream` announces the same
            // authority: moving the automation stream's status moves no address.
            let (status, updated) = send_addressed(
                &router,
                stated,
                "PUT",
                &format!(
                    "/browsers/{SYSTEM_BROWSER}/sessions/streams/update?sessionId={session_id}"
                ),
                Some(
                    json!({"streamUpdate": {"automationStreamUpdate": {"streamStatus": "DISABLED"}}}),
                ),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from UpdateBrowserStream, got {status} {updated}"
            );
            assert_streams_on(
                &format!("{case}: UpdateBrowserStream"),
                &updated,
                served.published,
                &session_id,
            );
        }
    }
}

#[tokio::test]
async fn an_emulator_served_at_no_address_falls_back_to_this_services_regional_endpoint() {
    // The one deployment with no address of this process to publish: what the streams carry is
    // this service's own published endpoint name for the Region the session lives in, which is
    // the truth about such a deployment rather than a name of some other service's.
    let router = emulator_served_at(None);
    let case = "served on no port at all";
    let (status, started) = send_addressed(
        &router,
        None,
        "PUT",
        &format!("/browsers/{SYSTEM_BROWSER}/sessions/start"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from StartBrowserSession, got {status} {started}"
    );
    let session_id = text(case, &started, "/sessionId");
    assert_streams_on(
        case,
        &started,
        &format!("{ENDPOINT_PREFIX}.{SIGNED_REGION}.amazonaws.com"),
        &session_id,
    );
}
