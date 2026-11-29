// SPDX-License-Identifier: CC0-1.0

//! Which member positions of this model hold an ARN, and which of them this service words
//! the refusal of ITSELF.
//!
//! Reference data read off the model, kept apart from the wording that uses it
//! ([`super::dead_letter_destination`]) so the two cannot drift: the positions are a
//! property of the MODEL, the sentence a property of the refusal channel.
//!
//! Every member below targets an ARN shape the model constrains by `@length 1..1600` with
//! NO `@pattern`
//! (`smithy_query(query="shape", shape="Arn,ResourceArn,TargetArn,RoleArn")`), so the
//! request boundary admits any text of that length and the ARN form is the service's own
//! check wherever a handler reads one:
//!
//! * `deadLetterConfig.arn` — `DeadLetterConfig$Arn` (`ResourceArn`), the queue
//!   undeliverable events go to, written by `CreateEventBus`, `UpdateEventBus` and each
//!   element of `PutTargets`' target list;
//! * `resourceARN` — the `Arn` that `ListTagsForResource`, `TagResource` and
//!   `UntagResource` address a resource with;
//! * `targetArn` — `ListRuleNamesByTarget$TargetArn` (`TargetArn`);
//! * `arn` — `Target$Arn` (`TargetArn`) and `ReplayDestination$Arn` (`Arn`);
//! * `roleArn` — `PutRule$RoleArn` and `Target$RoleArn` (`RoleArn`).
//!
//! Of those, only the first is a member whose refusal this service states instead of the
//! boundary's: it is the one the model leaves OPTIONAL and nests inside a configuration
//! structure, and this API is recorded answering the ARN-format sentence for the empty
//! value it carries while answering the counted length clause for the empty value of
//! `resourceARN` and of `targetArn`, which are required members of the request itself. So
//! the rewording is keyed to that one position and every other member keeps the clauses
//! the boundary found; a handler reading any of them still refuses text that is no ARN in
//! the family's words ([`crate::state::arn_form`]).

/// Where a dead-letter destination's ARN sits in a request, as a violation path spells it:
/// the member's own name under its structure's.
///
/// Read as the END of a path, which is what makes it hold at every depth and in every
/// operation that writes the member: an event bus's own configuration is
/// `deadLetterConfig.arn` and one target's is `targets.1.member.deadLetterConfig.arn`, and
/// one suffix names the member in both.
pub(super) const DEAD_LETTER_ARN_PATH: &str = "deadLetterConfig.arn";

/// Whether `path` ends at the dead-letter destination's ARN
/// ([`DEAD_LETTER_ARN_PATH`]).
pub(super) fn is_dead_letter_arn(path: &str) -> bool {
    path.ends_with(DEAD_LETTER_ARN_PATH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The suffix names the member at every depth it appears at, and names no other
    /// member — including one whose own name merely ends in the same word.
    #[test]
    fn the_suffix_names_the_member_at_every_depth() {
        let rows: [(&str, &str, bool); 6] = [
            ("an event bus's own configuration", "deadLetterConfig.arn", true),
            (
                "one target's configuration",
                "targets.1.member.deadLetterConfig.arn",
                true,
            ),
            ("a target's own ARN", "targets.1.member.arn", false),
            ("the resource a tag read addresses", "resourceARN", false),
            ("the target a rule listing names", "targetArn", false),
            (
                "the structure itself rather than its member",
                "deadLetterConfig",
                false,
            ),
        ];
        for (case, path, expected) in rows {
            let named = is_dead_letter_arn(path);
            assert_eq!(
                named, expected,
                "case {case:?}: expected is_dead_letter_arn({path}) to be {expected}, got {named}"
            );
        }
    }
}
