// SPDX-License-Identifier: CC0-1.0

//! What this service's wire body carries.
//!
//! RULE: this service speaks `restJson1` (`smithy_query(query="service_info")` reports
//! protocols `[restJson1]` for `AWSLakeFormation` 2017-03-31), and a `restJson1` failure
//! names its error SHAPE in the `x-amzn-errortype` response header, so the BODY of a
//! failure carries the error shape's own modelled members and nothing else — no shape
//! DISCRIMINATOR member. Every error shape of this model declares the single member
//! `Message` (`smithy_query(query="shape",shape="InvalidInputException")` and its
//! neighbours), so a refusal's body is exactly that one member.
//!
//! WHY it matters: a client that compares, logs or schema-validates the error body — a
//! strict JSON decoder, a recorded-response fixture, body diffing in a test — sees a member
//! AWS never sends, and tooling that keys off `__type` reads a discriminator that would be
//! absent against AWS, so the error class is derived from the wrong place.
//!
//! WHERE IT IS APPLIED. The rule, the codec that serves it and why the framework's shared
//! renderer cannot be changed are
//! [`::service_common::rest_json_error_body`]'s — the tree's one `restJson1` codec of this
//! class, which this service holds rather than copies. This service takes it at the two
//! seams it owns over the answers it writes:
//!
//! * [`smithy_server_runtime::Service::override_protocol`] hands the dispatch walk
//!   [`LakeFormationRestJson`], which serializes every failure a HANDLER raised;
//! * [`smithy_server_runtime::Service::override_routing_error`] answers a request this
//!   service claimed that names no modelled operation, through
//!   [`with_served_error_body`].
//!
//! One class is left as the framework writes it, and cannot be reached from a service seam:
//! a refusal rendered BEFORE a handler runs (an absent required member, a value outside a
//! modelled bound, an unauthenticated caller). The dispatch walk renders those from the
//! protocol's pre-dispatch ENVELOPE — a framework enum describing which protocol family
//! states the failure, not a response this crate is handed — and `override_refusal` chooses
//! only the code and the message inside it. The status, every header including
//! `x-amzn-errortype`, and request deserialization stay with the framework renderer that
//! owns them.
//!
//! What a SUCCESS body carries is the neighbouring rule in
//! [`super::served_data_lake_settings_members`], applied at this same protocol seam: the
//! members a served `DataLakeSettings` carries that this checkout's model declares nowhere.
//! Every other success is the framework renderer's own, byte for byte.

use ::aws_smithy_runtime_api::http::{Request, Response};
use ::aws_smithy_schema::serde::{SerializableStruct, ShapeDeserializer};
use ::aws_smithy_schema::{Schema, ShapeId};
use ::aws_smithy_schema_server::protocol::{ProtocolError, ServerProtocol};
use ::service_common::rest_json_error_body::ServedErrorBodyRestJson;

/// One already-rendered failure as this service answers it, for the seam that is handed a
/// whole response rather than driving the codec.
pub use ::service_common::error_type_locator::without_error_shape_in_body as with_served_error_body;

/// This service's wire codec: the shared `restJson1` codec that answers a failure with the
/// error shape's own modelled members ([`ServedErrorBodyRestJson`]), wrapped so that a
/// SUCCESS carries the unmodelled members the served wire carries
/// ([`super::served_data_lake_settings_members`]).
#[derive(Debug)]
pub struct LakeFormationRestJson {
    inner: ServedErrorBodyRestJson,
}

impl LakeFormationRestJson {
    /// Build the codec once, at service construction:
    /// [`smithy_server_runtime::Service::override_protocol`] hands back a borrow of it and
    /// must never build one per request.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: ServedErrorBodyRestJson::new(),
        }
    }
}

impl Default for LakeFormationRestJson {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerProtocol for LakeFormationRestJson {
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
        let resp = self
            .inner
            .serialize_output(output, output_schema, operation_name, success_status)?;
        Ok(super::served_data_lake_settings_members::with_served_success_body(
            operation_name,
            resp,
        ))
    }

    fn serialize_error(
        &self,
        error: &dyn SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<Self::Response, ProtocolError> {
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
