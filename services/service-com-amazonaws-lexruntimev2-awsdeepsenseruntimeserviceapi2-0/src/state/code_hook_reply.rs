// SPDX-License-Identifier: CC0-1.0

//! What a Lambda code hook's reply has to BE before a turn applies it.
//!
//! The reply is read into the modelled shapes a turn is answered with
//! ([`super::code_hook::CodeHookReply`]), and a reply Amazon Lex V2 cannot read
//! into its own response shape fails the turn instead of being applied: "the
//! Lambda function must return a response in the format that Amazon Lex V2
//! expects" (the service's own code-hook documentation). Two classes of reply are
//! refused here, and they are refused differently because they are wrong in
//! different places:
//!
//! * a reply that CANNOT BE DESERIALIZED — an enum-typed member carrying a value
//!   outside the enum, or a dialog action missing a member that action requires —
//!   is a failure of the dependency the turn reached, so it is
//!   [`CodeHookFailed::InvalidResponse`] (the modelled `DependencyFailedException`,
//!   HTTP 424), worded as the reader that could not construct the response says
//!   it;
//! * a reply that deserializes and then names something the BUILT LOCALE does not
//!   declare — a slot to elicit that the intent does not define — is refused as
//!   the request's own `ValidationException` ([`CodeHookFailed::Rejected`]), the
//!   same class the service answers a caller-supplied dialog state that names an
//!   undeclared slot with.
//!
//! Both checks run on the reply BEFORE anything of it is written, so a refused
//! turn leaves the conversation as the engine's own turn found it; and both are
//! driven by the one reader both recognition encodings share, so `RecognizeText`
//! and `RecognizeUtterance` refuse the same reply the same way.
//!
//! Three sub-cases are deliberately NOT refused here, because nothing recorded or
//! documented states the sentence Amazon Lex V2 answers them with and an
//! emulator-authored refusal would be worse than applying the reply: a `Close` or
//! `ConfirmIntent` action that carries no intent, a `subSlotToElicit` naming a sub
//! slot the composite slot does not declare, and an `ElicitSlot` reply naming an
//! INTENT the built locale does not declare (which has no declared slots for
//! [`check_declared_slots`] to resolve the elicited name against at all). Each is
//! a reply a bot author would want refused; none is accepted because it is
//! believed right.

use super::code_hook::{CodeHookFailed, CodeHookReply, DIALOG_ACTION_DELEGATE};
use super::nlu::{DIALOG_ACTION_ELICIT_SLOT, INTENT_STATE_READY_FOR_FULFILLMENT};
use crate::ops::types::{
    CONFIRMATION_STATE_VALUES, DIALOG_ACTION_TYPE_VALUES, INTENT_STATE_VALUES,
    MESSAGE_CONTENT_TYPE_VALUES, STYLE_TYPE_VALUES,
};

/// The reader whose construction of the response a reply that cannot be
/// deserialized is refused on behalf of, as the refusal names it.
const RESPONSE_SHAPE: &str = "IntentResponse";

/// Where the reader states it was reading when it gave up. Fixed text of this
/// refusal class: the reply is a payload a function answered rather than a
/// request stream with a position in it, so there is no source and no offset to
/// report.
const UNKNOWN_SOURCE: &str = "at [Source: UNKNOWN; byte offset: #UNKNOWN]";

/// `sessionState.intent`, as the refusal names the member it found null.
const INTENT_MEMBER: &str = "Intent";

/// `sessionState.dialogAction.slotToElicit`, as the refusal names the member it
/// found null.
const SLOT_TO_ELICIT_MEMBER: &str = "SlotToElicit";

/// `sessionState.intent.state`, as the refusal names the member it found null.
const INTENT_STATE_MEMBER: &str = "IntentState";

/// The reader whose construction of the reply's INTENT a reply that leaves out
/// one of that shape's required properties is refused on behalf of, as the
/// refusal names it: the intent is built on its own, before the response it
/// belongs to is.
const INTENT_BUILDER_SHAPE: &str = "AutoValue_Intent$Builder";

/// `Intent$name`, which the model makes required (`len 1..`) — the one property
/// of a reply's intent the reader has to be given.
const INTENT_NAME_PROPERTY: &str = "name";

/// One enum-typed member a code-hook reply can carry: the Smithy enum shape its
/// target is, as the refusal names it, and the values that enum accepts.
///
/// What a value is CHECKED against is the MODEL's own member set
/// ([`Self::modelled`], the generated `*_VALUES` constant), so an enum cannot
/// drift from the model. [`Self::reported`] is that same set in the order the
/// refusal lists it, which is the reader's own fixed ordering of the enum class
/// rather than the model's declaration order; that the two are the same set is
/// pinned by [`tests::every_reported_enum_is_the_modelled_one`].
#[derive(Debug, Clone, Copy)]
struct ReplyEnum {
    /// The enum shape, as the refusal names it.
    shape: &'static str,
    /// The modelled member set
    /// (`smithy_query(query="shape",shape="<shape>")`), which is what decides
    /// whether a value is accepted.
    modelled: &'static [&'static str],
    /// Every value it accepts, in the order the refusal lists them.
    reported: &'static [&'static str],
}

impl ReplyEnum {
    /// Refuse `value` where this enum does not accept it.
    fn check(self, value: Option<&str>) -> Result<(), CodeHookFailed> {
        let Some(value) = value else {
            return Ok(());
        };
        if self.modelled.contains(&value) {
            return Ok(());
        }
        Err(CodeHookFailed::InvalidResponse(format!(
            "Cannot deserialize value of type `{}` from String \"{value}\": not one of the \
             values accepted for Enum class: [{}] {UNKNOWN_SOURCE}",
            self.shape,
            self.reported.join(", ")
        )))
    }
}

/// `Message$contentType`, "indicates the type of response", whose accepted
/// values are the ones the reader lists for the enum class.
const MESSAGE_CONTENT_TYPE: ReplyEnum = ReplyEnum {
    shape: "MessageContentType",
    modelled: MESSAGE_CONTENT_TYPE_VALUES,
    reported: &["ImageResponseCard", "CustomPayload", "PlainText", "SSML"],
};

/// `DialogAction$type`, "the next action that the bot should take in its
/// interaction with the user".
const DIALOG_ACTION_TYPE: ReplyEnum = ReplyEnum {
    shape: "DialogActionType",
    modelled: DIALOG_ACTION_TYPE_VALUES,
    reported: DIALOG_ACTION_TYPE_VALUES,
};

/// `DialogAction$slotElicitationStyle`, which "configures the slot to use
/// spell-by-letter or spell-by-word style".
const STYLE_TYPE: ReplyEnum = ReplyEnum {
    shape: "StyleType",
    modelled: STYLE_TYPE_VALUES,
    reported: STYLE_TYPE_VALUES,
};

/// `Intent$state`, which "indicates the fulfillment state for the intent".
const INTENT_STATE: ReplyEnum = ReplyEnum {
    shape: "IntentState",
    modelled: INTENT_STATE_VALUES,
    reported: INTENT_STATE_VALUES,
};

/// `Intent$confirmationState`, which "indicates whether the intent has been
/// `Confirmed`, `Denied`, or `None`".
const CONFIRMATION_STATE: ReplyEnum = ReplyEnum {
    shape: "ConfirmationState",
    modelled: CONFIRMATION_STATE_VALUES,
    reported: CONFIRMATION_STATE_VALUES,
};

/// Refuse a reply this service cannot read as an Amazon Lex V2 code-hook
/// response.
///
/// Two rules, each over the whole reply rather than over the member one case
/// happened to misstate:
///
/// 1. every member whose modelled target is an ENUM carries one of that enum's
///    values — `Message$contentType` is "required" and targets `MessageContentType`,
///    whose members are the four the model declares, and the same holds for the
///    dialog action's own type and style and for the intent's two states. A reply
///    carrying any other string is one the reader cannot deserialize;
/// 2. a DIALOG ACTION carries the members that action requires: an `ElicitSlot`
///    action is "the next action is to elicit a slot value from the user"
///    (`DialogAction$type`), so the reply has to say which slot — `slotToElicit`
///    is "the name of the slot that should be elicited" — and of which intent.
///    Without either, the response cannot be constructed at all.
///
/// Reads the reply only, so it is applied before anything of it is written.
pub fn check_readable(reply: &CodeHookReply) -> Result<(), CodeHookFailed> {
    for message in reply.messages.iter().flatten() {
        MESSAGE_CONTENT_TYPE.check(Some(message.content_type.as_str()))?;
    }
    let Some(state) = reply.session_state.as_ref() else {
        return Ok(());
    };
    if let Some(action) = state.dialog_action.as_ref() {
        DIALOG_ACTION_TYPE.check(Some(action.r#type.as_str()))?;
        STYLE_TYPE.check(action.slot_elicitation_style.as_deref())?;
    }
    if let Some(intent) = state.intent.as_ref() {
        INTENT_STATE.check(intent.state.as_deref())?;
        CONFIRMATION_STATE.check(intent.confirmation_state.as_deref())?;
    }
    // What the intent's STATE and the dialog's ACTION have to say together.
    // "`Delegate`: the next action is determined by Amazon Lex V2"
    // (`DialogAction$type`), so a reply that delegates states no outcome for the
    // intent and needs none — Amazon Lex V2 decides it. A reply that names the
    // next action ITSELF is the whole of what the turn becomes, so the intent it
    // carries has to say which state that leaves the intent in, and may not say
    // `ReadyForFulfillment`: "the bot has elicited all the slot values for the
    // intent and is ready to fulfill the intent" (`Intent$state`) is a dialog
    // Amazon Lex V2 has still to carry on with, which is exactly what a reply
    // that takes the next action out of its hands has denied it.
    if let Some((action, intent)) = state
        .dialog_action
        .as_ref()
        .filter(|action| action.r#type != DIALOG_ACTION_DELEGATE)
        .zip(state.intent.as_ref())
    {
        match intent.state.as_deref() {
            None => {
                return Err(not_constructible(INTENT_STATE_MEMBER, &action.r#type));
            }
            Some(INTENT_STATE_READY_FOR_FULFILLMENT) => return Err(intent_state_refused()),
            Some(_) => {}
        }
    }
    if let Some(action) = state
        .dialog_action
        .as_ref()
        .filter(|action| action.r#type == DIALOG_ACTION_ELICIT_SLOT)
    {
        if state.intent.is_none() {
            return Err(not_constructible(INTENT_MEMBER, DIALOG_ACTION_ELICIT_SLOT));
        }
        if action
            .slot_to_elicit
            .as_deref()
            .is_none_or(str::is_empty)
        {
            return Err(not_constructible(
                SLOT_TO_ELICIT_MEMBER,
                DIALOG_ACTION_ELICIT_SLOT,
            ));
        }
    }
    Ok(())
}

/// The refusal a reply whose dialog action leaves out a member that action
/// requires earns: the reader could not construct the response, and it names the
/// member it found null and the action that required it.
fn not_constructible(member: &str, action: &str) -> CodeHookFailed {
    CodeHookFailed::InvalidResponse(format!(
        "Cannot construct instance of `{RESPONSE_SHAPE}`, problem: {member} must not be null \
         when DialogActionType is {action} {UNKNOWN_SOURCE}"
    ))
}

/// The refusal a reply earns whose intent is ready to be fulfilled while the
/// reply itself decides the next action: the reader could not construct the
/// response, and it says which state the intent may not be left in while the
/// next action is not Amazon Lex V2's to decide.
fn intent_state_refused() -> CodeHookFailed {
    CodeHookFailed::InvalidResponse(format!(
        "Cannot construct instance of `{RESPONSE_SHAPE}`, problem: IntentState cannot be \
         {INTENT_STATE_READY_FOR_FULFILLMENT} when DialogActionType is not \
         {DIALOG_ACTION_DELEGATE}. {UNKNOWN_SOURCE}"
    ))
}

/// Refuse a reply whose `sessionState.intent` leaves out a property the modelled
/// shape requires, before anything of the reply is read into that shape.
///
/// "The name of the intent" (`Intent$name`) is required and bounded at `len 1..`,
/// so an intent carrying none — or carrying it empty — is one the reader cannot
/// build at all. It says so as the builder it was constructing: the properties it
/// was not given, by the names the shape declares them under, rather than as the
/// member of the state that held the intent.
///
/// Takes the reply's `sessionState` as the JSON the function answered with,
/// because a missing required property is exactly what the modelled shape cannot
/// be read into.
pub fn check_intent_properties(session_state: &serde_json::Value) -> Result<(), CodeHookFailed> {
    let Some(intent) = session_state
        .get("intent")
        .filter(|intent| intent.is_object())
    else {
        return Ok(());
    };
    let missing: Vec<&str> = [INTENT_NAME_PROPERTY]
        .into_iter()
        .filter(|property| {
            intent
                .get(*property)
                .and_then(serde_json::Value::as_str)
                .is_none_or(str::is_empty)
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(CodeHookFailed::InvalidResponse(format!(
        "Cannot construct instance of `{INTENT_BUILDER_SHAPE}`, problem: Missing required \
         properties: {} {UNKNOWN_SOURCE}",
        missing.join(", ")
    )))
}

/// The sentence a reply that elicits a slot the intent does not declare is
/// refused with. Fixed text: it states the member that is wrong and nothing of
/// the reply.
const SLOT_TO_ELICIT_INVALID: &str = "The slot to elicit is invalid.";

/// Refuse a reply whose elicited slot is not one the matched intent declares in
/// the built locale.
///
/// "The name of the slot that should be elicited from the user"
/// (`DialogAction$slotToElicit`): which slots exist is a property of the INTENT
/// the dialog is on, so an action eliciting a name that intent does not declare
/// asks for a slot nothing could ever fill. `intent_in_turn` is the intent the
/// turn was on, which is the dialog the action belongs to where the reply names
/// no intent of its own.
///
/// A reply naming an intent the locale does not declare is not this rule's: there
/// are no declared slots to resolve the name against at all.
pub fn check_declared_slots(
    model: &super::bot_model::BotLocaleModel,
    reply: &CodeHookReply,
    intent_in_turn: Option<&str>,
) -> Result<(), CodeHookFailed> {
    let Some(state) = reply.session_state.as_ref() else {
        return Ok(());
    };
    let Some(elicited) = state
        .dialog_action
        .as_ref()
        .filter(|action| action.r#type == DIALOG_ACTION_ELICIT_SLOT)
        .and_then(|action| action.slot_to_elicit.as_deref())
    else {
        return Ok(());
    };
    let named = state
        .intent
        .as_ref()
        .map(|intent| intent.name.as_str())
        .or(intent_in_turn);
    let Some(authored) = named.and_then(|name| model.intent(name)) else {
        return Ok(());
    };
    if authored.slot(elicited).is_none() {
        return Err(CodeHookFailed::Rejected(
            SLOT_TO_ELICIT_INVALID.to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! What a reply is refused for, over a table of replies spanning both rules:
    //! which enum member carries a value outside its enum, and which member an
    //! `ElicitSlot` action left out. The leg itself — a real function answering
    //! each of these replies and the turn it earns — is driven end to end in
    //! `core/router/tests/all/lexv2_runtime_code_hook_refusals.rs`.

    use super::*;
    use crate::ops::types::{DialogAction, Intent, Message, SessionState};
    use crate::state::bot_model::{BotLocaleModel, ModelIntent, ModelSlot};

    /// RULE: every value a reported enum accepts is one the MODEL declares, and
    /// every value the model declares is accepted — the refusal's own ordering is
    /// all that differs.
    #[test]
    fn every_reported_enum_is_the_modelled_one() {
        for enumeration in [
            MESSAGE_CONTENT_TYPE,
            DIALOG_ACTION_TYPE,
            STYLE_TYPE,
            INTENT_STATE,
            CONFIRMATION_STATE,
        ] {
            let mut reported = enumeration.reported.to_vec();
            reported.sort_unstable();
            let mut modelled = enumeration.modelled.to_vec();
            modelled.sort_unstable();
            assert_eq!(
                reported, modelled,
                "case {:?}: the values the refusal lists must be the modelled member set, \
                 got {:?} against {:?}",
                enumeration.shape, enumeration.reported, enumeration.modelled
            );
        }
    }

    /// A reply carrying `state`, and the one message `content_type` spells.
    fn reply(state: Option<SessionState>, content_type: Option<&str>) -> CodeHookReply {
        CodeHookReply {
            session_state: state,
            messages: content_type.map(|content_type| {
                vec![Message {
                    content: Some("the hook's own line".to_string()),
                    content_type: content_type.to_string(),
                    image_response_card: None,
                }]
            }),
        }
    }

    /// A dialog state of `action` on `intent`, eliciting `slot`.
    ///
    /// The intent carries a state, because a reply that names the next action
    /// itself has to say what that leaves the intent in: which state it is does
    /// not matter to the rules driven here, so every row that is not about the
    /// state itself carries the one a dialog still being conducted is in.
    fn state(action: &str, slot: Option<&str>, intent: Option<&str>) -> SessionState {
        SessionState {
            dialog_action: Some(DialogAction {
                r#type: action.to_string(),
                slot_to_elicit: slot.map(str::to_string),
                slot_elicitation_style: None,
                sub_slot_to_elicit: None,
            }),
            intent: intent.map(|name| Intent {
                name: name.to_string(),
                state: Some("InProgress".to_string()),
                ..Intent::default()
            }),
            ..SessionState::default()
        }
    }

    /// A dialog state of `action` whose intent carries `intent_state`, where it
    /// carries one at all — the pairing [`a_reply_outside_the_response_format_is_refused`]
    /// drives the state rule over.
    fn paired(action: &str, intent_state: Option<&str>) -> SessionState {
        SessionState {
            intent: Some(Intent {
                name: "BookLocker".to_string(),
                state: intent_state.map(str::to_string),
                ..Intent::default()
            }),
            ..state(action, None, None)
        }
    }

    /// RULE: a reply is applied only when every enum member carries one of its
    /// enum's values, an `ElicitSlot` action names both the slot and the intent,
    /// and the state of the intent it carries goes with the action it decided;
    /// otherwise the turn is refused as a reply that cannot be read.
    #[test]
    fn a_reply_outside_the_response_format_is_refused() {
        // (case, the reply, the detail the refusal carries, empty where the reply
        // is one the reader accepts)
        let rows: [(&str, CodeHookReply, &str); 18] = [
            (
                "a message whose contentType is the modelled PlainText",
                reply(None, Some("PlainText")),
                "",
            ),
            (
                "a message whose contentType is another modelled value",
                reply(None, Some("ImageResponseCard")),
                "",
            ),
            (
                "a message whose contentType is outside the enum",
                reply(None, Some("Markdown")),
                "Cannot deserialize value of type `MessageContentType` from String \
                 \"Markdown\": not one of the values accepted for Enum class: \
                 [ImageResponseCard, CustomPayload, PlainText, SSML] at [Source: UNKNOWN; \
                 byte offset: #UNKNOWN]",
            ),
            (
                "a message whose contentType differs only in case",
                reply(None, Some("plaintext")),
                "Cannot deserialize value of type `MessageContentType` from String \
                 \"plaintext\": not one of the values accepted for Enum class: \
                 [ImageResponseCard, CustomPayload, PlainText, SSML] at [Source: UNKNOWN; \
                 byte offset: #UNKNOWN]",
            ),
            (
                "a dialog action whose type is outside the enum",
                reply(Some(state("Elicit", None, Some("BookLocker"))), None),
                "Cannot deserialize value of type `DialogActionType` from String \
                 \"Elicit\": not one of the values accepted for Enum class: [Close, \
                 ConfirmIntent, Delegate, ElicitIntent, ElicitSlot, None] at [Source: \
                 UNKNOWN; byte offset: #UNKNOWN]",
            ),
            (
                "an intent state outside the enum",
                reply(
                    Some(SessionState {
                        intent: Some(Intent {
                            name: "BookLocker".to_string(),
                            state: Some("Complete".to_string()),
                            ..Intent::default()
                        }),
                        ..SessionState::default()
                    }),
                    None,
                ),
                "Cannot deserialize value of type `IntentState` from String \"Complete\": \
                 not one of the values accepted for Enum class: [Failed, Fulfilled, \
                 FulfillmentInProgress, InProgress, ReadyForFulfillment, Waiting] at \
                 [Source: UNKNOWN; byte offset: #UNKNOWN]",
            ),
            (
                "a confirmation state outside the enum",
                reply(
                    Some(SessionState {
                        intent: Some(Intent {
                            name: "BookLocker".to_string(),
                            confirmation_state: Some("Yes".to_string()),
                            ..Intent::default()
                        }),
                        ..SessionState::default()
                    }),
                    None,
                ),
                "Cannot deserialize value of type `ConfirmationState` from String \"Yes\": \
                 not one of the values accepted for Enum class: [Confirmed, Denied, None] \
                 at [Source: UNKNOWN; byte offset: #UNKNOWN]",
            ),
            (
                "an ElicitSlot action naming both the slot and the intent",
                reply(
                    Some(state("ElicitSlot", Some("size"), Some("BookLocker"))),
                    None,
                ),
                "",
            ),
            (
                "an ElicitSlot action that names no slot",
                reply(Some(state("ElicitSlot", None, Some("BookLocker"))), None),
                "Cannot construct instance of `IntentResponse`, problem: SlotToElicit must \
                 not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte \
                 offset: #UNKNOWN]",
            ),
            (
                "an ElicitSlot action that carries no intent",
                reply(Some(state("ElicitSlot", Some("size"), None)), None),
                "Cannot construct instance of `IntentResponse`, problem: Intent must not be \
                 null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: \
                 #UNKNOWN]",
            ),
            (
                // Only an `ElicitSlot` action requires the two: a `Close` names
                // no slot to elicit and needs none.
                "a Close action that names no slot",
                reply(Some(state("Close", None, Some("BookLocker"))), None),
                "",
            ),
            (
                "a Close reply stating the state its intent ended in",
                reply(Some(paired("Close", Some("Fulfilled"))), None),
                "",
            ),
            (
                "a Close reply stating a failed intent",
                reply(Some(paired("Close", Some("Failed"))), None),
                "",
            ),
            (
                "a Close reply whose intent states no state at all",
                reply(Some(paired("Close", None)), None),
                "Cannot construct instance of `IntentResponse`, problem: IntentState must not \
                 be null when DialogActionType is Close at [Source: UNKNOWN; byte \
                 offset: #UNKNOWN]",
            ),
            (
                "a Close reply whose intent is ready to be fulfilled",
                reply(Some(paired("Close", Some("ReadyForFulfillment"))), None),
                "Cannot construct instance of `IntentResponse`, problem: IntentState cannot \
                 be ReadyForFulfillment when DialogActionType is not Delegate. at [Source: \
                 UNKNOWN; byte offset: #UNKNOWN]",
            ),
            (
                // The same pairing on another action that decides the next step
                // itself: the rule is the action, not the one word `Close`.
                "an ElicitIntent reply whose intent is ready to be fulfilled",
                reply(Some(paired("ElicitIntent", Some("ReadyForFulfillment"))), None),
                "Cannot construct instance of `IntentResponse`, problem: IntentState cannot \
                 be ReadyForFulfillment when DialogActionType is not Delegate. at [Source: \
                 UNKNOWN; byte offset: #UNKNOWN]",
            ),
            (
                // A reply that DELEGATES asks Amazon Lex V2 to decide the next
                // step, so it states no outcome for the intent and needs none.
                "a delegating reply whose intent states no state",
                reply(Some(paired("Delegate", None)), None),
                "",
            ),
            (
                "a delegating reply whose intent is ready to be fulfilled",
                reply(Some(paired("Delegate", Some("ReadyForFulfillment"))), None),
                "",
            ),
        ];

        for (case, reply, expected) in rows {
            let reached = check_readable(&reply);
            match (expected.is_empty(), reached) {
                (true, Ok(())) => {}
                (true, Err(error)) => panic!(
                    "case {case:?}: expected the reply to be read, got {:?}",
                    error.message()
                ),
                (false, Ok(())) => {
                    panic!("case {case:?}: expected the reply to be refused with {expected:?}")
                }
                (false, Err(error)) => assert_eq!(
                    error.message(),
                    format!("Invalid Lambda Response: Received invalid response from Lambda: {expected}"),
                    "case {case:?}: the sentence the refusal carries"
                ),
            }
        }
    }

    /// RULE: the reply's intent has to carry every property the modelled shape
    /// requires — `name`, which is required and non-empty — and a reply that
    /// leaves one out is refused as the builder that was not given it.
    #[test]
    fn an_intent_missing_a_required_property_is_refused() {
        // (case, the sessionState the function answered with, whether it is
        // refused)
        let rows: [(&str, serde_json::Value, bool); 7] = [
            (
                "an intent naming itself",
                serde_json::json!({"intent": {"name": "BookLocker", "state": "Fulfilled"}}),
                false,
            ),
            (
                "an intent with no name member",
                serde_json::json!({"intent": {"state": "Fulfilled"}}),
                true,
            ),
            (
                "an intent whose name is null",
                serde_json::json!({"intent": {"name": null}}),
                true,
            ),
            (
                // `Intent$name` is bounded at `len 1..`, so the empty string is
                // no name either.
                "an intent whose name is empty",
                serde_json::json!({"intent": {"name": ""}}),
                true,
            ),
            (
                "an intent whose name is not a string",
                serde_json::json!({"intent": {"name": 7}}),
                true,
            ),
            (
                "a state carrying no intent at all",
                serde_json::json!({"dialogAction": {"type": "Delegate"}}),
                false,
            ),
            (
                // Not this rule's: a member that is not the shape at all is the
                // reader's own refusal.
                "an intent that is not an object",
                serde_json::json!({"intent": "BookLocker"}),
                false,
            ),
        ];

        for (case, session_state, refused) in rows {
            let reached = check_intent_properties(&session_state);
            match (refused, reached) {
                (false, Ok(())) => {}
                (false, Err(error)) => panic!(
                    "case {case:?}: expected the intent to be read, got {:?}",
                    error.message()
                ),
                (true, Ok(())) => {
                    panic!("case {case:?}: expected the reply to be refused")
                }
                (true, Err(error)) => assert_eq!(
                    error.message(),
                    "Invalid Lambda Response: Received invalid response from Lambda: Cannot \
                     construct instance of `AutoValue_Intent$Builder`, problem: Missing \
                     required properties: name at [Source: UNKNOWN; byte offset: #UNKNOWN]",
                    "case {case:?}: the sentence the refusal carries"
                ),
            }
        }
    }

    /// A locale declaring one intent with one slot.
    fn locale() -> BotLocaleModel {
        BotLocaleModel {
            nlu_intent_confidence_threshold: 0.4,
            // This locale speaks to nobody: a reply's shape is not a property of
            // the voice the bot answers in.
            voice: None,
            intents: vec![ModelIntent {
                name: "BookLocker".to_string(),
                parent_intent_signature: None,
                sample_utterances: vec!["book a locker".to_string()],
                slots: vec![ModelSlot {
                    name: "size".to_string(),
                    required: true,
                    prompt_messages: Vec::new(),
                    max_retries: 2,
                    failure_messages: Vec::new(),
                    slot_type: None,
                    allow_multiple_values: false,
                    built_in_slot_type: None,
                    obfuscated: false,
                    sub_slots: Vec::new(),
                    elicitation_code_hook: None,
                    capture_code_hook: None,
                }],
                confirmation: None,
                closing_messages: Vec::new(),
                fulfillment: None,
                dialog_by_code_hook: true,
                initial_response_code_hook: None,
                input_contexts: Vec::new(),
                output_contexts: Vec::new(),
            }],
        }
    }

    /// One row of the table below: which slot a reply elicits, of which intent,
    /// and whether the locale leaves the turn able to apply it.
    struct SlotRow {
        case: &'static str,
        /// The slot the reply's dialog action elicits.
        elicited: Option<&'static str>,
        /// The intent the reply names, where it names one.
        named: Option<&'static str>,
        /// The intent the TURN was on, which a reply naming none belongs to.
        in_turn: Option<&'static str>,
        /// Whether the reply is refused.
        refused: bool,
    }

    /// RULE: the slot a reply elicits has to be one the matched intent declares
    /// in the built locale; a name it does not declare is refused.
    #[test]
    fn an_elicited_slot_has_to_be_one_the_intent_declares() {
        let rows = [
            SlotRow {
                case: "a slot the intent declares",
                elicited: Some("size"),
                named: Some("BookLocker"),
                in_turn: None,
                refused: false,
            },
            SlotRow {
                case: "a slot the intent does not declare",
                elicited: Some("lockerColour"),
                named: Some("BookLocker"),
                in_turn: None,
                refused: true,
            },
            SlotRow {
                // A slot is named by a name "compared without regard to case"
                // ([`crate::state::bot_model::ModelIntent::slot`]), so another
                // spelling of a declared slot's case names the same slot.
                case: "a declared slot name in another case",
                elicited: Some("SIZE"),
                named: Some("BookLocker"),
                in_turn: None,
                refused: false,
            },
            SlotRow {
                case: "the intent the TURN was on, where the reply names none",
                elicited: Some("lockerColour"),
                named: None,
                in_turn: Some("BookLocker"),
                refused: true,
            },
            SlotRow {
                case: "an intent the locale does not declare",
                elicited: Some("lockerColour"),
                named: Some("NoSuchIntent"),
                in_turn: None,
                refused: false,
            },
            SlotRow {
                case: "no slot elicited at all",
                elicited: None,
                named: Some("BookLocker"),
                in_turn: None,
                refused: false,
            },
        ];

        let model = locale();
        for row in rows {
            let case = row.case;
            let answered = reply(Some(state("ElicitSlot", row.elicited, row.named)), None);
            let reached = check_declared_slots(&model, &answered, row.in_turn);
            match (row.refused, reached) {
                (false, Ok(())) => {}
                (false, Err(error)) => panic!(
                    "case {case:?}: expected the reply to be applied, got {:?}",
                    error.message()
                ),
                (true, Ok(())) => {
                    panic!("case {case:?}: expected the reply to be refused")
                }
                (true, Err(error)) => assert_eq!(
                    error.message(),
                    SLOT_TO_ELICIT_INVALID,
                    "case {case:?}: the sentence the refusal carries"
                ),
            }
        }
    }
}
