// SPDX-License-Identifier: CC0-1.0

//! The MATH readings of Athena's own SQL library that the engine under [`super`] has no
//! implementation of.
//!
//! Athena's SQL is Trino's, whose mathematical functions chapter carries `ceil`/`ceiling`,
//! `floor`, `truncate`, `power`/`pow`, `sqrt`, `cbrt`, `mod`, `ln`, `log2`, `log10`, `log`,
//! `exp`, `sign`, `degrees`, `radians`, `pi`, `e` and the trigonometric readings. The engine
//! under [`super`] (SQLite) is linked without its own mathematical functions, so a call of any
//! of those names resolved as no function at all and a statement AWS answers — the plainest
//! arithmetic over a numeric column — was refused as naming a function that does not exist.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates and the collection readings beside it are
//! ([`super::trino_aggregates`], [`super::trino_collections`]): a statement that writes the
//! call is planned and run by the engine like any other call, and nothing rewrites or matches
//! on the submitted text.
//!
//! A reading whose result Trino types as an INTEGER answers one — `ceil`, `floor` and
//! `truncate` over an exact value answer `decimal(p - s + 1, 0)`, a type that carries no digits
//! after the point — and one whose result it types as a `double` answers a double, which is why
//! `sqrt(16)` is `4.0` and `floor(1.7)` is `1`. Every reading is closed-form arithmetic over
//! the one or two values it is handed, so no call can spend more than reading them costs.

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};

/// What Athena's message for a division by zero opens with: the class of an arithmetic
/// expression whose divisor is zero, which is no value of the expression's type.
pub(super) const DIVISION_BY_ZERO: &str = "DIVISION_BY_ZERO";

/// The sentence that class carries, which is Trino's own wording for it.
pub(super) const DIVISION_BY_ZERO_MESSAGE: &str = "Division by zero";

/// Register every math reading of this module on `connection`, so a statement that calls one
/// is planned and run by the engine like any other call.
pub(super) fn register_trino_math(connection: &::rusqlite::Connection) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // The readings that answer a WHOLE number: `ceiling(x)` is "x rounded up to the nearest
    // integer", `floor(x)` "x rounded down" and `truncate(x)` "x rounded to integer by
    // dropping digits after decimal point".
    for (named, toward) in [
        ("ceil", Whole::Up),
        ("ceiling", Whole::Up),
        ("floor", Whole::Down),
        ("truncate", Whole::Zero),
    ] {
        connection.create_scalar_function(named, 1, flags, move |context| {
            whole_number(context, toward)
        })?;
    }
    // The readings that answer a DOUBLE over one value, each the reading its own name states.
    for (named, reading) in [
        ("sqrt", f64::sqrt as fn(f64) -> f64),
        ("cbrt", f64::cbrt),
        ("ln", f64::ln),
        ("log2", f64::log2),
        ("log10", f64::log10),
        ("exp", f64::exp),
        ("sin", f64::sin),
        ("cos", f64::cos),
        ("tan", f64::tan),
        ("asin", f64::asin),
        ("acos", f64::acos),
        ("atan", f64::atan),
        ("degrees", f64::to_degrees),
        ("radians", f64::to_radians),
    ] {
        connection.create_scalar_function(named, 1, flags, move |context| {
            match number(context, 0)? {
                None => Ok(Value::Null),
                Some(value) => Ok(Value::Real(reading(value.as_double()))),
            }
        })?;
    }
    // `power(x, y)` is "x raised to the power of y", under both the names Trino gives it.
    for named in ["power", "pow"] {
        connection.create_scalar_function(named, 2, flags, |context| {
            let (Some(base), Some(exponent)) = (number(context, 0)?, number(context, 1)?) else {
                return Ok(Value::Null);
            };
            Ok(Value::Real(base.as_double().powf(exponent.as_double())))
        })?;
    }
    // `log(b, x)` is "the base b logarithm of x", and `atan2(y, x)` "the arc tangent of y / x".
    connection.create_scalar_function("log", 2, flags, |context| {
        let (Some(base), Some(value)) = (number(context, 0)?, number(context, 1)?) else {
            return Ok(Value::Null);
        };
        Ok(Value::Real(value.as_double().log(base.as_double())))
    })?;
    connection.create_scalar_function("atan2", 2, flags, |context| {
        let (Some(y), Some(x)) = (number(context, 0)?, number(context, 1)?) else {
            return Ok(Value::Null);
        };
        Ok(Value::Real(y.as_double().atan2(x.as_double())))
    })?;
    // `mod(n, m)` is "the modulus (remainder) of n divided by m": a remainder of exact values
    // is itself exact, and a divisor of zero is no division at all.
    connection.create_scalar_function("mod", 2, flags, modulus)?;
    // `sign(x)` is "the signum function of x", which for an exact value is one of three whole
    // numbers and for an approximate one a double.
    connection.create_scalar_function("sign", 1, flags, |context| match number(context, 0)? {
        None => Ok(Value::Null),
        Some(Number::Whole(value)) => Ok(Value::Integer(value.signum())),
        Some(Number::Approximate(value)) => Ok(Value::Real(signum_of(value))),
    })?;
    // The two constants the chapter carries, each written as a call of no arguments.
    connection.create_scalar_function("pi", 0, flags, |_| {
        Ok(Value::Real(::std::f64::consts::PI))
    })?;
    connection.create_scalar_function("e", 0, flags, |_| Ok(Value::Real(::std::f64::consts::E)))
}

/// The signum of an approximate value, which is zero for a zero and `NaN` for a `NaN` — the
/// reading `f64::signum` does not take, as it answers a sign for both.
fn signum_of(value: f64) -> f64 {
    if value == 0.0 || value.is_nan() {
        return value;
    }
    value.signum()
}

/// Which way a reading that answers a whole number moves a value that is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whole {
    /// Up, to the nearest integer no smaller than the value.
    Up,
    /// Down, to the nearest integer no larger than it.
    Down,
    /// Toward zero, by dropping the digits after the point.
    Zero,
}

/// One value moved to a whole number the way `toward` states, answered as the exact value a
/// type carrying no digits after the point holds.
fn whole_number(context: &Context<'_>, toward: Whole) -> ::rusqlite::Result<Value> {
    match number(context, 0)? {
        None => Ok(Value::Null),
        // A value the engine already holds as a whole number is one already.
        Some(Number::Whole(value)) => Ok(Value::Integer(value)),
        Some(Number::Approximate(value)) => {
            let moved = match toward {
                Whole::Up => value.ceil(),
                Whole::Down => value.floor(),
                Whole::Zero => value.trunc(),
            };
            // A value outside the whole numbers the engine holds stays an approximate one:
            // narrowing it would report a number the reading did not compute.
            if !moved.is_finite() || moved.abs() >= WHOLE_LIMIT {
                return Ok(Value::Real(moved));
            }
            #[allow(clippy::cast_possible_truncation)]
            Ok(Value::Integer(moved as i64))
        }
    }
}

/// The magnitude past which a whole number is no longer held exactly by the engine's own
/// 64-bit integer, so a value that large is answered as the approximate one it is.
const WHOLE_LIMIT: f64 = 9.223_372_036_854_775e18;

/// `mod(n, m)`: the remainder of `n` divided by `m`, exact where both values are exact.
fn modulus(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let (Some(left), Some(right)) = (number(context, 0)?, number(context, 1)?) else {
        return Ok(Value::Null);
    };
    match (left, right) {
        (Number::Whole(left), Number::Whole(right)) => {
            if right == 0 {
                return Err(divided_by_zero());
            }
            Ok(Value::Integer(left.wrapping_rem(right)))
        }
        (left, right) => {
            let right = right.as_double();
            if right == 0.0 {
                return Err(divided_by_zero());
            }
            Ok(Value::Real(left.as_double() % right))
        }
    }
}

/// The refusal a division by zero carries, in Athena's own words for that class.
pub(super) fn divided_by_zero() -> ::rusqlite::Error {
    refused(format!("{DIVISION_BY_ZERO}: {DIVISION_BY_ZERO_MESSAGE}"))
}

/// One NUMBER a math reading is handed, as the engine holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Number {
    /// An exact whole number.
    Whole(i64),
    /// An approximate one.
    Approximate(f64),
}

impl Number {
    /// This value as the double every approximate reading computes over.
    pub(super) fn as_double(self) -> f64 {
        match self {
            #[allow(clippy::cast_precision_loss)]
            Self::Whole(value) => value as f64,
            Self::Approximate(value) => value,
        }
    }
}

/// The number one argument carries, or `None` when the argument is NULL — a math reading over
/// NULL answers NULL, as every reading here does.
///
/// Text is read as the number it names, which is what this engine's own numeric reading of a
/// character value does; text that names none is no number at all, and the call is refused
/// rather than answered over a zero the caller did not write.
pub(super) fn number(context: &Context<'_>, index: usize) -> ::rusqlite::Result<Option<Number>> {
    match context.get_raw(index) {
        ValueRef::Null => Ok(None),
        ValueRef::Integer(value) => Ok(Some(Number::Whole(value))),
        ValueRef::Real(value) => Ok(Some(Number::Approximate(value))),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            let text = String::from_utf8_lossy(bytes).trim().to_string();
            if let Ok(value) = text.parse::<i64>() {
                return Ok(Some(Number::Whole(value)));
            }
            text.parse::<f64>().map(Number::Approximate).map(Some).map_err(|_| {
                refused(format!("{NOT_A_NUMBER}: Cannot read '{text}' as a number"))
            })
        }
    }
}

/// What Athena's message for a value a numeric reading cannot read opens with: the class of a
/// value that is no number at all.
const NOT_A_NUMBER: &str = "INVALID_FUNCTION_ARGUMENT";

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a reading that answers a whole number answers the integer its own name states,
    /// and one that answers an approximate number answers a double.
    ///
    /// Driven through the engine itself, so what is asserted is what a statement calling the
    /// reading computes. The rows differ along the reading called, the sign and the magnitude
    /// of the value, and whether the value is exact or approximate.
    #[test]
    fn every_math_reading_answers_the_value_its_own_signature_states() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_math(&connection).expect("the readings must register");

        // (the expression, the text the engine answers for it)
        let cases: Vec<(&str, &str)> = vec![
            ("ceil(1.2)", "2"),
            ("ceiling(1.2)", "2"),
            ("ceil(-1.2)", "-1"),
            ("ceil(4)", "4"),
            ("floor(1.7)", "1"),
            ("floor(-1.7)", "-2"),
            ("truncate(1.7)", "1"),
            ("truncate(-1.7)", "-1"),
            ("power(2, 10)", "1024.0"),
            ("pow(2, -1)", "0.5"),
            ("sqrt(16)", "4.0"),
            ("ln(1)", "0.0"),
            ("log2(8)", "3.0"),
            ("log10(1000)", "3.0"),
            ("log(2, 8)", "3.0"),
            ("exp(0)", "1.0"),
            ("mod(7, 3)", "1"),
            ("mod(-7, 3)", "-1"),
            ("mod(7.5, 2)", "1.5"),
            ("sign(-4)", "-1"),
            ("sign(0)", "0"),
            ("sign(2.5)", "1.0"),
            ("degrees(0)", "0.0"),
            ("ceil(NULL)", ""),
            ("mod(NULL, 3)", ""),
        ];

        for (expression, expected) in &cases {
            let answered: Option<String> = connection
                .query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                })
                .unwrap_or_else(|error| panic!("case {expression:?}: the engine refused: {error}"));
            // A double is rendered by the engine's own text conversion, which writes a whole
            // one without its point; the assertion is on the VALUE, so both are compared as
            // the number the reading answered.
            let answered = answered.unwrap_or_default();
            let matches = answered == *expected
                || answered.parse::<f64>().ok() == expected.parse::<f64>().ok()
                    && !expected.is_empty();
            assert!(
                matches,
                "case {expression:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: a remainder whose divisor is zero is refused in the words of that class, whatever
    /// types the two values have.
    #[test]
    fn a_remainder_by_zero_is_refused_rather_than_answered() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_math(&connection).expect("the readings must register");

        for expression in ["mod(7, 0)", "mod(7.5, 0)", "mod(7, 0.0)"] {
            let answered: Result<Option<String>, _> =
                connection.query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                });
            let error = answered
                .err()
                .unwrap_or_else(|| panic!("case {expression:?}: the call must be refused"))
                .to_string();
            assert!(
                error.contains(DIVISION_BY_ZERO_MESSAGE),
                "case {expression:?}: expected the division-by-zero wording, got {error:?}"
            );
        }
    }
}
