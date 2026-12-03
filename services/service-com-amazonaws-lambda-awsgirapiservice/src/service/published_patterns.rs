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
//! else).
//!
//! The layer-name member every layer operation takes is the one member of this model whose
//! constraints are not one reading. The model declares TWO shapes for a layer's name
//! (`smithy_query(query="shape", shape="LayerName,LayerNameOrArn")`): `LayerName`, a name of
//! at most 140 characters whose alternation writes each branch's run unbounded (`+`) with the
//! group around the ARN branch alone, and `LayerNameOrArn`, a name OR a layer ARN of at most
//! 2048 characters whose alternation splices the 140-character bound into both branches
//! (`{1,140}`) and groups the whole alternation. The two describe one language within 140
//! characters, written two ways, and the operations' input members target the second — while
//! WHICH of the two an operation's own validator holds the member to is the operation's, and
//! the recorded answers are what say so:
//!
//! * the operations that READ a layer's versions answer the FIRST reading: the grammar clause
//!   quotes the unbounded spelling, and a name past 140 characters is refused for that bound
//!   rather than for the grammar — corpus `simparity-wire-aws-v1`, fixture
//!   `lambda-lls-malformed-layer-name-vs-absent-name`, steps `task#1` (a name carrying
//!   characters the grammar admits nowhere) and `task#3` (a name of more characters than the
//!   bound allows), answered `400` with the grammar clause and the bound clause respectively;
//! * every other operation answers the reading its input member TARGETS, so its clause quotes
//!   the model's own text and a name past 140 characters breaks that text's bounded runs —
//!   the grammar clause again, with no bound to restate.
//!
//! So [`quoted_pattern_for`] answers WHICH expression a layer-name clause quotes and
//! [`as_published_constraint_for`] WHICH requirement the value broke, both from the operation
//! that was called; the CHECK stays the model's pattern as written for every operation, which
//! admits exactly the values the first reading's two constraints together admit.
//!
//! # What is this service's and what is not
//!
//! Only WHICH expression is quoted, and which requirement a value broke where an operation
//! reads the member on the bounded shape. The envelope, the member path, the value echo and
//! every requirement sentence are `service-common`'s and the framework's, and the drop of the
//! whole-value pair for every other pattern of this model is delegated to rather than
//! restated, so a caller cannot be told one broken constraint two ways: these are the ONE
//! rendering both of this service's refusal paths hand to the shared renderer
//! ([`super::stated_violations`]).

use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::service_common::validation::unanchored;

/// The `@pattern` the model declares for the shape every layer operation's name member
/// TARGETS (`smithy_query(query="shape", shape="LayerNameOrArn")`), as written.
///
/// Held as the KEY of the rendering below rather than as a check: nothing is judged against
/// this text here — the framework's own constraint walk judges a value against the member's
/// schema, which carries the model's pattern.
pub const DECLARED_LAYER_NAME_PATTERN: &str = r"^(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]{1,140}|[a-zA-Z0-9-_]{1,140})$";

/// The expression of the OTHER reading the model declares for a layer's name
/// (`smithy_query(query="shape", shape="LayerName")`, the 140-character shape), without the
/// whole-value pair: the same alternation of a layer version's ARN and a bare layer name, with
/// each branch's run written unbounded and the group around the ARN branch.
pub const PUBLISHED_LAYER_NAME_PATTERN: &str = r"(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+";

/// The operations whose own validator holds the layer-name member to the 140-character
/// reading, so a clause of theirs quotes [`PUBLISHED_LAYER_NAME_PATTERN`] and a name past that
/// bound is refused for the bound ([`PUBLISHED_LAYER_NAME_LENGTH`]): the two that READ a
/// layer's versions.
///
/// An ENUMERATION, because the distinction exists only in the recorded answers: this model's
/// snapshot has every layer operation's name member target `LayerNameOrArn`, so there is no
/// per-member fact to derive the reading from, and the operations that are recorded answering
/// the other reading have to be named. What they have in common is that they READ a layer's
/// versions rather than writing a layer or a permission on one. The recordings behind each
/// side, both in the corpora this emulator is replayed against:
///
/// * the two reads named here are recorded quoting the unbounded expression for a name the
///   grammar admits nowhere and refusing a name past 140 characters for that BOUND (wire
///   fixture `lambda-lls-malformed-layer-name-vs-absent-name`, steps `task#1` and `task#3`);
/// * the operations that take the default are recorded quoting the model's own text: a layer
///   name carrying a dot refused by `AddLayerVersionPermission` (wire fixture
///   `lambda-layer-permission-layer-name-with-dot-refused-plain-name-granted`, step `task#2`)
///   and by `DeleteLayerVersion`, where a name PAST 140 characters is recorded earning that
///   same grammar clause rather than a bound clause, which is the bounded runs of that text
///   failing.
///
/// An operation this model adds later therefore takes the reading its member targets, which is
/// the model's own and needs no recording to state.
const OPERATIONS_READING_THE_BOUNDED_LAYER_NAME: [&str; 2] =
    ["GetLayerVersion", "ListLayerVersions"];

/// Whether `operation` holds a layer name to the 140-character reading. `None` — the refusal
/// path that is handed the violations with no operation named — takes the model's reading,
/// which is what the member it refused targets.
fn reads_the_bounded_layer_name(operation: Option<&str>) -> bool {
    operation.is_some_and(|name| OPERATIONS_READING_THE_BOUNDED_LAYER_NAME.contains(&name))
}

/// How this service quotes the expression of a `@pattern` requirement `operation` refused a
/// value for: the 140-character reading's expression for a layer name where that operation
/// reads it so, and the model's own text without the whole-value pair for everything else.
#[must_use]
pub fn quoted_pattern_for(operation: Option<&str>, pattern: &str) -> String {
    if pattern == DECLARED_LAYER_NAME_PATTERN && reads_the_bounded_layer_name(operation) {
        return PUBLISHED_LAYER_NAME_PATTERN.to_string();
    }
    unanchored(pattern)
}

/// The number of characters the 140-character reading bounds a layer name at, published as
/// that shape's `@length` maximum beside the grammar above.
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

/// `violation` restated as the constraint the operation that refused it publishes for the
/// member, where that operation reads a layer name on the 140-character shape and the model's
/// text folds that shape's two constraints into one.
///
/// That reading publishes its grammar and its length bound separately, and the model's text
/// writes the bound INSIDE the grammar ([`DECLARED_LAYER_NAME_PATTERN`]), so one pattern
/// failure stands for either: a value the unbounded grammar admits broke the BOUND and nothing
/// else, and is stated as the bound ([`PUBLISHED_LAYER_NAME_LENGTH`] characters, which is how
/// `@length` counts a string). A value the grammar does not admit broke the grammar and keeps
/// the pattern clause.
///
/// Every other violation — and every violation of an operation that reads the member on the
/// shape it targets — is handed back as it came: this decides which requirement is stated,
/// never whether a value is refused.
#[must_use]
pub fn as_published_constraint_for(operation: Option<&str>, violation: Violation) -> Violation {
    let ViolationKind::Pattern(pattern) = &violation.kind else {
        return violation;
    };
    if pattern != DECLARED_LAYER_NAME_PATTERN || !reads_the_bounded_layer_name(operation) {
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

    /// The operation the recordings show reading a layer name on the 140-character shape, and
    /// one that reads it on the shape its member targets, so every row below is asked of both.
    const BOUNDED: Option<&str> = Some("GetLayerVersion");
    const TARGETED: Option<&str> = Some("AddLayerVersionPermission");

    /// The OTHER read of a layer's versions, which reads the member the same way `BOUNDED`
    /// does.
    const BOUNDED_LISTING: Option<&str> = Some("ListLayerVersions");

    /// RULE: the layer-name expression a clause quotes is the one the CALLED operation reads
    /// the member on, and every other pattern of this model is quoted exactly as the shared
    /// rendering quotes it, whichever operation refused.
    #[test]
    fn the_layer_name_expression_quoted_is_the_one_the_operation_reads() {
        // (case, the operation, the pattern as a member schema carries it, the expression a
        // clause quotes)
        let rows: &[(&str, Option<&str>, &str, &str)] = &[
            (
                "the layer-name alternation, refused by the operation reading the bounded shape",
                BOUNDED,
                DECLARED_LAYER_NAME_PATTERN,
                PUBLISHED_LAYER_NAME_PATTERN,
            ),
            (
                "the same alternation, refused by the LISTING of a layer's versions",
                BOUNDED_LISTING,
                DECLARED_LAYER_NAME_PATTERN,
                PUBLISHED_LAYER_NAME_PATTERN,
            ),
            (
                "the same alternation, refused by an operation reading the shape it targets",
                TARGETED,
                DECLARED_LAYER_NAME_PATTERN,
                &unanchored_declared(),
            ),
            (
                "the same alternation, refused with no operation named",
                None,
                DECLARED_LAYER_NAME_PATTERN,
                &unanchored_declared(),
            ),
            (
                "a whole-value pattern of another member, which loses its pair",
                BOUNDED,
                r"^[a-zA-Z0-9-_]+$",
                "[a-zA-Z0-9-_]+",
            ),
            (
                "a pattern the model writes without the pair, quoted as written",
                TARGETED,
                r"subnet-[0-9a-z]*",
                "subnet-[0-9a-z]*",
            ),
            (
                "the unbounded layer-name expression itself, which is no model text",
                BOUNDED,
                PUBLISHED_LAYER_NAME_PATTERN,
                PUBLISHED_LAYER_NAME_PATTERN,
            ),
        ];
        for (case, operation, pattern, expected) in rows {
            let stated = quoted_pattern_for(*operation, pattern);
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected the clause to quote {expected:?}, got {stated:?}"
            );
        }
    }

    /// The model's own layer-name text as every clause that states that reading quotes it.
    fn unanchored_declared() -> String {
        unanchored(DECLARED_LAYER_NAME_PATTERN)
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

        // Past the 140-character BOUND the two part company by design: the model's runs stop
        // at the bound, the unbounded grammar does not, and that bound is the other reading's
        // own `@length` ([`as_published_constraint_for`]).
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

    /// RULE: a pattern failure on a layer name refused by an operation that reads the
    /// 140-character shape is restated as the constraint that value broke — the length bound
    /// where the unbounded grammar admits it, and the grammar otherwise — while the same
    /// failure refused by an operation reading the shape it targets keeps the model's own
    /// clause, and no other violation is touched.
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
        let model_grammar = format!(
            "Member must satisfy regular expression pattern: {}",
            unanchored_declared()
        );
        // (case, the operation, the violation as the framework's walk reports it, the
        // requirement it states)
        let rows: Vec<(&str, Option<&str>, Violation, String)> = vec![
            (
                "a bare name of more characters than the bound allows",
                BOUNDED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(long_name.clone())),
                bound.clone(),
            ),
            (
                "a layer ARN whose name segment passes the bound",
                BOUNDED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(long_arn)),
                bound.clone(),
            ),
            (
                "a name the grammar admits nowhere",
                BOUNDED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some("bad layer!".to_string())),
                grammar.clone(),
            ),
            (
                "a name the grammar admits nowhere, refused by the versions listing",
                BOUNDED_LISTING,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some("bad layer!".to_string())),
                grammar.clone(),
            ),
            (
                "a name past the bound, refused by the versions listing",
                BOUNDED_LISTING,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(long_name.clone())),
                bound.clone(),
            ),
            (
                "a long name the grammar admits nowhere, which broke the grammar too",
                BOUNDED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(format!("{long_name} !"))),
                grammar.clone(),
            ),
            (
                "a refusal carrying no echo of the value",
                BOUNDED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, None),
                grammar,
            ),
            (
                "a name past the bound, refused by an operation reading the shape it targets",
                TARGETED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some(long_name.clone())),
                model_grammar.clone(),
            ),
            (
                "a name the grammar admits nowhere, refused by that same operation",
                TARGETED,
                pattern_violation(DECLARED_LAYER_NAME_PATTERN, Some("bad layer!".to_string())),
                model_grammar,
            ),
            (
                "a pattern failure on another member of this model",
                BOUNDED,
                pattern_violation(r"^[a-zA-Z0-9-_]+$", Some(long_name)),
                "Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+".to_string(),
            ),
        ];
        for (case, operation, violation, expected) in rows {
            let stated = as_published_constraint_for(operation, violation);
            let requirement = requirement_of(operation, &stated);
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

    /// The requirement `violation` states, rendered through this service's own quoting for the
    /// operation that refused it.
    fn requirement_of(operation: Option<&str>, violation: &Violation) -> String {
        match &violation.kind {
            ViolationKind::Pattern(pattern) => format!(
                "Member must satisfy regular expression pattern: {}",
                quoted_pattern_for(operation, pattern)
            ),
            ViolationKind::MaxLength(max) => {
                format!("Member must have length less than or equal to {max}")
            }
            other => panic!("unexpected violation kind {other:?}"),
        }
    }
}
