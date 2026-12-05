// SPDX-License-Identifier: CC0-1.0

//! The MEMBERS a MySQL enumerated column was declared with, and the values such a column
//! admits.
//!
//! "An ENUM is a string object with a value chosen from a list of permitted values that are
//! enumerated explicitly in the column specification" (Reference Manual, "The ENUM Type"), and
//! what a column of that type HOLDS is one of those members: a write of anything else is "an
//! invalid value", which a server in strict mode refuses and one without it stores as the
//! empty string.
//!
//! The engine's own column grammar carries no enumerated type, so a column declared with one
//! is declared to the engine as text ([`super::mysql_forms`]) and the MEMBERS the client wrote
//! are recorded here — in the same system schema the character set of a column is recorded in
//! ([`super::mysql_server::record_column_charsets`]), and for the same reason: they are part of
//! the column's declaration, which the engine does not keep.
//!
//! Those members are what a write is then held to, by the pass that holds every other MySQL
//! column to the values its type admits ([`super::mysql_strict_mode`]).

use ::sqlparser::tokenizer::Token;

use super::sql_engine::{Cell, EngineError, InstanceDatabase};
use super::wire_session::SessionFacts;

/// The system schema the declarations this server keeps of its own live in, which is the one
/// the character sets of a column are kept in.
const RECORD_DATABASE: &str = "mysql";

/// The table those declarations live in, with the columns `information_schema.COLUMNS`
/// publishes a column's type under (`TABLE_SCHEMA`, `TABLE_NAME`, `COLUMN_NAME`,
/// `COLUMN_TYPE`).
const MEMBER_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS column_enum_members (\
       TABLE_SCHEMA text NOT NULL, TABLE_NAME text NOT NULL, COLUMN_NAME text NOT NULL, \
       COLUMN_TYPE text NOT NULL, \
       PRIMARY KEY (TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME))";

/// How many members one enumerated column may be declared with here.
///
/// MySQL's own ceiling is far higher ("the maximum number of distinct ENUM element values is
/// 65,535"), and this is the emulator's own bound on the declaration it records: a column is
/// declared once and read on every write, so the list is bounded rather than growing with
/// whatever one statement writes.
const MAX_MEMBERS: usize = 1_024;

/// Record the members each enumerated column of a `CREATE TABLE` was declared with.
///
/// A statement that declares no such column records nothing. Called after the create itself
/// ran, so what is recorded belongs to a table the database now holds.
pub fn record_members(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    tokens: &[Token],
) -> Result<(), EngineError> {
    let declared = declared_members(tokens);
    if declared.is_empty() {
        return Ok(());
    }
    database.create_database(RECORD_DATABASE)?;
    database.execute_in(facts.connection_id, RECORD_DATABASE, MEMBER_SCHEMA, &[])?;
    for (table, column, members) in declared {
        database.execute_in(
            facts.connection_id,
            RECORD_DATABASE,
            "INSERT OR REPLACE INTO column_enum_members \
               (TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, COLUMN_TYPE) VALUES (?, ?, ?, ?)",
            &[
                Some(facts.database.clone()),
                Some(table),
                Some(column),
                Some(declared_type(&members)),
            ],
        )?;
    }
    Ok(())
}

/// The members each enumerated column of `table` was declared with, for the columns of it
/// that are enumerated at all. Empty for a table that has none, and for an instance that has
/// recorded none.
#[must_use]
pub fn column_members(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    table: &str,
) -> Vec<(String, Vec<String>)> {
    let Ok(recorded) = database.execute_in(
        facts.connection_id,
        RECORD_DATABASE,
        "SELECT COLUMN_NAME, COLUMN_TYPE FROM column_enum_members \
         WHERE TABLE_SCHEMA = ? AND lower(TABLE_NAME) = lower(?)",
        &[Some(facts.database.clone()), Some(table.to_string())],
    ) else {
        return Vec::new();
    };
    recorded
        .rows
        .iter()
        .filter_map(|row| {
            let column = match row.first() {
                Some(Cell::Text(name)) => name.clone(),
                _ => return None,
            };
            let written = match row.get(1) {
                Some(Cell::Text(written)) => written.clone(),
                _ => return None,
            };
            Some((column, members_of(&written)))
        })
        .collect()
}

/// The type an enumerated column is REPORTED under, which is how MySQL publishes it:
/// `enum('new','done')`, the members in the order they were declared.
fn declared_type(members: &[String]) -> String {
    format!(
        "enum({})",
        members
            .iter()
            .map(|member| format!("'{}'", member.replace('\'', "''")))
            .collect::<Vec<String>>()
            .join(",")
    )
}

/// The members the recorded type `written` carries, which is the inverse of
/// [`declared_type`].
fn members_of(written: &str) -> Vec<String> {
    let Some(listed) = written
        .trim()
        .strip_prefix("enum(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return Vec::new();
    };
    let mut members: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut inside = false;
    let mut characters = listed.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\'' if !inside => inside = true,
            // A quote inside a member is written doubled, exactly as the declaration wrote it.
            '\'' if characters.peek() == Some(&'\'') => {
                characters.next();
                current.push('\'');
            }
            '\'' => {
                inside = false;
                members.push(std::mem::take(&mut current));
            }
            _ if inside => current.push(character),
            _ => {}
        }
    }
    members
}

/// Whether `value` is one of the `members` an enumerated column admits.
///
/// MySQL compares an enumerated value by the column's own collation, which on every
/// character set an Amazon RDS instance uses is case-insensitive
/// (`utf8mb4_0900_ai_ci`, `latin1_swedish_ci`): "ENUM values are sorted … the lettercase of a
/// value does not matter when it is assigned", so a member written in another case is the same
/// member.
#[must_use]
pub fn admits(members: &[String], value: &str) -> bool {
    members
        .iter()
        .any(|member| member.eq_ignore_ascii_case(value))
}

/// The members each enumerated column of a `CREATE TABLE` names, as
/// `(table, column, members)`; a statement that declares no enumerated column names none.
///
/// Read off the statement's own tokens, exactly as the character set of a column is
/// ([`super::mysql_server`]): the table it creates, then the column list split on its own
/// commas, each definition starting with the column's name.
fn declared_members(tokens: &[Token]) -> Vec<(String, String, Vec<String>)> {
    let significant: Vec<&Token> = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)))
        .collect();
    let keyword = |token: Option<&&Token>| match token {
        Some(Token::Word(word)) if word.quote_style.is_none() => {
            Some(word.value.to_ascii_uppercase())
        }
        _ => None,
    };
    let name = |token: Option<&&Token>| match token {
        Some(Token::Word(word)) => Some(word.value.clone()),
        _ => None,
    };
    let mut at = match significant
        .iter()
        .position(|token| keyword(Some(token)).as_deref() == Some("TABLE"))
    {
        Some(position) => position + 1,
        None => return Vec::new(),
    };
    while matches!(
        keyword(significant.get(at)).as_deref(),
        Some("IF" | "NOT" | "EXISTS")
    ) {
        at += 1;
    }
    let Some(table) = name(significant.get(at)) else {
        return Vec::new();
    };
    at += 1;
    // A qualified name: the table is the label after the period.
    let table = if matches!(significant.get(at), Some(Token::Period)) {
        let Some(named) = name(significant.get(at + 1)) else {
            return Vec::new();
        };
        at += 2;
        named
    } else {
        table
    };
    if !matches!(significant.get(at), Some(Token::LParen)) {
        return Vec::new();
    }
    let mut found: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut definition: Vec<&&Token> = Vec::new();
    let mut depth = 0usize;
    let close = |definition: &[&&Token], found: &mut Vec<(String, String, Vec<String>)>| {
        let Some(column) = name(definition.first().copied()) else {
            return;
        };
        let Some(members) = definitions_members(definition) else {
            return;
        };
        found.push((table.clone(), column, members));
    };
    for token in significant.iter().skip(at) {
        match token {
            Token::LParen => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            Token::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close(&definition, &mut found);
                    break;
                }
            }
            Token::Comma if depth == 1 => {
                close(&definition, &mut found);
                definition.clear();
                continue;
            }
            _ => {}
        }
        definition.push(token);
    }
    found
}

/// The members the column definition `definition` declares, or `None` where it declares no
/// enumerated type at all.
fn definitions_members(definition: &[&&Token]) -> Option<Vec<String>> {
    let at = definition.iter().position(|token| {
        matches!(
            token,
            Token::Word(word)
                if word.quote_style.is_none() && word.value.eq_ignore_ascii_case("enum")
        )
    })?;
    // The type is the word followed by its member list; a column merely NAMED `enum` is not
    // one.
    if !matches!(definition.get(at + 1), Some(Token::LParen)) {
        return None;
    }
    let mut members: Vec<String> = Vec::new();
    for token in definition.iter().skip(at + 2) {
        match token {
            Token::SingleQuotedString(member) | Token::DoubleQuotedString(member) => {
                if members.len() >= MAX_MEMBERS {
                    break;
                }
                members.push(member.clone());
            }
            Token::RParen => break,
            _ => {}
        }
    }
    (!members.is_empty()).then_some(members)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::sqlparser::dialect::MySqlDialect;
    use ::sqlparser::tokenizer::Tokenizer;

    /// The declarations a statement carries, read as the wire reads it.
    fn declared(sql: &str) -> Vec<(String, String, Vec<String>)> {
        let tokens = Tokenizer::new(&MySqlDialect {}, sql)
            .tokenize()
            .expect("the statement tokenizes");
        declared_members(&tokens)
    }

    /// One row of the declaration table: the case, the statement, and the columns it declares
    /// with their members.
    type MemberRow<'a> = (&'a str, &'a str, Vec<(&'a str, Vec<&'a str>)>);

    /// RULE: the members recorded for a column are the ones its own declaration enumerated,
    /// and a column declared with another type records none.
    ///
    /// The rows span what the rule generalises over: how many enumerated columns the table
    /// has, where each sits in the list, how many members each carries, and the ways a
    /// statement can spell the word without declaring the type.
    #[test]
    fn the_members_recorded_are_the_ones_the_declaration_enumerated() {
        let rows: &[MemberRow<'_>] = &[
            (
                "one enumerated column after another of a different type",
                "CREATE TABLE t (id INT PRIMARY KEY, s ENUM('new','done') NOT NULL)",
                vec![("s", vec!["new", "done"])],
            ),
            (
                "two of them, in the order declared",
                "CREATE TABLE t (a ENUM('x'), b VARCHAR(4), c ENUM('p','q','r'))",
                vec![("a", vec!["x"]), ("c", vec!["p", "q", "r"])],
            ),
            (
                "a qualified table name",
                "CREATE TABLE appdb.t (s ENUM('on','off'))",
                vec![("s", vec!["on", "off"])],
            ),
            (
                "a column whose NAME is enum",
                "CREATE TABLE t (enum VARCHAR(4))",
                vec![],
            ),
            (
                "a table with no enumerated column at all",
                "CREATE TABLE t (id INT, label VARCHAR(8))",
                vec![],
            ),
        ];
        for (case, sql, expected) in rows {
            let actual: Vec<(String, Vec<String>)> = declared(sql)
                .into_iter()
                .map(|(_, column, members)| (column, members))
                .collect();
            let expected: Vec<(String, Vec<String>)> = expected
                .iter()
                .map(|(column, members)| {
                    (
                        (*column).to_string(),
                        members.iter().map(|member| (*member).to_string()).collect(),
                    )
                })
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the type a column is reported under carries its members, and reading that type
    /// back gives exactly the members it was recorded with — a member carrying a quote
    /// included.
    #[test]
    fn the_recorded_type_round_trips_through_the_members() {
        let rows: &[(&str, Vec<&str>, &str)] = &[
            ("two members", vec!["new", "done"], "enum('new','done')"),
            ("one member", vec!["only"], "enum('only')"),
            (
                "a member carrying a quote",
                vec!["it's", "plain"],
                "enum('it''s','plain')",
            ),
            ("a member carrying a comma", vec!["a,b"], "enum('a,b')"),
        ];
        for (case, members, written) in rows {
            let members: Vec<String> = members.iter().map(|m| (*m).to_string()).collect();
            let actual = declared_type(&members);
            assert_eq!(
                actual, *written,
                "case {case:?}: expected {written:?}, got {actual:?}"
            );
            let read = members_of(&actual);
            assert_eq!(
                read, members,
                "case {case:?}: expected the members back, got {read:?}"
            );
        }
    }

    /// RULE: a column admits exactly its declared members, whatever case the value is written
    /// in, and nothing else.
    #[test]
    fn a_column_admits_exactly_its_declared_members() {
        let members: Vec<String> = ["new", "done"].iter().map(|m| (*m).to_string()).collect();
        for (case, value, expected) in [
            ("a declared member", "new", true),
            ("the other one", "done", true),
            ("a member in another case", "DONE", true),
            ("a value outside the list", "bogus", false),
            ("the empty string", "", false),
            ("a member with trailing text", "newer", false),
        ] {
            let actual = admits(&members, value);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }
}
