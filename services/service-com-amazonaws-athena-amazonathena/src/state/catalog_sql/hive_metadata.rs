// SPDX-License-Identifier: CC0-1.0

//! The statements that REPORT what the catalog holds for one table: Hive's `DESCRIBE` and the
//! `SHOW` forms that list a table's columns, its properties and the DDL it would be defined
//! by.
//!
//! Athena serves `DESCRIBE <table>`, `SHOW COLUMNS {FROM|IN} <table>`,
//! `SHOW TBLPROPERTIES <table> [('<property>')]` and `SHOW CREATE TABLE <table>`: each ends
//! SUCCEEDED and answers with the metadata the Data Catalog holds for that table. The general
//! parser this crate reads statements with reads some of these forms as other statements of
//! its own and others not at all, and in neither case does the reading say which table's
//! metadata is asked for — so every one of them was handed to the query engine as text and
//! refused as no statement of its dialect, while AWS answers it.
//!
//! This module reads those clause sequences off the same maintained TOKENIZER the parser lexes
//! with, exactly as the siblings that read Hive's own database and `ALTER TABLE` clauses do
//! ([`super::hive_database`], [`super::hive_alter_table`], whose token readings this one
//! shares): nothing here parses SQL in general, and anything that is not one of those
//! statements is answered `None`.

use ::sqlparser::keywords::Keyword;
use ::sqlparser::tokenizer::{Token, TokenWithSpan};

use super::grammar::significant_tokens;
use super::hive_alter_table::{keyword, table_name};
use super::statement::Position;

/// Which metadata of one table a statement reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reported {
    /// `DESCRIBE <table>`: the table's columns and the type each is declared with.
    Columns,
    /// `SHOW COLUMNS {FROM|IN} <table>`: the names of those columns.
    ColumnNames,
    /// `SHOW TBLPROPERTIES <table>`: the properties the catalog holds for the table.
    Properties,
    /// `SHOW CREATE TABLE <table>`: the statement the table would be defined by.
    Definition,
}

/// One metadata statement, as its clauses state it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataStatement {
    /// Which metadata it reports.
    pub reported: Reported,
    /// The parts of the table's name, in the order the statement wrote them.
    pub name: Vec<String>,
    /// The name as the statement WROTE it, quoting included.
    pub written: String,
    /// Where the name starts in the submitted text.
    pub at: Position,
    /// The ONE property a `SHOW TBLPROPERTIES` narrows its answer to, where it named one.
    pub property: Option<String>,
}

/// The word `SHOW TBLPROPERTIES` names its subject by. The tokenizer knows no keyword of this
/// name — it belongs to Hive's own DDL — so it is matched as the word it is written as.
const TBLPROPERTIES: &str = "TBLPROPERTIES";

/// The metadata statement `sql` states, or `None` for text that is not one.
#[must_use]
pub fn read_metadata_statement(sql: &str) -> Option<MetadataStatement> {
    let tokens = significant_tokens(sql);
    let rest = tokens.as_slice();
    describing(rest)
        .or_else(|| column_listing(rest))
        .or_else(|| property_listing(rest))
        .or_else(|| definition(rest))
}

/// `DESCRIBE <table>`.
///
/// Only the plain form is read: `EXTENDED` and `FORMATTED` ask for a different report
/// altogether, and a statement that names a column or a partition of the table asks about
/// that one part of it — none of which this reading answers, so each is left as the text it
/// is.
fn describing(tokens: &[TokenWithSpan]) -> Option<MetadataStatement> {
    let rest = keyword(tokens, Keyword::DESCRIBE)?;
    let (name, written, at, rest) = table_name(rest)?;
    read_to_the_end(rest).then_some(MetadataStatement {
        reported: Reported::Columns,
        name,
        written,
        at,
        property: None,
    })
}

/// `SHOW COLUMNS {FROM|IN} <table> [{FROM|IN} <database>]`.
///
/// Both documented forms: the table as a qualified name, and the table and its database in
/// two clauses — in which case the name the catalog resolves is the database followed by the
/// table, which is how the qualified form writes it.
fn column_listing(tokens: &[TokenWithSpan]) -> Option<MetadataStatement> {
    let rest = keyword(tokens, Keyword::SHOW)?;
    let rest = keyword(rest, Keyword::COLUMNS)?;
    let rest = from_or_in(rest)?;
    let (mut name, written, at, rest) = table_name(rest)?;
    let mut rest = rest;
    let mut written = written;
    if let Some(after) = from_or_in(rest) {
        let (database, database_written, _, after) = table_name(after)?;
        // The database clause qualifies the table named before it, so the name reads database
        // first exactly as the qualified form writes it.
        let [database] = database.as_slice() else {
            return None;
        };
        name.insert(0, database.clone());
        written = format!("{database_written}.{written}");
        rest = after;
    }
    read_to_the_end(rest).then_some(MetadataStatement {
        reported: Reported::ColumnNames,
        name,
        written,
        at,
        property: None,
    })
}

/// `SHOW TBLPROPERTIES <table> [('<property>')]`.
fn property_listing(tokens: &[TokenWithSpan]) -> Option<MetadataStatement> {
    let rest = keyword(tokens, Keyword::SHOW)?;
    let (word, rest) = rest.split_first()?;
    if !word_is(word, TBLPROPERTIES) {
        return None;
    }
    let (name, written, at, rest) = table_name(rest)?;
    let (property, rest) = match rest.split_first() {
        Some((open, after)) if matches!(open.token, Token::LParen) => {
            let (named, after) = quoted_text(after)?;
            let (close, after) = after.split_first()?;
            if !matches!(close.token, Token::RParen) {
                return None;
            }
            (Some(named), after)
        }
        _ => (None, rest),
    };
    read_to_the_end(rest).then_some(MetadataStatement {
        reported: Reported::Properties,
        name,
        written,
        at,
        property,
    })
}

/// `SHOW CREATE TABLE <table>`.
fn definition(tokens: &[TokenWithSpan]) -> Option<MetadataStatement> {
    let rest = keyword(tokens, Keyword::SHOW)?;
    let rest = keyword(rest, Keyword::CREATE)?;
    let rest = keyword(rest, Keyword::TABLE)?;
    let (name, written, at, rest) = table_name(rest)?;
    read_to_the_end(rest).then_some(MetadataStatement {
        reported: Reported::Definition,
        name,
        written,
        at,
        property: None,
    })
}

/// What is left after the `FROM` or `IN` a `SHOW COLUMNS` names its subject with — the
/// grammar takes either word — or `None` when the next token is neither.
fn from_or_in(tokens: &[TokenWithSpan]) -> Option<&[TokenWithSpan]> {
    keyword(tokens, Keyword::FROM).or_else(|| keyword(tokens, Keyword::IN))
}

/// Whether `token` is the word `text`, written without quotes: the reading a word the
/// tokenizer keys no keyword for is matched by.
fn word_is(token: &TokenWithSpan, text: &str) -> bool {
    match &token.token {
        Token::Word(word) => word.quote_style.is_none() && word.value.eq_ignore_ascii_case(text),
        _ => false,
    }
}

/// The text one quoted literal states, and what is left after it.
fn quoted_text(tokens: &[TokenWithSpan]) -> Option<(String, &[TokenWithSpan])> {
    let (first, rest) = tokens.split_first()?;
    match &first.token {
        Token::SingleQuotedString(text) | Token::DoubleQuotedString(text) => {
            Some((text.clone(), rest))
        }
        _ => None,
    }
}

/// Whether the statement was read to its END: text carrying anything after the clauses read
/// is not this statement, whatever its first words said.
fn read_to_the_end(tokens: &[TokenWithSpan]) -> bool {
    match tokens {
        [] => true,
        [last] if matches!(last.token, Token::SemiColon) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one row states: which metadata the statement reports, the name parts it addresses
    /// and the one property it narrows to.
    type Stated = (Reported, Vec<&'static str>, Option<&'static str>);

    /// RULE: each of the metadata statements is read whole, with the table it addresses and
    /// the part of that table's metadata it reports, and text that is not one of them is read
    /// as none.
    ///
    /// The rows differ along which statement it is, how the table name is qualified and
    /// quoted, which word the clause is written with, whether a property is named — and, for
    /// the rows read as nothing, what makes the text another statement.
    #[test]
    fn each_metadata_statement_is_read_off_the_tokens() {
        // (case, the text, what it states)
        let cases: Vec<(&str, &str, Option<Stated>)> = vec![
            (
                "a description of a qualified name",
                "DESCRIBE shop.items",
                Some((Reported::Columns, vec!["shop", "items"], None)),
            ),
            (
                "a description of a bare name, written in lower case",
                "describe items",
                Some((Reported::Columns, vec!["items"], None)),
            ),
            (
                "a description of a quoted, catalog-qualified name",
                "DESCRIBE awsdatacatalog.\"shop\".\"items\"",
                Some((
                    Reported::Columns,
                    vec!["awsdatacatalog", "shop", "items"],
                    None,
                )),
            ),
            (
                "a column listing named with IN",
                "SHOW COLUMNS IN shop.items",
                Some((Reported::ColumnNames, vec!["shop", "items"], None)),
            ),
            (
                "the same listing named with FROM",
                "SHOW COLUMNS FROM shop.items",
                Some((Reported::ColumnNames, vec!["shop", "items"], None)),
            ),
            (
                "a column listing whose database is a clause of its own",
                "SHOW COLUMNS IN items FROM shop",
                Some((Reported::ColumnNames, vec!["shop", "items"], None)),
            ),
            (
                "a property listing",
                "SHOW TBLPROPERTIES shop.items",
                Some((Reported::Properties, vec!["shop", "items"], None)),
            ),
            (
                "a property listing narrowed to one property",
                "SHOW TBLPROPERTIES shop.items ('classification')",
                Some((
                    Reported::Properties,
                    vec!["shop", "items"],
                    Some("classification"),
                )),
            ),
            (
                "a definition",
                "SHOW CREATE TABLE shop.items",
                Some((Reported::Definition, vec!["shop", "items"], None)),
            ),
            (
                "a definition closed with the statement separator",
                "SHOW CREATE TABLE shop.items;",
                Some((Reported::Definition, vec!["shop", "items"], None)),
            ),
            (
                "the definition of a VIEW, which is a statement of its own",
                "SHOW CREATE VIEW shop.v",
                None,
            ),
            (
                "a description asking for the extended report",
                "DESCRIBE EXTENDED shop.items",
                None,
            ),
            ("a listing of the tables", "SHOW TABLES IN shop", None),
            ("a listing of the partitions", "SHOW PARTITIONS shop.items", None),
            ("a column listing naming no table", "SHOW COLUMNS IN", None),
            ("no statement of this grammar at all", "SELECT 1", None),
        ];

        for (case, sql, expected) in cases {
            let read = read_metadata_statement(sql);
            let actual = read.as_ref().map(|statement| {
                (
                    statement.reported,
                    statement
                        .name
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<&str>>(),
                    statement.property.as_deref(),
                )
            });
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
