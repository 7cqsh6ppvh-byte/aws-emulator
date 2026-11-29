// SPDX-License-Identifier: CC0-1.0

//! What this service answers when the BOUNDARY refuses the ARN of a dead-letter
//! destination.
//!
//! RULE: the form of a dead-letter destination's ARN is checked by the SERVICE, not at the
//! request boundary — `DeadLetterConfig$Arn` is the ARN of the queue undeliverable events
//! go to, and the one check every writer of the member goes through is this service's own
//! ([`crate::state::request_validation::dead_letter_arn_violation`]) — so a value that is
//! not an ARN is refused with that check's sentence, the family's ARN-format statement
//! echoing the submitted value, and not with the model's minimum-length clause. One
//! defect, one refusal: a caller that submits the empty value for the member reads the
//! same sentence as one that submits text that is no ARN, which the handler itself answers.
//!
//! Which member that is, and why it is the only one, is [`super::arn_valued_members`]'s to
//! state. The model's MAXIMUM is untouched: 1600 characters is a bound this API publishes
//! for the member, so a value past it is refused as the over-long value it is, in the
//! counted envelope every other broken bound of this surface takes.
//!
//! Only the WORDING moves: the code stays the `ValidationException` the boundary would have
//! answered, and the status with it.

use ::smithy_server_runtime::{Violation, ViolationKind};

use super::arn_valued_members::is_dead_letter_arn;

/// The ARN-format refusal for a dead-letter destination the boundary refused as too SHORT
/// to be one, or `None` when the refusal carries no such violation — in which case the
/// clauses are worded exactly as they were.
pub(super) fn form_refusal(violations: &[Violation]) -> Option<String> {
    violations
        .iter()
        .filter(|violation| matches!(violation.kind, ViolationKind::MinLength(_)))
        .filter(|violation| is_dead_letter_arn(&violation.path))
        .find_map(|violation| crate::state::arn_form_violation(violation.value.as_deref()?))
}

#[cfg(test)]
mod tests {
    //! Which refusals this module rewords, over a SET of positions and kinds. The rule is
    //! driven through real requests in `tests/all/malformed_input_refusals.rs`.

    use super::*;

    /// One violation, as the boundary walk hands it over.
    fn violation(path: &str, kind: ViolationKind, value: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some(value.to_string()),
            sensitive: false,
        }
    }

    /// A value too short to be an ARN takes the ARN-format sentence wherever the member
    /// sits in the request.
    #[test]
    fn a_dead_letter_arn_below_the_minimum_takes_the_arn_sentence() {
        let rows: [(&str, &str); 2] = [
            (
                "the dead-letter destination of an event bus",
                "deadLetterConfig.arn",
            ),
            (
                "the dead-letter destination of one target",
                "targets.1.member.deadLetterConfig.arn",
            ),
        ];
        for (case, path) in rows {
            let refused = [violation(path, ViolationKind::MinLength(1), "")];
            assert_eq!(
                form_refusal(&refused).as_deref(),
                Some("Parameter  is not valid. Reason: Provided Arn is not in correct format."),
                "case {case:?}: expected the ARN-format sentence for {path}"
            );
        }
    }

    /// Nothing else is reworded: the model's own maximum on the member, another constraint
    /// class, and every other ARN-valued member of this model.
    #[test]
    fn every_other_refusal_keeps_its_clauses() {
        let over_long = "a".repeat(8);
        let rows: [(&str, Violation); 5] = [
            (
                "the published maximum of the member itself",
                violation(
                    "deadLetterConfig.arn",
                    ViolationKind::MaxLength(1600),
                    &over_long,
                ),
            ),
            (
                "the resource a tag read addresses",
                violation("resourceARN", ViolationKind::MinLength(1), ""),
            ),
            (
                "the target a rule listing names",
                violation("targetArn", ViolationKind::MinLength(1), ""),
            ),
            (
                "a target's own ARN",
                violation("targets.1.member.arn", ViolationKind::MinLength(1), ""),
            ),
            (
                "a pattern on an ARN-shaped member the model anchors itself",
                violation(
                    "eventBuses.1.member.eventBusArn",
                    ViolationKind::Pattern("^arn:".to_string()),
                    "nope",
                ),
            ),
        ];
        for (case, refused) in rows {
            let answered = form_refusal(&[refused]);
            assert!(
                answered.is_none(),
                "case {case:?}: expected the clauses to stand, got {answered:?}"
            );
        }
    }
}
