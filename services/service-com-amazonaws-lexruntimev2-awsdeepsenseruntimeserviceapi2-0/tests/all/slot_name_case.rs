// SPDX-License-Identifier: CC0-1.0

//! How a request NAMES a slot of an intent: one spelling rule, applied wherever
//! a caller writes a slot name.
//!
//! A slot is "a list of slots and their values that Amazon Lex V2 uses to
//! fulfill the intent" the bot author declares on the intent, and the name a
//! request writes for one is matched against that declaration without regard to
//! case — which is how the runtime already resolves the slot a
//! `DialogAction$slotToElicit` elicits and the slot a sample utterance names.
//! `Intent$slots` is "a map of all of the slots for the intent. The name of the
//! slot maps to the value of the slot", so the map a response reports is keyed
//! by the names the BOT declares: a value a caller carried under another
//! spelling of a declared slot is that slot's value, reported under the declared
//! spelling, and a name that differs by more than case is not that slot at all.
//!
//! The rules under test, each over a TABLE of spellings of the one declared slot
//! — the declared spelling, lower case, upper case, alternating case — beside
//! names that differ by more than case:
//!
//! 1. `PutSession` stores a seeded `sessionState.intent.slots` entry as the
//!    declared slot's value, so a later `GetSession` reports it filled rather
//!    than reporting the slot as unfilled and eliciting a value the caller
//!    already supplied.
//! 2. A turn reads the slot map the request carried the same way: a slot the
//!    conversation already has a value for is not elicited again.
//! 3. The elicitation settings a dialog action carries for the slot it names
//!    belong to the declared slot, so a turn that goes on eliciting it keeps
//!    them.
//!
//! The bot is the shared pizza bot, whose declared slot name `PizzaSize` is
//! mixed case, so every row below is a different spelling of a name no row
//! spells as the bot does by accident.

use serde_json::{json, Value};

use crate::harness::Emulator;
use crate::recognize_text_nlu::{
    pizza_bot, say_with_state, Bot, ORDER_PIZZA, PIZZA_SIZE, SIZE_PROMPT,
};

/// `TopResolution`, one member of the modelled `SlotValueResolutionStrategy`
/// enum (`smithy_query(query="shape",shape="SlotValueResolutionStrategy")` on
/// the Lex Models V2 model: OriginalValue | TopResolution | Concatenation).
const TOP_RESOLUTION: &str = "TopResolution";

/// Two members of the modelled `DialogActionType` enum
/// (`smithy_query(query="shape",shape="DialogActionType")`: Close,
/// ConfirmIntent, Delegate, ElicitIntent, ElicitSlot, None).
const ELICIT_SLOT: &str = "ElicitSlot";
/// See [`ELICIT_SLOT`].
const CLOSE: &str = "Close";
/// See [`ELICIT_SLOT`]: the step that leaves the next one to the bot.
const DELEGATE: &str = "Delegate";

/// `SpellByLetter`, one member of the modelled `StyleType` enum
/// (`smithy_query(query="shape",shape="StyleType")`: Default, SpellByLetter,
/// SpellByWord).
const SPELL_BY_LETTER: &str = "SpellByLetter";

/// `ReadyForFulfillment`: "the bot has elicited all the slot values for the
/// intent and is ready to fulfill the intent" (`Intent$state`) — where the
/// dialog of a bot that authors no closing response lands once nothing is left
/// to elicit.
const READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";

/// An utterance the bot declares that names no slot value, so the turn it takes
/// fills nothing of its own and the dialog's own decision is about the slots the
/// request carried.
const OPENING_UTTERANCE: &str = "I want to order a pizza";

/// A declared value of the bot's slot type, so a seeded value is one the bot
/// could itself have resolved.
const SEEDED_VALUE: &str = "large";

/// One way a request may spell the name of the bot's one declared slot: what
/// makes the row different, the name it writes, and whether that name is the
/// declared slot.
struct Spelling {
    case: &'static str,
    name: String,
    declared: bool,
}

/// The spellings the rule has to hold over: the declared name, the case variants
/// of it a caller may write, and names that differ from it by more than case —
/// one that merely begins with it, one that differs in a character, and one the
/// bot declares nowhere.
fn spellings() -> Vec<Spelling> {
    let alternating: String = PIZZA_SIZE
        .chars()
        .enumerate()
        .map(|(index, letter)| {
            if index % 2 == 0 {
                letter.to_ascii_lowercase()
            } else {
                letter.to_ascii_uppercase()
            }
        })
        .collect();
    vec![
        Spelling {
            case: "the spelling the bot declares",
            name: PIZZA_SIZE.to_string(),
            declared: true,
        },
        Spelling {
            case: "the declared name in lower case",
            name: PIZZA_SIZE.to_lowercase(),
            declared: true,
        },
        Spelling {
            case: "the declared name in upper case",
            name: PIZZA_SIZE.to_uppercase(),
            declared: true,
        },
        Spelling {
            case: "the declared name with its case alternated",
            name: alternating,
            declared: true,
        },
        Spelling {
            case: "a name that only begins with the declared one",
            name: format!("{PIZZA_SIZE}s"),
            declared: false,
        },
        Spelling {
            case: "a name differing from the declared one by a character",
            name: PIZZA_SIZE.replacen("Pizza", "Pizza_", 1),
            declared: false,
        },
        Spelling {
            case: "a name the bot declares nowhere",
            name: "Crust".to_string(),
            declared: false,
        },
    ]
}

/// One slot value a caller seeds, as a client writes it.
fn slot_value(interpreted: &str) -> Value {
    json!({"value": {"interpretedValue": interpreted}})
}

/// A slot map keyed by one name, carrying one value.
fn seeded_slots(name: &str) -> Value {
    json!({name: slot_value(SEEDED_VALUE)})
}

/// The `sessionState` a body reports — `RecognizeText`'s answer and
/// `GetSession`'s both carry it as a member of the body, while `PutSession`
/// carries it on a structured header.
fn session_state(case: &str, body: &Value) -> Value {
    body.get("sessionState").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the response must report a sessionState, got {body}")
    })
}

/// The `intent.slots` map one reported session state carries.
fn slot_map(case: &str, state: &Value) -> serde_json::Map<String, Value> {
    state
        .pointer("/intent/slots")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the intent must name its slots, got {state}"))
}

/// The `dialogAction` one reported session state carries.
fn dialog_action(case: &str, state: &Value) -> Value {
    state.get("dialogAction").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the state must report a dialogAction, got {state}")
    })
}

/// Assert the map names the declared slot and nothing else, holding the seeded
/// value when `filled` and the documented `null` otherwise.
fn assert_declared_slot(case: &str, map: &serde_json::Map<String, Value>, filled: bool) {
    assert_eq!(
        map.keys().map(String::as_str).collect::<Vec<_>>(),
        vec![PIZZA_SIZE],
        "case {case:?}: the map names the slot the bot declares and nothing else, got {map:?}"
    );
    let entry = map
        .get(PIZZA_SIZE)
        .unwrap_or_else(|| panic!("case {case:?}: the declared slot is named, got {map:?}"));
    if filled {
        assert_eq!(
            entry.pointer("/value/interpretedValue").and_then(Value::as_str),
            Some(SEEDED_VALUE),
            "case {case:?}: the declared slot holds the value the request carried, got {entry}"
        );
    } else {
        assert!(
            entry.is_null(),
            "case {case:?}: nothing filled the declared slot, so it is the documented null, \
             got {entry}"
        );
    }
}

/// The session state `GetSession` reports for one conversation.
async fn read_session(emulator: &Emulator, bot: &Bot, session_id: &str, case: &str) -> Value {
    let reply = emulator.send("GET", &bot.session(session_id), None).await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: GetSession must succeed, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    session_state(case, &reply.json())
}

/// Rule 1: a seeded slot entry is stored as the declared slot's value, whichever
/// spelling of its name the caller wrote — and the same request's
/// `dialogAction.slotToElicit`, which names that slot under the same spelling,
/// plays the slot's own prompt, so both halves of the seed read the one name the
/// same way.
#[tokio::test]
async fn a_seeded_slot_is_stored_under_the_spelling_the_bot_declares() {
    let emulator = Emulator::new();
    let bot = pizza_bot(&emulator, "SeedCasePizzaBot", Some(TOP_RESOLUTION), true, None).await;

    for (index, spelling) in spellings().iter().enumerate() {
        let Spelling {
            case,
            name,
            declared,
        } = spelling;
        let session = format!("seeded-{index}");
        // An `ElicitSlot` may only name a slot the bot declares, so the half of
        // the seed that is not under test here names the declared spelling; what
        // the row varies is the key of the slot MAP.
        let seeded = emulator
            .send(
                "POST",
                &bot.session(&session),
                Some(json!({
                    "sessionState": {
                        "dialogAction": {"type": ELICIT_SLOT, "slotToElicit": PIZZA_SIZE},
                        "intent": {
                            "name": ORDER_PIZZA,
                            "state": "InProgress",
                            "slots": seeded_slots(name),
                        },
                    },
                })),
            )
            .await;
        assert_eq!(
            seeded.status,
            200,
            "case {case:?}: PutSession must accept the seeded state, got {} {:?}",
            seeded.status,
            String::from_utf8_lossy(&seeded.body)
        );
        // `PutSession` reports the stored state on its own structured header.
        let reported = seeded
            .lex_header("x-amz-lex-session-state")
            .unwrap_or_else(|| panic!("case {case:?}: the seed reports the state it stored"));
        assert_declared_slot(case, &slot_map(case, &reported), *declared);

        // The slot the dialog action elicits is the declared slot, so the bot's
        // own prompt for it is what the seed plays back.
        let played = seeded
            .lex_header("x-amz-lex-messages")
            .unwrap_or_else(|| panic!("case {case:?}: the seed reports the messages it sends"));
        assert_eq!(
            played.pointer("/0/content").and_then(Value::as_str),
            Some(SIZE_PROMPT),
            "case {case:?}: the elicited slot's authored prompt is played, got {played}"
        );

        // And the dialog is read back as it was stored: the value the caller
        // supplied is the declared slot's, not lost.
        let read = read_session(&emulator, &bot, &session, case).await;
        assert_declared_slot(case, &slot_map(case, &read), *declared);
    }
}

/// Rule 2: a turn reads the slot map the request carried the same way, so a slot
/// the conversation already has a value for — under any spelling of its name —
/// is not elicited again, and a name that is not that slot leaves it open.
#[tokio::test]
async fn a_turn_reads_a_carried_slot_value_as_the_declared_slot() {
    let emulator = Emulator::new();
    let bot = pizza_bot(&emulator, "TurnCasePizzaBot", Some(TOP_RESOLUTION), true, None).await;

    for (index, spelling) in spellings().iter().enumerate() {
        let Spelling {
            case,
            name,
            declared,
        } = spelling;
        let session = format!("carried-{index}");
        let turn = say_with_state(
            &emulator,
            &bot,
            &session,
            OPENING_UTTERANCE,
            Some(json!({
                "dialogAction": {"type": DELEGATE},
                "intent": {
                    "name": ORDER_PIZZA,
                    "state": "InProgress",
                    "slots": seeded_slots(name),
                },
            })),
        )
        .await;
        let state = session_state(case, &turn);
        assert_declared_slot(case, &slot_map(case, &state), *declared);

        let action = dialog_action(case, &state);
        let expected = if *declared {
            // Every required slot has a value, so there is nothing left to
            // elicit and the dialog closes.
            json!({"type": CLOSE})
        } else {
            json!({"type": ELICIT_SLOT, "slotToElicit": PIZZA_SIZE})
        };
        assert_eq!(
            action, expected,
            "case {case:?}: the turn must elicit exactly the slots that have no value, \
             got {action}"
        );
        let reached = state.pointer("/intent/state").and_then(Value::as_str);
        assert_eq!(
            reached,
            Some(if *declared {
                READY_FOR_FULFILLMENT
            } else {
                "InProgress"
            }),
            "case {case:?}: the dialog's state follows the slots it has filled, got {turn}"
        );

        let read = read_session(&emulator, &bot, &session, case).await;
        assert_declared_slot(case, &slot_map(case, &read), *declared);
    }
}

/// Rule 1, continued: a map that names the same declared slot more than once
/// resolves to one value whatever order the store happens to iterate it in — the
/// slot's own spelling is the one that names it, and the value is never dropped.
#[tokio::test]
async fn a_slot_named_more_than_once_resolves_the_same_way() {
    let emulator = Emulator::new();
    let bot = pizza_bot(
        &emulator,
        "AmbiguousCasePizzaBot",
        Some(TOP_RESOLUTION),
        true,
        None,
    )
    .await;
    let lower = PIZZA_SIZE.to_lowercase();
    let upper = PIZZA_SIZE.to_uppercase();

    // (case, the slot map the caller seeds, the value the declared slot holds —
    //  `None` where which of two equally spelled-otherwise entries names the slot
    //  is this emulator's own choice rather than a rule the service states, so
    //  what the row requires is that every conversation resolves the map THE SAME
    //  way and keeps one of the values the caller supplied)
    let rows: Vec<(&str, Value, Option<&str>)> = vec![
        (
            "the declared spelling beside another case of it",
            json!({PIZZA_SIZE: slot_value("large"), lower.clone(): slot_value("small")}),
            Some("large"),
        ),
        (
            // An entry carrying no value says nothing about the slot, so it does
            // not hide the value another spelling of the name carried.
            "the declared spelling carrying no value beside a filled case variant",
            json!({PIZZA_SIZE: json!({}), lower.clone(): slot_value("small")}),
            Some("small"),
        ),
        (
            // Neither key is the declared spelling, so neither is the name the bot
            // declares: what the rule requires here is one answer, not a
            // particular one of the two.
            "two spellings, neither the declared one, carrying different values",
            json!({lower: slot_value("small"), upper: slot_value("large")}),
            None,
        ),
    ];

    for (row, (case, slots, expected)) in rows.iter().enumerate() {
        // The value the row's first conversation resolved the map to, which every
        // later one has to agree with.
        let mut resolved: Option<String> = None;
        // Several conversations per row, since what a map resolves to may not
        // depend on the order the store iterates that map in.
        for attempt in 0..8 {
            let session = format!("ambiguous-{row}-{attempt}");
            let seeded = emulator
                .send(
                    "POST",
                    &bot.session(&session),
                    Some(json!({
                        "sessionState": {
                            "dialogAction": {"type": DELEGATE},
                            "intent": {
                                "name": ORDER_PIZZA,
                                "state": "InProgress",
                                "slots": slots,
                            },
                        },
                    })),
                )
                .await;
            assert_eq!(
                seeded.status,
                200,
                "case {case:?} attempt {attempt}: PutSession must succeed, got {} {:?}",
                seeded.status,
                String::from_utf8_lossy(&seeded.body)
            );
            let read = read_session(&emulator, &bot, &session, case).await;
            let map = slot_map(case, &read);
            assert_eq!(
                map.keys().map(String::as_str).collect::<Vec<_>>(),
                vec![PIZZA_SIZE],
                "case {case:?} attempt {attempt}: the map names the declared slot alone, \
                 got {map:?}"
            );
            let held = map
                .get(PIZZA_SIZE)
                .and_then(|slot| slot.pointer("/value/interpretedValue"))
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?} attempt {attempt}: the declared slot must hold the value \
                         the caller supplied for it, got {map:?}"
                    )
                })
                .to_string();
            if let Some(expected) = expected {
                assert_eq!(
                    held, *expected,
                    "case {case:?} attempt {attempt}: the declared slot holds the value its own \
                     spelling carried, got {map:?}"
                );
            }
            match &resolved {
                Some(first) => assert_eq!(
                    &held, first,
                    "case {case:?} attempt {attempt}: the same map must resolve to the same \
                     value every time, got {map:?}"
                ),
                None => resolved = Some(held),
            }
        }
    }
}

/// Rule 3: the elicitation settings a dialog action carries for the slot it
/// names belong to the declared slot, so a turn that goes on eliciting that slot
/// keeps them whichever spelling the request named it under — and reports the
/// slot under the declared spelling.
#[tokio::test]
async fn an_elicitation_named_in_another_case_configures_the_declared_slot() {
    let emulator = Emulator::new();
    let bot = pizza_bot(&emulator, "StyleCasePizzaBot", Some(TOP_RESOLUTION), true, None).await;

    for (index, spelling) in spellings().iter().filter(|row| row.declared).enumerate() {
        let session = format!("styled-{index}");
        let case = spelling.case;
        let turn = say_with_state(
            &emulator,
            &bot,
            &session,
            OPENING_UTTERANCE,
            Some(json!({
                "dialogAction": {
                    "type": ELICIT_SLOT,
                    "slotToElicit": spelling.name,
                    "slotElicitationStyle": SPELL_BY_LETTER,
                },
                "intent": {"name": ORDER_PIZZA},
            })),
        )
        .await;
        let expected = json!({
            "type": ELICIT_SLOT,
            "slotToElicit": PIZZA_SIZE,
            "slotElicitationStyle": SPELL_BY_LETTER,
        });
        let action = dialog_action(case, &session_state(case, &turn));
        assert_eq!(
            action, expected,
            "case {case:?}: the elicitation of the declared slot keeps what the request \
             configured for it, got {action}"
        );

        let read = read_session(&emulator, &bot, &session, case).await;
        let stored = dialog_action(case, &read);
        assert_eq!(
            stored, expected,
            "case {case:?}: GetSession must report the same elicitation, got {stored}"
        );
    }
}
