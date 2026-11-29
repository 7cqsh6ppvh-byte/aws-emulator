// SPDX-License-Identifier: CC0-1.0

//! What a column declared with an EXACT type HOLDS: the digits the client wrote, and not the
//! nearest binary floating-point number to them.
//!
//! Both engines have types whose values are exact rather than approximate. `numeric(p, s)`
//! (spelled `decimal` too, and `fixed` on MySQL) is "especially recommended for storing
//! monetary amounts and other quantities where exactness is required", and a value that fits
//! the declared precision and scale is stored and returned digit for digit; MySQL's `BIGINT
//! UNSIGNED` is a whole number up to 18446744073709551615, which is larger than any signed
//! 64-bit integer. The embedded engine (SQLite) has neither type: a column it was handed such
//! a declaration for carries NUMERIC or INTEGER affinity, so a value it cannot hold as a
//! 64-bit integer it converts to a double — losing every digit past the 53 bits of a double's
//! mantissa, with no error anywhere.
//!
//! So the digits are carried THROUGH the engine instead, in two halves:
//!
//! * on the way IN, the value a statement writes for such a column is passed through
//!   [`EXACT_STORAGE_FUNCTION`] ([`held_exactly`] puts it in the statement's place): the
//!   function answers with the value the engine can hold exactly where there is one — a 64-bit
//!   integer, or a double whose own digits are the value's — and otherwise with the value's
//!   DIGITS as a byte string, which is the one storage class the engine's affinity rules leave
//!   untouched. A value that no longer fits the declared precision is REFUSED there, as
//!   PostgreSQL's `numeric field overflow`, rather than silently rounded;
//! * on the way OUT, a value of such a column is reported as the number it is
//!   ([`as_the_column_holds_it`]), whichever of those classes the engine answered with — so a
//!   client reading the column back gets the digits it wrote, and the storage class is an
//!   implementation detail of this engine rather than something a wire reports.
//!
//! The byte string a value of more digits is held as carries exactly the ASCII of the number's
//! own decimal text (`-12345678901234567890.0001`), which is the convention the OTHER surface
//! of a DB cluster's storage reads such a value under too
//! (`service-com-amazonaws-rdsdata-rdsdataservice`, the RDS Data API's engine): the two
//! surfaces open connections onto ONE backing
//! ([`::service_common::cluster_sql_volumes`]), so a row one of them wrote is a row the other
//! has to report the same number for.
//!
//! WHAT IS TRADED, stated rather than hidden. A value the engine still holds as one of its own
//! numbers — which is every value either class carries exactly, and so every ordinary one —
//! compares, sorts and computes there as it always did. A value held as its DIGITS is a byte
//! string to the engine, and the embedded engine orders a byte string after every number and
//! reads one as zero in arithmetic: so a PREDICATE or an `ORDER BY` over such a value is the
//! engine's answer and not the decimal's. What is not traded is the number itself — the value
//! read back carries every digit it was written with — and the AGGREGATES over an exact-decimal
//! column, which are folded on the digits by `super::pg_numeric` (its `EXACT_AGGREGATES`, which
//! read a value exactly as this module writes it) rather than added up as doubles. Holding the
//! value as a number the engine can order instead would mean holding fewer of its digits, which
//! is the defect this module exists to end.

use bigdecimal::{BigDecimal, RoundingMode};
use rusqlite::functions::FunctionFlags;
use rusqlite::types::{Value, ValueRef};
use rusqlite::Connection;
use sqlparser::ast::{Expr, Value as SqlValue};
use sqlparser::dialect::GenericDialect;

use super::pg_numeric::{
    decimal_of, digits_before_the_point, within_the_bound, ReadDecimal, MAX_PRECISION, MAX_SCALE,
};
use super::sql_engine::{EngineError, EngineErrorKind, InstanceDatabase};
use super::wire_session::SessionFacts;

/// The engine function every value written for a column of an exact type goes through; see
/// this module's own notes.
///
/// It takes the value and the column's DECLARED TYPE as the table declares it, so one function
/// serves every exact declaration and the rule lives in one place.
pub const EXACT_STORAGE_FUNCTION: &str = "exact_column_value";

/// Whether `function` is the one this module registers, which is what the engine's own
/// function allow-list admits (`super::sql_engine`).
#[must_use]
pub fn is_engine_function(function: &str) -> bool {
    function.eq_ignore_ascii_case(EXACT_STORAGE_FUNCTION)
}

/// The most values of one statement this pass wraps. A statement that writes more rows than
/// this is handed to the engine as it stood: the pass re-renders the statement it changed, so
/// this is what bounds its work rather than the number of values a client can write.
const MAX_WRAPPED_VALUES: usize = 1_024;

/// How many BYTES of statement this pass rewrites, as [`super::pg_numeric`] bounds its own.
const MAX_REWRITTEN_BYTES: usize = 64 * 1024;

/// The maximum of MySQL's `BIGINT UNSIGNED`: "0 to 18446744073709551615" (Reference Manual,
/// "Integer Types (Exact Value)").
const UNSIGNED_BIGINT_MAXIMUM: u64 = u64::MAX;

/// A column type whose values this engine cannot hold exactly on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExactType {
    /// An exact decimal: the precision and scale its declaration carries, where it carries
    /// them. A bare `numeric` "describes a type with arbitrary precision" and holds each value
    /// at the scale that value has, so it declares neither.
    Decimal {
        precision: Option<i64>,
        scale: Option<i64>,
    },
    /// A whole number from 0 to [`UNSIGNED_BIGINT_MAXIMUM`], which is MySQL's `BIGINT
    /// UNSIGNED`: exact, and wider than the engine's own signed 64-bit integer.
    UnsignedBigint,
}

/// The names both engines declare the exact-decimal type under: PostgreSQL's `numeric` and
/// `decimal` (and the standard's `dec`), and MySQL's `decimal`, `numeric` and `fixed`.
const EXACT_DECIMAL_TYPES: [&str; 4] = ["numeric", "decimal", "dec", "fixed"];

/// Which exact type `declared` is, or `None` for every other declaration — whose values the
/// engine's own storage classes hold as well as the type asks.
#[must_use]
pub fn exact_type_of(declared: &str) -> Option<ExactType> {
    let lowered = declared.trim().to_ascii_lowercase();
    let (named, arguments) = match lowered.split_once('(') {
        Some((named, rest)) => (named, rest.split(')').next().unwrap_or_default()),
        None => (lowered.as_str(), ""),
    };
    // A MySQL declaration carries its attributes after the type (`bigint unsigned zerofill`),
    // so the type itself is the first word and `unsigned` is read off the whole declaration.
    let base = named.split_whitespace().next().unwrap_or_default();
    let unsigned = lowered.split_whitespace().any(|word| word == "unsigned");
    if base == "bigint" || base == "int8" {
        return unsigned.then_some(ExactType::UnsignedBigint);
    }
    if !EXACT_DECIMAL_TYPES.contains(&base) {
        return None;
    }
    let mut written = arguments
        .split(',')
        .map(str::trim)
        .filter(|written| !written.is_empty())
        .map(|written| written.parse::<i64>());
    let (precision, scale) = match (written.next(), written.next(), written.next()) {
        // `numeric` — arbitrary precision, every value at its own scale.
        (None, _, _) => (None, None),
        // `numeric(p)` — "a scale of 0", which both engines read a bare precision as.
        (Some(Ok(precision)), None, None) => (Some(precision), Some(0)),
        (Some(Ok(precision)), Some(Ok(scale)), None) => (Some(precision), Some(scale)),
        // A declaration this does not read is left to the engine.
        _ => return None,
    };
    // A declaration outside the range the engines publish for one is not a width this
    // endpoint builds values to: the engine answers for such a declaration itself.
    if precision.is_some_and(|precision| !(1..=MAX_PRECISION).contains(&precision))
        || scale.is_some_and(|scale| !(-MAX_SCALE..=MAX_SCALE).contains(&scale))
    {
        return None;
    }
    Some(ExactType::Decimal { precision, scale })
}

/// Register [`EXACT_STORAGE_FUNCTION`] on `conn`, so a statement [`held_exactly`] has put it
/// in is planned and run by the engine like any other.
pub fn register_exact_storage_function(conn: &Connection) -> Result<(), EngineError> {
    conn.create_scalar_function(
        EXACT_STORAGE_FUNCTION,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let declared = context.get::<String>(1).unwrap_or_default();
            stored_value(&declared, context.get_raw(0))
        },
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// The value the engine is to HOLD for a column declared `declared`, given the value the
/// statement wrote for it.
///
/// A value the engine's own classes carry exactly is answered as that class, so the stored
/// value still compares, sorts and computes as a number; one they cannot is answered as the
/// DIGITS it has. A value that is no number at all, and a declaration that is not an exact
/// type, are answered exactly as they came — the engine's own reading of such a value is what
/// the client is served.
fn stored_value(declared: &str, value: ValueRef<'_>) -> rusqlite::Result<Value> {
    let as_it_came = || Ok(as_it_stands(value));
    let Some(exact) = exact_type_of(declared) else {
        return as_it_came();
    };
    // ONE reading of a stored value as a number, shared with the exact-decimal arithmetic
    // (`super::pg_numeric::decimal_of`), bounds and all: a value that is no number is left to
    // the engine, and one longer than this endpoint serves is refused there.
    let number = match decimal_of(value)? {
        ReadDecimal::Null => return Ok(Value::Null),
        ReadDecimal::NotANumber(_) => return as_it_came(),
        ReadDecimal::Number(number) => number,
    };
    match exact {
        ExactType::Decimal { precision, scale } => {
            // "The value will be rounded to the specified number of fractional digits" — so a
            // declared scale is what the column holds the value at — and a value whose whole
            // part no longer fits the precision is out of the column's range.
            let held = match scale {
                Some(scale) => number.with_scale_round(scale, RoundingMode::HalfUp),
                None => number,
            };
            // The rescaling can only have made the value longer, so it is bounded again
            // before anything renders it.
            within_the_bound(&held)?;
            if let (Some(precision), Some(scale)) = (precision, scale) {
                if digits_before_the_point(&held) > precision - scale {
                    return Err(rusqlite::Error::UserFunctionError(
                        super::sql_engine::NUMERIC_FIELD_OVERFLOW.into(),
                    ));
                }
            }
            Ok(as_the_engine_can_hold_it(&held))
        }
        ExactType::UnsignedBigint => {
            // A fractional value written for an integer column is the whole number it rounds
            // to, and one outside the published range of the type is out of the column's
            // range: the engine's own refusal for a number a column cannot hold. A MySQL
            // server words that one for the column and the row
            // (`super::mysql_strict_mode`), which reads the value the statement itself
            // carries before it reaches the engine.
            let out_of_range = || {
                rusqlite::Error::UserFunctionError(
                    super::sql_engine::NUMERIC_FIELD_OVERFLOW.into(),
                )
            };
            let whole = whole_number_text(&number)
                .parse::<u128>()
                .map_err(|_| out_of_range())?;
            if whole > u128::from(UNSIGNED_BIGINT_MAXIMUM) {
                return Err(out_of_range());
            }
            Ok(match i64::try_from(whole) {
                // Inside the signed range the engine's own integers cover.
                Ok(signed) => Value::Integer(signed),
                Err(_) => Value::Blob(whole.to_string().into_bytes()),
            })
        }
    }
}

/// `number` as the engine is to hold it: its own integer where the value is a whole number
/// that class carries, its own double where the digits of that double ARE the value's, and the
/// value's DIGITS as a byte string otherwise.
///
/// The first two keep an ordinary value a value the engine can compare, sort and compute with;
/// the third is the only class SQLite's affinity rules never convert, which is what lets the
/// digits survive a column the engine gave NUMERIC or INTEGER affinity.
fn as_the_engine_can_hold_it(number: &BigDecimal) -> Value {
    let digits = number.to_plain_string();
    let whole = number.with_scale_round(0, RoundingMode::HalfUp);
    if whole == *number {
        if let Ok(whole) = whole.to_plain_string().parse::<i64>() {
            return Value::Integer(whole);
        }
    } else if let Ok(approximation) = digits.parse::<f64>() {
        // The engine renders a double as the shortest digits that denote it, which is what a
        // value of this column is then read back as ([`as_the_column_holds_it`]): the double
        // holds the value exactly only where those digits are the value's own.
        if approximation.is_finite()
            && approximation
                .to_string()
                .parse::<BigDecimal>()
                .is_ok_and(|held| held == *number)
        {
            return Value::Real(approximation);
        }
    }
    Value::Blob(digits.into_bytes())
}

/// The value a column declared `declared` holds, as the TEXT of the number it is, or `None`
/// where the column is not of an exact type or the value is not one of its numbers.
///
/// This is the read half of this module: the engine answers with whichever class
/// [`stored_value`] gave it, and the column is reported as ONE number either way — at the
/// scale the declaration carries, because "a column declared `numeric(p, s)`" holds exactly
/// `s` fractional digits and both engines render every one of them.
#[must_use]
pub fn as_the_column_holds_it(declared: &str, value: ValueRef<'_>) -> Option<String> {
    let exact = exact_type_of(declared)?;
    if let ExactType::Decimal {
        scale: Some(scale), ..
    } = exact
    {
        // ONE rendering of a value at a declared scale, for every path that needs one
        // (`super::pg_numeric::at_the_scale`).
        return super::pg_numeric::at_the_scale(value, scale);
    }
    // Every other exact declaration carries no scale to put back, so what is read here is the
    // value this module WROTE as digits ([`as_the_engine_can_hold_it`]) and nothing else: a
    // value the engine holds in one of its own number classes is already the number it is, and
    // is answered with exactly as it was.
    let ValueRef::Blob(bytes) = value else {
        return None;
    };
    let number = match decimal_of(ValueRef::Blob(bytes)).ok()? {
        ReadDecimal::Number(number) => number,
        ReadDecimal::Null | ReadDecimal::NotANumber(_) => return None,
    };
    Some(match exact {
        // A bare `numeric` carries whatever scale the value itself has, and a whole number of
        // an unsigned integer column is the integer it is.
        ExactType::Decimal { .. } => number.to_plain_string(),
        ExactType::UnsignedBigint => whole_number_text(&number),
    })
}

/// The whole number `number` rounds to, as its digits: a fractional value written for an
/// integer column is the integer nearest it, which is what MySQL rounds one to.
fn whole_number_text(number: &BigDecimal) -> String {
    number
        .with_scale_round(0, RoundingMode::HalfUp)
        .to_plain_string()
}

/// One stored value as it stands, for a column this module holds to no rule of its own.
fn as_it_stands(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => Value::Integer(number),
        ValueRef::Real(number) => Value::Real(number),
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

/// The statement `sql` with every value it writes for a column of an EXACT type passed
/// through [`EXACT_STORAGE_FUNCTION`], or `None` for a statement that writes none — which is
/// handed to the engine exactly as it stood.
///
/// The statements read are the ones that write a value of a NAMED column as the client wrote
/// it: `INSERT` (and the `REPLACE` that is one) and `UPDATE`. A value a QUERY or an expression
/// produces is wrapped too where the statement writes it directly, so a parameter a client
/// bound and a literal it wrote are held to the same rule; what a sub-select computes is left
/// to the engine.
///
/// A literal is handed to the function as its own DIGITS rather than as the number it is
/// written as: the engine reads a numeric literal into one of its own value classes while it
/// parses the statement, so a literal of more digits than a double carries would already have
/// been rounded by the time the function ran.
#[must_use]
pub fn held_exactly(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    target: &str,
    sql: &str,
) -> Option<String> {
    if sql.len() > MAX_REWRITTEN_BYTES || !writes_values(sql) {
        return None;
    }
    let mut statement = one_statement(sql)?;
    let written = super::mysql_strict_mode::written_table(&statement)?;
    let declared = super::mysql_columns::declared(database, facts, target, &written);
    if !declared
        .iter()
        .any(|column| exact_type_of(&column.declared_type).is_some())
    {
        return None;
    }
    let mut wrapped = 0usize;
    super::mysql_strict_mode::written_values(&mut statement, &declared, |column, _, value| {
        if wrapped >= MAX_WRAPPED_VALUES || exact_type_of(&column.declared_type).is_none() {
            return Ok(());
        }
        if let Some(call) = passed_through(value, &column.declared_type) {
            *value = call;
            wrapped += 1;
        }
        Ok(())
    })
    .ok()?;
    (wrapped > 0).then(|| statement.to_string())
}

/// Whether `sql` is one of the statements that write a value for a named column, read off its
/// leading word so a statement that writes none is never parsed at all.
fn writes_values(sql: &str) -> bool {
    let leading = sql
        .trim_start()
        .split(|character: char| character.is_whitespace() || character == '(')
        .next()
        .unwrap_or_default();
    ["insert", "replace", "update"]
        .iter()
        .any(|verb| leading.eq_ignore_ascii_case(verb))
}

/// The one statement `sql` is, read in the dialect the statement reaching the engine is
/// rendered in (`super::dialect`), or `None` where it is not one statement this parser reads.
fn one_statement(sql: &str) -> Option<sqlparser::ast::Statement> {
    let mut statements = sqlparser::parser::Parser::parse_sql(&GenericDialect {}, sql).ok()?;
    (statements.len() == 1).then(|| statements.remove(0))
}

/// `value` passed through [`EXACT_STORAGE_FUNCTION`] for a column declared `declared`, or
/// `None` for a value this leaves exactly as it stood — SQL NULL, a `DEFAULT`, and a value
/// already passed through the function.
fn passed_through(value: &Expr, declared: &str) -> Option<Expr> {
    let argument = match value {
        Expr::Value(written) => match &written.value {
            // The digits the literal is written with, handed over as text: see [`held_exactly`].
            SqlValue::Number(number, _) => quoted(number),
            SqlValue::SingleQuotedString(text)
            | SqlValue::DoubleQuotedString(text)
            | SqlValue::EscapedStringLiteral(text) => quoted(text),
            // A parameter the client bound, which stays where it is so the statement's
            // parameters keep their order.
            SqlValue::Placeholder(_) => written.value.to_string(),
            _ => return None,
        },
        // A negative number is the operator applied to the number it is written with.
        Expr::UnaryOp {
            op: sqlparser::ast::UnaryOperator::Minus,
            expr,
        } => match expr.as_ref() {
            Expr::Value(written) => match &written.value {
                SqlValue::Number(number, _) => quoted(&format!("-{number}")),
                _ => return None,
            },
            _ => return None,
        },
        Expr::Function(function)
            if is_engine_function(&function.name.to_string()) =>
        {
            return None
        }
        _ => return None,
    };
    super::pg_numeric::call(EXACT_STORAGE_FUNCTION, &[argument, quoted(declared)])
}

/// The CALL that holds a value written for a column declared `declared` to the digits that
/// declaration gives it, as the SQL text of it: `argument` is the value as the statement writes
/// it — a literal, or a placeholder a client's value is bound to.
///
/// `None` for a declaration that is not an exact type, whose values the engine's own storage
/// classes hold as well as the type asks.
#[must_use]
pub fn storage_call(argument: &str, declared: &str) -> Option<String> {
    exact_type_of(declared)?;
    Some(format!(
        "{EXACT_STORAGE_FUNCTION}({argument}, {})",
        quoted(declared)
    ))
}

/// One value as a SQL string literal, with the quote a value of its own may carry doubled —
/// which is how both engines and the embedded one escape one.
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the exact types are the exact-decimal declarations of both engines, with the
    /// precision and scale each carries, and MySQL's unsigned 64-bit integer; every other
    /// declaration is the engine's own to hold.
    #[test]
    fn the_exact_types_are_the_declarations_whose_values_the_engine_cannot_hold() {
        let decimal = |precision: Option<i64>, scale: Option<i64>| {
            Some(ExactType::Decimal { precision, scale })
        };
        let rows: &[(&str, &str, Option<ExactType>)] = &[
            // (case, the declared type, which exact type it is)
            ("a numeric with a scale", "numeric(20,5)", decimal(Some(20), Some(5))),
            ("a decimal with a scale", "DECIMAL(38, 9)", decimal(Some(38), Some(9))),
            ("the standard's spelling", "dec(10,2)", decimal(Some(10), Some(2))),
            ("MySQL's own spelling", "fixed(6,3)", decimal(Some(6), Some(3))),
            ("a bare precision", "decimal(10)", decimal(Some(10), Some(0))),
            ("a bare numeric", "numeric", decimal(None, None)),
            ("an unsigned decimal", "decimal(6,2) unsigned", decimal(Some(6), Some(2))),
            ("an unsigned bigint", "bigint unsigned", Some(ExactType::UnsignedBigint)),
            ("an unsigned bigint with a width", "BIGINT(20) UNSIGNED", Some(ExactType::UnsignedBigint)),
            ("a zerofilled unsigned bigint", "bigint unsigned zerofill", Some(ExactType::UnsignedBigint)),
            ("a signed bigint", "bigint", None),
            ("a signed integer", "int", None),
            ("an unsigned int", "int unsigned", None),
            ("a double", "double precision", None),
            ("text", "text", None),
            ("a precision past what the engines publish", "numeric(1001,2)", None),
            ("a declaration that is no number", "numeric(x,y)", None),
        ];
        for (case, declared, expected) in rows {
            let actual = exact_type_of(declared);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a value written for a column of an exact type is HELD as the number it is — as
    /// one of the engine's own classes where that class carries every digit, and as the
    /// value's digits where none does.
    #[test]
    fn a_value_of_an_exact_column_is_held_with_every_digit_it_has() {
        let rows: &[(&str, &str, &str, Value)] = &[
            // (case, the declared type, the value written, what the engine holds)
            (
                "a whole number inside the engine's integers",
                "numeric(20,5)",
                "42",
                Value::Integer(42),
            ),
            (
                "a value a double carries exactly",
                "numeric(20,5)",
                "-0.00001",
                Value::Real(-0.00001),
            ),
            (
                "a value past a double's mantissa",
                "numeric(20,5)",
                "123456789012345.12345",
                Value::Blob(b"123456789012345.12345".to_vec()),
            ),
            (
                "a 38-digit value",
                "decimal(38,9)",
                "12345678901234567890123456789.123456789",
                Value::Blob(b"12345678901234567890123456789.123456789".to_vec()),
            ),
            (
                "a negative value past the mantissa",
                "decimal(38,9)",
                "-12345678901234567890123456789.123456789",
                Value::Blob(b"-12345678901234567890123456789.123456789".to_vec()),
            ),
            (
                "a value rounded to the declared scale",
                "decimal(10,2)",
                "1.005",
                Value::Real(1.01),
            ),
            (
                "the unsigned 64-bit maximum",
                "bigint unsigned",
                "18446744073709551615",
                Value::Blob(b"18446744073709551615".to_vec()),
            ),
            (
                "an unsigned value inside the signed range",
                "bigint unsigned",
                "9007199254740993",
                Value::Integer(9_007_199_254_740_993),
            ),
            (
                "a bare numeric keeps the digits it was written with",
                "numeric",
                "0.12345678901234567890123",
                Value::Blob(b"0.12345678901234567890123".to_vec()),
            ),
            (
                "a value that is no number at all",
                "numeric(20,5)",
                "not a number",
                Value::Text("not a number".to_string()),
            ),
        ];
        for (case, declared, written, expected) in rows {
            let held = stored_value(declared, ValueRef::Text(written.as_bytes()))
                .unwrap_or_else(|error| panic!("case {case:?}: the engine refused it: {error}"));
            assert_eq!(
                held, *expected,
                "case {case:?}: expected {expected:?}, got {held:?}"
            );
        }
    }

    /// RULE: a value held for a column of an exact type is reported as the number it is, at the
    /// scale the declaration carries; a value in one of the engine's own number classes under a
    /// declaration that carries no scale is the engine's own answer.
    #[test]
    fn an_exact_column_is_reported_as_the_number_it_holds() {
        let rows: &[(&str, &str, Value, Option<&str>)] = &[
            // (case, the declared type, what the engine holds, the number reported)
            (
                "the digits of a value past the mantissa",
                "numeric(20,5)",
                Value::Blob(b"123456789012345.12345".to_vec()),
                Some("123456789012345.12345"),
            ),
            (
                "a double at the declared scale",
                "numeric(20,5)",
                Value::Real(-0.00001),
                Some("-0.00001"),
            ),
            (
                "an integer at the declared scale",
                "numeric(20,5)",
                Value::Integer(42),
                Some("42.00000"),
            ),
            (
                "the 38-digit decimal",
                "decimal(38,9)",
                Value::Blob(b"12345678901234567890123456789.123456789".to_vec()),
                Some("12345678901234567890123456789.123456789"),
            ),
            (
                "the unsigned 64-bit maximum",
                "bigint unsigned",
                Value::Blob(b"18446744073709551615".to_vec()),
                Some("18446744073709551615"),
            ),
            (
                "an unsigned value the engine holds as an integer",
                "bigint unsigned",
                Value::Integer(7),
                None,
            ),
            (
                "a bare numeric keeps its own scale",
                "numeric",
                Value::Blob(b"0.12345678901234567890123".to_vec()),
                Some("0.12345678901234567890123"),
            ),
            ("a NULL", "numeric(20,5)", Value::Null, None),
            (
                "a column of no exact type",
                "double precision",
                Value::Real(0.5),
                None,
            ),
            (
                "a value that is no number",
                "numeric(20,5)",
                Value::Text("not a number".to_string()),
                None,
            ),
        ];
        for (case, declared, held, expected) in rows {
            let reported = match held {
                Value::Null => as_the_column_holds_it(declared, ValueRef::Null),
                Value::Integer(number) => {
                    as_the_column_holds_it(declared, ValueRef::Integer(*number))
                }
                Value::Real(number) => as_the_column_holds_it(declared, ValueRef::Real(*number)),
                Value::Text(text) => {
                    as_the_column_holds_it(declared, ValueRef::Text(text.as_bytes()))
                }
                Value::Blob(bytes) => as_the_column_holds_it(declared, ValueRef::Blob(bytes)),
            };
            assert_eq!(
                reported.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }

    /// RULE: a value that no longer fits the declared precision is REFUSED rather than stored
    /// rounded, and so is a whole number outside the published range of an unsigned 64-bit
    /// integer.
    #[test]
    fn a_value_the_declaration_cannot_hold_is_refused() {
        let rows: &[(&str, &str, &str)] = &[
            // (case, the declared type, the value written)
            ("past the precision", "decimal(5,2)", "1234.5"),
            ("past the precision after rounding", "decimal(3,1)", "99.95"),
            ("past the unsigned maximum", "bigint unsigned", "18446744073709551616"),
            ("below zero", "bigint unsigned", "-1"),
        ];
        for (case, declared, written) in rows {
            let held = stored_value(declared, ValueRef::Text(written.as_bytes()));
            assert!(
                held.is_err(),
                "case {case:?}: expected a refusal, got {held:?}"
            );
        }
    }

    /// RULE: every value a statement writes for a column of an exact type is passed through
    /// the storage function — a literal as its own digits, a bound parameter where it stands —
    /// and a statement that writes none is left exactly as it stood.
    #[test]
    fn the_values_written_for_an_exact_column_are_passed_through_the_function() {
        use super::super::mysql_columns::DeclaredColumn;
        let column = |name: &str, declared_type: &str, position: usize| DeclaredColumn {
            name: name.to_string(),
            declared_type: declared_type.to_string(),
            primary_key: false,
            position,
        };
        let declared = vec![
            column("id", "int", 0),
            column("dec", "numeric(20,5)", 1),
            column("note", "text", 2),
        ];
        let rows: &[(&str, &str, Option<&str>)] = &[
            // (case, the statement, the statement the engine is handed)
            (
                "a literal of more digits than a double",
                "INSERT INTO t (id, dec) VALUES (1, 123456789012345.12345)",
                Some(
                    "INSERT INTO t (id, dec) VALUES (1, exact_column_value('123456789012345.12345', 'numeric(20,5)'))",
                ),
            ),
            (
                "a negative literal",
                "INSERT INTO t (id, dec) VALUES (1, -0.00001)",
                Some(
                    "INSERT INTO t (id, dec) VALUES (1, exact_column_value('-0.00001', 'numeric(20,5)'))",
                ),
            ),
            (
                "a bound parameter",
                "INSERT INTO t (id, dec) VALUES ($1, $2)",
                Some(
                    "INSERT INTO t (id, dec) VALUES ($1, exact_column_value($2, 'numeric(20,5)'))",
                ),
            ),
            (
                "several rows",
                "INSERT INTO t (dec) VALUES (1.5), (2.5)",
                Some(
                    "INSERT INTO t (dec) VALUES (exact_column_value('1.5', 'numeric(20,5)')), (exact_column_value('2.5', 'numeric(20,5)'))",
                ),
            ),
            (
                "an update",
                "UPDATE t SET dec = 10.125 WHERE id = 1",
                Some("UPDATE t SET dec = exact_column_value('10.125', 'numeric(20,5)') WHERE id = 1"),
            ),
            (
                "a value for no exact column",
                "INSERT INTO t (id, note) VALUES (1, 'x')",
                None,
            ),
            (
                "a NULL for an exact column",
                "INSERT INTO t (id, dec) VALUES (1, NULL)",
                None,
            ),
            (
                "an expression the engine computes",
                "UPDATE t SET dec = dec + 1",
                None,
            ),
            ("a query", "SELECT dec FROM t", None),
        ];
        for (case, sql, expected) in rows {
            let rewritten = rewritten_for_tests(sql, &declared);
            assert_eq!(
                rewritten.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {rewritten:?}"
            );
        }
    }

    /// The rewriting of [`held_exactly`] over columns given here rather than read from a
    /// database, which is what the rows above pin: the walk over the statement's own values is
    /// the same one.
    #[cfg(test)]
    fn rewritten_for_tests(
        sql: &str,
        declared: &[super::super::mysql_columns::DeclaredColumn],
    ) -> Option<String> {
        if !writes_values(sql) {
            return None;
        }
        let mut statement = one_statement(sql)?;
        super::super::mysql_strict_mode::written_table(&statement)?;
        let mut wrapped = 0usize;
        super::super::mysql_strict_mode::written_values(
            &mut statement,
            declared,
            |column, _, value| {
                if exact_type_of(&column.declared_type).is_none() {
                    return Ok(());
                }
                if let Some(call) = passed_through(value, &column.declared_type) {
                    *value = call;
                    wrapped += 1;
                }
                Ok(())
            },
        )
        .ok()?;
        (wrapped > 0).then(|| statement.to_string())
    }
}
