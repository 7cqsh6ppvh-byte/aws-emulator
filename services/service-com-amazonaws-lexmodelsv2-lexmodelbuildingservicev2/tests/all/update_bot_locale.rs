// SPDX-License-Identifier: CC0-1.0

//! `UpdateBotLocale`: the settings a bot has for one locale, replaced.
//!
//! The RULE, from the operation's own documentation ("updates the settings that a
//! bot has for a specific locale") and from the one member the model gives an
//! omission rule of its own (`speakerDiarizationSettings`: "if you omit this
//! field, Amazon Lex keeps the setting currently stored on the bot locale. To
//! turn speaker diarization off, set `enabled` to false explicitly"): every
//! member of the request is the NEW value of that setting, so the stored settings
//! are REPLACED rather than patched — a setting the request leaves out the
//! updated locale no longer carries — except that one member, which an omission
//! keeps. The identity of the locale (the triple it lives in, its name, when it
//! was created) and what its last build left are not an update's to change.
//!
//! Every assertion is a round trip: what the update answered is read back through
//! `DescribeBotLocale`, so a reported value that was not stored fails the row.
//!
//! The rows span what the rule generalises over: which settings a locale was
//! created with, which the update names, which it drops, both published bounds of
//! the confidence threshold, and the member whose omission keeps the stored value.

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;

use crate::bot_locale::{host_bot, locale_body, locale_uri, locales_uri};
use crate::bot_lifecycle::{call, emulator, error_code, member};

/// The working copy a locale is authored in: "the version can only be the DRAFT
/// version" (`UpdateBotLocaleRequest$botVersion`).
const DRAFT: &str = "DRAFT";

/// The locale every row updates.
const LOCALE: &str = "en_US";

/// An Amazon Polly voice a locale can be built with (`VoiceSettings$voiceId`).
const VOICE: &str = "Joanna";
/// Another one, so a row can change the voice rather than only drop it.
const OTHER_VOICE: &str = "Matthew";

/// `UpdateBotLocale`'s URI:
/// `PUT /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}`.
fn update_uri(bot_id: &str) -> String {
    locale_uri(bot_id, DRAFT, LOCALE)
}

/// The members an update names, or drops, and that a read then reports back
/// unchanged. `nluIntentConfidenceThreshold` is compared numerically and
/// `speechDetectionSensitivity` against the documented standard level, exactly as
/// the create suite compares them.
const REPLACED_BY_UPDATE: [&str; 5] = [
    "description",
    "voiceSettings",
    "unifiedSpeechSettings",
    "audioFillerSettings",
    "generativeAISettings",
];

/// RULE: an update REPLACES the locale's settings — what it names is stored and
/// reported, what it leaves out is gone — and the locale's identity and build
/// status are not an update's to change.
#[tokio::test]
async fn an_update_replaces_the_settings_the_locale_holds() {
    // (case, the settings the locale is CREATED with, the update's own body)
    //
    // The rows differ along which settings are held before the update and which
    // the update names: one that adds a voice to a locale created without one,
    // one that changes the voice, one that drops every optional setting, one that
    // moves the threshold to each published bound, and one that changes nothing
    // but the description.
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "an update that gives a voiceless locale a voice",
            locale_body(LOCALE, 0.4, json!({})),
            locale_body(
                LOCALE,
                0.4,
                json!({"voiceSettings": {"voiceId": VOICE, "engine": "neural"}}),
            ),
        ),
        (
            "an update that changes the voice",
            locale_body(LOCALE, 0.4, json!({"voiceSettings": {"voiceId": VOICE}})),
            locale_body(
                LOCALE,
                0.4,
                json!({"voiceSettings": {"voiceId": OTHER_VOICE}}),
            ),
        ),
        (
            "an update that drops the voice the locale was created with",
            locale_body(
                LOCALE,
                0.4,
                json!({
                    "voiceSettings": {"voiceId": VOICE},
                    "description": "the voiced locale",
                }),
            ),
            locale_body(LOCALE, 0.4, json!({})),
        ),
        (
            "an update at the bottom of the published threshold range",
            locale_body(LOCALE, 0.4, json!({"voiceSettings": {"voiceId": VOICE}})),
            locale_body(LOCALE, 0.0, json!({"voiceSettings": {"voiceId": VOICE}})),
        ),
        (
            "an update at the top of it",
            locale_body(LOCALE, 0.4, json!({})),
            locale_body(LOCALE, 1.0, json!({"description": "at the top"})),
        ),
        (
            "an update that only describes the locale",
            locale_body(LOCALE, 0.55, json!({"description": "before"})),
            locale_body(LOCALE, 0.55, json!({"description": "after"})),
        ),
    ];

    for (index, (case, created, update)) in rows.into_iter().enumerate() {
        let router = emulator();
        let bot_id = host_bot(&router, &format!("UpdatableBot{index}")).await;
        let (status, stored) = call(
            &router,
            "PUT",
            &locales_uri(&bot_id, DRAFT),
            Some(created.clone()),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: CreateBotLocale must be accepted, got {status} {stored}"
        );

        let (status, updated) =
            call(&router, "PUT", &update_uri(&bot_id), Some(update.clone())).await;
        assert_eq!(
            status, 202,
            "case {case:?}: UpdateBotLocale must be accepted, got {status} {updated}"
        );

        // What the update reports, and what a read reports afterwards, are the
        // settings the request carried — the ones it left out being gone.
        let (status, read) = call(&router, "GET", &update_uri(&bot_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the updated locale must be readable, got {status} {read}"
        );
        for name in REPLACED_BY_UPDATE {
            let owed = member(&update, name);
            for (reported_by, body) in [("UpdateBotLocale", &updated), ("DescribeBotLocale", &read)]
            {
                let actual = member(body, name);
                assert_eq!(
                    actual, owed,
                    "case {case:?}: {reported_by} must report {name} as {owed}, got {actual}"
                );
            }
        }
        let owed_threshold = member(&update, "nluIntentConfidenceThreshold")
            .as_f64()
            .unwrap_or(f64::NAN);
        for (reported_by, body) in [("UpdateBotLocale", &updated), ("DescribeBotLocale", &read)] {
            let actual = member(body, "nluIntentConfidenceThreshold")
                .as_f64()
                .unwrap_or(f64::NAN);
            assert_eq!(
                actual, owed_threshold,
                "case {case:?}: {reported_by} must report the new threshold {owed_threshold}, \
                 got {actual}"
            );
            // The sensitivity an update names none for is the documented standard
            // level, the same one a create settles on.
            let sensitivity = member(body, "speechDetectionSensitivity");
            assert_eq!(
                sensitivity,
                json!(state::DEFAULT_SPEECH_DETECTION_SENSITIVITY),
                "case {case:?}: {reported_by} must report a sensitivity level, got \
                 {sensitivity}"
            );
        }

        // The locale's identity is not the update's to change, and neither is
        // what its last build left: a locale that was saved and not built is
        // still reported as the locale of that triple.
        for (name, owed) in [
            ("botId", json!(bot_id)),
            ("botVersion", json!(DRAFT)),
            ("localeId", json!(LOCALE)),
            (
                "localeName",
                json!(state::locale_name(LOCALE).unwrap_or_default()),
            ),
        ] {
            let actual = member(&read, name);
            assert_eq!(
                actual, owed,
                "case {case:?}: the update must leave {name} as {owed}, got {actual}"
            );
        }
    }
}

/// RULE: the one member the model gives an omission rule of its own is KEPT by an
/// update that omits it — "if you omit this field, Amazon Lex keeps the setting
/// currently stored on the bot locale. To turn speaker diarization off, set
/// `enabled` to false explicitly".
#[tokio::test]
async fn an_omitted_speaker_diarization_setting_is_kept() {
    // (case, the update's body, the setting owed afterwards)
    let rows: [(&str, Value, Value); 3] = [
        (
            "an update that omits it keeps what the locale holds",
            locale_body(LOCALE, 0.4, json!({})),
            json!({"enabled": true}),
        ),
        (
            "an update that turns it off explicitly",
            locale_body(
                LOCALE,
                0.4,
                json!({"speakerDiarizationSettings": {"enabled": false}}),
            ),
            json!({"enabled": false}),
        ),
        (
            "an update that turns it on explicitly",
            locale_body(
                LOCALE,
                0.4,
                json!({"speakerDiarizationSettings": {"enabled": true}}),
            ),
            json!({"enabled": true}),
        ),
    ];

    for (index, (case, update, owed)) in rows.into_iter().enumerate() {
        let router = emulator();
        let bot_id = host_bot(&router, &format!("DiarizedBot{index}")).await;
        let created = locale_body(
            LOCALE,
            0.4,
            json!({"speakerDiarizationSettings": {"enabled": true}}),
        );
        let (status, body) = call(
            &router,
            "PUT",
            &locales_uri(&bot_id, DRAFT),
            Some(created),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: CreateBotLocale must be accepted, got {status} {body}"
        );

        let (status, updated) = call(&router, "PUT", &update_uri(&bot_id), Some(update)).await;
        assert_eq!(
            status, 202,
            "case {case:?}: UpdateBotLocale must be accepted, got {status} {updated}"
        );
        let (_, read) = call(&router, "GET", &update_uri(&bot_id), None).await;
        for (reported_by, body) in [("UpdateBotLocale", &updated), ("DescribeBotLocale", &read)] {
            let actual = member(body, "speakerDiarizationSettings");
            assert_eq!(
                actual, owed,
                "case {case:?}: {reported_by} must report {owed}, got {actual}"
            );
        }
    }
}

/// RULE: an update whose locale this control plane does not hold is refused with
/// the modelled `PreconditionFailedException` — this operation models no
/// not-found error — and stores nothing.
#[tokio::test]
async fn an_update_of_a_locale_that_does_not_resolve_is_refused() {
    let router = emulator();
    let bot_id = host_bot(&router, "UnlocalizedBot").await;

    // (case, the bot id and locale id the update addresses)
    let rows: [(&str, String, &str); 3] = [
        (
            "a locale the bot does not hold",
            bot_id.clone(),
            "de_DE",
        ),
        (
            "a locale of a bot this control plane does not hold",
            "ZZZZZZZZZZ".to_string(),
            LOCALE,
        ),
        (
            "the locale of a bot with no locales at all",
            bot_id.clone(),
            LOCALE,
        ),
    ];

    for (case, addressed_bot, locale_id) in rows {
        let (status, body) = call(
            &router,
            "PUT",
            &locale_uri(&addressed_bot, DRAFT, locale_id),
            Some(locale_body(locale_id, 0.4, json!({}))),
        )
        .await;
        assert_eq!(
            status, 412,
            "case {case:?}: expected HTTP 412, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "PreconditionFailedException",
            "case {case:?}: expected the modelled precondition failure, got {body}"
        );
        // Nothing was created by the refused update: the read is still the
        // not-found this service answers for a locale it does not hold.
        let (read_status, _) = call(
            &router,
            "GET",
            &locale_uri(&addressed_bot, DRAFT, locale_id),
            None,
        )
        .await;
        assert_eq!(
            read_status, 404,
            "case {case:?}: a refused update stores nothing, got {read_status}"
        );
    }
}
