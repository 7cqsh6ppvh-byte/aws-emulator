// SPDX-License-Identifier: CC0-1.0

//! The VALUES a workflow's performance computes: the data model the declarations, the
//! command placeholders and the outputs of a run are carried out over.
//!
//! One type for the whole performance ([`WdlValue`]), with the members the Workflow
//! Description Language's own type system declares (`Boolean`, `Int`, `Float`, `String`,
//! `File`/`Directory` — which are strings naming a path — `Array`, `Pair`, `Map`, `Object`
//! and the optional `None`). The run's `parameters` document is read INTO it, and the
//! outputs a completed run leaves behind are written back OUT of it as JSON, so what a
//! caller supplied and what the run produced travel through one representation.

use std::collections::BTreeMap;

/// One value of a workflow's performance.
#[derive(Debug, Clone, PartialEq)]
pub enum WdlValue {
    /// The optional type's absent value (`None` in the language).
    None,
    Boolean(bool),
    Int(i64),
    Float(f64),
    /// A `String`, and also a `File` or `Directory`, which the language declares as the
    /// path naming one.
    String(String),
    Array(Vec<WdlValue>),
    /// A `Pair[X, Y]`: its left and right members.
    Pair(Box<WdlValue>, Box<WdlValue>),
    /// A `Map[X, Y]`, in the order the literal or the performance built it, which is the
    /// order the language specifies a map keeps.
    Map(Vec<(WdlValue, WdlValue)>),
    /// An `Object`, a struct literal, or the collected outputs of one call.
    Object(BTreeMap<String, WdlValue>),
}

impl WdlValue {
    /// The name of this value's type, for a message that says what was found where
    /// something else was needed.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Boolean(_) => "Boolean",
            Self::Int(_) => "Int",
            Self::Float(_) => "Float",
            Self::String(_) => "String",
            Self::Array(_) => "Array",
            Self::Pair(..) => "Pair",
            Self::Map(_) => "Map",
            Self::Object(_) => "Object",
        }
    }

    /// Whether this value is the absent value of an optional type, which is what the
    /// language's `defined` answers about.
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// The text this value is substituted as inside a string or a command placeholder.
    ///
    /// `None` for a value the language states no string form for: the absent value (an
    /// interpolation of which needs a `default` option) and the compound types, which a
    /// command has to index or join before it can name one.
    ///
    /// A `Float` keeps a decimal point — `1.0` rather than `1` — because that is the
    /// language's own rendering of a float, and a command that is handed `1` for a float has
    /// been handed an integer.
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Boolean(flag) => Some(flag.to_string()),
            Self::Int(number) => Some(number.to_string()),
            Self::Float(number) => Some(if number.fract() == 0.0 && number.is_finite() {
                format!("{number:.1}")
            } else {
                number.to_string()
            }),
            Self::String(text) => Some(text.clone()),
            Self::None | Self::Array(_) | Self::Pair(..) | Self::Map(_) | Self::Object(_) => None,
        }
    }

    /// This value as JSON, which is the form the outputs of a completed run are stored in.
    ///
    /// The language's JSON form for each type: a `Pair` is an object of `left` and `right`,
    /// a `Map` an object keyed by the text form of each key, and the absent value is `null`.
    pub fn to_json(&self) -> ::serde_json::Value {
        use ::serde_json::Value;
        match self {
            Self::None => Value::Null,
            Self::Boolean(flag) => Value::Bool(*flag),
            Self::Int(number) => Value::from(*number),
            Self::Float(number) => ::serde_json::Number::from_f64(*number)
                .map_or(Value::Null, Value::Number),
            Self::String(text) => Value::String(text.clone()),
            Self::Array(elements) => {
                Value::Array(elements.iter().map(Self::to_json).collect())
            }
            Self::Pair(left, right) => {
                let mut pair = ::serde_json::Map::new();
                pair.insert("left".to_string(), left.to_json());
                pair.insert("right".to_string(), right.to_json());
                Value::Object(pair)
            }
            Self::Map(entries) => {
                let mut map = ::serde_json::Map::new();
                for (key, value) in entries {
                    let key = key.text().unwrap_or_else(|| key.to_json().to_string());
                    map.insert(key, value.to_json());
                }
                Value::Object(map)
            }
            Self::Object(members) => {
                let mut object = ::serde_json::Map::new();
                for (name, value) in members {
                    object.insert(name.clone(), value.to_json());
                }
                Value::Object(object)
            }
        }
    }

    /// The value a JSON value supplies: how a run's `parameters` reach the workflow's
    /// inputs.
    ///
    /// JSON states no difference between an integer and a float, so a number that is a whole
    /// i64 is an `Int` and every other number a `Float` — which is the coercion the language
    /// allows in that direction (`Int` to `Float`) and never the other way.
    pub fn from_json(value: &::serde_json::Value) -> Self {
        use ::serde_json::Value;
        match value {
            Value::Null => Self::None,
            Value::Bool(flag) => Self::Boolean(*flag),
            Value::Number(number) => number
                .as_i64()
                .map(Self::Int)
                .or_else(|| number.as_f64().map(Self::Float))
                .unwrap_or(Self::None),
            Value::String(text) => Self::String(text.clone()),
            Value::Array(elements) => Self::Array(elements.iter().map(Self::from_json).collect()),
            Value::Object(members) => Self::Object(
                members
                    .iter()
                    .map(|(name, value)| (name.clone(), Self::from_json(value)))
                    .collect(),
            ),
        }
    }
}

/// The run's `parameters` document as JSON, so the inputs a `StartRun` carried can be read
/// into [`WdlValue`]s.
///
/// The modelled `RunParameters` is a `@document`, whose shape is the caller's to choose, so
/// it is converted by structure alone. `depth` stops the walk at [`MAX_PARAMETER_DEPTH`],
/// which is what keeps this recursion shallow whatever the request nested.
pub fn document_to_json(document: &::aws_smithy_types::Document, depth: usize) -> ::serde_json::Value {
    use ::aws_smithy_types::{Document, Number};
    use ::serde_json::Value;

    if depth >= MAX_PARAMETER_DEPTH {
        return Value::Null;
    }
    match document {
        Document::Null => Value::Null,
        Document::Bool(flag) => Value::Bool(*flag),
        Document::String(text) => Value::String(text.clone()),
        Document::Number(Number::PosInt(number)) => Value::from(*number),
        Document::Number(Number::NegInt(number)) => Value::from(*number),
        Document::Number(Number::Float(number)) => {
            ::serde_json::Number::from_f64(*number).map_or(Value::Null, Value::Number)
        }
        Document::Array(elements) => Value::Array(
            elements
                .iter()
                .map(|element| document_to_json(element, depth + 1))
                .collect(),
        ),
        Document::Object(members) => Value::Object(
            members
                .iter()
                .map(|(name, value)| (name.clone(), document_to_json(value, depth + 1)))
                .collect(),
        ),
    }
}

/// How deeply a run's `parameters` document is walked.
///
/// The EMULATOR's bound: the document's shape is the caller's, so the depth this process
/// recurses to over it is stated here rather than taken from the request.
pub const MAX_PARAMETER_DEPTH: usize = 32;
