// SPDX-License-Identifier: CC0-1.0

//! The JSON operators of the PostgreSQL wire whose answer the embedded engine words
//! differently: `<document> ->> <key>` and the path forms `<document> #> <path>` and
//! `<document> #>> <path>`.
//!
//! PostgreSQL defines them in "JSON Functions and Operators":
//!
//! * `->>` "extracts JSON object field … as text", and the type it answers with is `text`
//!   whatever the field HOLDS — `3` comes back as the three characters `3`, not as a number;
//! * `#>` "extracts JSON sub-object at the specified path" and `#>>` "extracts JSON sub-object
//!   at the specified path as text", where "the path … is given as a text array" (`'{a,b}'`);
//! * `@>` "does the first JSON value contain the second" and `<@` is the same question the
//!   other way round, under the containment rules the manual states ("jsonb Containment and
//!   Existence");
//! * a cast to `jsonb` stores "a decomposed binary format", which is the value NORMALISED: "it
//!   does not preserve the order of object keys", "nor … duplicate object keys" — "the last
//!   value is kept" — and the value is printed back in that form. A cast to `json`, which
//!   "stores an exact copy of the input text", normalises nothing and is left alone.
//!
//! The embedded engine has the single-key operators (`->`, `->>`, SQLite's own JSON support)
//! but no path form, and its `->>` answers "an SQL TEXT, INTEGER, or REAL value" — the value's
//! own type rather than text. So:
//!
//! * the PATH is written as the chain of single-key reads it is: every element but the last is a
//!   `->`, which the engine answers the sub-object with exactly as PostgreSQL does;
//! * every read AS TEXT — the last step of a `#>>`, and a `->>` the client wrote — becomes a
//!   call of [`JSONB_TEXT_FUNCTION`], which answers the text PostgreSQL answers with, so the
//!   column a client reads is described as `text` and carries the value's text form;
//! * a CONTAINMENT question becomes a call of [`JSONB_CONTAINS_FUNCTION`], which the engine has
//!   no operator for at all.
//!
//! The document itself is read by the maintained JSON reader this workspace already parses
//! documents with ([`::serde_json`]), so nothing here walks a document by hand, and a path this
//! cannot read (one an expression computes rather than a literal) is handed to the engine as the
//! client wrote it.

use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use sqlparser::ast::{BinaryOperator, Expr};

use super::super::sql_engine::{EngineError, EngineErrorKind};
use super::{failed, parsed};

/// The function a read AS TEXT is answered by: `pg_jsonb_text(<document>, <key>, …)`, whose
/// keys are the path from the document to the value.
pub const JSONB_TEXT_FUNCTION: &str = "pg_jsonb_text";

/// The function a containment question is answered by:
/// `pg_jsonb_contains(<document>, <candidate>)`, which is `@>` and — with its operands the
/// other way round — `<@`.
pub const JSONB_CONTAINS_FUNCTION: &str = "pg_jsonb_contains";

/// The function a value cast to `jsonb` is NORMALISED by: `pg_jsonb(<value>)`.
pub const JSONB_FUNCTION: &str = "pg_jsonb";

/// Whether `function` is one of them.
#[must_use]
pub fn is_jsonb_function(function: &str) -> bool {
    [JSONB_TEXT_FUNCTION, JSONB_CONTAINS_FUNCTION, JSONB_FUNCTION]
        .iter()
        .any(|known| function.eq_ignore_ascii_case(known))
}

/// The type the wire reports for a column one of them produced: `text` for a read as text,
/// `boolean` for the containment question, which is a predicate, and `jsonb` for the value
/// itself.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    if function.eq_ignore_ascii_case(JSONB_TEXT_FUNCTION) {
        return Some("text");
    }
    if function.eq_ignore_ascii_case(JSONB_CONTAINS_FUNCTION) {
        return Some("boolean");
    }
    function
        .eq_ignore_ascii_case(JSONB_FUNCTION)
        .then_some("jsonb")
}

/// How many keys one path may carry: a bound of this pass, well past any document a client
/// nests by hand, so no statement can make it render a chain without limit.
const MAX_PATH_KEYS: usize = 32;

/// How many values of one statement the write pass below normalises, and how many BYTES of
/// statement it reads: the bounds the pass that holds an exact-decimal column's values to its
/// declaration reads a statement under ([`super::super::exact_columns`]).
const MAX_NORMALISED_VALUES: usize = 1_024;
const MAX_REWRITTEN_BYTES: usize = 64 * 1024;

/// The type whose stored value is the NORMALISED one; see this module's own notes.
const JSONB_TYPE: &str = "jsonb";

/// The statement `sql` with every value it writes for a column declared `jsonb` passed through
/// [`JSONB_FUNCTION`], or `None` for a statement that writes none — which is handed to the
/// engine exactly as it stood.
///
/// A `jsonb` column stores "a decomposed binary format", so what the column HOLDS is the
/// normalised value and not the text the client wrote: the normalisation belongs to the WRITE,
/// which is why it is put in the statement here rather than onto every read of the column.
/// Only a session on the PostgreSQL wire has the type at all.
///
/// The statements read, and the values of them that are wrapped, are the ones the exact-column
/// pass reads ([`super::super::exact_columns::held_exactly`]): the value a statement writes for
/// a NAMED column, whether the client wrote it as a literal or bound it as a parameter.
#[must_use]
pub fn normalised_writes(
    database: &super::super::sql_engine::InstanceDatabase,
    facts: &super::super::wire_session::SessionFacts,
    target: &str,
    sql: &str,
) -> Option<String> {
    if facts.wire != super::super::EngineWire::Postgres || sql.len() > MAX_REWRITTEN_BYTES {
        return None;
    }
    let mut statement = super::super::mysql_columns::one_statement(sql)?;
    let written = super::super::mysql_strict_mode::written_table(&statement)?;
    let declared = super::super::mysql_columns::declared(database, facts, target, &written);
    if !declared
        .iter()
        .any(|column| column.declared_type.trim().eq_ignore_ascii_case(JSONB_TYPE))
    {
        return None;
    }
    let mut wrapped = 0usize;
    super::super::mysql_strict_mode::written_values(
        &mut statement,
        &declared,
        |column, _, value| {
            if wrapped >= MAX_NORMALISED_VALUES
                || !column.declared_type.trim().eq_ignore_ascii_case(JSONB_TYPE)
            {
                return Ok(());
            }
            // A value already passed through the function, and one that is SQL NULL, stay as
            // they are: a document is normalised once.
            if is_already_normalised(value) {
                return Ok(());
            }
            if let Some(call) = super::call(JSONB_FUNCTION, &[value.to_string()]) {
                *value = call;
                wrapped += 1;
            }
            Ok(())
        },
    )
    .ok()?;
    (wrapped > 0).then(|| statement.to_string())
}

/// Whether `value` is one this pass leaves exactly as it stood: SQL NULL, a `DEFAULT`, and a
/// value already passed through the function.
fn is_already_normalised(value: &Expr) -> bool {
    match value {
        Expr::Value(written) => matches!(
            written.value,
            ::sqlparser::ast::Value::Null | ::sqlparser::ast::Value::Boolean(_)
        ),
        Expr::Function(function) => is_jsonb_function(&function.name.to_string()),
        Expr::Identifier(name) => name.value.eq_ignore_ascii_case("DEFAULT"),
        _ => false,
    }
}

/// `<document> ->> <key>`, `<document> #> <path>` and `<document> #>> <path>` as the engine
/// serves them, or `None` for every other expression.
#[must_use]
pub fn rewritten(expr: &Expr) -> Option<Expr> {
    // A value cast to the type is the value NORMALISED, which is what that type stores.
    if let Expr::Cast {
        expr: value,
        data_type: ::sqlparser::ast::DataType::JSONB,
        ..
    } = expr
    {
        return super::call(JSONB_FUNCTION, &[value.to_string()]);
    }
    let Expr::BinaryOp { left, op, right } = expr else {
        return None;
    };
    match op {
        // A read as text, whose key is whatever the client wrote there: the function takes it
        // as the argument it is, so a key an expression computes is read too.
        BinaryOperator::LongArrow => {
            super::call(JSONB_TEXT_FUNCTION, &[left.to_string(), right.to_string()])
        }
        // A path read as a sub-object: the chain of single-key reads the engine defines.
        BinaryOperator::HashArrow => {
            let path = path_keys(right)?;
            let mut written = left.to_string();
            for key in &path {
                written = format!("{written} -> {key}");
            }
            parsed(&written)
        }
        // ... and a path read as text: the same chain, with the whole path handed to the
        // function, which answers the text of the value at its end.
        BinaryOperator::HashLongArrow => {
            let path = path_keys(right)?;
            let mut arguments = vec![left.to_string()];
            arguments.extend(path);
            super::call(JSONB_TEXT_FUNCTION, &arguments)
        }
        // The containment question, which the engine has no operator for: `<@` is the same
        // question with its operands the other way round, as PostgreSQL defines it.
        BinaryOperator::AtArrow => super::call(
            JSONB_CONTAINS_FUNCTION,
            &[left.to_string(), right.to_string()],
        ),
        BinaryOperator::ArrowAt => super::call(
            JSONB_CONTAINS_FUNCTION,
            &[right.to_string(), left.to_string()],
        ),
        _ => None,
    }
}

/// The keys of the PATH `expr` states, each already written as the key the engine reads it by:
/// a text literal, or a number for an array index.
///
/// The forms read are the ones a client writes a path in: the text array literal PostgreSQL
/// documents (`'{a,b}'`, "Array Input and Output Syntax") and the array the statement
/// constructs (`ARRAY['a','b']`). `None` for a path this does not read — one an expression or a
/// parameter carries — for an empty path, which reads nothing, and for one longer than
/// [`MAX_PATH_KEYS`].
fn path_keys(expr: &Expr) -> Option<Vec<String>> {
    use sqlparser::ast::Value;

    let written: Vec<String> = match expr {
        Expr::Nested(inner) => return path_keys(inner),
        Expr::Value(value) => match &value.value {
            Value::SingleQuotedString(text) => super::quantified::array_elements(text)
                .into_iter()
                .collect::<Option<Vec<String>>>()?,
            _ => return None,
        },
        Expr::Array(array) => array
            .elem
            .iter()
            .map(|element| match element {
                Expr::Value(value) => match &value.value {
                    Value::SingleQuotedString(text) => Some(text.clone()),
                    Value::Number(number, _) => Some(number.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Option<Vec<String>>>()?,
        _ => return None,
    };
    if written.is_empty() || written.len() > MAX_PATH_KEYS {
        return None;
    }
    Some(written.iter().map(|key| key_of(key.as_str())).collect())
}

/// One path key as the engine reads it: a whole number is an ARRAY INDEX, which both engines
/// take as a number, and everything else is an object key, written as the text literal it is.
fn key_of(key: &str) -> String {
    match key.parse::<i64>() {
        Ok(index) => index.to_string(),
        Err(_) => super::text_literal(key),
    }
}

/// Register the functions on `conn`.
pub fn register_jsonb_functions(conn: &Connection) -> Result<(), EngineError> {
    conn.create_scalar_function(
        JSONB_FUNCTION,
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |context| {
            let written = match context.get_raw(0) {
                ValueRef::Null => return Ok(None),
                other => text_of(other),
            };
            let document: ::serde_json::Value =
                ::serde_json::from_str(written.trim()).map_err(|_| malformed())?;
            Ok(Some(normalised(&document)))
        },
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))?;
    conn.create_scalar_function(
        JSONB_CONTAINS_FUNCTION,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |context| {
            let read = |index: usize| -> rusqlite::Result<Option<::serde_json::Value>> {
                match context.get_raw(index) {
                    ValueRef::Null => Ok(None),
                    other => {
                        let written = text_of(other);
                        ::serde_json::from_str(written.trim())
                            .map(Some)
                            .map_err(|_| malformed())
                    }
                }
            };
            let (Some(document), Some(candidate)) = (read(0)?, read(1)?) else {
                return Ok(None);
            };
            // The question is answered under a BUDGET: the array/array case asks it of every
            // pair of elements, so what bounds the work is the number of pairs it may ask
            // about and not the size of either document.
            let mut budget = MAX_CONTAINMENT_COMPARISONS;
            match contains(&document, &candidate, &mut budget) {
                Some(held) => Ok(Some(i64::from(held))),
                None => Err(failed(format!(
                    "the containment question asked for more than this endpoint serves \
                     ({MAX_CONTAINMENT_COMPARISONS} comparisons)"
                ))),
            }
        },
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))?;
    conn.create_scalar_function(
        JSONB_TEXT_FUNCTION,
        // Variadic: the document and however many keys the path carries.
        -1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |context| {
            if context.len() < 2 {
                return Err(failed(format!(
                    "{JSONB_TEXT_FUNCTION}() takes a document and at least one key"
                )));
            }
            let document = match context.get_raw(0) {
                ValueRef::Null => return Ok(None),
                other => text_of(other),
            };
            let mut keys: Vec<String> = Vec::new();
            for index in 1..context.len() {
                match context.get_raw(index) {
                    // A key that is SQL NULL reads nothing, as PostgreSQL answers NULL for
                    // one.
                    ValueRef::Null => return Ok(None),
                    other => keys.push(text_of(other)),
                }
            }
            at_path(&document, &keys)
        },
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// `document` in the form the `jsonb` type PRINTS a value in: the keys of an object in the
/// order that type holds them, one space after each `:` and each `,`, and every value rendered
/// by the JSON writer this workspace renders documents with.
///
/// The ORDER is the type's own: "jsonb … sorts object keys … by length and then bytewise"
/// ("jsonb Indexing" and the type's own note on ordering), which is the order a client reads
/// them back in. Duplicate keys are already resolved by the reading — "the last value is kept"
/// — so what is rendered here carries one value per key.
fn normalised(document: &::serde_json::Value) -> String {
    use ::serde_json::Value;

    match document {
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_by(|left, right| {
                left.len()
                    .cmp(&right.len())
                    .then_with(|| left.as_bytes().cmp(right.as_bytes()))
            });
            let written: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}: {}",
                        Value::String(key.clone()),
                        normalised(&fields[key])
                    )
                })
                .collect();
            format!("{{{}}}", written.join(", "))
        }
        Value::Array(elements) => {
            let written: Vec<String> = elements.iter().map(normalised).collect();
            format!("[{}]", written.join(", "))
        }
        scalar => scalar.to_string(),
    }
}

/// How many pairs of values ONE containment question may be asked about: a bound of this
/// endpoint, well past any document a client nests by hand, so no pair of documents can make
/// the question cost without limit — the array/array case asks it of every pair of elements.
const MAX_CONTAINMENT_COMPARISONS: u32 = 100_000;

/// Whether `document` CONTAINS `candidate`, under the rules PostgreSQL states for the question
/// ("jsonb Containment and Existence"):
///
/// * an object contains an object when it carries every one of its keys and the value under
///   each of them contains the candidate's — "the containment is nested";
/// * an array contains an array when every element of the candidate is contained by some
///   element of it;
/// * "as a special exception …, an array … is considered to contain a primitive value" equal to
///   one of its elements;
/// * every other pair is contained exactly when the two values are equal.
///
/// `budget` is what the question has left to spend, one unit per pair of values it is asked
/// about; `None` is the answer where it ran out, which the caller reports as this endpoint's
/// own bound rather than as an answer.
fn contains(
    document: &::serde_json::Value,
    candidate: &::serde_json::Value,
    budget: &mut u32,
) -> Option<bool> {
    use ::serde_json::Value;

    *budget = budget.checked_sub(1)?;
    Some(match (document, candidate) {
        (Value::Object(held), Value::Object(wanted)) => {
            for (key, value) in wanted {
                let Some(held) = held.get(key) else {
                    return Some(false);
                };
                if !contains(held, value, budget)? {
                    return Some(false);
                }
            }
            true
        }
        (Value::Array(held), Value::Array(wanted)) => {
            for value in wanted {
                let mut any = false;
                for held in held {
                    if contains(held, value, budget)? {
                        any = true;
                        break;
                    }
                }
                if !any {
                    return Some(false);
                }
            }
            true
        }
        // The exception: a primitive value on the right is contained by an array that carries
        // it as an element.
        (Value::Array(held), value) => {
            let mut any = false;
            for held in held {
                if contains(held, value, budget)? {
                    any = true;
                    break;
                }
            }
            any
        }
        (held, wanted) => held == wanted,
    })
}

/// The TEXT of the value `keys` leads to in the document `written`, or `None` where the
/// document has no such value — which is the SQL NULL PostgreSQL answers for a key a document
/// does not carry.
///
/// A string value is its own characters, and every other value is its JSON form, which is what
/// "as text" answers for one: `3`, `true`, `null` and the rendering of a sub-object.
fn at_path(written: &str, keys: &[String]) -> rusqlite::Result<Option<String>> {
    let document: ::serde_json::Value =
        ::serde_json::from_str(written.trim()).map_err(|_| malformed())?;
    let mut at = &document;
    for key in keys {
        let next = match at {
            ::serde_json::Value::Object(fields) => fields.get(key.as_str()),
            ::serde_json::Value::Array(elements) => key
                .parse::<usize>()
                .ok()
                .and_then(|index| elements.get(index)),
            // A scalar carries no field at all, which reads nothing.
            _ => None,
        };
        match next {
            Some(next) => at = next,
            None => return Ok(None),
        }
    }
    Ok(match at {
        ::serde_json::Value::Null => None,
        ::serde_json::Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    })
}

/// What a client whose text is no document is told: the sentence PostgreSQL refuses one with,
/// which carries no part of the value — what is wrong with the text is a DETAIL of the refusal
/// there, and the class the wire reports is read off this sentence
/// ([`super::super::sql_engine::INVALID_JSON_TEXT`]).
fn malformed() -> ::rusqlite::Error {
    failed(super::super::sql_engine::INVALID_JSON_TEXT.to_string())
}

/// One value as the text it carries, as the functions beside this read one.
fn text_of(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).trim().to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the read table: the case, the statement and the statement the engine serves
    /// it by.
    type ReadRow<'a> = (&'a str, &'a str, Option<&'a str>);

    /// One row of the path table: the case, the keys of the path, and the text at its end.
    type PathRow<'a> = (&'a str, &'a [&'a str], Option<&'a str>);

    /// One row of the value table: the case, the document and the value the type stores.
    type ValueRow<'a> = (&'a str, &'a str, &'a str);

    /// RULE: a read as text becomes the call that answers the text of the value, and a path
    /// read as a sub-object becomes the chain of single-key reads it is.
    ///
    /// The rows span what the rule generalises over: which operator it is, how long the path is,
    /// whether a key is an object field or an array index, the form the path was written in, and
    /// a path this does not read.
    #[test]
    fn each_json_read_becomes_what_the_engine_serves_it_by() {
        let rows: &[ReadRow<'_>] = &[
            (
                "a field read as text",
                "SELECT doc ->> 'a' FROM t",
                Some("SELECT pg_jsonb_text(doc, 'a') FROM t"),
            ),
            (
                "a field read as a sub-object, which the engine answers itself",
                "SELECT doc -> 'a' FROM t",
                None,
            ),
            (
                "a path of two keys, read as a sub-object",
                "SELECT doc #> '{a,b}' FROM t",
                Some("SELECT doc -> 'a' -> 'b' FROM t"),
            ),
            (
                "the same path, read as text",
                "SELECT doc #>> '{a,b}' FROM t",
                Some("SELECT pg_jsonb_text(doc, 'a', 'b') FROM t"),
            ),
            (
                "a path of one key",
                "SELECT doc #>> '{a}' FROM t",
                Some("SELECT pg_jsonb_text(doc, 'a') FROM t"),
            ),
            (
                "a path through an array index",
                "SELECT doc #>> '{items,0,name}' FROM t",
                Some("SELECT pg_jsonb_text(doc, 'items', 0, 'name') FROM t"),
            ),
            (
                "a path the statement constructs",
                "SELECT doc #>> ARRAY['a','b'] FROM t",
                Some("SELECT pg_jsonb_text(doc, 'a', 'b') FROM t"),
            ),
            (
                "a key carrying the separator, which only a quoted element can hold",
                "SELECT doc #>> '{\"a,b\"}' FROM t",
                Some("SELECT pg_jsonb_text(doc, 'a,b') FROM t"),
            ),
            (
                "a path a parameter carries, which is the engine's to answer",
                "SELECT doc #>> $1 FROM t",
                None,
            ),
            (
                // The key of a `->>` is an argument of the call, so a key the statement
                // computes is read too.
                "a key a parameter carries",
                "SELECT doc ->> $1 FROM t",
                Some("SELECT pg_jsonb_text(doc, $1) FROM t"),
            ),
            ("a statement carrying no JSON read", "SELECT a FROM t", None),
        ];
        for (case, sql, expected) in rows {
            let rewritten = super::super::postgres_expressions(
                super::super::super::EngineWire::Postgres,
                sql,
            );
            assert_eq!(
                rewritten.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {rewritten:?}"
            );
        }
    }

    /// RULE: the value a path leads to is answered as the TEXT PostgreSQL answers it as — a
    /// string's own characters, and every other value's JSON form — and a path the document
    /// does not carry answers nothing.
    ///
    /// The rows span what the rule generalises over: the kind of value at the end of the path
    /// (string, number, boolean, null, object, array), the depth of the path, an array index,
    /// and a key the document has not got.
    #[test]
    fn the_text_of_a_value_is_what_postgresql_answers_for_it() {
        let document = r#"{"a":"x","n":2,"deep":{"c":3},"flag":true,"nothing":null,
             "items":[{"name":"first"},{"name":"second"}]}"#;
        let rows: &[PathRow<'_>] = &[
            ("a string field", &["a"], Some("x")),
            ("a number field", &["n"], Some("2")),
            ("a boolean field", &["flag"], Some("true")),
            ("a null field", &["nothing"], None),
            ("a nested field", &["deep", "c"], Some("3")),
            ("an object field", &["deep"], Some("{\"c\":3}")),
            ("a field through an array index", &["items", "1", "name"], Some("second")),
            ("a key the document has not got", &["missing"], None),
            ("a path through a scalar", &["a", "b"], None),
            ("an index past the array", &["items", "9"], None),
        ];
        for (case, keys, expected) in rows {
            let keys: Vec<String> = keys.iter().map(|key| (*key).to_string()).collect();
            let found = at_path(document, &keys).expect("the document is read");
            assert_eq!(
                found.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
        // A document that is no JSON at all is the engine's own refusal, as a cast of such
        // text to the type is on PostgreSQL.
        assert!(
            at_path("not a document", &["a".to_string()]).is_err(),
            "text that is no document must be refused"
        );
    }

    /// RULE: a value cast to `jsonb` is the value that type STORES: one value per key, the keys
    /// in the order the type holds them, printed in that type's own form.
    ///
    /// The rows span what the rule generalises over: a duplicate key, the key order, the kinds
    /// of value a document carries, and nesting.
    #[test]
    fn a_value_cast_to_jsonb_is_the_value_that_type_stores() {
        let rows: &[ValueRow<'_>] = &[
            (
                "a duplicate key, of which the last value is kept, and keys in order",
                r#"{"k":1,"k":2,"a":[true,null]}"#,
                r#"{"a": [true, null], "k": 2}"#,
            ),
            (
                "keys sorted by length and then bytewise",
                r#"{"bb":1,"c":2,"a":3}"#,
                r#"{"a": 3, "c": 2, "bb": 1}"#,
            ),
            ("an array of scalars", "[3,1,2]", "[3, 1, 2]"),
            (
                "a nested document",
                r#"{"b":{"y":1,"x":[1,{"n":null}]}}"#,
                r#"{"b": {"x": [1, {"n": null}], "y": 1}}"#,
            ),
            ("a scalar", "42", "42"),
            ("a string", r#""x""#, r#""x""#),
            ("an empty object", "{}", "{}"),
            ("an empty array", "[]", "[]"),
        ];
        for (case, written, expected) in rows {
            let document: ::serde_json::Value =
                ::serde_json::from_str(written).expect("the document is JSON");
            let found = normalised(&document);
            assert_eq!(
                found, *expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }

    /// One row of the containment table: the case, the document, the candidate, and whether the
    /// document contains it.
    type ContainmentRow<'a> = (&'a str, &'a str, &'a str, bool);

    /// RULE: containment is nested — an object contains an object whose every key it carries
    /// with a contained value, an array contains an array whose every element it contains, and
    /// an array contains a primitive value it carries as an element.
    ///
    /// The rows span what the rule generalises over: the kinds of the two values, nesting, the
    /// array exception, and the pairs that are not contained.
    #[test]
    fn containment_is_the_question_postgresql_defines() {
        let rows: &[ContainmentRow<'_>] = &[
            ("an object key and value", r#"{"a":1,"b":2}"#, r#"{"a":1}"#, true),
            ("a key with another value", r#"{"a":1}"#, r#"{"a":2}"#, false),
            ("a key the object has not got", r#"{"a":1}"#, r#"{"c":1}"#, false),
            ("every key of the candidate", r#"{"a":1,"b":2}"#, r#"{"a":1,"b":2}"#, true),
            (
                "a nested object, which is contained in turn",
                r#"{"a":{"b":1,"c":2}}"#,
                r#"{"a":{"b":1}}"#,
                true,
            ),
            (
                "a nested object with another value",
                r#"{"a":{"b":1}}"#,
                r#"{"a":{"b":9}}"#,
                false,
            ),
            ("elements of an array", r#"[1,2,3]"#, r#"[3,1]"#, true),
            ("an element the array has not got", r#"[1,2,3]"#, r#"[4]"#, false),
            // "an array ... is considered to contain a primitive value".
            ("a primitive value an array carries", r#"[1,2,3]"#, "3", true),
            ("a primitive value it does not", r#"[1,2,3]"#, "9", false),
            ("two equal primitives", "3", "3", true),
            ("two different primitives", "3", "4", false),
            ("an object against an array", r#"{"a":1}"#, r#"[1]"#, false),
            ("an array of objects", r#"[{"a":1},{"b":2}]"#, r#"[{"a":1}]"#, true),
        ];
        for (case, document, candidate, expected) in rows {
            let document: ::serde_json::Value =
                ::serde_json::from_str(document).expect("the document is JSON");
            let candidate: ::serde_json::Value =
                ::serde_json::from_str(candidate).expect("the candidate is JSON");
            let mut budget = MAX_CONTAINMENT_COMPARISONS;
            let found = contains(&document, &candidate, &mut budget);
            assert_eq!(
                found,
                Some(*expected),
                "case {case:?}: expected {expected}, got {found:?}"
            );
        }
        // A question that asks for more pairs than the endpoint serves is answered by the
        // bound rather than by a search without limit.
        let document: ::serde_json::Value =
            ::serde_json::from_str("[[1,2,3],[1,2,3],[1,2,3]]").expect("the document is JSON");
        let candidate = document.clone();
        let mut budget = 2;
        assert_eq!(
            contains(&document, &candidate, &mut budget),
            None,
            "a question past the budget must answer the bound"
        );
    }
}
