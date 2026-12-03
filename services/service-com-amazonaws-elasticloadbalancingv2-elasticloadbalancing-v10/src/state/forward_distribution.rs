// SPDX-License-Identifier: CC0-1.0

//! What a FORWARD action's own two configurations admit: the WEIGHT one of its target groups
//! may carry, and the stickiness that pins a client to one of them.
//!
//! Both are values of the action rather than of the distribution as a whole, and the model
//! states what each admits in the member's own documentation while declaring no error shape
//! and no constraint for either, so the boundary validator passes every value and this is
//! where they are judged:
//!
//! * `TargetGroupTuple$Weight` is "[t]he weight. The range is 0 to 999"
//!   (`smithy_query(query="shape",shape="TargetGroupTuple")`), so a weight outside that range
//!   is no share a forward can distribute by — the lowest of it gives a group no share at all,
//!   which is what drains one ([`super::check_forward_weights`] judges the total they leave),
//!   and nothing beyond the highest exists;
//! * `TargetGroupStickinessConfig$DurationSeconds` is "[t]he time period, in seconds, during
//!   which requests from a client should be routed to the same target group. The range is
//!   1-604800 seconds (7 days). You must specify this value when enabling target group
//!   stickiness" — two rules in one sentence: the range the period lies in, and that the
//!   period is REQUIRED of a configuration that turns stickiness on, since a pin with no
//!   period to hold is no pin.
//!
//! Judged wherever an action is SET — a rule's actions and a listener's default actions, on
//! the create that first stores them and on the modification that replaces them — so one
//! reading of each clause serves every operation that takes a forward, and a configuration one
//! operation refuses cannot be reached through another.

use crate::ops::types::Action;

/// The lowest weight a forward's target group may carry, from `TargetGroupTuple$Weight`: "the
/// range is 0 to 999". A group at it receives no share of the action's requests, which is how
/// one is drained while its siblings keep serving
/// (`crate::service::target_group_selection`).
pub const LOWEST_TARGET_GROUP_WEIGHT: i32 = 0;

/// The highest weight a forward's target group may carry, from the same sentence.
pub const HIGHEST_TARGET_GROUP_WEIGHT: i32 = 999;

/// The refusal a weight outside the range the member admits earns, in Elastic Load
/// Balancing's own wording.
///
/// Fixed text: the rule is the RANGE a weight lies in, so the sentence states that range and
/// not the value the request carried — the caller already knows which weight it sent, and what
/// it has to fix is which values the member takes.
pub const TARGET_GROUP_WEIGHT_MESSAGE: &str =
    "The weight for the target group must be between 1 and 999, inclusive";

/// Enforce that every weight STATED for a target group of a forward action of `actions` lies
/// inside the range the member admits.
///
/// A tuple that states no weight is carried at the documented default and so has no value to
/// judge ([`super::reported_forward_config`] is the one reading of that default, and this is
/// read off the request's own tuples so that an unstated weight is never refused). The
/// distribution the stated weights leave is the other question, and
/// [`super::check_forward_weights`] is the reading for it: a weight inside this range on every
/// group can still leave the action nothing to select.
pub fn check_forward_weight_range(actions: &[Action]) -> Result<(), String> {
    for action in actions
        .iter()
        .filter(|action| action.r#type == super::FORWARD_ACTION_TYPE)
    {
        let Some(config) = action.forward_config.as_ref() else {
            continue;
        };
        for weight in config
            .target_groups
            .iter()
            .flatten()
            .filter_map(|group| group.weight)
        {
            if !(LOWEST_TARGET_GROUP_WEIGHT..=HIGHEST_TARGET_GROUP_WEIGHT).contains(&weight) {
                return Err(TARGET_GROUP_WEIGHT_MESSAGE.to_string());
            }
        }
    }
    Ok(())
}

/// The shortest period a target group stickiness configuration may pin a client for, from
/// `TargetGroupStickinessConfig$DurationSeconds`: "the range is 1-604800 seconds (7 days)".
pub const LOWEST_STICKINESS_DURATION: i32 = 1;

/// The longest such period, from the same sentence — the seven days it spells out.
pub const HIGHEST_STICKINESS_DURATION: i32 = 604_800;

/// The refusal a configuration that enables target group stickiness without stating the
/// period to pin a client for earns, in Elastic Load Balancing's own wording.
///
/// Fixed text naming what has to be there: the rule is about the member's ABSENCE — "you must
/// specify this value when enabling target group stickiness" — so there is no value of the
/// request to state.
pub const STICKINESS_DURATION_REQUIRED_MESSAGE: &str =
    "You must provide a duration when enabling target group stickiness";

/// The refusal a stated period outside the range the member admits earns. Fixed text stating
/// that range, exactly as the weight's own refusal states its own.
pub const STICKINESS_DURATION_RANGE_MESSAGE: &str = "The stickiness duration must be between \
     1 and 604800 seconds, inclusive";

/// Enforce both clauses of that sentence for every forward action of `actions`: a
/// configuration that turns stickiness ON states the period, and a stated period lies inside
/// the range the member admits.
///
/// A configuration that turns stickiness off, or states nothing about it, pins no client and
/// needs no period — "[i]ndicates whether target group stickiness is enabled", with the
/// absence of the member meaning the default
/// ([`super::DEFAULT_TARGET_GROUP_STICKINESS`]) — so neither clause is read against it.
pub fn check_target_group_stickiness(actions: &[Action]) -> Result<(), String> {
    for action in actions
        .iter()
        .filter(|action| action.r#type == super::FORWARD_ACTION_TYPE)
    {
        let Some(stickiness) = action
            .forward_config
            .as_ref()
            .and_then(|config| config.target_group_stickiness_config.as_ref())
        else {
            continue;
        };
        if let Some(duration) = stickiness.duration_seconds {
            if !(LOWEST_STICKINESS_DURATION..=HIGHEST_STICKINESS_DURATION).contains(&duration) {
                return Err(STICKINESS_DURATION_RANGE_MESSAGE.to_string());
            }
            continue;
        }
        if stickiness.enabled == Some(true) {
            return Err(STICKINESS_DURATION_REQUIRED_MESSAGE.to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{ForwardActionConfig, TargetGroupStickinessConfig, TargetGroupTuple};

    /// The stickiness a row configures: whether it is enabled, and the period it states.
    type Stickiness = Option<(Option<bool>, Option<i32>)>;

    /// A forward action naming one group at `weight`, with the stickiness `sticky` states.
    fn forward(weight: Option<i32>, sticky: Stickiness) -> Vec<Action> {
        vec![Action {
            r#type: super::super::FORWARD_ACTION_TYPE.to_string(),
            forward_config: Some(ForwardActionConfig {
                target_groups: Some(vec![TargetGroupTuple {
                    target_group_arn: Some("tg-a".to_string()),
                    weight,
                }]),
                target_group_stickiness_config: sticky.map(|(enabled, duration_seconds)| {
                    TargetGroupStickinessConfig {
                        enabled,
                        duration_seconds,
                    }
                }),
            }),
            ..Action::default()
        }]
    }

    /// RULE: a weight STATED for a target group lies inside the range the member admits, and a
    /// tuple that states none has no weight to judge.
    ///
    /// The rows span what the rule generalises over: both published bounds, one past each of
    /// them, a value well inside, a value far above, an unstated weight, and an action that
    /// forwards nothing at all.
    #[test]
    fn a_stated_weight_lies_inside_the_range_the_member_admits() {
        let rows: &[(&str, Option<i32>, bool)] = &[
            ("the lowest published weight", Some(LOWEST_TARGET_GROUP_WEIGHT), true),
            ("the highest published weight", Some(HIGHEST_TARGET_GROUP_WEIGHT), true),
            ("a weight inside the range", Some(500), true),
            (
                "one past the highest published weight",
                Some(HIGHEST_TARGET_GROUP_WEIGHT + 1),
                false,
            ),
            (
                "one below the lowest published weight",
                Some(LOWEST_TARGET_GROUP_WEIGHT - 1),
                false,
            ),
            ("a weight far above the range", Some(100_000), false),
            ("no weight stated at all", None, true),
        ];
        for (case, weight, accepted) in rows {
            let answer = check_forward_weight_range(&forward(*weight, None));
            assert_eq!(
                answer.is_ok(),
                *accepted,
                "case {case:?}: expected accepted={accepted}, got {answer:?}"
            );
            if !accepted {
                assert_eq!(
                    answer.as_ref().err().map(String::as_str),
                    Some(TARGET_GROUP_WEIGHT_MESSAGE),
                    "case {case:?}: expected the refusal a weight outside the range earns, got \
                     {answer:?}"
                );
            }
        }
        // An action that forwards nothing carries no weight to judge, whatever else it holds.
        let fixed_response = vec![Action {
            r#type: "fixed-response".to_string(),
            ..Action::default()
        }];
        assert!(
            check_forward_weight_range(&fixed_response).is_ok(),
            "case \"a fixed response\": expected accepted, got a refusal"
        );
    }

    /// RULE: a target group stickiness configuration that turns stickiness ON states the period
    /// to pin a client for, a stated period lies inside the range the member admits, and a
    /// configuration that pins no client needs neither.
    ///
    /// The rows span what the rule generalises over: stickiness enabled with and without a
    /// period, both published bounds of the period and one past each, stickiness stated as off,
    /// a configuration that states neither member, and an action carrying no stickiness
    /// configuration at all.
    #[test]
    fn a_stickiness_configuration_states_the_period_it_pins_a_client_for() {
        let rows: &[(&str, Stickiness, Option<&str>)] = &[
            (
                "stickiness enabled for a period",
                Some((Some(true), Some(3600))),
                None,
            ),
            (
                "stickiness enabled for the shortest published period",
                Some((Some(true), Some(LOWEST_STICKINESS_DURATION))),
                None,
            ),
            (
                "stickiness enabled for the longest published period",
                Some((Some(true), Some(HIGHEST_STICKINESS_DURATION))),
                None,
            ),
            (
                "stickiness enabled with no period at all",
                Some((Some(true), None)),
                Some(STICKINESS_DURATION_REQUIRED_MESSAGE),
            ),
            (
                "a period one past the longest published",
                Some((Some(true), Some(HIGHEST_STICKINESS_DURATION + 1))),
                Some(STICKINESS_DURATION_RANGE_MESSAGE),
            ),
            (
                "a period one below the shortest published",
                Some((Some(true), Some(LOWEST_STICKINESS_DURATION - 1))),
                Some(STICKINESS_DURATION_RANGE_MESSAGE),
            ),
            ("stickiness stated as off", Some((Some(false), None)), None),
            (
                "stickiness stated as off for a period",
                Some((Some(false), Some(60))),
                None,
            ),
            (
                "a configuration that states neither member",
                Some((None, None)),
                None,
            ),
            ("no stickiness configuration at all", None, None),
        ];
        for (case, sticky, expected) in rows {
            let answer = check_target_group_stickiness(&forward(Some(1), *sticky));
            assert_eq!(
                answer.as_ref().err().map(String::as_str),
                *expected,
                "case {case:?}: expected {expected:?}, got {answer:?}"
            );
        }
    }
}
