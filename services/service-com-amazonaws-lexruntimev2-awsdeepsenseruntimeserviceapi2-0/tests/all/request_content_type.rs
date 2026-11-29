// SPDX-License-Identifier: CC0-1.0

//! What a request may declare its input to be, and what a value outside that
//! list is answered with.
//!
//! The rule under test: a content type the caller declares for its INPUT is
//! accepted only when it starts with one of the prefixes the model enumerates
//! for that member, and a value matching none of them is the caller's bad
//! request — the modelled `ValidationException` (400) — rather than a report
//! that something this emulator depends on is missing.
//!
//! `RecognizeUtteranceRequest$requestContentType` is that enumeration for a
//! turn: "the header must start with one of the following prefixes" followed by
//! the three PCM spellings, the Opus one and the text one
//! (`smithy_query(query="doc", shape="RecognizeUtteranceRequest",
//! member="requestContentType")`). The RESPONSE side is a different member with
//! a different documented rule — "if the value begins with `audio/`, Amazon Lex
//! V2 returns speech in the response", whose accepted values include `audio/*`
//! — so the loose prefix holds there and is pinned here too, alongside the
//! closed request-side list, so the two cannot be confused again.

use bytes::Bytes;
use serde_json::Value;

use crate::harness::Emulator;

/// The audio prefixes `requestContentType` lists, written out from the member's
/// own documentation (see this suite's module docs) rather than read off the
/// crate, so the catalog under test is compared against the model and not
/// against itself.
const LISTED_AUDIO_PREFIXES: [&str; 4] = [
    "audio/l16",
    "audio/x-l16",
    "audio/lpcm",
    "audio/x-cbr-opus-with-preamble",
];

/// The text prefix the same member lists ("Text format — `text/plain;
/// charset=utf-8`").
const LISTED_TEXT_PREFIX: &str = "text/plain";

/// What the service owes a request that declares a given `requestContentType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// The input is text this runtime interprets: the turn is taken.
    Turn,
    /// The input is one of the audio formats the member lists, and no
    /// recogniser here can transcribe it: the modelled dependency failure.
    Transcription,
    /// The value is none of the prefixes the member lists, so it names no
    /// format this service ever accepted: the caller's to fix.
    Refusal,
}

/// The bot every row is served against, addressed by fixed labels: what a row
/// is answered for is the content type it declares, not the bot it names.
const BOT_ID: &str = "ABCDEFGHIJ";
const ALIAS_ID: &str = "TSTALIASID";
const LOCALE_ID: &str = "en_US";

/// The session path for `session_id` on that bot.
fn session_path(session_id: &str) -> String {
    format!("/bots/{BOT_ID}/botAliases/{ALIAS_ID}/botLocales/{LOCALE_ID}/sessions/{session_id}")
}

/// The table: every class `requestContentType` divides input into, with rows
/// differing along the listed prefix, its parameters, the letter case and the
/// leading whitespace of a media type, and — for the refused class — how far
/// outside the list the value falls (an audio type only the RESPONSE side
/// lists, a wildcard, a truncation of a listed prefix, and a type that is
/// neither audio nor text).
fn rows() -> Vec<(&'static str, &'static str, Owed)> {
    vec![
        // --- the text prefix: the one input this runtime interprets ----------
        (
            "the text type the member spells out",
            "text/plain; charset=utf-8",
            Owed::Turn,
        ),
        (
            "the same type with no space after the semicolon",
            "text/plain;charset=utf-8",
            Owed::Turn,
        ),
        (
            "the text prefix with no parameters at all",
            "text/plain",
            Owed::Turn,
        ),
        (
            "a media type is compared without regard to case",
            "TEXT/PLAIN; charset=UTF-8",
            Owed::Turn,
        ),
        (
            "a leading space before the text prefix",
            "  text/plain; charset=utf-8",
            Owed::Turn,
        ),
        // --- the four audio prefixes the member lists ------------------------
        (
            "PCM, as the member spells it",
            "audio/l16; rate=16000; channels=1",
            Owed::Transcription,
        ),
        (
            "the x-l16 spelling of PCM",
            "audio/x-l16; sample-rate=16000; channel-count=1",
            Owed::Transcription,
        ),
        (
            "the lpcm spelling of PCM",
            "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; \
             is-big-endian=false",
            Owed::Transcription,
        ),
        (
            "the Opus prefix",
            "audio/x-cbr-opus-with-preamble;preamble-size=0;bit-rate=256000;\
             frame-size-milliseconds=4",
            Owed::Transcription,
        ),
        (
            "a listed audio prefix with none of its parameters",
            "audio/lpcm",
            Owed::Transcription,
        ),
        (
            "a listed audio prefix in upper case",
            "AUDIO/L16; RATE=16000; CHANNELS=1",
            Owed::Transcription,
        ),
        // --- values the member lists nowhere ---------------------------------
        (
            "an audio type only the response side lists",
            "audio/mpeg",
            Owed::Refusal,
        ),
        (
            "another response-side audio type",
            "audio/ogg",
            Owed::Refusal,
        ),
        (
            "the response side's pcm spelling, which the request side does not list",
            "audio/pcm",
            Owed::Refusal,
        ),
        (
            "the response side's wildcard",
            "audio/*",
            Owed::Refusal,
        ),
        (
            "the bare audio tree, which is a prefix of nothing listed",
            "audio/",
            Owed::Refusal,
        ),
        (
            "an audio type no prefix of the member covers",
            "audio/anything-at-all",
            Owed::Refusal,
        ),
        (
            "a truncation of the Opus prefix",
            "audio/x-cbr-opus",
            Owed::Refusal,
        ),
        (
            "a truncation of a PCM prefix",
            "audio/l1",
            Owed::Refusal,
        ),
        (
            "a type that is neither audio nor text",
            "application/json",
            Owed::Refusal,
        ),
        (
            "text that is not the plain text the member lists",
            "text/html; charset=utf-8",
            Owed::Refusal,
        ),
    ]
}

/// The rule, over the whole table: the listed prefixes are the accepted set,
/// and a value outside it is refused as a bad request instead of being taken
/// for audio.
#[tokio::test]
async fn a_request_content_type_the_model_does_not_list_is_a_validation_failure() {
    for (case, content_type, owed) in rows() {
        let emulator = Emulator::new();
        emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE_ID);
        let path = session_path("content-type");
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                Bytes::from_static(b"hello"),
                content_type,
                &[],
            )
            .await;

        let (status, shape) = match owed {
            Owed::Turn => (200, None),
            Owed::Transcription => (424, Some("DependencyFailedException")),
            Owed::Refusal => (400, Some("ValidationException")),
        };
        assert_eq!(
            reply.status, status,
            "case {case:?} ({content_type:?}): expected HTTP {status}, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        if let Some(shape) = shape {
            let reported = reply.error_type();
            assert!(
                reported.ends_with(shape),
                "case {case:?} ({content_type:?}): expected the modelled {shape}, got {reported:?}"
            );
        }

        if owed == Owed::Refusal {
            // The refusal states the member, every prefix it accepts and the
            // value that matched none of them, so the caller can fix the
            // header from the message alone.
            let message = reply.error_message();
            assert!(
                message.contains("requestContentType") && message.contains(content_type.trim()),
                "case {case:?}: the refusal names the member and the value, got {message:?}"
            );
            for prefix in LISTED_AUDIO_PREFIXES
                .iter()
                .chain(std::iter::once(&LISTED_TEXT_PREFIX))
            {
                assert!(
                    message.contains(prefix),
                    "case {case:?}: the refusal lists {prefix:?} among the accepted prefixes, \
                     got {message:?}"
                );
            }
        }

        // Only the turn that was TAKEN leaves a session behind: a refused or
        // unservable request changes nothing, whichever error it answered with.
        let after = emulator.send("GET", &path, None).await;
        let expected_after = if owed == Owed::Turn { 200 } else { 404 };
        assert_eq!(
            after.status, expected_after,
            "case {case:?}: expected the session read to answer {expected_after}, got {} {:?}",
            after.status,
            String::from_utf8_lossy(&after.body)
        );
    }
}

/// The text rows are turns: what the stream carried is what the session then
/// reports, so an accepted content type is accepted all the way through and not
/// merely past the check.
#[tokio::test]
async fn a_listed_text_content_type_takes_the_turn_the_session_then_reports() {
    for (case, content_type, owed) in rows() {
        if owed != Owed::Turn {
            continue;
        }
        let emulator = Emulator::new();
        emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE_ID);
        let path = session_path("accepted");
        let utterance = "I would like a pizza";
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                Bytes::from_static(b"I would like a pizza"),
                content_type,
                &[],
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: a listed text type takes the turn, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let transcript = reply.lex_header_text("x-amz-lex-input-transcript");
        assert_eq!(
            transcript.as_deref(),
            Some(utterance),
            "case {case:?}: the turn reports the text it was sent, got {transcript:?}"
        );

        let session = emulator.send("GET", &path, None).await;
        assert_eq!(
            session.status, 200,
            "case {case:?}: the turn leaves the session it advanced, got {} {:?}",
            session.status,
            String::from_utf8_lossy(&session.body)
        );
        let reported = session
            .json()
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        assert_eq!(
            reported.as_deref(),
            Some("accepted"),
            "case {case:?}: the session read reports the session the turn started, got {reported:?}"
        );
    }
}

/// The RESPONSE side keeps its own, looser rule, which the request-side list
/// does not narrow: "if the value begins with `audio/`, Amazon Lex V2 returns
/// speech in the response", and the accepted values include `audio/*`, so every
/// `audio/…` value asks for speech — which nothing here synthesizes.
#[tokio::test]
async fn any_audio_response_content_type_asks_for_speech() {
    // (case, responseContentType, the status owed) — the model's own accepted
    // values for the member, plus one the loose prefix covers but the list does
    // not spell out, and the text value.
    let rows: [(&str, &str, u16); 6] = [
        ("the mpeg value the member lists", "audio/mpeg", 424),
        ("the ogg value", "audio/ogg", 424),
        ("the pcm value", "audio/pcm", 424),
        ("the wildcard, which defaults to mpeg", "audio/*", 424),
        (
            "an audio type the prefix covers without the list naming it",
            "audio/flac",
            424,
        ),
        ("the text value", "text/plain;charset=utf-8", 200),
    ];

    for (case, response_content_type, status) in rows {
        let emulator = Emulator::new();
        emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE_ID);
        let path = session_path("spoken");
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                Bytes::from_static(b"hello"),
                "text/plain; charset=utf-8",
                &[("Response-Content-Type", response_content_type)],
            )
            .await;
        assert_eq!(
            reply.status, status,
            "case {case:?} ({response_content_type:?}): expected HTTP {status}, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        if status != 200 {
            let reported = reply.error_type();
            assert!(
                reported.ends_with("DependencyFailedException"),
                "case {case:?}: speech this emulator cannot synthesize is the modelled \
                 dependency failure, got {reported:?}"
            );
        }
    }
}
