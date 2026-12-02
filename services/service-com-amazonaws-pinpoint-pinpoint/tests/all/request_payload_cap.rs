// SPDX-License-Identifier: CC0-1.0

//! The front door's cap on how large a request this service reads, end to end over HTTP.
//!
//! Every case drives the real restJson1 wire through the `MultiServiceRouter` the
//! production front door uses, so claiming, routing, the size gate, deserialization, the
//! handlers and the HTTP status are all exercised. The suite mounts its own router over its
//! own shared engine, the way the sibling suites do.
//!
//! The rule under test, asserted over a SET of requests rather than the one a recording
//! exercised: a request whose HTTP body is longer than the cap this endpoint publishes is
//! refused before the operation runs — HTTP 413, the fixed sentence naming the cap that was
//! enforced, and NO error type anywhere in the answer, so an SDK that resolves an error code
//! from the body or from `x-amzn-errortype` finds none and reports the status itself. A body
//! AT the cap is within it and served normally.
//!
//! The rows differ along everything the rule generalises over, so nothing in it can be keyed
//! to the shape of the recorded request:
//!
//! * the OPERATION: a send, a create, a list and an operation this emulator still answers
//!   `501` for — the cap is ahead of every handler, so it refuses the over-sized request to
//!   the stub too;
//! * the HTTP METHOD and whether the operation takes a body at all;
//! * the MEMBER the bytes are carried in, and a body that is not JSON at all — the cap is
//!   ahead of deserialization, so a body no codec could read is still refused by size;
//! * how far over the cap the body is: one byte, and a megabyte;
//! * both sides of the boundary: exactly at the cap, one byte under it, and one byte over.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every case in this suite signs for.
const REGION: &str = "us-east-1";

/// The largest HTTP body this service's front door reads, in bytes.
///
/// Written out here independently of the crate: it is this endpoint's own published request
/// size cap (10 MiB), and a body of exactly this many bytes is served while one byte more is
/// refused — which is what the rows below assert on both sides of.
const CAP: usize = 10_485_760;

/// The status that refusal carries.
const TOO_LARGE: u16 = 413;

/// The media type the refusal declares: the body is the sentence itself, not this service's
/// JSON error envelope.
const TEXT_MEDIA_TYPE: &str = "text; charset=utf-8";

/// The sentence the front door refuses an over-sized body with, as a client reads it: fixed
/// text whose one variable part is the cap that was enforced.
fn too_large_sentence(limit: usize) -> String {
    format!("HTTP content length exceeded {limit} bytes.")
}

/// One answer off the wire, as every case in this suite reads it.
struct Answer {
    status: u16,
    content_type: Option<String>,
    error_type: Option<String>,
    body: Bytes,
}

impl Answer {
    /// The body as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The body parsed as JSON, or `Value::Null` for a body that is not JSON (which the
    /// front door's own refusal is).
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// Every member a `restJson1` client resolves an error SHAPE from, as this answer
    /// carries them: all absent for a refusal that names no modelled error.
    fn error_members(&self) -> Vec<&'static str> {
        let body = self.json();
        ["__type", "code", "Code"]
            .into_iter()
            .filter(|member| body.get(member).is_some())
            .collect()
    }
}

/// A mounted emulator holding one shared engine, exactly as the router builds it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: it asserts service behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_pinpoint_pinpoint::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router }
    }

    /// Dispatch one request whose body is exactly `body` — the bytes, not a value a
    /// serializer might pad — and report what came back.
    async fn call(&self, method: &str, uri: &str, body: Bytes) -> Answer {
        let request = ::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            // The routing key: Pinpoint's sigv4 signing name is `mobiletargeting`.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/mobiletargeting/aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(body)
            .expect("a well-formed test request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        };
        let content_type = header("content-type");
        let error_type = header("x-amzn-errortype");
        Answer {
            status,
            content_type,
            error_type,
            body: response.into_body(),
        }
    }

    /// Dispatch one JSON request.
    async fn call_json(&self, method: &str, uri: &str, body: Value) -> Answer {
        let payload = Bytes::from(serde_json::to_vec(&body).expect("a test body serializes"));
        self.call(method, uri, payload).await
    }

    /// Create one application and return its minted id.
    async fn create_app(&self, name: &str) -> String {
        let answered = self.call_json("POST", "/v1/apps", json!({"Name": name})).await;
        assert_eq!(
            answered.status,
            201,
            "CreateApp must answer 201, got {} with {:?}",
            answered.status,
            answered.text()
        );
        answered.json()["Id"]
            .as_str()
            .expect("CreateApp answers with the minted Id")
            .to_string()
    }
}

/// A JSON body of EXACTLY `total` bytes: the object `build` renders, with its filler member
/// carrying as many characters as it takes to reach that length.
///
/// The filler is a run of one unescaped character, so one character of it is one byte of the
/// serialized body; the assertion below holds the construction to that.
fn body_of(build: impl Fn(String) -> Value, total: usize) -> Bytes {
    let unpadded = serde_json::to_vec(&build(String::new())).expect("a test body serializes");
    let padding = total
        .checked_sub(unpadded.len())
        .expect("the template is shorter than the body it is padded to");
    let bytes = serde_json::to_vec(&build("x".repeat(padding))).expect("a test body serializes");
    assert_eq!(
        bytes.len(),
        total,
        "the padded body must be exactly {total} bytes, got {}",
        bytes.len()
    );
    Bytes::from(bytes)
}

/// `SendMessages` to one APNS address, with `filler` in the custom-attribute map the
/// recorded over-sized send carried its bytes in (`MessageRequest$Context`).
fn send_messages_body(filler: String) -> Value {
    json!({
        "Addresses": {"device-token-0001": {"ChannelType": "APNS"}},
        "Context": {"filler": filler},
        "MessageConfiguration": {"APNSMessage": {"Body": "push body", "Title": "hello"}},
    })
}

/// `SendOTPMessage`, with `filler` in the member the recorded over-sized send carried its
/// bytes in (`SendOTPMessageRequestParameters$EntityId`).
fn send_otp_body(filler: String) -> Value {
    json!({
        "BrandName": "Example Corp",
        "Channel": "SMS",
        "DestinationIdentity": "+15551230000",
        "EntityId": filler,
        "OriginationIdentity": "+15550000000",
        "ReferenceId": "reference-0001",
    })
}

/// `CreateApp`, with `filler` in a tag value — a create rather than a send, and a member of
/// a different shape from either send's.
fn create_app_body(filler: String) -> Value {
    json!({"Name": "oversized-create", "tags": {"filler": filler}})
}

/// `PhoneNumberValidate`, with `filler` in the number under validation. This operation is
/// still a scaffold in this crate (it answers `501`), which is exactly why it is a row: the
/// cap is read ahead of every handler, so the over-sized request to it is refused by size
/// rather than reaching the stub.
fn phone_number_validate_body(filler: String) -> Value {
    json!({"IsoCountryCode": "US", "PhoneNumber": filler})
}

/// Assert `answered` is the front door's refusal of an over-sized body: the status, the one
/// sentence naming the cap that was enforced, the text media type, and no error type a
/// client could resolve a modelled shape from.
fn assert_refused_as_too_large(case: &str, answered: &Answer, limit: usize) {
    assert_eq!(
        answered.status, TOO_LARGE,
        "case {case:?}: expected the over-sized body to be refused {TOO_LARGE}, got {} with \
         {:?}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.text(),
        too_large_sentence(limit),
        "case {case:?}: expected the sentence naming the enforced {limit}-byte cap, got {:?}",
        answered.text()
    );
    assert_eq!(
        answered.content_type.as_deref(),
        Some(TEXT_MEDIA_TYPE),
        "case {case:?}: expected the refusal's own media type, got {:?}",
        answered.content_type
    );
    assert_eq!(
        answered.error_type, None,
        "case {case:?}: expected no x-amzn-errortype on a refusal no modelled shape names, \
         got {:?}",
        answered.error_type
    );
    assert_eq!(
        answered.error_members(),
        Vec::<&str>::new(),
        "case {case:?}: expected no error type in the body either, got {:?}",
        answered.text()
    );
}

#[tokio::test]
async fn a_request_body_over_the_cap_is_refused_before_the_operation_runs() {
    let emulator = Emulator::new();
    let app = emulator.create_app("payload-cap").await;
    let messages = format!("/v1/apps/{app}/messages");
    let otp = format!("/v1/apps/{app}/otp");
    // Each row: the case, the method, the path, and the body — one byte over the cap unless
    // the row says otherwise. The rows span the operation, the method, the member the bytes
    // ride in, whether the body is JSON at all, and how far over the cap it is.
    let cases: Vec<(&str, &str, &str, Bytes)> = vec![
        (
            "SendMessages one byte over the cap",
            "POST",
            messages.as_str(),
            body_of(send_messages_body, CAP + 1),
        ),
        (
            "SendMessages a megabyte over the cap",
            "POST",
            messages.as_str(),
            body_of(send_messages_body, CAP + 1_048_576),
        ),
        (
            "SendOTPMessage one byte over the cap",
            "POST",
            otp.as_str(),
            body_of(send_otp_body, CAP + 1),
        ),
        (
            "CreateApp one byte over the cap",
            "POST",
            "/v1/apps",
            body_of(create_app_body, CAP + 1),
        ),
        (
            "PhoneNumberValidate one byte over the cap",
            "POST",
            "/v1/phone/number/validate",
            body_of(phone_number_validate_body, CAP + 1),
        ),
        (
            "a body one byte over the cap that is not JSON at all",
            "POST",
            "/v1/apps",
            Bytes::from(vec![b'x'; CAP + 1]),
        ),
        (
            "an over-sized body on a read",
            "GET",
            "/v1/apps",
            Bytes::from(vec![b'x'; CAP + 1]),
        ),
    ];
    for (case, method, path, body) in cases {
        let answered = emulator.call(method, path, body).await;
        assert_refused_as_too_large(case, &answered, CAP);
    }
}

#[tokio::test]
async fn a_request_body_within_the_cap_is_served_by_the_operation_as_it_always_was() {
    let emulator = Emulator::new();
    let app = emulator.create_app("payload-cap").await;
    // Each row: the case, the path, the body AT or UNDER the cap, and the status the
    // operation itself answers it with — never the refusal's.
    let cases: Vec<(&str, String, Bytes, u16)> = vec![
        (
            "SendMessages exactly at the cap",
            format!("/v1/apps/{app}/messages"),
            body_of(send_messages_body, CAP),
            200,
        ),
        (
            "SendOTPMessage exactly at the cap",
            format!("/v1/apps/{app}/otp"),
            body_of(send_otp_body, CAP),
            200,
        ),
        (
            "CreateApp one byte under the cap",
            "/v1/apps".to_string(),
            body_of(create_app_body, CAP - 1),
            201,
        ),
        (
            "CreateApp far under the cap",
            "/v1/apps".to_string(),
            body_of(create_app_body, 1_024),
            201,
        ),
        (
            // The scaffold's own answer, which the cap must not stand in for: a request
            // within the cap reaches the operation, whatever the operation answers.
            "PhoneNumberValidate under the cap",
            "/v1/phone/number/validate".to_string(),
            body_of(phone_number_validate_body, 1_024),
            501,
        ),
    ];
    for (case, path, body, expected) in cases {
        let size = body.len();
        let answered = emulator.call("POST", &path, body).await;
        assert_eq!(
            answered.status, expected,
            "case {case:?} ({size} bytes against the {CAP}-byte cap): expected the \
             operation's own {expected}, got {} with {:?}",
            answered.status,
            answered.text().chars().take(200).collect::<String>()
        );
        assert_ne!(
            answered.text(),
            too_large_sentence(CAP),
            "case {case:?}: a body within the cap must not be refused as over it"
        );
    }
}

#[tokio::test]
async fn a_send_within_the_cap_still_serves_after_an_over_sized_one_was_refused() {
    let emulator = Emulator::new();
    let app = emulator.create_app("payload-cap").await;
    let messages = format!("/v1/apps/{app}/messages");
    let within = body_of(send_messages_body, 1_024);

    /// What a served send reports for its one destination — the status and that
    /// destination's verdict, which is what the refusal must leave untouched. The ids a
    /// send mints are per-call and are deliberately not part of it.
    fn served(answered: &Answer) -> (u16, Value) {
        (
            answered.status,
            answered.json()["Result"]["device-token-0001"]["DeliveryStatus"].clone(),
        )
    }

    let before = emulator.call("POST", &messages, within.clone()).await;
    assert_eq!(
        before.status,
        200,
        "a send within the cap must be served, got {} with {:?}",
        before.status,
        before.text()
    );

    let refused = emulator
        .call("POST", &messages, body_of(send_messages_body, CAP + 1))
        .await;
    assert_refused_as_too_large("an over-sized send between two served ones", &refused, CAP);

    let after = emulator.call("POST", &messages, within).await;
    assert_eq!(
        served(&after),
        served(&before),
        "the same send must be answered the same way after a refusal as before it, got {:?}",
        after.text()
    );
}
