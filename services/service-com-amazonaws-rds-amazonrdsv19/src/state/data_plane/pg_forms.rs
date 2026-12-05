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

/// The SERIAL columns a `CREATE TABLE` declares, as `(table, column)`, which are the columns
/// whose sequence the create brings into being.
///
/// Read off the same tokens the rewriting above reads, so the sequences recorded are exactly
/// the ones the statement handed to the engine draws from.
#[must_use]
pub fn serial_columns(wire: EngineWire, tokens: &[Token]) -> Vec<(String, String)> {
    if wire != EngineWire::Postgres {
        return Vec::new();
    }
    let Some(created) = created_table(tokens) else {
        return Vec::new();
    };
    let mut found: Vec<(String, String)> = Vec::new();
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
        if let Some(named) = column.as_deref() {
            if SERIAL_TYPES
                .iter()
                .any(|serial| is_keyword(token, serial))
            {
                found.push((created.table.clone(), named.to_string()));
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

    /// RULE: a serial column is declared to the engine as an integer that is `NOT NULL` and
    /// defaults to a draw from the sequence named after the table and the column, and a
    /// function call in a `DEFAULT` is parenthesised; every other statement is handed over
    /// exactly as it was.
    ///
    /// The rows span what the rule generalises over: which serial type it is, where the column
    /// sits in the list, whether it carries other constraints, which function the default
    /// calls, and the defaults that are no call at all.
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

    /// One row of the serial table: the case, the statement, and the `(table, column)` pairs
    /// whose sequence it brings into being.
    type SerialRow<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>);

    /// RULE: the serial columns read off a create are the columns whose sequence it brings
    /// into being, and a create that declares none brings none.
    #[test]
    fn the_serial_columns_read_are_the_sequences_the_create_brings_into_being() {
        let rows: &[SerialRow<'_>] = &[
            (
                "one serial column",
                "CREATE TABLE t (id SERIAL PRIMARY KEY, label text)",
                vec![("t", "id")],
            ),
            (
                "two of them",
                "CREATE TABLE t (id SERIAL, n SMALLSERIAL)",
                vec![("t", "id"), ("t", "n")],
            ),
            (
                "a qualified table name",
                "CREATE TABLE public.docs (id BIGSERIAL)",
                vec![("docs", "id")],
            ),
            ("none at all", "CREATE TABLE t (id int)", vec![]),
            (
                "a column named serial",
                "CREATE TABLE t (serial int)",
                vec![],
            ),
        ];
        for (case, sql, expected) in rows {
            let actual = serial_columns(EngineWire::Postgres, &tokens_of(sql));
            let expected: Vec<(String, String)> = expected
                .iter()
                .map(|(table, column)| ((*table).to_string(), (*column).to_string()))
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
            serial_columns(EngineWire::MySql, &tokens_of(sql)).is_empty(),
            "and brings no sequence into being"
        );
    }
}
