// SPDX-License-Identifier: CC0-1.0

//! Whether the ALIAS a session call is addressed through leaves the addressed
//! locale available, driven end to end over HTTP.
//!
//! The rule, one level above the reported case (a `GetSession` that answered the
//! absent session for every address it could not resolve):
//!
//! > Every call that needs the bot's runtime MODEL — `PutSession`, `RecognizeText`
//! > and `RecognizeUtterance` — resolves the address the first three labels name:
//! > the `botId`/`botAliasId` pair against the aliases of that bot, then the
//! > addressed locale against that alias. A locale the alias holds a setting for
//! > that disables it, and a locale the version behind the alias holds no built
//! > model for, are HTTP 404 `ResourceNotFoundException` with the BotId/BotLocale
//! > sentence, while a pair that is no alias of that bot is the sentence naming the
//! > two ids. `GetSession` and `DeleteSession` resolve the SESSION their four
//! > labels key instead, so at EVERY one of those addresses they answer the
//! > absent-session sentence and touch nothing.
//!
//! The alias half of the address is the model's own:
//! `smithy_query(query="shape",shape="BotAliasLocaleSettings")` (Lex Models V2)
//! documents `enabled` as "Determines whether the locale is enabled for the bot.
//! If the value is `false`, the locale isn't available for use", and `GetSession`
//! and `DeleteSession` both document the condition
//! (`smithy_query(query="doc",shape="GetSession")`: "If the locale doesn't exist
//! or is not enabled for the alias, you receive a BadRequestException").
//!
//! The rows span what the rule generalises over:
//!
//! * how the alias treats the addressed locale: a setting that disables it, a
//!   setting that enables it, a settings map that names ANOTHER locale and not
//!   this one, and an alias carrying no settings at all (the alias Amazon Lex
//!   keeps for testing a bot) — so what decides is the setting for the locale
//!   addressed and not the presence of settings;
//! * the locale addressed, over two the bot built, so neither answer can come
//!   from a locale id the runtime singles out;
//! * every operation the four labels address, since what each resolves — the
//!   address, or the session the four labels key — is what it answers;
//! * and, against the same alias, the whole round trip through the locale it
//!   enables: seeded, reported, removed and then reported absent.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{
    bot_alias_not_valid as alias_not_valid, session_absent, Emulator, LOCALE_NOT_VALID, TEST_ALIAS,
};

/// The two locales every fixture bot here builds, so a row's answer follows from
/// the alias's setting for the locale addressed rather than from which locale it
/// is.
const LOCALES: [&str; 2] = ["en_US", "de_DE"];

/// The text `requestContentType` `RecognizeUtterance` accepts.
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// One operation addressed to a session: the two that report or remove the
/// session held under the four labels, the one that seeds it, and the two
/// encodings of one turn. Every row below is applied to all five, so what is
/// asserted is the resolution they share.
#[derive(Debug, Clone, Copy)]
enum Call {
    GetSession,
    DeleteSession,
    PutSession,
    RecognizeText,
    RecognizeUtterance,
}

impl Call {
    fn name(self) -> &'static str {
        match self {
            Self::GetSession => "GetSession",
            Self::DeleteSession => "DeleteSession",
            Self::PutSession => "PutSession",
            Self::RecognizeText => "RecognizeText",
            Self::RecognizeUtterance => "RecognizeUtterance",
        }
    }

    /// Does this call answer from a session that is already STORED? The read and
    /// the delete do, so on an address that resolves and holds nothing they
    /// report the session that is not there, while the other three start the
    /// session they address and are served.
    fn answers_from_a_stored_session(self) -> bool {
        matches!(self, Self::GetSession | Self::DeleteSession)
    }

    /// Send this call against `path`, with a body its own model accepts and a
    /// dialog state the fixture locale defines, so nothing but the addressing can
    /// refuse it.
    async fn send(self, emulator: &Emulator, path: &str) -> crate::harness::Reply {
        match self {
            Self::GetSession => emulator.send("GET", path, None).await,
            Self::DeleteSession => emulator.send("DELETE", path, None).await,
            Self::PutSession => {
                emulator
                    .send(
                        "POST",
                        path,
                        Some(json!({"sessionState": {"dialogAction": {"type": "Delegate"}}})),
                    )
                    .await
            }
            Self::RecognizeText => {
                emulator
                    .send(
                        "POST",
                        &format!("{path}/text"),
                        Some(json!({"text": "I want to order a pizza"})),
                    )
                    .await
            }
            Self::RecognizeUtterance => {
                emulator
                    .send_raw(
                        "POST",
                        &format!("{path}/utterance"),
                        Bytes::from_static(b"I want to order a pizza"),
                        TEXT_REQUEST_CONTENT_TYPE,
                        &[],
                    )
                    .await
            }
        }
    }
}

/// EVERY operation this service binds to a session address.
fn session_calls() -> [Call; 5] {
    [
        Call::GetSession,
        Call::DeleteSession,
        Call::PutSession,
        Call::RecognizeText,
        Call::RecognizeUtterance,
    ]
}

/// What a row's address resolves to, and therefore what every call carrying it
/// is answered with.
#[derive(Debug, Clone, Copy)]
enum Resolution {
    /// The alias leaves the addressed locale unavailable, so there is no model
    /// behind the address: the BotId/BotLocale sentence.
    LocaleNotServable,
    /// The whole address resolves, so the SESSION is the subject.
    Resolves,
}

/// Create an alias of `bot_id` with `settings` as its `botAliasLocaleSettings`,
/// through the control plane as a client drives it, and answer the `botAliasId`
/// it minted.
async fn alias_with_settings(
    emulator: &Emulator,
    bot_id: &str,
    alias_name: &str,
    settings: Value,
) -> String {
    let reply = emulator
        .send_control_plane(
            "PUT",
            &format!("/bots/{bot_id}/botaliases"),
            Some(json!({
                "botAliasName": alias_name,
                "botAliasLocaleSettings": settings,
            })),
        )
        .await;
    assert_eq!(
        reply.status,
        202,
        "case {alias_name:?}: CreateBotAlias expected 202, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let alias_id = reply
        .json()
        .get("botAliasId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {alias_name:?}: CreateBotAlias reports the botAliasId it minted, got {:?}", reply.json()))
        .to_string();
    // The alias leaves `Creating` for `Available` once the clock the control
    // plane runs on has moved, which is what a client would wait for.
    emulator.settle_control_plane();
    alias_id
}

/// The session URI for one address.
fn session_path(bot_id: &str, alias_id: &str, locale_id: &str, session_id: &str) -> String {
    format!("/bots/{bot_id}/botAliases/{alias_id}/botLocales/{locale_id}/sessions/{session_id}")
}

/// RULE: the alias's own setting for the addressed locale decides whether the
/// address resolves at all for the three calls that need the bot's model — a
/// disabling setting is the BotId/BotLocale sentence, while an enabling setting, a
/// settings map that does not name the locale, and an alias with no settings all
/// resolve — and the read and the delete answer the SESSION their labels key
/// whichever of the two it is.
#[tokio::test]
async fn the_aliass_setting_for_the_addressed_locale_decides_whether_the_address_resolves() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("AliasLocaleBot", &LOCALES).await;

    // One alias naming both locales, one naming only the second — so a locale a
    // settings map omits is driven too — and the test alias, which carries none.
    let both = alias_with_settings(
        &emulator,
        &bot.bot_id,
        "BothLocalesAlias",
        json!({
            LOCALES[0]: {"enabled": false},
            LOCALES[1]: {"enabled": true},
        }),
    )
    .await;
    let only_second = alias_with_settings(
        &emulator,
        &bot.bot_id,
        "SecondLocaleAlias",
        json!({LOCALES[1]: {"enabled": false}}),
    )
    .await;

    // (case, botAliasId, localeId, what the address resolves to)
    let rows: Vec<(&str, &str, &str, Resolution)> = vec![
        (
            "a setting that disables the addressed locale",
            both.as_str(),
            LOCALES[0],
            Resolution::LocaleNotServable,
        ),
        (
            "a setting that enables the addressed locale",
            both.as_str(),
            LOCALES[1],
            Resolution::Resolves,
        ),
        (
            "a settings map whose only entry disables the addressed locale",
            only_second.as_str(),
            LOCALES[1],
            Resolution::LocaleNotServable,
        ),
        (
            "a settings map that names another locale and not this one",
            only_second.as_str(),
            LOCALES[0],
            Resolution::Resolves,
        ),
        (
            "an alias carrying no settings at all, first locale",
            TEST_ALIAS,
            LOCALES[0],
            Resolution::Resolves,
        ),
        (
            "an alias carrying no settings at all, second locale",
            TEST_ALIAS,
            LOCALES[1],
            Resolution::Resolves,
        ),
    ];

    for (index, (case, alias_id, locale_id, resolution)) in rows.iter().enumerate() {
        for call in session_calls() {
            // A session id of its own per row and call, so nothing one call
            // stored decides what the next is answered.
            let session_id = format!("alias-{index}-{}", call.name());
            let path = session_path(&bot.bot_id, alias_id, locale_id, &session_id);
            let reply = call.send(&emulator, &path).await;
            let case = format!("{case:?} in {locale_id} on {}", call.name());

            match resolution {
                // The read and the delete key the session by the four labels, so an
                // address the alias leaves unavailable holds no session for them
                // either: the absent-session sentence, whatever the alias says.
                Resolution::LocaleNotServable if call.answers_from_a_stored_session() => {
                    assert_eq!(
                        reply.status,
                        404,
                        "case {case}: expected HTTP 404, got {} {:?}",
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                    let message = reply.error_message();
                    let expected = session_absent(&session_id);
                    assert_eq!(
                        message, expected,
                        "case {case}: expected {expected:?}, got {message:?}"
                    );
                }
                Resolution::LocaleNotServable => {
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
                    let message = reply.error_message();
                    assert_eq!(
                        message, LOCALE_NOT_VALID,
                        "case {case}: expected {LOCALE_NOT_VALID:?}, got {message:?}"
                    );

                    // The refusal came before the store: the same session id on
                    // an address that resolves holds nothing, and there the
                    // ABSENT-SESSION sentence is what answers.
                    let read = emulator
                        .send(
                            "GET",
                            &session_path(&bot.bot_id, TEST_ALIAS, locale_id, &session_id),
                            None,
                        )
                        .await;
                    assert_eq!(
                        (read.status, read.error_message().as_str()),
                        (404, session_absent(&session_id).as_str()),
                        "case {case}: the refused call must leave no session behind, got {} {:?}",
                        read.status,
                        String::from_utf8_lossy(&read.body)
                    );
                }
                Resolution::Resolves if call.answers_from_a_stored_session() => {
                    // The address resolved, so what is answered names the
                    // session nothing stored there.
                    assert_eq!(
                        reply.status,
                        404,
                        "case {case}: expected HTTP 404, got {} {:?}",
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                    let message = reply.error_message();
                    let expected = session_absent(&session_id);
                    assert_eq!(
                        message, expected,
                        "case {case}: expected {expected:?}, got {message:?}"
                    );
                }
                Resolution::Resolves => {
                    assert_eq!(
                        reply.status,
                        200,
                        "case {case}: a resolving address is served, got {} {:?}",
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                }
            }
        }
    }
}

/// RULE's other side: the locale an alias ENABLES withholds nothing — a session
/// seeded through it is reported, removed and then reported absent — while the
/// locale the same alias disables is refused as the address by the calls that need
/// the bot's model, and answers the absent session to the read and the delete, for
/// the very same session id.
#[tokio::test]
async fn an_enabled_locale_round_trips_while_the_disabled_one_serves_no_session() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("AliasRoundTripBot", &LOCALES).await;
    let alias = alias_with_settings(
        &emulator,
        &bot.bot_id,
        "RoundTripAlias",
        json!({
            LOCALES[0]: {"enabled": false},
            LOCALES[1]: {"enabled": true},
        }),
    )
    .await;

    let session_id = "round.trip:session-1";
    let enabled = session_path(&bot.bot_id, &alias, LOCALES[1], session_id);
    let disabled = session_path(&bot.bot_id, &alias, LOCALES[0], session_id);

    let seeded = emulator
        .send(
            "POST",
            &enabled,
            Some(json!({
                "sessionState": {
                    "dialogAction": {"type": "Delegate"},
                    "sessionAttributes": {"marker": "enabled"},
                },
            })),
        )
        .await;
    assert_eq!(
        seeded.status,
        200,
        "case the enabled locale: PutSession is served, got {} {:?}",
        seeded.status,
        String::from_utf8_lossy(&seeded.body)
    );

    let read = emulator.send("GET", &enabled, None).await;
    assert_eq!(
        read.status,
        200,
        "case the enabled locale: the stored session is reported, got {} {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    let stored = read.json();
    assert_eq!(
        stored
            .pointer("/sessionState/sessionAttributes/marker")
            .and_then(Value::as_str),
        Some("enabled"),
        "case the enabled locale: expected the attributes the seed stored, got {stored:?}"
    );

    // The SAME session id, through the SAME alias, in the locale it disables: the
    // read and the delete answer the session their labels key — nothing is stored
    // under those four — and neither reports the session the enabled locale holds.
    for (operation, method) in [("GetSession", "GET"), ("DeleteSession", "DELETE")] {
        let refused = emulator.send(method, &disabled, None).await;
        let case = format!("the disabled locale on {operation}");
        assert_eq!(
            refused.status,
            404,
            "case {case}: expected HTTP 404, got {} {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        let message = refused.error_message();
        let expected = session_absent(session_id);
        assert_eq!(
            message, expected,
            "case {case}: expected {expected:?}, got {message:?}"
        );
    }

    // And a call that needs the bot's model IS refused as the address there, which
    // is what tells the two conditions apart.
    let seeded_disabled = emulator
        .send(
            "POST",
            &disabled,
            Some(json!({"sessionState": {"dialogAction": {"type": "Delegate"}}})),
        )
        .await;
    assert_eq!(
        (
            seeded_disabled.status,
            seeded_disabled.error_message().as_str()
        ),
        (404, LOCALE_NOT_VALID),
        "case the disabled locale on PutSession: expected the address refused, got {} {:?}",
        seeded_disabled.status,
        String::from_utf8_lossy(&seeded_disabled.body)
    );

    let removed = emulator.send("DELETE", &enabled, None).await;
    assert_eq!(
        removed.status,
        200,
        "case the enabled locale: the delete removes the session, got {} {:?}",
        removed.status,
        String::from_utf8_lossy(&removed.body)
    );
    let gone = emulator.send("GET", &enabled, None).await;
    assert_eq!(
        (gone.status, gone.error_message().as_str()),
        (404, session_absent(session_id).as_str()),
        "case the enabled locale after the delete: expected the absent session, got {} {:?}",
        gone.status,
        String::from_utf8_lossy(&gone.body)
    );
}

/// One of the conditions resolving a session address can hit, and the sentence
/// the calls that need the bot's model state it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Condition {
    /// The `botId`/`botAliasId` pair is no alias of that bot.
    UnknownAlias,
    /// The pair resolves, but the locale is not one the runtime can serve: the
    /// bot holds no such locale, or the addressed alias disables it.
    LocaleNotValid,
    /// The whole address resolves, so a call that needs the model is served.
    Resolves,
}

impl Condition {
    fn label(self) -> &'static str {
        match self {
            Self::UnknownAlias => "a pair that is no alias of that bot",
            Self::LocaleNotValid => "a locale the runtime cannot serve",
            Self::Resolves => "an address that resolves whole",
        }
    }

    /// The sentence a call that needs the bot's model states this condition in,
    /// and `None` where that call is served instead.
    fn sentence(self, bot_id: &str, bot_alias_id: &str) -> Option<String> {
        match self {
            Self::UnknownAlias => Some(alias_not_valid(bot_id, bot_alias_id)),
            Self::LocaleNotValid => Some(LOCALE_NOT_VALID.to_string()),
            Self::Resolves => None,
        }
    }
}

/// RULE's consequence for a caller: a session READ answers ONE sentence — the
/// session its four labels key — whichever condition the address would have hit,
/// while a call that needs the bot's model states each address condition in its
/// own words. So a client probing whether a conversation exists reads "no such
/// session" and learns a misconfigured address from the calls that need the model.
#[tokio::test]
async fn a_session_read_answers_the_session_while_the_model_calls_name_the_address() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("DistinctRefusalBot", &LOCALES).await;
    let alias = alias_with_settings(
        &emulator,
        &bot.bot_id,
        "DistinctRefusalAlias",
        json!({LOCALES[0]: {"enabled": false}}),
    )
    .await;
    let session_id = "distinct-refusals-1";

    // (case, botId, botAliasId, localeId, the condition resolving that address
    // hits) — two addresses per refusing condition, so neither answer can come
    // from one address's particulars.
    let rows: Vec<(&str, String, String, &str, Condition)> = vec![
        (
            "a botId nothing was created under",
            "AAAAAAAAAA".to_string(),
            TEST_ALIAS.to_string(),
            LOCALES[0],
            Condition::UnknownAlias,
        ),
        (
            "a well-formed botAliasId the bot does not have",
            bot.bot_id.clone(),
            "BBBBBBBBBB".to_string(),
            LOCALES[0],
            Condition::UnknownAlias,
        ),
        (
            "a locale the bot has no record for",
            bot.bot_id.clone(),
            TEST_ALIAS.to_string(),
            "fr_FR",
            Condition::LocaleNotValid,
        ),
        (
            "a locale the addressed alias disables",
            bot.bot_id.clone(),
            alias.clone(),
            LOCALES[0],
            Condition::LocaleNotValid,
        ),
        (
            "an address that resolves whole, holding no session",
            bot.bot_id.clone(),
            TEST_ALIAS.to_string(),
            LOCALES[0],
            Condition::Resolves,
        ),
    ];

    for (case, bot_id, alias_id, locale_id, condition) in rows.iter() {
        let path = session_path(bot_id, alias_id, locale_id, session_id);
        // The read and the delete: the session their labels key, every row.
        let absent = session_absent(session_id);
        for (operation, method) in [("GetSession", "GET"), ("DeleteSession", "DELETE")] {
            let reply = emulator.send(method, &path, None).await;
            let case = format!("{case:?} on {operation}");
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
            let message = reply.error_message();
            assert_eq!(
                message, absent,
                "case {case}: expected {absent:?}, got {message:?}"
            );
        }

        // The call that needs the bot's model: the address condition in its own
        // words, which is neither the other condition's nor the session's.
        let seeded = emulator
            .send(
                "POST",
                &path,
                Some(json!({"sessionState": {"dialogAction": {"type": "Delegate"}}})),
            )
            .await;
        let case = format!("{case:?} on PutSession");
        match condition.sentence(bot_id, alias_id) {
            Some(expected) => {
                assert_eq!(
                    (seeded.status, seeded.error_message()),
                    (404, expected.clone()),
                    "case {case}: expected {} stated as {expected:?}, got {} {:?}",
                    condition.label(),
                    seeded.status,
                    String::from_utf8_lossy(&seeded.body)
                );
                assert_ne!(
                    expected, absent,
                    "case {case}: the address sentence must differ from the session's, got \
                     {expected:?} for both"
                );
            }
            None => {
                assert_eq!(
                    seeded.status,
                    200,
                    "case {case}: a resolving address is served, got {} {:?}",
                    seeded.status,
                    String::from_utf8_lossy(&seeded.body)
                );
            }
        }
    }
}
