// SPDX-License-Identifier: CC0-1.0

//! The names a caller's `runtimeHints` are keyed by, against the bot locale the
//! call is served against.
//!
//! `sessionState.runtimeHints.slotHints` is keyed by the dialog it hints at:
//! "the first level of the `slotHints` map is the name of the intent. The second
//! level is the name of the slot within the intent … The intent name and slot
//! name must exist" (`smithy_query(query="doc",shape="RuntimeHints",
//! member="slotHints")`), and inside a composite slot's hints "the intent name,
//! composite slot name and the constituent sub slot names must exist"
//! (`shape="RuntimeHintDetails",member="subSlotHints"`).
//!
//! The rule under test is therefore the SAME rule
//! `caller_supplied_session_state.rs` drives over the active dialog's names: a
//! `sessionState` a caller supplies names only intents, slots and sub slots the
//! resolved locale declares, and one that names something else is HTTP 400
//! `ValidationException` and stores nothing. It is asserted here over a table of
//! hint maps, driven through every door that takes a caller-supplied state —
//! `PutSession`, `RecognizeText` and `RecognizeUtterance` — because what makes a
//! name storable is a property of the STATE, not of the operation that carried
//! it.
//!
//! The bot is built through the Lex Models V2 control plane like any client's,
//! with one intent declaring a plain slot and a COMPOSITE slot whose
//! `subSlotSetting` declares two constituent sub slots: those are the three
//! levels of name a hint map can be keyed by.

use serde_json::{json, Value};

use crate::caller_supplied_session_state::{
    deliver, Undeclared, DOORS, UNDECLARED_INTENT, UNDECLARED_SLOT,
};
use crate::harness::{Bot, Emulator, DRAFT, TEST_ALIAS};

/// The locale the fixture bot is built in.
const LOCALE: &str = "en_US";

/// The intent the fixture declares, and the two slots it declares on it: one
/// elicited on its own, one composite.
const HINT_INTENT: &str = "OrderShake";
/// A slot of [`HINT_INTENT`] that declares no constituent sub slots.
const PLAIN_SLOT: &str = "Flavor";
/// A COMPOSITE slot of [`HINT_INTENT`]: its `subSlotSetting` declares the two
/// constituent sub slots below.
const COMPOSITE_SLOT: &str = "Pickup";
/// The constituent sub slots [`COMPOSITE_SLOT`] declares.
const SUB_SLOTS: [&str; 2] = ["Date", "Time"];

/// The intent the control plane adds to every locale as it creates it. It
/// declares no slots, so it is the declared intent under which NO slot name
/// exists.
const FALLBACK_INTENT: &str = "FallbackIntent";

/// A built-in slot type, so the fixture needs no slot type of its own.
const BUILT_IN_SLOT_TYPE: &str = "AMAZON.AlphaNumeric";

/// One hint entry's details: a phrase to prefer for the slot.
fn phrases(phrase: &str) -> Value {
    json!({"runtimeHintValues": [{"phrase": phrase}]})
}

/// One hint entry's details for a composite slot: a phrase per constituent sub
/// slot `names` lists.
fn sub_slot_hints(names: &[&str]) -> Value {
    let hinted: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| ((*name).to_string(), phrases("friday")))
        .collect();
    json!({"subSlotHints": Value::Object(hinted)})
}

/// A `sessionState` carrying nothing but `runtime_hints`, so what a row is about
/// is the hint map alone.
fn seed(runtime_hints: Value) -> Value {
    json!({"dialogAction": {"type": "Delegate"}, "runtimeHints": runtime_hints})
}

/// Create one slot of `intent_id` and answer the `slotId` the control plane
/// minted.
async fn create_slot(
    emulator: &Emulator,
    intents: &str,
    intent_id: &str,
    slot_name: &str,
    sub_slot_setting: Option<Value>,
) -> String {
    let mut body = json!({
        "slotName": slot_name,
        "slotTypeId": BUILT_IN_SLOT_TYPE,
        "valueElicitationSetting": {
            "slotConstraint": "Optional",
            "promptSpecification": {
                "messageGroups": [{"message": {"plainTextMessage": {"value": "Which one?"}}}],
                "maxRetries": 2,
            },
        },
    });
    if let Some(setting) = sub_slot_setting {
        body["subSlotSetting"] = setting;
    }
    let reply = emulator
        .send_control_plane("PUT", &format!("{intents}/{intent_id}/slots"), Some(body))
        .await;
    assert_eq!(
        reply.status,
        200,
        "CreateSlot {slot_name:?}: expected HTTP 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply
        .json()
        .get("slotId")
        .and_then(Value::as_str)
        .expect("CreateSlot reports the slotId it minted")
        .to_string()
}

/// A bot whose built locale declares [`HINT_INTENT`] with [`PLAIN_SLOT`] and the
/// composite [`COMPOSITE_SLOT`] — every level of name a hint map can key.
async fn bot_with_a_composite_slot(emulator: &Emulator) -> Bot {
    let bot_id = emulator.create_bot("HintBot").await;
    emulator.create_locale(&bot_id, LOCALE).await;
    let intents = format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales/{LOCALE}/intents");
    let authored = json!({
        "intentName": HINT_INTENT,
        "sampleUtterances": [{"utterance": "I would like a shake"}],
    });
    let created = emulator
        .send_control_plane("PUT", &intents, Some(authored.clone()))
        .await;
    assert_eq!(
        created.status,
        200,
        "CreateIntent {HINT_INTENT:?}: expected HTTP 200, got {} {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let intent_id = created
        .json()
        .get("intentId")
        .and_then(Value::as_str)
        .expect("CreateIntent reports the intentId it minted")
        .to_string();

    let plain = create_slot(emulator, &intents, &intent_id, PLAIN_SLOT, None).await;
    // "Specifications for the constituent sub slots" of a composite slot: the
    // map is keyed by the sub slot's own name, which is the name a hint below
    // the composite slot has to exist as.
    let specifications: serde_json::Map<String, Value> = SUB_SLOTS
        .iter()
        .map(|name| {
            (
                (*name).to_string(),
                json!({
                    "slotTypeId": BUILT_IN_SLOT_TYPE,
                    "valueElicitationSetting": {
                        "promptSpecification": {
                            "messageGroups": [
                                {"message": {"plainTextMessage": {"value": "When?"}}},
                            ],
                            "maxRetries": 2,
                        },
                    },
                }),
            )
        })
        .collect();
    let composite = create_slot(
        emulator,
        &intents,
        &intent_id,
        COMPOSITE_SLOT,
        Some(json!({
            // The expression combining the constituent sub slots, within the
            // member's own pattern (`^[0-9A-Za-z_\-\s\(\)]+$`).
            "expression": format!("{} {}", SUB_SLOTS[0], SUB_SLOTS[1]),
            "slotSpecifications": Value::Object(specifications),
        })),
    )
    .await;

    // Every slot of an intent has to be ordered by its `slotPriorities` for the
    // locale to build, so the intent is replaced with both slots ordered.
    let mut update = authored;
    update["slotPriorities"] = json!([
        {"priority": 1, "slotId": plain},
        {"priority": 2, "slotId": composite},
    ]);
    let updated = emulator
        .send_control_plane("PUT", &format!("{intents}/{intent_id}"), Some(update))
        .await;
    assert_eq!(
        updated.status,
        200,
        "UpdateIntent {HINT_INTENT:?}: expected HTTP 200, got {} {:?}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );

    emulator.build_locale(&bot_id, LOCALE).await;
    Bot {
        bot_id,
        alias_id: TEST_ALIAS.to_string(),
        locales: vec![LOCALE.to_string()],
    }
}

/// RULE: every name a caller's `runtimeHints` are keyed by has to exist in the
/// resolved locale — the intent at the first level, a slot of that intent at the
/// second, and a constituent sub slot of that slot below it — else HTTP 400
/// `ValidationException` and nothing is stored.
///
/// The rows differ along what the map can name at each of those levels: a
/// declared intent, one it does not declare, one differing from a declared name
/// only in case, a declared intent that declares no slots, a declared slot, an
/// undeclared slot, more than one entry at either level, the sub slots a
/// composite slot declares, one it does not, and sub slots named under a slot
/// that declares none.
#[tokio::test]
async fn runtime_hints_must_name_what_the_locale_declares() {
    let lowercased = HINT_INTENT.to_lowercase();
    // (case, runtimeHints, the refusal owed — None where the hints are stored)
    let rows: Vec<(&str, Value, Option<Undeclared>)> = vec![
        ("hints naming no slot at all", json!({}), None),
        ("an empty slot hint map", json!({"slotHints": {}}), None),
        (
            "an intent and a slot the locale declares",
            json!({"slotHints": {HINT_INTENT: {PLAIN_SLOT: phrases("chocolate")}}}),
            None,
        ),
        (
            "a declared intent hinted with no slot",
            json!({"slotHints": {HINT_INTENT: {}}}),
            None,
        ),
        (
            "both slots the intent declares",
            json!({"slotHints": {HINT_INTENT: {
                PLAIN_SLOT: phrases("chocolate"),
                COMPOSITE_SLOT: phrases("friday"),
            }}}),
            None,
        ),
        (
            "an intent the locale does not declare",
            json!({"slotHints": {UNDECLARED_INTENT: {PLAIN_SLOT: phrases("chocolate")}}}),
            Some(Undeclared::Intent(UNDECLARED_INTENT)),
        ),
        (
            "an intent differing from a declared one only in case",
            json!({"slotHints": {lowercased.clone(): {PLAIN_SLOT: phrases("chocolate")}}}),
            Some(Undeclared::Intent(&lowercased)),
        ),
        (
            "an undeclared intent beside a declared one",
            json!({"slotHints": {
                HINT_INTENT: {PLAIN_SLOT: phrases("chocolate")},
                UNDECLARED_INTENT: {PLAIN_SLOT: phrases("chocolate")},
            }}),
            Some(Undeclared::Intent(UNDECLARED_INTENT)),
        ),
        (
            "a slot the intent does not declare",
            json!({"slotHints": {HINT_INTENT: {UNDECLARED_SLOT: phrases("chocolate")}}}),
            Some(Undeclared::Slot(UNDECLARED_SLOT)),
        ),
        (
            "an undeclared slot beside a declared one",
            json!({"slotHints": {HINT_INTENT: {
                PLAIN_SLOT: phrases("chocolate"),
                UNDECLARED_SLOT: phrases("chocolate"),
            }}}),
            Some(Undeclared::Slot(UNDECLARED_SLOT)),
        ),
        (
            "a slot of another declared intent, which declares none",
            json!({"slotHints": {FALLBACK_INTENT: {PLAIN_SLOT: phrases("chocolate")}}}),
            Some(Undeclared::Slot(PLAIN_SLOT)),
        ),
        (
            "the constituent sub slots the composite slot declares",
            json!({"slotHints": {HINT_INTENT: {
                COMPOSITE_SLOT: sub_slot_hints(&SUB_SLOTS),
            }}}),
            None,
        ),
        (
            "one constituent sub slot of the composite slot",
            json!({"slotHints": {HINT_INTENT: {
                COMPOSITE_SLOT: sub_slot_hints(&SUB_SLOTS[..1]),
            }}}),
            None,
        ),
        (
            "a sub slot the composite slot does not declare",
            json!({"slotHints": {HINT_INTENT: {
                COMPOSITE_SLOT: sub_slot_hints(&["Weekday"]),
            }}}),
            Some(Undeclared::Slot("Weekday")),
        ),
        (
            "sub slots named under a slot that declares none",
            json!({"slotHints": {HINT_INTENT: {
                PLAIN_SLOT: sub_slot_hints(&SUB_SLOTS),
            }}}),
            // Both names are undeclared below that slot, and the one the
            // sentence states is settled by name order rather than by how the
            // hint map happens to be iterated.
            Some(Undeclared::Slot(SUB_SLOTS[0])),
        ),
        (
            "a hint nested below a constituent sub slot, which declares none",
            json!({"slotHints": {HINT_INTENT: {COMPOSITE_SLOT: {"subSlotHints": {
                SUB_SLOTS[0]: {"subSlotHints": {SUB_SLOTS[1]: {}}},
            }}}}}),
            Some(Undeclared::Slot(SUB_SLOTS[1])),
        ),
    ];

    let emulator = Emulator::new();
    let bot = bot_with_a_composite_slot(&emulator).await;
    for (index, (case, hints, refusal)) in rows.iter().enumerate() {
        let state = seed(hints.clone());
        for door in DOORS {
            let session_id = format!("hints-{}-{index}", door.session_id(0));
            let path = bot.session_path(&session_id);
            let reply = deliver(&emulator, &path, door, &state).await;
            let read = emulator.send("GET", &path, None).await;
            match refusal {
                None => {
                    assert_eq!(
                        reply.status,
                        200,
                        "case {case:?} through {}: the hints name what the locale declares, \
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
                    // A refused state stores nothing, so the session it
                    // addressed never came into existence.
                    assert_eq!(
                        read.status,
                        404,
                        "case {case:?} through {}: a refused seed must create no session, \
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

/// The hints the locale admits are the ones a later read reports: a round trip
/// through `GetSession`, so what the rule accepts is really held by the session.
#[tokio::test]
async fn accepted_hints_are_what_a_later_read_reports() {
    let emulator = Emulator::new();
    let bot = bot_with_a_composite_slot(&emulator).await;
    for (index, door) in DOORS.iter().enumerate() {
        let path = bot.session_path(&format!("hints-round-trip-{index}"));
        let state = seed(json!({"slotHints": {HINT_INTENT: {
            PLAIN_SLOT: phrases("chocolate"),
            COMPOSITE_SLOT: sub_slot_hints(&SUB_SLOTS),
        }}}));
        let reply = deliver(&emulator, &path, *door, &state).await;
        assert_eq!(
            reply.status,
            200,
            "{}: hints the locale declares must be stored, got {} {:?}",
            door.name(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );

        let stored = emulator.send("GET", &path, None).await.json();
        let hinted = stored
            .pointer("/sessionState/runtimeHints/slotHints")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            hinted
                .pointer(&format!("/{HINT_INTENT}/{PLAIN_SLOT}/runtimeHintValues/0/phrase"))
                .and_then(Value::as_str),
            Some("chocolate"),
            "{}: the session holds the phrase hinted for the slot, got {hinted:?}",
            door.name()
        );
        for sub_slot in SUB_SLOTS {
            assert_eq!(
                hinted
                    .pointer(&format!(
                        "/{HINT_INTENT}/{COMPOSITE_SLOT}/subSlotHints/{sub_slot}\
                         /runtimeHintValues/0/phrase"
                    ))
                    .and_then(Value::as_str),
                Some("friday"),
                "{}: the session holds the phrase hinted for sub slot {sub_slot:?}, \
                 got {hinted:?}",
                door.name()
            );
        }
    }
}
