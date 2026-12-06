// SPDX-License-Identifier: CC0-1.0

//! The MySQL STATEMENT FORMS the embedded engine has no grammar for, written as the forms it
//! reads.
//!
//! The MySQL family's grammar carries forms the SQL this engine (SQLite) parses does not, and
//! a client that sends one is sending ordinary MySQL: an upsert that skips the rows a unique
//! key already holds (`INSERT IGNORE`), an upsert that UPDATES them instead
//! (`ON DUPLICATE KEY UPDATE`), a constant select from the pseudo-table every MySQL
//! server has (`FROM DUAL`), the integer-division operator (`DIV`), and a column declared with
//! an enumerated type (`ENUM('new','done')`). Each is TRANSLATED into the form the engine
//! reads, so the statement still does what the client asked and only the spelling changes:
//!
//! * `INSERT IGNORE` is the engine's `INSERT OR IGNORE` — "rows that would cause a duplicate
//!   key … are not inserted" (Reference Manual, "INSERT Statement"), which is exactly what the
//!   engine's own conflict clause does;
//! * `ON DUPLICATE KEY UPDATE <assignments>` is the engine's own conflict clause with no
//!   conflict target, `ON CONFLICT DO UPDATE SET <assignments>` — "if a row to be inserted
//!   would cause a duplicate value in a UNIQUE index or PRIMARY KEY, an UPDATE of the old row
//!   occurs" (Reference Manual, "INSERT ... ON DUPLICATE KEY UPDATE Statement"), and a
//!   conflict clause naming no target is the engine's own "any uniqueness constraint". The
//!   assignment that reads the row that WOULD have been inserted is spelled `VALUES(<column>)`
//!   in MySQL, or `<alias>.<column>` where the insert declared a row alias
//!   (`VALUES (…) AS <alias>`, the spelling that release replaced the function with); the
//!   engine spells that same row `excluded`, so each of them becomes `excluded.<column>` and
//!   the alias clause itself — which the engine's grammar has no place for — is dropped. An
//!   alias clause that renames the columns of an insert naming none of its own is left to the
//!   engine to answer: which column each of those aliases stands for is a position in the
//!   TABLE's definition, which the statement does not carry ([`AliasReading::Unreadable`]);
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
    // The UPSERT clause of an insert, where it carries one: where it is, where its assignments
    // start, and the row alias its assignments read the incoming row through.
    let upsert = inserting.then(|| duplicate_key_clause(tokens)).flatten();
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
        // The UPSERT clause of an insert, in the three places this pass touches it: the row
        // alias the engine's grammar has no place for, the clause's own keywords, and the
        // references its assignments make to the row that would have been inserted.
        if let Some(clause) = &upsert {
            if let Some(alias) = clause.alias.as_ref().filter(|alias| alias.at == index) {
                // The clause goes, and so does the space in front of it: the space BEHIND it is
                // the one left standing, so what remains reads as the insert would have been
                // written without the alias at all.
                while out.last().is_some_and(|piece| piece.trim().is_empty()) {
                    out.pop();
                }
                rewritten = true;
                index = alias.after;
                continue;
            }
            if clause.at == index {
                out.push("ON CONFLICT DO UPDATE SET".to_string());
                rewritten = true;
                index = clause.assignments_from;
                continue;
            }
            if index >= clause.assignments_from {
                if let Some((column, after)) = incoming_row_column(tokens, index, clause) {
                    out.push(format!("{EXCLUDED_ROW}.{column}"));
                    rewritten = true;
                    index = after;
                    continue;
                }
            }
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

/// How the ENGINE names the row that WOULD have been inserted, which an upsert's assignments
/// read: "the special `excluded.` table qualifier … refers to the value that would have been
/// inserted had the constraint not failed" (SQLite, "UPSERT").
const EXCLUDED_ROW: &str = "excluded";

/// The MySQL UPSERT clause of an insert: `ON DUPLICATE KEY UPDATE <assignments>`, with the row
/// alias the assignments may read the incoming row through.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DuplicateKeyClause {
    /// The index of the clause's own `ON`, which is where the engine's conflict clause is
    /// written instead.
    at: usize,
    /// The index after `UPDATE`, which is where the assignment list starts.
    assignments_from: usize,
    /// The ROW ALIAS the insert declared, where it declared one.
    alias: Option<RowAlias>,
}

/// The row alias an insert declares for the row it is inserting: `VALUES (…) AS <name>
/// [(<column aliases>)]`, "a row alias with … optional column aliases" the upsert's
/// assignments read the incoming row through (Reference Manual, "INSERT ... ON DUPLICATE KEY
/// UPDATE Statement").
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowAlias {
    /// The index of the `AS` the clause opens with.
    at: usize,
    /// The index after the whole clause, the column aliases included.
    after: usize,
    /// The name itself, as the insert wrote it.
    name: String,
    /// The COLUMN ALIASES the clause declared, each paired with the column of the insert it
    /// stands for: "the column aliases … correspond to the columns in the INSERT list", so an
    /// assignment reading `<name>.<alias>` is reading the column at that alias' own position.
    /// Empty for a clause that declared none, where a reference names the column itself.
    columns: Vec<(String, String)>,
}

/// The UPSERT clause `tokens` carries, or `None` for an insert that carries none — and for
/// one this pass does not read (see below), which is handed to the engine as it stands.
///
/// Read off the tokens as they stand: the three keywords in order, each written unquoted, with
/// the assignment list behind them. The row alias is the `AS <name>` that ends the rows being
/// inserted — the clause right in front of the upsert — so it is read backwards from there
/// rather than from the `AS` of some expression's own column alias.
///
/// An insert whose rows come from a `SELECT` is NOT read: there the engine's own conflict
/// clause is ambiguous with the `ON` of a join — "the parser might not be able to tell if the
/// `ON` keyword is introducing the UPSERT or if it is the `ON` clause of a join" (SQLite,
/// "UPSERT") — so the statement is left for the engine to answer rather than rewritten into a
/// form whose meaning depends on how that parser resolves it.
fn duplicate_key_clause(tokens: &[Token]) -> Option<DuplicateKeyClause> {
    let mut at = 0usize;
    while at < tokens.len() {
        let on = next_significant(tokens, at)?;
        if !is_keyword(tokens.get(on)?, "ON") {
            at = on + 1;
            continue;
        }
        let Some(clause) = keywords_from(tokens, on + 1, &["DUPLICATE", "KEY", "UPDATE"]) else {
            at = on + 1;
            continue;
        };
        if tokens
            .iter()
            .take(on)
            .any(|token| is_keyword(token, "SELECT"))
        {
            return None;
        }
        return Some(DuplicateKeyClause {
            at: on,
            assignments_from: clause,
            // An alias clause this pass cannot read leaves the whole statement unread: a
            // conflict clause written without the assignments it carries would do something
            // else than the client asked.
            alias: match row_alias_before(tokens, on) {
                AliasReading::Unreadable => return None,
                AliasReading::None => None,
                AliasReading::Read(alias) => Some(alias),
            },
        });
    }
    None
}

/// The index after `keywords`, where the tokens from `from` are exactly those keywords in that
/// order; `None` otherwise.
fn keywords_from(tokens: &[Token], from: usize, keywords: &[&str]) -> Option<usize> {
    let mut at = from;
    for keyword in keywords {
        let next = next_significant(tokens, at)?;
        if !is_keyword(tokens.get(next)?, keyword) {
            return None;
        }
        at = next + 1;
    }
    Some(at)
}

/// What `before` — the index of the upsert clause's own `ON` — has an alias clause in front of
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AliasReading {
    /// The insert declared no row alias, which is the older spelling of the upsert.
    None,
    /// The alias clause, read.
    Read(RowAlias),
    /// An alias clause this pass cannot read: it declares COLUMN ALIASES while the insert
    /// names no columns of its own, so the column each alias stands for is a position in the
    /// TABLE's own definition, which these tokens do not carry. The statement is left for the
    /// engine to answer rather than rewritten against a column the client never named.
    Unreadable,
}

/// The ROW ALIAS an insert declared, read backwards from `before` — the index of the upsert
/// clause's own `ON`, which the alias clause ends right in front of.
///
/// The clause is `AS <name>` with an optional parenthesised list of column aliases, so what
/// precedes the `ON` is either that list or the name itself.
fn row_alias_before(tokens: &[Token], before: usize) -> AliasReading {
    read_row_alias(tokens, before).unwrap_or(AliasReading::None)
}

/// [`row_alias_before`] over the tokens, with `None` for the statement that has no alias
/// clause at all — the shape the reading itself is written in, so each step can leave with `?`.
fn read_row_alias(tokens: &[Token], before: usize) -> Option<AliasReading> {
    let last = previous_significant(tokens, before)?;
    // The column aliases, where the clause carries them: the name is in front of the list.
    let (name_at, aliased) = match tokens.get(last)? {
        Token::RParen => {
            let open = opening_of(tokens, last)?;
            (
                previous_significant(tokens, open)?,
                word_list(tokens, open, last),
            )
        }
        _ => (last, Vec::new()),
    };
    let name = match tokens.get(name_at)? {
        Token::Word(word) => word.value.clone(),
        _ => return None,
    };
    let as_at = previous_significant(tokens, name_at)?;
    if !is_keyword(tokens.get(as_at)?, "AS") {
        return None;
    }
    // The alias is the one declared for the ROWS BEING INSERTED, so the clause follows the row
    // list itself: an `AS` behind anything else is some other clause's own alias — the alias of
    // a table a row-producing `SELECT` reads, say — which this pass leaves exactly as it is.
    if !matches!(
        tokens.get(previous_significant(tokens, as_at)?),
        Some(Token::RParen)
    ) {
        return None;
    }
    let columns = inserted_columns(tokens);
    if !aliased.is_empty() && aliased.len() > columns.len() {
        return Some(AliasReading::Unreadable);
    }
    Some(AliasReading::Read(RowAlias {
        at: as_at,
        after: last + 1,
        name,
        columns: aliased.into_iter().zip(columns).collect(),
    }))
}

/// The columns the insert names for the rows it carries — the list in front of its row list —
/// in the order it named them; empty for an insert that names none.
fn inserted_columns(tokens: &[Token]) -> Vec<String> {
    let rows_at = tokens
        .iter()
        .position(|token| is_keyword(token, "VALUES") || is_keyword(token, "SELECT"));
    let Some(open) = tokens
        .iter()
        .position(|token| matches!(token, Token::LParen))
        .filter(|open| rows_at.is_none_or(|rows| *open < rows))
    else {
        return Vec::new();
    };
    match balanced_group(tokens, open) {
        Some((_, after)) => word_list(tokens, open, after - 1),
        None => Vec::new(),
    }
}

/// The comma-separated NAMES the group between `open` and `close` lists, as they were written.
fn word_list(tokens: &[Token], open: usize, close: usize) -> Vec<String> {
    let mut depth = 0usize;
    let mut named: Vec<String> = Vec::new();
    for at in open..close {
        match tokens.get(at) {
            Some(Token::LParen) => depth += 1,
            Some(Token::RParen) => depth = depth.saturating_sub(1),
            Some(Token::Word(word)) if depth == 1 => named.push(word.value.clone()),
            _ => {}
        }
    }
    named
}

/// The index of the token before `at` that is not whitespace.
fn previous_significant(tokens: &[Token], at: usize) -> Option<usize> {
    tokens
        .iter()
        .take(at)
        .rposition(|token| !matches!(token, Token::Whitespace(_)))
}

/// The index of the `(` that the `)` at `close` closes, counting back from it; `None` where
/// the tokens in front of it open no group.
fn opening_of(tokens: &[Token], close: usize) -> Option<usize> {
    let mut depth = 0usize;
    for at in (0..=close).rev() {
        match tokens.get(at)? {
            Token::RParen => depth += 1,
            Token::LParen => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The COLUMN of the incoming row an upsert's assignment reads at `at` — the column of the
/// TABLE, which is the row the engine addresses — and the index after the reference; `None`
/// where the tokens there read something else.
///
/// The two spellings MySQL gives that row: the function `VALUES(<column>)`, and
/// `<alias>.<column>` through the row alias the insert declared, where the name is the
/// column's own or the alias the clause gave it ([`RowAlias::columns`]).
fn incoming_row_column(
    tokens: &[Token],
    at: usize,
    clause: &DuplicateKeyClause,
) -> Option<(String, usize)> {
    let token = tokens.get(at)?;
    if is_keyword(token, "VALUES") {
        let open = next_significant(tokens, at + 1)?;
        if !matches!(tokens.get(open), Some(Token::LParen)) {
            return None;
        }
        let column = next_significant(tokens, open + 1)?;
        match tokens.get(column)? {
            Token::Word(_) => {}
            _ => return None,
        }
        let close = next_significant(tokens, column + 1)?;
        if !matches!(tokens.get(close), Some(Token::RParen)) {
            return None;
        }
        return Some((tokens.get(column)?.to_string(), close + 1));
    }
    let alias = clause.alias.as_ref()?;
    // An unquoted identifier of either engine is case-insensitive, which is how every other
    // name this pass reads is compared ([`is_keyword`]), so a reference that spells the alias
    // in another case is the same reference.
    match token {
        Token::Word(word) if word.value.eq_ignore_ascii_case(&alias.name) => {}
        _ => return None,
    }
    let period = next_significant(tokens, at + 1)?;
    if !matches!(tokens.get(period), Some(Token::Period)) {
        return None;
    }
    let column = next_significant(tokens, period + 1)?;
    let named = match tokens.get(column)? {
        Token::Word(word) => word.value.clone(),
        _ => return None,
    };
    let written = alias
        .columns
        .iter()
        .find(|(aliased, _)| aliased.eq_ignore_ascii_case(&named))
        .map_or_else(|| tokens.get(column).map(ToString::to_string), |(_, column)| {
            Some(column.clone())
        })?;
    Some((written, column + 1))
}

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

    let Some(before) = previous_significant(tokens, at) else {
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
                "the upsert clause, reading the incoming row with the function",
                "INSERT INTO kv (id, val) VALUES (1, 'a') ON DUPLICATE KEY UPDATE val = VALUES(val)",
                Some(
                    "INSERT INTO kv (id, val) VALUES (1, 'a') ON CONFLICT DO UPDATE SET val = \
                     excluded.val",
                ),
            ),
            (
                "it assigning several columns, one of them from the stored row",
                "INSERT INTO kv (id, val, hits) VALUES (1, 'a', 0) ON DUPLICATE KEY UPDATE val = \
                 VALUES(val), hits = hits + 1",
                Some(
                    "INSERT INTO kv (id, val, hits) VALUES (1, 'a', 0) ON CONFLICT DO UPDATE SET \
                     val = excluded.val, hits = hits + 1",
                ),
            ),
            (
                "it reading the incoming row through a row alias",
                "INSERT INTO kv (id, val) VALUES (1, 'a') AS new ON DUPLICATE KEY UPDATE val = \
                 new.val",
                Some(
                    "INSERT INTO kv (id, val) VALUES (1, 'a') ON CONFLICT DO UPDATE SET val = \
                     excluded.val",
                ),
            ),
            (
                "it reading it through a row alias with column aliases",
                "INSERT INTO kv (id, val) VALUES (1, 'a') AS new (n, v) ON DUPLICATE KEY UPDATE \
                 val = new.v",
                Some(
                    "INSERT INTO kv (id, val) VALUES (1, 'a') ON CONFLICT DO UPDATE SET val = \
                     excluded.val",
                ),
            ),
            (
                "a reference spelling the row alias in another case",
                "INSERT INTO kv (id, val) VALUES (1, 'a') AS new ON DUPLICATE KEY UPDATE val = \
                 NEW.VAL",
                Some(
                    "INSERT INTO kv (id, val) VALUES (1, 'a') ON CONFLICT DO UPDATE SET val = \
                     excluded.VAL",
                ),
            ),
            (
                "it on an insert whose rows come from a select, which this pass does not read",
                "INSERT INTO kv (id, val) SELECT id, val FROM src AS s ON DUPLICATE KEY UPDATE \
                 val = VALUES(val)",
                None,
            ),
            (
                "the insert of several rows, upserting on the key",
                "INSERT INTO kv VALUES (1, 'a'), (2, 'b') ON DUPLICATE KEY UPDATE val = \
                 VALUES(val)",
                Some(
                    "INSERT INTO kv VALUES (1, 'a'), (2, 'b') ON CONFLICT DO UPDATE SET val = \
                     excluded.val",
                ),
            ),
            (
                "a conflict clause already written as the engine reads it",
                "INSERT INTO kv VALUES (1, 'a') ON CONFLICT (id) DO UPDATE SET val = excluded.val",
                None,
            ),
            (
                "column aliases over an insert naming no columns, which this pass does not read",
                "INSERT INTO kv VALUES (1, 'a') AS new (n, v) ON DUPLICATE KEY UPDATE val = new.v",
                None,
            ),
            (
                "a column named duplicate",
                "SELECT duplicate FROM kv",
                None,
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
        for sql in [
            "SELECT 7 DIV 2",
            "SELECT 1 FROM DUAL",
            "INSERT INTO kv VALUES (1, 'a') ON DUPLICATE KEY UPDATE val = VALUES(val)",
        ] {
            let actual = mysql_forms(EngineWire::Postgres, &tokens_of(sql));
            assert_eq!(
                actual, None,
                "case {sql:?}: a PostgreSQL session keeps its statement, got {actual:?}"
            );
        }
    }
}
