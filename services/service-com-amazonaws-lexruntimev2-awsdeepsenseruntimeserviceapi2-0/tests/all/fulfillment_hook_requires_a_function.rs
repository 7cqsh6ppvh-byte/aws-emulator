// SPDX-License-Identifier: CC0-1.0

//! The precondition a turn whose intent hands its FULFILMENT to a Lambda
//! function has to meet: the alias it was addressed through must name one.
//!
//! The rule, one level above the reported case:
//!
//! > An intent's `fulfillmentCodeHook` "indicates whether a Lambda function
//! > should be invoked to fulfill a specific intent"
//! > (`smithy_query(query="shape",shape="FulfillmentCodeHookSettings")` on the
//! > control plane's model), while WHICH function it is belongs to the bot alias
//! > — `BotAliasLocaleSettings$codeHookSpecification` "specifies the Lambda
//! > function that should be used in the locale" — and the two are configured
//! > separately. A dialog that reaches the point of fulfilment with the intent
//! > asking for a function and the addressed alias naming none for that locale
//! > cannot be served at all: the turn is refused with `ValidationException`
//! > naming the matched intent, the alias and the locale, and nothing is stored,
//! > so the session it addressed was never started. A dialog that has NOT reached
//! > that point, and an intent that asks for no fulfilment function, are served
//! > as the dialog engine decided them.
//!
//! The rows span what the rule generalises over: whether the intent's fulfilment
//! is a function's (enabled, enabled-but-not-active, not enabled, absent),
//! whether the dialog has reached the point of fulfilment (an intent with nothing
//! left to elicit against one still eliciting a required slot), and whether the
//! addressed alias names a function at all.

use serde_json::{json, Value};

use crate::harness::Emulator;
use crate::recognize_text_nlu::{at, build, control, id, Bot, LOCALE, ROLE_ARN, THRESHOLD};

/// The intent whose fulfilment is a function's, with nothing to elicit: one turn
/// reaches the point the fulfilment is owed at.
const WATER_PLANTS: &str = "WaterPlants";
/// See [`WATER_PLANTS`].
const WATER_PLANTS_UTTERANCE: &str = "water the plants";

/// The same, with its hook's own `active` flag switched off.
const DUST_SHELVES: &str = "DustShelves";
/// See [`DUST_SHELVES`].
const DUST_SHELVES_UTTERANCE: &str = "dust the shelves";

/// An intent that asks for no fulfilment function at all.
const SWEEP_PORCH: &str = "SweepPorch";
/// See [`SWEEP_PORCH`].
const SWEEP_PORCH_UTTERANCE: &str = "sweep the porch";

/// The intent whose fulfilment is a function's and which has a required slot to
/// elicit first: its opening turn has not reached the point of fulfilment.
const TRIM_HEDGE: &str = "TrimHedge";
/// See [`TRIM_HEDGE`].
const TRIM_HEDGE_UTTERANCE: &str = "trim the hedge";
/// The required slot of [`TRIM_HEDGE`], and the prompt authored on it.
const HEIGHT: &str = "Height";
/// See [`HEIGHT`].
const HEIGHT_PROMPT: &str = "How short would you like it?";

/// A function ARN inside the control plane's modelled `LambdaARN` pattern, naming
/// a function nothing created: an alias that NAMES a function is not refused this
/// precondition, whatever answering the invocation then leaves behind.
const ABSENT_FUNCTION: &str = "arn:aws:lambda:us-east-1:000000000000:function:absent-hook";

/// The states the modelled `IntentState` enum declares that these turns reach.
const READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";
/// See [`READY_FOR_FULFILLMENT`].
const IN_PROGRESS: &str = "InProgress";

/// The bot every row is served against, and the two aliases of it: the one Amazon
/// Lex keeps for testing the bot, which carries no locale settings and so names no
/// function, and one whose `en_US` settings name [`ABSENT_FUNCTION`].
struct Fixture {
    bot: Bot,
    /// The NAME of the alias `bot` is addressed by, which the refusal reports.
    test_alias_name: String,
    /// The alias whose `en_US` settings name a function.
    hooked_alias: String,
}

impl Fixture {
    async fn create(emulator: &Emulator) -> Self {
        let created = control(
            emulator,
            "PUT",
            "/bots",
            json!({
                "botName": "ChoreBot",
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
        // "Indicates whether a Lambda function should be invoked to fulfill a
        // specific intent" (`FulfillmentCodeHookSettings$enabled`), beside the
        // `active` flag that switches a configured hook off.
        for (name, utterance, code_hook) in [
            (
                WATER_PLANTS,
                WATER_PLANTS_UTTERANCE,
                Some(json!({"enabled": true})),
            ),
            (
                DUST_SHELVES,
                DUST_SHELVES_UTTERANCE,
                Some(json!({"enabled": true, "active": false})),
            ),
            (SWEEP_PORCH, SWEEP_PORCH_UTTERANCE, None),
        ] {
            let mut body = json!({
                "intentName": name,
                "sampleUtterances": [{"utterance": utterance}],
            });
            if let Some(code_hook) = code_hook {
                body["fulfillmentCodeHook"] = code_hook;
            }
            control(
                emulator,
                "PUT",
                &intents,
                body,
                200,
                &format!("CreateIntent {name}"),
            )
            .await;
        }

        // The intent with a required slot to elicit: the same fulfilment hook, on
        // a dialog that cannot reach the point of fulfilment in one turn.
        let hedge = control(
            emulator,
            "PUT",
            &intents,
            json!({
                "intentName": TRIM_HEDGE,
                "sampleUtterances": [{"utterance": TRIM_HEDGE_UTTERANCE}],
                "fulfillmentCodeHook": {"enabled": true},
            }),
            200,
            "CreateIntent TrimHedge",
        )
        .await;
        let intent_id = id(&hedge, "intentId");
        let slot = control(
            emulator,
            "PUT",
            &format!("{intents}/{intent_id}/slots"),
            json!({
                "slotName": HEIGHT,
                "valueElicitationSetting": {
                    "slotConstraint": "Required",
                    "promptSpecification": {
                        "messageGroups": [
                            {"message": {"plainTextMessage": {"value": HEIGHT_PROMPT}}}
                        ],
                        "maxRetries": 2,
                    },
                },
            }),
            200,
            "CreateSlot",
        )
        .await;
        let slot_id = id(&slot, "slotId");
        // A build requires every slot of the intent to appear in its
        // `slotPriorities`, and an update replaces the intent, so everything the
        // create gave it goes with the priorities.
        control(
            emulator,
            "PUT",
            &format!("{intents}/{intent_id}"),
            json!({
                "intentName": TRIM_HEDGE,
                "sampleUtterances": [{"utterance": TRIM_HEDGE_UTTERANCE}],
                "fulfillmentCodeHook": {"enabled": true},
                "slotPriorities": [{"priority": 1, "slotId": slot_id}],
            }),
            200,
            "UpdateIntent",
        )
        .await;

        let aliases = control(
            emulator,
            "POST",
            &format!("/bots/{bot_id}/botaliases"),
            json!({}),
            200,
            "ListBotAliases",
        )
        .await;
        let summary = aliases
            .get("botAliasSummaries")
            .and_then(Value::as_array)
            .and_then(|summaries| summaries.first())
            .cloned()
            .unwrap_or_else(|| panic!("the bot must have the test alias, got {aliases:?}"));
        let bot_alias_id = id(&summary, "botAliasId");
        let test_alias_name = id(&summary, "botAliasName");

        build(emulator, &bot_id).await;

        // The alias that DOES name a function points at a published version, which
        // is what `CreateBotAlias$botVersion` admits (`^[0-9]+$`).
        let published = control(
            emulator,
            "PUT",
            &format!("/bots/{bot_id}/botversions"),
            json!({"botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": "DRAFT"}}}),
            202,
            "CreateBotVersion",
        )
        .await;
        let bot_version = id(&published, "botVersion");
        let hooked = control(
            emulator,
            "PUT",
            &format!("/bots/{bot_id}/botaliases"),
            json!({
                "botAliasName": "hooked",
                "botVersion": bot_version,
                "botAliasLocaleSettings": {LOCALE: {
                    "enabled": true,
                    "codeHookSpecification": {
                        "lambdaCodeHook": {
                            "lambdaARN": ABSENT_FUNCTION,
                            "codeHookInterfaceVersion": "1.0",
                        },
                    },
                }},
            }),
            202,
            "CreateBotAlias hooked",
        )
        .await;

        Self {
            bot: Bot {
                bot_id,
                bot_alias_id,
                locale_id: LOCALE.to_string(),
            },
            test_alias_name,
            hooked_alias: id(&hooked, "botAliasId"),
        }
    }

    /// The session URI of one conversation through the alias that names no
    /// function.
    fn unattached_session(&self, session_id: &str) -> String {
        self.bot.session(session_id)
    }

    /// The session URI of one conversation through the alias that names one.
    fn hooked_session(&self, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{}/botLocales/{LOCALE}/sessions/{session_id}",
            self.bot.bot_id, self.hooked_alias
        )
    }
}

/// RULE: a turn that reaches the point of fulfilment with the intent asking for a
/// Lambda function and the addressed alias naming none is refused, and every
/// other turn is served.
#[tokio::test]
async fn a_fulfilment_hook_with_no_function_on_the_alias_refuses_the_turn() {
    let emulator = Emulator::new();
    let fixture = Fixture::create(&emulator).await;

    // (case, the utterance, the intent it matches, the state the turn must report
    // — or `None` where the turn must be refused instead)
    let rows: Vec<(&str, &str, &str, Option<&str>)> = vec![
        (
            "a fulfilment hook the intent enables, with nothing left to elicit",
            WATER_PLANTS_UTTERANCE,
            WATER_PLANTS,
            None,
        ),
        (
            "a fulfilment hook the intent's own active flag switched off",
            DUST_SHELVES_UTTERANCE,
            DUST_SHELVES,
            Some(READY_FOR_FULFILLMENT),
        ),
        (
            "an intent that asks for no fulfilment function at all",
            SWEEP_PORCH_UTTERANCE,
            SWEEP_PORCH,
            Some(READY_FOR_FULFILLMENT),
        ),
        (
            // The fulfilment is owed once "the bot has elicited all the slot
            // values for the intent" (`Intent$state`), so a dialog still asking
            // for a required slot has not reached it and asks for no function
            // yet.
            "a fulfilment hook on a dialog still eliciting a required slot",
            TRIM_HEDGE_UTTERANCE,
            TRIM_HEDGE,
            Some(IN_PROGRESS),
        ),
    ];

    for (index, (case, utterance, intent, expected_state)) in rows.iter().enumerate() {
        let path = fixture.unattached_session(&format!("unattached-{index}"));
        let reply = emulator
            .send("POST", &format!("{path}/text"), Some(json!({"text": utterance})))
            .await;

        let Some(expected_state) = expected_state else {
            assert_eq!(
                reply.status,
                400,
                "case {case:?}: expected the turn to be refused, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            assert!(
                reply.error_type().ends_with("ValidationException"),
                "case {case:?}: expected ValidationException, got {:?}",
                reply.error_type()
            );
            assert_eq!(
                reply.error_message(),
                format!(
                    "Cannot call FulfillmentCodeHook for Intent {intent}. BotAlias/LocaleId \
                     {}/{LOCALE} doesn't have an associated Lambda Function.",
                    fixture.test_alias_name
                ),
                "case {case:?}: the sentence the refusal carries"
            );
            // The refusal is answered before anything is written, so the
            // conversation it addressed was never started.
            let read = emulator.send("GET", &path, None).await;
            assert_eq!(
                read.status,
                404,
                "case {case:?}: a refused turn must start no session, got {} {:?}",
                read.status,
                String::from_utf8_lossy(&read.body)
            );

            // And the SAME utterance through an alias that names a function is not
            // refused this precondition: the turn reaches for the function, which
            // is a different answer altogether.
            let hooked = fixture.hooked_session(&format!("hooked-{index}"));
            let reached = emulator
                .send(
                    "POST",
                    &format!("{hooked}/text"),
                    Some(json!({"text": utterance})),
                )
                .await;
            assert_ne!(
                reached.status,
                400,
                "case {case:?}: an alias that names a function must not earn this \
                 refusal, got {:?}",
                String::from_utf8_lossy(&reached.body)
            );
            continue;
        };

        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the turn to be served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let turn = reply.json();
        assert_eq!(
            (
                at(&turn, "/sessionState/intent/name").as_deref(),
                at(&turn, "/sessionState/intent/state").as_deref(),
            ),
            (Some(*intent), Some(*expected_state)),
            "case {case:?}: the dialog the turn reports, got {turn:?}"
        );
        // A served turn stored the conversation it advanced.
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the session the turn started must read back, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
    }
}
