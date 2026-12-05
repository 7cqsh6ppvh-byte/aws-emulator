// SPDX-License-Identifier: CC0-1.0

//! `InvokeModelWithBidirectionalStream` end to end over HTTP: the duplex session a
//! speech-to-speech model carries, and the sentence each API family refuses a model it
//! does not serve in.
//!
//! Every case drives the real router, so what is asserted is the wire behaviour a client
//! sees — the status, the `content-type`, and the `vnd.amazon.eventstream` frames in both
//! directions — never a handler called directly.
//!
//! Each test states its rule over a SET of inputs: the tables differ along what the rule
//! generalises over (how many turns a session carries, how they are spread over prompts,
//! whether a turn is text or audio, which event arrives out of order, which model and
//! which action), so no row is the specification on its own.

use std::sync::Arc;

use aws_smithy_eventstream::frame::{read_message_from, write_message_to};
use aws_smithy_types::event_stream::{Header, HeaderValue, Message};
use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state;
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A host-style endpoint for the service, so a request routes even if the SigV4 scope
/// below ever changes.
const ENDPOINT: &str = "https://bedrock-runtime.us-east-1.amazonaws.com";

/// A SigV4 `Authorization` header scoped to this service's signing name (`bedrock`).
/// Request authentication is off in these tests, so the signature is not checked.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEMULATOR000000000/20260101/us-east-1/bedrock/aws4_request, \
     SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000";

/// The media type an event-stream body carries, in both directions.
const EVENT_STREAM: &str = "application/vnd.amazon.eventstream";

/// The route this operation is bound to (`smithy_query(query="operation",
/// operation="InvokeModelWithBidirectionalStream")`).
const ROUTE: &str = "invoke-with-bidirectional-stream";

/// Two models the inventory publishes on the bidirectional stream alone, so the rules
/// below are stated over more than one id.
///
/// Source: the catalogue this service publishes (`state::model_catalog`), read back
/// through the state struct in [`bidirectional_models`].
fn bidirectional_models() -> Vec<String> {
    let models: Vec<String> = state::ComAmazonawsBedrockruntimeAmazonbedrockfrontendserviceState
        ::default()
        .models
        .values()
        .filter(|entry| !entry.serves_unary_inference())
        .map(|entry| entry.model_id.clone())
        .collect();
    assert!(
        models.len() >= 2,
        "expected the inventory to publish at least two speech-to-speech models, got {models:?}"
    );
    models
}

fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One HTTP exchange.
struct Call {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Call {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "response body is not JSON ({error}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    fn error_code(&self) -> String {
        if let Some(value) = self.headers.get("x-amzn-errortype") {
            return value.to_str().unwrap_or_default().to_string();
        }
        self.json()
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn media_type(&self) -> String {
        self.headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    }
}

async fn send(
    router: &MultiServiceRouter,
    path: &str,
    content_type: &str,
    body: Vec<u8>,
) -> Call {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("{ENDPOINT}{path}"))
        .header("authorization", AUTHORIZATION)
        .header("host", "bedrock-runtime.us-east-1.amazonaws.com")
        .header("content-type", content_type)
        .body(bytes::Bytes::from(body))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Call {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// `modelId` as it travels in the URI: a single `@httpLabel` segment, so the `:` of a
/// version-qualified id is percent-encoded.
fn encoded(model_id: &str) -> String {
    model_id.replace(':', "%3A")
}

/// One request-stream frame carrying `event`, framed the way an SDK's own encoder frames
/// a `chunk`: the modelled payload is a structure whose only member is the blob `bytes`,
/// and the session event document is inside it.
fn chunk_frame(event: Value) -> Vec<u8> {
    let document = serde_json::to_vec(&json!({ "event": event })).expect("a serializable event");
    let payload = serde_json::to_vec(&json!({
        "bytes": base64::engine::general_purpose::STANDARD.encode(document),
    }))
    .expect("a serializable payload");
    frame_named("chunk", payload)
}

/// One request-stream frame named `event_type` and carrying `payload` verbatim, for a row
/// about a frame the session protocol cannot read.
fn frame_named(event_type: &str, payload: Vec<u8>) -> Vec<u8> {
    let message = Message::new(payload)
        .add_header(Header::new(
            ":message-type",
            HeaderValue::String("event".into()),
        ))
        .add_header(Header::new(
            ":event-type",
            HeaderValue::String(event_type.to_string().into()),
        ))
        .add_header(Header::new(
            ":content-type",
            HeaderValue::String("application/json".into()),
        ));
    let mut frame = Vec::new();
    write_message_to(&message, &mut frame).expect("a writable frame");
    frame
}

/// The request body of a session: its events, in arrival order.
fn request_stream(events: Vec<Value>) -> Vec<u8> {
    events.into_iter().flat_map(chunk_frame).collect()
}

/// One decoded response frame.
#[derive(Debug, Clone)]
struct Frame {
    /// `:message-type`: `event` for a chunk, `exception` for an in-band error.
    message_type: String,
    /// `:event-type` for an event frame, `:exception-type` for an exception frame.
    name: String,
    /// The frame's JSON payload.
    payload: Value,
}

/// Decode a response body into its frames, asserting the headers an SDK decoder reads.
fn decode_frames(case: &str, body: &[u8]) -> Vec<Frame> {
    let mut buffer = bytes::Bytes::copy_from_slice(body);
    let mut frames = Vec::new();
    while !buffer.is_empty() {
        let message = read_message_from(&mut buffer).unwrap_or_else(|error| {
            panic!("case {case:?}: the body must decode as event-stream frames: {error}")
        });
        let header = |name: &str| {
            message
                .headers()
                .iter()
                .find(|header| header.name().as_str() == name)
                .map(|header| match header.value() {
                    HeaderValue::String(value) => value.as_str().to_string(),
                    other => format!("{other:?}"),
                })
        };
        let message_type = header(":message-type").unwrap_or_else(|| {
            panic!("case {case:?}: a response frame named no :message-type")
        });
        let name = match message_type.as_str() {
            "exception" => header(":exception-type"),
            _ => header(":event-type"),
        }
        .unwrap_or_else(|| panic!("case {case:?}: a {message_type} frame named no type"));
        assert_eq!(
            header(":content-type").as_deref(),
            Some("application/json"),
            "case {case:?}: the {name} payload is JSON, got {:?}",
            header(":content-type")
        );
        let payload: Value = serde_json::from_slice(message.payload()).unwrap_or_else(|error| {
            panic!("case {case:?}: the {name} payload must be JSON: {error}")
        });
        frames.push(Frame {
            message_type,
            name,
            payload,
        });
    }
    frames
}

/// The session events a response's `chunk` frames carry, each as `(name, body)`.
fn session_events(case: &str, frames: &[Frame]) -> Vec<(String, Value)> {
    let mut events = Vec::new();
    for frame in frames.iter().filter(|frame| frame.message_type == "event") {
        assert_eq!(
            frame.name, "chunk",
            "case {case:?}: the only event member of the output union is chunk, got {}",
            frame.name
        );
        let encoded = frame.payload["bytes"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a chunk carries no bytes: {}", frame.payload));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap_or_else(|error| panic!("case {case:?}: a chunk's bytes are not base64: {error}"));
        let document: Value = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!("case {case:?}: a chunk's bytes are not a JSON document: {error}")
        });
        let event = document
            .get("event")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("case {case:?}: a chunk names no event: {document}"))
            .clone();
        assert_eq!(
            event.len(),
            1,
            "case {case:?}: one chunk carries one event, got {document}"
        );
        let (name, body) = event.into_iter().next().expect("one event");
        events.push((name, body));
    }
    events
}

/// The events a session opens with.
fn opening(prompt: &str) -> Vec<Value> {
    vec![
        json!({"sessionStart": {"inferenceConfiguration": {
            "maxTokens": 1024, "topP": 0.9, "temperature": 0.7,
        }}}),
        json!({"promptStart": {
            "promptName": prompt,
            "textOutputConfiguration": {"mediaType": "text/plain"},
        }}),
    ]
}

/// One TEXT input turn: the content opens, carries `text`, and closes.
fn text_turn(prompt: &str, content: &str, text: &str) -> Vec<Value> {
    vec![
        json!({"contentStart": {
            "promptName": prompt,
            "contentName": content,
            "type": "TEXT",
            "interactive": true,
            "role": "USER",
            "textInputConfiguration": {"mediaType": "text/plain"},
        }}),
        json!({"textInput": {"promptName": prompt, "contentName": content, "content": text}}),
        json!({"contentEnd": {"promptName": prompt, "contentName": content}}),
    ]
}

/// One AUDIO input turn, its chunks carried as the base64 the protocol sends audio as.
fn audio_turn(prompt: &str, content: &str, samples: usize) -> Vec<Value> {
    let audio = base64::engine::general_purpose::STANDARD.encode(vec![0u8; samples]);
    vec![
        json!({"contentStart": {
            "promptName": prompt,
            "contentName": content,
            "type": "AUDIO",
            "interactive": true,
            "role": "USER",
            "audioInputConfiguration": {
                "mediaType": "audio/lpcm",
                "sampleRateHertz": 16_000,
                "sampleSizeBits": 16,
                "channelCount": 1,
                "audioType": "SPEECH",
                "encoding": "base64",
            },
        }}),
        json!({"audioInput": {"promptName": prompt, "contentName": content, "content": audio}}),
        json!({"contentEnd": {"promptName": prompt, "contentName": content}}),
    ]
}

/// The events one answered turn arrives as, in order. Source: the session protocol this
/// service serves (`state::bidirectional_session`).
const TURN_EVENTS: [&str; 6] = [
    "completionStart",
    "contentStart",
    "textOutput",
    "contentEnd",
    "usageEvent",
    "completionEnd",
];

/// One session the rule below is stated over.
struct SessionRow {
    case: &'static str,
    /// The prompts the session opens, each with the input turns it carries.
    events: Vec<Value>,
    /// The prompt name every answered turn of the session names.
    prompts: Vec<&'static str>,
    /// How many turns the session asks the model to answer.
    turns: usize,
}

fn session_rows() -> Vec<SessionRow> {
    let mut rows = Vec::new();

    let mut one = opening("prompt-1");
    one.extend(text_turn("prompt-1", "content-1", "Hello."));
    one.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
    one.push(json!({"sessionEnd": {}}));
    rows.push(SessionRow {
        case: "one text turn",
        events: one,
        prompts: vec!["prompt-1"],
        turns: 1,
    });

    let mut two = opening("prompt-1");
    two.extend(text_turn("prompt-1", "content-1", "Name one planet."));
    two.extend(text_turn("prompt-1", "content-2", "And one moon?"));
    two.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
    two.push(json!({"sessionEnd": {}}));
    rows.push(SessionRow {
        case: "two text turns in one prompt",
        events: two,
        prompts: vec!["prompt-1", "prompt-1"],
        turns: 2,
    });

    let mut spoken = opening("prompt-1");
    spoken.extend(text_turn("prompt-1", "content-1", "Übersetze: 木星 — richtig?"));
    spoken.extend(audio_turn("prompt-1", "content-2", 1_024));
    spoken.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
    spoken.push(json!({"sessionEnd": {}}));
    rows.push(SessionRow {
        case: "a text turn and a spoken turn",
        events: spoken,
        prompts: vec!["prompt-1", "prompt-1"],
        turns: 2,
    });

    let mut prompts = opening("prompt-1");
    prompts.extend(text_turn("prompt-1", "content-1", "First prompt."));
    prompts.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
    prompts.extend(opening("prompt-2").into_iter().skip(1));
    prompts.extend(text_turn("prompt-2", "content-1", "Second prompt, same content name."));
    prompts.push(json!({"promptEnd": {"promptName": "prompt-2"}}));
    prompts.push(json!({"sessionEnd": {}}));
    rows.push(SessionRow {
        case: "two prompts in one session",
        events: prompts,
        prompts: vec!["prompt-1", "prompt-2"],
        turns: 2,
    });

    let mut long = opening("prompt-1");
    long.extend(text_turn("prompt-1", "content-1", &"word ".repeat(400)));
    long.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
    long.push(json!({"sessionEnd": {}}));
    rows.push(SessionRow {
        case: "one turn carrying a long prompt",
        events: long,
        prompts: vec!["prompt-1"],
        turns: 1,
    });

    rows
}

/// RULE: a session whose events arrive in order is answered `200` with
/// `content-type: application/vnd.amazon.eventstream`, and each input content that
/// CLOSES is answered with one completion on the response stream — its events in the
/// order the session protocol documents them, naming the prompt the request named, and
/// carrying a usage report whose running totals only grow.
#[tokio::test]
async fn a_well_ordered_session_answers_every_closed_input_turn() {
    let (router, _engine) = emulator();
    let model_id = bidirectional_models()
        .into_iter()
        .next()
        .expect("a bidirectional model");

    for row in session_rows() {
        let case = format!("{} / {model_id}", row.case);
        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            request_stream(row.events),
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: expected the session to be served, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        assert_eq!(
            call.media_type(),
            EVENT_STREAM,
            "case {case:?}: a served session is an event stream, got {:?}",
            call.media_type()
        );

        let frames = decode_frames(&case, &call.body);
        assert!(
            frames.iter().all(|frame| frame.message_type == "event"),
            "case {case:?}: a session in order carries no exception frame, got {:?}",
            frames
                .iter()
                .map(|frame| (frame.message_type.clone(), frame.name.clone()))
                .collect::<Vec<_>>()
        );
        let events = session_events(&case, &frames);
        let names: Vec<&str> = events.iter().map(|(name, _)| name.as_str()).collect();
        let expected: Vec<&str> = TURN_EVENTS
            .iter()
            .cycle()
            .take(TURN_EVENTS.len() * row.turns)
            .copied()
            .collect();
        assert_eq!(
            names, expected,
            "case {case:?}: expected {} turn(s) of {TURN_EVENTS:?}, got {names:?}",
            row.turns
        );

        // Every event of one completion names that completion, and the session it
        // belongs to, under one pair of ids.
        for (name, body) in &events {
            assert!(
                body["sessionId"].as_str().is_some_and(|id| !id.is_empty()),
                "case {case:?}: the {name} event names no session, got {body}"
            );
            assert!(
                body["completionId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty()),
                "case {case:?}: the {name} event names no completion, got {body}"
            );
        }

        // The text a turn answers with is the generation stage's, which says that no
        // model ran and names the model that was invoked. Nothing of the request is
        // echoed back as if generated.
        for (_, body) in events.iter().filter(|(name, _)| name == "textOutput") {
            let content = body["content"].as_str().unwrap_or_default();
            assert!(
                content.starts_with(state::EMULATED_COMPLETION_FLOOR)
                    && content.contains(&model_id),
                "case {case:?}: expected the generated notice naming {model_id}, got \
                 {content:?}"
            );
            assert_eq!(
                body["role"].as_str(),
                Some("ASSISTANT"),
                "case {case:?}: the model answers as the assistant, got {body}"
            );
        }

        // One usage report per answered turn: it names the prompt the REQUEST named,
        // and its running totals never fall.
        let usage: Vec<&Value> = events
            .iter()
            .filter(|(name, _)| name == "usageEvent")
            .map(|(_, body)| body)
            .collect();
        assert_eq!(
            usage.len(),
            row.turns,
            "case {case:?}: expected one usage report per turn, got {}",
            usage.len()
        );
        let prompts: Vec<&str> = usage
            .iter()
            .map(|body| body["promptName"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            prompts, row.prompts,
            "case {case:?}: expected the usage reports to name {:?}, got {prompts:?}",
            row.prompts
        );
        let mut previous = 0_i64;
        for body in &usage {
            let total = body["totalTokens"].as_i64().unwrap_or_default();
            let input = body["totalInputTokens"].as_i64().unwrap_or_default();
            let output = body["totalOutputTokens"].as_i64().unwrap_or_default();
            assert!(
                total >= previous && total == input + output && output > 0,
                "case {case:?}: expected a running total at or above {previous} that is \
                 its own two halves, got {body}"
            );
            previous = total;
        }
    }
}

/// RULE: a served session is recorded in the service's inference log under the API that
/// served it, with the token counts it actually counted — the same record every other
/// inference surface of this service writes.
#[tokio::test]
async fn a_served_session_is_recorded_in_the_inference_log() {
    let (router, engine) = emulator();
    let models = bidirectional_models();

    for model_id in &models {
        let mut events = opening("prompt-1");
        events.extend(text_turn("prompt-1", "content-1", "Hello."));
        events.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
        events.push(json!({"sessionEnd": {}}));
        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(model_id)),
            EVENT_STREAM,
            request_stream(events),
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {model_id:?}: expected the session to be served, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
    }

    let store = state::service_state(&*engine).expect("the service state store");
    let logged: Vec<state::InvocationLogEntry> =
        store.lock().invocations.iter().cloned().collect();
    let served: Vec<&state::InvocationLogEntry> = logged
        .iter()
        .filter(|entry| entry.kind == state::InvokeKind::Bidirectional)
        .collect();
    assert_eq!(
        served.len(),
        models.len(),
        "expected one record per served session, got {served:?}"
    );
    for (entry, model_id) in served.iter().zip(models.iter()) {
        assert_eq!(
            &entry.model_id, model_id,
            "case {model_id:?}: a record names the model served, got {entry:?}"
        );
        assert!(
            entry.input_tokens > 0 && entry.output_tokens > 0,
            "case {model_id:?}: a record carries the counts actually served, got {entry:?}"
        );
    }
}

/// The first event of a session, for a stream that does not open with `sessionStart`.
fn opens_with() -> Vec<(&'static str, Value)> {
    vec![
        (
            "promptStart",
            json!({"promptStart": {"promptName": "prompt-1"}}),
        ),
        (
            "contentStart",
            json!({"contentStart": {
                "promptName": "prompt-1", "contentName": "content-1", "type": "TEXT",
            }}),
        ),
        (
            "textInput",
            json!({"textInput": {
                "promptName": "prompt-1", "contentName": "content-1", "content": "Hello.",
            }}),
        ),
        (
            "promptEnd",
            json!({"promptEnd": {"promptName": "prompt-1"}}),
        ),
        ("sessionEnd", json!({"sessionEnd": {}})),
    ]
}

/// RULE: nothing of a session can be served before the session is open, so a stream
/// whose FIRST event is not `sessionStart` is answered `200` and then exactly one in-band
/// `validationException` frame stating which event has to open it — and no frame follows
/// it.
#[tokio::test]
async fn a_stream_that_does_not_open_with_session_start_ends_with_one_validation_exception() {
    let (router, _engine) = emulator();
    let model_id = bidirectional_models()
        .into_iter()
        .next()
        .expect("a bidirectional model");

    for (case, first) in opens_with() {
        // The rest of a well-ordered session follows the offending first event, so what
        // the row changes is only which event arrived first.
        let mut events = vec![first];
        events.extend(opening("prompt-1"));
        events.extend(text_turn("prompt-1", "content-1", "Hello."));
        events.push(json!({"sessionEnd": {}}));
        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            request_stream(events),
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: a refusal inside an open stream keeps the status, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let frames = decode_frames(case, &call.body);
        assert_eq!(
            frames.len(),
            1,
            "case {case:?}: expected exactly one frame, got {:?}",
            frames
                .iter()
                .map(|frame| (frame.message_type.clone(), frame.name.clone()))
                .collect::<Vec<_>>()
        );
        let frame = &frames[0];
        assert_eq!(
            (frame.message_type.as_str(), frame.name.as_str()),
            ("exception", "validationException"),
            "case {case:?}: expected an in-band validationException, got {:?}",
            (frame.message_type.clone(), frame.name.clone())
        );
        assert_eq!(
            frame.payload["message"].as_str(),
            Some(state::bidirectional_session::FIRST_EVENT_MUST_BE_SESSION_START),
            "case {case:?}: expected {:?}, got {}",
            state::bidirectional_session::FIRST_EVENT_MUST_BE_SESSION_START,
            frame.payload
        );
    }
}

/// One session that sends input into a content no `contentStart` opened.
struct UnopenedRow {
    case: &'static str,
    /// The events after the session and the prompt are open.
    events: Vec<Value>,
    /// The content name the refusal names.
    content: &'static str,
    /// How many turns the session answered before the refusal.
    turns: usize,
}

fn unopened_rows() -> Vec<UnopenedRow> {
    vec![
        UnopenedRow {
            case: "textInput before its contentStart",
            events: vec![json!({"textInput": {
                "promptName": "prompt-1", "contentName": "content-1", "content": "Hello.",
            }})],
            content: "content-1",
            turns: 0,
        },
        UnopenedRow {
            case: "textInput naming another content than the open one",
            events: {
                let mut events = vec![json!({"contentStart": {
                    "promptName": "prompt-1",
                    "contentName": "content-1",
                    "type": "TEXT",
                    "role": "USER",
                }})];
                events.push(json!({"textInput": {
                    "promptName": "prompt-1", "contentName": "content-9", "content": "Hello.",
                }}));
                events
            },
            content: "content-9",
            turns: 0,
        },
        UnopenedRow {
            case: "audioInput for a content that was never opened",
            events: vec![json!({"audioInput": {
                "promptName": "prompt-1",
                "contentName": "spoken-1",
                "content": base64::engine::general_purpose::STANDARD.encode([0u8; 64]),
            }})],
            content: "spoken-1",
            turns: 0,
        },
        UnopenedRow {
            case: "contentEnd for a content that was never opened",
            events: vec![json!({"contentEnd": {
                "promptName": "prompt-1", "contentName": "content-7",
            }})],
            content: "content-7",
            turns: 0,
        },
        UnopenedRow {
            case: "textInput after the content it names was closed",
            events: {
                let mut events = text_turn("prompt-1", "content-1", "Hello.");
                events.push(json!({"textInput": {
                    "promptName": "prompt-1", "contentName": "content-1", "content": "Again.",
                }}));
                events
            },
            content: "content-1",
            turns: 1,
        },
    ]
}

/// RULE: input only ever reaches a content a `contentStart` opened, so input naming a
/// content that is not open ends the session with one in-band `validationException`
/// naming THAT content, after the turns the events before it asked for and with no frame
/// after it.
#[tokio::test]
async fn input_for_a_content_that_is_not_open_ends_the_session_naming_that_content() {
    let (router, _engine) = emulator();
    let model_id = bidirectional_models()
        .into_iter()
        .next()
        .expect("a bidirectional model");

    for row in unopened_rows() {
        let case = row.case;
        let mut events = opening("prompt-1");
        events.extend(row.events);
        // A client goes on sending after the event that broke the session; nothing of
        // what follows is served.
        events.extend(text_turn("prompt-1", "content-late", "Still there?"));
        events.push(json!({"sessionEnd": {}}));
        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            request_stream(events),
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: a refusal inside an open stream keeps the status, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let frames = decode_frames(case, &call.body);
        let exceptions: Vec<&Frame> = frames
            .iter()
            .filter(|frame| frame.message_type == "exception")
            .collect();
        assert_eq!(
            exceptions.len(),
            1,
            "case {case:?}: expected exactly one exception frame, got {:?}",
            frames
                .iter()
                .map(|frame| (frame.message_type.clone(), frame.name.clone()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            frames.last().map(|frame| frame.message_type.as_str()),
            Some("exception"),
            "case {case:?}: nothing follows the refusal, got {:?}",
            frames
                .iter()
                .map(|frame| (frame.message_type.clone(), frame.name.clone()))
                .collect::<Vec<_>>()
        );
        let exception = exceptions[0];
        assert_eq!(
            exception.name, "validationException",
            "case {case:?}: expected a validationException, got {}",
            exception.name
        );
        let message = exception.payload["message"].as_str().unwrap_or_default();
        let clause = format!(
            "Error(s):\nError 1 : No open content found for content name: {}",
            row.content
        );
        // The id the session was answered under is a per-run value, so the assertion is
        // on the envelope and the clause, not on that id.
        assert!(
            message.starts_with("RequestId=") && message.ends_with(&clause),
            "case {case:?}: expected the refusal to end with {clause:?} behind its \
             RequestId, got {message:?}"
        );
        // The turns the events BEFORE the refusal asked for are still answered: the
        // refusal ends the session, it does not undo what it served.
        let events = session_events(case, &frames);
        assert_eq!(
            events.len(),
            TURN_EVENTS.len() * row.turns,
            "case {case:?}: expected {} answered turn(s) before the refusal, got {:?}",
            row.turns,
            events
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>()
        );
    }
}

/// One request this action refuses before the stream opens.
struct RefusedRequest {
    case: &'static str,
    model_id: String,
    /// The request body, which is a well-ordered session unless the row is about the
    /// body itself.
    body: Vec<u8>,
    status: u16,
    code: &'static str,
    /// The sentence the refusal states, where the rule fixes one.
    message: Option<&'static str>,
}

/// RULE: a refusal of the REQUEST — rather than of the session inside it — is answered
/// before the stream opens, as the operation's own modelled error in this service's JSON
/// envelope.
#[tokio::test]
async fn a_request_this_action_cannot_serve_is_refused_before_the_stream_opens() {
    let (router, _engine) = emulator();

    let mut events = opening("prompt-1");
    events.extend(text_turn("prompt-1", "content-1", "Hello."));
    events.push(json!({"sessionEnd": {}}));
    let session = request_stream(events);
    let invoke_sentence = state::model_surface::INVOKE_UNSUPPORTED_MODEL_MESSAGE;

    let rows = vec![
        RefusedRequest {
            case: "a text model, which no duplex session is carried against",
            model_id: "amazon.nova-lite-v1:0".to_string(),
            body: session.clone(),
            status: 400,
            code: "ValidationException",
            message: Some(invoke_sentence),
        },
        RefusedRequest {
            case: "an embedding model",
            model_id: "amazon.titan-embed-text-v2:0".to_string(),
            body: session.clone(),
            status: 400,
            code: "ValidationException",
            message: Some(invoke_sentence),
        },
        RefusedRequest {
            case: "a modelId past its modelled length",
            model_id: "a".repeat(2_049),
            body: session.clone(),
            status: 400,
            code: "ValidationException",
            message: None,
        },
        RefusedRequest {
            case: "a body that is not an event stream at all",
            model_id: bidirectional_models()
                .into_iter()
                .next()
                .expect("a bidirectional model"),
            body: b"{\"event\":{\"sessionStart\":{}}}".to_vec(),
            status: 400,
            code: "ValidationException",
            message: None,
        },
    ];

    for row in rows {
        let RefusedRequest {
            case,
            model_id,
            body,
            status,
            code,
            message,
        } = row;
        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            body,
        )
        .await;
        assert_eq!(
            call.status, status,
            "case {case:?}: expected {status}, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        assert_eq!(
            call.error_code(),
            code,
            "case {case:?}: expected {code}, got {:?}",
            call.error_code()
        );
        assert!(
            call.media_type().starts_with("application/json"),
            "case {case:?}: a refusal decided before the stream opens is JSON, got {:?}",
            call.media_type()
        );
        if let Some(message) = message {
            assert_eq!(
                call.json()["message"].as_str(),
                Some(message),
                "case {case:?}: expected {message:?}, got {}",
                call.json()
            );
        }
    }
}

/// RULE: a model an action does not serve is refused in the sentence that action's own API
/// FAMILY words the class in — the invoke family states that the model ID given is not
/// supported, the Converse family states that the action does not support the model and
/// names the kind of model to retry with — so a client reading the message learns which
/// surface it is on.
#[tokio::test]
async fn each_action_family_words_a_model_it_does_not_serve_in_its_own_sentence() {
    let (router, _engine) = emulator();

    let conversation = json!({"messages": [{"role": "user", "content": [{"text": "hi"}]}]});
    let native = json!({"messages": [{"role": "user", "content": [{"text": "hi"}]}]});
    let invoke_sentence = state::model_surface::INVOKE_UNSUPPORTED_MODEL_MESSAGE;
    let converse_sentence = state::CONVERSE_UNSUPPORTED_MODEL_MESSAGE;

    // The two sentences are not one sentence: a client that branches on the message
    // reads a different one from each family.
    assert_ne!(
        invoke_sentence, converse_sentence,
        "the two families word the class differently"
    );
    assert_eq!(
        invoke_sentence, "The provided model ID is not supported. Try again with valid model ID.",
        "expected the sentence the invoke family states, got {invoke_sentence:?}"
    );

    // (case, route, body, the sentence that family states)
    let surfaces: [(&str, &str, &Value, &str); 4] = [
        ("Converse", "converse", &conversation, converse_sentence),
        (
            "ConverseStream",
            "converse-stream",
            &conversation,
            converse_sentence,
        ),
        ("InvokeModel", "invoke", &native, invoke_sentence),
        (
            "InvokeModelWithResponseStream",
            "invoke-with-response-stream",
            &native,
            invoke_sentence,
        ),
    ];

    for model_id in bidirectional_models() {
        for (action, route, body, sentence) in surfaces {
            let case = format!("{action} / {model_id}");
            let call = send(
                &router,
                &format!("/model/{}/{route}", encoded(&model_id)),
                "application/json",
                serde_json::to_vec(body).expect("a serializable body"),
            )
            .await;
            assert_eq!(
                call.status,
                400,
                "case {case:?}: expected the action to refuse the model, got {} / {}",
                call.status,
                String::from_utf8_lossy(&call.body)
            );
            assert_eq!(
                call.error_code(),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {:?}",
                call.error_code()
            );
            assert_eq!(
                call.json()["message"].as_str(),
                Some(sentence),
                "case {case:?}: expected {sentence:?}, got {}",
                call.json()
            );
        }
    }
}

/// One request-stream frame the session protocol cannot read as an event.
struct UnreadableFrame {
    case: &'static str,
    /// The frame, written byte for byte rather than through the encoder, so the row can
    /// carry a payload no encoder would produce.
    frame: Vec<u8>,
}

fn unreadable_frames() -> Vec<UnreadableFrame> {
    let event = serde_json::to_vec(&json!({"event": {"sessionEnd": {}}})).expect("an event");
    vec![
        UnreadableFrame {
            case: "a chunk payload that is not JSON",
            frame: frame_named("chunk", b"not json".to_vec()),
        },
        UnreadableFrame {
            case: "a chunk payload without the modelled bytes member",
            frame: frame_named("chunk", event.clone()),
        },
        UnreadableFrame {
            case: "a bytes member that is not base64",
            frame: frame_named("chunk", br#"{"bytes":"not base64 $$"}"#.to_vec()),
        },
        UnreadableFrame {
            case: "bytes that are not a JSON document",
            frame: frame_named(
                "chunk",
                serde_json::to_vec(&json!({
                    "bytes": base64::engine::general_purpose::STANDARD.encode("not json"),
                }))
                .expect("a serializable payload"),
            ),
        },
        UnreadableFrame {
            case: "a document that names no event",
            frame: chunk_frame_of(&json!({"sessionEnd": {}})),
        },
        UnreadableFrame {
            case: "a document naming two events at once",
            frame: chunk_frame_of(&json!({"event": {"sessionEnd": {}, "promptEnd": {}}})),
        },
        UnreadableFrame {
            case: "a frame that is not the chunk member",
            frame: frame_named(
                "sessionStart",
                serde_json::to_vec(&json!({
                    "bytes": base64::engine::general_purpose::STANDARD.encode(&event),
                }))
                .expect("a serializable payload"),
            ),
        },
    ]
}

/// One `chunk` frame whose `bytes` carry `document` verbatim, for a row about a document
/// the protocol cannot read.
fn chunk_frame_of(document: &Value) -> Vec<u8> {
    let bytes = serde_json::to_vec(document).expect("a serializable document");
    frame_named(
        "chunk",
        serde_json::to_vec(&json!({
            "bytes": base64::engine::general_purpose::STANDARD.encode(bytes),
        }))
        .expect("a serializable payload"),
    )
}

/// RULE: the request stream carries one modelled member and one event per frame, so a
/// frame that is not a readable event of the session protocol ends the session with one
/// in-band `validationException` — after the turns the frames before it asked for, and
/// with nothing after it.
#[tokio::test]
async fn a_frame_the_session_protocol_cannot_read_ends_the_session_in_band() {
    let (router, _engine) = emulator();
    let model_id = bidirectional_models()
        .into_iter()
        .next()
        .expect("a bidirectional model");

    for row in unreadable_frames() {
        let case = row.case;
        // One answered turn comes first, so the row also shows that the refusal ends the
        // session where it arrived rather than discarding what was served.
        let mut events = opening("prompt-1");
        events.extend(text_turn("prompt-1", "content-1", "Hello."));
        let mut body = request_stream(events);
        body.extend_from_slice(&row.frame);
        body.extend_from_slice(&request_stream(vec![json!({"sessionEnd": {}})]));

        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            body,
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: a refusal inside an open stream keeps the status, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let frames = decode_frames(case, &call.body);
        let exceptions: Vec<&Frame> = frames
            .iter()
            .filter(|frame| frame.message_type == "exception")
            .collect();
        assert_eq!(
            exceptions.len(),
            1,
            "case {case:?}: expected exactly one exception frame, got {:?}",
            frames
                .iter()
                .map(|frame| (frame.message_type.clone(), frame.name.clone()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            frames.last().map(|frame| frame.message_type.as_str()),
            Some("exception"),
            "case {case:?}: nothing follows the refusal"
        );
        let exception = exceptions[0];
        assert_eq!(
            exception.name, "validationException",
            "case {case:?}: expected a validationException, got {}",
            exception.name
        );
        let message = exception.payload["message"].as_str().unwrap_or_default();
        assert!(
            message.starts_with("RequestId=") && message.contains("Error 1 : Unreadable event:"),
            "case {case:?}: expected the refusal to name the unreadable event behind its \
             RequestId, got {message:?}"
        );
        assert_eq!(
            session_events(case, &frames).len(),
            TURN_EVENTS.len(),
            "case {case:?}: expected the one turn served before the refusal to be kept"
        );
    }
}

/// RULE: the generation budget a session declares in its `sessionStart` bounds every turn
/// it goes on to answer, exactly as `inferenceConfig.maxTokens` bounds a turn of the unary
/// surfaces — a budget is a ceiling on what is generated, not a target.
#[tokio::test]
async fn the_generation_budget_the_session_declares_bounds_every_turn_it_answers() {
    let (router, _engine) = emulator();
    let model_id = bidirectional_models()
        .into_iter()
        .next()
        .expect("a bidirectional model");

    // The rows differ along the budget: at a ceiling of its own, and with none declared
    // at all, which is what leaves the completion itself the only bound.
    let rows: [(&str, Option<u32>); 5] = [
        ("a budget of three tokens", Some(3)),
        ("a budget of eight tokens", Some(8)),
        ("a budget of twenty tokens", Some(20)),
        ("a budget far above the completion", Some(4_096)),
        ("no budget at all", None),
    ];

    let mut texts: Vec<(&str, String)> = Vec::new();
    for (case, max_tokens) in rows {
        let configuration = match max_tokens {
            Some(max_tokens) => json!({"maxTokens": max_tokens, "topP": 0.9}),
            None => json!({"topP": 0.9}),
        };
        let mut events = vec![
            json!({"sessionStart": {"inferenceConfiguration": configuration}}),
            json!({"promptStart": {"promptName": "prompt-1"}}),
        ];
        events.extend(text_turn("prompt-1", "content-1", "Explain idempotency."));
        events.push(json!({"promptEnd": {"promptName": "prompt-1"}}));
        events.push(json!({"sessionEnd": {}}));

        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            request_stream(events),
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: expected the session to be served, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let frames = decode_frames(case, &call.body);
        let events = session_events(case, &frames);
        let text = events
            .iter()
            .find(|(name, _)| name == "textOutput")
            .map(|(_, body)| body["content"].as_str().unwrap_or_default().to_string())
            .unwrap_or_else(|| panic!("case {case:?}: the turn carried no textOutput"));
        if let Some(max_tokens) = max_tokens {
            let counted = state::count_text_tokens(&text);
            assert!(
                counted <= max_tokens,
                "case {case:?}: expected at most {max_tokens} generated token(s), got \
                 {counted} in {text:?}"
            );
        }
        // Whatever the budget, the turn still says that no model ran.
        assert!(
            !text.is_empty(),
            "case {case:?}: expected the turn to carry its text, got {text:?}"
        );
        texts.push((case, text));
    }

    // A budget is a ceiling, so a tighter one cannot answer with MORE than a looser one,
    // and the tightest row answers with strictly less than the unbounded one.
    for pair in texts.windows(2) {
        let [(tighter, shorter), (looser, longer)] = [&pair[0], &pair[1]];
        assert!(
            state::count_text_tokens(shorter) <= state::count_text_tokens(longer),
            "case {tighter:?} vs {looser:?}: a tighter budget cannot answer with more, got \
             {shorter:?} and {longer:?}"
        );
    }
    let (tightest, shortest) = &texts[0];
    let (unbounded, whole) = &texts[texts.len() - 1];
    assert!(
        state::count_text_tokens(shortest) < state::count_text_tokens(whole),
        "case {tightest:?} vs {unbounded:?}: expected the tight budget to cut the \
         completion, got {shortest:?} and {whole:?}"
    );
}

/// RULE: a content is nested inside its prompt, so a prompt whose content the client has
/// not closed cannot end — that is an ordering violation and earns the in-band refusal
/// naming the content still open — while a session that ENDS abandons whatever was left
/// open under it, because ending a session is the client stopping, not an error.
#[tokio::test]
async fn an_open_content_blocks_its_prompt_from_ending_and_is_abandoned_by_a_session_end() {
    let (router, _engine) = emulator();
    let model_id = bidirectional_models()
        .into_iter()
        .next()
        .expect("a bidirectional model");

    // (case, the event that closes the session level, whether it is refused)
    let rows: [(&str, Value, bool); 2] = [
        (
            "promptEnd while a content it holds is open",
            json!({"promptEnd": {"promptName": "prompt-1"}}),
            true,
        ),
        (
            "sessionEnd while a content is open",
            json!({"sessionEnd": {}}),
            false,
        ),
    ];

    for (case, closing, refused) in rows {
        // The content opens and carries input, and no `contentEnd` closes it.
        let mut events = opening("prompt-1");
        events.push(json!({"contentStart": {
            "promptName": "prompt-1",
            "contentName": "content-1",
            "type": "TEXT",
            "role": "USER",
        }}));
        events.push(json!({"textInput": {
            "promptName": "prompt-1", "contentName": "content-1", "content": "Half a turn.",
        }}));
        events.push(closing);

        let call = send(
            &router,
            &format!("/model/{}/{ROUTE}", encoded(&model_id)),
            EVENT_STREAM,
            request_stream(events),
        )
        .await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: the stream is open, so the status stays, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let frames = decode_frames(case, &call.body);
        let exceptions: Vec<&Frame> = frames
            .iter()
            .filter(|frame| frame.message_type == "exception")
            .collect();
        // Either way no turn is answered: the content never closed.
        assert!(
            session_events(case, &frames).is_empty(),
            "case {case:?}: expected no turn for a content that never closed, got {:?}",
            session_events(case, &frames)
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>()
        );
        if refused {
            assert_eq!(
                exceptions.len(),
                1,
                "case {case:?}: expected one in-band refusal, got {:?}",
                frames
                    .iter()
                    .map(|frame| (frame.message_type.clone(), frame.name.clone()))
                    .collect::<Vec<_>>()
            );
            let message = exceptions[0].payload["message"].as_str().unwrap_or_default();
            assert!(
                message.starts_with("RequestId=")
                    && message.ends_with("Error 1 : Content is still open for content name: content-1"),
                "case {case:?}: expected the refusal to name the content still open, got \
                 {message:?}"
            );
        } else {
            assert!(
                exceptions.is_empty(),
                "case {case:?}: ending a session is not an error, got {:?}",
                exceptions
                    .iter()
                    .map(|frame| frame.payload.clone())
                    .collect::<Vec<_>>()
            );
        }
    }
}
