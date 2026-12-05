// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `BatchCreateCustomVocabularyItem`, the operation that creates
//! the phrases of one bot locale's custom vocabulary.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator serves on
//! its socket, so the restJson1 routing, the modelled constraints and the error envelopes are
//! exercised exactly as a client sees them. The harness itself is the bot lifecycle suite's,
//! reused rather than copied.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one case:
//!
//! * a batch create applies every entry it can, so the phrases it created are served back
//!   under `resources` — each under a minted `itemId` — and are what
//!   `ListCustomVocabularyItems` then serves and `DescribeCustomVocabularyMetadata` reports
//!   the status of, a locale that held no vocabulary at all included;
//! * a vocabulary holds one phrase once, so an entry whose phrase is already taken creates
//!   nothing and is reported under `errors` with the modelled `ErrorCode` for why: a phrase
//!   the vocabulary already holds as `RESOURCE_ALREADY_EXISTS`, and a phrase the request
//!   itself carries more than once as `DUPLICATE_INPUT`, once for that phrase and created for
//!   none of its entries;
//! * an entry of `errors` names the entry it refused by the phrase it carried, as the JSON
//!   document stating it, because a create entry carries no `itemId`;
//! * a bot, bot version and locale this control plane does not hold is refused with the one
//!   sentence this service states for a resource it cannot find, and creates nothing;
//! * the per-locale phrase quota bounds the vocabulary: past it the call answers the modelled
//!   quota error and the locale keeps exactly the phrases it held.

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{call, create_body, create_bot, emulator, error_code, member, text};
use crate::bot_locale::{locale_body, locales_uri};

/// The locale every vocabulary of this suite belongs to.
const LOCALE: &str = "en_US";

/// `BatchCreateCustomVocabularyItem`'s URI: `PUT /bots/{botId}/botversions/{botVersion}
/// /botlocales/{localeId}/customvocabulary/DEFAULT/batchcreate`.
fn batch_create_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}\
         /customvocabulary/DEFAULT/batchcreate"
    )
}

/// `ListCustomVocabularyItems`' URI.
fn list_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}\
         /customvocabulary/DEFAULT/list"
    )
}

/// `DescribeCustomVocabularyMetadata`'s URI.
fn metadata_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}\
         /customvocabulary/DEFAULT/metadata"
    )
}

/// One entry of a `customVocabularyItemList`: a `NewCustomVocabularyItem` carrying the phrase
/// and, where the row states them, the weight and the display form.
fn entry(phrase: &str, weight: Option<i32>, display_as: Option<&str>) -> Value {
    let mut body = json!({ "phrase": phrase });
    let object = body.as_object_mut().expect("the entry is a JSON object");
    if let Some(weight) = weight {
        object.insert("weight".to_string(), json!(weight));
    }
    if let Some(display_as) = display_as {
        object.insert("displayAs".to_string(), json!(display_as));
    }
    body
}

/// How this service names a create entry in an error: the JSON document stating its phrase,
/// built here from the phrase rather than read off the response.
fn entry_id(phrase: &str) -> String {
    serde_json::to_string(&json!({ "phrase": phrase })).expect("the entry id is a JSON document")
}

/// The sentence the service states for an entry it could not apply: the fixed subject naming
/// the entry, and the clause the row states.
fn refusal_message(phrase: &str, clause: &str) -> String {
    format!(
        "Failed to create resource with phrase: {} {clause}",
        entry_id(phrase)
    )
}

/// The clause an entry whose phrase the vocabulary already holds is refused with.
const ALREADY_EXISTS_CLAUSE: &str = "because it already exists.";

/// The clause an entry whose phrase the request itself carries more than once is refused
/// with.
const DUPLICATE_CLAUSE: &str = "because the input list contains a duplicate of this phrase.";

/// Call `BatchCreateCustomVocabularyItem` with the entries `entries` names.
async fn batch_create(
    router: &MultiServiceRouter,
    bot_id: &str,
    bot_version: &str,
    locale_id: &str,
    entries: Vec<Value>,
) -> (u16, Value) {
    call(
        router,
        "PUT",
        &batch_create_uri(bot_id, bot_version, locale_id),
        Some(json!({ "customVocabularyItemList": entries })),
    )
    .await
}

/// The items one locale's vocabulary holds, as `ListCustomVocabularyItems` serves them, with
/// the status the listing answered.
async fn listed(router: &MultiServiceRouter, bot_id: &str, locale_id: &str) -> (u16, Vec<Value>) {
    let (status, listed) = call(
        router,
        "POST",
        &list_uri(bot_id, "DRAFT", locale_id),
        // The modelled `maxResults` range is 1..1000, so one page holds every phrase a
        // locale's vocabulary can.
        Some(json!({ "maxResults": 1000 })),
    )
    .await;
    if status != 200 {
        return (status, Vec::new());
    }
    let items = member(&listed, "customVocabularyItems");
    let items = items
        .as_array()
        .unwrap_or_else(|| panic!("expected a list of items, got {listed:?}"))
        .clone();
    (status, items)
}

/// What one entry of a response's list carries: the phrase, the weight and the display form.
fn phrase_of(item: &Value) -> (String, Value, Value) {
    (
        text(item, "phrase"),
        member(item, "weight"),
        member(item, "displayAs"),
    )
}

/// What one entry of `errors` carries: the entry it names, the modelled `ErrorCode` and the
/// sentence stating why.
fn refusal_of(entry: &Value) -> (String, String, String) {
    (
        text(entry, "itemId"),
        text(entry, "errorCode"),
        text(entry, "errorMessage"),
    )
}

/// Create a bot with one DRAFT locale for its vocabulary to belong to.
async fn bot_with_locale(router: &MultiServiceRouter, name: &str) -> String {
    let bot_id = create_bot(router, &create_body(name, 300, json!({}))).await;
    let (status, created) = call(
        router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(LOCALE, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected the locale the vocabulary belongs to to be created, got {status} {created:?}"
    );
    bot_id
}

/// One row of the batch-create table.
struct Batch {
    case: &'static str,
    /// The entries the request carries: `(phrase, weight, displayAs)` each.
    entries: Vec<(&'static str, Option<i32>, Option<&'static str>)>,
    /// The items the batch must report as created, in the order it reports them.
    created: Vec<(&'static str, Option<i32>, Option<&'static str>)>,
    /// The entries it must refuse: `(phrase, errorCode, the clause stating why)` each.
    refused: Vec<(&'static str, &'static str, &'static str)>,
    /// The phrases the locale must then hold, in the order the listing serves them.
    held: Vec<&'static str>,
}

/// A batch create applies every entry it can and refuses the rest per entry, and what it
/// created is what the vocabulary reads then serve.
///
/// RULE: a vocabulary holds one phrase once, so a batch create creates every entry whose
/// phrase is free — under an `itemId` it mints — and refuses the rest per entry, under
/// `RESOURCE_ALREADY_EXISTS` for a phrase the vocabulary already holds and under
/// `DUPLICATE_INPUT` for a phrase the request itself repeats, creating nothing for it.
///
/// The rows differ along what the rule generalises over: how many entries a request carries,
/// which optional members each states, whether the phrase is free, already held, repeated
/// inside the request, both at once, or carried three times, and whether the phrase holds the
/// characters a JSON document has to escape.
#[tokio::test]
async fn a_batch_create_applies_the_entries_it_can_and_refuses_the_rest_per_entry() {
    let router = emulator();
    let bot_id = bot_with_locale(&router, "VocabularyBatchBot").await;

    // Before any create, the locale holds no custom vocabulary at all.
    let (status, _) = listed(&router, &bot_id, LOCALE).await;
    assert_eq!(
        status, 404,
        "a locale that holds no custom vocabulary must have none to list, got {status}"
    );

    let cases: Vec<Batch> = vec![
        Batch {
            case: "two free phrases, one stating a weight and a display form and one neither",
            entries: vec![("tulips", Some(2), Some("Tulips")), ("roses", None, None)],
            created: vec![("tulips", Some(2), Some("Tulips")), ("roses", None, None)],
            refused: Vec::new(),
            held: vec!["tulips", "roses"],
        },
        Batch {
            case: "a phrase the vocabulary already holds beside a free one",
            entries: vec![("roses", Some(3), None), ("lilies", Some(1), Some("Lilies"))],
            created: vec![("lilies", Some(1), Some("Lilies"))],
            refused: vec![(
                "roses",
                state::ERROR_CODE_RESOURCE_ALREADY_EXISTS,
                ALREADY_EXISTS_CLAUSE,
            )],
            held: vec!["tulips", "roses", "lilies"],
        },
        Batch {
            case: "one phrase carried twice, and nothing else",
            entries: vec![("daisies", None, None), ("daisies", Some(1), None)],
            created: Vec::new(),
            refused: vec![(
                "daisies",
                state::ERROR_CODE_DUPLICATE_INPUT,
                DUPLICATE_CLAUSE,
            )],
            held: vec!["tulips", "roses", "lilies"],
        },
        Batch {
            case: "one phrase carried three times beside a free one",
            entries: vec![
                ("orchids", None, None),
                ("peonies", Some(0), None),
                ("orchids", Some(3), Some("Orchids")),
                ("orchids", None, None),
            ],
            created: vec![("peonies", Some(0), None)],
            refused: vec![(
                "orchids",
                state::ERROR_CODE_DUPLICATE_INPUT,
                DUPLICATE_CLAUSE,
            )],
            held: vec!["tulips", "roses", "lilies", "peonies"],
        },
        Batch {
            case: "a phrase the vocabulary holds AND the request repeats",
            entries: vec![("roses", None, None), ("roses", Some(2), None)],
            created: Vec::new(),
            refused: vec![("roses", state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE)],
            held: vec!["tulips", "roses", "lilies", "peonies"],
        },
        Batch {
            case: "a repeated phrase holding the characters a JSON document escapes",
            entries: vec![
                ("the \"best\" tulips\\", None, None),
                ("the \"best\" tulips\\", None, None),
            ],
            created: Vec::new(),
            refused: vec![(
                "the \"best\" tulips\\",
                state::ERROR_CODE_DUPLICATE_INPUT,
                DUPLICATE_CLAUSE,
            )],
            held: vec!["tulips", "roses", "lilies", "peonies"],
        },
        Batch {
            case: "a free phrase holding the characters a JSON document escapes",
            entries: vec![("the \"best\" roses\\", None, None)],
            created: vec![("the \"best\" roses\\", None, None)],
            refused: Vec::new(),
            held: vec![
                "tulips",
                "roses",
                "lilies",
                "peonies",
                "the \"best\" roses\\",
            ],
        },
    ];

    for Batch {
        case,
        entries,
        created,
        refused,
        held,
    } in cases
    {
        let request: Vec<Value> = entries
            .iter()
            .map(|(phrase, weight, display_as)| entry(phrase, *weight, *display_as))
            .collect();
        let (status, answer) = batch_create(&router, &bot_id, "DRAFT", LOCALE, request).await;
        assert_eq!(
            (
                status,
                text(&answer, "botId"),
                text(&answer, "botVersion"),
                text(&answer, "localeId")
            ),
            (200, bot_id.clone(), "DRAFT".to_string(), LOCALE.to_string()),
            "case {case:?}: expected the batch to answer 200 for the locale it names, got \
             {status} {answer:?}"
        );

        // The items it created, as it reports them.
        let resources = member(&answer, "resources");
        let resources = resources
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a resources list, got {answer:?}"))
            .clone();
        let reported: Vec<(String, Value, Value)> = resources.iter().map(phrase_of).collect();
        let wanted: Vec<(String, Value, Value)> = created
            .iter()
            .map(|(phrase, weight, display_as)| {
                (
                    (*phrase).to_string(),
                    weight.map_or(Value::Null, |weight| json!(weight)),
                    display_as.map_or(Value::Null, |display_as| json!(display_as)),
                )
            })
            .collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: the batch must report the items it created, got {resources:?}"
        );
        for item in &resources {
            let item_id = text(item, "itemId");
            assert!(
                item_id.len() == 10
                    && item_id
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
                "case {case:?}: the itemId minted for {:?} must be ten uppercase alphanumerics, \
                 got {item_id:?}",
                text(item, "phrase")
            );
        }

        // The entries it could not apply, each naming the entry, the modelled code and why.
        let errors = member(&answer, "errors");
        let errors = errors
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected an errors list, got {answer:?}"))
            .clone();
        let served: Vec<(String, String, String)> = errors.iter().map(refusal_of).collect();
        let wanted: Vec<(String, String, String)> = refused
            .iter()
            .map(|(phrase, error_code, clause)| {
                (
                    entry_id(phrase),
                    (*error_code).to_string(),
                    refusal_message(phrase, clause),
                )
            })
            .collect();
        assert_eq!(
            served, wanted,
            "case {case:?}: the batch must refuse the entries it could not apply, got {errors:?}"
        );

        // And what it created is what a read of the locale's vocabulary then serves, under the
        // very ids the batch handed back.
        let (status, items) = listed(&router, &bot_id, LOCALE).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListCustomVocabularyItems to answer 200, got {status}"
        );
        let phrases: Vec<String> = items.iter().map(|item| text(item, "phrase")).collect();
        assert_eq!(
            phrases,
            held.iter().map(|held| (*held).to_string()).collect::<Vec<String>>(),
            "case {case:?}: the listing must serve the phrases the locale holds, got {items:?}"
        );
        for item in &resources {
            assert!(
                items.iter().any(|held| held == item),
                "case {case:?}: the item {item:?} the batch created must be served back as it \
                 was created, got {items:?}"
            );
        }
    }

    // The locale's vocabulary itself is the resource the batch brought into being, and its
    // metadata read reports it under a status of a vocabulary being created.
    let (status, metadata) = call(&router, "GET", &metadata_uri(&bot_id, "DRAFT", LOCALE), None).await;
    assert_eq!(
        (status, text(&metadata, "localeId")),
        (200, LOCALE.to_string()),
        "expected the vocabulary metadata of the locale, got {status} {metadata:?}"
    );
    assert!(
        [
            state::CUSTOM_VOCABULARY_STATUS_CREATING,
            state::CUSTOM_VOCABULARY_STATUS_READY
        ]
        .contains(&text(&metadata, "customVocabularyStatus").as_str()),
        "the vocabulary a batch create brought into being must report a status of one being \
         created, got {metadata:?}"
    );
}

/// A batch create against a bot, bot version or locale this control plane does not hold is
/// refused, and creates nothing.
///
/// RULE: a custom vocabulary belongs to one locale of one bot version, so a request naming a
/// triple this control plane does not hold is answered with the one sentence this service
/// states for a resource it cannot find, whatever part of the triple failed to resolve.
#[tokio::test]
async fn a_batch_create_on_a_locale_this_service_does_not_hold_is_refused() {
    let router = emulator();
    let bot_id = bot_with_locale(&router, "VocabularyAbsentBot").await;

    // A bot id satisfying the modelled `Id` shape (ten alphanumerics) that no bot carries.
    let unknown_bot = "ZZZZ999999";
    let cases: [(&str, &str, &str, &str); 4] = [
        ("a bot id no bot carries", unknown_bot, "DRAFT", LOCALE),
        ("a version the bot has none of", &bot_id, "7", LOCALE),
        ("a locale the version has none of", &bot_id, "DRAFT", "de_DE"),
        (
            "a locale of a bot id no bot carries",
            unknown_bot,
            "1",
            "ja_JP",
        ),
    ];

    for (case, bot, version, locale) in cases {
        let (status, refused) = batch_create(
            &router,
            bot,
            version,
            locale,
            vec![entry("tulips", Some(1), None)],
        )
        .await;
        assert_eq!(
            (
                status,
                error_code(&refused),
                text(&refused, "message").as_str()
            ),
            (
                404,
                "ResourceNotFoundException",
                state::RESOURCE_NOT_FOUND_MESSAGE
            ),
            "case {case:?}: expected the resource this service does not hold to be refused, got \
             {status} {refused:?}"
        );
        let (status, _) = listed(&router, bot, locale).await;
        assert_eq!(
            status, 404,
            "case {case:?}: a refused batch must create no vocabulary, got {status}"
        );
    }

    // The locale this service DOES hold is untouched by any of them.
    let (status, _) = listed(&router, &bot_id, LOCALE).await;
    assert_eq!(
        status, 404,
        "the locale the refusals named around must still hold no vocabulary, got {status}"
    );
}

/// The per-locale phrase quota bounds one locale's vocabulary: a batch that would take it
/// past the quota answers the modelled quota error and creates nothing.
///
/// RULE: a locale's custom vocabulary holds at most the quota's phrases, so a create that
/// would take it past that is refused with `ServiceQuotaExceededException` and the locale
/// keeps exactly the phrases it held.
#[tokio::test]
async fn a_batch_create_past_the_per_locale_quota_is_refused_and_creates_nothing() {
    let router = emulator();
    let bot_id = bot_with_locale(&router, "VocabularyQuotaBot").await;

    // The modelled `CreateCustomVocabularyItemsList` carries at most ten entries, so the
    // quota is reached ten phrases at a time.
    let quota = state::CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA;
    let mut filled = 0usize;
    while filled < quota {
        let batch: Vec<Value> = (filled..(filled + 10).min(quota))
            .map(|at| entry(&format!("phrase number {at}"), None, None))
            .collect();
        let sent = batch.len();
        let (status, answer) = batch_create(&router, &bot_id, "DRAFT", LOCALE, batch).await;
        let created = member(&answer, "resources");
        assert_eq!(
            (status, created.as_array().map_or(0, Vec::len)),
            (200, sent),
            "filling the vocabulary to its quota must create every phrase, got {status} {answer:?}"
        );
        filled += sent;
    }

    // One phrase past the quota is the modelled quota error, and it names the quota.
    let (status, refused) = batch_create(
        &router,
        &bot_id,
        "DRAFT",
        LOCALE,
        vec![entry("one phrase too many", None, None)],
    )
    .await;
    let message = text(&refused, "message");
    assert_eq!(
        (status, error_code(&refused)),
        (402, "ServiceQuotaExceededException"),
        "expected the modelled quota error past the quota, got {status} {refused:?}"
    );
    assert!(
        message.contains(&quota.to_string()) && message.contains(LOCALE),
        "the quota refusal must state the quota and the locale it is per, got {message:?}"
    );

    // And the locale kept exactly the phrases it held.
    let (status, items) = listed(&router, &bot_id, LOCALE).await;
    assert_eq!(
        (status, items.len()),
        (200, quota),
        "the refused batch must leave the locale with the phrases it held, got {status}"
    );
    assert!(
        items
            .iter()
            .all(|item| text(item, "phrase") != "one phrase too many"),
        "the phrase the quota refused must not be held"
    );
}
