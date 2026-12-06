// SPDX-License-Identifier: CC0-1.0

//! The ONE `responseContentType` rule the operations that take the member share.
//!
//! The RULE, from the member's own documentation
//! (`smithy_query(query="doc",shape="RecognizeUtteranceRequest",member="responseContentType")`:
//! "the following are the accepted values: audio/mpeg, audio/ogg, audio/pcm (16
//! KHz), audio/* (defaults to mpeg), text/plain; charset=utf-8" and "if the
//! value is `text/plain;charset=utf-8`, Amazon Lex V2 returns text in the
//! response"): the operations that take a `responseContentType` resolve it the
//! same way for the same value — an absent value is the text value, an accepted
//! text value is served and reported back as the response's `contentType`, an
//! accepted audio value asks for synthesized speech, and any other value is none
//! of the accepted ones.
//!
//! The locale this suite addresses was built with NO `voiceSettings`, so it has
//! no voice to speak in and every accepted audio value is refused for that one
//! reason, identically through both operations. A locale that HAS a voice serves
//! those same values, which the crate's `speech_turn` suite drives end to end.
//!
//! What the suites beside this one assert is what each operation answers; what
//! this one asserts is that they AGREE — the defaulting, the status, the modelled
//! shape and the refusal sentence included — because the rule is resolved in one
//! place and only the error channel each refusal travels is per-operation. The
//! table spans the classes the accepted-values list divides the member into, and
//! every row is driven through both operations that take it as a request value.

use serde_json::json;

use crate::harness::{response_content_type_not_accepted, Emulator, Reply};

/// The bot, alias and locale the fixture addresses: a built locale is what a
/// call needs, so what each row is answered for is the content type it asks for.
const BOT_ID: &str = "ABCDEFGHIJ";
const ALIAS_ID: &str = "TSTALIASID";
const LOCALE_ID: &str = "en_US";

/// The `requestContentType` a text utterance declares: the model's "Text format
/// — text/plain; charset=utf-8" (`RecognizeUtteranceRequest$requestContentType`).
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// The accepted value that is not speech, which is also what an absent
/// `responseContentType` resolves to.
const TEXT_CONTENT_TYPE: &str = "text/plain;charset=utf-8";

/// How Amazon Lex V2 refuses a spoken answer from a locale with no voice to
/// speak in: the whole sentence is fixed text, naming neither the locale nor the
/// content type asked for.
const SPEECH_WITHOUT_VOICE: &str =
    "Invalid Request: Speech output is not supported without voice settings";

/// What one `responseContentType` value is answered with, in the form both
/// operations can be compared in.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// Served: the content type the response reports back ("the same as the type
    /// specified in the responseContentType field in the request").
    Reported(String),
    /// Refused: the status, the modelled error shape and the one sentence.
    Refused {
        status: u16,
        shape: String,
        message: String,
    },
}

/// A value that is served, reported back as `content_type`.
fn reported(content_type: &str) -> Answer {
    Answer::Reported(content_type.to_string())
}

/// An accepted value that asks for speech, from a locale built with no voice to
/// speak in: the caller's to fix, so the modelled `ValidationException` at HTTP
/// 400, with the one fixed sentence whatever audio value was asked for.
fn speech(_value: &str) -> Answer {
    Answer::Refused {
        status: 400,
        shape: "ValidationException".to_string(),
        message: SPEECH_WITHOUT_VOICE.to_string(),
    }
}

/// A value that is none of the accepted ones: the caller's to fix, so the
/// modelled `ValidationException` at HTTP 400.
fn unaccepted(value: &str) -> Answer {
    Answer::Refused {
        status: 400,
        shape: "ValidationException".to_string(),
        message: response_content_type_not_accepted(value),
    }
}

/// The classes of value the member's accepted-values list divides it into:
/// (case, what the request asks for, what the rule owes it).
fn rows() -> Vec<(&'static str, Option<&'static str>, Answer)> {
    vec![
        (
            "no responseContentType at all, which is the text value",
            None,
            reported(TEXT_CONTENT_TYPE),
        ),
        (
            "the text value as the member writes it",
            Some("text/plain; charset=utf-8"),
            reported("text/plain; charset=utf-8"),
        ),
        (
            "the text value without the space before its parameter",
            Some(TEXT_CONTENT_TYPE),
            reported(TEXT_CONTENT_TYPE),
        ),
        (
            "the text value in upper case, as a media type is compared",
            Some("TEXT/PLAIN; CHARSET=UTF-8"),
            reported("TEXT/PLAIN; CHARSET=UTF-8"),
        ),
        ("mpeg speech", Some("audio/mpeg"), speech("audio/mpeg")),
        ("ogg speech", Some("audio/ogg"), speech("audio/ogg")),
        ("pcm speech", Some("audio/pcm"), speech("audio/pcm")),
        (
            "speech in whichever format the service picks",
            Some("audio/*"),
            speech("audio/*"),
        ),
        (
            "speech asked for in upper case",
            Some("AUDIO/PCM"),
            speech("AUDIO/PCM"),
        ),
        (
            "a media type of another type entirely",
            Some("application/json"),
            unaccepted("application/json"),
        ),
        (
            "a text media type that is not the listed subtype",
            Some("text/html"),
            unaccepted("text/html"),
        ),
        (
            "the listed media type with a charset it does not list",
            Some("text/plain; charset=utf-16"),
            unaccepted("text/plain; charset=utf-16"),
        ),
        (
            "the audio type with no format behind it",
            Some("audio/"),
            unaccepted("audio/"),
        ),
        (
            "a value that is no media type at all",
            Some("banana"),
            unaccepted("banana"),
        ),
    ]
}

/// RULE: the operations that take a `responseContentType` resolve the member in
/// one place, so for the same value they answer the same way — the same default
/// for an absent value, the same echoed content type for a served one, and the
/// same status, modelled shape and sentence for a refused one.
#[tokio::test]
async fn the_operations_that_take_a_response_content_type_answer_it_the_same_way() {
    let emulator = Emulator::new();
    emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE_ID);

    for (index, (case, value, owed)) in rows().into_iter().enumerate() {
        let by_put_session = answer(&put_session(&emulator, index, value).await);
        let by_recognize_utterance = answer(&recognize_utterance(&emulator, index, value).await);

        assert_eq!(
            by_put_session, owed,
            "case {case:?} ({value:?}): PutSession must answer {owed:?}, got {by_put_session:?}"
        );
        assert_eq!(
            by_recognize_utterance, owed,
            "case {case:?} ({value:?}): RecognizeUtterance must answer {owed:?}, got \
             {by_recognize_utterance:?}"
        );
        assert_eq!(
            by_put_session, by_recognize_utterance,
            "case {case:?} ({value:?}): the operations that take the member must answer the same \
             way for the same value, got PutSession {by_put_session:?} and RecognizeUtterance \
             {by_recognize_utterance:?}"
        );
    }
}

/// The reply reduced to what the rule decides: the reported content type of a
/// served call, or the status, shape and sentence of a refused one.
fn answer(reply: &Reply) -> Answer {
    if reply.status == 200 {
        return Answer::Reported(reply.header("content-type").unwrap_or_default());
    }
    Answer::Refused {
        status: reply.status,
        shape: reply.error_type(),
        message: reply.error_message(),
    }
}

/// Drive `PutSession`, which binds the member with
/// `@httpHeader("ResponseContentType")`.
async fn put_session(emulator: &Emulator, index: usize, value: Option<&str>) -> Reply {
    let headers: Vec<(&str, &str)> = value
        .map(|value| vec![("ResponseContentType", value)])
        .unwrap_or_default();
    emulator
        .send_with_headers(
            "POST",
            &session_path(&format!("session-{index}")),
            Some(json!({"sessionState": {"dialogAction": {"type": "Delegate"}}})),
            &headers,
        )
        .await
}

/// Drive `RecognizeUtterance`, which binds the same member with
/// `@httpHeader("Response-Content-Type")` and carries its utterance as the
/// request payload.
async fn recognize_utterance(emulator: &Emulator, index: usize, value: Option<&str>) -> Reply {
    let headers: Vec<(&str, &str)> = value
        .map(|value| vec![("Response-Content-Type", value)])
        .unwrap_or_default();
    emulator
        .send_raw(
            "POST",
            &format!("{}/utterance", session_path(&format!("utterance-{index}"))),
            bytes::Bytes::from_static(b"hello"),
            TEXT_REQUEST_CONTENT_TYPE,
            &headers,
        )
        .await
}

/// The session URI one row's call is addressed to.
fn session_path(session_id: &str) -> String {
    format!("/bots/{BOT_ID}/botAliases/{ALIAS_ID}/botLocales/{LOCALE_ID}/sessions/{session_id}")
}
