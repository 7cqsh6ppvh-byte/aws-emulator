// SPDX-License-Identifier: CC0-1.0

//! Which version of a bot locale a turn is served against: the one that was
//! BUILT.
//!
//! RULE: `BuildBotLocale` "builds a bot, its intents, and its slot types for a
//! specific locale", and a locale is servable only once it is `Built` — "the bot
//! is ready for use and can be tested using any utterance". What a turn is
//! interpreted against is therefore what that build captured, so an authoring
//! write made after it — a response reworded, an intent added, a locale setting
//! changed — reaches no conversation until the locale is built again. A client
//! can stage an edit; nothing of it is live before the rebuild, and all of it is
//! live after.
//!
//! The rows span what the rule generalises over — WHAT was authored between the
//! two builds: the wording of an intent's closing response (an intent the bot
//! already had), and an intent the locale did not declare at all, which is the
//! difference between an edit nothing can see and a name nothing can match.
//!
//! The bot is authored through the Lex Models V2 control plane mounted beside the
//! runtime, exactly as a client authors one, and every observation is a
//! `RecognizeText` turn against the alias Amazon Lex keeps for testing it.

use serde_json::json;

use crate::harness::Emulator;
use crate::recognize_text_nlu::{
    at, build, control, id, messages, say, Bot, LOCALE, ROLE_ARN, THRESHOLD,
};

/// The intent the bot is built with, and the utterance that matches it.
const BUILT_INTENT: &str = "OrderDrink";
/// See [`BUILT_INTENT`].
const BUILT_UTTERANCE: &str = "order a drink";

/// The closing response the locale was BUILT with, and the wording the edit
/// replaces it by.
const BUILT_CLOSING: &str = "Your drink is on its way.";
/// See [`BUILT_CLOSING`].
const EDITED_CLOSING: &str = "Your drink is being poured.";

/// The intent AUTHORED after the build, and the utterance that matches it.
const LATER_INTENT: &str = "CancelDrink";
/// See [`LATER_INTENT`].
const LATER_UTTERANCE: &str = "cancel my drink";

/// The fallback intent Amazon Lex adds to every locale, which is what an utterance
/// no built intent matches is interpreted as.
const FALLBACK_INTENT: &str = "FallbackIntent";

/// Author one intent of the DRAFT locale of `bot_id`: `CreateIntent` where the
/// locale has no such intent, and `UpdateIntent` — which REPLACES it — where it
/// has.
async fn author_intent(
    emulator: &Emulator,
    bot_id: &str,
    intent_name: &str,
    utterance: &str,
    closing: &str,
    intent_id: Option<&str>,
) -> String {
    let intents = format!("/bots/{bot_id}/botversions/DRAFT/botlocales/{LOCALE}/intents");
    let body = json!({
        "intentName": intent_name,
        "sampleUtterances": [{"utterance": utterance}],
        "intentClosingSetting": {
            "active": true,
            "closingResponse": {
                "messageGroups": [{"message": {"plainTextMessage": {"value": closing}}}],
            },
        },
    });
    let answered = match intent_id {
        None => control(emulator, "PUT", &intents, body, 200, "CreateIntent").await,
        Some(intent_id) => {
            control(
                emulator,
                "PUT",
                &format!("{intents}/{intent_id}"),
                body,
                200,
                "UpdateIntent",
            )
            .await
        }
    };
    id(&answered, "intentId")
}

/// The bot every observation below is addressed to: one locale carrying
/// [`BUILT_INTENT`] with [`BUILT_CLOSING`], built, and addressed through the alias
/// Amazon Lex keeps for testing a bot.
async fn built_bot(emulator: &Emulator, bot_name: &str) -> (Bot, String) {
    let created = control(
        emulator,
        "PUT",
        "/bots",
        json!({
            "botName": bot_name,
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

    let intent_id = author_intent(
        emulator,
        &bot_id,
        BUILT_INTENT,
        BUILT_UTTERANCE,
        BUILT_CLOSING,
        None,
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
    let bot_alias_id = aliases
        .get("botAliasSummaries")
        .and_then(|summaries| summaries.as_array())
        .and_then(|summaries| summaries.first())
        .map(|summary| id(summary, "botAliasId"))
        .unwrap_or_else(|| panic!("the bot must have the test alias, got {aliases:?}"));

    build(emulator, &bot_id).await;
    (
        Bot {
            bot_id,
            bot_alias_id,
            locale_id: LOCALE.to_string(),
        },
        intent_id,
    )
}

/// RULE: a turn is served against the locale the last build captured, so an
/// authoring write takes effect only once the locale is built again.
#[tokio::test]
async fn an_authoring_change_reaches_a_turn_only_after_the_locale_is_built_again() {
    let emulator = Emulator::new();
    let (bot, intent_id) = built_bot(&emulator, "BuiltSnapshotBot").await;

    // What the BUILT locale says, which is where every row starts.
    let opening = say(&emulator, &bot, "snapshot-built", BUILT_UTTERANCE).await;
    assert_eq!(
        (
            at(&opening, "/sessionState/intent/name"),
            messages(&opening),
        ),
        (
            Some(BUILT_INTENT.to_string()),
            vec![BUILT_CLOSING.to_string()],
        ),
        "the built locale must serve the intent it was built with, got {opening}"
    );

    // ROW 1: an intent the locale already declares, REWORDED. The write is
    // accepted by the control plane and read back by it, and no turn sees it.
    let case = "an intent's closing response reworded";
    author_intent(
        &emulator,
        &bot.bot_id,
        BUILT_INTENT,
        BUILT_UTTERANCE,
        EDITED_CLOSING,
        Some(&intent_id),
    )
    .await;
    let described = control(
        &emulator,
        "GET",
        &format!(
            "/bots/{}/botversions/DRAFT/botlocales/{LOCALE}/intents/{intent_id}",
            bot.bot_id
        ),
        json!({}),
        200,
        "DescribeIntent",
    )
    .await;
    assert_eq!(
        at(
            &described,
            "/intentClosingSetting/closingResponse/messageGroups/0/message/plainTextMessage/value"
        ),
        Some(EDITED_CLOSING.to_string()),
        "case {case:?}: the control plane must hold the edit, got {described}"
    );
    let unbuilt = say(&emulator, &bot, "snapshot-reworded", BUILT_UTTERANCE).await;
    assert_eq!(
        messages(&unbuilt),
        vec![BUILT_CLOSING.to_string()],
        "case {case:?}: an unbuilt edit must reach no turn, got {unbuilt}"
    );

    // ROW 2: an intent the locale does not declare at all, AUTHORED. Until the
    // rebuild there is nothing to match its utterance, so the turn is the
    // fallback intent every locale carries.
    let case = "an intent the locale did not declare";
    author_intent(
        &emulator,
        &bot.bot_id,
        LATER_INTENT,
        LATER_UTTERANCE,
        BUILT_CLOSING,
        None,
    )
    .await;
    let unmatched = say(&emulator, &bot, "snapshot-unmatched", LATER_UTTERANCE).await;
    assert_eq!(
        at(&unmatched, "/sessionState/intent/name"),
        Some(FALLBACK_INTENT.to_string()),
        "case {case:?}: an intent no build captured must match nothing, got {unmatched}"
    );
    // And the reworded response is STILL the built one: a second staged write
    // does not make the first one live either.
    let still = say(&emulator, &bot, "snapshot-still", BUILT_UTTERANCE).await;
    assert_eq!(
        messages(&still),
        vec![BUILT_CLOSING.to_string()],
        "case {case:?}: the first edit must still reach no turn, got {still}"
    );

    // THE REBUILD: now everything staged is live, and only now.
    build(&emulator, &bot.bot_id).await;
    let rebuilt = say(&emulator, &bot, "snapshot-rebuilt", BUILT_UTTERANCE).await;
    assert_eq!(
        messages(&rebuilt),
        vec![EDITED_CLOSING.to_string()],
        "the rebuild must make the reworded response the one a turn says, got {rebuilt}"
    );
    let matched = say(&emulator, &bot, "snapshot-matched", LATER_UTTERANCE).await;
    assert_eq!(
        (
            at(&matched, "/sessionState/intent/name"),
            messages(&matched),
        ),
        (
            Some(LATER_INTENT.to_string()),
            vec![BUILT_CLOSING.to_string()],
        ),
        "the rebuild must make the added intent one a turn can match, got {matched}"
    );
}
