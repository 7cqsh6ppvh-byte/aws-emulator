// SPDX-License-Identifier: CC0-1.0

//! What `GetSession` and `DeleteSession` answer when the address they carry
//! names something this runtime cannot serve, driven end to end over HTTP.
//!
//! The rule, one level above the reported case (a `DeleteSession` under a
//! `botAliasId` that is no alias of that bot, and under a locale the control
//! plane has dropped):
//!
//! > Every call addressed by the four session `@httpLabel` values resolves the
//! > ADDRESS the first three name — the `botId`/`botAliasId` pair against the
//! > aliases of that bot, then that version's locale against the locales built
//! > for it — before it touches the session store, and answers an address it
//! > cannot serve with HTTP 404 `ResourceNotFoundException` in Amazon Lex V2's
//! > own words for the condition hit: the two ids followed by "is not a valid
//! > BotId/BotAliasId combination." for a pair that is no alias of that bot, and
//! > the fixed BotId/BotLocale sentence for a locale that version holds no built
//! > model for. The session is the subject only where the whole address
//! > resolves, so the absent-session sentence states a condition no unresolvable
//! > address ever reaches, and a refused call neither reports nor removes
//! > anything.
//!
//! `DeleteSession`'s own documentation states both conditions
//! (`smithy_query(query="doc",shape="DeleteSession")`: "If you specify a bot or
//! alias ID that doesn't exist, you receive a BadRequestException. If the locale
//! doesn't exist in the bot, or if the locale hasn't been enables for the alias,
//! you receive a BadRequestException."), and `GetSession`'s states the same.
//!
//! The rows span what the rule generalises over:
//!
//! * how much of the address names nothing: ONE label (the bot, the alias, the
//!   locale) and SEVERAL at once (neither id of the pair, and neither id
//!   together with a locale the service has no record of), beside the fully
//!   resolving address as the control, so the answer is shown to follow from
//!   which condition the resolution hit rather than from how much resolves;
//! * both operations the four labels address that answer from a stored session,
//!   each called TWICE: neither may change what the next caller is told;
//! * the `sessionId` forms the member admits
//!   (`smithy_query(query="shape",shape="SessionId")`: `@length 2..100`, pattern
//!   `^[0-9a-zA-Z._:-]+$`) — at both ends of its length and over each character
//!   class, since the sentence an address that RESOLVES earns names the session
//!   id the request carried;
//! * a session stored under an address that resolves, against which every
//!   unresolvable address is driven: the refusals leave it exactly where it was;
//! * and the session the clock dropped, which IS the absent session its own
//!   resolving address reports.
//!
//! Every row asserts the whole sentence, which is what states that an
//! unresolvable address is never answered as an absent session and an absent
//! session never as an address.

use serde_json::{json, Value};

use crate::harness::{
    bot_alias_not_valid as alias_not_valid, session_absent, session_id_forms as session_ids,
    Emulator, LOCALE_NOT_VALID, TEST_ALIAS,
};

/// The locale the fixture bots are built in.
const LOCALE: &str = "en_US";

/// The two operations addressed to a session that answer from one already
/// stored, with the method each binds.
const REPORTING_CALLS: [(&str, &str); 2] = [("GetSession", "GET"), ("DeleteSession", "DELETE")];

/// Which condition the resolution of a row's address hits, and therefore which
/// sentence the row's answer carries.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// The `botId`/`botAliasId` pair resolves to no alias of that bot.
    UnknownAlias,
    /// The pair resolves, but the locale has no model the runtime can serve.
    LocaleNotValid,
    /// The whole address resolves, so what is answered names the SESSION.
    AbsentSession,
}

impl Answer {
    /// The whole sentence this condition owes, for the address and the session
    /// id the request carried.
    fn message(self, bot_id: &str, bot_alias_id: &str, session_id: &str) -> String {
        match self {
            Self::UnknownAlias => alias_not_valid(bot_id, bot_alias_id),
            Self::LocaleNotValid => LOCALE_NOT_VALID.to_string(),
            Self::AbsentSession => session_absent(session_id),
        }
    }
}

/// One row's address, and the condition resolving it hits.
struct Row {
    case: &'static str,
    bot_id: String,
    bot_alias_id: String,
    locale_id: String,
    answer: Answer,
}

impl Row {
    fn path(&self, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{}/botLocales/{}/sessions/{session_id}",
            self.bot_id, self.bot_alias_id, self.locale_id
        )
    }
}

/// The addresses under test, against a bot whose `en_US` locale the control
/// plane built: every `botId` and `botAliasId` here is ten alphanumeric
/// characters, which is what `BotIdentifier` admits (`@length 10..10`, pattern
/// `^[0-9a-zA-Z]+$`), so no row is refused as malformed input instead.
fn rows(bot_id: &str, alias_id: &str) -> Vec<Row> {
    vec![
        Row {
            case: "one label: a botId nothing was created under",
            bot_id: "AAAAAAAAAA".to_string(),
            bot_alias_id: alias_id.to_string(),
            locale_id: LOCALE.to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "one label: a well-formed botAliasId the bot does not have",
            bot_id: bot_id.to_string(),
            bot_alias_id: "BBBBBBBBBB".to_string(),
            locale_id: LOCALE.to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "one label: the bot's own alias id in lower case",
            bot_id: bot_id.to_string(),
            bot_alias_id: alias_id.to_lowercase(),
            locale_id: LOCALE.to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "one label: a locale the bot has no record for",
            bot_id: bot_id.to_string(),
            bot_alias_id: alias_id.to_string(),
            locale_id: "de_DE".to_string(),
            answer: Answer::LocaleNotValid,
        },
        Row {
            case: "one label: a locale outside the ones the service supports",
            bot_id: bot_id.to_string(),
            bot_alias_id: alias_id.to_string(),
            locale_id: "xx_XX".to_string(),
            answer: Answer::LocaleNotValid,
        },
        Row {
            case: "several: neither id of the pair names anything, in a locale the service knows",
            bot_id: "AAAAAAAAAA".to_string(),
            bot_alias_id: "BBBBBBBBBB".to_string(),
            locale_id: LOCALE.to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "several: neither id names anything, in another locale the service knows",
            bot_id: "0123456789".to_string(),
            bot_alias_id: "ZZZZZZZZZZ".to_string(),
            locale_id: "de_DE".to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "several: neither id names anything, in a locale the service does not support",
            bot_id: "9999999999".to_string(),
            bot_alias_id: "0000000000".to_string(),
            locale_id: "xx_XX".to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "several: a bot nothing created, addressed through a test alias id",
            bot_id: "aaaaaaaaaa".to_string(),
            bot_alias_id: TEST_ALIAS.to_string(),
            locale_id: LOCALE.to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "several: an existing bot, an alias it lacks and a locale it has no record for",
            bot_id: bot_id.to_string(),
            bot_alias_id: "BBBBBBBBBB".to_string(),
            locale_id: "fr_FR".to_string(),
            answer: Answer::UnknownAlias,
        },
        Row {
            case: "the control: the address resolves whole, and holds no session",
            bot_id: bot_id.to_string(),
            bot_alias_id: alias_id.to_string(),
            locale_id: LOCALE.to_string(),
            answer: Answer::AbsentSession,
        },
    ]
}

/// Assert one reply is the 404 `ResourceNotFoundException` carrying `expected`,
/// and nothing else.
fn assert_refused(case: &str, reply: &crate::harness::Reply, expected: &str) {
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
        message, expected,
        "case {case}: expected {expected:?}, got {message:?}"
    );
}

/// RULE: the address is resolved first, so each row earns the sentence for the
/// condition its resolution hit — however many of its labels name nothing — and
/// only the row whose address resolves whole is answered as the session that is
/// not there. Repeating a call answers the same, so neither changed anything.
#[tokio::test]
async fn an_unresolvable_address_is_refused_as_the_address_by_both_reporting_calls() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("AddressOutranksBot", &[LOCALE]).await;

    for row in rows(&bot.bot_id, &bot.alias_id) {
        for (id_case, session_id) in session_ids() {
            let path = row.path(&session_id);
            let expected = row
                .answer
                .message(&row.bot_id, &row.bot_alias_id, &session_id);
            for (operation, method) in REPORTING_CALLS {
                // Twice: neither call may change what the next caller is told.
                for attempt in 1..=2 {
                    let reply = emulator.send(method, &path, None).await;
                    let case =
                        format!("{:?} with {id_case} on {operation}, try {attempt}", row.case);
                    assert_refused(&case, &reply, &expected);
                }
            }
        }
    }
}

/// RULE's effect on the store: a session stored under an address that resolves
/// is untouched by a read or a delete addressed to any of the unresolvable rows
/// — the refusal happens before the store is reached — and is still reported,
/// and then removed, at its own address.
#[tokio::test]
async fn a_refused_address_neither_reports_nor_removes_a_stored_session() {
    let emulator = Emulator::new();
    let bot = emulator.built_bot("RefusedAddressBot", &[LOCALE]).await;
    let session_id = "kept.session:1-A";
    let path = bot.session_path(session_id);

    let seeded = emulator
        .send(
            "POST",
            &path,
            Some(json!({
                "sessionState": {
                    "dialogAction": {"type": "Delegate"},
                    "sessionAttributes": {"marker": "kept"},
                },
            })),
        )
        .await;
    assert_eq!(
        seeded.status,
        200,
        "PutSession on a resolving address is served, got {} {:?}",
        seeded.status,
        String::from_utf8_lossy(&seeded.body)
    );

    for row in rows(&bot.bot_id, &bot.alias_id) {
        if matches!(row.answer, Answer::AbsentSession) {
            // The resolving control is this test's own address, asserted below.
            continue;
        }
        // The SAME session id, under an address that cannot be served.
        let refused_path = row.path(session_id);
        let expected = row
            .answer
            .message(&row.bot_id, &row.bot_alias_id, session_id);
        for (operation, method) in REPORTING_CALLS {
            let reply = emulator.send(method, &refused_path, None).await;
            let case = format!("{:?} on {operation}", row.case);
            assert_refused(&case, &reply, &expected);

            // And the stored session is exactly where it was: the refusal was
            // answered before the store was reached.
            let read = emulator.send("GET", &path, None).await;
            assert_eq!(
                read.status,
                200,
                "case {case}: the stored session must survive the refusal, got {} {:?}",
                read.status,
                String::from_utf8_lossy(&read.body)
            );
            assert_eq!(
                read.json()
                    .pointer("/sessionState/sessionAttributes/marker")
                    .and_then(Value::as_str),
                Some("kept"),
                "case {case}: the read reports the session the seed stored, got {:?}",
                read.json()
            );
        }
    }

    // Its own address serves both calls: the session is reported, removed, and
    // then reported as the session that is not there.
    let removed = emulator.send("DELETE", &path, None).await;
    assert_eq!(
        removed.status,
        200,
        "the delete removes the session at its own address, got {} {:?}",
        removed.status,
        String::from_utf8_lossy(&removed.body)
    );
    let gone = emulator.send("GET", &path, None).await;
    assert_refused(
        "the removed session at its own address",
        &gone,
        &session_absent(session_id),
    );
}

/// RULE over time: a session that WAS stored under an address that still
/// resolves and has gone idle past the span a session survives without a
/// request is the absent session — the sweep the clock owes, answered at an
/// address that resolves, which is the only place that sentence can be reached.
#[tokio::test]
async fn a_session_the_clock_dropped_is_the_absent_session_at_its_own_address() {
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
        // session survives without a request, which is what the next call
        // sweeps.
        emulator.idle_runtime_sessions();

        for (operation, method) in REPORTING_CALLS {
            let reply = emulator.send(method, &path, None).await;
            let case = format!("{case} on {operation} after the session went idle");
            assert_refused(&case, &reply, &session_absent(&session_id));
        }
    }
}
