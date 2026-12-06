// SPDX-License-Identifier: CC0-1.0

//! Which slot entries of `Intent$slots` are the documented `null`: the members
//! of a `Slot` that CARRY a value, as against the one that only describes the
//! form a value would take.
//!
//! `Intent$slots` is "a map of all of the slots for the intent. The name of the
//! slot maps to the value of the slot. If a slot has not been filled, the value
//! is null", and a `Slot` carries a value in exactly three members: the `value`
//! of a scalar, the `values` of a list and the `subSlots` of a composite.
//! `shape` is not one of them — "when the `shape` value is `List`, it indicates
//! that the `values` field contains a list of slot values. When the value is
//! `Scalar`, it indicates that the `value` field contains a single value"
//! (`Slot$shape`) — so an entry naming a shape and holding nothing is a slot
//! nothing has filled.
//!
//! One rule, asserted on both halves of what a turn answers, because they are
//! one question: a slot is filled exactly when it carries a value, so the entry
//! a response reports as `null` is exactly the slot the dialog goes on
//! eliciting, and the entry it reports as an object is exactly the slot the
//! dialog takes as answered.
//!
//! The rows span what the rule generalises over — WHICH member of the entry
//! carries a value, including none at all — and every model-valid `shape`
//! beside each of them. `declared_slot_map.rs` asserts the KEYS of the same map
//! (which slots are named) and exercises its values only for slots absent from
//! the request or carrying a `value`; this suite is about the entries
//! themselves.

use serde_json::{json, Value};

use crate::caller_supplied_session_state::{deliver, Door, DOORS, UTTERANCE};
use crate::harness::{Emulator, Reply, INTENT, SLOT, SLOT_PROMPT};
use crate::recognize_text_nlu::messages;

/// Three members of the modelled `DialogActionType` enum
/// (`smithy_query(query="shape",shape="DialogActionType")`: Close,
/// ConfirmIntent, Delegate, ElicitIntent, ElicitSlot, None) — the steps a turn
/// of this dialog ends on: it asks for the slot while nothing has filled it, and
/// puts the intent's confirmation question once something has.
const ELICIT_SLOT: &str = "ElicitSlot";
/// See [`ELICIT_SLOT`].
const CONFIRM_INTENT: &str = "ConfirmIntent";

/// The header a structured session state travels on, which is how `PutSession`
/// and `RecognizeUtterance` answer with one.
const SESSION_STATE_HEADER: &str = "x-amz-lex-session-state";

/// What a caller says the slot holds, where a row gives it a value at all.
const ANSWER: &str = "large";

/// A constituent sub slot of a composite entry, and what it holds: a `Slots`
/// map is keyed by slot names, and `Value$interpretedValue` is required.
const SUB_SLOT: &str = "Crust";
/// See [`SUB_SLOT`].
const SUB_ANSWER: &str = "thin";

/// Every member of the modelled `Shape` enum
/// (`smithy_query(query="shape",shape="Shape")`: Scalar, List, Composite), so
/// the rows name each form a caller may declare and not only the one a scalar
/// answer is stored under.
const SHAPES: [&str; 3] = ["Scalar", "List", "Composite"];

/// One `Value`, as a caller spells it: `interpretedValue` is its one required
/// member.
fn value(interpreted: &str) -> Value {
    json!({"interpretedValue": interpreted})
}

/// The slot entries the rule has to hold for: the case it is reported as, the
/// entry a caller sends for [`SLOT`], and whether it carries a value.
///
/// Every entry is model-valid: `Slot` declares no required member, so an entry
/// may carry any subset of its four members.
fn rows() -> Vec<(String, Value, bool)> {
    let mut rows: Vec<(String, Value, bool)> = vec![(
        "an entry carrying no member at all".to_string(),
        json!({}),
        false,
    )];
    for shape in SHAPES {
        rows.push((
            format!("an entry carrying only the shape {shape:?}"),
            json!({"shape": shape}),
            false,
        ));
    }
    // One row per member that CARRIES a value, each also sent beside the shape
    // that describes it, so the shape is shown to decide nothing either way.
    let carriers: [(&str, Value); 3] = [
        ("the scalar value", json!({"value": value(ANSWER)})),
        ("a list of values", json!({"values": [{"value": value(ANSWER)}]})),
        (
            "the sub slots of a composite",
            json!({"subSlots": {SUB_SLOT: {"value": value(SUB_ANSWER)}}}),
        ),
    ];
    for ((what, entry), shape) in carriers.into_iter().zip(SHAPES) {
        rows.push((format!("an entry carrying {what}"), entry.clone(), true));
        let mut beside = entry;
        beside["shape"] = json!(shape);
        rows.push((
            format!("an entry carrying {what} beside the shape {shape:?}"),
            beside,
            true,
        ));
    }
    rows
}

/// The dialog state a caller seeds for one row: the fixture intent, with the
/// row's entry under its one slot.
fn seeded_state(entry: &Value) -> Value {
    let mut slots = serde_json::Map::new();
    slots.insert(SLOT.to_string(), entry.clone());
    json!({
        "dialogAction": {"type": "Delegate"},
        "intent": {"name": INTENT, "state": "InProgress", "slots": Value::Object(slots)},
    })
}

/// The session state a door answers with: `RecognizeText` reports it in its
/// JSON body, `PutSession` and `RecognizeUtterance` on the structured header
/// the model binds it to.
fn answered_state(case: &str, reply: &Reply, door: Door) -> Value {
    match door {
        Door::RecognizeText => reply
            .json()
            .get("sessionState")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the answer reports its session state")),
        Door::PutSession | Door::RecognizeUtterance => reply
            .lex_header(SESSION_STATE_HEADER)
            .unwrap_or_else(|| panic!("case {case:?}: the session-state header is reported")),
    }
}

/// Assert the entry `state` reports for [`SLOT`] is the documented `null` for a
/// slot carrying no value, and the entry the caller sent for one that does.
fn assert_entry(case: &str, state: &Value, entry: &Value, carries_value: bool) {
    let reported = state
        .pointer(&format!("/intent/slots/{SLOT}"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the intent's slot map names {SLOT}, got {state}")
        });
    if carries_value {
        assert_eq!(
            reported, entry,
            "case {case:?}: the slot carries a value, so it is reported as the slot it is, \
             got {reported}"
        );
    } else {
        assert!(
            reported.is_null(),
            "case {case:?}: nothing has filled the slot, so it is the documented null rather \
             than an object, got {reported}"
        );
    }
}

/// The state `GetSession` reports for one conversation.
async fn stored_state(emulator: &Emulator, path: &str, case: &str) -> Value {
    let read = emulator.send("GET", path, None).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: the conversation must be readable, got {} {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json()
        .get("sessionState")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: GetSession reports the session state"))
}

/// The entry a response reports is `null` exactly for a slot that carries no
/// value — at every door a caller-supplied slot map arrives through, and in the
/// state read back afterwards.
#[tokio::test]
async fn an_entry_carrying_no_value_is_reported_as_the_documented_null() {
    let (emulator, bot) = Emulator::with_bot().await;

    for (index, (what, entry, carries_value)) in rows().iter().enumerate() {
        for door in DOORS {
            let case = format!("{what} through {}", door.name());
            let path = bot.session_path(&door.session_id(index));
            let reply = deliver(&emulator, &path, door, &seeded_state(entry)).await;
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: the entry is model-valid, so the state is stored, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            assert_entry(&case, &answered_state(&case, &reply, door), entry, *carries_value);

            // The map is session state, so a later read reports it the same way.
            let stored = stored_state(&emulator, &path, &case).await;
            assert_entry(&format!("{case}, read back"), &stored, entry, *carries_value);
        }
    }
}

/// The dialog agrees with the map: a turn elicits the slot exactly when it
/// reports it as `null`, and takes it as answered exactly when it reports the
/// entry the caller sent.
#[tokio::test]
async fn a_turn_elicits_exactly_the_slot_it_reports_as_null() {
    let (emulator, bot) = Emulator::with_bot().await;

    for (index, (what, entry, carries_value)) in rows().iter().enumerate() {
        let case = format!("{what}, then one turn of the dialog");
        let path = bot.session_path(&format!("dialog-{index}"));
        let seeded = deliver(&emulator, &path, Door::PutSession, &seeded_state(entry)).await;
        assert_eq!(
            seeded.status,
            200,
            "case {case:?}: PutSession must accept the seeded state, got {} {:?}",
            seeded.status,
            String::from_utf8_lossy(&seeded.body)
        );

        // One turn saying the intent's own sample utterance, which names no slot
        // value and carries no dialog state of its own: what the turn makes of
        // the slot is what the seeded entry says about it.
        let spoken = emulator
            .send("POST", &format!("{path}/text"), Some(json!({"text": UTTERANCE})))
            .await;
        assert_eq!(
            spoken.status,
            200,
            "case {case:?}: the turn must be served, got {} {:?}",
            spoken.status,
            String::from_utf8_lossy(&spoken.body)
        );
        let body = spoken.json();
        let state = body
            .get("sessionState")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: a turn reports its session state"));
        assert_entry(&case, &state, entry, *carries_value);

        let action = state
            .pointer("/dialogAction/type")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the dialog action has a type, got {state}"))
            .to_string();
        let elicited = state
            .pointer("/dialogAction/slotToElicit")
            .and_then(Value::as_str)
            .map(str::to_string);
        let played = messages(&body);
        if *carries_value {
            // The fixture intent authors an `intentConfirmationSetting`, so the
            // step after its one slot has a value is the question that setting
            // asks and not the close: what the row is about is that the dialog
            // is no longer eliciting the slot.
            assert_eq!(
                (action.as_str(), elicited.as_deref()),
                (CONFIRM_INTENT, None),
                "case {case:?}: the slot carries a value, so the dialog has nothing left to \
                 elicit and puts the intent's confirmation question, got {state}"
            );
            assert!(
                !played.iter().any(|message| message == SLOT_PROMPT),
                "case {case:?}: an answered slot is not prompted for again, got {played:?}"
            );
        } else {
            assert_eq!(
                (action.as_str(), elicited.as_deref()),
                (ELICIT_SLOT, Some(SLOT)),
                "case {case:?}: nothing has filled the slot, so the turn asks for it, got {state}"
            );
            assert!(
                played.iter().any(|message| message == SLOT_PROMPT),
                "case {case:?}: the slot's own prompt is played while it is elicited, \
                 got {played:?}"
            );
        }
    }
}
