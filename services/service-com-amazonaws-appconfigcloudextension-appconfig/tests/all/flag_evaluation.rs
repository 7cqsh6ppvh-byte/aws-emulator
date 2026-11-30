// SPDX-License-Identifier: CC0-1.0

//! What `GetFlag` answers, and why it agrees with the document `GetConfiguration` serves.
//!
//! The rules under test:
//!
//! * A flag's variants are evaluated IN ORDER against the request context and the first
//!   whose rule matches is served, so its `variant` is reported and its `enabled` and
//!   `attributes` are what the flag answers — "For a profile with variants, the flag's
//!   rules are evaluated locally against the request context", against "The request
//!   context that the flag's variant rules are evaluated against".
//! * A flag no variant matched answers its own values with no `variant`, which is what a
//!   flag with no variants at all always answers ("`variant` … absent when the flag has
//!   no variants").
//! * `attributes` is absent rather than empty when the flag has none, and a flag that is
//!   OFF has none.
//! * Both reads are computed from ONE stored profile, so the entry for a flag in
//!   `GetConfiguration`'s document is exactly what `GetFlag` answers for an empty
//!   context.
//! * A flag the cached profile does not configure is the modelled `ValidationException`
//!   (HTTP 400) with a `semanticError` whose `problem` is `FLAG_NOT_FOUND` — never an
//!   `enabled` invented for a flag nothing configures.
//!
//! Every case drives the real awsJson1_1 request path through the same harness the cache
//! suite uses ([`super::extension_cache::Emulator`]).

use serde_json::{json, Value};

use service_com_amazonaws_appconfigcloudextension_appconfig::ops::types::{
    FlagAttributeValue, VALIDATION_EXCEPTION_REASON_VALUES,
};
use service_com_amazonaws_appconfigcloudextension_appconfig::state::{
    CacheKey, CachedConfiguration, CachedFlag, CachedVariant, VariantRule, MAX_RULE_DEPTH,
};

use super::extension_cache::{flag_profile, seeded_key, triple, Emulator, Reply};

/// Call `GetFlag` for one flag of a triple, with `context` when it is given.
async fn get_flag(
    emulator: &Emulator,
    key: &CacheKey,
    flag: &str,
    context: Option<Value>,
) -> Reply {
    let mut body = triple(key);
    body["flag"] = json!(flag);
    if let Some(context) = context {
        body["context"] = context;
    }
    emulator.call("GetFlag", &body).await
}

/// The flag every variant case is asked about.
const TIERED: &str = "tiered_banner";

/// A flag whose variants cover every rule form a cached variant can carry, in the order
/// they are evaluated: the specific rules first, a catch-all default last — the shape a
/// multi-variant flag has, whose final variant carries no rule of its own.
fn tiered_flag() -> CachedFlag {
    CachedFlag::new(TIERED)
        .enabled(false)
        .with_attribute("label", FlagAttributeValue::String("default".to_string()))
        .with_variant(
            CachedVariant::new(
                "internal",
                VariantRule::All(vec![
                    VariantRule::equals("tier", "beta"),
                    VariantRule::equals("team", "search"),
                ]),
            )
            .enabled(true)
            .with_attribute("label", FlagAttributeValue::String("internal".to_string())),
        )
        .with_variant(
            CachedVariant::new("beta", VariantRule::equals("tier", "beta"))
                .enabled(true)
                .with_attribute("discount", FlagAttributeValue::Number(10.0)),
        )
        .with_variant(
            CachedVariant::new("regional", VariantRule::one_of("region", ["eu-west-1", "eu-central-1"]))
                .enabled(true)
                .with_attribute("label", FlagAttributeValue::String("regional".to_string())),
        )
        .with_variant(
            CachedVariant::new(
                "identified",
                VariantRule::All(vec![
                    VariantRule::exists("user_id"),
                    VariantRule::negate(VariantRule::equals("opt_out", "true")),
                ]),
            )
            .enabled(true),
        )
        .with_variant(
            CachedVariant::new(
                "either_market",
                VariantRule::Any(vec![
                    VariantRule::equals("market", "jp"),
                    VariantRule::equals("market", "kr"),
                ]),
            )
            .enabled(false)
            .with_attribute("label", FlagAttributeValue::String("held".to_string())),
        )
        .with_variant(
            CachedVariant::new("fallback", VariantRule::Always)
                .enabled(true)
                .with_attribute("label", FlagAttributeValue::String("fallback".to_string())),
        )
}

/// One context and what the flag owes for it.
struct VariantCase {
    name: &'static str,
    context: Option<Value>,
    enabled: bool,
    variant: Option<&'static str>,
    attributes: Value,
}

/// Rows differ along what the rule generalises over: which rule form matches, how many
/// context keys are read, whether an earlier variant wins over a later one that also
/// matches, whether the matched variant is on or off, and what the flag answers when no
/// rule but the catch-all matches.
fn variant_cases() -> Vec<VariantCase> {
    vec![
        VariantCase {
            name: "no context at all falls through to the catch-all variant",
            context: None,
            enabled: true,
            variant: Some("fallback"),
            attributes: json!({"label": {"string": "fallback"}}),
        },
        VariantCase {
            name: "an empty context falls through to the catch-all variant",
            context: Some(json!({})),
            enabled: true,
            variant: Some("fallback"),
            attributes: json!({"label": {"string": "fallback"}}),
        },
        VariantCase {
            name: "one key equal selects the variant that reads it",
            context: Some(json!({"tier": "beta"})),
            enabled: true,
            variant: Some("beta"),
            attributes: json!({"discount": {"number": 10.0}}),
        },
        VariantCase {
            name: "two keys equal select the earlier, more specific variant",
            context: Some(json!({"tier": "beta", "team": "search"})),
            enabled: true,
            variant: Some("internal"),
            attributes: json!({"label": {"string": "internal"}}),
        },
        VariantCase {
            name: "a key with the wrong value does not match",
            context: Some(json!({"tier": "ga"})),
            enabled: true,
            variant: Some("fallback"),
            attributes: json!({"label": {"string": "fallback"}}),
        },
        VariantCase {
            name: "one of a list of values matches",
            context: Some(json!({"region": "eu-central-1"})),
            enabled: true,
            variant: Some("regional"),
            attributes: json!({"label": {"string": "regional"}}),
        },
        VariantCase {
            name: "a value outside the list does not match",
            context: Some(json!({"region": "us-east-1"})),
            enabled: true,
            variant: Some("fallback"),
            attributes: json!({"label": {"string": "fallback"}}),
        },
        VariantCase {
            name: "a key that is merely present matches, and the variant carries no attributes",
            context: Some(json!({"user_id": "u-1"})),
            enabled: true,
            variant: Some("identified"),
            attributes: Value::Null,
        },
        VariantCase {
            name: "the negated key held back excludes the variant that reads it",
            context: Some(json!({"user_id": "u-1", "opt_out": "true"})),
            enabled: true,
            variant: Some("fallback"),
            attributes: json!({"label": {"string": "fallback"}}),
        },
        VariantCase {
            name: "either branch of a disjunction matches, and a matched variant that is off \
                   carries no attributes",
            context: Some(json!({"market": "kr"})),
            enabled: false,
            variant: Some("either_market"),
            attributes: Value::Null,
        },
        VariantCase {
            name: "a context of many keys none of the rules read falls through",
            context: Some(json!({"zone": "a", "build": "42", "locale": "en-GB"})),
            enabled: true,
            variant: Some("fallback"),
            attributes: json!({"label": {"string": "fallback"}}),
        },
    ]
}

/// Assert one `GetFlag` reply.
fn assert_flag(case: &str, reply: &Reply, enabled: bool, variant: Option<&str>, attributes: &Value) {
    assert_eq!(
        reply.status, 200,
        "case {case}: expected 200, got {} body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.body["enabled"],
        json!(enabled),
        "case {case}: expected enabled {enabled}, got {}",
        reply.body
    );
    match variant {
        Some(variant) => assert_eq!(
            reply.body["variant"],
            json!(variant),
            "case {case}: expected variant {variant}, got {}",
            reply.body
        ),
        None => assert!(
            reply.body.get("variant").is_none() || reply.body["variant"] == Value::Null,
            "case {case}: expected no variant, got {}",
            reply.body
        ),
    }
    match attributes {
        Value::Null => assert!(
            reply.body.get("attributes").is_none() || reply.body["attributes"] == Value::Null,
            "case {case}: attributes must be absent when the flag has none, got {}",
            reply.body
        ),
        expected => assert_eq!(
            reply.body["attributes"], *expected,
            "case {case}: expected attributes {expected}, got {}",
            reply.body
        ),
    }
}

/// The request context decides which variant is served, and `context` is not ignored.
#[tokio::test]
async fn get_flag_evaluates_variant_rules_against_the_request_context() {
    let emulator = Emulator::new();
    let key = seeded_key();
    emulator.cache(
        key.clone(),
        CachedConfiguration::feature_flags([tiered_flag()]).with_version_label("v1"),
    );

    let mut served: Vec<(&str, String)> = Vec::new();
    for case in variant_cases() {
        let reply = get_flag(&emulator, &key, TIERED, case.context.clone()).await;
        assert_flag(
            case.name,
            &reply,
            case.enabled,
            case.variant,
            &case.attributes,
        );
        served.push((case.name, reply.body.to_string()));
    }

    // The point of the rule: different contexts can get different answers. If every row
    // answered alike, the context would be being ignored.
    let distinct: std::collections::BTreeSet<&String> =
        served.iter().map(|(_, body)| body).collect();
    assert!(
        distinct.len() > 1,
        "the context must be able to change the answer, got one answer for every context: \
         {served:?}"
    );
}

/// A flag with no variants answers its own values, with no variant named — and a flag
/// that is off carries no attribute values, whatever it was authored with.
#[tokio::test]
async fn a_flag_without_variants_answers_its_own_values() {
    let emulator = Emulator::new();
    let key = seeded_key();
    emulator.cache(key.clone(), flag_profile().with_version_label("v1"));

    let cases: Vec<(&str, &str, bool, Value)> = vec![
        (
            "a flag that is on with an attribute value",
            "enable_checkout",
            true,
            json!({"discount": {"number": 10.0}}),
        ),
        (
            "a flag that is off drops the attribute values it was authored with",
            "legacy_banner",
            false,
            Value::Null,
        ),
        (
            "a flag that is on with no attribute values",
            "new_search",
            true,
            Value::Null,
        ),
    ];

    for (case, flag, enabled, attributes) in cases {
        // A context is sent as well: a flag with no variants reads none of it.
        for context in [None, Some(json!({"tier": "beta"}))] {
            let reply = get_flag(&emulator, &key, flag, context.clone()).await;
            assert_flag(case, &reply, enabled, None, &attributes);
        }
    }
}

/// Every member of the modelled `FlagAttributeValue` union survives the round trip, in
/// `GetFlag`'s `attributes` and in the document `GetConfiguration` serves.
///
/// The catalog is the union's own member list — `string`, `number`, `boolean`,
/// `stringList`, `numberList` (`smithy_query` query="shape" shape="FlagAttributeValue") —
/// so a member the model adds and this emulator cannot carry fails here.
#[tokio::test]
async fn every_attribute_value_type_round_trips() {
    let emulator = Emulator::new();
    let key = seeded_key();
    let flag = "typed_flag";
    emulator.cache(
        key.clone(),
        CachedConfiguration::feature_flags([CachedFlag::new(flag)
            .enabled(true)
            .with_attribute("note", FlagAttributeValue::String("hello".to_string()))
            .with_attribute("count", FlagAttributeValue::Number(0.0))
            .with_attribute("ratio", FlagAttributeValue::Number(-2.5))
            .with_attribute("loud", FlagAttributeValue::Boolean(false))
            .with_attribute(
                "regions",
                FlagAttributeValue::stringList(vec![
                    "us-east-1".to_string(),
                    "eu-west-1".to_string(),
                ]),
            )
            .with_attribute(
                "weights",
                FlagAttributeValue::numberList(vec![1.0, 2.5, -3.0]),
            )]),
    );

    let reply = get_flag(&emulator, &key, flag, None).await;
    assert_flag(
        "every attribute value type",
        &reply,
        true,
        None,
        &json!({
            "note": {"string": "hello"},
            "count": {"number": 0.0},
            "ratio": {"number": -2.5},
            "loud": {"boolean": false},
            "regions": {"stringList": ["us-east-1", "eu-west-1"]},
            "weights": {"numberList": [1.0, 2.5, -3.0]},
        }),
    );

    // The same values, in the document the other read serves: each attribute as the JSON
    // of its own type, beside the flag's switch.
    let document = emulator.get_configuration(&key).await.document();
    assert_eq!(
        document,
        json!({
            flag: {
                "enabled": true,
                "note": "hello",
                "count": 0.0,
                "ratio": -2.5,
                "loud": false,
                "regions": ["us-east-1", "eu-west-1"],
                "weights": [1.0, 2.5, -3.0],
            }
        }),
        "the rendered document must carry every attribute value, got {document}"
    );
}

/// The two reads cannot disagree: for every flag of a cached profile, the document's
/// entry is exactly what `GetFlag` answers with no request context.
#[tokio::test]
async fn the_document_and_the_per_flag_read_agree() {
    let emulator = Emulator::new();
    let profiles: Vec<(&str, CacheKey, CachedConfiguration)> = vec![
        (
            "a profile of flags without variants",
            seeded_key(),
            flag_profile().with_version_label("v1"),
        ),
        (
            "a profile whose flag has variants",
            CacheKey::new("my-app", "prod", "tiered"),
            CachedConfiguration::feature_flags([tiered_flag()]),
        ),
        (
            "a profile of several flags, with and without variants",
            CacheKey::new("my-app", "staging", "mixed"),
            CachedConfiguration::feature_flags([
                tiered_flag(),
                CachedFlag::new("enable_checkout")
                    .enabled(true)
                    .with_attribute("discount", FlagAttributeValue::Number(10.0)),
                CachedFlag::new("legacy_banner").enabled(false),
            ]),
        ),
    ];
    for (_, key, configuration) in &profiles {
        emulator.cache(key.clone(), configuration.clone());
    }

    for (case, key, _) in &profiles {
        let document = emulator.get_configuration(key).await.document();
        let entries = document
            .as_object()
            .unwrap_or_else(|| panic!("case {case}: the document is an object, got {document}"));
        assert!(
            !entries.is_empty(),
            "case {case}: the profile configures flags, so the document must have entries"
        );
        for (flag, entry) in entries {
            let reply = get_flag(&emulator, key, flag, None).await;
            assert_eq!(
                reply.status, 200,
                "case {case}: GetFlag {flag} expected 200, got {} body {}",
                reply.status, reply.body
            );
            // The document's entry is the flag's switch plus its attribute values as
            // plain JSON; GetFlag reports the same two things in the modelled shapes.
            let mut expected = serde_json::Map::new();
            expected.insert("enabled".to_string(), reply.body["enabled"].clone());
            if let Some(attributes) = reply.body["attributes"].as_object() {
                for (attribute, value) in attributes {
                    let plain = value
                        .as_object()
                        .and_then(|union| union.values().next().cloned())
                        .unwrap_or_else(|| {
                            panic!("case {case}: attribute {attribute} sets one union member")
                        });
                    expected.insert(attribute.clone(), plain);
                }
            }
            assert_eq!(
                *entry,
                Value::Object(expected),
                "case {case}: the document entry for {flag} must be what GetFlag answers \
                 with no context, got {entry} against {}",
                reply.body
            );
        }
    }
}

/// An attribute key outside `FlagAttributeKey` is left out of both reads, and the flag's
/// own `enabled` switch cannot be displaced by an attribute named after it.
///
/// The rule is `FlagAttributes`' own: it is keyed by `FlagAttributeKey`, pattern
/// `^[a-z][a-zA-Z\d_-]{0,63}$`, and "Attributes whose keys don't match FlagAttributeKey
/// are left out" (`smithy_query` query="shape" shape="FlagAttributes"). Rows walk each way
/// a key can fall outside it, the published length bound and one character past it.
///
/// The document a read serves is FLAT — a flag's switch beside its attribute values — so
/// the one key whose two reads differ is the switch's own: `GetFlag` reports an attribute
/// named `enabled` in its own `attributes` map, while the document's `enabled` stays the
/// flag's switch.
#[tokio::test]
async fn an_attribute_key_outside_the_modelled_pattern_is_left_out() {
    let longest = format!("a{}", "b".repeat(63));
    let one_too_long = format!("a{}", "b".repeat(64));
    // `(key, served in GetFlag's attributes, carried in the document's entry)`.
    let keys: Vec<(String, bool, bool)> = vec![
        ("discount".to_string(), true, true),
        ("mixed_Case-9".to_string(), true, true),
        (longest.clone(), true, true),
        (one_too_long.clone(), false, false),
        ("Discount".to_string(), false, false),
        ("9discount".to_string(), false, false),
        ("_discount".to_string(), false, false),
        ("with space".to_string(), false, false),
        ("with.dot".to_string(), false, false),
        (String::new(), false, false),
        // The flag's own switch: the pattern allows the key, so the flag read serves it,
        // and the document's `enabled` is the switch rather than this attribute's value.
        ("enabled".to_string(), true, false),
    ];

    let emulator = Emulator::new();
    let key = seeded_key();
    let flag = "keyed_flag";
    let mut cached = CachedFlag::new(flag).enabled(true);
    for (attribute, _, _) in &keys {
        cached = cached.with_attribute(
            attribute.clone(),
            FlagAttributeValue::String(attribute.clone()),
        );
    }
    emulator.cache(key.clone(), CachedConfiguration::feature_flags([cached]));

    let reply = get_flag(&emulator, &key, flag, None).await;
    assert_eq!(
        reply.status, 200,
        "expected 200, got {} body {}",
        reply.status, reply.body
    );
    let document = emulator.get_configuration(&key).await.document();
    let entry = &document[flag];
    for (attribute, served, carried) in &keys {
        let in_flag_read = reply.body["attributes"].get(attribute).is_some();
        assert_eq!(
            in_flag_read, *served,
            "case {attribute:?}: GetFlag must {} this attribute, got {}",
            if *served { "serve" } else { "leave out" },
            reply.body
        );
        let in_document = entry
            .get(attribute)
            .is_some_and(|value| *value == json!(attribute));
        assert_eq!(
            in_document, *carried,
            "case {attribute:?}: the document must {} this attribute, got {entry}",
            if *carried { "carry" } else { "leave out" }
        );
    }
    // The switch is the flag's own, whatever an attribute was authored under that name.
    assert_eq!(
        entry["enabled"],
        json!(true),
        "the document's enabled must be the flag's own switch, got {entry}"
    );
    assert_eq!(
        reply.body["enabled"],
        json!(true),
        "GetFlag's enabled must be the flag's own switch, got {}",
        reply.body
    );
}

/// Composite rule nesting is bounded, and the bound is fail-closed through negation: a
/// composite nested deeper than `MAX_RULE_DEPTH` selects no variant rather than matching
/// every context.
#[tokio::test]
async fn rule_nesting_past_the_bound_selects_no_variant() {
    /// `All` wrapped `layers` deep around `innermost`, so the innermost rule sits at
    /// composite level `layers + 1`.
    fn nested(layers: usize, innermost: VariantRule) -> VariantRule {
        let mut rule = innermost;
        for _ in 0..layers {
            rule = VariantRule::All(vec![rule]);
        }
        rule
    }

    // The negated rule reads a key the request context does not carry, so where the rule
    // IS evaluated the negation holds and the variant is served. Rows: the last nesting
    // within the bound, and the first one past it.
    let cases: Vec<(&str, usize, Option<&str>)> = vec![
        (
            "a negation at the deepest nesting the bound allows is evaluated",
            MAX_RULE_DEPTH - 1,
            Some("deep"),
        ),
        (
            "a negation one level past the bound selects no variant",
            MAX_RULE_DEPTH,
            None,
        ),
    ];

    for (case, layers, variant) in cases {
        let emulator = Emulator::new();
        let key = CacheKey::new("my-app", "prod", format!("deep-{layers}"));
        let flag = "deep_flag";
        emulator.cache(
            key.clone(),
            CachedConfiguration::feature_flags([CachedFlag::new(flag)
                .enabled(false)
                .with_variant(
                    CachedVariant::new(
                        "deep",
                        nested(layers, VariantRule::negate(VariantRule::equals("tier", "beta"))),
                    )
                    .enabled(true),
                )]),
        );

        let reply = get_flag(&emulator, &key, flag, Some(json!({}))).await;
        assert_flag(case, &reply, variant.is_some(), variant, &Value::Null);
    }
}

/// A flag the cached profile does not configure is refused, and so is any flag of a
/// profile that configures no flags at all.
#[tokio::test]
async fn a_flag_the_profile_does_not_configure_is_refused() {
    let emulator = Emulator::new();
    let flags = seeded_key();
    let freeform = CacheKey::new("my-app", "prod", "limits");
    let empty = CacheKey::new("my-app", "prod", "no-flags");
    emulator.cache(flags.clone(), flag_profile().with_version_label("v1"));
    emulator.cache(
        freeform.clone(),
        CachedConfiguration::freeform("text/plain", b"limit = 7\n".to_vec()),
    );
    emulator.cache(empty.clone(), CachedConfiguration::feature_flags([]));

    // Rows differ along WHY the profile configures no such flag: the key is absent, it
    // differs from a configured key, the profile is freeform, or it configures nothing.
    let cases: Vec<(&str, &CacheKey, &str)> = vec![
        ("a flag key nothing configures", &flags, "missing_flag"),
        (
            "a key one character from a configured one",
            &flags,
            "enable_checkoutx",
        ),
        ("a freeform profile configures no flag", &freeform, "enable_checkout"),
        ("a flag profile that configures none", &empty, "enable_checkout"),
    ];

    for (case, key, flag) in cases {
        for context in [None, Some(json!({"tier": "beta"}))] {
            let reply = get_flag(&emulator, key, flag, context).await;
            assert_eq!(
                reply.status, 400,
                "case {case}: expected 400, got {} body {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.error_code(),
                "ValidationException",
                "case {case}: expected ValidationException, got {}",
                reply.body
            );
            assert_eq!(
                reply.text("reason"),
                "FIELD_VALIDATION_FAILED",
                "case {case}: expected the field-validation reason, got {}",
                reply.body
            );
            assert!(
                VALIDATION_EXCEPTION_REASON_VALUES.contains(&reply.text("reason").as_str()),
                "case {case}: the reason must be one the model declares \
                 ({VALIDATION_EXCEPTION_REASON_VALUES:?}), got {}",
                reply.body
            );
            let semantic = &reply.body["errors"][0]["semanticError"];
            assert_eq!(
                semantic["problem"],
                json!("FLAG_NOT_FOUND"),
                "case {case}: expected a FLAG_NOT_FOUND semantic error, got {}",
                reply.body
            );
            assert_eq!(
                semantic["item"],
                json!("flag"),
                "case {case}: the problem is about the flag member, got {}",
                reply.body
            );
            assert_eq!(
                semantic["value"],
                json!(flag),
                "case {case}: expected the flag key sent, got {}",
                reply.body
            );
            let message = reply.text("message");
            assert!(
                message.contains(flag) && message.contains(key.configuration.as_str()),
                "case {case}: the message must name the flag and the configuration profile \
                 the request sent, got {message:?}"
            );
            assert!(
                reply.body.get("enabled").is_none(),
                "case {case}: a flag nothing configures has no enabled to report, got {}",
                reply.body
            );
        }
    }
}
