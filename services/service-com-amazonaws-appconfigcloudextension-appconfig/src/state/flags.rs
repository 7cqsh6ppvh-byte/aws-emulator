// SPDX-License-Identifier: CC0-1.0

//! A cached feature flag, the variant rules the request context is evaluated against,
//! and what the pair of them resolves to.
//!
//! `GetFlag` is documented as "Returns one flag of a feature flag configuration profile
//! from the Extension's local cache. For a profile with variants, the flag's rules are
//! evaluated locally against the request context", and `GetFlagRequest$context` as "The
//! request context that the flag's variant rules are evaluated against". So a flag is
//! stored as its own default answer plus an ORDERED list of variants, each carrying the
//! rule that selects it; [`CachedFlag::resolve`] is that evaluation, and it is the only
//! place a flag's answer is computed — `GetConfiguration` renders its document from the
//! same function, with an empty context.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::ops::types::FlagAttributeValue;

/// A flag of a cached feature flag configuration profile.
///
/// The flag's own `enabled` and `attributes` are what it answers with when no variant
/// rule matches the request context, which is what "the flags rendered as JSON without
/// request context" is rendered from.
#[derive(Debug, Clone)]
pub struct CachedFlag {
    /// The flag's key, which `GetFlag`'s `flag` member names. Matches `FlagKey`'s
    /// modelled pattern `^[a-z][a-zA-Z\d_-]{0,63}$` for a flag a client can reach.
    key: String,
    /// Whether the flag is enabled when no variant matched.
    enabled: bool,
    /// The flag's attribute values when no variant matched, by attribute key. Sorted,
    /// so the rendered document's keys do not depend on insertion order.
    attributes: BTreeMap<String, FlagAttributeValue>,
    /// The flag's variants, evaluated IN ORDER against the request context: the first
    /// whose rule matches is the one served.
    variants: Vec<CachedVariant>,
}

impl CachedFlag {
    /// A flag that is off, carries no attribute values and has no variants.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            enabled: false,
            attributes: BTreeMap::new(),
            variants: Vec::new(),
        }
    }

    /// Set whether the flag is enabled when no variant matched.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Add one attribute value the flag carries when no variant matched.
    #[must_use]
    pub fn with_attribute(mut self, key: impl Into<String>, value: FlagAttributeValue) -> Self {
        self.attributes.insert(key.into(), value);
        self
    }

    /// Append one variant. Variants are evaluated in the order they were added.
    #[must_use]
    pub fn with_variant(mut self, variant: CachedVariant) -> Self {
        self.variants.push(variant);
        self
    }

    /// The flag's key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// What this flag answers for `context`.
    ///
    /// The first variant whose rule matches the context is served, and its name is the
    /// `variant` the response reports; a flag no variant matched is served its own
    /// values with no variant named, which is what a flag that HAS no variants always
    /// answers ("`variant` … absent when the flag has no variants").
    ///
    /// A flag that is OFF carries no attribute values, however it was authored: the
    /// values configure behaviour a disabled flag does not have, which is also how
    /// AppConfig itself resolves a feature flag document for a consumer.
    pub fn resolve(&self, context: &HashMap<String, String>) -> ResolvedFlag {
        for variant in &self.variants {
            if variant.rule.matches(context) {
                return ResolvedFlag {
                    enabled: variant.enabled,
                    variant: Some(variant.name.clone()),
                    attributes: attributes_in_force(variant.enabled, &variant.attributes),
                };
            }
        }
        ResolvedFlag {
            enabled: self.enabled,
            variant: None,
            attributes: attributes_in_force(self.enabled, &self.attributes),
        }
    }
}

/// The attribute values a flag serves: its own when it is on, and none when it is off,
/// with every key the model does not serve left out ([`is_served_attribute_key`]).
///
/// Both reads take their attribute values from here, so neither can serve a key the
/// other drops.
fn attributes_in_force(
    enabled: bool,
    attributes: &BTreeMap<String, FlagAttributeValue>,
) -> BTreeMap<String, FlagAttributeValue> {
    if !enabled {
        return BTreeMap::new();
    }
    attributes
        .iter()
        .filter(|(key, _)| is_served_attribute_key(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// The pattern `FlagAttributeKey` declares, which [`is_served_attribute_key`] is the
/// check for: a leading lowercase ASCII letter followed by at most 63 more ASCII
/// letters, digits, hyphens or underscores.
pub const FLAG_ATTRIBUTE_KEY_PATTERN: &str = r"^[a-z][a-zA-Z\d_-]{0,63}$";

/// The longest attribute key [`FLAG_ATTRIBUTE_KEY_PATTERN`] allows: one leading letter
/// plus at most 63 more characters.
const MAX_ATTRIBUTE_KEY_LENGTH: usize = 64;

/// Whether `key` is an attribute key a read serves.
///
/// `FlagAttributes` is a map keyed by `FlagAttributeKey`
/// ([`FLAG_ATTRIBUTE_KEY_PATTERN`]), and the map's own documentation states what becomes
/// of anything else: "Attributes whose keys don't match FlagAttributeKey are left out".
fn is_served_attribute_key(key: &str) -> bool {
    if key.len() > MAX_ATTRIBUTE_KEY_LENGTH {
        return false;
    }
    let mut characters = key.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && characters.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// One variant of a flag: the rule that selects it, and the values it serves when it is
/// selected.
#[derive(Debug, Clone)]
pub struct CachedVariant {
    /// The variant's name, reported as `GetFlag`'s `variant`.
    name: String,
    /// The rule the request context is matched against.
    rule: VariantRule,
    /// Whether the flag is enabled for this variant.
    enabled: bool,
    /// The attribute values this variant serves, by attribute key.
    attributes: BTreeMap<String, FlagAttributeValue>,
}

impl CachedVariant {
    /// A variant named `name`, selected by `rule`, that serves the flag as off with no
    /// attribute values.
    pub fn new(name: impl Into<String>, rule: VariantRule) -> Self {
        Self {
            name: name.into(),
            rule,
            enabled: false,
            attributes: BTreeMap::new(),
        }
    }

    /// Set whether the flag is enabled for this variant.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Add one attribute value this variant serves.
    #[must_use]
    pub fn with_attribute(mut self, key: impl Into<String>, value: FlagAttributeValue) -> Self {
        self.attributes.insert(key.into(), value);
        self
    }

    /// The variant's name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A rule a variant is selected by, matched against the request context.
///
/// The context is a map of string keys to string values
/// (`RequestContext`: "Request context values that variant rules read, by context key"),
/// so a rule reads keys out of it and compares values; the composite forms are how a
/// variant depends on more than one key at once.
#[derive(Debug, Clone)]
pub enum VariantRule {
    /// Matches every context, including the empty one: the DEFAULT variant of a flag,
    /// which carries no rule of its own and is therefore the last variant evaluated.
    Always,
    /// The context holds `key` with exactly `value`.
    Equals { key: String, value: String },
    /// The context holds `key` with one of `values`.
    OneOf { key: String, values: Vec<String> },
    /// The context holds `key` at all, whatever its value.
    Exists { key: String },
    /// Every nested rule matches. An empty list matches every context.
    All(Vec<VariantRule>),
    /// At least one nested rule matches. An empty list matches no context.
    Any(Vec<VariantRule>),
    /// The nested rule does not match — including because the key it reads is absent.
    Not(Box<VariantRule>),
}

impl VariantRule {
    /// The rule "`key` is exactly `value`".
    pub fn equals(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Equals {
            key: key.into(),
            value: value.into(),
        }
    }

    /// The rule "`key` is one of `values`".
    pub fn one_of<V: Into<String>>(
        key: impl Into<String>,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        Self::OneOf {
            key: key.into(),
            values: values.into_iter().map(Into::into).collect(),
        }
    }

    /// The rule "`key` is present".
    pub fn exists(key: impl Into<String>) -> Self {
        Self::Exists { key: key.into() }
    }

    /// The rule "`rule` does not match".
    pub fn negate(rule: Self) -> Self {
        Self::Not(Box::new(rule))
    }

    /// Whether `context` satisfies this rule.
    ///
    /// Nesting of the COMPOSITE forms is bounded by [`MAX_RULE_DEPTH`], so no rule tree
    /// can drive this walk into the stack. The bound is fail-closed in every form,
    /// negation included: a composite nested deeper than the bound is not evaluated and
    /// answers that it does not match, rather than handing a sentinel to `Not` to invert
    /// — so an over-deep rule selects no variant, as this documentation says it does.
    pub fn matches(&self, context: &HashMap<String, String>) -> bool {
        self.matches_within(context, MAX_RULE_DEPTH)
    }

    /// [`VariantRule::matches`] with `budget` levels of composite nesting left to spend.
    ///
    /// The forms that read the context are leaves and spend nothing; each composite spends
    /// one level and answers `false` outright once there is none left.
    fn matches_within(&self, context: &HashMap<String, String>, budget: usize) -> bool {
        match self {
            Self::Always => true,
            Self::Equals { key, value } => context.get(key).is_some_and(|held| held == value),
            Self::OneOf { key, values } => context
                .get(key)
                .is_some_and(|held| values.iter().any(|value| value == held)),
            Self::Exists { key } => context.contains_key(key),
            Self::All(rules) => {
                budget > 0
                    && rules
                        .iter()
                        .all(|rule| rule.matches_within(context, budget - 1))
            }
            Self::Any(rules) => {
                budget > 0
                    && rules
                        .iter()
                        .any(|rule| rule.matches_within(context, budget - 1))
            }
            Self::Not(rule) => budget > 0 && !rule.matches_within(context, budget - 1),
        }
    }
}

/// The deepest nesting of COMPOSITE rules (`All`, `Any`, `Not`) an evaluation walks; see
/// [`VariantRule::matches`].
pub const MAX_RULE_DEPTH: usize = 32;

/// What a flag resolved to for one request context.
#[derive(Debug, Clone)]
pub struct ResolvedFlag {
    /// Whether the flag is enabled, reported as `GetFlag`'s `enabled`.
    pub enabled: bool,
    /// The variant the context matched, reported as `GetFlag`'s `variant` — `None` when
    /// no variant matched, which includes a flag that has none.
    pub variant: Option<String>,
    /// The attribute values in force, reported as `GetFlag`'s `attributes`.
    pub attributes: BTreeMap<String, FlagAttributeValue>,
}

impl ResolvedFlag {
    /// The attribute values as the response carries them: absent rather than empty when
    /// the flag has none ("`attributes` … absent when the flag has none").
    pub fn wire_attributes(&self) -> Option<HashMap<String, FlagAttributeValue>> {
        if self.attributes.is_empty() {
            return None;
        }
        Some(
            self.attributes
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }

    /// This flag's entry in the document `GetConfiguration` serves: its `enabled`
    /// switch plus the attribute values in force, keyed by attribute key — the shape a
    /// feature flag client reads `document[flagKey].enabled` and the flag's attribute
    /// values straight off.
    ///
    /// In that flat entry [`ENABLED_KEY`] is the flag's own switch, so the switch is
    /// written LAST and an attribute authored under that name cannot displace it: a
    /// client reading `document[flagKey].enabled` is told whether the flag is on, which
    /// is what the other read reports too.
    pub fn document_entry(&self) -> Value {
        let mut entry = serde_json::Map::new();
        for (key, value) in &self.attributes {
            entry.insert(key.clone(), attribute_json(value));
        }
        entry.insert(ENABLED_KEY.to_string(), Value::Bool(self.enabled));
        Value::Object(entry)
    }
}

/// The key a flag's own switch is served under in the rendered document.
pub const ENABLED_KEY: &str = "enabled";

/// One attribute value as JSON, by the union member that is set.
///
/// `FlagAttributeValue` is "A flag attribute value. Exactly one member is set, according
/// to the attribute's type", with members `string`, `number`, `boolean`, `stringList`
/// and `numberList`, so each one renders as the JSON of its own type. A number that is
/// not finite has no JSON representation and renders as `null`, which is what
/// `serde_json` makes of it.
fn attribute_json(value: &FlagAttributeValue) -> Value {
    match value {
        FlagAttributeValue::String(text) => Value::String(text.clone()),
        FlagAttributeValue::Number(number) => Value::from(*number),
        FlagAttributeValue::Boolean(flag) => Value::Bool(*flag),
        FlagAttributeValue::stringList(texts) => {
            Value::Array(texts.iter().map(|text| Value::String(text.clone())).collect())
        }
        FlagAttributeValue::numberList(numbers) => {
            Value::Array(numbers.iter().map(|number| Value::from(*number)).collect())
        }
    }
}
