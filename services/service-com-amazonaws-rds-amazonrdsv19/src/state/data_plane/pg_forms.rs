// SPDX-License-Identifier: CC0-1.0

//! The PostgreSQL DDL FORMS the embedded engine has no grammar for, written as the forms it
//! reads.
//!
//! PostgreSQL's column grammar carries two forms that are the ordinary way a schema generates
//! its keys, and the engine behind this endpoint reads neither:
//!
//! * `SERIAL` (and `BIGSERIAL`, `SMALLSERIAL`) — "a notational convenience for creating unique
//!   identifier columns": the column is an integer, `NOT NULL`, whose default comes from a
//!   sequence of its own named `<table>_<column>_seq` ("Numeric Types", Serial Types). So the
//!   type is declared to the engine as an integer and the default as a draw from that sequence
//!   ([`super::pg_sequences`]), which is what the generator the create records then hands out.
//! * an IDENTITY column — `GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY [ ( <sequence
//!   options> ) ]`, the SQL-standard spelling of the same thing: "these clauses create the
//!   column as an identity column … an implicit sequence is attached to it and the column in
//!   new rows will automatically have values from the sequence assigned to it" (`CREATE
//!   TABLE`), and the column is `NOT NULL`. So the clause is written as that same `NOT NULL`
//!   and draw from the column's own sequence, leaving the type the client declared in front of
//!   it as it stands.
//! * a FUNCTION CALL in a column's `DEFAULT` (`DEFAULT gen_random_uuid()`,
//!   `DEFAULT now()`) — "the default value can be an expression" — which the engine reads only
//!   in parentheses, so the call is parenthesised and the engine evaluates it for every row
//!   that omits the column.
//!
//! The pass reads the client's OWN TOKENS, before the session's values are substituted and
//! before the dialect pass renders the rest ([`super::dialect`]), and a statement that carries
//! neither form is handed to the engine exactly as it was.

use ::sqlparser::tokenizer::Token;

use super::dialect::next_significant;
use super::statement_shape::{
    balanced_group, column_opened_at, created_table, forward_operand, is_keyword,
};
use super::EngineWire;

/// The serial types, with the engine's own type for each.
///
/// All three are the engine's one integer storage class: it holds a 64-bit integer, so the
/// width a serial type declares says what the SEQUENCE behind it hands out rather than what
/// the column can hold.
const SERIAL_TYPES: [&str; 6] = [
    "serial",
    "bigserial",
    "smallserial",
    "serial4",
    "serial8",
    "serial2",
];

/// The type a serial column is declared to the engine as.
const SERIAL_STORAGE_TYPE: &str = "INTEGER";

/// The keyword an IDENTITY column's clause opens with.
const IDENTITY_CLAUSE: &str = "GENERATED";

/// The statement with its PostgreSQL DDL forms written as the forms the engine reads, or
/// `None` for a statement that carries none — and for every session not on the PostgreSQL
/// wire, whose own server would not read them either.
#[must_use]
pub fn postgres_forms(wire: EngineWire, tokens: &[Token]) -> Option<String> {
    if wire != EngineWire::Postgres {
        return None;
    }
    let created = created_table(tokens)?;
    let mut out: Vec<String> = Vec::new();
    let mut rewritten = false;
    let mut column: Option<String> = None;
    // Where the column's own NAME is, which is not a declaration of its type.
    let mut column_at: Option<usize> = None;
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        match token {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            _ => {}
        }
        let in_the_list = index >= created.open && index < created.close;
        if in_the_list && depth == 1 && matches!(token, Token::LParen | Token::Comma) {
            column = column_opened_at(tokens, index);
            // The token the definition OPENS with is the column's own NAME: a column named
            // after a type is not a declaration of that type.
            column_at = next_significant(tokens, index + 1);
        }
        if in_the_list && depth == 1 && Some(index) != column_at {
            // A SERIAL column: an integer that is `NOT NULL` and draws its default from the
            // sequence named after the table and the column.
            if let Some(named) = column.as_deref() {
                if SERIAL_TYPES
                    .iter()
                    .any(|serial| is_keyword(token, serial))
                {
                    out.push(format!(
                        "{SERIAL_STORAGE_TYPE} NOT NULL DEFAULT ({}('{}'))",
                        super::pg_sequences::NEXTVAL_FUNCTION,
                        super::pg_sequences::implicit_sequence_name(&created.table, named)
                    ));
                    rewritten = true;
                    index += 1;
                    continue;
                }
            }
            // An IDENTITY column: the clause says the column is `NOT NULL` and takes its
            // value from the sequence implicitly attached to it, which is the sequence named
            // after the table and the column, exactly as a serial column's is.
            if let Some(named) = column.as_deref() {
                if is_keyword(token, IDENTITY_CLAUSE) {
                    if let Some(clause) = identity_clause(tokens, index + 1) {
                        out.push(format!(
                            "NOT NULL DEFAULT ({}('{}'))",
                            super::pg_sequences::NEXTVAL_FUNCTION,
                            super::pg_sequences::implicit_sequence_name(&created.table, named)
                        ));
                        rewritten = true;
                        index = clause.after;
                        continue;
                    }
                }
            }
            // A function call as the column's DEFAULT, which the engine reads in parentheses.
            if is_keyword(token, "DEFAULT") {
                if let Some((call, after)) = default_call(tokens, index + 1) {
                    out.push(format!("DEFAULT ({call})"));
                    rewritten = true;
                    index = after;
                    continue;
                }
            }
        }
        out.push(token.to_string());
        index += 1;
    }
    rewritten.then(|| out.concat())
}

/// The CALL a column's `DEFAULT` is, where its value is one: the call as the client wrote it,
/// and the index after it.
///
/// Only a CALL is parenthesised — a literal default needs nothing, and an expression the
/// client already parenthesised is already in the form the engine reads.
fn default_call(tokens: &[Token], from: usize) -> Option<(String, usize)> {
    let at = next_significant(tokens, from)?;
    match tokens.get(at)? {
        Token::Word(_) => {}
        _ => return None,
    }
    // The word has to be CALLED: a default that is a bare keyword (`DEFAULT NULL`,
    // `DEFAULT CURRENT_TIMESTAMP`) is one the engine reads as it stands.
    let open = next_significant(tokens, at + 1)?;
    if !matches!(tokens.get(open), Some(Token::LParen)) {
        return None;
    }
    let (arguments, after) = balanced_group(tokens, open)?;
    let called = format!("{}{arguments}", tokens.get(at)?);
    // ... and the cast a default may carry after the call (`gen_random_uuid()::uuid`), which
    // belongs inside the parentheses with it.
    let after = match next_significant(tokens, after) {
        Some(cast) if matches!(tokens.get(cast), Some(Token::DoubleColon)) => {
            match forward_operand(tokens, cast + 1) {
                Some((_, end)) => end,
                None => after,
            }
        }
        _ => after,
    };
    let written: String = tokens
        .get(at..after)
        .map(|span| span.iter().map(ToString::to_string).collect())
        .unwrap_or(called);
    Some((written.trim().to_string(), after))
}

/// The rest of an IDENTITY column's clause, where the tokens from `from` are one: the index
/// after it, or `None` for a `GENERATED` that opens any other clause (a generated STORED
/// column, whose value is an expression over the row rather than a sequence).
///
/// The clause is `{ ALWAYS | BY DEFAULT } AS IDENTITY [ ( <sequence options> ) ]`: the two
/// spellings differ in whether a client's own value for the column is accepted, and in nothing
/// the sequence behind it hands out, so both are read here. The sequence options configure the
/// generator the column draws from, and the two that decide the values it hands out —
/// `START WITH` and `INCREMENT BY` — are read off them ([`IdentityClause`]).
fn identity_clause(tokens: &[Token], from: usize) -> Option<IdentityClause> {
    let mut at = next_significant(tokens, from)?;
    let always = is_keyword(tokens.get(at)?, "ALWAYS");
    if always {
        at = next_significant(tokens, at + 1)?;
    } else if is_keyword(tokens.get(at)?, "BY") {
        at = next_significant(tokens, at + 1)?;
        if !is_keyword(tokens.get(at)?, "DEFAULT") {
            return None;
        }
        at = next_significant(tokens, at + 1)?;
    } else {
        return None;
    }
    if !is_keyword(tokens.get(at)?, "AS") {
        return None;
    }
    at = next_significant(tokens, at + 1)?;
    if !is_keyword(tokens.get(at)?, "IDENTITY") {
        return None;
    }
    let after = at + 1;
    match next_significant(tokens, after) {
        Some(open) if matches!(tokens.get(open), Some(Token::LParen)) => {
            let (_, end) = balanced_group(tokens, open)?;
            Some(IdentityClause {
                after: end,
                always,
                start: option_value(tokens, open, end, "START"),
                increment: option_value(tokens, open, end, "INCREMENT"),
            })
        }
        _ => Some(IdentityClause {
            after,
            always,
            start: None,
            increment: None,
        }),
    }
}

/// An IDENTITY column's clause, as the tokens after `GENERATED` state it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IdentityClause {
    /// The index after the whole clause, sequence options included.
    after: usize,
    /// Whether it is the `ALWAYS` spelling, whose values are the SERVER's to assign.
    always: bool,
    /// `START WITH`, where the options name one.
    start: Option<i64>,
    /// `INCREMENT BY`, where the options name one.
    increment: Option<i64>,
}

/// The NUMBER the sequence option `option` is given in the group that opens at `open` and ends
/// at `end` — `START [ WITH ] <n>`, `INCREMENT [ BY ] <n>` — or `None` where the options name
/// none.
///
/// The noise word each option admits (`WITH`, `BY`) is skipped, as the engine's own grammar
/// admits it either way, and a negative step keeps its sign.
fn option_value(tokens: &[Token], open: usize, end: usize, option: &str) -> Option<i64> {
    let mut at = open;
    while at < end {
        if !is_keyword(tokens.get(at)?, option) {
            at += 1;
            continue;
        }
        let mut value = next_significant(tokens, at + 1)?;
        for noise in ["WITH", "BY"] {
            if tokens.get(value).is_some_and(|token| is_keyword(token, noise)) {
                value = next_significant(tokens, value + 1)?;
            }
        }
        let negative = matches!(tokens.get(value), Some(Token::Minus));
        if negative {
            value = next_significant(tokens, value + 1)?;
        }
        let written = match tokens.get(value)? {
            Token::Number(number, _) => number.clone(),
            _ => return None,
        };
        let read = written.parse::<i64>().ok()?;
        return Some(match negative {
            true => -read,
            false => read,
        });
    }
    None
}

/// A column a `CREATE TABLE` declares a GENERATED KEY for, and the generator behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedKeyColumn {
    /// The table the create declares.
    pub table: String,
    /// The column whose values the generator hands out.
    pub column: String,
    /// The value the generator starts at, where the declaration names one; the sequence's own
    /// default otherwise.
    pub start: Option<i64>,
    /// The step it advances by, where the declaration names one.
    pub increment: Option<i64>,
    /// Whether the column's values are the SERVER's to assign: an identity column declared
    /// GENERATED ALWAYS. A `SERIAL` column is not one — its default is a draw from the
    /// sequence, and a client may write a value of its own.
    pub always: bool,
}

/// The columns a `CREATE TABLE` declares a GENERATED KEY for — a serial column and an identity
/// column alike — which are the columns whose sequence the create brings into being.
///
/// Read off the same tokens the rewriting above reads, so the sequences recorded are exactly
/// the ones the statement handed to the engine draws from.
#[must_use]
pub fn generated_key_columns(wire: EngineWire, tokens: &[Token]) -> Vec<GeneratedKeyColumn> {
    if wire != EngineWire::Postgres {
        return Vec::new();
    }
    let Some(created) = created_table(tokens) else {
        return Vec::new();
    };
    let mut found: Vec<GeneratedKeyColumn> = Vec::new();
    let mut column: Option<String> = None;
    let mut column_at: Option<usize> = None;
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            _ => {}
        }
        if index < created.open || index >= created.close || depth != 1 {
            continue;
        }
        if matches!(token, Token::LParen | Token::Comma) {
            column = column_opened_at(tokens, index);
            column_at = next_significant(tokens, index + 1);
            continue;
        }
        if Some(index) == column_at {
            continue;
        }
        let Some(named) = column.as_deref() else {
            continue;
        };
        // A SERIAL column's generator is the engine's own: the notation names no parameter of
        // it. An IDENTITY column's is the one its clause declares.
        if SERIAL_TYPES.iter().any(|serial| is_keyword(token, serial)) {
            found.push(GeneratedKeyColumn {
                table: created.table.clone(),
                column: named.to_string(),
                start: None,
                increment: None,
                always: false,
            });
            continue;
        }
        if is_keyword(token, IDENTITY_CLAUSE) {
            if let Some(clause) = identity_clause(tokens, index + 1) {
                found.push(GeneratedKeyColumn {
                    table: created.table.clone(),
                    column: named.to_string(),
                    start: clause.start,
                    increment: clause.increment,
                    always: clause.always,
                });
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::sqlparser::dialect::PostgreSqlDialect;
    use ::sqlparser::tokenizer::Tokenizer;

    /// The tokens of `sql`, whitespace included, as the wire reads a PostgreSQL statement.
    fn tokens_of(sql: &str) -> Vec<Token> {
        Tokenizer::new(&PostgreSqlDialect {}, sql)
            .tokenize()
            .expect("the statement tokenizes")
    }

    /// RULE: a column that generates its own key — a serial column and an identity column
    /// alike — is declared to the engine as `NOT NULL` with its default a draw from the
    /// sequence named after the table and the column, and a function call in a `DEFAULT` is
    /// parenthesised; every other statement is handed over exactly as it was.
    ///
    /// The rows span what the rule generalises over: which serial type it is, which spelling
    /// of the identity clause it is and whether that clause carries sequence options, where
    /// the column sits in the list, whether it carries other constraints, which function the
    /// default calls, and the defaults that are no call at all.
    #[test]
    fn each_form_is_written_as_the_form_the_engine_reads() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "a serial primary key",
                "CREATE TABLE t (id SERIAL PRIMARY KEY, label text)",
                Some(
                    "CREATE TABLE t (id INTEGER NOT NULL DEFAULT (nextval('t_id_seq')) \
                     PRIMARY KEY, label text)",
                ),
            ),
            (
                "a bigserial after another column",
                "CREATE TABLE t (label text, n BIGSERIAL)",
                Some("CREATE TABLE t (label text, n INTEGER NOT NULL DEFAULT (nextval('t_n_seq')))"),
            ),
            (
                "a generated uuid default",
                "CREATE TABLE docs (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), t text)",
                Some(
                    "CREATE TABLE docs (id uuid PRIMARY KEY DEFAULT (gen_random_uuid()), t text)",
                ),
            ),
            (
                "a call with arguments and a cast",
                "CREATE TABLE t (at text DEFAULT to_char(now(), 'YYYY')::text)",
                Some("CREATE TABLE t (at text DEFAULT (to_char(now(), 'YYYY')::text))"),
            ),
            (
                "an identity column that is always generated",
                "CREATE TABLE t (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, label text)",
                Some(
                    "CREATE TABLE t (id bigint NOT NULL DEFAULT (nextval('t_id_seq')) \
                     PRIMARY KEY, label text)",
                ),
            ),
            (
                "an identity column generated by default",
                "CREATE TABLE t (label text, n int GENERATED BY DEFAULT AS IDENTITY)",
                Some(
                    "CREATE TABLE t (label text, n int NOT NULL DEFAULT (nextval('t_n_seq')))",
                ),
            ),
            (
                "an identity column with sequence options",
                "CREATE TABLE t (id int GENERATED ALWAYS AS IDENTITY (START WITH 10 INCREMENT \
                 BY 2) NOT NULL)",
                Some(
                    "CREATE TABLE t (id int NOT NULL DEFAULT (nextval('t_id_seq')) NOT NULL)",
                ),
            ),
            (
                "a generated column that is no identity, which the engine reads as it stands",
                "CREATE TABLE t (n int, doubled int GENERATED ALWAYS AS (n * 2) STORED)",
                None,
            ),
            (
                "a literal default, which the engine reads as it stands",
                "CREATE TABLE t (n int DEFAULT 0)",
                None,
            ),
            (
                "a keyword default",
                "CREATE TABLE t (at timestamptz DEFAULT CURRENT_TIMESTAMP)",
                None,
            ),
            (
                "a column named serial",
                "CREATE TABLE t (serial int)",
                None,
            ),
            ("a statement that creates no table", "SELECT nextval('s')", None),
        ];
        for (case, sql, expected) in rows {
            let actual = postgres_forms(EngineWire::Postgres, &tokens_of(sql));
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// One row of the generated-key table: the case, the statement, and the
    /// `(table, column, start, increment, always)` generators it brings into being.
    type SerialRow<'a> = (
        &'a str,
        &'a str,
        Vec<(&'a str, &'a str, Option<i64>, Option<i64>, bool)>,
    );

    /// RULE: the columns read off a create are the columns whose sequence it brings into
    /// being — the serial ones and the identity ones — each with the generator parameters its
    /// own declaration names and whether the server assigns its values, and a create that
    /// declares none brings none.
    #[test]
    fn the_serial_columns_read_are_the_sequences_the_create_brings_into_being() {
        let rows: &[SerialRow<'_>] = &[
            (
                "one serial column",
                "CREATE TABLE t (id SERIAL PRIMARY KEY, label text)",
                vec![("t", "id", None, None, false)],
            ),
            (
                "two of them",
                "CREATE TABLE t (id SERIAL, n SMALLSERIAL)",
                vec![
                    ("t", "id", None, None, false),
                    ("t", "n", None, None, false),
                ],
            ),
            (
                "a qualified table name",
                "CREATE TABLE public.docs (id BIGSERIAL)",
                vec![("docs", "id", None, None, false)],
            ),
            (
                "an identity column generated by default",
                "CREATE TABLE t (id bigint GENERATED BY DEFAULT AS IDENTITY, label text)",
                vec![("t", "id", None, None, false)],
            ),
            (
                "a serial column beside an always-generated one with a start",
                "CREATE TABLE t (id SERIAL, n int GENERATED ALWAYS AS IDENTITY (START WITH 5))",
                vec![
                    ("t", "id", None, None, false),
                    ("t", "n", Some(5), None, true),
                ],
            ),
            (
                "an identity column with both generator parameters",
                "CREATE TABLE t (id bigint GENERATED ALWAYS AS IDENTITY (START WITH 100 \
                 INCREMENT BY 10))",
                vec![("t", "id", Some(100), Some(10), true)],
            ),
            (
                "the options written without their noise words, descending",
                "CREATE TABLE t (id bigint GENERATED ALWAYS AS IDENTITY (START -1 INCREMENT -1))",
                vec![("t", "id", Some(-1), Some(-1), true)],
            ),
            (
                "a generated column that is no identity",
                "CREATE TABLE t (n int, doubled int GENERATED ALWAYS AS (n * 2) STORED)",
                vec![],
            ),
            ("none at all", "CREATE TABLE t (id int)", vec![]),
            (
                "a column named serial",
                "CREATE TABLE t (serial int)",
                vec![],
            ),
        ];
        for (case, sql, expected) in rows {
            let actual = generated_key_columns(EngineWire::Postgres, &tokens_of(sql));
            let expected: Vec<GeneratedKeyColumn> = expected
                .iter()
                .map(|(table, column, start, increment, always)| GeneratedKeyColumn {
                    table: (*table).to_string(),
                    column: (*column).to_string(),
                    start: *start,
                    increment: *increment,
                    always: *always,
                })
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the forms are the PostgreSQL family's, so a session on the MySQL wire keeps its
    /// statement as it was.
    #[test]
    fn a_mysql_session_keeps_its_statement() {
        let sql = "CREATE TABLE t (id SERIAL PRIMARY KEY)";
        let actual = postgres_forms(EngineWire::MySql, &tokens_of(sql));
        assert_eq!(
            actual, None,
            "a MySQL session keeps its statement, got {actual:?}"
        );
        assert!(
            generated_key_columns(EngineWire::MySql, &tokens_of(sql)).is_empty(),
            "and brings no sequence into being"
        );
    }
}
