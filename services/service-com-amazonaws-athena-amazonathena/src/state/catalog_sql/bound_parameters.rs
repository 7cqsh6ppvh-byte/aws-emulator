// SPDX-License-Identifier: CC0-1.0

//! The VALUES bound to a submitted statement's placeholders, as Athena's ANALYSIS reads them.
//!
//! `ExecutionParameters` are "applied sequentially to the parameters in the query in the order
//! in which the parameters occur", and a parameterized query's placeholder takes a VALUE —
//! never SQL text spliced into the statement, which is why the values are bound and not
//! interpolated when the statement runs (`super::super::query_engine::bound_parameter`).
//!
//! Binding is not the whole of it: Athena ANALYSES the statement it is going to run together
//! with the values bound into it, and a value that cannot stand where its placeholder sits
//! fails that analysis — the execution reaches the FAILED state carrying the analysis's own
//! reason, rather than running and answering whatever a coercing engine made of the value. The
//! statement Athena analyses for a submission that names a PREPARED statement is that
//! statement's execution with the values written out as its arguments, which is where a
//! refusal about one of them reports its line and column from.
//!
//! What is judged here is one question, the one Athena's analysis is certain of: a bound value
//! is a value expression, so a value that is a LOGICAL expression over a term of another type
//! is ill-typed wherever it is placed ([`expression_types::logical_term`] — the same judgement
//! the planned statement's own terms are held to). A value this cannot place is left alone: it
//! binds as the value it is, and the engine answers over it.

use ::sqlparser::ast::{Expr, Statement as SqlStatement};

use super::expression_types::{self, ColumnTypes, LogicalTerm};
use super::statement::{Execution, Position};
use super::Failure;

/// The clause Athena writes a prepared statement's arguments after, as its own grammar for
/// running one writes them: the keyword, and the arguments separated by a comma and a space.
const USING: &str = " USING ";

/// What separates two arguments of that clause.
const ARGUMENT_SEPARATOR: &str = ", ";

/// The analysis failure the values BOUND to this submission's placeholders carry, or `None`
/// when every one of them is a value its placeholder can take.
///
/// `submitted` is the query string the request carried, `parsed` its parse, `execute` what an
/// `EXECUTE` submission names (`None` for a submission that is not one) and `parameters` the
/// values bound in order.
#[must_use]
pub fn analysis_failure(
    submitted: &str,
    parsed: Option<&[SqlStatement]>,
    execute: Option<&Execution>,
    parameters: &[String],
) -> Option<Failure> {
    // Arguments the submission WROTE are part of the statement it submitted, so they are
    // analysed in that parse and located by it — the parser recorded where the submission
    // wrote each one.
    if execute.is_some_and(|execute| !execute.arguments.is_empty()) {
        let [statement] = parsed? else {
            return None;
        };
        let found = expression_types::logical_term(statement, &ColumnTypes::default())?;
        return Some(refusal(&found, found.at.unwrap_or(Position::START)));
    }
    let (index, found) = first_ill_typed(parameters)?;
    // A value the REQUEST carried is analysed as an argument of the execution Athena runs: for
    // a submission naming a prepared statement that is the submitted `EXECUTE` with the values
    // written out after it, so the locator is the one that text states; for a parameterized
    // statement submitted on its own it is where that statement wrote the placeholder the
    // value binds to.
    let at = match execute {
        Some(_) => argument_position(submitted, parameters, index, &found),
        None => placeholder_position(submitted, index, &found)?,
    };
    Some(refusal(&found, at))
}

/// The FIRST bound value whose own expression Athena's analysis refuses, with its index.
fn first_ill_typed(parameters: &[String]) -> Option<(usize, LogicalTerm)> {
    parameters.iter().enumerate().find_map(|(index, parameter)| {
        let expression = parsed_expression(parameter)?;
        let found = expression_types::logical_term(&expression, &ColumnTypes::default())?;
        Some((index, found))
    })
}

/// The refusal one ill-typed bound value is reported as, at `at`.
fn refusal(found: &LogicalTerm, at: Position) -> Failure {
    Failure::logical_term_not_boolean(at, &found.actual)
}

/// The expression a bound value is, read by the SQL parser this crate already depends on —
/// never by a reader of expression syntax written here — under the same bounds a submitted
/// statement is read under ([`super::statement::parse_expression`], which counts the value's
/// tokens before anything recursive runs over it). `None` for a value that is no expression of
/// this language, or one past those bounds: either way it binds as the text it is.
fn parsed_expression(parameter: &str) -> Option<Expr> {
    super::statement::parse_expression(parameter)
}

/// Where the ill-typed term of the argument at `index` is written in the text Athena analyses
/// the submission's bound values as: the submitted statement, then the arguments written out
/// after it, with the term's own place inside its argument added.
fn argument_position(
    submitted: &str,
    parameters: &[String],
    index: usize,
    found: &LogicalTerm,
) -> Position {
    // The arguments are written after the submitted text, so they are on its LAST line and
    // start at the column that line ends at.
    let lines = submitted.lines().count().max(1);
    let last_line = submitted.lines().next_back().unwrap_or_default();
    let written_before: usize = parameters
        .iter()
        .take(index)
        .map(|parameter| parameter.chars().count() + ARGUMENT_SEPARATOR.chars().count())
        .sum();
    let column = last_line.chars().count()
        + USING.chars().count()
        + written_before
        + inside_the_argument(found);
    Position {
        line: u64::try_from(lines).unwrap_or(1),
        column: u64::try_from(column.saturating_add(1)).unwrap_or(1),
    }
}

/// Where the ill-typed term is written for a value bound into the statement the submission
/// itself carries: the placeholder that value binds to — the `index`th one the statement wrote
/// — with the term's own place inside the value added.
fn placeholder_position(submitted: &str, index: usize, found: &LogicalTerm) -> Option<Position> {
    use ::sqlparser::tokenizer::Token;

    let tokens = super::grammar::significant_tokens(submitted);
    let placeholder = tokens
        .iter()
        .filter(|token| matches!(token.token, Token::Placeholder(..)))
        .nth(index)?;
    let at = super::grammar::position_of(placeholder);
    Some(Position {
        line: at.line,
        column: at
            .column
            .saturating_add(u64::try_from(inside_the_argument(found)).unwrap_or(0)),
    })
}

/// How far into its own argument the ill-typed term sits: the columns before it on the
/// argument's first line, which is where a value written as one line carries every term.
fn inside_the_argument(found: &LogicalTerm) -> usize {
    let column = found.at.map_or(1, |at| at.column);
    usize::try_from(column.saturating_sub(1)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::statement::parse_statements;

    /// What an `EXECUTE` submission names, read off its own parse.
    fn execution(submitted: &str) -> Option<Execution> {
        super::super::statement::execution_of(parse_statements(submitted).as_deref())
    }

    /// The failure a submission's bound values carry, as a caller reads it.
    fn failure(submitted: &str, parameters: &[&str]) -> Option<String> {
        let parsed = parse_statements(submitted);
        let execute = execution(submitted);
        let parameters: Vec<String> = parameters.iter().map(|value| (*value).to_string()).collect();
        analysis_failure(
            submitted,
            parsed.as_deref(),
            execute.as_ref(),
            &parameters,
        )
        .map(|failure| failure.message)
    }

    /// RULE: a bound value that is a logical expression over a term of another type fails the
    /// analysis, located in the text Athena analyses the submission's values as; every value
    /// that is a value its placeholder can take is left to bind.
    ///
    /// The rows span what the rule generalises over: how the value arrives (as
    /// `ExecutionParameters` of an `EXECUTE`, as an argument the submission wrote, as a value
    /// of a parameterized statement submitted on its own), which position it binds at, the
    /// connective it is written with, the type of the offending term, and the values the rule
    /// does not reach at all.
    #[test]
    fn a_bound_value_that_cannot_stand_at_its_placeholder_fails_the_analysis() {
        // (case, the submitted text, the values bound, the message the analysis reports)
        let cases: Vec<(&str, &str, Vec<&str>, Option<&str>)> = vec![
            (
                "a disjunction bound to the one placeholder of a prepared statement",
                "EXECUTE stmt",
                vec!["2 OR 1=1"],
                // `EXECUTE stmt USING 2 OR 1=1`: the term is the `2` at column 21.
                Some(
                    "TYPE_MISMATCH: line 1:20: Logical expression term must evaluate to a \
                     boolean (actual: integer)",
                ),
            ),
            (
                "the same value bound at the SECOND placeholder",
                "EXECUTE stmt",
                vec!["7", "2 OR 1=1"],
                Some(
                    "TYPE_MISMATCH: line 1:23: Logical expression term must evaluate to a \
                     boolean (actual: integer)",
                ),
            ),
            (
                "a conjunction over a character term",
                "EXECUTE stmt",
                vec!["'a' AND 1=1"],
                Some(
                    "TYPE_MISMATCH: line 1:20: Logical expression term must evaluate to a \
                     boolean (actual: varchar(1))",
                ),
            ),
            (
                "a negation of a number",
                "EXECUTE stmt",
                vec!["NOT 5"],
                Some(
                    "TYPE_MISMATCH: line 1:24: Logical expression term must evaluate to a \
                     boolean (actual: integer)",
                ),
            ),
            (
                "an argument the submission wrote itself",
                "EXECUTE stmt USING 2 OR 1=1",
                vec!["2 OR 1=1"],
                Some(
                    "TYPE_MISMATCH: line 1:20: Logical expression term must evaluate to a \
                     boolean (actual: integer)",
                ),
            ),
            (
                "a value of a parameterized statement submitted on its own",
                "SELECT id FROM t WHERE id = ?",
                vec!["2 OR 1=1"],
                Some(
                    "TYPE_MISMATCH: line 1:29: Logical expression term must evaluate to a \
                     boolean (actual: integer)",
                ),
            ),
            (
                "a whole number, which every numeric placeholder takes",
                "EXECUTE stmt",
                vec!["2"],
                None,
            ),
            (
                "a character value",
                "EXECUTE stmt",
                vec!["'bravo'"],
                None,
            ),
            (
                "a value that is no expression of this language",
                "EXECUTE stmt",
                vec!["not a value at all"],
                None,
            ),
            (
                "a truth-valued expression, whose terms are both booleans",
                "EXECUTE stmt",
                vec!["1=1 OR 2=2"],
                None,
            ),
            ("no values bound at all", "EXECUTE stmt", Vec::new(), None),
        ];

        for (case, submitted, parameters, expected) in &cases {
            let actual = failure(submitted, parameters);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a bound value is read under the same bounds a submitted statement is read under,
    /// so a value past the token bound is not read here at all — it binds as the text it is,
    /// and nothing recursive walks a tree its own length deep.
    ///
    /// The rows span both sides of that bound with the ONE value form whose tree grows a node
    /// per operator at constant parser depth, a left-associative connective chain: a chain
    /// inside the bound is analysed (and refused, because its first term is a number), and the
    /// same chain past the bound is not analysed at all.
    #[test]
    fn a_value_past_the_token_bound_is_not_read_here() {
        let bound = super::super::statement::MAX_STATEMENT_TOKENS;
        // Each term is four tokens (`1`, `=`, `1`, `OR`), so the count of terms that stays
        // inside the bound and the one that passes it are both derived from the bound itself.
        let chain = |terms: usize| format!("2{}", " OR 1=1".repeat(terms));
        // (case, the value bound, whether the analysis reads it)
        let cases: Vec<(&str, String, bool)> = vec![
            ("a chain well inside the bound", chain(4), true),
            ("a chain at the bound", chain(bound / 4 - 1), true),
            ("a chain past the bound", chain(bound), false),
            ("a chain far past the bound", chain(bound * 4), false),
        ];

        for (case, value, read) in &cases {
            let actual = failure("EXECUTE stmt", &[value.as_str()]);
            assert_eq!(
                actual.is_some(),
                *read,
                "case {case:?}: expected the analysis to read it: {read}, got {actual:?}"
            );
        }
    }
}
