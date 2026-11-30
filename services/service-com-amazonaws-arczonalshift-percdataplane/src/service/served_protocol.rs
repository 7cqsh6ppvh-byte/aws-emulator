// SPDX-License-Identifier: CC0-1.0

//! The codec every request of this service is SERVED in: the model's own `restJson1`, with
//! the two corrections this service's wire carries over the framework's rendering of a
//! failure one of its HANDLERS raised.
//!
//! Each correction is one fact stated in its own module, and this one composes them at the
//! single seam this service owns over the answers it writes,
//! [`smithy_server_runtime::Service::override_protocol`]:
//!
//! * the error BODY of the class ARC answers from the layer in FRONT of its operations — the
//!   access denial — carries that layer's document rather than the operation's
//!   ([`super::denial_envelope`], whose shape list narrows the shared
//!   [`::service_common::rest_json_error_body`] codec held below);
//! * the error SHAPE named in `x-amzn-errortype` is QUALIFIED by the locator of the namespace
//!   that declares it ([`super::error_type_locator`]).
//!
//! Everything else is the framework's, byte for byte: the status, the other headers, request
//! deserialization, and the whole SUCCESS path, which names no error shape at all. A response
//! NO handler produced — a refusal rendered before a handler runs, a routing failure, a
//! transport failure detected up front — is rendered by the framework layer that owns it and
//! is left as that layer writes it, which is also the layer whose namespace would declare its
//! shape; that boundary is [`super::denial_envelope`]'s too.
//!
//! The protocol is built ONCE, at service construction: the seam hands back a borrow of it.

use ::aws_smithy_runtime_api::http::{Request, Response};
use ::aws_smithy_schema::serde::{SerializableStruct, ShapeDeserializer};
use ::aws_smithy_schema::{Schema, ShapeId};
use ::aws_smithy_schema_server::protocol::{ProtocolError, ServerProtocol};
use ::service_common::error_type_locator::with_error_type_locator;
use ::service_common::rest_json_error_body::ServedErrorBodyRestJson;

use super::denial_envelope::ACCESS_DENIAL;
use super::error_type_locator::ShapeLocators;

/// This service's wire protocol (see the module docs).
#[derive(Debug)]
pub(super) struct ZonalShiftRestJson {
    /// The shared codec of the body rule, which this service holds rather than copies,
    /// narrowed to the class the layer in front of its operations answers.
    inner: ServedErrorBodyRestJson,
    /// Which locator qualifies which error shape.
    locators: ShapeLocators,
}

impl ZonalShiftRestJson {
    /// Build the protocol once, at service construction.
    pub(super) fn new() -> Self {
        Self {
            inner: ServedErrorBodyRestJson::for_error_classes(ACCESS_DENIAL),
            locators: ShapeLocators::new(),
        }
    }
}

impl ServerProtocol for ZonalShiftRestJson {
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
        // A SUCCESS is the framework's own, byte for byte: it names no error shape.
        self.inner
            .serialize_output(output, output_schema, operation_name, success_status)
    }

    fn serialize_error(
        &self,
        error: &dyn SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<Self::Response, ProtocolError> {
        let resp = self
            .inner
            .serialize_error(error, error_schema, error_code, http_status)?;
        Ok(with_error_type_locator(
            resp,
            self.locators.for_shape(error_code),
        ))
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

#[cfg(test)]
mod tests {
    use super::ZonalShiftRestJson;
    use crate::service::error_type_locator::{DENIAL_NAMESPACE, SHAPE_NAMESPACE};
    use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
    use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
    use ::aws_smithy_schema_server::protocol::ServerProtocol;
    use ::service_common::error_type_locator::namespace_locator;

    /// The `message` member a modelled error of this service carries.
    static MESSAGE_MEMBER: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.arczonalshift#Refused$message",
            "com.amazonaws.arczonalshift",
            "message",
        ),
        ShapeType::String,
        "message",
        0,
    );

    /// An error shape carrying that one member.
    static REFUSED_SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.arczonalshift#Refused",
            "com.amazonaws.arczonalshift",
            "Refused",
        ),
        ShapeType::Structure,
        &[&MESSAGE_MEMBER],
    );

    /// The payload of a modelled failure: the text it carries.
    struct Refused(&'static str);

    impl SerializableStruct for Refused {
        fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
            s.write_string(&MESSAGE_MEMBER, self.0)
        }
    }

    /// RULE: a failure this codec renders names its error shape in `x-amzn-errortype` in the
    /// qualified form, under the namespace that declares the shape, and keeps the status the
    /// renderer gave it.
    ///
    /// Which locator covers which shape is `error_type_locator.rs`'s own table; the rows here
    /// are the two layers, rendered end to end through the codec, and a value the renderer
    /// already qualified, which must be qualified once rather than twice.
    #[test]
    fn a_failure_names_its_shape_in_the_qualified_form() {
        let protocol = ZonalShiftRestJson::new();
        let own = namespace_locator(SHAPE_NAMESPACE);
        let denial = namespace_locator(DENIAL_NAMESPACE);
        let already_qualified = format!("ResourceNotFoundException{own}");
        // (case, the code the renderer named, the status, the header on the wire)
        let rows: Vec<(&str, &str, u16, String)> = vec![
            (
                "a shape of this service's model",
                "ResourceNotFoundException",
                404,
                format!("ResourceNotFoundException{own}"),
            ),
            (
                "a server fault of this service's model",
                "InternalServerException",
                500,
                format!("InternalServerException{own}"),
            ),
            (
                "the class answered in front of the operations",
                "AccessDeniedException",
                403,
                format!("AccessDeniedException{denial}"),
            ),
            (
                "a shape already carrying its locator",
                &already_qualified,
                404,
                format!("ResourceNotFoundException{own}"),
            ),
        ];

        for (case, code, status, expected) in rows {
            let answered = protocol
                .serialize_error(&Refused("refused"), &REFUSED_SCHEMA, code, status)
                .unwrap_or_else(|e| panic!("case {case:?}: the failure must render ({e})"));
            assert_eq!(
                answered.status().as_u16(),
                status,
                "case {case:?}: the status is the renderer's own, got {}",
                answered.status().as_u16()
            );
            let named = answered
                .headers()
                .get("x-amzn-errortype")
                .unwrap_or_default();
            assert_eq!(
                named, expected,
                "case {case:?}: expected the header {expected:?}, got {named:?}"
            );
        }
    }
}
