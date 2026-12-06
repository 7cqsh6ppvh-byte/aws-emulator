// SPDX-License-Identifier: CC0-1.0

//! What a request may declare its input to be, and what a value outside that
//! list is answered with.
//!
//! The rule under test: a content type the caller declares for its INPUT is
//! accepted only when it starts with one of the prefixes the model enumerates
//! for that member, and a value matching none of them is the caller's bad
//! request — the modelled `ValidationException` (400) — rather than a report
//! that something this emulator depends on is missing. RECORDED: that refusal is
//! worded `Unsupported content type <value>`, whose only variable part is the
//! media type the request declared. A LISTED prefix takes the turn: the text one
//! from the text of the stream, each audio one from what is heard in its samples
//! ("you can send text or speech"), which is what the input mode of the turn
//! reports.
//!
//! `RecognizeUtteranceRequest$requestContentType` is that enumeration for a
//! turn: "the header must start with one of the following prefixes" followed by
//! the three PCM spellings, the Opus one and the text one
//! (`smithy_query(query="doc", shape="RecognizeUtteranceRequest",
//! member="requestContentType")`) — the catalog this suite's own table spans,
//! row by row, rather than quoting it back out of a message. Of the LISTED
//! prefixes, the text one and the three PCM ones take the turn, while the Opus
//! one carries a codec this emulator reads no samples out of and is answered as
//! audio it does not serve — never as a turn that heard silence. The RESPONSE
//! side is
//! a different member with a different documented rule — "if the value begins
//! with `audio/`, Amazon Lex V2 returns speech in the response", whose accepted
//! values include `audio/*` — so the loose prefix holds there and is pinned here
//! too, alongside the closed request-side list, so the two cannot be confused
//! again.

use bytes::Bytes;
use serde_json::Value;

use crate::harness::Emulator;

/// What the service owes a request that declares a given `requestContentType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// The input is text this runtime interprets: the turn is taken, in the
    /// `Text` input mode.
    Turn,
    /// The input is one of the LINEAR PCM encodings the member lists: the turn
    /// is taken from what is heard in the samples, in the `Speech` input mode.
    SpokenTurn,
    /// The input is the OPUS encoding the member lists, whose frames are a
    /// codec's and not a layout's: this emulator reads no samples out of it, so
    /// the request is answered as one it does not serve rather than as a turn
    /// that heard silence.
    Unreadable,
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
            Owed::SpokenTurn,
        ),
        (
            "the x-l16 spelling of PCM",
            "audio/x-l16; sample-rate=16000; channel-count=1",
            Owed::SpokenTurn,
        ),
        (
            "the lpcm spelling of PCM",
            "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; \
             is-big-endian=false",
            Owed::SpokenTurn,
        ),
        (
            "the Opus prefix",
            "audio/x-cbr-opus-with-preamble;preamble-size=0;bit-rate=256000;\
             frame-size-milliseconds=4",
            Owed::Unreadable,
        ),
        (
            "a listed audio prefix with none of its parameters",
            "audio/lpcm",
            Owed::SpokenTurn,
        ),
        (
            "a listed audio prefix in upper case",
            "AUDIO/L16; RATE=16000; CHANNELS=1",
            Owed::SpokenTurn,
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
            Owed::Turn | Owed::SpokenTurn => (200, None),
            Owed::Unreadable => (424, Some("DependencyFailedException")),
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
        // Which mode the turn ran in follows the format the request declared,
        // and nothing else: "indicates whether the input mode to the operation
        // was text, speech, or from a touch-tone keypad".
        let expected_mode = match owed {
            Owed::Turn => Some("Text"),
            Owed::SpokenTurn => Some("Speech"),
            Owed::Unreadable | Owed::Refusal => None,
        };
        if let Some(expected_mode) = expected_mode {
            let reported = reply.header("x-amz-lex-input-mode");
            assert_eq!(
                reported.as_deref(),
                Some(expected_mode),
                "case {case:?} ({content_type:?}): expected the input mode {expected_mode:?}, \
                 got {reported:?}"
            );
        }

        if owed == Owed::Refusal {
            // The refusal is the fixed sentence Amazon Lex V2 words this class
            // with, carrying the media type the request declared — the one datum
            // that varies — and nothing else.
            let message = reply.error_message();
            let expected = format!("Unsupported content type {content_type}");
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
        if owed == Owed::Unreadable {
            // The refusal says which encodings ARE read, so the caller can send
            // the utterance in one of them — it is not the sentence an unlisted
            // content type gets.
            let message = reply.error_message();
            assert!(
                message.contains("audio/lpcm"),
                "case {case:?}: expected the refusal to name the encodings that are read, \
                 got {message:?}"
            );
        }

        // Only a turn that was TAKEN leaves a session behind: a refused request
        // changes nothing, whichever error it answered with.
        let after = emulator.send("GET", &path, None).await;
        let expected_after = match owed {
            Owed::Turn | Owed::SpokenTurn => 200,
            Owed::Unreadable | Owed::Refusal => 404,
        };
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
/// `audio/…` value asks for speech. The locale here was built with no
/// `voiceSettings`, so there is no voice to speak it in and each of those values
/// is refused for that reason, while the text value is served.
#[tokio::test]
async fn any_audio_response_content_type_asks_for_speech() {
    // (case, responseContentType, the status owed) — the model's own accepted
    // values for the member, plus one the loose prefix covers but the list does
    // not spell out, and the text value.
    let rows: [(&str, &str, u16); 6] = [
        ("the mpeg value the member lists", "audio/mpeg", 400),
        ("the ogg value", "audio/ogg", 400),
        ("the pcm value", "audio/pcm", 400),
        ("the wildcard, which defaults to mpeg", "audio/*", 400),
        (
            "an audio type the prefix covers without the list naming it",
            "audio/flac",
            400,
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
            let message = reply.error_message();
            let expected = "Invalid Request: Speech output is not supported without voice settings";
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}
