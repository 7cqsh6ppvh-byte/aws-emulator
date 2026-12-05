// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `DeleteCustomVocabulary`, the operation that removes the custom
//! vocabulary of one bot locale.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator serves on
//! its socket, so the restJson1 routing, the modelled constraints and the error envelopes are
//! exercised exactly as a client sees them. The harness and the bot/locale setup are the
//! earlier suites', reused rather than copied.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one case:
//!
//! * a delete removes the vocabulary of the locale the triple names together with every
//!   phrase it holds, and reports that triple under the status of a vocabulary being removed,
//!   so afterwards the vocabulary reads of that locale answer the resource they cannot find
//!   and a vocabulary created there again holds nothing of what went;
//! * the locale itself stays, and a delete touches only the vocabulary it names: another
//!   locale of the same bot version, and the same locale id of another bot, keep every phrase
//!   they hold;
//! * a triple this control plane holds no vocabulary under — a bot it does not hold, a locale
//!   that version has none of, or a locale holding no vocabulary at all — is refused with the
//!   error this operation's model declares, naming the resource of the request path that does
//!   not exist, and removes nothing.

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{call, create_body, create_bot, emulator, error_code, member, text};
use crate::bot_locale::{locale_body, locale_uri, locales_uri};

/// `DeleteCustomVocabulary`'s URI: `DELETE /bots/{botId}/botversions/{botVersion}
/// /botlocales/{localeId}/customvocabulary`.
fn vocabulary_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}\
         /customvocabulary"
    )
}

/// `BatchCreateCustomVocabularyItem`'s URI — how a vocabulary is brought into being here.
fn batch_create_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!("{}/DEFAULT/batchcreate", vocabulary_uri(bot_id, bot_version, locale_id))
}

/// `ListCustomVocabularyItems`' URI.
fn list_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!("{}/DEFAULT/list", vocabulary_uri(bot_id, bot_version, locale_id))
}

/// `DescribeCustomVocabularyMetadata`'s URI.
fn metadata_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!("{}/DEFAULT/metadata", vocabulary_uri(bot_id, bot_version, locale_id))
}

/// Create a bot and one locale of its `DRAFT` version for a vocabulary to belong to.
async fn bot_with_locale(router: &MultiServiceRouter, name: &str, locale_id: &str) -> String {
    let bot_id = create_bot(router, &create_body(name, 300, json!({}))).await;
    add_locale(router, &bot_id, locale_id).await;
    bot_id
}

/// Add one more locale to a bot's `DRAFT` version.
async fn add_locale(router: &MultiServiceRouter, bot_id: &str, locale_id: &str) {
    let (status, created) = call(
        router,
        "PUT",
        &locales_uri(bot_id, "DRAFT"),
        Some(locale_body(locale_id, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected the locale {locale_id:?} the vocabulary belongs to to be created, got \
         {status} {created:?}"
    );
}

/// Bring the vocabulary of one locale into being around `phrases`, and answer the `itemId`
/// each phrase was created under.
///
/// The modelled `CreateCustomVocabularyItemsList` carries at most ten entries, so a row never
/// asks for more than that in one call.
async fn create_phrases(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
    phrases: &[&str],
) -> Vec<String> {
    let entries: Vec<Value> = phrases.iter().map(|phrase| json!({ "phrase": phrase })).collect();
    let (status, created) = call(
        router,
        "PUT",
        &batch_create_uri(bot_id, "DRAFT", locale_id),
        Some(json!({ "customVocabularyItemList": entries })),
    )
    .await;
    let resources = member(&created, "resources");
    let resources = resources
        .as_array()
        .unwrap_or_else(|| panic!("expected a resources list, got {created:?}"))
        .clone();
    assert_eq!(
        (status, resources.len()),
        (200, phrases.len()),
        "expected the batch to create every phrase of {phrases:?}, got {status} {created:?}"
    );
    resources.iter().map(|item| text(item, "itemId")).collect()
}

/// The phrases one locale's vocabulary holds, as `ListCustomVocabularyItems` serves them,
/// with the status that read answered.
async fn listed(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
) -> (u16, Vec<String>, Value) {
    let (status, served) = call(
        router,
        "POST",
        &list_uri(bot_id, "DRAFT", locale_id),
        // The modelled `maxResults` range is 1..1000, so one page holds every phrase a
        // locale's vocabulary can.
        Some(json!({ "maxResults": 1000 })),
    )
    .await;
    if status != 200 {
        return (status, Vec::new(), served);
    }
    let items = member(&served, "customVocabularyItems");
    let phrases = items
        .as_array()
        .unwrap_or_else(|| panic!("expected a list of items, got {served:?}"))
        .iter()
        .map(|item| text(item, "phrase"))
        .collect();
    (status, phrases, served)
}

/// One row of the deletion table: the locale the vocabulary belongs to and the phrases it
/// holds when the delete removes it.
struct Case {
    what: &'static str,
    locale_id: &'static str,
    phrases: &'static [&'static str],
}

/// The table the deletion assertions run over: rows differ in the locale id, in how many
/// phrases the vocabulary holds — one, several, and the ten the modelled create list carries
/// at most — and in whether a phrase holds the characters a JSON document has to escape.
const DELETION_CASES: &[Case] = &[
    Case {
        what: "a vocabulary holding one phrase",
        locale_id: "en_US",
        phrases: &["tulips"],
    },
    Case {
        what: "a vocabulary holding several phrases",
        locale_id: "de_DE",
        phrases: &["tulpen", "rosen", "lilien"],
    },
    Case {
        what: "a vocabulary holding a phrase with characters a JSON document escapes",
        locale_id: "ja_JP",
        phrases: &["the \"best\" tulips\\", "roses"],
    },
    Case {
        what: "a vocabulary holding the ten phrases one create list carries at most",
        locale_id: "es_419",
        phrases: &[
            "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve", "diez",
        ],
    },
];

/// A delete removes the vocabulary of the locale it names with every phrase it holds, reports
/// the triple under the status of a vocabulary being removed, and leaves the locale itself.
///
/// RULE: a custom vocabulary is removed from the locale that identifies it, so the call drops
/// the record and the phrases it holds and reports that triple under the modelled status of
/// one being removed; afterwards every vocabulary read of the locale answers the resource it
/// cannot find, while the locale and everything else defined in it is still there.
#[tokio::test]
async fn a_delete_removes_the_vocabulary_of_the_locale_it_names() {
    let router = emulator();

    for (at, Case {
        what,
        locale_id,
        phrases,
    }) in DELETION_CASES.iter().enumerate()
    {
        // A bot name is unique per store, so each row hangs its vocabulary off its own bot.
        let bot_id = bot_with_locale(&router, &format!("VocabularyDeleteBot{at}"), locale_id).await;
        let item_ids = create_phrases(&router, &bot_id, locale_id, phrases).await;

        // What the locale holds before the delete is exactly what was created.
        let (status, held, served) = listed(&router, &bot_id, locale_id).await;
        assert_eq!(
            (status, held.clone()),
            (
                200,
                phrases.iter().map(|p| (*p).to_string()).collect::<Vec<String>>()
            ),
            "case {what:?}: the locale must hold the phrases that were created, got {status} \
             {served:?}"
        );

        let (status, deleted) = call(
            &router,
            "DELETE",
            &vocabulary_uri(&bot_id, "DRAFT", locale_id),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                text(&deleted, "botId"),
                text(&deleted, "botVersion"),
                text(&deleted, "localeId"),
                text(&deleted, "customVocabularyStatus"),
            ),
            (
                202,
                bot_id.clone(),
                "DRAFT".to_string(),
                (*locale_id).to_string(),
                state::CUSTOM_VOCABULARY_STATUS_DELETING.to_string(),
            ),
            "case {what:?}: the delete must report the triple it removed under the status of a \
             vocabulary being removed, got {status} {deleted:?}"
        );

        // Nothing of the vocabulary is readable afterwards: neither its phrases nor its
        // metadata.
        let (status, _, refused) = listed(&router, &bot_id, locale_id).await;
        assert_eq!(
            (
                status,
                error_code(&refused).to_string(),
                text(&refused, "message")
            ),
            (
                404,
                "ResourceNotFoundException".to_string(),
                state::RESOURCE_NOT_FOUND_MESSAGE.to_string()
            ),
            "case {what:?}: the removed vocabulary must have no phrases to list, got {status} \
             {refused:?}"
        );
        let (status, refused) = call(
            &router,
            "GET",
            &metadata_uri(&bot_id, "DRAFT", locale_id),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                error_code(&refused).to_string(),
                text(&refused, "message")
            ),
            (
                404,
                "ResourceNotFoundException".to_string(),
                state::RESOURCE_NOT_FOUND_MESSAGE.to_string()
            ),
            "case {what:?}: the removed vocabulary must have no metadata to report, got \
             {status} {refused:?}"
        );

        // A second delete of the same triple finds nothing to remove, and says which
        // resource of the request path does not exist.
        let (status, again) = call(
            &router,
            "DELETE",
            &vocabulary_uri(&bot_id, "DRAFT", locale_id),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                error_code(&again).to_string(),
                text(&again, "message")
            ),
            (
                412,
                "PreconditionFailedException".to_string(),
                state::request_path_resource_missing(
                    state::EXPORTED_CUSTOM_VOCABULARY_LABEL,
                    &[("locale id", locale_id)]
                )
            ),
            "case {what:?}: deleting the vocabulary twice must be refused, got {status} \
             {again:?}"
        );

        // The locale the vocabulary belonged to is untouched — the vocabulary was removed
        // FROM it — so a vocabulary can be created there again, holding nothing of what went.
        let (status, locale) = call(
            &router,
            "GET",
            &locale_uri(&bot_id, "DRAFT", locale_id),
            None,
        )
        .await;
        assert_eq!(
            (status, text(&locale, "localeId")),
            (200, (*locale_id).to_string()),
            "case {what:?}: the locale must outlive the vocabulary removed from it, got \
             {status} {locale:?}"
        );
        let recreated = create_phrases(&router, &bot_id, locale_id, &["a phrase created after"]).await;
        let (status, held, served) = listed(&router, &bot_id, locale_id).await;
        assert_eq!(
            (status, held),
            (200, vec!["a phrase created after".to_string()]),
            "case {what:?}: the vocabulary created after the delete must hold nothing of what \
             went, got {status} {served:?}"
        );
        assert!(
            recreated.iter().all(|minted| !item_ids.contains(minted)),
            "case {what:?}: the phrases created after the delete must carry ids of their own, \
             got {recreated:?} against {item_ids:?}"
        );
    }
}

/// A delete touches only the vocabulary of the triple it names.
///
/// RULE: a custom vocabulary belongs to one locale of one bot version, so removing one leaves
/// every other vocabulary — another locale of the same version, and the same locale id of
/// another bot — exactly as it was.
#[tokio::test]
async fn a_delete_touches_only_the_vocabulary_it_names() {
    let router = emulator();
    let locale = "en_US";
    let neighbour_locale = "de_DE";

    let bot_id = bot_with_locale(&router, "VocabularyNamedBot", locale).await;
    add_locale(&router, &bot_id, neighbour_locale).await;
    let other_bot = bot_with_locale(&router, "VocabularyOtherBot", locale).await;

    create_phrases(&router, &bot_id, locale, &["tulips", "roses"]).await;
    create_phrases(&router, &bot_id, neighbour_locale, &["tulpen"]).await;
    create_phrases(&router, &other_bot, locale, &["orchids", "peonies"]).await;

    let (status, deleted) = call(
        &router,
        "DELETE",
        &vocabulary_uri(&bot_id, "DRAFT", locale),
        None,
    )
    .await;
    assert_eq!(
        (status, text(&deleted, "localeId")),
        (202, locale.to_string()),
        "expected the vocabulary of the named locale to be removed, got {status} {deleted:?}"
    );

    for (what, bot, locale_id, kept) in [
        (
            "another locale of the same bot version",
            &bot_id,
            neighbour_locale,
            vec!["tulpen".to_string()],
        ),
        (
            "the same locale id of another bot",
            &other_bot,
            locale,
            vec!["orchids".to_string(), "peonies".to_string()],
        ),
    ] {
        let (status, held, served) = listed(&router, bot, locale_id).await;
        assert_eq!(
            (status, held),
            (200, kept),
            "case {what:?}: the vocabulary the delete did not name must keep every phrase it \
             holds, got {status} {served:?}"
        );
        let (status, metadata) = call(&router, "GET", &metadata_uri(bot, "DRAFT", locale_id), None).await;
        assert_eq!(
            (status, text(&metadata, "localeId")),
            (200, locale_id.to_string()),
            "case {what:?}: that vocabulary must still have metadata to report, got {status} \
             {metadata:?}"
        );
    }
}

/// A delete naming a resource this control plane does not hold is refused, and removes
/// nothing.
///
/// RULE: the resources of the request path are resolved outside in — the bot and its version,
/// then the locale of that version, then the vocabulary of that locale — so a request naming
/// one this control plane does not hold is answered with the modelled
/// `PreconditionFailedException` (HTTP 412) stating the first resource that failed to resolve
/// and the identifiers the request carried for it, and nothing is removed.
#[tokio::test]
async fn a_delete_naming_a_resource_this_service_does_not_hold_is_refused() {
    let router = emulator();
    let locale = "en_US";
    let empty_locale = "fr_CA";

    let bot_id = bot_with_locale(&router, "VocabularyAbsentBot", locale).await;
    // A locale of the same bot that holds no vocabulary at all.
    add_locale(&router, &bot_id, empty_locale).await;
    create_phrases(&router, &bot_id, locale, &["tulips", "roses"]).await;

    // A bot id satisfying the modelled `Id` shape (ten alphanumerics) that no bot carries.
    let unknown_bot = "ZZZZ999999";
    let cases: [(&str, &str, &str, String); 4] = [
        (
            "a bot id no bot carries",
            unknown_bot,
            locale,
            state::request_path_resource_missing(
                state::EXPORTED_BOT_LABEL,
                &[("id", unknown_bot), ("version", "DRAFT")],
            ),
        ),
        (
            "a locale the bot version has none of",
            &bot_id,
            "nl_NL",
            state::request_path_resource_missing(
                state::EXPORTED_BOT_LOCALE_LABEL,
                &[("id", "nl_NL")],
            ),
        ),
        (
            "a locale id no supported locale carries",
            &bot_id,
            "xx_XX",
            state::request_path_resource_missing(
                state::EXPORTED_BOT_LOCALE_LABEL,
                &[("id", "xx_XX")],
            ),
        ),
        (
            "a locale of the bot that holds no vocabulary",
            &bot_id,
            empty_locale,
            state::request_path_resource_missing(
                state::EXPORTED_CUSTOM_VOCABULARY_LABEL,
                &[("locale id", empty_locale)],
            ),
        ),
    ];

    for (what, bot, locale_id, expected) in &cases {
        let (status, refused) = call(
            &router,
            "DELETE",
            &vocabulary_uri(bot, "DRAFT", locale_id),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                error_code(&refused).to_string(),
                text(&refused, "message")
            ),
            (
                412,
                "PreconditionFailedException".to_string(),
                expected.clone()
            ),
            "case {what:?}: expected the resource this service does not hold to be refused, got \
             {status} {refused:?}"
        );
    }

    // None of the refusals removed the vocabulary the bot does hold.
    let (status, held, served) = listed(&router, &bot_id, locale).await;
    assert_eq!(
        (status, held),
        (200, vec!["tulips".to_string(), "roses".to_string()]),
        "the refusals must leave the vocabulary the bot holds exactly as it was, got {status} \
         {served:?}"
    );
}
