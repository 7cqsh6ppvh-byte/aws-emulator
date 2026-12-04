// SPDX-License-Identifier: CC0-1.0

//! WHICH members a SUCCESS document of this signaling endpoint states, and what it states for
//! one the service has no value for.
//!
//! # The rule
//!
//! A success body of this endpoint carries the output shape's own body members — every one of
//! them — and a member the service has no value for is stated as JSON `null` rather than left
//! out. Recorded behaviour is what fixes it: `SendAlexaOfferToMaster` is answered 200 with
//! `{"Answer": null}` for an offer no connected master peer answered, not with an empty
//! object, and `GetIceServerConfig` is answered with its own member in the same document
//! shape. An SDK reading such a document reports "no answer" for a key whose value is `null`
//! and substitutes nothing at all for a key the document does not carry, so dropping the key
//! loses the one fact the response is about: the offer was accepted and no peer answered it.
//!
//! The rule keys on the SHAPE, not on a member name or an operation: whatever this endpoint's
//! models declare as a body member of an output is stated, so two operations cannot answer
//! one absent value two ways. Members bound to the REQUEST/RESPONSE envelope rather than to
//! the JSON object (a header, the query string, the status code, the raw payload) are not
//! part of the document and are left exactly as the renderer wrote them, and so is every
//! nested shape inside a member that does carry a value.
//!
//! # Why a service needs this
//!
//! The generated serializer writes an absent optional member by writing NOTHING
//! (`vendor/smithy-macros` emits `if let Some(v) = …`), and the shared `restJson1` renderer
//! has no say in it. `vendor/` is read-only, so the correction lives at the one seam a
//! service owns over the documents it writes: [`Service::override_protocol`], which drives
//! the modelled sequence's `serialize_output`.
//!
//! Nothing else about a response changes: the status, the headers, the content type, a
//! modelled failure's envelope and the value of every member the service DID supply stay as
//! the framework's own codec wrote them.
//!
//! What it costs is one stack frame and the member NAMES of the output shape: both are fixed
//! by the model, so no request can choose the work, and nothing of a caller's own size is
//! copied or buffered here.
//!
//! [`Service::override_protocol`]: smithy_server_runtime::Service::override_protocol

use ::aws_smithy_runtime_api::http::{Request, Response};
use ::aws_smithy_schema::serde::{
    SerdeError, SerializableStruct, ShapeDeserializer, ShapeSerializer,
};
use ::aws_smithy_schema::{Schema, ShapeId};
use ::aws_smithy_schema_server::protocol::{ProtocolError, ServerProtocol};
use ::aws_smithy_schema_server::RestJsonServerProtocol;
use ::aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};

/// Whether `member` is part of the JSON DOCUMENT a success is rendered as, rather than of the
/// response envelope around it.
///
/// A member bound to a header, to the query string, to the status code or to the raw payload
/// is written somewhere else entirely, and a `null` for it would mean something else; only a
/// plain body member is subject to the rule above.
fn is_a_document_member(member: &Schema) -> bool {
    member.member_name().is_some()
        && member.http_header().is_none()
        && member.http_prefix_headers().is_none()
        && member.http_query().is_none()
        && member.http_query_params().is_none()
        && member.http_label().is_none()
        && member.http_payload().is_none()
        && member.http_response_code().is_none()
}

/// Whether the whole rule applies to `output_schema`: a shape whose body IS one member's
/// value (`@httpPayload`) has no object to state a key in, so it is rendered untouched.
fn states_its_members(output_schema: &Schema) -> bool {
    output_schema
        .members()
        .iter()
        .all(|member| member.http_payload().is_none())
}

/// One output shape serialized with its own members, plus a JSON `null` for each body member
/// the service supplied no value for.
struct MembersAllStated<'a> {
    inner: &'a dyn SerializableStruct,
    output_schema: &'a Schema,
}

impl SerializableStruct for MembersAllStated<'_> {
    fn serialize_members(&self, serializer: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        // The borrow of `serializer` ends with the tracker, so the nulls below are written
        // through the same serializer the members went to — after them, which is where a key
        // the shape declares last belongs in the object.
        let written = {
            let mut tracker = TrackWritten {
                inner: &mut *serializer,
                written: Vec::new(),
            };
            self.inner.serialize_members(&mut tracker)?;
            tracker.written
        };
        for member in self.output_schema.members() {
            if !is_a_document_member(member) {
                continue;
            }
            let Some(name) = member.member_name() else {
                continue;
            };
            if written.iter().any(|already| already == name) {
                continue;
            }
            serializer.write_null(member)?;
        }
        Ok(())
    }
}

/// The serializer an output's members are written through: every write is the wrapped
/// serializer's own, and the member each one wrote is noted, so the wrapper above knows which
/// keys still have to be stated as `null`.
///
/// A nested shape is handed to the codec whole, so nothing inside a member that carries a
/// value is reached by the rule.
struct TrackWritten<'a> {
    inner: &'a mut dyn ShapeSerializer,
    written: Vec<String>,
}

impl TrackWritten<'_> {
    /// Note a write of whichever member `schema` names.
    fn note(&mut self, schema: &Schema) {
        if let Some(name) = schema.member_name() {
            self.written.push(name.to_string());
        }
    }
}

impl ShapeSerializer for TrackWritten<'_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_struct(schema, value)
    }

    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_list(schema, write_elements)
    }

    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_map(schema, write_entries)
    }

    fn write_boolean(&mut self, schema: &Schema, value: bool) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_boolean(schema, value)
    }

    fn write_byte(&mut self, schema: &Schema, value: i8) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_byte(schema, value)
    }

    fn write_short(&mut self, schema: &Schema, value: i16) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_short(schema, value)
    }

    fn write_integer(&mut self, schema: &Schema, value: i32) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_integer(schema, value)
    }

    fn write_long(&mut self, schema: &Schema, value: i64) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_long(schema, value)
    }

    fn write_float(&mut self, schema: &Schema, value: f32) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_float(schema, value)
    }

    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_double(schema, value)
    }

    fn write_big_integer(&mut self, schema: &Schema, value: &BigInteger) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_big_integer(schema, value)
    }

    fn write_big_decimal(&mut self, schema: &Schema, value: &BigDecimal) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_big_decimal(schema, value)
    }

    fn write_string(&mut self, schema: &Schema, value: &str) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_string(schema, value)
    }

    fn write_blob(&mut self, schema: &Schema, value: &[u8]) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_blob(schema, value)
    }

    fn write_timestamp(&mut self, schema: &Schema, value: &DateTime) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_timestamp(schema, value)
    }

    fn write_document(&mut self, schema: &Schema, value: &Document) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_document(schema, value)
    }

    fn write_null(&mut self, schema: &Schema) -> Result<(), SerdeError> {
        self.note(schema);
        self.inner.write_null(schema)
    }
}

/// The `restJson1` codec whose success document states every body member of the output shape:
/// the model's own protocol in every other respect.
#[derive(Debug)]
pub struct StatedOutputRestJson {
    inner: RestJsonServerProtocol,
}

impl StatedOutputRestJson {
    /// Build the protocol once, at service construction: `Service::override_protocol` hands
    /// back a borrow of it and must never build one per request.
    ///
    /// The route table is EMPTY by design. A protocol's routes are read by
    /// [`ServerProtocol::routing_key`] alone, and the router resolves a request's operation
    /// through the generated service definition's own protocol (whose table is the model's);
    /// an author-overridden protocol drives only the modelled sequence.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: RestJsonServerProtocol::new(&[]),
        }
    }
}

impl Default for StatedOutputRestJson {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerProtocol for StatedOutputRestJson {
    type Request = Request;
    type Response = Response;

    fn protocol_id(&self) -> &ShapeId {
        self.inner.protocol_id()
    }

    fn routing_key<'a>(&self, request: &'a Self::Request) -> Result<&'a str, ProtocolError> {
        self.inner.routing_key(request)
    }

    fn deserialize_input<'a>(
        &self,
        request: &'a Self::Request,
        input_schema: &Schema,
    ) -> Result<Box<dyn ShapeDeserializer + 'a>, ProtocolError> {
        // Nothing about a REQUEST changes: it is read by the model's own codec.
        self.inner.deserialize_input(request, input_schema)
    }

    fn serialize_output(
        &self,
        output: &dyn SerializableStruct,
        output_schema: &Schema,
        operation_name: &str,
        success_status: u16,
    ) -> Result<Self::Response, ProtocolError> {
        if !states_its_members(output_schema) {
            return self
                .inner
                .serialize_output(output, output_schema, operation_name, success_status);
        }
        self.inner.serialize_output(
            &MembersAllStated {
                inner: output,
                output_schema,
            },
            output_schema,
            operation_name,
            success_status,
        )
    }

    fn serialize_error(
        &self,
        error: &dyn SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<Self::Response, ProtocolError> {
        // A FAILURE is the framework's own: what this endpoint's error bodies carry is
        // [`crate::service::rest_json_error_body`]'s, applied over the rendered response.
        self.inner
            .serialize_error(error, error_schema, error_code, http_status)
    }

    fn serialize_event_stream_message(
        &self,
        event_type: &str,
        is_exception: bool,
        event: &dyn SerializableStruct,
        event_schema: &Schema,
    ) -> Result<Self::Response, ProtocolError> {
        self.inner
            .serialize_event_stream_message(event_type, is_exception, event, event_schema)
    }
}
