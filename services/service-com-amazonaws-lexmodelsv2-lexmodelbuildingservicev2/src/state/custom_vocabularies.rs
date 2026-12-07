// SPDX-License-Identifier: CC0-1.0

//! The custom vocabulary of a bot locale: the phrases an import of one creates, and what
//! the custom-vocabulary reads serve.
//!
//! `StartImport` with a `customVocabularyImportSpecification` "starts importing a custom
//! vocabulary" into one locale of a bot's draft version, and the archive it reads carries
//! that vocabulary as the document [`CUSTOM_VOCABULARY_FILE`] names, whose entries are the
//! phrases ([`custom_vocabulary_rows`]). An archive of a BOT or of a BOT LOCALE carries the
//! same document for each locale that has one, so an import of either leaves those phrases
//! behind too (`super::imported_resources`). The records written here are what
//! `ListCustomVocabularyItems` serves and what `DescribeCustomVocabularyMetadata` reports the
//! status of.
//!
//! A locale's vocabulary starts [`CUSTOM_VOCABULARY_STATUS_IMPORTING`] — "the status of a
//! custom vocabulary Amazon Lex is importing" — and the
//! [`CUSTOM_VOCABULARY_STATUS_READY`] the clock owes falls due
//! [`CUSTOM_VOCABULARY_BECOMES_READY_AFTER`] later, materialised by the next read exactly as
//! the import job's own terminal status is: the two fall due together, so a client that
//! polls the import to `Completed` finds the vocabulary it created ready.
//!
//! What the MERGE STRATEGY means here is what the modelled `mergeStrategy` documents for a
//! resource whose content is a LIST of items: [`MERGE_STRATEGY_APPEND`] adds the imported
//! phrases to the ones the locale already holds, [`MERGE_STRATEGY_OVERWRITE`] replaces them,
//! and [`MERGE_STRATEGY_FAIL_ON_CONFLICT`] refuses to touch a locale that already holds one.
//!
//! A BATCH over the items of a locale's vocabulary applies each entry of the request's list
//! on its own and reports the outcome per entry — the entries it applied beside the entries
//! it could not, each under the modelled `ErrorCode` for why
//! ([`CustomVocabularyBatchOutcome`],
//! [`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::create_custom_vocabulary_items`],
//! [`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::delete_custom_vocabulary_items`],
//! [`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::update_custom_vocabulary_items`]).
//! A custom vocabulary has no create of its own in this API, so a batch CREATE is the other
//! way one comes into being: it brings the vocabulary of a locale that held none into being
//! around the phrases it creates ([`CustomVocabulary::created`]).
//!
//! The map is BOUNDED by the locales the store may hold, and each vocabulary by
//! [`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`] phrases, so a caller cannot grow either
//! without end.

use super::*;
use crate::ops::types::{CustomVocabularyItem, FailedCustomVocabularyItem, NewCustomVocabularyItem};

/// The file inside an archive that carries a locale's custom vocabulary: the document this
/// service writes the locale's phrases to, beside the other definition documents of the
/// tree.
///
/// What is READ is wider than what is written — a document stating the phrases as JSON under
/// [`CUSTOM_VOCABULARY_ITEMS_MEMBER`], and the tab-separated file Amazon Lex documents a
/// custom vocabulary as being prepared and exported as, are both the phrases of a locale
/// ([`custom_vocabulary_rows`]) — and so is the NAME the document carries
/// (`super::import_archive`).
pub const CUSTOM_VOCABULARY_FILE: &str = "CustomVocabulary.json";

/// The member a custom-vocabulary document states its phrases under, which is the member the
/// modelled custom-vocabulary reads of this API answer them in
/// (`smithy_query(query="operation",operation="ListCustomVocabularyItems")`).
pub const CUSTOM_VOCABULARY_ITEMS_MEMBER: &str = "customVocabularyItems";

/// `CustomVocabularyStatus` members this crate names. The full modelled set is
/// `smithy_query(query="shape",shape="CustomVocabularyStatus")`:
/// Ready | Deleting | Exporting | Importing | Creating. AWS documents this one as the status
/// of a vocabulary Amazon Lex is still importing.
pub const CUSTOM_VOCABULARY_STATUS_IMPORTING: &str = "Importing";
/// See [`CUSTOM_VOCABULARY_STATUS_IMPORTING`]: the status of a vocabulary that can be used,
/// which is what a completed import leaves behind.
pub const CUSTOM_VOCABULARY_STATUS_READY: &str = "Ready";
/// See [`CUSTOM_VOCABULARY_STATUS_IMPORTING`]: the status of a vocabulary Amazon Lex is
/// still creating, which is what a batch that created the first phrases of a locale leaves
/// behind — nothing else in this API brings a custom vocabulary into being except an import,
/// which reports [`CUSTOM_VOCABULARY_STATUS_IMPORTING`] instead.
pub const CUSTOM_VOCABULARY_STATUS_CREATING: &str = "Creating";
/// See [`CUSTOM_VOCABULARY_STATUS_IMPORTING`]: the status of a vocabulary Amazon Lex is
/// removing, which is the status the call that removes one reports for the locale it was
/// removed from (`smithy_query(query="operation",operation="DeleteCustomVocabulary")`
/// documents that output as "the status of removing the custom vocabulary").
pub const CUSTOM_VOCABULARY_STATUS_DELETING: &str = "Deleting";

/// How long after the import that created it a locale's vocabulary becomes
/// [`CUSTOM_VOCABULARY_STATUS_READY`].
///
/// The same span the import job itself settles in ([`IMPORT_SETTLES_AFTER`]), and the same
/// CHOSEN span and reasoning as [`TEST_SET_BECOMES_READY_AFTER`]: the job that imported the
/// vocabulary and the vocabulary itself become usable at one instant. Nothing sleeps for it.
pub const CUSTOM_VOCABULARY_BECOMES_READY_AFTER: Duration = IMPORT_SETTLES_AFTER;

/// How many phrases one locale's custom vocabulary holds.
///
/// A CHOSEN bound — AWS publishes a custom-vocabulary limit per locale but this model states
/// none — and the one that keeps an uploaded file from growing this store without end: an
/// import carrying more phrases than this reports the quota rather than writing them.
pub const CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA: usize = 500;

/// `ErrorCode` members a batch over the items of a custom vocabulary reports. The full
/// modelled set is `smithy_query(query="shape",shape="ErrorCode")`: DUPLICATE_INPUT |
/// RESOURCE_DOES_NOT_EXIST | RESOURCE_ALREADY_EXISTS | INTERNAL_SERVER_FAILURE. This one is
/// what an entry naming an id another entry of the SAME request already named reports.
pub const ERROR_CODE_DUPLICATE_INPUT: &str = "DUPLICATE_INPUT";

/// See [`ERROR_CODE_DUPLICATE_INPUT`]: what an entry naming an item the vocabulary does not
/// hold reports.
pub const ERROR_CODE_RESOURCE_DOES_NOT_EXIST: &str = "RESOURCE_DOES_NOT_EXIST";

/// See [`ERROR_CODE_DUPLICATE_INPUT`]: what an entry that would leave the vocabulary holding
/// one phrase twice reports — the modelled `phrase` of an item is "the unique phrase for the
/// custom vocabulary item" (`smithy_query(query="shape",shape="CustomVocabularyItem")`), so
/// one phrase is held by one item.
pub const ERROR_CODE_RESOURCE_ALREADY_EXISTS: &str = "RESOURCE_ALREADY_EXISTS";

/// What one batch over the items of a locale's custom vocabulary did, entry by entry: the
/// items it applied, in the order the request named them, beside the entries it could not
/// apply and the reason for each.
///
/// It is what the `resources` and `errors` members of a batch response over a custom
/// vocabulary are built from, so one batch reports a partial outcome rather than refusing the
/// whole request over one entry.
#[derive(Debug, Clone, Default)]
pub struct CustomVocabularyBatchOutcome {
    /// The items the batch applied — for a delete, the items it removed, as they were held.
    pub resources: Vec<CustomVocabularyItem>,
    /// One entry per entry of the request the batch could not apply, in request order.
    pub errors: Vec<FailedCustomVocabularyItem>,
}

/// One entry a batch could not apply: the id the entry named, the modelled `ErrorCode` for
/// why and the sentence stating it.
#[must_use]
pub fn failed_custom_vocabulary_item(
    item_id: &str,
    error_code: &str,
    error_message: String,
) -> FailedCustomVocabularyItem {
    FailedCustomVocabularyItem {
        item_id: Some(item_id.to_string()),
        error_message: Some(error_message),
        error_code: Some(error_code.to_string()),
    }
}

/// Why an entry of a batch DELETE failed: the locale's custom vocabulary holds no item under
/// the id the entry named — the condition the modelled
/// [`ERROR_CODE_RESOURCE_DOES_NOT_EXIST`] names.
/// Why an entry of a batch DELETE could not be applied: the locale's custom vocabulary holds
/// no item under the id the entry named — either because it never did, or because an earlier
/// entry of the same request has just removed it.
///
/// The fixed text is `Failed to delete resource with id: ` and ` since it does not exist.`,
/// and the only variable part is the id the request carried for that entry, so a caller
/// reading the entry sees which one of its entries failed. It is the same `Failed to … since
/// it does not exist` wording this service gives a read of a resource it does not hold
/// ([`RESOURCE_NOT_FOUND_MESSAGE`]), stated per entry because a batch reports per entry.
///
/// It is the one sentence this operation states for an entry it could not apply; WHICH of the
/// two conditions above held is what the entry's `errorCode` carries
/// ([`ERROR_CODE_RESOURCE_DOES_NOT_EXIST`], [`ERROR_CODE_DUPLICATE_INPUT`]).
#[must_use]
pub fn custom_vocabulary_item_missing_reason(item_id: &str) -> String {
    custom_vocabulary_entry_reason(
        CUSTOM_VOCABULARY_BATCH_DELETE,
        CUSTOM_VOCABULARY_ENTRY_NAMED_BY_ID,
        item_id,
        "since it does not exist.",
    )
}

/// How this service words ONE entry of a batch over the items of a locale's custom vocabulary
/// that it could not apply: the fixed `Failed to <what the batch does> resource with <what
/// names the entry>: `, the value the request carried to name that entry, and the clause
/// stating why.
///
/// One sentence shape for every batch over a vocabulary's items and every reason an entry of
/// one could not be applied, so a caller reading an entry of `errors` sees which of its
/// entries failed and why; WHICH condition held is what the entry's `errorCode` carries.
fn custom_vocabulary_entry_reason(
    verb: &str,
    names: &str,
    named: &str,
    because: &str,
) -> String {
    format!("Failed to {verb} resource with {names}: {named} {because}")
}

/// Why an entry of a batch UPDATE could not be applied: the locale's custom vocabulary holds
/// no item under the id the entry named — the condition the modelled
/// [`ERROR_CODE_RESOURCE_DOES_NOT_EXIST`] names.
///
/// The fixed text is `Failed to update resource with id: ` and ` because it does not exist.`,
/// and the only variable part is the id the request carried for that entry — the same
/// sentence shape a batch delete states for an entry of its own
/// ([`custom_vocabulary_entry_reason`]).
#[must_use]
pub fn custom_vocabulary_item_not_updatable_reason(item_id: &str) -> String {
    custom_vocabulary_entry_reason(
        CUSTOM_VOCABULARY_BATCH_UPDATE,
        CUSTOM_VOCABULARY_ENTRY_NAMED_BY_ID,
        item_id,
        "because it does not exist.",
    )
}

/// Why an entry of a batch UPDATE could not be applied: more than one entry of the SAME
/// request names that item, the condition the modelled [`ERROR_CODE_DUPLICATE_INPUT`] names.
/// None of those entries is applied — a batch cannot pick which form the caller meant the
/// item to take — so the clause states what the request carries rather than a missing item:
/// the input list holding a duplicate of the id naming this entry.
///
/// The fixed text is `Failed to update resource with id: ` and ` because the input list
/// contains a duplicate of this id.`, and the only variable part is the id the request carried
/// for that entry, so the two conditions this update words an entry with
/// ([`custom_vocabulary_item_not_updatable_reason`] being the other) differ in their trailing
/// clause alone.
#[must_use]
pub fn custom_vocabulary_item_repeated_reason(item_id: &str) -> String {
    custom_vocabulary_entry_reason(
        CUSTOM_VOCABULARY_BATCH_UPDATE,
        CUSTOM_VOCABULARY_ENTRY_NAMED_BY_ID,
        item_id,
        "because the input list contains a duplicate of this id.",
    )
}

/// How a batch CREATE names the entry it reports an error against.
///
/// Every other batch over a vocabulary's items names an entry by the `itemId` the request
/// carried for it, but a CREATE entry carries none — the id is minted for the item the entry
/// creates — so what names the entry is the phrase it carries, as the JSON document stating
/// it: `{"phrase":"<phrase>"}`. It is written through the JSON serializer rather than by
/// hand, so a phrase holding a quote or a backslash is still one document.
#[must_use]
pub fn custom_vocabulary_created_entry_id(phrase: &str) -> String {
    ::serde_json::json!({ "phrase": phrase }).to_string()
}

/// How this service words ONE entry of a batch CREATE it could not apply: the one sentence
/// shape of every batch over a vocabulary's items ([`custom_vocabulary_entry_reason`]), with
/// the entry named by its PHRASE ([`custom_vocabulary_created_entry_id`]) in place of the id
/// a create entry does not carry.
fn custom_vocabulary_created_entry_reason(phrase: &str, because: &str) -> String {
    custom_vocabulary_entry_reason(
        CUSTOM_VOCABULARY_BATCH_CREATE,
        CUSTOM_VOCABULARY_ENTRY_NAMED_BY_PHRASE,
        &custom_vocabulary_created_entry_id(phrase),
        because,
    )
}

/// Why an entry of a batch CREATE could not be applied: the vocabulary already holds the
/// phrase the entry carries, the condition the modelled
/// [`ERROR_CODE_RESOURCE_ALREADY_EXISTS`] names. A vocabulary holds one phrase once, so the
/// clause states that the resource the entry would create is already there.
///
/// The fixed text is `Failed to create resource with phrase: ` and ` because it already
/// exists.`, and the only variable part is the entry the request carried
/// ([`custom_vocabulary_created_entry_id`]).
#[must_use]
pub fn custom_vocabulary_phrase_exists_reason(phrase: &str) -> String {
    custom_vocabulary_created_entry_reason(phrase, "because it already exists.")
}

/// Why an entry of a batch CREATE could not be applied: more than one entry of the SAME
/// request carries that phrase, the condition the modelled [`ERROR_CODE_DUPLICATE_INPUT`]
/// names. A create entry carries no id, so what the request repeats is the entry itself.
#[must_use]
pub fn custom_vocabulary_phrase_repeated_reason(phrase: &str) -> String {
    custom_vocabulary_created_entry_reason(
        phrase,
        "because the input list contains a duplicate of this phrase.",
    )
}

/// Why an entry of a batch UPDATE could not be applied: another item of the same vocabulary
/// already holds the phrase the entry sets, which is the condition the modelled
/// [`ERROR_CODE_RESOURCE_ALREADY_EXISTS`] names.
#[must_use]
pub fn custom_vocabulary_phrase_taken_reason(item_id: &str, phrase: &str) -> String {
    custom_vocabulary_entry_reason(
        CUSTOM_VOCABULARY_BATCH_UPDATE,
        CUSTOM_VOCABULARY_ENTRY_NAMED_BY_ID,
        item_id,
        &format!("because the phrase {phrase} already exists."),
    )
}

/// What names the entry a batch reports an error against, in the sentence stating it: the
/// `itemId` the request carried, which is what every batch over the items of a vocabulary
/// names an entry by except a CREATE.
pub const CUSTOM_VOCABULARY_ENTRY_NAMED_BY_ID: &str = "id";

/// What names the entry a batch CREATE reports an error against: the phrase it carried, there
/// being no id until the item is created. See [`custom_vocabulary_created_entry_id`].
pub const CUSTOM_VOCABULARY_ENTRY_NAMED_BY_PHRASE: &str = "phrase";

/// What a batch CREATE over the items of a locale's custom vocabulary does, in the sentence
/// it states for an entry it could not apply ([`custom_vocabulary_entry_reason`]).
pub const CUSTOM_VOCABULARY_BATCH_CREATE: &str = "create";

/// What a batch UPDATE over them does. See [`CUSTOM_VOCABULARY_BATCH_CREATE`].
pub const CUSTOM_VOCABULARY_BATCH_UPDATE: &str = "update";

/// What a batch DELETE over them does. See [`CUSTOM_VOCABULARY_BATCH_CREATE`].
pub const CUSTOM_VOCABULARY_BATCH_DELETE: &str = "delete";

/// Why a batch CREATE over the items of a locale's custom vocabulary could not be applied at
/// all — the conditions that are about the REQUEST rather than about one of its entries, so
/// the call answers the modelled error for them and writes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomVocabularyCreateRefused {
    /// The bot, bot version and locale the request names is not a locale this control plane
    /// holds, so there is nothing to attach a custom vocabulary to.
    LocaleMissing,
    /// The phrases the request would add would take the locale's vocabulary past
    /// [`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`].
    Quota,
}

/// One locale's custom vocabulary, as an import created it and the custom-vocabulary reads
/// serve it.
#[derive(Debug, Clone)]
pub struct CustomVocabulary {
    pub bot_id: String,
    pub bot_version: String,
    pub locale_id: String,
    pub status: String,
    /// The phrases this vocabulary holds, in the order they were created, each under the
    /// `itemId` this control plane minted for it.
    pub items: Vec<CustomVocabularyItem>,
    pub creation_date_time: SystemTime,
    pub last_updated_date_time: SystemTime,
    /// The transition the clock owes this vocabulary. `None` once it has reached a status
    /// nothing further is owed from.
    pub pending_status: Option<PendingJobStatus>,
}

impl CustomVocabulary {
    /// The vocabulary an import creates for one locale: importing from the call that read
    /// the archive, with the `Ready` the clock owes due
    /// [`CUSTOM_VOCABULARY_BECOMES_READY_AFTER`] later.
    #[must_use]
    pub fn imported(
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
        items: Vec<CustomVocabularyItem>,
        now: SystemTime,
    ) -> Self {
        let mut vocabulary = Self {
            bot_id: bot_id.to_string(),
            bot_version: bot_version.to_string(),
            locale_id: locale_id.to_string(),
            status: CUSTOM_VOCABULARY_STATUS_IMPORTING.to_string(),
            items,
            creation_date_time: now,
            last_updated_date_time: now,
            pending_status: None,
        };
        vocabulary.pending_status = Some(PendingJobStatus {
            status: CUSTOM_VOCABULARY_STATUS_READY.to_string(),
            due: Instant::now() + CUSTOM_VOCABULARY_BECOMES_READY_AFTER,
            due_at: now + CUSTOM_VOCABULARY_BECOMES_READY_AFTER,
            failure_reasons: Vec::new(),
        });
        vocabulary
    }

    /// The vocabulary a batch CREATE brings into being for a locale that held none: the
    /// phrases the batch created, [`CUSTOM_VOCABULARY_STATUS_CREATING`] from the call that
    /// created them, with the [`CUSTOM_VOCABULARY_STATUS_READY`] the clock owes due
    /// [`CUSTOM_VOCABULARY_BECOMES_READY_AFTER`] later.
    ///
    /// The phrases themselves are there as the call returns — they are what it answers and
    /// what the vocabulary reads then serve — so what the span covers is the vocabulary
    /// reaching the status AWS documents as the one it can be used under. Nothing sleeps
    /// for it.
    #[must_use]
    pub fn created(
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
        items: Vec<CustomVocabularyItem>,
        now: SystemTime,
    ) -> Self {
        Self {
            bot_id: bot_id.to_string(),
            bot_version: bot_version.to_string(),
            locale_id: locale_id.to_string(),
            status: CUSTOM_VOCABULARY_STATUS_CREATING.to_string(),
            items,
            creation_date_time: now,
            last_updated_date_time: now,
            pending_status: Some(PendingJobStatus {
                status: CUSTOM_VOCABULARY_STATUS_READY.to_string(),
                due: Instant::now() + CUSTOM_VOCABULARY_BECOMES_READY_AFTER,
                due_at: now + CUSTOM_VOCABULARY_BECOMES_READY_AFTER,
                failure_reasons: Vec::new(),
            }),
        }
    }

    /// Apply the status transition the clock has already made due, if any — the same
    /// contract as [`Import::settle`].
    pub fn settle(&mut self) {
        let Some(pending) = self.pending_status.take() else {
            return;
        };
        if Instant::now() >= pending.due {
            self.status = pending.status;
            self.last_updated_date_time = pending.due_at;
        } else {
            self.pending_status = Some(pending);
        }
    }
}

impl ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State {
    /// Mint an unused `itemId` for a phrase of a locale's vocabulary.
    ///
    /// The modelled `ItemId` states only its length (1..32,
    /// `smithy_query(query="shape",shape="CustomVocabularyItem")`); the id Amazon Lex V2
    /// hands out for a phrase is ten UPPERCASE alphanumerics, so this is the same
    /// ten-character id every other identifier of this control plane is minted as
    /// ([`render_id`]) — checked against the phrases that vocabulary already
    /// holds, so one vocabulary never carries an id twice.
    fn mint_custom_vocabulary_item_id(&mut self, held: &[CustomVocabularyItem]) -> String {
        loop {
            self.id_seq += 1;
            let candidate = render_id(self.id_seq);
            if !held.iter().any(|item| item.item_id == candidate) {
                return candidate;
            }
        }
    }

    /// The custom vocabulary of one locale, with any due status transition applied first —
    /// `None` when the locale holds none.
    pub fn settled_custom_vocabulary(
        &mut self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
    ) -> Option<&CustomVocabulary> {
        let key = bot_locale_key(bot_id, bot_version, locale_id);
        let vocabulary = self.custom_vocabularies.get_mut(&key)?;
        vocabulary.settle();
        Some(vocabulary)
    }

    /// The custom vocabulary of one locale as it is HELD — `None` when the locale holds
    /// none.
    ///
    /// The reader for a caller that only asks whether the locale has one, and for the
    /// phrases it holds, neither of which a due status transition changes; a caller that
    /// REPORTS the status reads it through [`Self::settled_custom_vocabulary`] instead.
    #[must_use]
    pub fn custom_vocabulary(
        &self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
    ) -> Option<&CustomVocabulary> {
        self.custom_vocabularies
            .get(&bot_locale_key(bot_id, bot_version, locale_id))
    }

    /// Remove the custom vocabulary of one locale WHOLE — the phrases it holds with it — and
    /// answer the record that went; `None` when the locale holds none, which is the resource
    /// the request named not existing.
    ///
    /// The record goes as the call returns, the way every other delete of this control plane
    /// drops the record it removes: from then on the vocabulary reads of that locale answer
    /// the resource they cannot find, and the locale itself stays — the vocabulary is removed
    /// "from the specified locale", not with it.
    pub fn remove_custom_vocabulary(
        &mut self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
    ) -> Option<CustomVocabulary> {
        self.custom_vocabularies
            .remove(&bot_locale_key(bot_id, bot_version, locale_id))
    }

    /// Remove the items `item_ids` names, in that order, from the custom vocabulary of one
    /// locale, and answer what each entry did — `None` when the locale holds no custom
    /// vocabulary at all, which is the resource the request named not existing.
    ///
    /// Each entry is applied on its own: an id the vocabulary holds is removed and reported
    /// under the items the batch applied, an id it does not hold is reported under
    /// [`ERROR_CODE_RESOURCE_DOES_NOT_EXIST`], and an id an earlier entry of the same request
    /// already named is reported under [`ERROR_CODE_DUPLICATE_INPUT`] — that earlier entry
    /// having already removed it. Both state the one sentence this delete words for an entry
    /// it could not apply ([`custom_vocabulary_item_missing_reason`]). The vocabulary itself
    /// stays: a locale whose every item was removed holds a vocabulary with no items, which is
    /// what the reads then serve.
    pub fn delete_custom_vocabulary_items(
        &mut self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
        item_ids: &[String],
        now: SystemTime,
    ) -> Option<CustomVocabularyBatchOutcome> {
        let key = bot_locale_key(bot_id, bot_version, locale_id);
        let vocabulary = self.custom_vocabularies.get_mut(&key)?;
        // The transition the clock owes the vocabulary is due whether or not anybody called,
        // so it is materialised here as every other read and write of one does.
        vocabulary.settle();
        let mut outcome = CustomVocabularyBatchOutcome::default();
        let mut named: ::std::collections::HashSet<String> = ::std::collections::HashSet::new();
        // One walk of the vocabulary per entry: the modelled list carries at most ten entries
        // and a vocabulary at most [`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`] phrases, so the
        // work one request can ask for is bounded by that product. The ids a request repeats
        // are kept in a set beside the outcome, so a repeat costs one lookup.
        for item_id in item_ids {
            if !named.insert(item_id.clone()) {
                outcome.errors.push(failed_custom_vocabulary_item(
                    item_id,
                    ERROR_CODE_DUPLICATE_INPUT,
                    custom_vocabulary_item_missing_reason(item_id),
                ));
                continue;
            }
            match vocabulary
                .items
                .iter()
                .position(|held| &held.item_id == item_id)
            {
                Some(at) => outcome.resources.push(vocabulary.items.remove(at)),
                None => outcome.errors.push(failed_custom_vocabulary_item(
                    item_id,
                    ERROR_CODE_RESOURCE_DOES_NOT_EXIST,
                    custom_vocabulary_item_missing_reason(item_id),
                )),
            }
        }
        if !outcome.resources.is_empty() {
            vocabulary.last_updated_date_time = now;
        }
        Some(outcome)
    }

    /// Apply `entries` — one updated form per entry of the request's list, in the order it
    /// names them — to the custom vocabulary of one locale, and answer what each entry did —
    /// `None` when the locale holds no custom vocabulary at all, which is the resource the
    /// request named not existing.
    ///
    /// Each entry is applied on its own, the way a batch CREATE over the same vocabulary is
    /// ([`Self::create_custom_vocabulary_items`]): the entry REPLACES the phrase, the weight
    /// and the display form of the item it names, so a member the entry leaves out is left
    /// out of the item it updated, and the item as it now stands is reported under the items
    /// the batch applied. An entry it could not apply is reported under the modelled
    /// `ErrorCode` for why — an id the vocabulary does not hold under
    /// [`ERROR_CODE_RESOURCE_DOES_NOT_EXIST`], an id MORE THAN ONE entry of the same request
    /// names under [`ERROR_CODE_DUPLICATE_INPUT`], and a phrase another item of the
    /// vocabulary already holds under [`ERROR_CODE_RESOURCE_ALREADY_EXISTS`] — and leaves the
    /// vocabulary exactly as it was, so a request whose every entry fails changes nothing.
    ///
    /// An id more than one entry names is updated for NONE of those entries and reported
    /// ONCE, the way a phrase more than one entry of a batch create carries is: a batch
    /// cannot pick which of the forms the caller meant that item to take, so it applies none
    /// of them.
    pub fn update_custom_vocabulary_items(
        &mut self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
        entries: &[CustomVocabularyItem],
        now: SystemTime,
    ) -> Option<CustomVocabularyBatchOutcome> {
        let key = bot_locale_key(bot_id, bot_version, locale_id);
        let vocabulary = self.custom_vocabularies.get_mut(&key)?;
        // The transition the clock owes the vocabulary is due whether or not anybody called,
        // so it is materialised here as every other read and write of one does.
        vocabulary.settle();
        let mut outcome = CustomVocabularyBatchOutcome::default();
        // How many entries of the request name each id, counted before anything is applied:
        // an id MORE THAN ONE entry names is the duplicate input the modelled `ErrorCode`
        // names, and a batch cannot pick which of those entries the caller meant, so such an
        // id is updated for none of them and reported once.
        let mut named: ::std::collections::HashMap<&str, usize> =
            ::std::collections::HashMap::new();
        for entry in entries {
            *named.entry(entry.item_id.as_str()).or_default() += 1;
        }
        // The ids already reported under `errors`, so an id the request repeats is reported
        // ONCE however many entries name it.
        let mut reported: ::std::collections::HashSet<&str> = ::std::collections::HashSet::new();
        // One walk of the vocabulary per entry: the modelled list carries at most ten entries
        // and a vocabulary at most [`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`] phrases, so
        // the work one request can ask for is bounded by that product. The ids a request
        // repeats are counted into a map beside the outcome, so a repeat costs one lookup.
        for entry in entries {
            if named
                .get(entry.item_id.as_str())
                .copied()
                .unwrap_or_default()
                > 1
            {
                if reported.insert(entry.item_id.as_str()) {
                    outcome.errors.push(failed_custom_vocabulary_item(
                        &entry.item_id,
                        ERROR_CODE_DUPLICATE_INPUT,
                        custom_vocabulary_item_repeated_reason(&entry.item_id),
                    ));
                }
                continue;
            }
            let Some(at) = vocabulary
                .items
                .iter()
                .position(|held| held.item_id == entry.item_id)
            else {
                outcome.errors.push(failed_custom_vocabulary_item(
                    &entry.item_id,
                    ERROR_CODE_RESOURCE_DOES_NOT_EXIST,
                    custom_vocabulary_item_not_updatable_reason(&entry.item_id),
                ));
                continue;
            };
            // A vocabulary holds one phrase once, so an entry moving a phrase another item
            // already holds is the entry that cannot be applied — the item it names keeps
            // what it held.
            if vocabulary
                .items
                .iter()
                .enumerate()
                .any(|(index, held)| index != at && held.phrase == entry.phrase)
            {
                outcome.errors.push(failed_custom_vocabulary_item(
                    &entry.item_id,
                    ERROR_CODE_RESOURCE_ALREADY_EXISTS,
                    custom_vocabulary_phrase_taken_reason(&entry.item_id, &entry.phrase),
                ));
                continue;
            }
            let held = &mut vocabulary.items[at];
            held.phrase = entry.phrase.clone();
            held.weight = entry.weight;
            held.display_as = entry.display_as.clone();
            outcome.resources.push(held.clone());
        }
        if !outcome.resources.is_empty() {
            vocabulary.last_updated_date_time = now;
        }
        Some(outcome)
    }

    /// Create the phrases `entries` carries in the custom vocabulary of one locale, and
    /// answer what each entry did — a locale this control plane does not hold, and a request
    /// that would take the locale's vocabulary past its quota, being the two conditions the
    /// call answers a modelled error for ([`CustomVocabularyCreateRefused`]).
    ///
    /// A custom vocabulary has no create of its own in this API, so creating the first
    /// phrases of a locale is what brings its vocabulary into being
    /// ([`CustomVocabulary::created`]); a locale that already holds one has the phrases added
    /// to what it holds.
    ///
    /// Each entry is applied on its own, the way a batch UPDATE and a batch DELETE over the
    /// same vocabulary are ([`Self::update_custom_vocabulary_items`],
    /// [`Self::delete_custom_vocabulary_items`]): the phrase is created under an `itemId`
    /// minted here and reported under the items the batch applied. A vocabulary holds one
    /// phrase once — the modelled `phrase` is "the unique phrase for the custom vocabulary
    /// item" — so an entry whose phrase is already taken creates nothing and is reported
    /// under the modelled `ErrorCode` for why: a phrase the vocabulary already holds under
    /// [`ERROR_CODE_RESOURCE_ALREADY_EXISTS`], and a phrase MORE THAN ONE entry of the same
    /// request carries under [`ERROR_CODE_DUPLICATE_INPUT`] — for EVERY entry carrying it,
    /// because a batch cannot pick which copy of a repeated phrase the caller meant, so such
    /// a phrase is created for none of them. Nothing else about the vocabulary changes for an
    /// entry that was refused, so a request whose every entry fails leaves it exactly as it
    /// was.
    ///
    /// A refused entry is named by its phrase rather than by an `itemId`
    /// ([`custom_vocabulary_created_entry_id`]), because a create entry carries no id.
    pub fn create_custom_vocabulary_items(
        &mut self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
        entries: &[NewCustomVocabularyItem],
        now: SystemTime,
    ) -> Result<CustomVocabularyBatchOutcome, CustomVocabularyCreateRefused> {
        if !self.bot_locale_exists(bot_id, bot_version, locale_id) {
            return Err(CustomVocabularyCreateRefused::LocaleMissing);
        }
        let key = bot_locale_key(bot_id, bot_version, locale_id);
        // The items are built up as a list of their own and written back once, because
        // minting an id reaches the store the vocabulary itself lives in. The transition the
        // clock owes a vocabulary already there is due whether or not anybody called, so it
        // is materialised here as every other read and write of one does.
        let mut items: Vec<CustomVocabularyItem> = match self.custom_vocabularies.get_mut(&key) {
            Some(held) => {
                held.settle();
                held.items.clone()
            }
            None => Vec::new(),
        };
        // How many entries of the request carry each phrase, counted before anything is
        // applied: a phrase MORE THAN ONE entry carries is the duplicate input the modelled
        // `ErrorCode` names, and a batch cannot pick which of those entries the caller meant,
        // so such a phrase is created for none of them and reported once.
        let mut carried: ::std::collections::HashMap<&str, usize> =
            ::std::collections::HashMap::new();
        for entry in entries {
            *carried.entry(entry.phrase.as_str()).or_default() += 1;
        }
        // The phrases the request would add are counted BEFORE anything is written, so a
        // request past the per-locale quota costs the quota error and leaves the vocabulary
        // as it was: the caller never holds the ids a partial create would have minted. A
        // phrase the request repeats adds nothing, so it is not counted.
        let adding = carried
            .iter()
            .filter(|(phrase, carried)| {
                **carried == 1 && !items.iter().any(|held| held.phrase == **phrase)
            })
            .count();
        if items.len() + adding > CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA {
            return Err(CustomVocabularyCreateRefused::Quota);
        }
        let mut outcome = CustomVocabularyBatchOutcome::default();
        // The phrases already reported under `errors`, so a phrase the request repeats is
        // reported ONCE however many entries carry it.
        let mut reported: ::std::collections::HashSet<&str> = ::std::collections::HashSet::new();
        // One walk of the vocabulary per entry: the modelled list carries at most ten entries
        // and a vocabulary at most [`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`] phrases, so
        // the work one request can ask for is bounded by that product.
        for entry in entries {
            // A phrase the request repeats, and a phrase the vocabulary already holds, are
            // both that phrase being taken: a vocabulary holds one phrase once, and the
            // modelled `phrase` is "the unique phrase for the custom vocabulary item".
            let repeated = carried.get(entry.phrase.as_str()).copied().unwrap_or(0) > 1;
            if repeated || items.iter().any(|held| held.phrase == entry.phrase) {
                if !reported.insert(entry.phrase.as_str()) {
                    continue;
                }
                let (error_code, reason) = if repeated {
                    (
                        ERROR_CODE_DUPLICATE_INPUT,
                        custom_vocabulary_phrase_repeated_reason(&entry.phrase),
                    )
                } else {
                    (
                        ERROR_CODE_RESOURCE_ALREADY_EXISTS,
                        custom_vocabulary_phrase_exists_reason(&entry.phrase),
                    )
                };
                outcome.errors.push(failed_custom_vocabulary_item(
                    &custom_vocabulary_created_entry_id(&entry.phrase),
                    error_code,
                    reason,
                ));
                continue;
            }
            let item_id = self.mint_custom_vocabulary_item_id(&items);
            let item = CustomVocabularyItem {
                item_id,
                phrase: entry.phrase.clone(),
                weight: entry.weight,
                display_as: entry.display_as.clone(),
            };
            items.push(item.clone());
            outcome.resources.push(item);
        }
        if outcome.resources.is_empty() {
            // Nothing was created, so a locale that held no vocabulary still holds none and
            // the one a locale did hold is left as it was, timestamp included.
            return Ok(outcome);
        }
        match self.custom_vocabularies.get_mut(&key) {
            Some(vocabulary) => {
                vocabulary.items = items;
                vocabulary.last_updated_date_time = now;
            }
            None => {
                self.custom_vocabularies.insert(
                    key,
                    CustomVocabulary::created(bot_id, bot_version, locale_id, items, now),
                );
            }
        }
        Ok(outcome)
    }

    /// Import `rows` — the phrases the uploaded file carried, already read — into the locale
    /// the specification names, and answer what the job reports for it, or the reasons the
    /// import failed with nothing written.
    ///
    /// The resource the job reports is the LOCALE the vocabulary belongs to: a custom
    /// vocabulary has no identifier of its own in this API (every operation over one names
    /// the bot, the version and the locale), so `importedResourceId` is the bot's id and
    /// `importedResourceName` the locale the phrases were imported into.
    pub fn import_custom_vocabulary(
        &mut self,
        rows: &[CustomVocabularyRow],
        specification: &crate::ops::types::CustomVocabularyImportSpecification,
        merge_strategy: &str,
        now: SystemTime,
    ) -> Result<ImportedResource, Vec<String>> {
        let key = bot_locale_key(
            &specification.bot_id,
            &specification.bot_version,
            &specification.locale_id,
        );
        let held = self.custom_vocabularies.get(&key);
        if held.is_some_and(|held| !held.items.is_empty())
            && merge_strategy == MERGE_STRATEGY_FAIL_ON_CONFLICT
        {
            return Err(vec![custom_vocabulary_conflict_reason(
                &specification.locale_id,
            )]);
        }
        // "Append" adds the imported phrases to the ones the locale already holds, and a
        // phrase it already holds stays as it is: the vocabulary is a list keyed by its
        // phrases, so one phrase is held once.
        let appending = merge_strategy == MERGE_STRATEGY_APPEND;
        let mut items: Vec<CustomVocabularyItem> = match held {
            Some(held) if appending => held.items.clone(),
            _ => Vec::new(),
        };
        self.extend_custom_vocabulary_items(&mut items, rows, &specification.locale_id)?;
        let vocabulary = CustomVocabulary::imported(
            &specification.bot_id,
            &specification.bot_version,
            &specification.locale_id,
            items,
            now,
        );
        let imported = ImportedResource {
            resource_id: vocabulary.bot_id.clone(),
            resource_name: vocabulary.locale_id.clone(),
        };
        self.custom_vocabularies.insert(key, vocabulary);
        Ok(imported)
    }

    /// Add the phrases `rows` state to `items`, each under an `itemId` minted here, and
    /// answer the reasons an import of them cannot be applied.
    ///
    /// ONE place decides what the phrases of an uploaded file become, so an import of a
    /// locale's vocabulary and an import of the whole bot that carries it hold the same
    /// rule: a phrase the items already carry is held once rather than twice, and a file
    /// carrying more phrases than one locale's vocabulary holds
    /// ([`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`]) reports the quota with nothing
    /// written, because the caller never has the records this built.
    pub fn extend_custom_vocabulary_items(
        &mut self,
        items: &mut Vec<CustomVocabularyItem>,
        rows: &[CustomVocabularyRow],
        locale_id: &str,
    ) -> Result<(), Vec<String>> {
        // The phrases held are kept in a set beside the items, so admitting one row costs
        // one lookup rather than a walk of everything admitted before it.
        let mut phrases: ::std::collections::HashSet<String> =
            items.iter().map(|item| item.phrase.clone()).collect();
        for row in rows {
            if !phrases.insert(row.phrase.clone()) {
                continue;
            }
            if items.len() >= CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA {
                return Err(vec![custom_vocabulary_quota_reason(locale_id)]);
            }
            let item_id = self.mint_custom_vocabulary_item_id(items);
            items.push(CustomVocabularyItem {
                item_id,
                phrase: row.phrase.clone(),
                weight: row.weight,
                display_as: row.display_as.clone(),
            });
        }
        Ok(())
    }
}

/// The weights the modelled `CustomVocabularyItem` carries
/// (`smithy_query(query="shape",shape="CustomVocabularyItem")` states the range 0..3 on its
/// `weight` member), stated once so both forms a vocabulary document arrives in read a weight
/// the same way: a value outside it is no weight this API carries.
const CUSTOM_VOCABULARY_WEIGHTS: ::std::ops::RangeInclusive<i32> = 0..=3;

/// One row of the custom-vocabulary file an archive carries: the phrase, the weight it was
/// given and how it is displayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomVocabularyRow {
    pub phrase: String,
    pub weight: Option<i32>,
    pub display_as: Option<String>,
}

/// How many rows one custom-vocabulary file is read out of.
///
/// The quota one locale's vocabulary holds ([`CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA`]),
/// plus the header row: a file carrying more phrases than the locale can hold is refused as
/// it is read rather than materialised first and refused after.
pub const MAX_CUSTOM_VOCABULARY_ROWS: usize = CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA + 1;

/// How many columns one row of such a file may carry.
///
/// A CHOSEN bound: the three columns a custom vocabulary is prepared with and room beside
/// them. It is what keeps the WIDTH of a caller's file off this process's back the way
/// [`MAX_CUSTOM_VOCABULARY_ROWS`] keeps its length off it.
pub const MAX_CUSTOM_VOCABULARY_COLUMNS: usize = 16;

/// How many cells one such file is read out of — the product bound the two above leave
/// open, charged as the rows are read, so the bound precedes the growth.
pub const MAX_CUSTOM_VOCABULARY_CELLS: usize =
    MAX_CUSTOM_VOCABULARY_ROWS * MAX_CUSTOM_VOCABULARY_COLUMNS;

/// Why the custom vocabulary an import names could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomVocabularyRefused {
    /// The uploaded archive carries no custom-vocabulary file at all.
    Absent,
    /// The file carries more phrases than one locale's vocabulary holds
    /// ([`MAX_CUSTOM_VOCABULARY_ROWS`]).
    TooManyPhrases,
    /// The file is wider, or holds more cells, than one import reads
    /// ([`MAX_CUSTOM_VOCABULARY_COLUMNS`], [`MAX_CUSTOM_VOCABULARY_CELLS`]).
    TooWide,
}

impl CustomVocabularyRefused {
    /// The reason an import job reports for a vocabulary that could not be read: what was
    /// wrong with the file and the bound it was past, and nothing else from the request.
    #[must_use]
    pub fn reason(self) -> String {
        match self {
            Self::Absent => format!(
                "The uploaded archive holds no {CUSTOM_VOCABULARY_FILE}. Upload an archive \
                 holding the custom vocabulary of the locale and start the import again."
            ),
            Self::TooManyPhrases => format!(
                "The uploaded custom vocabulary holds more than the quota of \
                 {CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA} custom vocabulary items for one \
                 locale; request a quota increase."
            ),
            Self::TooWide => format!(
                "The uploaded custom vocabulary names more than \
                 {MAX_CUSTOM_VOCABULARY_COLUMNS} columns, or holds more than \
                 {MAX_CUSTOM_VOCABULARY_CELLS} cells."
            ),
        }
    }
}

/// The phrases the custom-vocabulary document `text` states, in the order it lays them out,
/// or why it could not be read.
///
/// Two forms are read, because a locale's vocabulary travels in both. A JSON document states
/// its phrases under [`CUSTOM_VOCABULARY_ITEMS_MEMBER`], each with the phrase, the weight it
/// was given and what it is displayed as, which is how the archives of this API carry one and
/// how the modelled reads answer one. Anything else is read as the DELIMITED file Amazon Lex
/// documents a custom vocabulary to be prepared as, described below.
///
/// The delimited file's first row names the columns — the phrase, its weight and what it is
/// displayed as — and the names are matched case-insensitively and ignoring anything that is
/// not a letter or a digit, so a header written `DisplayAs`, `display as` or `Display-As` is
/// the same column. A file whose first row names none of them carries no header, and every
/// one of its rows is a phrase read by position: the phrase, then the weight, then what it is
/// displayed as.
///
/// A row whose phrase is blank is no phrase and is skipped; a weight outside the modelled
/// range 0..3 is not a weight this API carries and is left absent rather than clamped.
///
/// The DELIMITER is read off the file rather than assumed: a custom vocabulary is documented
/// as tab-separated, and a row separated by commas is read on commas, so a file prepared
/// either way states the same phrases.
///
/// BOUNDED in every direction a caller's file can grow — its rows
/// ([`MAX_CUSTOM_VOCABULARY_ROWS`]), its width ([`MAX_CUSTOM_VOCABULARY_COLUMNS`]) and the
/// cells those two multiply out to ([`MAX_CUSTOM_VOCABULARY_CELLS`]) — each charged as the
/// rows are read, so a file past any of them costs that bound and nothing more. It is
/// synchronous CPU work over caller bytes, so a caller runs it on the blocking pool beside
/// the archive read (see `crate::ops::start_import`).
pub fn custom_vocabulary_rows(
    text: &str,
) -> Result<Vec<CustomVocabularyRow>, CustomVocabularyRefused> {
    if let Some(stated) = json_custom_vocabulary_rows(text) {
        return stated;
    }
    let mut reader = ::csv::ReaderBuilder::new()
        .delimiter(custom_vocabulary_delimiter(text))
        .flexible(true)
        .has_headers(false)
        .from_reader(text.as_bytes());
    let normalise = |cell: &str| -> String {
        cell.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    // The columns are read off the FIRST row and every later row is read against them, so
    // the file is walked once and no copy of the whole of it is held.
    let mut at = (0usize, 1usize, 2usize);
    let mut rows: Vec<CustomVocabularyRow> = Vec::new();
    let mut cells_read: usize = 0;
    for (index, row) in reader.records().enumerate() {
        let Ok(row) = row else {
            continue;
        };
        if row.len() > MAX_CUSTOM_VOCABULARY_COLUMNS {
            return Err(CustomVocabularyRefused::TooWide);
        }
        cells_read = cells_read.saturating_add(row.len());
        if cells_read > MAX_CUSTOM_VOCABULARY_CELLS {
            return Err(CustomVocabularyRefused::TooWide);
        }
        if index >= MAX_CUSTOM_VOCABULARY_ROWS {
            return Err(CustomVocabularyRefused::TooManyPhrases);
        }
        let cell = |column: usize| {
            row.get(column)
                .map(|cell| cell.trim().to_string())
                .filter(|cell| !cell.is_empty())
        };
        // The first row is the header where it names one of the columns; otherwise it is a
        // phrase like every other row, read by position.
        if index == 0 {
            let named = |name: &str| {
                row.iter()
                    .position(|cell| normalise(cell) == name)
            };
            let names_a_column = ["phrase", "weight", "displayas"]
                .iter()
                .any(|name| named(name).is_some());
            if names_a_column {
                at = (
                    named("phrase").unwrap_or(0),
                    named("weight").unwrap_or(1),
                    named("displayas").unwrap_or(2),
                );
                continue;
            }
        }
        let Some(phrase) = cell(at.0) else {
            continue;
        };
        rows.push(CustomVocabularyRow {
            // The modelled `weight` carries the range 0..3 and no documented default, so a
            // row that states none, or states a value outside it, leaves the member absent
            // rather than inventing or clamping a number.
            weight: cell(at.1)
                .and_then(|weight| weight.parse::<i32>().ok())
                .filter(|weight| CUSTOM_VOCABULARY_WEIGHTS.contains(weight)),
            display_as: cell(at.2),
            phrase,
        });
    }
    Ok(rows)
}

/// The phrases a JSON custom-vocabulary document states, or `None` where `text` is no such
/// document — in which case it is read as the delimited file it is.
///
/// The phrases are the list under [`CUSTOM_VOCABULARY_ITEMS_MEMBER`], or the document itself
/// where it IS that list. Each entry states the phrase, and may state the weight it was given
/// and what it is displayed as; an entry stating no phrase states no phrase of a vocabulary
/// and is left out, and a weight outside the modelled range 0..3 is left absent rather than
/// clamped, exactly as in a delimited file.
///
/// BOUNDED by the phrases one locale's vocabulary holds ([`MAX_CUSTOM_VOCABULARY_ROWS`]),
/// charged before the entries are read.
fn json_custom_vocabulary_rows(
    text: &str,
) -> Option<Result<Vec<CustomVocabularyRow>, CustomVocabularyRefused>> {
    let document: ::serde_json::Value = ::serde_json::from_str(text).ok()?;
    let stated = document
        .get(CUSTOM_VOCABULARY_ITEMS_MEMBER)
        .unwrap_or(&document)
        .as_array()?;
    if stated.len() > MAX_CUSTOM_VOCABULARY_ROWS {
        return Some(Err(CustomVocabularyRefused::TooManyPhrases));
    }
    let rows = stated
        .iter()
        .filter_map(|item| {
            let phrase = item
                .get("phrase")
                .and_then(::serde_json::Value::as_str)
                .map(str::trim)
                .filter(|phrase| !phrase.is_empty())?;
            Some(CustomVocabularyRow {
                phrase: phrase.to_string(),
                weight: item
                    .get("weight")
                    .and_then(::serde_json::Value::as_i64)
                    .and_then(|weight| i32::try_from(weight).ok())
                    .filter(|weight| CUSTOM_VOCABULARY_WEIGHTS.contains(weight)),
                display_as: item
                    .get("displayAs")
                    .and_then(::serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|display_as| !display_as.is_empty())
                    .map(ToString::to_string),
            })
        })
        .collect();
    Some(Ok(rows))
}

/// The delimiter the custom-vocabulary file `text` separates its columns with.
///
/// Read off the first row that carries anything: the tab a custom vocabulary is documented
/// as separated by where that row has one, the comma where it has that instead, and the tab
/// for a file of one column, which either reading states the same way.
fn custom_vocabulary_delimiter(text: &str) -> u8 {
    let first = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    if !first.contains('\t') && first.contains(',') {
        b','
    } else {
        b'\t'
    }
}

/// Why an import under [`MERGE_STRATEGY_FAIL_ON_CONFLICT`] failed: the locale already holds
/// a custom vocabulary, and that strategy does not overwrite it.
fn custom_vocabulary_conflict_reason(locale_id: &str) -> String {
    format!(
        "A custom vocabulary already exists for locale {locale_id}. Use the \
         {MERGE_STRATEGY_OVERWRITE} merge strategy to replace it, or the \
         {MERGE_STRATEGY_APPEND} merge strategy to add to it."
    )
}

/// Why an import carrying more phrases than one locale's vocabulary holds failed.
fn custom_vocabulary_quota_reason(locale_id: &str) -> String {
    format!(
        "The archive defines more than the quota of \
         {CUSTOM_VOCABULARY_ITEMS_PER_LOCALE_QUOTA} custom vocabulary items for locale \
         {locale_id}; request a quota increase."
    )
}
