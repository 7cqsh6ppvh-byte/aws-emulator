// SPDX-License-Identifier: CC0-1.0

//! The STRING readings of Athena's own SQL library that the engine under [`super`] has no
//! implementation of, and the two it implements over ASCII alone.
//!
//! Athena's SQL is Trino's, whose string functions chapter carries `strpos`, `lpad`, `rpad`,
//! `reverse`, `starts_with`, `ends_with`, `split`, `split_part`, `chr`, `codepoint` and
//! `lower`/`upper`. The engine under [`super`] (SQLite) carries none of the first ten names and
//! resolved a call of one as no function at all; the two it does carry, `lower` and `upper`,
//! map the 26 ASCII letters and hand every other letter back unchanged — so `lower('ÄÉÖ AB')`
//! came back with its accented letters still upper case, silently wrong for every non-ASCII
//! value.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates and the collection readings beside it are
//! ([`super::trino_aggregates`], [`super::trino_collections`]): a statement that writes the
//! call is planned and run by the engine like any other call, and nothing rewrites or matches
//! on the submitted text. `lower` and `upper` are registered over the SAME names the engine
//! already has, which replaces its ASCII-only mapping with the full case mapping of the
//! Unicode standard — the one Athena's own readings apply.
//!
//! A string is a sequence of CODE POINTS throughout, which is the unit Trino's own chapter
//! counts in ("positions start with 1", "pads string to size characters"), so a position, a
//! length and a padding are counted in characters and never in bytes. Each reading is one pass
//! over the value it is handed, which the engine's own cap on the size of a single value
//! (`super::MAX_VALUE_BYTES`) bounds — except the PADDING, whose size is a number the caller
//! writes rather than the length of a value it was given, so that number is refused past the
//! same cap before anything is built ([`super::MAX_VALUE_CHARACTERS`]).

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};

use super::MAX_VALUE_CHARACTERS;

/// Where the FIRST character of a string is, as Athena's SQL counts: "positions start with 1"
/// — the same count the collection readings beside this one use
/// ([`super::trino_collections`]).
const FIRST_CHARACTER: i64 = 1;

/// What `strpos` answers for a substring the string does not hold: "if not found, 0 is
/// returned", which is no position at all in a count that starts at one.
const NOT_FOUND: i64 = 0;

/// What Athena's message for an argument a string reading cannot take opens with: the class of
/// a value that is no value this reading is defined over.
const INVALID_ARGUMENT: &str = "INVALID_FUNCTION_ARGUMENT";

/// Register every string reading of this module on `connection`, so a statement that calls one
/// is planned and run by the engine like any other call.
pub(super) fn register_trino_strings(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // `lower(string)`/`upper(string)`: "converts string to lowercase"/"to uppercase", under the
    // full case mapping of the Unicode standard rather than over the ASCII letters alone.
    connection.create_scalar_function("lower", 1, flags, |context| {
        Ok(mapped(context, Case::Lower))
    })?;
    connection.create_scalar_function("upper", 1, flags, |context| {
        Ok(mapped(context, Case::Upper))
    })?;
    // `strpos(string, substring)`: "the starting position of the first instance of substring in
    // string"; the three-argument form answers "the position of the N-th instance".
    connection.create_scalar_function("strpos", 2, flags, |context| position_of(context, 1))?;
    connection.create_scalar_function("strpos", 3, flags, |context| {
        let instance = match context.get_raw(2) {
            ValueRef::Null => return Ok(Value::Null),
            ValueRef::Integer(count) => count,
            _ => return Err(refused("strpos takes a whole count of instances")),
        };
        position_of(context, instance)
    })?;
    // `lpad(string, size, padstring)`/`rpad(…)`: "pads string to size characters with
    // padstring … if size is less than the length of string, the result is truncated".
    connection.create_scalar_function("lpad", 3, flags, |context| padded(context, Side::Left))?;
    connection.create_scalar_function("rpad", 3, flags, |context| padded(context, Side::Right))?;
    // `reverse(string)`: "string with the characters in reverse order".
    connection.create_scalar_function("reverse", 1, flags, |context| {
        Ok(match text(context, 0) {
            None => Value::Null,
            Some(value) => Value::Text(value.chars().rev().collect()),
        })
    })?;
    // `starts_with(string, substring)`/`ends_with(…)`: "whether string starts/ends with
    // substring", which is a truth value.
    connection.create_scalar_function("starts_with", 2, flags, |context| {
        Ok(bounded_by(context, Side::Left))
    })?;
    connection.create_scalar_function("ends_with", 2, flags, |context| {
        Ok(bounded_by(context, Side::Right))
    })?;
    // `split_part(string, delimiter, index)`: "splits string on delimiter and returns the field
    // index … if the index is larger than the number of fields, then null is returned".
    connection.create_scalar_function("split_part", 3, flags, split_part)?;
    // `split(string, delimiter)`: "splits string on delimiter and returns an array", which is
    // carried as the document every array in this engine is carried as
    // ([`super::trino_collections`]).
    connection.create_scalar_function("split", 2, flags, split_all)?;
    // `chr(n)`: "the Unicode code point n as a single character string"; `codepoint(string)`:
    // "the Unicode code point of the only character of string".
    connection.create_scalar_function("chr", 1, flags, character_of)?;
    connection.create_scalar_function("codepoint", 1, flags, code_point_of)
}

/// Which way a case mapping maps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    /// To lower case.
    Lower,
    /// To upper case.
    Upper,
}

/// Which END of a string a reading works from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// The front of it.
    Left,
    /// The back of it.
    Right,
}

/// One value case-mapped the way `case` states, under the full mapping of the Unicode standard
/// — so every letter that HAS another case is mapped, not the ASCII ones alone.
fn mapped(context: &Context<'_>, case: Case) -> Value {
    match text(context, 0) {
        None => Value::Null,
        Some(value) => Value::Text(match case {
            Case::Lower => value.to_lowercase(),
            Case::Upper => value.to_uppercase(),
        }),
    }
}

/// `strpos(string, substring[, instance])`: where the `instance`-th occurrence of the
/// substring starts, counted in characters from one, and no position at all where the string
/// holds fewer than that many.
///
/// A negative instance counts from the END of the string, which is how Trino's own signature
/// reads it; an instance of zero names no occurrence.
fn position_of(context: &Context<'_>, instance: i64) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(substring)) = (text(context, 0), text(context, 1)) else {
        return Ok(Value::Null);
    };
    if instance == 0 {
        return Err(refused(format!(
            "{INVALID_ARGUMENT}: 'instance' must be a positive or negative number"
        )));
    }
    // The empty substring stands at the first position of every string, which is where a
    // search for nothing finds it.
    if substring.is_empty() {
        return Ok(Value::Integer(FIRST_CHARACTER));
    }
    let starts: Vec<usize> = value.match_indices(&substring).map(|(at, _)| at).collect();
    let wanted = if instance > 0 {
        usize::try_from(instance - 1).ok()
    } else {
        starts
            .len()
            .checked_sub(usize::try_from(instance.unsigned_abs()).unwrap_or(usize::MAX))
    };
    let Some(at) = wanted.and_then(|wanted| starts.get(wanted)) else {
        return Ok(Value::Integer(NOT_FOUND));
    };
    // The position is counted in CHARACTERS, so the byte offset the search answered is turned
    // into the count of code points in front of it.
    let characters = value[..*at].chars().count();
    Ok(Value::Integer(
        i64::try_from(characters).unwrap_or(i64::MAX).saturating_add(FIRST_CHARACTER),
    ))
}

/// `lpad(string, size, padstring)` and `rpad(…)`: the string brought to `size` characters,
/// padded with the padding repeated as often as it takes, or cut to that many characters where
/// it is already longer.
fn padded(context: &Context<'_>, side: Side) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(padding)) = (text(context, 0), text(context, 2)) else {
        return Ok(Value::Null);
    };
    let size = match context.get_raw(1) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Integer(size) => size,
        #[allow(clippy::cast_possible_truncation)]
        ValueRef::Real(size) => size as i64,
        _ => return Err(refused("the size a string is padded to is a whole number")),
    };
    let Ok(size) = usize::try_from(size) else {
        return Err(refused(format!(
            "{INVALID_ARGUMENT}: 'size' must be a non-negative integer"
        )));
    };
    // The size is a number the CALLER wrote, not the length of a value this reading was handed,
    // so it is refused past the largest value this engine holds before anything is built.
    if size > MAX_VALUE_CHARACTERS {
        return Err(refused(format!(
            "{INVALID_ARGUMENT}: 'size' must be no larger than {MAX_VALUE_CHARACTERS}"
        )));
    }
    let held: Vec<char> = value.chars().collect();
    if held.len() >= size {
        return Ok(Value::Text(held.into_iter().take(size).collect()));
    }
    if padding.is_empty() {
        return Err(refused(format!(
            "{INVALID_ARGUMENT}: 'padString' must not be empty"
        )));
    }
    let wanted = size - held.len();
    let filler: String = padding.chars().cycle().take(wanted).collect();
    Ok(Value::Text(match side {
        Side::Left => format!("{filler}{value}"),
        Side::Right => format!("{value}{filler}"),
    }))
}

/// `starts_with(string, substring)` and `ends_with(…)`: whether the string begins or ends with
/// the substring, as the truth value the engine holds as a number.
fn bounded_by(context: &Context<'_>, side: Side) -> Value {
    let (Some(value), Some(substring)) = (text(context, 0), text(context, 1)) else {
        return Value::Null;
    };
    let holds = match side {
        Side::Left => value.starts_with(&substring),
        Side::Right => value.ends_with(&substring),
    };
    Value::Integer(i64::from(holds))
}

/// `split_part(string, delimiter, index)`: the field at `index`, counted from one, and NULL
/// where the string holds fewer fields than that.
fn split_part(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(delimiter)) = (text(context, 0), text(context, 1)) else {
        return Ok(Value::Null);
    };
    let index = match context.get_raw(2) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Integer(index) => index,
        _ => return Err(refused("the field a split answers is named by a whole index")),
    };
    if index < FIRST_CHARACTER {
        return Err(refused(format!(
            "{INVALID_ARGUMENT}: Index must be greater than zero"
        )));
    }
    let fields = parts_of(&value, &delimiter);
    let wanted = usize::try_from(index - FIRST_CHARACTER).unwrap_or(usize::MAX);
    Ok(fields
        .get(wanted)
        .map_or(Value::Null, |field| Value::Text(field.clone())))
}

/// `split(string, delimiter)`: every field the delimiter splits the string into, as the array
/// document this engine carries a collection as.
fn split_all(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(delimiter)) = (text(context, 0), text(context, 1)) else {
        return Ok(Value::Null);
    };
    let fields: Vec<::serde_json::Value> = parts_of(&value, &delimiter)
        .into_iter()
        .map(::serde_json::Value::String)
        .collect();
    Ok(Value::Text(
        ::serde_json::Value::Array(fields).to_string(),
    ))
}

/// The FIELDS `delimiter` splits `value` into. An empty delimiter splits the string into its
/// characters, which is the only reading of "split on nothing" that answers fields at all.
fn parts_of(value: &str, delimiter: &str) -> Vec<String> {
    if delimiter.is_empty() {
        return value.chars().map(String::from).collect();
    }
    value.split(delimiter).map(String::from).collect()
}

/// `chr(n)`: the character the code point `n` names.
fn character_of(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let point = match context.get_raw(0) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Integer(point) => point,
        #[allow(clippy::cast_possible_truncation)]
        ValueRef::Real(point) => point as i64,
        _ => return Err(refused("chr takes a Unicode code point")),
    };
    let named = u32::try_from(point).ok().and_then(char::from_u32);
    match named {
        Some(character) => Ok(Value::Text(character.to_string())),
        None => Err(refused(format!(
            "{INVALID_ARGUMENT}: Not a valid Unicode code point: {point}"
        ))),
    }
}

/// `codepoint(string)`: the code point of the string's ONLY character — a string of any other
/// length names no one code point, which Trino refuses rather than answers.
fn code_point_of(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(value) = text(context, 0) else {
        return Ok(Value::Null);
    };
    let mut characters = value.chars();
    match (characters.next(), characters.next()) {
        (Some(only), None) => Ok(Value::Integer(i64::from(u32::from(only)))),
        _ => Err(refused(format!(
            "{INVALID_ARGUMENT}: Input string must be a single character string"
        ))),
    }
}

/// The TEXT one argument carries, or `None` when the argument is NULL — a string reading over
/// NULL answers NULL, as every reading here does.
///
/// A number is read as the text the engine renders it as, which is what this engine's own
/// string functions do with one.
fn text(context: &Context<'_>, index: usize) -> Option<String> {
    match context.get_raw(index) {
        ValueRef::Null => None,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(number.to_string()),
    }
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: impl Into<String>) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every string reading answers over the CODE POINTS of the value it is handed, and
    /// the case mappings map every letter that has another case rather than the ASCII ones
    /// alone.
    ///
    /// Driven through the engine itself, so what is asserted is what a statement calling the
    /// reading computes. The rows differ along the reading called, whether its value is ASCII
    /// or not, where in the string the answer falls, and the counts a padding or a split works
    /// to.
    #[test]
    fn every_string_reading_answers_over_the_code_points_it_is_handed() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_strings(&connection).expect("the readings must register");

        // (the expression, the text the engine answers for it)
        let cases: Vec<(&str, Option<&str>)> = vec![
            ("lower('ÄÉÖ AB')", Some("äéö ab")),
            ("upper('äéö ab')", Some("ÄÉÖ AB")),
            ("lower(upper('äéö ab'))", Some("äéö ab")),
            ("lower('ΣΙΓΜΑ')", Some("σιγμα")),
            ("upper('ß')", Some("SS")),
            ("lower(NULL)", None),
            ("strpos('hello', 'l')", Some("3")),
            ("strpos('hello', 'z')", Some("0")),
            // The position is counted in characters, so the accents in front of the match
            // count once each and not once per byte.
            ("strpos('äéö-x', 'x')", Some("5")),
            ("strpos('hello', 'l', 2)", Some("4")),
            ("strpos('hello', 'l', -1)", Some("4")),
            ("lpad('7', 3, '0')", Some("007")),
            ("rpad('7', 3, '0')", Some("700")),
            ("lpad('abc', 2, '0')", Some("ab")),
            ("rpad('é', 3, 'xy')", Some("éxy")),
            ("reverse('abc')", Some("cba")),
            ("reverse('äéö')", Some("öéä")),
            ("split_part('a,b,c', ',', 2)", Some("b")),
            ("split_part('a,b,c', ',', 4)", None),
            ("split_part('a', ',', 1)", Some("a")),
            ("chr(65)", Some("A")),
            ("chr(228)", Some("ä")),
            ("codepoint('A')", Some("65")),
            ("codepoint('ä')", Some("228")),
            ("split('a,b', ',')", Some("[\"a\",\"b\"]")),
        ];

        for (expression, expected) in &cases {
            let answered: Option<String> = connection
                .query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                })
                .unwrap_or_else(|error| panic!("case {expression:?}: the engine refused: {error}"));
            assert_eq!(
                answered.as_deref(),
                *expected,
                "case {expression:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: an argument no reading is defined over is refused in the words of its class
    /// rather than answered over a value the caller did not write.
    #[test]
    fn an_argument_a_reading_is_not_defined_over_is_refused() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_strings(&connection).expect("the readings must register");

        for expression in [
            "codepoint('ab')",
            "codepoint('')",
            "split_part('a,b', ',', 0)",
            "lpad('a', 4, '')",
            // A padding size past the largest value this engine holds is refused before
            // anything is built.
            "lpad('a', 99999999, 'x')",
            "lpad('a', -1, 'x')",
            "chr(-1)",
        ] {
            let answered: Result<Option<String>, _> =
                connection.query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                });
            assert!(
                answered.is_err(),
                "case {expression:?}: the call must be refused, got {answered:?}"
            );
        }
    }
}
