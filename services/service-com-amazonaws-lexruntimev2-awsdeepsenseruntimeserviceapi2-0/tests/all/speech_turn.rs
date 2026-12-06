// SPDX-License-Identifier: CC0-1.0

//! The SPOKEN turn: an audio request payload, and a reply asked for in speech.
//!
//! "Sends user input to Amazon Lex V2. You can send text or speech"
//! (`RecognizeUtterance`'s own documentation), so one turn has an audio side at
//! each end and the two are independent of one another:
//!
//! * `requestContentType` plus the `inputStream` payload are the REQUEST side —
//!   "user input in PCM or Opus audio format or text format as described in the
//!   requestContentType parameter". A request declaring one of the PCM spellings
//!   the member lists is heard against the vocabulary the addressed locale was
//!   BUILT with ("interpret the user input using the machine learning model
//!   built for the bot") and takes the turn that reading calls for, reporting
//!   `x-amz-lex-input-mode: Speech` and what it was heard as in
//!   `x-amz-lex-input-transcript`;
//! * `responseContentType` is the RESPONSE side — "if the value begins with
//!   `audio/`, Amazon Lex V2 returns speech in the response. Amazon Lex V2 uses
//!   Amazon Polly to generate the speech … using the configuration that you
//!   specified", in the voice the bot locale was built with
//!   (`DescribeBotLocale$voiceSettings`, "the Amazon Polly voice Amazon Lex uses
//!   for voice interaction with the user"). A locale built with NO voice settings
//!   has no voice to answer in, and a spoken answer asked of it is refused with
//!   the modelled `ValidationException` before the turn is taken.
//!
//! The spoken ANSWER is Amazon Polly's, so the suite that drives it end to end
//! is the cross-service one (`core/router/tests/all/lexv2_runtime_spoken_turn.rs`,
//! which mounts Amazon Polly and the Lambda code hook beside both Lex planes);
//! what this suite drives is everything this crate answers on its own — what is
//! HEARD in a request payload, and the refusal a voiceless locale owes a spoken
//! answer.
//!
//! The rows span what the rule generalises over: which reading the audio carries
//! (a whole sample utterance, each value of the slot it names, the utterance that
//! names no slot, and a one-word answer to a slot prompt), which PCM spelling and
//! sample rate the request declares it in, and audio that carries no speech at
//! all.

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_polly_parrot_v1::ops::synthesize_speech as polly;

use crate::harness::{Emulator, DRAFT, TEST_ALIAS};

/// The locale the fixture builds, and the intent, slot and slot type it declares
/// — the vocabulary every reading below is heard against.
const LOCALE: &str = "en_US";
/// The intent whose sample utterances name a slot.
const INTENT: &str = "OrderShake";
/// That intent's one slot, and the slot type whose values fill it.
const SLOT: &str = "Flavor";
const SLOT_TYPE: &str = "Flavor";
/// The values the slot type declares (`SlotTypeValue$sampleValue`).
const FLAVORS: [&str; 3] = ["chocolate", "vanilla", "strawberry"];
/// The sample utterance that names the slot, as a bot author writes it.
const SLOT_UTTERANCE: &str = "i would like a {Flavor} shake";
/// The sample utterance of the same intent that names no slot.
const PLAIN_UTTERANCE: &str = "order a shake";

/// The Amazon Polly voice a locale with voice settings is built with
/// (`VoiceSettings$voiceId`).
const VOICE_ID: &str = "Joanna";

/// The `responseContentType` value that is not speech, which is also what an
/// absent one resolves to.
const TEXT_CONTENT_TYPE: &str = "text/plain;charset=utf-8";

/// How Amazon Lex V2 refuses a spoken answer from a locale built with no voice
/// settings: the whole sentence is fixed text.
const SPEECH_WITHOUT_VOICE: &str =
    "Invalid Request: Speech output is not supported without voice settings";

/// One PCM spelling `requestContentType` lists, with the layout its parameters
/// declare: (the content type to declare, the rate the samples are taken at).
///
/// From `smithy_query(query="doc", shape="RecognizeUtteranceRequest",
/// member="requestContentType")`: "audio/l16; rate=16000; channels=1",
/// "audio/x-l16; sample-rate=16000; channel-count=1" and "audio/lpcm;
/// sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false".
const PCM_SPELLINGS: [(&str, u32); 3] = [
    (
        "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false",
        8000,
    ),
    ("audio/l16; rate=16000; channels=1", 16000),
    ("audio/x-l16; sample-rate=16000; channel-count=1", 16000),
];

/// `words`, spoken as signed 16-bit little-endian mono samples at `rate` — the
/// layout every PCM spelling of `requestContentType` declares.
///
/// The samples are produced by the same source-filter acoustic model the
/// emulator's Amazon Polly renders with, which is what a client holding audio of
/// that sentence sends; nothing of the recogniser is reused to make them.
fn spoken(words: &str, rate: u32) -> Bytes {
    let utterance = polly::plan::plan(words, "text", &polly::lexicon::Lexicons::default())
        .expect("the words plan into an utterance");
    let samples = polly::render::render(
        &utterance,
        rate,
        polly::render::Timbre::for_gender(Some("Female")),
    );
    Bytes::from(polly::audio::pcm(&samples))
}

/// The bot the rows address, with one BUILT locale declaring [`INTENT`], its
/// [`SLOT`] and the slot type whose values fill it — and `voiceSettings` only
/// where `voice` says so.
async fn built_bot(emulator: &Emulator, name: &str, voice: bool) -> String {
    let bot_id = emulator.create_bot(name).await;
    let locales = format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales");
    let mut locale = json!({"localeId": LOCALE, "nluIntentConfidenceThreshold": 0.40});
    if voice {
        // "The Amazon Polly voice Amazon Lex uses for voice interaction with the
        // user": the one member of the shape that is required is the voice id.
        locale["voiceSettings"] = json!({"voiceId": VOICE_ID});
    }
    let created = emulator
        .send_control_plane("PUT", &locales, Some(locale))
        .await;
    assert_eq!(
        created.status,
        202,
        "setup CreateBotLocale: expected 202, got {} {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );

    let slot_type = emulator
        .send_control_plane(
            "PUT",
            &format!("{locales}/{LOCALE}/slottypes"),
            Some(json!({
                "slotTypeName": SLOT_TYPE,
                "slotTypeValues": FLAVORS
                    .iter()
                    .map(|flavor| json!({"sampleValue": {"value": flavor}}))
                    .collect::<Vec<Value>>(),
                "valueSelectionSetting": {"resolutionStrategy": "TopResolution"},
            })),
        )
        .await;
    assert_eq!(
        slot_type.status,
        200,
        "setup CreateSlotType: expected 200, got {} {:?}",
        slot_type.status,
        String::from_utf8_lossy(&slot_type.body)
    );
    let slot_type_id = slot_type
        .json()
        .get("slotTypeId")
        .and_then(Value::as_str)
        .expect("CreateSlotType reports the slotTypeId it minted")
        .to_string();

    let intents = format!("{locales}/{LOCALE}/intents");
    let authored = json!({
        "intentName": INTENT,
        "sampleUtterances": [{"utterance": SLOT_UTTERANCE}, {"utterance": PLAIN_UTTERANCE}],
        "intentClosingSetting": {
            "closingResponse": {
                "messageGroups": [{
                    "message": {"plainTextMessage": {"value": "Your shake is on the way."}},
                }],
            },
        },
    });
    let intent = emulator
        .send_control_plane("PUT", &intents, Some(authored.clone()))
        .await;
    assert_eq!(
        intent.status,
        200,
        "setup CreateIntent: expected 200, got {} {:?}",
        intent.status,
        String::from_utf8_lossy(&intent.body)
    );
    let intent_id = intent
        .json()
        .get("intentId")
        .and_then(Value::as_str)
        .expect("CreateIntent reports the intentId it minted")
        .to_string();

    let slot = emulator
        .send_control_plane(
            "PUT",
            &format!("{intents}/{intent_id}/slots"),
            Some(json!({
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
            })),
        )
        .await;
    assert_eq!(
        slot.status,
        200,
        "setup CreateSlot: expected 200, got {} {:?}",
        slot.status,
        String::from_utf8_lossy(&slot.body)
    );
    let slot_id = slot
        .json()
        .get("slotId")
        .and_then(Value::as_str)
        .expect("CreateSlot reports the slotId it minted")
        .to_string();

    // Every slot of an intent has to be ordered by `slotPriorities` for the
    // locale to build, and ordering them replaces the intent.
    let mut update = authored;
    update["slotPriorities"] = json!([{"priority": 1, "slotId": slot_id}]);
    let updated = emulator
        .send_control_plane("PUT", &format!("{intents}/{intent_id}"), Some(update))
        .await;
    assert_eq!(
        updated.status,
        200,
        "setup UpdateIntent: expected 200, got {} {:?}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );

    emulator.build_locale(&bot_id, LOCALE).await;
    bot_id
}

/// The session URI one row's turn is addressed by.
fn session_path(bot_id: &str, session_id: &str) -> String {
    format!("/bots/{bot_id}/botAliases/{TEST_ALIAS}/botLocales/{LOCALE}/sessions/{session_id}")
}

/// One row of the heard table: the case's name, the words the payload carries,
/// the PCM spelling and sample rate it is declared in, and the slot value the
/// turn must resolve from it. Factored into a `type` so the table's shape has a
/// name of its own.
type Heard = (String, String, (&'static str, u32), Option<&'static str>);

/// RULE: an audio `inputStream` is HEARD against the vocabulary the addressed
/// locale was built with and takes the turn that reading calls for — the turn
/// runs in the `Speech` input mode, reports what was heard as its input
/// transcript, and resolves the intent and the slot value that reading names.
#[tokio::test]
async fn an_audio_request_is_heard_and_takes_a_speech_turn() {
    let emulator = Emulator::new();
    let bot_id = built_bot(&emulator, "SpokenShakeBot", false).await;

    // (case, the words the payload carries, the PCM spelling it declares, the
    //  slot value the turn must resolve)
    //
    // The rows differ along the reading the audio carries (the utterance that
    // names the slot, filled by each of the three declared values; the utterance
    // of the same intent that names no slot; a one-word answer that is a value of
    // the slot type) and along the spelling and the sample rate it is declared
    // in.
    let rows: Vec<Heard> = FLAVORS
        .iter()
        .enumerate()
        .map(|(index, flavor)| {
            (
                format!("the slot utterance with {flavor} in it"),
                SLOT_UTTERANCE.replace("{Flavor}", flavor),
                PCM_SPELLINGS[index % PCM_SPELLINGS.len()],
                Some(*flavor),
            )
        })
        .chain([
            (
                "the utterance of the same intent that names no slot".to_string(),
                PLAIN_UTTERANCE.to_string(),
                PCM_SPELLINGS[0],
                None,
            ),
            (
                "the same utterance declared in the 16 kHz spelling".to_string(),
                PLAIN_UTTERANCE.to_string(),
                PCM_SPELLINGS[1],
                None,
            ),
        ])
        .collect();

    for (index, (case, words, (request_content_type, rate), flavor)) in rows.iter().enumerate() {
        let path = session_path(&bot_id, &format!("spoken-{index}"));
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                spoken(words, *rate),
                request_content_type,
                &[],
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: a spoken turn is served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let mode = reply.header("x-amz-lex-input-mode");
        assert_eq!(
            mode.as_deref(),
            Some("Speech"),
            "case {case:?}: expected the input mode Speech, got {mode:?}"
        );
        let transcript = reply.lex_header_text("x-amz-lex-input-transcript");
        assert_eq!(
            transcript.as_deref(),
            Some(words.as_str()),
            "case {case:?}: expected the transcript {words:?}, got {transcript:?}"
        );
        // A text answer was asked for, so the body carries no synthesized speech
        // and the content type reports the text value.
        assert_eq!(
            reply.header("content-type").as_deref(),
            Some(TEXT_CONTENT_TYPE),
            "case {case:?}: a text answer reports the text content type"
        );
        assert!(
            reply.body.is_empty(),
            "case {case:?}: a text answer synthesizes nothing, got {} bytes",
            reply.body.len()
        );

        // What the reading was INTERPRETED as: the intent its words match, and
        // the slot value they name — the original value being the words the
        // reading itself carried.
        let state = reply
            .lex_header("x-amz-lex-session-state")
            .unwrap_or_else(|| panic!("case {case:?}: a turn reports its session state"));
        let intent = &state["intent"];
        assert_eq!(
            intent["name"].as_str(),
            Some(INTENT),
            "case {case:?}: expected the intent {INTENT}, got {state}"
        );
        let resolved = intent["slots"][SLOT]["value"]["originalValue"]
            .as_str()
            .map(str::to_string);
        assert_eq!(
            resolved.as_deref(),
            *flavor,
            "case {case:?}: expected the slot's original value to be {flavor:?}, got \
             {resolved:?} in {state}"
        );

        // The turn was TAKEN: the session it advanced is the one a read reports.
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: a served turn leaves the session it advanced, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
    }
}

/// RULE: a payload that carries no speech is heard as nothing — the turn is
/// still taken, in the `Speech` input mode, and reports no transcript rather
/// than a reading nothing in the signal supports.
#[tokio::test]
async fn audio_that_carries_no_speech_is_heard_as_nothing() {
    let emulator = Emulator::new();
    let bot_id = built_bot(&emulator, "SilentShakeBot", false).await;

    // (case, the payload, the PCM spelling it declares)
    let rows: [(&str, Vec<u8>, (&str, u32)); 3] = [
        ("one second of silence", vec![0u8; 16000], PCM_SPELLINGS[0]),
        ("an empty payload", Vec::new(), PCM_SPELLINGS[0]),
        (
            "a payload shorter than one analysis window",
            vec![7u8; 16],
            PCM_SPELLINGS[1],
        ),
    ];

    for (index, (case, payload, (request_content_type, _rate))) in rows.into_iter().enumerate() {
        let path = session_path(&bot_id, &format!("silent-{index}"));
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                Bytes::from(payload),
                request_content_type,
                &[],
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: the turn is served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let mode = reply.header("x-amz-lex-input-mode");
        assert_eq!(
            mode.as_deref(),
            Some("Speech"),
            "case {case:?}: expected the input mode Speech, got {mode:?}"
        );
        let transcript = reply.header("x-amz-lex-input-transcript");
        assert_eq!(
            transcript, None,
            "case {case:?}: nothing was heard, so no transcript is reported, got \
             {transcript:?}"
        );
        // Nothing was heard, so no intent of the locale was matched: the turn is
        // the fallback intent, the same turn an unmatched utterance takes.
        let state = reply
            .lex_header("x-amz-lex-session-state")
            .unwrap_or_else(|| panic!("case {case:?}: a turn reports its session state"));
        let intent = state["intent"]["name"].as_str().map(str::to_string);
        assert_ne!(
            intent.as_deref(),
            Some(INTENT),
            "case {case:?}: nothing in the signal matches the bot's intent, got {state}"
        );
    }
}

/// RULE: audio in a form this emulator reads no samples out of — the Opus
/// encoding the member lists, whose frames are a codec's and not a layout's, and
/// a PCM sample size none of the listed spellings carries — is answered as audio
/// this emulator does not serve (the modelled `DependencyFailedException`), not
/// as a turn that heard silence: it takes no turn and leaves no session.
#[tokio::test]
async fn audio_no_samples_can_be_read_out_of_takes_no_turn() {
    let emulator = Emulator::new();
    let bot_id = built_bot(&emulator, "UnreadableShakeBot", false).await;

    // (case, the requestContentType it declares)
    let rows: [(&str, &str); 3] = [
        (
            "the Opus encoding the member lists",
            "audio/x-cbr-opus-with-preamble;preamble-size=0;bit-rate=256000;\
             frame-size-milliseconds=4",
        ),
        (
            "a 24-bit PCM sample size",
            "audio/lpcm; sample-rate=8000; sample-size-bits=24; channel-count=1",
        ),
        (
            "a 32-bit PCM sample size",
            "audio/l16; rate=16000; channels=1; sample-size-bits=32",
        ),
    ];

    for (index, (case, request_content_type)) in rows.into_iter().enumerate() {
        let path = session_path(&bot_id, &format!("unreadable-{index}"));
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                // A payload carrying real speech: what is refused is the
                // ENCODING it is declared in, not the bytes.
                spoken(PLAIN_UTTERANCE, 8000),
                request_content_type,
                &[],
            )
            .await;
        assert_eq!(
            reply.status,
            424,
            "case {case:?}: expected HTTP 424, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert!(
            reply.error_type().ends_with("DependencyFailedException"),
            "case {case:?}: expected the modelled DependencyFailedException, got {:?}",
            reply.error_type()
        );
        let message = reply.error_message();
        assert!(
            message.contains("audio/lpcm"),
            "case {case:?}: expected the refusal to name the encodings that ARE read, got \
             {message:?}"
        );
        assert_eq!(
            reply.header("x-amz-lex-input-mode"),
            None,
            "case {case:?}: no turn was taken, so no input mode is reported"
        );
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused call takes no turn, so there is no session, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
    }
}

/// RULE: the reading is of the SIGNAL, so a signal that has been re-quantised,
/// scaled and noised — not the bytes the acoustic model would produce — is still
/// heard as the words it carries.
#[tokio::test]
async fn a_perturbed_signal_is_still_heard_as_the_words_it_carries() {
    let emulator = Emulator::new();
    let bot_id = built_bot(&emulator, "NoisyShakeBot", false).await;
    let said = SLOT_UTTERANCE.replace("{Flavor}", "strawberry");

    // (case, how the samples of the payload are perturbed)
    //
    // Each row changes the BYTES the recogniser is given while leaving what was
    // said alone: a quieter delivery, a coarser quantisation, and a noisy
    // channel.
    let rows: [(&str, f32, i16, i16); 3] = [
        ("spoken at a third of the amplitude", 0.33, 1, 0),
        ("re-quantised to a coarser resolution", 1.0, 64, 0),
        ("carrying channel noise", 0.8, 1, 300),
    ];

    for (index, (case, gain, step, noise)) in rows.into_iter().enumerate() {
        let payload = perturbed(&said, gain, step, noise);
        let path = session_path(&bot_id, &format!("noisy-{index}"));
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                payload,
                PCM_SPELLINGS[0].0,
                &[],
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: the turn is served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let transcript = reply.lex_header_text("x-amz-lex-input-transcript");
        assert_eq!(
            transcript.as_deref(),
            Some(said.as_str()),
            "case {case:?}: expected {said:?}, got {transcript:?}"
        );
    }
}

/// `words` as an `audio/lpcm` payload whose samples are scaled by `gain`,
/// quantised to multiples of `step` and offset by up to `noise` — a signal that
/// no longer matches byte for byte anything the acoustic model produces.
///
/// The noise comes from a fixed xorshift sequence, so a row that fails fails
/// every time rather than one run in ten.
fn perturbed(words: &str, gain: f32, step: i16, noise: i16) -> Bytes {
    let utterance = polly::plan::plan(words, "text", &polly::lexicon::Lexicons::default())
        .expect("the words plan into an utterance");
    let samples = polly::render::render(
        &utterance,
        8000,
        polly::render::Timbre::for_gender(Some("Male")),
    );
    let mut seed: u32 = 0x1234_5678;
    let mut bytes: Vec<u8> = Vec::with_capacity(samples.len() * 2);
    for sample in &samples {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let jitter = if noise == 0 {
            0
        } else {
            i16::try_from(seed % u32::from(u16::try_from(noise).unwrap_or(1)) * 2)
                .unwrap_or(0)
                - noise
        };
        let scaled = (sample.clamp(-1.0, 1.0) * gain * f32::from(i16::MAX / 2)) as i16;
        let quantised = (scaled / step.max(1)) * step.max(1);
        bytes.extend_from_slice(&quantised.saturating_add(jitter).to_le_bytes());
    }
    Bytes::from(bytes)
}
/// and the one fixed sentence — before the turn is taken, so the call leaves no
/// session behind — while the same locale answers a text request content type.
#[tokio::test]
async fn a_spoken_answer_from_a_locale_with_no_voice_is_refused() {
    let emulator = Emulator::new();
    let bot_id = built_bot(&emulator, "VoicelessShakeBot", false).await;

    // (case, the responseContentType asked for, the status owed)
    //
    // The rows span every audio value the member accepts — each named format,
    // the wildcard that "defaults to mpeg", and an audio value in upper case,
    // since a media type is compared without regard to case — and the text value
    // the same locale does serve.
    let rows: [(&str, Option<&str>, u16); 7] = [
        ("mpeg speech", Some("audio/mpeg"), 400),
        ("ogg speech", Some("audio/ogg"), 400),
        ("pcm speech", Some("audio/pcm"), 400),
        ("the wildcard, which defaults to mpeg", Some("audio/*"), 400),
        ("an audio value in upper case", Some("AUDIO/PCM"), 400),
        ("the text value", Some(TEXT_CONTENT_TYPE), 200),
        ("no response content type at all", None, 200),
    ];

    for (index, (case, response_content_type, status)) in rows.into_iter().enumerate() {
        let path = session_path(&bot_id, &format!("voiceless-{index}"));
        let headers: Vec<(&str, &str)> = response_content_type
            .map(|value| vec![("Response-Content-Type", value)])
            .unwrap_or_default();
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                spoken(PLAIN_UTTERANCE, 8000),
                PCM_SPELLINGS[0].0,
                &headers,
            )
            .await;
        assert_eq!(
            reply.status, status,
            "case {case:?}: expected HTTP {status}, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let read = emulator.send("GET", &path, None).await;
        if status == 200 {
            assert_eq!(
                read.status,
                200,
                "case {case:?}: a served turn leaves its session, got {} {:?}",
                read.status,
                String::from_utf8_lossy(&read.body)
            );
            continue;
        }
        assert_eq!(
            reply.error_type(),
            "ValidationException",
            "case {case:?}: a locale with no voice is a bad request, got {:?}",
            reply.json()
        );
        assert_eq!(
            reply.error_message(),
            SPEECH_WITHOUT_VOICE,
            "case {case:?}: expected {SPEECH_WITHOUT_VOICE:?}, got {:?}",
            reply.error_message()
        );
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused call takes no turn, so there is no session, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
    }

    // The SAME request against a locale built WITH voice settings is not refused
    // for want of a voice: it reaches the synthesis, which the cross-service
    // suite drives against the Amazon Polly this emulator mounts. Here no Amazon
    // Polly is mounted, so the answer is the modelled dependency failure — never
    // this refusal.
    let voiced = built_bot(&emulator, "VoicedShakeBot", true).await;
    let path = session_path(&voiced, "voiced");
    let reply = emulator
        .send_raw(
            "POST",
            &format!("{path}/utterance"),
            spoken(PLAIN_UTTERANCE, 8000),
            PCM_SPELLINGS[0].0,
            &[("Response-Content-Type", "audio/pcm")],
        )
        .await;
    assert_ne!(
        reply.error_message(),
        SPEECH_WITHOUT_VOICE,
        "a locale built with a voice is never refused for want of one, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
}
