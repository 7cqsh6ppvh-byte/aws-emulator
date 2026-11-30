// SPDX-License-Identifier: CC0-1.0

//! How this control plane READS a `boolean` member a request carries as a JSON string: as
//! the boolean that string names, rather than as a body it cannot read.
//!
//! # The rule
//!
//! API Gateway reads a request body with a JSON parser that COERCES a scalar to the type
//! the member declares, so a member modelled `boolean` — `CreateStage$AutoDeploy`,
//! `RouteSettings$DetailedMetricsEnabled`, `Api$DisableExecuteApiEndpoint`, every other
//! one — carried as a STRING names a boolean and the request is SERVED (the recorded
//! service answers such a create 201, with the member reported as the boolean it named)
//! rather than refused. The string names true by the spelling of true, in any case, and
//! names false otherwise — which is why a word that is no boolean spelling at all is served
//! too. A value that is no boolean and no string names no boolean and is refused as before.
//!
//! The reading is the MEMBER'S TYPE's, not one operation's: every `boolean` member of
//! every operation of this service is read this way, at every nesting level the body
//! carries one, which is what keeps a create, its patch and the nested settings blocks
//! from reading the same spelling three ways.
//!
//! # Why the reading lives at the protocol seam
//!
//! The body is deserialized before any handler runs, so a handler never sees such a
//! request: the codec refused it and nothing was stored. The one place to state how a
//! value is read is the protocol seam [`crate::service`] already owns, where the
//! content-handling reading beside this one lives ([`super::content_handling_strategy`],
//! whose module header states the whole seam's reasoning).
//!
//! A member whose value comes from the request's URI, query string or headers is NOT read
//! here: such a value is TEXT, and the framework's binding deserializer already reads a
//! boolean out of it by its spelling. Only a member of the BODY — the one place a JSON
//! type distinction exists — is read through this.
//!
//! The wrapper costs one stack frame per nesting level and nothing else: no copy of the
//! body. The one value it holds is the single boolean a member stated — a member carrying a
//! container instead is read through the codec's own document reading, which is bounded by
//! the same body size and nesting depth the framework already bounds, and then refused.

use aws_smithy_schema::serde::{SerdeError, ShapeDeserializer};
use aws_smithy_schema::{Schema, ShapeType};
use aws_smithy_types::{BigDecimal, BigInteger, Blob, DateTime, Document};

use super::content_handling_strategy::InnerDeserializer;

/// The input deserializer a request is read through, reading a boolean member the way this
/// service reads one (see the module header). Called from the protocol seam, which hands
/// the framework's own deserializer in.
pub(super) fn reading<'a>(
    inner: Box<dyn ShapeDeserializer + 'a>,
) -> Box<dyn ShapeDeserializer + 'a> {
    Box::new(Reading(inner))
}

/// Whether `member` is a boolean member of the BODY — the only member this reading applies
/// to.
///
/// The type comes from the member's own schema, so the reading covers exactly the members
/// the model declares `boolean` and cannot drift from it. A member bound to the URI, the
/// query string or a header carries TEXT, which the framework's binding deserializer
/// already reads a boolean out of by its spelling, so it is left to it.
fn reads_a_body_boolean(member: &Schema) -> bool {
    if member.shape_type() != ShapeType::Boolean {
        return false;
    }
    member.http_label().is_none()
        && member.http_query().is_none()
        && member.http_query_params().is_none()
        && member.http_header().is_none()
        && member.http_prefix_headers().is_none()
        && member.http_payload().is_none()
}

/// The boolean a body member states, or `None` when it states no value at all (`null`,
/// which is how a body says the member is absent).
///
/// The value is read AS A DOCUMENT through the codec itself, which is what keeps the body's
/// own reading in step whichever branch is taken: the value is consumed either way.
///
/// A string is read as the boolean it NAMES: the spelling of true, in any case, names true,
/// and every other string names false — the reading the recorded service applies, which is
/// why it serves a create whose boolean member carries a word that is no boolean spelling
/// at all instead of refusing it. A value that is no boolean and no string states no
/// boolean and is refused naming what it carried instead.
fn stated_boolean(
    member: &Schema,
    inner: &mut dyn ShapeDeserializer,
) -> Result<Option<bool>, SerdeError> {
    match inner.read_document(member)? {
        Document::Null => Ok(None),
        Document::Bool(value) => Ok(Some(value)),
        Document::String(value) => Ok(Some(value.eq_ignore_ascii_case(TRUE_SPELLING))),
        Document::Number(_) => Err(SerdeError::custom("expected boolean, got number")),
        Document::Array(_) => Err(SerdeError::custom("expected boolean, got array")),
        Document::Object(_) => Err(SerdeError::custom("expected boolean, got object")),
    }
}

/// The one spelling a string names true by: every other string names false.
const TRUE_SPELLING: &str = "true";

/// The deserializer an input is read with: every call is the codec's own, except a boolean
/// member of the body, which is read as the module header states.
///
/// A nested structure, list or map re-enters the wrapper, because the codec walks each level
/// with its own deserializer — so a boolean nested in a settings block is read the same way
/// as one at the top of the body.
struct Reading<D>(D);

impl<D: InnerDeserializer> ShapeDeserializer for Reading<D> {
    /// The one place the reading is applied: the boolean a member states is handed to the
    /// consumer, and a member stating no value at all is not handed over, so the input
    /// carries nothing for it exactly as an omitted member does.
    fn read_struct(
        &mut self,
        schema: &Schema,
        consumer: &mut dyn FnMut(&Schema, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.0.get().read_struct(schema, &mut |member, inner| {
            if !reads_a_body_boolean(member) {
                return consumer(member, &mut Reading(inner));
            }
            match stated_boolean(member, inner)? {
                Some(value) => consumer(member, &mut Stated(value)),
                None => Ok(()),
            }
        })
    }

    fn read_list(
        &mut self,
        schema: &Schema,
        consumer: &mut dyn FnMut(&mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.0
            .get()
            .read_list(schema, &mut |inner| consumer(&mut Reading(inner)))
    }

    fn read_map(
        &mut self,
        schema: &Schema,
        consumer: &mut dyn FnMut(String, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.0
            .get()
            .read_map(schema, &mut |key, inner| consumer(key, &mut Reading(inner)))
    }

    fn read_boolean(&mut self, schema: &Schema) -> Result<bool, SerdeError> {
        self.0.get().read_boolean(schema)
    }

    fn read_byte(&mut self, schema: &Schema) -> Result<i8, SerdeError> {
        self.0.get().read_byte(schema)
    }

    fn read_short(&mut self, schema: &Schema) -> Result<i16, SerdeError> {
        self.0.get().read_short(schema)
    }

    fn read_integer(&mut self, schema: &Schema) -> Result<i32, SerdeError> {
        self.0.get().read_integer(schema)
    }

    fn read_long(&mut self, schema: &Schema) -> Result<i64, SerdeError> {
        self.0.get().read_long(schema)
    }

    fn read_float(&mut self, schema: &Schema) -> Result<f32, SerdeError> {
        self.0.get().read_float(schema)
    }

    fn read_double(&mut self, schema: &Schema) -> Result<f64, SerdeError> {
        self.0.get().read_double(schema)
    }

    fn read_big_integer(&mut self, schema: &Schema) -> Result<BigInteger, SerdeError> {
        self.0.get().read_big_integer(schema)
    }

    fn read_big_decimal(&mut self, schema: &Schema) -> Result<BigDecimal, SerdeError> {
        self.0.get().read_big_decimal(schema)
    }

    fn read_string(&mut self, schema: &Schema) -> Result<String, SerdeError> {
        self.0.get().read_string(schema)
    }

    fn read_blob(&mut self, schema: &Schema) -> Result<Blob, SerdeError> {
        self.0.get().read_blob(schema)
    }

    fn read_timestamp(&mut self, schema: &Schema) -> Result<DateTime, SerdeError> {
        self.0.get().read_timestamp(schema)
    }

    fn read_document(&mut self, schema: &Schema) -> Result<Document, SerdeError> {
        self.0.get().read_document(schema)
    }

    fn is_null(&self) -> bool {
        self.0.peek().is_null()
    }

    fn read_null(&mut self) -> Result<(), SerdeError> {
        self.0.get().read_null()
    }

    fn container_size(&self) -> Option<usize> {
        self.0.peek().container_size()
    }
}

/// The deserializer the boolean a member stated is handed to the consumer through: it reads
/// nothing further of the request and answers with that one value.
///
/// The member is modelled `boolean`, so the boolean is the only thing asked of it; a
/// document read answers the same value, and every other read states that this is not a
/// value of another type.
struct Stated(bool);

impl Stated {
    /// What a read of another type is answered with: the member is a boolean.
    fn not_a_boolean(&self, asked: &str) -> SerdeError {
        SerdeError::custom(format!("a boolean member is read as a boolean, not as {asked}"))
    }
}

impl ShapeDeserializer for Stated {
    fn read_struct(
        &mut self,
        _schema: &Schema,
        _consumer: &mut dyn FnMut(&Schema, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        Err(self.not_a_boolean("a structure"))
    }

    fn read_list(
        &mut self,
        _schema: &Schema,
        _consumer: &mut dyn FnMut(&mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        Err(self.not_a_boolean("a list"))
    }

    fn read_map(
        &mut self,
        _schema: &Schema,
        _consumer: &mut dyn FnMut(String, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        Err(self.not_a_boolean("a map"))
    }

    /// The one read a boolean member makes: the boolean the body stated.
    fn read_boolean(&mut self, _schema: &Schema) -> Result<bool, SerdeError> {
        Ok(self.0)
    }

    fn read_byte(&mut self, _schema: &Schema) -> Result<i8, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_short(&mut self, _schema: &Schema) -> Result<i16, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_integer(&mut self, _schema: &Schema) -> Result<i32, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_long(&mut self, _schema: &Schema) -> Result<i64, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_float(&mut self, _schema: &Schema) -> Result<f32, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_double(&mut self, _schema: &Schema) -> Result<f64, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_big_integer(&mut self, _schema: &Schema) -> Result<BigInteger, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_big_decimal(&mut self, _schema: &Schema) -> Result<BigDecimal, SerdeError> {
        Err(self.not_a_boolean("a number"))
    }

    fn read_string(&mut self, _schema: &Schema) -> Result<String, SerdeError> {
        Err(self.not_a_boolean("a string"))
    }

    fn read_blob(&mut self, _schema: &Schema) -> Result<Blob, SerdeError> {
        Err(self.not_a_boolean("a blob"))
    }

    fn read_timestamp(&mut self, _schema: &Schema) -> Result<DateTime, SerdeError> {
        Err(self.not_a_boolean("a timestamp"))
    }

    fn read_document(&mut self, _schema: &Schema) -> Result<Document, SerdeError> {
        Ok(Document::Bool(self.0))
    }

    /// The member stated a value, so it is not absent: a reader that called itself null
    /// would have the generated read skip the boolean the body does carry.
    fn is_null(&self) -> bool {
        false
    }

    fn read_null(&mut self) -> Result<(), SerdeError> {
        Err(self.not_a_boolean("null"))
    }

    fn container_size(&self) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::reads_a_body_boolean;

    /// RULE: the reading applies to exactly the members the model declares `boolean` and
    /// carries in the BODY; a member of another type, and a boolean bound to the request's
    /// URI or query string, is not one.
    ///
    /// Asked of the REAL member schemas of this model's operations, so the predicate is
    /// pinned against the model rather than against a schema written here: sources
    /// `smithy_query(query="shape", shape="CreateStageRequest")`,
    /// `smithy_query(query="shape", shape="CreateApiRequest")` and
    /// `smithy_query(query="shape", shape="RouteSettings")`.
    #[test]
    fn only_a_boolean_member_of_the_body_is_read_as_a_boolean() {
        let rows: [(&'static aws_smithy_schema::Schema, &str, bool); 8] = [
            (
                crate::ops::types::CREATE_STAGE_INPUT_SCHEMA,
                "AutoDeploy",
                true,
            ),
            // The same input's other members: a URI label, a required string, a map.
            (crate::ops::types::CREATE_STAGE_INPUT_SCHEMA, "ApiId", false),
            (
                crate::ops::types::CREATE_STAGE_INPUT_SCHEMA,
                "StageName",
                false,
            ),
            (
                crate::ops::types::CREATE_STAGE_INPUT_SCHEMA,
                "StageVariables",
                false,
            ),
            (
                crate::ops::types::CREATE_API_INPUT_SCHEMA,
                "DisableExecuteApiEndpoint",
                true,
            ),
            (
                crate::ops::types::CREATE_API_INPUT_SCHEMA,
                "DisableSchemaValidation",
                true,
            ),
            (crate::ops::types::CREATE_API_INPUT_SCHEMA, "Name", false),
            (
                crate::ops::types::UPDATE_STAGE_INPUT_SCHEMA,
                "AutoDeploy",
                true,
            ),
        ];

        for (schema, member_name, expected) in rows {
            let member = schema
                .members()
                .iter()
                .find(|member| member.member_name() == Some(member_name))
                .unwrap_or_else(|| panic!("case {member_name:?}: the shape declares this member"));
            let read = reads_a_body_boolean(member);
            assert_eq!(
                read, expected,
                "case {member_name:?}: expected a body boolean {expected}, got {read}"
            );
        }
    }
}
