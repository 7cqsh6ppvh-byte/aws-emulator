// SPDX-License-Identifier: CC0-1.0

//! What reading an uploaded archive WRITES: the bot, the locales, the intents, the slot
//! types, the slots and each locale's custom vocabulary an import creates in this control
//! plane.
//!
//! `StartImport` "starts importing a bot, bot locale, or custom vocabulary from a zip
//! archive that you uploaded", so an import that completes has to leave the resource it
//! imported behind: the records written here are the very records `DescribeBot`,
//! `DescribeBotLocale`, `DescribeIntent`, `DescribeSlotType` and `DescribeSlot` read back,
//! which is what makes an imported bot a bot.
//!
//! Three rules shape it.
//!
//! * The IDENTIFIERS are this control plane's own. An archive carries the ids the resources
//!   had where it was exported from, and an import creates resources HERE, so every id is
//!   minted fresh and every reference between the imported resources is rewritten onto the
//!   minted ids — a slot's `slotTypeId` onto the slot type imported beside it, an intent's
//!   `slotPriorities` onto the slots imported under it. A reference to a built-in slot type
//!   is not an id of any bot and is kept as it stands.
//! * The MERGE STRATEGY decides what happens where the name is taken: "when the merge
//!   strategy is `FailOnConflict` existing resources are not overwritten and the import
//!   fails", so such an import writes nothing and reports why
//!   ([`IMPORT_STATUS_FAILED`]); under [`MERGE_STRATEGY_OVERWRITE`] the definition the
//!   archive carries replaces the one that is there.
//! * An import is ALL OR NOTHING. Every record is built before any of them is stored, so an
//!   import that cannot be completed — a name conflict, a quota, a reference that resolves
//!   to nothing — leaves the store exactly as it was, which is what lets the job report the
//!   failure without a half-imported bot behind it.

use std::collections::HashMap;

use super::*;
use crate::ops::types::{
    BotImportSpecification, BotLocaleImportSpecification, SampleUtterance, SlotPriority,
    SlotTypeValue, SlotValueElicitationSetting,
};

/// The time a bot keeps a user's session for when neither the import specification nor the
/// archive states one: the published Amazon Lex V2 default session timeout of five minutes,
/// the value the console creates a bot with. The modelled `idleSessionTTLInSeconds` member
/// states only the range it admits ("between 60 (1 minute) and 86,400 (24 hours) seconds"),
/// so the default is the published one rather than a modelled one.
pub const DEFAULT_IDLE_SESSION_TTL_SECONDS: i32 = 300;

/// What an import created, as the job reports it: the `importedResourceId` and the
/// `importedResourceName` `DescribeImport` answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedResource {
    pub resource_id: String,
    pub resource_name: String,
}

/// Every record one import writes, built before any of it is stored.
///
/// Holding them here is what makes an import ALL OR NOTHING: nothing reaches the store
/// until the whole archive has been read and every reference in it has resolved.
#[derive(Debug, Default)]
struct ImportedRecords {
    locales: Vec<BotLocale>,
    slot_types: Vec<SlotType>,
    intents: Vec<Intent>,
    slots: Vec<Slot>,
    /// The custom vocabulary of each imported locale the archive carries one for — part of
    /// the locale, so it is written by the same import and under the same all-or-nothing
    /// rule as everything else defined in it.
    custom_vocabularies: Vec<CustomVocabulary>,
}

impl ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State {
    /// Import the bot the archive defines, under the name the specification gives it, and
    /// answer what the job reports for it — or the reasons the import failed, with nothing
    /// written.
    ///
    /// The bot's settings come from the SPECIFICATION where it states them (the name, the
    /// role, the data privacy, the session timeout, the error logging and the tags are the
    /// request's), and from the archive's bot definition otherwise (its description, its
    /// type and its network members), because those are the definition rather than the
    /// request. Everything under the bot — its locales and what each locale defines —
    /// comes from the archive.
    pub fn import_bot(
        &mut self,
        archive: &ImportArchive,
        specification: &BotImportSpecification,
        merge_strategy: &str,
        now: SystemTime,
    ) -> Result<ImportedResource, Vec<String>> {
        let Some(bot_definition) = archive.bot() else {
            return Err(vec![ImportArchiveRefused::NoDefinition.reason()]);
        };
        // "The bot name must be unique in the account that creates the bot", so a bot
        // already carrying the name the import asks for is the conflict the merge strategy
        // decides.
        let replaced = self
            .bots
            .values()
            .find(|bot| bot.bot_name == specification.bot_name)
            .map(|bot| bot.bot_id.clone());
        if replaced.is_some() && merge_strategy == MERGE_STRATEGY_FAIL_ON_CONFLICT {
            return Err(vec![name_conflict_reason(
                BOT_RESOURCE_LABEL,
                &specification.bot_name,
            )]);
        }
        if replaced.is_none() && self.bots.len() >= BOTS_PER_ACCOUNT_QUOTA {
            return Err(vec![bots_quota_reason()]);
        }

        let bot_id = match &replaced {
            // "Existing resources are overwritten": the bot that carries the name keeps its
            // identifier, and the definition the archive carries replaces what it held.
            Some(existing) => existing.clone(),
            None => self.mint_bot_id(),
        };
        let mut bot = Bot {
            bot_id: bot_id.clone(),
            bot_name: specification.bot_name.clone(),
            description: bot_definition.text("description"),
            role_arn: specification.role_arn.clone(),
            data_privacy: specification.data_privacy.clone(),
            idle_session_ttl_in_seconds: specification
                .idle_session_ttl_in_seconds
                .or_else(|| bot_definition.integer("idleSessionTTLInSeconds"))
                .unwrap_or(DEFAULT_IDLE_SESSION_TTL_SECONDS),
            bot_status: BOT_STATUS_IMPORTING.to_string(),
            bot_type: bot_definition.text("botType"),
            bot_members: bot_definition.shape_list("botMembers"),
            error_log_settings: specification.error_log_settings.clone(),
            creation_date_time: now,
            last_updated_date_time: now,
            bot_tags: specification.bot_tags.clone(),
            test_bot_alias_tags: specification.test_bot_alias_tags.clone(),
            versions_created: 0,
            pending_status: None,
        };
        // The bot is `Importing` while the import runs and `Available` once it has
        // completed, so the two transitions fall due together.
        bot.schedule_status(BOT_STATUS_AVAILABLE, IMPORT_SETTLES_AFTER);

        // An import writes the bot's working copy: every locale specification of this
        // service's import surface names the `DRAFT` version, and a numbered version is an
        // immutable snapshot nothing writes into.
        let mut records = ImportedRecords::default();
        for locale in archive.locales() {
            self.read_locale(archive, &locale, &bot_id, DRAFT_BOT_VERSION, None, now, &mut records)?;
        }

        // Nothing was written until here, so every refusal above left the store untouched.
        if let Some(existing) = &replaced {
            // What the archive defines replaces the draft definition of the bot that
            // carried the name: its locales, and everything defined in them, go first. The
            // bot's versions and aliases are not part of the definition being imported and
            // stay.
            let draft_locales: Vec<String> = self
                .bot_locales
                .values()
                .filter(|locale| {
                    locale.bot_id == *existing && locale.bot_version == DRAFT_BOT_VERSION
                })
                .map(|locale| locale.locale_id.clone())
                .collect();
            for locale_id in draft_locales {
                self.remove_bot_locale(existing, DRAFT_BOT_VERSION, &locale_id);
            }
        }
        let bot_name = bot.bot_name.clone();
        self.bots.insert(bot_id.clone(), bot);
        if replaced.is_none() {
            // A bot has the alias Amazon Lex keeps for testing it from the call that
            // creates it, whichever call that is, so an imported bot has one too.
            self.add_test_bot_alias(&bot_id, now);
        }
        self.store(records);
        Ok(ImportedResource {
            resource_id: bot_id,
            resource_name: bot_name,
        })
    }

    /// Import the locale the archive defines into the bot version the specification names,
    /// under the same contract as [`Self::import_bot`].
    ///
    /// The locale's own settings come from the SPECIFICATION where it states them and from
    /// the archive's locale definition otherwise; the intents, slot types and slots are the
    /// archive's.
    pub fn import_bot_locale(
        &mut self,
        archive: &ImportArchive,
        specification: &BotLocaleImportSpecification,
        merge_strategy: &str,
        now: SystemTime,
    ) -> Result<ImportedResource, Vec<String>> {
        let Some(bot) = self.bots.get(&specification.bot_id) else {
            return Err(vec![request_path_resource_missing(
                EXPORTED_BOT_LABEL,
                &[
                    ("id", &specification.bot_id),
                    ("version", &specification.bot_version),
                ],
            )]);
        };
        let bot_name = bot.bot_name.clone();
        let locales = archive.locales();
        // The archive holds the locale's own subtree: the one whose definition names the
        // locale being imported, or — for an archive that carries exactly one locale — that
        // one, whatever it is called there.
        let Some(locale) = locales
            .iter()
            .find(|locale| locale.text("identifier").as_deref() == Some(&specification.locale_id))
            .or_else(|| locales.first().filter(|_| locales.len() == 1))
            .copied()
        else {
            return Err(vec![no_locale_in_archive_reason(&specification.locale_id)]);
        };
        let existing = self.bot_locale_exists(
            &specification.bot_id,
            &specification.bot_version,
            &specification.locale_id,
        );
        if existing && merge_strategy == MERGE_STRATEGY_FAIL_ON_CONFLICT {
            return Err(vec![locale_conflict_reason(
                &specification.locale_id,
                &specification.bot_id,
                &specification.bot_version,
            )]);
        }

        let mut records = ImportedRecords::default();
        self.read_locale(
            archive,
            &locale,
            &specification.bot_id.clone(),
            &specification.bot_version.clone(),
            Some(specification),
            now,
            &mut records,
        )?;

        if existing {
            self.remove_bot_locale(
                &specification.bot_id,
                &specification.bot_version,
                &specification.locale_id,
            );
        }
        self.store(records);
        Ok(ImportedResource {
            resource_id: specification.locale_id.clone(),
            resource_name: bot_name,
        })
    }

    /// Read one locale of the archive into `records`: the locale itself, its custom slot
    /// types, its intents and the slots of those intents, each under an identifier minted
    /// here, with every reference between them rewritten onto those identifiers.
    ///
    /// `specification` is the locale import specification where one was given, whose
    /// settings win over the archive's for the members it states.
    #[allow(clippy::too_many_arguments)]
    fn read_locale(
        &mut self,
        archive: &ImportArchive,
        locale: &ArchivedDefinition<'_>,
        bot_id: &str,
        bot_version: &str,
        specification: Option<&BotLocaleImportSpecification>,
        now: SystemTime,
        records: &mut ImportedRecords,
    ) -> Result<(), Vec<String>> {
        let locale_id = match specification {
            Some(specification) => specification.locale_id.clone(),
            None => locale
                .text("identifier")
                .ok_or_else(|| vec![ImportArchiveRefused::NoDefinition.reason()])?,
        };
        let Some(locale_name) = locale_name(&locale_id) else {
            return Err(vec![unsupported_locale_reason(&locale_id)]);
        };
        let mut imported = BotLocale {
            bot_id: bot_id.to_string(),
            bot_version: bot_version.to_string(),
            locale_id: locale_id.clone(),
            locale_name: locale_name.to_string(),
            description: locale.text("description"),
            // The export format writes the locale's confidence threshold under its own
            // name, `nluConfidenceThreshold` (see [`super::export_archive`]).
            nlu_intent_confidence_threshold: specification
                .and_then(|specification| specification.nlu_intent_confidence_threshold)
                .or_else(|| locale.number("nluConfidenceThreshold"))
                .unwrap_or_default(),
            voice_settings: specification
                .and_then(|specification| specification.voice_settings.clone())
                .or_else(|| locale.shape("voiceSettings")),
            unified_speech_settings: specification
                .and_then(|specification| specification.unified_speech_settings.clone())
                .or_else(|| locale.shape("unifiedSpeechSettings")),
            audio_filler_settings: specification
                .and_then(|specification| specification.audio_filler_settings.clone())
                .or_else(|| locale.shape("audioFillerSettings")),
            speech_recognition_settings: specification
                .and_then(|specification| specification.speech_recognition_settings.clone())
                .or_else(|| locale.shape("speechRecognitionSettings")),
            generative_ai_settings: locale.shape("generativeAISettings"),
            speech_detection_sensitivity: Some(
                specification
                    .and_then(|specification| specification.speech_detection_sensitivity.clone())
                    .or_else(|| locale.text("speechDetectionSensitivity"))
                    .unwrap_or_else(|| DEFAULT_SPEECH_DETECTION_SENSITIVITY.to_string()),
            ),
            speaker_diarization_settings: specification
                .and_then(|specification| specification.speaker_diarization_settings.clone())
                .or_else(|| locale.shape("speakerDiarizationSettings")),
            bot_locale_status: BOT_LOCALE_STATUS_IMPORTING.to_string(),
            creation_date_time: now,
            last_updated_date_time: now,
            last_build_submitted_date_time: None,
            failure_reasons: Vec::new(),
            pending_failure_reasons: Vec::new(),
            pending_status: None,
        };
        // An imported locale has been saved but not built, which is where it settles once
        // the import completes.
        imported.schedule_status(BOT_LOCALE_STATUS_NOT_BUILT, IMPORT_SETTLES_AFTER);
        records.locales.push(imported);

        // The locale's CUSTOM VOCABULARY is part of the locale the archive defines, so an
        // archive carrying one leaves the phrases behind: the vocabulary becomes a record of
        // this control plane, importing from this call and `Ready` once the import completes,
        // which is what the custom-vocabulary reads then serve.
        if let Some(rows) = archive.locale_custom_vocabulary(locale) {
            let rows = rows.map_err(|refused| vec![refused.reason()])?;
            let mut items = Vec::new();
            self.extend_custom_vocabulary_items(&mut items, &rows, &locale_id)?;
            records.custom_vocabularies.push(CustomVocabulary::imported(
                bot_id,
                bot_version,
                &locale_id,
                items,
                now,
            ));
        }

        // The slot types come first, because the slots of the locale's intents reference
        // them: the archive's identifier for each is what a slot carries, and the minted
        // one is what the imported slot must carry.
        let archived_slot_types = archive.slot_types(locale);
        if archived_slot_types.len() > SLOT_TYPES_PER_LOCALE_QUOTA {
            return Err(vec![locale_quota_reason(
                SLOT_TYPES_PER_LOCALE_QUOTA,
                "slot types",
                &locale_id,
            )]);
        }
        let mut slot_type_ids: HashMap<String, String> = HashMap::new();
        for slot_type in archived_slot_types {
            let Some(slot_type_name) = slot_type.text("name") else {
                continue;
            };
            let slot_type_id = self.mint_slot_type_id();
            if let Some(archived_id) = slot_type.text("identifier") {
                slot_type_ids.insert(archived_id, slot_type_id.clone());
            }
            records.slot_types.push(SlotType {
                slot_type_id,
                slot_type_name,
                bot_id: bot_id.to_string(),
                bot_version: bot_version.to_string(),
                locale_id: locale_id.clone(),
                description: slot_type.text("description"),
                slot_type_values: slot_type.shape_list::<SlotTypeValue>("slotTypeValues"),
                value_selection_setting: slot_type.shape("valueSelectionSetting"),
                parent_slot_type_signature: slot_type.text("parentSlotTypeSignature"),
                external_source_setting: slot_type.shape("externalSourceSetting"),
                composite_slot_type_setting: slot_type.shape("compositeSlotTypeSetting"),
                creation_date_time: now,
                last_updated_date_time: now,
            });
        }

        let archived_intents = archive.intents(locale);
        if archived_intents.len() > INTENTS_PER_LOCALE_QUOTA {
            return Err(vec![locale_quota_reason(
                INTENTS_PER_LOCALE_QUOTA,
                "intents",
                &locale_id,
            )]);
        }
        for intent in archived_intents {
            let Some(intent_name) = intent.text("name") else {
                continue;
            };
            let intent_id = self.mint_intent_id();
            let archived_slots = archive.slots(&intent);
            if archived_slots.len() > SLOTS_PER_INTENT_QUOTA {
                return Err(vec![intent_quota_reason(
                    SLOTS_PER_INTENT_QUOTA,
                    &intent_name,
                )]);
            }
            let mut slot_ids: HashMap<String, String> = HashMap::new();
            for slot in archived_slots {
                let Some(slot_name) = slot.text("name") else {
                    continue;
                };
                let Some(mut value_elicitation_setting) =
                    slot.shape::<SlotValueElicitationSetting>("valueElicitationSetting")
                else {
                    return Err(vec![slot_without_elicitation_reason(&slot_name)]);
                };
                normalize_slot_value_elicitation_setting(&mut value_elicitation_setting);
                let slot_type_id = match slot.text("slotTypeId") {
                    Some(archived) => Some(self.imported_slot_type_reference(
                        &archived,
                        &slot_type_ids,
                        bot_id,
                        bot_version,
                        &locale_id,
                        &slot_name,
                    )?),
                    None => None,
                };
                let slot_id = self.mint_slot_id();
                if let Some(archived_id) = slot.text("identifier") {
                    slot_ids.insert(archived_id, slot_id.clone());
                }
                let mut sub_slot_setting = slot.shape("subSlotSetting");
                if let Some(setting) = sub_slot_setting.as_mut() {
                    normalize_sub_slot_setting(setting);
                }
                records.slots.push(Slot {
                    slot_id,
                    slot_name,
                    bot_id: bot_id.to_string(),
                    bot_version: bot_version.to_string(),
                    locale_id: locale_id.clone(),
                    intent_id: intent_id.clone(),
                    description: slot.text("description"),
                    slot_type_id,
                    value_elicitation_setting,
                    obfuscation_setting: slot.shape("obfuscationSetting"),
                    multiple_values_setting: slot.shape("multipleValuesSetting"),
                    sub_slot_setting,
                    creation_date_time: now,
                    last_updated_date_time: now,
                });
            }
            let mut intent_confirmation_setting = intent.shape("intentConfirmationSetting");
            if let Some(setting) = intent_confirmation_setting.as_mut() {
                normalize_intent_confirmation_setting(setting);
            }
            records.intents.push(Intent {
                intent_id,
                intent_name,
                bot_id: bot_id.to_string(),
                bot_version: bot_version.to_string(),
                locale_id: locale_id.clone(),
                intent_display_name: intent.text("intentDisplayName"),
                description: intent.text("description"),
                parent_intent_signature: intent.text("parentIntentSignature"),
                sample_utterances: intent.shape_list::<SampleUtterance>("sampleUtterances"),
                // The elicitation order of an intent's slots names those slots by id, so it
                // is rewritten onto the slots imported under this intent; an entry naming a
                // slot the archive does not carry orders nothing and is left out.
                slot_priorities: intent
                    .shape_list::<SlotPriority>("slotPriorities")
                    .map(|priorities| imported_slot_priorities(&priorities, &slot_ids)),
                dialog_code_hook: intent.shape("dialogCodeHook"),
                fulfillment_code_hook: intent.shape("fulfillmentCodeHook"),
                intent_confirmation_setting,
                intent_closing_setting: intent.shape("intentClosingSetting"),
                input_contexts: intent.shape_list("inputContexts"),
                output_contexts: intent.shape_list("outputContexts"),
                kendra_configuration: intent.shape("kendraConfiguration"),
                initial_response_setting: intent.shape("initialResponseSetting"),
                qn_a_intent_configuration: intent.shape("qnAIntentConfiguration"),
                q_in_connect_intent_configuration: intent.shape("qInConnectIntentConfiguration"),
                creation_date_time: now,
                last_updated_date_time: now,
            });
        }
        Ok(())
    }

    /// The slot type an imported slot elicits values for, as this control plane names it.
    ///
    /// A reference to a built-in slot type Amazon Lex supplies is no id of any bot and is
    /// kept as it stands; a reference to a custom slot type is the archive's id for one and
    /// becomes the id minted for the slot type imported beside it. A reference to a slot
    /// type the archive does not carry resolves only if the locale being imported into
    /// already holds it, and otherwise fails the import rather than leaving a slot pointing
    /// at nothing.
    fn imported_slot_type_reference(
        &self,
        archived: &str,
        slot_type_ids: &HashMap<String, String>,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
        slot_name: &str,
    ) -> Result<String, Vec<String>> {
        if is_built_in_slot_type(archived) {
            return Ok(archived.to_string());
        }
        if let Some(imported) = slot_type_ids.get(archived) {
            return Ok(imported.clone());
        }
        if self
            .slot_type(bot_id, bot_version, locale_id, archived)
            .is_some()
        {
            return Ok(archived.to_string());
        }
        Err(vec![unresolved_slot_type_reason(slot_name, archived)])
    }

    /// Store every record one import built, now that the whole archive has been read.
    fn store(&mut self, records: ImportedRecords) {
        for locale in records.locales {
            self.bot_locales.insert(
                bot_locale_key(&locale.bot_id, &locale.bot_version, &locale.locale_id),
                locale,
            );
        }
        for slot_type in records.slot_types {
            self.slot_types.insert(
                versioned_key(&slot_type.bot_version, &slot_type.slot_type_id),
                slot_type,
            );
        }
        for intent in records.intents {
            self.intents
                .insert(versioned_key(&intent.bot_version, &intent.intent_id), intent);
        }
        for slot in records.slots {
            self.slots
                .insert(versioned_key(&slot.bot_version, &slot.slot_id), slot);
        }
        for vocabulary in records.custom_vocabularies {
            self.custom_vocabularies.insert(
                bot_locale_key(
                    &vocabulary.bot_id,
                    &vocabulary.bot_version,
                    &vocabulary.locale_id,
                ),
                vocabulary,
            );
        }
    }
}

/// The elicitation order of an imported intent's slots: each entry of the archive's order
/// whose slot was imported, under the id minted for that slot, in the order the archive
/// states them.
fn imported_slot_priorities(
    priorities: &[SlotPriority],
    slot_ids: &HashMap<String, String>,
) -> Vec<SlotPriority> {
    priorities
        .iter()
        .filter_map(|priority| {
            Some(SlotPriority {
                priority: priority.priority,
                slot_id: slot_ids.get(&priority.slot_id)?.clone(),
            })
        })
        .collect()
}

/// Why an import under [`MERGE_STRATEGY_FAIL_ON_CONFLICT`] failed: the resource the archive
/// defines is already there under the name the import asked for, and that strategy does not
/// overwrite it.
fn name_conflict_reason(resource_label: &str, name: &str) -> String {
    format!(
        "{}. Use the {MERGE_STRATEGY_OVERWRITE} merge strategy to replace it, or import \
         under another name.",
        name_already_exists(resource_label, name)
    )
}

/// Why an import of a locale under that strategy failed, under the same contract as
/// [`name_conflict_reason`]: a bot version holds at most one locale per locale id.
fn locale_conflict_reason(locale_id: &str, bot_id: &str, bot_version: &str) -> String {
    format!(
        "A locale with the localeId {locale_id} already exists for bot {bot_id} version \
         {bot_version}. Use the {MERGE_STRATEGY_OVERWRITE} merge strategy to replace it."
    )
}

/// Why an import that would create a bot past the account's quota failed.
fn bots_quota_reason() -> String {
    format!(
        "You have reached the quota of {BOTS_PER_ACCOUNT_QUOTA} bots for this account; \
         delete a bot or request a quota increase."
    )
}

/// Why an import of a locale carrying more intents or slot types than one locale may hold
/// failed, naming the quota reached.
fn locale_quota_reason(quota: usize, resources: &str, locale_id: &str) -> String {
    format!(
        "The archive defines more than the quota of {quota} {resources} for locale \
         {locale_id}; request a quota increase."
    )
}

/// Why an import of an intent carrying more slots than one intent may hold failed, under
/// the same contract as [`locale_quota_reason`].
fn intent_quota_reason(quota: usize, intent_name: &str) -> String {
    format!(
        "The archive defines more than the quota of {quota} slots for intent \
         {intent_name}; request a quota increase."
    )
}

/// Why an import whose archive carries no definition of the locale it was asked for failed.
fn no_locale_in_archive_reason(locale_id: &str) -> String {
    format!(
        "The uploaded archive holds no definition of the locale {locale_id}. Upload an \
         archive exported for that locale and start the import again."
    )
}

/// Why an import naming a locale this service does not support failed, naming the locales it
/// does.
fn unsupported_locale_reason(locale_id: &str) -> String {
    format!(
        "The locale {locale_id} is not one of the supported locales [{}].",
        supported_locale_ids().join(", ")
    )
}

/// Why an import whose archive carries a slot without the elicitation setting every slot
/// has failed.
fn slot_without_elicitation_reason(slot_name: &str) -> String {
    format!(
        "The definition of slot {slot_name} in the uploaded archive states no \
         valueElicitationSetting."
    )
}

/// Why an import whose archive references a slot type nothing resolves failed, naming the
/// slot that references it and the reference it carries.
fn unresolved_slot_type_reason(slot_name: &str, slot_type_id: &str) -> String {
    format!(
        "Slot {slot_name} in the uploaded archive references the slot type \
         {slot_type_id}, which the archive does not define and the locale does not hold."
    )
}
