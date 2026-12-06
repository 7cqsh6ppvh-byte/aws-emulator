// SPDX-License-Identifier: CC0-1.0

//! The SPOKEN turn of a Lex V2 conversation, across the services that own its
//! ends: the Lex Models V2 control plane holds the bot locale and the Amazon
//! Polly VOICE it was built with, Amazon Polly speaks the answer, Lambda runs the
//! code hook the turn invokes, and the Lex Runtime V2 data plane takes the turn.
//!
//! RULE: `responseContentType` decides what the response CARRIES — "if the value
//! begins with `audio/`, Amazon Lex V2 returns speech in the response. Amazon Lex
//! V2 uses Amazon Polly to generate the speech using the configuration that you
//! specified in the responseContentType parameter", and "if the value is
//! `audio/pcm`, the speech returned is `audio/pcm` at 16 KHz in 16-bit,
//! little-endian format"
//! (`smithy_query(query="doc",shape="RecognizeUtteranceRequest",member="responseContentType")`).
//! The voice is the LOCALE's, "the Amazon Polly voice Amazon Lex uses for voice
//! interaction with the user" (`DescribeBotLocale$voiceSettings`), so a locale
//! built with no voice settings cannot answer in speech at all and is refused
//! before the turn is taken. What the request carried and what the answer is to
//! carry are independent: the code-hook event reports the `inputMode` of the
//! REQUEST and the `responseContentType` the CALLER asked for, whichever each is.
//!
//! Only these services together can show it: the voice is a record of the control
//! plane, the speech is Amazon Polly's own synthesis, the event is the runtime's,
//! and the function's run is Lambda's. What the runtime decides on its own — what
//! is heard in an audio payload, and the refusal a voiceless locale owes — is
//! pinned in that crate's `speech_turn` suite.
//!
//! The rows span what the rule generalises over: the input mode of the request
//! (text and speech), every audio format the member accepts (mpeg, ogg, pcm and
//! the wildcard that "defaults to mpeg") beside the text value, and a locale with
//! a voice against one without.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_polly_parrot_v1::ops::synthesize_speech as polly;
use smithy_server_runtime::MultiServiceRouter;

use crate::lex_signing_name_routing::{authorization, dispatch, Answer, ROLE_ARN};

/// The CANONICAL spelling of a media type, as the code-hook event reports the
/// content type the caller asked for: the type, then each parameter after a
/// `; ` — the spelling the member that takes one writes every accepted value in.
fn canonical_media_type(value: &str) -> String {
    let mut parts = value.trim().split(';').map(str::trim);
    let mut canonical = parts.next().unwrap_or_default().to_string();
    for parameter in parts.filter(|parameter| !parameter.is_empty()) {
        canonical.push_str("; ");
        canonical.push_str(parameter);
    }
    canonical
}

/// The working copy the locale is authored in.
const DRAFT: &str = "DRAFT";

/// The locale the bot is built in.
const LOCALE: &str = "en_US";

/// The intent the rows reach, its slot and the slot type whose values fill it.
const INTENT: &str = "OrderShake";
const SLOT: &str = "Flavor";
/// The values the slot type declares (`SlotTypeValue$sampleValue`).
const FLAVORS: [&str; 3] = ["chocolate", "vanilla", "strawberry"];
/// The sample utterance naming the slot, as a bot author writes it, and the
/// value the spoken row says.
const SLOT_UTTERANCE: &str = "i would like a {Flavor} shake";
const SPOKEN_FLAVOR: &str = "strawberry";

/// The Amazon Polly voice the voiced locale is built with
/// (`VoiceSettings$voiceId`).
const VOICE_ID: &str = "Joanna";

/// The `requestContentType` of a TEXT utterance, and of a spoken one — the
/// member's own "Text format — text/plain; charset=utf-8" and its `audio/lpcm`
/// spelling, whose parameters give the layout of the samples.
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";
const PCM_REQUEST_CONTENT_TYPE: &str =
    "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false";
/// The rate [`PCM_REQUEST_CONTENT_TYPE`] declares.
const PCM_REQUEST_RATE: u32 = 8000;

/// The `responseContentType` value that is not speech.
const TEXT_CONTENT_TYPE: &str = "text/plain;charset=utf-8";

/// How Amazon Lex V2 refuses a spoken answer from a locale built with no voice
/// settings: the whole sentence is fixed text.
const SPEECH_WITHOUT_VOICE: &str =
    "Invalid Request: Speech output is not supported without voice settings";

/// The version of the request-response the alias asks the function to be invoked
/// with (`LambdaCodeHook$codeHookInterfaceVersion`).
const CODE_HOOK_INTERFACE_VERSION: &str = "1.0";

/// How long a wait for something another service's CLOCK owes keeps looking, and
/// how often it looks again. Generous: every transition waited for here is due in
/// well under a second, and each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The code hook the turn invokes: it answers from the EVENT alone, writing what
/// the turn was handed into the one message it returns, so what a row asserts is
/// what the runtime built for it.
const HANDLER_SOURCE: &str = r#"
import json


def handler(event, context):
    heard = event["transcriptions"][0]
    slots = heard.get("resolvedSlots") or {}
    report = json.dumps({
        "inputMode": event["inputMode"],
        "responseContentType": event["responseContentType"],
        "inputTranscript": event["inputTranscript"],
        "transcription": heard["transcription"],
        "resolvedSlots": {
            name: slot["value"]["originalValue"] for name, slot in slots.items()
        },
    })
    intent = event["sessionState"]["intent"]
    return {
        "sessionState": {
            "dialogAction": {"type": "Close"},
            "intent": {"name": intent["name"], "state": "Fulfilled"},
        },
        "messages": [{"contentType": "PlainText", "content": report}],
    }
"#;

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it
/// for the binary: both Lex V2 planes, Amazon Polly, Lambda, and the IAM and
/// CloudFormation the shared function-deploying helper drives.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite signs nothing: the `Authorization` header carries only the
    // credential scope, which is where a service reads the Region from.
    router.set_request_authentication(false);
    router
}

/// One Lex call that must be served, with the body it answered.
async fn lex_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &str,
    expected: u16,
) -> Value {
    let answer: Answer = dispatch(router, method, path, body).await;
    assert_eq!(
        answer.status, expected,
        "setup {case}: expected HTTP {expected}, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    answer.body
}

/// What one `RecognizeUtterance` answered: its status, the content type it
/// reports, the input mode of the turn, and the bytes of its `audioStream`
/// payload.
struct Spoken {
    status: u16,
    content_type: String,
    input_mode: String,
    audio: Vec<u8>,
    error_code: String,
    error_message: String,
}

/// Dispatch one `RecognizeUtterance` through the whole router: the utterance
/// travels as the request PAYLOAD under the content type it declares, and the
/// answer's own payload is read as bytes rather than as JSON, because a spoken
/// answer is not JSON at all.
async fn recognize_utterance(
    router: &MultiServiceRouter,
    path: &str,
    payload: Bytes,
    request_content_type: &str,
    response_content_type: Option<&str>,
) -> Spoken {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("https://emulator.local{path}/utterance"))
        .header("host", "emulator.local")
        .header("content-type", request_content_type)
        .header("authorization", authorization());
    if let Some(response_content_type) = response_content_type {
        request = request.header("response-content-type", response_content_type);
    }
    let response = router
        .dispatch(request.body(payload).expect("build the request"))
        .await;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let content_type = header("content-type");
    let input_mode = header("x-amz-lex-input-mode");
    let audio = response.body().to_vec();
    // A refusal answers restJson1 JSON, where the shape and the sentence live.
    let refusal = serde_json::from_slice::<Value>(&audio).unwrap_or(Value::Null);
    let error_code = refusal
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let error_message = ["message", "Message"]
        .iter()
        .find_map(|name| refusal.get(*name).and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    Spoken {
        status,
        content_type,
        input_mode,
        audio,
        error_code,
        error_message,
    }
}

/// `words`, spoken as the signed 16-bit little-endian mono samples
/// [`PCM_REQUEST_CONTENT_TYPE`] declares — the audio a voice client sends.
fn spoken_payload(words: &str) -> Bytes {
    let utterance = polly::plan::plan(words, "text", &polly::lexicon::Lexicons::default())
        .expect("the words plan into an utterance");
    let samples = polly::render::render(
        &utterance,
        PCM_REQUEST_RATE,
        polly::render::Timbre::for_gender(Some("Female")),
    );
    Bytes::from(polly::audio::pcm(&samples))
}

/// A bot with one built `en_US` locale — declaring the intent, its slot and the
/// slot type whose values fill it, with both of its code hooks enabled — and an
/// alias naming `lambda_arn` for that locale. `voice` decides whether the locale
/// is built with `voiceSettings`.
struct Fixture {
    bot_id: String,
    alias_id: String,
}

impl Fixture {
    async fn create(
        router: &MultiServiceRouter,
        name: &str,
        lambda_arn: &str,
        voice: bool,
    ) -> Self {
        let created = lex_ok(
            router,
            "CreateBot",
            "PUT",
            "/bots",
            &json!({
                "botName": name,
                "roleArn": ROLE_ARN,
                "dataPrivacy": {"childDirected": false},
                "idleSessionTTLInSeconds": 300,
            })
            .to_string(),
            202,
        )
        .await;
        let bot_id = created["botId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBot must mint a botId, got {created}"))
            .to_string();

        let locales = format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales");
        let mut locale = json!({"localeId": LOCALE, "nluIntentConfidenceThreshold": 0.4});
        if voice {
            locale["voiceSettings"] = json!({"voiceId": VOICE_ID});
        }
        lex_ok(
            router,
            "CreateBotLocale",
            "PUT",
            &locales,
            &locale.to_string(),
            202,
        )
        .await;

        let slot_type = lex_ok(
            router,
            "CreateSlotType",
            "PUT",
            &format!("{locales}/{LOCALE}/slottypes"),
            &json!({
                "slotTypeName": SLOT,
                "slotTypeValues": FLAVORS
                    .iter()
                    .map(|flavor| json!({"sampleValue": {"value": flavor}}))
                    .collect::<Vec<Value>>(),
                "valueSelectionSetting": {"resolutionStrategy": "TopResolution"},
            })
            .to_string(),
            200,
        )
        .await;
        let slot_type_id = slot_type["slotTypeId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateSlotType must mint an id, got {slot_type}"))
            .to_string();

        let intents = format!("{locales}/{LOCALE}/intents");
        // Both hooks enabled, so the turn invokes the function whichever step it
        // reaches: the event is what the rows read.
        let authored = json!({
            "intentName": INTENT,
            "sampleUtterances": [{"utterance": SLOT_UTTERANCE}],
            "dialogCodeHook": {"enabled": true},
            "fulfillmentCodeHook": {"enabled": true},
        });
        let intent = lex_ok(
            router,
            "CreateIntent",
            "PUT",
            &intents,
            &authored.to_string(),
            200,
        )
        .await;
        let intent_id = intent["intentId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateIntent must mint an id, got {intent}"))
            .to_string();

        let slot = lex_ok(
            router,
            "CreateSlot",
            "PUT",
            &format!("{intents}/{intent_id}/slots"),
            &json!({
                "slotName": SLOT,
                "slotTypeId": slot_type_id,
                "valueElicitationSetting": {
                    "slotConstraint": "Required",
                    "promptSpecification": {
                        "messageGroups": [{
                            "message": {"plainTextMessage": {"value": "What flavor?"}},
                        }],
                        "maxRetries": 2,
                    },
                },
            })
            .to_string(),
            200,
        )
        .await;
        let slot_id = slot["slotId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateSlot must mint an id, got {slot}"))
            .to_string();

        let mut update = authored;
        update["slotPriorities"] = json!([{"priority": 1, "slotId": slot_id}]);
        lex_ok(
            router,
            "UpdateIntent",
            "PUT",
            &format!("{intents}/{intent_id}"),
            &update.to_string(),
            200,
        )
        .await;

        lex_ok(
            router,
            "BuildBotLocale",
            "POST",
            &format!("{locales}/{LOCALE}"),
            "",
            202,
        )
        .await;
        // The build's outcome is owed by the control plane's clock, so this LOOKS
        // until the locale reports the status a turn can be served against rather
        // than sleeping a span on that service's behalf.
        let deadline = Instant::now() + BUDGET;
        let described = loop {
            let answer = dispatch(router, "GET", &format!("{locales}/{LOCALE}"), "").await;
            if answer.body["botLocaleStatus"].as_str() == Some("Built")
                || Instant::now() >= deadline
            {
                break answer.body;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        };
        assert_eq!(
            described["botLocaleStatus"].as_str(),
            Some("Built"),
            "setup: the locale must reach Built before a turn can be served, last saw \
             {described}"
        );

        // An alias points at a PUBLISHED version ("botVersion" is numeric on an
        // alias), so the built working copy is published and the alias addresses
        // that version: "the locale data is copied from the source version to
        // the new version".
        let published = lex_ok(
            router,
            "CreateBotVersion",
            "PUT",
            &format!("/bots/{bot_id}/botversions"),
            &json!({"botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": DRAFT}}})
                .to_string(),
            202,
        )
        .await;
        let bot_version = published["botVersion"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("setup CreateBotVersion must assign a version, got {published}")
            })
            .to_string();

        let alias = lex_ok(
            router,
            "CreateBotAlias",
            "PUT",
            &format!("/bots/{bot_id}/botaliases"),
            &json!({
                "botAliasName": format!("{name}-alias"),
                "botVersion": bot_version,
                "botAliasLocaleSettings": {LOCALE: {
                    "enabled": true,
                    "codeHookSpecification": {
                        "lambdaCodeHook": {
                            "lambdaARN": lambda_arn,
                            "codeHookInterfaceVersion": CODE_HOOK_INTERFACE_VERSION,
                        },
                    },
                }},
            })
            .to_string(),
            202,
        )
        .await;
        let alias_id = alias["botAliasId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBotAlias must mint an id, got {alias}"))
            .to_string();

        Self { bot_id, alias_id }
    }

    /// The session URI one turn is addressed by.
    fn session_path(&self, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{}/botLocales/{LOCALE}/sessions/{session_id}",
            self.bot_id, self.alias_id
        )
    }
}

/// The report the code hook wrote, read back out of the session the turn left:
/// a spoken answer carries the messages as speech, so what the function said is
/// read through `GetSession`, whose body is JSON.
async fn hook_report(router: &MultiServiceRouter, case: &str, path: &str) -> Value {
    let answer = dispatch(router, "GET", path, "").await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the session the turn left must be readable, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    let messages = answer.body["messages"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        messages.len(),
        1,
        "case {case:?}: expected the one message the function returned, got {}",
        answer.body
    );
    let content = messages[0]["content"].as_str().unwrap_or_default();
    serde_json::from_str(content).unwrap_or_else(|error| {
        panic!("case {case:?}: the hook's message must carry its JSON report ({error}): {content}")
    })
}

/// One row of the spoken-answer table: the case's name, whether the request is
/// SPOKEN, the `responseContentType` it asks for, the content type owed back,
/// whether the answer carries speech, and the input mode owed. Factored into a
/// `type` so the table's shape has a name of its own.
type SpokenRow = (
    &'static str,
    bool,
    Option<&'static str>,
    &'static str,
    bool,
    &'static str,
);

/// RULE: an audio `responseContentType` is answered 200 with the synthesized
/// speech in the response payload and that same content type reported back, in
/// the voice the locale was built with — and the code-hook event reports the
/// `responseContentType` the CALLER asked for and the `inputMode` the REQUEST
/// arrived in, independently of one another.
#[tokio::test]
async fn a_spoken_answer_is_synthesized_in_the_locales_voice() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-spoken-hook",
        HANDLER_SOURCE,
    )
    .await;
    let fixture = Fixture::create(&router, "SpokenBot", &function, true).await;
    let said = SLOT_UTTERANCE.replace("{Flavor}", SPOKEN_FLAVOR);

    // (case, the requestContentType and payload, the responseContentType asked
    //  for, the content type owed back, whether the answer carries speech, the
    //  input mode owed)
    //
    // The rows differ along the format asked for — every audio value the member
    // accepts, including the wildcard that "defaults to mpeg", and the text value
    // — and along the mode the request arrived in.
    let rows: Vec<SpokenRow> = vec![
        (
            "a typed turn asking for pcm speech",
            false,
            Some("audio/pcm"),
            "audio/pcm",
            true,
            "Text",
        ),
        (
            "a typed turn asking for mpeg speech",
            false,
            Some("audio/mpeg"),
            "audio/mpeg",
            true,
            "Text",
        ),
        (
            "a typed turn asking for ogg speech",
            false,
            Some("audio/ogg"),
            "audio/ogg",
            true,
            "Text",
        ),
        (
            "a typed turn asking for whichever format the service picks",
            false,
            Some("audio/*"),
            "audio/*",
            true,
            "Text",
        ),
        (
            "a SPOKEN turn asking for pcm speech",
            true,
            Some("audio/pcm"),
            "audio/pcm",
            true,
            "Speech",
        ),
        (
            "a spoken turn asking for a TEXT answer",
            true,
            Some(TEXT_CONTENT_TYPE),
            TEXT_CONTENT_TYPE,
            false,
            "Speech",
        ),
        (
            "a typed turn asking for a text answer",
            false,
            None,
            TEXT_CONTENT_TYPE,
            false,
            "Text",
        ),
    ];

    for (index, (case, spoken, asked_for, owed_content_type, carries_speech, owed_mode)) in
        rows.into_iter().enumerate()
    {
        let path = fixture.session_path(&format!("spoken-{index}"));
        let (payload, request_content_type) = match spoken {
            true => (spoken_payload(&said), PCM_REQUEST_CONTENT_TYPE),
            false => (Bytes::from(said.clone()), TEXT_REQUEST_CONTENT_TYPE),
        };
        let answer =
            recognize_utterance(&router, &path, payload, request_content_type, asked_for).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the turn must be served, got {} {:?} {:?}",
            answer.status, answer.error_code, answer.error_message
        );
        assert_eq!(
            answer.content_type, owed_content_type,
            "case {case:?}: expected the content type {owed_content_type:?}, got {:?}",
            answer.content_type
        );
        assert_eq!(
            answer.input_mode, owed_mode,
            "case {case:?}: expected the input mode {owed_mode:?}, got {:?}",
            answer.input_mode
        );
        assert_eq!(
            !answer.audio.is_empty(),
            carries_speech,
            "case {case:?}: expected the answer to carry speech: {carries_speech}, got {} bytes",
            answer.audio.len()
        );

        let report = hook_report(&router, case, &path).await;
        assert_eq!(
            report["responseContentType"].as_str(),
            // The event reports the value in the canonical media-type spelling
            // — the type, then each parameter after a `; ` — whichever spelling
            // of the same value the request happened to ask for.
            Some(canonical_media_type(asked_for.unwrap_or(TEXT_CONTENT_TYPE)).as_str()),
            "case {case:?}: the event reports the responseContentType the caller asked for, \
             got {report}"
        );
        assert_eq!(
            report["inputMode"].as_str(),
            Some(owed_mode),
            "case {case:?}: the event reports the mode the request arrived in, got {report}"
        );
        assert_eq!(
            report["inputTranscript"].as_str(),
            Some(said.as_str()),
            "case {case:?}: the event carries what the turn was understood as, got {report}"
        );
        assert_eq!(
            report["transcription"].as_str(),
            Some(said.as_str()),
            "case {case:?}: the event's transcription is that same reading, got {report}"
        );
        assert_eq!(
            report["resolvedSlots"][SLOT].as_str(),
            Some(SPOKEN_FLAVOR),
            "case {case:?}: the transcription carries the slot it was resolved as, with the \
             value the reading itself said, got {report}"
        );
    }
}

/// RULE: the speech is SYNTHESIZED from what the turn says, so two turns saying
/// different things answer with different audio, and one format's stream is not
/// another's.
#[tokio::test]
async fn the_synthesized_speech_follows_what_the_turn_says() {
    let router = build_router();
    // A handler whose message is the slot value it was handed, so what is spoken
    // differs from row to row by exactly that word.
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-spoken-echo",
        r#"
import json


def handler(event, context):
    slots = event["transcriptions"][0].get("resolvedSlots") or {}
    said = ", ".join(slot["value"]["originalValue"] for slot in slots.values())
    intent = event["sessionState"]["intent"]
    return {
        "sessionState": {
            "dialogAction": {"type": "Close"},
            "intent": {"name": intent["name"], "state": "Fulfilled"},
        },
        "messages": [{"contentType": "PlainText", "content": "One %s shake" % said}],
    }
"#,
    )
    .await;
    let fixture = Fixture::create(&router, "EchoBot", &function, true).await;

    let mut streams: Vec<(String, Vec<u8>)> = Vec::new();
    // Each declared slot value, spoken as pcm: the words of the answer differ by
    // that value, so the audio must differ too.
    for (index, flavor) in FLAVORS.iter().enumerate() {
        let case = format!("the answer to a {flavor} shake");
        let path = fixture.session_path(&format!("echo-{index}"));
        let answer = recognize_utterance(
            &router,
            &path,
            Bytes::from(SLOT_UTTERANCE.replace("{Flavor}", flavor)),
            TEXT_REQUEST_CONTENT_TYPE,
            Some("audio/pcm"),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the turn must be served, got {} {:?} {:?}",
            answer.status, answer.error_code, answer.error_message
        );
        assert!(
            !answer.audio.is_empty(),
            "case {case:?}: a spoken answer carries its speech, got 0 bytes"
        );
        streams.push((case, answer.audio));
    }
    for (left, right) in streams.iter().zip(streams.iter().skip(1)) {
        assert_ne!(
            left.1, right.1,
            "{} and {}: two answers saying different things cannot be the same audio ({} and \
             {} bytes)",
            left.0,
            right.0,
            left.1.len(),
            right.1.len()
        );
    }

    // The same words in another format are another stream: the subtype is the
    // encoding the synthesis is asked for.
    let path = fixture.session_path("echo-mpeg");
    let mpeg = recognize_utterance(
        &router,
        &path,
        Bytes::from(SLOT_UTTERANCE.replace("{Flavor}", FLAVORS[0])),
        TEXT_REQUEST_CONTENT_TYPE,
        Some("audio/mpeg"),
    )
    .await;
    assert_eq!(
        mpeg.status, 200,
        "the mpeg turn must be served, got {} {:?} {:?}",
        mpeg.status, mpeg.error_code, mpeg.error_message
    );
    assert_ne!(
        mpeg.audio, streams[0].1,
        "the same words in another format are another stream, got {} bytes against {}",
        mpeg.audio.len(),
        streams[0].1.len()
    );
}

/// RULE: a spoken answer asked of a bot locale built with NO `voiceSettings` is
/// refused with the modelled `ValidationException` and the one fixed sentence,
/// BEFORE the turn is taken — so the code hook the turn would have invoked never
/// runs and no session is left behind — while the same locale serves a text
/// answer and invokes it.
#[tokio::test]
async fn a_spoken_answer_from_a_voiceless_locale_is_refused_before_the_hook_runs() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-voiceless-hook",
        HANDLER_SOURCE,
    )
    .await;
    let fixture = Fixture::create(&router, "VoicelessBot", &function, false).await;
    let said = SLOT_UTTERANCE.replace("{Flavor}", SPOKEN_FLAVOR);

    // (case, the responseContentType asked for, the status owed)
    //
    // Every audio value the member accepts, from a locale that has no voice, and
    // the text value the same locale does serve.
    let rows: [(&str, Option<&str>, u16); 6] = [
        ("mpeg speech", Some("audio/mpeg"), 400),
        ("ogg speech", Some("audio/ogg"), 400),
        ("pcm speech", Some("audio/pcm"), 400),
        ("the wildcard, which defaults to mpeg", Some("audio/*"), 400),
        ("the text value", Some(TEXT_CONTENT_TYPE), 200),
        ("no response content type at all", None, 200),
    ];

    for (index, (case, asked_for, status)) in rows.into_iter().enumerate() {
        let path = fixture.session_path(&format!("voiceless-{index}"));
        let answer = recognize_utterance(
            &router,
            &path,
            Bytes::from(said.clone()),
            TEXT_REQUEST_CONTENT_TYPE,
            asked_for,
        )
        .await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected HTTP {status}, got {} {:?} {:?}",
            answer.status, answer.error_code, answer.error_message
        );
        let read = dispatch(&router, "GET", &path, "").await;
        if status == 200 {
            // The hook DID run for the value the locale can serve, which is what
            // makes the refusal above a refusal before the hook rather than a
            // bot that invokes nothing at all.
            let report = hook_report(&router, case, &path).await;
            assert_eq!(
                report["responseContentType"].as_str(),
                Some(canonical_media_type(asked_for.unwrap_or(TEXT_CONTENT_TYPE)).as_str()),
                "case {case:?}: the event reports what the caller asked for, got {report}"
            );
            continue;
        }
        assert_eq!(
            answer.error_code, "ValidationException",
            "case {case:?}: a locale with no voice is a bad request, got {:?}",
            answer.error_code
        );
        assert_eq!(
            answer.error_message, SPEECH_WITHOUT_VOICE,
            "case {case:?}: expected {SPEECH_WITHOUT_VOICE:?}, got {:?}",
            answer.error_message
        );
        assert_eq!(
            read.status, 404,
            "case {case:?}: the turn was not taken, so there is no session the hook could \
             have written, got {} {}",
            read.status, read.raw_body
        );
    }
}
