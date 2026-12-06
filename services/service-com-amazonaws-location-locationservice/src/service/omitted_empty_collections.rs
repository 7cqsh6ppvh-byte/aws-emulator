// SPDX-License-Identifier: CC0-1.0

//! The response COLLECTION MEMBERS this service does not serialize at all when they hold
//! nothing.
//!
//! RULE: a collection member this service's recorded wire omits when it is empty carries no
//! key at all in the answer — the member appears only once it holds an entry, and then it
//! carries every entry. The rule is keyed on the SHAPE that declares the member
//! ([`SHAPES_OMITTING_AN_EMPTY_COLLECTION`]), not on the protocol and not on the operation,
//! so it reaches every operation that reports one of those shapes and leaves every other
//! empty collection of this service exactly as the model renders it.
//!
//! # Why it is a fact of the reported shape and not a protocol rule
//!
//! It is not "this service suppresses empty collections": the same service's recorded answer
//! for the position-report plane's batch carries its own `Errors` member PRESENT AND EMPTY on
//! a batch nothing was refused in (the recorded tracking-plane batch answer, replayed while
//! that plane was being built, states `"Errors": []` for an accepted batch — see the resolved
//! report `issues/things-that-now-work/20261029T234705Z-location-tracker-position-plane-never-ingests-or-serves.md`),
//! while the geofence-evaluation batch's own recorded answer for an accepted batch is the
//! EMPTY JSON OBJECT. So the two shapes differ on the wire, and only the shapes whose
//! recorded answer omits the member are catalogued here.
//!
//! # Why it cannot come out of the model or the handler
//!
//! Each catalogued member is `@required` in the model, and
//! `#[smithy_macros::smithy(shape = ..)]` derives a `@required` member as a NON-`Option`
//! field whose generated serializer writes it unconditionally
//! (`vendor/smithy-macros/src/lib.rs` rejects `Option<T>` for such a member and emits the
//! write with no presence test). So a handler can only hand the struct a `Vec`, and the empty
//! one is what stands for "nothing was refused". Dropping it on the way out therefore belongs
//! to the response path, and the structural place for it — the codegen that emits the
//! serializer — is under the read-only `vendor/` tree. It is taken instead at the one seam
//! every response of a modelled operation of this service passes through, the protocol
//! [`super::date_time_timestamps::DateTimeRestJson`], beside the other two corrections made
//! there. The EC2 crate's `src/service/empty_tag_sets.rs` closes the same codegen gap for the
//! XML writer, on the same evidence per shape; keep the two readable against each other.
//!
//! Nothing else about the walk changes: a member's wire name, its order and its schema stay
//! the ones the model gave it, a catalogued member holding anything is written exactly as
//! before, and every other member — of any type, at any depth — is forwarded untouched. The
//! wrapper costs one stack frame per nesting level and nothing else: no buffer, no copy of
//! the body and no caller-sized allocation, and the nesting it descends is the SHAPE's, which
//! the model fixes.

use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};

/// This model's namespace, so a member of a shape of another model reaching this seam is
/// never matched by name alone.
const LOCATION_NAMESPACE: &str = "com.amazonaws.location";

/// The `(declaring shape, member)` pairs whose recorded answer carries NO key when the
/// collection holds nothing.
///
/// Each entry is recorded behaviour of that shape, not an inference from its model: the
/// geofence-evaluation batch's answer for a batch in which no reported position was refused
/// is the empty JSON object, on every recorded fixture of that call. A pair is listed here
/// only on that evidence, because this service does serialize the empty collection of other
/// shapes (this module's header names the one the recorded tracking-plane batch answers
/// with).
const SHAPES_OMITTING_AN_EMPTY_COLLECTION: [(&str, &str); 1] =
    [("BatchEvaluateGeofencesResponse", "Errors")];

/// Whether `schema` is a catalogued member: the MEMBER schema the codec was handed, whose
/// shape id is `<namespace>#<Shape>$<member>`, so the member name says which member it is and
/// the declaring shape says whose ([`declaring_shape`]).
///
/// Asking both is what keeps a member merely NAMED the same on another shape — every other
/// batch answer of this service declares an `Errors` member too — out of the rule.
fn omits_an_empty_collection(schema: &Schema) -> bool {
    if schema.shape_id().namespace() != LOCATION_NAMESPACE {
        return false;
    }
    let Some(member) = schema.member_name() else {
        return false;
    };
    declaring_shape(schema).is_some_and(|shape| {
        SHAPES_OMITTING_AN_EMPTY_COLLECTION
            .contains(&(shape.as_str(), member))
    })
}

/// The name of the shape that DECLARES `schema`, when `schema` is a member schema, or `None`
/// for anything else — a member's shape id is `<namespace>#<Shape>$<member>`, so the shape it
/// belongs to is the part between the two separators.
fn declaring_shape(schema: &Schema) -> Option<String> {
    schema.member_name()?;
    let id = schema.shape_id().to_string();
    let (_, qualified) = id.split_once('#')?;
    let (shape, _) = qualified.split_once('$')?;
    Some(shape.to_string())
}

/// How many values `write_elements` writes, counted WITHOUT writing any of them.
///
/// The codec hands a list to its serializer as a closure that writes the elements, not as a
/// collection, so this is how a list's length is known at this seam: the closure is run
/// against a serializer that writes nothing and counts ([`CountingSerializer`]). It only ever
/// walks a list the catalogue names, whose closure writes those elements and nothing else, so
/// running it twice renders exactly what running it once would.
fn written_elements(
    write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
) -> Result<usize, SerdeError> {
    let mut counted = CountingSerializer { elements: 0 };
    write_elements(&mut counted)?;
    Ok(counted.elements)
}

/// One shape, serialized with every catalogued collection member that holds nothing left out
/// — the form the protocol hands its codec in place of the shape itself.
///
/// A structure NESTED under it is re-wrapped as the walk enters it, because the codec walks a
/// nested structure with its OWN serializer, so the rule reaches a catalogued member at any
/// depth.
pub struct WithoutOmittedEmptyCollections<'a>(pub &'a dyn SerializableStruct);

impl SerializableStruct for WithoutOmittedEmptyCollections<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.0.serialize_members(&mut MemberWriter { inner: s })
    }
}

/// The serializer the wrapped shape is walked with: every call is forwarded to the next
/// serializer out unchanged, except a catalogued collection member holding nothing, which is
/// not forwarded at all — and a structure or a collection, which is re-entered so the rule
/// reaches every depth.
struct MemberWriter<'a> {
    inner: &'a mut dyn ShapeSerializer,
}

impl ShapeSerializer for MemberWriter<'_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.inner
            .write_struct(schema, &WithoutOmittedEmptyCollections(value))
    }

    /// The one omission: a catalogued member holding no element writes no key.
    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        if omits_an_empty_collection(schema) && written_elements(write_elements)? == 0 {
            return Ok(());
        }
        self.inner
            .write_list(schema, &|inner| write_elements(&mut MemberWriter { inner }))
    }

    /// A map is subject to the same rule: a catalogued member of either collection type
    /// holding nothing writes no key, so a catalogue entry naming a map member needs no
    /// further code here.
    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        if omits_an_empty_collection(schema) && written_elements(write_entries)? == 0 {
            return Ok(());
        }
        self.inner
            .write_map(schema, &|inner| write_entries(&mut MemberWriter { inner }))
    }

    fn write_boolean(&mut self, schema: &Schema, value: bool) -> Result<(), SerdeError> {
        self.inner.write_boolean(schema, value)
    }

    fn write_byte(&mut self, schema: &Schema, value: i8) -> Result<(), SerdeError> {
        self.inner.write_byte(schema, value)
    }

    fn write_short(&mut self, schema: &Schema, value: i16) -> Result<(), SerdeError> {
        self.inner.write_short(schema, value)
    }

    fn write_integer(&mut self, schema: &Schema, value: i32) -> Result<(), SerdeError> {
        self.inner.write_integer(schema, value)
    }

    fn write_long(&mut self, schema: &Schema, value: i64) -> Result<(), SerdeError> {
        self.inner.write_long(schema, value)
    }

    fn write_float(&mut self, schema: &Schema, value: f32) -> Result<(), SerdeError> {
        self.inner.write_float(schema, value)
    }

    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        self.inner.write_double(schema, value)
    }

    fn write_big_integer(&mut self, schema: &Schema, value: &BigInteger) -> Result<(), SerdeError> {
        self.inner.write_big_integer(schema, value)
    }

    fn write_big_decimal(&mut self, schema: &Schema, value: &BigDecimal) -> Result<(), SerdeError> {
        self.inner.write_big_decimal(schema, value)
    }

    fn write_string(&mut self, schema: &Schema, value: &str) -> Result<(), SerdeError> {
        self.inner.write_string(schema, value)
    }

    fn write_blob(&mut self, schema: &Schema, value: &[u8]) -> Result<(), SerdeError> {
        self.inner.write_blob(schema, value)
    }

    fn write_timestamp(&mut self, schema: &Schema, value: &DateTime) -> Result<(), SerdeError> {
        self.inner.write_timestamp(schema, value)
    }

    fn write_document(&mut self, schema: &Schema, value: &Document) -> Result<(), SerdeError> {
        self.inner.write_document(schema, value)
    }

    fn write_null(&mut self, schema: &Schema) -> Result<(), SerdeError> {
        self.inner.write_null(schema)
    }
}

/// A serializer that writes NOTHING and counts the values written to it, so a collection's
/// length is known before the collection is written ([`written_elements`]).
///
/// A structure, a nested list and a nested map count as the ONE value they are and are not
/// entered: the count wanted is of the elements of the collection being asked about, and
/// entering them would do work for a value this never writes.
struct CountingSerializer {
    /// The values written so far.
    elements: usize,
}

impl ShapeSerializer for CountingSerializer {
    fn write_struct(
        &mut self,
        _schema: &Schema,
        _value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_list(
        &mut self,
        _schema: &Schema,
        _write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_map(
        &mut self,
        _schema: &Schema,
        _write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_boolean(&mut self, _schema: &Schema, _value: bool) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_byte(&mut self, _schema: &Schema, _value: i8) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_short(&mut self, _schema: &Schema, _value: i16) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_integer(&mut self, _schema: &Schema, _value: i32) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_long(&mut self, _schema: &Schema, _value: i64) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_float(&mut self, _schema: &Schema, _value: f32) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_double(&mut self, _schema: &Schema, _value: f64) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_big_integer(
        &mut self,
        _schema: &Schema,
        _value: &BigInteger,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_big_decimal(
        &mut self,
        _schema: &Schema,
        _value: &BigDecimal,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_string(&mut self, _schema: &Schema, _value: &str) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_blob(&mut self, _schema: &Schema, _value: &[u8]) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_timestamp(&mut self, _schema: &Schema, _value: &DateTime) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_document(&mut self, _schema: &Schema, _value: &Document) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_null(&mut self, _schema: &Schema) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_schema::{ShapeId, ShapeType};

    /// The catalogued member, as the generated member schema of the geofence-evaluation
    /// answer declares it.
    static EVALUATION_ERRORS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.location#BatchEvaluateGeofencesResponse$Errors",
            "com.amazonaws.location",
            "Errors",
        ),
        ShapeType::List,
        "Errors",
        0,
    );

    /// The member of the SAME NAME on the position-report plane's answer, whose recorded
    /// wire carries it present and empty.
    static REPORT_ERRORS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.location#BatchUpdateDevicePositionResponse$Errors",
            "com.amazonaws.location",
            "Errors",
        ),
        ShapeType::List,
        "Errors",
        0,
    );

    /// A member of the same name declared by a shape of another model, which this seam must
    /// never match.
    static FOREIGN_ERRORS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.example#SomeResponse$Errors",
            "com.example",
            "Errors",
        ),
        ShapeType::List,
        "Errors",
        0,
    );

    /// Another member of the catalogued shape's own batch answer: the catalogue names the
    /// pair, so a different member of a catalogued shape is not reached.
    static EVALUATION_SOMETHING_ELSE: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.location#BatchEvaluateGeofencesResponse$Something",
            "com.amazonaws.location",
            "Something",
        ),
        ShapeType::List,
        "Something",
        0,
    );

    /// A whole shape rather than a member of one, which carries no member name at all.
    static WHOLE_SHAPE: Schema = Schema::new(
        ShapeId::from_static(
            "com.amazonaws.location#BatchEvaluateGeofencesErrorList",
            "com.amazonaws.location",
            "BatchEvaluateGeofencesErrorList",
        ),
        ShapeType::List,
    );

    /// RULE: only a catalogued `(declaring shape, member)` pair of this model omits its
    /// empty collection. The rows differ along what the rule keys on: the declaring shape,
    /// the member name, the namespace, and whether the schema is a member at all.
    #[test]
    fn only_a_catalogued_member_of_this_model_is_omitted() {
        let rows: [(&str, &Schema, bool); 5] = [
            ("the geofence-evaluation batch's errors", &EVALUATION_ERRORS, true),
            ("the position-report batch's errors", &REPORT_ERRORS, false),
            ("a member of the same name in another model", &FOREIGN_ERRORS, false),
            (
                "another member of the catalogued shape",
                &EVALUATION_SOMETHING_ELSE,
                false,
            ),
            ("the list shape itself rather than a member", &WHOLE_SHAPE, false),
        ];
        for (case, schema, expected) in rows {
            let omitted = omits_an_empty_collection(schema);
            assert_eq!(
                omitted, expected,
                "case {case:?}: expected omits_an_empty_collection {expected}, got {omitted}"
            );
        }
    }

    /// RULE: the length of a collection is read without writing any of it, whatever the
    /// elements are. The rows span the counts the seam has to tell apart and the element
    /// kinds a catalogued member could hold.
    #[test]
    fn a_collections_length_is_counted_without_writing_it() {
        let rows: [(&str, usize); 4] = [
            ("no elements", 0),
            ("one element", 1),
            ("two elements", 2),
            ("a full batch", 10),
        ];
        for (case, count) in rows {
            let counted = written_elements(&|s| {
                for index in 0..count {
                    s.write_integer(&WHOLE_SHAPE, index as i32)?;
                }
                Ok(())
            })
            .expect("counting writes nothing and cannot fail");
            assert_eq!(
                counted, count,
                "case {case:?}: expected {count} counted elements, got {counted}"
            );
        }
    }
}
