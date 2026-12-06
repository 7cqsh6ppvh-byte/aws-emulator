// SPDX-License-Identifier: CC0-1.0

//! The warehouse's SEMI-STRUCTURED type, `SUPER`: how a value of it is held, and
//! the JSON text it is reported as.
//!
//! Amazon Redshift's *Data types* chapter publishes `SUPER` as the type that
//! "holds semi-structured data", and the warehouse reports a value of it as that
//! value's own JSON text — which is why a `SUPER` string reads back carrying the
//! quotes a JSON string carries, while a `SUPER` number reads back as the digits
//! a JSON number carries.
//!
//! The Data API has no member for it: `Field` is a union of `isNull`,
//! `booleanValue`, `longValue`, `doubleValue`, `stringValue` and `blobValue`, so
//! a semi-structured value travels as the JSON TEXT the warehouse printed it as,
//! under `stringValue` ([`json_text`]) — the member its COLUMN's type decides,
//! never the storage class the engine happened to keep the value in.
//!
//! The engine behind this service carries no such type: it reads the name as an
//! affinity, and the affinity it reads `super` as is the NUMERIC one — which
//! turns a cast of a character string into a number and loses the value
//! outright. So this type is implemented on top of the engine like the others
//! this emulator adds ([`super::warehouse_types`]): the one-argument form of its
//! own name, which is what a cast to it and a typed literal of it are read as
//! ([`super::redshift_sql`]), holds the value it is given AS the value it is, so
//! what a statement denotes is what the column holds and what the result
//! reports.

use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Result};

/// `ColumnMetadata.typeName` for a semi-structured column, and the name a cast
/// or a typed literal spells that type with.
///
/// Source: the Amazon Redshift *Data types* chapter, which names the type
/// `SUPER` and publishes no alias for it.
pub const SUPER_TYPE_NAME: &str = "super";

/// The semi-structured type `name` spells, whatever case it is written in, or
/// `None` for a name that is not it.
///
/// Reached through the one place a type name is resolved
/// ([`super::warehouse_types::type_named`]), so a cast to this type, a typed
/// literal of it and a call to its own name are read the same way every other
/// type this emulator implements on top of the engine is.
pub fn type_named(name: &str) -> Option<&'static str> {
    name.eq_ignore_ascii_case(SUPER_TYPE_NAME)
        .then_some(SUPER_TYPE_NAME)
}

/// The JSON text one value of a semi-structured column is reported as, or `None`
/// for a value the JSON grammar carries no form of — which is reported as what
/// it actually is rather than dressed up as JSON text.
///
/// * a number is its own JSON number — an integer with every digit it has, since
///   it is rendered from the integer and not through a float;
/// * a character string is a JSON string, quoted and escaped as JSON escapes
///   one, which is why a semi-structured string reads back with its quotes;
/// * a SQL `NULL` is no value of the type (it is the absent value the Data API
///   reports as `isNull`), and neither is a double the JSON number grammar
///   cannot carry (an infinity, a NaN) nor a sequence of bytes, so each of those
///   answers `None`.
///
/// Rendered by the JSON implementation this crate already depends on, so the
/// escaping of a string is JSON's own rather than a hand-written one.
pub fn json_text(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(integer) => Some(integer.to_string()),
        ValueRef::Real(double) => {
            ::serde_json::Number::from_f64(double).map(|number| number.to_string())
        }
        ValueRef::Text(bytes) => Some(
            ::serde_json::Value::String(String::from_utf8_lossy(bytes).into_owned()).to_string(),
        ),
        ValueRef::Blob(_) => None,
    }
}

/// Register this type on `connection`.
///
/// Called from [`super::Database::open`] beside the other types this emulator
/// implements, so a statement naming it finds an implementation of it rather
/// than an unknown function — and rather than the engine's own cast, whose
/// affinity for this name would turn a character string into a number.
///
/// The value a semi-structured value is BUILT from is held as the value it is:
/// what the type adds is how the value is reported ([`json_text`]), not a
/// printed form it is stored as, because a column DECLARED `SUPER` holds the
/// values written into it without passing through any constructor and has to
/// report them the same way.
pub fn install(connection: &Connection) -> Result<()> {
    // Deterministic: the value depends on nothing but its argument.
    let pure = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function(SUPER_TYPE_NAME, 1, pure, |ctx| {
        Ok(held(ctx.get_raw(0)))
    })
}

/// One value as this type HOLDS it: the value it is, in the engine's own owned
/// form.
///
/// A copy of a value the engine already holds, so it is bounded by the engine's
/// own value ceiling (`SQLITE_LIMIT_LENGTH`, set to [`super::MAX_VALUE_BYTES`]
/// in [`super::Database::open`]) rather than by anything a caller writes here.
fn held(value: ValueRef<'_>) -> ::rusqlite::types::Value {
    use ::rusqlite::types::Value;
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(integer) => Value::Integer(integer),
        ValueRef::Real(double) => Value::Real(double),
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The type's name is resolved in any case, and no other name is it.
    #[test]
    fn only_the_published_name_spells_the_semi_structured_type() {
        let cases = [
            ("super", Some(SUPER_TYPE_NAME)),
            ("SUPER", Some(SUPER_TYPE_NAME)),
            ("Super", Some(SUPER_TYPE_NAME)),
            ("superb", None),
            ("json", None),
            ("", None),
        ];
        for (written, expected) in cases {
            let resolved = type_named(written);
            assert_eq!(
                resolved, expected,
                "case {written:?}: expected {expected:?}, got {resolved:?}"
            );
        }
    }

    /// Each value's JSON text is the one JSON carries for a value of its kind,
    /// and a value JSON has no form for has none.
    #[test]
    fn a_value_is_reported_as_its_own_json_text() {
        assert_eq!(
            json_text(ValueRef::Integer(42)),
            Some("42".to_string()),
            "case \"an integer\": expected its digits"
        );
        assert_eq!(
            json_text(ValueRef::Integer(-9_007_199_254_740_993)),
            Some("-9007199254740993".to_string()),
            "case \"an integer past a double's exact range\": every digit is kept"
        );
        assert_eq!(
            json_text(ValueRef::Real(2.5)),
            Some("2.5".to_string()),
            "case \"a double\": expected its JSON number"
        );
        assert_eq!(
            json_text(ValueRef::Text(b"abc")),
            Some("\"abc\"".to_string()),
            "case \"a string\": expected a quoted JSON string"
        );
        assert_eq!(
            json_text(ValueRef::Text(br#"say "hi""#)),
            Some(r#""say \"hi\"""#.to_string()),
            "case \"a string carrying a quote\": expected it escaped as JSON escapes it"
        );
        assert_eq!(
            json_text(ValueRef::Null),
            None,
            "case \"a SQL NULL\": the absent value is no JSON text"
        );
        assert_eq!(
            json_text(ValueRef::Real(f64::INFINITY)),
            None,
            "case \"an infinity\": the JSON number grammar carries none"
        );
        assert_eq!(
            json_text(ValueRef::Blob(b"\x00\x01")),
            None,
            "case \"a sequence of bytes\": the JSON grammar carries none"
        );
    }
}
