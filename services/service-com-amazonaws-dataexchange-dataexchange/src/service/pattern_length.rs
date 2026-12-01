// SPDX-License-Identifier: CC0-1.0

//! The LENGTH a member's modelled `@pattern` fixes, for the form that fixes one: a run of a
//! single character set between a fewest and a most, which is what the model writes as
//! `^<class>{min,max}$`.
//!
//! This service states a value outside a member's modelled form as a fault of the request's
//! own parameters, and for such a form the clause it states names what the value failed
//! rather than the expression it failed against (see [`super::boundary_refusal`]): the bound
//! it missed, or the character set it strayed out of. Both are facts about the pattern, so
//! both are read off the pattern rather than written down a second time beside it — the model
//! constrains an identifier of this service by exactly that form
//! (`smithy_query(query="shape", shape="Id")` -> `@pattern ^[a-zA-Z0-9]{30,40}$`), which is
//! the same contract AWS states as a length between two bounds over the alphanumerics.
//!
//! A pattern that is NOT such a run fixes no length to name: an expression carrying literal
//! structure (an ARN) or branching between alternatives bounds the whole value, not a run of
//! one set, so the number its parts happen to add up to is not a bound AWS states and this
//! reading declines to produce one. The caller then words the fault as the expression it is.
//!
//! The expression is read by the regex crate family's own parser rather than by a scan of its
//! text, so the quantifier, the anchors, a group around them and a class written as ranges,
//! as a shorthand or as a POSIX name are all read the way an engine that enforces the pattern
//! reads them. A pattern no parser can read leaves the fact unstated too.
//!
//! The parser states a length in BYTES of the text a pattern matches, so it is asked with its
//! UNICODE mode off: a class is then one byte per character (`\d` is the ten ASCII digits
//! rather than every digit of every script, which would make a twelve-digit form report a
//! bound of forty-eight), the bound it reports is the character count a refusal states, and
//! every class is a set of bytes this reading can compare. Every form this model constrains
//! by a pattern admits ASCII alone, so nothing is lost by reading it that way — and the
//! pattern is still ENFORCED by the framework's own constraint walk, which this reading does
//! not touch: only what a refusal NAMES comes from here.
//!
//! What is read is always a `@pattern` of THIS SERVICE'S MODEL, compiled into the binary and
//! handed back by the walk that enforced it — never text from a request. So the work each
//! call does is fixed by the model rather than sized by a caller, and the depth the walk
//! below descends to is bounded by the parser's own nesting limit.

use ::regex_syntax::hir::{Class, ClassBytes, Hir, HirKind};

/// A modelled form that is a run of ONE character set between two length bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LengthBoundedRun {
    /// The fewest characters a value of this form carries, or `None` where the run fixes no
    /// fewest.
    pub(crate) min: Option<usize>,
    /// The most characters it carries, or `None` where the run is open-ended.
    pub(crate) max: Option<usize>,
    /// Whether the one character set of the run is the ASCII letters and digits — all of
    /// them and nothing else, which is the one set this API names in a refusal.
    pub(crate) alphanumerics: bool,
}

/// `pattern` as a length-bounded run of one character set, or `None` when it is not one: an
/// expression that carries literal characters beside the run, branches between alternatives,
/// or cannot be parsed at all fixes no length this service states.
pub(crate) fn length_bounded_run(pattern: &str) -> Option<LengthBoundedRun> {
    let parsed = parsed_bytewise(pattern)?;
    let class = one_repeated_class(&parsed)?;
    let properties = parsed.properties();
    Some(LengthBoundedRun {
        min: properties.minimum_len(),
        max: properties.maximum_len(),
        alphanumerics: is_the_alphanumerics(class),
    })
}

/// `pattern` parsed with the parser's Unicode mode off, or `None` when no parse of it is
/// possible; see the module header for why that mode.
fn parsed_bytewise(pattern: &str) -> Option<Hir> {
    // `utf8` is off with `unicode`, because a byte-oriented class that could match a byte no
    // character begins with is a parse error under the UTF-8 requirement rather than an
    // expression with nothing to say.
    ::regex_syntax::ParserBuilder::new()
        .unicode(false)
        .utf8(false)
        .build()
        .parse(pattern)
        .ok()
}

/// The ONE character set `expression` is a run of, or `None` when it is a run of more than
/// one — or of something other than a character set.
///
/// An anchor and an empty expression carry no character of their own, so they are passed
/// over; a repetition and a group are runs of whatever is under them; a concatenation is one
/// run only when exactly one of its parts carries characters at all. An alternation is never
/// one run: its branches admit values of different shapes.
fn one_repeated_class(expression: &Hir) -> Option<&ClassBytes> {
    match expression.kind() {
        HirKind::Class(Class::Bytes(class)) => Some(class),
        HirKind::Repetition(repetition) => one_repeated_class(&repetition.sub),
        HirKind::Capture(capture) => one_repeated_class(&capture.sub),
        HirKind::Concat(parts) => {
            let mut carrying = parts.iter().filter(|part| carries_characters(part));
            let only = carrying.next()?;
            if carrying.next().is_some() {
                return None;
            }
            one_repeated_class(only)
        }
        // A Unicode class cannot reach here — the parser's Unicode mode is off — and
        // anything else carries no single character set to name.
        _ => None,
    }
}

/// Whether `part` can contribute a character to a value: an anchor and an empty expression
/// cannot.
fn carries_characters(part: &Hir) -> bool {
    !matches!(part.kind(), HirKind::Look(_) | HirKind::Empty)
}

/// Whether `class` is the ASCII letters and digits: all of them, and nothing else.
fn is_the_alphanumerics(class: &ClassBytes) -> bool {
    let admitted = |value: u8| {
        class
            .ranges()
            .iter()
            .any(|range| (range.start()..=range.end()).contains(&value))
    };
    (u8::MIN..=u8::MAX).all(|value| admitted(value) == value.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the table below: the case, the pattern, the fewest and the most characters
    /// it admits, and whether its one class is the alphanumerics.
    type Row = (&'static str, &'static str, Option<usize>, Option<usize>, bool);

    /// The length a bounded run fixes is its quantifier's own, and the set it names is its
    /// one class.
    ///
    /// The rows differ along what the rule generalises over: the anchors around the
    /// quantifier, a ranged quantifier against a fixed repetition and against an open-ended
    /// one, the class written as ranges in another order, as a shorthand and as a POSIX name,
    /// a class narrower than the alphanumerics and one wider, a form with no quantifier at
    /// all, and a group around the run. Each pattern is one the model of this service declares
    /// or a form of the same shape (`smithy_query(query="shape",
    /// shape="Id,ClientToken,ReceiverPrincipal")`).
    #[test]
    fn a_bounded_runs_quantifier_and_class_state_what_it_admits() {
        // (case, pattern, min, max, whether the class is the alphanumerics)
        let rows: &[Row] = &[
            (
                "the identifier form this model declares",
                r"^[a-zA-Z0-9]{30,40}$",
                Some(30),
                Some(40),
                true,
            ),
            (
                "the same class with its ranges in another order, open-ended",
                r"^[0-9a-zA-Z]+$",
                Some(1),
                None,
                true,
            ),
            (
                "the same class written as a POSIX name",
                r"^[[:alnum:]]{30,40}$",
                Some(30),
                Some(40),
                true,
            ),
            (
                "one unanchored, unquantified character of it",
                r"[a-zA-Z0-9]",
                Some(1),
                Some(1),
                true,
            ),
            (
                "a group around the run",
                r"^([a-zA-Z0-9]{30,40})$",
                Some(30),
                Some(40),
                true,
            ),
            (
                "an account id: a fixed repetition of a narrower class",
                r"^\d{12}$",
                Some(12),
                Some(12),
                false,
            ),
            (
                "a client token: a run of the printable characters, a wider class",
                r"^[\x21-\x7E]{1,64}$",
                Some(1),
                Some(64),
                false,
            ),
        ];

        for (case, pattern, min, max, alphanumerics) in rows {
            let run = length_bounded_run(pattern)
                .unwrap_or_else(|| panic!("case {case}: expected a bounded run of one class"));
            assert_eq!(
                run.min, *min,
                "case {case}: expected the fewest characters {min:?}, got {:?}",
                run.min
            );
            assert_eq!(
                run.max, *max,
                "case {case}: expected the most characters {max:?}, got {:?}",
                run.max
            );
            assert_eq!(
                run.alphanumerics, *alphanumerics,
                "case {case}: expected the alphanumerics to be {alphanumerics}, got {}",
                run.alphanumerics
            );
        }
    }

    /// A pattern that is not a run of one character set fixes no length to name, however the
    /// numbers inside it add up.
    ///
    /// The rows differ along why it is not one: literal characters beside the run, a branch
    /// between two shapes, two runs of different classes, and an expression no parser can
    /// read.
    #[test]
    fn a_pattern_that_is_not_one_run_fixes_no_length() {
        // (case, pattern)
        let rows: &[(&str, &str)] = &[
            (
                "an ARN, which carries literal characters beside its runs",
                r"^arn:aws:dataexchange:[\-a-z0-9]*:(\d{12}):data-grants\/[a-zA-Z0-9]{30,40}$",
                ),
            (
                "an identifier or an ARN naming one, a branch between two shapes",
                r"^[a-zA-Z0-9]{30,40}$|^arn:aws:dataexchange:[\-a-z0-9]*:(\d{12}):data-grants\/[a-zA-Z0-9]{30,40}$",
            ),
            ("two runs of different classes", r"^[a-z]{3}[0-9]{4}$"),
            ("an expression no parser can read", r"^[a-z"),
        ];

        for (case, pattern) in rows {
            let run = length_bounded_run(pattern);
            assert!(
                run.is_none(),
                "case {case}: expected no bound to be named, got {run:?}"
            );
        }
    }
}
