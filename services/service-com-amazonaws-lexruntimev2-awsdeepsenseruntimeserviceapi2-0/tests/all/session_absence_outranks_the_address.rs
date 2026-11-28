// SPDX-License-Identifier: CC0-1.0

//! What a call that REPORTS or REMOVES a session answers when the address it
//! carries resolves to nothing at all, driven end to end over HTTP.
//!
//! The rule, one level above the recorded case (a `GetSession` and a
//! `DeleteSession` on a well-formed `botId`/`botAliasId` pair nothing was created
//! under, for a session id nothing had stored):
//!
//! > `GetSession` and `DeleteSession` resolve the session held under the WHOLE
//! > four-label address and nothing else, so what they answer is a function of
//! > that session alone: a key no live session is stored under is HTTP 404
//! > `ResourceNotFoundException` carrying the sentence Amazon Lex V2 states an
//! > absent session in — "The session for user " + the `sessionId` the request
//! > carried + " doesn\u{2019}t exist or has expired.", with U+2019 as the
//! > apostrophe — whatever the other three labels name, and whether the session
//! > was never stored or was dropped by the sweep of the span a session survives
//! > without a request.
//!
//! `session_report_resolves_the_session.rs` spans the rows where exactly ONE
//! label of the address names nothing. The rows here span what is left of the
//! class:
//!
//! * addresses where SEVERAL labels name nothing at once — neither id of the
//!   pair, and neither id together with a locale the service has no record of —
//!   beside the fully resolving address as the control, so the answer is shown
//!   not to depend on how much of the address resolves;
//! * both operations the four labels address this way, each called TWICE: a
//!   report changes nothing a later caller sees, and a teardown of a session that
//!   is not there stays a report of the session that is not there;
//! * the `sessionId` forms the member admits
//!   (`smithy_query(query="shape",shape="SessionId")`: `@length 2..100`, pattern
//!   `^[0-9a-zA-Z._:-]+$`) — at both ends of its length and over each character
//!   class;
//! * and a session that WAS stored under a resolving address and has gone idle.
//!
//! Every row asserts the message EXACTLY, which is what states that it carries no
//! part of the address: the two sentences this service refuses an address with
//! both name what the request addressed, and neither can pass for the sentence
//! asserted here.

use serde_json::json;

use crate::harness::{session_absent, session_id_forms as session_ids, Emulator, TEST_ALIAS};

/// The locale the fixture bot is built in.
const LOCALE: &str = "en_US";

/// The two operations addressed to a session that answer from one already
/// stored, with the method each binds.
const REPORTING_CALLS: [(&str, &str); 2] = [("GetSession", "GET"), ("DeleteSession", "DELETE")];

/// Assert one reply is the absent-session refusal for `session_id`: the status,
/// the error class and the whole sentence, which is what leaves no room for a
/// statement about the address the request carried.
fn assert_absent_session(case: &str, reply: &crate::harness::Reply, session_id: &str) {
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
    let expected = session_absent(session_id);
    assert_eq!(
        message, expected,
        "case {case}: expected {expected:?}, got {message:?}"
    );
}

/// RULE: however many labels of the address name nothing, both calls that answer
/// from a stored session report the SESSION that is not there — and report it
/// again, unchanged, when the same call is repeated.
#[tokio::test]
async fn an_address_resolving_to_nothing_is_still_the_absent_session() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("SessionAbsenceBot", &[LOCALE]).await;

    // (case, botId, botAliasId, localeId). Every botId is ten alphanumeric
    // characters, which is what `BotIdentifier` admits (`@length 10..10`,
    // `@pattern ^[0-9a-zA-Z]+$`), so no row is refused as malformed input.
    let rows: Vec<(&str, String, String, String)> = vec![
        (
            "neither id of the pair names anything, in a locale the service knows",
            "AAAAAAAAAA".to_string(),
            "BBBBBBBBBB".to_string(),
            LOCALE.to_string(),
        ),
        (
            "neither id names anything, in another locale the service knows",
            "0123456789".to_string(),
            "ZZZZZZZZZZ".to_string(),
            "de_DE".to_string(),
        ),
        (
            "neither id names anything, in a locale outside the ones the service supports",
            "9999999999".to_string(),
            "0000000000".to_string(),
            "xx_XX".to_string(),
        ),
        (
            "a bot nothing created, addressed through the alias id a bot's test alias carries",
            "aaaaaaaaaa".to_string(),
            TEST_ALIAS.to_string(),
            LOCALE.to_string(),
        ),
        (
            "an existing bot, an alias it does not have and a locale it has no record for",
            bot.bot_id.clone(),
            "BBBBBBBBBB".to_string(),
            "fr_FR".to_string(),
        ),
        (
            "an existing bot with its own alias in another case, in an unknown locale",
            bot.bot_id.clone(),
            bot.alias_id.to_lowercase(),
            "xx_XX".to_string(),
        ),
        (
            "the control: the address resolves whole, and holds no session",
            bot.bot_id.clone(),
            bot.alias_id.clone(),
            LOCALE.to_string(),
        ),
    ];

    for (case, bot_id, bot_alias_id, locale_id) in rows.iter() {
        for (id_case, session_id) in session_ids() {
            let path = format!(
                "/bots/{bot_id}/botAliases/{bot_alias_id}/botLocales/{locale_id}/sessions/\
                 {session_id}"
            );
            for (operation, method) in REPORTING_CALLS {
                // Twice: neither call may change what the next caller is told.
                for attempt in 1..=2 {
                    let reply = emulator.send(method, &path, None).await;
                    let case = format!("{case:?} with {id_case} on {operation}, try {attempt}");
                    assert_absent_session(&case, &reply, &session_id);
                }
            }
        }
    }
}

/// RULE over time: a session that WAS stored under a resolving address and has
/// gone idle past the span a session survives without a request is reported by
/// both calls as the session that is not there — the sweep the clock owes, not a
/// statement about the address.
#[tokio::test]
async fn a_session_the_clock_dropped_is_reported_as_the_absent_session() {
    const BOT_ID: &str = "IDLEBOTIDA";
    const ALIAS_ID: &str = "TSTALIASID";

    for (case, session_id) in session_ids() {
        let emulator = Emulator::new();
        emulator.built_locale(BOT_ID, ALIAS_ID, LOCALE);
        let path = format!(
            "/bots/{BOT_ID}/botAliases/{ALIAS_ID}/botLocales/{LOCALE}/sessions/{session_id}"
        );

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
            "case {case:?}: PutSession on a resolving address is served, got {} {:?}",
            seeded.status,
            String::from_utf8_lossy(&seeded.body)
        );
        let stored = emulator.send("GET", &path, None).await;
        assert_eq!(
            stored.status,
            200,
            "case {case:?}: the seeded session is reported while it is live, got {} {:?}",
            stored.status,
            String::from_utf8_lossy(&stored.body)
        );

        // The session goes idle: its last-touch instant moves past the span a
        // session survives without a request, which is what the next call sweeps.
        emulator.idle_runtime_sessions();

        for (operation, method) in REPORTING_CALLS {
            let reply = emulator.send(method, &path, None).await;
            let case = format!("{case} on {operation} after the session went idle");
            assert_absent_session(&case, &reply, &session_id);
        }
    }
}
