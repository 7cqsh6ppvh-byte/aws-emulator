// SPDX-License-Identifier: CC0-1.0

//! How a TRAVEL TIME of this service goes on the JSON wire: as the whole number of
//! seconds it is.
//!
//! WHY THIS MODULE EXISTS. A duration this service reports is a count of SECONDS —
//! `RouteMatrixEntry$DurationSeconds` is "the expected duration of travel for the route",
//! and the route calculators answer one as a whole number of them (the recorded answers
//! carry `506`, with no fractional part). The member's modelled type is
//! `SensitiveDouble`, and the vendored JSON writer renders a double by handing
//! `Number::Float` to the JSON value writer
//! (`vendor/smithy-schema-server/src/json.rs::write_double`), which spells a whole value
//! with an empty fractional part — so a travel time left the emulator as `506.0` where
//! the service answers `506`. A client that reads a duration as an integer (JSON parsers
//! that distinguish the two number kinds do) sees a different type on every route it
//! asks for.
//!
//! The structural choice belongs in that writer, which is read-only from inside the
//! emulator, so this module closes it on the SERVICE side, at the typed output seam: an
//! operation whose `Operation::Output` is [`WholeSecondDurations<O>`] is serialized with
//! every `DurationSeconds` member written as the number its own value spells — an integer
//! for a whole count of seconds — and nothing else about the walk changes. Each member
//! keeps the schema, the name and the order the model gave it, and every other member,
//! `Distance` included, is written by the codec itself.
//!
//! WHICH members it reaches is the MODEL's own naming: a member called `DurationSeconds`
//! states its unit in its name and this service declares the member on both of its route
//! shapes (`RouteMatrixEntry` and, for a single route, `Leg` and `CalculateRouteSummary`
//! — `smithy_query(query="shape",shape="RouteMatrixEntry,Leg")`), so an operation that
//! reports a travel time names this wrapper as its output and the rule holds for every
//! one of them.

use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::Schema;
use ::aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};
use std::str::FromStr;

/// The member whose value is a count of seconds, as the model spells it.
const DURATION_SECONDS_MEMBER: &str = "DurationSeconds";

/// The number a duration of `seconds` is written as: the whole count it is where it is
/// whole (`506`), and the value itself where it carries a fraction of a second.
///
/// A value with no decimal form at all (a NaN, an infinity) has no such rendering; see
/// [`DurationSerializer::write_double`], which leaves one to the framework.
#[must_use]
fn whole_seconds_text(seconds: f64) -> Option<String> {
    (seconds.is_finite() && seconds.fract() == 0.0).then(|| format!("{seconds:.0}"))
}

/// One operation output, serialized with every travel time written as the whole number of
/// seconds it is.
///
/// Named as an operation's `Operation::Output`; the handler builds the modelled output it
/// always built and wraps it in this.
pub struct WholeSecondDurations<T>(pub T);

impl<T: SerializableStruct> SerializableStruct for WholeSecondDurations<T> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.0.serialize_members(&mut DurationSerializer { inner: s })
    }
}

/// One structure NESTED under a wrapped output, re-wrapped so the rule reaches every
/// depth: a travel time sits inside a cell, inside a row, inside the matrix, and the
/// framework's codec walks a nested structure with its OWN serializer, so the wrapper has
/// to re-enter at each level.
struct Nested<'a>(&'a dyn SerializableStruct);

impl SerializableStruct for Nested<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.0.serialize_members(&mut DurationSerializer { inner: s })
    }
}

/// The serializer the wrapped output is walked with: every call is forwarded to the
/// codec's own serializer unchanged, except a double written for a `DurationSeconds`
/// member, which is written as the number its own value spells.
struct DurationSerializer<'a> {
    inner: &'a mut dyn ShapeSerializer,
}

impl ShapeSerializer for DurationSerializer<'_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.inner.write_struct(schema, &Nested(value))
    }

    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner
            .write_list(schema, &|inner| write_elements(&mut DurationSerializer { inner }))
    }

    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner
            .write_map(schema, &|inner| write_entries(&mut DurationSerializer { inner }))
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

    /// The one rewrite: a double written for the member that counts SECONDS, carrying the
    /// number its own value spells as the arbitrary-precision decimal the codec renders
    /// as a bare JSON number.
    ///
    /// Every other double — a distance, a coordinate — is written by the codec itself,
    /// and so is a duration carrying a fraction of a second or no decimal form at all.
    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        if schema.member_name() == Some(DURATION_SECONDS_MEMBER) {
            if let Some(whole) = whole_seconds_text(value).and_then(|text| {
                BigDecimal::from_str(&text).ok()
            }) {
                return self.inner.write_big_decimal(schema, &whole);
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole count of seconds is written as that count, and a value that is not a whole
    /// count of seconds has no such rendering: the rows span whole values of either sign,
    /// a fraction of a second, and the values with no decimal form at all.
    #[test]
    fn a_whole_count_of_seconds_renders_without_a_fractional_part() {
        for (case, seconds, expected) in [
            ("a travel time", 506.0, Some("506")),
            ("no time at all", 0.0, Some("0")),
            ("a long haul", 1_234_567.0, Some("1234567")),
            ("half a second", 506.5, None),
            ("a fraction", 0.25, None),
            ("not a number", f64::NAN, None),
            ("an infinity", f64::INFINITY, None),
        ] {
            let rendered = whole_seconds_text(seconds);
            assert_eq!(
                rendered.as_deref(),
                expected,
                "case {case:?}: expected {expected:?} for {seconds}, got {rendered:?}"
            );
        }
    }
}
