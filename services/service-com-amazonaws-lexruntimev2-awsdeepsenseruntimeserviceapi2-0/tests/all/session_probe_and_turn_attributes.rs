// SPDX-License-Identifier: CC0-1.0

//! What a client that PROBES a conversation through the four session `@httpLabel`
//! values is told, and what every successful turn of one carries, driven end to
//! end over HTTP.
//!
//! Two rules, each asserted over a dimension of its own:
//!
//! 1. An operation whose whole job is to report or to remove the conversation
//!    stored under `botId`/`botAliasId`/`localeId`/`sessionId` resolves that
//!    SESSION and nothing else, so its refusal always states the session: HTTP
//!    404 `ResourceNotFoundException` carrying "The session for user " + the
//!    `sessionId` the request sent + " doesn’t exist or has expired." (the
//!    apostrophe is U+2019), whatever part of the address names no resource —
//!    never the sentence an address the runtime cannot serve earns from the
//!    calls that need the bot's model. Both refusals are the same status and the
//!    same error shape, so the message is the only discriminator a client has,
//!    and this suite drives it as that client does: as the probe of a
//!    "resume or start" bootstrap, before a session exists, while it does, and
//!    after it is removed.
//! 2. A turn that succeeds reports `requestAttributes` — "the attributes sent in
//!    the request" (`smithy_query(query="operation",operation="RecognizeText")`
//!    gives the member as `StringMap`) — ALWAYS: the map that turn's own request
//!    carried, and the EMPTY map for a turn that carried none, so a client may
//!    read the member without first testing whether it is there. The rows here
//!    span the step of the dialog the turn reached — eliciting the bot's
//!    prompted slot, answering it and closing the intent, and a turn nothing of
//!    the locale matches — since the member is read off the REQUEST and so
//!    cannot depend on where the conversation got to.
//!
//! The bot is the harness's own, authored through the Lex Models V2 control
//! plane, so the intent, its prompted slot and its closing response are the ones
//! a client built.

use serde_json::{json, Value};

use crate::harness::{
    bot_alias_not_valid, session_absent, session_id_forms, Emulator, Reply, LOCALE_NOT_VALID,
};

/// The locale the fixture bot is built in.
const LOCALE: &str = "en_US";

/// The two operations whose whole job is the session stored under the four
/// labels, with the method each binds.
const PROBE_CALLS: [(&str, &str); 2] = [("GetSession", "GET"), ("DeleteSession", "DELETE")];

/// An utterance the harness's bot authors on its intent.
const NAMES_THE_INTENT: &str = "I want to order a pizza";

/// One address a probe is driven against: how much of it names no resource.
struct Address {
    case: &'static str,
    bot_id: String,
    bot_alias_id: String,
    locale_id: String,
}

impl Address {
    fn path(&self, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{}/botLocales/{}/sessions/{session_id}",
            self.bot_id, self.bot_alias_id, self.locale_id
        )
    }
}

/// The addresses that resolve to nothing, beside the bot the control plane
/// built. Every `botId` and `botAliasId` here is ten alphanumeric characters,
/// which is what `BotIdentifier` admits (`@length 10..10`, pattern
/// `^[0-9a-zA-Z]+$`), so no row is refused as malformed input instead.
///
/// The rows differ along WHICH labels name nothing: the bot alone, the alias
/// alone, the locale alone, the whole pair, and the pair together with a locale
/// the service has no record of.
fn unresolvable_addresses(bot_id: &str, alias_id: &str) -> Vec<Address> {
    vec![
        Address {
            case: "a botId nothing was created under",
            bot_id: "AAAAAAAAAA".to_string(),
            bot_alias_id: alias_id.to_string(),
            locale_id: LOCALE.to_string(),
        },
        Address {
            case: "a well-formed botAliasId the bot does not have",
            bot_id: bot_id.to_string(),
            bot_alias_id: "BBBBBBBBBB".to_string(),
            locale_id: LOCALE.to_string(),
        },
        Address {
            case: "a locale the bot has no model for",
            bot_id: bot_id.to_string(),
            bot_alias_id: alias_id.to_string(),
            locale_id: "de_DE".to_string(),
        },
        Address {
            case: "neither id of the pair",
            bot_id: "AAAAAAAAAA".to_string(),
            bot_alias_id: "BBBBBBBBBB".to_string(),
            locale_id: LOCALE.to_string(),
        },
        Address {
            case: "neither id of the pair, in a locale the service does not support",
            bot_id: "0123456789".to_string(),
            bot_alias_id: "ZZZZZZZZZZ".to_string(),
            locale_id: "xx_XX".to_string(),
        },
    ]
}

/// Assert one reply states the absent session: the 404
/// `ResourceNotFoundException` naming the session id the request carried, and
/// neither of the two sentences the runtime words an address it cannot serve
/// with.
fn assert_states_the_absent_session(
    case: &str,
    reply: &Reply,
    session_id: &str,
    address_refusal: &str,
) {
    assert_eq!(
        reply.status,
        404,
        "case {case}: expected HTTP 404, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert!(
        reply.error_type().ends_with("ResourceNotFoundException"),
        "case {case}: expected ResourceNotFoundException, got {:?}",
        reply.error_type()
    );
    let expected = session_absent(session_id);
    let message = reply.error_message();
    assert_eq!(
        message, expected,
        "case {case}: expected {expected:?}, got {message:?}"
    );
    // The discriminator a client branches on: never the address sentences, which
    // belong to the calls that need the bot's runtime model.
    assert_ne!(
        message, address_refusal,
        "case {case}: the refusal must not state the bot address, got {message:?}"
    );
    assert_ne!(
        message, LOCALE_NOT_VALID,
        "case {case}: the refusal must not state the bot locale, got {message:?}"
    );
}

/// RULE 1: whatever part of the address names no resource, a probe of the
/// session stored under the four labels is answered as the session that is not
/// there — over every `sessionId` form the member admits, and with each call
/// driven twice, since neither may change what the next caller is told.
#[tokio::test]
async fn a_probe_of_an_unresolvable_address_states_the_absent_session() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("ProbeAddressBot", &[LOCALE]).await;

    for address in unresolvable_addresses(&bot.bot_id, &bot.alias_id) {
        let address_refusal = bot_alias_not_valid(&address.bot_id, &address.bot_alias_id);
        for (id_case, session_id) in session_id_forms() {
            let path = address.path(&session_id);
            for (operation, method) in PROBE_CALLS {
                for attempt in 1..=2 {
                    let reply = emulator.send(method, &path, None).await;
                    let case = format!(
                        "{:?} with {id_case} on {operation}, try {attempt}",
                        address.case
                    );
                    assert_states_the_absent_session(
                        &case,
                        &reply,
                        &session_id,
                        &address_refusal,
                    );
                }
            }
        }
    }
}

/// RULE 1 as the client uses it: on an address that resolves WHOLE, the same two
/// calls tell "no such conversation" from "this one exists" — the absent-session
/// sentence before anything was stored and after the removal, a served answer in
/// between. That contrast is what makes the sentence a usable bootstrap probe.
#[tokio::test]
async fn the_probe_tells_an_absent_session_from_a_stored_one_at_an_address_that_resolves() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("ProbeBootstrapBot", &[LOCALE]).await;
    let address_refusal = bot_alias_not_valid(&bot.bot_id, &bot.alias_id);

    for (id_case, session_id) in session_id_forms() {
        let path = bot.session_path(&session_id);

        // Nothing is stored yet: both calls state the absent session.
        for (operation, method) in PROBE_CALLS {
            let reply = emulator.send(method, &path, None).await;
            assert_states_the_absent_session(
                &format!("{id_case}: {operation} before the session exists"),
                &reply,
                &session_id,
                &address_refusal,
            );
        }

        let seeded = emulator
            .send(
                "POST",
                &path,
                Some(json!({
                    "sessionState": {
                        "dialogAction": {"type": "Delegate"},
                        "sessionAttributes": {"marker": session_id.clone()},
                    },
                })),
            )
            .await;
        assert_eq!(
            seeded.status,
            200,
            "case {id_case}: PutSession on a resolving address is served, got {} {:?}",
            seeded.status,
            String::from_utf8_lossy(&seeded.body)
        );

        // It exists: the read reports it rather than refusing.
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            read.status,
            200,
            "case {id_case}: the stored session is reported, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        assert_eq!(
            read.json()
                .pointer("/sessionState/sessionAttributes/marker")
                .and_then(Value::as_str),
            Some(session_id.as_str()),
            "case {id_case}: the read reports the session the seed stored, got {:?}",
            read.json()
        );

        let removed = emulator.send("DELETE", &path, None).await;
        assert_eq!(
            removed.status,
            200,
            "case {id_case}: the delete removes the stored session, got {} {:?}",
            removed.status,
            String::from_utf8_lossy(&removed.body)
        );

        // And it is gone: both calls state the absent session again.
        for (operation, method) in PROBE_CALLS {
            let reply = emulator.send(method, &path, None).await;
            assert_states_the_absent_session(
                &format!("{id_case}: {operation} after the removal"),
                &reply,
                &session_id,
                &address_refusal,
            );
        }
    }
}

/// One turn of a conversation: what it says, what `requestAttributes` it carries
/// (`None` to send the member not at all), and the dialog step it reaches.
struct Turn {
    case: &'static str,
    text: &'static str,
    attributes: Option<Value>,
    /// The `dialogAction.type` the answered session state is on, and the
    /// `intent.state` it leaves the intent in — which is what makes the rows
    /// different STEPS rather than repetitions of one.
    step: &'static str,
    intent_state: &'static str,
}

/// The conversations the rule is asserted over, each on a session of its own:
/// the dialog of the harness's bot run to its close — eliciting its slot,
/// putting its confirmation question and closing on the answer — the same dialog
/// opened by a longer utterance, and a conversation of turns nothing of the
/// locale matches. Across the rows the turns send no member at all, the empty
/// map, several attributes, and keys and values outside ASCII.
fn conversations() -> Vec<(&'static str, Vec<Turn>)> {
    vec![
        (
            "the dialog of the bot's own intent, run to its close",
            vec![
                Turn {
                    case: "the turn that elicits the bot's prompted slot",
                    text: NAMES_THE_INTENT,
                    attributes: None,
                    step: "ElicitSlot",
                    intent_state: "InProgress",
                },
                Turn {
                    // The fixture intent authors an `intentConfirmationSetting`,
                    // so a filled slot leaves the bot asking the user to confirm
                    // the intent before it is fulfilled.
                    case: "the turn that answers the elicited slot and reaches the confirmation",
                    text: "large",
                    attributes: Some(json!({})),
                    step: "ConfirmIntent",
                    intent_state: "InProgress",
                },
                Turn {
                    case: "the turn that confirms the intent and closes the dialog",
                    text: "yes",
                    attributes: Some(json!({"channel": "web"})),
                    step: "Close",
                    intent_state: "Fulfilled",
                },
            ],
        ),
        (
            "the same dialog opened by a longer utterance naming the intent",
            vec![Turn {
                case: "a turn whose wording still leaves the prompted slot open",
                text: "I want a large pizza",
                attributes: Some(json!({"channel": "web", "tier": "gold"})),
                step: "ElicitSlot",
                intent_state: "InProgress",
            }],
        ),
        (
            "a conversation of utterances the locale matches nothing of",
            vec![
                Turn {
                    case: "a turn nothing matches, carrying non-ASCII keys and values",
                    text: "what is the weather in reykjavik tomorrow",
                    attributes: Some(json!({"canal": "t\u{e9}l\u{e9}phone", "\u{e9}tape": "2"})),
                    step: "Close",
                    intent_state: "ReadyForFulfillment",
                },
                Turn {
                    case: "a turn nothing matches, sending none",
                    text: "nonsense",
                    attributes: None,
                    step: "Close",
                    intent_state: "ReadyForFulfillment",
                },
            ],
        ),
    ]
}

/// RULE 2: every successful turn reports `requestAttributes` — the map its own
/// request carried, the empty map when it carried none — whatever step of the
/// dialog the turn reached.
#[tokio::test]
async fn every_turn_reports_its_request_attributes_whatever_step_it_reached() {
    let (emulator, bot) = Emulator::with_bot().await;

    for (index, (conversation, turns)) in conversations().into_iter().enumerate() {
        let path = bot.session_path(&format!("turn-attributes-{index}"));

        for (position, turn) in turns.iter().enumerate() {
            let case = format!("{conversation:?} / {:?} (turn {position})", turn.case);
            let mut body = json!({"text": turn.text});
            if let Some(attributes) = &turn.attributes {
                body["requestAttributes"] = attributes.clone();
            }
            let reply = emulator
                .send("POST", &format!("{path}/text"), Some(body))
                .await;
            assert_eq!(
                reply.status,
                200,
                "case {case}: RecognizeText must succeed, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let answered = reply.json();

            // The member is ALWAYS there, and carries this request's own map —
            // the empty one for a request that sent none.
            let expected = turn.attributes.clone().unwrap_or_else(|| json!({}));
            let actual = answered.get("requestAttributes").cloned();
            assert_eq!(
                actual,
                Some(expected.clone()),
                "case {case}: the turn must report {expected} as its requestAttributes, \
                 got {actual:?} in {answered}"
            );

            // And the row really is the step it claims, so the rule is asserted
            // across the dialog rather than at one point of it.
            assert_eq!(
                answered
                    .pointer("/sessionState/dialogAction/type")
                    .and_then(Value::as_str),
                Some(turn.step),
                "case {case}: expected the turn to reach {:?}, got {answered}",
                turn.step
            );
            assert_eq!(
                answered
                    .pointer("/sessionState/intent/state")
                    .and_then(Value::as_str),
                Some(turn.intent_state),
                "case {case}: expected the intent state {:?}, got {answered}",
                turn.intent_state
            );
        }
    }
}
