// SPDX-License-Identifier: CC0-1.0

//! Which `responseContentType` values the operations that take one accept.
//!
//! The RULE, from the member's own documentation
//! (`smithy_query(query="doc",shape="RecognizeUtteranceRequest",member="responseContentType")`:
//! "the following are the accepted values: audio/mpeg, audio/ogg, audio/pcm (16
//! KHz), audio/* (defaults to mpeg), text/plain; charset=utf-8"): a
//! `responseContentType` is accepted only when it is one of them — an `audio/`
//! media type, which asks for synthesized speech, or `text/plain` with the utf-8
//! charset, which asks for text — and any other value is refused with the
//! modelled `ValidationException` (HTTP 400) rather than served as text and
//! echoed back as the response's `contentType`.
//!
//! The locale these rows address was built with no `voiceSettings`, so it has no
//! voice to speak in and an accepted AUDIO value is refused for that reason, with
//! the sentence Amazon Lex V2 words it with; a locale that has a voice serves
//! those same values, which the crate's `speech_turn` suite drives end to end.
//!
//! The table below spans that class — the listed text spellings, every listed
//! audio format, media types of other types and subtypes, the listed media type
//! with a charset it does not list, a value that is no media type at all — and
//! drives each row through BOTH operations that take the member as a request
//! value, because they answer the same way for the same value.

use serde_json::json;

use crate::harness::{response_content_type_not_accepted, session_absent, Emulator};

/// The bot, alias and locale the fixture addresses: a built locale is what a
/// turn needs, so what each row is answered for is the content type it asks for.
const BOT_ID: &str = "ABCDEFGHIJ";
const ALIAS_ID: &str = "TSTALIASID";
const LOCALE_ID: &str = "en_US";

/// The `requestContentType` a text utterance declares: the model's "Text format
/// — text/plain; charset=utf-8" (`RecognizeUtteranceRequest$requestContentType`).
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// What the operations owe a `responseContentType` of one row's class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// One of the accepted text spellings: served, and reported back verbatim as
    /// the response's `contentType` ("the same as the type specified in the
    /// responseContentType field in the request").
    Text,
    /// One of the accepted audio values: a value the operation takes, asked of a
    /// locale with no voice to speak in, so it is refused with the sentence
    /// Amazon Lex V2 words that misconfiguration with.
    Speech,
    /// None of the accepted values: the modelled `ValidationException`.
    Unaccepted,
}

/// How Amazon Lex V2 refuses a spoken answer from a locale with no voice to
/// speak in: the whole sentence is fixed text.
const SPEECH_WITHOUT_VOICE: &str =
    "Invalid Request: Speech output is not supported without voice settings";

impl Owed {
    fn status(self) -> u16 {
        match self {
            Owed::Text => 200,
            Owed::Speech | Owed::Unaccepted => 400,
        }
    }

    fn error_shape(self) -> Option<&'static str> {
        match self {
            Owed::Text => None,
            Owed::Speech | Owed::Unaccepted => Some("ValidationException"),
        }
    }
}

/// The classes of `responseContentType` value, as the member's accepted-values
/// list divides them: (case, the value a request asks for, what is owed).
fn rows() -> Vec<(&'static str, &'static str, Owed)> {
    vec![
        (
            "the text value as the member writes it",
            "text/plain; charset=utf-8",
            Owed::Text,
        ),
        (
            "the text value without the space before its parameter",
            "text/plain;charset=utf-8",
            Owed::Text,
        ),
        (
            "the text value in upper case, as a media type is compared",
            "TEXT/PLAIN; CHARSET=UTF-8",
            Owed::Text,
        ),
        ("mpeg speech", "audio/mpeg", Owed::Speech),
        ("ogg speech", "audio/ogg", Owed::Speech),
        ("pcm speech", "audio/pcm", Owed::Speech),
        // The listed value that leaves the format to the service — "audio/*
        // (defaults to mpeg)".
        ("speech in whichever format the service picks", "audio/*", Owed::Speech),
        (
            "a media type of another type entirely",
            "application/json",
            Owed::Unaccepted,
        ),
        ("a video media type", "video/mp4", Owed::Unaccepted),
        (
            "a text media type that is not the listed subtype",
            "text/html",
            Owed::Unaccepted,
        ),
        (
            "the listed media type with a charset it does not list",
            "text/plain; charset=utf-16",
            Owed::Unaccepted,
        ),
        (
            "the audio type with no format behind it",
            "audio/",
            Owed::Unaccepted,
        ),
        ("a value that is no media type at all", "banana", Owed::Unaccepted),
    ]
}

/// RULE: `RecognizeUtterance` serves only the values its `responseContentType`
/// lists as accepted, and refuses any other with the modelled
/// `ValidationException` — leaving no session behind, so nothing of a refused
/// turn was taken.
#[tokio::test]
async fn recognize_utterance_serves_only_the_accepted_response_content_types() {
    let emulator = Emulator::new();
    emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE_ID);

    for (index, (case, value, owed)) in rows().into_iter().enumerate() {
        let session_id = format!("utterance-{index}");
        let path = format!(
            "/bots/{BOT_ID}/botAliases/{ALIAS_ID}/botLocales/{LOCALE_ID}/sessions/{session_id}"
        );
        let reply = emulator
            .send_raw(
                "POST",
                &format!("{path}/utterance"),
                bytes::Bytes::from_static(b"hello"),
                TEXT_REQUEST_CONTENT_TYPE,
                &[("Response-Content-Type", value)],
            )
            .await;
        assert_eq!(
            reply.status,
            owed.status(),
            "case {case:?} ({value:?}): expected HTTP {}, got {} {:?}",
            owed.status(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        check(case, value, owed, &reply);
        check_persistence(&emulator, case, value, owed, &path, &session_id).await;
    }
}

/// RULE: the same values, and the same two refusals, from the sibling operation
/// that takes the same member — `PutSession`, whose response reports "the same
/// as the type specified in the responseContentType field in the request".
#[tokio::test]
async fn put_session_serves_only_the_accepted_response_content_types() {
    let emulator = Emulator::new();
    emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE_ID);

    for (index, (case, value, owed)) in rows().into_iter().enumerate() {
        let session_id = format!("session-{index}");
        let path = format!(
            "/bots/{BOT_ID}/botAliases/{ALIAS_ID}/botLocales/{LOCALE_ID}/sessions/{session_id}"
        );
        let reply = emulator
            .send_with_headers(
                "POST",
                &path,
                Some(json!({"sessionState": {"dialogAction": {"type": "Delegate"}}})),
                // `PutSession` binds the member with @httpHeader(ResponseContentType).
                &[("ResponseContentType", value)],
            )
            .await;
        assert_eq!(
            reply.status,
            owed.status(),
            "case {case:?} ({value:?}): expected HTTP {}, got {} {:?}",
            owed.status(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        check(case, value, owed, &reply);
        check_persistence(&emulator, case, value, owed, &path, &session_id).await;
    }
}

/// What the reply owes for one row: the echoed content type of a served value,
/// or the modelled error shape and — where this service words the refusal itself
/// — the sentence it is worded with.
fn check(case: &str, value: &str, owed: Owed, reply: &crate::harness::Reply) {
    match owed {
        Owed::Text => assert_eq!(
            reply.header("content-type").as_deref(),
            Some(value),
            "case {case:?}: the response reports back the content type that was asked for"
        ),
        Owed::Speech | Owed::Unaccepted => {
            let shape = owed.error_shape().expect("a refusal names a shape");
            assert_eq!(
                reply.error_type(),
                shape,
                "case {case:?} ({value:?}): expected the modelled {shape}, got {:?}",
                reply.json()
            );
            let sentence = match owed {
                Owed::Speech => SPEECH_WITHOUT_VOICE.to_string(),
                _ => response_content_type_not_accepted(value),
            };
            assert_eq!(
                reply.error_message(),
                sentence,
                "case {case:?}: expected the sentence {sentence:?}, got {:?}",
                reply.error_message()
            );
        }
    }
}

/// A served value leaves the session it was asked for; a refused one leaves
/// nothing, so the session is still absent.
async fn check_persistence(
    emulator: &Emulator,
    case: &str,
    value: &str,
    owed: Owed,
    path: &str,
    session_id: &str,
) {
    let read = emulator.send("GET", path, None).await;
    match owed {
        Owed::Text => assert_eq!(
            read.status,
            200,
            "case {case:?}: the served turn is in the session GetSession reports, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        ),
        Owed::Speech | Owed::Unaccepted => {
            assert_eq!(
                read.status, 404,
                "case {case:?} ({value:?}): a refused call persists nothing, got {} {:?}",
                read.status,
                String::from_utf8_lossy(&read.body)
            );
            assert_eq!(
                read.error_message(),
                session_absent(session_id),
                "case {case:?}: the absent session is worded as this runtime words it"
            );
        }
    }
}
