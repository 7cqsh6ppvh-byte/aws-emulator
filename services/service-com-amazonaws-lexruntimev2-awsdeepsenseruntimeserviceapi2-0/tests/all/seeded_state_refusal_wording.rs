// SPDX-License-Identifier: CC0-1.0

//! How a refused caller-supplied `sessionState` is WORDED, as against which
//! states are refused (`caller_supplied_session_state.rs`,
//! `runtime_hint_names.rs`).
//!
//! One refusal class is answered in the words of the operation that answered it,
//! and a wording with a variable part takes that part from the REQUEST. Both
//! halves of that rule are asserted here over a table of undeclared names:
//!
//! 1. A recognition — `RecognizeText` in a JSON body, `RecognizeUtterance` in
//!    its gzipped, base64-encoded `x-amz-lex-session-state` header — refuses a
//!    state naming something the resolved locale does not define with the
//!    sentence of that class, which NAMES what it rejected, read off the
//!    request's `sessionState` (`Intent$name` is a `NonEmptyString`, so any
//!    non-empty name can be written there:
//!    `smithy_query(query="shape", shape="Intent")`).
//! 2. `PutSession`, which SETS the session's state rather than carrying one
//!    alongside an utterance, answers its own fixed sentence for the same state.
//!
//! The rows differ along what the rule generalises over — the name itself: its
//! length, its case, the characters in it, and whether it differs from a
//! declared name only in case — so no row's sentence can be a constant, and the
//! fixed text around the name is asserted to be the SAME frame in every row.
//!
//! A refused state also stores nothing, so each row reads the session back and
//! finds none.

use serde_json::{json, Value};

use crate::caller_supplied_session_state::{deliver, Door, Undeclared, DOORS};
use crate::harness::{Emulator, INTENT, SLOT};

/// What a row's own name is replaced by before the sentences are compared, so
/// what is left is the fixed text around it.
const NAME_PLACEHOLDER: &str = "<name>";

/// Every undeclared INTENT name a row writes into `sessionState.intent.name`.
///
/// Each is a name the fixture bot's locale does not declare, and none is a
/// substring of the sentences themselves, which is what lets a row recover the
/// frame by replacing its name with [`NAME_PLACEHOLDER`].
fn undeclared_intent_names() -> Vec<(&'static str, String)> {
    vec![
        (
            "a name the bot might have declared but did not",
            "CancelRoom".to_string(),
        ),
        ("the shortest name the member admits", "X".to_string()),
        (
            "a name differing from the declared one only in case",
            INTENT.to_lowercase(),
        ),
        ("a name carrying digits and an underscore", "Order_42".to_string()),
        ("a name carrying a space", "Order Pizza Later".to_string()),
        ("a long name", "Reschedule".repeat(12)),
    ]
}

/// Every undeclared SLOT name a row elicits beside the declared intent, under
/// the same conditions as [`undeclared_intent_names`].
///
/// A slot name is matched without regard to case, so a name differing from the
/// declared slot only in case names that slot and belongs to no row here.
fn undeclared_slot_names() -> Vec<(&'static str, String)> {
    vec![
        ("a slot of no intent of this bot", "Flavor".to_string()),
        ("the shortest name the member admits", "Q".to_string()),
        ("a name carrying digits and an underscore", "Side_2".to_string()),
        ("a name carrying a space", "Delivery Window".to_string()),
    ]
}

/// Which half of a seeded state a row writes its undeclared name into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Half {
    /// `sessionState.intent.name`.
    Intent,
    /// The slot `sessionState.dialogAction` elicits.
    Slot,
}

impl Half {
    /// The refusal `name` written into this half owes.
    fn undeclared(self, name: &str) -> Undeclared<'_> {
        match self {
            Self::Intent => Undeclared::Intent(name),
            Self::Slot => Undeclared::Slot(name),
        }
    }
}

/// The state a row seeds to name `intent` as the active intent.
fn names_an_intent(intent: &str) -> Value {
    json!({"dialogAction": {"type": "Delegate"}, "intent": {"name": intent}})
}

/// The state a row seeds to elicit `slot` of the intent the locale declares.
fn elicits_a_slot(slot: &str) -> Value {
    json!({
        "dialogAction": {"type": "ElicitSlot", "slotToElicit": slot},
        "intent": {"name": INTENT, "state": "InProgress"},
    })
}

/// RULE: the refusal of a caller-supplied dialog state naming something the
/// resolved locale does not define is worded as the operation that answered it
/// words it, and the recognitions' wording states the rejected name as the
/// request spelled it — so the sentence changes with the name while its fixed
/// text does not, and the operation that SETS a state keeps its own sentence.
#[tokio::test]
async fn a_refusal_is_worded_by_the_door_and_names_what_the_request_wrote() {
    // (case, the undeclared name, the state writing it, which half wrote it)
    let mut rows: Vec<(String, String, Value, Half)> = Vec::new();
    for (case, name) in undeclared_intent_names() {
        let state = names_an_intent(&name);
        rows.push((format!("an intent named by {case}"), name, state, Half::Intent));
    }
    for (case, name) in undeclared_slot_names() {
        let state = elicits_a_slot(&name);
        rows.push((
            format!("an elicited slot named by {case}"),
            name,
            state,
            Half::Slot,
        ));
    }

    let (emulator, bot) = Emulator::with_bot().await;
    // Per door and per half of the state, the frame every row's sentence is
    // built on: the fixed text, with the row's own name taken out of it.
    let mut frames: Vec<(&'static str, Half, String, String)> = Vec::new();
    for (index, (case, name, state, half)) in rows.iter().enumerate() {
        for door in DOORS {
            let session_id = format!("worded-{}-{index}", door.session_id(0));
            let path = bot.session_path(&session_id);
            let reply = deliver(&emulator, &path, door, state).await;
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
                "case {case:?} through {}: expected ValidationException, got {error_type:?}",
                door.name()
            );

            let expected = half.undeclared(name).sentence(door);
            let message = reply.error_message();
            assert_eq!(
                message,
                expected,
                "case {case:?} through {}: expected {expected:?}, got {message:?}",
                door.name()
            );
            // A recognition states the name it rejected; the door that sets a
            // state answers a sentence that names nothing.
            let names_it = door != Door::PutSession;
            assert_eq!(
                message.contains(name.as_str()),
                names_it,
                "case {case:?} through {}: the sentence {message:?} must {}name {name:?}",
                door.name(),
                if names_it { "" } else { "not " }
            );
            frames.push((
                door.name(),
                *half,
                message.replace(name.as_str(), NAME_PLACEHOLDER),
                case.clone(),
            ));

            // The refused state stored nothing, so the session it addressed
            // never came into existence.
            let read = emulator.send("GET", &path, None).await;
            assert_eq!(
                read.status,
                404,
                "case {case:?} through {}: a refused state must create no session, got {} {:?}",
                door.name(),
                read.status,
                String::from_utf8_lossy(&read.body)
            );
        }
    }

    // One fixed frame per door and per half of the state: whatever name a row
    // wrote, the text around it is the same sentence, which is what makes the
    // name the only variable part of it.
    for (door, half, frame, case) in &frames {
        let first = frames
            .iter()
            .find(|(other, other_half, _, _)| other == door && other_half == half)
            .map(|(_, _, frame, case)| (frame, case))
            .expect("the frame of the row just pushed is among the frames");
        assert_eq!(
            frame,
            first.0,
            "case {case:?} through {door}: the sentence's fixed text must be the one case \
             {:?} answered, got {frame:?} against {:?}",
            first.1,
            first.0
        );
    }
}

/// RULE again, on the names a state's `runtimeHints` are keyed by: the same
/// refusal class, so a recognition states the undeclared name from there too.
#[tokio::test]
async fn hinted_names_are_stated_by_the_refusal_too() {
    let hinted = "Rebook";
    let state = json!({
        "dialogAction": {"type": "Delegate"},
        "runtimeHints": {"slotHints": {hinted: {SLOT: {"runtimeHintValues": [{"phrase": "large"}]}}}},
    });

    let (emulator, bot) = Emulator::with_bot().await;
    for door in DOORS {
        let path = bot.session_path(&format!("hinted-{}", door.session_id(0)));
        let reply = deliver(&emulator, &path, door, &state).await;
        assert_eq!(
            reply.status,
            400,
            "{}: expected HTTP 400, got {} {:?}",
            door.name(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let expected = Undeclared::Intent(hinted).sentence(door);
        let message = reply.error_message();
        assert_eq!(
            message,
            expected,
            "{}: expected {expected:?}, got {message:?}",
            door.name()
        );
    }
}

/// RULE's other side: a state the locale DOES define is not refused at any door,
/// so the wording under test is reached only by a state that names something
/// undeclared.
#[tokio::test]
async fn a_declared_name_is_not_refused_at_any_door() {
    let (emulator, bot) = Emulator::with_bot().await;
    for door in DOORS {
        let path = bot.session_path(&format!("declared-{}", door.session_id(0)));
        let state = elicits_a_slot(SLOT);
        let reply = deliver(&emulator, &path, door, &state).await;
        assert_eq!(
            reply.status,
            200,
            "{}: a state the locale declares must be stored, got {} {:?}",
            door.name(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            read.status,
            200,
            "{}: the stored state must be readable, got {} {:?}",
            door.name(),
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        assert_eq!(
            read.json()
                .pointer("/sessionState/intent/name")
                .and_then(Value::as_str),
            Some(INTENT),
            "{}: the session holds the intent the state named, got {:?}",
            door.name(),
            read.json()
        );
    }
}
