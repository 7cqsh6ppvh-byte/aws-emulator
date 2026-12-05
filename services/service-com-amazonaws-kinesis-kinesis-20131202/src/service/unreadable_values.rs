// SPDX-License-Identifier: CC0-1.0

//! The refusal that comes BEFORE every constraint: a value in the request body that the
//! modelled member it is bound to cannot be read from at all.
//!
//! Such a value never becomes a value, so no bound on it is ever reached: it is a
//! SERIALIZATION fault, not a constraint violation, and the two are different error classes
//! to a caller. A client branching on the error code decides from it whether to fix its
//! serializer or fix a value, so this service answers the first class as the protocol's own
//! [`SERIALIZATION_EXCEPTION`] (HTTP 400) — carrying, where the fault has a sentence, that
//! sentence under the capitalized [`MESSAGE_MEMBER`], the member a protocol-level error of
//! this service states its prose in, which is not the lowercase `message` its MODELLED
//! exceptions declare — while a value that was read and then broke a declared rule stays this
//! service's `ValidationException` ([`super::validation`]).
//!
//! The framework renders BOTH as a constraint refusal (`vendor/smithy-server-runtime/src/
//! pre_dispatch.rs`, where every `ProtocolError::Serde` takes that code and the envelope's
//! member name is the lowercase one), and the vendored tree is read-only from a service
//! crate, so the separation is made here, at the one seam a service has before dispatch
//! ([`super::StatedPerOperation`]) — as the request layers of
//! `services/service-com-amazonaws-xray-awsxray` and
//! `services/service-com-amazonaws-emr-elasticmapreduce` do for their own services.
//!
//! # The two faults, and what each states
//!
//! * a value whose CLASS the member cannot be read from (a number at a string member, text at
//!   an integer member). The sentence states the two facts a caller has to reconcile: the
//!   CLASS of value it sent and the modelled type that class could not be read as — never the
//!   value itself, so nothing a caller sends is reflected back and no message is sized by the
//!   request. Both halves are the tree's shared ones ([`service_common::json_wire_values`],
//!   which names the classes, says which read into which modelled type, and words the
//!   sentence), so nothing of the wording is spelled twice;
//! * a value of the right class whose CONTENT is not the encoding the member's wire form is
//!   taken out of — the base64 text a JSON body carries a blob as, and the one such form this
//!   protocol has ([`undecodable_blob`]). There is no class to name on either side of a
//!   sentence about it, so it is reported by its error CODE alone, with no message member in
//!   the body at all ([`Unreadable::Unstated`]).
//!
//! Nothing about the model is written down here: the member a body key names and its
//! modelled target type come off the operation's own input schema, which is the schema the
//! codec reads the body with.
//!
//! # The two representations
//!
//! The body arrives in whichever encoding of `awsJson1_1` the caller asked for
//! ([`super::cbor`]), and the one thing an encoding changes about reading a value is the
//! wire form of a BLOB: JSON carries one as base64 TEXT, CBOR as a byte string. So the
//! classes are read per encoding ([`submitted_values`]) and that single difference is stated
//! once ([`reads_into`]); everything after it — which class reads into which modelled type,
//! the sentence, the error class, the envelope — is shared.
//!
//! # What is left to the codec, deliberately
//!
//! * bytes that are not a body of that encoding at all — there is no value whose class could
//!   be named, so the codec's own refusal stands;
//! * a value nested inside a list, a map or a structure: a member `Schema` in this framework
//!   carries its target's KIND but not its target's own schema, so an element shape is not
//!   reachable from a top-level member. Such a value is refused by the codec;
//! * a form this layer names no class for — the byte string only CBOR has, and an item it
//!   cannot narrow ([`WireValue::class`]): the sentence's halves are the rule, so a half this
//!   layer cannot state is never invented.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::{Schema, ShapeId, ShapeType};
use serde_json::{Number, Value};
use service_common::json_wire_values::{member_by_wire_name, reads_as};
use smithy_server_runtime::{Operation, ServerHttpProtocol};

/// The error code a value the body could not be read from is refused with.
///
/// It is the PROTOCOL's error, not one of this service's modelled shapes: the request never
/// became an input, so no operation ran to answer with an error of its own. It is also the
/// code the framework itself names for a body it cannot process at all
/// (`pre_dispatch.rs`'s catch-all arm), which is the same refusal one unreadable value
/// earns. What it must NOT be is the constraint-refusal code, which is the answer to a value
/// that WAS read.
pub const SERIALIZATION_EXCEPTION: &str = "SerializationException";

/// The body member a protocol-level error of this service carries its sentence in: the
/// capitalized `Message`, which is where a client of this service reads the prose of this
/// error class. A MODELLED exception of this service keeps the lowercase `message` its model
/// declares and is rendered by the framework, untouched by this layer.
pub const MESSAGE_MEMBER: &str = "Message";

/// The HTTP status a body the service could not read is refused with: the caller sent
/// something no operation could be given, so it is a client error.
const SERIALIZATION_EXCEPTION_STATUS: u16 = 400;

/// Which encoding of this service's `awsJson1_1` protocol a body is in — the one thing an
/// encoding changes about reading a value out of it ([`reads_into`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// `application/x-amz-json-1.1`: a blob is base64 text.
    Json,
    /// [`super::cbor::CONTENT_TYPE`]: a blob is a byte string.
    Cbor,
}

impl Wire {
    /// The encoding `req` asked for.
    #[must_use]
    pub fn of(req: &RtRequest) -> Self {
        if super::cbor::is_requested(req) {
            Self::Cbor
        } else {
            Self::Json
        }
    }
}

/// The answer to `req` when a value its body carries cannot be read into the modelled type
/// of the member it is bound to, for the operation `O` it was routed to: `400`
/// [`SERIALIZATION_EXCEPTION`] stating the CLASS of that value and that type, encoded by
/// `protocol` — the protocol of the encoding the request arrived in, so the refusal is
/// readable by the client that sent it. A value refused by its ENCODING rather than by its
/// class is answered by that code alone ([`Unreadable`]).
///
/// `None` is "nothing for THIS layer to refuse", which covers every other outcome
/// deliberately: the body reads cleanly, carries no value this layer can name, or fails for
/// a reason that is not a coercion — all of which the framework and this service's own
/// constraint wording answer, unchanged.
#[must_use]
pub fn refusal_for<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    wire: Wire,
    req: &RtRequest,
) -> Option<RtResponse> {
    let refused = unreadable_value(O::INPUT_SCHEMA, wire, req.body().bytes()?)?;
    serialization_exception(protocol, refused.stated())
}

/// How this layer refuses one value: with the sentence naming what could not be read into
/// what, or with the error code ALONE.
///
/// The second is the answer to a value whose ENCODING the member's wire form could not be
/// taken out of — the one such form this protocol has is the base64 text a JSON body carries a
/// blob as ([`undecodable_blob`]). Nothing about it is a class the sentence could name: the
/// class is the one the member expects, and it is the CONTENT that the encoding could not be
/// read out of, so the refusal states the class of fault and no prose at all.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Unreadable {
    /// The sentence this refusal states.
    Stated(String),
    /// A refusal reported by its code alone, carrying no message member.
    Unstated,
}

impl Unreadable {
    /// The sentence the refusal carries, `None` for one reported by its code alone.
    fn stated(&self) -> Option<&str> {
        match self {
            Self::Stated(message) => Some(message.as_str()),
            Self::Unstated => None,
        }
    }
}

/// The FIRST value in `body` the member it is bound to cannot be read from, as the refusal of
/// it; `None` when every value the body carries for a member of `input_schema` reads into it.
fn unreadable_value(input_schema: &Schema, wire: Wire, body: &[u8]) -> Option<Unreadable> {
    submitted_values(wire, body)?
        .iter()
        // A key naming no member is ignored, exactly as the codec ignores it.
        .filter_map(|(key, value)| Some((member_by_wire_name(input_schema, key)?, value)))
        .find_map(|(member, value)| unreadable(value, member.shape_type(), wire))
}

/// The most top-level members this layer reads out of one body.
///
/// It bounds the entries this layer collects per request by a constant rather than by the
/// request, so no caller can make the walk hold an entry per key of an arbitrarily large body.
/// It is far past the number of members any input shape of this service's model declares (the
/// largest declare fewer than a dozen,
/// `smithy_query(query="operation",operation="CreateChannel")`), so every body a client of a
/// modelled operation sends is walked whole; past it the codec's own refusal stands.
///
/// The CBOR reader honours it as it streams, so it never holds more than that many entries.
/// The JSON reader is handed a value tree the JSON parser already built from the whole body —
/// the same parse the codec itself performs on the same bytes, whose size the framework's own
/// body limit bounds — and the cap applies to what this layer then keeps.
const MAX_WALKED_MEMBERS: usize = 256;

/// The value the body carries for each of its top-level keys, in the body's own order and at
/// most [`MAX_WALKED_MEMBERS`] of them, or `None` when the bytes are not a body of this
/// encoding at all.
fn submitted_values(wire: Wire, body: &[u8]) -> Option<Vec<(String, WireValue)>> {
    match wire {
        Wire::Json => json_values(body),
        Wire::Cbor => cbor_values(body),
    }
}

/// The top-level members of a JSON body, by the classes JSON distinguishes.
fn json_values(body: &[u8]) -> Option<Vec<(String, WireValue)>> {
    let Value::Object(members) = serde_json::from_slice::<Value>(body).ok()? else {
        return None;
    };
    Some(
        members
            .into_iter()
            .take(MAX_WALKED_MEMBERS)
            .map(|(key, held)| (key, WireValue::of_json(held)))
            .collect(),
    )
}

/// The top-level members of a CBOR body, by the classes CBOR distinguishes — which include
/// the byte string a blob is carried as, the one class JSON has no form for.
///
/// The reader is the CBOR implementation the framework's own codec is built on
/// (`aws-smithy-cbor`), so this cannot disagree with that codec about where one item ends
/// and the next begins. A body it cannot read is `None`: the codec's own refusal stands.
fn cbor_values(body: &[u8]) -> Option<Vec<(String, WireValue)>> {
    let mut decoder = ::aws_smithy_cbor::Decoder::new(body);
    // A CBOR map is written either with its length (`{...}` of n entries) or as an
    // indefinite-length map terminated by a break; both are valid, and an encoder picks.
    let declared = decoder.map().ok()?;
    let mut members = Vec::new();
    while members.len() < MAX_WALKED_MEMBERS {
        match declared {
            Some(entries) if members.len() as u64 == entries => break,
            Some(_) => {}
            None => {
                if matches!(decoder.datatype().ok()?, ::aws_smithy_cbor::data::Type::Break) {
                    break;
                }
            }
        }
        let key = decoder.string().ok()?;
        members.push((key, WireValue::read_cbor(&mut decoder)?));
    }
    Some(members)
}

/// One value a request body carries, as the CLASSES a representation of this protocol
/// distinguishes on the wire.
#[derive(Debug, Clone, PartialEq)]
enum WireValue {
    /// A text string.
    Text(String),
    /// A number, as the text the body spells it with.
    Number(Number),
    /// A boolean.
    Flag(bool),
    /// A byte string — the form CBOR carries a blob in, and one JSON has no form for.
    Bytes,
    /// An array.
    List,
    /// A map or object.
    Map,
    /// An explicit null, which is ABSENCE rather than a type error: an absent member the
    /// model requires is the constraint layer's refusal.
    Absent,
    /// A form this layer does not classify, which it therefore refuses nothing for.
    Unclassified,
}

impl WireValue {
    /// One JSON value by its class. JSON has no byte string: a blob is base64 text there.
    fn of_json(value: Value) -> Self {
        match value {
            Value::Null => Self::Absent,
            Value::Bool(flag) => Self::Flag(flag),
            Value::Number(number) => Self::Number(number),
            Value::String(text) => Self::Text(text),
            Value::Array(_) => Self::List,
            Value::Object(_) => Self::Map,
        }
    }

    /// The next CBOR item's class, consuming the item; `None` when it cannot be read at all.
    fn read_cbor(decoder: &mut ::aws_smithy_cbor::Decoder<'_>) -> Option<Self> {
        use ::aws_smithy_cbor::data::Type;
        let value = match decoder.datatype().ok()? {
            Type::String | Type::StringIndef => Self::Text(decoder.string().ok()?),
            Type::Bool => Self::Flag(decoder.boolean().ok()?),
            Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::I8 | Type::I16 | Type::I32
            | Type::I64 | Type::Int => match decoder.long() {
                Ok(whole) => Self::Number(Number::from(whole)),
                // A whole number past the widest signed form this reader has. The read itself
                // consumed the item, so the walk over the rest of the body continues and
                // nothing is refused for it (pinned by the row for it in the tests below,
                // which reads a member AFTER such a value).
                Err(_) => Self::Unclassified,
            },
            Type::F16 | Type::F32 | Type::F64 => Number::from_f64(decoder.double().ok()?)
                .map_or(Self::Unclassified, Self::Number),
            Type::Null => {
                decoder.null().ok()?;
                Self::Absent
            }
            Type::Bytes | Type::BytesIndef => {
                decoder.skip().ok()?;
                Self::Bytes
            }
            Type::Array | Type::ArrayIndef => {
                decoder.skip().ok()?;
                Self::List
            }
            Type::Map | Type::MapIndef => {
                decoder.skip().ok()?;
                Self::Map
            }
            // A tagged item (the form CBOR carries an instant in) and anything else: the
            // item is consumed so the walk over the rest of the body continues, and nothing
            // is refused for it.
            _ => {
                decoder.skip().ok()?;
                Self::Unclassified
            }
        };
        Some(value)
    }

    /// The same value as the JSON class it corresponds to, so the question "does this class
    /// read into that modelled type" is answered by the tree's shared rule. The two classes
    /// JSON has no form for ([`Self::Bytes`], [`Self::Unclassified`]) are answered before
    /// this is reached ([`reads_into`]).
    fn as_json(&self) -> Value {
        match self {
            Self::Text(text) => Value::String(text.clone()),
            Self::Number(number) => Value::Number(number.clone()),
            Self::Flag(flag) => Value::Bool(*flag),
            // The rule reads the CLASS of the value, never its contents, so an empty
            // collection stands for every collection.
            Self::List => Value::Array(Vec::new()),
            Self::Map => Value::Object(serde_json::Map::new()),
            Self::Absent | Self::Bytes | Self::Unclassified => Value::Null,
        }
    }

    /// The CLASS a refusal names this value by, as the tree's shared vocabulary names it
    /// (`service_common::json_wire_values::json_value_class`); `None` for a form that has no
    /// JSON class at all — the byte string only CBOR carries, and a form this layer does not
    /// classify — for which this layer states no sentence.
    ///
    /// The class, never the value: a refusal of a mis-typed member says what KIND of value
    /// arrived, so nothing a caller sends is reflected back into the message and no message is
    /// sized by the request.
    fn class(&self) -> Option<&'static str> {
        match self {
            Self::Text(_) | Self::Number(_) | Self::Flag(_) | Self::List | Self::Map => {
                Some(::service_common::json_wire_values::json_value_class(
                    &self.as_json(),
                ))
            }
            Self::Bytes | Self::Absent | Self::Unclassified => None,
        }
    }
}

/// Whether `value`'s wire class can be READ into a member the model types as `target`.
///
/// Every class but one is the tree's shared rule
/// ([`service_common::json_wire_values::reads_as`]): a number reads into a numeric shape, a
/// string into a string-shaped one, an array into a list, an object into a map, a structure
/// or a union, anything into a document, and a null is absence rather than a type error.
///
/// The one difference is the BLOB, and it is the encoding's: JSON carries a blob as base64
/// text, so text reads into one there; CBOR carries it as a byte string, so a byte string
/// reads into one and text does not. A class this layer does not classify reads into
/// anything, because refusing on it would be refusing on a form it cannot name.
fn reads_into(value: &WireValue, target: ShapeType, wire: Wire) -> bool {
    match value {
        WireValue::Unclassified => true,
        WireValue::Bytes => matches!(target, ShapeType::Blob | ShapeType::Document),
        WireValue::Text(_) if wire == Wire::Cbor && matches!(target, ShapeType::Blob) => false,
        other => reads_as(target, &other.as_json()),
    }
}

/// How this layer refuses the value at a member the model types as `target`, or `None` when
/// there is nothing here to refuse: the value reads into the member, or it does not and this
/// layer can name neither half of a sentence about it, which leaves the codec's own refusal
/// standing.
///
/// The two faults are asked in the order a reader meets them. A value whose CLASS the member
/// cannot be read from never reaches the member's own form, so it is refused by class; a value
/// of the right class whose CONTENT is not the encoding the member's wire form is taken out of
/// is refused by code alone ([`Unreadable::Unstated`]).
fn unreadable(value: &WireValue, target: ShapeType, wire: Wire) -> Option<Unreadable> {
    if !reads_into(value, target, wire) {
        return Some(Unreadable::Stated(unreadable_sentence(value, target)?));
    }
    undecodable_blob(value, target, wire).then_some(Unreadable::Unstated)
}

/// Whether `value` is the base64 text a JSON body carries a blob as and the bytes it spells
/// cannot be decoded out of it.
///
/// A blob IS base64 text in a JSON body, so the CLASS of such a value reads into the member;
/// what a body that spells it with characters no base64 alphabet has carries is no blob at
/// all, and the decode is where that is found. It is asked with the decoder the framework's
/// own codec reads a blob with, so this layer and that codec cannot disagree about which text
/// is a blob. CBOR carries a blob as a byte string instead, where there is no text to decode
/// and a text at a blob member is already refused by its class.
fn undecodable_blob(value: &WireValue, target: ShapeType, wire: Wire) -> bool {
    match (wire, target, value) {
        (Wire::Json, ShapeType::Blob, WireValue::Text(text)) => {
            ::aws_smithy_types::base64::decode(text).is_err()
        }
        _ => false,
    }
}

/// The sentence a value that could not be read states — the CLASS of value the request sent
/// and the type that class could not be converted to — or `None` for a form this layer names
/// no class for ([`WireValue::class`]).
///
/// Both the sentence and its two halves are the tree's shared ones
/// ([`service_common::json_wire_values::coercion_message`]): the class is the one every such
/// refusal in this tree names that form by, and the type is the MODELLED type of the member,
/// named as the protocol's own schema names it rather than as any one language's API does. So
/// a recorded instance of the sentence is one row of the rule rather than the rule.
fn unreadable_sentence(value: &WireValue, target: ShapeType) -> Option<String> {
    Some(::service_common::json_wire_values::coercion_message(
        value.class()?,
        target,
    ))
}

/// The wire answer: `400` [`SERIALIZATION_EXCEPTION`] carrying `message` under
/// [`MESSAGE_MEMBER`] when there is one to carry and NO member at all when there is not,
/// encoded by `protocol` — the protocol of the encoding the request arrived in, which also
/// writes the `__type` discriminator and the media type of that encoding. `None` when the body
/// cannot be encoded at all, which leaves the framework's own rendering to answer.
fn serialization_exception(
    protocol: &dyn ServerHttpProtocol,
    message: Option<&str>,
) -> Option<RtResponse> {
    protocol
        .serialize_error(
            &SerializationException {
                message: message.map(str::to_string),
            },
            &SERIALIZATION_EXCEPTION_SCHEMA,
            SERIALIZATION_EXCEPTION,
            SERIALIZATION_EXCEPTION_STATUS,
        )
        .ok()
}

/// The `Message` member of the synthetic [`SERIALIZATION_EXCEPTION`] shape.
static SERIALIZATION_EXCEPTION_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#SerializationException$Message",
        "smithy.framework",
        "Message",
    ),
    ShapeType::String,
    MESSAGE_MEMBER,
    0,
);

/// The synthetic shape of a protocol-level serialization refusal: no model declares it and
/// no operation lists it, because it is the PROTOCOL's own error rather than one of the
/// service's.
static SERIALIZATION_EXCEPTION_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#SerializationException",
        "smithy.framework",
        "SerializationException",
    ),
    ShapeType::Structure,
    &[&SERIALIZATION_EXCEPTION_MESSAGE],
);

/// The payload of a serialization refusal: what the request could not be read as, and nothing
/// at all for a refusal reported by its code alone ([`Unreadable::Unstated`]).
#[derive(Debug, Clone)]
struct SerializationException {
    message: Option<String>,
}

impl SerializableStruct for SerializationException {
    fn serialize_members(&self, serializer: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        match self.message.as_deref() {
            Some(message) => serializer.write_string(&SERIALIZATION_EXCEPTION_MESSAGE, message),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A member of a test input shape, typed as `shape_type`.
    const fn member(name: &'static str, shape_type: ShapeType, index: usize) -> Schema {
        Schema::new_member(
            ShapeId::from_static("com.test#Input$member", "com.test", "Input"),
            shape_type,
            name,
            index,
        )
    }

    static STREAM_NAME: Schema = member("StreamName", ShapeType::String, 0);
    static DATA: Schema = member("Data", ShapeType::Blob, 1);
    static LIMIT: Schema = member("Limit", ShapeType::Integer, 2);
    static RECORDS: Schema = member("Records", ShapeType::List, 3);
    static INPUT_SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static("com.test#Input", "com.test", "Input"),
        ShapeType::Structure,
        &[&STREAM_NAME, &DATA, &LIMIT, &RECORDS],
    );

    /// RULE: a blob member is read from the form its ENCODING carries a blob in — base64
    /// text in JSON, a byte string in CBOR — and from nothing else; every other class reads
    /// into the same targets in both encodings.
    #[test]
    fn a_blob_is_read_from_the_form_its_encoding_carries_it_in() {
        // (case, the value, the modelled target, the encoding, whether it reads)
        let rows: &[(&str, WireValue, ShapeType, Wire, bool)] = &[
            ("base64 text into a JSON blob", WireValue::Text("YQ==".into()), ShapeType::Blob, Wire::Json, true),
            ("text into a CBOR blob", WireValue::Text("notbytes".into()), ShapeType::Blob, Wire::Cbor, false),
            ("a byte string into a CBOR blob", WireValue::Bytes, ShapeType::Blob, Wire::Cbor, true),
            ("a byte string into a string member", WireValue::Bytes, ShapeType::String, Wire::Cbor, false),
            ("a byte string into a document", WireValue::Bytes, ShapeType::Document, Wire::Cbor, true),
            ("text into a string member", WireValue::Text("orders".into()), ShapeType::String, Wire::Cbor, true),
            ("a number into a string member", WireValue::Number(Number::from(12)), ShapeType::String, Wire::Cbor, false),
            ("a number into a string member, in JSON", WireValue::Number(Number::from(12)), ShapeType::String, Wire::Json, false),
            ("a number into an integer member", WireValue::Number(Number::from(12)), ShapeType::Integer, Wire::Cbor, true),
            ("a number past an integer's width", WireValue::Number(Number::from(i64::from(i32::MAX) + 1)), ShapeType::Integer, Wire::Json, false),
            ("a flag into a boolean member", WireValue::Flag(true), ShapeType::Boolean, Wire::Json, true),
            ("a flag into a string member", WireValue::Flag(true), ShapeType::String, Wire::Json, false),
            ("an array into a list member", WireValue::List, ShapeType::List, Wire::Cbor, true),
            ("an array into a string member", WireValue::List, ShapeType::String, Wire::Cbor, false),
            ("a map into a structure member", WireValue::Map, ShapeType::Structure, Wire::Cbor, true),
            ("a null into any member", WireValue::Absent, ShapeType::Integer, Wire::Cbor, true),
            ("a form this layer does not classify", WireValue::Unclassified, ShapeType::String, Wire::Cbor, true),
        ];
        for (case, value, target, wire, expected) in rows.iter().cloned() {
            let actual = reads_into(&value, target, wire);
            assert_eq!(
                actual, expected,
                "case {case:?} ({value:?} into {target:?} over {wire:?}): expected \
                 reads_into == {expected}, got {actual}"
            );
        }
    }

    /// RULE: the sentence names the CLASS of value the request sent and the modelled type
    /// that class could not be converted to; a form this layer names no class for yields no
    /// sentence at all.
    ///
    /// The rows span the classes a body carries against the modelled kinds a member can be,
    /// including two values of the SAME class at the same member — whose sentences are
    /// identical, because the sentence is about the class and never about the value.
    #[test]
    fn the_sentence_names_the_class_and_the_type() {
        // (case, the value, the modelled target, the sentence)
        let rows: &[(&str, WireValue, ShapeType, Option<&str>)] = &[
            (
                "text at a blob member",
                WireValue::Text("notbytes".into()),
                ShapeType::Blob,
                Some("STRING_VALUE can not be converted to a Blob"),
            ),
            (
                "a number at a string member",
                WireValue::Number(Number::from(12)),
                ShapeType::String,
                Some("NUMBER_VALUE can not be converted to a String"),
            ),
            (
                // Another number at the same member: the same sentence, because the value is
                // not part of it.
                "a different number at a string member",
                WireValue::Number(Number::from(-7)),
                ShapeType::String,
                Some("NUMBER_VALUE can not be converted to a String"),
            ),
            (
                "a flag at a string member",
                WireValue::Flag(true),
                ShapeType::String,
                Some("BOOLEAN_VALUE can not be converted to a String"),
            ),
            (
                "text at an integer member",
                WireValue::Text("lots".into()),
                ShapeType::Integer,
                Some("STRING_VALUE can not be converted to an Integer"),
            ),
            (
                "text at a timestamp member",
                WireValue::Text("half past four".into()),
                ShapeType::Timestamp,
                Some("STRING_VALUE can not be converted to a Timestamp"),
            ),
            (
                "text at a list member",
                WireValue::Text("one".into()),
                ShapeType::List,
                Some("STRING_VALUE can not be converted to a List"),
            ),
            (
                "an array at a string member",
                WireValue::List,
                ShapeType::String,
                Some("ARRAY_VALUE can not be converted to a String"),
            ),
            (
                "an object at a string member",
                WireValue::Map,
                ShapeType::String,
                Some("OBJECT_VALUE can not be converted to a String"),
            ),
            (
                "text at a structure member",
                WireValue::Text("one".into()),
                ShapeType::Structure,
                Some("STRING_VALUE can not be converted to a Structure"),
            ),
            ("a byte string, which has no JSON class", WireValue::Bytes, ShapeType::String, None),
            (
                "a form this layer does not classify",
                WireValue::Unclassified,
                ShapeType::String,
                None,
            ),
        ];
        for (case, value, target, expected) in rows.iter().cloned() {
            let actual = unreadable_sentence(&value, target);
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The sentence is bounded by the model and the vocabulary alone, so no caller can size a
    /// refusal: a value of any length is named by its class and appears nowhere in it.
    #[test]
    fn no_part_of_the_submitted_value_reaches_the_sentence() {
        let submitted = "x".repeat(64 * 1024);
        let stated = unreadable_sentence(&WireValue::Text(submitted.clone()), ShapeType::Integer)
            .expect("text has a class");
        assert_eq!(
            stated, "STRING_VALUE can not be converted to an Integer",
            "case an oversized value: expected the class-named sentence, got {stated:?}"
        );
        assert!(
            !stated.contains("xx"),
            "case an oversized value: expected nothing of the value in it, got {stated:?}"
        );
    }

    /// RULE: a JSON body's blob member carries the blob as base64 text, so text there whose
    /// content no base64 alphabet spells is refused — by the error code ALONE, with no
    /// sentence — while the same text at a CBOR blob member is refused by its class, and
    /// decodable text at either is no refusal at all.
    #[test]
    fn a_json_blob_that_does_not_decode_is_refused_without_a_sentence() {
        // (case, the value, the encoding, how this layer refuses it)
        let rows: &[(&str, WireValue, Wire, Option<Unreadable>)] = &[
            (
                "base64 text at a JSON blob member",
                WireValue::Text("bm90".into()),
                Wire::Json,
                None,
            ),
            (
                "padded base64 text at a JSON blob member",
                WireValue::Text("YQ==".into()),
                Wire::Json,
                None,
            ),
            (
                "the empty blob, which is the empty text",
                WireValue::Text(String::new()),
                Wire::Json,
                None,
            ),
            (
                "text outside the base64 alphabet",
                WireValue::Text("not base64!".into()),
                Wire::Json,
                Some(Unreadable::Unstated),
            ),
            (
                "text whose length no base64 encoding has",
                WireValue::Text("abcde".into()),
                Wire::Json,
                Some(Unreadable::Unstated),
            ),
            (
                // CBOR carries a blob as a byte string, so text there is the wrong CLASS and
                // is refused with the sentence for it rather than by code alone.
                "text at a CBOR blob member",
                WireValue::Text("not base64!".into()),
                Wire::Cbor,
                Some(Unreadable::Stated(
                    "STRING_VALUE can not be converted to a Blob".to_string(),
                )),
            ),
            (
                "a byte string at a CBOR blob member",
                WireValue::Bytes,
                Wire::Cbor,
                None,
            ),
        ];
        for (case, value, wire, expected) in rows.iter().cloned() {
            let actual = unreadable(&value, ShapeType::Blob, wire);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE over a whole body: the FIRST value the body carries for a member of the input
    /// shape that the member cannot be read from is the one refused, keys naming no member
    /// are ignored, and a body every member reads from is refused nothing.
    #[test]
    fn the_first_unreadable_value_of_a_json_body_is_the_one_refused() {
        // (case, the body, how the refusal is stated)
        let rows: &[(&str, &str, Option<&str>)] = &[
            ("a body that reads", r#"{"StreamName":"orders","Limit":2}"#, None),
            (
                "a number at a string member",
                r#"{"StreamName":12}"#,
                Some("NUMBER_VALUE can not be converted to a String"),
            ),
            (
                "a key naming no member",
                r#"{"Nonesuch":12,"StreamName":"orders"}"#,
                None,
            ),
            (
                "text at an integer member",
                r#"{"StreamName":"orders","Limit":"two"}"#,
                Some("STRING_VALUE can not be converted to an Integer"),
            ),
            // base64 text IS how JSON carries a blob, so this reads.
            ("base64 text at a blob member", r#"{"Data":"bm90"}"#, None),
            ("an array at a list member", r#"{"Records":[]}"#, None),
            ("a body that is not an object", r#"["orders"]"#, None),
            ("bytes that are not JSON at all", "not json", None),
        ];
        for &(case, body, expected) in rows {
            let actual = unreadable_value(&INPUT_SCHEMA, Wire::Json, body.as_bytes());
            assert_eq!(
                actual.as_ref().and_then(Unreadable::stated),
                expected,
                "case {case:?} ({body}): expected {expected:?}, got {actual:?}"
            );
        }

        // The one fault of a JSON body reported by its code alone: text at a blob member whose
        // content no base64 alphabet spells. It is refused, and it states nothing.
        for body in [r#"{"Data":"not base64!"}"#, r#"{"Data":"abcde"}"#] {
            let actual = unreadable_value(&INPUT_SCHEMA, Wire::Json, body.as_bytes());
            assert_eq!(
                actual,
                Some(Unreadable::Unstated),
                "case an undecodable blob ({body}): expected a refusal with no sentence, got \
                 {actual:?}"
            );
        }
    }

    /// The same rule over a CBOR body, read with the CBOR implementation the framework's own
    /// codec is built on: the classes CBOR distinguishes include the byte string a blob is
    /// carried as, and a map written with its length reads like one written indefinitely.
    #[test]
    fn the_first_unreadable_value_of_a_cbor_body_is_the_one_refused() {
        // Each row builds its own body with the encoder, so the bytes are a real CBOR map.
        let definite = {
            let mut encoder = ::aws_smithy_cbor::Encoder::new(Vec::new());
            encoder.map(1).str("StreamName").long(12);
            encoder.into_writer()
        };
        let indefinite = {
            let mut encoder = ::aws_smithy_cbor::Encoder::new(Vec::new());
            encoder.begin_map();
            encoder.str("StreamName");
            encoder.long(12);
            encoder.end();
            encoder.into_writer()
        };
        let text_at_a_blob = {
            let mut encoder = ::aws_smithy_cbor::Encoder::new(Vec::new());
            encoder.begin_map();
            encoder.str("StreamName");
            encoder.str("orders");
            encoder.str("Data");
            encoder.str("notbytes");
            encoder.end();
            encoder.into_writer()
        };
        let bytes_at_a_blob = {
            let mut encoder = ::aws_smithy_cbor::Encoder::new(Vec::new());
            encoder.begin_map();
            encoder.str("Data");
            encoder.blob(&::aws_smithy_types::Blob::new(b"abc".to_vec()));
            encoder.end();
            encoder.into_writer()
        };
        let past_the_widest_signed_form = {
            let mut encoder = ::aws_smithy_cbor::Encoder::new(Vec::new());
            encoder.begin_map();
            encoder.str("Limit");
            let mut body = encoder.into_writer();
            // An unsigned integer whose argument travels in the eight following bytes (RFC 8949
            // section 3, major type 0, argument 27): a whole number no signed form this reader
            // has can hold, written where the encoder's own `long` cannot reach.
            body.push(0x1b);
            body.extend_from_slice(&u64::MAX.to_be_bytes());
            let mut tail = ::aws_smithy_cbor::Encoder::new(Vec::new());
            tail.str("StreamName");
            tail.long(12);
            tail.end();
            body.extend_from_slice(&tail.into_writer());
            body
        };
        let reads = {
            let mut encoder = ::aws_smithy_cbor::Encoder::new(Vec::new());
            encoder.begin_map();
            encoder.str("StreamName");
            encoder.str("orders");
            encoder.str("Limit");
            encoder.long(2);
            encoder.end();
            encoder.into_writer()
        };

        // (case, the body, the sentence)
        let rows: &[(&str, &[u8], Option<&str>)] = &[
            (
                "a number at a string member, length-prefixed",
                &definite,
                Some("NUMBER_VALUE can not be converted to a String"),
            ),
            (
                "a number at a string member, indefinite",
                &indefinite,
                Some("NUMBER_VALUE can not be converted to a String"),
            ),
            (
                "text at a blob member",
                &text_at_a_blob,
                Some("STRING_VALUE can not be converted to a Blob"),
            ),
            ("a byte string at a blob member", &bytes_at_a_blob, None),
            (
                // A value this reader cannot narrow does not end the walk: the member after it
                // is still judged.
                "a whole number past the widest signed form, before an unreadable member",
                &past_the_widest_signed_form,
                Some("NUMBER_VALUE can not be converted to a String"),
            ),
            ("a body that reads", &reads, None),
            ("bytes that are not CBOR at all", b"not cbor", None),
        ];
        for (case, body, expected) in rows.iter().copied() {
            let actual = unreadable_value(&INPUT_SCHEMA, Wire::Cbor, body);
            assert_eq!(
                actual.as_ref().and_then(Unreadable::stated),
                expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
