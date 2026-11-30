// SPDX-License-Identifier: CC0-1.0

//! The intent definition a domain holds for one intent domain: the Predictive Intent
//! configurations `PutIntentDefinition` persisted, the ARN it minted, the catalog of intent
//! types a definition can configure, and the sentences every operation addressing one words
//! its refusals with.
//!
//! An intent definition is a resource OF its Customer Profiles domain, identified by the
//! (`DomainName`, `IntentDomain`) pair — the two `@httpLabel`s of every intent-definition
//! operation (`smithy_query(query="operation", operation="PutIntentDefinition")`) — so the
//! records live on [`super::Domain`] and are dropped with it. `IntentDomain` is an enum,
//! so a domain holds at most one definition per value the model declares, which is what
//! bounds the map without a guard of its own.
//!
//! `PutIntentDefinition` is the only writer: "Each request replaces the full set of intent
//! configurations, so include every intent type that you want to keep", which is why the
//! stored configurations are the LAST request's list rather than a merge, and why the
//! record keeps `CreatedAt` from the first write while every write moves `LastUpdatedAt`.
//!
//! WHAT THE CATALOG'S PROSE IS. [`INTENT_TYPE_CATALOG`] below carries one `Description` per
//! published intent type, because `IntentTypeInfo$Description` is `@required` and the
//! catalog cannot be served without one. Each sentence is this emulator's paraphrase of what
//! the MODEL documents that type's intent to report, not AWS's own catalog text, which is
//! not in the model and has not been recorded here: a recording of `ListIntentTypes` is what
//! would correct them. The type SET is the model's own (the `IntentType` enum), so a type
//! this catalog publishes is always one a definition can configure.

use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

use crate::ops::types::{IntentConfig, IntentTypeGroup, IntentTypeInfo};

/// The `IntentDomain` every published intent type belongs to — the model declares exactly
/// one value for that enum (`smithy_query(query="shape", shape="IntentDomain")`), and
/// `PutIntentDefinition$IntentDomain` documents it as "The only supported value is
/// DEFAULT".
pub const INTENT_DOMAIN_DEFAULT: &str = "DEFAULT";

/// The `IntentType` whose intent is a price-sensitivity classification.
///
/// The four constants below are the values the `IntentType` enum declares
/// (`smithy_query(query="shape", shape="IntentType")`), named so the configuration union's
/// variants, the catalog and a stored definition's enabled set all spell one of them
/// exactly once.
pub const INTENT_TYPE_PRICE_SENSITIVITY: &str = "PRICE_SENSITIVITY";

/// The `IntentType` whose intent summarises the profile's recent web session.
pub const INTENT_TYPE_WEB_SESSION_SUMMARY: &str = "WEB_SESSION_SUMMARY";

/// The `IntentType` whose intent is an upgrade/upsell propensity classification.
pub const INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY: &str = "UPGRADE_UPSELL_PROPENSITY";

/// The `IntentType` whose intent summarises the profile's most recent search.
pub const INTENT_TYPE_LAST_SEARCH_INTENT: &str = "LAST_SEARCH_INTENT";

/// One stored intent definition: the configurations `PutIntentDefinition` persisted, the
/// ARN minted for it, the tags its creating request carried, and the instants it was
/// created and last written.
#[derive(Debug, Clone)]
pub struct StoredIntentDefinition {
    /// `IntentDomain`, as stored (also this record's key in
    /// [`super::Domain::intent_definitions`]).
    pub intent_domain: String,
    /// `IntentDefinitionArn`: minted once, when the definition was first written, so a
    /// later put reports the ARN the definition already had.
    pub arn: String,
    /// `Intents`, as stored: the WHOLE configuration list the last write carried, in the
    /// order it carried it — "Each request replaces the full set of intent
    /// configurations".
    pub intents: Vec<IntentConfig>,
    /// `Tags`, as stored. Only the creating write can carry them ("You can specify tags
    /// only when you create the intent definition"), so a later put leaves them as they
    /// are and `TagResource`/`UntagResource` are what change them.
    pub tags: Option<HashMap<String, String>>,
    /// `CreatedAt`: generated once, when the definition was first written, and never
    /// recomputed.
    pub created_at: SystemTime,
    /// `LastUpdatedAt`: the instant of the last write of this definition.
    pub last_updated_at: SystemTime,
}

impl StoredIntentDefinition {
    /// `Tags` as an intent-definition projection reports it: the tag map this definition
    /// carries, PRESENT and empty for a definition that carries none, exactly as
    /// [`super::Domain::reported_tags`] reports a domain's and
    /// [`super::StoredSegmentDefinition::reported_tags`] a segment definition's.
    pub fn reported_tags(&self) -> Option<HashMap<String, String>> {
        Some(self.tags.clone().unwrap_or_default())
    }

    /// The intent types this definition ENABLES: the type of every stored configuration
    /// whose `Enabled` is set, which is what "Intent types that aren't enabled in the
    /// intent definition" is measured against.
    pub fn enabled_intent_types(&self) -> BTreeSet<String> {
        self.intents
            .iter()
            .filter(|config| intent_config_enabled(config))
            .map(|config| intent_type_of(config).to_string())
            .collect()
    }
}

/// The `IntentType` one configuration configures: each member of the `IntentConfig` union
/// is documented as "The configuration of the `<INTENT_TYPE>` intent type"
/// (`smithy_query(query="shape", shape="IntentConfig")`), so the union's variant IS the
/// type, and this is the one mapping between them.
pub fn intent_type_of(config: &IntentConfig) -> &'static str {
    match config {
        IntentConfig::PriceSensitivityConfig(_) => INTENT_TYPE_PRICE_SENSITIVITY,
        IntentConfig::WebSessionSummaryConfig(_) => INTENT_TYPE_WEB_SESSION_SUMMARY,
        IntentConfig::UpgradeUpsellPropensityConfig(_) => INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY,
        IntentConfig::LastSearchIntentConfig(_) => INTENT_TYPE_LAST_SEARCH_INTENT,
    }
}

/// Whether one configuration turns its intent type ON: every member of the union carries
/// the same single `@required` member, "Whether the intent type is enabled".
pub fn intent_config_enabled(config: &IntentConfig) -> bool {
    match config {
        IntentConfig::PriceSensitivityConfig(configured) => configured.enabled,
        IntentConfig::WebSessionSummaryConfig(configured) => configured.enabled,
        IntentConfig::UpgradeUpsellPropensityConfig(configured) => configured.enabled,
        IntentConfig::LastSearchIntentConfig(configured) => configured.enabled,
    }
}

/// The intent type a request's `Intents` list configures twice, or `None` for a list that
/// configures each type at most once.
///
/// `PutIntentDefinition$Intents` documents the rule — "Each entry configures one intent
/// type, and each intent type can appear at most once" — and the modelled `@length` on the
/// list (1..20) does not express it, so it is checked here. The type reported is the one
/// whose SECOND entry was found, in the order the request listed them, so the sentence
/// names the same type however many are repeated.
pub fn duplicate_intent_type(intents: &[IntentConfig]) -> Option<&'static str> {
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    intents
        .iter()
        .map(intent_type_of)
        .find(|intent_type| !seen.insert(intent_type))
}

/// The published Predictive Intent types, grouped by the intent domain they belong to —
/// what `ListIntentTypes` reports ("the Predictive Intent types that you can enable in an
/// intent definition, grouped by intent domain").
///
/// Keyed by `IntentDomain` and ordered by it, so one page of the listing resumes where the
/// previous page stopped.
pub fn intent_type_catalog() -> Vec<(String, IntentTypeGroup)> {
    vec![(
        INTENT_DOMAIN_DEFAULT.to_string(),
        IntentTypeGroup {
            intent_domain: INTENT_DOMAIN_DEFAULT.to_string(),
            types: INTENT_TYPE_CATALOG
                .iter()
                .map(|(intent_type, description)| IntentTypeInfo {
                    intent_type: intent_type.to_string(),
                    description: description.to_string(),
                })
                .collect(),
        },
    )]
}

/// Each published intent type and the `Description` the catalog reports for it — "A
/// description of the intent type".
///
/// The types are the values of the `IntentType` enum
/// (`smithy_query(query="shape", shape="IntentType")`). Each description is this emulator's
/// PARAPHRASE of what the model documents that type's intent to report, and not AWS's own
/// catalog text, which the model does not carry: `IntentResult$Summary` is "A natural
/// language summary of the intent. This is returned for the WEB_SESSION_SUMMARY and
/// LAST_SEARCH_INTENT intent types" and `IntentResult$Value` is "The classification of the
/// intent, such as HIGH or LOW. This is returned for the PRICE_SENSITIVITY and
/// UPGRADE_UPSELL_PROPENSITY intent types"
/// (`smithy_query(query="shape", shape="IntentResult")`). A recorded `ListIntentTypes`
/// response is what would replace these sentences with the service's own.
const INTENT_TYPE_CATALOG: &[(&str, &str)] = &[
    (
        INTENT_TYPE_PRICE_SENSITIVITY,
        "A classification of how sensitive to price the profile is, such as HIGH or LOW.",
    ),
    (
        INTENT_TYPE_WEB_SESSION_SUMMARY,
        "A natural language summary of the profile's recent web session activity.",
    ),
    (
        INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY,
        "A classification of how likely the profile is to upgrade or to accept an upsell, \
         such as HIGH or LOW.",
    ),
    (
        INTENT_TYPE_LAST_SEARCH_INTENT,
        "A natural language summary of the intent behind the profile's most recent search.",
    ),
];

/// One intent definition's `IntentDefinitionArn`: this service's ARN namespace, the region
/// the definition was created in, and the domain-scoped resource path the definition is
/// addressed by — the same path its operations are bound to
/// (`/domains/{DomainName}/intents/{IntentDomain}`).
pub fn intent_definition_arn(region: &str, domain_name: &str, intent_domain: &str) -> String {
    ::engine::emulator_arn(
        super::ARN_SERVICE,
        region,
        &format!("domains/{domain_name}/intents/{intent_domain}"),
    )
}

/// The `ResourceNotFoundException` message for an intent definition a domain does not hold,
/// as the service words that refusal: the resource kind as the API spells it and "is not
/// found", whose only variable part is the `IntentDomain` the request's URI label carried.
/// The Customer Profiles domain is the one the request addressed, so it is not restated —
/// the form [`super::segment_definition_not_found`] and
/// [`super::recommender_schema_not_found`] take for the other resources addressed under a
/// domain by a second label. Shared by every operation addressing one definition, so the
/// same absence reads the same whichever of them was called.
pub fn intent_definition_not_found(intent_domain: &str) -> String {
    format!("IntentDefinition {intent_domain} is not found")
}

/// The `BadRequestException` message for a write whose `Intents` list configures one intent
/// type twice: the rule `PutIntentDefinition$Intents` documents ("each intent type can
/// appear at most once"), with the type the list repeated as its only variable part.
pub fn intent_type_configured_twice(intent_type: &str) -> String {
    format!("Each intent type can appear at most once. Intent type {intent_type} appears more than once")
}

/// The `BadRequestException` message for a write whose `Intents` list enables nothing: the
/// rule `PutIntentDefinition$Intents` documents ("At least one intent type must be
/// enabled"), which interpolates nothing — every configuration the request carried is
/// disabled, so there is no one type to name.
pub const INTENT_DEFINITION_NEEDS_AN_ENABLED_TYPE: &str =
    "At least one intent type must be enabled";

/// The `BadRequestException` message for a write that carries tags for a definition that
/// already exists: the rule `PutIntentDefinition$Tags` documents ("You can specify tags
/// only when you create the intent definition. If you specify tags when you update an
/// existing intent definition, the operation returns a BadRequestException"), which names
/// the operations that change the tags of a stored definition instead.
pub const INTENT_DEFINITION_TAGS_ON_UPDATE: &str = "You can specify tags only when you create \
     the intent definition. To add or remove tags on an existing intent definition, use \
     TagResource or UntagResource";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        LastSearchIntentConfig, PriceSensitivityConfig, UpgradeUpsellPropensityConfig,
        WebSessionSummaryConfig,
    };

    /// One row of the tables below: the case's name, the (intent type, enabled) pairs the
    /// definition under test configures, and what that row expects.
    type Case<Expected> = (&'static str, Vec<(&'static str, bool)>, Expected);

    /// One configuration of each kind, enabled or not, so a case names the variant rather
    /// than spelling it.
    fn config(intent_type: &str, enabled: bool) -> IntentConfig {
        match intent_type {
            INTENT_TYPE_PRICE_SENSITIVITY => {
                IntentConfig::PriceSensitivityConfig(PriceSensitivityConfig { enabled })
            }
            INTENT_TYPE_WEB_SESSION_SUMMARY => {
                IntentConfig::WebSessionSummaryConfig(WebSessionSummaryConfig { enabled })
            }
            INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY => {
                IntentConfig::UpgradeUpsellPropensityConfig(UpgradeUpsellPropensityConfig {
                    enabled,
                })
            }
            INTENT_TYPE_LAST_SEARCH_INTENT => {
                IntentConfig::LastSearchIntentConfig(LastSearchIntentConfig { enabled })
            }
            other => panic!("case {other:?}: not a published intent type"),
        }
    }

    /// RULE: every published intent type has exactly one configuration variant and one
    /// catalog entry, so the catalog reports each type once with a description inside the
    /// bounds `IntentTypeInfo$Description` declares.
    #[test]
    fn the_catalog_reports_every_published_intent_type_once() {
        // The values the model's `IntentType` enum declares, as the generated module
        // renders them.
        let published = crate::ops::types::INTENT_TYPE_VALUES;

        let catalog = intent_type_catalog();
        assert_eq!(
            catalog.len(),
            1,
            "case \"the groups\": expected one group per IntentDomain value, got {:?}",
            catalog.len()
        );
        let (cursor, group) = &catalog[0];
        assert_eq!(
            (cursor.as_str(), group.intent_domain.as_str()),
            (INTENT_DOMAIN_DEFAULT, INTENT_DOMAIN_DEFAULT),
            "case \"the group's domain\": expected the one published intent domain, got \
             {cursor:?} {:?}",
            group.intent_domain
        );

        let mut listed: Vec<&str> = group
            .types
            .iter()
            .map(|info| info.intent_type.as_str())
            .collect();
        listed.sort_unstable();
        let mut expected: Vec<&str> = published.to_vec();
        expected.sort_unstable();
        assert_eq!(
            listed, expected,
            "case \"the listed types\": expected every published intent type exactly once, \
             got {listed:?}"
        );

        for info in &group.types {
            // `IntentTypeInfo$Description` is `@required` with `@length(1..1000)`.
            assert!(
                (1..=1000).contains(&info.description.chars().count()),
                "case {:?}: expected a description inside the declared length, got {:?}",
                info.intent_type,
                info.description
            );
        }
        // Each type is described in its own words, so no type is published carrying
        // another's description.
        let descriptions: BTreeSet<&str> = group
            .types
            .iter()
            .map(|info| info.description.as_str())
            .collect();
        assert_eq!(
            descriptions.len(),
            group.types.len(),
            "case \"the descriptions\": expected one distinct description per type, got {:?}",
            group
                .types
                .iter()
                .map(|info| (info.intent_type.as_str(), info.description.as_str()))
                .collect::<Vec<_>>()
        );
    }

    /// RULE: a configuration's variant is its intent type and its `Enabled` member is
    /// whether that type is on, so a definition's enabled set is exactly the types its
    /// enabled configurations name.
    #[test]
    fn a_definitions_enabled_set_is_the_types_its_enabled_configurations_name() {
        let rows: Vec<Case<Vec<&'static str>>> = vec![
            ("every type enabled", vec![
                (INTENT_TYPE_PRICE_SENSITIVITY, true),
                (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, true),
                (INTENT_TYPE_LAST_SEARCH_INTENT, true),
            ], vec![
                INTENT_TYPE_LAST_SEARCH_INTENT,
                INTENT_TYPE_PRICE_SENSITIVITY,
                INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY,
                INTENT_TYPE_WEB_SESSION_SUMMARY,
            ]),
            ("one enabled beside a disabled one", vec![
                (INTENT_TYPE_LAST_SEARCH_INTENT, false),
                (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
            ], vec![INTENT_TYPE_WEB_SESSION_SUMMARY]),
            ("every type disabled", vec![
                (INTENT_TYPE_PRICE_SENSITIVITY, false),
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, false),
            ], vec![]),
        ];

        for (case, configured, expected) in rows {
            let stored = StoredIntentDefinition {
                intent_domain: INTENT_DOMAIN_DEFAULT.to_string(),
                arn: intent_definition_arn("us-east-1", "d", INTENT_DOMAIN_DEFAULT),
                intents: configured
                    .iter()
                    .map(|(intent_type, enabled)| config(intent_type, *enabled))
                    .collect(),
                tags: None,
                created_at: SystemTime::UNIX_EPOCH,
                last_updated_at: SystemTime::UNIX_EPOCH,
            };
            let enabled: Vec<String> = stored.enabled_intent_types().into_iter().collect();
            assert_eq!(
                enabled, expected,
                "case {case:?}: expected the enabled types {expected:?}, got {enabled:?}"
            );
        }
    }

    /// RULE: a list that configures one intent type twice names that type, whichever
    /// position the repeat is in and whether or not the two entries agree; a list that
    /// configures each type at most once names none.
    #[test]
    fn a_repeated_intent_type_is_reported_and_a_unique_list_is_not() {
        let repeated: Vec<Case<&'static str>> = vec![
            ("the same configuration twice", vec![
                (INTENT_TYPE_PRICE_SENSITIVITY, true),
                (INTENT_TYPE_PRICE_SENSITIVITY, true),
            ], INTENT_TYPE_PRICE_SENSITIVITY),
            ("two entries that disagree", vec![
                (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
                (INTENT_TYPE_WEB_SESSION_SUMMARY, false),
            ], INTENT_TYPE_WEB_SESSION_SUMMARY),
            ("a repeat separated by another type", vec![
                (INTENT_TYPE_LAST_SEARCH_INTENT, true),
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, true),
                (INTENT_TYPE_LAST_SEARCH_INTENT, false),
            ], INTENT_TYPE_LAST_SEARCH_INTENT),
        ];
        for (case, configured, expected) in repeated {
            let intents: Vec<IntentConfig> = configured
                .iter()
                .map(|(intent_type, enabled)| config(intent_type, *enabled))
                .collect();
            assert_eq!(
                duplicate_intent_type(&intents),
                Some(expected),
                "case {case:?}: expected {expected:?} reported as the repeat, got {:?}",
                duplicate_intent_type(&intents)
            );
        }

        for (case, configured) in [
            ("one type", vec![(INTENT_TYPE_PRICE_SENSITIVITY, true)]),
            ("every type once", vec![
                (INTENT_TYPE_PRICE_SENSITIVITY, true),
                (INTENT_TYPE_WEB_SESSION_SUMMARY, false),
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, true),
                (INTENT_TYPE_LAST_SEARCH_INTENT, false),
            ]),
        ] {
            let intents: Vec<IntentConfig> = configured
                .iter()
                .map(|(intent_type, enabled)| config(intent_type, *enabled))
                .collect();
            assert_eq!(
                duplicate_intent_type(&intents),
                None,
                "case {case:?}: expected no repeat, got {:?}",
                duplicate_intent_type(&intents)
            );
        }
    }
}
