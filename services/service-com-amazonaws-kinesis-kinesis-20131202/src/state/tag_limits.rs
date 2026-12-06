// SPDX-License-Identifier: CC0-1.0

//! The two tag rules no boundary walk applies, and the sentence each is refused with: the
//! per-resource tag CEILING, and the `@length` bounds a tag KEY has to satisfy.
//!
//! Both hold for every tagged resource of this service — a stream, a channel, a queue and a
//! stream consumer each carry ONE stored tag set — so each is worded once here rather than in
//! each operation that writes one of those sets.
//!
//! The ceiling is a RUNTIME rule: the `TagMap` shape is `@length 1..200`
//! (`smithy_query(query="shape",shape="com.amazonaws.kinesis#TagMap")`), while a resource may
//! carry far fewer tags than that, so the walk admits a request the service still refuses. The
//! refusal names the resource the assignment addressed and the account it lives under, both
//! taken from the request and this service's own state.
//!
//! A tag KEY is the one constrained leaf no walk ahead of a handler reports at all: the
//! validating walk treats a map's key as a path SEGMENT rather than as a value of the key
//! shape (`vendor/smithy-schema-server/src/constraints.rs`), so nothing is checked against
//! `TagKey`'s own `@length` before a handler runs and the handler applies it. The clause is
//! the shared one (`service_common::validation_message::map_key_refusal_quoting`): AWS's
//! envelope, stated at the MAP member, quoting the map the request carried and listing what a
//! key has to satisfy — so a request refused for its key reads exactly like one refused for
//! its value.

use ::std::collections::HashMap;

/// The fewest characters a tag key carries: `TagKey` is `@length 1..128`
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#TagMap")` -> key `TagKey`,
/// `@length min 1 max 128`).
const TAG_KEY_MIN_LENGTH: i64 = 1;

/// The most characters a tag key carries ([`TAG_KEY_MIN_LENGTH`] names the source).
const TAG_KEY_MAX_LENGTH: i64 = 128;

/// How an assignment that would leave a resource carrying more tags than one may carry is
/// refused.
///
/// FIXED text apart from `resource_arn` — the resource the assignment addressed — the account
/// it lives under, and the ceiling itself: the count the assignment would have reached is not
/// part of it, because the rule is the ceiling and not the overshoot.
///
/// ONE sentence for the one rule: `CreateStream`, `AddTagsToStream`, `TagResource`,
/// `CreateChannel`, `CreateQueue` and `RegisterStreamConsumer` all write a stored tag set, so
/// they refuse the ceiling identically rather than each wording it.
pub fn tag_ceiling_message(resource_arn: &str, ceiling: usize) -> String {
    format!(
        "Failed to add tags to resource {resource_arn} under account {} because a given \
         resource cannot have more than {ceiling} tags associated with it.",
        ::engine::emulator_account_id()
    )
}

/// How a tag assignment whose KEYS are not all inside `TagKey`'s declared length is refused,
/// and `None` when every key of `tags` is inside it.
///
/// `member_path` is the map member as a clause names it — the lowerCamel path the validating
/// walk would have reported a violation of that member at — so a clause about a key names the
/// member a clause about a value names.
///
/// ONE clause however many keys are outside the bound: it names the member, the map and what a
/// key has to satisfy, which is the same sentence for every offending key, so one offending
/// map is one validation error. The map is quoted in KEY order
/// (`service_common::validation::rendered_map_in_key_order`), which is the one order a handler
/// holding the built input can state — and the shared rendering declines to quote a map larger
/// than one clause may carry, which leaves the clause stating the member and the requirement
/// alone.
pub fn tag_map_key_refusal(member_path: &str, tags: &HashMap<String, String>) -> Option<String> {
    // `@length` counts a string's CHARACTERS, which is what the walk counts for every other
    // member of this service.
    let outside = |key: &String| {
        let length = i64::try_from(key.chars().count()).unwrap_or(i64::MAX);
        !(TAG_KEY_MIN_LENGTH..=TAG_KEY_MAX_LENGTH).contains(&length)
    };
    if !tags.keys().any(outside) {
        return None;
    }
    let entries: Vec<(&str, String)> = tags
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    let quoted = ::service_common::validation::rendered_map_in_key_order(&entries);
    Some(
        ::service_common::validation_message::map_key_refusal_quoting(
            member_path,
            quoted.as_deref(),
            TAG_KEY_MIN_LENGTH,
            TAG_KEY_MAX_LENGTH,
            // `TagKey` declares no `@pattern`, so a key has only its length to satisfy and
            // the bracketed list names nothing more.
            None,
        ),
    )
}

/// The member path a clause about the `Tags` member of a tagging request names: the
/// lowerCamel spelling the validating walk reports a violation of a top-level member at
/// (`aws_smithy_schema_server::constraints::path`).
pub const TAGS_MEMBER_PATH: &str = "tags";

#[cfg(test)]
mod tests {
    use super::*;

    /// One key at each published bound, one past each of them, and a key carrying multi-byte
    /// characters — which `@length` counts as the characters they are, not as their bytes.
    #[test]
    fn a_key_outside_the_declared_length_is_refused_and_one_inside_it_is_not() {
        // (case, the key, whether it is refused). The bounds are the model's:
        // `smithy_query(query="shape",shape="com.amazonaws.kinesis#TagMap")` declares the key
        // shape `TagKey` as `@length 1..128`.
        let rows: [(&str, String, bool); 6] = [
            ("a one-character key", "k".to_string(), false),
            ("a key at the maximum", "k".repeat(128), false),
            ("a key one past the maximum", "k".repeat(129), true),
            ("an empty key", String::new(), true),
            (
                "a multi-byte key of 128 characters",
                "é".repeat(128),
                false,
            ),
            ("a multi-byte key of 129 characters", "é".repeat(129), true),
        ];

        for (case, key, refused) in rows {
            let tags = HashMap::from([(key.clone(), "v".to_string())]);
            let stated = tag_map_key_refusal(TAGS_MEMBER_PATH, &tags);
            assert_eq!(
                stated.is_some(),
                refused,
                "case {case:?}: expected refused={refused}, got {stated:?}"
            );
            if let Some(message) = stated {
                assert_eq!(
                    message,
                    format!(
                        "1 validation error detected: Value '{{{key}=v}}' at 'tags' failed to \
                         satisfy constraint: Map keys must satisfy constraint: [Member must \
                         have length less than or equal to 128, Member must have length \
                         greater than or equal to 1]"
                    ),
                    "case {case:?}: expected the map-keys clause"
                );
            }
        }
    }

    /// The refusal is ONE clause quoting the whole map, whichever of its keys is at fault and
    /// however many of them are.
    #[test]
    fn the_refusal_quotes_the_whole_map_once() {
        let long = "k".repeat(129);
        let other = "z".repeat(140);
        let tags = HashMap::from([
            ("a".to_string(), "1".to_string()),
            (long.clone(), "2".to_string()),
            (other.clone(), "3".to_string()),
        ]);
        let message = tag_map_key_refusal(TAGS_MEMBER_PATH, &tags)
            .expect("two keys past the maximum are refused");
        assert_eq!(
            message,
            format!(
                "1 validation error detected: Value '{{a=1, {long}=2, {other}=3}}' at 'tags' \
                 failed to satisfy constraint: Map keys must satisfy constraint: [Member must \
                 have length less than or equal to 128, Member must have length greater than \
                 or equal to 1]"
            ),
            "expected one clause quoting the whole map, got {message:?}"
        );
    }

    /// The ceiling's sentence names the resource and the account, and nothing of the
    /// assignment that reached it.
    #[test]
    fn the_ceiling_names_the_resource_and_the_account() {
        let arn = super::super::stream_arn("us-west-2", "a-stream");
        assert_eq!(
            tag_ceiling_message(&arn, 50),
            format!(
                "Failed to add tags to resource {arn} under account {} because a given \
                 resource cannot have more than 50 tags associated with it.",
                ::engine::emulator_account_id()
            ),
            "expected the ceiling stated over the resource and the account"
        );
    }
}
