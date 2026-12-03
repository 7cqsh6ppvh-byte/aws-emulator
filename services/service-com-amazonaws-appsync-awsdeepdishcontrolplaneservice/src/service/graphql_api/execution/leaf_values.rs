// SPDX-License-Identifier: CC0-1.0

//! How the value a LEAF field resolved to is WRITTEN OUT: the coercion of that value against
//! the scalar the API's schema declares for the field.
//!
//! A resolver's definition produces JSON — the construct a response mapping template rendered,
//! or the value an APPSYNC_JS response handler returned — and nothing in either says which
//! JSON form the FIELD is written in. That is the schema's to say: a leaf field's type names
//! one of the scalars every AppSync schema holds ([`crate::state::BUILT_IN_SCALARS`]), and the
//! result carries the value in the form that scalar is written in. So a value already of that
//! form stands as it is, and a value of another form the scalar represents EXACTLY is converted
//! to it — the one conversion GraphQL's result coercion allows, "when it can be done without
//! loss of information": a number or a boolean under a string scalar is its own text, an
//! integral number or a string of digits under an integer scalar is that integer, a number or a
//! numeric string under `Float` is that number, the words `true` and `false` under `Boolean`
//! are that boolean, and any construct at all under `AWSJSON` — "a JSON string. Any valid JSON
//! construct" — is the JSON TEXT of it, which is how a client reads such a value back by
//! parsing the string.
//!
//! Everything else is left exactly as the definition produced it: a value no conversion
//! represents without loss (a structure under a scalar, a fraction under an integer scalar), a
//! `null` — no value was produced to write out — and the value of a field whose type is an
//! enum, an object or a union, which name no scalar form at all.
//!
//! The rule is read against the DECLARED type of the field, whatever it is wrapped in, so one
//! reading serves a scalar, a non-null scalar and a list of them: each element of a list is one
//! such value and is written out the same way.

use super::*;

/// The scalar AppSync writes a value out as a JSON string whatever the value is: `AWSJSON` is
/// "a JSON string. Any valid JSON construct", where every other scalar names one form.
const JSON_SCALAR: &str = "AWSJSON";

/// The scalars a value is written out as TEXT under: GraphQL's own `String` and `ID` ("the ID
/// scalar type ... is serialized in the same way as a String"), and the AppSync scalars whose
/// values are strings (`crate::state::BUILT_IN_SCALARS`).
const STRING_SCALARS: &[&str] = &[
    "String",
    "ID",
    "AWSDate",
    "AWSTime",
    "AWSDateTime",
    "AWSEmail",
    "AWSURL",
    "AWSPhone",
    "AWSIPAddress",
];

/// The scalars a value is written out as a whole NUMBER under: GraphQL's `Int`, and AppSync's
/// `AWSTimestamp`, whose values are "the number of seconds" since the epoch.
const INTEGER_SCALARS: &[&str] = &["Int", "AWSTimestamp"];

/// The scalar a value is written out as any number under.
const FLOAT_SCALAR: &str = "Float";

/// The scalar a value is written out as a boolean under.
const BOOLEAN_SCALAR: &str = "Boolean";

/// `value` as the type `reference` declares for the field WRITES it out.
///
/// Read for the value of every field that resolved to a leaf, so the rule above holds for the
/// root fields of an operation, for the members of an object and for the elements of a list
/// alike.
pub(super) fn written(reference: &crate::state::TypeRef, value: Json) -> Json {
    use crate::state::TypeRef;
    match reference {
        TypeRef::NonNull(inner) => written(inner, value),
        TypeRef::List(inner) => match value {
            Json::Array(elements) => Json::Array(
                elements
                    .into_iter()
                    .map(|element| written(inner, element))
                    .collect(),
            ),
            other => other,
        },
        TypeRef::Named(name) => as_scalar(name, value),
    }
}

/// `value` in the form the scalar `name` names, or `value` itself where that scalar names no
/// form for it to be written in.
fn as_scalar(name: &str, value: Json) -> Json {
    if value.is_null() {
        return Json::Null;
    }
    if name == JSON_SCALAR {
        return Json::String(value.to_string());
    }
    if STRING_SCALARS.contains(&name) {
        return as_text(value);
    }
    if INTEGER_SCALARS.contains(&name) {
        return as_integer(value);
    }
    if name == FLOAT_SCALAR {
        return as_number(value);
    }
    if name == BOOLEAN_SCALAR {
        return as_boolean(value);
    }
    value
}

/// `value` as the TEXT of it, where it is a scalar JSON value: a string stands, and a number or
/// a boolean is written as the literal that value is written with. A structure is left as it
/// is: no text of one represents it as a string without loss.
fn as_text(value: Json) -> Json {
    match value {
        Json::String(text) => Json::String(text),
        Json::Number(number) => Json::String(number.to_string()),
        Json::Bool(yes) => Json::String(yes.to_string()),
        other => other,
    }
}

/// `value` as a WHOLE number: an integer stands, a number with no fractional part is that
/// integer, and a string of one is the integer it spells. Anything else is left as it is — a
/// fraction is no integer, and no other form spells one.
fn as_integer(value: Json) -> Json {
    match &value {
        Json::Number(number) if number.is_i64() || number.is_u64() => value,
        Json::Number(number) => match number.as_f64().filter(|exact| {
            exact.fract() == 0.0 && *exact >= i64::MIN as f64 && *exact <= i64::MAX as f64
        }) {
            Some(exact) => Json::Number((exact as i64).into()),
            None => value,
        },
        Json::String(text) => match text.trim().parse::<i64>() {
            Ok(integer) => Json::Number(integer.into()),
            Err(_) => value,
        },
        _ => value,
    }
}

/// `value` as a NUMBER: a number stands, and a string that spells one is that number. Anything
/// else is left as it is.
fn as_number(value: Json) -> Json {
    match &value {
        Json::Number(_) => value,
        Json::String(text) => match text
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(::serde_json::Number::from_f64)
        {
            Some(number) => Json::Number(number),
            None => value,
        },
        _ => value,
    }
}

/// `value` as a BOOLEAN: a boolean stands, and the two words a boolean is written with are that
/// boolean. Anything else is left as it is — no other value spells one of the two.
fn as_boolean(value: Json) -> Json {
    match &value {
        Json::Bool(_) => value,
        Json::String(text) => match text.trim() {
            "true" => Json::Bool(true),
            "false" => Json::Bool(false),
            _ => value,
        },
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TypeRef;

    /// The named type `name`, as a field's declared type names one.
    fn named(name: &str) -> TypeRef {
        TypeRef::Named(name.to_string())
    }

    /// A leaf value is written out in the form the scalar its field declares is written in,
    /// over every scalar an AppSync schema holds and every JSON form a definition produces.
    #[test]
    fn a_leaf_value_is_written_in_the_form_its_declared_scalar_names() {
        /// One row: the type the schema declares for the field, the value its definition
        /// produced, and what the result carries.
        struct Row {
            case: &'static str,
            declared: TypeRef,
            value: Json,
            expected: Json,
        }
        // The rows differ along what the rule generalises over: WHICH scalar the field
        // declares (each of the fourteen a schema holds without defining it, plus an enum and
        // an object, which name no scalar form), the JSON form the value arrived in (a string,
        // an integer, a fraction, a boolean, a structure, a null), and how the declaration is
        // wrapped (a name, a non-null name, a list of them).
        let rows: &[Row] = &[
            Row {
                case: "a number under String",
                declared: named("String"),
                value: json!(2),
                expected: json!("2"),
            },
            Row {
                case: "a fraction under String",
                declared: named("String"),
                value: json!(1.5),
                expected: json!("1.5"),
            },
            Row {
                case: "a boolean under String",
                declared: named("String"),
                value: json!(true),
                expected: json!("true"),
            },
            Row {
                case: "a string under String",
                declared: named("String"),
                value: json!("kept"),
                expected: json!("kept"),
            },
            Row {
                case: "a structure under String, which no text represents without loss",
                declared: named("String"),
                value: json!({"id": "w-1"}),
                expected: json!({"id": "w-1"}),
            },
            Row {
                case: "a null under String",
                declared: named("String"),
                value: Json::Null,
                expected: Json::Null,
            },
            Row {
                case: "a number under ID",
                declared: named("ID"),
                value: json!(42),
                expected: json!("42"),
            },
            Row {
                case: "a number under AWSDate",
                declared: named("AWSDate"),
                value: json!(20_260_101),
                expected: json!("20260101"),
            },
            Row {
                case: "a number under AWSTime",
                declared: named("AWSTime"),
                value: json!(12),
                expected: json!("12"),
            },
            Row {
                case: "a number under AWSDateTime",
                declared: named("AWSDateTime"),
                value: json!(0),
                expected: json!("0"),
            },
            Row {
                case: "a number under AWSEmail",
                declared: named("AWSEmail"),
                value: json!(7),
                expected: json!("7"),
            },
            Row {
                case: "a number under AWSURL",
                declared: named("AWSURL"),
                value: json!(8),
                expected: json!("8"),
            },
            Row {
                case: "a number under AWSPhone",
                declared: named("AWSPhone"),
                value: json!(1_555_000),
                expected: json!("1555000"),
            },
            Row {
                case: "a number under AWSIPAddress",
                declared: named("AWSIPAddress"),
                value: json!(127),
                expected: json!("127"),
            },
            Row {
                case: "a string of digits under Int",
                declared: named("Int"),
                value: json!("7"),
                expected: json!(7),
            },
            Row {
                case: "a whole fraction under Int",
                declared: named("Int"),
                value: json!(3.0),
                expected: json!(3),
            },
            Row {
                case: "a fraction under Int, which no integer represents without loss",
                declared: named("Int"),
                value: json!(2.5),
                expected: json!(2.5),
            },
            Row {
                case: "a string of digits under AWSTimestamp",
                declared: named("AWSTimestamp"),
                value: json!("1700000000"),
                expected: json!(1_700_000_000_i64),
            },
            Row {
                case: "a numeric string under Float",
                declared: named("Float"),
                value: json!("1.25"),
                expected: json!(1.25),
            },
            Row {
                case: "an integer under Float",
                declared: named("Float"),
                value: json!(4),
                expected: json!(4),
            },
            Row {
                case: "a word under Boolean",
                declared: named("Boolean"),
                value: json!("false"),
                expected: json!(false),
            },
            Row {
                case: "a boolean under Boolean",
                declared: named("Boolean"),
                value: json!(true),
                expected: json!(true),
            },
            Row {
                case: "a number under Boolean, which spells neither word",
                declared: named("Boolean"),
                value: json!(1),
                expected: json!(1),
            },
            Row {
                case: "a structure under AWSJSON, written as its JSON text",
                declared: named("AWSJSON"),
                value: json!({"a": [1, true]}),
                expected: json!("{\"a\":[1,true]}"),
            },
            Row {
                case: "a string under AWSJSON, written as the JSON text of that string",
                declared: named("AWSJSON"),
                value: json!("plain"),
                expected: json!("\"plain\""),
            },
            Row {
                case: "a number under a non-null String",
                declared: TypeRef::NonNull(Box::new(named("String"))),
                value: json!(9),
                expected: json!("9"),
            },
            Row {
                case: "numbers under a list of String",
                declared: TypeRef::List(Box::new(named("String"))),
                value: json!([1, "two", true, Json::Null]),
                expected: json!(["1", "two", "true", Json::Null]),
            },
            Row {
                case: "numeric strings under a non-null list of non-null Int",
                declared: TypeRef::NonNull(Box::new(TypeRef::List(Box::new(TypeRef::NonNull(
                    Box::new(named("Int")),
                ))))),
                value: json!(["1", 2]),
                expected: json!([1, 2]),
            },
            Row {
                case: "a value under an ENUM, which names no scalar form",
                declared: named("Status"),
                value: json!("ACTIVE"),
                expected: json!("ACTIVE"),
            },
            Row {
                case: "a value under an OBJECT, which names no scalar form",
                declared: named("Widget"),
                value: json!({"id": "w-1"}),
                expected: json!({"id": "w-1"}),
            },
        ];
        for row in rows {
            let actual = written(&row.declared, row.value.clone());
            assert_eq!(
                actual, row.expected,
                "case {:?}: expected {:?}, got {actual:?}",
                row.case, row.expected
            );
        }
    }
}
