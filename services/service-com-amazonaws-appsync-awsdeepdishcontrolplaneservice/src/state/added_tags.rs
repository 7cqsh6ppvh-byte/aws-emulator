// SPDX-License-Identifier: CC0-1.0

//! The tags a resource CREATE carries, judged as the tags the call ADDS.
//!
//! A create that carries `tags` writes them with the resource it mints, and AppSync judges
//! that map before the resource exists: a key no tag could be addressed by leaves a resource
//! carrying a tag no caller can name, so the create is refused and nothing is written.
//!
//! The judgement is over the whole KEY RULE: `TagMap`'s key targets `TagKey`, `@length`
//! 1..128 with `@pattern "^(?!aws:)[ a-zA-Z+-=._:/]+$"`
//! (`smithy_query(query="shape", shape="TagMap,TagKey")`), and a map's keys are the one
//! constraint class no walk ahead of a handler reports — the validating walk treats a key as
//! a path segment rather than as a constrained leaf
//! (`vendor/smithy-schema-server/src/constraints.rs`), which is the same split
//! [`crate::state::is_environment_variable_key`] is there for — so the handler applies it.
//!
//! The two halves of that rule are worded differently, because the service words them
//! differently:
//!
//! * a key outside the shape's declared `@length` takes the validation report over the
//!   member AppSync names the added tags in (`addedTags`, [`ADDED_TAGS_MEMBER`]), quoting the
//!   map the request carried and listing what a key of it has to satisfy
//!   ([`::service_common::validation_message::map_key_refusal_quoting`], the tree's one
//!   statement of a map-key clause). It carries the key shape's two length requirements and
//!   no expression: the report states the requirements that judgement applies;
//! * a key holding a character tags may not hold, or sitting under the prefix AWS reserves,
//!   takes the TAGGING surface's own sentence for that ground
//!   ([`crate::state::tag_key_refusal`]) — the same sentence the tag write and the untag
//!   state, because it is one rule about one alphabet wherever a key is submitted.
//!
//! Shared by every operation whose input carries a `TagMap` beside the resource it creates
//! (`CreateApi`, `CreateGraphqlApi`, `CreateChannelNamespace`, `CreateDomainName`), so one
//! unusable key is refused one way whichever resource the call mints.

use std::collections::HashMap;

use ::aws_smithy_schema_server::constraints::ViolationKind;

use super::{TAG_KEY_MAX_LEN, TAG_KEY_MIN_LEN};

/// The member AppSync states a create's tag map in: the tags the call ADDS, which is the map
/// its tagging judgement is made over rather than the request member they arrived on.
pub const ADDED_TAGS_MEMBER: &str = "addedTags";

/// Whether `key` is as long as a `TagKey` has to be: between [`TAG_KEY_MIN_LEN`] and
/// [`TAG_KEY_MAX_LEN`] characters, which is what `@length` counts on a string.
fn tag_key_length_admitted(key: &str) -> bool {
    (TAG_KEY_MIN_LEN..=TAG_KEY_MAX_LEN).contains(&key.chars().count())
}

/// The refusal text for a create whose `tags` carry a key no tag could be addressed by, or
/// `None` for a map whose every key is one — a request carrying no tags at all included.
///
/// A key outside `TagKey`'s declared `@length` states the report at the added-tags member:
/// ONE clause whatever key got it wrong and however many keys did, which is what a clause
/// about map keys states — the requirements are the key shape's whole declared set as the
/// judgement applies it, not the one bound a key crossed.
///
/// The map is quoted the way a clause quotes one — `{<key>=<value>, …}` in KEY order
/// ([`::service_common::validation::rendered_map_in_key_order`]) — because the map reaches a
/// handler as the built input's own unordered map, so the order the request wrote its entries
/// in is not there to state. A rendering past the largest value one clause quotes leaves the
/// clause without its value half rather than growing the answer with the request.
///
/// Every OTHER ground a key can be refused on — a character tags may not hold, the prefix
/// AWS reserves — takes the tagging surface's own sentence for it
/// ([`super::tag_key_refusal`]), and is stated after the report: a key the length rule
/// already refuses is not diagnosed twice. The keys are weighed in KEY order, so a map
/// getting two of them wrong is refused the same way on every call.
pub fn added_tags_refusal(tags: Option<&HashMap<String, String>>) -> Option<String> {
    let tags = tags?;
    if let Some(report) = added_tags_length_report(tags) {
        return Some(report);
    }
    let mut keys: Vec<&str> = tags.keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys.into_iter().find_map(super::tag_key_refusal)
}

/// The report for a `tags` map carrying a key outside `TagKey`'s declared `@length`, or
/// `None` when every key is inside it (see [`added_tags_refusal`]).
fn added_tags_length_report(tags: &HashMap<String, String>) -> Option<String> {
    if tags.keys().all(|key| tag_key_length_admitted(key)) {
        return None;
    }
    let entries: Vec<(&str, String)> = tags
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    let quoted = ::service_common::validation::rendered_map_in_key_order(&entries);
    Some(
        ::service_common::validation_message::map_key_refusal_quoting(
            ADDED_TAGS_MEMBER,
            quoted.as_deref(),
            TAG_KEY_MIN_LEN as i64,
            TAG_KEY_MAX_LEN as i64,
            // No expression: the report this surface states lists the length requirements
            // alone (see the module docs).
            None,
        ),
    )
}

/// The minimum length of a `TagValue`: the shape declares `min: 0`, so the empty string is
/// a value a tag may carry (`smithy_query(query="shape", shape="TagValue")`).
pub const TAG_VALUE_MIN_LEN: usize = 0;

/// The maximum length of a `TagValue` ([`TAG_VALUE_MIN_LEN`]).
pub const TAG_VALUE_MAX_LEN: usize = 256;

/// The report a refusal states for a tag whose VALUE is outside `TagValue`'s declared
/// `@length`, over the map `quoted` the call carried — or `None` when the map the clause
/// would quote is not in hand, which leaves the refusal to the clause the validating walk
/// built for the ENTRY.
///
/// The value shape's constraints are checked by that walk ON EACH ENTRY and reported at the
/// entry (`<map member>.<key>`) with the one bound that was crossed, where AppSync reports
/// them at the member it names the added tags by ([`ADDED_TAGS_MEMBER`]), quoting the whole
/// map that member held and listing the value shape's WHOLE declared set
/// ([`::service_common::validation_message::map_value_set_requirement`], the tree's one
/// statement of a map-value clause) — so one offending map is ONE validation error however
/// many of its entries got it wrong.
pub fn added_tags_value_report(quoted: Option<&str>) -> Option<String> {
    let requirements = [
        ::service_common::validation_message::requirement(ViolationKind::MaxLength(
            TAG_VALUE_MAX_LEN as i64,
        )),
        ::service_common::validation_message::requirement(ViolationKind::MinLength(
            TAG_VALUE_MIN_LEN as i64,
        )),
    ];
    let clause = format!(
        "Value '{}' at '{ADDED_TAGS_MEMBER}' failed to satisfy constraint: {}",
        quoted?,
        ::service_common::validation_message::map_value_set_requirement(&requirements),
    );
    ::service_common::validation_message::envelope_over(&[clause])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The report a refusal states for the map `quoted`.
    fn expected(quoted: &str) -> String {
        format!(
            "1 validation error detected: Value '{quoted}' at '{ADDED_TAGS_MEMBER}' failed to \
             satisfy constraint: Map keys must satisfy constraint: [Member must have length \
             less than or equal to {TAG_KEY_MAX_LEN}, Member must have length greater than or \
             equal to {TAG_KEY_MIN_LEN}]"
        )
    }

    /// `pairs` as a tag map.
    fn tags(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    /// One row of the refused table: what it exercises, the map's entries, and the map as
    /// the clause quotes it.
    type Row<'a> = (&'a str, Vec<(&'a str, &'a str)>, &'a str);

    /// RULE: a key outside the key shape's declared `@length` refuses the create, with the
    /// report naming the added-tags member, quoting the submitted map in key order and
    /// listing both length requirements.
    ///
    /// The rows differ along WHICH bound the key crosses (the minimum, with the empty key,
    /// and the maximum, one character past it and far past it), how many entries the map
    /// holds, and whether the offending key sits beside well-formed ones.
    #[test]
    fn a_key_outside_the_declared_length_states_the_added_tags_report() {
        let one_past = "k".repeat(TAG_KEY_MAX_LEN + 1);
        let far_past = "k".repeat(TAG_KEY_MAX_LEN * 3);
        let rows: &[Row<'_>] = &[
            (
                "the empty key alone",
                vec![("", "empty-key")],
                "{=empty-key}",
            ),
            (
                "the empty key beside a well-formed one",
                vec![("", "none"), ("stage", "beta")],
                "{=none, stage=beta}",
            ),
            (
                "a key one character past the maximum",
                vec![(one_past.as_str(), "v")],
                &format!("{{{one_past}=v}}"),
            ),
            (
                "a key far past the maximum",
                vec![(far_past.as_str(), "v")],
                &format!("{{{far_past}=v}}"),
            ),
        ];
        for (case, pairs, quoted) in rows {
            let refusal = added_tags_refusal(Some(&tags(pairs)));
            assert_eq!(
                refusal.as_deref(),
                Some(expected(quoted).as_str()),
                "case {case:?}: expected the added-tags report, got {refusal:?}"
            );
        }
    }

    /// RULE's other half: a map whose keys are all inside the declared bounds — each
    /// published bound included — is nothing to refuse, and nor is a request carrying no
    /// tags.
    #[test]
    fn a_key_inside_the_declared_length_is_not_refused() {
        let shortest = "k".repeat(TAG_KEY_MIN_LEN);
        let longest = "k".repeat(TAG_KEY_MAX_LEN);
        let rows: &[(&str, Option<HashMap<String, String>>)] = &[
            ("no tags at all", None),
            ("the shortest key the bound admits", Some(tags(&[(shortest.as_str(), "v")]))),
            ("the longest key the bound admits", Some(tags(&[(longest.as_str(), "v")]))),
            (
                "several well-formed keys, one with an empty value",
                Some(tags(&[("stage", "beta"), ("team", "orders"), ("note", "")])),
            ),
        ];
        for (case, tags) in rows {
            let refusal = added_tags_refusal(tags.as_ref());
            assert!(
                refusal.is_none(),
                "case {case:?}: expected no refusal, got {refusal:?}"
            );
        }
    }
}
