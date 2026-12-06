// SPDX-License-Identifier: CC0-1.0

//! The CONTEXT an intent is gated on: which intents an utterance may be matched
//! against at all, driven end to end over HTTP against a bot the control plane
//! built.
//!
//! The rule, one level above the reported case:
//!
//! > An `InputContext` is "a context that must be active for an intent to be
//! > selected by Amazon Lex"
//! > (`smithy_query(query="shape",shape="InputContext")` on the control plane's
//! > model), and an active context is what "indicate[s] to Amazon Lex V2 intents
//! > that should be used as follow-up intents … only intents that have
//! > [it] configured as a trigger are considered for follow up"
//! > (`ActiveContext`). So an intent EVERY context it declares is active for is
//! > eligible, an intent any of whose contexts is inactive is not matched and is
//! > not reported among the intents that might have satisfied the utterance
//! > either, and a turn left with no eligible candidate falls to the locale's
//! > fallback intent. A context becomes active when the intent that declares it
//! > as an `outputContext` is FULFILLED — "a session context that is activated
//! > when an intent is fulfilled" (`OutputContext`) — and is reported on the
//! > session with the turns it has left.
//!
//! The rows span what the rule generalises over: how many contexts an intent is
//! gated on (none, one, two), whether each of them is active, and the turn that
//! activates one — with every turn read back through `GetSession`, so what the
//! response reports is what the conversation holds.

use serde_json::{json, Value};

use crate::harness::Emulator;
use crate::recognize_text_nlu::{at, build, control, id, say, Bot, LOCALE, ROLE_ARN, THRESHOLD};

/// The intent that ACTIVATES the context: it has a closing response of its own
/// and no fulfilment hook, so the bot completes it and the turn fulfils it.
const OPEN_RETURN: &str = "OpenReturn";
/// See [`OPEN_RETURN`].
const OPEN_RETURN_UTTERANCE: &str = "start a return";
/// The closing response authored on [`OPEN_RETURN`], which is what makes the turn
/// that matches it a FULFILLED one.
const OPEN_RETURN_CLOSING: &str = "Your return is open.";

/// The intent gated on ONE context.
const PRINT_LABEL: &str = "PrintLabel";
/// See [`PRINT_LABEL`].
const PRINT_LABEL_UTTERANCE: &str = "print the label";

/// The intent gated on TWO contexts, only one of which anything activates.
const VOID_LABEL: &str = "VoidLabel";
/// See [`VOID_LABEL`].
const VOID_LABEL_UTTERANCE: &str = "shred every receipt";

/// The context [`OPEN_RETURN`] declares as its output context and
/// [`PRINT_LABEL`] is gated on.
const RETURN_OPEN: &str = "returnOpen";
/// The second context [`VOID_LABEL`] is gated on, which no intent of this bot
/// declares as an output context and no turn activates.
const MANAGER_PRESENT: &str = "managerPresent";

/// The budgets authored on the output context: inside the modelled ranges
/// (`OutputContext$timeToLiveInSeconds` 5..86400 and `$turnsToLive` 1..20).
const CONTEXT_SECONDS: i64 = 300;
/// See [`CONTEXT_SECONDS`].
const CONTEXT_TURNS: i64 = 5;

/// The name Amazon Lex gives the intent it invokes "when it can't determine
/// another intent to invoke", which the control plane adds to every locale.
const FALLBACK_INTENT: &str = "FallbackIntent";

/// `Fulfilled` and the state a gated-out turn leaves the fallback intent in
/// (`Intent$state`).
const FULFILLED: &str = "Fulfilled";
/// See [`FULFILLED`].
const READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";

/// Author the returns bot: one built `en_US` locale with the three intents above.
async fn returns_bot(emulator: &Emulator) -> Bot {
    let created = control(
        emulator,
        "PUT",
        "/bots",
        json!({
            "botName": "ContextGateBot",
            "roleArn": ROLE_ARN,
            "dataPrivacy": {"childDirected": false},
            "idleSessionTTLInSeconds": 300,
            "botType": "Bot",
        }),
        202,
        "CreateBot",
    )
    .await;
    let bot_id = id(&created, "botId");

    control(
        emulator,
        "PUT",
        &format!("/bots/{bot_id}/botversions/DRAFT/botlocales"),
        json!({"localeId": LOCALE, "nluIntentConfidenceThreshold": THRESHOLD}),
        202,
        "CreateBotLocale",
    )
    .await;

    let intents = format!("/bots/{bot_id}/botversions/DRAFT/botlocales/{LOCALE}/intents");
    control(
        emulator,
        "PUT",
        &intents,
        json!({
            "intentName": OPEN_RETURN,
            "sampleUtterances": [{"utterance": OPEN_RETURN_UTTERANCE}],
            // "Describes a session context that is activated when an intent is
            // fulfilled" (`OutputContext`), with the budgets it starts on.
            "outputContexts": [{
                "name": RETURN_OPEN,
                "timeToLiveInSeconds": CONTEXT_SECONDS,
                "turnsToLive": CONTEXT_TURNS,
            }],
            "intentClosingSetting": {
                "closingResponse": {
                    "messageGroups": [
                        {"message": {"plainTextMessage": {"value": OPEN_RETURN_CLOSING}}}
                    ],
                },
            },
        }),
        200,
        "CreateIntent OpenReturn",
    )
    .await;
    control(
        emulator,
        "PUT",
        &intents,
        json!({
            "intentName": PRINT_LABEL,
            "sampleUtterances": [{"utterance": PRINT_LABEL_UTTERANCE}],
            "inputContexts": [{"name": RETURN_OPEN}],
        }),
        200,
        "CreateIntent PrintLabel",
    )
    .await;
    control(
        emulator,
        "PUT",
        &intents,
        json!({
            "intentName": VOID_LABEL,
            "sampleUtterances": [{"utterance": VOID_LABEL_UTTERANCE}],
            "inputContexts": [{"name": RETURN_OPEN}, {"name": MANAGER_PRESENT}],
        }),
        200,
        "CreateIntent VoidLabel",
    )
    .await;

    // The alias the runtime is addressed by is the one Amazon Lex keeps for
    // testing the bot, read off the control plane rather than assumed.
    let aliases = control(
        emulator,
        "POST",
        &format!("/bots/{bot_id}/botaliases"),
        json!({}),
        200,
        "ListBotAliases",
    )
    .await;
    let bot_alias_id = aliases
        .get("botAliasSummaries")
        .and_then(Value::as_array)
        .and_then(|summaries| summaries.first())
        .map(|summary| id(summary, "botAliasId"))
        .unwrap_or_else(|| panic!("the bot must have the test alias, got {aliases:?}"));

    build(emulator, &bot_id).await;

    Bot {
        bot_id,
        bot_alias_id,
        locale_id: LOCALE.to_string(),
    }
}

/// The names of the contexts a turn reports as active, in the order it reports
/// them.
fn active_contexts(turn: &Value) -> Vec<String> {
    turn.pointer("/sessionState/activeContexts")
        .and_then(Value::as_array)
        .map(|contexts| {
            contexts
                .iter()
                .filter_map(|context| at(context, "/name"))
                .collect()
        })
        .unwrap_or_else(|| panic!("every turn must report its active contexts, got {turn:?}"))
}

/// The names of the intents a turn reports among its interpretations.
fn interpreted(turn: &Value) -> Vec<String> {
    turn.get("interpretations")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| at(entry, "/intent/name"))
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the table: the case, the conversation it is said in, the
/// utterance, the intent the turn must report, the state it must report, the
/// contexts it must report as active, and the GATED intents that were eligible
/// for that turn — the ones its interpretations may name.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Vec<&'static str>,
    Vec<&'static str>,
);

/// RULE: an intent is eligible only while every context it declares as an
/// `inputContext` is active, and a context is activated by the intent that
/// declares it as an `outputContext` being fulfilled.
#[tokio::test]
async fn an_intent_is_matched_only_while_its_input_contexts_are_active() {
    let emulator = Emulator::new();
    let bot = returns_bot(&emulator).await;

    // (case, the conversation it is said in, the utterance, the intent the turn
    // must report, the state it must report, the contexts the turn must report as
    // active, the gated intents that were eligible for it)
    //
    // The conversations are separate where the question is what an utterance
    // MATCHES: a turn whose dialog has closed is over, so an utterance that
    // matches nothing after one falls to the locale's fallback intent, and a
    // fresh conversation is what shows a gated intent doing the same.
    let rows: Vec<Row> = vec![
        (
            "the intent gated on one context, before anything activated it",
            "shut-one",
            PRINT_LABEL_UTTERANCE,
            FALLBACK_INTENT,
            READY_FOR_FULFILLMENT,
            vec![],
            vec![],
        ),
        (
            "the intent gated on two contexts, before anything activated either",
            "shut-two",
            VOID_LABEL_UTTERANCE,
            FALLBACK_INTENT,
            READY_FOR_FULFILLMENT,
            vec![],
            vec![],
        ),
        (
            // The context this turn activates is activated BY its fulfilment, so
            // nothing gated on it was eligible while this utterance was matched.
            "the intent gated on nothing, which activates the context it declares",
            "open",
            OPEN_RETURN_UTTERANCE,
            OPEN_RETURN,
            FULFILLED,
            vec![RETURN_OPEN],
            vec![],
        ),
        (
            "the same gated utterance once its one context is active",
            "open",
            PRINT_LABEL_UTTERANCE,
            PRINT_LABEL,
            READY_FOR_FULFILLMENT,
            vec![RETURN_OPEN],
            vec![PRINT_LABEL],
        ),
        (
            // One of its two gates is still shut, so the utterance matches no
            // intent of the locale at all. The dialog the turn before it closed,
            // so this turn opens one of its own and there is nothing left but the
            // locale's fallback intent — beside the intent whose one gate IS open,
            // which was considered and scored nothing.
            "the intent gated on two contexts, with only one of them active",
            "open",
            VOID_LABEL_UTTERANCE,
            FALLBACK_INTENT,
            READY_FOR_FULFILLMENT,
            vec![RETURN_OPEN],
            vec![PRINT_LABEL],
        ),
    ];

    for (case, session, utterance, expected_intent, expected_state, expected_contexts, eligible) in
        &rows
    {
        let turn = say(&emulator, &bot, session, utterance).await;
        assert_eq!(
            (
                at(&turn, "/sessionState/intent/name").as_deref(),
                at(&turn, "/sessionState/intent/state").as_deref(),
            ),
            (Some(*expected_intent), Some(*expected_state)),
            "case {case:?}: the intent the turn interpreted {utterance:?} as, got {turn:?}"
        );
        assert_eq!(
            active_contexts(&turn),
            *expected_contexts,
            "case {case:?}: the contexts the turn reports as active, got {turn:?}"
        );
        // An intent gated OUT was not considered at all, so it is not reported
        // among the intents that might have satisfied the utterance either; one
        // every context of which IS active was considered, whatever it scored.
        // The intent the turn is ON is reported, as every turn reports its own
        // interpretation first.
        let reported = interpreted(&turn);
        for gated in [PRINT_LABEL, VOID_LABEL] {
            let considered = gated == *expected_intent || eligible.contains(&gated);
            assert_eq!(
                reported.iter().any(|name| name == gated),
                considered,
                "case {case:?}: {gated} is {} eligible here, got the interpretations {reported:?}",
                if considered { "" } else { "not" }
            );
        }

        // What the turn reported is session state, so a read of the conversation
        // reports the same intent and the same contexts.
        let read = emulator
            .send("GET", &bot.session(session), None)
            .await
            .json();
        assert_eq!(
            (
                at(&read, "/sessionState/intent/name").as_deref(),
                active_contexts(&read),
            ),
            (
                Some(*expected_intent),
                expected_contexts
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect::<Vec<String>>(),
            ),
            "case {case:?}: expected the stored session to report the same dialog, got {read:?}"
        );
    }
}

/// RULE, on the budget a context lives under: an active context is reported with
/// the turns it has LEFT — "the number of turns that the context is active … each
/// request and response from the bot is a turn"
/// (`ActiveContextTimeToLive$turnsToLive`) — and once they are spent the gate it
/// held open is shut again.
#[tokio::test]
async fn an_activated_context_runs_down_its_turns_and_shuts_the_gate_again() {
    let emulator = Emulator::new();
    let bot = returns_bot(&emulator).await;
    let session = "spending";

    // The turn that activates the context: it starts on the whole budget the
    // intent authored for it.
    let activated = say(&emulator, &bot, session, OPEN_RETURN_UTTERANCE).await;
    assert_eq!(
        activated.pointer("/sessionState/activeContexts/0/timeToLive"),
        Some(&json!({
            "timeToLiveInSeconds": CONTEXT_SECONDS,
            "turnsToLive": CONTEXT_TURNS,
        })),
        "the activating turn must report the budget the intent authored, got {activated:?}"
    );

    // Every turn after it spends one of those turns, and the gated intent is
    // eligible for as long as any are left.
    for spent in 1..=CONTEXT_TURNS {
        let turn = say(&emulator, &bot, session, PRINT_LABEL_UTTERANCE).await;
        let left = CONTEXT_TURNS - spent;
        let reported = turn
            .pointer("/sessionState/activeContexts/0/timeToLive/turnsToLive")
            .and_then(Value::as_i64);
        if left > 0 {
            assert_eq!(
                (at(&turn, "/sessionState/intent/name").as_deref(), reported),
                (Some(PRINT_LABEL), Some(left)),
                "turn {spent}: the gate is open with {left} turn(s) left, got {turn:?}"
            );
        } else {
            // The budget is spent: the context is no longer reported, so the
            // gate it held open is shut again.
            assert_eq!(
                active_contexts(&turn),
                Vec::<String>::new(),
                "turn {spent}: the spent context must no longer be reported, got {turn:?}"
            );
        }
    }

    // And with the context gone, the gated utterance is gated out again: asked in
    // a conversation of its own — where no earlier turn of it left the gated
    // intent as the dialog's own — it falls to the locale's fallback intent, just
    // as it did before anything activated the context.
    let fresh = say(&emulator, &bot, "spent", PRINT_LABEL_UTTERANCE).await;
    assert_eq!(
        (
            at(&fresh, "/sessionState/intent/name").as_deref(),
            active_contexts(&fresh),
        ),
        (Some(FALLBACK_INTENT), Vec::new()),
        "the gated intent must be out of reach again, got {fresh:?}"
    );
}
