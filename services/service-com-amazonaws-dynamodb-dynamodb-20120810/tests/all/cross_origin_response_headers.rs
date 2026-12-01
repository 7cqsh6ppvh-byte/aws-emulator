// SPDX-License-Identifier: CC0-1.0

//! What this endpoint tells a BROWSER about the answer it gave.
//!
//! RULE: a request that states the address of the page it was sent from — the `Origin`
//! header a browser sets, which no SDK or CLI sends — is answered with the two cross-origin
//! response headers DynamoDB's endpoint states, whichever layer produced the answer and
//! whatever status it carries: `access-control-allow-origin: *` (the API is shared with
//! every origin) and `access-control-expose-headers` naming the response headers a page may
//! read. Without the first a browser refuses the page the response at all; without the
//! second it hides the headers an SDK classifies a failure by. Both values are FIXED text:
//! the origin a page states is never echoed, and nothing else of the answer changes.
//!
//! A request that states no origin is answered exactly as it always was: neither header.
//!
//! The rows span what the rule generalises over — the LAYER that answered (a served call,
//! the constraint walk, the protocol's own reading of the body, the front door's refusal of
//! a target it binds nothing for, the endpoint's health report, a route it binds nothing
//! for), the STATUS (200, 400, 404), the MEDIA TYPE of the answer (this protocol's JSON and
//! the health report's plain text), and the origin stated.
//!
//! Two legs, because two layers answer: the service's own response layers (reached the way
//! the router reaches them, so a SERVED call is observable) and the whole emulator over the
//! wire. Over the wire, a request from a page that names a bound operation is refused by the
//! EMULATOR's own cross-site guard before this service is asked to serve it — the core
//! refuses every request a browser sends from another site, whatever it names — so what the
//! wire leg pins for such a request is this rule alone: whatever answer it is given carries
//! the two headers, so the page can read the answer it got.

use bytes::Bytes;
use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_types::body::SdkBody;
use service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter, Service};

use crate::emulator::REGION;

/// The response header naming which pages may read the answer, and the one value this
/// endpoint states it with.
const ALLOW_ORIGIN: &str = "access-control-allow-origin";
/// See [`ALLOW_ORIGIN`].
const SHARED_WITH_EVERY_ORIGIN: &str = "*";

/// The response header naming which of the answer's own headers a page may read, and the
/// ones this endpoint names.
const EXPOSE_HEADERS: &str = "access-control-expose-headers";
/// See [`EXPOSE_HEADERS`].
const EXPOSED_HEADERS: &str =
    "x-amzn-RequestId,x-amzn-ErrorType,x-amzn-ErrorMessage,Date,smithy-protocol";

/// The media type this service's protocol travels in.
const PROTOCOL_MEDIA_TYPE: &str = "application/x-amz-json-1.0";

/// The host a request addresses.
const HOST: &str = "dynamodb.us-east-1.amazonaws.com";

/// One request a row sends.
#[derive(Clone, Copy)]
struct Probe<'a> {
    method: &'a str,
    uri: &'a str,
    content_type: Option<&'a str>,
    target: Option<&'a str>,
    body: &'a str,
    /// The address of the page the request was sent from, where a browser stated one.
    origin: Option<&'a str>,
}

/// The call every row varies from: the POST an SDK sends for a `ListTables`.
const API_CALL: Probe<'static> = Probe {
    method: "POST",
    uri: "/",
    content_type: Some(PROTOCOL_MEDIA_TYPE),
    target: Some("DynamoDB_20120810.ListTables"),
    body: "{}",
    origin: None,
};

/// The `Authorization` header a request carries, which is what names the region.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/dynamodb/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Every header `probe` carries, in the order a client sends them.
fn headers(probe: Probe<'_>) -> Vec<(String, String)> {
    let mut stated = vec![
        ("host".to_string(), HOST.to_string()),
        ("authorization".to_string(), authorization()),
    ];
    if let Some(media_type) = probe.content_type {
        stated.push(("content-type".to_string(), media_type.to_string()));
    }
    if let Some(target) = probe.target {
        stated.push(("x-amz-target".to_string(), target.to_string()));
    }
    if let Some(origin) = probe.origin {
        stated.push(("origin".to_string(), origin.to_string()));
    }
    stated
}

/// One answer, as a client reads it off the wire.
struct Answer {
    status: u16,
    allow_origin: Option<String>,
    expose_headers: Option<String>,
    body: String,
}

impl Answer {
    fn of(resp: &RtResponse) -> Self {
        let read = |name: &str| resp.headers().get(name).map(str::to_string);
        Self {
            status: resp.status().as_u16(),
            allow_origin: read(ALLOW_ORIGIN),
            expose_headers: read(EXPOSE_HEADERS),
            body: String::from_utf8_lossy(resp.body().bytes().unwrap_or_default()).to_string(),
        }
    }
}

/// This service, reachable both through its own response layers and over the wire.
struct Endpoint {
    service: EmulatedService<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Endpoint {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite drives unsigned requests, exactly as the other suites of this crate do;
        // the `Authorization` header is still what names the region.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self {
            service: EmulatedService::new(engine),
            router,
        }
    }

    /// What this SERVICE answers `probe`, reached the way the router reaches it: the
    /// dispatch this service hands back for a request one of its operations serves, and its
    /// own routing refusal for a request that names none.
    async fn answers(&self, probe: Probe<'_>) -> Answer {
        let mut req = RtRequest::new(SdkBody::from(probe.body.to_string()));
        req.set_method(probe.method).expect("a valid method");
        req.set_uri(probe.uri).expect("a valid URI");
        let mut parts = ::http::Request::builder().method(probe.method).uri(probe.uri);
        for (name, value) in headers(probe) {
            req.headers_mut().append(name.clone(), value.clone());
            parts = parts.header(name, value);
        }
        let parts = parts
            .body(())
            .expect("a well-formed request")
            .into_parts()
            .0;
        let ctx = ::smithy_server_runtime::OperationContext::new(
            &parts,
            self.service.definition().identity(),
            EmbeddedEmulator::from_router(self.router.clone()),
        );
        let resp = match self.service.override_operation(&req) {
            Some(op) => op.run(&self.service, &req, &ctx).await,
            None => self
                .service
                .override_routing_error(&req)
                .expect("this endpoint refuses a target it binds nothing for itself"),
        };
        Answer::of(&resp)
    }

    /// What the whole emulator answers `probe` over the wire.
    async fn dispatched(&self, probe: Probe<'_>) -> Answer {
        let mut request = ::http::Request::builder()
            .method(probe.method)
            .uri(probe.uri);
        for (name, value) in headers(probe) {
            request = request.header(name, value);
        }
        let request = request
            .body(Bytes::from(probe.body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let read = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        };
        Answer {
            status: response.status().as_u16(),
            allow_origin: read(ALLOW_ORIGIN),
            expose_headers: read(EXPOSE_HEADERS),
            body: String::from_utf8_lossy(&response.into_body()).to_string(),
        }
    }
}

/// Assert `answer` states the permission (or states neither header), naming the case.
fn assert_permission(case: &str, answer: &Answer, permitted: bool) {
    let expected_allow = permitted.then(|| SHARED_WITH_EVERY_ORIGIN.to_string());
    let expected_expose = permitted.then(|| EXPOSED_HEADERS.to_string());
    assert_eq!(
        answer.allow_origin, expected_allow,
        "case {case:?}: expected {expected_allow:?} as the origins that may read the HTTP \
         {} answer, got {:?}",
        answer.status, answer.allow_origin
    );
    assert_eq!(
        answer.expose_headers, expected_expose,
        "case {case:?}: expected {expected_expose:?} as the headers a page may read off the \
         HTTP {} answer, got {:?}",
        answer.status, answer.expose_headers
    );
}

/// One row below: the case, the request, and the status this endpoint answers it with.
type Row<'a> = (&'a str, Probe<'a>, u16);

/// The rows the rule is asserted over, one per LAYER that answers a request of this
/// endpoint, each with the status it answers.
fn rows() -> [Row<'static>; 6] {
    [
        ("a served call", API_CALL, 200),
        (
            "a refusal the constraint walk raises ahead of the handler",
            Probe {
                target: Some("DynamoDB_20120810.Scan"),
                body: r#"{"TableName":"NoSuchTable","Limit":0}"#,
                ..API_CALL
            },
            400,
        ),
        (
            "a body that is not one JSON object, which this protocol cannot read",
            Probe {
                body: "not json at all",
                ..API_CALL
            },
            400,
        ),
        (
            "the front door's refusal of a target it binds nothing for",
            Probe {
                target: Some("DynamoDB_20120810.NoSuchOperation"),
                ..API_CALL
            },
            400,
        ),
        (
            "the endpoint root, read for its health",
            Probe {
                method: "GET",
                content_type: None,
                target: None,
                ..API_CALL
            },
            200,
        ),
        (
            "a route the endpoint binds nothing for",
            Probe {
                method: "GET",
                uri: "/ping",
                content_type: None,
                target: None,
                ..API_CALL
            },
            404,
        ),
    ]
}

/// THE RULE over every layer that answers a request of this endpoint: a request from a page
/// is answered with the permission, a request from an SDK with neither header, and nothing
/// else about either answer differs.
#[tokio::test]
async fn every_layer_states_the_permission_to_a_page_and_states_neither_header_to_an_sdk() {
    let endpoint = Endpoint::new();

    for (case, probe, expected) in rows() {
        let from_an_sdk = endpoint.answers(probe).await;
        assert_eq!(
            from_an_sdk.status, expected,
            "case {case:?}: expected HTTP {expected}, got {} with {:?}",
            from_an_sdk.status, from_an_sdk.body
        );
        assert_permission(&format!("{case} from an SDK"), &from_an_sdk, false);

        let from_a_page = endpoint
            .answers(Probe {
                origin: Some("https://app.example.com"),
                ..probe
            })
            .await;
        assert_permission(&format!("{case} from a page"), &from_a_page, true);
        // Stating a permission to READ the answer changes nothing else about it: the same
        // status and the same bytes the same request is answered with from an SDK.
        assert_eq!(
            (from_a_page.status, from_a_page.body.as_str()),
            (from_an_sdk.status, from_an_sdk.body.as_str()),
            "case {case:?}: expected the same answer a request without an origin gets, got \
             HTTP {} with {:?}",
            from_a_page.status,
            from_a_page.body
        );
    }
}

/// The values are FIXED text: every origin is answered the same wildcard and the same
/// header list, and no answer echoes the address the page stated.
#[tokio::test]
async fn the_permission_is_the_same_for_every_origin_and_echoes_none_of_them() {
    let endpoint = Endpoint::new();

    // The origins differ along their scheme, host form and port — what a page's address
    // varies along — plus the opaque origin a sandboxed document states.
    for origin in [
        "https://app.example.com",
        "http://localhost:5173",
        "https://console.aws.amazon.com",
        "http://127.0.0.1:3000",
        "null",
    ] {
        for (case, probe, _) in rows() {
            let answer = endpoint
                .answers(Probe {
                    origin: Some(origin),
                    ..probe
                })
                .await;
            assert_permission(&format!("{case} from {origin}"), &answer, true);
            assert!(
                !answer
                    .allow_origin
                    .as_deref()
                    .is_some_and(|stated| stated.contains(origin))
                    || origin == SHARED_WITH_EVERY_ORIGIN,
                "case {case:?} from {origin}: the address the page stated is never echoed, got \
                 {:?}",
                answer.allow_origin
            );
        }
    }
}

/// THE RULE over the wire, through the whole emulator: the answer a page is given carries
/// the permission, so the page can read it — including the refusal of a target this
/// endpoint binds nothing for, which is the status and class it is answered with either way.
#[tokio::test]
async fn an_answer_given_to_a_page_over_the_wire_carries_the_permission() {
    let endpoint = Endpoint::new();

    let unknown_target = Probe {
        target: Some("DynamoDB_20120810.NoSuchOperation"),
        ..API_CALL
    };
    let from_an_sdk = endpoint.dispatched(unknown_target).await;
    assert_eq!(
        from_an_sdk.status, 400,
        "case a target this endpoint binds nothing for, from an SDK: expected HTTP 400, got \
         {} with {:?}",
        from_an_sdk.status, from_an_sdk.body
    );
    assert_permission("a target bound to nothing, from an SDK", &from_an_sdk, false);

    let from_a_page = endpoint
        .dispatched(Probe {
            origin: Some("https://app.example.com"),
            ..unknown_target
        })
        .await;
    assert_eq!(
        (from_a_page.status, from_a_page.body.as_str()),
        (from_an_sdk.status, from_an_sdk.body.as_str()),
        "case a target this endpoint binds nothing for, from a page: expected the same \
         answer, got HTTP {} with {:?}",
        from_a_page.status,
        from_a_page.body
    );
    assert_permission("a target bound to nothing, from a page", &from_a_page, true);

    // And whatever answer a page's call that DOES name an operation is given — the
    // emulator's own cross-site guard refuses such a request before this service serves it
    // — it carries the permission too, so the page reads the answer rather than a network
    // error with nothing in it.
    let named_operation = endpoint
        .dispatched(Probe {
            origin: Some("https://app.example.com"),
            ..API_CALL
        })
        .await;
    assert_permission("a bound operation called from a page", &named_operation, true);
    let from_an_sdk = endpoint.dispatched(API_CALL).await;
    assert_eq!(
        from_an_sdk.status, 200,
        "case the same call from an SDK: expected it served with HTTP 200, got {} with {:?}",
        from_an_sdk.status, from_an_sdk.body
    );
    assert_permission("a bound operation called from an SDK", &from_an_sdk, false);
}
