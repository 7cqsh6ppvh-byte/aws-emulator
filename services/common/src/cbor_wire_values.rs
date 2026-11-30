// SPDX-License-Identifier: CC0-1.0

//! Whether a CBOR item can be READ into a member the model types a given way, and whether an
//! `rpcv2Cbor` request body carries an item at a member that cannot read it.
//!
//! The CBOR counterpart of [`crate::json_wire_values`], and here for the same reason: a service
//! that puts a request-DESERIALIZATION layer in front of its application code has to decide
//! whether a value ever became a value at all — the question that separates a SERIALIZATION
//! fault from a constraint violation — and two services must not answer that question two ways.
//! The JSON module answers it for a JSON document's value classes; this one answers it for the
//! major types CBOR tags its items with, which is a different question with the same shape.
//!
//! # The rule
//!
//! CBOR TYPES its items, so a text string standing where a `double` is modelled is not a number
//! written badly: it is an item of a major type that member is never read from. Each modelled
//! type is read from the items whose major type carries it ([`reads_as`]) — text for a string
//! shape (an enumerated type IS a string shape), a byte string for a blob, a whole or
//! floating-point number for a numeric shape, either of those or text for a timestamp
//! (`@timestampFormat` decides which), a flag for a boolean, an array for a list, a map for a
//! map, a structure or a union, and any item at all for a `document`.
//!
//! What a readable item HOLDS is deliberately not asked here: a number past its member's range
//! and a string outside a `@pattern` were both read, so they belong to the weighing layer. That
//! is the one place this and the JSON rule differ in substance — a JSON document carries every
//! number in one class, so reading one into an integral member is decided by its width there,
//! while on this wire the item's own major type already says whether it is a number.
//!
//! Three item classes are admitted everywhere, because reading one is not this layer's
//! decision: a null (absence, which the shape's own requirements answer — what a codec then
//! makes of one at a typed member is the codec's own decision, and the framework's reader
//! refuses it in its own class), a TAGGED item (the form this wire carries an instant and an
//! arbitrary-precision number in) and anything else the maintained reader names — a simple
//! value, the break item.
//!
//! # The walk
//!
//! [`carries_an_unreadable_item`] applies that rule to the TOP-LEVEL map of a request body,
//! against the operation's own input schema: the member a body key names and its modelled type
//! come off that schema, so nothing of a model is written down here. A member the input shape
//! does not declare is left alone, because the codec ignores an unknown key; every item is read
//! PAST rather than built, so one question costs one pass of the body; and a body this cannot
//! walk — one that is no CBOR map, or a map that ends mid-entry — is answered `false`, which
//! leaves it to the codec exactly as before.
//!
//! A value NESTED inside a list, a map or a structure is out of reach rather than admitted: a
//! member `Schema` in this framework carries its target's KIND but not its target's own schema,
//! so an element shape is not reachable from a top-level member.
//!
//! # The one service that still answers this itself
//!
//! `services/service-com-amazonaws-kinesis-kinesis-20131202`'s request layer reads the same
//! question off a CBOR body for its own refusal, and is deliberately NOT migrated here: what
//! that service answers with is a SENTENCE naming the value it was sent and the Java type that
//! value could not be converted to, so its reader has to build each value's text as well as its
//! class, and it applies the JSON rule's integral-WIDTH clause because its recordings show a
//! whole number past a member's width refused in the same class as a string. This module
//! answers the narrower question its own callers ask — whether the item's major type is one the
//! member is read from at all — for a route whose refusal states no sentence. Migrating that
//! service means moving its sentence and its width clause too, which is a change to what IT
//! answers rather than to where this rule lives; until then the two are kept apart on purpose,
//! and a service whose refusal carries no value belongs here.

use ::aws_smithy_cbor::data::Type;
use ::aws_smithy_cbor::Decoder;
use ::aws_smithy_schema::{Schema, ShapeType};

/// Whether a member the model types as `target` is read from a CBOR item of major type `item`
/// ([the module docs](self)).
#[must_use]
pub fn reads_as(target: ShapeType, item: Type) -> bool {
    let Some(carried) = carried_class(item) else {
        return true;
    };
    match target {
        ShapeType::Document => true,
        ShapeType::Boolean => carried == ItemClass::Flag,
        ShapeType::Byte
        | ShapeType::Short
        | ShapeType::Integer
        | ShapeType::Long
        | ShapeType::Float
        | ShapeType::Double => carried == ItemClass::Number,
        // An arbitrary-precision number is carried as a number or as the text spelling one, and
        // an instant as an epoch value or as the text of a date and time.
        ShapeType::BigInteger | ShapeType::BigDecimal | ShapeType::Timestamp => {
            matches!(carried, ItemClass::Number | ItemClass::Text)
        }
        ShapeType::String => carried == ItemClass::Text,
        ShapeType::Blob => carried == ItemClass::Bytes,
        ShapeType::List => carried == ItemClass::Array,
        ShapeType::Map | ShapeType::Structure | ShapeType::Union => carried == ItemClass::Keyed,
        // A target this rule states no class for admits every item, for the same reason an
        // unnamed item class does: deciding it is not this layer's.
        _ => true,
    }
}

/// The class of value a CBOR major type carries, or `None` for an item whose reading is left to
/// the codec ([the module docs](self)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemClass {
    /// A boolean.
    Flag,
    /// A whole or floating-point number.
    Number,
    /// A text string.
    Text,
    /// A byte string.
    Bytes,
    /// An array of items.
    Array,
    /// A map of keys to items.
    Keyed,
}

/// The class `item` carries, read off the major type the maintained reader names it by.
fn carried_class(item: Type) -> Option<ItemClass> {
    match item {
        Type::Bool => Some(ItemClass::Flag),
        Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::Int
        | Type::F16
        | Type::F32
        | Type::F64 => Some(ItemClass::Number),
        Type::String | Type::StringIndef => Some(ItemClass::Text),
        Type::Bytes | Type::BytesIndef => Some(ItemClass::Bytes),
        Type::Array | Type::ArrayIndef => Some(ItemClass::Array),
        Type::Map | Type::MapIndef => Some(ItemClass::Keyed),
        _ => None,
    }
}

/// Whether the CBOR map `body` carries, at a member `input_schema` declares, an item of a major
/// type that member is never read from ([the module docs](self)).
#[must_use]
pub fn carries_an_unreadable_item(body: &[u8], input_schema: &Schema) -> bool {
    an_unreadable_item(body, input_schema).unwrap_or(false)
}

/// The walk itself: `None` wherever the bytes stop being readable, which is "nothing for this
/// rule to refuse".
///
/// The framing is read exactly as the collection reader beside it reads one
/// ([`crate::submitted_collections`]'s own walk of a body's members), so the two cannot drift on
/// a definite or an indefinite map.
fn an_unreadable_item(body: &[u8], input_schema: &Schema) -> Option<bool> {
    let mut decoder = Decoder::new(body);
    let declared = decoder.map().ok()?;
    let mut read = 0_u64;
    loop {
        if crate::submitted_collections::cbor_map_ends(&mut decoder, declared, read)? {
            return Some(false);
        }
        let key = decoder.str().ok()?.to_string();
        let item = decoder.datatype().ok()?;
        if let Some(member) = crate::json_wire_values::member_by_wire_name(input_schema, &key) {
            if !reads_as(member.shape_type(), item) {
                return Some(true);
            }
        }
        decoder.skip().ok()?;
        read = read.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    //! The rule over the item classes this wire carries against the modelled types a member can
    //! be, and the walk over the shapes a request body takes.

    use super::*;
    use ::aws_smithy_schema::ShapeId;

    /// One member of some input shape, typed as the model types it.
    const fn member(name: &'static str, shape_type: ShapeType) -> Schema {
        Schema::new_member(
            ShapeId::from_static("com.test#Input$member", "com.test", "Input"),
            shape_type,
            name,
            0,
        )
    }

    /// RULE: a member is read from an item whose major type carries its modelled type, and from
    /// no other — with a null, a tagged item and a `document` member admitted everywhere.
    ///
    /// The rows span every modelled kind a member can be against the item classes that do and do
    /// not carry it.
    #[test]
    fn a_member_is_read_only_from_an_item_its_modelled_type_carries() {
        // (case, the modelled type of the member, the major type of the item, whether it reads)
        let rows = [
            ("text at a string member", ShapeType::String, Type::String, true),
            ("indefinite text at a string member", ShapeType::String, Type::StringIndef, true),
            ("a number at a string member", ShapeType::String, Type::U32, false),
            ("a flag at a string member", ShapeType::String, Type::Bool, false),
            ("a map at a string member", ShapeType::String, Type::Map, false),
            ("text at a double member", ShapeType::Double, Type::String, false),
            ("a float at a double member", ShapeType::Double, Type::F64, true),
            ("a half float at a float member", ShapeType::Float, Type::F16, true),
            ("a whole number at a double member", ShapeType::Double, Type::U8, true),
            ("text at an integer member", ShapeType::Integer, Type::String, false),
            ("a whole number at an integer member", ShapeType::Integer, Type::I64, true),
            ("a whole number at a long member", ShapeType::Long, Type::Int, true),
            ("a whole number at a byte member", ShapeType::Byte, Type::U8, true),
            ("a whole number at a short member", ShapeType::Short, Type::U16, true),
            ("text at a boolean member", ShapeType::Boolean, Type::String, false),
            ("a flag at a boolean member", ShapeType::Boolean, Type::Bool, true),
            ("a number at a boolean member", ShapeType::Boolean, Type::U8, false),
            ("an array at a list member", ShapeType::List, Type::ArrayIndef, true),
            ("a map at a list member", ShapeType::List, Type::Map, false),
            ("text at a list member", ShapeType::List, Type::String, false),
            ("a map at a map member", ShapeType::Map, Type::MapIndef, true),
            ("an array at a map member", ShapeType::Map, Type::Array, false),
            ("a map at a structure member", ShapeType::Structure, Type::Map, true),
            ("an array at a structure member", ShapeType::Structure, Type::Array, false),
            ("a map at a union member", ShapeType::Union, Type::Map, true),
            ("a byte string at a blob member", ShapeType::Blob, Type::Bytes, true),
            ("indefinite bytes at a blob member", ShapeType::Blob, Type::BytesIndef, true),
            ("text at a blob member", ShapeType::Blob, Type::String, false),
            ("a number at a timestamp member", ShapeType::Timestamp, Type::F64, true),
            ("text at a timestamp member", ShapeType::Timestamp, Type::String, true),
            ("an array at a timestamp member", ShapeType::Timestamp, Type::Array, false),
            ("a number at a big-integer member", ShapeType::BigInteger, Type::U64, true),
            ("text at a big-decimal member", ShapeType::BigDecimal, Type::String, true),
            ("a flag at a big-decimal member", ShapeType::BigDecimal, Type::Bool, false),
            ("an array at a document member", ShapeType::Document, Type::Array, true),
            ("text at a document member", ShapeType::Document, Type::String, true),
            ("a null at a double member", ShapeType::Double, Type::Null, true),
            ("a null at a list member", ShapeType::List, Type::Null, true),
            ("a tagged item at a timestamp member", ShapeType::Timestamp, Type::Tag, true),
            ("a tagged item at a string member", ShapeType::String, Type::Tag, true),
        ];
        for (case, target, item, reads) in rows {
            let actual = reads_as(target, item);
            assert_eq!(
                actual, reads,
                "case {case:?}: expected the item to be read: {reads}, got {actual}"
            );
        }
    }

    /// RULE: the walk judges the item at a member the input shape DECLARES, and leaves every
    /// other body alone — an unknown key, a body that is no map, a body it cannot walk.
    #[test]
    fn only_a_declared_member_is_judged() {
        static THRESHOLD: Schema = member("Threshold", ShapeType::Double);
        static ALARM_NAME: Schema = member("AlarmName", ShapeType::String);
        static INPUT: Schema = Schema::new_struct(
            ShapeId::from_static("com.test#Input", "com.test", "Input"),
            ShapeType::Structure,
            &[&THRESHOLD, &ALARM_NAME],
        );
        // (case, the body, whether it carries an item no declared member reads)
        let rows: &[(&str, &[u8], bool)] = &[
            // {"Threshold": "high"} — text where a double is modelled.
            (
                "text at the double member",
                &[
                    0xa1, 0x69, b'T', b'h', b'r', b'e', b's', b'h', b'o', b'l', b'd', 0x64, b'h',
                    b'i', b'g', b'h',
                ],
                true,
            ),
            // {"Threshold": 1}
            (
                "a number at the double member",
                &[0xa1, 0x69, b'T', b'h', b'r', b'e', b's', b'h', b'o', b'l', b'd', 0x01],
                false,
            ),
            // {"Unmodelled": "high"} — a key the input shape does not declare.
            (
                "an undeclared key",
                &[
                    0xa1, 0x6a, b'U', b'n', b'm', b'o', b'd', b'e', b'l', b'l', b'e', b'd', 0x64,
                    b'h', b'i', b'g', b'h',
                ],
                false,
            ),
            // The empty map: the one item an input whose members are all optional is called
            // with.
            ("the empty map", &[0xa0], false),
            // No map at all: a body of this shape is no structure, which the framing rule of the
            // route answers rather than this one.
            ("an array", &[0x80], false),
            ("no bytes at all", &[], false),
            // A map that ends where an entry was expected.
            ("a truncated map", &[0xa1], false),
        ];
        for (case, body, unreadable) in rows {
            let actual = carries_an_unreadable_item(body, &INPUT);
            assert_eq!(
                actual, *unreadable,
                "case {case:?}: expected an unreadable item to be found: {unreadable}, got \
                 {actual}"
            );
        }
    }
}
