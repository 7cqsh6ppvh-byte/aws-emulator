// SPDX-License-Identifier: CC0-1.0

//! EVERY clause one `accountAlias` draws from the constraints its member declares, in ONE
//! counted envelope.
//!
//! THE RULE UNDER TEST: when a single value is outside more than one constraint its member
//! declares, the request is refused with ONE standard validation envelope — `N validation
//! error(s) detected: ` over one clause per violation, the `@length` clause first and the
//! `@pattern` clause after it — and never with whichever clause some layer happened to read
//! first. `accountAlias` declares `@length min 1 max 30` and the ECMA-262 `@pattern`
//! `^[\w\- ]+$` (`smithy_query(query="shape",shape="awsAccountAlias")`), so a value that is
//! outside the bounds AND outside the expression names BOTH clauses, whichever of the two
//! readings of that expression caught it, and nothing is recorded for it.
//!
//! Why both readings have to be driven: a modelled `@pattern` is an ECMA-262 expression and
//! its `\w` is the ASCII class `[A-Za-z0-9_]`, while the engine the request boundary's
//! centralized constraint walk compiles a `@pattern` with reads `\w` as the UNICODE word
//! class. A value whose offending character is plain ASCII is therefore one both readings
//! refuse, and a value whose offending character is a non-ASCII word character is one only
//! the modelled reading refuses — and the rule above says the two answer the same shape: the
//! same clause count, for the same member, in the same order.
//!
//! The tables are that rule rather than one recorded request: the rows are the cross product
//! of the LENGTH axis (the empty value, both published bounds, one character past the maximum
//! and twice the maximum) with the CHARSET axis (a value made only of admitted characters,
//! two characters outside the class that are plain ASCII, and one non-ASCII word character of
//! each kind the Unicode class carries). The 31-character Cyrillic value the issue cited is
//! one row of it.

use crate::slack_channel_configurations::{Emulator, Reply};

/// `awsAccountAlias`'s declared `@length` bounds, as the model states them
/// (`smithy_query(query="shape",shape="awsAccountAlias")`), written out here so what this
/// suite holds the service to is not read back off the code under test.
const ACCOUNT_ALIAS_MIN_LEN: usize = 1;
const ACCOUNT_ALIAS_MAX_LEN: usize = 30;

/// The same member's declared `@pattern` as a CLAUSE states it: the model's `^[\w\- ]+$`
/// without the anchor pair this service drops from a reported expression.
const ACCOUNT_ALIAS_STATED_PATTERN: &str = r"[\w\- ]+";

/// The member path every clause here names, in the lowerCamel spelling the envelope states a
/// member with.
const ACCOUNT_ALIAS_PATH: &str = "accountAlias";

/// The alias the account already holds when a row submits a refused one, so each refusal is
/// shown to leave the stored value alone.
const STORED_ALIAS: &str = "keep-me";

/// The character every row pads a value with: an ASCII letter, which the expression admits,
/// so the only thing wrong with a row's value is what that row sets out to be wrong with it.
const PADDING: char = 'a';

/// Characters the declared expression does NOT admit, each as the kind of character it is.
///
/// The first two are plain ASCII — outside the class on BOTH readings of `\w`, so the request
/// boundary's own engine refuses them too. The rest are word characters of the UNICODE class
/// that the modelled ECMA-262 `\w` = `[A-Za-z0-9_]` does not hold: a letter with a diacritic,
/// letters of two other scripts, a digit of another numbering system (category Nd), a
/// combining mark (category Mn) and a connector punctuation character (category Pc). Written
/// out from that reading of `^[\w\- ]+$`
/// (`smithy_query(query="shape",shape="awsAccountAlias")`); the Cyrillic letter is the one the
/// issue cited and the others are not.
const CHARACTERS_OUTSIDE_THE_CLASS: [(&str, char); 8] = [
    ("an exclamation mark", '!'),
    ("a tab", '\t'),
    ("a Latin letter with a diaeresis", 'ü'),
    ("a Cyrillic letter", 'ж'),
    ("a CJK ideograph", '日'),
    ("an Arabic-Indic digit", '٣'),
    ("a combining acute accent U+0301", '\u{0301}'),
    ("the undertie U+203F", '\u{203F}'),
];

/// Whether the character outside the class is one the request boundary's own engine would
/// refuse too — which is what makes a row a second READING of the same rule rather than a
/// second value.
fn both_readings_refuse(character: char) -> bool {
    character.is_ascii()
}

/// The lengths a row submits, in characters: the empty value, both published bounds, one
/// character past the maximum, and twice the maximum — so the length axis covers each bound
/// and one step outside it.
fn lengths() -> Vec<(String, usize)> {
    vec![
        ("the empty value".to_string(), 0),
        (
            format!("the published minimum of {ACCOUNT_ALIAS_MIN_LEN}"),
            ACCOUNT_ALIAS_MIN_LEN,
        ),
        ("two characters".to_string(), 2),
        (
            format!("the published maximum of {ACCOUNT_ALIAS_MAX_LEN}"),
            ACCOUNT_ALIAS_MAX_LEN,
        ),
        (
            "one character past the published maximum".to_string(),
            ACCOUNT_ALIAS_MAX_LEN + 1,
        ),
        (
            "twice the published maximum".to_string(),
            ACCOUNT_ALIAS_MAX_LEN * 2,
        ),
    ]
}

/// A value of exactly `length` characters whose last character is `offender` when the row
/// carries one — padded with a character the expression admits, so length and charset are the
/// two axes a row varies along and nothing else.
fn value_of(length: usize, offender: Option<char>) -> String {
    let padding = |count: usize| PADDING.to_string().repeat(count);
    match offender {
        Some(character) if length > 0 => format!("{}{character}", padding(length - 1)),
        _ => padding(length),
    }
}

/// The clause a value shorter than the declared minimum draws.
fn min_length_clause(value: &str) -> String {
    format!(
        "Value '{value}' at '{ACCOUNT_ALIAS_PATH}' failed to satisfy constraint: Member must have \
         length greater than or equal to {ACCOUNT_ALIAS_MIN_LEN}"
    )
}

/// The clause a value longer than the declared maximum draws.
fn max_length_clause(value: &str) -> String {
    format!(
        "Value '{value}' at '{ACCOUNT_ALIAS_PATH}' failed to satisfy constraint: Member must have \
         length less than or equal to {ACCOUNT_ALIAS_MAX_LEN}"
    )
}

/// The clause a value outside the declared expression draws.
fn pattern_clause(value: &str) -> String {
    format!(
        "Value '{value}' at '{ACCOUNT_ALIAS_PATH}' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: {ACCOUNT_ALIAS_STATED_PATTERN}"
    )
}

/// Whether the declared expression admits `value`, read independently of the code under test:
/// `^[\w\- ]+$` with `\w` the ECMA-262 ASCII class `[A-Za-z0-9_]`, the escaped literal hyphen
/// and the space, quantified at least once.
fn admitted_by_the_expression(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_- ".contains(character))
}

/// Every clause `value` owes, in the order the declared constraints are drawn in: the one
/// `@length` bound it breaks, then the `@pattern` it is outside of.
fn expected_clauses(value: &str) -> Vec<String> {
    let length = value.chars().count();
    let mut clauses = Vec::new();
    if length < ACCOUNT_ALIAS_MIN_LEN {
        clauses.push(min_length_clause(value));
    } else if length > ACCOUNT_ALIAS_MAX_LEN {
        clauses.push(max_length_clause(value));
    }
    if !admitted_by_the_expression(value) {
        clauses.push(pattern_clause(value));
    }
    clauses
}

/// The AWS validation envelope over `clauses`: counted, singular for one clause, and the
/// clauses joined in the order they were drawn.
fn envelope(clauses: &[String]) -> String {
    if clauses.len() == 1 {
        return format!("1 validation error detected: {}", clauses[0]);
    }
    format!(
        "{} validation errors detected: {}",
        clauses.len(),
        clauses.join("; ")
    )
}

/// One row: the value submitted and what names it in a failure message.
#[derive(Debug, Clone)]
struct Case {
    label: String,
    submitted: String,
}

/// The whole table: every length crossed with every charset choice — a value of admitted
/// characters only, and one carrying each character outside the class. A row of the empty
/// value carries no offending character, because there is no character in it to be one.
fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (length_label, length) in lengths() {
        let mut charsets: Vec<(String, Option<char>)> =
            vec![("admitted characters only".to_string(), None)];
        if length > 0 {
            charsets.extend(
                CHARACTERS_OUTSIDE_THE_CLASS
                    .iter()
                    .map(|(character_case, character)| {
                        ((*character_case).to_string(), Some(*character))
                    }),
            );
        }
        for (charset_label, offender) in charsets {
            cases.push(Case {
                label: format!("{length_label}, {charset_label}"),
                submitted: value_of(length, offender),
            });
        }
    }
    cases
}

/// The member paths and the constraint each clause of `message` names, in the order they
/// appear — the SHAPE of the answer, with the values the clauses quote left out.
fn clause_shape(message: &str) -> Vec<String> {
    message
        .split("; ")
        .filter_map(|clause| clause.split_once(" at '"))
        .map(|(_, rest)| rest.to_string())
        .collect()
}

/// The alias `GetAccountAlias` reports, or `None` when the account holds none.
async fn reported_alias(case: &str, emulator: &Emulator) -> Option<String> {
    let got = emulator.get_alias().await;
    assert_eq!(
        got.status, 200,
        "case {case:?}: expected the get to answer HTTP 200, got {} / {}",
        got.status, got.body
    );
    got.string("accountAlias")
}

/// The `message` a refusal carried, with its status and error code checked first.
fn refusal_message(case: &str, submitted: &str, reply: &Reply) -> String {
    assert_eq!(
        reply.status, 400,
        "case {case:?} ({submitted:?}): expected HTTP 400, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ValidationException",
        "case {case:?} ({submitted:?}): expected ValidationException, got {:?} / {}",
        reply.error_type, reply.body
    );
    reply.string("message").unwrap_or_else(|| {
        panic!(
            "case {case:?} ({submitted:?}): the refusal carries no message: {}",
            reply.body
        )
    })
}

#[tokio::test]
async fn a_put_names_every_declared_constraint_its_alias_is_outside_of() {
    for case in cases() {
        let label = &case.label;
        let submitted = &case.submitted;
        let expected_clauses = expected_clauses(submitted);

        let emulator = Emulator::new();
        let stored = emulator.put_alias(STORED_ALIAS).await;
        assert_eq!(
            stored.status, 200,
            "case {label:?}: expected the fixture put to answer HTTP 200, got {} / {}",
            stored.status, stored.body
        );

        let reply = emulator.put_alias(submitted).await;
        if expected_clauses.is_empty() {
            assert_eq!(
                reply.status, 200,
                "case {label:?} ({submitted:?}): expected the put to answer HTTP 200, got {} / {}",
                reply.status, reply.body
            );
            let reported = reported_alias(label, &emulator).await;
            assert_eq!(
                reported.as_deref(),
                Some(submitted.as_str()),
                "case {label:?}: expected the persisted alias to be reported, got {reported:?}"
            );
            continue;
        }

        let expected = envelope(&expected_clauses);
        let message = refusal_message(label, submitted, &reply);
        assert_eq!(
            message, expected,
            "case {label:?} ({submitted:?}): expected {expected:?}, got {message:?}"
        );

        // And nothing was written for a refused put, so the read path still reports the
        // alias the account held.
        let reported = reported_alias(label, &emulator).await;
        assert_eq!(
            reported.as_deref(),
            Some(STORED_ALIAS),
            "case {label:?} ({submitted:?}): expected the stored alias to be unchanged, got \
             {reported:?}"
        );
    }
}

#[tokio::test]
async fn an_alias_outside_both_its_bounds_and_its_expression_names_both_clauses() {
    // The combination at the centre of the rule, driven on its own: a value past the declared
    // maximum whose characters the declared expression also refuses owes TWO clauses, counted
    // in one envelope, the length clause before the pattern clause — not whichever of them one
    // layer reached first.
    for (character_case, character) in CHARACTERS_OUTSIDE_THE_CLASS {
        for length in [ACCOUNT_ALIAS_MAX_LEN + 1, ACCOUNT_ALIAS_MAX_LEN * 2] {
            let label = format!("{character_case}, in a value of {length} characters");
            let submitted = value_of(length, Some(character));
            let expected = envelope(&[max_length_clause(&submitted), pattern_clause(&submitted)]);

            let emulator = Emulator::new();
            let reply = emulator.put_alias(&submitted).await;
            let message = refusal_message(&label, &submitted, &reply);
            assert_eq!(
                message, expected,
                "case {label:?} ({submitted:?}): expected {expected:?}, got {message:?}"
            );
            assert!(
                message.starts_with("2 validation errors detected: "),
                "case {label:?} ({submitted:?}): expected a counted envelope over both clauses, \
                 got {message:?}"
            );

            // A refused put mints no alias, so the read path reports the absent member.
            let reported = reported_alias(&label, &emulator).await;
            assert_eq!(
                reported, None,
                "case {label:?} ({submitted:?}): expected no alias to be recorded, got \
                 {reported:?}"
            );
        }
    }
}

#[tokio::test]
async fn both_readings_of_the_expression_answer_one_value_the_same_shape() {
    // The same length violation crossed with a character outside the class on both readings
    // and with one only the modelled reading refuses: the clause count and what each clause
    // names, in order, are the same on the wire — only the value the clauses quote differs,
    // because that is all the rows differ in.
    let emulator = Emulator::new();
    let mut shapes: Vec<(String, Vec<String>)> = Vec::new();
    for (character_case, character) in CHARACTERS_OUTSIDE_THE_CLASS {
        let label = format!(
            "{character_case} past the published maximum, {}",
            if both_readings_refuse(character) {
                "outside the class on both readings"
            } else {
                "outside the modelled reading alone"
            }
        );
        let submitted = value_of(ACCOUNT_ALIAS_MAX_LEN + 1, Some(character));
        let reply = emulator.put_alias(&submitted).await;
        let message = refusal_message(&label, &submitted, &reply);
        shapes.push((label, clause_shape(&message)));
    }

    let expected = vec![
        format!(
            "{ACCOUNT_ALIAS_PATH}' failed to satisfy constraint: Member must have length less than \
             or equal to {ACCOUNT_ALIAS_MAX_LEN}"
        ),
        format!(
            "{ACCOUNT_ALIAS_PATH}' failed to satisfy constraint: Member must satisfy regular \
             expression pattern: {ACCOUNT_ALIAS_STATED_PATTERN}"
        ),
    ];
    for (label, shape) in shapes {
        assert_eq!(
            shape, expected,
            "case {label:?}: expected the clauses to name {expected:?} in that order, got {shape:?}"
        );
    }
}
