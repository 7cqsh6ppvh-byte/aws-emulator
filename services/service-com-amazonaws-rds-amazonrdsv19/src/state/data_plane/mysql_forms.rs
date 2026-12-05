// SPDX-License-Identifier: CC0-1.0

//! The MySQL STATEMENT FORMS the embedded engine has no grammar for, written as the forms it
//! reads.
//!
//! The MySQL family's grammar carries forms the SQL this engine (SQLite) parses does not, and
//! a client that sends one is sending ordinary MySQL: an upsert that skips the rows a unique
//! key already holds (`INSERT IGNORE`), a constant select from the pseudo-table every MySQL
//! server has (`FROM DUAL`), the integer-division operator (`DIV`), and a column declared with
//! an enumerated type (`ENUM('new','done')`). Each is TRANSLATED into the form the engine
//! reads, so the statement still does what the client asked and only the spelling changes:
//!
//! * `INSERT IGNORE` is the engine's `INSERT OR IGNORE` — "rows that would cause a duplicate
//!   key … are not inserted" (Reference Manual, "INSERT Statement"), which is exactly what the
//!   engine's own conflict clause does;
//! * `FROM DUAL` is no table at all — "DUAL is purely for the convenience of people who
//!   require that all SELECT statements should have FROM" — so the clause is dropped and the
//!   constant select is the select it is;
//! * `<a> DIV <b>` is "integer division … discards the fractional part", which is the engine's
//!   division truncated toward zero;
//! * `ENUM(<members>)` is a column of TEXT whose declared members this server records beside
//!   the table ([`super::mysql_enum`]) — the engine's own column grammar carries no
//!   enumerated type — and a write of a value outside them is refused by the same pass that
//!   holds every other MySQL column to what it admits ([`super::mysql_strict_mode`]).
//!
//! The pass reads the client's OWN TOKENS, before the session's values are substituted and
//! before the dialect pass renders the rest ([`super::dialect`]), and a statement that carries
//! none of these forms is handed to the engine exactly as it was.

use sqlparser::tokenizer::Token;

use super::dialect::{next_significant, take_operand};
use super::statement_shape::{
    balanced_group, column_opened_at, created_table, forward_operand, is_keyword,
};
use super::EngineWire;

/// The statement with its MySQL-only forms written as the forms the engine reads, or `None`
/// for a statement that carries none — and for every session that is not on the MySQL wire,
/// whose own server would not read them either.
#[must_use]
pub fn mysql_forms(wire: EngineWire, tokens: &[Token]) -> Option<String> {
    if wire != EngineWire::MySql {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    let mut rewritten = false;
    let inserting = leads_with_an_insert(tokens);
    let column_list = created_table(tokens).map(|created| (created.open, created.close));
    // The column a definition of that list is declaring, which is the column an enumerated
    // type's members belong to.
    let mut column: Option<String> = None;
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        // Where in the column list of a `CREATE TABLE` this is: the name a definition opens
        // with is the column it declares.
        if let Some((open, close)) = column_list {
            match token {
                Token::LParen => depth += 1,
                Token::RParen => depth = depth.saturating_sub(1),
                _ => {}
            }
            if index >= open
                && index < close
                && depth == 1
                && matches!(token, Token::LParen | Token::Comma)
            {
                column = column_opened_at(tokens, index);
            }
        }
        // `INSERT IGNORE INTO …`: the engine's own conflict clause.
        if inserting && is_keyword(token, "IGNORE") && before_the_target(tokens, index) {
            out.push("OR IGNORE".to_string());
            rewritten = true;
            index += 1;
            continue;
        }
        // `FROM DUAL`, which names no relation.
        if is_keyword(token, "FROM") {
            if let Some(after) = from_dual_ends_at(tokens, index) {
                // The clause goes with the space in front of it, and the one behind it, so
                // what is left is the select as it would have been written without it.
                while out.last().is_some_and(|piece| piece.trim().is_empty()) {
                    out.pop();
                }
                let mut after = after;
                while matches!(tokens.get(after), Some(Token::Whitespace(_))) {
                    after += 1;
                }
                out.push(" ".to_string());
                rewritten = true;
                index = after;
                continue;
            }
        }
        // `GROUP_CONCAT(<expr> [ORDER BY …] [SEPARATOR '<s>'])`: the engine's own aggregate,
        // whose separator is an argument rather than a clause.
        if is_keyword(token, "GROUP_CONCAT") {
            if let Some((call, after)) = group_concat(tokens, index) {
                out.push(call);
                rewritten = true;
                index = after;
                continue;
            }
        }
        // `<a> DIV <b>`: the engine's division, truncated toward zero.
        if is_keyword(token, "DIV") && follows_an_operand(tokens, index) {
            if let Some((right, after)) = forward_operand(tokens, index + 1) {
                let left = take_operand(&mut out);
                if left.trim().is_empty() {
                    // Nothing to divide: the word is the identifier it is, put back exactly as
                    // it was read.
                    out.push(left);
                } else {
                    out.push(format!("CAST(({left}) / ({right}) AS INTEGER)"));
                    rewritten = true;
                    index = after;
                    continue;
                }
            }
        }
        // `ENUM(<members>)`: a column of text, whose members are recorded beside the table.
        if column.is_some() && is_keyword(token, "ENUM") {
            if let Some(after) = enumerated_type_ends_at(tokens, index) {
                out.push(ENUM_STORAGE_TYPE.to_string());
                rewritten = true;
                index = after;
                continue;
            }
        }
        out.push(token.to_string());
        index += 1;
    }
    rewritten.then(|| out.concat())
}

/// The type an `ENUM` column is declared to the engine as: text, which is what an enumerated
/// column holds — "an ENUM is a string object with a value chosen from a list of permitted
/// values".
pub const ENUM_STORAGE_TYPE: &str = "TEXT";

/// The `GROUP_CONCAT` call that starts at `from`, written as the engine's own aggregate, and
/// the index after it — or `None` where the word is not a call of it.
///
/// MySQL writes the separator and the ordering of the concatenated values as CLAUSES of the
/// call: `GROUP_CONCAT([DISTINCT] <expr> [ORDER BY …] [SEPARATOR '<s>'])`, where "the default
/// separator between values … is a comma" (Reference Manual, "Aggregate Function
/// Descriptions"). The engine's own aggregate takes the separator as a second ARGUMENT and the
/// ordering as the clause the SQL standard writes it as, so the same call becomes
/// `group_concat(<expr>, '<s>' ORDER BY …)` — the same values, concatenated in the same order,
/// separated by the same string.
fn group_concat(tokens: &[Token], from: usize) -> Option<(String, usize)> {
    let open = next_significant(tokens, from + 1)?;
    if !matches!(tokens.get(open), Some(Token::LParen)) {
        return None;
    }
    let (_, after) = balanced_group(tokens, open)?;
    let close = after - 1;
    // The clauses inside the call, at its own parenthesis depth: anything nested deeper
    // belongs to an expression of the call rather than to the call.
    let mut depth = 0usize;
    let mut order_at: Option<usize> = None;
    let mut separator_at: Option<usize> = None;
    for at in open..close {
        match tokens.get(at) {
            Some(Token::LParen) => depth += 1,
            Some(Token::RParen) => depth = depth.saturating_sub(1),
            Some(token) if depth == 1 => {
                if is_keyword(token, "SEPARATOR") {
                    separator_at = Some(at);
                } else if is_keyword(token, "ORDER") && order_at.is_none() {
                    order_at = Some(at);
                }
            }
            _ => {}
        }
    }
    if separator_at.is_none() && order_at.is_none() {
        // A call written with neither clause is already the aggregate the engine reads.
        return None;
    }
    let written = |span: std::ops::Range<usize>| -> String {
        tokens
            .get(span)
            .map(|tokens| tokens.iter().map(ToString::to_string).collect::<String>())
            .unwrap_or_default()
    };
    // The VALUE the clauses are about, which is everything before the first of them.
    let value_ends = [order_at, separator_at]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(close);
    let value = written(open + 1..value_ends);
    let separator = separator_at.and_then(|at| {
        let value = next_significant(tokens, at + 1)?;
        match tokens.get(value)? {
            Token::SingleQuotedString(separator) | Token::DoubleQuotedString(separator) => {
                Some(format!("'{}'", separator.replace('\'', "''")))
            }
            _ => None,
        }
    });
    let ordering = order_at.map(|at| {
        let ends = separator_at.filter(|separator| *separator > at).unwrap_or(close);
        written(at..ends)
    });
    let mut call = format!("group_concat({}", value.trim());
    if let Some(separator) = separator {
        call.push_str(&format!(", {separator}"));
    }
    if let Some(ordering) = ordering {
        call.push_str(&format!(" {}", ordering.trim()));
    }
    call.push(')');
    Some((call, after))
}

/// Whether the token at `at` FOLLOWS an operand, which is what makes a word written there an
///
/// An operand is a value or a name, which is what every form a primary expression ENDS in:
/// a number, a literal, a placeholder, a closing parenthesis, or a word that is not one of the
/// keywords a clause is written with.
fn follows_an_operand(tokens: &[Token], at: usize) -> bool {
    /// The keywords a clause is written with, after which a word is no operand: whatever
    /// follows one of them opens an expression rather than continuing it
    /// ([`super::dialect`] reads the same shape for the cast operator).
    const OPENS_AN_EXPRESSION: [&str; 26] = [
        "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "BY", "SET", "VALUES", "ON", "HAVING",
        "CASE", "WHEN", "THEN", "ELSE", "AS", "IN", "LIKE", "GROUP", "ORDER", "LIMIT", "INTO",
        "RETURNING", "DISTINCT", "ALL", "USING",
    ];

    let Some(before) = tokens
        .iter()
        .take(at)
        .rposition(|token| !matches!(token, Token::Whitespace(_)))
    else {
        return false;
    };
    match tokens.get(before) {
        Some(Token::Number(..) | Token::SingleQuotedString(_) | Token::DoubleQuotedString(_))
        | Some(Token::Placeholder(_) | Token::RParen) => true,
        Some(Token::Word(word)) => {
            word.quote_style.is_some()
                || !OPENS_AN_EXPRESSION
                    .iter()
                    .any(|keyword| word.value.eq_ignore_ascii_case(keyword))
        }
        _ => false,
    }
}

/// Whether the statement is one whose `IGNORE` modifier is the conflict clause: `INSERT` and
/// the `REPLACE` that is one.
fn leads_with_an_insert(tokens: &[Token]) -> bool {
    next_significant(tokens, 0)
        .and_then(|at| tokens.get(at))
        .is_some_and(|token| is_keyword(token, "INSERT"))
}

/// Whether the token at `at` comes BEFORE the target of the insert, which is where the
/// modifiers of an `INSERT` are written: the `IGNORE` of an insert is one of them, while the
/// word elsewhere in the statement is the client's own identifier.
fn before_the_target(tokens: &[Token], at: usize) -> bool {
    tokens
        .iter()
        .take(at)
        .all(|token| !is_keyword(token, "INTO") && !matches!(token, Token::LParen))
        // What follows is the target itself: the `INTO` MySQL writes it after, or — since that
        // keyword is optional there — the relation's own name.
        && next_significant(tokens, at + 1)
            .and_then(|next| tokens.get(next))
            .is_some_and(|next| matches!(next, Token::Word(_)))
}

/// Where a `FROM DUAL` ENDS, for the clause that is one: the pseudo-table on its own, with
/// nothing else in the clause.
///
/// `None` for every other `FROM` — including one naming a relation really called `dual`
/// alongside another, which is a relation the database either holds or does not.
fn from_dual_ends_at(tokens: &[Token], from: usize) -> Option<usize> {
    /// The words that END a `FROM` clause, which is what has to follow the pseudo-table for
    /// the clause to be it alone.
    const AFTER_THE_CLAUSE: [&str; 11] = [
        "WHERE", "GROUP", "HAVING", "ORDER", "LIMIT", "UNION", "WINDOW", "FOR", "LOCK", "INTO",
        "PROCEDURE",
    ];

    let named = next_significant(tokens, from + 1)?;
    match tokens.get(named)? {
        Token::Word(word) if word.quote_style.is_none() && word.value.eq_ignore_ascii_case("dual") => {}
        _ => return None,
    }
    let after = next_significant(tokens, named + 1);
    let ends = match after.and_then(|at| tokens.get(at)) {
        None => true,
        Some(Token::SemiColon | Token::RParen) => true,
        Some(token) => AFTER_THE_CLAUSE
            .iter()
            .any(|keyword| is_keyword(token, keyword)),
    };
    ends.then_some(named + 1)
}

/// Where the `ENUM(<members>)` that starts at `from` ENDS, or `None` where the word is not
/// followed by the member list a declaration of that type carries.
fn enumerated_type_ends_at(tokens: &[Token], from: usize) -> Option<usize> {
    let open = next_significant(tokens, from + 1)?;
    if !matches!(tokens.get(open), Some(Token::LParen)) {
        return None;
    }
    balanced_group(tokens, open).map(|(_, after)| after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlparser::dialect::MySqlDialect;
    use sqlparser::tokenizer::Tokenizer;

    /// The tokens of `sql`, whitespace included, as the wire reads a MySQL statement.
    fn tokens_of(sql: &str) -> Vec<Token> {
        Tokenizer::new(&MySqlDialect {}, sql)
            .tokenize()
            .expect("the statement tokenizes")
    }

    /// The statement as this pass hands it to the engine.
    fn rewritten(sql: &str) -> Option<String> {
        mysql_forms(EngineWire::MySql, &tokens_of(sql))
    }

    /// RULE: each MySQL-only form is written as the form the engine reads, and a statement
    /// that carries none is handed over exactly as it was.
    ///
    /// The rows span what the rule generalises over: which form it is, where in the statement
    /// it sits, and the three ways a statement can spell one of the words without using the
    /// form (an identifier, a literal, a column of that name).
    #[test]
    fn every_mysql_only_form_is_written_as_the_form_the_engine_reads() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "the integer-division operator",
                "SELECT 7 DIV 2",
                Some("SELECT CAST((7) / (2) AS INTEGER)"),
            ),
            (
                "it over parenthesised operands",
                "SELECT (7 + 1) DIV (2)",
                Some("SELECT CAST(((7 + 1)) / ((2)) AS INTEGER)"),
            ),
            (
                "it over a negative operand",
                "SELECT 7 DIV -2",
                Some("SELECT CAST((7) / (-2) AS INTEGER)"),
            ),
            (
                "it over a qualified column",
                "SELECT t.a DIV t.b FROM t",
                Some("SELECT CAST((t.a) / (t.b) AS INTEGER) FROM t"),
            ),
            (
                "the conflict clause of an insert",
                "INSERT IGNORE INTO kv VALUES (1, 'a')",
                Some("INSERT OR IGNORE INTO kv VALUES (1, 'a')"),
            ),
            (
                "the pseudo-table of a constant select",
                "SELECT 1 + 1 AS two FROM DUAL",
                Some("SELECT 1 + 1 AS two "),
            ),
            (
                "it with a clause after it",
                "SELECT 1 FROM dual WHERE 1 = 1",
                Some("SELECT 1 WHERE 1 = 1"),
            ),
            (
                "an enumerated column type",
                "CREATE TABLE s (id INT PRIMARY KEY, s ENUM('new','done') NOT NULL)",
                Some("CREATE TABLE s (id INT PRIMARY KEY, s TEXT NOT NULL)"),
            ),
            (
                "the aggregate's separator clause",
                "SELECT GROUP_CONCAT(t SEPARATOR '|') FROM tags",
                Some("SELECT group_concat(t, '|') FROM tags"),
            ),
            (
                "its ordering clause with the separator",
                "SELECT GROUP_CONCAT(t ORDER BY id DESC SEPARATOR '|') FROM tags",
                Some("SELECT group_concat(t, '|' ORDER BY id DESC) FROM tags"),
            ),
            (
                "its ordering clause alone",
                "SELECT GROUP_CONCAT(t ORDER BY id) FROM tags",
                Some("SELECT group_concat(t ORDER BY id) FROM tags"),
            ),
            (
                "the aggregate written with neither clause",
                "SELECT GROUP_CONCAT(t) FROM tags",
                None,
            ),
            ("a statement carrying none of the forms", "SELECT 7 / 2", None),
            ("a column named div", "SELECT div FROM t", None),
            ("a literal naming one of the forms", "SELECT 'FROM DUAL'", None),
            (
                "a relation really called dual beside another",
                "SELECT 1 FROM dual, t",
                None,
            ),
            (
                "a column named enum outside a column list",
                "SELECT enum FROM t",
                None,
            ),
        ];
        for (case, sql, expected) in rows {
            let actual = rewritten(sql);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the forms are the MySQL family's, so a session on the PostgreSQL wire keeps its
    /// statement as it was — its own server would not read them either.
    #[test]
    fn a_postgres_session_keeps_its_statement() {
        for sql in ["SELECT 7 DIV 2", "SELECT 1 FROM DUAL"] {
            let actual = mysql_forms(EngineWire::Postgres, &tokens_of(sql));
            assert_eq!(
                actual, None,
                "case {sql:?}: a PostgreSQL session keeps its statement, got {actual:?}"
            );
        }
    }
}
