// SPDX-License-Identifier: CC0-1.0

//! How this service's ENVELOPE writes a response member: the renderings CloudFormation applies
//! that the model-derived serializer does not.
//!
//! Two of them, each stated by the module that owns its rule.
//!
//! 1. **A floating-point member is written as a DOUBLE, always.** CloudFormation's own XML
//!    envelope renders one with its fractional part — a `PercentageCompleted` of a hundred per
//!    cent is `100.0`, never `100`. Rust's shortest decimal rendering drops that part for an
//!    integral value, which is the whole of the difference: an SDK that round-trips the member
//!    then reads a different literal from the one the service wrote, and a client or test
//!    matching the body does not match. That rule is [`rendered_as_a_double`], here.
//! 2. **A reported generated template's ARN and its name are each written a SECOND time**,
//!    under the element the live wire renders beside the modelled member
//!    ([`generated_template_wire_members`]).
//!
//! Neither is about one operation: the first holds for every `double` and `float` the model
//! declares and the second wherever a response carries either member, in each case as a member
//! of the output struct, a member of a struct inside a list, or a map value. So both are
//! applied by the SERIALIZER this service answers modelled requests through
//! ([`smithy_server_runtime::Service::override_protocol`]) rather than by any handler, which
//! cannot reach the rendering of its own output, and both are driven by the member schema the
//! generated code already hands the serializer rather than by the element's name.
//!
//! ONE serializer applies both, because a serializer is re-wrapped on the way into a struct, a
//! list or a map: two wrappers composed would each be re-applied once per level, and the second
//! rendering — which WRITES an element rather than re-rendering one — would then emit that
//! element again for every level of nesting. [`DoublesWithAFractionalPart`] is that serializer,
//! named for the rendering it computes itself: every write delegates to the one the framework's
//! protocol built, unchanged, except a floating-point write — rendered here and handed on as
//! the TEXT of the very same member, so the element name, its position and every other byte of
//! the envelope stay the framework's — and a string write, which is followed by the element the
//! second rule calls for ([`generated_template_wire_members::write_recorded_element`], a no-op
//! for every member that has none). Descending into a struct, a list or a map re-wraps, so both
//! rules reach a member at any depth.

pub mod generated_template_wire_members;

use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};

/// A floating-point value as CloudFormation's envelope writes it: the shortest decimal
/// rendering that round-trips, with a fractional part added when that rendering has none.
///
/// A rendering already carrying a `.` or an exponent is a double to a reader and is left
/// exactly as it is, as is a value that is not a finite number and so has no decimal form at
/// all.
fn rendered_as_a_double(value: f64) -> String {
    let rendered = value.to_string();
    if !value.is_finite() || rendered.contains(['.', 'e', 'E']) {
        return rendered;
    }
    format!("{rendered}.0")
}

/// One struct, serialized through [`DoublesWithAFractionalPart`].
///
/// Needed because a nested struct is written by handing the serializer the struct VALUE: the
/// framework's serializer then drives that value's own members with ITSELF, so the wrapper
/// has to be re-applied on the way in rather than relying on the outer call.
struct StructWithDoubleMembers<'a> {
    inner: &'a dyn SerializableStruct,
}

impl SerializableStruct for StructWithDoubleMembers<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.inner
            .serialize_members(&mut DoublesWithAFractionalPart { inner: s })
    }
}

/// The serializer this service's responses are written through: the framework's, with the
/// renderings this module states applied — every floating-point member rendered the way
/// [`rendered_as_a_double`] states, and a member the live wire renders an element beside
/// followed by that element.
pub struct DoublesWithAFractionalPart<'a> {
    inner: &'a mut dyn ShapeSerializer,
}

impl<'a> DoublesWithAFractionalPart<'a> {
    /// Wrap the serializer the framework's protocol is about to write an output or an error
    /// through.
    pub fn new(inner: &'a mut dyn ShapeSerializer) -> Self {
        Self { inner }
    }
}

impl ShapeSerializer for DoublesWithAFractionalPart<'_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.inner
            .write_struct(schema, &StructWithDoubleMembers { inner: value })
    }

    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner.write_list(schema, &|elements| {
            write_elements(&mut DoublesWithAFractionalPart { inner: elements })
        })
    }

    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner.write_map(schema, &|entries| {
            write_entries(&mut DoublesWithAFractionalPart { inner: entries })
        })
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

    /// A `float` is rendered by the same rule a `double` is: both are floating-point members,
    /// and the envelope writes both with a fractional part.
    fn write_float(&mut self, schema: &Schema, value: f32) -> Result<(), SerdeError> {
        self.inner
            .write_string(schema, &rendered_as_a_double(f64::from(value)))
    }

    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        // Handed on as the TEXT of this same member, so the element the framework would have
        // written is the element it writes — only its characters differ.
        self.inner
            .write_string(schema, &rendered_as_a_double(value))
    }

    fn write_big_integer(&mut self, schema: &Schema, value: &BigInteger) -> Result<(), SerdeError> {
        self.inner.write_big_integer(schema, value)
    }

    fn write_big_decimal(&mut self, schema: &Schema, value: &BigDecimal) -> Result<(), SerdeError> {
        self.inner.write_big_decimal(schema, value)
    }

    /// A string is written exactly as the framework writes it, and is followed by the element
    /// the live wire renders beside it where that member has one — the same text, under that
    /// element's own name ([`generated_template_wire_members`]).
    fn write_string(&mut self, schema: &Schema, value: &str) -> Result<(), SerdeError> {
        self.inner.write_string(schema, value)?;
        generated_template_wire_members::write_recorded_element(self.inner, schema, value)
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

/// One serializable value, written through [`DoublesWithAFractionalPart`].
///
/// This is what the protocol hands the framework's `serialize_output` / `serialize_error` in
/// place of the value it was given, so the whole envelope — status, element names, namespace,
/// request id — stays the framework's and only this module's renderings are applied.
pub struct WithDoublesAsDoubles<'a> {
    inner: &'a dyn SerializableStruct,
}

impl<'a> WithDoublesAsDoubles<'a> {
    pub fn new(inner: &'a dyn SerializableStruct) -> Self {
        Self { inner }
    }
}

impl SerializableStruct for WithDoublesAsDoubles<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.inner
            .serialize_members(&mut DoublesWithAFractionalPart::new(s))
    }
}

#[cfg(test)]
mod tests {
    use super::rendered_as_a_double;

    /// A double is written with a fractional part whatever its magnitude: an integral value
    /// gains one, a value that already has one keeps exactly the digits that round-trip, and
    /// a value with no decimal form at all is left as it is.
    #[test]
    fn a_double_is_written_with_a_fractional_part() {
        for (value, expected) in [
            (100.0_f64, "100.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (-7.0, "-7.0"),
            (33.5, "33.5"),
            (0.125, "0.125"),
            (1e22, "10000000000000000000000.0"),
            (f64::NAN, "NaN"),
        ] {
            let rendered = rendered_as_a_double(value);
            assert_eq!(
                rendered, expected,
                "case {value:?}: expected {expected:?}, got {rendered:?}"
            );
        }
    }
}
