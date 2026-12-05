// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of a statement's tokens, for the two passes that write one dialect's own forms as
//! the forms the embedded engine reads ([`super::mysql_forms`], [`super::pg_forms`]).
//!
//! Both passes ask the same three questions of a statement they are handed: whether a token is
//! a keyword, where a parenthesised group ends, and — for the `CREATE TABLE` whose column
//! definitions each of them rewrites — which table it creates and where its column list is.
//! The answers live here so the two read a statement the same way rather than twice.
//!
//! Nothing here decides anything about a statement: it reads the client's own tokens and
//! reports where things are.

use ::sqlparser::tokenizer::Token;

use super::dialect::next_significant;

/// Whether `token` is the keyword `keyword`, written unquoted — a quoted identifier that
/// happens to spell one is the identifier it is.
#[must_use]
pub fn is_keyword(token: &Token, keyword: &str) -> bool {
    matches!(
        token,
        Token::Word(word) if word.quote_style.is_none() && word.value.eq_ignore_ascii_case(keyword)
    )
}

/// The parenthesised group that opens at `from`, as it was written, and the index after it.
#[must_use]
pub fn balanced_group(tokens: &[Token], from: usize) -> Option<(String, usize)> {
    let mut depth = 0usize;
    let mut written = String::new();
    for (at, token) in tokens.iter().enumerate().skip(from) {
        written.push_str(&token.to_string());
        match token {
            Token::LParen => depth += 1,
            Token::RParen => {
                depth -= 1;
                if depth == 0 {
                    return Some((written, at + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// The operand to the RIGHT of an operator at `from`, as the client wrote it, and the index
/// after it.
///
/// An operand is the PRIMARY expression beside the operator, which is what an operator's own
/// precedence takes: a parenthesised group, a call, a possibly qualified identifier, or a
/// literal — each with the unary signs written in front of it. Taking exactly that leaves the
/// operators around it as the client wrote them. (Its mirror image, the operand to the LEFT
/// of one, is [`super::dialect::take_operand`], which takes it back off what a pass has
/// already emitted.)
#[must_use]
pub fn forward_operand(tokens: &[Token], from: usize) -> Option<(String, usize)> {
    let mut at = next_significant(tokens, from)?;
    let mut written = String::new();
    // The unary signs, which belong to the operand rather than to the expression around it.
    while matches!(
        tokens.get(at),
        Some(Token::Plus | Token::Minus | Token::Tilde)
    ) {
        written.push_str(&tokens[at].to_string());
        at = next_significant(tokens, at + 1)?;
    }
    match tokens.get(at)? {
        Token::LParen => {
            let (group, after) = balanced_group(tokens, at)?;
            written.push_str(&group);
            Some((written, after))
        }
        Token::Word(_) => {
            let mut end = at + 1;
            written.push_str(&tokens[at].to_string());
            // A qualified name: `<qualifier>.<name>`, however many labels it carries.
            while matches!(
                next_significant(tokens, end).and_then(|next| tokens.get(next)),
                Some(Token::Period)
            ) {
                let period = next_significant(tokens, end)?;
                let label = next_significant(tokens, period + 1)?;
                written.push('.');
                written.push_str(&tokens[label].to_string());
                end = label + 1;
            }
            // ... and a CALL, whose arguments are part of the operand.
            if let Some(open) = next_significant(tokens, end) {
                if matches!(tokens.get(open), Some(Token::LParen)) {
                    let (group, after) = balanced_group(tokens, open)?;
                    written.push_str(&group);
                    return Some((written, after));
                }
            }
            Some((written, end))
        }
        Token::Number(..)
        | Token::SingleQuotedString(_)
        | Token::DoubleQuotedString(_)
        | Token::Placeholder(_) => {
            written.push_str(&tokens[at].to_string());
            Some((written, at + 1))
        }
        _ => None,
    }
}

/// The table a `CREATE TABLE` creates and where its COLUMN LIST is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedTable {
    /// The table's own name, unqualified.
    pub table: String,
    /// The index of the `(` the column list opens with.
    pub open: usize,
    /// The index of the `)` it closes with.
    pub close: usize,
}

/// What `tokens` creates, for a `CREATE TABLE` that declares a column list.
///
/// The list is the parenthesised group right after the table's name: a `CREATE TABLE … AS
/// SELECT` declares none, and neither does any other statement.
#[must_use]
pub fn created_table(tokens: &[Token]) -> Option<CreatedTable> {
    let mut at = next_significant(tokens, 0)?;
    if !is_keyword(tokens.get(at)?, "CREATE") {
        return None;
    }
    at = next_significant(tokens, at + 1)?;
    // The words a create may carry before `TABLE`, each of which still declares a column list.
    while ["TEMPORARY", "TEMP", "UNLOGGED", "GLOBAL", "LOCAL"]
        .iter()
        .any(|word| tokens.get(at).is_some_and(|token| is_keyword(token, word)))
    {
        at = next_significant(tokens, at + 1)?;
    }
    if !is_keyword(tokens.get(at)?, "TABLE") {
        return None;
    }
    at = next_significant(tokens, at + 1)?;
    while ["IF", "NOT", "EXISTS"]
        .iter()
        .any(|word| tokens.get(at).is_some_and(|token| is_keyword(token, word)))
    {
        at = next_significant(tokens, at + 1)?;
    }
    let mut table = match tokens.get(at)? {
        Token::Word(word) => word.value.clone(),
        _ => return None,
    };
    at = next_significant(tokens, at + 1)?;
    // A qualified name: the table is the label after the period.
    while matches!(tokens.get(at), Some(Token::Period)) {
        at = next_significant(tokens, at + 1)?;
        table = match tokens.get(at)? {
            Token::Word(word) => word.value.clone(),
            _ => return None,
        };
        at = next_significant(tokens, at + 1)?;
    }
    if !matches!(tokens.get(at), Some(Token::LParen)) {
        return None;
    }
    let (_, after) = balanced_group(tokens, at)?;
    Some(CreatedTable {
        table: table.trim_matches('"').trim_matches('`').to_string(),
        open: at,
        close: after - 1,
    })
}

/// The COLUMN a definition of that list declares, where the token at `at` opens one: a
/// definition opens at the list's own `(` and after each of its commas, and the name it opens
/// with is the column — unless it opens with a keyword, which makes it a table constraint and
/// no column at all.
#[must_use]
pub fn column_opened_at(tokens: &[Token], at: usize) -> Option<String> {
    /// The words a TABLE CONSTRAINT clause opens with, which declares no column.
    const CONSTRAINT_KEYWORDS: [&str; 9] = [
        "PRIMARY", "UNIQUE", "KEY", "INDEX", "CONSTRAINT", "FOREIGN", "CHECK", "FULLTEXT",
        "SPATIAL",
    ];

    let named = next_significant(tokens, at + 1)?;
    let token = tokens.get(named)?;
    if CONSTRAINT_KEYWORDS
        .iter()
        .any(|keyword| is_keyword(token, keyword))
    {
        return None;
    }
    match token {
        Token::Word(word) => Some(word.value.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::sqlparser::dialect::GenericDialect;
    use ::sqlparser::tokenizer::Tokenizer;

    /// The tokens of `sql`, whitespace included, as a wire reads a statement.
    fn tokens_of(sql: &str) -> Vec<Token> {
        Tokenizer::new(&GenericDialect {}, sql)
            .tokenize()
            .expect("the statement tokenizes")
    }

    /// RULE: the column list of a `CREATE TABLE` is the group right after the table's name,
    /// and a statement that declares none has none.
    #[test]
    fn the_column_list_is_the_group_after_the_tables_name() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            ("a plain create", "CREATE TABLE t (id INT)", Some("t")),
            (
                "a conditional create",
                "CREATE TABLE IF NOT EXISTS t (id INT)",
                Some("t"),
            ),
            (
                "a qualified name",
                "CREATE TABLE public.docs (id INT)",
                Some("docs"),
            ),
            (
                "a temporary table",
                "CREATE TEMPORARY TABLE t (id INT)",
                Some("t"),
            ),
            (
                "a create that declares no column list",
                "CREATE TABLE t AS SELECT 1",
                None,
            ),
            ("a statement that creates nothing", "SELECT 1", None),
        ];
        for (case, sql, expected) in rows {
            let tokens = tokens_of(sql);
            let created = created_table(&tokens);
            let actual = created.as_ref().map(|created| created.table.as_str());
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            if let Some(created) = created {
                assert!(
                    matches!(tokens.get(created.open), Some(Token::LParen))
                        && matches!(tokens.get(created.close), Some(Token::RParen)),
                    "case {case:?}: the span must be the column list's own parentheses"
                );
            }
        }
    }

    /// RULE: a definition opens at the list's `(` and after each of its commas, and the name
    /// it opens with is the column it declares — a table constraint declaring none.
    #[test]
    fn a_definition_opens_with_the_column_it_declares() {
        let sql = "CREATE TABLE t (id INT, label TEXT, PRIMARY KEY (id))";
        let tokens = tokens_of(sql);
        let created = created_table(&tokens).expect("the create declares a column list");
        let mut depth = 0usize;
        let mut columns: Vec<String> = Vec::new();
        for (at, token) in tokens.iter().enumerate() {
            match token {
                Token::LParen => depth += 1,
                Token::RParen => depth = depth.saturating_sub(1),
                _ => {}
            }
            if at >= created.open
                && at < created.close
                && depth == 1
                && matches!(token, Token::LParen | Token::Comma)
            {
                if let Some(column) = column_opened_at(&tokens, at) {
                    columns.push(column);
                }
            }
        }
        assert_eq!(
            columns,
            vec!["id".to_string(), "label".to_string()],
            "expected the two columns the list declares, got {columns:?}"
        );
    }

    /// RULE: the operand beside an operator is the primary expression there, whatever form it
    /// takes.
    #[test]
    fn the_operand_beside_an_operator_is_the_primary_expression_there() {
        let rows: &[(&str, &str, &str)] = &[
            ("a number", "SELECT 7 DIV 2", "2"),
            ("a negative number", "SELECT 7 DIV -2", "-2"),
            ("a parenthesised group", "SELECT 7 DIV (2 + 1)", "(2 + 1)"),
            ("a qualified column", "SELECT a DIV t.b", "t.b"),
            ("a call", "SELECT a DIV abs(b)", "abs(b)"),
            ("a literal", "SELECT a DIV '2'", "'2'"),
        ];
        for (case, sql, expected) in rows {
            let tokens = tokens_of(sql);
            let at = tokens
                .iter()
                .position(|token| is_keyword(token, "DIV"))
                .expect("the statement carries the operator");
            let actual = forward_operand(&tokens, at + 1).map(|(written, _)| written);
            assert_eq!(
                actual.as_deref(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
