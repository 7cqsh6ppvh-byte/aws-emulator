// SPDX-License-Identifier: CC0-1.0

//! How this service states a constraint one of a tag MAP's VALUES broke.
//!
//! # The rule
//!
//! The model declares the tag map's VALUE constraints on the value shape (`TagValue`:
//! `@length 0..256`, `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$` —
//! `smithy_query(query="shape",shape="TagValue")`), and the validating walk checks them
//! ENTRY BY ENTRY, reporting the one constraint that failed at that entry's own path
//! (`tags.<key>`) and quoting the value it carried.
//!
//! AWS states such a refusal at the MAP MEMBER instead, with no value at all and with the
//! value shape's WHOLE declared constraint set listed in brackets:
//!
//! ```text
//! Value at 'tags' failed to satisfy constraint: Map value must satisfy constraint: [ … ]
//! ```
//!
//! So one offending map is ONE validation error however many of its entries broke a
//! constraint and however many constraints one value broke, and the key is named nowhere:
//! the clause tells the caller what a tag value has to satisfy, not which entry failed.
//!
//! # What is decided here and what is not
//!
//! Only WHICH member takes that grouping, and nothing about the words: the sentence, the
//! bracketed set, the envelope the clauses sit in, the member path and every requirement
//! are `service-common`'s (which takes them from the framework's own), and the SET itself is
//! read off this model's own schemas rather than written out here — so it cannot drift from
//! the constraints the walk checks.

use ::aws_smithy_schema::Schema;
use ::service_common::validation_message::{
    element_constraint_set, map_value_set_requirement, requirement,
};

/// The member a tagging call carries its pairs in, as a violation path spells it
/// (lowerCamel, `aws_smithy_schema_server::constraints::path::member`).
///
/// It is the ONE map of constrained values among this model's operation inputs: `Tag` and
/// `CreateGroup` both carry the modelled `Tags` map under this name, and both are looked up
/// below, so the set stated for one is the set stated for the other.
const TAGS_MEMBER_PATH: &str = "tags";

/// The operation inputs whose `tags` member the set is read off.
fn schemas_declaring_tags() -> [&'static Schema; 2] {
    [
        crate::ops::types::TAG_INPUT_SCHEMA,
        crate::ops::types::CREATE_GROUP_INPUT_SCHEMA,
    ]
}

/// The clause this service states for a violation the walk reported at one ENTRY of the tag
/// map, or `None` for any other violation path — which keeps the framework's own clause.
///
/// `None` as well when this model declares no single constraint set for that member's
/// values, which is the fail-safe direction: a set nothing read off the model is one that
/// could not be known to be true of the request.
#[must_use]
pub(super) fn tag_map_value_clause(path: &str) -> Option<String> {
    let key = path.strip_prefix(TAGS_MEMBER_PATH)?.strip_prefix('.')?;
    if key.is_empty() {
        return None;
    }
    Some(format!(
        "Value at '{TAGS_MEMBER_PATH}' failed to satisfy constraint: {}",
        tag_value_requirement_set()?
    ))
}

/// The bracketed set a clause about a tag value states: every requirement the modelled value
/// shape declares, in the order a clause lists them, read off this model's own schemas.
///
/// The `@pattern` is quoted as the MODEL writes it, anchors included: a bracketed set lists
/// the expressions the shape publishes, which is not the same rendering as the one a clause
/// about a SCALAR member quotes (that one drops the whole-value anchors, since
/// "must satisfy regular expression pattern" already says the match is of the whole value).
fn tag_value_requirement_set() -> Option<String> {
    let declared = element_constraint_set(&schemas_declaring_tags(), TAGS_MEMBER_PATH)?;
    let requirements: Vec<String> = declared.into_iter().map(requirement).collect();
    Some(map_value_set_requirement(&requirements))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a violation at an entry of the tag map is stated at the map member, with no
    /// value and the whole declared set — one row per form a tag key can take, since the
    /// key is part of the path the walk reports and part of nothing else.
    #[test]
    fn a_violation_at_a_tag_entry_is_stated_at_the_map_member() {
        let set = tag_value_requirement_set().expect("the model declares a tag value set");
        let expected = format!("Value at 'tags' failed to satisfy constraint: {set}");
        for key in [
            "Stage",
            "cost.centre",
            "team:platform",
            "a key with spaces",
            "2024",
            "member",
        ] {
            let stated = tag_map_value_clause(&format!("tags.{key}"));
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {key:?}: expected the clause stated at the map member, got {stated:?}",
            );
        }
    }

    /// RULE: the set is the modelled value shape's whole declared set, in the order a clause
    /// lists it — the `@length` maximum, its minimum, then the `@pattern` as the model
    /// publishes it.
    ///
    /// Source: `smithy_query(query="shape",shape="TagValue")` (`@length 0..256`,
    /// `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`).
    #[test]
    fn the_stated_set_is_the_modelled_value_shapes_whole_set() {
        let stated = tag_value_requirement_set().expect("the model declares a tag value set");
        let expected = "Map value must satisfy constraint: [Member must have length less than \
                        or equal to 256, Member must have length greater than or equal to 0, \
                        Member must satisfy regular expression pattern: \
                        ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$]";
        assert_eq!(
            stated, expected,
            "expected the declared set {expected:?}, got {stated:?}",
        );
    }

    /// RULE: every OTHER violation path keeps the framework's own clause — a struct member,
    /// a list element, the map member itself, and a member whose name merely starts with the
    /// map's.
    #[test]
    fn no_other_violation_path_is_grouped_at_the_tag_map() {
        for path in [
            "tags",
            "arn",
            "name",
            "resourceArns.1.member",
            "tagsOfSomethingElse",
            "tagKey",
        ] {
            let stated = tag_map_value_clause(path);
            assert!(
                stated.is_none(),
                "case {path:?}: expected the framework's own clause, got {stated:?}",
            );
        }
    }
}
