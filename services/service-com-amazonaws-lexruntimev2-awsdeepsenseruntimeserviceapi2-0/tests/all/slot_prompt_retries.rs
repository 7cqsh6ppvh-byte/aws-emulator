// SPDX-License-Identifier: CC0-1.0

//! What happens when a slot's prompt has asked all it may.
//!
//! The rule under test: `PromptSpecification$maxRetries` is "the maximum number
//! of times the bot tries to elicit a response from the user using this prompt",
//! so one slot is asked for the first time and then re-asked at most that many
//! times. With the slot still unfilled after the last of those asks, the dialog
//! cannot go on: the intent FAILS instead of the bot asking again, and what ends
//! the turn is what the bot authored for a capture that failed
//! (`SlotCaptureSetting$failureResponse`) — that response, sent by the failed
//! intent, or, where the slot authored none, the locale's fallback intent, which
//! takes the turn and is the intent the conversation is then on.
//!
//! Asserted over a TABLE whose rows differ in how many retries the prompt allows
//! (the first ask alone, one retry, two) and in whether the slot authors a
//! failure response, with the turn-by-turn walk of the dialog driven through
//! `RecognizeText` and read back through `GetSession` for every row.

use serde_json::{json, Value};

use crate::harness::{Emulator, DRAFT, TEST_ALIAS};

/// The intent the fixture declares, and the utterance that reaches it.
const INTENT: &str = "OrderPizza";
const UTTERANCE: &str = "I want to order a pizza";

/// The slot of that intent, the message its prompt asks with, and the one value
/// its slot type declares — so an answer that is not that value resolves to
/// nothing and leaves the slot unfilled.
const SLOT: &str = "Size";
const SLOT_PROMPT: &str = "What size pizza would you like?";
const SLOT_VALUE: &str = "large";

/// An answer the slot type resolves nothing for: the slot stays unfilled, which
/// is what makes the bot ask again.
const UNRESOLVED_ANSWER: &str = "whatever you think";

/// The message the slot's `slotCaptureSetting.failureResponse` sends, for the
/// rows that author one.
const GIVE_UP_MESSAGE: &str = "Sorry, I could not get the size.";

/// The locale every row is built in.
const LOCALE: &str = "en_US";

/// The name Amazon Lex gives the intent it adds to every locale, which takes the
/// turn when the bot authored nothing for a failed capture.
const FALLBACK_INTENT: &str = "FallbackIntent";

/// `ReadyForFulfillment`: the state an intent with nothing left to elicit and no
/// closing response of its own reaches — the fixture's fallback intent authors
/// none.
const READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";

/// One row: how many retries the slot's prompt allows, and whether the slot
/// authors a response for a capture that failed.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    max_retries: i64,
    failure_response: bool,
}

/// The table: both ends of the asks a prompt may make, each with and without a
/// response authored for the failure.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no retry at all, and nothing authored for the failure",
            max_retries: 0,
            failure_response: false,
        },
        Row {
            case: "no retry at all, with a failure response",
            max_retries: 0,
            failure_response: true,
        },
        Row {
            case: "one retry, and nothing authored for the failure",
            max_retries: 1,
            failure_response: false,
        },
        Row {
            case: "one retry, with a failure response",
            max_retries: 1,
            failure_response: true,
        },
        Row {
            case: "two retries, with a failure response",
            max_retries: 2,
            failure_response: true,
        },
        Row {
            case: "two retries, and nothing authored for the failure",
            max_retries: 2,
            failure_response: false,
        },
    ]
}

/// Build a bot whose one intent has one required slot, prompted with `row`'s
/// retries and failure response, elicited against a slot type that resolves only
/// [`SLOT_VALUE`]. Answers the `botId` the control plane minted.
async fn fixture(emulator: &Emulator, row: Row) -> String {
    let bot_id = emulator.create_bot(&format!("RetryBot{}", row.max_retries)).await;
    emulator.create_locale(&bot_id, LOCALE).await;
    let prefix = format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales/{LOCALE}");

    // A slot type with a closed value list, resolved by `TopResolution` — "what
    // the user said must be a declared value or a synonym of one" — so an answer
    // outside it fills nothing.
    let slot_type = emulator
        .send_control_plane(
            "PUT",
            &format!("{prefix}/slottypes"),
            Some(json!({
                "slotTypeName": "PizzaSize",
                "valueSelectionSetting": {"resolutionStrategy": "TopResolution"},
                "slotTypeValues": [{"sampleValue": {"value": SLOT_VALUE}}],
            })),
        )
        .await;
    assert_eq!(
        slot_type.status,
        200,
        "case {:?}: expected CreateSlotType to answer 200, got {} {:?}",
        row.case,
        slot_type.status,
        String::from_utf8_lossy(&slot_type.body)
    );
    let slot_type_id = slot_type
        .json()
        .get("slotTypeId")
        .and_then(Value::as_str)
        .expect("CreateSlotType reports the slotTypeId it minted")
        .to_string();

    let authored = json!({
        "intentName": INTENT,
        "sampleUtterances": [{"utterance": UTTERANCE}],
    });
    let intent = emulator
        .send_control_plane("PUT", &format!("{prefix}/intents"), Some(authored.clone()))
        .await;
    assert_eq!(
        intent.status,
        200,
        "case {:?}: expected CreateIntent to answer 200, got {} {:?}",
        row.case,
        intent.status,
        String::from_utf8_lossy(&intent.body)
    );
    let intent_id = intent
        .json()
        .get("intentId")
        .and_then(Value::as_str)
        .expect("CreateIntent reports the intentId it minted")
        .to_string();

    let mut elicitation = json!({
        "slotConstraint": "Required",
        "promptSpecification": {
            "messageGroups": [{"message": {"plainTextMessage": {"value": SLOT_PROMPT}}}],
            "maxRetries": row.max_retries,
        },
    });
    if row.failure_response {
        elicitation["slotCaptureSetting"] = json!({
            "failureResponse": {
                "messageGroups": [{
                    "message": {"plainTextMessage": {"value": GIVE_UP_MESSAGE}},
                }],
            },
        });
    }
    let slot = emulator
        .send_control_plane(
            "PUT",
            &format!("{prefix}/intents/{intent_id}/slots"),
            Some(json!({
                "slotName": SLOT,
                "slotTypeId": slot_type_id,
                "valueElicitationSetting": elicitation,
            })),
        )
        .await;
    assert_eq!(
        slot.status,
        200,
        "case {:?}: expected CreateSlot to answer 200, got {} {:?}",
        row.case,
        slot.status,
        String::from_utf8_lossy(&slot.body)
    );
    let slot_id = slot
        .json()
        .get("slotId")
        .and_then(Value::as_str)
        .expect("CreateSlot reports the slotId it minted")
        .to_string();

    // Every slot has to be ordered by the intent's `slotPriorities` for the
    // locale to build, and ordering them replaces the intent.
    let mut update = authored;
    update["slotPriorities"] = json!([{"priority": 1, "slotId": slot_id}]);
    let updated = emulator
        .send_control_plane("PUT", &format!("{prefix}/intents/{intent_id}"), Some(update))
        .await;
    assert_eq!(
        updated.status,
        200,
        "case {:?}: expected UpdateIntent to answer 200, got {} {:?}",
        row.case,
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );
    emulator.build_locale(&bot_id, LOCALE).await;
    bot_id
}

/// The `sessionState.intent` of a reply, and the contents of its messages.
fn reported(reply: &Value) -> (Value, Vec<String>) {
    let intent = reply
        .pointer("/sessionState/intent")
        .cloned()
        .unwrap_or(Value::Null);
    let messages = reply
        .get("messages")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("content").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    (intent, messages)
}

/// The name and state of a reported intent.
fn named(intent: &Value) -> (String, String) {
    let text = |member: &str| {
        intent
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    (text("name"), text("state"))
}

#[tokio::test]
async fn a_prompt_asks_at_most_its_retries_before_the_intent_fails() {
    for row in rows() {
        let emulator = Emulator::new();
        let bot_id = fixture(&emulator, row).await;
        let session = format!("retries-{}-{}", row.max_retries, row.failure_response);
        let path =
            format!("/bots/{bot_id}/botAliases/{TEST_ALIAS}/botLocales/{LOCALE}/sessions/{session}");

        // The asks the prompt may make: the first one, then one per retry. Each
        // of them leaves the dialog eliciting the slot, with the prompt sent and
        // the intent in progress.
        let asks = usize::try_from(row.max_retries).expect("a row's retries are not negative") + 1;
        for ask in 0..asks {
            let said = if ask == 0 { UTTERANCE } else { UNRESOLVED_ANSWER };
            let reply = emulator
                .send(
                    "POST",
                    &format!("{path}/text"),
                    Some(json!({"text": said})),
                )
                .await;
            assert_eq!(
                reply.status,
                200,
                "case {:?}: ask {ask} must be answered 200, got {} {:?}",
                row.case,
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let body = reply.json();
            let (intent, messages) = reported(&body);
            assert_eq!(
                named(&intent),
                (INTENT.to_string(), "InProgress".to_string()),
                "case {:?}: ask {ask} elicits the slot of {INTENT}, got {intent:?}",
                row.case
            );
            assert_eq!(
                body.pointer("/sessionState/dialogAction/type")
                    .and_then(Value::as_str),
                Some("ElicitSlot"),
                "case {:?}: ask {ask} must elicit the slot, got {body}",
                row.case
            );
            assert_eq!(
                messages,
                vec![SLOT_PROMPT.to_string()],
                "case {:?}: ask {ask} sends the slot's prompt, got {messages:?}",
                row.case
            );
        }

        // One answer past the last ask: the prompt has asked all it may, so the
        // dialog fails rather than asking again.
        let reply = emulator
            .send(
                "POST",
                &format!("{path}/text"),
                Some(json!({"text": UNRESOLVED_ANSWER})),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {:?}: the spent turn must be answered 200, got {} {:?}",
            row.case,
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let body = reply.json();
        let (intent, messages) = reported(&body);
        assert_eq!(
            body.pointer("/sessionState/dialogAction/type")
                .and_then(Value::as_str),
            Some("Close"),
            "case {:?}: the spent turn elicits nothing further, got {body}",
            row.case
        );

        let owed_intent = if row.failure_response {
            (INTENT.to_string(), "Failed".to_string())
        } else {
            (FALLBACK_INTENT.to_string(), READY_FOR_FULFILLMENT.to_string())
        };
        let owed_messages = if row.failure_response {
            vec![GIVE_UP_MESSAGE.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            named(&intent),
            owed_intent,
            "case {:?}: expected the spent turn on {owed_intent:?}, got {intent:?}",
            row.case
        );
        assert_eq!(
            messages, owed_messages,
            "case {:?}: expected the spent turn to say {owed_messages:?}, got {messages:?}",
            row.case
        );

        // The turn that interpreted the answer still reports the intent it was
        // answering, in the state that dialog ended in.
        let interpreted = body
            .get("interpretations")
            .and_then(Value::as_array)
            .and_then(|entries| entries.first())
            .and_then(|entry| entry.get("intent"))
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            named(&interpreted),
            (INTENT.to_string(), "Failed".to_string()),
            "case {:?}: the utterance is interpreted as the failed dialog, got {interpreted:?}",
            row.case
        );

        // ROUND TRIP: a later read of the session reports what the turn left.
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            read.status,
            200,
            "case {:?}: expected GetSession to answer 200, got {} {:?}",
            row.case,
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let stored = read
            .json()
            .pointer("/sessionState/intent")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            named(&stored),
            owed_intent,
            "case {:?}: GetSession must report {owed_intent:?}, got {stored:?}",
            row.case
        );

        // A failed dialog is OVER: the next utterance that matches nothing is
        // not another answer to a prompt the intent is no longer asking, so the
        // locale's fallback intent takes it instead of the elicitation starting
        // again.
        let after = emulator
            .send(
                "POST",
                &format!("{path}/text"),
                Some(json!({"text": UNRESOLVED_ANSWER})),
            )
            .await;
        assert_eq!(
            after.status,
            200,
            "case {:?}: the turn after the failure must be answered 200, got {} {:?}",
            row.case,
            after.status,
            String::from_utf8_lossy(&after.body)
        );
        let (followed, _) = reported(&after.json());
        assert_eq!(
            named(&followed),
            (
                FALLBACK_INTENT.to_string(),
                READY_FOR_FULFILLMENT.to_string()
            ),
            "case {:?}: the turn after the failure is the fallback intent's, got {followed:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn an_answer_that_resolves_within_the_asks_fills_the_slot_instead() {
    // The same table: while an ask is still owed, an answer the slot type
    // resolves fills the slot and the dialog closes on the intent — the bound is
    // on the ASKS, not on the turns of the conversation.
    for row in rows() {
        let emulator = Emulator::new();
        let bot_id = fixture(&emulator, row).await;
        let session = format!("filled-{}-{}", row.max_retries, row.failure_response);
        let path =
            format!("/bots/{bot_id}/botAliases/{TEST_ALIAS}/botLocales/{LOCALE}/sessions/{session}");

        let opening = emulator
            .send(
                "POST",
                &format!("{path}/text"),
                Some(json!({"text": UTTERANCE})),
            )
            .await;
        assert_eq!(
            opening.status,
            200,
            "case {:?}: the opening turn must be answered 200, got {} {:?}",
            row.case,
            opening.status,
            String::from_utf8_lossy(&opening.body)
        );

        let answered = emulator
            .send(
                "POST",
                &format!("{path}/text"),
                Some(json!({"text": SLOT_VALUE})),
            )
            .await;
        assert_eq!(
            answered.status,
            200,
            "case {:?}: the answered turn must be answered 200, got {} {:?}",
            row.case,
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
        let body = answered.json();
        let (intent, _) = reported(&body);
        let (name, state) = named(&intent);
        assert_eq!(
            name, INTENT,
            "case {:?}: a resolved answer keeps the dialog on {INTENT}, got {intent:?}",
            row.case
        );
        assert_ne!(
            state, "Failed",
            "case {:?}: a resolved answer does not fail the intent, got {intent:?}",
            row.case
        );
        assert_eq!(
            body.pointer("/sessionState/intent/slots")
                .and_then(|slots| slots.pointer(&format!("/{SLOT}/value/interpretedValue")))
                .and_then(Value::as_str),
            Some(SLOT_VALUE),
            "case {:?}: the answer fills the slot it was asked for, got {body}",
            row.case
        );
    }
}
