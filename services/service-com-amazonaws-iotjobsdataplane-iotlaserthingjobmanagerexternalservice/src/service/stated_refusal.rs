// SPDX-License-Identifier: CC0-1.0

//! How this plane STATES a refusal the framework made before any handler ran.
//!
//! The framework refuses a request that breaks a constraint the model declares and asks the
//! service for the words through `Service::override_refusal`. Two things about those words
//! are this plane's, and both are properties of what the violated constraint CARRIES rather
//! than of the operation that was addressed:
//!
//! 1. the ORDER an enumerated type's admissible values are listed in
//!    ([`super::enum_value_sets`]);
//! 2. the EXPRESSION a `@pattern` clause quotes, where the expression this plane PUBLISHES
//!    for the violated shape is not the text the model writes ([`stated_expression_text`]).
//!
//! Nothing else moves: the counted envelope, the member paths, the value each clause echoes
//! and every other requirement stay the framework's, so this plane cannot word a constraint
//! differently from the services that state the same sentence, and a refusal carrying
//! neither of the two above is declined whole.

use ::smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

use super::enum_value_sets;
use super::error_type_locator::BOUNDARY_SHAPE;

/// `DescribeJobExecutionJobId`'s `@pattern` as the MODEL writes it
/// (`smithy_query(query="operation", operation="DescribeJobExecution")`): an alternation
/// whose first alternative is anchored only at its start, so it admits any value carrying an
/// admissible prefix.
const MODEL_JOB_ID_PATTERN: &str = r"^[a-zA-Z0-9_-]+|^\$next$";

/// `ThingName`'s `@pattern` as the MODEL writes it
/// (`smithy_query(query="operation", operation="DescribeJobExecution")`), which is also the
/// text `DetailsKey` declares.
const MODEL_THING_NAME_PATTERN: &str = "^[a-zA-Z0-9:_-]+$";

/// The expression this plane's refusals QUOTE for the model text `declared`, or `None` where
/// it quotes that text exactly as the model writes it.
///
/// A `@pattern` clause quotes the expression the service publishes for the member's SHAPE,
/// and which form a shape is published with cannot be read off the model text — both forms
/// are spelled `^…$` there (`service_common::validation::unanchored_unless_published_as_
/// declared` states that reading). So each row below is reference data about one shape, keyed
/// by the EXPRESSION, since what is published belongs to the shape and holds for every member
/// targeting it:
///
/// * `ThingName` (and `DetailsKey`, which declares the same text) is published as the
///   unanchored run the model wrapped, which `service_common::validation::unanchored` renders
///   from that text;
/// * `DescribeJobExecutionJobId` is published with its alternatives GROUPED and the pair of
///   anchors around the group ([`crate::state::DESCRIBE_JOB_ID_PATTERN`]) — the same
///   expression, saying what the member means: the WHOLE value is a job id of those
///   characters or the `$next` label.
///
/// Both rows are the form the recorded refusals of this plane state. The CHECK always runs
/// the model's pattern as written; only this rendering moves.
fn stated_expression_text(declared: &str) -> Option<String> {
    match declared {
        MODEL_THING_NAME_PATTERN => Some(::service_common::validation::unanchored(declared)),
        MODEL_JOB_ID_PATTERN => Some(crate::state::DESCRIBE_JOB_ID_PATTERN.to_string()),
        _ => None,
    }
}

/// One violation with the EXPRESSION its pattern clause quotes as this plane states it
/// ([`stated_expression_text`]). Every other violation, pattern or not, comes back unchanged.
fn stated_expression(violation: &Violation) -> Violation {
    match &violation.kind {
        ViolationKind::Pattern(declared) => match stated_expression_text(declared) {
            Some(stated) => Violation {
                kind: ViolationKind::Pattern(stated),
                ..violation.clone()
            },
            None => violation.clone(),
        },
        _ => violation.clone(),
    }
}

/// One violation as THIS plane states it: both restatements above, applied to whichever of
/// them the violation carries.
fn as_this_service_states_it(violation: &Violation) -> Violation {
    stated_expression(&enum_value_sets::as_this_service_states_it(violation))
}

/// How this plane states a refusal the framework made before any handler ran, or `None` when
/// it states that refusal exactly as the framework already does.
///
/// The envelope is the framework's, and so is the code — the boundary shape the framework
/// itself would have named ([`BOUNDARY_SHAPE`]), restated here because `override_refusal`
/// replaces the code and the message together and a message without its matching code is
/// worse than leaving both alone. WHICH shape that refusal finally reaches a client under is
/// [`super::error_type_locator`]'s: the operation being served is not known at this seam.
pub(crate) fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let stated: Vec<Violation> = violations.iter().map(as_this_service_states_it).collect();
    if stated == *violations {
        return None;
    }
    Some(Refused {
        code: BOUNDARY_SHAPE.to_string(),
        message: ::aws_smithy_schema_server::constraints::envelope(&stated)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a pattern clause quotes the expression this plane publishes for the violated
    /// shape. The rows are the two shapes whose published form is not the model's own text,
    /// each written out as the recorded refusal states it.
    #[test]
    fn each_published_expression_is_quoted_as_the_recordings_state_it() {
        for (case, declared, expected) in [
            (
                "the thing name, published unanchored",
                MODEL_THING_NAME_PATTERN,
                "[a-zA-Z0-9:_-]+",
            ),
            (
                "the read's job id, published grouped and anchored",
                MODEL_JOB_ID_PATTERN,
                r"^([a-zA-Z0-9_-]+|\$next)$",
            ),
        ] {
            let stated = stated_expression_text(declared);
            assert_eq!(
                stated.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: a pattern clause quoting the model's job-id expression is restated with the
    /// grouped, fully anchored form of that same expression, and nothing else about the
    /// violation moves.
    #[test]
    fn the_job_id_expression_is_stated_in_its_grouped_form() {
        let stated = as_this_service_states_it(&Violation {
            path: "jobId".to_string(),
            kind: ViolationKind::Pattern(MODEL_JOB_ID_PATTERN.to_string()),
            value: Some("not.a.job".to_string()),
            sensitive: false,
        });
        assert_eq!(
            stated.kind,
            ViolationKind::Pattern(crate::state::DESCRIBE_JOB_ID_PATTERN.to_string()),
            "expected the grouped expression, got {:?}",
            stated.kind
        );
        assert_eq!(
            (stated.path.as_str(), stated.value.as_deref()),
            ("jobId", Some("not.a.job")),
            "restating the expression changes nothing else about the violation"
        );
    }

    /// An expression this plane publishes as the model declares it keeps the framework's own
    /// wording, so the restatement belongs to the shapes named above and is not a rewriting
    /// of every pattern.
    #[test]
    fn another_pattern_keeps_the_frameworks_expression() {
        // `ClientRequestTokenV2`'s declared pattern, which this plane states as the framework
        // does (`smithy_query(query="shape", shape="ClientRequestTokenV2")`).
        let client_token_pattern = r"^[\x21-\x7E]+$";
        let refusal = Refusal::Invalid(vec![Violation {
            path: "clientToken".to_string(),
            kind: ViolationKind::Pattern(client_token_pattern.to_string()),
            value: Some("a token with spaces".to_string()),
            sensitive: false,
        }]);
        let stated = stated_refusal(&refusal);
        assert!(
            stated.is_none(),
            "expected the framework's own wording, got {stated:?}"
        );
    }

    /// A refusal carrying neither restatement is declined whole, so the framework words it —
    /// value, clause and envelope.
    #[test]
    fn a_refusal_carrying_neither_restatement_is_declined() {
        for (case, refusal) in [
            (
                "a length bound",
                Refusal::Invalid(vec![Violation {
                    path: "jobId".to_string(),
                    kind: ViolationKind::MaxLength(64),
                    value: Some("j".repeat(65)),
                    sensitive: false,
                }]),
            ),
            (
                "an absent required member",
                Refusal::Invalid(vec![Violation {
                    path: "status".to_string(),
                    kind: ViolationKind::MissingRequiredMember,
                    value: None,
                    sensitive: false,
                }]),
            ),
            ("an unauthenticated caller", Refusal::Unauthenticated),
        ] {
            let stated = stated_refusal(&refusal);
            assert!(
                stated.is_none(),
                "case {case:?}: expected the framework's own wording, got {stated:?}"
            );
        }
    }
}
