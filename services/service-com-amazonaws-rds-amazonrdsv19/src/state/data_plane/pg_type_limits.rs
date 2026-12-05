// SPDX-License-Identifier: CC0-1.0

//! The values a PostgreSQL column admits, and the refusals a write of one it does not is
//! answered with.
//!
//! A PostgreSQL column's declared type says what the column holds and how much of it, and the
//! server refuses a value that does not fit rather than storing something else — there is no
//! mode in which it adjusts one:
//!
//! * `character varying(n)` / `character(n)` hold "at most n characters", and "if one
//!   explicitly casts a value to `character varying(n)` … an error is raised if the string is
//!   too long" — `ER` SQLSTATE `22001` (`string_data_right_truncation`), `value too long for
//!   type character varying(n)` ("Character Types");
//! * each integer type has a published range — `smallint` "-32768 to +32767", `integer`
//!   "-2147483648 to +2147483647", `bigint` the 64-bit range ("Numeric Types") — and a value
//!   outside it is SQLSTATE `22003` (`numeric_value_out_of_range`), `<type> out of range`.
//!
//! The columns come from the table's own declaration as the engine stored it, and the values
//! from the statement the client sent: only a value the statement itself CARRIES is read, since
//! what an expression or a query computes is the engine's own. It is the PostgreSQL half of the
//! pass that holds a MySQL column to what its type admits ([`super::mysql_strict_mode`]), and
//! it shares that pass's reading of which value a statement writes for which column.

use ::sqlparser::ast::{Expr, Statement, Value as SqlValue};
use ::sqlparser::dialect::PostgreSqlDialect;
use ::sqlparser::parser::Parser;

use super::mysql_columns::DeclaredColumn;
use super::sql_engine::{EngineError, EngineErrorKind, InstanceDatabase};
use super::wire_session::SessionFacts;
use super::EngineWire;

/// Refuse `sql` where a column of the table it writes does not admit a value it carries.
///
/// `Ok(())` for a statement every value of which fits, for one that writes no value this
/// server reads, and for every session that is not on the PostgreSQL wire.
pub fn refused_value(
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
    // The columns the ENGINE stored the table's definition with, which is where a declared
    // length or width is read back from whichever wire created the table.
    let declared = super::mysql_columns::declared(database, facts, target, &written);
    if declared.is_empty() {
        return Ok(());
    }
    super::mysql_strict_mode::written_values(&mut statement, &declared, |column, _, value| {
        match does_not_fit(value, column) {
            Some(fault) => Err(fault.refusal()),
            None => Ok(()),
        }
    })
}

/// The one statement `sql` is, read in the dialect the session wrote it in, or `None` where it
/// is not one statement this parser reads.
fn one_statement(sql: &str) -> Option<Statement> {
    let mut statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).ok()?;
    (statements.len() == 1).then(|| statements.remove(0))
}

/// What a declared type admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admits {
    /// At most this many CHARACTERS, which is the length a character type's declaration
    /// carries; `padded` is whether the type pads a shorter value, which is what separates
    /// `character(n)` from `character varying(n)` and what the refusal names.
    Characters { length: usize, padded: bool },
    /// A whole number in this range, under the name PostgreSQL publishes the type as.
    WholeNumbers {
        least: i128,
        greatest: i128,
        named: &'static str,
    },
}

/// The character types whose declaration carries a length in characters, with whether the type
/// pads a shorter value: `character varying(n)` does not, `character(n)` does.
///
/// Source: "Character Types" — `character varying(n)`/`varchar(n)` is "variable-length with
/// limit" and `character(n)`/`char(n)` "fixed-length, blank-padded". The byte-string type
/// (`bytea`) is deliberately absent: it carries no declared length at all.
const SIZED_CHARACTER_TYPES: [(&str, bool); 4] = [
    ("varchar", false),
    ("character varying", false),
    ("char", true),
    ("character", true),
];

/// The range each PostgreSQL integer type admits, with the name the type is published under.
///
/// Source: the "Numeric Types" table, which publishes each type's range and its aliases
/// (`int2`, `int4`, `int8` for the three; `int` for `integer`).
const INTEGER_RANGES: [(&str, i128, i128, &str); 7] = [
    // (declared name, least, greatest, published name)
    ("smallint", -32_768, 32_767, "smallint"),
    ("int2", -32_768, 32_767, "smallint"),
    ("integer", -2_147_483_648, 2_147_483_647, "integer"),
    ("int", -2_147_483_648, 2_147_483_647, "integer"),
    ("int4", -2_147_483_648, 2_147_483_647, "integer"),
    (
        "bigint",
        -9_223_372_036_854_775_808,
        9_223_372_036_854_775_807,
        "bigint",
    ),
    (
        "int8",
        -9_223_372_036_854_775_808,
        9_223_372_036_854_775_807,
        "bigint",
    ),
];

/// What the declared type `declared` admits, or `None` for a type this server holds a value to
/// no bound of its own for.
fn admits(declared: &str) -> Option<Admits> {
    let lowered = declared.trim().to_ascii_lowercase();
    let base = lowered
        .split('(')
        .next()
        .unwrap_or(&lowered)
        .trim()
        .to_string();
    if let Some((_, padded)) = SIZED_CHARACTER_TYPES
        .iter()
        .find(|(named, _)| *named == base)
    {
        // The length the declaration carries, which is the only bound such a column has; a
        // declaration that carries none bounds nothing ("if the length specifier is omitted …
        // the type accepts strings of any size").
        return lowered
            .split_once('(')
            .and_then(|(_, rest)| rest.split(')').next())
            .and_then(|length| length.trim().parse::<usize>().ok())
            .map(|length| Admits::Characters {
                length,
                padded: *padded,
            });
    }
    INTEGER_RANGES
        .iter()
        .find(|(named, ..)| *named == base)
        .map(|(_, least, greatest, named)| Admits::WholeNumbers {
            least: *least,
            greatest: *greatest,
            named,
        })
}

/// HOW a value does not fit the column it was written for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DoesNotFit {
    /// Longer than the column's declared length.
    TooLong { length: usize, padded: bool },
    /// Outside the declared type's range.
    OutOfRange { named: &'static str },
}

impl DoesNotFit {
    /// The refusal the statement is answered with, in PostgreSQL's own words for the condition
    /// and under the SQLSTATE a client branches on.
    ///
    /// Neither sentence names the column: PostgreSQL words both of these conditions by the
    /// TYPE whose bound the value broke.
    fn refusal(&self) -> EngineError {
        match self {
            Self::TooLong { length, padded } => {
                let named = match padded {
                    true => "character",
                    false => "character varying",
                };
                EngineError::new(
                    EngineErrorKind::DataError,
                    format!("value too long for type {named}({length})"),
                )
                // `string_data_right_truncation`.
                .with_sqlstate("22001")
                // `ER_DATA_TOO_LONG`, for the MySQL wire's own rendering of the same class.
                .with_mysql_error(1406, "22001")
            }
            Self::OutOfRange { named } => EngineError::new(
                EngineErrorKind::NumericValueOutOfRange,
                format!("{named} out of range"),
            )
            // `numeric_value_out_of_range`.
            .with_sqlstate("22003")
            .with_mysql_error(1264, "22003"),
        }
    }
}

/// How the value written for `column` does not fit it, or `None` where the column admits it.
fn does_not_fit(value: &Expr, column: &DeclaredColumn) -> Option<DoesNotFit> {
    let written = written_value(value)?;
    match admits(&column.declared_type)? {
        Admits::Characters { length, padded } => (written.chars().count() > length)
            .then_some(DoesNotFit::TooLong { length, padded }),
        Admits::WholeNumbers {
            least,
            greatest,
            named,
        } => {
            let number = written.trim().parse::<i128>().ok()?;
            (number < least || number > greatest).then_some(DoesNotFit::OutOfRange { named })
        }
    }
}

/// The value the statement itself carries for a column, as its text, or `None` for one the
/// statement does not carry — `NULL`, a placeholder, and anything an expression or a query
/// computes, which is the engine's own to produce.
fn written_value(value: &Expr) -> Option<String> {
    match value {
        Expr::Value(value) => match &value.value {
            SqlValue::Number(number, _) => Some(number.clone()),
            SqlValue::SingleQuotedString(text)
            | SqlValue::DoubleQuotedString(text)
            | SqlValue::EscapedStringLiteral(text) => Some(text.clone()),
            _ => None,
        },
        // A negative number is the operator applied to the number it is written with.
        Expr::UnaryOp { op, expr } => Some(format!("{op}{}", written_value(expr)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One column, as its declaration wrote it.
    fn column(declared_type: &str) -> DeclaredColumn {
        DeclaredColumn {
            name: "s".to_string(),
            declared_type: declared_type.to_string(),
            primary_key: false,
            position: 0,
        }
    }

    /// The one value an `INSERT` writes, as the parser reads it.
    fn value(written: &str) -> Expr {
        let sql = format!("INSERT INTO t (s) VALUES ({written})");
        let Some(Statement::Insert(insert)) = one_statement(&sql) else {
            panic!("{sql:?} must read as an insert");
        };
        let ::sqlparser::ast::SetExpr::Values(values) = insert
            .source
            .expect("the insert carries its values")
            .body
            .as_ref()
            .clone()
        else {
            panic!("the insert carries a values list");
        };
        values
            .rows
            .first()
            .and_then(|row| row.first())
            .expect("the row carries its one value")
            .clone()
    }

    /// One row of the refusal table: the case, the declared type, the value the statement
    /// wrote, and the refusal as `(sqlstate, message)`.
    type RefusalRow<'a> = (&'a str, &'a str, &'a str, Option<(&'a str, &'a str)>);

    /// RULE: a write of a value its column's declared type does not admit is refused, in
    /// PostgreSQL's words for that condition and under its own SQLSTATE; a value the type
    /// admits is not.
    ///
    /// The rows span what the rule generalises over: which type it is (each character type and
    /// each integer type, under both of their published names), which side of the bound the
    /// value is on, each PUBLISHED bound and one step past it, and the types that bound
    /// nothing.
    #[test]
    fn a_value_its_type_does_not_admit_is_refused_in_postgresqls_own_words() {
        // (case, declared type, written value, refusal as (sqlstate, message))
        let rows: &[RefusalRow<'_>] = &[
            (
                "a string longer than a varchar",
                "varchar(3)",
                "'abcd'",
                Some(("22001", "value too long for type character varying(3)")),
            ),
            (
                "the same under the type's published name",
                "character varying(3)",
                "'abcd'",
                Some(("22001", "value too long for type character varying(3)")),
            ),
            ("a string of exactly the length", "varchar(3)", "'abc'", None),
            ("a shorter string", "varchar(3)", "'a'", None),
            (
                "a string longer than a blank-padded character column",
                "char(2)",
                "'abc'",
                Some(("22001", "value too long for type character(2)")),
            ),
            (
                "a multi-byte string inside the length, which is counted in characters",
                "varchar(3)",
                "'äöü'",
                None,
            ),
            (
                "a number past the top of smallint",
                "smallint",
                "32768",
                Some(("22003", "smallint out of range")),
            ),
            ("the top of smallint", "smallint", "32767", None),
            ("the bottom of smallint", "smallint", "-32768", None),
            (
                "a number past the bottom of smallint",
                "smallint",
                "-32769",
                Some(("22003", "smallint out of range")),
            ),
            (
                "the same under the type's alias",
                "int2",
                "40000",
                Some(("22003", "smallint out of range")),
            ),
            (
                "a number past the top of integer",
                "integer",
                "2147483648",
                Some(("22003", "integer out of range")),
            ),
            ("the top of integer", "int4", "2147483647", None),
            (
                "a number past the top of bigint",
                "bigint",
                "9223372036854775808",
                Some(("22003", "bigint out of range")),
            ),
            ("the top of bigint", "int8", "9223372036854775807", None),
            ("a text column, which carries no length", "text", "'anything at all'", None),
            ("a type this holds to no bound", "uuid", "'not a uuid'", None),
        ];
        for (case, declared_type, written, expected) in rows {
            let column = column(declared_type);
            let refusal = does_not_fit(&value(written), &column).map(|fault| fault.refusal());
            let actual = refusal.as_ref().map(|refusal| {
                (
                    refusal.sqlstate.as_deref().unwrap_or_default().to_string(),
                    refusal.message.clone(),
                )
            });
            let actual = actual
                .as_ref()
                .map(|(sqlstate, message)| (sqlstate.as_str(), message.as_str()));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: only a value the statement itself carries is read — what an expression, a
    /// placeholder or a query computes is the engine's own, and this adds no bound to it.
    #[test]
    fn only_a_value_the_statement_carries_is_read() {
        for (case, written) in [
            ("a placeholder", "$1"),
            ("an expression", "repeat('a', 100)"),
            ("NULL", "NULL"),
        ] {
            let column = column("varchar(3)");
            let condition = does_not_fit(&value(written), &column);
            assert!(
                condition.is_none(),
                "case {case:?}: expected no condition, got {condition:?}"
            );
        }
    }
}
