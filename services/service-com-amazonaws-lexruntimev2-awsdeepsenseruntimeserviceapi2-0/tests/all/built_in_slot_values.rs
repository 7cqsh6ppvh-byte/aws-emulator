// SPDX-License-Identifier: CC0-1.0

//! What a slot of a BUILT-IN slot type holds for the words a user said.
//!
//! RULE: the meaning of the words in a slot's position is its TYPE's. For a type
//! Amazon Lex supplies, that meaning is Amazon's own and the bot declares no
//! vocabulary for it at all, so a type whose values have a normalized form
//! reports the NORMALIZED reading as `Value$interpretedValue` ("the value that
//! Amazon Lex V2 determines for the slot") with the candidate readings in
//! `Value$resolvedValues` ("a list of values that Amazon Lex V2 determines are
//! possible resolutions for the user input. The first value matches the
//! interpretedValue"), and words that are no value of that type fill nothing, so
//! the dialog goes on asking. A type whose values ARE the words leaves them
//! standing. Whatever filled it, a slot Amazon Lex V2 filled carries
//! `resolvedValues`, interpreted value first — never an absent list.
//!
//! The rows span what the rule generalises over: which built-in type the slot
//! names (one that normalizes a time, one that normalizes a number, one whose
//! values are the words), and which written form the answer arrives in (a clock
//! reading with a meridiem and one without, a word for a time, digits, a spelled
//! number, a fraction, and words the type cannot read at all) — including each
//! end of the clock and a reading past it.
//!
//! Every bot is AUTHORED through the Lex Models V2 control plane mounted beside
//! the runtime, and every row answers a slot elicitation over `RecognizeText` and
//! reads the conversation back with `GetSession`, so what is asserted is the
//! value the turn STORED and not one rendering of it.

use serde_json::{json, Value};

use crate::harness::Emulator;
use crate::recognize_text_nlu::{build, control, id, say, Bot, LOCALE, ROLE_ARN, THRESHOLD};

/// The intent every conversation here is about: one `Required` slot, and a sample
/// utterance that shares no word with any answer below, so an answer is read as
/// the answer to the elicitation rather than as an utterance of its own.
const INTENT: &str = "BookTable";
/// See [`INTENT`].
const UTTERANCE: &str = "book a table";
/// The slot the intent elicits, and the prompt authored on it.
pub(crate) const SLOT: &str = "Pickup";
/// See [`SLOT`].
const PROMPT: &str = "When would you like it?";

/// The built-in slot types the rows name, as a slot references one
/// (`BuiltInOrCustomSlotTypeId`'s own `^((AMAZON\.)[a-zA-Z_]+?|[0-9a-zA-Z]+)$`).
const AMAZON_TIME: &str = "AMAZON.Time";
/// See [`AMAZON_TIME`].
const AMAZON_NUMBER: &str = "AMAZON.Number";
/// See [`AMAZON_TIME`]. A type whose values are the characters the user said.
const AMAZON_ALPHA_NUMERIC: &str = "AMAZON.AlphaNumeric";

/// One row: the case, the built-in type the slot names, the answer said for it,
/// and what the slot must then hold — the interpreted value and the resolutions,
/// or `None` for an answer that is no value of the type and so fills nothing.
struct Row {
    case: &'static str,
    slot_type: &'static str,
    said: &'static str,
    due: Option<(&'static str, &'static [&'static str])>,
}

/// Author a bot whose [`INTENT`] has one `Required` slot of `slot_type`, built so
/// the runtime can serve a turn against it.
pub(crate) async fn built_bot(emulator: &Emulator, bot_name: &str, slot_type: &str) -> Bot {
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

    let sample_utterances = json!([{"utterance": UTTERANCE}]);
    let intent = control(
        emulator,
        "PUT",
        &format!("/bots/{bot_id}/botversions/DRAFT/botlocales/{LOCALE}/intents"),
        json!({"intentName": INTENT, "sampleUtterances": sample_utterances}),
        200,
        "CreateIntent",
    )
    .await;
    let intent_id = id(&intent, "intentId");

    let slot = control(
        emulator,
        "PUT",
        &format!("/bots/{bot_id}/botversions/DRAFT/botlocales/{LOCALE}/intents/{intent_id}/slots"),
        json!({
            "slotName": SLOT,
            "slotTypeId": slot_type,
            "valueElicitationSetting": {
                "slotConstraint": "Required",
                "promptSpecification": {
                    "messageGroups": [{"message": {"plainTextMessage": {"value": PROMPT}}}],
                    "maxRetries": 2,
                },
            },
        }),
        200,
        "CreateSlot",
    )
    .await;
    let slot_id = id(&slot, "slotId");

    control(
        emulator,
        "PUT",
        &format!("/bots/{bot_id}/botversions/DRAFT/botlocales/{LOCALE}/intents/{intent_id}"),
        json!({
            "intentName": INTENT,
            "sampleUtterances": sample_utterances,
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

/// The slot's value as a (interpretedValue, originalValue, resolvedValues) triple
/// read off a reported dialog state, or `None` for a slot holding nothing — "if a
/// slot has not been filled, the value is null" (`Intent$slots`).
pub(crate) fn slot_value(state: &Value) -> Option<(String, String, Vec<String>)> {
    let value = state.pointer(&format!("/intent/slots/{SLOT}/value"))?;
    if value.is_null() {
        return None;
    }
    let text = |member: &str| {
        value
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let resolved = value
        .get("resolvedValues")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some((text("interpretedValue"), text("originalValue"), resolved))
}

/// RULE: a built-in slot type that normalizes its values reports the normalized
/// reading as the interpreted value, with the candidate readings beside it and the
/// interpreted one first; one whose values are the words leaves them standing; and
/// an answer the type cannot read fills nothing.
#[tokio::test]
async fn a_built_in_slot_type_interprets_what_was_said() {
    let rows: [Row; 13] = [
        Row {
            case: "an afternoon time with its meridiem",
            slot_type: AMAZON_TIME,
            said: "3:30 pm",
            due: Some(("15:30", &["15:30"])),
        },
        Row {
            case: "an hour with its meridiem",
            slot_type: AMAZON_TIME,
            said: "10 AM",
            due: Some(("10:00", &["10:00"])),
        },
        Row {
            case: "the word for midday",
            slot_type: AMAZON_TIME,
            said: "noon",
            due: Some(("12:00", &["12:00"])),
        },
        Row {
            case: "an hour the clock face reads two ways",
            slot_type: AMAZON_TIME,
            said: "7",
            due: Some(("07:00", &["07:00", "19:00"])),
        },
        Row {
            case: "a reading only the afternoon has",
            slot_type: AMAZON_TIME,
            said: "15:30",
            due: Some(("15:30", &["15:30"])),
        },
        Row {
            case: "the first minute of the day",
            slot_type: AMAZON_TIME,
            said: "00:00",
            due: Some(("00:00", &["00:00"])),
        },
        Row {
            case: "the last minute of the day",
            slot_type: AMAZON_TIME,
            said: "23:59",
            due: Some(("23:59", &["23:59"])),
        },
        Row {
            case: "an hour past the clock",
            slot_type: AMAZON_TIME,
            said: "24:00",
            due: None,
        },
        Row {
            case: "words that name no time",
            slot_type: AMAZON_TIME,
            said: "gravel",
            due: None,
        },
        Row {
            case: "digits",
            slot_type: AMAZON_NUMBER,
            said: "3",
            due: Some(("3", &["3"])),
        },
        Row {
            case: "a spelled number",
            slot_type: AMAZON_NUMBER,
            said: "twenty one",
            due: Some(("21", &["21"])),
        },
        Row {
            case: "words that name no number",
            slot_type: AMAZON_NUMBER,
            said: "gravel",
            due: None,
        },
        Row {
            case: "a type whose values are the words themselves",
            slot_type: AMAZON_ALPHA_NUMERIC,
            said: "A1B2",
            due: Some(("A1B2", &["A1B2"])),
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let bot = built_bot(&emulator, &format!("BuiltInBot{index}"), row.slot_type).await;
        let session = format!("built-in-{index}");

        // The utterance that opens the intent, which leaves the slot to elicit.
        let opened = say(&emulator, &bot, &session, UTTERANCE).await;
        assert_eq!(
            opened.pointer("/sessionState/dialogAction/slotToElicit"),
            Some(&json!(SLOT)),
            "case {case:?}: the opening turn must elicit the slot, got {opened}"
        );

        let answered = say(&emulator, &bot, &session, row.said).await;
        let state = answered
            .get("sessionState")
            .unwrap_or_else(|| panic!("case {case:?}: the turn must report a sessionState"));
        let got = slot_value(state);

        let Some((interpreted, resolved)) = row.due else {
            assert!(
                got.is_none(),
                "case {case:?}: {:?} is no value of {}, so the slot must stay unfilled, \
                 got {got:?}",
                row.said,
                row.slot_type
            );
            // Nothing was captured, so the bot asks again rather than closing.
            assert_eq!(
                answered.pointer("/sessionState/dialogAction/slotToElicit"),
                Some(&json!(SLOT)),
                "case {case:?}: an answer that filled nothing leaves the slot being \
                 elicited, got {answered}"
            );
            continue;
        };

        let (got_interpreted, got_original, got_resolved) = got.clone().unwrap_or_else(|| {
            panic!("case {case:?}: {:?} must fill the slot, got {answered}", row.said)
        });
        assert_eq!(
            (got_interpreted.as_str(), got_original.as_str()),
            (interpreted, row.said),
            "case {case:?}: expected the normalized reading beside the words the user \
             said, got {got:?}"
        );
        let got_resolved_refs: Vec<&str> = got_resolved.iter().map(String::as_str).collect();
        assert_eq!(
            got_resolved_refs.as_slice(),
            resolved,
            "case {case:?}: expected the resolutions {resolved:?} with the interpreted \
             value first, got {got_resolved:?}"
        );

        // ROUND TRIP: the value is the session's, so the conversation reads back
        // with it.
        let read = emulator.send("GET", &bot.session(&session), None).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the session must read back, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let stored = read.json();
        let stored_state = stored
            .get("sessionState")
            .unwrap_or_else(|| panic!("case {case:?}: GetSession must report a sessionState"));
        assert_eq!(
            slot_value(stored_state),
            got,
            "case {case:?}: GetSession must report the value the turn stored, got {stored}"
        );
    }
}
