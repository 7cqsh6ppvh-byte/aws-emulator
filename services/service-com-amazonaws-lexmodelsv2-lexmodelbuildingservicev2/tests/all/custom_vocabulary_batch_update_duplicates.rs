// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the per-entry refusals of `BatchUpdateCustomVocabularyItem`, the
//! operation that replaces the form of the items one bot locale's custom vocabulary holds.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator serves on
//! its socket, so the restJson1 routing, the modelled constraints and the response envelope
//! are exercised exactly as a client sees them. The harness is the bot lifecycle suite's,
//! reused rather than copied, and the vocabulary each case works on is created through
//! `BatchCreateCustomVocabularyItem` so the ids under test are the ones this control plane
//! minted.
//!
//! The rule under test, asserted over a TABLE of inputs rather than one case: a batch update
//! is a partial outcome, so an `itemId` MORE THAN ONE entry of the same request names is
//! applied for none of those entries and reported ONCE under `errors` with the modelled
//! `DUPLICATE_INPUT` and its own sentence — `Failed to update resource with id: <itemId>
//! because the input list contains a duplicate of this id.` — which differs from the sentence
//! an entry naming an id the vocabulary does not hold is refused with in its trailing clause
//! alone, carries nothing of the request but that id, and leaves the item it names exactly as
//! the vocabulary held it.

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{call, create_body, create_bot, emulator, member, text};
use crate::bot_locale::{locale_body, locales_uri};

/// The locale every vocabulary of this suite belongs to.
const LOCALE: &str = "en_US";

/// The clause one refused entry of a batch update states when more than one entry of the
/// request names the id it names. Recorded behaviour: the model carries no message text for
/// `FailedCustomVocabularyItem.errorMessage`
/// (`smithy_query(query="shape",shape="FailedCustomVocabularyItem")`).
const DUPLICATE_CLAUSE: &str = "because the input list contains a duplicate of this id.";

/// The clause it states when the vocabulary holds no item under the id the entry names. See
/// [`DUPLICATE_CLAUSE`]: the two differ in this clause alone.
const MISSING_CLAUSE: &str = "because it does not exist.";

/// `BatchUpdateCustomVocabularyItem`'s URI: `PUT /bots/{botId}/botversions/{botVersion}
/// /botlocales/{localeId}/customvocabulary/DEFAULT/batchupdate`.
fn batch_update_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}\
         /customvocabulary/DEFAULT/batchupdate"
    )
}

/// `BatchCreateCustomVocabularyItem`'s URI, which the cases seed their vocabulary through.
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

/// The sentence this operation states for one entry it could not apply: the fixed subject
/// naming the entry by the id the request carried for it, and the clause stating why.
fn refusal_message(item_id: &str, clause: &str) -> String {
    format!("Failed to update resource with id: {item_id} {clause}")
}

/// Which id one entry of a batch names.
#[derive(Debug, Clone, Copy)]
enum Target {
    /// The item the locale's vocabulary holds at this index of the row's phrases.
    Held(usize),
    /// An id no vocabulary of this store holds.
    Unheld(&'static str),
}

/// One entry of an `UpdateCustomVocabularyItemsList`: the item it names and the whole form it
/// states for it.
#[derive(Debug, Clone, Copy)]
struct Entry {
    target: Target,
    phrase: &'static str,
    weight: Option<i32>,
}

/// One entry as the request carries it: a `CustomVocabularyItem` naming the item and stating
/// its phrase and, where the row states one, its weight.
fn entry_body(item_id: &str, entry: &Entry) -> Value {
    let mut body = json!({ "itemId": item_id, "phrase": entry.phrase });
    let object = body.as_object_mut().expect("the entry is a JSON object");
    if let Some(weight) = entry.weight {
        object.insert("weight".to_string(), json!(weight));
    }
    body
}

/// One row of the table: the phrases the locale holds, the entries the request names and what
/// every one of them must report.
struct Row {
    case: &'static str,
    phrases: Vec<&'static str>,
    /// The entries the request names, in the order it names them.
    entries: Vec<Entry>,
    /// The entries, by index into `entries`, the call reports under `resources`, in order.
    applied: Vec<usize>,
    /// `(the entry, the modelled ErrorCode, the clause stating why)` per entry the call
    /// reports under `errors`, in order.
    refused: Vec<(usize, &'static str, &'static str)>,
}

/// An entry naming the item at `at` of the row's phrases.
fn held(at: usize, phrase: &'static str, weight: Option<i32>) -> Entry {
    Entry {
        target: Target::Held(at),
        phrase,
        weight,
    }
}

/// An entry naming an id no vocabulary of this store holds.
fn unheld(item_id: &'static str, phrase: &'static str, weight: Option<i32>) -> Entry {
    Entry {
        target: Target::Unheld(item_id),
        phrase,
        weight,
    }
}

/// The longest id the modelled `ItemId` carries (`@length min 1 max 32`), held by nothing.
const LONGEST_UNHELD_ID: &str = "ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ";

/// The table the assertions run over. The rows differ along what the rule generalises over:
/// how many items the locale holds, how many entries the request names (two, and the ten the
/// modelled `UpdateCustomVocabularyItemsList` carries at most), how many times one id is
/// named (twice and three times), where in the list the repeats sit, whether the repeated id
/// is one the vocabulary holds or one it does not, the SHAPE of that id (the shortest and the
/// longest the modelled `ItemId` carries, len 1..32, beside the ten-character ids this store
/// mints), how many ids of one request repeat, whether entries naming other ids are applied
/// beside them, and what the first entry naming the repeated id would otherwise have been
/// refused for.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the only item the locale holds, named twice",
            phrases: vec!["tulips"],
            entries: vec![
                held(0, "tulipa", Some(2)),
                held(0, "tulipa gesneriana", Some(3)),
            ],
            applied: Vec::new(),
            refused: vec![(0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE)],
        },
        Row {
            case: "one id named three times, beside an id named once and applied",
            phrases: vec!["tulips", "roses"],
            entries: vec![
                held(1, "rosa", Some(1)),
                held(1, "rosaceae", Some(2)),
                held(0, "tulipa", Some(0)),
                held(1, "rose", None),
            ],
            applied: vec![2],
            refused: vec![(0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE)],
        },
        Row {
            // The shortest id the modelled `ItemId` carries (len 1..32), named ONCE, so the
            // missing-item clause and the duplicate clause both appear in one response and
            // differ in their trailing clause alone.
            case: "the shortest modelled id, held by nothing, beside an id named twice",
            phrases: vec!["tulips", "roses"],
            entries: vec![
                unheld("1", "freesia", None),
                held(0, "tulipa", Some(1)),
                held(0, "tulip", None),
            ],
            applied: Vec::new(),
            refused: vec![
                (0, state::ERROR_CODE_RESOURCE_DOES_NOT_EXIST, MISSING_CLAUSE),
                (1, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
            ],
        },
        Row {
            // An id the vocabulary does not hold AND the request repeats is reported as the
            // duplicate input once, with a held id applied between its two entries.
            case: "the longest modelled id, held by nothing, named twice around a held id",
            phrases: vec!["tulips", "roses"],
            entries: vec![
                unheld(LONGEST_UNHELD_ID, "anemone", Some(3)),
                held(0, "tulipa", Some(0)),
                unheld(LONGEST_UNHELD_ID, "anemone nemorosa", None),
            ],
            applied: vec![1],
            refused: vec![(0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE)],
        },
        Row {
            case: "two different ids of one request, each named twice",
            phrases: vec!["tulips", "roses", "lilies"],
            entries: vec![
                held(0, "tulipa", Some(1)),
                held(2, "lilium", Some(2)),
                held(0, "tulip", None),
                held(2, "lily", Some(3)),
            ],
            applied: Vec::new(),
            refused: vec![
                (0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
                (1, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
            ],
        },
        Row {
            // The entry asking for a phrase another item holds is refused for that phrase
            // when its id is named once, and as the duplicate input when it is not: the
            // repeated id is refused whatever else would have refused its entries.
            case: "a phrase another item holds, on an id named once, beside an id named twice",
            phrases: vec!["tulips", "roses", "lilies"],
            entries: vec![
                held(0, "roses", Some(1)),
                held(2, "lilium", Some(2)),
                held(2, "lily", None),
            ],
            applied: Vec::new(),
            refused: vec![
                (
                    0,
                    state::ERROR_CODE_RESOURCE_ALREADY_EXISTS,
                    "because the phrase roses already exists.",
                ),
                (1, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
            ],
        },
        Row {
            case: "an id named twice whose first entry asks for a phrase another item holds",
            phrases: vec!["tulips", "roses"],
            entries: vec![held(0, "roses", Some(1)), held(0, "tulipa", Some(2))],
            applied: Vec::new(),
            refused: vec![(0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE)],
        },
        Row {
            case: "the ten entries the modelled list carries at most, every id named twice",
            phrases: vec!["tulips", "roses", "lilies", "orchids", "daisies"],
            entries: vec![
                held(0, "tulipa", Some(0)),
                held(1, "rosa", Some(1)),
                held(2, "lilium", Some(2)),
                held(3, "orchidea", Some(3)),
                held(4, "bellis", None),
                held(4, "bellis perennis", Some(1)),
                held(3, "orchis", Some(2)),
                held(2, "lilium candidum", None),
                held(1, "rosa canina", Some(3)),
                held(0, "tulipa sylvestris", Some(1)),
            ],
            applied: Vec::new(),
            refused: vec![
                (0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
                (1, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
                (2, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
                (3, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
                (4, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE),
            ],
        },
        Row {
            case: "one repeated id among entries naming four ids once each",
            phrases: vec!["tulips", "roses", "lilies", "orchids", "daisies"],
            entries: vec![
                held(0, "tulipa", Some(0)),
                held(1, "rosa", Some(1)),
                held(2, "lilium", None),
                held(3, "orchidea", Some(3)),
                held(4, "bellis", Some(2)),
                held(0, "tulipa sylvestris", Some(1)),
            ],
            applied: vec![1, 2, 3, 4],
            refused: vec![(0, state::ERROR_CODE_DUPLICATE_INPUT, DUPLICATE_CLAUSE)],
        },
    ]
}

/// Create a bot with one DRAFT locale whose custom vocabulary holds `phrases`, and answer the
/// bot id beside the `itemId` this control plane minted for each phrase, in order.
async fn vocabulary(
    router: &MultiServiceRouter,
    case: &str,
    bot_name: &str,
    phrases: &[&str],
) -> (String, Vec<String>) {
    let bot_id = create_bot(router, &create_body(bot_name, 300, json!({}))).await;
    let (status, created) = call(
        router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(LOCALE, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected the locale the vocabulary belongs to to be created, got \
         {status} {created:?}"
    );

    let entries: Vec<Value> = phrases
        .iter()
        .enumerate()
        .map(|(at, phrase)| json!({ "phrase": phrase, "weight": seeded_weight(at) }))
        .collect();
    let (status, seeded) = call(
        router,
        "PUT",
        &batch_create_uri(&bot_id, "DRAFT", LOCALE),
        Some(json!({ "customVocabularyItemList": entries })),
    )
    .await;
    let resources = member(&seeded, "resources");
    let resources = resources
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a resources list, got {seeded:?}"))
        .clone();
    assert_eq!(
        (status, resources.len()),
        (200, phrases.len()),
        "case {case:?}: expected one created item per phrase, got {status} {seeded:?}"
    );
    let item_ids: Vec<String> = resources.iter().map(|item| text(item, "itemId")).collect();
    (bot_id, item_ids)
}

/// The weight the seeded item at `at` is created with: the modelled `weight` range is 0..3
/// (`smithy_query(query="shape",shape="CustomVocabularyItem")`), so the seeds walk it and the
/// items a batch reports back are not all alike.
fn seeded_weight(at: usize) -> i32 {
    i32::try_from(at % 4).expect("the index of a seeded phrase fits an i32")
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

/// What one item carries: its id, its phrase and its weight.
fn item_of(item: &Value) -> (String, String, Value) {
    (
        text(item, "itemId"),
        text(item, "phrase"),
        member(item, "weight"),
    )
}

/// The items one locale's vocabulary holds, as `ListCustomVocabularyItems` serves them.
async fn listed(router: &MultiServiceRouter, case: &str, bot_id: &str) -> Vec<Value> {
    let (status, served) = call(
        router,
        "POST",
        &list_uri(bot_id, "DRAFT", LOCALE),
        // The modelled `maxResults` range is 1..1000, so one page holds every item a locale's
        // vocabulary can.
        Some(json!({ "maxResults": 1000 })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListCustomVocabularyItems to answer 200, got {status} \
         {served:?}"
    );
    let items = member(&served, "customVocabularyItems");
    items
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list of items, got {served:?}"))
        .clone()
}

/// An id more than one entry of a batch update names is refused once, with its own sentence,
/// and updates nothing.
///
/// RULE: `BatchUpdateCustomVocabularyItem` answers 200 reporting, per entry, either the item
/// as it now stands or the modelled `ErrorCode` for why that entry could not be applied; an
/// `itemId` more than one entry of the SAME request names is applied for NONE of those
/// entries and reported ONCE under `DUPLICATE_INPUT` with `Failed to update resource with id:
/// <itemId> because the input list contains a duplicate of this id.` — the id the request
/// carried for it being the only variable part — which differs from the
/// `RESOURCE_DOES_NOT_EXIST` sentence in its trailing clause alone, while the entries naming
/// an id once are applied as they state, so what the call applied is what
/// `ListCustomVocabularyItems` then serves.
#[tokio::test]
async fn a_batch_update_refuses_a_repeated_id_once_and_applies_none_of_its_entries() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let (bot_id, item_ids) = vocabulary(
            &router,
            row.case,
            &format!("VocabularyDuplicateBot{index}"),
            &row.phrases,
        )
        .await;
        let id_of = |target: Target| match target {
            Target::Held(at) => item_ids[at].clone(),
            Target::Unheld(item_id) => item_id.to_string(),
        };
        let sent: Vec<Value> = row
            .entries
            .iter()
            .map(|entry| entry_body(&id_of(entry.target), entry))
            .collect();

        let (status, answer) = call(
            &router,
            "PUT",
            &batch_update_uri(&bot_id, "DRAFT", LOCALE),
            Some(json!({ "customVocabularyItemList": sent })),
        )
        .await;
        assert_eq!(
            (
                status,
                text(&answer, "botId"),
                text(&answer, "botVersion"),
                text(&answer, "localeId")
            ),
            (200, bot_id.clone(), "DRAFT".to_string(), LOCALE.to_string()),
            "case {:?}: expected the batch to answer 200 for the locale it names, got {status} \
             {answer:?}",
            row.case
        );

        // The entries it applied, as they now stand: an entry states the WHOLE form of the
        // item it names, so what comes back is the entry that was sent.
        let resources = member(&answer, "resources");
        let resources = resources
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected a resources list, got {answer:?}",
                    row.case
                )
            })
            .clone();
        let applied: Vec<(String, String, Value)> = resources.iter().map(item_of).collect();
        let expected_applied: Vec<(String, String, Value)> = row
            .applied
            .iter()
            .map(|at| {
                let entry = row.entries[*at];
                (
                    id_of(entry.target),
                    entry.phrase.to_string(),
                    entry.weight.map_or(Value::Null, |weight| json!(weight)),
                )
            })
            .collect();
        assert_eq!(
            applied, expected_applied,
            "case {:?}: the batch must report the items it applied and no entry of a repeated \
             id, got {resources:?}",
            row.case
        );

        // And one entry per entry it could not apply, under the modelled code and the sentence
        // for why — a repeated id reported once however many entries name it.
        let errors = member(&answer, "errors");
        let errors = errors
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {:?}: expected an errors list, got {answer:?}", row.case)
            })
            .clone();
        let served: Vec<(String, String, String)> = errors.iter().map(refusal_of).collect();
        let expected_refused: Vec<(String, String, String)> = row
            .refused
            .iter()
            .map(|(at, error_code, clause)| {
                let item_id = id_of(row.entries[*at].target);
                let message = refusal_message(&item_id, clause);
                (item_id, (*error_code).to_string(), message)
            })
            .collect();
        assert_eq!(
            served, expected_refused,
            "case {:?}: the batch must refuse the entries it could not apply, got {errors:?}",
            row.case
        );

        // The duplicate sentence carries nothing of the request but the id it names: not the
        // phrase an entry naming that id asked for, nor the locale or the bot it was sent to.
        for (at, error_code, _) in &row.refused {
            if *error_code != state::ERROR_CODE_DUPLICATE_INPUT {
                continue;
            }
            let item_id = id_of(row.entries[*at].target);
            let message = refusal_message(&item_id, DUPLICATE_CLAUSE);
            let asked: Vec<&str> = row
                .entries
                .iter()
                .filter(|entry| id_of(entry.target) == item_id)
                .map(|entry| entry.phrase)
                .collect();
            assert!(
                asked.iter().all(|phrase| !message.contains(phrase))
                    && !message.contains(&bot_id)
                    && !message.contains(LOCALE),
                "case {:?}: the duplicate sentence must carry only the id {item_id:?}, got \
                 {message:?}",
                row.case
            );
            assert!(
                served.iter().filter(|(id, _, _)| id == &item_id).count() == 1
                    && !served
                        .iter()
                        .any(|(_, _, served)| served
                            == &refusal_message(&item_id, MISSING_CLAUSE)),
                "case {:?}: a repeated id must be refused once, with the duplicate clause and \
                 not the missing-item one, got {served:?}",
                row.case
            );
        }

        // What the call applied is what the locale then holds: an id named once took the form
        // its entry stated, and an id the request repeated kept the one the vocabulary held.
        let held = listed(&router, row.case, &bot_id).await;
        let held: Vec<(String, String, Value)> = held.iter().map(item_of).collect();
        let mut expected_held: Vec<(String, String, Value)> = row
            .phrases
            .iter()
            .enumerate()
            .map(|(at, phrase)| {
                (
                    item_ids[at].clone(),
                    (*phrase).to_string(),
                    json!(seeded_weight(at)),
                )
            })
            .collect();
        for applied in &expected_applied {
            for item in &mut expected_held {
                if item.0 == applied.0 {
                    *item = applied.clone();
                }
            }
        }
        assert_eq!(
            held, expected_held,
            "case {:?}: the locale must hold what the entries naming an id once stated and the \
             items a repeated id left alone, got {held:?}",
            row.case
        );
    }
}
