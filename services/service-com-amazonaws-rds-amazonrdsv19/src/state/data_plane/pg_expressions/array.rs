// SPDX-License-Identifier: CC0-1.0

//! The ARRAY forms of the PostgreSQL wire: the constructor, a subscript of one, the
//! concatenation of one, and the length of one of its dimensions.
//!
//! PostgreSQL defines them in "Arrays":
//!
//! * `ARRAY[<expression>, …]` is an array VALUE built out of the expressions it names, and
//!   `ARRAY[[…],[…]]` the multidimensional one built out of arrays ("Array Value Input");
//! * a subscript reads one element, and "array subscript numbers are written within square
//!   brackets … by default PostgreSQL uses a one-based numbering convention", while
//!   "subscripting an array outside its bounds … yields a null result" rather than an error
//!   ("Accessing Arrays");
//! * `||` concatenates: "the concatenation operator allows a single element to be pushed onto
//!   the beginning or end of a one-dimensional array", and two arrays onto each other
//!   ("Modifying Arrays");
//! * `array_length(<array>, <dimension>)` "returns the length of the requested array
//!   dimension" ("Array Functions and Operators"), and answers nothing — SQL NULL — for a
//!   dimension the array does not have, an empty array included.
//!
//! It is the vocabulary an application reads an array column with and the one every driver
//! binds a list of values through (`id = ANY($1)`, which the quantified comparison beside this
//! answers — [`super::quantified`]), so an endpoint that could not read the constructor would
//! refuse ordinary application SQL.
//!
//! The embedded engine has no array type and no such grammar, so each form is rewritten into a
//! call of a function this server registers on the engine's connection ([`rewritten`]) and the
//! engine computes it like any other expression. An array VALUE is carried in the text form
//! PostgreSQL writes one in (`{1,2,3}`, "Array Input and Output Syntax"), which is the form the
//! wire sends a client and the form the quantified comparison beside this already reads an
//! array out of — so one array value has ONE representation in this plane whichever form
//! produced it.
//!
//! What a client decodes such a column with is the array of its ELEMENTS' own type
//! ([`array_column_type`]), because the engine types a value and not a column: an array of
//! whole numbers is described as an array of integers, one of fractions as an array of
//! floating-point numbers, and anything else as an array of text.
//!
//! The rewriting runs in a pass of its OWN, after every other form of this module
//! ([`super::postgres_expressions`]): two of them read an array CONSTRUCTOR as part of their
//! own form — a comparison quantified over one takes its elements as arguments
//! ([`super::quantified`]), and a JSON path written as one takes them as the path's keys
//! ([`super::jsonb`]) — and the visitor reaches an expression's operands before the expression
//! itself, so a constructor rewritten in the first pass would be gone before the form that
//! reads it is reached.
//!
//! One deliberate difference from a PostgreSQL server, which types the whole expression before
//! it runs: a subscript of a MULTIDIMENSIONAL array answers that inner dimension's own array
//! rather than nothing, so a chain of subscripts (`<array>[2][3]`) reads an element of it. The
//! chain is what an application writes; the single subscript of a multidimensional array is
//! what PostgreSQL answers NULL for, and nothing can tell the two apart once each subscript is
//! a call of its own.

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::{Value, ValueRef};
use rusqlite::Connection;
use sqlparser::ast::{
    AccessExpr, BinaryOperator, Expr, FunctionArg, FunctionArgExpr, FunctionArguments, Subscript,
};

use super::super::sql_engine::{EngineError, EngineErrorKind};
use super::{call, failed};

/// The function an array CONSTRUCTOR is built by: `pg_array(<element>, …)`, whose arguments are
/// the elements themselves, since the engine can evaluate each one.
pub const ARRAY_FUNCTION: &str = "pg_array";

/// The function a SUBSCRIPT is read by: `pg_array_subscript(<array>, <index>)`.
pub const SUBSCRIPT_FUNCTION: &str = "pg_array_subscript";

/// The function a CONCATENATION is computed by: `pg_array_concat(<left>, <right>)`.
pub const CONCAT_FUNCTION: &str = "pg_array_concat";

/// The function one DIMENSION's length is answered by:
/// `pg_array_length(<array>, <dimension>)`.
pub const LENGTH_FUNCTION: &str = "pg_array_length";

/// The function PostgreSQL spells the length as, which is what a client calls.
const SOURCE_LENGTH_FUNCTION: &str = "array_length";

/// How many dimensions an array may have: "arrays … are limited to 6 dimensions" (PostgreSQL,
/// `MAXDIM`), which is what bounds the walk a dimension's length is read by.
const MAX_DIMENSIONS: i64 = 6;

/// How many elements one array this endpoint builds may carry. A bound of this endpoint, well
/// past the lists a statement constructs or a concatenation grows, so no statement can make the
/// rendering below build a value without limit; what a value may COST beyond it is the engine's
/// own ceiling on one value (`super::super::sql_engine::MAX_VALUE_BYTES`).
const MAX_ELEMENTS: usize = 100_000;

/// Whether `function` is one of the four.
#[must_use]
pub fn is_array_function(function: &str) -> bool {
    [
        ARRAY_FUNCTION,
        SUBSCRIPT_FUNCTION,
        CONCAT_FUNCTION,
        LENGTH_FUNCTION,
    ]
    .iter()
    .any(|known| function.eq_ignore_ascii_case(known))
}

/// The type the wire reports for a column one of them produced, where that type is the same
/// whatever the value is: `array_length` "returns … integer", and PostgreSQL answers an
/// `integer` for it.
///
/// The three that answer an ARRAY are typed from the VALUE instead ([`array_column_type`]),
/// because the type of an array is the array of its elements' type and the engine holds no
/// declaration to read it from.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    function
        .eq_ignore_ascii_case(LENGTH_FUNCTION)
        .then_some("integer")
}

/// The type a computed column that is a call of one of the ARRAY-valued functions is described
/// under: the array of the type its elements hold, read off the value `written` carries.
///
/// `None` for every other function, which leaves the column to the type of the value the engine
/// holds (`super::super::sql_engine`'s own reading).
#[must_use]
pub fn array_column_type(function: &str, written: &str) -> Option<&'static str> {
    if !([ARRAY_FUNCTION, SUBSCRIPT_FUNCTION, CONCAT_FUNCTION]
        .iter()
        .any(|known| function.eq_ignore_ascii_case(known)))
    {
        return None;
    }
    // A subscript answers an ELEMENT, which is an array only where the array it read was
    // multidimensional: a value that is no array's text is no array column.
    let elements = braced(written)?;
    Some(element_type_of(elements))
}

/// The array type the elements `written` carries are held in: whole numbers are integers,
/// numbers with a fraction or an exponent are floating-point, and everything else is text —
/// read over every LEAF of the value, so a multidimensional array is typed by its own elements.
///
/// The walk is bounded in BOTH directions a value can grow, so the type of a value a client
/// bound or a statement computed cannot cost more than this endpoint serves: every node it
/// reaches counts against [`MAX_ELEMENTS`], and a dimension deeper than the
/// [`MAX_DIMENSIONS`] PostgreSQL allows is not walked at all. Past either bound the value is
/// typed as an array of text, which is the type that says least about its elements. The bound on
/// the depth is also what keeps the cost LINEAR in the value's length: each level reads only its
/// own dimension's text, which is shorter than the one that carries it.
fn element_type_of(written: &str) -> &'static str {
    let mut integers = true;
    let mut numbers = true;
    let mut leaves = 0usize;
    let mut reached = 0usize;
    // Each entry is one dimension's own text and how deep that dimension sits.
    let mut pending: Vec<(String, i64)> = vec![(written.to_string(), 1)];
    while let Some((next, depth)) = pending.pop() {
        for element in super::quantified::array_elements(&next) {
            let Some(element) = element else {
                continue;
            };
            reached += 1;
            if reached > MAX_ELEMENTS {
                return "text[]";
            }
            if braced(&element).is_some() {
                if depth >= MAX_DIMENSIONS {
                    return "text[]";
                }
                pending.push((element, depth + 1));
                continue;
            }
            leaves += 1;
            if element.trim().parse::<i64>().is_err() {
                integers = false;
            }
            if element.trim().parse::<f64>().is_err() {
                numbers = false;
            }
        }
    }
    if leaves == 0 {
        return "text[]";
    }
    if integers {
        "bigint[]"
    } else if numbers {
        "double precision[]"
    } else {
        "text[]"
    }
}

/// `written` where it is an array's own text — "the external text representation of an array
/// value consists of items … surrounded by curly braces" — and `None` for text that is no
/// array's.
fn braced(written: &str) -> Option<&str> {
    let body = written.trim();
    (body.starts_with('{') && body.ends_with('}')).then_some(body)
}

/// The array form `expr` is, as the call this server computes it by, or `None` for every other
/// expression — which is left exactly as the client wrote it.
#[must_use]
pub(super) fn rewritten(expr: &Expr) -> Option<Expr> {
    match expr {
        // The CONSTRUCTOR: the elements are passed as the arguments they are, since the engine
        // evaluates each one. An element that is itself a constructor is rewritten in its turn,
        // and the function composes the dimension its value carries.
        Expr::Array(array) => {
            let arguments: Vec<String> = array.elem.iter().map(ToString::to_string).collect();
            call(ARRAY_FUNCTION, &arguments)
        }
        // A SUBSCRIPT, read as the chain of single-element reads it is.
        Expr::CompoundFieldAccess { root, access_chain } => {
            let mut read = (**root).clone();
            for access in access_chain {
                let AccessExpr::Subscript(Subscript::Index { index }) = access else {
                    // A slice, and a field read of a composite value: neither is a form this
                    // serves, so the expression is left as the client wrote it.
                    return None;
                };
                read = call(
                    SUBSCRIPT_FUNCTION,
                    &[read.to_string(), index.to_string()],
                )?;
            }
            Some(read)
        }
        // CONCATENATION, where one side is evidently an array: `||` is also the string
        // operator, which the engine has, so only an operand the STATEMENT shows to be an
        // array makes this the array operator.
        Expr::BinaryOp {
            left,
            op: BinaryOperator::StringConcat,
            right,
        } if is_an_array_expression(left) || is_an_array_expression(right) => call(
            CONCAT_FUNCTION,
            &[left.to_string(), right.to_string()],
        ),
        // The LENGTH of one dimension, which the engine has no function for.
        Expr::Function(function)
            if function
                .name
                .to_string()
                .trim()
                .eq_ignore_ascii_case(SOURCE_LENGTH_FUNCTION) =>
        {
            let FunctionArguments::List(arguments) = &function.args else {
                return None;
            };
            let [FunctionArg::Unnamed(FunctionArgExpr::Expr(array)), FunctionArg::Unnamed(FunctionArgExpr::Expr(dimension))] =
                arguments.args.as_slice()
            else {
                return None;
            };
            call(
                LENGTH_FUNCTION,
                &[array.to_string(), dimension.to_string()],
            )
        }
        _ => None,
    }
}

/// Whether the STATEMENT shows `expr` to be an array: a constructor, one in parentheses, or a
/// call of one of the functions above that answers an array.
///
/// Decided from the statement's own text rather than from a type, because the engine types
/// nothing: what this cannot see to be an array is left to the engine's own `||`, which
/// concatenates strings.
fn is_an_array_expression(expr: &Expr) -> bool {
    match expr {
        Expr::Array(_) => true,
        Expr::Nested(inner) => is_an_array_expression(inner),
        Expr::Function(function) => [ARRAY_FUNCTION, CONCAT_FUNCTION]
            .iter()
            .any(|known| function.name.to_string().trim().eq_ignore_ascii_case(known)),
        _ => false,
    }
}

/// Register every function of this module on `conn`.
pub fn register_array_functions(conn: &Connection) -> Result<(), EngineError> {
    // The constructor: its arguments ARE the elements, each already evaluated by the engine.
    scalar(conn, ARRAY_FUNCTION, -1, |context| {
        let mut elements: Vec<Option<String>> = Vec::with_capacity(context.len());
        for index in 0..context.len() {
            elements.push(match context.get_raw(index) {
                ValueRef::Null => None,
                other => Some(text_of(other)),
            });
        }
        Ok(Value::Text(written_array(&elements)?))
    })?;
    // One element of an array, by its own 1-based subscript.
    scalar(conn, SUBSCRIPT_FUNCTION, 2, |context| {
        let Some((written, subscript)) = array_and_number(context, "subscript")? else {
            return Ok(Value::Null);
        };
        // "By default PostgreSQL uses a one-based numbering convention", and "subscripting an
        // array outside its bounds … yields a null result".
        let Some(position) = subscript
            .checked_sub(1)
            .and_then(|position| usize::try_from(position).ok())
        else {
            return Ok(Value::Null);
        };
        Ok(match super::quantified::array_elements(&written).get(position) {
            Some(Some(element)) => value_of(element),
            // The element the array holds is SQL NULL, and a subscript past its bounds: both
            // are a null result.
            Some(None) | None => Value::Null,
        })
    })?;
    // Concatenation: the elements of one side followed by the elements of the other, where a
    // side that is no array at all is the single element it is — which is how "a single
    // element is pushed onto the beginning or end of a one-dimensional array".
    //
    // Either operand being SQL NULL makes the whole concatenation null: nothing distinguishes
    // a null array from a null element once both reach the engine as SQL NULL.
    scalar(conn, CONCAT_FUNCTION, 2, |context| {
        if is_null(context, 0) || is_null(context, 1) {
            return Ok(Value::Null);
        }
        let mut elements = sides_elements(&text_of(context.get_raw(0)));
        elements.extend(sides_elements(&text_of(context.get_raw(1))));
        Ok(Value::Text(written_array(&elements)?))
    })?;
    // The length of one dimension.
    scalar(conn, LENGTH_FUNCTION, 2, |context| {
        let Some((written, dimension)) = array_and_number(context, "dimension")? else {
            return Ok(Value::Null);
        };
        Ok(dimension_length(&written, dimension))
    })
}

/// Whether the argument at `index` is SQL NULL.
fn is_null(context: &Context<'_>, index: usize) -> bool {
    matches!(context.get_raw(index), ValueRef::Null)
}

/// The array and the whole number a two-argument call of this module carries, or `None` where
/// either is SQL NULL — which every one of them answers SQL NULL for.
///
/// `named` is what the number IS, so a value that is no whole number is refused in the words
/// of the argument it was given for.
fn array_and_number(
    context: &Context<'_>,
    named: &str,
) -> rusqlite::Result<Option<(String, i64)>> {
    if is_null(context, 0) || is_null(context, 1) {
        return Ok(None);
    }
    let written = text_of(context.get_raw(0));
    let number = text_of(context.get_raw(1));
    let Some(number) = whole_number(&number) else {
        return Err(failed(format!(
            "array {named} must be a whole number, got \"{number}\""
        )));
    };
    Ok(Some((written, number)))
}

/// Define one function of this module on `conn`.
fn scalar<F>(conn: &Connection, name: &str, arguments: i32, body: F) -> Result<(), EngineError>
where
    F: Fn(&Context<'_>) -> rusqlite::Result<Value> + Send + 'static,
{
    conn.create_scalar_function(
        name,
        arguments,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        body,
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// The elements one SIDE of a concatenation carries: the array's own where its text is an
/// array's, and the one element it is where it is not.
fn sides_elements(written: &str) -> Vec<Option<String>> {
    if braced(written).is_some() {
        return super::quantified::array_elements(written);
    }
    vec![Some(written.to_string())]
}

/// The length of the `dimension`th dimension of the array `written`, or SQL NULL where the
/// array has no such dimension — "an empty array" among them, which has no dimensions at all.
fn dimension_length(written: &str, dimension: i64) -> Value {
    if !(1..=MAX_DIMENSIONS).contains(&dimension) || braced(written).is_none() {
        return Value::Null;
    }
    let elements = super::quantified::array_elements(written);
    if elements.is_empty() {
        return Value::Null;
    }
    if dimension == 1 {
        return i64::try_from(elements.len()).map_or(Value::Null, Value::Integer);
    }
    // A deeper dimension is the one its own elements carry, and only where every element of
    // this one is an array of it: "the array must be rectangular".
    let inner: Vec<&String> = elements.iter().flatten().collect();
    if inner.len() != elements.len() || inner.iter().any(|element| braced(element).is_none()) {
        return Value::Null;
    }
    let lengths: Vec<Value> = inner
        .iter()
        .map(|element| dimension_length(element, dimension - 1))
        .collect();
    let first = lengths.first().cloned().unwrap_or(Value::Null);
    if lengths.iter().any(|length| *length != first) {
        return Value::Null;
    }
    first
}

/// The elements `elements` carries, in the text form PostgreSQL writes an array value in:
/// "items … separated by commas and surrounded by curly braces".
fn written_array(elements: &[Option<String>]) -> rusqlite::Result<String> {
    if elements.len() > MAX_ELEMENTS {
        return Err(failed(format!(
            "the array carries more elements than this endpoint serves ({MAX_ELEMENTS})"
        )));
    }
    let items: Vec<String> = elements.iter().map(written_element).collect();
    Ok(format!("{{{}}}", items.join(",")))
}

/// One element as an array's text carries it: the null element written `NULL`, an element that
/// is itself an array written as its own braced form (which is how a dimension is written), and
/// every other element quoted where its text could not be read back unquoted — "you can add
/// double quotes around any element value", and you must where it is empty, carries a brace, a
/// comma, a quote, a backslash or whitespace, or spells the null element.
fn written_element(element: &Option<String>) -> String {
    let Some(element) = element else {
        return "NULL".to_string();
    };
    if braced(element).is_some() {
        return element.trim().to_string();
    }
    let needs_quotes = element.is_empty()
        || element.eq_ignore_ascii_case("null")
        || element
            .chars()
            .any(|character| "{},\"\\".contains(character) || character.is_whitespace());
    if !needs_quotes {
        return element.clone();
    }
    let escaped: String = element
        .chars()
        .flat_map(|character| {
            match character {
                '"' | '\\' => vec!['\\', character],
                other => vec![other],
            }
        })
        .collect();
    format!("\"{escaped}\"")
}

/// The whole number `written` names, or `None` where it names none — a subscript and a
/// dimension are both integers.
fn whole_number(written: &str) -> Option<i64> {
    written.trim().parse::<i64>().ok()
}

/// One element as the VALUE the engine hands a session: the number it is where its text is a
/// number, so a client decodes an element of an array of numbers as a number, and the text it
/// is otherwise.
fn value_of(element: &str) -> Value {
    let trimmed = element.trim();
    if let Ok(number) = trimmed.parse::<i64>() {
        return Value::Integer(number);
    }
    // A fraction or an exponent: a number this engine holds as a floating-point value. Text
    // that merely starts with digits is no number and stays text.
    if let Ok(number) = trimmed.parse::<f64>() {
        if trimmed
            .chars()
            .any(|character| matches!(character, '.' | 'e' | 'E'))
        {
            return Value::Real(number);
        }
    }
    Value::Text(element.to_string())
}

/// One value as the text it carries, as the functions beside this read one.
fn text_of(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every array form a statement carries is rewritten into the call this server
    /// computes it by, and nothing else of the statement changes.
    ///
    /// The rows span what the rule generalises over: the constructor on its own, a nested
    /// constructor, a subscript, a chain of subscripts, a concatenation on either side, the
    /// length of a dimension, and a `||` of two values the statement shows to be no arrays —
    /// which stays the engine's own string operator.
    #[test]
    fn every_array_form_becomes_the_call_this_server_computes_it_by() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "a constructor",
                "SELECT ARRAY[1,2,3]",
                Some("SELECT pg_array(1, 2, 3)"),
            ),
            (
                "a nested constructor",
                "SELECT ARRAY[[1,2],[3,4]]",
                Some("SELECT pg_array(pg_array(1, 2), pg_array(3, 4))"),
            ),
            (
                "a subscript of a constructor",
                "SELECT (ARRAY[10,20,30])[1]",
                Some("SELECT pg_array_subscript((pg_array(10, 20, 30)), 1)"),
            ),
            (
                "a concatenation with an element",
                "SELECT ARRAY[3,1,2] || 4",
                Some("SELECT pg_array_concat(pg_array(3, 1, 2), 4)"),
            ),
            (
                "the length of a dimension",
                "SELECT array_length(ARRAY[1,2,3], 1)",
                Some("SELECT pg_array_length(pg_array(1, 2, 3), 1)"),
            ),
            (
                "two strings concatenated, which is the engine's own operator",
                "SELECT 'a' || 'b'",
                None,
            ),
            // The forms that read a constructor of their OWN still get the client's own
            // constructor: the array pass runs after them.
            (
                "a comparison quantified over a constructor",
                "SELECT 1 WHERE n = ANY(ARRAY[1,2,3])",
                Some("SELECT 1 WHERE pg_quantified_values(n, '=', 'any', 1, 2, 3)"),
            ),
            (
                "a JSON path written as a constructor",
                "SELECT doc #>> ARRAY['a','b'] FROM t",
                Some("SELECT pg_jsonb_text(doc, 'a', 'b') FROM t"),
            ),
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

    /// RULE: an array value is written in the text form PostgreSQL writes one in, and read
    /// back out of it by the one reading of that form this plane has.
    ///
    /// The rows span the element forms the syntax generalises over: numbers, the null element,
    /// an element carrying the separator, a brace, a quote and whitespace, the empty element,
    /// one spelling the null element as a value, and a nested dimension.
    #[test]
    fn an_array_value_is_written_in_the_form_postgresql_writes_one_in() {
        let rows: &[(&str, Vec<Option<&str>>, &str)] = &[
            ("numbers", vec![Some("1"), Some("2")], "{1,2}"),
            ("no elements at all", vec![], "{}"),
            ("the null element", vec![Some("1"), None], "{1,NULL}"),
            (
                "an element carrying the separator",
                vec![Some("a,b"), Some("c")],
                "{\"a,b\",c}",
            ),
            (
                "an element carrying a quote and a backslash",
                vec![Some("a\"b\\c")],
                "{\"a\\\"b\\\\c\"}",
            ),
            ("an element carrying whitespace", vec![Some("a b")], "{\"a b\"}"),
            ("the empty element", vec![Some("")], "{\"\"}"),
            (
                "an element spelling the null element",
                vec![Some("NULL")],
                "{\"NULL\"}",
            ),
            (
                "a nested dimension",
                vec![Some("{1,2}"), Some("{3,4}")],
                "{{1,2},{3,4}}",
            ),
        ];
        for (case, elements, expected) in rows {
            let elements: Vec<Option<String>> = elements
                .iter()
                .map(|element| element.map(str::to_string))
                .collect();
            let written = written_array(&elements)
                .unwrap_or_else(|error| panic!("case {case:?}: must be written, got {error}"));
            assert_eq!(
                &written, expected,
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
            // And what it carries is read back: the round trip is what makes one
            // representation serve every form.
            let read = super::super::quantified::array_elements(&written);
            assert_eq!(
                read.len(),
                elements.len(),
                "case {case:?}: the written form carries its own elements, got {read:?}"
            );
        }
    }

    /// RULE: the type a client decodes an array column with is the array of the type its
    /// elements hold.
    ///
    /// The rows span the element types: whole numbers, fractions, text, a nested dimension of
    /// numbers, the empty array, and a value that is no array at all.
    #[test]
    fn an_array_column_is_described_as_the_array_of_its_elements_type() {
        // A chain of nested dimensions, as deep as `depth` braces: a value of this shape is
        // what the walk's own depth bound is read over.
        let nested = |depth: usize| format!("{}1{}", "{".repeat(depth), "}".repeat(depth));
        let deep = nested(usize::try_from(MAX_DIMENSIONS).unwrap_or_default() + 3);
        let rows: &[(&str, &str, Option<&str>)] = &[
            ("whole numbers", "{1,2,3}", Some("bigint[]")),
            ("fractions", "{1.5,2.25}", Some("double precision[]")),
            ("text", "{alice,bob}", Some("text[]")),
            ("a nested dimension of numbers", "{{1,2},{3,4}}", Some("bigint[]")),
            ("numbers beside the null element", "{1,NULL}", Some("bigint[]")),
            ("the empty array", "{}", Some("text[]")),
            ("a value that is no array", "10", None),
            ("a nesting an array may have", &nested(3), Some("bigint[]")),
            // Past the dimensions an array may have the walk stops rather than following the
            // nesting, and the value is typed as the array of text it then says nothing more
            // about.
            ("a nesting deeper than an array may have", &deep, Some("text[]")),
        ];
        for (case, written, expected) in rows {
            let named = array_column_type(ARRAY_FUNCTION, written);
            assert_eq!(
                named, *expected,
                "case {case:?}: expected {expected:?}, got {named:?}"
            );
        }
        assert_eq!(
            array_column_type("pg_jsonb_text", "{1,2}"),
            None,
            "a function of another module's is typed by that module, not here"
        );
    }

    /// RULE: a dimension's length is the number of elements that dimension carries, and
    /// nothing at all for a dimension the array does not have.
    ///
    /// The rows span: the first dimension of a flat array, the second of a nested one, a
    /// dimension past the array's own, the empty array, a dimension below the first, and a
    /// ragged nesting (no rectangular dimension to report).
    #[test]
    fn a_dimensions_length_is_the_number_of_elements_it_carries() {
        let rows: &[(&str, &str, i64, Value)] = &[
            ("the first dimension", "{1,2,3}", 1, Value::Integer(3)),
            (
                "the first dimension of a nested array",
                "{{1,2,3},{4,5,6}}",
                1,
                Value::Integer(2),
            ),
            (
                "the second dimension of a nested array",
                "{{1,2,3},{4,5,6}}",
                2,
                Value::Integer(3),
            ),
            ("a dimension the array does not have", "{1,2,3}", 2, Value::Null),
            ("the empty array", "{}", 1, Value::Null),
            ("a dimension below the first", "{1,2,3}", 0, Value::Null),
            (
                "a dimension past the ones an array may have",
                "{1,2,3}",
                MAX_DIMENSIONS + 1,
                Value::Null,
            ),
            (
                "a ragged nesting",
                "{{1,2},{3,4,5}}",
                2,
                Value::Null,
            ),
            ("a value that is no array", "10", 1, Value::Null),
        ];
        for (case, written, dimension, expected) in rows {
            let length = dimension_length(written, *dimension);
            assert_eq!(
                &length, expected,
                "case {case:?}: expected {expected:?}, got {length:?}"
            );
        }
    }
}
