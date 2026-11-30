// SPDX-License-Identifier: CC0-1.0

//! Which bot VERSION a session address is resolved against, driven end to end
//! over HTTP.
//!
//! The rule, one level above the reported case (a `DeleteSession` under a
//! `botAliasId` that is no alias of that bot, and under a locale the bot has no
//! built model for):
//!
//! > Every call that needs the bot's runtime MODEL — the two that interpret an
//! > utterance and the one that seeds a dialog state — resolves the ADDRESS
//! > before it touches the session store: the `botId`/`botAliasId` pair
//! > against the aliases of that bot, and then the `localeId` against the locales
//! > of the bot version THAT ALIAS points at — never against another version of
//! > the same bot — so a locale the addressed version holds no built model for is
//! > HTTP 404 `ResourceNotFoundException` with the fixed BotId/BotLocale sentence,
//! > whatever any other version of that bot holds. The read and the delete resolve
//! > the SESSION their four labels key instead, so at such an address they answer
//! > the absent session and remove nothing. Where the whole address resolves, the
//! > session is the subject of all five: one nothing stored under those four
//! > labels is the absent-session sentence, and a delete removes the session held
//! > under those four labels and nothing else.
//!
//! `DeleteSession`'s own documentation states both halves of the resolution
//! (`smithy_query(query="doc",shape="DeleteSession")`: "If you specify a bot or
//! alias ID that doesn't exist, you receive a BadRequestException. If the locale
//! doesn't exist in the bot, or if the locale hasn't been enables for the alias,
//! you receive a BadRequestException."), and `GetSession`'s states the same; the
//! second sentence is the one these rows span, since the locale an alias serves
//! is the locale of its own version.
//!
//! The rows span what the rule generalises over:
//!
//! * which version the addressing alias points at: the working copy, a published
//!   version holding the locale, a published version holding a DIFFERENT locale,
//!   and a version number nothing published;
//! * both directions of the mismatch — a locale the draft has and the version
//!   does not, and a locale one version has and another does not — so what is
//!   answered follows from the addressed version rather than from the locale id;
//! * every operation the four labels address, since each of them resolves the
//!   version it is addressed through — as the address for the three that need the
//!   model, and as the session's own key for the read and the delete;
//! * the `sessionId` forms the member admits
//!   (`smithy_query(query="shape",shape="SessionId")`: `@length 2..100`, pattern
//!   `^[0-9a-zA-Z._:-]+$`) — at both ends of its length and over each character
//!   class — because the sentence an address that RESOLVES earns names the
//!   session id the request carried.
//!
//! The same rule over the labels themselves (a pair that is no alias of that bot,
//! a locale the bot has no record for, a locale created but never built) is
//! asserted in `session_address_resolution.rs`.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{
    session_absent, session_id_forms as session_ids, Emulator, Reply, LOCALE_NOT_VALID,
};

/// The locale the bot is built in before its first version is published.
const PUBLISHED_LOCALE: &str = "en_US";

/// A locale built into the working copy only AFTER that version was published,
/// so the published version holds no copy of it.
const LATER_LOCALE: &str = "de_DE";

/// The text `requestContentType` `RecognizeUtterance` accepts.
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// One operation addressed to a session. Every row of the table is driven
/// through all of them, so what is asserted is the resolution they share.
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

    /// Does this call answer from a session already STORED? The read and the
    /// delete do, so on an address that resolves they answer the session that is
    /// not there, while the other three start the session they address.
    fn answers_from_a_stored_session(self) -> bool {
        matches!(self, Self::GetSession | Self::DeleteSession)
    }

    /// Send this call against `path`, with a body its own model accepts, so
    /// nothing but the addressing can refuse it.
    async fn send(self, emulator: &Emulator, path: &str) -> Reply {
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

/// Every operation the four session labels address, with the two that answer
/// from a stored session FIRST: each row drives them against one session id, and
/// the three that start a session are what stores anything under it.
fn session_calls() -> [Call; 5] {
    [
        Call::GetSession,
        Call::DeleteSession,
        Call::PutSession,
        Call::RecognizeText,
        Call::RecognizeUtterance,
    ]
}

/// What resolving a row's address reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolution {
    /// The version the alias points at holds a built model for the locale, so
    /// the whole address resolves and the SESSION is the subject.
    Served,
    /// That version holds no built model for the locale, so the address is
    /// refused as the address.
    LocaleNotValid,
}

/// The bot every row addresses: one bot, four aliases pointing at four
/// different versions of it, and two locales built into the working copy at
/// different times.
struct Fixture {
    bot_id: String,
    /// The alias Amazon Lex keeps for testing the bot, pointing at the working
    /// copy.
    draft_alias: String,
    /// An alias on the version published while only [`PUBLISHED_LOCALE`]
    /// existed.
    first_version_alias: String,
    /// An alias on a version published from [`LATER_LOCALE`] alone.
    second_version_alias: String,
    /// An alias on a version number nothing ever published.
    unpublished_version_alias: String,
}

impl Fixture {
    /// Build the bot, publish the two versions and seed the aliases that address
    /// them.
    async fn create(emulator: &Emulator) -> Self {
        let bot = emulator
            .built_bot("AliasVersionBot", &[PUBLISHED_LOCALE])
            .await;

        // Version 1 is published while the bot has ONE built locale, so it holds
        // a copy of that locale and of nothing else.
        let first = emulator
            .create_bot_version(&bot.bot_id, &[PUBLISHED_LOCALE])
            .await;

        // The second locale is built into the working copy only now: version 1
        // was published before it existed, so it holds no copy of it.
        emulator.create_locale(&bot.bot_id, LATER_LOCALE).await;
        emulator
            .create_intent_with_slot(&bot.bot_id, LATER_LOCALE)
            .await;
        emulator.build_locale(&bot.bot_id, LATER_LOCALE).await;

        // Version 2 is published from that locale alone, so each published
        // version holds a locale the other does not.
        let second = emulator
            .create_bot_version(&bot.bot_id, &[LATER_LOCALE])
            .await;
        assert_ne!(
            first, second,
            "each publish must assign its own version number, got {first:?} twice"
        );

        let first_version_alias = emulator
            .alias_at_version(&bot, "FIRSTALIAS", &first)
            .alias_id;
        let second_version_alias = emulator
            .alias_at_version(&bot, "SECONDALIA", &second)
            .alias_id;
        // A version number nothing published: the alias resolves, the version it
        // points at holds no locale at all.
        let unpublished_version_alias = emulator.alias_at_version(&bot, "GHOSTALIAS", "9").alias_id;

        Self {
            bot_id: bot.bot_id,
            draft_alias: bot.alias_id,
            first_version_alias,
            second_version_alias,
            unpublished_version_alias,
        }
    }

    fn path(&self, alias_id: &str, locale_id: &str, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{alias_id}/botLocales/{locale_id}/sessions/{session_id}",
            self.bot_id
        )
    }

    /// (case, botAliasId, localeId, what resolving that address reaches).
    fn rows(&self) -> Vec<(&'static str, String, &'static str, Resolution)> {
        vec![
            (
                "the working copy, in the locale its first version was taken from",
                self.draft_alias.clone(),
                PUBLISHED_LOCALE,
                Resolution::Served,
            ),
            (
                "the working copy, in the locale built after that version",
                self.draft_alias.clone(),
                LATER_LOCALE,
                Resolution::Served,
            ),
            (
                "a version, in the locale it was published from",
                self.first_version_alias.clone(),
                PUBLISHED_LOCALE,
                Resolution::Served,
            ),
            (
                "a version, in a locale built into the working copy after it",
                self.first_version_alias.clone(),
                LATER_LOCALE,
                Resolution::LocaleNotValid,
            ),
            (
                "another version, in the only locale it was published from",
                self.second_version_alias.clone(),
                LATER_LOCALE,
                Resolution::Served,
            ),
            (
                "another version, in the locale the earlier version holds",
                self.second_version_alias.clone(),
                PUBLISHED_LOCALE,
                Resolution::LocaleNotValid,
            ),
            (
                "a version number nothing published",
                self.unpublished_version_alias.clone(),
                PUBLISHED_LOCALE,
                Resolution::LocaleNotValid,
            ),
        ]
    }
}

/// Assert one reply is HTTP 404 `ResourceNotFoundException` carrying `expected`.
fn assert_refused(case: &str, reply: &Reply, expected: &str) {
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

/// RULE: the locale is resolved against the version the addressing alias points
/// at, so one the addressed version holds no built model for is refused AS the
/// address — in both directions of the mismatch, and for a version number
/// nothing published — while an address whose version does hold it resolves
/// whole and answers about the SESSION.
#[tokio::test]
async fn a_session_call_resolves_the_locale_against_the_version_its_alias_points_at() {
    let emulator = Emulator::new();
    let fixture = Fixture::create(&emulator).await;

    for (case, alias_id, locale_id, resolution) in fixture.rows() {
        for (id_case, session_id) in session_ids() {
            let path = fixture.path(&alias_id, locale_id, &session_id);
            // The two calls that answer from a stored session run first, so
            // nothing is stored under this id when they answer; the three that
            // start one run after them.
            for call in session_calls() {
                let reply = call.send(&emulator, &path).await;
                let case = format!("{case:?} with {id_case} on {}", call.name());
                match resolution {
                    // The read and the delete key the session by the four labels, so an
                    // address whose version cannot serve the locale holds no session for
                    // them either — the same sentence, naming the session.
                    Resolution::LocaleNotValid if call.answers_from_a_stored_session() => {
                        assert_refused(&case, &reply, &session_absent(&session_id));
                    }
                    Resolution::LocaleNotValid => {
                        assert_refused(&case, &reply, LOCALE_NOT_VALID);
                    }
                    Resolution::Served if call.answers_from_a_stored_session() => {
                        assert_refused(&case, &reply, &session_absent(&session_id));
                    }
                    Resolution::Served => {
                        assert_eq!(
                            reply.status,
                            200,
                            "case {case}: an address whose version holds the locale is served, \
                             got {} {:?}",
                            reply.status,
                            String::from_utf8_lossy(&reply.body)
                        );
                    }
                }
            }
        }
    }
}

/// RULE's effect on the store: the four labels are the session's own key, so a
/// delete at one version's address removes the session held there and leaves the
/// session another alias of the same bot holds under the same locale and session
/// id exactly as it was — and a delete addressed to a version that cannot serve
/// the locale finds no session under its own labels, so it removes nothing at all.
#[tokio::test]
async fn a_delete_removes_only_the_session_held_at_the_version_it_addresses() {
    let emulator = Emulator::new();
    let fixture = Fixture::create(&emulator).await;
    let session_id = "scoped.session:1-A";

    // Three addresses that resolve, each a different (alias, locale) pair of the
    // same bot, seeded under the SAME session id.
    let seeded: Vec<(&str, String)> = vec![
        (
            "the working copy in the published locale",
            fixture.path(&fixture.draft_alias, PUBLISHED_LOCALE, session_id),
        ),
        (
            "the working copy in the later locale",
            fixture.path(&fixture.draft_alias, LATER_LOCALE, session_id),
        ),
        (
            "the first version in the locale it was published from",
            fixture.path(&fixture.first_version_alias, PUBLISHED_LOCALE, session_id),
        ),
    ];

    for (case, path) in &seeded {
        let put = emulator
            .send(
                "POST",
                path,
                Some(json!({
                    "sessionState": {
                        "dialogAction": {"type": "Delegate"},
                        "sessionAttributes": {"marker": case},
                    },
                })),
            )
            .await;
        assert_eq!(
            put.status,
            200,
            "case {case:?}: PutSession on a resolving address is served, got {} {:?}",
            put.status,
            String::from_utf8_lossy(&put.body)
        );
    }

    // A delete addressed to a version that holds no built model for the locale
    // finds no session under those four labels, so it removes nothing.
    let refused = emulator
        .send(
            "DELETE",
            &fixture.path(&fixture.first_version_alias, LATER_LOCALE, session_id),
            None,
        )
        .await;
    assert_refused(
        "a delete at a version the locale was never published into",
        &refused,
        &session_absent(session_id),
    );

    // The delete that IS served removes the session held under its own four
    // labels, and echoes them back.
    let addressed = fixture.path(&fixture.first_version_alias, PUBLISHED_LOCALE, session_id);
    let deleted = emulator.send("DELETE", &addressed, None).await;
    assert_eq!(
        deleted.status,
        200,
        "the delete at a resolving address is served, got {} {:?}",
        deleted.status,
        String::from_utf8_lossy(&deleted.body)
    );
    assert_eq!(
        deleted.json(),
        json!({
            "botId": fixture.bot_id,
            "botAliasId": fixture.first_version_alias,
            "localeId": PUBLISHED_LOCALE,
            "sessionId": session_id,
        }),
        "the delete echoes the four labels it was addressed by, got {:?}",
        deleted.json()
    );
    assert_refused(
        "the removed session at its own address",
        &emulator.send("GET", &addressed, None).await,
        &session_absent(session_id),
    );

    // Every other address is untouched: each holds the session it was seeded
    // with, under the same session id.
    for (case, path) in &seeded {
        if *path == addressed {
            continue;
        }
        let read = emulator.send("GET", path, None).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the session at another address must survive, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        assert_eq!(
            read.json()
                .pointer("/sessionState/sessionAttributes/marker")
                .and_then(Value::as_str),
            Some(*case),
            "case {case:?}: each address holds its own session, got {:?}",
            read.json()
        );
    }
}
