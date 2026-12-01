// SPDX-License-Identifier: CC0-1.0

//! The properties a resource type's schema marks WRITE-ONLY: inputs a create or an update
//! takes and no READ of the resource ever answers.
//!
//! A resource provider schema classifies a type's properties, and the ones it lists under
//! `writeOnlyProperties` travel one way only — a secret a service stores and never hands
//! back, a parameter's value, a setting that is applied rather than reported. They are
//! properties of the type, so a template states them and the create really carries them; what
//! a resource of the type does NOT have is an ATTRIBUTE of that name. "Fn::GetAtt returns the
//! value of an attribute from a resource in the template", and which attributes a resource has
//! is a property of its type's schema, so a read naming a write-only property can never
//! resolve — and CloudFormation refuses it in its OWN sentence for that
//! ([`super::write_only_attribute_reason`]: `Attribute '<name>' does not exist.`), which is not
//! the sentence it words for a name the schema does not carry at all
//! ([`super::unsupported_attribute_reason`]): the schema HAS this property, so what does not
//! exist is the attribute.
//!
//! That is what this module holds: one row per resource type whose schema's write-only
//! classification this emulator knows. A type with no row has none known, the same way every
//! other catalogue of a type's schema facts here is deliberately partial
//! ([`crate::state::property_validation`] says so in full).
//!
//! The rows are held to the catalogue of published return values beside them: a property named
//! here must NOT be one [`super::published_attribute_names`] publishes for the same type,
//! which `a_write_only_property_is_not_a_published_attribute` enforces — the two would
//! otherwise say opposite things about the same read. `AWS::SSM::Parameter`'s `Value` is
//! deliberately NOT a row for that reason: that type publishes `Type` and `Value` as its
//! `Fn::GetAtt` return values, so a read of either resolves and only the three members below
//! are write-only.

/// One resource type and the properties its schema marks write-only.
#[derive(Debug, Clone, Copy)]
pub struct WriteOnlyProperties {
    /// The resource type the row is about, as a template declares it.
    pub resource_type: &'static str,
    /// Every property its schema lists under `writeOnlyProperties`, in the order that list
    /// publishes them.
    pub write_only: &'static [&'static str],
}

/// The types this emulator knows the WRITE-ONLY properties of.
///
/// Source for each row: the resource type's `writeOnlyProperties` pointers, with the
/// `/properties/` prefix of each dropped.
pub const WRITE_ONLY_PROPERTIES: &[WriteOnlyProperties] = &[
    // `AWS::SSM::Parameter`: the three members a put of a parameter carries that no read of one
    // reports back as a property of the resource — the sentence describing the parameter, the
    // pattern a value has to match and the tier it is stored in. The type's `Type` and `Value`
    // are NOT among them: they are the two properties of a parameter a read answers, which is
    // why they stay the attributes the type publishes
    // ([`super::published_attribute_names`]).
    WriteOnlyProperties {
        resource_type: super::SSM_PARAMETER,
        write_only: &["AllowedPattern", "Description", "Tier"],
    },
];

/// The properties of `resource_type` its schema marks write-only
/// ([`WRITE_ONLY_PROPERTIES`]), and the empty set for a type with no row.
pub fn write_only_properties(resource_type: &str) -> &'static [&'static str] {
    WRITE_ONLY_PROPERTIES
        .iter()
        .find(|row| row.resource_type == resource_type)
        .map_or(&[], |row| row.write_only)
}

/// Whether `property` is one `resource_type`'s schema marks write-only — the question an
/// attribute READ asks: a write-only property is no attribute of the type, so a read naming
/// one can never resolve.
pub fn is_write_only_property(resource_type: &str, property: &str) -> bool {
    write_only_properties(resource_type).contains(&property)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a property a type's schema marks write-only is not an attribute of that type, so
    /// the catalogue of published return values publishes none of them — the two catalogues
    /// cannot say opposite things about the same read.
    #[test]
    fn a_write_only_property_is_not_a_published_attribute() {
        for row in WRITE_ONLY_PROPERTIES {
            let published = super::super::published_attribute_names(row.resource_type);
            for property in row.write_only {
                assert!(
                    !published.contains(property),
                    "case {:?}: expected the write-only {property:?} to be no published \
                     attribute of the type, got {published:?}",
                    row.resource_type
                );
            }
        }
    }

    /// RULE: the lookup answers a type's own write-only set and the empty set for a type the
    /// catalogue holds no row for, whatever the property is called.
    ///
    /// The rows span what the rule generalises over: each write-only property of a type that
    /// has them, a property of the same type that is NOT write-only, and a property of another
    /// type spelled the same way.
    #[test]
    fn only_a_catalogued_type_reports_write_only_properties() {
        // (case, resource type, property, whether the schema marks it write-only).
        let rows: &[(&str, &str, &str, bool)] = &[
            (
                "the sentence describing the parameter",
                super::super::SSM_PARAMETER,
                "Description",
                true,
            ),
            (
                "the pattern a value has to match",
                super::super::SSM_PARAMETER,
                "AllowedPattern",
                true,
            ),
            (
                "the tier the parameter is stored in",
                super::super::SSM_PARAMETER,
                "Tier",
                true,
            ),
            (
                "the type a read of the parameter answers",
                super::super::SSM_PARAMETER,
                "Type",
                false,
            ),
            (
                "the value a read of the parameter answers",
                super::super::SSM_PARAMETER,
                "Value",
                false,
            ),
            (
                "the name the parameter is known by",
                super::super::SSM_PARAMETER,
                "Name",
                false,
            ),
            (
                "a property of a type the catalogue holds no row for",
                super::super::SQS_QUEUE,
                "Value",
                false,
            ),
        ];
        for (case, resource_type, property, write_only) in rows {
            let actual = is_write_only_property(resource_type, property);
            assert_eq!(
                actual, *write_only,
                "case {case:?}: expected write-only={write_only}, got {actual}"
            );
        }
    }
}
