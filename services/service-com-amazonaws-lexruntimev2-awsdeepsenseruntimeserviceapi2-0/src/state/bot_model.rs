// SPDX-License-Identifier: CC0-1.0

//! The built bot locale a conversation turn is interpreted against.
//!
//! `RecognizeText` and `RecognizeUtterance` "interpret the user input using the
//! machine learning model that it build for the bot" — and that bot is NOT this
//! runtime's resource: it is authored through the Lex Models V2 control plane
//! (`CreateBot`, `CreateBotLocale`, `CreateSlotType`, `CreateIntent`,
//! `CreateSlot`) and made servable by `BuildBotLocale`. This module is the one
//! place that reads it: it resolves the bot alias a request addresses to the bot
//! version the alias points at, checks that version's locale is built, and
//! copies out exactly what a turn needs — the locale's confidence threshold, its
//! intents, their sample utterances, and the slots to elicit with the vocabulary
//! each resolves against.
//!
//! Nothing here is authored in this crate: a value this module reports was
//! stored by the control plane, so a turn can only recognise what the client
//! actually built.
//!
//! Resolving the ADDRESS — the bot/alias pair and the locale behind it — is the
//! other half of the same reading, and it belongs to the operations that need
//! the MODEL behind the address: the ones that interpret an utterance or seed a
//! dialog state read it here ([`built_locale`]), so an address naming no alias
//! of that bot, or a locale the alias disables or that version holds unbuilt, is
//! refused AS the address by those. An operation that only REPORTS or REMOVES
//! the session held under the four labels reads nothing here: it resolves the
//! session those labels key and nothing else, and states an absent one in the
//! sentence Amazon Lex V2 words it with
//! ([`crate::state::session_not_found_message`]).

use crate::ops::types::{
    ActiveContext, ActiveContextTimeToLive, Button, ImageResponseCard, Message, Value,
};
use crate::state::built_in_slot_types;
use crate::state::built_in_utterances::built_in_utterances;
use crate::state::nlu::{
    INTENT_STATE_FAILED, INTENT_STATE_FULFILLED, INTENT_STATE_READY_FOR_FULFILLMENT,
};
use crate::state::FALLBACK_INTENT;
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2 as lexmodels;

/// The shapes the control plane authored a bot with, under one name so a reader
/// can tell an authored shape from this service's own runtime shape of the same
/// name (both models declare a `Message`).
use lexmodels::ops::types as authored;

/// What Amazon Lex V2 answers a runtime call addressed to a bot and locale whose
/// model it cannot serve: a locale that was never built has no runtime model,
/// and one the addressed alias disables is not available for use, so the
/// combination the request names is not one the runtime can hold a conversation
/// against.
///
/// The sentence has no variable part — it names neither the bot id nor the
/// locale id the request carried — so every such refusal of this service carries
/// exactly this text.
pub const BOT_LOCALE_NOT_VALID_MESSAGE: &str =
    "The provided BotId/BotLocale combination is not valid. Please update the BotId/BotLocale \
     combination and retry your request.";

/// What Amazon Lex V2 answers a runtime call whose `botId`/`botAliasId` pair
/// resolves to no alias of that bot: a different misconfiguration from a locale
/// that was never built ([`BOT_LOCALE_NOT_VALID_MESSAGE`]), and the only thing
/// that tells the two apart is the sentence.
///
/// The two ids the request addressed the alias by are the variable parts, taken
/// from the request's own path labels and reported back verbatim; the text after
/// them is fixed.
pub fn bot_alias_not_valid_message(bot_id: &str, bot_alias_id: &str) -> String {
    format!("{bot_id}/{bot_alias_id} is not a valid BotId/BotAliasId combination.")
}

/// The `slotConstraint` of a slot Amazon Lex V2 must have a value for before the
/// intent can be fulfilled. The modelled `SlotConstraint` admits only this and
/// `Optional` (`lexmodels#SLOT_CONSTRAINT_VALUES`).
pub const SLOT_CONSTRAINT_REQUIRED: &str = "Required";

/// The `resolutionStrategy` that resolves what the user said to a value the slot
/// type declares: "`TOP_RESOLUTION` - If there is a resolution list for the
/// slot, return the first value in the resolution list as the slot type value.
/// If there is no resolution list, null is returned"
/// (`SlotValueSelectionSetting$resolutionStrategy`).
pub const RESOLUTION_STRATEGY_TOP_RESOLUTION: &str = "TopResolution";

/// The `obfuscationSetting.obfuscationSettingType` that obscures a slot's value
/// in the conversation logs: "if the value of the `obfuscationSetting` parameter
/// is `DefaultObfuscation`, slot values are obfuscated in the log output"
/// (`CreateSlot`'s own documentation), against the `None` the same enum admits.
const OBFUSCATION_DEFAULT: &str = "DefaultObfuscation";

/// `PlainText`, and the three other members of the runtime's
/// `MessageContentType` enum (`MESSAGE_CONTENT_TYPE_VALUES`): which one a
/// message carries is read off the authored message's own shape.
pub(crate) const MESSAGE_CONTENT_TYPE_PLAIN_TEXT: &str = "PlainText";
/// See [`MESSAGE_CONTENT_TYPE_PLAIN_TEXT`].
const CONTENT_TYPE_CUSTOM_PAYLOAD: &str = "CustomPayload";
/// See [`MESSAGE_CONTENT_TYPE_PLAIN_TEXT`].
const CONTENT_TYPE_SSML: &str = "SSML";
/// See [`MESSAGE_CONTENT_TYPE_PLAIN_TEXT`].
const CONTENT_TYPE_IMAGE_RESPONSE_CARD: &str = "ImageResponseCard";

/// One built locale, as a turn reads it.
#[derive(Debug, Clone)]
pub struct BotLocaleModel {
    /// The locale's own `nluIntentConfidenceThreshold`: "the specified
    /// confidence threshold for inserting the `AMAZON.FallbackIntent`", so an
    /// utterance whose best-matching intent scores below it is the fallback.
    pub nlu_intent_confidence_threshold: f64,
    /// The locale's own `voiceSettings`: "the Amazon Polly voice Amazon Lex uses
    /// for voice interaction with the user" (`DescribeBotLocale$voiceSettings`),
    /// or `None` for a locale that was built with none — a locale that speaks to
    /// nobody, since there is no voice to speak in
    /// ([`crate::state::speech`]).
    pub voice: Option<LocaleVoice>,
    /// The intents the locale declares, in the order it acquired them.
    pub intents: Vec<ModelIntent>,
}

/// The Amazon Polly voice one built locale speaks in: the `voiceSettings` the
/// control plane holds for it, as the synthesis asks Amazon Polly for it.
#[derive(Debug, Clone)]
pub struct LocaleVoice {
    /// `voiceSettings.voiceId`, "the identifier of the Amazon Polly voice to
    /// use" — required of the shape, so a locale that has voice settings names
    /// one.
    pub voice_id: String,
    /// `voiceSettings.engine`, "the type of Amazon Polly voice that Amazon Lex
    /// should use", or `None` where the locale names none: "if you do not
    /// specify a value, the default is `standard`", which is Amazon Polly's own
    /// default for the member, so the synthesis names none either.
    pub engine: Option<String>,
}

impl BotLocaleModel {
    /// The intent of this locale that name declares, or `None` for a name the
    /// locale does not hold.
    pub fn intent(&self, name: &str) -> Option<&ModelIntent> {
        self.intents.iter().find(|intent| intent.name == name)
    }

    /// The FALLBACK intent of this locale: the one built on the built-in intent
    /// Amazon Lex uses "when it can't determine another intent to invoke",
    /// which the control plane adds to every locale as it creates it.
    pub fn fallback_intent(&self) -> Option<&ModelIntent> {
        self.intents.iter().find(|intent| intent.is_fallback())
    }

    /// The NAME the locale's fallback intent is reported by: the authored one
    /// where the locale declares it, else [`crate::state::FALLBACK_INTENT`], the
    /// name Amazon Lex gives the intent it adds to a locale.
    pub fn fallback_intent_name(&self) -> String {
        self.fallback_intent()
            .map_or_else(|| FALLBACK_INTENT.to_string(), |intent| intent.name.clone())
    }
}

/// One intent of a built locale.
#[derive(Debug, Clone)]
pub struct ModelIntent {
    pub name: String,
    /// The built-in intent this one is based on, as `parentIntentSignature`
    /// names it, or `None` for an intent authored from scratch. It is what tells
    /// the locale's fallback intent from its own intents, whatever either is
    /// named.
    pub parent_intent_signature: Option<String>,
    /// The utterances authored on the intent. An intent built on a built-in
    /// intent Amazon Lex supplies also answers to Amazon's own utterances for
    /// it, which are not part of the bot and so are not held here.
    pub sample_utterances: Vec<String>,
    /// The slots of the intent, in the order `slotPriorities` elicits them.
    pub slots: Vec<ModelSlot>,
    /// The intent's `intentConfirmationSetting`: the step that asks the user to
    /// confirm the intent before it is fulfilled, or `None` for an intent that
    /// authors none and is therefore fulfilled without being confirmed.
    pub confirmation: Option<ModelConfirmation>,
    /// The messages the intent's `intentClosingSetting` closing response sends
    /// once the intent is ready to be fulfilled; empty when none is authored or
    /// when the setting is not `active`.
    pub closing_messages: Vec<Message>,
    /// The intent's `fulfillmentCodeHook`, or `None` for an intent that names
    /// none and is therefore fulfilled without one.
    pub fulfillment: Option<ModelFulfillment>,
    /// Is a Lambda function invoked while the DIALOG of this intent is being
    /// conducted — an enabled `dialogCodeHook`, which "determines whether Amazon
    /// Lex V2 invokes a Lambda function during each turn of a conversation"? The
    /// setting says only WHETHER one runs: which function it is belongs to the
    /// alias the turn is addressed through ([`crate::state::code_hook`]).
    pub dialog_by_code_hook: bool,
    /// The code-hook invocation the intent's `initialResponseSetting.codeHook`
    /// configures: the step a turn that ACTIVATES this intent is taken at, since
    /// `active` "determines whether a dialog code hook is used when the intent is
    /// activated" (`DialogCodeHookInvocationSetting`). `None` for an intent that
    /// configures none, which labels nothing and disables nothing.
    pub initial_response_code_hook: Option<CodeHookStep>,
    /// The contexts that have to be ACTIVE in the session for this intent to be
    /// eligible at all: "a context that must be active for an intent to be
    /// selected by Amazon Lex" (`InputContext`), by name. Empty for an intent
    /// that declares none, which is therefore eligible whatever the conversation
    /// holds.
    pub input_contexts: Vec<String>,
    /// The contexts this intent ACTIVATES: "describes a session context that is
    /// activated when an intent is fulfilled" (`OutputContext`), each with the
    /// time and turn budget the intent authored for it. Empty for an intent that
    /// declares none.
    pub output_contexts: Vec<ActiveContext>,
}

impl ModelIntent {
    /// Is this the locale's FALLBACK intent — the one built on the built-in
    /// intent Amazon Lex invokes when it can't determine another, which is the
    /// one Amazon Lex V2 inserts among the alternative intents of a turn?
    pub fn is_fallback(&self) -> bool {
        self.parent_intent_signature.as_deref() == Some(lexmodels::state::FALLBACK_INTENT_SIGNATURE)
    }

    /// Is the intent's fulfilment somebody else's work — an ACTIVE, enabled
    /// `fulfillmentCodeHook`, the Lambda function Amazon Lex V2 "invokes … when
    /// the intent is ready for fulfillment"? An intent that names no such hook,
    /// or whose hook is turned off, is fulfilled without one.
    pub fn fulfillment_by_code_hook(&self) -> bool {
        self.fulfillment
            .as_ref()
            .is_some_and(|fulfillment| fulfillment.enabled)
    }

    /// The CONFIRMATION step this intent takes before it is fulfilled, or `None`
    /// where it takes none.
    ///
    /// "Prompts the user to confirm the intent. This question should have a yes
    /// or no answer" (`IntentConfirmationSetting$promptSpecification`), beside
    /// `active`, which "specifies whether the intent's confirmation is sent to
    /// the user": a setting that is not active asks nothing, and a setting with
    /// no prompt has no question to ask, so neither confirms the intent.
    pub fn confirmation_step(&self) -> Option<&ModelConfirmation> {
        self.confirmation
            .as_ref()
            .filter(|setting| setting.active && !setting.prompt_messages.is_empty())
    }

    /// The messages the intent's `postFulfillmentStatusSpecification` plays for
    /// an intent whose fulfilment ENDED in `intent_state`.
    ///
    /// "If the optional post-fulfillment response is specified, the messages are
    /// returned as follows. Success message - Returned if the Lambda function
    /// completes successfully and the intent state is fulfilled or ready
    /// fulfillment … Failed message - The failed message is returned if the
    /// Lambda function throws an exception or if the Lambda function returns a
    /// failed intent state" (`RecognizeText`'s own documentation) — so which of
    /// the two plays is read off the state the intent ended the turn in, and a
    /// dialog that has not reached fulfilment plays neither.
    pub fn post_fulfillment_messages(&self, intent_state: Option<&str>) -> Vec<Message> {
        let Some(fulfillment) = self.fulfillment.as_ref() else {
            return Vec::new();
        };
        match intent_state {
            Some(INTENT_STATE_FULFILLED) | Some(INTENT_STATE_READY_FOR_FULFILLMENT) => {
                fulfillment.success_messages.clone()
            }
            Some(INTENT_STATE_FAILED) => fulfillment.failure_messages.clone(),
            _ => Vec::new(),
        }
    }

    /// The messages the intent's `postFulfillmentStatusSpecification` plays for a
    /// fulfilment function that did not answer inside the budget the turn allowed
    /// it: its own `timeoutResponse`, or the response authored for a failure where
    /// the intent authored no timeout one — a fulfilment nothing came back from is
    /// a fulfilment that failed.
    pub fn fulfillment_timeout_messages(&self) -> Vec<Message> {
        let Some(fulfillment) = self.fulfillment.as_ref() else {
            return Vec::new();
        };
        if fulfillment.timeout_messages.is_empty() {
            return fulfillment.failure_messages.clone();
        }
        fulfillment.timeout_messages.clone()
    }

    /// Does the BOT complete this intent itself, rather than leaving its
    /// fulfilment to its caller?
    ///
    /// It does when it has a closing response of its own to play and no
    /// fulfilment code hook to hand the intent to: nothing else runs, and the
    /// bot has said its last word. An intent whose fulfilment is a code hook's,
    /// or that has nothing authored to close on, is fulfilled by whoever called
    /// the runtime.
    pub fn bot_completes_fulfillment(&self) -> bool {
        !self.closing_messages.is_empty() && !self.fulfillment_by_code_hook()
    }

    /// Is this intent ELIGIBLE while `active` are the contexts of the session?
    ///
    /// "Use a context to indicate to Amazon Lex V2 intents that should be used as
    /// follow-up intents … if the active context is `order-fulfilled`, only
    /// intents that have `order-fulfilled` configured as a trigger are considered
    /// for follow up" (`ActiveContext`), and an `InputContext` is "a context that
    /// must be active for an intent to be selected" — so EVERY context the intent
    /// declares has to be active, and an intent that declares none is eligible
    /// always.
    pub fn eligible_in(&self, active: &[&str]) -> bool {
        self.input_contexts
            .iter()
            .all(|required| active.iter().any(|name| *name == required))
    }

    /// The slot of this intent that name declares. A sample utterance names a
    /// slot by its name, which is unique within the intent and compared without
    /// regard to case, as a bot author writes it in prose.
    pub fn slot(&self, name: &str) -> Option<&ModelSlot> {
        self.slots
            .iter()
            .find(|slot| slot.name.eq_ignore_ascii_case(name))
    }
}

/// One slot of one intent: what to elicit, how to ask for it, and what the
/// answer resolves against.
#[derive(Debug, Clone)]
pub struct ModelSlot {
    pub name: String,
    /// Is this slot [`SLOT_CONSTRAINT_REQUIRED`]? Amazon Lex V2 cannot fulfil
    /// the intent until a required slot has a value.
    pub required: bool,
    /// The messages the slot's `valueElicitationSetting.promptSpecification`
    /// asks for the value with; empty when none is authored.
    pub prompt_messages: Vec<Message>,
    /// That prompt's `maxRetries`: "the maximum number of times the bot tries to
    /// elicit a response from the user using this prompt"
    /// (`PromptSpecification$maxRetries`), which bounds how long a dialog goes on
    /// asking for one slot. Nought for a slot that authored no prompt at all.
    pub max_retries: i32,
    /// The messages the slot's
    /// `valueElicitationSetting.slotCaptureSetting.failureResponse` sends when no
    /// value was captured for it — the response authored for a capture that
    /// failed, which is where an elicitation that used up its asks ends. Empty
    /// when the slot authored none, and then the turn has no response of its own
    /// to end on.
    pub failure_messages: Vec<Message>,
    /// The slot's `multipleValuesSetting.allowMultipleValues`: "indicates
    /// whether a slot can return multiple values. When true, the slot may return
    /// more than one value in a response. When false, the slot returns only a
    /// single value" (`MultipleValuesSetting$allowMultipleValues`) — so the
    /// values heard for such a slot are held as a list and the slot's own shape
    /// is `List`, while a single-valued slot holds one `Scalar` value.
    pub allow_multiple_values: bool,
    /// The custom slot type the slot elicits values for, or `None` for a slot
    /// whose type is one Amazon Lex supplies (`AMAZON.*`) or that names none.
    pub slot_type: Option<ModelSlotType>,
    /// The BUILT-IN slot type the slot elicits values for, as the slot references
    /// it (`AMAZON.Time`), or `None` for a slot whose type is one the bot declares
    /// or that names none. What such a type makes of the words a user said is
    /// Amazon's own and not part of the bot ([`super::built_in_slot_types`]).
    pub built_in_slot_type: Option<String>,
    /// Is the slot's value OBFUSCATED in the conversation logs? `obfuscationSetting`
    /// "determines whether Amazon Lex obscures slot values in conversation logs",
    /// and "the default is to obscure the values" applies to the setting's own
    /// `DefaultObfuscation`, so a slot that names no setting at all obscures
    /// nothing ([`super::conversation_log`]).
    pub obfuscated: bool,
    /// The constituent sub slots the slot's `subSlotSetting.slotSpecifications`
    /// declares, by name, for a COMPOSITE slot — empty for a slot that declares
    /// none, which is every slot whose value is elicited on its own. A
    /// constituent sub slot declares no sub slots of its own, so this is the
    /// whole of the names nested below a slot.
    pub sub_slots: Vec<String>,
    /// The code-hook invocation the slot's
    /// `valueElicitationSetting.slotCaptureSetting.elicitationCodeHook`
    /// configures: "code hook called when Amazon Lex doesn't capture a slot
    /// value" (`SlotCaptureSetting$elicitationCodeHook`), which is the step a
    /// turn that re-asks for this slot is taken at. `None` for a slot that
    /// configures none, which labels nothing and disables nothing.
    pub elicitation_code_hook: Option<CodeHookStep>,
    /// The code-hook invocation the slot's
    /// `valueElicitationSetting.slotCaptureSetting.codeHook` configures: "code
    /// hook called after Amazon Lex successfully captures a slot value"
    /// (`SlotCaptureSetting$codeHook`), which is the step a turn that CAPTURED
    /// this slot is taken at. `None` for a slot that configures none, which
    /// labels nothing and disables nothing.
    pub capture_code_hook: Option<CodeHookStep>,
}

/// The CONFIRMATION step of one intent: the question Amazon Lex V2 asks before
/// it fulfils the intent, and what it says for each answer.
///
/// "Provides a prompt for making sure that the user is ready for the intent to be
/// fulfilled" (`CreateIntent$intentConfirmationSetting`): the step is reached
/// once every required slot has a value, and the user's answer decides whether
/// the intent goes on to be fulfilled (`Confirmed`), is declined (`Denied`), or
/// is asked again.
#[derive(Debug, Clone)]
pub struct ModelConfirmation {
    /// `active`: "specifies whether the intent's confirmation is sent to the
    /// user. When this field is false, confirmation and declination responses
    /// aren't sent". The member is optional, so a setting that omits it is used.
    pub active: bool,
    /// The messages the setting's `promptSpecification` asks the question with;
    /// empty when none is authored, and then the intent confirms nothing.
    pub prompt_messages: Vec<Message>,
    /// That prompt's `maxRetries`, which bounds how many times the question is
    /// asked ([`ModelSlot::max_retries`] bounds a slot's prompt the same way).
    pub max_retries: i32,
    /// The messages the setting's `declinationResponse` sends: "when the user
    /// answers no to the question defined in `promptSpecification`, Amazon Lex
    /// responds with this response to acknowledge that the intent was canceled".
    pub declination_messages: Vec<Message>,
    /// The messages the setting's `failureResponse` sends, which is where a
    /// confirmation that used up its asks ends.
    pub failure_messages: Vec<Message>,
    /// The code-hook invocation the setting's `codeHook` configures: the step a
    /// turn that ANSWERS the confirmation is taken at, as the slot's own
    /// `slotCaptureSetting.codeHook` is the step a turn that captures it is
    /// taken at.
    pub code_hook: Option<CodeHookStep>,
    /// The code-hook invocation the setting's `elicitationCodeHook` configures:
    /// the step a turn whose answer the confirmation could not read is taken at,
    /// as a slot's own `elicitationCodeHook` is the step a re-ask is taken at.
    pub elicitation_code_hook: Option<CodeHookStep>,
}

impl ModelConfirmation {
    /// How many times this confirmation's question may be asked: the first ask
    /// plus the retries its `maxRetries` allows.
    pub fn asks_allowed(&self) -> u32 {
        1 + u32::try_from(self.max_retries).unwrap_or(0)
    }
}

/// The FULFILMENT step of one intent: whether a Lambda function performs it, and
/// what the bot says once it is done.
#[derive(Debug, Clone)]
pub struct ModelFulfillment {
    /// Is the fulfilment a function's — "indicates whether a Lambda function
    /// should be invoked to fulfill a specific intent"
    /// (`FulfillmentCodeHookSettings$enabled`), beside the `active` flag that
    /// "determines whether the fulfillment code hook is used"? A hook the bot
    /// turned off invokes nothing, and the fulfilment is then performed without
    /// one.
    pub enabled: bool,
    /// The messages the `postFulfillmentStatusSpecification.successResponse`
    /// plays once the intent's fulfilment has succeeded; empty when none is
    /// authored.
    pub success_messages: Vec<Message>,
    /// The messages its `failureResponse` plays when the fulfilment failed.
    pub failure_messages: Vec<Message>,
    /// The messages its `timeoutResponse` plays when the function the fulfilment
    /// was handed to did not answer inside the budget the turn allowed it
    /// ([`crate::state::code_hook`]); empty when none is authored, and then the
    /// failure response is what such a turn says.
    pub timeout_messages: Vec<Message>,
}

/// What the bot authored for the code hook of ONE step of the dialog.
///
/// A step's setting says two things about the pass taken at it: WHETHER a
/// function is invoked there at all — "indicates whether a Lambda function
/// should be invoked for the dialog" (`enableCodeHookInvocation`) — and which
/// step it is, as "a label that indicates the dialog step from which the dialog
/// code hook is happening" (`invocationLabel`), which is the only thing that
/// tells one function which of the bot's steps it is serving.
#[derive(Debug, Clone)]
pub struct CodeHookStep {
    pub enabled: bool,
    pub invocation_label: Option<String>,
    /// The messages the step's
    /// `postCodeHookSpecification.successResponse` plays once the function's run
    /// at this step has SUCCEEDED; empty when the bot authored none, and for a
    /// step whose setting carries no such response at all.
    pub success_messages: Vec<Message>,
    /// The messages its `failureResponse` plays when that run left the intent
    /// failed. See [`CodeHookStep::success_messages`].
    pub failure_messages: Vec<Message>,
    /// The messages its `timeoutResponse` plays when the function did not answer
    /// inside the budget the turn allowed it. See
    /// [`ModelFulfillment::timeout_messages`].
    pub timeout_messages: Vec<Message>,
}

/// How the RUN of one code hook ended, which is what decides the branch of the
/// invoking step's `postCodeHookSpecification` that follows it
/// ([`CodeHookStep::post_code_hook_messages`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookRun {
    /// The function answered and left the dialog standing — which is also where
    /// a turn whose passes ran nothing stands, nothing having failed.
    #[default]
    Succeeded,
    /// The function answered and left the intent `Failed`.
    Failed,
}

impl CodeHookStep {
    /// A step the bot configured with no response of its own to play — an
    /// elicitation code hook, whose setting carries only whether it is invoked
    /// and the label it reports.
    fn unanswered(enabled: bool, invocation_label: Option<String>) -> Self {
        Self {
            enabled,
            invocation_label,
            success_messages: Vec::new(),
            failure_messages: Vec::new(),
            timeout_messages: Vec::new(),
        }
    }

    /// The messages the branch of this step's `postCodeHookSpecification` that
    /// the function's RUN reached plays.
    ///
    /// The specification is required of every `DialogCodeHookInvocationSetting`
    /// and holds one response per outcome of the invocation it follows, so what
    /// decides between them is how THAT RUN ended and not how far the dialog got:
    /// a run that answered and left the intent failed — "the bot failed to fulfil
    /// the intent" (`Intent$state`) — takes the failure response, and every other
    /// run that answered succeeded and takes the success response, whether the
    /// dialog it handed back is still in progress, waiting to be fulfilled or
    /// already fulfilled. Empty where the bot authored no response for the branch
    /// the run reached.
    ///
    /// This is NOT the reading the fulfilment's own
    /// `postFulfillmentStatusSpecification` gets
    /// ([`ModelIntent::post_fulfillment_messages`]): that one is documented to be
    /// read off the state the intent ended in, because the fulfilment IS the end
    /// of the dialog, while a dialog code hook runs at a step the dialog carries
    /// on from.
    pub fn post_code_hook_messages(&self, run: HookRun) -> Vec<Message> {
        match run {
            HookRun::Succeeded => self.success_messages.clone(),
            HookRun::Failed => self.failure_messages.clone(),
        }
    }

    /// The messages this step plays for a function that did not answer inside
    /// the budget the turn allowed it: its own `timeoutResponse`, or the response
    /// it authored for a failure where it authored no timeout one — a run nothing
    /// came back from is a step that failed.
    pub fn timed_out_messages(&self) -> Vec<Message> {
        if self.timeout_messages.is_empty() {
            return self.failure_messages.clone();
        }
        self.timeout_messages.clone()
    }
}

/// The step a `DialogCodeHookInvocationSetting` configures: whether a function is
/// invoked there, the label it reports, and what the bot plays for the outcome of
/// that run.
fn dialog_code_hook_step(hook: &authored::DialogCodeHookInvocationSetting) -> CodeHookStep {
    let specification = &hook.post_code_hook_specification;
    CodeHookStep {
        // Two flags, both required of the setting and both about whether the
        // function runs at this step: "indicates whether a Lambda function should
        // be invoked for the dialog" (`enableCodeHookInvocation`) and "determines
        // whether a dialog code hook is used" (`active`).
        enabled: hook.enable_code_hook_invocation && hook.active,
        invocation_label: hook.invocation_label.clone(),
        success_messages: specification
            .success_response
            .as_ref()
            .map(|response| response_messages(&response.message_groups))
            .unwrap_or_default(),
        failure_messages: specification
            .failure_response
            .as_ref()
            .map(|response| response_messages(&response.message_groups))
            .unwrap_or_default(),
        timeout_messages: specification
            .timeout_response
            .as_ref()
            .map(|response| response_messages(&response.message_groups))
            .unwrap_or_default(),
    }
}

impl ModelSlot {
    /// How many times this slot's prompt may be sent: the first ask plus the
    /// retries its `maxRetries` allows. A prompt that has been sent that many
    /// times has asked all it may, and a slot still unfilled then fails the
    /// intent ([`crate::state::nlu::SlotElicitation`]).
    pub fn asks_allowed(&self) -> u32 {
        1 + u32::try_from(self.max_retries).unwrap_or(0)
    }

    /// The constituent sub slot of this slot that name declares, compared as
    /// [`ModelIntent::slot`] compares a slot name — both are the name a bot
    /// author gave one slot of an intent.
    pub fn sub_slot(&self, name: &str) -> Option<&str> {
        self.sub_slots
            .iter()
            .find(|sub_slot| sub_slot.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }

    /// Are these words a value of this slot's OWN type — words its type can tell
    /// from any others?
    ///
    /// A type that can REFUSE words is what makes this answerable: a type the bot
    /// declares the values of answers to a value it declares, said alone or
    /// inside a sentence ([`ModelSlotType::canonical_within`]), and a built-in
    /// type that normalizes its values answers to words it can read
    /// ([`super::built_in_slot_types`]). A type whose values are the words
    /// themselves — and a slot that names no type at all — tells nothing from
    /// anything, so no words are more its value than any others and this is
    /// false for every input.
    pub fn reads_as_its_own_value(&self, said: &str) -> bool {
        if let Some(built_in) = self.built_in_slot_type.as_deref() {
            if built_in_slot_types::normalizes(built_in) {
                return built_in_slot_types::interpret(built_in, said).is_some();
            }
        }
        self.slot_type.as_ref().is_some_and(|slot_type| {
            slot_type.canonical(said).is_some() || slot_type.canonical_within(said).is_some()
        })
    }
}

/// A custom slot type of the locale: the values it declares and the strategy
/// that picks one for what the user said.
#[derive(Debug, Clone)]
pub struct ModelSlotType {
    /// The authored `valueSelectionSetting.resolutionStrategy`, or the default
    /// the control plane applies when a create names no selection setting.
    pub resolution_strategy: String,
    pub values: Vec<ModelSlotTypeValue>,
}

/// One declared value of a slot type, with the synonyms that resolve to it.
#[derive(Debug, Clone)]
pub struct ModelSlotTypeValue {
    /// The `sampleValue`, which is the canonical form of this value.
    pub value: String,
    /// The `synonyms` authored for it.
    pub synonyms: Vec<String>,
}

impl ModelSlotType {
    /// The declared value `said` names: its own `sampleValue` or one of that
    /// value's `synonyms`, compared without regard to case or to the punctuation
    /// around a word ([`folded`]), since what the user typed is prose. `None`
    /// when the slot type declares neither.
    pub fn canonical(&self, said: &str) -> Option<&str> {
        let said = folded(said);
        if said.is_empty() {
            return None;
        }
        self.values
            .iter()
            .find(|value| {
                folded(&value.value) == said
                    || value
                        .synonyms
                        .iter()
                        .any(|synonym| folded(synonym) == said)
            })
            .map(|value| value.value.as_str())
    }

    /// The declared value `said` names SOMEWHERE in it, with the words that named
    /// it: the value, or a synonym of one, said as a run of the words — which is
    /// how a value arrives inside a sentence ("make it a large one") rather than
    /// alone.
    ///
    /// The longest such run wins, so a declared value of several words is read as
    /// the one value it is rather than as a word of it. `None` when nothing the
    /// slot type declares was said at all.
    ///
    /// The search is over what the slot type DECLARES, one spelling at a time,
    /// so the work it costs is the bot's own vocabulary times the words of the
    /// utterance — both bounded before this is reached — and not the runs of
    /// those words, of which there are a square.
    pub fn canonical_within(&self, said: &str) -> Option<(&str, String)> {
        // The words as they were said, each beside the form words are compared
        // in; a token that is punctuation alone said no word at all.
        let said: Vec<(&str, String)> = said
            .split_whitespace()
            .map(|word| (word, folded(word)))
            .filter(|(_, folded)| !folded.is_empty())
            .collect();
        let compared: Vec<&str> = said.iter().map(|(_, folded)| folded.as_str()).collect();
        let mut best: Option<(&str, String)> = None;
        for value in &self.values {
            for spelling in std::iter::once(&value.value).chain(value.synonyms.iter()) {
                let wanted: Vec<String> = spelling
                    .split_whitespace()
                    .map(folded)
                    .filter(|word| !word.is_empty())
                    .collect();
                let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
                if wanted.is_empty() || wanted.len() > compared.len() {
                    continue;
                }
                let longer = best
                    .as_ref()
                    .is_none_or(|(_, held)| held.split_whitespace().count() < wanted.len());
                if !longer {
                    continue;
                }
                if let Some(at) = compared
                    .windows(wanted.len())
                    .position(|run| run == wanted.as_slice())
                {
                    let original = said[at..at + wanted.len()]
                        .iter()
                        .map(|(word, _)| *word)
                        .collect::<Vec<&str>>()
                        .join(" ");
                    best = Some((value.value.as_str(), original));
                }
            }
        }
        best
    }
}

/// What the words `text` says, in the form two of them are COMPARED in: lower
/// case, with the punctuation around each word dropped.
///
/// Neither the case of a word nor the punctuation around it changes what was
/// said — the same reading the dialog makes of the words of an utterance
/// ([`crate::state::nlu`]) — so a value a user typed with a full stop after it,
/// or in capitals, is the value the slot type declares.
fn folded(text: &str) -> String {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<String>>()
        .join(" ")
}

/// The value a slot holds for what the user said, or `None` when nothing
/// resolves and the slot therefore stays unfilled.
///
/// The slot's TYPE decides. For a type the bot declares, its own
/// `resolutionStrategy` does:
///
/// * [`RESOLUTION_STRATEGY_TOP_RESOLUTION`] returns "the first value in the
///   resolution list as the slot type value. If there is no resolution list,
///   null is returned" — so what the user said must be a declared value or a
///   synonym of one, the canonical value is what the slot is interpreted as, and
///   a word the slot type declares nowhere resolves to nothing;
/// * every other strategy "returns the value entered by the user", so the words
///   stand as the interpreted value and the canonical value, where the slot type
///   declares one, is reported beside it as a further resolution.
///
/// For a type Amazon Lex SUPPLIES the bot holds no vocabulary at all, and the
/// meaning is that type's own ([`super::built_in_slot_types`]): a type that
/// normalizes its values reports the normalized reading as the interpreted value
/// with the candidate readings beside it, and words it cannot read are no value
/// of it, so the slot stays unfilled. A type whose values are the words
/// themselves, and a slot that names no type at all, leave the answer as the user
/// gave it.
///
/// Whatever decided it, `resolvedValues` is never empty for a value this returns
/// and its first entry is the interpreted one: "a list of values that Amazon Lex
/// V2 determines are possible resolutions for the user input. The first value
/// matches the interpretedValue" (`Value$resolvedValues`).
pub fn resolve_slot_value(slot: &ModelSlot, said: &str) -> Option<Value> {
    let said = said.trim();
    if said.is_empty() {
        return None;
    }
    if let Some(built_in) = slot.built_in_slot_type.as_deref() {
        if let Some(reading) = built_in_slot_types::interpret(built_in, said) {
            return Some(Value {
                original_value: Some(said.to_string()),
                interpreted_value: reading.interpreted,
                resolved_values: Some(reading.resolved),
            });
        }
        // A type that normalizes its values and could not read these words has
        // no value for them at all; one whose values are the words leaves them
        // standing, below.
        if built_in_slot_types::normalizes(built_in) {
            return None;
        }
    }
    let slot_type = slot.slot_type.as_ref();
    let canonical = slot_type.and_then(|slot_type| slot_type.canonical(said));
    let top_resolution = slot_type.is_some_and(|slot_type| {
        slot_type.resolution_strategy == RESOLUTION_STRATEGY_TOP_RESOLUTION
    });
    if top_resolution {
        // What the user said is the value, where the whole of it names one; else
        // the value NAMED IN IT, with the words that named it, since a value is
        // said inside a sentence as readily as on its own
        // ([`ModelSlotType::canonical_within`]).
        let (canonical, original) = match canonical {
            Some(canonical) => (canonical, said.to_string()),
            None => slot_type.and_then(|slot_type| slot_type.canonical_within(said))?,
        };
        return Some(Value {
            original_value: Some(original),
            interpreted_value: canonical.to_string(),
            resolved_values: Some(vec![canonical.to_string()]),
        });
    }
    Some(Value {
        original_value: Some(said.to_string()),
        interpreted_value: said.to_string(),
        resolved_values: Some(resolutions(said, canonical)),
    })
}

/// The resolutions of a value the user's own words stand as: that reading first,
/// then the declared value the slot type resolves them to where it declares one
/// of another spelling.
fn resolutions(said: &str, canonical: Option<&str>) -> Vec<String> {
    let mut resolved = vec![said.to_string()];
    if let Some(canonical) = canonical.filter(|canonical| *canonical != said) {
        resolved.push(canonical.to_string());
    }
    resolved
}

/// Why a call cannot be served against the bot and locale it addresses.
#[derive(Debug, Clone)]
pub enum LocaleUnavailable {
    /// The `botId`/`botAliasId` pair the request addressed resolves to no alias
    /// of that bot, so there is no bot version — and therefore no locale — to
    /// look for at all.
    UnknownBotAlias,
    /// The alias resolved, but the locale the request names is not one the
    /// runtime can serve: that version holds no such locale, the locale has not
    /// been built, or the alias the request addressed disables it.
    LocaleNotServable,
    /// The control plane's own store could not be reached, which is this
    /// emulator's fault and not the request's.
    StoreUnavailable,
}

/// How a call addressed to a bot, alias and locale that resolve to no built
/// model is refused: which modelled error answers it, and the sentence that
/// error carries.
///
/// EVERY operation addressed by those labels resolves the SAME address, so the
/// two refusals are worded in one place rather than in each operation's own
/// error channel; a handler only lifts the answer into the error type its model
/// declares.
#[derive(Debug, Clone)]
pub enum AddressRefused {
    /// The modelled `ResourceNotFoundException`, with the sentence for the
    /// condition actually hit: a `botId`/`botAliasId` pair that is not an
    /// alias of that bot, or a locale with no built model.
    NotFound(String),
    /// The modelled `InternalServerException`: the store that holds the bots
    /// could not be read, which is the emulator's fault and not the caller's.
    Internal(String),
}

impl LocaleUnavailable {
    /// The refusal this condition owes the caller, for the pair the request
    /// addressed the bot by.
    pub fn refusal(&self, bot_id: &str, bot_alias_id: &str) -> AddressRefused {
        match self {
            Self::UnknownBotAlias => {
                AddressRefused::NotFound(bot_alias_not_valid_message(bot_id, bot_alias_id))
            }
            Self::LocaleNotServable => {
                AddressRefused::NotFound(BOT_LOCALE_NOT_VALID_MESSAGE.to_string())
            }
            Self::StoreUnavailable => {
                AddressRefused::Internal("the Lex V2 bot definitions are unavailable".to_string())
            }
        }
    }
}

/// The built locale the four labels of a runtime request address, read off the
/// control plane's store: the address resolved by `servable_version`, plus
/// everything a turn interprets an utterance against.
pub fn built_locale<Eng: Send + Sync + 'static>(
    engine: &Eng,
    bot_id: &str,
    bot_alias_id: &str,
    locale_id: &str,
) -> Result<BotLocaleModel, LocaleUnavailable> {
    let control_plane =
        lexmodels::state::service_state(engine).ok_or(LocaleUnavailable::StoreUnavailable)?;
    let mut control_plane = control_plane.lock();

    let bot_version = servable_version(&mut control_plane, bot_id, bot_alias_id, locale_id)?;
    // WHAT THE BUILD LEFT BEHIND, which is what a turn is served against: the
    // locale as `BuildBotLocale` captured it ([`lexmodels::state::BuiltBotLocale`]),
    // not the authoring records the control plane holds now — "builds a bot, its
    // intents, and its slot types for a specific locale", so an intent, slot or
    // locale setting written since that build is a draft no conversation reaches
    // until the locale is built again.
    let built = control_plane
        .built_bot_locale(bot_id, &bot_version, locale_id)
        .ok_or(LocaleUnavailable::LocaleNotServable)?;
    drop(control_plane);
    // What the locale itself was built with: its confidence threshold, and the
    // voice it speaks in — a locale with no `voiceSettings` has no voice, which
    // is what a request for a spoken answer is answered against
    // ([`crate::state::speech`]).
    let nlu_intent_confidence_threshold = built.nlu_intent_confidence_threshold;
    let voice = built.voice_settings.as_ref().map(|settings| LocaleVoice {
        voice_id: settings.voice_id.clone(),
        engine: settings.engine.clone(),
    });

    // The locale's intents, in the order it acquired them, so what a turn
    // reports does not depend on how the store happens to hold its records.
    let mut authored_intents: Vec<&lexmodels::state::Intent> = built.intents.iter().collect();
    authored_intents.sort_by(|left, right| {
        left.creation_date_time
            .cmp(&right.creation_date_time)
            .then_with(|| left.intent_name.cmp(&right.intent_name))
    });

    let intents = authored_intents
        .iter()
        .map(|intent| ModelIntent {
            name: intent.intent_name.clone(),
            parent_intent_signature: intent.parent_intent_signature.clone(),
            sample_utterances: intent
                .sample_utterances
                .iter()
                .flatten()
                .map(|sample| sample.utterance.clone())
                // An intent built on a built-in intent of Amazon Lex's answers to
                // the utterances AMAZON supplies for that intent beside the ones
                // the bot authored on it ([`crate::state::built_in_utterances`]).
                .chain(
                    built_in_utterances(intent.parent_intent_signature.as_deref())
                        .iter()
                        .map(|utterance| (*utterance).to_string()),
                )
                .collect(),
            slots: elicitation_order(&built, intent),
            confirmation: intent
                .intent_confirmation_setting
                .as_ref()
                .map(|setting| ModelConfirmation {
                    // "active — Specifies whether the intent's confirmation is
                    // sent to the user": the member is optional, so an authored
                    // setting that omits it is used.
                    active: setting.active.unwrap_or(true),
                    prompt_messages: setting
                        .prompt_specification
                        .as_ref()
                        .map(|prompt| response_messages(&prompt.message_groups))
                        .unwrap_or_default(),
                    max_retries: setting
                        .prompt_specification
                        .as_ref()
                        .map_or(0, |prompt| prompt.max_retries),
                    declination_messages: setting
                        .declination_response
                        .as_ref()
                        .map(|response| response_messages(&response.message_groups))
                        .unwrap_or_default(),
                    failure_messages: setting
                        .failure_response
                        .as_ref()
                        .map(|response| response_messages(&response.message_groups))
                        .unwrap_or_default(),
                    code_hook: setting.code_hook.as_ref().map(dialog_code_hook_step),
                    elicitation_code_hook: setting.elicitation_code_hook.as_ref().map(|hook| {
                        CodeHookStep::unanswered(
                            hook.enable_code_hook_invocation,
                            hook.invocation_label.clone(),
                        )
                    }),
                }),
            closing_messages: intent
                .intent_closing_setting
                .as_ref()
                // "active — Specifies whether an intent's closing response is
                // used": a setting that is not active plays nothing, and the
                // member is optional, so an authored setting that omits it is
                // used.
                .filter(|setting| setting.active.unwrap_or(true))
                .and_then(|setting| setting.closing_response.as_ref())
                .map(|response| response_messages(&response.message_groups))
                .unwrap_or_default(),
            // "enabled — Indicates whether a Lambda function should be invoked
            // to fulfill a specific intent", beside the same `active` flag the
            // closing setting carries. The responses the step plays belong to
            // the intent whether or not that function runs.
            fulfillment: intent
                .fulfillment_code_hook
                .as_ref()
                .map(|hook| ModelFulfillment {
                    enabled: hook.enabled && hook.active.unwrap_or(true),
                    success_messages: hook
                        .post_fulfillment_status_specification
                        .as_ref()
                        .and_then(|specification| specification.success_response.as_ref())
                        .map(|response| response_messages(&response.message_groups))
                        .unwrap_or_default(),
                    failure_messages: hook
                        .post_fulfillment_status_specification
                        .as_ref()
                        .and_then(|specification| specification.failure_response.as_ref())
                        .map(|response| response_messages(&response.message_groups))
                        .unwrap_or_default(),
                    timeout_messages: hook
                        .post_fulfillment_status_specification
                        .as_ref()
                        .and_then(|specification| specification.timeout_response.as_ref())
                        .map(|response| response_messages(&response.message_groups))
                        .unwrap_or_default(),
                }),
            // "enabled — Enables the dialog code hook so that it processes user
            // requests" (`DialogCodeHookSettings`), the only member that shape
            // carries.
            dialog_by_code_hook: intent
                .dialog_code_hook
                .as_ref()
                .is_some_and(|hook| hook.enabled),
            initial_response_code_hook: intent
                .initial_response_setting
                .as_ref()
                .and_then(|setting| setting.code_hook.as_ref())
                .map(dialog_code_hook_step),
            input_contexts: intent
                .input_contexts
                .iter()
                .flatten()
                .map(|context| context.name.clone())
                .collect(),
            output_contexts: intent
                .output_contexts
                .iter()
                .flatten()
                .map(|context| ActiveContext {
                    name: context.name.clone(),
                    // The authored budgets are the ones the context starts its
                    // life with: "the amount of time, in seconds, that the output
                    // context should remain active" and "the number of
                    // conversation turns that the output context should remain
                    // active" (`OutputContext`), which are exactly the two the
                    // runtime's `ActiveContextTimeToLive` carries.
                    time_to_live: ActiveContextTimeToLive {
                        time_to_live_in_seconds: context.time_to_live_in_seconds,
                        turns_to_live: context.turns_to_live,
                    },
                    // A context an intent activates carries no attributes of its
                    // own: the modelled map is "a list of contexts active for the
                    // request", written by whoever activates it with values, and
                    // the authored `OutputContext` declares none.
                    context_attributes: std::collections::HashMap::new(),
                })
                .collect(),
        })
        .collect();

    Ok(BotLocaleModel {
        nlu_intent_confidence_threshold,
        voice,
        intents,
    })
}

/// Does the alias a request is addressed through make `locale_id` available?
///
/// A locale is a setting of the ALIAS as much as a resource of the version
/// behind it: an alias carries one `BotAliasLocaleSettings` per locale it
/// configures, whose `enabled` "determines whether the locale is enabled for the
/// bot. If the value is `false`, the locale isn't available for use". So a
/// locale the alias holds a disabling setting for is not one the runtime can
/// serve, however well the version behind the alias built it.
///
/// An alias that holds NO setting for the locale constrains nothing — the map is
/// optional and the alias Amazon Lex keeps for testing a bot carries none — so
/// there what decides is the version's own build status.
fn alias_enables_locale(alias: &lexmodels::state::BotAlias, locale_id: &str) -> bool {
    alias
        .bot_alias_locale_settings
        .as_ref()
        .and_then(|settings| settings.get(locale_id))
        .is_none_or(|settings| settings.enabled)
}

/// The bot version the addressed pair resolves to, once that version's locale is
/// one the runtime can serve — the one place the address is resolved.
///
/// The alias is what the runtime is addressed by, and an alias points at one
/// version of the bot, so the version served is the alias's own and an alias
/// that is not that bot's addresses nothing. The locale behind it is servable
/// only where the alias leaves it enabled ([`alias_enables_locale`]) and the
/// version holds it in `Built`, the status AWS documents as the one where "the
/// bot is ready for use and can be tested using any utterance".
fn servable_version(
    control_plane: &mut lexmodels::state::ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State,
    bot_id: &str,
    bot_alias_id: &str,
    locale_id: &str,
) -> Result<String, LocaleUnavailable> {
    let alias = control_plane
        .bot_aliases
        .get(&lexmodels::state::bot_alias_key(bot_id, bot_alias_id))
        .ok_or(LocaleUnavailable::UnknownBotAlias)?;
    let bot_version = alias.bot_version.clone();
    if !alias_enables_locale(alias, locale_id) {
        return Err(LocaleUnavailable::LocaleNotServable);
    }

    // `settled_bot_locale` applies the status transition the clock has already
    // made due, so a build that fell due is observed here exactly as
    // `DescribeBotLocale` observes it.
    let locale = control_plane
        .settled_bot_locale(bot_id, &bot_version, locale_id)
        .ok_or(LocaleUnavailable::LocaleNotServable)?;
    if locale.bot_locale_status != lexmodels::state::BOT_LOCALE_STATUS_BUILT {
        return Err(LocaleUnavailable::LocaleNotServable);
    }
    Ok(bot_version)
}

/// The slots of `intent`, in the order Amazon Lex V2 elicits them: the order its
/// `slotPriorities` fixes, which is the list a build requires every slot of the
/// intent to appear in. A slot nothing orders is elicited after the ordered
/// ones, by name, so the order is total whatever the store holds.
fn elicitation_order(
    built: &lexmodels::state::BuiltBotLocale,
    intent: &lexmodels::state::Intent,
) -> Vec<ModelSlot> {
    let mut slots: Vec<&lexmodels::state::Slot> = built.slots_in_intent(&intent.intent_id).collect();
    let priority = |slot: &lexmodels::state::Slot| {
        intent
            .slot_priorities
            .iter()
            .flatten()
            .find(|entry| entry.slot_id == slot.slot_id)
            .map(|entry| entry.priority)
    };
    slots.sort_by(|left, right| {
        // An unordered slot sorts after every ordered one, whatever priorities
        // the intent carries.
        priority(left)
            .is_none()
            .cmp(&priority(right).is_none())
            .then_with(|| priority(left).cmp(&priority(right)))
            .then_with(|| left.slot_name.cmp(&right.slot_name))
    });

    slots
        .into_iter()
        .map(|slot| ModelSlot {
            name: slot.slot_name.clone(),
            required: slot.value_elicitation_setting.slot_constraint == SLOT_CONSTRAINT_REQUIRED,
            prompt_messages: slot
                .value_elicitation_setting
                .prompt_specification
                .as_ref()
                .map(|prompt| response_messages(&prompt.message_groups))
                .unwrap_or_default(),
            max_retries: slot
                .value_elicitation_setting
                .prompt_specification
                .as_ref()
                .map_or(0, |prompt| prompt.max_retries),
            failure_messages: slot
                .value_elicitation_setting
                .slot_capture_setting
                .as_ref()
                .and_then(|setting| setting.failure_response.as_ref())
                .map(|response| response_messages(&response.message_groups))
                .unwrap_or_default(),
            slot_type: slot
                .slot_type_id
                .as_deref()
                .filter(|slot_type_id| !lexmodels::state::is_built_in_slot_type(slot_type_id))
                .and_then(|slot_type_id| built.slot_type(slot_type_id))
                .map(slot_type_model),
            allow_multiple_values: slot
                .multiple_values_setting
                .as_ref()
                .is_some_and(|setting| setting.allow_multiple_values),
            built_in_slot_type: slot
                .slot_type_id
                .as_deref()
                .filter(|slot_type_id| lexmodels::state::is_built_in_slot_type(slot_type_id))
                .map(str::to_string),
            obfuscated: slot
                .obfuscation_setting
                .as_ref()
                .is_some_and(|setting| {
                    setting.obfuscation_setting_type == OBFUSCATION_DEFAULT
                }),
            sub_slots: sub_slot_names(slot),
            elicitation_code_hook: slot
                .value_elicitation_setting
                .slot_capture_setting
                .as_ref()
                .and_then(|setting| setting.elicitation_code_hook.as_ref())
                .map(|hook| {
                    CodeHookStep::unanswered(
                        hook.enable_code_hook_invocation,
                        hook.invocation_label.clone(),
                    )
                }),
            capture_code_hook: slot
                .value_elicitation_setting
                .slot_capture_setting
                .as_ref()
                .and_then(|setting| setting.code_hook.as_ref())
                .map(dialog_code_hook_step),
        })
        .collect()
}

/// The names of the constituent sub slots an authored slot declares: the keys of
/// its `subSlotSetting.slotSpecifications`, which is where the control plane
/// holds "specifications for the constituent sub slots" of a composite slot.
///
/// Sorted by name, so what the locale declares does not depend on how the store
/// happens to hold the map.
fn sub_slot_names(slot: &lexmodels::state::Slot) -> Vec<String> {
    let mut names: Vec<String> = slot
        .sub_slot_setting
        .as_ref()
        .and_then(|setting| setting.slot_specifications.as_ref())
        .map(|specifications| specifications.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// One authored slot type, as a turn resolves values against it.
fn slot_type_model(slot_type: &lexmodels::state::SlotType) -> ModelSlotType {
    ModelSlotType {
        resolution_strategy: slot_type
            .value_selection_setting
            .as_ref()
            .map_or_else(
                || lexmodels::state::DEFAULT_RESOLUTION_STRATEGY.to_string(),
                |setting| setting.resolution_strategy.clone(),
            ),
        values: slot_type
            .slot_type_values
            .iter()
            .flatten()
            .filter_map(|value| {
                let canonical = value.sample_value.as_ref()?.value.clone();
                Some(ModelSlotTypeValue {
                    value: canonical,
                    synonyms: value
                        .synonyms
                        .iter()
                        .flatten()
                        .map(|synonym| synonym.value.clone())
                        .collect(),
                })
            })
            .collect(),
    }
}

/// The messages one authored response or prompt sends, in the order its message
/// groups are defined — which is the order the runtime reports them in ("the
/// messages are ordered based on the order that the messages are defined in the
/// bot").
///
/// A group's `variations` are the alternatives Amazon Lex V2 may choose between
/// instead of the group's own message; the group's own message is the one
/// reported here, so the same authored prompt always answers the same way.
fn response_messages(groups: &[authored::MessageGroup]) -> Vec<Message> {
    groups
        .iter()
        .filter_map(|group| runtime_message(&group.message))
        .collect()
}

/// One authored message, as the runtime's own `Message` shape carries it: the
/// authored shape holds one of four alternatives, and which one it holds is what
/// the runtime reports as the message's `contentType`.
fn runtime_message(message: &authored::Message) -> Option<Message> {
    if let Some(plain_text) = &message.plain_text_message {
        return Some(Message {
            content: Some(plain_text.value.clone()),
            content_type: MESSAGE_CONTENT_TYPE_PLAIN_TEXT.to_string(),
            image_response_card: None,
        });
    }
    if let Some(custom) = &message.custom_payload {
        return Some(Message {
            content: Some(custom.value.clone()),
            content_type: CONTENT_TYPE_CUSTOM_PAYLOAD.to_string(),
            image_response_card: None,
        });
    }
    if let Some(ssml) = &message.ssml_message {
        return Some(Message {
            content: Some(ssml.value.clone()),
            content_type: CONTENT_TYPE_SSML.to_string(),
            image_response_card: None,
        });
    }
    let card = message.image_response_card.as_ref()?;
    Some(Message {
        content: None,
        content_type: CONTENT_TYPE_IMAGE_RESPONSE_CARD.to_string(),
        image_response_card: Some(ImageResponseCard {
            title: card.title.clone(),
            subtitle: card.subtitle.clone(),
            image_url: card.image_url.clone(),
            buttons: card.buttons.as_ref().map(|buttons| {
                buttons
                    .iter()
                    .map(|button| Button {
                        text: button.text.clone(),
                        value: button.value.clone(),
                    })
                    .collect()
            }),
        }),
    })
}

#[cfg(test)]
mod tests;
