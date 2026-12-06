// SPDX-License-Identifier: CC0-1.0

//! The TAGS an ECS target's parameters carry, and what this service holds them to — which
//! is not what the model's tag shapes declare.
//!
//! `EcsParameters$Tags` is "the metadata that you apply to the task to help you categorize
//! and organize them. Each tag consists of a key and an optional value, both of which you
//! define" (`smithy_query(query="shape",
//! shape="com.amazonaws.scheduler#EcsParameters")`), and it is a LIST of string-to-string
//! maps, each map one tag of the run ([`super::ecs_run_task`]). The model reaches those
//! maps through the shapes its own tagging API uses (`Tags` -> `TagMap`, whose key and
//! value target `TagKey` and `TagValue`), so the bounds those two shapes declare for a
//! SCHEDULE GROUP's tags are inherited by a member they say nothing about: an ECS task's
//! tags are handed on to `RunTask`, and what this service holds them to is its own:
//!
//! * a tag VALUE is held to no length at all. A value of 256 and a value of 257 characters
//!   are both stored and read back unchanged, so the `TagValue` maximum is not a bound on
//!   this member;
//! * a tag KEY may not exceed 128 characters, and a request carrying a longer one is
//!   refused with the service's OWN sentence ([`ECS_TAG_KEY_CHARACTERS`]) rather than with
//!   the boundary's constraint clause;
//! * the NUMBER of tags stays the member's own modelled bound (`@length max 50`), stated in
//!   the boundary's own clause ([`too_many_tags`]), because that bound is on the member the
//!   request carries rather than on a shape it borrows.
//!
//! So the member carries `skip_validation` in [`crate::ops::types::shared_types`] — the
//! boundary walk judges it not at all — and this module is what takes its place, applied by
//! the two operations that WRITE a schedule, so an update cannot move a stored schedule onto
//! tags a create would have refused. A target carrying no ECS parameters, or ECS parameters
//! carrying no tags, is subject to nothing here.
//!
//! The refusal is the 400 `ValidationException` the whole write surface takes for a request
//! it will not store.

use ::std::collections::HashMap;

use ::aws_smithy_schema_server::constraints::ViolationKind;
use ::service_common::validation::{rendered_list, rendered_map_in_key_order};
use ::service_common::validation_message::{collection_clause, envelope_over, requirement};

use crate::ops::types::Target;

/// The longest key this service takes for one of those tags, in characters.
///
/// The cap is the service's own and is stated in its own sentence
/// ([`ecs_tag_key_refusal`]), not in a constraint clause: a 128-character key is accepted
/// and read back intact, and a 129-character one is refused.
const ECS_TAG_KEY_CHARACTERS: usize = 128;

/// How many tags the member itself admits: `EcsParameters$Tags` is `@length max 50`
/// (`smithy_query(query="shape", shape="com.amazonaws.scheduler#EcsParameters")`).
///
/// A bound on the member the request carries, so it is stated the way the boundary states
/// one — unlike the key and value bounds of the tag shapes the member borrows, which this
/// service does not apply.
const MAX_ECS_TAGS: i64 = 50;

/// The member path a clause about those tags names them by: the path the validating walk
/// reports a member of `Target$EcsParameters` at.
const ECS_TAGS_MEMBER_PATH: &str = "target.ecsParameters.tags";

/// How this service states a tag key past the cap: the sentence names the cap and nothing of
/// the key — the objection is to the length, and the request carries the key.
fn ecs_tag_refusal() -> String {
    format!("ECS tag key must not exceed {ECS_TAG_KEY_CHARACTERS} characters.")
}

/// One tag map as a clause quotes it: `{<key>=<value>, …}`, entries in key order, which is
/// the one rendering of a submitted map this tree has
/// (`service_common::validation::rendered_map_in_key_order`).
fn rendered_tag(tag: &HashMap<String, String>) -> Option<String> {
    let entries: Vec<(&str, String)> = tag
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    rendered_map_in_key_order(&entries)
}

/// The whole member as a clause quotes it: the list the caller sent, rendered the way a list
/// of maps reads, in the order the request carried its elements.
///
/// `None` where a rendering is past the largest value a clause quotes, which leaves the
/// clause stating no value at all — the same fail-safe the shared renderer takes, so one
/// request can never size the message it is refused with.
fn rendered_tags(tags: &[HashMap<String, String>]) -> Option<String> {
    let rendered: Vec<String> = tags
        .iter()
        .map(rendered_tag)
        .collect::<Option<Vec<String>>>()?;
    Some(rendered_list(
        &rendered.iter().map(String::as_str).collect::<Vec<&str>>(),
    ))
}

/// The refusal a request carrying more tags than the member admits earns: the boundary's own
/// counted envelope and clause, over the requirement the framework words for that bound, so
/// the sentence is the one the walk would have stated had it judged the member.
fn too_many_tags(tags: &[HashMap<String, String>]) -> String {
    let clause = collection_clause(
        ECS_TAGS_MEMBER_PATH,
        rendered_tags(tags).as_deref(),
        &requirement(ViolationKind::MaxLength(MAX_ECS_TAGS)),
    );
    envelope_over(::std::slice::from_ref(&clause)).unwrap_or(clause)
}

/// Refuse an ECS target whose task tags are outside what this service takes; `None` for
/// every other target, including one whose tag VALUES are of any length at all.
///
/// The number of tags is judged first, because it is the member's own modelled bound and the
/// boundary would have judged it before anything inside the member; the key cap is the
/// service's own and follows. A key is measured in CHARACTERS, as the sentence states it.
pub(crate) fn ecs_tags_violation(target: &Target) -> Option<String> {
    let tags = target.ecs_parameters.as_ref()?.tags.as_deref()?;
    if tags.len() > MAX_ECS_TAGS as usize {
        return Some(too_many_tags(tags));
    }
    tags.iter()
        .flat_map(HashMap::keys)
        .any(|key| key.chars().count() > ECS_TAG_KEY_CHARACTERS)
        .then(ecs_tag_refusal)
}

#[cfg(test)]
mod tests {
    //! The rules this module owns, over a SET of tag sets rather than the one recorded
    //! request. The same rules are driven through real requests, on both operations that
    //! write a schedule, in `tests/all/ecs_target_tags.rs`.

    use super::*;
    use crate::ops::types::EcsParameters;

    /// A target whose ECS parameters carry `tags`.
    fn ecs_target(tags: Option<Vec<HashMap<String, String>>>) -> Target {
        Target {
            arn: "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly".to_string(),
            role_arn: "arn:aws:iam::000000000000:role/r".to_string(),
            ecs_parameters: Some(EcsParameters {
                task_definition_arn: "arn:aws:ecs:eu-west-2:000000000000:task-definition/t:1"
                    .to_string(),
                tags,
                ..EcsParameters::default()
            }),
            ..Target::default()
        }
    }

    /// One tag.
    fn tag(key: &str, value: &str) -> HashMap<String, String> {
        HashMap::from([(key.to_string(), value.to_string())])
    }

    /// RULE: a key is admitted up to the cap and refused past it, whatever the value beside
    /// it is — the rows differ along the key's length either side of the cap, along which
    /// tag of the list carries the offending key, and along the value's own length.
    #[test]
    fn a_tag_key_is_admitted_up_to_the_cap_and_refused_past_it() {
        // (case, the tags, whether the key cap refuses them)
        type KeyRow = (String, Vec<HashMap<String, String>>, bool);
        let rows: Vec<KeyRow> = vec![
            ("no tags at all".to_string(), vec![], false),
            (
                "a key one short of the cap".to_string(),
                vec![tag(&"k".repeat(ECS_TAG_KEY_CHARACTERS - 1), "team-a")],
                false,
            ),
            (
                "a key at the cap".to_string(),
                vec![tag(&"k".repeat(ECS_TAG_KEY_CHARACTERS), "team-a")],
                false,
            ),
            (
                "a key one past the cap".to_string(),
                vec![tag(&"k".repeat(ECS_TAG_KEY_CHARACTERS + 1), "team-a")],
                true,
            ),
            (
                "a key far past the cap".to_string(),
                vec![tag(&"k".repeat(ECS_TAG_KEY_CHARACTERS * 8), "team-a")],
                true,
            ),
            (
                "a later tag of the list carrying the long key".to_string(),
                vec![
                    tag("costcentre", "cc-1"),
                    tag(&"k".repeat(ECS_TAG_KEY_CHARACTERS + 1), "team-a"),
                ],
                true,
            ),
            (
                "the long key beside a value of its own length".to_string(),
                vec![tag(
                    &"k".repeat(ECS_TAG_KEY_CHARACTERS + 1),
                    &"v".repeat(ECS_TAG_KEY_CHARACTERS + 1),
                )],
                true,
            ),
            (
                "a cap's worth of multi-byte characters, which is a cap on CHARACTERS"
                    .to_string(),
                vec![tag(&"é".repeat(ECS_TAG_KEY_CHARACTERS), "team-a")],
                false,
            ),
            (
                "one multi-byte character past the cap".to_string(),
                vec![tag(&"é".repeat(ECS_TAG_KEY_CHARACTERS + 1), "team-a")],
                true,
            ),
        ];

        for (case, tags, refused) in rows {
            let violation = ecs_tags_violation(&ecs_target(Some(tags)));
            let expected = refused.then(ecs_tag_refusal);
            assert_eq!(
                violation, expected,
                "case {case:?}: expected {expected:?}, got {violation:?}"
            );
        }
    }

    /// RULE: a tag VALUE is held to no length at all — the rows span the lengths the
    /// recorded behaviour covers and well past them.
    #[test]
    fn a_tag_value_is_held_to_no_length() {
        for length in [0_usize, 1, 255, 256, 257, 1024, 8192] {
            let tags = vec![tag("costcentre", &"v".repeat(length))];
            let violation = ecs_tags_violation(&ecs_target(Some(tags)));
            assert!(
                violation.is_none(),
                "case \"a value of {length} characters\": expected it admitted, got \
                 {violation:?}"
            );
        }
    }

    /// RULE: the NUMBER of tags is the member's own modelled bound, stated in the clause the
    /// boundary would have stated — and a target with no ECS parameters at all is subject to
    /// nothing here.
    #[test]
    fn the_number_of_tags_keeps_the_members_own_modelled_bound() {
        let within: Vec<HashMap<String, String>> = (0..MAX_ECS_TAGS)
            .map(|index| tag(&format!("k{index}"), "v"))
            .collect();
        let violation = ecs_tags_violation(&ecs_target(Some(within.clone())));
        assert!(
            violation.is_none(),
            "case \"the maximum number of tags\": expected it admitted, got {violation:?}"
        );

        let mut past = within;
        past.push(tag("one-too-many", "v"));
        let violation = ecs_tags_violation(&ecs_target(Some(past.clone())));
        let expected = format!(
            "1 validation error detected: Value '{}' at '{ECS_TAGS_MEMBER_PATH}' failed to \
             satisfy constraint: Member must have length less than or equal to {MAX_ECS_TAGS}",
            rendered_tags(&past).expect("51 one-entry tags render inside the clause ceiling")
        );
        assert_eq!(
            violation.as_deref(),
            Some(expected.as_str()),
            "case \"one tag past the maximum\": expected {expected:?}, got {violation:?}"
        );

        // A target of another kind entirely, and an ECS target stating no tags.
        for (case, target) in [
            (
                "a queue target",
                Target {
                    arn: "arn:aws:sqs:eu-west-2:000000000000:q".to_string(),
                    role_arn: "arn:aws:iam::000000000000:role/r".to_string(),
                    ..Target::default()
                },
            ),
            ("an ECS target stating no tags", ecs_target(None)),
        ] {
            let violation = ecs_tags_violation(&target);
            assert!(
                violation.is_none(),
                "case {case:?}: expected it admitted, got {violation:?}"
            );
        }
    }
}
