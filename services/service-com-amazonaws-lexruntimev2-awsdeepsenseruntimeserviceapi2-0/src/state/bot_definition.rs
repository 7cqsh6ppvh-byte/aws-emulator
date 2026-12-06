// SPDX-License-Identifier: CC0-1.0

//! What the bot's definition says about a dialog state a CALLER seeds.
//!
//! `PutSession` "sets the state of the session with the user. You can use this
//! to set the current intent, attributes, context, and dialog action" — so the
//! state it is handed is not something the runtime derived, it is something a
//! client asserted about a conversation with one bot. Two things follow, and
//! both are read off the built locale [`super::bot_model`] resolved:
//!
//! * the state has to name resources that bot declares, else it describes a
//!   dialog the bot could never be in ([`BotLocaleModel::check_session_state`]);
//! * the dialog it describes is reported as the bot's own, not as the caller
//!   spelled it ([`BotLocaleModel::completed_session_state`]): the active intent
//!   carries the slots that bot declares for it and the dialog members every
//!   reported intent carries, and the conversation is interpreted as being on
//!   that intent;
//! * the messages that state's dialog action sends are the ones the BOT
//!   authors for it, which is what a response reports when the request carries
//!   no messages of its own ([`BotLocaleModel::authored_messages`]).
//!
//! The turn's own side of the same model — matching an utterance, filling slots,
//! choosing the next dialog action — is [`super::nlu`]'s.

use crate::ops::types::{
    Intent, Interpretation, Message, RuntimeHintDetails, RuntimeHints, SessionState,
};
use crate::state::bot_model::{BotLocaleModel, ModelIntent, ModelSlot};
use crate::state::nlu::{active_intent, declared_slots, rendered, DIALOG_ACTION_ELICIT_SLOT};
use crate::state::DIALOG_ACTION_CLOSE;
use std::collections::HashMap;

/// `ConfirmIntent`: the next action is to ask the user to confirm the intent
/// (`DialogAction$type`, whose member set is `DIALOG_ACTION_TYPE_VALUES`).
pub const DIALOG_ACTION_CONFIRM_INTENT: &str = "ConfirmIntent";

/// Why a `sessionState` a caller supplied cannot be stored: it names something
/// the resolved locale does not define, so the dialog it describes is not one
/// this bot could ever be in.
///
/// What is wrong is the KIND of name, not the member that carried it: a state
/// names intents and slots of those intents in more than one place, and an
/// undeclared name is the same fault wherever it is written. The NAME itself
/// travels with the refusal, because it is the one datum a refusal of this class
/// can state, and the operations that word it that way take it from the request.
#[derive(Debug, Clone)]
pub struct SeedRefused {
    /// Which half of the seed wrote the name.
    kind: SeededName,
    /// The undeclared name, exactly as the request spelled it.
    name: String,
}

/// Which half of a seeded dialog state wrote a name the locale does not define.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeededName {
    /// A name the state gives an INTENT is not an intent of the locale:
    /// `sessionState.intent.name`, or a first-level key of
    /// `sessionState.runtimeHints.slotHints`.
    Intent,
    /// A name the state gives a SLOT is not a slot of the intent it names it
    /// under: `sessionState.dialogAction.slotToElicit`, a second-level key of
    /// `sessionState.runtimeHints.slotHints`, or a constituent sub slot named
    /// under one of those.
    Slot,
}

impl SeedRefused {
    /// The state names an INTENT the locale does not declare.
    pub fn intent(name: &str) -> Self {
        Self {
            kind: SeededName::Intent,
            name: name.to_string(),
        }
    }

    /// The state names a SLOT the intent it names it under does not declare.
    pub fn slot(name: &str) -> Self {
        Self {
            kind: SeededName::Slot,
            name: name.to_string(),
        }
    }

    /// The sentence the operations that SET a session's dialog state answer
    /// with — `PutSession`, and the configuration event that opens a
    /// `StartConversation`: one fixed sentence per member, naming which half of
    /// the seed is wrong and no name.
    ///
    /// The intent's sentence is the one a recorded refusal of that door carries.
    /// The slot's is stated in the same form for the sibling member, since no
    /// recording of that refusal is held here: a later recording would word this
    /// one, not the rule it refuses under.
    pub fn message(&self) -> String {
        match self.kind {
            SeededName::Intent => "The intent is invalid.".to_string(),
            SeededName::Slot => "The slot is invalid.".to_string(),
        }
    }

    /// The sentence the operations that take a dialog state ALONGSIDE AN
    /// UTTERANCE answer with — `RecognizeText` and `RecognizeUtterance`: the
    /// fixed sentence of this refusal class with the offending name written into
    /// it, so the refusal states which name it rejected and a client can read it
    /// back off the message.
    ///
    /// The name is the one the REQUEST spelled, reported as it was written: it
    /// is the only variable part of either sentence.
    ///
    /// The intent's sentence is the one a recorded refusal of that door carries.
    /// The slot's is stated in the same form for the sibling member, since no
    /// recording of that refusal is held here.
    pub fn turn_message(&self) -> String {
        let name = &self.name;
        match self.kind {
            SeededName::Intent => format!(
                "Invalid Request: The intent name {name} isn't valid. \
                 Provide a valid intent and try the request again."
            ),
            SeededName::Slot => format!(
                "Invalid Request: The slot name {name} isn't valid. \
                 Provide a valid slot and try the request again."
            ),
        }
    }
}

/// Which of the undeclared `names` a refusal states: the first in name order.
///
/// A map can be keyed by more than one undeclared name, and the sentence that
/// states a name may not depend on how that map happens to be iterated, so the
/// name reported is the same whichever order the keys come out in.
fn stated_first(names: Vec<&str>) -> Option<&str> {
    names.into_iter().min()
}

impl BotLocaleModel {
    /// Refuse a `sessionState` a caller seeded that names something this locale
    /// does not define: the intent it names has to be an intent of the locale,
    /// and the slot its dialog action elicits has to be a slot of that intent.
    ///
    /// A state that names NO intent names nothing to check: which slots exist is
    /// a property of an intent, so an elicited slot beside no intent names
    /// nothing the locale could contradict — it is the next turn, whose intent
    /// the bot decides, that would have to make sense of it.
    ///
    /// The runtime hints the state carries name an intent and a slot of their
    /// own, in their own members, and are checked the same way
    /// ([`BotLocaleModel::check_runtime_hints`]).
    pub fn check_session_state(&self, state: &SessionState) -> Result<(), SeedRefused> {
        self.check_active_dialog(state)?;
        if let Some(hints) = state.runtime_hints.as_ref() {
            self.check_runtime_hints(hints)?;
        }
        Ok(())
    }

    /// The half of the check that reads the dialog the state puts the session in:
    /// the active intent and the slot its dialog action elicits.
    fn check_active_dialog(&self, state: &SessionState) -> Result<(), SeedRefused> {
        let Some(named) = state.intent.as_ref() else {
            return Ok(());
        };
        let intent = self
            .intent(&named.name)
            .ok_or_else(|| SeedRefused::intent(&named.name))?;
        let elicited = state
            .dialog_action
            .as_ref()
            .filter(|action| action.r#type == DIALOG_ACTION_ELICIT_SLOT)
            .and_then(|action| action.slot_to_elicit.as_deref());
        if let Some(undeclared) = elicited.filter(|slot| intent.slot(slot).is_none()) {
            return Err(SeedRefused::slot(undeclared));
        }
        Ok(())
    }

    /// Refuse runtime hints that name a dialog this locale does not declare.
    ///
    /// `slotHints` is keyed by the names of the dialog it hints at: "the first
    /// level of the `slotHints` map is the name of the intent. The second level
    /// is the name of the slot within the intent … The intent name and slot name
    /// must exist" — and inside a composite slot's hints, "the intent name,
    /// composite slot name and the constituent sub slot names must exist". So
    /// every one of those names is looked up on the locale, exactly as the active
    /// dialog's are.
    ///
    /// The intent names are checked FIRST, over the whole map, so a map with more
    /// than one undeclared name is refused for the same reason however the map
    /// happens to be iterated — and which undeclared name the refusal states is
    /// settled the same way ([`stated_first`]).
    fn check_runtime_hints(&self, hints: &RuntimeHints) -> Result<(), SeedRefused> {
        let Some(slot_hints) = hints.slot_hints.as_ref() else {
            return Ok(());
        };
        let mut hinted: Vec<(&ModelIntent, &HashMap<String, RuntimeHintDetails>)> = Vec::new();
        let mut undeclared_intents: Vec<&str> = Vec::new();
        for (intent_name, hinted_slots) in slot_hints {
            match self.intent(intent_name) {
                Some(intent) => hinted.push((intent, hinted_slots)),
                None => undeclared_intents.push(intent_name),
            }
        }
        if let Some(name) = stated_first(undeclared_intents) {
            return Err(SeedRefused::intent(name));
        }
        let mut undeclared_slots: Vec<&str> = Vec::new();
        for (intent, hinted_slots) in hinted {
            for (slot_name, details) in hinted_slots {
                match intent.slot(slot_name) {
                    Some(slot) => undeclared_slots.extend(undeclared_sub_slots(slot, details)),
                    None => undeclared_slots.push(slot_name),
                }
            }
        }
        if let Some(name) = stated_first(undeclared_slots) {
            return Err(SeedRefused::slot(name));
        }
        Ok(())
    }

    /// The dialog state this locale reports for the one a caller SEEDED, and the
    /// interpretations that go with it.
    ///
    /// A seeded state is a client's assertion about a conversation with this bot
    /// (`PutSession` "sets the state of the session with the user"), so what is
    /// stored — and read back — is that dialog as the BOT has it, completed
    /// against the locale exactly as a turn's own dialog is:
    ///
    /// * the active intent names "all of the slots for the intent", the ones the
    ///   locale declares for it, each carrying the value the seed filled or the
    ///   documented null ([`declared_slots`]), and carries the dialog members
    ///   every reported active intent carries ([`active_intent`]);
    /// * the conversation is on that intent, so it is reported as the
    ///   interpretation of the session — "an object containing information about
    ///   an intent that Amazon Lex V2 determined might satisfy the user's
    ///   utterance" (`Interpretation`). Nothing was said to the bot yet, so there
    ///   is no confidence to report for it and no service that interpreted an
    ///   input.
    ///
    /// A state that seeds NO intent leaves the conversation on none, and there is
    /// then nothing to interpret: the list is empty.
    pub fn completed_session_state(
        &self,
        mut state: SessionState,
    ) -> (SessionState, Vec<Interpretation>) {
        let Some(mut seeded) = state.intent.take() else {
            return (state, Vec::new());
        };
        let filled = seeded.slots.take().unwrap_or_default();
        let slots = match self.intent(&seeded.name) {
            Some(authored) => declared_slots(authored, &filled),
            // An intent the locale does not declare has no slots here to name,
            // so what the seed carried for it stands.
            None => filled,
        };
        let intent = active_intent(Intent {
            slots: Some(slots),
            ..seeded
        });
        let interpretations = vec![Interpretation {
            nlu_confidence: None,
            sentiment_response: None,
            intent: Some(intent.clone()),
            interpretation_source: None,
        }];
        state.intent = Some(intent);
        (state, interpretations)
    }

    /// The messages the BOT authors for the dialog state `state` describes,
    /// "ordered ... the order that the messages are defined in the bot".
    ///
    /// A dialog state the bot has a message for is answered with that message:
    /// eliciting a slot plays the slot's own `promptSpecification`, confirming
    /// an intent plays its `intentConfirmationSetting`, and closing one plays
    /// its `intentClosingSetting.closingResponse`. Every other dialog action has
    /// no message authored for it on the bot, so there is nothing to say and
    /// nothing is invented.
    ///
    /// Whichever message it is, it is sent with the dialog's own slot values
    /// written into the references the author put in it
    /// ([`crate::state::nlu::rendered`]) — the state carries the slots the
    /// conversation has filled, and those are what a `{SlotName}` in the message
    /// stands for.
    pub fn authored_messages(&self, state: &SessionState) -> Vec<Message> {
        let Some(action) = state.dialog_action.as_ref() else {
            return Vec::new();
        };
        let Some(named) = state.intent.as_ref() else {
            return Vec::new();
        };
        let Some(intent) = self.intent(&named.name) else {
            return Vec::new();
        };
        let filled = named.slots.clone().unwrap_or_default();
        let authored = match action.r#type.as_str() {
            DIALOG_ACTION_ELICIT_SLOT => action
                .slot_to_elicit
                .as_deref()
                .and_then(|name| intent.slot(name))
                .map(|slot| slot.prompt_messages.clone())
                .unwrap_or_default(),
            DIALOG_ACTION_CONFIRM_INTENT => intent
                .confirmation
                .as_ref()
                .map(|setting| setting.prompt_messages.clone())
                .unwrap_or_default(),
            DIALOG_ACTION_CLOSE => intent.closing_messages.clone(),
            _ => Vec::new(),
        };
        rendered(&authored, &filled)
    }
}

/// Every name hinted below `slot` that the locale does not declare.
///
/// A name hinted directly below a composite slot has to be one of its
/// constituent sub slots — "the constituent sub slot names must exist", and the
/// names a composite slot declares are its `subSlotSetting`'s
/// ([`ModelSlot::sub_slot`]). Below a constituent sub slot there is nothing the
/// locale could declare: "only sub slot hints are supported for composite
/// slots", and a constituent sub slot of a composite slot is not itself
/// composite, so every name hinted below one is undeclared.
///
/// What is refused is a name, so an EMPTY map below a sub slot names nothing and
/// is accepted, exactly as an empty `slotHints` or an empty map of hinted slots
/// is: every level of this check refuses the names it is given, never the
/// presence of the member.
fn undeclared_sub_slots<'a>(slot: &ModelSlot, details: &'a RuntimeHintDetails) -> Vec<&'a str> {
    let Some(sub_slot_hints) = details.sub_slot_hints.as_ref() else {
        return Vec::new();
    };
    let mut undeclared: Vec<&str> = Vec::new();
    for (name, nested) in sub_slot_hints {
        if slot.sub_slot(name).is_none() {
            undeclared.push(name.as_str());
            continue;
        }
        undeclared.extend(
            nested
                .sub_slot_hints
                .iter()
                .flat_map(|below| below.keys().map(String::as_str)),
        );
    }
    undeclared
}

#[cfg(test)]
mod tests {
    //! What a resolved locale says about a dialog state a caller seeded, over a
    //! table of states. The resolution itself is driven end to end over HTTP in
    //! `tests/all/bot_addressing.rs`, against a bot the control plane built.

    use super::*;
    use crate::ops::types::{DialogAction, Intent};
    use crate::state::bot_model::{ModelIntent, ModelSlot, MESSAGE_CONTENT_TYPE_PLAIN_TEXT};

    /// A locale declaring one intent with one prompted slot, one composite slot
    /// with two constituent sub slots, a confirmation prompt and a closing
    /// response.
    fn locale() -> BotLocaleModel {
        BotLocaleModel {
            nlu_intent_confidence_threshold: 0.4,
            // Nothing here is spoken, so the locale needs no voice.
            voice: None,
            intents: vec![ModelIntent {
                name: "OrderShake".to_string(),
                // An intent authored from scratch, so it is based on no built-in
                // intent of Amazon Lex's.
                parent_intent_signature: None,
                sample_utterances: vec!["I would like a shake".to_string()],
                slots: vec![
                    ModelSlot {
                        name: "Flavor".to_string(),
                        required: true,
                        prompt_messages: vec![plain("What flavor would you like?")],
                        max_retries: 2,
                        failure_messages: Vec::new(),
                        slot_type: None,
                        allow_multiple_values: false,
                        built_in_slot_type: None,
                        obfuscated: false,
                        sub_slots: Vec::new(),
                        elicitation_code_hook: None,
                        capture_code_hook: None,
                    },
                    ModelSlot {
                        name: "Pickup".to_string(),
                        required: false,
                        prompt_messages: vec![plain("When would you like it?")],
                        max_retries: 2,
                        failure_messages: Vec::new(),
                        slot_type: None,
                        allow_multiple_values: false,
                        built_in_slot_type: None,
                        obfuscated: false,
                        sub_slots: vec!["Date".to_string(), "Time".to_string()],
                        elicitation_code_hook: None,
                        capture_code_hook: None,
                    },
                ],
                confirmation: Some(crate::state::bot_model::ModelConfirmation {
                    active: true,
                    prompt_messages: vec![plain("Shall I order it?")],
                    max_retries: 2,
                    declination_messages: Vec::new(),
                    failure_messages: Vec::new(),
                    code_hook: None,
                    elicitation_code_hook: None,
                }),
                closing_messages: vec![plain("Your order is placed")],
                fulfillment: None,
                dialog_by_code_hook: false,
                initial_response_code_hook: None,
                input_contexts: Vec::new(),
                output_contexts: Vec::new(),
            }],
        }
    }

    fn plain(content: &str) -> Message {
        Message {
            content: Some(content.to_string()),
            content_type: MESSAGE_CONTENT_TYPE_PLAIN_TEXT.to_string(),
            image_response_card: None,
        }
    }

    fn seed(action: Option<(&str, Option<&str>)>, intent: Option<&str>) -> SessionState {
        SessionState {
            dialog_action: action.map(|(kind, slot)| DialogAction {
                r#type: kind.to_string(),
                slot_to_elicit: slot.map(str::to_string),
                slot_elicitation_style: None,
                sub_slot_to_elicit: None,
            }),
            intent: intent.map(|name| Intent {
                name: name.to_string(),
                ..Intent::default()
            }),
            ..SessionState::default()
        }
    }

    /// A seed carrying nothing but the runtime hints `slot_hints` spells: each
    /// entry is one intent name, one slot name of it, and the sub slot names
    /// hinted below that slot.
    fn hint_seed(slot_hints: &[(&str, &str, &[&str])]) -> SessionState {
        let mut hinted: std::collections::HashMap<
            String,
            std::collections::HashMap<String, RuntimeHintDetails>,
        > = std::collections::HashMap::new();
        for (intent, slot, sub_slots) in slot_hints {
            hinted
                .entry((*intent).to_string())
                .or_default()
                .insert((*slot).to_string(), details(sub_slots));
        }
        SessionState {
            runtime_hints: Some(RuntimeHints {
                slot_hints: Some(hinted),
            }),
            ..SessionState::default()
        }
    }

    /// One slot's hint details: a phrase to prefer, plus one entry per sub slot
    /// name hinted below it.
    fn details(sub_slots: &[&str]) -> RuntimeHintDetails {
        RuntimeHintDetails {
            runtime_hint_values: Some(vec![crate::ops::types::RuntimeHintValue {
                phrase: "chocolate".to_string(),
            }]),
            sub_slot_hints: (!sub_slots.is_empty()).then(|| {
                sub_slots
                    .iter()
                    .map(|name| ((*name).to_string(), RuntimeHintDetails::default()))
                    .collect()
            }),
        }
    }

    /// A seed whose hints nest a level deeper than the locale can declare: the
    /// composite slot's constituent sub slot carries sub slot hints of its OWN.
    /// `names` are the sub slot names hinted at that deepest level, so an empty
    /// slice is the level that names nothing.
    fn nested_hint_seed(names: &[&str]) -> SessionState {
        let under_a_sub_slot = RuntimeHintDetails {
            runtime_hint_values: None,
            sub_slot_hints: Some(
                names
                    .iter()
                    .map(|name| ((*name).to_string(), RuntimeHintDetails::default()))
                    .collect(),
            ),
        };
        let composite = RuntimeHintDetails {
            runtime_hint_values: None,
            sub_slot_hints: Some([("Date".to_string(), under_a_sub_slot)].into_iter().collect()),
        };
        SessionState {
            runtime_hints: Some(RuntimeHints {
                slot_hints: Some(
                    [(
                        "OrderShake".to_string(),
                        [("Pickup".to_string(), composite)].into_iter().collect(),
                    )]
                    .into_iter()
                    .collect(),
                ),
            }),
            ..SessionState::default()
        }
    }

    /// RULE: a seeded session state names resources the locale defines; one that
    /// names an intent, or an elicited slot, it does not is refused, and the
    /// refusal carries the name that was rejected.
    #[test]
    fn a_seed_is_checked_against_the_locale() {
        // (case, seed, the refusal owed — None where the seed is accepted)
        let rows: Vec<(&str, SessionState, Option<String>)> = vec![
            ("no intent named", seed(Some(("Delegate", None)), None), None),
            (
                "an intent the locale declares",
                seed(Some((DIALOG_ACTION_CLOSE, None)), Some("OrderShake")),
                None,
            ),
            (
                "an intent the locale does not declare",
                seed(Some((DIALOG_ACTION_CLOSE, None)), Some("NoSuchIntent")),
                Some(SeedRefused::intent("NoSuchIntent").turn_message()),
            ),
            (
                "an intent differing from a declared one only in case",
                seed(Some((DIALOG_ACTION_CLOSE, None)), Some("ordershake")),
                Some(SeedRefused::intent("ordershake").turn_message()),
            ),
            (
                "eliciting a slot of that intent",
                seed(
                    Some((DIALOG_ACTION_ELICIT_SLOT, Some("Flavor"))),
                    Some("OrderShake"),
                ),
                None,
            ),
            (
                "eliciting a slot the intent does not declare",
                seed(
                    Some((DIALOG_ACTION_ELICIT_SLOT, Some("Size"))),
                    Some("OrderShake"),
                ),
                Some(SeedRefused::slot("Size").turn_message()),
            ),
            (
                "a slot named by a dialog action that elicits nothing",
                seed(Some(("Delegate", Some("Size"))), Some("OrderShake")),
                None,
            ),
            (
                "an elicited slot beside no intent, which names no slot to check",
                seed(Some((DIALOG_ACTION_ELICIT_SLOT, Some("Size"))), None),
                None,
            ),
        ];

        for (case, state, expected) in rows {
            let actual = locale()
                .check_session_state(&state)
                .err()
                .map(|refused| refused.turn_message());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the names a seed's runtime hints are keyed by are looked up on the
    /// locale too — the intent, the slot of that intent, and the constituent sub
    /// slots of a composite slot ("the intent name and slot name must exist";
    /// "the intent name, composite slot name and the constituent sub slot names
    /// must exist").
    #[test]
    fn runtime_hints_name_what_the_locale_declares() {
        // (case, seed, the refusal owed — None where the hints are stored)
        let rows: Vec<(&str, SessionState, Option<String>)> = vec![
            (
                "hints for no slot at all",
                SessionState {
                    runtime_hints: Some(RuntimeHints { slot_hints: None }),
                    ..SessionState::default()
                },
                None,
            ),
            (
                "an intent and slot the locale declares",
                hint_seed(&[("OrderShake", "Flavor", &[])]),
                None,
            ),
            (
                "an intent the locale does not declare",
                hint_seed(&[("NoSuchIntent", "Flavor", &[])]),
                Some(SeedRefused::intent("NoSuchIntent").turn_message()),
            ),
            (
                "an intent differing from a declared one only in case",
                hint_seed(&[("ordershake", "Flavor", &[])]),
                Some(SeedRefused::intent("ordershake").turn_message()),
            ),
            (
                "a slot the intent does not declare",
                hint_seed(&[("OrderShake", "NoSuchSlot", &[])]),
                Some(SeedRefused::slot("NoSuchSlot").turn_message()),
            ),
            (
                "an undeclared intent beside a declared one",
                hint_seed(&[
                    ("OrderShake", "Flavor", &[]),
                    ("NoSuchIntent", "Flavor", &[]),
                ]),
                Some(SeedRefused::intent("NoSuchIntent").turn_message()),
            ),
            (
                "two slots of one intent, one of them undeclared",
                hint_seed(&[
                    ("OrderShake", "Flavor", &[]),
                    ("OrderShake", "NoSuchSlot", &[]),
                ]),
                Some(SeedRefused::slot("NoSuchSlot").turn_message()),
            ),
            (
                "the constituent sub slots a composite slot declares",
                hint_seed(&[("OrderShake", "Pickup", &["Date", "Time"])]),
                None,
            ),
            (
                "a sub slot that composite slot does not declare",
                hint_seed(&[("OrderShake", "Pickup", &["Weekday"])]),
                Some(SeedRefused::slot("Weekday").turn_message()),
            ),
            (
                "sub slots named under a slot that declares none",
                hint_seed(&[("OrderShake", "Flavor", &["Date"])]),
                Some(SeedRefused::slot("Date").turn_message()),
            ),
            (
                "a hint nested below a constituent sub slot, which declares none",
                nested_hint_seed(&["Time"]),
                Some(SeedRefused::slot("Time").turn_message()),
            ),
            (
                "an empty hint map below a constituent sub slot, naming nothing",
                nested_hint_seed(&[]),
                None,
            ),
        ];

        for (case, state, expected) in rows {
            let actual = locale()
                .check_session_state(&state)
                .err()
                .map(|refused| refused.turn_message());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the messages of a dialog state are the ones the bot authored for
    /// that state, and nothing is invented for a state it authored none for.
    #[test]
    fn the_messages_of_a_dialog_state_are_the_bots_own() {
        // (case, seed, the contents owed)
        let rows: Vec<(&str, SessionState, Vec<&str>)> = vec![
            (
                "eliciting a prompted slot",
                seed(
                    Some((DIALOG_ACTION_ELICIT_SLOT, Some("Flavor"))),
                    Some("OrderShake"),
                ),
                vec!["What flavor would you like?"],
            ),
            (
                "confirming the intent",
                seed(
                    Some((DIALOG_ACTION_CONFIRM_INTENT, None)),
                    Some("OrderShake"),
                ),
                vec!["Shall I order it?"],
            ),
            (
                "closing the intent",
                seed(Some((DIALOG_ACTION_CLOSE, None)), Some("OrderShake")),
                vec!["Your order is placed"],
            ),
            (
                "delegating the next step",
                seed(Some(("Delegate", None)), Some("OrderShake")),
                vec![],
            ),
            (
                "eliciting an intent, with none named",
                seed(Some(("ElicitIntent", None)), None),
                vec![],
            ),
            (
                "eliciting a slot of an intent the locale does not declare",
                seed(
                    Some((DIALOG_ACTION_ELICIT_SLOT, Some("Flavor"))),
                    Some("NoSuchIntent"),
                ),
                vec![],
            ),
        ];

        for (case, state, expected) in rows {
            let messages = locale().authored_messages(&state);
            let actual: Vec<&str> = messages
                .iter()
                .filter_map(|message| message.content.as_deref())
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: one refusal class is worded as the OPERATION that answers it words
    /// it, and a wording with a variable part takes that part from the request —
    /// here the undeclared name, which is why the sentence changes with the name
    /// while its fixed text does not.
    #[test]
    fn each_door_words_the_refusal_as_that_operation_does() {
        // (case, the refusal, the seeding doors' sentence, the recognitions')
        let rows: Vec<(&str, SeedRefused, &str, String)> = vec![
            (
                "an undeclared intent",
                SeedRefused::intent("CancelRoom"),
                "The intent is invalid.",
                "Invalid Request: The intent name CancelRoom isn't valid. \
                 Provide a valid intent and try the request again."
                    .to_string(),
            ),
            (
                "another undeclared intent, which only the name differs by",
                SeedRefused::intent("OrderShake2"),
                "The intent is invalid.",
                "Invalid Request: The intent name OrderShake2 isn't valid. \
                 Provide a valid intent and try the request again."
                    .to_string(),
            ),
            (
                "an undeclared slot",
                SeedRefused::slot("Size"),
                "The slot is invalid.",
                "Invalid Request: The slot name Size isn't valid. \
                 Provide a valid slot and try the request again."
                    .to_string(),
            ),
        ];

        for (case, refused, seeded, turn) in rows {
            let actual = refused.message();
            assert_eq!(
                actual, seeded,
                "case {case:?}: expected {seeded:?}, got {actual:?}"
            );
            let actual = refused.turn_message();
            assert_eq!(
                actual, turn,
                "case {case:?}: expected {turn:?}, got {actual:?}"
            );
        }
    }
}
