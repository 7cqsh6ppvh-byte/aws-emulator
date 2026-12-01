// SPDX-License-Identifier: CC0-1.0

//! The JSON readings of Athena's own SQL library that the engine under [`super`] has no
//! implementation of.
//!
//! Athena's SQL is Trino's, whose JSON functions chapter carries `json_parse`, `json_format`,
//! `json_extract`, `json_extract_scalar`, `json_size`, `json_array_length`,
//! `json_array_contains` and `is_json_scalar`. The engine under [`super`] (SQLite) carries
//! `json_extract` under its OWN reading — which answers a quoted document where Trino answers
//! a value, and takes its own path grammar — and none of the other names at all, so a
//! statement AWS answers, the standard projection of a field out of a JSON column, was refused
//! as naming a function that does not exist.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates and the collection readings beside it are
//! ([`super::trino_aggregates`], [`super::trino_collections`]): a statement that writes the
//! call is planned and run by the engine like any other call, and nothing rewrites or matches
//! on the submitted text.
//!
//! A JSON value is carried in this engine as the DOCUMENT text, which is how every collection
//! value here is carried ([`super::trino_collections`]) and how a nested column is
//! materialised — so a reading that answers a JSON value answers a document a further reading
//! addresses, and `json_format` is what turns one into the character data a result set reports.
//! A SCALAR the engine can hold as itself is answered as itself (a string as its text, a number
//! as a number, a truth value as the word Athena renders it as), which is both what a read into
//! a nested catalog column reports (`super::super::catalog_sql::nested_values`) and what
//! `json_format` writes back out as JSON.
//!
//! The PATH is the subset of the JSON path language Trino's own chapter documents for these
//! functions: the root `$`, a member by name (`.name`, `."name"`, `["name"]`) and an element by
//! position (`[2]`). A quoted member may carry any text, with a quote or a backslash inside it
//! escaped by a backslash, because a map's key is data the caller chose. Each reading is one
//! walk down the document the engine's own cap on the size of a single value
//! (`super::MAX_VALUE_BYTES`) bounds.

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::serde_json::Value as Json;

/// The character the root of a JSON path is written as.
const PATH_ROOT: char = '$';

/// What Athena's message for text it cannot read as JSON opens with: the class of a value that
/// is no JSON document.
const INVALID_JSON: &str = "INVALID_FUNCTION_ARGUMENT";

/// Register every JSON reading of this module on `connection`, so a statement that calls one
/// is planned and run by the engine like any other call.
pub(super) fn register_trino_json(connection: &::rusqlite::Connection) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // `json_parse(string)`: "parses string as JSON" — the value is the document itself, and
    // text that is no document at all is refused rather than carried on.
    connection.create_scalar_function("json_parse", 1, flags, |context| {
        let Some(text) = text(context, 0) else {
            return Ok(Value::Null);
        };
        Ok(Value::Text(document_of(&text)?.to_string()))
    })?;
    // `json_format(json)`: "the JSON text serialized from the input JSON value", which is the
    // character data a result set reports for it. A value the engine holds as a scalar of its
    // own is written back as the JSON value it stands for, which is what a scalar answered by
    // the reading below is.
    connection.create_scalar_function("json_format", 1, flags, |context| {
        let Some(held) = carried(context, 0) else {
            return Ok(Value::Null);
        };
        Ok(Value::Text(held.to_string()))
    })?;
    // `json_extract(json, json_path)`: the JSON value at the path, as the value this engine
    // carries one as.
    connection.create_scalar_function("json_extract", 2, flags, |context| {
        Ok(match addressed(context)? {
            None => Value::Null,
            Some(held) => carrying(&held),
        })
    })?;
    // `json_extract_scalar(json, json_path)`: "like json_extract(), but returns the result
    // value as a string … the value referenced by json_path must be a scalar", so a value that
    // is an array or an object is no answer at all.
    connection.create_scalar_function("json_extract_scalar", 2, flags, |context| {
        Ok(match addressed(context)? {
            None => Value::Null,
            Some(held) => scalar_text(&held).map_or(Value::Null, Value::Text),
        })
    })?;
    // `json_size(json, json_path)`: "the size of the value … for objects and arrays, the size
    // is the number of members, and the size of a scalar value is zero".
    connection.create_scalar_function("json_size", 2, flags, |context| {
        Ok(match addressed(context)? {
            None => Value::Null,
            Some(held) => Value::Integer(size_of(&held)),
        })
    })?;
    // `json_array_length(json)`: "the array length of json", and nothing at all for a value
    // that is no array.
    connection.create_scalar_function("json_array_length", 1, flags, |context| {
        let Some(text) = text(context, 0) else {
            return Ok(Value::Null);
        };
        Ok(match document_of(&text)? {
            Json::Array(elements) => {
                Value::Integer(i64::try_from(elements.len()).unwrap_or(i64::MAX))
            }
            _ => Value::Null,
        })
    })?;
    // `json_array_contains(json, value)`: "whether the json array contains the value".
    connection.create_scalar_function("json_array_contains", 2, flags, |context| {
        let (Some(text), Some(wanted)) = (text(context, 0), sought(context, 1)) else {
            return Ok(Value::Null);
        };
        Ok(match document_of(&text)? {
            Json::Array(elements) => {
                Value::Integer(i64::from(elements.contains(&wanted)))
            }
            _ => Value::Null,
        })
    })?;
    // `is_json_scalar(json)`: "whether json is a scalar (i.e. a JSON number, a JSON string, true,
    // false or null)".
    connection.create_scalar_function("is_json_scalar", 1, flags, |context| {
        let Some(text) = text(context, 0) else {
            return Ok(Value::Null);
        };
        let held = document_of(&text)?;
        Ok(Value::Integer(i64::from(
            !matches!(held, Json::Array(..) | Json::Object(..)),
        )))
    })
}

/// The JSON value at the path one call names, read out of the document its first argument
/// carries — `None` for a NULL argument and for a path the document holds nothing at.
fn addressed(context: &Context<'_>) -> ::rusqlite::Result<Option<Json>> {
    let (Some(text), Some(path)) = (text(context, 0), text(context, 1)) else {
        return Ok(None);
    };
    let document = document_of(&text)?;
    let steps = steps_of(&path).ok_or_else(|| {
        refused(format!(
            "{INVALID_JSON}: Invalid JSON path: '{path}'"
        ))
    })?;
    Ok(walked(&document, &steps).cloned())
}

/// The document `text` names, or the refusal for text that is no JSON document at all.
fn document_of(text: &str) -> ::rusqlite::Result<Json> {
    ::serde_json::from_str::<Json>(text.trim()).map_err(|_| {
        refused(format!(
            "{INVALID_JSON}: Cannot convert '{text}' to JSON"
        ))
    })
}

/// The VALUE a scalar JSON value stands for, as the text `json_extract_scalar` answers: a
/// string without its quotes, a number and a boolean as they are written, and nothing for a
/// value that is no scalar.
fn scalar_text(held: &Json) -> Option<String> {
    match held {
        Json::String(text) => Some(text.clone()),
        Json::Number(number) => Some(number.to_string()),
        Json::Bool(flag) => Some(flag.to_string()),
        // JSON's own null is the SQL NULL of the value it stands for, and neither an array
        // nor an object is a scalar.
        Json::Null | Json::Array(..) | Json::Object(..) => None,
    }
}

/// One JSON value as the value this engine CARRIES it as: a scalar as the scalar itself, and a
/// document as its text.
///
/// A truth value is carried as the word Athena renders one as rather than as the number the
/// engine holds a boolean in, so a read of such a member reports `true` and `false`.
fn carrying(held: &Json) -> Value {
    match held {
        Json::Null => Value::Null,
        Json::String(text) => Value::Text(text.clone()),
        Json::Bool(flag) => Value::Text(flag.to_string()),
        Json::Number(number) => number
            .as_i64()
            .map(Value::Integer)
            .or_else(|| number.as_f64().map(Value::Real))
            .unwrap_or_else(|| Value::Text(number.to_string())),
        Json::Array(..) | Json::Object(..) => Value::Text(held.to_string()),
    }
}

/// The JSON value one argument CARRIES, read back off the value this engine holds — the other
/// way round from [`carrying`], and `None` for NULL.
///
/// Text that reads as a document is that document; text that reads as none is the JSON string
/// it stands for, which is how a string scalar is carried here.
fn carried(context: &Context<'_>, index: usize) -> Option<Json> {
    match context.get_raw(index) {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(Json::from(number)),
        ValueRef::Real(number) => Some(Json::from(number)),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            let text = String::from_utf8_lossy(bytes).into_owned();
            Some(
                ::serde_json::from_str::<Json>(text.trim())
                    .unwrap_or_else(|_| Json::String(text)),
            )
        }
    }
}

/// The SIZE one JSON value has: "for objects and arrays, the size is the number of members,
/// and the size of a scalar value is zero".
fn size_of(held: &Json) -> i64 {
    let members = match held {
        Json::Array(elements) => elements.len(),
        Json::Object(members) => members.len(),
        _ => 0,
    };
    i64::try_from(members).unwrap_or(i64::MAX)
}

/// The value `wanted` names, as the JSON value an array is searched for.
fn sought(context: &Context<'_>, index: usize) -> Option<Json> {
    match context.get_raw(index) {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(Json::from(number)),
        ValueRef::Real(number) => Some(Json::from(number)),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(Json::String(String::from_utf8_lossy(bytes).into_owned()))
        }
    }
}

/// ONE step of a JSON path: a member of an object, or an element of an array.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// A member, by the name it is held under.
    Member(String),
    /// An element, by the position it stands at.
    Element(usize),
}

/// The STEPS `path` names, and `None` for text that is no JSON path of this grammar.
///
/// The grammar is the one Trino's own chapter documents for these functions: the root `$`,
/// then any number of members by name (`.name` or `["name"]`) and elements by position
/// (`[2]`).
fn steps_of(path: &str) -> Option<Vec<Step>> {
    let mut rest = path.trim();
    rest = rest.strip_prefix(PATH_ROOT)?;
    let mut steps = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            // A member written after a point may be QUOTED, which is what admits a name
            // carrying a point, a bracket or a quote of its own.
            if let Some(quoted) = after.strip_prefix('"') {
                let (named, past) = unescaped(quoted)?;
                steps.push(Step::Member(named));
                rest = past;
                continue;
            }
            // An unquoted member runs to the next point or bracket.
            let end = after.find(['.', '[']).unwrap_or(after.len());
            let named = &after[..end];
            if named.is_empty() {
                return None;
            }
            steps.push(Step::Member(named.to_string()));
            rest = &after[end..];
            continue;
        }
        let after = rest.strip_prefix('[')?;
        let end = after.find(']')?;
        let inside = after[..end].trim();
        let step = match inside.strip_prefix(['\'', '"']) {
            // A member written inside brackets is quoted; the quote at the end is its own.
            Some(quoted) => Step::Member(
                quoted
                    .strip_suffix(['\'', '"'])
                    .unwrap_or(quoted)
                    .to_string(),
            ),
            None => Step::Element(inside.parse::<usize>().ok()?),
        };
        steps.push(step);
        rest = &after[end + 1..];
    }
    Some(steps)
}

/// The text a QUOTED member name holds, read from just past its opening quote up to the
/// closing one — with a quote or a backslash inside it escaped by a backslash — together with
/// the rest of the path past that quote.
fn unescaped(quoted: &str) -> Option<(String, &str)> {
    let mut named = String::new();
    let mut characters = quoted.char_indices();
    while let Some((at, character)) = characters.next() {
        match character {
            '"' => return Some((named, quoted.get(at + 1..).unwrap_or_default())),
            '\\' => named.push(characters.next()?.1),
            held => named.push(held),
        }
    }
    None
}

/// The value `steps` addresses inside `document`, and `None` where the document holds nothing
/// there.
fn walked<'held>(document: &'held Json, steps: &[Step]) -> Option<&'held Json> {
    let mut held = document;
    for step in steps {
        held = match step {
            Step::Member(named) => held.as_object()?.get(named)?,
            Step::Element(at) => held.as_array()?.get(*at)?,
        };
    }
    Some(held)
}

/// The TEXT one argument carries, or `None` for NULL.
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

    /// RULE: every JSON reading answers over the value its path addresses inside the document
    /// it is handed, and a scalar reading answers the value's own text rather than its JSON.
    ///
    /// Driven through the engine itself, so what is asserted is what a statement calling the
    /// reading computes. The rows differ along the reading called, the depth and the form of
    /// the path, the type of the value addressed, and whether the document holds anything
    /// there at all.
    #[test]
    fn every_json_reading_answers_over_the_value_its_path_addresses() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_json(&connection).expect("the readings must register");

        // (the expression, the text the engine answers for it)
        let cases: Vec<(&str, Option<&str>)> = vec![
            (
                r#"json_extract_scalar('{"user":{"id":42}}', '$.user.id')"#,
                Some("42"),
            ),
            (
                r#"json_extract_scalar('{"user":{"name":"ada"}}', '$.user.name')"#,
                Some("ada"),
            ),
            (
                r#"json_extract_scalar('{"ok":true}', '$.ok')"#,
                Some("true"),
            ),
            (
                r#"json_extract_scalar('{"a":[1,2]}', '$.a')"#,
                None,
            ),
            (
                r#"json_extract_scalar('{"a":[1,2]}', '$.a[1]')"#,
                Some("2"),
            ),
            (
                r#"json_extract_scalar('{"a b":7}', '$["a b"]')"#,
                Some("7"),
            ),
            (
                r#"json_extract_scalar('{"a":1}', '$.missing')"#,
                None,
            ),
            (
                r#"json_format(json_extract('{"a":[1,2]}', '$.a'))"#,
                Some("[1,2]"),
            ),
            (
                r#"json_format(json_parse('{"k":true}'))"#,
                Some(r#"{"k":true}"#),
            ),
            (
                r#"json_format(json_parse('{ "k" : true }'))"#,
                Some(r#"{"k":true}"#),
            ),
            (r#"json_extract('{"a":1}', '$')"#, Some(r#"{"a":1}"#)),
            // A string scalar is carried as its own text, and written back out as the JSON
            // value it stands for.
            (r#"json_extract('{"a":"x"}', '$.a')"#, Some("x")),
            (r#"json_format(json_extract('{"a":"x"}', '$.a'))"#, Some(r#""x""#)),
            // The quoted member form, which is what admits a key carrying a point or a space.
            (r#"json_extract('{"a.b":"x"}', '$."a.b"')"#, Some("x")),
            (r#"json_extract('{"ok":false}', '$.ok')"#, Some("false")),
            (r#"json_size('{"a":[1,2,3]}', '$.a')"#, Some("3")),
            (r#"json_size('{"a":1}', '$.a')"#, Some("0")),
            (r#"json_array_length('[1,2,3]')"#, Some("3")),
            (r#"json_array_contains('[1,2,3]', 2)"#, Some("1")),
            (r#"json_array_contains('[1,2,3]', 9)"#, Some("0")),
            (r#"is_json_scalar('1')"#, Some("1")),
            (r#"is_json_scalar('[1]')"#, Some("0")),
            ("json_extract(NULL, '$')", None),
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

    /// RULE: text that is no JSON document, and a path that is no JSON path, are refused in the
    /// words of their class rather than answered as nothing found.
    #[test]
    fn text_that_is_no_document_and_a_path_that_is_no_path_are_refused() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_json(&connection).expect("the readings must register");

        for expression in [
            "json_parse('{not json}')",
            r#"json_extract('{"a":1}', 'a')"#,
            r#"json_extract('{"a":1}', '$.')"#,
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
