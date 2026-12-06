// SPDX-License-Identifier: CC0-1.0

//! The Lambda CODE HOOK one conversation turn runs, and the reply it applies.
//!
//! A bot's business logic does not live in this service: "if the optional
//! post-fulfillment response is specified, the messages are returned as follows.
//! Success message - Returned if the Lambda function completes successfully and
//! the intent state is fulfilled" (`RecognizeText`'s own documentation), so a
//! turn whose intent enables a code hook is only half-decided by the dialog
//! engine — the rest is a function's own run.
//!
//! WHICH function is a property of the ALIAS the turn was addressed to, not of
//! the intent: an alias carries one `BotAliasLocaleSettings` per locale, whose
//! `codeHookSpecification.lambdaCodeHook.lambdaARN` is "the Amazon Resource Name
//! (ARN) of the Lambda function" (the control plane's own model), and the intent
//! itself names none — it only says, through `dialogCodeHook` and
//! `fulfillmentCodeHook`, WHETHER one is invoked. So two aliases of one bot
//! version invoke two different functions for the same utterance, which is how a
//! client separates its environments, and this module resolves the function from
//! the addressed alias ([`alias_code_hook`]) rather than from the bot or the
//! intent.
//!
//! The invocation is made THROUGH THIS EMULATOR, over the in-process transport
//! the framework hands this crate
//! ([`smithy_server_runtime::OperationContext::callback`]): nothing is dialled
//! and no connection is opened, so what a turn reports is what the function
//! itself returned. It is SYNCHRONOUS — the turn is not answered until the
//! function has replied, because its reply IS part of the answer — and bounded
//! by [`CODE_HOOK_DEADLINE`].
//!
//! Two passes, in the order Amazon Lex V2 documents them: the DIALOG pass runs
//! on a turn of an intent whose `dialogCodeHook` is enabled, and the FULFILLMENT
//! pass on a turn that leaves the intent ready to be fulfilled with
//! `fulfillmentCodeHook` enabled — "the Lambda function that Amazon Lex V2
//! invokes when the intent is ready for fulfillment". A reply is applied to the
//! session before the turn is serialized, so what the response reports and what
//! a later `GetSession` reports are the one state the hook left behind.
//!
//! Both encodings of a turn drive this (`RecognizeText` and
//! `RecognizeUtterance`), so neither holds a copy of the dialog's code-hook leg.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use aws_smithy_schema::codec::FinishSerializer;
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::json::{JsonShapeDeserializer, JsonShapeSerializer};
use aws_smithy_schema_server::DeserializableStruct;
use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2 as lexmodels;

use super::bot_model::{BotLocaleModel, CodeHookStep};
use super::nlu::INTENT_STATE_READY_FOR_FULFILLMENT;
use super::{
    headers, ComAmazonawsLexruntimev2Awsdeepsenseruntimeserviceapi20State as RuntimeState,
    SessionKey, Turn,
};
use crate::ops::types::{Intent, Message, SentimentResponse, SessionState};

/// The version of the event format Amazon Lex V2 hands a code hook, which the
/// event carries as `messageVersion` and a function reads to know what it is
/// being given.
pub const MESSAGE_VERSION: &str = "1.0";

/// `invocationSource` for the pass taken while the dialog is still being
/// conducted: the function may validate what was heard, write session
/// attributes, or take the dialog somewhere else.
pub const INVOCATION_SOURCE_DIALOG_CODE_HOOK: &str = "DialogCodeHook";

/// `invocationSource` for the pass taken once the dialog is complete, which is
/// the fulfilment itself.
pub const INVOCATION_SOURCE_FULFILLMENT_CODE_HOOK: &str = "FulfillmentCodeHook";

/// `inputMode` for a turn whose input is TEXT, which is every turn this emulator
/// interprets: `RecognizeText` carries the utterance as text, and the sibling
/// `RecognizeUtterance` serves only a text `requestContentType`.
pub const INPUT_MODE_TEXT: &str = "Text";

/// The confidence a turn's one transcription carries: the input was TEXT, so
/// what was heard is exactly what the caller typed and nothing was inferred from
/// an acoustic signal. The modelled confidence of this service ranges "between
/// 0.00 and 1.00" (`ConfidenceScore$score`), and a reading nothing could have
/// misheard is at the top of it.
const FULL_CONFIDENCE: f64 = 1.0;

/// `Delegate`: "the next action is determined by Amazon Lex V2"
/// (`DialogAction$type`) — so a reply that delegates asks for the step the
/// dialog engine decided, and does not replace it.
pub const DIALOG_ACTION_DELEGATE: &str = "Delegate";

/// How long one code-hook invocation is given to answer.
///
/// The service's own documented budget: "if you don't configure a timeout
/// message and a timeout, and the Lambda function doesn't return within 30
/// seconds, the timeout message is returned" (`RecognizeText`'s documentation),
/// so 30 seconds is the wait Amazon Lex V2 states for a code hook.
pub const CODE_HOOK_DEADLINE: Duration = Duration::from_secs(30);

/// The `aws.api#service$arnNamespace` a function ARN carries, which is what
/// [`::service_common::arn::region_of`] matches that ARN against.
const LAMBDA_ARN_NAMESPACE: &str = "lambda";

/// The most bytes of reply one code hook may answer with.
///
/// The Amazon Lex V2 service quota published for the response a Lambda code hook
/// returns ("Lambda response size", 50 KB in the Amazon Lex V2 quotas table),
/// which is also the bound this emulator reads a reply under: the payload comes
/// from a function rather than from this service, so a longer one is refused as a
/// reply Amazon Lex V2 cannot read instead of being parsed into whatever it asks
/// for.
pub const MAX_CODE_HOOK_RESPONSE_BYTES: usize = 50 * 1024;

/// The function one bot alias runs for one locale, with the identity of the
/// alias the turn was addressed to — everything the event's `bot` object names.
#[derive(Debug, Clone)]
pub struct CodeHook {
    /// `codeHookSpecification.lambdaCodeHook.lambdaARN`: the function to invoke.
    pub lambda_arn: String,
    /// The bot the alias belongs to, and its name.
    pub bot_id: String,
    pub bot_name: String,
    /// The alias the turn was addressed THROUGH, which is the one that named the
    /// function, and its name.
    pub bot_alias_id: String,
    pub bot_alias_name: String,
    /// The version that alias points at — the version the turn was served
    /// against, which is what the event reports as the bot's `version`.
    pub bot_version: String,
    /// The locale whose settings named the function.
    pub locale_id: String,
}

/// The Lambda function the alias `bot_alias_id` of `bot_id` names for
/// `locale_id`, or `None` where that alias configures none.
///
/// "The Lambda function to use in the code hook that is specified for the bot
/// alias and locale" (`BotAliasLocaleSettings$codeHookSpecification`): the
/// settings are per locale and optional at every level, so an alias with no
/// settings for the locale, no specification in them, or an empty ARN names no
/// function and the turn is the dialog engine's alone.
pub fn alias_code_hook<Eng: Send + Sync + 'static>(
    engine: &Eng,
    bot_id: &str,
    bot_alias_id: &str,
    locale_id: &str,
) -> Option<CodeHook> {
    let control_plane = lexmodels::state::service_state(engine)?;
    let mut control_plane = control_plane.lock();
    let bot_name = control_plane
        .settled_bot(bot_id)
        .map(|bot| bot.bot_name.clone())?;
    let alias = control_plane
        .bot_aliases
        .get(&lexmodels::state::bot_alias_key(bot_id, bot_alias_id))?;
    let settings = alias.bot_alias_locale_settings.as_ref()?.get(locale_id)?;
    let lambda_code_hook = &settings.code_hook_specification.as_ref()?.lambda_code_hook;
    let lambda_arn = lambda_code_hook.lambda_arn.trim();
    if lambda_arn.is_empty() {
        return None;
    }
    Some(CodeHook {
        lambda_arn: lambda_arn.to_string(),
        bot_id: bot_id.to_string(),
        bot_name,
        bot_alias_id: bot_alias_id.to_string(),
        bot_alias_name: alias.bot_alias_name.clone(),
        bot_version: alias.bot_version.clone(),
        locale_id: locale_id.to_string(),
    })
}

/// The NAME of the alias `bot_alias_id` of `bot_id`, or `None` for a pair that
/// is no alias of that bot.
///
/// An alias is ADDRESSED by its id and REPORTED by its name, so a refusal that
/// names the alias a turn was addressed through reads the name off the record
/// the control plane holds rather than echoing the id the request carried.
pub fn alias_name<Eng: Send + Sync + 'static>(
    engine: &Eng,
    bot_id: &str,
    bot_alias_id: &str,
) -> Option<String> {
    let control_plane = lexmodels::state::service_state(engine)?;
    let control_plane = control_plane.lock();
    control_plane
        .bot_aliases
        .get(&lexmodels::state::bot_alias_key(bot_id, bot_alias_id))
        .map(|alias| alias.bot_alias_name.clone())
}

/// Why a turn whose intent hands its FULFILMENT to a code hook cannot be served
/// by the alias it was addressed through: that alias names no function for the
/// locale, so there is nothing to fulfil the intent.
///
/// The intent says the fulfilment is a function's — "indicates whether a Lambda
/// function should be invoked to fulfill a specific intent"
/// (`FulfillmentCodeHookSettings$enabled`) — while WHICH function it is belongs
/// to the alias ([`alias_code_hook`]), and the two are configured separately. A
/// dialog that reaches the point of fulfilment with the intent asking for a
/// function and the alias naming none is a bot the request cannot be served
/// against at all, so the turn is refused rather than answered as if the intent
/// were simply ready: the caller's own fulfilment is not what the bot asked
/// for.
///
/// The sentence is Amazon Lex V2's, and its variable parts are the matched
/// intent's name, the addressed alias's own name and the locale the request
/// addressed — the request and this emulator's state, nothing of one run.
/// `None` where the turn owes no such refusal: the intent asks for no
/// fulfilment function, the dialog has not reached fulfilment, or the alias
/// names one.
pub fn fulfillment_hook_missing<Eng: Send + Sync + 'static>(
    engine: &Eng,
    key: &SessionKey,
    model: &BotLocaleModel,
    intent: &Intent,
) -> Option<String> {
    let authored = model.intent(&intent.name)?;
    if !authored.fulfillment_by_code_hook {
        return None;
    }
    // "The bot has elicited all the slot values for the intent and is ready to
    // fulfill the intent" (`Intent$state`): the fulfilment is owed at exactly
    // that point, so a dialog still eliciting slots asks for no function yet.
    if intent.state.as_deref() != Some(INTENT_STATE_READY_FOR_FULFILLMENT) {
        return None;
    }
    if alias_code_hook(engine, &key.bot_id, &key.bot_alias_id, &key.locale_id).is_some() {
        return None;
    }
    let alias = alias_name(engine, &key.bot_id, &key.bot_alias_id)
        .unwrap_or_else(|| key.bot_alias_id.clone());
    Some(format!(
        "Cannot call FulfillmentCodeHook for Intent {}. BotAlias/LocaleId {alias}/{} doesn't \
         have an associated Lambda Function.",
        intent.name, key.locale_id
    ))
}

/// What a code hook answered, as a turn applies it: the dialog state it wants
/// the conversation to be in, and the messages to convey.
///
/// Both members are optional in the response format, and an absent one is not an
/// empty one: a function that returns no `messages` leaves the ones the bot
/// itself authored for this step in place.
#[derive(Debug, Clone, Default)]
pub struct CodeHookReply {
    pub session_state: Option<SessionState>,
    pub messages: Option<Vec<Message>>,
}

/// Why a turn whose intent enables a code hook could not be served.
///
/// The first two are a failure of the DEPENDENCY the turn reached, not of the
/// request: nothing the function was supposed to decide is known, so the turn is
/// refused rather than answered as if no hook were configured. The third is this
/// emulator's own fault.
#[derive(Debug, Clone)]
pub enum CodeHookFailed {
    /// The function answered something that is not an Amazon Lex V2 code-hook
    /// response: not a JSON object, or a member that is not the shape the
    /// response format declares. The detail is the reader's own account of what
    /// it could not read, so it names the offending member.
    InvalidResponse(String),
    /// The function produced no reply at all: it could not be invoked, its run
    /// ended in an error, or it had not answered within [`CODE_HOOK_DEADLINE`].
    NotAnswered(String),
    /// The event this service owes the function could not be written, so the
    /// function was never handed the turn: an internal fault of this emulator,
    /// answered as such rather than by handing a function a member Amazon Lex V2
    /// never produced.
    Internal(String),
}

impl CodeHookFailed {
    /// The sentence the refusal carries.
    pub fn message(&self) -> String {
        match self {
            Self::InvalidResponse(detail) => {
                format!("Invalid Lambda Response: Received invalid response from Lambda: {detail}")
            }
            // The wording of these two is this emulator's own: the sentence
            // Amazon Lex V2 answers for a code hook it could not invoke, whose
            // run ended in an error, or that did not answer in time is not one
            // this service has a recorded or documented form of, unlike the
            // `InvalidResponse` lead above. What they state is built from the
            // request and this emulator's own state — the function the alias
            // names and the budget it was held to — and nothing of one run.
            Self::NotAnswered(detail) | Self::Internal(detail) => detail.clone(),
        }
    }

    /// Is this a fault of THIS emulator rather than of the function it reached?
    /// Such a failure is the operation's own modelled server error, not the
    /// dependency failure a hook that answered badly earns.
    pub fn is_internal(&self) -> bool {
        matches!(self, Self::Internal(_))
    }
}

/// Run the code hooks the addressed alias and the matched intent ask for, and
/// answer the turn as they left it.
///
/// `turn` is what the dialog engine made of the utterance
/// ([`super::take_turn`]), which is also what the event reports as the state the
/// function is being asked about. A turn whose alias names no function, or whose
/// matched intent enables no hook, is answered exactly as the engine decided it:
/// nothing is invoked and nothing is written.
///
/// The passes run in the documented order, and each applies its reply before the
/// next is considered, so a dialog hook that closes the turn is not followed by
/// a fulfilment that the dialog no longer calls for.
#[allow(clippy::too_many_arguments)]
pub async fn run_code_hooks<Eng: Send + Sync + 'static>(
    engine: &Eng,
    store: &::engine::ServiceState<RuntimeState>,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    key: &SessionKey,
    now: SystemTime,
    model: &BotLocaleModel,
    transcript: &str,
    response_content_type: &str,
    request_attributes: Option<&HashMap<String, String>>,
    turn: Turn,
) -> Result<Turn, CodeHookFailed> {
    let Some(hook) = alias_code_hook(engine, &key.bot_id, &key.bot_alias_id, &key.locale_id) else {
        return Ok(turn);
    };
    // The intent the turn matched, as the locale declares it: the intent is what
    // says whether a hook is invoked at all, so a name the locale does not hold
    // enables nothing.
    let Some(intent) = turn
        .session_state
        .intent
        .as_ref()
        .and_then(|intent| model.intent(&intent.name))
    else {
        return Ok(turn);
    };
    let dialog_hook = intent.dialog_by_code_hook;
    let fulfillment_hook = intent.fulfillment_by_code_hook;
    // The STEP of the bot's dialog this turn reached, which is the step a dialog
    // pass is taken AT: a turn that ACTIVATED the intent is the step the intent's
    // own `initialResponseSetting` configures, and a turn that re-asks for a slot
    // is the step that slot's `elicitationCodeHook` configures
    // ([`dialog_step`]). A step's setting says both whether a function is invoked
    // there and which step the event reports it as.
    let step = dialog_step(model, intent, &turn);
    // "Indicates whether a Lambda function should be invoked for the dialog"
    // (`enableCodeHookInvocation`): where the bot configured the step the turn
    // reached, that setting decides — so a step it turned off invokes nothing
    // even on an intent whose `dialogCodeHook` is enabled, and a step it turned
    // on invokes the function even where that setting is not. A step the bot
    // configured nothing for is the dialog hook the intent itself enables.
    let step_invokes = step_invokes(step.as_ref(), dialog_hook);
    if !step_invokes && !fulfillment_hook {
        return Ok(turn);
    }

    let mut turn = turn;
    let step_label = step
        .as_ref()
        .and_then(|step| step.invocation_label.as_deref());
    if step_invokes {
        let reply = invoke_code_hook(
            ctx,
            &hook,
            INVOCATION_SOURCE_DIALOG_CODE_HOOK,
            step_label,
            &turn,
            transcript,
            response_content_type,
            request_attributes,
        )
        .await?;
        turn = record_reply(store, key, now, &reply, turn);
    }

    // "The Lambda function that Amazon Lex V2 invokes when the intent is ready
    // for fulfillment" (`FulfillmentCodeHookSettings`): the fulfilment pass is
    // owed by a dialog that has reached exactly that point — every slot
    // elicited, nothing left to ask — which is what the intent being
    // `ReadyForFulfillment` states, whether the dialog engine decided it or the
    // dialog pass above left it there.
    if fulfillment_hook && ready_for_fulfillment(&turn) {
        let reply = invoke_code_hook(
            ctx,
            &hook,
            INVOCATION_SOURCE_FULFILLMENT_CODE_HOOK,
            // The fulfilment pass is not taken at a configured step of the
            // dialog: it is the fulfilment itself, so it carries no label.
            None,
            &turn,
            transcript,
            response_content_type,
            request_attributes,
        )
        .await?;
        turn = record_reply(store, key, now, &reply, turn);
    }
    Ok(turn)
}

/// Is a dialog pass taken at `step`?
///
/// "Indicates whether a Lambda function should be invoked for the dialog"
/// (`enableCodeHookInvocation`): where the bot configured the step the turn
/// reached, that setting is what says whether a function runs there — so a step
/// it turned off invokes nothing even on an intent whose `dialogCodeHook` is
/// enabled, and a step it turned on invokes the function even where that setting
/// is not. A step the bot configured nothing for leaves the question to the
/// intent's own `dialogCodeHook`, which "determines whether Amazon Lex V2 invokes
/// a Lambda function during each turn of a conversation".
fn step_invokes(step: Option<&CodeHookStep>, dialog_hook: bool) -> bool {
    step.map_or(dialog_hook, |step| step.enabled)
}

/// The dialog STEP this turn was taken at, as the bot configured it.
///
/// A turn reaches exactly one step of the bot's dialog, and the bot configures a
/// code hook per step:
///
/// * a turn that ACTIVATED the intent is at the step the intent's
///   `initialResponseSetting.codeHook` configures — `active` there "determines
///   whether a dialog code hook is used when the intent is activated";
/// * a turn that RE-ASKS for a slot is at the step that slot's
///   `slotCaptureSetting.elicitationCodeHook` configures, the "code hook called
///   when Amazon Lex doesn't capture a slot value", which is what an elicitation
///   with more than its first ask behind it states
///   ([`super::nlu::SlotElicitation`]) — the first ask captured nothing because
///   nothing had been offered yet, so it is not that step.
///
/// `None` where the bot configured nothing for the step the turn reached, and for
/// every other step of a dialog.
fn dialog_step(
    model: &BotLocaleModel,
    intent: &super::bot_model::ModelIntent,
    turn: &Turn,
) -> Option<CodeHookStep> {
    if turn.opened_intent {
        return intent.initial_response_code_hook.clone();
    }
    let elicited = turn.elicitation.as_ref().filter(|asked| asked.asks > 1)?;
    model
        .intent(&elicited.intent)?
        .slot(&elicited.slot)?
        .elicitation_code_hook
        .clone()
}

/// Is the turn's intent waiting to be fulfilled — "the bot has elicited all the
/// slot values for the intent and is ready to fulfill the intent"
/// (`Intent$state`)?
fn ready_for_fulfillment(turn: &Turn) -> bool {
    turn.session_state
        .intent
        .as_ref()
        .and_then(|intent| intent.state.as_deref())
        == Some(INTENT_STATE_READY_FOR_FULFILLMENT)
}

/// Apply `reply` to the stored session and report the turn as it now stands.
///
/// The reply is folded the way a dialog state supplied WITH an utterance is
/// ([`super::Session::apply_code_hook_session_state`]), with one difference that
/// belongs to the function: a member the reply carries overrides the stored one
/// and a member it omits leaves what the conversation holds, but the
/// `sessionAttributes` it carries REPLACE the stored set rather than merging into
/// it — the function is handed the whole map and answers with the whole map. The
/// messages are the reply's own where it returned any — "the messages are ordered
/// based on the order that you returned the messages from your Lambda function"
/// (`RecognizeTextResponse$messages`).
///
/// The interpretations of the turn are NOT the hook's to change: they are what
/// the recognition made of the utterance, so they are carried over from the
/// engine's own turn.
fn record_reply(
    store: &::engine::ServiceState<RuntimeState>,
    key: &SessionKey,
    now: SystemTime,
    reply: &CodeHookReply,
    turn: Turn,
) -> Turn {
    let mut store = store.lock();
    // The session was written by the turn this reply belongs to. A conversation
    // another request deleted in between is not resurrected here: the reply then
    // has nothing to be applied to, and the turn stands as the engine decided
    // it.
    let Some(session) = store.sessions.get_mut(key) else {
        return turn;
    };
    if let Some(supplied) = reply.session_state.clone() {
        let supplied = SessionState {
            dialog_action: supplied.dialog_action.filter(|action| {
                // A delegating reply asks Amazon Lex V2 to decide, so the step
                // the dialog engine reached is kept.
                action.r#type != DIALOG_ACTION_DELEGATE
            }),
            ..supplied
        };
        session.apply_code_hook_session_state(supplied, now);
    }
    if let Some(messages) = reply.messages.clone() {
        session.messages = messages;
    }
    Turn {
        session_id: session.session_id.clone(),
        session_state: session.visible_session_state(now),
        messages: session.messages.clone(),
        interpretations: turn.interpretations,
        // The step the turn reached is the dialog engine's, not the reply's: a
        // function's answer says what the conversation holds, and the pass it
        // was invoked for was taken at the step the turn had already reached.
        elicitation: turn.elicitation,
        opened_intent: turn.opened_intent,
    }
}

/// Invoke `hook`'s function with the event for `invocation_source` and read the
/// reply it answered with.
#[allow(clippy::too_many_arguments)]
async fn invoke_code_hook(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    hook: &CodeHook,
    invocation_source: &str,
    invocation_label: Option<&str>,
    turn: &Turn,
    transcript: &str,
    response_content_type: &str,
    request_attributes: Option<&HashMap<String, String>>,
) -> Result<CodeHookReply, CodeHookFailed> {
    let event = code_hook_event(
        hook,
        invocation_source,
        invocation_label,
        turn,
        transcript,
        response_content_type,
        request_attributes,
    )?;
    let call = lambda_client(ctx, &hook.lambda_arn)
        .invoke()
        .function_name(&hook.lambda_arn)
        // "RequestResponse (default) – Invoke the function synchronously"
        // (Lambda's `InvokeRequest$invocationType`): the reply is part of the
        // turn, so there is nothing to answer until the run has ended.
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_sdk_lambda::primitives::Blob::new(
            ::serde_json::to_vec(&event)
                .map_err(|error| event_not_written("the event", &error.to_string()))?,
        ))
        .send();
    let answered = match ::tokio::time::timeout(CODE_HOOK_DEADLINE, call).await {
        Ok(answered) => answered,
        Err(_elapsed) => {
            return Err(CodeHookFailed::NotAnswered(format!(
                "The Lambda function {} did not answer within {} seconds.",
                hook.lambda_arn,
                CODE_HOOK_DEADLINE.as_secs()
            )))
        }
    };
    let output = answered.map_err(|error| {
        use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
        let detail = error
            .message()
            .map(str::to_string)
            .unwrap_or_else(|| error.code().unwrap_or("Unknown").to_string());
        CodeHookFailed::NotAnswered(format!(
            "The Lambda function {} could not be invoked: {detail}",
            hook.lambda_arn
        ))
    })?;
    if output
        .function_error
        .as_deref()
        .is_some_and(|signal| !signal.trim().is_empty())
    {
        return Err(CodeHookFailed::NotAnswered(format!(
            "The Lambda function {} ended its run in an error.",
            hook.lambda_arn
        )));
    }
    let payload = output
        .payload
        .map(::aws_sdk_lambda::primitives::Blob::into_inner)
        .unwrap_or_default();
    read_reply(&payload)
}

/// The event one pass hands the function: what the turn is, which bot and alias
/// it was addressed to, and the state the function is being asked about.
///
/// Every modelled member of it is written with the model's own schema, and a
/// member that cannot be written is a fault of this service rather than a member
/// to leave out: a function handed a null `sessionState` would decide on input
/// Amazon Lex V2 never produced, so the turn fails instead.
fn code_hook_event(
    hook: &CodeHook,
    invocation_source: &str,
    invocation_label: Option<&str>,
    turn: &Turn,
    transcript: &str,
    response_content_type: &str,
    request_attributes: Option<&HashMap<String, String>>,
) -> Result<Value, CodeHookFailed> {
    let session_state = struct_json("sessionState", &SessionState::SCHEMA, &turn.session_state)?;
    let mut event = json!({
        "messageVersion": MESSAGE_VERSION,
        "invocationSource": invocation_source,
        "inputMode": INPUT_MODE_TEXT,
        // The content type the turn will be answered in, in the canonical
        // media-type spelling ([`super::canonical_media_type`]): a function
        // comparing it to the published literal reads that literal, whichever
        // spelling of the same value the request happened to ask for.
        "responseContentType": super::canonical_media_type(response_content_type),
        "sessionId": turn.session_id,
        "inputTranscript": transcript,
        // The bot object: the alias the turn was ADDRESSED to and the version
        // that alias points at, which is how a function tells which deployment
        // of the bot it is serving.
        "bot": {
            "id": hook.bot_id,
            "name": hook.bot_name,
            "aliasId": hook.bot_alias_id,
            "aliasName": hook.bot_alias_name,
            "localeId": hook.locale_id,
            "version": hook.bot_version,
        },
        "interpretations": list_json("interpretations", &turn.interpretations)?,
        "sessionState": session_state.clone(),
        "requestAttributes": request_attributes.cloned().unwrap_or_default(),
        // What the input was HEARD as, which a function ranks or audits: a turn
        // whose input is text was heard as exactly what was typed, so there is
        // one transcription, it is certain, and the slots it was interpreted as
        // are the ones the turn resolved from it. A turn of this emulator has
        // only that one reading of its input — nothing here transcribes speech —
        // so the list never holds an alternative.
        "transcriptions": [{
            "transcription": transcript,
            "transcriptionConfidence": FULL_CONFIDENCE,
            "resolvedSlots": resolved_slots(&session_state),
        }],
    });
    if invocation_source == INVOCATION_SOURCE_DIALOG_CODE_HOOK {
        // The dialog pass is asked about the step the dialog engine would take
        // next, which is the one this turn reached: the function sees the
        // proposal and may replace it.
        event["proposedNextState"] = json!({
            "dialogAction": session_state.get("dialogAction").cloned().unwrap_or(Value::Null),
            "intent": session_state.get("intent").cloned().unwrap_or(Value::Null),
        });
    }
    // The label of the step this pass was taken at, where the bot configured
    // one: "a label that indicates the dialog step from which the dialog code
    // hook is happening" (`invocationLabel`). A pass taken at a step the bot
    // labelled nothing — the fulfilment, and a step with no setting of its own —
    // carries no such member, since there is no step for it to name.
    if let Some(invocation_label) = invocation_label {
        event["invocationLabel"] = json!(invocation_label);
    }
    // The sentiment of the utterance, where the addressed alias has Amazon Lex
    // V2 detect it ([`super::sentiment`]): the reading is of the words, so the
    // event carries the one reading beside the interpretations that each report
    // it, and an alias that detects none hands the function no such member at
    // all rather than an empty or neutral one.
    if let Some(sentiment) = turn
        .interpretations
        .iter()
        .find_map(|interpretation| interpretation.sentiment_response.as_ref())
    {
        event["sentimentResponse"] =
            struct_json("sentimentResponse", &SentimentResponse::SCHEMA, sentiment)?;
    }
    Ok(event)
}

/// One modelled structure as the JSON an event carries, written with the
/// service's own `restJson1` codec and the model's own schema — so the member
/// names a function reads are the wire names, `@jsonName` included.
///
/// The conversation log writes the SAME turn as JSON
/// ([`super::conversation_log`]), so it writes it through this one serializer
/// rather than a second copy of it: a member cannot read one way in the event and
/// another in the log.
pub(crate) fn struct_json(
    member: &str,
    schema: &Schema,
    value: &dyn SerializableStruct,
) -> Result<Value, CodeHookFailed> {
    let mut serializer = JsonShapeSerializer::new_with_config(true);
    serializer
        .write_struct(schema, value)
        .map_err(|error| event_not_written(member, &error.to_string()))?;
    serde_json::from_slice(&serializer.finish())
        .map_err(|error| event_not_written(member, &error.to_string()))
}

/// One modelled LIST member of this service's turn, as the JSON an event
/// carries. The schema is read off the operation that reports the member in a
/// BODY, so the event and the response describe the same value the same way.
pub(crate) fn list_json<T: SerializableStruct>(
    member: &str,
    elements: &[T],
) -> Result<Value, CodeHookFailed> {
    let list = headers::member_schema(crate::ops::types::RECOGNIZE_TEXT_OUTPUT_SCHEMA, member)
        .ok_or_else(|| event_not_written(member, "the model declares no such member"))?;
    let element = list
        .member()
        .ok_or_else(|| event_not_written(member, "the model declares no element member"))?;
    let mut serializer = JsonShapeSerializer::new_with_config(true);
    serializer
        .write_list(list, &|entry| {
            for value in elements {
                entry.write_struct(element, value)?;
            }
            Ok(())
        })
        .map_err(|error| event_not_written(member, &error.to_string()))?;
    serde_json::from_slice(&serializer.finish())
        .map_err(|error| event_not_written(member, &error.to_string()))
}

/// The slots one transcription was interpreted as, read off the dialog state the
/// turn reached: every slot the intent RESOLVED a value for from what was heard.
///
/// A slot the intent declares and nothing filled is reported by
/// `Intent$slots` as the documented `null` ("if a slot has not been filled, the
/// value is null"), and a slot with no value was resolved from nothing, so the
/// transcription carries only the filled ones. The entries are the SAME values
/// the turn's own `sessionState` reports, taken from the JSON already written
/// from the model, so a slot cannot read one way in the event and another in the
/// response.
fn resolved_slots(session_state: &Value) -> Value {
    let Some(slots) = session_state.pointer("/intent/slots").and_then(Value::as_object) else {
        return json!({});
    };
    slots
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect::<serde_json::Map<String, Value>>()
        .into()
}

/// A member of the event this service could not write, which is this emulator's
/// own fault: the function is handed nothing rather than a member Amazon Lex V2
/// never produced.
fn event_not_written(member: &str, detail: &str) -> CodeHookFailed {
    CodeHookFailed::Internal(format!(
        "the Lex V2 code-hook event could not be written: {member} ({detail})"
    ))
}

/// Read a function's answer as an Amazon Lex V2 code-hook response.
///
/// The response format is a JSON OBJECT whose `sessionState` is a `SessionState`
/// and whose `messages` are `Message`s — the same modelled shapes this service
/// answers with — so each is read with the model's own schema and anything that
/// is not that shape is a reply this service cannot read rather than one it
/// silently ignores.
fn read_reply(payload: &[u8]) -> Result<CodeHookReply, CodeHookFailed> {
    if payload.len() > MAX_CODE_HOOK_RESPONSE_BYTES {
        return Err(CodeHookFailed::InvalidResponse(format!(
            "the response is longer than the {MAX_CODE_HOOK_RESPONSE_BYTES} bytes Amazon Lex \
             V2 accepts from a Lambda function"
        )));
    }
    let document: Value = serde_json::from_slice(payload).map_err(|error| {
        CodeHookFailed::InvalidResponse(format!("the response is not JSON ({error})"))
    })?;
    let Value::Object(members) = document else {
        return Err(CodeHookFailed::InvalidResponse(
            "the response is not a JSON object".to_string(),
        ));
    };
    let session_state = match members.get("sessionState") {
        None | Some(Value::Null) => None,
        Some(value) => Some(read_struct::<SessionState>("sessionState", value)?),
    };
    let messages = match members.get("messages") {
        None | Some(Value::Null) => None,
        Some(Value::Array(elements)) => Some(
            elements
                .iter()
                .map(|element| read_struct::<Message>("messages", element))
                .collect::<Result<Vec<Message>, CodeHookFailed>>()?,
        ),
        Some(_) => {
            return Err(CodeHookFailed::InvalidResponse(
                "messages must be a list of messages".to_string(),
            ))
        }
    };
    Ok(CodeHookReply {
        session_state,
        messages,
    })
}

/// One member of a reply, read into the modelled shape it has to be.
fn read_struct<T: DeserializableStruct>(
    member: &'static str,
    value: &Value,
) -> Result<T, CodeHookFailed> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        CodeHookFailed::InvalidResponse(format!("{member} could not be read ({error})"))
    })?;
    // `true`: restJson1 honours `@jsonName`, so the keys read are the wire names
    // a function writes.
    let mut deserializer = JsonShapeDeserializer::new_with_config(&bytes, true);
    T::deserialize(&mut deserializer)
        .map_err(|error| CodeHookFailed::InvalidResponse(format!("{member}: {error}")))
}

/// The Lambda client one code-hook invocation is made with.
///
/// The transport is this emulator's own, in process, so the invocation is served
/// by the AWS Lambda this emulator mounts and no connection is opened; the
/// credentials are the ones the callback hands over, which sign this call and are
/// never reported or logged. The Region only selects the endpoint the client is
/// configured for — the transport serves it in process whatever that label says
/// — and is read off the function's ARN rather than taken from the request,
/// because that is the endpoint the function lives behind.
fn lambda_client(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    lambda_arn: &str,
) -> ::aws_sdk_lambda::Client {
    let region = ::service_common::arn::region_of(lambda_arn, LAMBDA_ARN_NAMESPACE)
        .unwrap_or(lexmodels::state::DEFAULT_REGION);
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or
        // watch for a stalled stream, and each of those would need a sleep
        // implementation this client is not given. The budget the invocation is
        // held to is [`CODE_HOOK_DEADLINE`], applied by the caller above.
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    //! What a reply is read as, over a table of replies: the shapes the response
    //! format declares, and the ones that are not a response at all; and which
    //! STEP of the bot's dialog a turn is taken at, over a table of steps. The
    //! invocation itself is driven end to end against a real function in
    //! `core/router/tests/all/lexv2_runtime_alias_code_hook.rs` and
    //! `core/router/tests/all/lexv2_runtime_alias_sentiment.rs`.

    use super::*;
    use crate::state::bot_model::{ModelIntent, ModelSlot};
    use crate::state::nlu::SlotElicitation;

    /// The intent whose OPENING step the bot configured, named by what that
    /// setting says.
    fn intent(name: &str, dialog_hook: bool, opening: Option<CodeHookStep>) -> ModelIntent {
        ModelIntent {
            name: name.to_string(),
            parent_intent_signature: None,
            sample_utterances: vec!["say it".to_string()],
            slots: vec![
                slot("Roast", Some(step(true, Some("RoastRetry")))),
                slot("Grind", Some(step(false, Some("GrindRetry")))),
                slot("Cups", None),
            ],
            confirmation_messages: Vec::new(),
            closing_messages: Vec::new(),
            fulfillment_by_code_hook: false,
            dialog_by_code_hook: dialog_hook,
            initial_response_code_hook: opening,
            input_contexts: Vec::new(),
            output_contexts: Vec::new(),
        }
    }

    /// One slot of that intent, with the elicitation step the bot configured for
    /// it.
    fn slot(name: &str, elicitation: Option<CodeHookStep>) -> ModelSlot {
        ModelSlot {
            name: name.to_string(),
            required: true,
            prompt_messages: Vec::new(),
            max_retries: 2,
            failure_messages: Vec::new(),
            slot_type: None,
            built_in_slot_type: None,
            obfuscated: false,
            sub_slots: Vec::new(),
            elicitation_code_hook: elicitation,
        }
    }

    /// One configured step: whether it invokes a function, and the label it
    /// reports.
    fn step(enabled: bool, label: Option<&str>) -> CodeHookStep {
        CodeHookStep {
            enabled,
            invocation_label: label.map(str::to_string),
        }
    }

    /// One turn of the intent `name`, as the dialog engine left it.
    fn turn(name: &str, opened_intent: bool, elicited: Option<(&str, u32)>) -> Turn {
        Turn {
            session_id: "s".to_string(),
            session_state: SessionState {
                intent: Some(crate::ops::types::Intent {
                    name: name.to_string(),
                    slots: None,
                    state: None,
                    confirmation_state: None,
                }),
                ..SessionState::default()
            },
            messages: Vec::new(),
            interpretations: Vec::new(),
            elicitation: elicited.map(|(slot, asks)| SlotElicitation {
                intent: name.to_string(),
                slot: slot.to_string(),
                asks,
            }),
            opened_intent,
        }
    }

    /// RULE: a dialog pass is taken at the step the turn reached, that step's own
    /// setting decides whether a function runs there, and the event reports the
    /// label the bot gave it.
    #[test]
    fn the_step_a_turn_reached_decides_the_pass_it_takes() {
        // (case, the intent, the turn, whether a pass is taken, the label it
        // reports)
        let rows: [(&str, ModelIntent, Turn, bool, Option<&str>); 8] = [
            (
                "the turn that activated an intent whose opening step is labelled",
                intent("Opened", false, Some(step(true, Some("BrewStart")))),
                turn("Opened", true, None),
                true,
                Some("BrewStart"),
            ),
            (
                "the turn that activated an intent whose opening step is switched off",
                intent("Opened", true, Some(step(false, Some("BrewStart")))),
                turn("Opened", true, None),
                false,
                None,
            ),
            (
                "the turn that activated an intent with no opening step configured",
                intent("Opened", true, None),
                turn("Opened", true, None),
                true,
                None,
            ),
            (
                "an intent that configures neither a step nor a dialog hook",
                intent("Opened", false, None),
                turn("Opened", true, None),
                false,
                None,
            ),
            (
                // The first ask captured nothing because nothing had been offered
                // yet, so it is not the step the slot's elicitation hook
                // configures.
                "the first ask for a slot whose elicitation step is labelled",
                intent("Asking", true, None),
                turn("Asking", false, Some(("Roast", 1))),
                true,
                None,
            ),
            (
                "the re-ask for a slot whose elicitation step is labelled",
                intent("Asking", true, None),
                turn("Asking", false, Some(("Roast", 2))),
                true,
                Some("RoastRetry"),
            ),
            (
                "the re-ask for a slot whose elicitation step is switched off",
                intent("Asking", true, None),
                turn("Asking", false, Some(("Grind", 3))),
                false,
                None,
            ),
            (
                "the re-ask for a slot with no elicitation step configured",
                intent("Asking", true, None),
                turn("Asking", false, Some(("Cups", 2))),
                true,
                None,
            ),
        ];

        for (case, authored, taken, expected_pass, expected_label) in rows {
            let model = BotLocaleModel {
                nlu_intent_confidence_threshold: 0.4,
                intents: vec![authored.clone()],
            };
            let step = dialog_step(&model, &authored, &taken);
            let invokes = step_invokes(step.as_ref(), authored.dialog_by_code_hook);
            // The label the EVENT would carry, which is nothing at all where no
            // pass is taken and so no event is built.
            let label = invokes
                .then(|| {
                    step.as_ref()
                        .and_then(|step| step.invocation_label.as_deref())
                })
                .flatten();
            assert_eq!(
                (invokes, label),
                (expected_pass, expected_label),
                "case {case:?}: expected the pass {expected_pass} labelled \
                 {expected_label:?}, got {step:?}"
            );
        }
    }

    /// RULE: a reply is read as the modelled shapes the response format
    /// declares, and a reply that is not one is refused with a detail naming
    /// what could not be read.
    #[test]
    fn a_reply_is_read_as_the_modelled_response_format() {
        // (case, reply, the dialog action and intent state it is read as, each
        // empty where the reply carries none)
        let rows: [(&str, Value, &str, &str); 5] = [
            (
                "a close that fulfils the intent",
                json!({
                    "sessionState": {
                        "dialogAction": {"type": "Close"},
                        "intent": {"name": "BrewOrder", "state": "Fulfilled"},
                    },
                    "messages": [{"contentType": "PlainText", "content": "done"}],
                }),
                "Close",
                "Fulfilled",
            ),
            (
                "an elicitation of one slot",
                json!({
                    "sessionState": {
                        "dialogAction": {"type": "ElicitSlot", "slotToElicit": "Roast"},
                        "intent": {"name": "BrewOrder", "state": "InProgress"},
                    },
                }),
                "ElicitSlot",
                "InProgress",
            ),
            (
                "a reply that carries no session state at all",
                json!({"messages": []}),
                "",
                "",
            ),
            (
                "a delegating reply",
                json!({"sessionState": {"dialogAction": {"type": "Delegate"}}}),
                "Delegate",
                "",
            ),
            (
                "a close that failed the intent",
                json!({
                    "sessionState": {
                        "dialogAction": {"type": "Close"},
                        "intent": {"name": "BrewOrder", "state": "Failed"},
                    },
                }),
                "Close",
                "Failed",
            ),
        ];

        for (case, reply, expected_action, expected_state) in rows {
            let read = read_reply(reply.to_string().as_bytes())
                .unwrap_or_else(|error| panic!("case {case:?}: {}", error.message()));
            let state = read.session_state.as_ref();
            let action = state
                .and_then(|state| state.dialog_action.as_ref())
                .map(|action| action.r#type.clone())
                .unwrap_or_default();
            let intent_state = state
                .and_then(|state| state.intent.as_ref())
                .and_then(|intent| intent.state.clone())
                .unwrap_or_default();
            assert_eq!(
                (action.as_str(), intent_state.as_str()),
                (expected_action, expected_state),
                "case {case:?}: expected the reply to be read as \
                 {expected_action:?}/{expected_state:?}, got {read:?}"
            );
        }
    }

    /// RULE: a reply this service cannot read is refused, and the refusal's
    /// detail names what was wrong with it.
    #[test]
    fn a_reply_that_is_not_a_response_is_refused() {
        // (case, reply bytes, the word the refusal must carry)
        let rows: [(&str, String, &str); 7] = [
            ("a bare JSON string", "\"fulfilled\"".to_string(), "object"),
            ("a bare JSON number", "17".to_string(), "object"),
            ("bytes that are not JSON at all", "not json".to_string(), "not JSON"),
            (
                "a dialog action with no type",
                json!({"sessionState": {"dialogAction": {"slotToElicit": "Roast"}}}).to_string(),
                "type",
            ),
            (
                "messages that are not a list",
                json!({"messages": "done"}).to_string(),
                "messages",
            ),
            (
                // One byte past the quota, so the bound itself is what refuses it.
                "a reply one byte over the quota",
                json!({
                    "messages": [{
                        "contentType": "PlainText",
                        "content": "x".repeat(MAX_CODE_HOOK_RESPONSE_BYTES),
                    }],
                })
                .to_string(),
                "longer than",
            ),
            (
                // And one that fills it: the quota is a ceiling the reply under it
                // passes, which is the only thing that makes the row above a bound
                // rather than a blanket refusal. Its detail names the member instead.
                "a reply within the quota that is still not a response",
                json!({"messages": "x".repeat(16)}).to_string(),
                "messages",
            ),
        ];
        for (case, reply, expected) in rows {
            let message = match read_reply(reply.as_bytes()) {
                Ok(read) => panic!("case {case:?}: expected a refusal, got {read:?}"),
                Err(failure) => failure.message(),
            };
            assert!(
                message.contains(expected),
                "case {case:?}: expected a refusal naming {expected:?}, got {message:?}"
            );
            assert!(
                message.starts_with("Invalid Lambda Response: "),
                "case {case:?}: expected the documented lead, got {message:?}"
            );
        }
    }
}
