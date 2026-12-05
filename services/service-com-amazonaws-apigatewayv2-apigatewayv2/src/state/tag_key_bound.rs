// SPDX-License-Identifier: CC0-1.0

//! The length a TAG KEY a request writes has to fall in, and the report a request carrying a
//! key outside it is refused with.
//!
//! `Tags` is "a map whose key is `__string`" (`smithy_query(query="shape", shape="Tags")`),
//! so the model declares no constraint on a key at all and no walk ahead of a handler
//! reports one — a map's keys are in any case the one constraint class such a walk treats as
//! a path segment rather than as a constrained leaf. A tag key IS bounded, though: AWS
//! publishes a maximum of 128 characters for one, and an entry needs a key to be an entry,
//! so the window a key falls in is 1 to 128 characters. Every operation of this service that
//! WRITES a tag collection holds its keys to that window here, in one place, so the
//! tag-plane write and the creates that carry a collection of their own cannot disagree
//! about which keys are storable or about the words a refusal carries.
//!
//! The REFUSAL is the validation report over the member the service names the written tags
//! in, quoting the map the request carried and listing what a key of it has to satisfy —
//! built by [`::service_common::validation_message::map_key_refusal_quoting`], the tree's one
//! statement of a map-key clause, over the map as
//! [`::service_common::validation::rendered_map_in_key_order`] quotes one. It lists the two
//! length requirements and no expression: the alphabet AWS publishes for a tag key is not
//! part of the report this surface states.
//!
//! WHO states the report decides the MEMBER it names. The ARN-addressed tag plane is fronted
//! by the resource-tagging layer, which states the tags the call ADDS
//! ([`ADDED_TAGS_MEMBER`]) rather than the member they arrived on — the one place this
//! service's wording is not a member of its own model. A CREATE that carries a collection of
//! its own states the member the collection arrived in ([`TAGS_MEMBER`]).
//!
//! A child module of [`super`] rather than more of that file: the bound and its report are
//! one concern, and the operations that need them reach them as they reach everything else
//! there.

use std::collections::HashMap;

/// The member path the TAG-PLANE WRITE's report names.
///
/// `TagResource` takes its collection as the `Tags` member of its own request
/// (`smithy_query(query="operation", operation="TagResource")`), and the service states the
/// tags the call ADDS to the resource rather than the member they arrived on — the same
/// member every other API Gateway surface's tag write states, which is not that member's
/// wire spelling, so the path each writer states is carried beside the writer.
pub const ADDED_TAGS_MEMBER: &str = "addedTags";

/// The member path a writer that carries its own tag collection names: the member the
/// collection arrived in, as the wire spells it (`tags` on every create of a taggable
/// resource).
pub const TAGS_MEMBER: &str = "tags";

/// The fewest characters a tag key carries: an entry needs a key to be an entry, so the
/// empty string names no tag.
pub const MIN_TAG_KEY_LEN: usize = 1;

/// The most characters a tag key carries — the 128-character maximum AWS publishes for a tag
/// key.
pub const MAX_TAG_KEY_LEN: usize = 128;

/// Whether `key` is as long as a tag key has to be.
///
/// Counted in CHARACTERS rather than bytes, which is what a length requirement counts on a
/// string, so a key of non-ASCII letters is bounded by how many letters it has.
fn key_length_admitted(key: &str) -> bool {
    (MIN_TAG_KEY_LEN..=MAX_TAG_KEY_LEN).contains(&key.chars().count())
}

/// `Ok(())`, or the report a request whose tag collection carries a key outside the window
/// is refused with — the message for the operation's `BadRequestException`.
///
/// `member` is the path the report names. The ARN-addressed tag plane is fronted by the
/// resource-tagging layer, which states the tags the call ADDS ([`ADDED_TAGS_MEMBER`]); a
/// create states the member its own collection arrived in ([`TAGS_MEMBER`]). A request that
/// carries no collection at all names no key, so it has nothing to refuse. Called BEFORE
/// anything is minted or written, so a refused request leaves no tag behind.
///
/// ONE clause for the map member whatever key got it wrong and however many keys did, which
/// is what a clause about map keys states, and the clause quotes the WHOLE map the request
/// carried — in key order, because the map reaches a handler as the built input's own
/// unordered map, so the order the request wrote its entries in is not there to state.
pub fn validate_tag_keys(
    member: &str,
    tags: Option<&HashMap<String, String>>,
) -> Result<(), String> {
    let Some(tags) = tags else {
        return Ok(());
    };
    if tags.keys().all(|key| key_length_admitted(key)) {
        return Ok(());
    }
    let entries: Vec<(&str, String)> = tags
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    let quoted = ::service_common::validation::rendered_map_in_key_order(&entries);
    Err(
        ::service_common::validation_message::map_key_refusal_quoting(
            member,
            quoted.as_deref(),
            MIN_TAG_KEY_LEN as i64,
            MAX_TAG_KEY_LEN as i64,
            // No expression: the report this surface states lists the length requirements
            // alone (see the module docs).
            None,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The report a refusal states over the map `quoted`: the validation sentence, naming the
    /// member the collection was written through.
    fn expected(member: &str, quoted: &str) -> String {
        format!(
            "1 validation error detected: Value '{quoted}' at '{member}' failed to satisfy \
             constraint: Map keys must satisfy constraint: [Member must have length less than \
             or equal to {MAX_TAG_KEY_LEN}, Member must have length greater than or equal to \
             {MIN_TAG_KEY_LEN}]"
        )
    }

    /// `pairs` as a tag collection.
    fn tags(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    /// One refused row: what it exercises, the collection's entries, and the map as the
    /// report quotes it.
    type RefusedRow<'a> = (&'a str, Vec<(&'a str, &'a str)>, String);

    /// One admitted-or-not row: what it exercises, the collection, and whether it is storable.
    type AdmissionRow<'a> = (&'a str, Option<HashMap<String, String>>, bool);

    /// RULE: a key outside the window refuses the write, with the report naming the member
    /// the collection was written through, quoting the submitted map in key order and listing
    /// both length requirements.
    ///
    /// The rows differ along WHICH bound the key crosses (the minimum, with the empty key,
    /// and the maximum, one character past it and far past it), how many entries the map
    /// holds, and whether the offending key sits beside a storable one.
    #[test]
    fn a_key_outside_the_window_states_the_map_key_report() {
        let one_past = "k".repeat(MAX_TAG_KEY_LEN + 1);
        let far_past = "k".repeat(MAX_TAG_KEY_LEN * 3);
        let rows: Vec<RefusedRow<'_>> = vec![
            (
                "the empty key alone",
                vec![("", "empty-key")],
                "{=empty-key}".to_string(),
            ),
            (
                "the empty key beside a storable one",
                vec![("", "none"), ("team", "payments")],
                "{=none, team=payments}".to_string(),
            ),
            (
                "a key one character past the maximum",
                vec![(one_past.as_str(), "v")],
                format!("{{{one_past}=v}}"),
            ),
            (
                "a key far past the maximum",
                vec![(far_past.as_str(), "v")],
                format!("{{{far_past}=v}}"),
            ),
            (
                "an offending key beside a storable one",
                vec![("env", "staging"), (one_past.as_str(), "over")],
                format!("{{env=staging, {one_past}=over}}"),
            ),
        ];
        for (case, pairs, quoted) in rows {
            let refusal = validate_tag_keys(ADDED_TAGS_MEMBER, Some(&tags(&pairs)));
            assert_eq!(
                refusal,
                Err(expected(ADDED_TAGS_MEMBER, &quoted)),
                "case {case:?}: expected the map-key report"
            );
        }
    }

    /// A CREATE states the same report at the member its own collection arrived in.
    #[test]
    fn a_creates_own_refusal_states_the_report_at_its_own_member() {
        let refusal = validate_tag_keys(TAGS_MEMBER, Some(&tags(&[("", "empty-key")])));
        assert_eq!(
            refusal,
            Err(expected(TAGS_MEMBER, "{=empty-key}")),
            "case \"a create carrying the empty key\": expected the report at that member"
        );
    }

    /// RULE's other half: a collection whose keys are all inside the window — each published
    /// bound included — is nothing to refuse, and nor is a request carrying no collection.
    #[test]
    fn a_key_inside_the_window_is_not_refused() {
        let shortest = "k".repeat(MIN_TAG_KEY_LEN);
        let longest = "k".repeat(MAX_TAG_KEY_LEN);
        // A key of non-ASCII letters is counted in letters, so as many of them as the
        // maximum admits is storable and one more is not.
        let accented = "é".repeat(MAX_TAG_KEY_LEN);
        let over_accented = "é".repeat(MAX_TAG_KEY_LEN + 1);
        let rows: Vec<AdmissionRow<'_>> = vec![
            ("no collection at all", None, true),
            ("the empty collection", Some(HashMap::new()), true),
            (
                "the shortest key the window admits",
                Some(tags(&[(shortest.as_str(), "v")])),
                true,
            ),
            (
                "the longest key the window admits",
                Some(tags(&[(longest.as_str(), "v")])),
                true,
            ),
            (
                "a non-ASCII key at the maximum",
                Some(tags(&[(accented.as_str(), "v")])),
                true,
            ),
            (
                "a non-ASCII key past the maximum",
                Some(tags(&[(over_accented.as_str(), "v")])),
                false,
            ),
            (
                "several storable keys, one with an empty value",
                Some(tags(&[("team", "payments"), ("note", "")])),
                true,
            ),
        ];
        for (case, collection, storable) in rows {
            let refusal = validate_tag_keys(ADDED_TAGS_MEMBER, collection.as_ref());
            assert_eq!(
                refusal.is_ok(),
                storable,
                "case {case:?}: expected storable {storable}, got {refusal:?}"
            );
            let through_a_create = validate_tag_keys(TAGS_MEMBER, collection.as_ref());
            assert_eq!(
                through_a_create.is_ok(),
                storable,
                "case {case:?}: expected a create to admit exactly what the tag plane does, got \
                 {through_a_create:?}"
            );
        }
    }
}
