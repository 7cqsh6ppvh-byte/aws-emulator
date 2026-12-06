// SPDX-License-Identifier: CC0-1.0

//! The CONFIRMATION stage of an intent's dialog, and the branch the user's
//! answer takes it down.
//!
//! The rule under test: an intent that authors an active
//! `intentConfirmationSetting` is confirmed before it is fulfilled. With every
//! required slot filled and no confirmation recorded yet, the turn ends on
//! `sessionState.dialogAction.type` `ConfirmIntent` — "asking the user if the
//! intent is complete and ready to be fulfilled. This is a yes/no question"
//! (`DialogAction$type`) — and sends that setting's `promptSpecification`, with
//! the conversation's slot values written into the `{SlotName}` references the
//! author put in it. The next turn's words answer the question
//! (`Intent$confirmationState`: "indicates whether the intent has been
//! `Confirmed`, `Denied`, or `None` if the confirmation stage has not yet been
//! reached"): a yes records `Confirmed` and lets the dialog close as it would
//! have, a no records `Denied`, leaves the intent `Failed` with the slots it had
//! collected and sends the setting's `declinationResponse`, and an utterance that
//! answers neither leaves the question standing. Either terminal state is what
//! `GetSession` reads back.
//!
//! Asserted over two tables: one spanning the utterance and slot value the dialog
//! runs on and the yes/no words that answer the question (each row carried
//! through `RecognizeText` and read back through `GetSession`), and one spanning
//! what the bot AUTHORS — the setting absent, the setting switched off, the
//! declination response absent, the closing response absent — which is what
//! decides whether there is a question at all and what each branch says.

use serde_json::{json, Value};

use crate::harness::{Emulator, DRAFT, TEST_ALIAS};
use crate::recognize_text_nlu::messages;

/// The locale every bot here is built in.
const LOCALE: &str = "en_US";

/// The intent the fixture declares, its one required slot, and the slot type that
/// slot resolves values against.
const INTENT: &str = "BookRoom";
const SLOT: &str = "RoomKind";
const SLOT_TYPE: &str = "RoomKinds";

/// The values the slot type declares, resolved by `TopResolution`: what the user
/// says for the slot has to be one of them.
const SLOT_VALUES: [&str; 3] = ["single", "double", "suite"];

/// The slot's own `promptSpecification`, for the turn that still has to elicit
/// it.
const SLOT_PROMPT: &str = "What kind of room?";

/// The intent's `intentConfirmationSetting.promptSpecification`, which refers to
/// the slot the dialog filled.
const CONFIRMATION_PROMPT: &str = "Shall I book a {RoomKind} room?";

/// Its `declinationResponse`, and the `intentClosingSetting.closingResponse`.
const DECLINATION: &str = "Fine, nothing was booked.";
const CLOSING: &str = "Your room is booked.";

/// The members of `ConfirmationState` an answered question records
/// (`smithy_query(query="shape",shape="ConfirmationState")`: Confirmed, Denied,
/// None).
const CONFIRMED: &str = "Confirmed";
const DENIED: &str = "Denied";
const UNREACHED: &str = "None";

/// The members of `IntentState` the two branches leave behind
/// (`smithy_query(query="shape",shape="IntentState")`: Failed, Fulfilled,
/// InProgress, ReadyForFulfillment, Waiting, FulfillmentInProgress).
const FAILED: &str = "Failed";
const FULFILLED: &str = "Fulfilled";
const IN_PROGRESS: &str = "InProgress";
const READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";

/// The members of `DialogActionType` a turn of this dialog ends on
/// (`smithy_query(query="shape",shape="DialogActionType")`: Close, ConfirmIntent,
/// Delegate, ElicitIntent, ElicitSlot, None).
const CLOSE: &str = "Close";
const CONFIRM_INTENT: &str = "ConfirmIntent";
const ELICIT_SLOT: &str = "ElicitSlot";

/// What the bot AUTHORS for the confirmation of its intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Authored {
    /// The `intentConfirmationSetting.active` flag, or `None` for an intent that
    /// authors no confirmation setting at all.
    confirmation: Option<bool>,
    /// Does the setting author a `declinationResponse`?
    declination: bool,
    /// Does the intent author an `intentClosingSetting.closingResponse`?
    closing: bool,
}

/// The whole setting authored and active, which is the fixture the first table
/// runs on.
const FULLY_AUTHORED: Authored = Authored {
    confirmation: Some(true),
    declination: true,
    closing: true,
};

/// Build a bot whose one intent has one required slot and the confirmation
/// `authored` describes. Answers the `botId` the control plane minted.
async fn fixture(emulator: &Emulator, name: &str, authored: Authored) -> String {
    let bot_id = emulator.create_bot(name).await;
    emulator.create_locale(&bot_id, LOCALE).await;
    let prefix = format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales/{LOCALE}");

    // A closed value list resolved by `TopResolution`, so only a value the type
    // declares fills the slot.
    let values: Vec<Value> = SLOT_VALUES
        .iter()
        .map(|value| json!({"sampleValue": {"value": value}}))
        .collect();
    let slot_type = emulator
        .send_control_plane(
            "PUT",
            &format!("{prefix}/slottypes"),
            Some(json!({
                "slotTypeName": SLOT_TYPE,
                "valueSelectionSetting": {"resolutionStrategy": "TopResolution"},
                "slotTypeValues": values,
            })),
        )
        .await;
    assert_eq!(
        slot_type.status,
        200,
        "fixture {name}: CreateSlotType must answer 200, got {} {:?}",
        slot_type.status,
        String::from_utf8_lossy(&slot_type.body)
    );
    let slot_type_id = slot_type
        .json()
        .get("slotTypeId")
        .and_then(Value::as_str)
        .expect("CreateSlotType reports the slotTypeId it minted")
        .to_string();

    let mut intent_body = json!({
        "intentName": INTENT,
        "sampleUtterances": [
            {"utterance": format!("book a {{{SLOT}}} room")},
            {"utterance": "book a room"},
        ],
    });
    if let Some(active) = authored.confirmation {
        let mut setting = json!({
            "active": active,
            "promptSpecification": {
                "messageGroups": [{"message": {"plainTextMessage": {"value": CONFIRMATION_PROMPT}}}],
                "maxRetries": 1,
            },
        });
        if authored.declination {
            setting["declinationResponse"] = json!({
                "messageGroups": [{"message": {"plainTextMessage": {"value": DECLINATION}}}],
            });
        }
        intent_body["intentConfirmationSetting"] = setting;
    }
    if authored.closing {
        intent_body["intentClosingSetting"] = json!({
            "closingResponse": {
                "messageGroups": [{"message": {"plainTextMessage": {"value": CLOSING}}}],
            },
        });
    }

    let intent = emulator
        .send_control_plane("PUT", &format!("{prefix}/intents"), Some(intent_body.clone()))
        .await;
    assert_eq!(
        intent.status,
        200,
        "fixture {name}: CreateIntent must answer 200, got {} {:?}",
        intent.status,
        String::from_utf8_lossy(&intent.body)
    );
    let intent_id = intent
        .json()
        .get("intentId")
        .and_then(Value::as_str)
        .expect("CreateIntent reports the intentId it minted")
        .to_string();

    let slot = emulator
        .send_control_plane(
            "PUT",
            &format!("{prefix}/intents/{intent_id}/slots"),
            Some(json!({
                "slotName": SLOT,
                "slotTypeId": slot_type_id,
                "valueElicitationSetting": {
                    "slotConstraint": "Required",
                    "promptSpecification": {
                        "messageGroups": [{
                            "message": {"plainTextMessage": {"value": SLOT_PROMPT}},
                        }],
                        "maxRetries": 2,
                    },
                },
            })),
        )
        .await;
    assert_eq!(
        slot.status,
        200,
        "fixture {name}: CreateSlot must answer 200, got {} {:?}",
        slot.status,
        String::from_utf8_lossy(&slot.body)
    );
    let slot_id = slot
        .json()
        .get("slotId")
        .and_then(Value::as_str)
        .expect("CreateSlot reports the slotId it minted")
        .to_string();

    // Every slot of an intent has to be ordered by its `slotPriorities` for the
    // locale to build, and ordering them replaces the intent.
    let mut update = intent_body;
    update["slotPriorities"] = json!([{"priority": 1, "slotId": slot_id}]);
    let updated = emulator
        .send_control_plane("PUT", &format!("{prefix}/intents/{intent_id}"), Some(update))
        .await;
    assert_eq!(
        updated.status,
        200,
        "fixture {name}: UpdateIntent must answer 200, got {} {:?}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );
    emulator.build_locale(&bot_id, LOCALE).await;
    bot_id
}

/// The session URI of `session_id` against that bot's test alias.
fn session_path(bot_id: &str, session_id: &str) -> String {
    format!("/bots/{bot_id}/botAliases/{TEST_ALIAS}/botLocales/{LOCALE}/sessions/{session_id}")
}

/// One `RecognizeText` turn, asserted served.
async fn say(emulator: &Emulator, path: &str, case: &str, text: &str) -> Value {
    let reply = emulator
        .send("POST", &format!("{path}/text"), Some(json!({"text": text})))
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: RecognizeText {text:?} must answer 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.json()
}

/// One `GetSession`, asserted served.
async fn read(emulator: &Emulator, path: &str, case: &str) -> Value {
    let reply = emulator.send("GET", path, None).await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: GetSession must answer 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.json()
}

/// The dialog a reply reports: the dialog action's type, and the active intent's
/// name, state and confirmation state.
fn dialog(reply: &Value) -> (String, String, String, String) {
    let text = |pointer: &str| {
        reply
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    (
        text("/sessionState/dialogAction/type"),
        text("/sessionState/intent/name"),
        text("/sessionState/intent/state"),
        text("/sessionState/intent/confirmationState"),
    )
}

/// The `interpretedValue` the reported dialog holds for the fixture's slot.
fn slot_value(reply: &Value) -> Option<String> {
    reply
        .pointer(&format!(
            "/sessionState/intent/slots/{SLOT}/value/interpretedValue"
        ))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The confirmation prompt as the dialog renders it for `value`: the fixed text
/// the author wrote, with the slot reference filled by the session's own value.
fn rendered_prompt(value: &str) -> String {
    CONFIRMATION_PROMPT.replace(&format!("{{{SLOT}}}"), value)
}

/// Which branch an answer takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Branch {
    /// A yes: the intent is confirmed and the dialog closes on it.
    Confirms,
    /// A no: the intent is denied and the dialog fails.
    Denies,
    /// Neither: the question stands and is put again.
    Stands,
}

/// One row of the first table: the utterance that opens the dialog, the slot
/// value it fills, the words that answer the question, and the branch they take.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    said: &'static str,
    value: &'static str,
    answer: &'static str,
    branch: Branch,
}

/// The table: both branches and the answer that is neither, over the slot values
/// the type declares and over utterances that fill the slot in one turn as well
/// as ones that leave it to be elicited. The yes/no words span the everyday
/// forms, not only the two the issue cited, and the sentences that carry them.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a fully slotted utterance confirmed with yes",
            said: "book a suite room",
            value: "suite",
            answer: "yes",
            branch: Branch::Confirms,
        },
        Row {
            case: "another slot value, confirmed with a different word",
            said: "book a double room",
            value: "double",
            answer: "Sure!",
            branch: Branch::Confirms,
        },
        Row {
            case: "a slot elicited over two turns, then confirmed",
            said: "book a room",
            value: "single",
            answer: "yeah",
            branch: Branch::Confirms,
        },
        Row {
            case: "a fully slotted utterance declined with no",
            said: "book a suite room",
            value: "suite",
            answer: "no",
            branch: Branch::Denies,
        },
        Row {
            case: "another slot value, declined with a different word",
            said: "book a single room",
            value: "single",
            answer: "nope",
            branch: Branch::Denies,
        },
        Row {
            case: "a slot elicited over two turns, then declined",
            said: "book a room",
            value: "double",
            answer: "cancel",
            branch: Branch::Denies,
        },
        Row {
            case: "an answer that is neither a yes nor a no",
            said: "book a double room",
            value: "double",
            answer: "hmm let me think about it",
            branch: Branch::Stands,
        },
        Row {
            // The words are read in the order they were said, so the first of
            // them that answers the question is the answer.
            case: "an answer whose yes is followed by words that are not an answer",
            said: "book a suite room",
            value: "suite",
            answer: "yes please go ahead",
            branch: Branch::Confirms,
        },
        Row {
            case: "an answer whose no leads the sentence",
            said: "book a double room",
            value: "double",
            answer: "no, not today",
            branch: Branch::Denies,
        },
    ]
}

#[tokio::test]
async fn a_filled_intent_is_confirmed_and_the_answer_takes_the_branch() {
    let emulator = Emulator::new();
    let bot_id = fixture(&emulator, "ConfirmBookRoom", FULLY_AUTHORED).await;

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let path = session_path(&bot_id, &format!("confirm-{index}"));

        // The dialog up to the question: the opening utterance, plus the answer
        // to the slot's own prompt where that utterance left the slot open.
        let mut turn = say(&emulator, &path, case, row.said).await;
        if dialog(&turn).0 == ELICIT_SLOT {
            assert_eq!(
                messages(&turn),
                vec![SLOT_PROMPT.to_string()],
                "case {case:?}: a turn that elicits the slot sends its prompt, got {turn}"
            );
            turn = say(&emulator, &path, case, row.value).await;
        }

        // The question itself: the step the dialog reached, the prompt rendered
        // with the value the conversation filled, and an intent still in
        // progress whose confirmation stage has not been answered.
        assert_eq!(
            dialog(&turn),
            (
                CONFIRM_INTENT.to_string(),
                INTENT.to_string(),
                IN_PROGRESS.to_string(),
                UNREACHED.to_string()
            ),
            "case {case:?}: a filled intent is confirmed before it is fulfilled, got {turn}"
        );
        assert_eq!(
            messages(&turn),
            vec![rendered_prompt(row.value)],
            "case {case:?}: the confirmation prompt is sent with the session's slot value, \
             got {turn}"
        );
        assert_eq!(
            slot_value(&turn).as_deref(),
            Some(row.value),
            "case {case:?}: the dialog holds the value it collected, got {turn}"
        );

        // The answer, and the branch it takes.
        let answered = say(&emulator, &path, case, row.answer).await;
        let (owed_action, owed_state, owed_confirmation, owed_messages) = match row.branch {
            Branch::Confirms => (CLOSE, FULFILLED, CONFIRMED, vec![CLOSING.to_string()]),
            Branch::Denies => (CLOSE, FAILED, DENIED, vec![DECLINATION.to_string()]),
            Branch::Stands => (
                CONFIRM_INTENT,
                IN_PROGRESS,
                UNREACHED,
                vec![rendered_prompt(row.value)],
            ),
        };
        assert_eq!(
            dialog(&answered),
            (
                owed_action.to_string(),
                INTENT.to_string(),
                owed_state.to_string(),
                owed_confirmation.to_string()
            ),
            "case {case:?}: answering {:?} must leave {owed_action}/{owed_state}/\
             {owed_confirmation}, got {answered}",
            row.answer
        );
        assert_eq!(
            messages(&answered),
            owed_messages,
            "case {case:?}: answering {:?} must send {owed_messages:?}, got {answered}",
            row.answer
        );
        // Whichever branch it took, the slots the dialog collected are still
        // there: a declined intent was cancelled, not forgotten.
        assert_eq!(
            slot_value(&answered).as_deref(),
            Some(row.value),
            "case {case:?}: the answered dialog keeps the slots it collected, got {answered}"
        );

        // ROUND TRIP: a later read of the session reports the same dialog.
        let stored = read(&emulator, &path, case).await;
        assert_eq!(
            dialog(&stored),
            dialog(&answered),
            "case {case:?}: GetSession must report the dialog the turn left, got {stored}"
        );
        assert_eq!(
            slot_value(&stored).as_deref(),
            Some(row.value),
            "case {case:?}: GetSession must report the slots the dialog holds, got {stored}"
        );
        assert_eq!(
            messages(&stored),
            owed_messages,
            "case {case:?}: GetSession must report the messages the turn sent, got {stored}"
        );
    }
}

/// The third table: a dialog state a CALLER seeded carries the answer, so the
/// turn that follows it is where the recorded confirmation leads.
#[tokio::test]
async fn a_recorded_confirmation_decides_the_turn_that_follows_it() {
    // (case, the confirmationState the seed carries, the step the next turn
    //  reaches, the intent state it leaves, the messages it sends). The rows
    //  span the whole modelled enum, so the stage that has not been reached and
    //  each answer to it are all driven.
    let rows: [(&str, &str, &str, &str, Vec<String>); 3] = [
        (
            "a seed whose confirmation stage has not been reached",
            UNREACHED,
            CONFIRM_INTENT,
            IN_PROGRESS,
            vec![rendered_prompt("suite")],
        ),
        (
            "a seed carrying the user's yes",
            CONFIRMED,
            CLOSE,
            FULFILLED,
            vec![CLOSING.to_string()],
        ),
        (
            "a seed carrying the user's no",
            DENIED,
            CLOSE,
            FAILED,
            vec![DECLINATION.to_string()],
        ),
    ];

    let emulator = Emulator::new();
    let bot_id = fixture(&emulator, "SeededConfirmation", FULLY_AUTHORED).await;

    for (index, (case, seeded, action, state, played)) in rows.iter().enumerate() {
        let path = session_path(&bot_id, &format!("seeded-{index}"));
        // A dialog the bot could be in: its intent, with the required slot
        // filled, and the next action left to Amazon Lex V2 to determine.
        let seed = json!({
            "sessionState": {
                "dialogAction": {"type": "Delegate"},
                "intent": {
                    "name": INTENT,
                    "state": IN_PROGRESS,
                    "confirmationState": seeded,
                    "slots": {SLOT: {"value": {"interpretedValue": "suite"}}},
                },
            },
        });
        let put = emulator.send("POST", &path, Some(seed)).await;
        assert_eq!(
            put.status,
            200,
            "case {case:?}: PutSession must accept the seeded dialog, got {} {:?}",
            put.status,
            String::from_utf8_lossy(&put.body)
        );

        // An utterance the locale matches nothing of, so the turn is a turn of
        // the dialog the seed describes rather than a new intent.
        let turn = say(&emulator, &path, case, "go on then").await;
        assert_eq!(
            dialog(&turn),
            (
                action.to_string(),
                INTENT.to_string(),
                state.to_string(),
                seeded.to_string()
            ),
            "case {case:?}: expected {action}/{state} on the recorded answer, got {turn}"
        );
        assert_eq!(
            &messages(&turn),
            played,
            "case {case:?}: expected the messages {played:?}, got {turn}"
        );
    }
}

/// The second table: what the bot authors decides whether there is a question at
/// all, and what each branch of it says.
#[tokio::test]
async fn what_the_bot_authors_decides_the_confirmation_stage() {
    // (case, what is authored, the step the filled turn reaches, the intent
    //  state it leaves, the messages it sends, and — for the rows that do ask —
    //  what the declination then says)
    type Owed = (&'static str, Authored, &'static str, &'static str, Vec<String>);
    let rows: Vec<Owed> = vec![
        (
            "no confirmation setting at all, so nothing is confirmed",
            Authored {
                confirmation: None,
                declination: false,
                closing: true,
            },
            CLOSE,
            FULFILLED,
            vec![CLOSING.to_string()],
        ),
        (
            "a confirmation setting that is not active asks nothing",
            Authored {
                confirmation: Some(false),
                declination: true,
                closing: true,
            },
            CLOSE,
            FULFILLED,
            vec![CLOSING.to_string()],
        ),
        (
            "an active setting with no declination response still asks",
            Authored {
                confirmation: Some(true),
                declination: false,
                closing: true,
            },
            CONFIRM_INTENT,
            IN_PROGRESS,
            vec![rendered_prompt("suite")],
        ),
        (
            "an active setting on an intent with no closing response",
            Authored {
                confirmation: Some(true),
                declination: true,
                closing: false,
            },
            CONFIRM_INTENT,
            IN_PROGRESS,
            vec![rendered_prompt("suite")],
        ),
    ];

    for (index, (case, authored, action, state, played)) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let bot_id = fixture(&emulator, &format!("AuthoredBot{index}"), *authored).await;
        let path = session_path(&bot_id, &format!("authored-{index}"));

        let turn = say(&emulator, &path, case, "book a suite room").await;
        let (reached, name, reached_state, confirmation) = dialog(&turn);
        assert_eq!(
            (reached.as_str(), name.as_str(), reached_state.as_str()),
            (*action, INTENT, *state),
            "case {case:?}: expected {action}/{state}, got {turn}"
        );
        assert_eq!(
            confirmation, UNREACHED,
            "case {case:?}: no answer has been given, so the stage is unreached, got {turn}"
        );
        assert_eq!(
            &messages(&turn),
            played,
            "case {case:?}: expected the messages {played:?}, got {turn}"
        );

        if reached != CONFIRM_INTENT {
            continue;
        }

        // The declination of a setting that authors no response says nothing,
        // and still denies the intent; the state the confirmed twin reaches is
        // the one an intent with nothing left to elicit reaches — fulfilled by
        // the bot where it has a closing response of its own, the caller's to
        // fulfil otherwise.
        let declined = say(&emulator, &path, case, "no thanks").await;
        assert_eq!(
            dialog(&declined),
            (
                CLOSE.to_string(),
                INTENT.to_string(),
                FAILED.to_string(),
                DENIED.to_string()
            ),
            "case {case:?}: a no denies the intent and fails the dialog, got {declined}"
        );
        let owed_declination = if authored.declination {
            vec![DECLINATION.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            messages(&declined),
            owed_declination,
            "case {case:?}: the declination says what the setting authored, got {declined}"
        );

        let twin = session_path(&bot_id, &format!("authored-twin-{index}"));
        say(&emulator, &twin, case, "book a suite room").await;
        let confirmed = say(&emulator, &twin, case, "yes").await;
        let owed_state = if authored.closing {
            FULFILLED
        } else {
            READY_FOR_FULFILLMENT
        };
        assert_eq!(
            dialog(&confirmed),
            (
                CLOSE.to_string(),
                INTENT.to_string(),
                owed_state.to_string(),
                CONFIRMED.to_string()
            ),
            "case {case:?}: a yes confirms the intent and closes the dialog, got {confirmed}"
        );
        let owed_closing = if authored.closing {
            vec![CLOSING.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            messages(&confirmed),
            owed_closing,
            "case {case:?}: the closed dialog says what the intent authored, got {confirmed}"
        );
    }
}
