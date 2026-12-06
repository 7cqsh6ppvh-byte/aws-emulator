// SPDX-License-Identifier: CC0-1.0

//! WHOSE VALUE an IDENTITY column's is, and the refusal a write that claims it is answered
//! with.
//!
//! "The clauses `ALWAYS` and `BY DEFAULT` determine how user-supplied values are handled in
//! `INSERT` and `UPDATE` commands … in an `ALWAYS` column, a user-supplied value is only
//! accepted if the `INSERT` statement specifies `OVERRIDING SYSTEM VALUE`" (`CREATE TABLE`).
//! So a column declared `GENERATED ALWAYS AS IDENTITY` takes its values from the sequence
//! attached to it and from nowhere else: an `INSERT` that carries a value for it is refused
//! with `cannot insert a non-DEFAULT value into column "<column>"`, and an `UPDATE` that
//! assigns one with `column "<column>" can only be updated to DEFAULT` — both SQLSTATE
//! `428C9` (`generated_always`). The keyword `DEFAULT` is not a user-supplied value: it asks
//! for the value the column generates, which is what the column does anyway.
//!
//! A column declared `BY DEFAULT` takes a client's value, and so does a `SERIAL` column, whose
//! notation only gives the column a default — so neither is refused anything here. WHICH
//! columns were declared ALWAYS is read off the generator the create attached to the column
//! ([`super::pg_sequences::SequenceStore::assigns_the_value_itself`]), which is where the
//! declaration is kept.
//!
//! The PostgreSQL sibling of the passes that hold a written value to what its column admits
//! ([`super::pg_type_limits`], [`super::mysql_strict_mode`]), reading the same two facts out
//! of a statement: which table it writes, and which value it writes for which column.

use ::sqlparser::ast::{Expr, Statement};
use ::sqlparser::dialect::PostgreSqlDialect;
use ::sqlparser::parser::Parser;

use super::sql_engine::{EngineError, EngineErrorKind, InstanceDatabase};
use super::wire_session::SessionFacts;
use super::EngineWire;

/// PostgreSQL's class for a write that claims a column the server generates: `generated_always`.
const GENERATED_ALWAYS: &str = "428C9";

/// The value that is NOT a user-supplied one: it asks for the value the column generates.
const DEFAULT_KEYWORD: &str = "DEFAULT";

/// Refuse `sql` where it writes a value of its own into a column of the table it writes that
/// the SERVER generates.
///
/// `Ok(())` for a statement that writes no such column, for one that writes `DEFAULT` into it,
/// and for every session that is not on the PostgreSQL wire.
pub fn refused_write(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    target: &str,
    sql: &str,
) -> Result<(), EngineError> {
    if facts.wire != EngineWire::Postgres {
        return Ok(());
    }
    let Some(mut statement) = one_statement(sql) else {
        return Ok(());
    };
    let Some(written) = super::mysql_strict_mode::written_table(&statement) else {
        return Ok(());
    };
    let inserting = matches!(statement, Statement::Insert(_));
    // The columns the ENGINE stored the table's definition with, which is what the values of a
    // statement that named no columns line up against.
    let declared = super::mysql_columns::declared(database, facts, target, &written);
    if declared.is_empty() {
        return Ok(());
    }
    super::mysql_strict_mode::written_values(&mut statement, &declared, |column, _, value| {
        if !generated_by_the_server(database, target, &written, &column.name) {
            return Ok(());
        }
        if asks_for_the_generated_value(value) {
            return Ok(());
        }
        Err(refusal(&column.name, inserting))
    })
}

/// Whether the column `column` of `table` takes its values from a generator the SERVER
/// assigns: the sequence the create attached to an identity column declared GENERATED ALWAYS.
fn generated_by_the_server(
    database: &InstanceDatabase,
    target: &str,
    table: &str,
    column: &str,
) -> bool {
    database.sequences().assigns_the_value_itself(
        target,
        &super::pg_sequences::implicit_sequence_name(table, column),
    )
}

/// Whether the value written is the keyword `DEFAULT`, which asks for the value the column
/// generates rather than supplying one.
fn asks_for_the_generated_value(value: &Expr) -> bool {
    value.to_string().trim().eq_ignore_ascii_case(DEFAULT_KEYWORD)
}

/// The refusal PostgreSQL answers a write of a generated column with: one sentence for the
/// insert that carries a value for it and one for the update that assigns it, each naming the
/// column.
fn refusal(column: &str, inserting: bool) -> EngineError {
    let message = match inserting {
        true => format!("cannot insert a non-DEFAULT value into column \"{column}\""),
        false => format!("column \"{column}\" can only be updated to DEFAULT"),
    };
    EngineError::new(EngineErrorKind::DataError, message).with_sqlstate(GENERATED_ALWAYS)
}

/// The one statement `sql` is, read in the dialect the session wrote it in, or `None` where it
/// is not one statement this parser reads.
fn one_statement(sql: &str) -> Option<Statement> {
    let mut statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).ok()?;
    (statements.len() == 1).then(|| statements.remove(0))
}
