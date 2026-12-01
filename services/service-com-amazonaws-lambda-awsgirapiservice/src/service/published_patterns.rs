// SPDX-License-Identifier: CC0-1.0

//! WHICH expression a `@pattern` requirement of this service QUOTES, where the expression the
//! service publishes for a shape is not the one the model snapshot writes for it.
//!
//! # The rule
//!
//! A constraint clause quotes the regular expression the SERVICE publishes for the refused
//! member's shape — "Member must satisfy regular expression pattern: <expression>" — and that
//! is normally the model's own text with the whole-value `^`/`$` pair dropped
//! (`service_common::validation::unanchored`, the rendering this service states everywhere
//! else). A model SNAPSHOT is a point in time, though, and a refreshed one can spell a shape's
//! pattern differently from the expression the running service still publishes for it: the
//! same language, written another way. The clause is the service's, so where the two differ
//! the published expression is what a clause quotes, and the CHECK stays the model's pattern
//! as written.
//!
//! One such shape is declared by this model: the layer-name member every layer operation takes
//! (`smithy_query(query="operation", operation="GetLayerVersion")` reports `LayerName`
//! targeting `LayerNameOrArn`). The snapshot writes its alternation with each branch's run
//! bounded (`{1,140}`) and one group around the whole alternation; the service publishes TWO
//! constraints instead — the grammar, with the branches' runs unbounded (`+`) and the group
//! around the ARN branch alone, and a `@length` bounding the member at 140 characters — which
//! is how this crate's own operation headers were generated, when the snapshot still declared
//! the shape that way (see the `LayerName` entry under `## Input` in
//! `src/ops/get_layer_version.rs`: "len 1..140, pattern …[a-zA-Z0-9-_]+)|[a-zA-Z…").
//!
//! So a value the published grammar admits and the published bound does not is refused for the
//! BOUND rather than for the grammar ([`as_published_constraint`]), and a value outside the
//! grammar is refused for the grammar, quoting the published expression
//! ([`quoted_pattern`]). The CHECK stays the model's pattern as written, which admits exactly
//! the values both published constraints together admit.
//!
//! Recorded behaviour: corpus `simparity-wire-aws-v1`, fixture
//! `lambda-lls-malformed-layer-name-vs-absent-name`, steps `task#1` (`GetLayerVersion`, a name
//! carrying characters the grammar admits nowhere) and `task#3` (a name of more characters than
//! the bound allows), answered `400` with the grammar clause and the bound clause
//! respectively.
//!
//! # What is this service's and what is not
//!
//! Only WHICH expression is quoted, and which of the two published constraints a value broke.
//! The envelope, the member path, the value echo and every requirement sentence are
//! `service-common`'s and the framework's, and the drop of the whole-value pair for every other
//! pattern of this model is delegated to rather than restated, so a caller cannot be told one
//! broken constraint two ways: these are the ONE rendering both of this service's refusal paths
//! hand to the shared renderer ([`super::stated_violations`]).

use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::service_common::validation::unanchored;

/// The `@pattern` the model snapshot declares for the layer-name member's shape
/// (`smithy_query(query="shape", shape="LayerNameOrArn")`), as written.
///
/// Held as the KEY of the rendering below rather than as a check: nothing is judged against
/// this text here — the framework's own constraint walk judges a value against the member's
/// schema, which carries the model's pattern.
pub const DECLARED_LAYER_NAME_PATTERN: &str = r"^(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]{1,140}|[a-zA-Z0-9-_]{1,140})$";

/// The expression the service PUBLISHES for that shape, which a clause about a layer name
/// quotes: the same alternation of a layer version's ARN and a bare layer name, with each
/// branch's run written unbounded and the group around the ARN branch.
pub const PUBLISHED_LAYER_NAME_PATTERN: &str = r"(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+";

/// How this service quotes the expression of a `@pattern` requirement: the published
/// expression for a shape whose snapshot text is not the one the service publishes, and the
/// model's own text without the whole-value pair for every other.
#[must_use]
pub fn quoted_pattern(pattern: &str) -> String {
    if pattern == DECLARED_LAYER_NAME_PATTERN {
        return PUBLISHED_LAYER_NAME_PATTERN.to_string();
    }
    unanchored(pattern)
}

/// The number of characters the service bounds a layer name at, published as the member's
/// `@length` maximum beside the grammar above ("len 1..140" in the operation headers this
/// module's own docs cite).
pub const PUBLISHED_LAYER_NAME_LENGTH: i64 = 140;

/// [`PUBLISHED_LAYER_NAME_PATTERN`] as the expression a WHOLE value has to match, compiled
/// once.
///
/// A Smithy `@pattern` is a FIND rather than a total match, so the published grammar — which
/// carries no anchor of its own — is anchored as a group here, exactly as the snapshot anchors
/// the same alternation. An expression that fails to compile leaves every value judged as the
/// snapshot's pattern judged it, which is the policy the framework's own constraint walk
/// applies: nothing is restated because an expression could not be read.
static PUBLISHED_LAYER_NAME: ::std::sync::LazyLock<Option<::regex::Regex>> =
    ::std::sync::LazyLock::new(|| {
        ::regex::Regex::new(&format!("^(?:{PUBLISHED_LAYER_NAME_PATTERN})$")).ok()
    });

/// Whether the published grammar admits `value` END TO END: a layer version's ARN, or a bare
/// layer name, of any length.
fn grammatical_layer_name(value: &str) -> bool {
    PUBLISHED_LAYER_NAME
        .as_ref()
        .is_some_and(|expression| expression.is_match(value))
}

/// `violation` restated as the constraint the SERVICE publishes for the member, where the
/// snapshot folded two published constraints into one.
///
/// The layer-name member publishes its grammar and its length bound separately, and the
/// snapshot writes the bound INSIDE the grammar ([`DECLARED_LAYER_NAME_PATTERN`]), so one
/// pattern failure there stands for either: a value the published grammar admits broke the
/// BOUND and nothing else, and is stated as the bound
/// ([`PUBLISHED_LAYER_NAME_LENGTH`] characters, which is how `@length` counts a string).
/// A value the grammar does not admit broke the grammar and keeps the pattern clause.
///
/// Every other violation is handed back as it came: this decides which requirement is stated,
/// never whether a value is refused.
#[must_use]
pub fn as_published_constraint(violation: Violation) -> Violation {
    let ViolationKind::Pattern(pattern) = &violation.kind else {
        return violation;
    };
    if pattern != DECLARED_LAYER_NAME_PATTERN {
        return violation;
    }
    // The echo is the value as submitted (`service_common::validation::quoted_echo_up_to`); a
    // refusal that carries none — the path that is handed the violations alone — states nothing
    // about which constraint was broken, so its clause stays the grammar's.
    let Some(value) = violation.value.as_deref() else {
        return violation;
    };
    let too_long = i64::try_from(value.chars().count()).unwrap_or(i64::MAX)
        > PUBLISHED_LAYER_NAME_LENGTH;
    if !too_long || !grammatical_layer_name(value) {
        return violation;
    }
    Violation {
        kind: ViolationKind::MaxLength(PUBLISHED_LAYER_NAME_LENGTH),
        ..violation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the expression quoted for the layer-name shape is the published one, and every
    /// other pattern of this model is quoted exactly as the shared rendering quotes it.
    #[test]
    fn only_the_layer_name_shape_is_quoted_as_published() {
        // (case, the pattern as a member schema carries it, the expression a clause quotes)
        let rows: &[(&str, &str, &str)] = &[
            (
                "the layer-name alternation the snapshot declares",
                DECLARED_LAYER_NAME_PATTERN,
                PUBLISHED_LAYER_NAME_PATTERN,
            ),
            (
                "a whole-value pattern of another member, which loses its pair",
                r"^[a-zA-Z0-9-_]+$",
                "[a-zA-Z0-9-_]+",
            ),
            (
                "a pattern the model writes without the pair, quoted as written",
                r"subnet-[0-9a-z]*",
                "subnet-[0-9a-z]*",
            ),
            (
                "the published layer-name expression itself, which is no snapshot text",
                PUBLISHED_LAYER_NAME_PATTERN,
                PUBLISHED_LAYER_NAME_PATTERN,
            ),
        ];
        for (case, pattern, expected) in rows {
            let stated = quoted_pattern(pattern);
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected the clause to quote {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: the two spellings describe one grammar within the published bound — every value one
    /// admits end to end the other admits too — so quoting the published expression does not
    /// state a different language than the member is checked against.
    #[test]
    fn both_spellings_admit_the_same_layer_names() {
        let declared = ::regex::Regex::new(&format!(
            "^(?:{})$",
            unanchored(DECLARED_LAYER_NAME_PATTERN)
        ))
        .expect("the snapshot's expression compiles");
        let published = ::regex::Regex::new(&format!("^(?:{PUBLISHED_LAYER_NAME_PATTERN})$"))
            .expect("the published expression compiles");
        // The rows span what the alternation generalises over: a bare name, each form of the
        // ARN branch, and the values neither branch admits.
        let rows: &[(&str, &str, bool)] = &[
            ("a bare layer name", "shared-helpers", true),
            ("a bare name of one character", "a", true),
            (
                "a layer ARN of the public partition",
                "arn:aws:lambda:us-west-2:000000000000:layer:shared",
                true,
            ),
            (
                "a layer ARN of another partition",
                "arn:aws-us-gov:lambda:us-gov-west-1:000000000000:layer:shared",
                true,
            ),
            ("a name carrying a space", "bad layer!", false),
            ("a name carrying a dot", "shared.helpers", false),
            ("nothing at all", "", false),
            (
                "an ARN of another service",
                "arn:aws:s3:::layer:shared",
                false,
            ),
        ];
        for (case, value, admitted) in rows {
            assert_eq!(
                declared.is_match(value),
                *admitted,
                "case {case:?}: expected the snapshot's expression to admit {value:?} = \
                 {admitted}, got {}",
                declared.is_match(value)
            );
            assert_eq!(
                published.is_match(value),
                *admitted,
                "case {case:?}: expected the published expression to admit {value:?} = \
                 {admitted}, got {}",
                published.is_match(value)
            );
        }

        // Past the published BOUND the two part company by design: the snapshot's runs stop at
        // the bound, the published grammar does not, and the bound is published as the member's
        // own `@length` ([`as_published_constraint`]).
        let past_the_bound = "a".repeat(
            usize::try_from(PUBLISHED_LAYER_NAME_LENGTH).expect("the bound fits a usize") + 1,
        );
        assert!(
            !declared.is_match(&past_the_bound) && published.is_match(&past_the_bound),
            "case {:?}: expected only the published expression to admit a name past the \
             bound, got declared={} published={}",
            "a name of one character more than the bound",
            declared.is_match(&past_the_bound),
            published.is_match(&past_the_bound)
        );
    }

    /// RULE: a pattern failure on the layer-name shape is restated as the constraint the
    /// service publishes for the value — the length bound where the grammar admits it, and the
    /// grammar otherwise — and no other violation is touched.
    #[test]
    fn a_layer_name_the_grammar_admits_is_refused_for_the_published_bound() {
        let long_name = "a".repeat(141);
        let long_arn = format!(
            "arn:aws:lambda:us-west-2:000000000000:layer:{}",
            "b".repeat(200)
        );
        let bound = format!(
            "Member must have length less than or equal to {PUBLISHED_LAYER_NAME_LENGTH}"
        );
        let grammar = format!(
            "Member must satisfy regular expression pattern: {PUBLISHED_LAYER_NAME_PATTERN}"
        );
        // (case, the violation as the framework's walk reports it, the requirement it states)
        let rows: Vec<(&str, Violation, String)> = vec![
            (
                "a bare name of more characters than the bound allows",
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(long_name.clone())),
                bound.clone(),
            ),
            (
                "a layer ARN whose name segment passes the bound",
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(long_arn)),
                bound,
            ),
            (
                "a name the grammar admits nowhere",
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some("bad layer!".to_string())),
                grammar.clone(),
            ),
            (
                "a long name the grammar admits nowhere, which broke the grammar too",
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(format!("{long_name} !"))),
                grammar.clone(),
            ),
            (
                "a refusal carrying no echo of the value",
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, None),
                grammar,
            ),
            (
                "a pattern failure on another member of this model",
                pattern_violation(r"^[a-zA-Z0-9-_]+$", Some(long_name)),
                "Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+".to_string(),
            ),
        ];
        for (case, violation, expected) in rows {
            let stated = as_published_constraint(violation);
            let requirement = requirement_of(&stated);
            assert_eq!(
                requirement, expected,
                "case {case:?}: expected the clause to state {expected:?}, got {requirement:?}"
            );
        }
    }

    /// One pattern violation of a layer-name member, as the framework's own walk reports it.
    fn pattern_violation(pattern: &str, value: Option<String>) -> Violation {
        Violation {
            path: "layerName".to_string(),
            kind: ViolationKind::Pattern(pattern.to_string()),
            value,
            sensitive: false,
        }
    }

    /// The requirement `violation` states, rendered through this service's own quoting.
    fn requirement_of(violation: &Violation) -> String {
        match &violation.kind {
            ViolationKind::Pattern(pattern) => format!(
                "Member must satisfy regular expression pattern: {}",
                quoted_pattern(pattern)
            ),
            ViolationKind::MaxLength(max) => {
                format!("Member must have length less than or equal to {max}")
            }
            other => panic!("unexpected violation kind {other:?}"),
        }
    }
}
