// SPDX-License-Identifier: CC0-1.0

//! One turn of the conversation: what the built locale makes of an utterance,
//! and the dialog step that leaves the user.
//!
//! This is the half of a turn that is about the BOT rather than about the
//! session store: given the locale [`crate::state::bot_model`] read off the
//! control plane, the words the user said, and the dialog state the session is
//! in, it answers with the intent of the turn, the slots it filled, the next
//! dialog action and the messages to send. `RecognizeText` and
//! `RecognizeUtterance` are two encodings of the same turn, so both reach it
//! through [`crate::state::take_turn`] and neither holds a second copy of the
//! dialog.
//!
//! The rules it implements, each from the modelled contract:
//!
//! 1. An utterance is matched against the sample utterances the locale's intents
//!    declare — an intent built on a built-in intent of Amazon Lex's answering to
//!    the utterances AMAZON supplies for it too
//!    ([`crate::state::built_in_utterances`]) — and the best match at or above
//!    the locale's own `nluIntentConfidenceThreshold` is the intent of the turn.
//!    When nothing matches, the conversation stays on the intent whose dialog is
//!    still being CONDUCTED ([`conducting`]) and otherwise falls back to the
//!    locale's own fallback intent
//!    ([`crate::state::bot_model::BotLocaleModel::fallback_intent`]) — with the
//!    locale's own intents reported beside it at the scores they did reach,
//!    nought included.
//! 2. A sample utterance names a slot of its intent in braces, and the words in
//!    that position are what the user said for the slot; the answer to a slot the
//!    previous turn elicited is the whole utterance, and while that slot is being
//!    elicited the input is read as its own value FIRST
//!    ([`answers_elicited_slot`]). Either way the words are resolved against the
//!    slot type's own vocabulary
//!    ([`crate::state::bot_model::resolve_slot_value`]), under the arity the bot
//!    authored for the slot ([`capture_into`]), and a word that resolves to
//!    nothing leaves the slot unfilled.
//! 3. While a required slot of the intent has no value the turn ends on
//!    `ElicitSlot` for that slot, with the prompt authored on it and the intent
//!    `InProgress`; once every required slot has one the intent's own
//!    `intentConfirmationSetting` asks the user to confirm it before it is
//!    fulfilled; and the dialog then closes, with the intent `Fulfilled` where
//!    the bot completed it itself — it has a closing response to convey that it
//!    did and no fulfilment code hook to hand the intent to
//!    ([`crate::state::bot_model::ModelIntent::bot_completes_fulfillment`]) —
//!    and `ReadyForFulfillment` where the fulfilment is the caller's. The whole
//!    of that ordering is [`decide_step`], which is also what settles a turn a
//!    delegating code hook handed back ([`delegated_step`]). The step
//!    is the bot's decision, but the members that configure HOW a slot is
//!    elicited — `DialogAction$slotElicitationStyle` and
//!    `DialogAction$subSlotToElicit` — are the client's, so an elicitation of
//!    the slot the dialog state already names keeps the ones that state holds
//!    for it ([`elicit_slot`]).
//! 4. Every turn reports every member a client drives a dialog off:
//!    `Intent.state`; `Intent.slots` — the map of the intent's slots, which
//!    names EVERY slot the recognized intent declares with a null value for each
//!    one that has none ("a map of all of the slots for the intent … if a slot
//!    has not been filled, the value is null", `Intent$slots`) and is the empty
//!    map for an intent that declares none; and `Intent.confirmationState`,
//!    which is [`CONFIRMATION_STATE_NONE`] until the dialog records a
//!    confirmation ([`active_intent`]).
//! 5. An intent is only ELIGIBLE for a turn while every context it declares as
//!    an `inputContext` is active in the session: "a context that must be active
//!    for an intent to be selected by Amazon Lex" (`InputContext`), so a gated
//!    intent is not scored against the utterance and not reported among the
//!    intents that might have satisfied it either, and a turn whose every
//!    candidate is gated out falls to the intent the conversation is conducting
//!    or to the locale's fallback intent. A context becomes active because
//!    something activated it — the `outputContexts` of an intent the turn
//!    fulfilled ([`activated_contexts`]), a code hook's reply, or a caller's own
//!    `sessionState` — and lives until its time or turn budget is spent
//!    ([`crate::state::Session::live_contexts`]).
//! 6. The alternatives a turn reports are the intents that "might satisfy the
//!    user's utterance" ordered by their confidence, and the locale's fallback
//!    intent is INSERTED among the alternatives of the RESPONSE —
//!    `Interpretation$nluConfidence` "determines the threshold where Amazon Lex
//!    V2 will insert the `AMAZON.FallbackIntent` … when returning alternative
//!    intents in a response" — so it is reported by the recognition that
//!    answers the utterance and not by a later read of the session, which
//!    reports what the recognition itself made of it
//!    ([`with_inserted`]).
//! 7. A message the bot sends is rendered with the conversation's own slot
//!    values: a `{SlotName}` reference in an authored message — a slot's prompt,
//!    the confirmation question, a declination, a closing response — stands for
//!    the value the session holds for that slot of the intent ([`rendered`]), and
//!    a reference to a slot nothing has filled has nothing to put in its place,
//!    so it is sent as the author wrote it.

use super::bot_definition::DIALOG_ACTION_CONFIRM_INTENT;
use super::bot_model::{resolve_slot_value, BotLocaleModel, ModelIntent, ModelSlot};
use super::confirmation::{confirmation_answer, ConfirmationAnswer};
use super::{DIALOG_ACTION_CLOSE, INTERPRETATION_SOURCE, MAX_UTTERANCE_CHARS};
use crate::ops::types::{
    is_unfilled, ActiveContext, ConfidenceScore, DialogAction, Intent, Interpretation, Message,
    SentimentResponse, SessionState, Slot, Value,
};
use std::collections::HashMap;

/// The most words one utterance is split into.
///
/// A word costs at least one character, so an utterance within
/// [`MAX_UTTERANCE_CHARS`] — the bound both encodings of a turn apply before
/// they get here — can never reach this many: the cap is what makes the
/// allocation bounded AT the split, whatever path reached it, rather than only
/// upstream of it.
pub const MAX_UTTERANCE_WORDS: usize = MAX_UTTERANCE_CHARS;

/// The most work one turn spends matching, counted in word comparisons.
///
/// A turn scans every intent of the locale and every sample utterance each one
/// declares, and both are grown by whoever AUTHORED the bot rather than by this
/// request, so the scan carries a budget: each sample costs at most its own
/// words times the words that were said, and once the budget is spent the turn
/// stops looking. Stopping can only leave the turn with a match no better than
/// the best it had already found — in the limit the fallback intent — never with
/// a wrong one.
///
/// The figure is far past any bot a client drives (the control plane admits
/// 1,000 intents in a locale, and a locale of 100 intents declaring 20 sample
/// utterances of 8 words each is matched in full against the longest utterance
/// the model allows), so a realistic bot is never cut short; what it bounds is
/// the pathological one.
pub const MAX_MATCH_WORK: usize = 10_000_000;

/// `ElicitSlot`: "the next action is to elicit a slot value from the user"
/// (`DialogAction$type`).
pub const DIALOG_ACTION_ELICIT_SLOT: &str = "ElicitSlot";

/// `InProgress`: "the bot is in the middle of eliciting the slot values that are
/// necessary to fulfill the intent" (`Intent$state`).
pub const INTENT_STATE_IN_PROGRESS: &str = "InProgress";

/// `ReadyForFulfillment`: "the bot has elicited all the slot values for the
/// intent and is ready to fulfill the intent" (`Intent$state`) — the state of an
/// intent whose fulfilment the bot does not perform itself.
pub const INTENT_STATE_READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";

/// `Fulfilled`: "the bot has completed fulfillment of the intent"
/// (`Intent$state`) — where an intent whose dialog the bot closed with its own
/// closing response lands, that response being the statement Amazon Lex conveys
/// "when the intent is successfully fulfilled"
/// (`IntentClosingSetting$closingResponse`).
pub const INTENT_STATE_FULFILLED: &str = "Fulfilled";

/// `Failed`: "the bot failed to fulfill the intent" (`Intent$state`) — where an
/// intent whose dialog the bot could not carry to its end lands, which is what
/// an elicitation that has used up the asks the slot's prompt allows leaves
/// behind ([`SlotElicitation`]).
pub const INTENT_STATE_FAILED: &str = "Failed";

/// How far the bot has got asking ONE question of ONE intent's dialog.
///
/// A prompt is sent once and then re-sent while the answer does not resolve, and
/// `PromptSpecification$maxRetries` is "the maximum number of times the bot tries
/// to elicit a response from the user using this prompt" — a bound on the asks,
/// which can only be applied by a dialog that remembers how many it has already
/// made. The count is the bot's own bookkeeping, not part of the modelled
/// `SessionState`, so it lives on the stored session beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotElicitation {
    /// The intent whose question is being asked.
    pub intent: String,
    /// The slot the prompt asks for, as the intent declares it, or `None` where
    /// the question is the intent's own confirmation — "prompts the user to
    /// confirm the intent" (`IntentConfirmationSetting`) — which asks for no
    /// slot.
    pub slot: Option<String>,
    /// How many times that prompt has been sent, the first ask included.
    pub asks: u32,
}

impl SlotElicitation {
    /// The asks already made for that question of `intent`, which is none at all
    /// when the dialog was last asking something else.
    fn asks_for(progress: Option<&Self>, intent: &str, slot: Option<&str>) -> u32 {
        progress
            .filter(|held| held.intent == intent && held.slot.as_deref() == slot)
            .map_or(0, |held| held.asks)
    }
}

/// The most interpretations one turn reports: the modelled `Interpretations`
/// list is `len 0..5`.
pub const MAX_INTERPRETATIONS: usize = 5;

/// `None`: "indicates whether the intent has been `Confirmed`, `Denied`, or
/// `None` if the confirmation stage has not yet been reached"
/// (`Intent$confirmationState`, whose member set is
/// `CONFIRMATION_STATE_VALUES`) — so an intent whose dialog has not reached its
/// confirmation stage is reported with this value rather than with the member
/// left out.
pub const CONFIRMATION_STATE_NONE: &str = "None";

/// `Confirmed`: the user answered the intent's confirmation question with yes,
/// so the dialog may go on to fulfil the intent
/// (`Intent$confirmationState`, whose member set is
/// `CONFIRMATION_STATE_VALUES`).
pub const CONFIRMATION_STATE_CONFIRMED: &str = "Confirmed";

/// `Denied`: the user declined the intent at its confirmation question. See
/// [`CONFIRMATION_STATE_CONFIRMED`].
pub const CONFIRMATION_STATE_DENIED: &str = "Denied";

/// The intent a DIALOG is on, as this service reports it: the two members every
/// reported active intent carries beside its name and state are filled in, so a
/// client can read either without first testing whether it is there.
///
/// * `slots` is "a map of all of the slots for the intent" (`Intent$slots`), the
///   empty map where the dialog knows of none;
/// * `confirmationState` is [`CONFIRMATION_STATE_NONE`] until a confirmation has
///   been recorded for the intent, which is what "`None` if the confirmation
///   stage has not yet been reached" states.
///
/// An intent Amazon Lex V2 merely CONSIDERED is not a dialog's intent: an
/// alternative interpretation names the intent and the slots it would fill and
/// carries neither of these dialog members, so this is applied to the active
/// intent only.
pub fn active_intent(intent: Intent) -> Intent {
    Intent {
        slots: Some(intent.slots.unwrap_or_default()),
        confirmation_state: Some(
            intent
                .confirmation_state
                .unwrap_or_else(|| CONFIRMATION_STATE_NONE.to_string()),
        ),
        ..intent
    }
}

/// One alternative interpretation: an intent that "might satisfy the user's
/// utterance" (`Interpretation`), at the confidence it reached — none at all for
/// an intent Amazon Lex V2 INSERTS among the alternatives rather than scores.
fn alternative(name: String, score: Option<f64>) -> Interpretation {
    Interpretation {
        nlu_confidence: score.map(|score| ConfidenceScore { score }),
        sentiment_response: None,
        intent: Some(Intent {
            name,
            // An alternative is an intent the utterance MIGHT have satisfied: no
            // dialog is on it, so nothing is filled or being elicited for it and
            // the map it reports is empty.
            slots: Some(HashMap::new()),
            state: None,
            confirmation_state: None,
        }),
        interpretation_source: Some(INTERPRETATION_SOURCE.to_string()),
    }
}

/// What one turn made of the utterance: everything it leaves on the session,
/// and the entry only the RESPONSE to a recognition carries.
#[derive(Debug, Clone)]
pub struct TurnPlan {
    /// The intent the conversation is ON after the turn, with the slots filled
    /// so far and the state the dialog reached — what the session keeps, and so
    /// what a later read of it reports.
    pub intent: Intent,
    /// What the bot does next.
    pub dialog_action: DialogAction,
    /// The messages this turn sends the user — a slot's prompt, or the intent's
    /// closing response. Empty when the bot has nothing authored to say.
    pub messages: Vec<Message>,
    /// What the RECOGNITION made of the utterance: the intents it scored that
    /// might satisfy it, "ordered by the confidence score" (`Interpretation`),
    /// the turn's own first. This is what the session holds, so it is also what
    /// a later `GetSession` reports.
    pub interpretations: Vec<Interpretation>,
    /// The locale's fallback intent, which Amazon Lex V2 INSERTS among the
    /// alternative intents of the response it answers a recognition with
    /// (`Interpretation$nluConfidence`: "determines the threshold where Amazon
    /// Lex V2 will insert the `AMAZON.FallbackIntent` … when returning
    /// alternative intents in a response") — so it belongs to the response and
    /// not to the session's own interpretations. `None` for a turn that is
    /// already ON the fallback intent, which reports it as its own
    /// interpretation.
    pub inserted_fallback: Option<Interpretation>,
    /// How far the bot has got asking for the slot this turn elicits, or `None`
    /// for a turn that elicits none: what bounds the asks a prompt may make
    /// ([`SlotElicitation`]).
    pub elicitation: Option<SlotElicitation>,
    /// The question the conversation was waiting on when this turn opened: what
    /// says, beside [`TurnPlan::elicitation`], whether this turn ANSWERED that
    /// question or was asked it again.
    pub asked: Option<SlotElicitation>,
    /// The contexts this turn ACTIVATES: the output contexts of the intent it
    /// fulfilled, which are "activated when an intent is fulfilled"
    /// (`OutputContext`) and gate the intents a following turn may match
    /// ([`ModelIntent::eligible_in`]). Empty for a turn that fulfilled no intent
    /// or whose intent declares none.
    pub activated_contexts: Vec<ActiveContext>,
    /// Did this turn ACTIVATE its intent — is the conversation on an intent it
    /// was not already on? That is the step an intent's own
    /// `initialResponseSetting` configures, the one taken "when the intent is
    /// activated" ([`ModelIntent::initial_response_code_hook`]).
    pub opened_intent: bool,
}

/// The interpretations a RECOGNITION answers with: the ones it produced, plus
/// the entry Amazon Lex V2 inserts among the alternative intents of a response.
///
/// An intent the utterance scored against is already reported, with the score it
/// reached, so it is not reported a second time.
pub fn with_inserted(
    mut interpretations: Vec<Interpretation>,
    inserted: Option<Interpretation>,
) -> Vec<Interpretation> {
    let Some(inserted) = inserted else {
        return interpretations;
    };
    let named = |entry: &Interpretation| {
        entry
            .intent
            .as_ref()
            .zip(inserted.intent.as_ref())
            .is_some_and(|(held, fallback)| held.name == fallback.name)
    };
    if !interpretations.iter().any(named) && interpretations.len() < MAX_INTERPRETATIONS {
        interpretations.push(inserted);
    }
    interpretations
}

/// Interpret `text` against `model` for a conversation in `state`.
///
/// `elicited` is how far the bot has got asking for the slot the conversation is
/// waiting on ([`SlotElicitation`]), which is what bounds the asks its prompt
/// may make.
///
/// `sentiment` is "the sentiment expressed in an utterance"
/// (`Interpretation$sentimentResponse`), detected for this one where the alias
/// the turn was addressed to has Amazon Lex V2 detect it
/// ([`crate::state::sentiment`]) and `None` where it has not: it is a reading of
/// the WORDS, not of an intent, so every interpretation of the utterance carries
/// the one reading and a turn whose alias detects none carries it nowhere.
pub fn interpret(
    model: &BotLocaleModel,
    text: &str,
    state: &SessionState,
    elicited: Option<&SlotElicitation>,
    sentiment: Option<&SentimentResponse>,
) -> TurnPlan {
    let mut plan = plan_turn(model, text, state, elicited);
    // The question the conversation was waiting on when this turn opened, which
    // is what the turn either answered or was asked again.
    plan.asked = elicited.cloned();
    // The intent this turn ACTIVATED, if it activated one: the conversation was
    // on another intent, or on none at all, before this utterance — or the
    // dialog it held for this one is over, and a turn that starts that intent's
    // dialog again activates it again ([`conducting`]).
    plan.opened_intent =
        conducting(state).map(|intent| intent.name.as_str()) != Some(plan.intent.name.as_str());
    if let Some(sentiment) = sentiment {
        for interpretation in &mut plan.interpretations {
            interpretation.sentiment_response = Some(sentiment.clone());
        }
        if let Some(inserted) = plan.inserted_fallback.as_mut() {
            inserted.sentiment_response = Some(sentiment.clone());
        }
    }
    plan
}

/// The contexts a turn ACTIVATES, read off the intent it ended on.
///
/// An `OutputContext` "describes a session context that is activated when an
/// intent is FULFILLED", so an intent the dialog left in any other state
/// activates nothing: a dialog still in progress, one waiting for its caller to
/// fulfil the intent, and one that failed have not fulfilled it.
fn activated_contexts(model: &BotLocaleModel, intent: &Intent) -> Vec<ActiveContext> {
    if intent.state.as_deref() != Some(INTENT_STATE_FULFILLED) {
        return Vec::new();
    }
    model
        .intent(&intent.name)
        .map(|authored| authored.output_contexts.clone())
        .unwrap_or_default()
}

/// The turn itself, before the sentiment of the utterance is stamped onto what
/// it made of it.
fn plan_turn(
    model: &BotLocaleModel,
    text: &str,
    state: &SessionState,
    elicited: Option<&SlotElicitation>,
) -> TurnPlan {
    let said = tokens(text);

    // The contexts the conversation holds, which is what decides which intents
    // are ELIGIBLE at all: "use a context to indicate to Amazon Lex V2 intents
    // that should be used as follow-up intents … only intents that have
    // [it] configured as a trigger are considered for follow up"
    // (`ActiveContext`).
    let active: Vec<&str> = state
        .active_contexts
        .iter()
        .flatten()
        .map(|context| context.name.as_str())
        .collect();

    // Every intent of the locale an utterance CAN be matched against, scored
    // against this one, best first — within the work one turn may spend on the
    // scan. An intent that declares no sample utterance is left out: there is
    // nothing to match it on, which is why the fallback intent the control plane
    // adds to a locale is not scored but inserted by the threshold rule below.
    //
    // An intent that scored 0.00 STAYS: "ranges between 0.00 and 1.00"
    // (`ConfidenceScore$score`), so nought is a score the bot's intent earned
    // and reporting it is what tells a fallback the threshold caused from a bot
    // that matches nothing at all.
    //
    // An intent GATED by a context the session does not hold is not scored at
    // all: "a context that must be active for an intent to be selected by
    // Amazon Lex" (`InputContext`), so the utterance is not matched against it
    // and it is not among the intents that might have satisfied the utterance
    // either.
    let mut budget = MAX_MATCH_WORK;
    let mut scored: Vec<(&ModelIntent, Matched)> = model
        .intents
        .iter()
        .filter(|intent| !intent.sample_utterances.is_empty())
        .filter(|intent| intent.eligible_in(&active))
        .map(|intent| (intent, best_match(intent, &said, &mut budget)))
        .collect();
    scored.sort_by(|(left, left_match), (right, right_match)| {
        right_match
            .score
            .total_cmp(&left_match.score)
            .then_with(|| left.name.cmp(&right.name))
    });
    // "The specified confidence threshold for inserting the
    // AMAZON.FallbackIntent": a best match below the locale's own threshold is
    // not a match at all, and neither is one that matched nothing of the
    // utterance, however low the threshold is set.
    //
    // A turn that ANSWERS the slot the conversation is waiting on is not a
    // recognition at all: while a slot is being elicited the input is read as
    // that slot's own value first, so words that name a value the slot's type
    // declares are that slot's value and the conversation stays on the intent
    // whose slot it is, whatever intent those words might also match
    // ([`answers_elicited_slot`]).
    let recognized = if answers_elicited_slot(model, state, text) {
        None
    } else {
        scored.first().filter(|(_, matched)| {
            matched.score > 0.0 && matched.score >= model.nlu_intent_confidence_threshold
        })
    };

    // The intent of this turn: the one the utterance recognised, else the one
    // the conversation is already on (an answer to a slot elicitation names no
    // intent of its own), else the fallback intent.
    //
    // A dialog that is no longer being CONDUCTED is over, so the conversation is
    // not "on" its intent any more ([`conducting`]): an utterance that follows it
    // is not an answer to a prompt that intent is no longer asking but the
    // opening of a turn of its own, and with nothing recognised there is nothing
    // left but the fallback intent — the one Amazon Lex invokes "when it can't
    // determine another intent to invoke".
    let fallback_name = model.fallback_intent_name();
    let (name, captures) = match recognized {
        Some((intent, matched)) => (intent.name.clone(), matched.captures.clone()),
        None => (
            conducting(state).map_or_else(|| fallback_name.clone(), |intent| intent.name.clone()),
            Vec::new(),
        ),
    };
    // Did this utterance RESTATE one of the intent's own sample utterances —
    // was it that utterance said again, which the pattern accounted for in full?
    // Such a turn states the intent afresh, so what it says for the intent's
    // slots is what its own pattern captured and it answers no question the
    // dialog was waiting on.
    let restated = recognized.is_some_and(|(_, matched)| matched.score >= FULL_MATCH);

    // What the conversation holds for the intent this turn is on, which is
    // nothing at all where this turn OPENED it — the dialog of an intent whose
    // own is over starts again from nothing.
    let continued = conducting(state).filter(|intent| intent.name == name);

    // The slots the conversation has already filled for this intent survive the
    // turn; a turn that moved to another intent starts from none. They are read
    // as the slots of the intent the locale declares ([`declared_slots`]), since
    // a caller supplies a slot map of its own alongside the utterance and names
    // a slot as the bot author wrote it: a value carried under another spelling
    // of a declared slot is that slot's value for this turn too, so the dialog
    // does not go on eliciting a slot the conversation already filled.
    let authored = model.intent(&name);
    let carried: HashMap<String, Slot> = continued
        .and_then(|intent| intent.slots.clone())
        .unwrap_or_default();
    let mut slots: HashMap<String, Slot> = match authored {
        Some(authored) => declared_slots(authored, &carried),
        None => carried,
    };

    if let Some(authored) = authored {
        // Rule 2, from the utterance's own shape: the words a sample utterance
        // put in the slot's position.
        for (slot_name, words) in &captures {
            if let Some(slot) = authored.slot(slot_name) {
                capture_into(&mut slots, slot, words);
            }
        }
        // Rule 2, from the dialog: an utterance the conversation went ON with is
        // the answer to the slot the previous turn asked for, so the whole of it
        // is what the user said for that slot. A turn that RESTATED one of the
        // intent's own sample utterances is that utterance being said again, and
        // what it says for the intent's slots is what its own pattern captured,
        // so it answers no open prompt; a turn that moved to another intent is
        // not answering this one's prompt either, and a slot the pattern filled
        // is not being asked about any more.
        if continued.is_some() && !restated {
            if let Some(slot) = eliciting(state).and_then(|slot| authored.slot(&slot)) {
                if !has_value(&slots, &slot.name) {
                    capture_into(&mut slots, slot, text);
                }
            }
        }
    }

    // Rule 3, first: the asks one slot's prompt may make are BOUNDED.
    // `PromptSpecification$maxRetries` is "the maximum number of times the bot
    // tries to elicit a response from the user using this prompt", so a prompt
    // that has been sent the initial time and re-sent that many times has asked
    // all it may. With the slot still unfilled the dialog cannot go on, and the
    // intent FAILS rather than the bot asking again.
    //
    // What ends the turn then depends on what the bot authored for a capture that
    // failed (`SlotCaptureSetting$failureResponse`): with such a response the bot
    // has its own last word, so the turn ends on the failed intent and sends it;
    // with none, the bot has nothing to say for the failure and the turn falls to
    // the locale's fallback intent, the one Amazon Lex invokes "when it can't
    // determine another intent to invoke" ([`failed_dialog`]).
    if let Some((authored, spent)) = authored.zip(
        authored
            .and_then(|authored| next_unfilled(authored, &slots))
            .filter(|slot| {
                SlotElicitation::asks_for(elicited, &name, Some(&slot.name)) >= slot.asks_allowed()
            }),
    ) {
        let failed = active_intent(Intent {
            name: name.clone(),
            slots: Some(declared_slots(authored, &slots)),
            state: Some(INTENT_STATE_FAILED.to_string()),
            confirmation_state: continued.and_then(|intent| intent.confirmation_state.clone()),
        });
        return failed_dialog(model, failed, spent, &scored);
    }

    // Rule 3: the dialog step this turn ends on, decided over the slots it
    // leaves filled — the same decision a turn re-opened by a delegating code
    // hook is settled by ([`decide_step`]).
    let decided = decide_step(
        authored,
        &name,
        &slots,
        continued.and_then(|intent| intent.confirmation_state.clone()),
        continued.and_then(|intent| intent.state.clone()),
        state,
        elicited,
        // The answer to the intent's own confirmation question, where that is
        // the step the conversation was waiting on.
        confirming(state)
            .then_some(text)
            .filter(|_| continued.is_some() && !restated),
    );
    let (intent_state, dialog_action) = (decided.intent_state, decided.dialog_action);
    // Rule 7: the messages the step sends carry the conversation's own slot
    // values in the references the bot author put in them.
    let messages = rendered(&decided.messages, &slots);
    let elicitation = decided.elicitation;
    let confirmation_state = decided.confirmation_state;

    // Rule 4: the map names every slot the intent declares, each carrying what
    // the conversation has filled for it or nothing at all. An intent the locale
    // does not declare has no slots to name, so the map is the one the session
    // carries for it.
    //
    // The map this turn worked on was already resolved against the intent above
    // and every value it filled was keyed by the slot's own name, so this states
    // the rule the reported map answers to rather than changing that map.
    let slots = match authored {
        Some(authored) => declared_slots(authored, &slots),
        None => slots,
    };

    // "A map of all of the slots for the intent. The name of the slot maps to
    // the value of the slot. If a slot has not been filled, the value is null"
    // (`Intent$slots`): the map is reported on every turn, naming every slot the
    // intent declares, so a client can index it without first testing whether
    // the member is there and can tell a slot that is declared and open from one
    // the intent does not have. `confirmationState` is reported the same way,
    // and both are filled in by [`active_intent`].
    let intent = active_intent(Intent {
        name,
        slots: Some(slots),
        state: intent_state,
        confirmation_state,
    });

    // The fallback intent is one of the alternatives Amazon Lex V2 reports:
    // `Interpretation$nluConfidence` "determines the threshold where Amazon Lex
    // V2 will insert the AMAZON.FallbackIntent … when returning alternative
    // intents in a response", so the locale's own fallback intent is INSERTED
    // into the response rather than scored against the utterance — which is why
    // it carries no confidence, and why it is not part of what the RECOGNITION
    // made of the utterance and a later read of the session reports. A turn that
    // is already ON the fallback reports it as its own interpretation, so there
    // is nothing to insert beside it.
    let inserted_fallback = (intent.name != fallback_name).then(|| alternative(fallback_name, None));

    // What the recognition made of the utterance: its own interpretation first,
    // then the other intents it scored, best first. The room the inserted entry
    // needs is left for it, so the response it joins still holds no more than
    // the modelled list does.
    let mut interpretations = vec![Interpretation {
        nlu_confidence: recognized.map(|(_, matched)| ConfidenceScore {
            score: matched.score,
        }),
        sentiment_response: None,
        intent: Some(intent.clone()),
        interpretation_source: Some(INTERPRETATION_SOURCE.to_string()),
    }];
    let room = MAX_INTERPRETATIONS - 1 - usize::from(inserted_fallback.is_some());
    for (candidate, matched) in scored
        .iter()
        .filter(|(candidate, _)| candidate.name != intent.name)
        .take(room)
    {
        interpretations.push(alternative(candidate.name.clone(), Some(matched.score)));
    }

    TurnPlan {
        activated_contexts: activated_contexts(model, &intent),
        // Set by [`interpret`], which is where the dialog state the turn was
        // interpreted against and the intent it reached are both in hand.
        opened_intent: false,
        intent,
        dialog_action,
        messages,
        interpretations,
        inserted_fallback,
        elicitation,
        // Set by [`interpret`], where the question the conversation was waiting
        // on is in hand.
        asked: None,
    }
}

/// Does this input ANSWER the slot the conversation is waiting on?
///
/// While a slot is being elicited the input is read as that slot's own value
/// first: words that are a value of the slot's own TYPE are the answer to the
/// prompt, so the conversation stays on the intent whose slot it is rather than
/// being matched against the locale's intents again
/// ([`crate::state::bot_model::ModelSlot::reads_as_its_own_value`]).
///
/// A dialog that is no longer being conducted is asking for nothing, so nothing
/// answers it ([`conducting`]).
fn answers_elicited_slot(model: &BotLocaleModel, state: &SessionState, text: &str) -> bool {
    let Some(intent) = conducting(state).and_then(|intent| model.intent(&intent.name)) else {
        return false;
    };
    let Some(slot) = eliciting(state).and_then(|slot| intent.slot(&slot)) else {
        return false;
    };
    slot.reads_as_its_own_value(text)
}

/// The slot a turn asks for next: the first required slot of `authored` the
/// conversation has no value for, in the order the intent elicits them
/// (`slotPriorities`, which [`crate::state::bot_model`] read the order off).
fn next_unfilled<'a>(
    authored: &'a ModelIntent,
    slots: &HashMap<String, Slot>,
) -> Option<&'a ModelSlot> {
    authored
        .slots
        .iter()
        .find(|slot| slot.required && !has_value(slots, &slot.name))
}

/// The step one turn of a dialog ends on, and everything the turn reports about
/// it.
#[derive(Debug, Clone)]
pub struct DecidedStep {
    /// The state the intent is in once this step is taken (`Intent$state`).
    pub intent_state: Option<String>,
    /// What the dialog has recorded of the intent's confirmation
    /// (`Intent$confirmationState`).
    pub confirmation_state: Option<String>,
    /// What the bot does next (`SessionState$dialogAction`).
    pub dialog_action: DialogAction,
    /// The messages the step sends: a prompt, a confirmation question, a
    /// declination or the intent's closing response.
    pub messages: Vec<Message>,
    /// How far the bot has got asking the question this step asks, or `None` for
    /// a step that asks none.
    pub elicitation: Option<SlotElicitation>,
}

/// The step a dialog takes next, read off the intent the turn is on and the
/// slots it has filled — the ONE place the ordering of the bot's steps lives.
///
/// The order is the bot's own: while a required slot has no value the dialog
/// elicits it; once they all have one the intent's `intentConfirmationSetting`
/// asks the user to confirm the intent ("provides a prompt for making sure that
/// the user is ready for the intent to be fulfilled"); and only a confirmed — or
/// unconfirmed, for an intent that asks nothing — intent reaches its fulfilment.
///
/// `answer` is the utterance, where this turn ANSWERED the question the dialog
/// was waiting on; `elicited` is how far that question had already been asked,
/// which is what bounds its retries. `carried_state` is the state the session
/// holds for an intent the locale does not declare, the one case this decision
/// cannot be made from the bot.
#[allow(clippy::too_many_arguments)]
fn decide_step(
    authored: Option<&ModelIntent>,
    name: &str,
    slots: &HashMap<String, Slot>,
    held_confirmation: Option<String>,
    carried_state: Option<String>,
    seed: &SessionState,
    elicited: Option<&SlotElicitation>,
    answer: Option<&str>,
) -> DecidedStep {
    // An intent the locale does not declare — a name a caller put in the session
    // itself — has no step authored anywhere: this turn elicits nothing, the
    // dialog closes, and the state the session carries for it stands, except for
    // one the dialog already ENDED in, since a later utterance is a turn of its
    // own and not the one that ended it. With nothing carried, there is nothing
    // left to elicit for it either.
    let Some(authored) = authored else {
        return DecidedStep {
            intent_state: carried_state
                .filter(|state| !ended_dialog(state))
                .or_else(|| Some(INTENT_STATE_READY_FOR_FULFILLMENT.to_string())),
            confirmation_state: held_confirmation,
            dialog_action: close(),
            messages: Vec::new(),
            elicitation: None,
        };
    };

    // The slot the dialog asks for next, with one more ask counted for it so the
    // bound on its prompt can be applied to the next turn's answer.
    if let Some(unfilled) = next_unfilled(authored, slots) {
        return DecidedStep {
            intent_state: Some(INTENT_STATE_IN_PROGRESS.to_string()),
            confirmation_state: held_confirmation,
            dialog_action: elicit_slot(&unfilled.name, seed),
            messages: unfilled.prompt_messages.clone(),
            elicitation: Some(SlotElicitation {
                intent: name.to_string(),
                slot: Some(unfilled.name.clone()),
                asks: SlotElicitation::asks_for(elicited, name, Some(&unfilled.name)) + 1,
            }),
        };
    }

    // Every required slot has a value, so the intent's own CONFIRMATION is due
    // before its fulfilment. `ConfirmationState` is "Confirmed, Denied, or None
    // if the confirmation stage has not yet been reached" (`Intent`), so the
    // dialog asks the question while it holds neither answer.
    let Some(confirmation) = authored.confirmation_step() else {
        return fulfilment_step(authored, held_confirmation);
    };
    match held_confirmation.as_deref() {
        Some(CONFIRMATION_STATE_CONFIRMED) => {
            return fulfilment_step(
                authored,
                Some(CONFIRMATION_STATE_CONFIRMED.to_string()),
            )
        }
        // A declined intent is not fulfilled: the declination response that
        // acknowledges "that the intent was canceled" is the bot's last word on
        // the dialog that asked.
        Some(CONFIRMATION_STATE_DENIED) => {
            return DecidedStep {
                intent_state: Some(INTENT_STATE_FAILED.to_string()),
                confirmation_state: Some(CONFIRMATION_STATE_DENIED.to_string()),
                dialog_action: close(),
                messages: confirmation.declination_messages.clone(),
                elicitation: None,
            }
        }
        _ => {}
    }
    match answer.and_then(confirmation_answer) {
        // "Confirmed": the user is ready for the intent to be fulfilled, so the
        // dialog goes on to its fulfilment.
        Some(ConfirmationAnswer::Confirmed) => {
            fulfilment_step(authored, Some(CONFIRMATION_STATE_CONFIRMED.to_string()))
        }
        // "Denied": the declination response acknowledges "that the intent was
        // canceled", and the dialog ends there rather than being fulfilled.
        Some(ConfirmationAnswer::Denied) => DecidedStep {
            intent_state: Some(INTENT_STATE_FAILED.to_string()),
            confirmation_state: Some(CONFIRMATION_STATE_DENIED.to_string()),
            dialog_action: close(),
            messages: confirmation.declination_messages.clone(),
            elicitation: None,
        },
        None => {
            let asked = SlotElicitation::asks_for(elicited, name, None);
            // The question is asked again for an answer that is neither — but
            // only while its own `maxRetries` allows another ask. A question that
            // has been asked all it may ends the dialog with the response the bot
            // authored for a confirmation that failed.
            if answer.is_some() && asked >= confirmation.asks_allowed() {
                return DecidedStep {
                    intent_state: Some(INTENT_STATE_FAILED.to_string()),
                    confirmation_state: Some(CONFIRMATION_STATE_NONE.to_string()),
                    dialog_action: close(),
                    messages: confirmation.failure_messages.clone(),
                    elicitation: None,
                };
            }
            DecidedStep {
                intent_state: Some(INTENT_STATE_IN_PROGRESS.to_string()),
                confirmation_state: Some(CONFIRMATION_STATE_NONE.to_string()),
                dialog_action: confirm_intent(),
                messages: confirmation.prompt_messages.clone(),
                elicitation: Some(SlotElicitation {
                    intent: name.to_string(),
                    slot: None,
                    asks: asked + 1,
                }),
            }
        }
    }
}

/// The FULFILMENT step: nothing is left to ask, so the dialog closes on the
/// intent's own closing response.
///
/// The bot has COMPLETED the intent where it has a closing response to convey
/// that it has and no fulfilment code hook to hand the intent to, and is ready
/// for the client to fulfil it in every other case. What the intent's
/// `postFulfillmentStatusSpecification` plays for the outcome is applied once the
/// fulfilment itself has run ([`crate::state::code_hook`]), which is where that
/// outcome is known.
fn fulfilment_step(authored: &ModelIntent, confirmation_state: Option<String>) -> DecidedStep {
    let intent_state = if authored.bot_completes_fulfillment() {
        INTENT_STATE_FULFILLED
    } else {
        INTENT_STATE_READY_FOR_FULFILLMENT
    };
    DecidedStep {
        intent_state: Some(intent_state.to_string()),
        confirmation_state,
        dialog_action: close(),
        messages: authored.closing_messages.clone(),
        elicitation: None,
    }
}

/// Is the conversation still ON the intent its dialog state names — is that
/// dialog still being conducted?
///
/// A dialog that CLOSED is over: "`Close`: indicates that there will not be a
/// response from the user" (`DialogAction$type`), so the bot is waiting for
/// nothing, and the two states a dialog ENDS in say the same of the intent
/// ([`ended_dialog`]). What follows one is the opening of a turn of its own: the
/// utterance is matched afresh against the locale's intents, it answers no prompt
/// that intent is no longer asking, and the intent it reaches is ACTIVATED again,
/// whichever intent that is.
fn conducting(state: &SessionState) -> Option<&Intent> {
    let intent = state.intent.as_ref()?;
    if intent.state.as_deref().is_some_and(ended_dialog) {
        return None;
    }
    let closed = state
        .dialog_action
        .as_ref()
        .is_some_and(|action| action.r#type == DIALOG_ACTION_CLOSE);
    (!closed).then_some(intent)
}

/// Has a dialog that reached this state ENDED? "The bot has completed
/// fulfillment of the intent" and "the bot failed to fulfill the intent"
/// (`Intent$state`) are both the end of one dialog, so a later utterance is a
/// turn of its own rather than the turn that ended it.
pub(crate) fn ended_dialog(intent_state: &str) -> bool {
    intent_state == INTENT_STATE_FULFILLED || intent_state == INTENT_STATE_FAILED
}

/// RE-DECIDE the step of a turn whose code hook handed the next one back to
/// Amazon Lex V2 — "`Delegate`: the next action is determined by Amazon Lex V2"
/// (`DialogAction$type`).
///
/// The utterance is not interpreted again: what the function answered is the
/// dialog state the turn now stands in, so the step is decided over the intent
/// and the slots that state holds, exactly as [`decide_step`] decides the step of
/// a turn the engine planned alone. A state naming no intent proposes no step,
/// since there is no dialog to continue.
pub fn delegated_step(
    model: &BotLocaleModel,
    state: &SessionState,
    elicited: Option<&SlotElicitation>,
) -> Option<DecidedStep> {
    let intent = state.intent.as_ref()?;
    // A function that ENDED the dialog delegated nothing: "the bot has completed
    // fulfillment of the intent" and "the bot failed to fulfill the intent"
    // (`Intent$state`) are both the end of it, so there is no next step for the
    // engine to decide and what the function left stands.
    if intent.state.as_deref().is_some_and(ended_dialog) {
        return None;
    }
    let authored = model.intent(&intent.name);
    let slots = intent.slots.clone().unwrap_or_default();
    let slots = match authored {
        Some(authored) => declared_slots(authored, &slots),
        None => slots,
    };
    Some(decide_step(
        authored,
        &intent.name,
        &slots,
        intent.confirmation_state.clone(),
        intent.state.clone(),
        state,
        elicited,
        // The function's answer is not an utterance, so it answers no question
        // the dialog was waiting on.
        None,
    ))
    .map(|decided| DecidedStep {
        // Rule 7: the step's messages carry the dialog's own slot values,
        // whichever decision reached them.
        messages: rendered(&decided.messages, &slots),
        ..decided
    })
}

/// Is the conversation waiting for an answer to the intent's confirmation
/// question — is `ConfirmIntent` the step the dialog state is on?
fn confirming(state: &SessionState) -> bool {
    state
        .dialog_action
        .as_ref()
        .is_some_and(|action| action.r#type == DIALOG_ACTION_CONFIRM_INTENT)
}

/// `ConfirmIntent`, the dialog action of a turn that asks the user to confirm
/// the intent: it names no slot, since the question is about the intent itself.
fn confirm_intent() -> DialogAction {
    DialogAction {
        r#type: DIALOG_ACTION_CONFIRM_INTENT.to_string(),
        slot_to_elicit: None,
        slot_elicitation_style: None,
        sub_slot_to_elicit: None,
    }
}

/// CAPTURE what the user said for `slot` into the turn's slot map, under the
/// arity the bot authored for that slot.
///
/// A single-valued slot holds the one value the words resolve to. A slot whose
/// `multipleValuesSetting.allowMultipleValues` is on "may return more than one
/// value in a response": the words are read as the several values they name
/// ([`heard_values`]), each resolved on its own, and they JOIN the values the
/// conversation has already heard for that slot rather than replacing them —
/// `Slot$values` being "a list of one or more values that the user provided for
/// the slot" — up to [`MAX_SLOT_VALUES`] of them.
///
/// Words that resolve to nothing leave the slot exactly as it was, filled or not.
fn capture_into(slots: &mut HashMap<String, Slot>, slot: &ModelSlot, words: &str) {
    if !slot.allow_multiple_values {
        if let Some(value) = resolve_slot_value(slot, words) {
            slots.insert(slot.name.clone(), filled(value));
        }
        return;
    }
    // The values the conversation already holds for the slot, which this turn's
    // join on ([`MAX_SLOT_VALUES`]).
    let mut values: Vec<Value> = value_of(slots, &slot.name)
        .map(scalar_values)
        .unwrap_or_default();
    values.truncate(MAX_SLOT_VALUES);
    let room = MAX_SLOT_VALUES - values.len();

    // The parts of this utterance that are resolved, and so the vocabulary scans
    // it costs, are bounded by the room the slot has left for values: words past
    // the last value it can hold name nothing it could keep.
    let mut heard: Vec<Value> = heard_values(words)
        .iter()
        .take(room)
        .filter_map(|said| resolve_slot_value(slot, said))
        .collect();
    if heard.is_empty() {
        // The words name no value of this slot one by one; they may still name
        // one value together, which is what a slot holding a single value heard
        // for it reports.
        heard.extend(resolve_slot_value(slot, words));
    }
    if heard.is_empty() {
        return;
    }
    // The slot's OWN value is what the user said for the slot: the one value
    // where the words named one, and the words themselves where they named
    // several, since no single value of the slot is what was said then.
    let own = match heard.as_slice() {
        [only] => only.clone(),
        _ => as_said(words),
    };
    for value in heard {
        if values.len() >= MAX_SLOT_VALUES {
            break;
        }
        if !values
            .iter()
            .any(|held| held.interpreted_value == value.interpreted_value)
        {
            values.push(value);
        }
    }
    slots.insert(slot.name.clone(), filled_list(own, values));
}

/// The most values ONE multi-valued slot of a conversation holds.
///
/// A resource bound, not a modelled quota: the values of such a slot accumulate
/// over the turns of a conversation and every value is words a caller chose, so
/// without a cap one client can grow a single session until the emulator runs out
/// of memory — the same reason [`crate::state::MAX_ATTRIBUTE_BYTES`] bounds the
/// attributes a conversation accumulates. It bounds what ONE turn costs too: the
/// parts of an utterance a multi-valued slot resolves, each of them a scan of the
/// slot type's vocabulary, are only ever the values the slot still has room for.
/// Values past the cap are not kept, which leaves the slot holding the ones the
/// conversation heard first.
pub const MAX_SLOT_VALUES: usize = 100;

/// The value a slot holds for words that resolve to no declared value of it: what
/// the user said, standing as its own interpretation.
///
/// It is what the slot's own value is for a multi-valued slot, whose words name
/// several values and so resolve to no single one of them ([`capture_into`]).
fn as_said(words: &str) -> Value {
    Value {
        original_value: Some(words.to_string()),
        interpreted_value: words.to_string(),
        resolved_values: None,
    }
}

/// The several values one utterance names for a multi-valued slot.
///
/// A user naming more than one value for a slot says them as a list — "the user
/// can specify multiple values for a slot" — so the words are divided where a
/// list divides them: at a comma and at the conjunction that joins the last two.
/// A part that is empty names nothing and is left out.
fn heard_values(words: &str) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    for part in words.split(',') {
        let mut said: Vec<&str> = Vec::new();
        for word in part.split_whitespace() {
            if word.eq_ignore_ascii_case(VALUE_CONJUNCTION) {
                values.push(said.join(" "));
                said.clear();
                continue;
            }
            said.push(word);
        }
        values.push(said.join(" "));
    }
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

/// The word that joins the last two values a user names for a multi-valued slot
/// ("olives and mushrooms"), which divides them as a comma does
/// ([`heard_values`]).
const VALUE_CONJUNCTION: &str = "and";

/// The values a slot holds, one per `Scalar` entry: the entries of a `List`
/// slot, or the one value of a slot holding a single one.
fn scalar_values(slot: &Slot) -> Vec<Value> {
    if let Some(values) = slot.values.as_ref() {
        return values
            .iter()
            .filter_map(|entry| entry.value.clone())
            .collect();
    }
    slot.value.clone().into_iter().collect()
}

/// One slot, held under the ARITY the bot authored for it.
///
/// A single-valued slot holds the ONE value it was given: "when false, the slot
/// returns only a single value" (`MultipleValuesSetting$allowMultipleValues`), so
/// a slot shaped as a list of values keeps the first value of that list and is
/// the single value it may hold, with no shape or list of several beside it. A
/// multi-valued slot holds the values it was given as the list it is, every one
/// of them a value of its own ([`filled_list`]).
pub(crate) fn under_arity(authored: &ModelSlot, slot: Slot) -> Slot {
    let mut values = scalar_values(&slot);
    if authored.allow_multiple_values {
        if values.is_empty() {
            return slot;
        }
        // A slot of a conversation holds no more values than it may
        // ([`MAX_SLOT_VALUES`]), whoever wrote them.
        values.truncate(MAX_SLOT_VALUES);
        // The slot's own value is the one the reply gave it, where it gave one at
        // all; else the first of the values it holds.
        let own = slot
            .value
            .clone()
            .or_else(|| values.first().cloned())
            .unwrap_or_default();
        return filled_list(own, values);
    }
    match values.into_iter().next() {
        Some(value) => Slot {
            value: Some(value),
            shape: None,
            values: None,
            sub_slots: slot.sub_slots,
        },
        // A slot whose value is a composite's sub slots holds no value of its
        // own to keep, so it stands as it was given.
        None => slot,
    }
}

/// The score a sample utterance reaches when the words ARE that utterance: the
/// top of the modelled range, "ranges between 0.00 and 1.00"
/// (`ConfidenceScore$score`).
const FULL_MATCH: f64 = 1.0;

/// The turn a SPENT elicitation leaves: the dialog the bot could not carry ends
/// here, with its intent `Failed` and nothing left to elicit.
///
/// `failed` is the intent whose slot could not be elicited, with the slots the
/// dialog did fill and the state it ended in; `spent` is that slot. What the turn
/// is then answered with is what the bot authored for a capture that failed:
///
/// * with a `failureResponse` on the slot, the bot has its own last word for this
///   dialog: the turn ends on the failed intent and sends that response, and the
///   conversation is left holding the dialog that failed;
/// * with none, nothing is authored to end on, so the turn falls to the locale's
///   fallback intent — the intent Amazon Lex invokes "when it can't determine
///   another intent to invoke" — which takes the turn with its own closing
///   response and is the intent the conversation is then on.
///
/// Either way the utterance is INTERPRETED as the intent it was answering, in the
/// state that dialog ended in, so that is the turn's own first interpretation.
fn failed_dialog(
    model: &BotLocaleModel,
    failed: Intent,
    spent: &ModelSlot,
    scored: &[(&ModelIntent, Matched)],
) -> TurnPlan {
    let fallback_name = model.fallback_intent_name();
    let authored_fallback = model.fallback_intent();
    let takes_the_turn = spent.failure_messages.is_empty();

    // What the recognition made of the utterance: the intent it was answering,
    // in the state that dialog ended in, then the other intents the utterance
    // scored against. The room the inserted entry needs is left for it, so the
    // response it joins still holds no more than the modelled list does.
    let mut interpretations = vec![Interpretation {
        // The answer was not matched against the intent's sample utterances —
        // it was the answer to a slot prompt — so it reached no confidence of
        // its own.
        nlu_confidence: None,
        sentiment_response: None,
        intent: Some(failed.clone()),
        interpretation_source: Some(INTERPRETATION_SOURCE.to_string()),
    }];
    let room = MAX_INTERPRETATIONS - 2;
    for (candidate, matched) in scored
        .iter()
        .filter(|(candidate, _)| candidate.name != fallback_name && candidate.name != failed.name)
        .take(room)
    {
        interpretations.push(alternative(candidate.name.clone(), Some(matched.score)));
    }

    let (intent, messages) = if takes_the_turn {
        (
            active_intent(Intent {
                name: fallback_name.clone(),
                slots: Some(
                    authored_fallback
                        .map(|authored| declared_slots(authored, &HashMap::new()))
                        .unwrap_or_default(),
                ),
                // The intent that took the turn is in the same state any intent
                // with nothing left to elicit reaches: completed by the bot
                // where it has a closing response of its own and no fulfilment
                // code hook, and the caller's to fulfil otherwise.
                state: Some(
                    match authored_fallback {
                        Some(authored) if authored.bot_completes_fulfillment() => {
                            INTENT_STATE_FULFILLED
                        }
                        _ => INTENT_STATE_READY_FOR_FULFILLMENT,
                    }
                    .to_string(),
                ),
                confirmation_state: None,
            }),
            // The intent that took the turn starts from no slots of its own, so
            // its closing response has no value of this conversation's to carry
            // and is sent as the author wrote it (rule 7).
            authored_fallback
                .map(|authored| authored.closing_messages.clone())
                .unwrap_or_default(),
        )
    } else {
        let filled = failed.slots.clone().unwrap_or_default();
        let messages = rendered(&spent.failure_messages, &filled);
        (failed, messages)
    };

    TurnPlan {
        activated_contexts: activated_contexts(model, &intent),
        // See [`interpret`].
        opened_intent: false,
        intent,
        // Nothing is being elicited any more: the dialog this turn ends is
        // closed, whatever the bot had been asking for.
        dialog_action: close(),
        messages,
        interpretations,
        // The fallback intent is INSERTED among the alternatives of the response
        // this turn is answered with, as it is for every turn whose own
        // interpretation is not the fallback.
        inserted_fallback: Some(alternative(fallback_name, None)),
        // The elicitation is over, so the next turn of this conversation starts
        // its own count.
        elicitation: None,
        // See [`interpret`].
        asked: None,
    }
}

/// The slot map an intent reports: one entry per slot the intent DECLARES,
/// carrying the value the conversation has filled for it, and an unfilled slot
/// ([`unfilled`]) for every slot it has none for.
///
/// "A map of all of the slots for the intent. The name of the slot maps to the
/// value of the slot. If a slot has not been filled, the value is null"
/// (`Intent$slots`) — so the map is keyed by the intent's own slots whatever the
/// dialog reached, and an intent that declares none reports an empty map. A name
/// the intent does not declare is not a slot of it, so a stray entry a caller
/// put in the session is not reported back.
///
/// Which entry of `filled` is a declared slot's value is the question
/// [`ModelIntent::slot`] answers — a slot is named "as a bot author writes it in
/// prose", without regard to case — so an entry whose key is another spelling of
/// a declared slot is that slot's value here, and is reported under the spelling
/// the bot declares ([`value_of`]).
pub(crate) fn declared_slots(
    authored: &ModelIntent,
    filled: &HashMap<String, Slot>,
) -> HashMap<String, Slot> {
    authored
        .slots
        .iter()
        .map(|slot| {
            // Keyed by the slot's OWN name, which is what this dialog writes
            // whichever spelling the caller that seeded it wrote.
            let value = value_of(filled, &slot.name).cloned().unwrap_or_else(unfilled);
            (slot.name.clone(), value)
        })
        .collect()
}

/// The value a slot map holds for the slot `name` declares, looked up the way a
/// slot of an intent is named anywhere else in this bot ([`ModelIntent::slot`]):
/// the entries keyed exactly or differing only in case.
///
/// A map may be keyed by more than one spelling of the same slot, and which value
/// a slot then holds may not depend on how that map happens to be iterated. What
/// it holds is a value the caller FILLED for it: an entry carrying none says
/// nothing about the slot — "if a slot has not been filled, the value is null"
/// ([`is_unfilled`]) — so it does not hide a value another spelling carried.
/// Among the entries that do carry one, the slot's own spelling wins, and the
/// rest are settled by name order.
fn value_of<'a>(slots: &'a HashMap<String, Slot>, name: &str) -> Option<&'a Slot> {
    slots
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .min_by(|(left, left_value), (right, right_value)| {
            let preferred = |key: &String, value: &Slot| (is_unfilled(value), key.as_str() != name);
            preferred(left, left_value)
                .cmp(&preferred(right, right_value))
                .then_with(|| left.cmp(right))
        })
        .map(|(_, value)| value)
}

/// A slot the intent declares and the conversation has no value for: the entry
/// whose wire form is the documented `null` (`Intent$slots`), which is what a
/// slot holding nothing at all serializes as.
fn unfilled() -> Slot {
    Slot::default()
}

/// `ElicitSlot` for `slot`, carrying the elicitation settings the dialog state
/// holds FOR THAT SLOT.
///
/// The step is the bot's own decision, but two members of a dialog action are not
/// a decision about the next step: `slotElicitationStyle` "configures the slot to
/// use spell-by-letter or spell-by-word style" and `subSlotToElicit` names "the
/// constituent sub slot of the composite slot specified in slotToElicit" — both
/// say HOW the slot named by `slotToElicit` is elicited. So a turn that goes on
/// eliciting the slot the dialog state already names keeps what that state holds
/// for it, and the elicitation of another slot — which nothing has configured —
/// carries neither.
///
/// Whether the state names THAT slot is decided as a slot of an intent is named
/// anywhere else in this bot ([`ModelIntent::slot`]): without regard to case, so
/// the settings a caller wrote beside another spelling of the same slot are the
/// settings of the slot being elicited. The action reports the name the bot
/// declares, which is what `slot` already is.
fn elicit_slot(slot: &str, state: &SessionState) -> DialogAction {
    let configured = state.dialog_action.as_ref().filter(|held| {
        held.slot_to_elicit
            .as_deref()
            .is_some_and(|named| named.eq_ignore_ascii_case(slot))
    });
    DialogAction {
        r#type: DIALOG_ACTION_ELICIT_SLOT.to_string(),
        slot_to_elicit: Some(slot.to_string()),
        slot_elicitation_style: configured.and_then(|held| held.slot_elicitation_style.clone()),
        sub_slot_to_elicit: configured.and_then(|held| held.sub_slot_to_elicit.clone()),
    }
}

/// `Close`, the dialog action of a turn that elicits nothing further.
fn close() -> DialogAction {
    DialogAction {
        r#type: DIALOG_ACTION_CLOSE.to_string(),
        slot_to_elicit: None,
        slot_elicitation_style: None,
        sub_slot_to_elicit: None,
    }
}

/// The messages the bot sends, with the conversation's own slot values written
/// into them (rule 7).
///
/// A bot author writes a message that refers to a slot of the intent as
/// `{SlotName}` — the same way a sample utterance names the slot whose value is
/// said in that position ([`slot_reference`]) — and what the user is sent is that
/// message with the value the conversation holds for the slot in its place. The
/// value is `Value$interpretedValue`, "the value that Amazon Lex V2 determines
/// for the slot", which is the reading the dialog filled the slot with rather
/// than the words that filled it; a reference to a slot nothing has filled, or to
/// a name the intent does not declare, has no value to put there and is sent as
/// the author wrote it.
///
/// Which entry of the map is the referenced slot's is decided as a slot of an
/// intent is named anywhere else in this bot ([`value_of`]): without regard to
/// case.
///
/// The text of one message is bounded: the authored message is as long as the
/// control plane let the author write it, and a slot value as long as an
/// utterance may be, so the references are filled while the message is within
/// [`MAX_MESSAGE_CHARS`] and left standing beyond it. The TEXT is never cut — a
/// message the bot authored is sent whole, whatever it says.
pub(super) fn rendered(messages: &[Message], slots: &HashMap<String, Slot>) -> Vec<Message> {
    messages
        .iter()
        .map(|message| Message {
            content: message
                .content
                .as_deref()
                .map(|content| with_slot_values(content, slots)),
            content_type: message.content_type.clone(),
            // A response card's own text is sent to the user too — its title and
            // the subtitle under it — so a slot reference in either is filled
            // the same way. A button's text and the value it sends back are the
            // card's own wiring, not a sentence to the user.
            image_response_card: message.image_response_card.as_ref().map(|card| {
                let mut card = card.clone();
                card.title = with_slot_values(&card.title, slots);
                card.subtitle = card
                    .subtitle
                    .as_deref()
                    .map(|subtitle| with_slot_values(subtitle, slots));
                card
            }),
        })
        .collect()
}

/// The longest text [`rendered`] fills slot references in: the modelled
/// `Message$content` is `len 1..1024`, so this is the length of a message the
/// author could have written out in full.
const MAX_MESSAGE_CHARS: usize = 1024;

/// One authored text with the conversation's slot values written into it.
fn with_slot_values(text: &str, slots: &HashMap<String, Slot>) -> String {
    let mut rendered = String::with_capacity(text.len());
    let mut rest = text;
    while rendered.len() < MAX_MESSAGE_CHARS {
        let Some(open) = rest.find('{') else {
            break;
        };
        let Some(close) = rest[open..].find('}').map(|offset| open + offset) else {
            break;
        };
        rendered.push_str(&rest[..open]);
        let name = rest[open + 1..close].trim();
        match value_of(slots, name)
            .and_then(|slot| slot.value.as_ref())
            .map(|value| value.interpreted_value.as_str())
        {
            // The value the conversation holds for the slot the author
            // referenced.
            Some(value) => rendered.push_str(value),
            // Nothing is held for that name, so there is nothing to put in the
            // reference's place and it stands as the author wrote it.
            None => rendered.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    rendered.push_str(rest);
    rendered
}

/// A slot holding one value: "when the value is `Scalar`, it indicates that the
/// `value` field contains a single value" (`Slot$shape`), which is what a slot
/// filled from one answer holds.
fn filled(value: Value) -> Slot {
    Slot {
        value: Some(value),
        shape: Some(SHAPE_SCALAR.to_string()),
        values: None,
        sub_slots: None,
    }
}

/// A slot holding the values heard for a MULTI-VALUED slot: "when the value is
/// `List`, the `values` field contains a list of `Value` objects" (`Slot$shape`),
/// each of them one value the user provided for the slot and so a `Scalar` of its
/// own, with the slot's own value — what the user said for the slot as a whole —
/// beside them.
///
/// A multi-valued slot reports this shape for every number of values it holds,
/// one included: the shape is the ARITY the bot authored for the slot, not a
/// count of what has been heard for it.
fn filled_list(own: Value, values: Vec<Value>) -> Slot {
    Slot {
        value: Some(own),
        shape: Some(SHAPE_LIST.to_string()),
        values: Some(values.into_iter().map(filled).collect()),
        sub_slots: None,
    }
}

/// `Scalar`, from the modelled `Shape` enum (`SHAPE_VALUES`).
pub(crate) const SHAPE_SCALAR: &str = "Scalar";

/// `List`, from the modelled `Shape` enum (`SHAPE_VALUES`): the shape of a slot
/// that may hold more than one value.
pub(crate) const SHAPE_LIST: &str = "List";

/// Does the session hold a value for that slot? A slot the map names without a
/// value is not filled: "if a slot has not been filled, the value is null"
/// (`Intent$slots`).
///
/// Which entries those are is [`is_unfilled`]'s answer, the one the wire form of
/// `Intent$slots` is written from, so a slot this dialog goes on eliciting is
/// exactly a slot the response reports as the documented `null`.
fn has_value(slots: &HashMap<String, Slot>, name: &str) -> bool {
    slots.get(name).is_some_and(|slot| !is_unfilled(slot))
}

/// The slot the conversation is waiting for an answer to: the one the dialog
/// state elicits, which is the member that carries "the name of the slot that
/// should be elicited from the user".
fn eliciting(state: &SessionState) -> Option<String> {
    let action = state.dialog_action.as_ref()?;
    if action.r#type != DIALOG_ACTION_ELICIT_SLOT {
        return None;
    }
    action.slot_to_elicit.clone()
}

/// One word of an utterance: what the user wrote, and the form it is compared
/// in.
#[derive(Debug, Clone)]
pub(super) struct Token {
    /// The word as the user wrote it, with the punctuation around it dropped —
    /// this is what a slot value reports as its `originalValue`.
    said: String,
    /// The same word folded for comparison, since neither case nor the
    /// punctuation around a word changes what was said.
    pub(super) folded: String,
}

/// The words of an utterance, at most [`MAX_UTTERANCE_WORDS`] of them.
pub(super) fn tokens(text: &str) -> Vec<Token> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .take(MAX_UTTERANCE_WORDS)
        .map(|word| Token {
            said: word.to_string(),
            folded: word.to_lowercase(),
        })
        .collect()
}

/// One token of a sample utterance: a word the user has to say, or a reference
/// to a slot of the intent.
#[derive(Debug, Clone)]
enum PatternToken {
    Word(String),
    Slot(String),
}

/// The pattern a sample utterance states: its words, with every slot reference
/// `{SlotName}` standing for the words the user says for that slot.
fn pattern(sample: &str) -> Vec<PatternToken> {
    sample
        .split_whitespace()
        .filter_map(|raw| match slot_reference(raw) {
            Some(name) => Some(PatternToken::Slot(name)),
            None => {
                let word = raw.trim_matches(|c: char| !c.is_alphanumeric());
                (!word.is_empty()).then(|| PatternToken::Word(word.to_lowercase()))
            }
        })
        .collect()
}

/// The slot a sample-utterance token references, as a bot author writes it:
/// "I want a {PizzaSize} pizza" names the intent's `PizzaSize` slot in the
/// position its value is said in.
fn slot_reference(raw: &str) -> Option<String> {
    let open = raw.find('{')?;
    let close = raw.rfind('}')?;
    let name = raw.get(open + 1..close)?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// How well an utterance matched, and what it said for the intent's slots.
#[derive(Debug, Clone, Default)]
struct Matched {
    /// The confidence, between 0.00 and 1.00 as the modelled `ConfidenceScore`
    /// states.
    score: f64,
    /// What the utterance said for each slot a sample utterance referenced, as
    /// (slot name, the words said).
    captures: Vec<(String, String)>,
}

/// The best this intent does on the utterance: the highest-scoring of its sample
/// utterances, with what that one captured.
///
/// `budget` is the work the whole turn has left ([`MAX_MATCH_WORK`]): each
/// sample is charged what it can cost before it is matched, and the scan stops
/// once there is nothing left to spend.
fn best_match(intent: &ModelIntent, said: &[Token], budget: &mut usize) -> Matched {
    let mut best = Matched::default();
    for sample in &intent.sample_utterances {
        let pattern = pattern(sample);
        // What matching this sample can cost at worst: every word of the pattern
        // compared against every word that was said, plus the step of looking at
        // the sample at all.
        let cost = pattern.len().saturating_mul(said.len()).saturating_add(1);
        if cost > *budget {
            break;
        }
        *budget -= cost;
        let matched = match_pattern(&pattern, said);
        if matched.score > best.score {
            best = matched;
        }
    }
    best
}

/// Match one sample utterance against what the user said.
///
/// An utterance the pattern accounts for in full — every word of the pattern
/// said in order, and every word of the utterance either one of those or part of
/// a slot value — is that sample utterance said, and scores 1.00. Anything else
/// scores by how much of the two the words they share account for, so a longer
/// utterance that only brushes past the sample scores low and the locale's
/// confidence threshold decides whether it is a match at all.
fn match_pattern(pattern: &[PatternToken], said: &[Token]) -> Matched {
    if let Some(captures) = spans(pattern, said) {
        return Matched {
            score: 1.0,
            captures,
        };
    }
    Matched {
        score: overlap(pattern, said),
        captures: Vec::new(),
    }
}

/// The words the utterance said for each slot the pattern references, when the
/// pattern accounts for the whole utterance; `None` when it does not.
///
/// A slot's words run from where the slot is referenced to the next word the
/// pattern states — the first time that word is said after at least one word of
/// the slot's own — or to the end of the utterance when the reference is last.
/// Two slots referenced side by side take one word each, there being no word
/// between them to divide them.
fn spans(pattern: &[PatternToken], said: &[Token]) -> Option<Vec<(String, String)>> {
    let mut captures = Vec::new();
    let mut at = 0usize;
    for (index, token) in pattern.iter().enumerate() {
        match token {
            PatternToken::Word(word) => {
                if said.get(at).map(|token| &token.folded) != Some(word) {
                    return None;
                }
                at += 1;
            }
            PatternToken::Slot(name) => {
                let end = match pattern.get(index + 1) {
                    None => said.len(),
                    Some(PatternToken::Slot(_)) => at + 1,
                    Some(PatternToken::Word(next)) => said
                        .iter()
                        .enumerate()
                        .skip(at + 1)
                        .find(|(_, token)| &token.folded == next)
                        .map(|(position, _)| position)?,
                };
                if end > said.len() || end <= at {
                    return None;
                }
                captures.push((
                    name.clone(),
                    said[at..end]
                        .iter()
                        .map(|token| token.said.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                ));
                at = end;
            }
        }
    }
    (at == said.len()).then_some(captures)
}

/// How much of the sample utterance and of what was said the words they share
/// account for: the words the pattern states that were said, in order, over the
/// longer of the two word counts. It is 0.00 when they share nothing and below
/// 1.00 whenever either carries a word the other does not.
fn overlap(pattern: &[PatternToken], said: &[Token]) -> f64 {
    let words: Vec<&String> = pattern
        .iter()
        .filter_map(|token| match token {
            PatternToken::Word(word) => Some(word),
            PatternToken::Slot(_) => None,
        })
        .collect();
    if words.is_empty() || said.is_empty() {
        return 0.0;
    }
    let mut shared = 0usize;
    let mut at = 0usize;
    for word in &words {
        if at >= said.len() {
            break;
        }
        if let Some(position) = said[at..].iter().position(|token| token.folded == **word) {
            shared += 1;
            at += position + 1;
        }
    }
    let longer = words.len().max(said.len());
    // Two decimals, the precision the modelled score is stated to ("ranges
    // between 0.00 and 1.00").
    (shared as f64 / longer as f64 * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    //! Rule 7 over the forms an authored message takes, where the end-to-end
    //! dialog that sends one is driven in `tests/all/intent_confirmation.rs`.

    use super::*;
    use crate::ops::types::ImageResponseCard;

    /// The slot the conversation filled, and one it declares without a value:
    /// "if a slot has not been filled, the value is null" (`Intent$slots`).
    fn conversation() -> HashMap<String, Slot> {
        HashMap::from([
            (
                "RoomKind".to_string(),
                filled(Value {
                    original_value: Some("a suite".to_string()),
                    interpreted_value: "suite".to_string(),
                    resolved_values: Some(vec!["suite".to_string()]),
                }),
            ),
            ("Nights".to_string(), unfilled()),
        ])
    }

    /// One plain-text message, as the control plane hands one over.
    fn plain(content: &str) -> Message {
        Message {
            content: Some(content.to_string()),
            content_type: "PlainText".to_string(),
            image_response_card: None,
        }
    }

    #[test]
    fn a_slot_reference_carries_the_value_the_conversation_holds() {
        // (case, the authored text, the text the user is sent)
        let rows: [(&str, &str, &str); 8] = [
            (
                "a reference to a slot the conversation filled",
                "Shall I book a {RoomKind} room?",
                "Shall I book a suite room?",
            ),
            (
                "a slot named in another case, which is the same slot",
                "Shall I book a {roomkind} room?",
                "Shall I book a suite room?",
            ),
            (
                "the same slot referenced more than once",
                "A {RoomKind} room it is, {RoomKind} for one night.",
                "A suite room it is, suite for one night.",
            ),
            (
                "a reference to a slot nothing has filled",
                "For {Nights} nights?",
                "For {Nights} nights?",
            ),
            (
                "a reference to a name the intent does not declare",
                "Booking at {Hotel}.",
                "Booking at {Hotel}.",
            ),
            (
                "a message that refers to no slot at all",
                "Your room is booked.",
                "Your room is booked.",
            ),
            (
                "a brace the author never closed",
                "Shall I book a {RoomKind room?",
                "Shall I book a {RoomKind room?",
            ),
            (
                "a reference written with space around the name",
                "Shall I book a { RoomKind } room?",
                "Shall I book a suite room?",
            ),
        ];
        let slots = conversation();
        for (case, authored, owed) in rows {
            let sent = rendered(&[plain(authored)], &slots);
            let content = sent
                .first()
                .and_then(|message| message.content.clone())
                .unwrap_or_default();
            assert_eq!(
                content, owed,
                "case {case:?}: expected {owed:?}, got {content:?}"
            );
        }
    }

    #[test]
    fn a_response_card_carries_the_same_values_in_its_own_text() {
        let message = Message {
            content: None,
            content_type: "ImageResponseCard".to_string(),
            image_response_card: Some(ImageResponseCard {
                title: "Book a {RoomKind} room".to_string(),
                subtitle: Some("For {Nights} nights".to_string()),
                image_url: None,
                buttons: None,
            }),
        };
        let sent = rendered(&[message], &conversation());
        let card = sent
            .first()
            .and_then(|message| message.image_response_card.clone())
            .unwrap_or_default();
        assert_eq!(
            (card.title.as_str(), card.subtitle.as_deref()),
            // The title's reference is filled; the subtitle names a slot the
            // conversation has no value for, so it stands as authored.
            ("Book a suite room", Some("For {Nights} nights")),
            "a card's title and subtitle carry the dialog's slot values, got {card:?}"
        );
    }
}
