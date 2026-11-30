// SPDX-License-Identifier: CC0-1.0

//! `requestAttributes` belongs to the ONE call that sent it.
//!
//! The member is "request-specific information passed between the client
//! application and Amazon Lex V2"
//! (`smithy_query(query="doc", shape="RecognizeTextRequest",
//! member="requestAttributes")`, and the same sentence on
//! `PutSessionRequest$requestAttributes` and `ConfigurationEvent`), and every
//! response that reports it back documents it as "The attributes sent in the
//! request" (`RecognizeTextResponse`, `RecognizeUtteranceResponse` and
//! `IntentResultEvent`; `PutSessionResponse` says "the same as the
//! `requestAttribute` parameter in the call to the `PutSession` operation").
//!
//! THE RULE this suite pins, over a table of call sequences rather than one
//! conversation: a call that reports `requestAttributes` reports exactly the map
//! ITS OWN request carried — the empty map for a request that carried none —
//! whatever an earlier call of the same session carried, and whichever of the
//! three doors the call came through. That is what separates it from
//! `sessionState.sessionAttributes`, the map the model documents as carried
//! across the turns of a conversation.
//!
//! The three doors are driven against ONE session per row, so what a row proves
//! is that nothing of the member survives from one call to the next: not within
//! an encoding, and not across them.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{gzip_base64, Emulator};

/// The text `requestContentType` the model lists ("Text format — `text/plain;
/// charset=utf-8`").
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// A sample utterance the harness's bot authors on its intent, so the turns of a
/// row are ordinary matched turns.
const UTTERANCE: &str = "I want to order a pizza";

/// The header both encodings that carry the member on the wire use.
const ATTRIBUTES_HEADER: &str = "x-amz-lex-request-attributes";

/// Which operation one call of a row goes through: the three the model gives both
/// a `requestAttributes` input member and a `requestAttributes` of its response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    /// `PutSession`: the member in the JSON body, reported back on the header.
    PutSession,
    /// `RecognizeText`: the member in the JSON body, reported back in the body.
    RecognizeText,
    /// `RecognizeUtterance`: the member on a gzip-then-base64 request header,
    /// reported back on the same header.
    RecognizeUtterance,
}

impl Door {
    fn name(self) -> &'static str {
        match self {
            Self::PutSession => "PutSession",
            Self::RecognizeText => "RecognizeText",
            Self::RecognizeUtterance => "RecognizeUtterance",
        }
    }
}

/// Drive one call through `door` carrying `attributes` (`None` sends the member
/// not at all), and answer what it reported for `requestAttributes` — `None` for
/// a response that reports the member not at all.
///
/// An empty collection has no header form in this service (the response members
/// are optional `NonEmptyString`s), so a door that answers on the header reports
/// nothing for an empty map; the JSON-bodied `RecognizeText` reports the map it
/// was sent as it was sent.
async fn call(
    emulator: &Emulator,
    door: Door,
    session_path: &str,
    case: &str,
    attributes: Option<&Value>,
) -> Option<Value> {
    let reply = match door {
        Door::PutSession => {
            let mut body = json!({"sessionState": {"dialogAction": {"type": "Delegate"}}});
            if let Some(attributes) = attributes {
                body["requestAttributes"] = attributes.clone();
            }
            emulator.send("POST", session_path, Some(body)).await
        }
        Door::RecognizeText => {
            let mut body = json!({"text": UTTERANCE});
            if let Some(attributes) = attributes {
                body["requestAttributes"] = attributes.clone();
            }
            emulator
                .send("POST", &format!("{session_path}/text"), Some(body))
                .await
        }
        Door::RecognizeUtterance => {
            let encoded = attributes.map(|attributes| gzip_base64(&attributes.to_string()));
            let headers: Vec<(&str, &str)> = encoded
                .as_deref()
                .map(|value| vec![(ATTRIBUTES_HEADER, value)])
                .unwrap_or_default();
            emulator
                .send_raw(
                    "POST",
                    &format!("{session_path}/utterance"),
                    Bytes::from(UTTERANCE),
                    TEXT_REQUEST_CONTENT_TYPE,
                    &headers,
                )
                .await
        }
    };
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: {} carrying {attributes:?} must succeed, got {} {:?}",
        door.name(),
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    match door {
        Door::RecognizeText => reply.json().get("requestAttributes").cloned(),
        _ => reply.lex_header(ATTRIBUTES_HEADER),
    }
}

/// One call of a row: the door it goes through and the map it carries.
type Step = (Door, Option<Value>);

/// The empty map, which is what "no attributes" normalises to across the two
/// encodings.
fn none() -> Value {
    json!({})
}

/// The table: each row is a sequence of calls against ONE session. The rows
/// differ along the encoding each call uses, whether a call carries the member at
/// all, how many keys it carries, the character classes of its keys and values,
/// and whether the call before it carried other keys, the same keys or none.
fn rows() -> Vec<(&'static str, &'static str, Vec<Step>)> {
    vec![
        (
            "a turn whose keys differ from the turn before it",
            "text-other-keys",
            vec![
                (Door::RecognizeText, Some(json!({"channel": "web"}))),
                (Door::RecognizeText, Some(json!({"turn": "2"}))),
            ],
        ),
        (
            "a turn carrying none after a turn that carried some",
            "text-then-none",
            vec![
                (Door::RecognizeText, Some(json!({"channel": "web"}))),
                (Door::RecognizeText, None),
            ],
        ),
        (
            "the same sequence through the utterance encoding",
            "utterance-then-none",
            vec![
                (Door::RecognizeUtterance, Some(json!({"channel": "web"}))),
                (Door::RecognizeUtterance, None),
            ],
        ),
        (
            "a session created with attributes, then calls carrying none",
            "seeded-then-none",
            vec![
                (Door::PutSession, Some(json!({"seeded": "1"}))),
                (Door::RecognizeText, None),
                (Door::RecognizeUtterance, None),
                (Door::PutSession, None),
            ],
        ),
        (
            "a session created without attributes, then calls carrying some",
            "bare-then-attributes",
            vec![
                (Door::PutSession, None),
                (Door::RecognizeText, Some(json!({"channel": "web"}))),
                (Door::PutSession, Some(json!({"other": "2"}))),
            ],
        ),
        (
            "every door in one conversation, each carrying its own map",
            "every-door",
            vec![
                (Door::RecognizeText, Some(json!({"a": "1"}))),
                (Door::RecognizeUtterance, Some(json!({"b": "2"}))),
                (Door::PutSession, Some(json!({"c": "3"}))),
                (Door::RecognizeText, Some(json!({"a": "4"}))),
            ],
        ),
        (
            "several keys, with non-ASCII keys and values",
            "non-ascii",
            vec![
                (
                    Door::RecognizeText,
                    Some(json!({"canal": "téléphone", "étape": "2", "tier": "gold"})),
                ),
                (Door::RecognizeUtterance, Some(json!({"x": "1"}))),
            ],
        ),
        (
            "an empty map sent explicitly, after one that carried keys",
            "empty-map",
            vec![
                (Door::RecognizeText, Some(json!({"channel": "web"}))),
                (Door::RecognizeText, Some(none())),
                (Door::RecognizeUtterance, Some(none())),
            ],
        ),
    ]
}

/// RULE: every call reports exactly the `requestAttributes` its own request
/// carried, whatever the calls before it in the same session carried.
#[tokio::test]
async fn a_call_reports_the_request_attributes_its_own_request_carried() {
    let (emulator, bot) = Emulator::with_bot().await;

    for (case, session_id, steps) in rows() {
        let path = bot.session_path(session_id);
        for (position, (door, attributes)) in steps.iter().enumerate() {
            let reported = call(&emulator, *door, &path, case, attributes.as_ref()).await;

            // The rule, read across the two encodings: a map and "no attributes"
            // mean the same thing however the door spells the absence.
            let expected = attributes.clone().unwrap_or_else(none);
            let actual = reported.clone().unwrap_or_else(none);
            assert_eq!(
                actual,
                expected,
                "case {case:?} call {position} through {}: expected the attributes this \
                 request carried ({expected}), got {actual}",
                door.name()
            );

            // A request that carried no attributes is answered with nothing an
            // earlier call left. HOW that absence is spelled is the door's: the
            // JSON-bodied door always carries the member, so it reports the
            // empty map, while an empty collection has no header form at all.
            if attributes.is_none() {
                let expected = match door {
                    Door::RecognizeText => Some(none()),
                    _ => None,
                };
                assert_eq!(
                    reported,
                    expected,
                    "case {case:?} call {position} through {}: a request that carried no \
                     attributes must report {expected:?}, got {reported:?}",
                    door.name()
                );
            }
        }
    }
}

/// RULE, from the other side: the attributes a call carries are not session
/// state — advancing the same session many times with many maps leaves the
/// session reporting the dialog it reached and nothing of those maps, so the
/// LAST call's map is all any response carries.
#[tokio::test]
async fn request_attributes_are_not_part_of_the_session_a_later_call_reads() {
    let (emulator, bot) = Emulator::with_bot().await;
    let path = bot.session_path("not-session-state");
    let case = "a conversation of several turns, each carrying its own attributes";

    // Each turn carries a key no other turn carries, so a map that leaked would
    // show up as an extra key rather than as a changed value.
    for turn in 1..=4u32 {
        let attributes = json!({format!("turn{turn}"): turn.to_string()});
        let reported = call(
            &emulator,
            Door::RecognizeText,
            &path,
            case,
            Some(&attributes),
        )
        .await;
        assert_eq!(
            reported.as_ref(),
            Some(&attributes),
            "case {case:?}: turn {turn} must report only its own attributes, got {reported:?}"
        );
    }

    // The session itself: `GetSession` reports "information about the session",
    // and the member is none of it — what it reports is the dialog the turns
    // reached, with no attribute map among its members.
    let read = emulator.send("GET", &path, None).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: the session the turns advanced must be readable, got {} {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    let session = read.json();
    assert!(
        session.get("requestAttributes").is_none(),
        "case {case:?}: a read of the session reports no requestAttributes member, got {session}"
    );
    assert!(
        session.pointer("/sessionState/dialogAction/type").is_some(),
        "case {case:?}: the session still reports the dialog the turns reached, got {session}"
    );

    // And a turn carrying none, after four that carried some, reports the empty
    // map rather than any of theirs.
    let bare = call(&emulator, Door::RecognizeText, &path, case, None).await;
    assert_eq!(
        bare,
        Some(none()),
        "case {case:?}: a turn carrying no attributes reports the empty map after turns \
         that carried some, got {bare:?}"
    );
}
