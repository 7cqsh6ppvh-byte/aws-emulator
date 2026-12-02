// SPDX-License-Identifier: CC0-1.0

//! A posted record against the SCHEMA of the feature group it is written to: which feature
//! names that group holds, which value member each feature's value belongs in, and which
//! values its declared type can hold.
//!
//! The runtime API carries none of that — a request names a feature group, names features
//! and states strings — so the schema is the one the control plane recorded with the
//! group's definition ([`::service_common::feature_store_groups::FeatureDefinitionRecord`],
//! the `FeatureDefinitions` the group was created with). Everything in this module reads
//! THAT, never the shape of one request: a record is held against the group it names, so
//! the same record is accepted by one group and refused by another.
//!
//! The three refusals a record's own shape earns are reported PER RECORD — the
//! single-record writer answers each as its modelled `ValidationError`, and a batch reports
//! it as that one entry's failure while the rest of the batch is written:
//!
//! * a record that states no value for a feature it MUST carry
//!   ([`required_feature_missing`]) — the group's record-identifier feature, whose value is
//!   the record's identity, and its event-time feature, which every read, expiry and
//!   ordering of the record is derived from;
//! * a record naming a feature the group does not declare ([`undefined_features`]), which
//!   belongs to no column of the group it is written to;
//! * a value stated in the wrong one of a `FeatureValue`'s two value members
//!   ([`value_as_string_required`]): `ValueAsString` is "used when your CollectionType is
//!   None".
//!
//! The fourth is NOT the record's own: a value no declared `FeatureType` can parse
//! ([`unparseable_value`]) is a malformed value in the REQUEST, which fails the whole call
//! before anything is written — so a batch carrying one stores none of its entries, not
//! even the entries whose values were sound.

/// The refusal a write answers for a record that states no value for a feature it must
/// carry.
///
/// One wording for every such feature, because it is one rule: the record the request
/// states is not a record of this feature group until it carries a value for it. The
/// VARIABLE part is the name of the feature the group's definition requires — its
/// `RecordIdentifierFeatureName` or its `EventTimeFeatureName` — never a name the request
/// chose.
pub fn required_feature_missing(feature_name: &str) -> String {
    format!(
        "Validation Error: Provided Record doesn't contain a required FeatureValue. \
         Provide a FeatureValue with the name [{feature_name}]."
    )
}

/// The refusal a whole-record write answers for a record naming a feature the group's
/// schema does not declare.
///
/// The refusal names the FEATURE GROUP rather than the stray feature: what the record
/// contains does not fit the group it was written to, and "Features cannot be removed from
/// a feature group" — so the caller's remedy is the group's own schema.
pub fn undefined_features(group: &str) -> String {
    format!(
        "Validation Error: Provided values for Feature(s) contain invalid entries which \
         don't exist in FeatureGroup [{group}]."
    )
}

/// The refusal a write answers for a feature whose value is NOT in `ValueAsString` while
/// the group declares that feature as holding one value.
///
/// "The value in string format associated with a feature. Used when your CollectionType is
/// None" (`FeatureValue$ValueAsString`), against "Used when your CollectionType is a List,
/// Set, or Vector" (`FeatureValue$ValueAsStringList`): a feature declared with no
/// `CollectionType` holds one value, so its value belongs in the first member and a request
/// stating it anywhere else — in `ValueAsStringList`, or in neither member — states no value
/// this plane can hold for it. The wording states the member the value has to be in, not the
/// one a request happened to use.
pub fn value_as_string_required(feature_name: &str) -> String {
    format!("Validation Error: ValueAsString required for feature [{feature_name}].")
}

/// The refusal the WHOLE request answers for a value the declared `FeatureType` of the
/// feature it is stated for cannot hold.
///
/// The type word and the range sentence are the type's own: an `Integral` is a 64-bit
/// signed integer and a `Fractional` is a 64-bit floating point number
/// ([`numeric_feature_type`]), which is what a value stated for such a feature is parsed
/// into. The VARIABLE part is the name of the feature the request stated the value for.
pub fn unparseable_value_refusal(feature_name: &str, feature_type: &NumericFeatureType) -> String {
    format!(
        "Validation Error: Attempted to parse the feature value for the feature named \
         [{feature_name}] into a FeatureValue of type {}. The provided value must be within \
         the range of a {}.",
        feature_type.declared,
        feature_type.range
    )
}

/// A `FeatureType` whose values are NUMBERS, so a value stated for it is parsed rather than
/// held as the string it arrived as: the type as the model's `FeatureType` enum spells it,
/// and the range of the number it is parsed into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumericFeatureType {
    /// The value of the model's `FeatureType` enum this is, as a refusal names it.
    pub declared: &'static str,
    /// The range of the number a value of this type is parsed into, as a refusal states it.
    pub range: &'static str,
}

/// The `Integral` feature type: "Integral: Integral features are whole numbers"
/// (`FeatureDefinition$FeatureType`), held as a 64-bit signed integer.
const INTEGRAL: NumericFeatureType = NumericFeatureType {
    declared: ::service_common::feature_store_groups::FEATURE_TYPE_INTEGRAL,
    range: "64 bit signed integer",
};

/// The `Fractional` feature type: a real number, held as a 64-bit floating point number.
const FRACTIONAL: NumericFeatureType = NumericFeatureType {
    declared: ::service_common::feature_store_groups::FEATURE_TYPE_FRACTIONAL,
    range: "64 bit floating point number",
};

/// The numeric feature type `feature_type` names, or `None` for `String` — the third value
/// of the `FeatureType` enum, whose values are held as the strings they arrive as and so
/// are parsed into nothing.
pub fn numeric_feature_type(feature_type: &str) -> Option<NumericFeatureType> {
    if feature_type == INTEGRAL.declared {
        Some(INTEGRAL)
    } else if feature_type == FRACTIONAL.declared {
        Some(FRACTIONAL)
    } else {
        None
    }
}

/// Whether `value` is a value of the numeric type `feature_type`.
///
/// An `Integral` holds a whole number a 64-bit signed integer can state, and a `Fractional`
/// a real number a 64-bit floating point number can state — so an infinity or a NaN is not
/// one either, there being no such feature value and no instant such a value could be an
/// event time at.
fn holds_value(feature_type: &NumericFeatureType, value: &str) -> bool {
    if feature_type == &INTEGRAL {
        value.parse::<i64>().is_ok()
    } else {
        value.parse::<f64>().is_ok_and(f64::is_finite)
    }
}

/// The REQUEST-level refusal for the first value `record` states that the declared
/// `FeatureType` of its feature cannot hold ([`unparseable_value_refusal`]), or `None` when
/// every value it states is one its feature's type holds.
///
/// Read against the group's recorded schema, so a feature the schema does not declare is
/// not parsed into anything — a record naming one is refused for that, per record
/// ([`undefined_features`]) — and neither is a `String` feature.
///
/// The group's EVENT-TIME feature is read by the event-time rule instead
/// ([`crate::state::parse_event_time_secs`]): "Fractional: EventTime feature values must be
/// a Unix timestamp in seconds. String: EventTime feature values must be an ISO-8601 string"
/// (`EventTimeFeatureName`), so the value stated for it is held against the two spellings an
/// event time takes rather than against its declared type alone.
///
/// EVERY value the request states is read, not one value per feature name: a request that
/// names one feature twice states both values, and a value this service cannot parse is a
/// defect of the request whether or not another value would have replaced it.
pub fn unparseable_value(
    definition: &::service_common::feature_store_groups::FeatureGroupRecord,
    record: &[crate::ops::types::FeatureValue],
) -> Option<String> {
    let declared = definition.features_by_name();
    for posted in record {
        if posted.feature_name == definition.event_time_feature_name {
            continue;
        }
        let Some(feature_type) = declared
            .get(posted.feature_name.as_str())
            .and_then(|declared| numeric_feature_type(&declared.feature_type))
        else {
            continue;
        };
        let unparseable = posted
            .value_as_string
            .iter()
            .chain(posted.value_as_string_list.iter().flatten())
            .any(|value| !holds_value(&feature_type, value));
        if unparseable {
            return Some(unparseable_value_refusal(&posted.feature_name, &feature_type));
        }
    }
    None
}

/// The refusal a WHOLE-RECORD write answers for `record` held against the schema of the
/// feature group it is written to, or `None` for a record that group can hold.
///
/// The three rules, in the order they are read: every feature the record names is one the
/// group declares, the two features the group's definition fixes are both stated, and each
/// value is in the member the feature it is stated for holds its value in.
///
/// `record` is the posted list; `held` is the one value per feature name the record HOLDS
/// out of it ([`crate::state::held_feature_values`]), which is what a repeated name settles
/// on and so what the member rule is read on.
pub fn whole_record_refusal(
    definition: &::service_common::feature_store_groups::FeatureGroupRecord,
    record: &[crate::ops::types::FeatureValue],
    held: &[&crate::ops::types::FeatureValue],
) -> Option<String> {
    // A group whose schema was recorded declares every feature a record of it may name: a
    // record naming any other belongs to no such group. Where NO schema was recorded there
    // is nothing to hold the names against, and the two features the definition fixes are
    // all that is known of the group.
    let declared = definition.features_by_name();
    if !declared.is_empty()
        && record
            .iter()
            .any(|posted| !declared.contains_key(posted.feature_name.as_str()))
    {
        return Some(undefined_features(&definition.name));
    }

    // The two features every record of the group carries a value for, read from the
    // group's definition: its identity and its event time.
    for required in [
        &definition.record_identifier_feature_name,
        &definition.event_time_feature_name,
    ] {
        if crate::state::held_scalar_feature(held, required) == crate::state::ScalarFeature::Absent
        {
            return Some(required_feature_missing(required));
        }
    }

    scalar_member_refusal_declared(definition, &declared, held)
}

/// The refusal a write answers for a feature the group declares as holding ONE value whose
/// value the request states anywhere but in `ValueAsString`
/// ([`value_as_string_required`]), or `None` when every value is in the member its feature
/// holds its value in.
///
/// Read by every write of this data plane, whole-record or partial: the member a value
/// belongs in is a property of the FEATURE, so a value in the wrong one is refused the same
/// way whichever call states it. The two features the group's definition fixes hold one
/// value whatever the schema says — a record identifier is one value and an event time one
/// timestamp — so the rule holds for them even where no schema was recorded.
pub fn scalar_member_refusal(
    definition: &::service_common::feature_store_groups::FeatureGroupRecord,
    held: &[&crate::ops::types::FeatureValue],
) -> Option<String> {
    scalar_member_refusal_declared(definition, &definition.features_by_name(), held)
}

/// [`scalar_member_refusal`] against a schema index already built, so a caller that holds a
/// record against several of these rules indexes the group's schema ONCE.
fn scalar_member_refusal_declared(
    definition: &::service_common::feature_store_groups::FeatureGroupRecord,
    declared: &DeclaredFeatures<'_>,
    held: &[&crate::ops::types::FeatureValue],
) -> Option<String> {
    held.iter()
        .find(|posted| {
            posted.value_as_string.is_none()
                && scalar_feature(definition, declared, &posted.feature_name)
        })
        .map(|posted| value_as_string_required(&posted.feature_name))
}

/// A feature group's recorded schema, indexed by feature name
/// ([`::service_common::feature_store_groups::FeatureGroupRecord::features_by_name`]).
type DeclaredFeatures<'a> = ::std::collections::HashMap<
    &'a str,
    &'a ::service_common::feature_store_groups::FeatureDefinitionRecord,
>;

/// Whether `feature_name` is a feature of `definition` that holds ONE value: a feature the
/// group's schema declares with no `CollectionType`, and either of the two features the
/// definition fixes.
fn scalar_feature(
    definition: &::service_common::feature_store_groups::FeatureGroupRecord,
    declared: &DeclaredFeatures<'_>,
    feature_name: &str,
) -> bool {
    if feature_name == definition.record_identifier_feature_name
        || feature_name == definition.event_time_feature_name
    {
        return true;
    }
    declared
        .get(feature_name)
        .is_some_and(|declared| declared.collection_type.is_none())
}
