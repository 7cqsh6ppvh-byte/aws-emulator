// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a refusal of the input: the `message` member of the
//! `ValidationException` a request that violates a modelled constraint is answered with.
//!
//! The envelope and every clause in it are the framework's own
//! (`::aws_smithy_schema_server::constraints`), which is where the sentence a constraint
//! violation states is written and where a `@sensitive` member's value is withheld from
//! it. This module owns the parts of that sentence the framework cannot derive: how a
//! `@pattern` is REPORTED, which member's rejected value that clause SHOWS, and how a
//! member the request did not carry is named.
//!
//! RULE 1 — the reported expression: a modelled `@pattern` is a FIND expression — the
//! value satisfies it when the expression matches anywhere in it — while the expression a
//! refusal reports is the WHOLE-VALUE form of that same constraint. So each outer anchor
//! the modelled pattern carries is dropped, and each one it lacks is replaced by [`ANY`]:
//!
//! * `^X$` is reported as `X`: under a whole-value match the anchors say nothing more.
//! * `X`, anchored at neither end, is reported as `.*X.*`: what the find expression
//!   admitted before and after the match is spelled out instead.
//! * a pattern anchored at one end only keeps that anchor's side and spells out the other.
//!
//! RULE 2 — the rejected value: a pattern clause of this service WITHHOLDS the value it
//! refused, naming the member alone, when the member holds an OPAQUE value — one whose
//! modelled pattern admits nothing but a run of a single character class, anchored at both
//! ends, so the constraint says only which characters the value is drawn from and nothing
//! about what it means (a generated resource identifier, a client token, a name) — on top of
//! the `@sensitive` members whose value the framework already withholds. A member whose
//! pattern STATES structure of its own — a literal prefix, an alternation, several terms, or
//! no anchoring at all — has a value a caller composed to a shape the constraint describes,
//! and that value is shown.
//!
//! RULE 3 — an ABSENT member: a clause about a member the request did not carry at all
//! names that member alone, because there is no value of it to state. (The members this
//! SERVICE requires though the model leaves them optional are checked by the handler that
//! takes them and worded there — `crate::state::domain_admission` — not here.)
//!
//! Applied at the two places a DataZone refusal reports a pattern, so the two cannot
//! drift: [`reworded`], which this service hands
//! [`smithy_server_runtime::Service::override_refusal`] for every violation the request
//! boundary finds, and [`pattern_violation_message`], for the one pattern the boundary
//! cannot check itself — `FormTypeName` needs look-around, which the boundary's regex
//! engine does not offer, so `CreateFormType` checks that member in its own handler and
//! reports it through here.

use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::aws_smithy_schema_server::envelope;
use ::smithy_server_runtime::{Refusal, Refused};

/// The error shape a refusal of the input names, as `x-amzn-errortype` carries it. It is
/// the code the framework already picks for this refusal, restated because a chosen
/// wording replaces the code and the message together.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How "any run of characters" is spelled in a reported expression: what a FIND
/// expression admits on either side of its match, and a whole-value expression has to
/// state.
const ANY: &str = ".*";

/// The anchor a pattern carries at its start.
const ANCHOR_START: char = '^';

/// The anchor a pattern carries at its end.
const ANCHOR_END: char = '$';

/// What a character class opens with in a modelled pattern.
const CLASS_OPEN: char = '[';

/// What a character class closes with in a modelled pattern.
const CLASS_CLOSE: char = ']';

/// The escape a character class spells a literal `]` or a shorthand class with.
const ESCAPE: char = '\\';

/// `modelled` as a refusal reports it: the whole-value form of the modelled find
/// expression (see the module docs).
#[must_use]
pub fn reported_pattern(modelled: &str) -> String {
    let (start_anchored, after_start) = match modelled.strip_prefix(ANCHOR_START) {
        Some(rest) => (true, rest),
        None => (false, modelled),
    };
    let (end_anchored, core) = match strip_end_anchor(after_start) {
        Some(rest) => (true, rest),
        None => (false, after_start),
    };
    let mut reported = String::with_capacity(core.len() + 2 * ANY.len());
    if !start_anchored {
        reported.push_str(ANY);
    }
    reported.push_str(core);
    if !end_anchored {
        reported.push_str(ANY);
    }
    reported
}

/// `pattern` without the end ANCHOR, or `None` when it carries none.
///
/// A trailing `$` the expression ESCAPES is the dollar CHARACTER, not the anchor, and a
/// character class is what escapes it — so it is counted rather than assumed: the `$` is
/// escaped when an odd number of backslashes immediately precedes it.
fn strip_end_anchor(pattern: &str) -> Option<&str> {
    let head = pattern.strip_suffix(ANCHOR_END)?;
    let escapes = head.chars().rev().take_while(|ch| *ch == '\\').count();
    if escapes % 2 == 0 {
        Some(head)
    } else {
        None
    }
}

/// Whether a pattern clause WITHHOLDS the value it refused: so for a member whose modelled
/// pattern, anchored at both ends, admits nothing but a run of ONE character class, and so
/// not for one whose pattern states structure of its own (RULE 2).
///
/// Decided from the MODEL, so it holds for every member so constrained, wherever the member
/// arrives and whichever operation takes it.
fn withholds_value(modelled_pattern: &str) -> bool {
    let Some(core) = modelled_pattern
        .strip_prefix(ANCHOR_START)
        .and_then(strip_end_anchor)
    else {
        return false;
    };
    // What follows the class is the repetition of it, or nothing at all when the pattern
    // admits a single character.
    after_one_character_class(core).is_some_and(|rest| rest.is_empty() || is_repetition(rest))
}

/// What follows the ONE character class `core` opens with, or `None` when `core` does not
/// open with a class or that class is never closed.
///
/// A `]` the class ESCAPES is the bracket CHARACTER rather than the class's end, so the
/// escapes are followed rather than assumed.
fn after_one_character_class(core: &str) -> Option<&str> {
    let inner = core.strip_prefix(CLASS_OPEN)?;
    let mut escaped = false;
    for (offset, character) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            ESCAPE => escaped = true,
            CLASS_CLOSE => return Some(&inner[offset + character.len_utf8()..]),
            _ => {}
        }
    }
    None
}

/// Whether `quantifier` repeats the term before it and states nothing else — `{n}`, `{n,}`,
/// `{n,m}`, `+` or `*` — which is all an opaque value's pattern carries beyond its
/// character class.
fn is_repetition(quantifier: &str) -> bool {
    if quantifier == "+" || quantifier == "*" {
        return true;
    }
    let Some(bounds) = quantifier
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return false;
    };
    let mut parts = bounds.split(',');
    let least = parts.next().unwrap_or_default();
    let most = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let digits = |text: &str| !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit());
    // An exact count (`{n}`) states no upper bound, and an open one (`{n,}`) leaves it
    // empty; both are repetitions.
    digits(least) && most.is_none_or(|most| most.is_empty() || digits(most))
}

/// One `@pattern` violation as this service reports it: the member it names, the pattern
/// in the form RULE 1 reports, and the value only when there is one to show.
///
/// `shown_value` is `None` for a `@sensitive` member, whose value a refusal withholds, and
/// a value RULE 2 withholds is dropped here — either way no value is left to show, which is
/// also what marks the violation sensitive, so the framework's clause names the member
/// alone rather than reporting the value as `null` (the way it reports a member that was
/// absent).
fn pattern_violation(
    member: &str,
    modelled_pattern: &str,
    shown_value: Option<&str>,
) -> Violation {
    let shown = shown_value.filter(|_| !withholds_value(modelled_pattern));
    Violation {
        path: member.to_string(),
        kind: ViolationKind::Pattern(reported_pattern(modelled_pattern)),
        value: shown.map(str::to_string),
        sensitive: shown.is_none(),
    }
}

/// The whole `message` of the refusal of ONE member that violates `modelled_pattern`: the
/// framework's validation envelope over the one clause [`pattern_violation`] describes.
///
/// For the pattern the request boundary cannot check itself; everything the boundary DOES
/// check is reworded by [`reworded`] instead, from the violations the boundary found.
#[must_use]
pub fn pattern_violation_message(
    member: &str,
    modelled_pattern: &str,
    shown_value: Option<&str>,
) -> String {
    // One violation always renders, so the envelope is never absent here.
    envelope(&[pattern_violation(member, modelled_pattern, shown_value)]).unwrap_or_default()
}

/// Whether `violation` is one of the clauses the rules above word, so a refusal carrying it
/// is restated here rather than left as the framework states it: a reported `@pattern`
/// (RULES 1 and 2) or an absent member whose clause still states a value (RULE 3).
fn worded_here(violation: &Violation) -> bool {
    match violation.kind {
        ViolationKind::Pattern(_) => true,
        ViolationKind::MissingRequiredMember => !violation.sensitive,
        _ => false,
    }
}

/// How this service states a refusal the framework made before any handler ran, or `None`
/// to keep the framework's own wording.
///
/// Only the clauses the rules above word are this service's to state, so a refusal carrying
/// none of them is left entirely alone; one carrying any is restated clause for clause
/// through the framework's own envelope, with every pattern in whole-value form (RULE 1),
/// the value of an opaque member withheld (RULE 2) and an absent member named alone
/// (RULE 3).
#[must_use]
pub fn reworded(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    if !violations.iter().any(worded_here) {
        return None;
    }
    let reported: Vec<Violation> = violations
        .iter()
        .map(|violation| match &violation.kind {
            ViolationKind::Pattern(modelled) => {
                pattern_violation(&violation.path, modelled, violation.value.as_deref())
            }
            // RULE 3: the member was not carried at all, so the clause names it alone.
            ViolationKind::MissingRequiredMember => Violation {
                value: None,
                sensitive: true,
                ..violation.clone()
            },
            _ => violation.clone(),
        })
        .collect();
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: envelope(&reported)?,
    })
}

#[cfg(test)]
mod tests {
    use super::{pattern_violation_message, reported_pattern, reworded};
    use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
    use ::smithy_server_runtime::Refusal;

    /// RULE: a modelled pattern is reported in whole-value form — each outer anchor it
    /// carries dropped, each one it lacks spelled out as `.*`.
    ///
    /// The rows are the modelled patterns of this service's own members, differing along
    /// what the rule generalises over: anchored at both ends, anchored at neither, and
    /// (the rule's remaining case, which no member of this model declares) anchored at one
    /// end only. SOURCE for every modelled pattern below:
    /// `smithy_query(query="shape", shape="AccountPoolName,DomainId,AwsRegion,FormTypeName,GroupIdentifier")`.
    #[test]
    fn a_modelled_pattern_is_reported_as_its_whole_value_form() {
        let rows: &[(&str, &str, &str)] = &[
            ("AccountPoolName", r"^[\w -]+$", r"[\w -]+"),
            (
                "DomainId",
                r"^dzd[-_][a-zA-Z0-9_-]{1,36}$",
                r"dzd[-_][a-zA-Z0-9_-]{1,36}",
            ),
            (
                "AwsRegion",
                r"^[a-z]{2}-[a-z]{4,10}-\d$",
                r"[a-z]{2}-[a-z]{4,10}-\d",
            ),
            // Alternatives anchored one by one: only the OUTERMOST anchors are the
            // expression's own, so the `$` and `^` inside the alternation stay.
            (
                "FormTypeName",
                r"^(amazon.datazone.)?(?![0-9_])\w+$|^_\w*[a-zA-Z0-9]\w*$",
                r"(amazon.datazone.)?(?![0-9_])\w+$|^_\w*[a-zA-Z0-9]\w*",
            ),
            // Anchored at neither end, so both sides are spelled out.
            (
                "GroupIdentifier",
                r"(^([0-9a-f]{10}-|)[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$|[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r  ]+)",
                r".*(^([0-9a-f]{10}-|)[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$|[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r  ]+).*",
            ),
            // The rule's remaining cases, which this model declares for no member: one
            // outer anchor only, and a trailing dollar CHARACTER, which is escaped and so
            // is not an anchor at all.
            ("anchored at the start only", r"^[0-9]+", r"[0-9]+.*"),
            ("anchored at the end only", r"[0-9]+$", r".*[0-9]+"),
            ("a trailing escaped dollar", r"^[0-9]+\$", r"[0-9]+\$.*"),
        ];

        for (case, modelled, expected) in rows {
            let actual = reported_pattern(modelled);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE 2: the reported pattern reaches the message, and whether the offending value is
    /// shown is decided by the member — a `@sensitive` member's value is withheld, so is an
    /// opaque resource identifier's, and the clause then names the member alone.
    ///
    /// The rows differ along what decides that: the kind of member, how its modelled
    /// pattern is built, and whether a value was handed in at all. SOURCE for every modelled
    /// pattern below: `smithy_query(query="shape",
    /// shape="AccountPoolName,DomainId,NotebookRunId,EnvironmentProfileId,GroupIdentifier")`.
    #[test]
    fn a_pattern_refusal_names_the_member_and_shows_only_a_value_it_may_show() {
        for (case, member, modelled, shown, expected) in [
            (
                "a sensitive member",
                "name",
                r"^[\w -]+$",
                None,
                r"1 validation error detected: Value at 'name' failed to satisfy constraint: Member must satisfy regular expression pattern: [\w -]+",
            ),
            (
                "a member whose value is shown",
                "domainIdentifier",
                r"^dzd[-_][a-zA-Z0-9_-]{1,36}$",
                Some("dzd_bad.id"),
                r"1 validation error detected: Value 'dzd_bad.id' at 'domainIdentifier' failed to satisfy constraint: Member must satisfy regular expression pattern: dzd[-_][a-zA-Z0-9_-]{1,36}",
            ),
            (
                "an empty value, which is still a value",
                "groupIdentifier",
                r"(a|b)",
                Some(""),
                r"1 validation error detected: Value '' at 'groupIdentifier' failed to satisfy constraint: Member must satisfy regular expression pattern: .*(a|b).*",
            ),
            // An opaque resource identifier: a value IS handed in and is still withheld,
            // so the clause names the member alone.
            (
                "an opaque identifier whose value was handed in",
                "identifier",
                r"^[a-zA-Z0-9_-]{1,36}$",
                Some("run.with.dots"),
                r"1 validation error detected: Value at 'identifier' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_-]{1,36}",
            ),
            (
                "an opaque identifier admitting the empty string",
                "environmentProfileIdentifier",
                r"^[a-zA-Z0-9_-]{0,36}$",
                Some("profile.with.dots"),
                r"1 validation error detected: Value at 'environmentProfileIdentifier' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_-]{0,36}",
            ),
        ] {
            let actual = pattern_violation_message(member, modelled, shown);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: only a refusal carrying a clause the rules above word is this service's to
    /// state — every other refusal keeps the framework's own wording, which is what `None`
    /// asks for.
    #[test]
    fn a_refusal_this_service_does_not_word_keeps_the_frameworks_wording() {
        for (case, refusal) in [
            (
                "a length bound",
                Refusal::Invalid(vec![Violation {
                    path: "requestReason".to_string(),
                    kind: ViolationKind::MaxLength(4096),
                    value: None,
                    sensitive: true,
                }]),
            ),
            (
                "an absent member the framework already names alone",
                Refusal::Invalid(vec![Violation {
                    path: "name".to_string(),
                    kind: ViolationKind::MissingRequiredMember,
                    value: None,
                    sensitive: true,
                }]),
            ),
            ("an unauthenticated caller", Refusal::Unauthenticated),
        ] {
            let chosen = reworded(&refusal);
            assert!(
                chosen.is_none(),
                "case {case:?}: expected the framework's wording, got {chosen:?}"
            );
        }
    }

    /// RULE 3: a clause about a member the request did not carry names that member alone —
    /// there is no value of it to state, so the clause carries no value token either.
    ///
    /// The rows differ along where the absent member sits: a member of the input, and a
    /// member of a structure nested inside it, whose path names the way in.
    #[test]
    fn an_absent_member_is_named_alone() {
        for (case, path) in [
            ("a member of the input", "notebookIdentifier"),
            ("a member of a nested structure", "forms.1.member.content"),
        ] {
            let refusal = Refusal::Invalid(vec![Violation {
                path: path.to_string(),
                kind: ViolationKind::MissingRequiredMember,
                value: None,
                sensitive: false,
            }]);
            let chosen = reworded(&refusal).expect("an absent member is reworded");
            let expected = format!(
                "1 validation error detected: Value at '{path}' failed to satisfy constraint: \
                 Member must not be null"
            );
            assert_eq!(
                chosen.message, expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                chosen.message
            );
        }
    }

    /// RULE: a refusal carrying SEVERAL violations keeps every clause and its order, with
    /// each reported pattern in whole-value form — the envelope counts what it states.
    #[test]
    fn every_clause_of_a_multi_violation_refusal_is_restated() {
        let refusal = Refusal::Invalid(vec![
            Violation {
                path: "name".to_string(),
                kind: ViolationKind::Pattern(r"^[\w -]+$".to_string()),
                value: None,
                sensitive: true,
            },
            Violation {
                path: "description".to_string(),
                kind: ViolationKind::MaxLength(2048),
                value: None,
                sensitive: true,
            },
        ]);
        let chosen = reworded(&refusal).expect("a refusal reporting a pattern is reworded");
        let expected = "2 validation errors detected: Value at 'name' failed to satisfy \
                        constraint: Member must satisfy regular expression pattern: [\\w -]+; \
                        Value at 'description' failed to satisfy constraint: Member must have \
                        length less than or equal to 2048";
        assert_eq!(
            chosen.message, expected,
            "expected {expected:?}, got {:?}",
            chosen.message
        );
        assert_eq!(
            chosen.code, "ValidationException",
            "a chosen wording replaces the code too, got {:?}",
            chosen.code
        );
    }

    /// RULE 2, decided from the MODELLED pattern alone: a pattern that is one character
    /// class and its repetition, anchored at both ends, constrains an opaque value and its
    /// rejected value is withheld; a pattern stating structure of its own is not.
    ///
    /// The rows differ along how the pattern is built — which class it repeats, how the
    /// repetition is written, what surrounds it and how it is anchored. SOURCE for each
    /// modelled pattern a shape is named for: `smithy_query(query="shape",
    /// shape="NotebookRunId,EnvironmentProfileId,ClientToken,AccountPoolName,DomainId,AwsRegion,GroupIdentifier,AssetTypeIdentifier")`.
    #[test]
    fn only_an_opaque_values_pattern_withholds_the_value_it_refused() {
        let rows: &[(&str, &str, bool)] = &[
            ("NotebookRunId", r"^[a-zA-Z0-9_-]{1,36}$", true),
            (
                "EnvironmentProfileId, admitting empty",
                r"^[a-zA-Z0-9_-]{0,36}$",
                true,
            ),
            ("ClientToken", r"^[\x21-\x7E]+$", true),
            ("AccountPoolName", r"^[\w -]+$", true),
            // The remaining ways one repetition of a class is written, which this model
            // spells for no member: an exact count, an open bound, and zero or more.
            ("an exact count", r"^[a-zA-Z0-9_-]{36}$", true),
            ("an open upper bound", r"^[a-zA-Z0-9_-]{1,}$", true),
            ("zero or more", r"^[a-zA-Z0-9_-]*$", true),
            ("a single character of a class", r"^[a-zA-Z0-9_-]$", true),
            // A class that ESCAPES the bracket character is still one class.
            ("an escaped bracket in the class", r"^[a-z\]]+$", true),
            // Structure of its own: a literal prefix, an alternation, look-around, more
            // than one term, or no anchoring at all.
            ("DomainId", r"^dzd[-_][a-zA-Z0-9_-]{1,36}$", false),
            ("AwsRegion", r"^[a-z]{2}-[a-z]{4,10}-\d$", false),
            ("AssetTypeIdentifier", r"^(?!\.)[\w\.]*\w$", false),
            (
                "GroupIdentifier, anchored at neither end",
                r"(^([0-9a-f]{10}-|)[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$|[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r  ]+)",
                false,
            ),
            ("the class twice", r"^[a-zA-Z0-9_-]{1,36}[a-zA-Z0-9_-]$", false),
            (
                "the class anchored at one end only",
                r"^[a-zA-Z0-9_-]{1,36}",
                false,
            ),
            ("a literal, which is no class at all", r"^MANUAL$", false),
        ];

        for (case, modelled, withheld) in rows {
            let actual = super::withholds_value(modelled);
            assert_eq!(
                actual, *withheld,
                "case {case:?}: expected withholding to be {withheld:?}, got {actual:?}"
            );
        }
    }

    /// RULE 2 over the violations the request boundary itself found: the value of a member
    /// the framework did NOT mark sensitive is withheld all the same when the member holds
    /// an opaque value, and kept when the pattern states structure of its own — and the rest
    /// of the clause is untouched either way.
    #[test]
    fn a_boundary_refusal_withholds_an_opaque_values_value() {
        for (case, path, modelled, rejected, expected) in [
            (
                "an opaque identifier in a path label",
                "identifier",
                r"^[a-zA-Z0-9_-]{1,36}$",
                "run.with.dots",
                r"1 validation error detected: Value at 'identifier' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_-]{1,36}",
            ),
            (
                "an opaque identifier in the body",
                "notebookIdentifier",
                r"^[a-zA-Z0-9_-]{1,36}$",
                "notebook.with.dots",
                r"1 validation error detected: Value at 'notebookIdentifier' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_-]{1,36}",
            ),
            (
                "an opaque token",
                "clientToken",
                r"^[\x21-\x7E]+$",
                "token with spaces",
                r"1 validation error detected: Value at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [\x21-\x7E]+",
            ),
            (
                "a member whose pattern states structure of its own",
                "domainIdentifier",
                r"^dzd[-_][a-zA-Z0-9_-]{1,36}$",
                "dzd_bad.scope",
                r"1 validation error detected: Value 'dzd_bad.scope' at 'domainIdentifier' failed to satisfy constraint: Member must satisfy regular expression pattern: dzd[-_][a-zA-Z0-9_-]{1,36}",
            ),
        ] {
            let refusal = Refusal::Invalid(vec![Violation {
                path: path.to_string(),
                kind: ViolationKind::Pattern(modelled.to_string()),
                value: Some(rejected.to_string()),
                sensitive: false,
            }]);
            let chosen = reworded(&refusal).expect("a refusal reporting a pattern is reworded");
            assert_eq!(
                chosen.message, expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                chosen.message
            );
        }
    }
}
