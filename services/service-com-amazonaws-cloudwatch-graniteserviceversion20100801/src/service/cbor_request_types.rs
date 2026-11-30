// SPDX-License-Identifier: CC0-1.0

//! The layer that READS an `rpcv2Cbor` request into an operation's input shape, and the one
//! refusal it makes: a body member whose CBOR item the modelled type of the member it is bound
//! to is never read from.
//!
//! # The rule
//!
//! Reading a request into an input shape and WEIGHING the values it read are two layers, and a
//! client is answered differently by each. A value whose CBOR major type the modelled member
//! cannot be read from never becomes a value at all, so no bound declared on it is ever
//! reached: the request is refused by the PROTOCOL, in the serialization class of the framework
//! in front of the service ([`super::cbor_error_envelope`]), before the constraint walk runs
//! and before any handler sees it — where a value that WAS read and then broke a rule the model
//! declares is the request-validation class
//! ([`super::query_compatible_errors::VALIDATION`]). A client branching on the class decides
//! from it whether to fix its serializer or fix a value, so the two must not be answered alike.
//!
//! The framework renders both as the request-validation class
//! (`vendor/smithy-server-runtime/src/pre_dispatch.rs`, where every `ProtocolError::Serde`
//! takes that code and the sentence is the codec's own diagnostic), and the vendored tree is
//! read-only from a service crate — so the separation is made here, at the layer the framework
//! hands the request AND the operation's input schema to: the CBOR codec's own
//! [`ServerProtocol::deserialize_input`]. That is the one seam where the decision is available
//! for EVERY operation of this service without naming any of them, because the framework's
//! per-request sequence asks the protocol of the request to read the body against
//! `Operation::INPUT_SCHEMA`.
//!
//! # What decides it
//!
//! Nothing of this service: which items a modelled member is read from, and the walk of a
//! body's top-level members against an operation's input schema, are the tree's shared answer
//! to that question (`service_common::cbor_wire_values`, the CBOR counterpart of the JSON one
//! beside it), so no second service can answer it differently. What belongs HERE is only where
//! that answer is asked — the codec of this route — and the class its refusal travels in.
//!
//! A member the input shape does not declare is left exactly where it was, and so is every item
//! whose type the member DOES read, which is what keeps this layer from refusing a request the
//! codec would have read.
//!
//! # What is left to the codec, deliberately
//!
//! * bytes that are not a CBOR map at all: they encode no input of any operation, and that
//!   refusal belongs to the route's own framing rule
//!   (`super::cbor_error_envelope::unframable_request_refusal`);
//! * a body the shared walk cannot read — a compressed one, or a map whose keys are not
//!   definite text — which is read by the codec as before;
//! * a value nested inside a list, a map or a structure, which is out of that walk's reach;
//! * the VALUE a readable item holds — a number past its member's range, a string outside a
//!   `@pattern` — which is the weighing layer's, as it always was.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerializableStruct, ShapeDeserializer};
use aws_smithy_schema::{Schema, ShapeId};
use aws_smithy_schema_server::rpc::{HttpRpcServerProtocol, Rpcv2Cbor};
use aws_smithy_schema_server::{CborCodec, ProtocolError, ServerProtocol};
use service_common::cbor_wire_values::carries_an_unreadable_item;

/// The codec of this service's `rpcv2Cbor` route, reading a request as [the module docs](self)
/// state: the protocol's own codec, with the one refusal that belongs to the reading layer
/// taken before the body is handed to it.
///
/// Everything else is DELEGATED, including the whole of the answering direction: the codec a
/// request is read with and the codec its answer is written with are one object, so what this
/// layer changes is a single decision rather than a protocol. The delegate is the very codec
/// the generated entry declares for this protocol — that codec takes no model input
/// (`aws_smithy_schema_server::rpc::Rpcv2Cbor`), so no second configuration of it exists to
/// drift.
#[derive(Debug)]
pub struct ReadingTheCborRequest {
    codec: HttpRpcServerProtocol<CborCodec>,
}

impl ReadingTheCborRequest {
    /// The route's codec, with the reading layer's refusal in front of it.
    #[must_use]
    pub fn new() -> Self {
        Self { codec: Rpcv2Cbor() }
    }
}

impl Default for ReadingTheCborRequest {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerProtocol for ReadingTheCborRequest {
    type Request = RtRequest;
    type Response = RtResponse;

    fn protocol_id(&self) -> &ShapeId {
        self.codec.protocol_id()
    }

    fn routing_key<'a>(&self, request: &'a RtRequest) -> Result<&'a str, ProtocolError> {
        self.codec.routing_key(request)
    }

    fn deserialize_input<'a>(
        &self,
        request: &'a RtRequest,
        input_schema: &Schema,
    ) -> Result<Box<dyn ShapeDeserializer + 'a>, ProtocolError> {
        if let Some(refusal) = unreadable_member(request, input_schema) {
            return Err(refusal);
        }
        self.codec.deserialize_input(request, input_schema)
    }

    fn serialize_output(
        &self,
        output: &dyn SerializableStruct,
        output_schema: &Schema,
        operation_name: &str,
        success_status: u16,
    ) -> Result<RtResponse, ProtocolError> {
        self.codec
            .serialize_output(output, output_schema, operation_name, success_status)
    }

    fn serialize_error(
        &self,
        error: &dyn SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<RtResponse, ProtocolError> {
        self.codec
            .serialize_error(error, error_schema, error_code, http_status)
    }

    fn serialize_event_stream_message(
        &self,
        event_type: &str,
        is_exception: bool,
        event: &dyn SerializableStruct,
        event_schema: &Schema,
    ) -> Result<RtResponse, ProtocolError> {
        self.codec
            .serialize_event_stream_message(event_type, is_exception, event, event_schema)
    }
}

/// The failure a request carrying an item no modelled member reads earns, or `None` when every
/// item the body holds at a declared member is one that member is read from.
///
/// It is the PROTOCOL's failure rather than a statement about any member's value, so it travels
/// as the transport-level class the framework answers a body it cannot process under; the
/// sentence is a fixed one, because the class this route answers such a refusal in states no
/// sentence at all ([`super::cbor_error_envelope`]) and nothing of the request is carried into
/// it.
fn unreadable_member(request: &RtRequest, input_schema: &Schema) -> Option<ProtocolError> {
    let body = request.body().bytes()?;
    carries_an_unreadable_item(body, input_schema)
        .then(|| ProtocolError::Malformed(UNREADABLE_ITEM.to_string()))
}

/// What the reading layer states internally about such a request. It names no member, no value
/// and no type: the class this route answers it in carries no sentence to a client, and an
/// internal diagnostic is not one a service states.
const UNREADABLE_ITEM: &str = "a member of the request body is of a type the model does not \
                               read that member from";
