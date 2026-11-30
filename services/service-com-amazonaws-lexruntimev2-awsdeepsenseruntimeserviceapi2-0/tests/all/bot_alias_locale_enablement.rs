// SPDX-License-Identifier: CC0-1.0

//! Which locales an ALIAS makes servable: its own per-locale settings, applied
//! over the bot version it points at — driven end to end over HTTP.
//!
//! The rule, one level above the reported case (a `GetSession` that answered from
//! the session map without resolving the bot, the alias and the locale it is
//! addressed to):
//!
//! > Every call that needs the bot's runtime MODEL — `PutSession`,
//! > `RecognizeText` and `RecognizeUtterance` — resolves its address before it
//! > touches the session store, and the alias is what the runtime is addressed by:
//! > "the version of the bot that this alias points to"
//! > (`smithy_query(query="shape",shape="BotAlias")` on the Lex Models V2 model)
//! > is the version the locale is then looked for in, so a locale that version
//! > does not hold — however well another version of the same bot holds it — and
//! > a locale that version holds but the alias disables ("determines whether the
//! > locale is enabled for the bot. If the value is `false`, the locale isn't
//! > available for use", `BotAliasLocaleSettings$enabled`) are both HTTP 404
//! > `ResourceNotFoundException` with the BotId/BotLocale sentence. `GetSession`
//! > and `DeleteSession` resolve the SESSION their four labels key, so such an
//! > address holds no session for them either and both answer the absent session.
//! > An address that resolves whole is answered as the session it names.
//!
//! The rows span what the rule generalises over: a locale the alias's version
//! holds and one only the working copy holds; the same locale addressed through
//! an alias pointing at a NUMBERED version and through the one pointing at the
//! working copy; per-locale settings on that numbered version naming the locale
//! addressed, naming another, and absent altogether; and every operation the four
//! labels address.
//!
//! The alias's settings over the working copy alone are
//! `alias_enabled_locale_addressing.rs`; an address whose alias or locale resolves
//! to nothing is `session_address_resolution.rs`.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{session_absent, Emulator, DRAFT, LOCALE_NOT_VALID, TEST_ALIAS};

/// The locale every fixture bot here builds in its working copy before a version
/// is taken, so a version taken from it holds that locale built.
const VERSIONED_LOCALE: &str = "en_US";

/// The locale built in the working copy AFTER the version is taken, so the
/// numbered version holds no record of it while the working copy does.
const LATER_LOCALE: &str = "de_DE";

/// The text `requestContentType` `RecognizeUtterance` accepts.
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// One operation addressed to a session: the two that report or remove the
/// session held under the four labels, the one that seeds it, and the two
/// encodings of one turn. Every row is applied to all five, so what is asserted
/// is the resolution they share.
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
    /// the delete do, so on an address that resolves with nothing stored they
    /// report the session that is not there, while the other three serve the
    /// session they start.
    fn answers_from_a_stored_session(self) -> bool {
        matches!(self, Self::GetSession | Self::DeleteSession)
    }

    /// Send this call against `path`, with a body its own model accepts, so
    /// nothing but the addressing can refuse it.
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

/// The session URI for one address.
fn session_path(bot_id: &str, alias_id: &str, locale_id: &str, session_id: &str) -> String {
    format!("/bots/{bot_id}/botAliases/{alias_id}/botLocales/{locale_id}/sessions/{session_id}")
}

/// Take a version of `bot_id` snapshotting `locales` from the working copy, as a
/// client takes one, and answer the version number the control plane minted.
///
/// "When you specify a source version, the locale data is copied from the source
/// version to the new version", so the version holds those locales exactly as the
/// working copy had them — built ones included.
async fn version_of(emulator: &Emulator, bot_id: &str, locales: &[&str]) -> String {
    let specification: serde_json::Map<String, Value> = locales
        .iter()
        .map(|locale_id| {
            (
                (*locale_id).to_string(),
                json!({"sourceBotVersion": DRAFT}),
            )
        })
        .collect();
    let reply = emulator
        .send_control_plane(
            "PUT",
            &format!("/bots/{bot_id}/botversions"),
            Some(json!({"botVersionLocaleSpecification": specification})),
        )
        .await;
    assert_eq!(
        reply.status,
        202,
        "CreateBotVersion of {locales:?}: expected HTTP 202, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let created = reply.json();
    let version = created
        .get("botVersion")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("CreateBotVersion reports the botVersion it minted, got {created:?}")
        })
        .to_string();
    // The version leaves `Versioning` for `Available` once the clock the control
    // plane runs on has moved, which is what a client would wait for.
    emulator.settle_control_plane();
    version
}

/// Create an alias of `bot_id` pointing at `bot_version`, carrying `settings` as
/// its `botAliasLocaleSettings` where a row supplies some, and answer the
/// `botAliasId` the control plane minted.
async fn alias_at_version(
    emulator: &Emulator,
    bot_id: &str,
    alias_name: &str,
    bot_version: &str,
    settings: Option<Value>,
) -> String {
    let mut body = json!({"botAliasName": alias_name, "botVersion": bot_version});
    if let Some(settings) = settings {
        body["botAliasLocaleSettings"] = settings;
    }
    let reply = emulator
        .send_control_plane("PUT", &format!("/bots/{bot_id}/botaliases"), Some(body))
        .await;
    assert_eq!(
        reply.status,
        202,
        "CreateBotAlias {alias_name:?} at version {bot_version}: expected HTTP 202, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let created = reply.json();
    let alias_id = created
        .get("botAliasId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("CreateBotAlias {alias_name:?} reports the botAliasId it minted, got {created:?}")
        })
        .to_string();
    assert_eq!(
        created.get("botVersion").and_then(Value::as_str),
        Some(bot_version),
        "CreateBotAlias {alias_name:?}: the alias points at the version it was created for, got \
         {created:?}"
    );
    // The alias leaves `Creating` for `Available` once the clock has moved.
    emulator.settle_control_plane();
    alias_id
}

/// What a row expects of the address it drives.
#[derive(Debug, Clone, Copy)]
enum Resolution {
    /// The alias's version cannot serve that locale, or the alias disables it.
    LocaleNotServable,
    /// The whole address resolves, so the session it names is what is answered.
    Resolves,
}

/// RULE: the locale is resolved in the version the addressed alias points at, and
/// only where that alias leaves it enabled — so one bot's two aliases answer the
/// same locale differently when they point at different versions or carry
/// different settings.
#[tokio::test]
async fn a_session_address_resolves_its_locale_in_the_version_its_alias_points_at() {
    let emulator = Emulator::new();
    // The working copy holds one built locale; the version is taken from it, so
    // the version holds that locale and nothing else.
    let bot = emulator
        .built_bot("AliasVersionBot", &[VERSIONED_LOCALE])
        .await;
    let version = version_of(&emulator, &bot.bot_id, &[VERSIONED_LOCALE]).await;

    // A second locale is built in the WORKING COPY after the version was taken,
    // so the working copy serves it and the numbered version has no record of it.
    emulator.create_locale(&bot.bot_id, LATER_LOCALE).await;
    emulator
        .create_intent_with_slot(&bot.bot_id, LATER_LOCALE)
        .await;
    emulator.build_locale(&bot.bot_id, LATER_LOCALE).await;
    let status = emulator
        .bot_locale_status(&bot.bot_id, LATER_LOCALE)
        .await;
    assert_eq!(
        status, "Built",
        "the later locale must be built in the working copy, got {status:?}"
    );

    let versioned = alias_at_version(
        &emulator,
        &bot.bot_id,
        "VersionedAlias",
        &version,
        None,
    )
    .await;
    // The same version, with the versioned locale disabled, and another alias of
    // the same version with a setting naming only the locale it does not hold.
    let versioned_disabled = alias_at_version(
        &emulator,
        &bot.bot_id,
        "VersionedDisabledAlias",
        &version,
        Some(json!({VERSIONED_LOCALE: {"enabled": false}})),
    )
    .await;
    let versioned_other_locale = alias_at_version(
        &emulator,
        &bot.bot_id,
        "VersionedOtherLocaleAlias",
        &version,
        Some(json!({LATER_LOCALE: {"enabled": false}})),
    )
    .await;

    // (case, botAliasId, localeId, what the address resolves to)
    let rows: Vec<(&str, &str, &str, Resolution)> = vec![
        (
            "a locale the alias's version holds built",
            versioned.as_str(),
            VERSIONED_LOCALE,
            Resolution::Resolves,
        ),
        (
            "a locale only the working copy holds, through the numbered version",
            versioned.as_str(),
            LATER_LOCALE,
            Resolution::LocaleNotServable,
        ),
        (
            "that same locale through the alias pointing at the working copy",
            TEST_ALIAS,
            LATER_LOCALE,
            Resolution::Resolves,
        ),
        (
            "the versioned locale through the alias pointing at the working copy",
            TEST_ALIAS,
            VERSIONED_LOCALE,
            Resolution::Resolves,
        ),
        (
            "a locale the version holds but the alias disables",
            versioned_disabled.as_str(),
            VERSIONED_LOCALE,
            Resolution::LocaleNotServable,
        ),
        (
            "a setting naming the locale that version does not hold",
            versioned_other_locale.as_str(),
            VERSIONED_LOCALE,
            Resolution::Resolves,
        ),
        (
            "that same alias addressed in the locale its setting disables",
            versioned_other_locale.as_str(),
            LATER_LOCALE,
            Resolution::LocaleNotServable,
        ),
    ];

    for (index, (case, alias_id, locale_id, resolution)) in rows.iter().enumerate() {
        for call in session_calls() {
            // A session id of its own per row and call, so nothing one call
            // stored decides what the next is answered.
            let session_id = format!("version-{index}-{}", call.name());
            let path = session_path(&bot.bot_id, alias_id, locale_id, &session_id);
            let reply = call.send(&emulator, &path).await;
            let case = format!("{case:?} in {locale_id} on {}", call.name());
            match resolution {
                // The read and the delete key the session by the four labels, so an
                // address whose version or alias cannot serve the locale holds no
                // session for them either: the absent-session sentence.
                Resolution::LocaleNotServable if call.answers_from_a_stored_session() => {
                    assert_eq!(
                        reply.status,
                        404,
                        "case {case}: expected HTTP 404, got {} {:?}",
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                    let expected = session_absent(&session_id);
                    let message = reply.error_message();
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
                    // A call that needs the bot's model is refused AS the address,
                    // so the sentence is the locale's own.
                    let message = reply.error_message();
                    assert_eq!(
                        message, LOCALE_NOT_VALID,
                        "case {case}: expected {LOCALE_NOT_VALID:?}, got {message:?}"
                    );
                }
                Resolution::Resolves if call.answers_from_a_stored_session() => {
                    assert_eq!(
                        reply.status,
                        404,
                        "case {case}: expected HTTP 404, got {} {:?}",
                        reply.status,
                        String::from_utf8_lossy(&reply.body)
                    );
                    let expected = session_absent(&session_id);
                    let message = reply.error_message();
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

/// RULE's other side: a session is the conversation held at the WHOLE address, so
/// the same session id in the same locale is one conversation per alias — the one
/// stored through the alias pointing at a numbered version is reported there and
/// is not the one the working copy's alias reports.
#[tokio::test]
async fn one_session_id_is_a_conversation_per_alias_of_the_same_bot() {
    let emulator = Emulator::new();
    let bot = emulator
        .built_bot("AliasVersionRoundTripBot", &[VERSIONED_LOCALE])
        .await;
    let version = version_of(&emulator, &bot.bot_id, &[VERSIONED_LOCALE]).await;
    let versioned = alias_at_version(
        &emulator,
        &bot.bot_id,
        "RoundTripVersionedAlias",
        &version,
        None,
    )
    .await;

    let session_id = "one.id:two-aliases";
    let through_version = session_path(&bot.bot_id, &versioned, VERSIONED_LOCALE, session_id);
    let through_draft = session_path(&bot.bot_id, TEST_ALIAS, VERSIONED_LOCALE, session_id);

    // Seed each address with a marker of its own: both resolve, since each alias
    // points at a version holding that locale built.
    for (case, path, marker) in [
        ("the numbered version", &through_version, "versioned"),
        ("the working copy", &through_draft, "draft"),
    ] {
        let seeded = emulator
            .send(
                "POST",
                path,
                Some(json!({
                    "sessionState": {
                        "dialogAction": {"type": "Delegate"},
                        "sessionAttributes": {"marker": marker},
                    },
                })),
            )
            .await;
        assert_eq!(
            seeded.status,
            200,
            "case {case}: PutSession is served at an address that resolves, got {} {:?}",
            seeded.status,
            String::from_utf8_lossy(&seeded.body)
        );
    }

    // Each address reports its OWN conversation: the alias is part of the address,
    // so neither read sees what the other stored.
    for (case, path, marker) in [
        ("the numbered version", &through_version, "versioned"),
        ("the working copy", &through_draft, "draft"),
    ] {
        let read = emulator.send("GET", path, None).await;
        assert_eq!(
            read.status,
            200,
            "case {case}: the stored session is reported at its own address, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let stored = read.json();
        assert_eq!(
            stored
                .pointer("/sessionState/sessionAttributes/marker")
                .and_then(Value::as_str),
            Some(marker),
            "case {case}: expected the attributes seeded through this alias, got {stored:?}"
        );
    }

    // Removing one leaves the other: the delete is addressed as narrowly as the
    // read is.
    let removed = emulator.send("DELETE", &through_version, None).await;
    assert_eq!(
        removed.status,
        200,
        "the delete removes the session it addresses, got {} {:?}",
        removed.status,
        String::from_utf8_lossy(&removed.body)
    );
    let gone = emulator.send("GET", &through_version, None).await;
    assert_eq!(
        (gone.status, gone.error_message().as_str()),
        (404, session_absent(session_id).as_str()),
        "the removed session is reported absent, got {} {:?}",
        gone.status,
        String::from_utf8_lossy(&gone.body)
    );
    let survivor = emulator.send("GET", &through_draft, None).await;
    assert_eq!(
        survivor.status,
        200,
        "the other alias's conversation outlives it, got {} {:?}",
        survivor.status,
        String::from_utf8_lossy(&survivor.body)
    );
    assert_eq!(
        survivor
            .json()
            .pointer("/sessionState/sessionAttributes/marker")
            .and_then(Value::as_str),
        Some("draft"),
        "the surviving session is the one seeded through the working copy's alias, got {:?}",
        survivor.json()
    );
}
