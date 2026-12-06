// SPDX-License-Identifier: CC0-1.0

//! What the five session-addressed operations answer at one address whose locale EXISTS but
//! was never built, driven end to end over HTTP against the control plane that holds the bot.
//!
//! The rule, one level above the recorded case (a `GetSession` for a session id nothing had
//! stored, on a bot whose `DRAFT` `en_US` locale was authored and reports `NotBuilt`):
//!
//! > Whether a call addressed by the four session `@httpLabel` values needs the addressed
//! > locale to have a runtime MODEL is decided by the call, not by the address. The calls that
//! > interpret an utterance or seed a dialog state (`RecognizeText`, `RecognizeUtterance`,
//! > `PutSession`) need one, so a locale with no built model is refused AS the address: HTTP
//! > 404 `ResourceNotFoundException` with the variable-free sentence "The provided
//! > BotId/BotLocale combination is not valid. Please update the BotId/BotLocale combination
//! > and retry your request.". The calls that only REPORT or REMOVE the session those labels
//! > key (`GetSession`, `DeleteSession`) need none, so at the SAME address a session id
//! > nothing stored is HTTP 404 `ResourceNotFoundException` with the session's own sentence,
//! > "The session for user " + the `sessionId` the request carried + " doesn’t exist or has
//! > expired." (the apostrophe is U+2019) — the only discriminator a caller has between "this
//! > bot address cannot serve traffic" and "there is no such conversation".
//!
//! The rows span what the rule generalises over:
//!
//! * how far the locale was authored before the build was skipped: created and left with only
//!   the fallback intent the control plane adds to a locale, and authored with an intent, a
//!   sample utterance and a required prompted slot — enough to build, with no build submitted;
//! * which locale, over four ids of the published set the control plane accepts
//!   (`service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state::SUPPORTED_LOCALES`),
//!   including one whose id carries digits;
//! * all five operations the four labels address, each called twice, since neither refusal may
//!   change what the next caller is told;
//! * the `sessionId` forms the member admits
//!   (`smithy_query(query="shape",shape="SessionId")`: `@length 2..100`, pattern
//!   `^[0-9a-zA-Z._:-]+$`), because the session's sentence names the id the request carried;
//! * and, in the second test, the same bot holding a locale that WAS built beside one that was
//!   not: the built address serves the turn and then reports the session it opened, while the
//!   unbuilt address refuses the turn and still answers the read as the session it addresses.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{
    session_absent, session_id_forms as session_ids, Emulator, Reply, LOCALE_NOT_VALID, TEST_ALIAS,
};

/// The `requestContentType` `RecognizeUtterance` accepts for a typed utterance.
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// One operation addressed by the four session `@httpLabel` values: the two that report or
/// remove the stored session, the one that seeds a dialog state, and the two encodings of one
/// turn. Every row below is driven through all five, so what is asserted is which of them the
/// locale's build state can refuse.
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

    /// Does this call need the bot's runtime MODEL behind the address? The two that interpret
    /// an utterance and the one that seeds a dialog state do; the read and the delete answer
    /// from the session store the four labels key.
    fn needs_the_model(self) -> bool {
        !matches!(self, Self::GetSession | Self::DeleteSession)
    }

    /// Send this call against the session `path`, with a body its own model accepts, so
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
                        Some(json!({"text": "i would like a chocolate shake"})),
                    )
                    .await
            }
            Self::RecognizeUtterance => {
                emulator
                    .send_raw(
                        "POST",
                        &format!("{path}/utterance"),
                        Bytes::from_static(b"i would like a chocolate shake"),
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

/// Assert one reply is the 404 `ResourceNotFoundException` carrying `expected`.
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

/// The locales this suite creates on a bot's working copy and leaves as created: the case, the
/// locale id, and whether an intent with a sample utterance and a required prompted slot is
/// authored in it.
const NOT_BUILT_LOCALES: [(&str, &str, bool); 4] = [
    ("authored, ready to build, never built", "en_US", true),
    ("created, nothing authored beyond the fallback intent", "ja_JP", false),
    ("authored, ready to build, another language", "pt_BR", true),
    ("created, nothing authored, a locale id carrying digits", "es_419", false),
];

/// RULE: at an address whose locale exists and was never built, the two reporting calls answer
/// the SESSION their four labels key and the three model-needing calls answer the ADDRESS — on
/// every locale row, for every `sessionId` form, and twice over, since neither changes anything.
#[tokio::test]
async fn an_unbuilt_locale_refuses_the_turn_and_reports_the_session_as_absent() {
    let emulator = Emulator::new();
    let bot_id = emulator.create_bot("NotBuiltLocaleBot").await;
    for (_, locale_id, authored) in NOT_BUILT_LOCALES {
        emulator.create_locale(&bot_id, locale_id).await;
        if authored {
            emulator.create_intent_with_slot(&bot_id, locale_id).await;
        }
    }
    emulator.settle_control_plane();

    // Every row addresses a locale the control plane HOLDS and reports as not built: that is
    // the condition under test, so each row states it before it is driven.
    for (case, locale_id, _) in NOT_BUILT_LOCALES {
        let status = emulator.bot_locale_status(&bot_id, locale_id).await;
        assert_eq!(
            status, "NotBuilt",
            "case {case:?}: the locale must exist and be unbuilt, got {status:?}"
        );
    }

    for (case, locale_id, _) in NOT_BUILT_LOCALES {
        for (id_case, session_id) in session_ids() {
            let path = format!(
                "/bots/{bot_id}/botAliases/{TEST_ALIAS}/botLocales/{locale_id}/sessions/\
                 {session_id}"
            );
            for call in session_calls() {
                let expected = if call.needs_the_model() {
                    LOCALE_NOT_VALID.to_string()
                } else {
                    session_absent(&session_id)
                };
                // Twice: a refused turn opens no session and a refused read removes none, so
                // the second call is told exactly what the first was.
                for attempt in 1..=2 {
                    let reply = call.send(&emulator, &path).await;
                    let case = format!(
                        "{case:?} with {id_case} on {}, try {attempt}",
                        call.name()
                    );
                    assert_refused(&case, &reply, &expected);
                }
            }
        }
    }
}

/// RULE's other side, on one bot holding both: building a locale is what makes the turn
/// servable there — and the read answers the session at BOTH addresses, reporting the session
/// the served turn opened under the built locale while the unbuilt one, carrying the same
/// `sessionId`, reports that session as absent and leaves it stored.
#[tokio::test]
async fn building_one_locale_moves_the_turn_and_leaves_the_read_on_the_session() {
    const BUILT: &str = "en_US";
    const LEFT_UNBUILT: &str = "de_DE";

    let emulator = Emulator::new();
    let bot_id = emulator.create_bot("BuiltBesideNotBuiltBot").await;
    for locale_id in [BUILT, LEFT_UNBUILT] {
        emulator.create_locale(&bot_id, locale_id).await;
        emulator.create_intent_with_slot(&bot_id, locale_id).await;
    }
    emulator.settle_control_plane();
    emulator.build_locale(&bot_id, BUILT).await;

    for (locale_id, expected_status) in [(BUILT, "Built"), (LEFT_UNBUILT, "NotBuilt")] {
        let status = emulator.bot_locale_status(&bot_id, locale_id).await;
        assert_eq!(
            status, expected_status,
            "locale {locale_id:?}: expected botLocaleStatus {expected_status:?}, got {status:?}"
        );
    }

    let session_id = "probe.session:1-A";
    let path = |locale_id: &str| {
        format!("/bots/{bot_id}/botAliases/{TEST_ALIAS}/botLocales/{locale_id}/sessions/{session_id}")
    };

    // Before anything is stored, the read at the BUILT address answers the session too: the
    // built model is not what makes the session's sentence reachable.
    let absent = Call::GetSession.send(&emulator, &path(BUILT)).await;
    assert_refused(
        "a built locale holding no session",
        &absent,
        &session_absent(session_id),
    );

    // The turn is served where the locale was built, and the read then reports the session it
    // opened.
    let turn = Call::RecognizeText.send(&emulator, &path(BUILT)).await;
    assert_eq!(
        turn.status,
        200,
        "the built locale serves the turn, got {} {:?}",
        turn.status,
        String::from_utf8_lossy(&turn.body)
    );
    let stored = Call::GetSession.send(&emulator, &path(BUILT)).await;
    assert_eq!(
        stored.status,
        200,
        "the session the served turn opened is reported, got {} {:?}",
        stored.status,
        String::from_utf8_lossy(&stored.body)
    );
    assert_eq!(
        stored.json().get("sessionId").and_then(Value::as_str),
        Some(session_id),
        "the read reports the session it addressed, got {:?}",
        stored.json()
    );

    // The locale left unbuilt refuses the turn as the address...
    let refused = Call::RecognizeText
        .send(&emulator, &path(LEFT_UNBUILT))
        .await;
    assert_refused(
        "the locale left unbuilt on the same bot",
        &refused,
        LOCALE_NOT_VALID,
    );
    // ...and answers the read and the delete as the session IT addresses, which is another key:
    // the session stored under the built locale is neither reported nor removed there.
    for call in [Call::GetSession, Call::DeleteSession] {
        let reply = call.send(&emulator, &path(LEFT_UNBUILT)).await;
        assert_refused(
            &format!("the unbuilt locale on {}", call.name()),
            &reply,
            &session_absent(session_id),
        );
        let survives = Call::GetSession.send(&emulator, &path(BUILT)).await;
        assert_eq!(
            survives.status,
            200,
            "after {} at the unbuilt address the stored session survives, got {} {:?}",
            call.name(),
            survives.status,
            String::from_utf8_lossy(&survives.body)
        );
    }
}
