// SPDX-License-Identifier: CC0-1.0

//! What one BUILD of a bot locale produced, and what a runtime turn is served
//! against.
//!
//! `BuildBotLocale` "builds a bot, its intents, and its slot types for a
//! specific locale", and until it has run the authoring records of a locale are
//! a draft nothing serves: a locale is usable only once it is
//! [`BOT_LOCALE_STATUS_BUILT`], the status AWS documents as the one where "the
//! bot is ready for use and can be tested using any utterance". So what a build
//! leaves behind is a RECORD OF ITS OWN — the locale's settings, its intents,
//! their slots and the slot types those slots resolve against, as all of them
//! stood when the build was submitted — and a later `CreateIntent`,
//! `UpdateIntent`, `CreateSlot` or `UpdateBotLocale` writes the authoring
//! records without touching it. Another build captures the locale again, which
//! is what makes an authoring change servable.
//!
//! Held beside the locale records rather than inside them, because it is not
//! the locale: one `BotLocale` is the authoring record a client reads back with
//! `DescribeBotLocale`, and this is the artifact of its last build, keyed by the
//! same [`bot_locale_key`].
//!
//! A bot VERSION is an immutable snapshot of the locale it was taken from
//! ([`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::snapshot_locale`]),
//! so the artifact is copied with it: the version serves exactly what the
//! version it was taken from served.

use super::*;

/// One bot locale as its last build captured it: everything a conversation turn
/// is interpreted against, cloned out of the authoring records at that instant.
///
/// The intents, slots and slot types are the control plane's own records, so a
/// reader of a built locale reads the same shapes `DescribeIntent`,
/// `DescribeSlot` and `DescribeSlotType` answer with — there is no second
/// description of a bot anywhere.
#[derive(Debug, Clone, Default)]
pub struct BuiltBotLocale {
    /// The locale's `nluIntentConfidenceThreshold` at build time.
    pub nlu_intent_confidence_threshold: f64,
    /// The locale's `voiceSettings` at build time, or `None` for a locale built
    /// with none.
    pub voice_settings: Option<VoiceSettings>,
    /// The intents the locale declared, each with the id it carries in the
    /// authoring records.
    pub intents: Vec<Intent>,
    /// The slots those intents declared, each naming its intent by id.
    pub slots: Vec<Slot>,
    /// The custom slot types the locale declared, each naming itself by id.
    pub slot_types: Vec<SlotType>,
}

impl BuiltBotLocale {
    /// The slots of one intent of this build, by the `intentId` the intent
    /// carries — the same scoping [`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::slots_in_intent`]
    /// applies to the authoring records.
    pub fn slots_in_intent<'a>(&'a self, intent_id: &'a str) -> impl Iterator<Item = &'a Slot> + 'a {
        self.slots.iter().filter(move |slot| slot.intent_id == intent_id)
    }

    /// The custom slot type of this build the id names, or `None` for an id the
    /// build captured no slot type under.
    pub fn slot_type(&self, slot_type_id: &str) -> Option<&SlotType> {
        self.slot_types
            .iter()
            .find(|slot_type| slot_type.slot_type_id == slot_type_id)
    }
}

impl ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State {
    /// Capture the locale the triple names as the artifact of the build being
    /// submitted for it, replacing the artifact of its previous build.
    ///
    /// Called by the operation that SUBMITS a build, so what becomes servable
    /// once that build settles is the locale as it stood when the build was
    /// asked for, and an authoring change made after it reaches nothing until
    /// the next build.
    pub fn capture_built_locale(&mut self, bot_id: &str, bot_version: &str, locale_id: &str) {
        let Some(built) = self.locale_as_authored(bot_id, bot_version, locale_id) else {
            return;
        };
        self.built_bot_locales
            .insert(bot_locale_key(bot_id, bot_version, locale_id), built);
    }

    /// The build artifact the triple names: what the locale's last build
    /// captured.
    ///
    /// A locale record this store holds no artifact for — one written into the
    /// store directly rather than through a build of this API — is answered as
    /// its authoring records stand, so such a locale is servable at all; a
    /// locale the store holds neither for is answered `None`.
    pub fn built_bot_locale(
        &self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
    ) -> Option<BuiltBotLocale> {
        self.built_bot_locales
            .get(&bot_locale_key(bot_id, bot_version, locale_id))
            .cloned()
            .or_else(|| self.locale_as_authored(bot_id, bot_version, locale_id))
    }

    /// Copy one locale's build artifact onto another version of the same bot,
    /// the way creating a version copies the locale itself.
    pub fn copy_built_locale(
        &mut self,
        bot_id: &str,
        source_version: &str,
        target_version: &str,
        locale_id: &str,
    ) {
        let Some(built) = self
            .built_bot_locales
            .get(&bot_locale_key(bot_id, source_version, locale_id))
            .cloned()
        else {
            return;
        };
        self.built_bot_locales
            .insert(bot_locale_key(bot_id, target_version, locale_id), built);
    }

    /// Drop the build artifacts of `bot_id`, or of one locale of it — a build
    /// cannot outlive the locale it built.
    pub fn remove_built_locale(
        &mut self,
        bot_id: &str,
        bot_version: Option<&str>,
        locale_id: Option<&str>,
    ) {
        self.built_bot_locales.retain(|(bot, version, locale), _| {
            bot != bot_id
                || bot_version.is_some_and(|named| named != version)
                || locale_id.is_some_and(|named| named != locale)
        });
    }

    /// The locale the triple names as its AUTHORING records stand: the shape a
    /// build captures.
    fn locale_as_authored(
        &self,
        bot_id: &str,
        bot_version: &str,
        locale_id: &str,
    ) -> Option<BuiltBotLocale> {
        let locale = self
            .bot_locales
            .get(&bot_locale_key(bot_id, bot_version, locale_id))?;
        Some(BuiltBotLocale {
            nlu_intent_confidence_threshold: locale.nlu_intent_confidence_threshold,
            voice_settings: locale.voice_settings.clone(),
            intents: self
                .intents_in_locale(bot_id, bot_version, locale_id)
                .cloned()
                .collect(),
            slots: self
                .slots
                .values()
                .filter(|slot| slot.is_in_locale(bot_id, bot_version, locale_id))
                .cloned()
                .collect(),
            slot_types: self
                .slot_types_in_locale(bot_id, bot_version, locale_id)
                .cloned()
                .collect(),
        })
    }
}
