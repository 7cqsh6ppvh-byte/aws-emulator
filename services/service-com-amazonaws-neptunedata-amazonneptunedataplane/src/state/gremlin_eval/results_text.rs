// SPDX-License-Identifier: CC0-1.0

//! The result set of a Gremlin traversal as TEXT: the form a result is printed in, and the
//! serializers a caller may ask for it in.
//!
//! What a Gremlin endpoint answers with is GraphSON, and that is also what the Gremlin
//! PROFILE report states the gathered results as. A report is read by a person, so the results it carries are printed the way Apache TinkerPop's own `toString`
//! prints them ([`printed_results`]) unless the request named a serializer, in which case
//! they are written in the format that serializer names ([`serialized_results`]).
//!
//! Every value printed or written here is read out of the GraphSON the evaluation produced:
//! nothing is derived from the query text, and no value is invented for a result the
//! evaluation did not answer with.
//!
//! WHAT BOUNDS THE WALK BELOW. The values it descends are the ones the store holds, and the
//! store refuses a property value nested deeper than it reads, so the descent is bounded by
//! that ceiling rather than by anything a request names; the string it builds is bounded the
//! same way, because the result set it is built from was charged against the run's budget as
//! it was rendered.

use std::fmt::Write as _;

use ::serde_json::Value;

use super::{
    GRAPHSON_DOUBLE, GRAPHSON_EDGE, GRAPHSON_INT32, GRAPHSON_INT64, GRAPHSON_LIST, GRAPHSON_MAP,
    GRAPHSON_PROPERTY, GRAPHSON_PROPERTY_KEY, GRAPHSON_PROPERTY_LABEL, GRAPHSON_PROPERTY_VALUE,
    GRAPHSON_TYPE, GRAPHSON_VALUE, GRAPHSON_VERTEX, GRAPHSON_VERTEX_PROPERTY,
};

/// The member a GraphSON element carries its id in, which is what the printed form of an
/// element names it by.
const GRAPHSON_ID: &str = "id";

/// The members an edge carries its endpoints in, which its printed form states beside its
/// own id.
const GRAPHSON_EDGE_OUT: &str = "outV";
const GRAPHSON_EDGE_IN: &str = "inV";

/// The member an element carries its label in.
const GRAPHSON_LABEL: &str = "label";

/// How a result SET is printed: the results in order, separated by `, `, between brackets —
/// the form a Java list prints in, which is what a Gremlin report shows a result set as.
#[must_use]
pub fn printed_results(results: &[Value]) -> String {
    let mut printed = String::new();
    printed.push('[');
    for (position, result) in results.iter().enumerate() {
        if position > 0 {
            printed.push_str(", ");
        }
        printed.push_str(&printed_result(result));
    }
    printed.push(']');
    printed
}

/// One result, printed the way Apache TinkerPop prints it.
///
/// Source: the `toString` of Apache TinkerPop's structure interfaces — a vertex prints as
/// `v[id]`, an edge as `e[id][outV-label->inV]`, a vertex property as `vp[label->value]`
/// and a property as `p[key->value]`; a list, a map and a scalar print the way Java prints
/// one.
fn printed_result(result: &Value) -> String {
    let Some((kind, value)) = typed(result) else {
        return printed_scalar(result);
    };
    match kind {
        GRAPHSON_VERTEX => format!("v[{}]", member_text(value, GRAPHSON_ID)),
        GRAPHSON_EDGE => format!(
            "e[{}][{}-{}->{}]",
            member_text(value, GRAPHSON_ID),
            member_text(value, GRAPHSON_EDGE_OUT),
            member_text(value, GRAPHSON_LABEL),
            member_text(value, GRAPHSON_EDGE_IN),
        ),
        GRAPHSON_VERTEX_PROPERTY => format!(
            "vp[{}->{}]",
            member_text(value, GRAPHSON_PROPERTY_LABEL),
            member_text(value, GRAPHSON_PROPERTY_VALUE),
        ),
        GRAPHSON_PROPERTY => format!(
            "p[{}->{}]",
            member_text(value, GRAPHSON_PROPERTY_KEY),
            member_text(value, GRAPHSON_PROPERTY_VALUE),
        ),
        GRAPHSON_LIST => match value.as_array() {
            Some(items) => printed_results(items),
            None => printed_scalar(value),
        },
        GRAPHSON_MAP => printed_map(value),
        // A typed number prints as the number it carries, and so does any other typed
        // value this engine writes: the type is how the value is transported, not part of
        // what it says.
        GRAPHSON_INT32 | GRAPHSON_INT64 | GRAPHSON_DOUBLE => printed_scalar(value),
        _ => printed_result(value),
    }
}

/// A GraphSON map, printed the way Java prints one: `{key=value, …}`. Its entries arrive as
/// a flat list of alternating keys and values, which is how GraphSON 3.0 writes a map.
fn printed_map(value: &Value) -> String {
    let Some(flat) = value.as_array() else {
        return printed_scalar(value);
    };
    let mut printed = String::new();
    printed.push('{');
    for (position, entry) in flat.chunks(2).enumerate() {
        if position > 0 {
            printed.push_str(", ");
        }
        match entry {
            [key, held] => {
                let _ = write!(printed, "{}={}", printed_result(key), printed_result(held));
            }
            // A map written with an odd number of members has a key with no value; the key
            // is still printed, so nothing the evaluation produced is dropped.
            [key] => printed.push_str(&printed_result(key)),
            _ => {}
        }
    }
    printed.push('}');
    printed
}

/// A value carrying no GraphSON type, printed the way Java prints it: a string as its own
/// characters, and every other scalar as JSON writes it.
fn printed_scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => printed_results(items),
        other => other.to_string(),
    }
}

/// The GraphSON type a value is written with, and the value it wraps.
fn typed(value: &Value) -> Option<(&str, &Value)> {
    let members = value.as_object()?;
    let kind = members.get(GRAPHSON_TYPE)?.as_str()?;
    Some((kind, members.get(GRAPHSON_VALUE)?))
}

/// One member of a GraphSON value, printed as the result form prints it.
fn member_text(value: &Value, member: &str) -> String {
    value
        .get(member)
        .map(printed_result)
        .unwrap_or_else(|| Value::Null.to_string())
}

/// The serializers a Gremlin request may ask its results in, by the media type naming one.
///
/// Source: the GraphSON 3.0 serializers Apache TinkerPop registers these media types for —
/// the typed form, which is what this engine's endpoints answer in, and the untyped form,
/// which writes the same values without their type wrappers.
pub const GREMLIN_RESULT_SERIALIZERS: &[&str] = &[
    "application/vnd.gremlin-v3.0+json",
    "application/vnd.gremlin-v3.0+json;types=false",
    "application/json",
];

/// How a result set is written when a request names a serializer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultSerializer {
    /// GraphSON 3.0 as this engine's endpoints answer in: every value carries its type.
    TypedGraphSon,
    /// The same values with their type wrappers resolved, which is what the `types=false`
    /// form of GraphSON 3.0 writes.
    UntypedGraphSon,
}

/// The serializer `named` names, or `None` for a media type this engine does not write.
///
/// A media type is case-insensitive and its parameters are written with or without spaces
/// around the separators, so the name is matched on its folded form rather than literally.
#[must_use]
pub fn result_serializer(named: &str) -> Option<ResultSerializer> {
    let folded = folded_media_type(named);
    GREMLIN_RESULT_SERIALIZERS
        .iter()
        .find(|accepted| folded_media_type(accepted) == folded)
        .map(|accepted| {
            if *accepted == GREMLIN_RESULT_SERIALIZERS[0] {
                ResultSerializer::TypedGraphSon
            } else {
                ResultSerializer::UntypedGraphSon
            }
        })
}

/// A media type as it is compared: lowercased, with the whitespace around its parameters
/// removed.
fn folded_media_type(named: &str) -> String {
    named
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `results` written in the format `serializer` names.
#[must_use]
pub fn serialized_results(results: &[Value], serializer: ResultSerializer) -> String {
    match serializer {
        ResultSerializer::TypedGraphSon => ::serde_json::json!({
            GRAPHSON_TYPE: GRAPHSON_LIST,
            GRAPHSON_VALUE: results,
        })
        .to_string(),
        ResultSerializer::UntypedGraphSon => {
            Value::Array(results.iter().map(untyped).collect()).to_string()
        }
    }
}

/// One GraphSON value with its type wrappers resolved: a typed number, string or element
/// becomes the value it carries, a `g:List` becomes a JSON array and a `g:Map` becomes a
/// JSON object.
///
/// This is the one difference between the two GraphSON 3.0 forms: the untyped form carries
/// the same values, so nothing is added or dropped here.
fn untyped(value: &Value) -> Value {
    match typed(value) {
        Some((GRAPHSON_LIST, items)) => match items.as_array() {
            Some(items) => Value::Array(items.iter().map(untyped).collect()),
            None => untyped(items),
        },
        Some((GRAPHSON_MAP, flat)) => untyped_map(flat),
        Some((_, held)) => untyped(held),
        None => match value {
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(name, held)| (name.clone(), untyped(held)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(untyped).collect()),
            scalar => scalar.clone(),
        },
    }
}

/// A `g:Map`'s flat key/value list as a JSON object, each key written as the untyped form
/// prints it.
fn untyped_map(flat: &Value) -> Value {
    let Some(entries) = flat.as_array() else {
        return untyped(flat);
    };
    let mut members = ::serde_json::Map::with_capacity(entries.len() / 2);
    for entry in entries.chunks(2) {
        if let [key, held] = entry {
            members.insert(printed_result(key), untyped(held));
        }
    }
    Value::Object(members)
}
