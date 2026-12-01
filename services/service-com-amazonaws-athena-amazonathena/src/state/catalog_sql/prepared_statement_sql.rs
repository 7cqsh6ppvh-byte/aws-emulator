// SPDX-License-Identifier: CC0-1.0

//! The statements that MANAGE a prepared statement BY NAME: `PREPARE <name> FROM
//! <statement>` and `DEALLOCATE PREPARE <name>`.
//!
//! Athena's query grammar has a production for each of them — they are how a SQL client
//! that reaches no control-plane call (a JDBC or ODBC session, a notebook, a BI tool)
//! registers and removes the parameterized queries `EXECUTE <name> [USING …]` then runs —
//! so a submission carrying one is a statement of this language rather than text the
//! grammar stops reading. Neither form is a statement the general parser this crate reads
//! SQL with has a production for, so each is read off the same maintained TOKENIZER the
//! parser lexes with, exactly as the siblings that read Hive's own clauses do
//! ([`super::hive_metadata`], [`super::hive_alter_table`], whose token readings this one
//! shares).
//!
//! What a statement read here ADDRESSES is a prepared statement of the WORKGROUP the
//! submission was made in, which is no part of this language at all
//! ([`super::statement::execution_of`] reads the sibling `EXECUTE` under the same rule):
//! so reading one establishes only what the text says — the name, and for a `PREPARE` the
//! query statement it stands for, as the submission wrote it — and the registry it acts on
//! is reached by the caller that holds that workgroup's store
//! (`crate::ops::start_query_execution`).

use ::sqlparser::keywords::Keyword;
use ::sqlparser::tokenizer::{Token, TokenWithSpan};

use crate::state::{
    prepared_statement_bytes, prepared_statements_too_large, too_many_prepared_statements,
    ComAmazonawsAthenaAmazonathenaState, PreparedStatementRecord,
    MAX_PREPARED_STATEMENTS_PER_WORK_GROUP,
};

use super::grammar::{position_of, significant_tokens};
use super::hive_alter_table::{keyword, name_of};
use super::query_engine::{Outcome, STATEMENT_TYPE_UTILITY, TEXT_OUTPUT_RESULT_SET};
use super::statement::{
    parse_statements, Plan, Position, Reading, SUBSTATEMENT_DEALLOCATE_PREPARE,
    SUBSTATEMENT_PREPARE,
};
use super::Failure;

/// What a submission that manages a prepared statement by name asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedStatementStatement {
    /// `PREPARE <name> FROM <statement>`: the workgroup is to hold `query_statement` under
    /// `name`.
    Prepare {
        /// The name the statement is held under, as the submission wrote it.
        name: String,
        /// The query statement it stands for, as the submitted text spells it — the text a
        /// later read of the statement reports and a later `EXECUTE` of it runs, so the
        /// relations it names and its `?` placeholders are kept exactly as written.
        query_statement: String,
    },
    /// `DEALLOCATE PREPARE <name>`: the workgroup is to hold that statement no longer.
    Deallocate {
        /// The name of the statement to remove, as the submission wrote it.
        name: String,
    },
}

impl PreparedStatementStatement {
    /// The name of an EXISTING prepared statement this submission addresses, which is the
    /// one it REMOVES; `None` for a submission that registers one, since the name a
    /// `PREPARE` writes is the name it is registering.
    #[must_use]
    pub fn removed(&self) -> Option<&str> {
        match self {
            Self::Prepare { .. } => None,
            Self::Deallocate { name } => Some(name),
        }
    }

    /// The `SubstatementType` — "the kind of query statement that was run" — this
    /// submission is reported as.
    #[must_use]
    pub fn substatement_type(&self) -> &'static str {
        match self {
            Self::Prepare { .. } => SUBSTATEMENT_PREPARE,
            Self::Deallocate { .. } => SUBSTATEMENT_DEALLOCATE_PREPARE,
        }
    }

    /// What reading this submission established, as every other submitted statement reports
    /// it.
    ///
    /// ONE statement, of the class Athena names UTILITY: it neither defines a catalog object
    /// nor queries or changes data, which is what that class covers. It writes no rows the
    /// engine counts, and its PLAN is nothing the SQL engine runs — what it acts on is the
    /// workgroup's prepared-statement registry, which the submission itself applies — so the
    /// plan it carries is the one a statement this layer runs nothing for carries.
    #[must_use]
    pub fn reading(&self) -> Reading {
        Reading {
            statements: Some(1),
            statement_type: Some(STATEMENT_TYPE_UTILITY),
            substatement_type: Some(self.substatement_type()),
            counts_rows: false,
            plan: Plan::Engine,
        }
    }
}

/// The prepared-statement form `sql` states, or `None` for text that is neither of them.
#[must_use]
pub fn read(sql: &str) -> Option<PreparedStatementStatement> {
    let tokens = significant_tokens(sql);
    prepare(sql, &tokens).or_else(|| deallocate(&tokens))
}

/// PERFORM `statement` against the prepared statements `work_group` holds, and report what
/// the execution running it produced.
///
/// The one place the SQL forms write that registry, beside the control-plane calls that
/// write it (`crate::ops::create_prepared_statement` and its siblings): both reach the same
/// records, so a statement a `PREPARE` registered is one `GetPreparedStatement` reports and
/// one `EXECUTE` runs, and a statement `DEALLOCATE PREPARE` removed is gone for all of them.
///
/// A `PREPARE` under a name the workgroup ALREADY holds REWRITES that statement — the name
/// identifies one statement within its workgroup, and a submission that prepares it again
/// says what it is now to stand for — keeping the description the statement holds, since a
/// write that carries none is not one that clears it (see [`PreparedStatementRecord::revise`]).
/// The bounds the registry is held to are the create path's own, and a submission past one
/// FAILS the execution it minted rather than being refused, because what it asked for is a
/// statement this account cannot hold rather than a request that is wrong.
pub fn applied(
    store: &mut ComAmazonawsAthenaAmazonathenaState,
    work_group: &str,
    statement: &PreparedStatementStatement,
    now: ::std::time::SystemTime,
) -> Outcome {
    match statement {
        PreparedStatementStatement::Prepare {
            name,
            query_statement,
        } => {
            let held = store.prepared_statements.statement(work_group, name);
            let description = held.and_then(|record| record.description.clone());
            let registers_another = held.is_none();
            let statement_bytes =
                prepared_statement_bytes(name, query_statement, description.as_deref());
            if registers_another
                && store.prepared_statements.len_in(work_group)
                    >= MAX_PREPARED_STATEMENTS_PER_WORK_GROUP
            {
                return Failure::user(too_many_prepared_statements(work_group)).outcome();
            }
            if store.prepared_statements.would_exceed_stored_bytes_on_revise(
                work_group,
                name,
                statement_bytes,
            ) {
                return Failure::user(prepared_statements_too_large()).outcome();
            }
            match store.prepared_statements.statement_mut(work_group, name) {
                Some(record) => record.revise(query_statement.clone(), description, now),
                None => store
                    .prepared_statements
                    .insert(PreparedStatementRecord::created(
                        name.clone(),
                        work_group.to_string(),
                        query_statement.clone(),
                        // A statement prepared in SQL carries no description: the form has
                        // no clause for one, and a description nobody wrote is not one this
                        // record holds.
                        None,
                        now,
                    )),
            }
            performed()
        }
        PreparedStatementStatement::Deallocate { name } => {
            store.prepared_statements.remove(work_group, name);
            performed()
        }
    }
}

/// What an execution that performed one of these statements produced: the engine's TEXT
/// output, which for a statement of the UTILITY class is no result set at all — it reads no
/// stored data, writes no object of its own and manipulates no rows, so it reports none of
/// those either.
fn performed() -> Outcome {
    Outcome::Succeeded {
        result: TEXT_OUTPUT_RESULT_SET.clone(),
        update_count: None,
        data_scanned_bytes: 0,
        input_rows: 0,
        written_objects: None,
    }
}

/// `PREPARE <name> FROM <statement>`.
///
/// The statement the name is to stand for is the submitted text ITSELF, from the first token
/// after `FROM` to the end of the submission: a prepared statement holds the query text the
/// client wrote, so it is taken as a slice of that text rather than rendered back out of a
/// parse. It still has to BE a statement of this language — one statement, read by either
/// grammar this crate reads a submission with ([`parse_statements`]) — so text whose tail is
/// no statement at all is no `PREPARE` either and is reported where that tail stops reading.
fn prepare(sql: &str, tokens: &[TokenWithSpan]) -> Option<PreparedStatementStatement> {
    let rest = keyword(tokens, Keyword::PREPARE)?;
    let (written, rest) = rest.split_first()?;
    let name = name_of(written)?;
    let rest = keyword(rest, Keyword::FROM)?;
    let query_statement = text_of(sql, rest)?;
    let parsed = parse_statements(&query_statement)?;
    if parsed.len() != 1 {
        return None;
    }
    Some(PreparedStatementStatement::Prepare {
        name,
        query_statement,
    })
}

/// `DEALLOCATE PREPARE <name>`.
fn deallocate(tokens: &[TokenWithSpan]) -> Option<PreparedStatementStatement> {
    let rest = keyword(tokens, Keyword::DEALLOCATE)?;
    let rest = keyword(rest, Keyword::PREPARE)?;
    let (written, rest) = rest.split_first()?;
    let name = name_of(written)?;
    read_to_the_end(rest).then_some(PreparedStatementStatement::Deallocate { name })
}

/// The submitted text the tokens `rest` were read from, as the client wrote it: from where
/// the first of them starts to where the statement ends — the separator that closes it, or
/// the end of the submission — with the blanks around it dropped.
///
/// `None` when `rest` carries no statement at all, and for text whose tail reads as empty.
fn text_of(sql: &str, rest: &[TokenWithSpan]) -> Option<String> {
    let first = rest.first()?;
    let start = offset_of(sql, position_of(first))?;
    // A trailing separator closes the statement rather than belonging to it, so the text
    // ends where that separator stands.
    let end = match rest.last() {
        Some(last) if matches!(last.token, Token::SemiColon) => offset_of(sql, position_of(last))?,
        _ => sql.len(),
    };
    let text = sql.get(start..end)?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Where in `sql` the character at `at` begins, as a byte offset, or `None` for a position
/// the submitted text does not reach.
///
/// The tokenizer counts a token's column in CHARACTERS of its line, so the offset is walked
/// out of the text's own characters rather than assumed equal to the column.
fn offset_of(sql: &str, at: Position) -> Option<usize> {
    let mut line = 1u64;
    let mut column = 1u64;
    for (offset, character) in sql.char_indices() {
        if line == at.line && column == at.column {
            return Some(offset);
        }
        if character == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line == at.line && column == at.column).then_some(sql.len())
}

/// Whether the statement was read to its END: text carrying anything after the clauses read
/// is not this statement, whatever its first words said — the same reading the sibling
/// token readers make ([`super::hive_metadata`]).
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

    /// RULE: each form that manages a prepared statement by name is read whole — the name it
    /// addresses, and for a `PREPARE` the query statement it is to stand for as the
    /// submission wrote it — and text that is neither form is read as none.
    ///
    /// The rows differ along which form it is, the case the keywords are written in, how the
    /// statement the name stands for is spelled (a bare projection, a qualified relation, a
    /// placeholder, several lines), whether a separator closes the submission — and, for the
    /// rows read as nothing, what makes the text another statement.
    #[test]
    fn each_prepared_statement_form_is_read_off_the_tokens() {
        // (case, the submitted text, what it states)
        let cases: Vec<(&str, &str, Option<PreparedStatementStatement>)> = vec![
            (
                "a preparation of a bare projection",
                "PREPARE p FROM SELECT 1",
                Some(PreparedStatementStatement::Prepare {
                    name: "p".to_string(),
                    query_statement: "SELECT 1".to_string(),
                }),
            ),
            (
                "a preparation whose statement reads a qualified relation with a placeholder",
                "PREPARE orders_by_id FROM SELECT name FROM shop.orders WHERE id = ?",
                Some(PreparedStatementStatement::Prepare {
                    name: "orders_by_id".to_string(),
                    query_statement: "SELECT name FROM shop.orders WHERE id = ?".to_string(),
                }),
            ),
            (
                "the same preparation with the keywords in lower case",
                "prepare p2 from select name from shop.orders where id = ?",
                Some(PreparedStatementStatement::Prepare {
                    name: "p2".to_string(),
                    query_statement: "select name from shop.orders where id = ?".to_string(),
                }),
            ),
            (
                "a preparation closed with the statement separator",
                "PREPARE p3 FROM SELECT 2;",
                Some(PreparedStatementStatement::Prepare {
                    name: "p3".to_string(),
                    query_statement: "SELECT 2".to_string(),
                }),
            ),
            (
                "a preparation written over several lines",
                "PREPARE p4 FROM\n  SELECT id\n  FROM shop.orders\n",
                Some(PreparedStatementStatement::Prepare {
                    name: "p4".to_string(),
                    query_statement: "SELECT id\n  FROM shop.orders".to_string(),
                }),
            ),
            (
                "a preparation of a statement that writes rows",
                "PREPARE p5 FROM INSERT INTO shop.orders VALUES (1, 'a')",
                Some(PreparedStatementStatement::Prepare {
                    name: "p5".to_string(),
                    query_statement: "INSERT INTO shop.orders VALUES (1, 'a')".to_string(),
                }),
            ),
            (
                "a deallocation",
                "DEALLOCATE PREPARE p",
                Some(PreparedStatementStatement::Deallocate {
                    name: "p".to_string(),
                }),
            ),
            (
                "a deallocation in lower case, closed with the separator",
                "deallocate prepare p2;",
                Some(PreparedStatementStatement::Deallocate {
                    name: "p2".to_string(),
                }),
            ),
            ("a preparation naming no statement", "PREPARE p FROM", None),
            (
                "a preparation whose tail is no statement of this language",
                "PREPARE p FROM SELEKT 1",
                None,
            ),
            (
                "a preparation whose tail carries two statements",
                "PREPARE p FROM SELECT 1; SELECT 2",
                None,
            ),
            ("a preparation naming nothing at all", "PREPARE", None),
            (
                "a preparation written the way another engine writes one",
                "PREPARE p AS SELECT 1",
                None,
            ),
            ("a deallocation naming nothing", "DEALLOCATE PREPARE", None),
            (
                "a deallocation carrying text after the name",
                "DEALLOCATE PREPARE p extra",
                None,
            ),
            (
                "a deallocation of something other than a prepared statement",
                "DEALLOCATE p",
                None,
            ),
            (
                "the sibling form that RUNS a prepared statement",
                "EXECUTE p USING 1",
                None,
            ),
            ("no statement of this grammar at all", "SELECT 1", None),
        ];

        for (case, sql, expected) in cases {
            let actual = read(sql);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the reading reports the kind of statement the client submitted, in the class
    /// Athena puts a statement that neither defines a catalog object nor queries data in.
    #[test]
    fn the_reading_reports_one_utility_statement() {
        // (case, the submitted text, the substatement type it is reported as)
        let cases: Vec<(&str, &str, &str)> = vec![
            ("a preparation", "PREPARE p FROM SELECT 1", "PREPARE"),
            (
                "a deallocation",
                "DEALLOCATE PREPARE p",
                "DEALLOCATE_PREPARE",
            ),
        ];

        for (case, sql, substatement) in cases {
            let statement = read(sql).unwrap_or_else(|| panic!("case {case:?}: {sql:?} is read"));
            let reading = statement.reading();
            let actual = (
                reading.statements,
                reading.statement_type,
                reading.substatement_type,
            );
            let expected = (Some(1), Some(STATEMENT_TYPE_UTILITY), Some(substatement));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
