// SPDX-License-Identifier: CC0-1.0

//! What a `sessionState` a CALLER supplies has to satisfy before this runtime
//! stores it — and that it satisfies the same thing at every door.
//!
//! `PutSession` "sets the state of the session with the user", and both
//! recognitions fold the dialog state a request carries into the session they
//! advance, so in all three cases the state is a client's assertion about a
//! conversation with ONE bot rather than something the runtime derived. What
//! makes such a state storable is therefore a property of the STATE, not of the
//! operation or of the encoding that delivered it.
//!
//! The rules under test, each over a TABLE of states driven through EVERY door
//! that takes one — `PutSession` and `RecognizeText` in a JSON body,
//! `RecognizeUtterance` in its gzipped, base64-encoded `x-amz-lex-session-state`
//! header:
//!
//! 1. The state names resources the addressed bot locale declares: the intent it
//!    names has to be an intent of that locale, and the slot an `ElicitSlot`
//!    elicits has to be a slot of that intent. One that does not is HTTP 400
//!    `ValidationException` in Amazon Lex V2's own words — the sentence the
//!    operation that answered it words, which for a recognition names the
//!    rejected name itself ([`Undeclared::sentence`]) — and stores nothing, so
//!    no session comes into existence for it. The same rule over the names the
//!    state's `runtimeHints` are keyed by is driven through these same doors in
//!    `runtime_hint_names.rs`.
//! 2. Every constraint the model states INSIDE `SessionState` holds whichever
//!    encoding carried the structure, so one value is one answer at all three
//!    doors.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{gzip_base64, Emulator, Reply, INTENT, SLOT};

/// The text `requestContentType` `RecognizeUtterance` accepts ("Text format —
/// `text/plain; charset=utf-8`").
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// The intent the control plane adds to every locale it creates, which a seeded
/// state may therefore name without the suite authoring it.
const FALLBACK_INTENT: &str = "FallbackIntent";

/// The utterance a recognition carries while the subject under test is the
/// dialog state beside it.
pub(crate) const UTTERANCE: &str = "I want to order a pizza";

/// A name no intent of the fixture bot declares.
pub(crate) const UNDECLARED_INTENT: &str = "NoSuchIntent";

/// A name no slot of the fixture bot's intent declares.
pub(crate) const UNDECLARED_SLOT: &str = "NoSuchSlot";

/// Which half of a caller-supplied `sessionState` named something the locale
/// does not define, and the name it wrote: together, the refusal a row owes.
///
/// The two are kept together because the SENTENCE a door answers depends on
/// both: `PutSession` states the half, the recognitions state the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Undeclared<'a> {
    /// The state names an intent the locale does not declare.
    Intent(&'a str),
    /// The state names a slot the intent it names it under does not declare.
    Slot(&'a str),
}

impl Undeclared<'_> {
    /// The sentence `door` answers this refusal with.
    ///
    /// `PutSession` "sets the state of the session with the user" and answers one
    /// fixed sentence per half of the state. The recognitions, which carry a
    /// state alongside an utterance, answer the longer sentence that NAMES what
    /// was rejected, with the name taken from the request — so the same state is
    /// refused for the same reason at every door, worded as the operation that
    /// answered it words it.
    pub(crate) fn sentence(self, door: Door) -> String {
        match (door, self) {
            (Door::PutSession, Self::Intent(_)) => "The intent is invalid.".to_string(),
            (Door::PutSession, Self::Slot(_)) => "The slot is invalid.".to_string(),
            (_, Self::Intent(name)) => format!(
                "Invalid Request: The intent name {name} isn't valid. \
                 Provide a valid intent and try the request again."
            ),
            (_, Self::Slot(name)) => format!(
                "Invalid Request: The slot name {name} isn't valid. \
                 Provide a valid slot and try the request again."
            ),
        }
    }
}

/// Every door a caller-supplied `sessionState` arrives through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    /// `PutSession`, which carries the state in its JSON body.
    PutSession,
    /// `RecognizeText`, which carries it in its JSON body beside the text.
    RecognizeText,
    /// `RecognizeUtterance`, which carries it on a gzipped, base64-encoded
    /// header beside the utterance as a payload.
    RecognizeUtterance,
}

/// Every door, so a table is driven through all of them rather than through the
/// one that happened to be reported.
pub(crate) const DOORS: [Door; 3] = [
    Door::PutSession,
    Door::RecognizeText,
    Door::RecognizeUtterance,
];

impl Door {
    /// The operation's own name, for the case each assertion reports.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::PutSession => "PutSession",
            Self::RecognizeText => "RecognizeText",
            Self::RecognizeUtterance => "RecognizeUtterance",
        }
    }

    /// A session id of this door's own, so each door's row drives a session
    /// nothing else touched.
    pub(crate) fn session_id(self, index: usize) -> String {
        match self {
            Self::PutSession => format!("put-{index}"),
            Self::RecognizeText => format!("text-{index}"),
            Self::RecognizeUtterance => format!("utterance-{index}"),
        }
    }
}

/// Deliver `state` to the session `path` addresses through `door`.
pub(crate) async fn deliver(emulator: &Emulator, path: &str, door: Door, state: &Value) -> Reply {
    match door {
        Door::PutSession => {
            emulator
                .send("POST", path, Some(json!({"sessionState": state})))
                .await
        }
        Door::RecognizeText => {
            emulator
                .send(
                    "POST",
                    &format!("{path}/text"),
                    Some(json!({"text": UTTERANCE, "sessionState": state})),
                )
                .await
        }
        Door::RecognizeUtterance => {
            emulator
                .send_raw(
                    "POST",
                    &format!("{path}/utterance"),
                    Bytes::from_static(UTTERANCE.as_bytes()),
                    TEXT_REQUEST_CONTENT_TYPE,
                    &[(
                        "x-amz-lex-session-state",
                        gzip_base64(&state.to_string()).as_str(),
                    )],
                )
                .await
        }
    }
}

/// Rule 1: the states a bot locale admits and the ones it refuses, at every
/// door, each refused in the words the door that answered it uses.
///
/// The rows differ along everything the rule generalises over: whether the state
/// names an intent at all, whether that intent is one the locale declares (the
/// bot's own, the fallback intent the locale was created with, one it does not
/// declare, one differing from a declared name only in case), whether the step
/// elicits a slot, and whether the slot it names is one of that intent — and the
/// undeclared names differ from row to row, which is what shows the name in the
/// sentence is the request's.
#[tokio::test]
async fn a_supplied_dialog_state_must_name_what_the_locale_declares() {
    let lowercased = INTENT.to_lowercase();
    // A second undeclared name, so no row's sentence can be a constant.
    let another_undeclared_intent = "CancelRoom";
    // (case, sessionState, the refusal owed — None where the state is stored)
    let rows: Vec<(&str, Value, Option<Undeclared>)> = vec![
        (
            "no intent named at all",
            json!({"dialogAction": {"type": "Delegate"}}),
            None,
        ),
        (
            "an intent the locale declares",
            json!({"intent": {"name": INTENT, "state": "InProgress"}}),
            None,
        ),
        (
            "the fallback intent the locale was created with",
            json!({"intent": {"name": FALLBACK_INTENT}}),
            None,
        ),
        (
            "an intent the locale does not declare",
            json!({"intent": {"name": UNDECLARED_INTENT, "state": "InProgress"}}),
            Some(Undeclared::Intent(UNDECLARED_INTENT)),
        ),
        (
            "another intent the locale does not declare",
            json!({
                "dialogAction": {"type": "Delegate"},
                "intent": {"name": another_undeclared_intent},
            }),
            Some(Undeclared::Intent(another_undeclared_intent)),
        ),
        (
            "an intent differing from a declared one only in case",
            json!({"intent": {"name": lowercased}}),
            Some(Undeclared::Intent(&lowercased)),
        ),
        (
            "eliciting a slot of the intent it names",
            json!({
                "dialogAction": {"type": "ElicitSlot", "slotToElicit": SLOT},
                "intent": {"name": INTENT, "state": "InProgress"},
            }),
            None,
        ),
        (
            "eliciting a slot the intent does not declare",
            json!({
                "dialogAction": {"type": "ElicitSlot", "slotToElicit": UNDECLARED_SLOT},
                "intent": {"name": INTENT, "state": "InProgress"},
            }),
            Some(Undeclared::Slot(UNDECLARED_SLOT)),
        ),
        (
            "eliciting another slot the intent does not declare",
            json!({
                "dialogAction": {"type": "ElicitSlot", "slotToElicit": "Crust"},
                "intent": {"name": INTENT, "state": "InProgress"},
            }),
            Some(Undeclared::Slot("Crust")),
        ),
        (
            "an undeclared slot named by a step that elicits nothing",
            json!({
                "dialogAction": {"type": "Delegate", "slotToElicit": UNDECLARED_SLOT},
                "intent": {"name": INTENT, "state": "InProgress"},
            }),
            None,
        ),
        (
            "an elicited slot beside no intent, which names no slot to check",
            json!({"dialogAction": {"type": "ElicitSlot", "slotToElicit": UNDECLARED_SLOT}}),
            None,
        ),
    ];

    let (emulator, bot) = Emulator::with_bot().await;
    for (index, (case, state, refusal)) in rows.iter().enumerate() {
        for door in DOORS {
            let session_id = door.session_id(index);
            let path = bot.session_path(&session_id);
            let reply = deliver(&emulator, &path, door, state).await;
            let read = emulator.send("GET", &path, None).await;
            match refusal {
                None => {
                    assert_eq!(
                        reply.status,
                        200,
                        "case {case:?} through {}: the state names what the locale declares, \
                         got {} {:?}",
                        door.name(),
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                    assert_eq!(
                        read.status,
                        200,
                        "case {case:?} through {}: the stored state must be readable, got {}",
                        door.name(),
                        read.status
                    );
                }
                Some(undeclared) => {
                    assert_eq!(
                        reply.status,
                        400,
                        "case {case:?} through {}: expected HTTP 400, got {} {:?}",
                        door.name(),
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                    let error_type = reply.error_type();
                    assert!(
                        error_type.ends_with("ValidationException"),
                        "case {case:?} through {}: expected ValidationException, got \
                         {error_type:?}",
                        door.name()
                    );
                    let expected = undeclared.sentence(door);
                    let message = reply.error_message();
                    assert_eq!(
                        message,
                        expected,
                        "case {case:?} through {}: expected {expected:?}, got {message:?}",
                        door.name()
                    );
                    // A refused state stores nothing, so no session was started
                    // for it either.
                    assert_eq!(
                        read.status,
                        404,
                        "case {case:?} through {}: a refused state must create no session, \
                         got {} {:?}",
                        door.name(),
                        read.status,
                        String::from_utf8_lossy(&read.body)
                    );
                }
            }
        }
    }
}

/// Rule 1 again, on a conversation that is already under way: a refused state
/// leaves the session exactly as the last accepted one left it.
#[tokio::test]
async fn a_refused_state_leaves_a_live_session_untouched() {
    let (emulator, bot) = Emulator::with_bot().await;
    // (case, the state that is refused)
    let rows: [(&str, Value); 2] = [
        (
            "an intent the locale does not declare",
            json!({"intent": {"name": UNDECLARED_INTENT, "state": "InProgress"}}),
        ),
        (
            "an elicited slot the intent does not declare",
            json!({
                "dialogAction": {"type": "ElicitSlot", "slotToElicit": UNDECLARED_SLOT},
                "intent": {"name": INTENT, "state": "InProgress"},
            }),
        ),
    ];

    for (index, (case, state)) in rows.iter().enumerate() {
        for door in DOORS {
            let path = bot.session_path(&format!("live-{}-{index}", door.session_id(0)));
            let seeded = emulator
                .send(
                    "POST",
                    &path,
                    Some(json!({
                        "sessionState": {
                            "dialogAction": {"type": "Delegate"},
                            "intent": {"name": INTENT, "state": "InProgress"},
                            "sessionAttributes": {"marker": "seeded"},
                        },
                    })),
                )
                .await;
            assert_eq!(
                seeded.status,
                200,
                "case {case:?} through {}: seeding must succeed, got {} {:?}",
                door.name(),
                seeded.status,
                String::from_utf8_lossy(&seeded.body)
            );
            let before = emulator.send("GET", &path, None).await.json();

            let reply = deliver(&emulator, &path, door, state).await;
            assert_eq!(
                reply.status,
                400,
                "case {case:?} through {}: expected HTTP 400, got {} {:?}",
                door.name(),
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let after = emulator.send("GET", &path, None).await.json();
            assert_eq!(
                after.get("sessionState"),
                before.get("sessionState"),
                "case {case:?} through {}: the refused state must change nothing, got {after:?}",
                door.name()
            );
        }
    }
}

/// One active context, with the time to live and the name a row is about.
fn context(name: &str, seconds: i64, turns: i64) -> Value {
    json!({
        "name": name,
        "timeToLive": {"timeToLiveInSeconds": seconds, "turnsToLive": turns},
        "contextAttributes": {},
    })
}

/// A list of `count` distinct contexts, each inside every bound of its own
/// members.
fn contexts(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| context(&format!("c{index}"), 5, 1))
            .collect(),
    )
}

/// One context carrying `count` attributes, each inside its own bounds.
fn context_with_attributes(count: usize) -> Value {
    let attributes: serde_json::Map<String, Value> = (0..count)
        .map(|index| (format!("k{index}"), Value::from("v")))
        .collect();
    let mut context = context("c", 5, 1);
    context["contextAttributes"] = Value::Object(attributes);
    context
}

/// Rule 2: the constraints the model states inside `SessionState` are applied to
/// the structure whichever encoding carried it.
///
/// The catalog and every bound below are the model's own
/// (`smithy_query(query="shape", shape="ActiveContextTimeToLive")`:
/// `timeToLiveInSeconds` `@range(5..86400)`, `turnsToLive` `@range(1..20)`;
/// `shape="SessionState"`: `activeContexts` `ActiveContextsList`
/// `@length(0..20)`, `originatingRequestId` `NonEmptyString` `@length(min 1)`;
/// `shape="ActiveContext"`: `name` `ActiveContextName` `@length(1..100)`
/// `pattern ^([A-Za-z0-9]_?)+$`, `contextAttributes` `@length(0..10)`), and each
/// range is driven on both published bounds and one step past each.
#[tokio::test]
async fn a_modelled_constraint_inside_the_state_holds_at_every_encoding() {
    // (case, sessionState, the HTTP status owed)
    let rows: Vec<(&str, Value, u16)> = vec![
        (
            "a time to live one second below the range",
            json!({"activeContexts": [context("c", 4, 1)]}),
            400,
        ),
        (
            "a time to live on the lowest bound",
            json!({"activeContexts": [context("c", 5, 1)]}),
            200,
        ),
        (
            "a time to live on the highest bound",
            json!({"activeContexts": [context("c", 86_400, 1)]}),
            200,
        ),
        (
            "a time to live one second above the range",
            json!({"activeContexts": [context("c", 86_401, 1)]}),
            400,
        ),
        (
            "no turns to live at all",
            json!({"activeContexts": [context("c", 5, 0)]}),
            400,
        ),
        (
            "turns to live on the lowest bound",
            json!({"activeContexts": [context("c", 5, 1)]}),
            200,
        ),
        (
            "turns to live on the highest bound",
            json!({"activeContexts": [context("c", 5, 20)]}),
            200,
        ),
        (
            "turns to live one above the range",
            json!({"activeContexts": [context("c", 5, 21)]}),
            400,
        ),
        (
            "as many contexts as the list admits",
            json!({"activeContexts": contexts(20)}),
            200,
        ),
        (
            "one context more than the list admits",
            json!({"activeContexts": contexts(21)}),
            400,
        ),
        (
            "a context name of the longest form",
            json!({"activeContexts": [context(&"c".repeat(100), 5, 1)]}),
            200,
        ),
        (
            "a context name one character too long",
            json!({"activeContexts": [context(&"c".repeat(101), 5, 1)]}),
            400,
        ),
        (
            "an empty context name",
            json!({"activeContexts": [context("", 5, 1)]}),
            400,
        ),
        (
            "a context name outside the pattern",
            json!({"activeContexts": [context("no spaces", 5, 1)]}),
            400,
        ),
        (
            "a context name carrying the separator the pattern admits",
            json!({"activeContexts": [context("order_fulfilled", 5, 1)]}),
            200,
        ),
        (
            "an empty originatingRequestId",
            json!({"originatingRequestId": ""}),
            400,
        ),
        (
            "an originatingRequestId of its own",
            json!({"originatingRequestId": "11111111-2222-3333-4444-555555555555"}),
            200,
        ),
        (
            "as many context attributes as the map admits",
            json!({"activeContexts": [context_with_attributes(10)]}),
            200,
        ),
        (
            "one context attribute more than the map admits",
            json!({"activeContexts": [context_with_attributes(11)]}),
            400,
        ),
    ];

    let (emulator, bot) = Emulator::with_bot().await;
    for (index, (case, state, expected)) in rows.iter().enumerate() {
        // Every door is driven with the SAME structure, and each has to answer
        // the status the constraint owes: the encoding a value travelled under
        // is not part of the rule.
        let mut refusals: Vec<(&str, String)> = Vec::new();
        for door in DOORS {
            let path = bot.session_path(&door.session_id(index));
            let reply = deliver(&emulator, &path, door, state).await;
            assert_eq!(
                reply.status,
                *expected,
                "case {case:?} through {}: expected HTTP {expected}, got {} {:?}",
                door.name(),
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            if *expected == 400 {
                let error_type = reply.error_type();
                assert!(
                    error_type.ends_with("ValidationException"),
                    "case {case:?} through {}: expected ValidationException, got {error_type:?}",
                    door.name()
                );
                refusals.push((door.name(), reply.error_message()));
            }
        }
        // One value outside one constraint is one refusal, worded the same way
        // whichever encoding carried it: the member it names is the same member
        // of the same shape.
        if let Some((_, first)) = refusals.first() {
            for (door, message) in &refusals {
                assert_eq!(
                    message, first,
                    "case {case:?}: {door} must word the refusal as every other door does, \
                     got {message:?} against {first:?}"
                );
            }
        }
    }
}

/// The dialog state a turn through either recognition leaves behind is the one
/// the locale admits, read back through `GetSession` rather than echoed.
#[tokio::test]
async fn an_accepted_state_is_what_a_later_read_reports() {
    let (emulator, bot) = Emulator::with_bot().await;
    for (index, door) in DOORS.iter().enumerate() {
        let path = bot.session_path(&format!("round-trip-{index}"));
        let state = json!({
            "dialogAction": {"type": "ElicitSlot", "slotToElicit": SLOT},
            "intent": {"name": INTENT, "state": "InProgress"},
            "activeContexts": [context("order_fulfilled", 5, 20)],
            "originatingRequestId": "11111111-2222-3333-4444-555555555555",
        });
        let reply = deliver(&emulator, &path, *door, &state).await;
        assert_eq!(
            reply.status,
            200,
            "{}: the state the locale admits must be stored, got {} {:?}",
            door.name(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );

        let stored = emulator.send("GET", &path, None).await.json();
        assert_eq!(
            stored
                .pointer("/sessionState/intent/name")
                .and_then(Value::as_str),
            Some(INTENT),
            "{}: the session holds the intent the state named, got {stored:?}",
            door.name()
        );
        assert_eq!(
            stored
                .pointer("/sessionState/originatingRequestId")
                .and_then(Value::as_str),
            Some("11111111-2222-3333-4444-555555555555"),
            "{}: the session holds the request id the state named, got {stored:?}",
            door.name()
        );
        assert_eq!(
            stored
                .pointer("/sessionState/activeContexts/0/name")
                .and_then(Value::as_str),
            Some("order_fulfilled"),
            "{}: the session holds the context the state named, got {stored:?}",
            door.name()
        );
    }
}
