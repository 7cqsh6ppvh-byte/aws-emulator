// SPDX-License-Identifier: CC0-1.0

//! Which values `SendVoiceMessage` accepts for the `Text` of the message body it is handed.
//!
//! RULE: the form a value may take belongs to the SHAPE the member targets, so it is the
//! same for every member targeting that shape, whichever structure that member is bound
//! inside — `CallInstructionsMessageType$Text`, `PlainTextMessageType$Text` and
//! `SSMLMessageType$Text` all target `NonEmptyString`
//! (`smithy_query(query="shape",shape="CallInstructionsMessageType,PlainTextMessageType,SSMLMessageType",model_path="services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/smithy-model/com-amazonaws-pinpointsmsvoice-pinpointsmsvoice.json")`),
//! the shape `DestinationPhoneNumber` and `OriginationPhoneNumber` also target. A value the
//! request BOUND to one of them that carries no content is a parameter this service's
//! validation cannot use: the modelled `BadRequestException` (HTTP 400) naming that member,
//! with nothing recorded. Binding NO `Text` at all is a different thing — every member of
//! all three body shapes is optional, so the request made no choice there and is served.
//!
//! The suite drives the real `restJson1` router, so the requests here are the bytes an AWS
//! SDK `pinpoint-sms-voice` client sends. The rows differ along what the rule generalises
//! over: WHICH body shape carries the member, the FORM of the blank value (empty, and each
//! kind of whitespace), the form of a value carrying content (words, markup, padded,
//! whitespace inside it, a single character), whether a value bound at all, and how many of
//! the request's members are unusable at once.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, EmulatedService,
};

/// The sentence a request carrying a `Text` outside the non-empty form earns: this service's
/// wording for a parameter its validation cannot use, naming that member.
const INVALID_TEXT: &str = "The following parameter is null, empty or invalid: ['text']";

/// A destination number every row carries, so a row fails on the member it is about.
const USABLE_DESTINATION: &str = "+12065550100";

/// The three message bodies `VoiceMessageContent` declares
/// (`smithy_query(query="shape",shape="VoiceMessageContent",model_path="services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/smithy-model/com-amazonaws-pinpointsmsvoice-pinpointsmsvoice.json")`),
/// each of which declares the `Text` member this suite is about.
const BODY_KINDS: [&str; 3] = ["CallInstructionsMessage", "PlainTextMessage", "SSMLMessage"];

/// Values the non-empty form does not admit: the empty one, and whitespace alone in each
/// kind it arrives in.
const BLANK_TEXTS: [(&str, &str); 6] = [
    ("the empty value", ""),
    ("one space", " "),
    ("several spaces", "   "),
    ("one tab", "\t"),
    ("a newline", "\n"),
    ("several kinds of whitespace", " \t\r\n "),
];

/// Values the non-empty form admits, recorded exactly as sent — padding included, because
/// trimming is only how blankness is detected.
const USABLE_TEXTS: [(&str, &str); 5] = [
    ("plain words", "hello"),
    ("SSML markup", "<speak>hi</speak>"),
    ("a single character", "1"),
    ("whitespace inside the value", "press 1 to be connected"),
    ("content with padding", "  hello  "),
];

/// One HTTP answer: the status and the parsed JSON body (`Value::Null` when empty).
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The modelled error code the answer carries, or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The message the answer carries, or `None` when it carries none.
    fn message(&self) -> Option<&str> {
        self.body.get("message").and_then(Value::as_str)
    }
}

/// The emulator under test, over the one shared engine the test also reads state from (the
/// record of a sent message is observable only there).
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite drives unsigned requests; signature verification is the framework's
        // own concern and is covered where it lives.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // The account holds the entitlement this API's resource-scoped actions need, so a
        // value the shape admits reaches the send rather than the authorization refusal
        // (`legacy_surface_authorization.rs` owns that half).
        engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .legacy_surface_entitled = true;
        Self { router, engine }
    }

    /// Send one `SendVoiceMessage` request carrying `body`.
    async fn send_voice(&self, body: Value) -> Answer {
        let request = http::Request::builder()
            .method("POST")
            .uri("https://sms-voice.us-east-1.amazonaws.com/v1/sms-voice/voice/message")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/sms-voice/aws4_request, \
                 SignedHeaders=host, Signature=00",
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request must build");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Answer { status, body }
    }

    /// How many messages the store holds.
    fn recorded_count(&self) -> usize {
        self.engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .sent_messages
            .len()
    }

    /// The `Text` the most recently recorded message carries, whichever body carried it.
    fn last_text(&self) -> Option<String> {
        let store = self
            .engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>();
        let recorded = store.lock();
        let last = recorded
            .sent_messages
            .last()
            .expect("an accepted send must be recorded");
        let content = &last.content;
        if let Some(body) = &content.call_instructions {
            return body.text.clone();
        }
        if let Some(body) = &content.plain_text {
            return body.text.clone();
        }
        content.ssml.as_ref().and_then(|body| body.text.clone())
    }
}

/// A `SendVoiceMessage` body whose `Content` carries `kind` with the `Text` given, or with
/// no `Text` member at all when it is `None`.
fn send_with_text(kind: &str, text: Option<&str>) -> Value {
    let body = match text {
        Some(text) => json!({ "Text": text }),
        None => json!({}),
    };
    json!({
        "DestinationPhoneNumber": USABLE_DESTINATION,
        "Content": { kind: body },
    })
}

/// RULE: a `Text` the request bound carrying no content is outside the form its shape
/// admits, so it is refused with the modelled `BadRequestException` naming that member and
/// nothing is recorded — whichever of the three body shapes bound it.
#[tokio::test]
async fn a_bound_blank_text_is_refused_whichever_body_carries_it() {
    let harness = Harness::new();

    for kind in BODY_KINDS {
        for (form, text) in BLANK_TEXTS {
            let case = format!("{kind} with {form}");
            let answer = harness.send_voice(send_with_text(kind, Some(text))).await;
            assert_eq!(
                answer.status, 400,
                "case {case:?} ({text:?}): expected HTTP 400, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "BadRequestException",
                "case {case:?} ({text:?}): expected the modelled BadRequestException, got {}",
                answer.body
            );
            assert_eq!(
                answer.message(),
                Some(INVALID_TEXT),
                "case {case:?} ({text:?}): expected the sentence naming the member, got {}",
                answer.body
            );
        }
    }

    assert_eq!(
        harness.recorded_count(),
        0,
        "a refused send must record nothing, got {}",
        harness.recorded_count()
    );
}

/// RULE: a `Text` carrying content is a value the shape admits, so the send is served and
/// the value is recorded EXACTLY as sent, padding included.
#[tokio::test]
async fn a_text_carrying_content_is_served_and_recorded_exactly_as_sent() {
    let harness = Harness::new();
    let mut served = 0usize;

    for kind in BODY_KINDS {
        for (form, text) in USABLE_TEXTS {
            let case = format!("{kind} with {form}");
            let answer = harness.send_voice(send_with_text(kind, Some(text))).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} ({text:?}): expected HTTP 200, got {} {}",
                answer.status, answer.body
            );
            served += 1;
            assert_eq!(
                harness.recorded_count(),
                served,
                "case {case:?}: every served send must be recorded, got {}",
                harness.recorded_count()
            );
            let recorded = harness.last_text();
            assert_eq!(
                recorded.as_deref(),
                Some(text),
                "case {case:?}: expected the text recorded exactly as sent, got {recorded:?}"
            );
        }
    }
}

/// RULE: binding no `Text` at all is no choice rather than an unusable value — every member
/// of the three body shapes is optional — so such a request is served, and the member is
/// recorded as the absence it was.
#[tokio::test]
async fn a_body_that_bound_no_text_is_served() {
    let harness = Harness::new();

    for (index, kind) in BODY_KINDS.into_iter().enumerate() {
        let answer = harness.send_voice(send_with_text(kind, None)).await;
        assert_eq!(
            answer.status, 200,
            "case {kind:?}: a body that bound no Text must be served, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            harness.recorded_count(),
            index + 1,
            "case {kind:?}: every served send must be recorded, got {}",
            harness.recorded_count()
        );
        let recorded = harness.last_text();
        assert_eq!(
            recorded, None,
            "case {kind:?}: expected no text recorded, got {recorded:?}"
        );
    }
}

/// RULE: a request is refused ONCE, so the one refusal reports the `Text` beside every other
/// member of the request this service's validation cannot use, in the order the input binds
/// them (`ConfigurationSetName`, `Content` — and the `Text` bound inside it —
/// `DestinationPhoneNumber`, `OriginationPhoneNumber`).
///
/// The rows differ in which other members are unusable, how many, where each sits in the
/// binding order, and whether the `Content` itself is unusable as well.
#[tokio::test]
async fn one_refusal_reports_the_text_beside_every_other_unusable_member() {
    /// The sentence this service states for a `Content` that does not carry exactly one
    /// message body.
    const UNUSABLE_CONTENT: &str = "Message is invalid. The message must have either a plain \
         text, SSML, or call instructions message";

    let harness = Harness::new();

    for (case, body, expected) in [
        (
            "the text alone",
            json!({
                "DestinationPhoneNumber": USABLE_DESTINATION,
                "Content": { "PlainTextMessage": { "Text": " " } },
            }),
            INVALID_TEXT.to_string(),
        ),
        (
            "the configuration set name, which binds before the content, and the text",
            json!({
                "ConfigurationSetName": "voice events!!",
                "DestinationPhoneNumber": USABLE_DESTINATION,
                "Content": { "SSMLMessage": { "Text": "" } },
            }),
            "The following parameter is null, empty or invalid: ['configurationSetName', 'text']"
                .to_string(),
        ),
        (
            "the text and the destination number, which binds after the content",
            json!({
                "Content": { "CallInstructionsMessage": { "Text": "\t" } },
            }),
            "The following parameter is null, empty or invalid: ['text', \
             'destinationPhoneNumber']"
                .to_string(),
        ),
        (
            "the text and the origination number, which binds last",
            json!({
                "DestinationPhoneNumber": USABLE_DESTINATION,
                "OriginationPhoneNumber": "   ",
                "Content": { "PlainTextMessage": { "Text": "\n" } },
            }),
            "The following parameter is null, empty or invalid: ['text', \
             'originationPhoneNumber']"
                .to_string(),
        ),
        (
            "every member of the request this service names",
            json!({
                "ConfigurationSetName": " voice-events",
                "DestinationPhoneNumber": " ",
                "OriginationPhoneNumber": "",
                "Content": { "SSMLMessage": { "Text": "  " } },
            }),
            "The following parameter is null, empty or invalid: ['configurationSetName', \
             'text', 'destinationPhoneNumber', 'originationPhoneNumber']"
                .to_string(),
        ),
        (
            "a content carrying two bodies, one of them with a blank text: the content's own \
             sentence and the named member",
            json!({
                "DestinationPhoneNumber": USABLE_DESTINATION,
                "Content": {
                    "PlainTextMessage": { "Text": "hello" },
                    "SSMLMessage": { "Text": " " },
                },
            }),
            format!("{UNUSABLE_CONTENT}. {INVALID_TEXT}"),
        ),
    ] {
        let answer = harness.send_voice(body).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.message(),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {}",
            answer.body
        );
    }

    assert_eq!(
        harness.recorded_count(),
        0,
        "a refused send must record nothing, got {}",
        harness.recorded_count()
    );
}
