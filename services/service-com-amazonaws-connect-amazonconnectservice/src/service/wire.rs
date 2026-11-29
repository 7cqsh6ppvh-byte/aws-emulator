// SPDX-License-Identifier: CC0-1.0

//! The wire form of the FAILURES of this service's newer operations: the body member a modelled
//! exception reports its explanatory text in, and how the layer in FRONT of those operations
//! names (or does not name) an error shape.
//!
//! Amazon Connect's surface is fronted by more than one stack, and the operations in
//! [`LOWERCASE_DETAIL_OPERATIONS`] are served through the newer one. Three facts of that stack's
//! wire cannot be expressed by the model, so they are stated here, once, and applied to the
//! responses of those operations alone:
//!
//! * THE MEMBER. Every error document one of those operations answers with reports the text of
//!   the failure under the lowercase wire key `message`, whatever member name the model declares
//!   that text under. Each error shape of this model declares exactly one text member and spells
//!   it `Message`
//!   (`smithy_query(query="shape",shape="ResourceNotFoundException,InvalidParameterException",model_path="services/service-com-amazonaws-connect-amazonconnectservice/smithy-model/com-amazonaws-connect-amazonconnectservice.json")`
//!   reports `{"Message": {"target": "Message"}}` for each), and the JSON codecs key a member by
//!   its `@jsonName` or else by its member name — neither of which this model makes lowercase.
//!   The recorded refusals of the contact and metric operations beside them DO key it `Message`,
//!   so the key is a fact of the stack rather than of the model. Keyed otherwise, a client
//!   reading one of these operations' refusals finds no text at all — an SDK substitutes the
//!   empty string for a key the document does not carry — so the sentence reaches nobody.
//! * THE VALIDATION SHAPE'S FORM. A value that stack's own validation refuses is answered under
//!   [`VALIDATION_SHAPE`], which this model declares for no operation, and named in that layer's
//!   own form: the shape name, a `:`, and the locator of the namespace that declares it. A
//!   modelled error one of this service's HANDLERS answers names its shape bare, so only the
//!   validation shape is qualified.
//! * THE BODY REJECTION. A request that does not carry a member the model requires never
//!   reaches the service: the gateway in front of it refuses the body it could not read, under
//!   its OWN error shape ([`BODY_REJECTION_SHAPE`]) and with its own fixed sentence, in a
//!   document that carries that sentence alone — no body discriminator, because the shape is the
//!   gateway's rather than one of this model's. The service's refusal seam states the shape and
//!   the sentence (`crate::service::EmulatedService::override_refusal`) and notes the class for
//!   this module, which is the only place that can see the rendered response.
//!
//! None of the three is this service's alone, so none is written here:
//! [`service_common::error_detail_member::with_renamed_detail_member`] moves the member,
//! [`service_common::error_type_locator`] owns both the qualified form and the dropping of the
//! body's discriminator, and [`service_common::restated_refusal`] is the plumbing that carries
//! the refusal seam's words to the rendered response. This module states WHICH of them this
//! service's newer operations take, and nothing else about a response changes: the status, the
//! routing, the request deserialization and every success body stay with the framework.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use service_common::error_detail_member::with_renamed_detail_member;
use service_common::error_type_locator::{
    header_shape_named, namespace_locator, with_error_type_locator, without_error_shape_in_body,
    ERROR_TYPE_HEADER,
};
use service_common::restated_refusal::RestatedRefusalOperation;
use smithy_server_runtime::{ErasedOperation, Service};

/// The operations served through the newer stack, whose wire facts this module states.
///
/// Read off the recorded refusals of this service: each of these answers `$.message`, while the
/// contact and metric operations beside them answer `$.Message`. An operation not named here
/// keeps the member its error shape's model declares and the shape the framework named, so
/// adding an operation to this service changes nothing about how it answers until its own
/// recordings say it belongs here.
pub const LOWERCASE_DETAIL_OPERATIONS: &[&str] =
    &["EvaluateDataTableValues", "ListTestCaseExecutions"];

/// The member name this model declares the text of a failure under, in every one of its error
/// shapes.
const MODELLED_MESSAGE_MEMBER: &str = "Message";

/// The wire key the operations above report that text under.
const WIRE_MESSAGE_KEY: &str = "message";

/// The error shapes the operations above declare, by the wire code they render under — the
/// bodies the member rule owns.
///
/// Source: this service's own model
/// (`smithy_query(query="operation",operation="EvaluateDataTableValues,ListTestCaseExecutions")`
/// -> these six, each declaring one `Message` member). A failure whose class is not one of them
/// keeps the member the layer that rendered it wrote its text in.
const MODELLED_ERROR_SHAPES: &[&str] = &[
    "AccessDeniedException",
    "InternalServiceException",
    "InvalidParameterException",
    "InvalidRequestException",
    "ResourceNotFoundException",
    "ThrottlingException",
];

/// The shape the validation layer in FRONT of this service's handlers names when it refuses a
/// value, which this model declares for no operation at all: the recorded refusals that carry
/// that layer's own envelope name it, and the modelled errors the handlers themselves answer
/// name their own shapes instead.
pub const VALIDATION_SHAPE: &str = "ValidationException";

/// The namespace that validation layer declares its shape under, which its locator names. It is
/// the layer's own namespace rather than this service's, because the shape is the layer's: a
/// client that reads the whole header value sees where the refusal came from.
const VALIDATION_NAMESPACE: &str = "com.amazon.coral.validate";

/// The error shape the gateway in front of these operations names when it refuses a request
/// body it could not read against the model: its own, which this service's model declares
/// nowhere.
///
/// The gateway answers that refusal as `400` with the document `{"message": "Invalid request
/// body"}` and this shape in `x-amzn-errortype`, before the request reaches the service at all,
/// which is why neither the shape nor the sentence is one of the service's own.
pub const BODY_REJECTION_SHAPE: &str = "BadRequestException";

/// The words the gateway in front of these operations refuses a request body it could not read
/// with, noted by this service's refusal seam so the restatement below recognises that one
/// refusal class. It is a note, not a second copy of the sentence: the seam states the words
/// (`crate::state::invalid_request_body`).
pub const BODY_REJECTION_NOTE: &str = "body-rejection";

/// The per-operation layer `service.rs` serves the operations above through: it delegates to the
/// operation this service's routing table names and then states that stack's wire facts over
/// whatever it answered.
pub const LAYER: RestatedRefusalOperation = RestatedRefusalOperation::new(restate);

/// How one of those operations answers: the response the framework rendered, with the member the
/// text travels in and the way an error shape is named (or not named) corrected.
fn restate(req: &RtRequest, resp: RtResponse, noted: Option<String>) -> RtResponse {
    // The request decides nothing here: which operation was served is what the layer was chosen
    // for, and the rest is read off the response.
    let _ = req;
    let reported = with_renamed_detail_member(
        resp,
        MODELLED_ERROR_SHAPES,
        MODELLED_MESSAGE_MEMBER,
        WIRE_MESSAGE_KEY,
    );
    if noted.as_deref() == Some(BODY_REJECTION_NOTE) {
        // The gateway's own refusal document carries the sentence alone: the shape it names is
        // the gateway's, in the header, and the body names none. The status, that sentence and
        // every header stay as they were rendered.
        return without_error_shape_in_body(reported);
    }
    with_located_validation_shape(reported)
}

/// `resp` with the error shape its header names qualified by the validation layer's locator,
/// when that is the shape the response carries, and unchanged otherwise.
///
/// Only that one shape is qualified: a modelled error of this service is named bare, which is
/// what the recorded refusals of these operations carry, so the locator cannot leak onto a shape
/// the service itself answered.
fn with_located_validation_shape(resp: RtResponse) -> RtResponse {
    let names_validation_shape = resp
        .headers()
        .get(ERROR_TYPE_HEADER)
        .is_some_and(|named| header_shape_named(named) == VALIDATION_SHAPE);
    if names_validation_shape {
        return with_error_type_locator(resp, &namespace_locator(VALIDATION_NAMESPACE));
    }
    resp
}

/// Whether `req` names one of the operations above — the condition
/// `Service::override_operation` serves it through [`LAYER`] under, so every other request stays
/// with the generated routing table.
#[must_use]
pub fn claims(svc: &dyn Service, req: &RtRequest) -> bool {
    routing_key(svc, req).is_some_and(|key| LOWERCASE_DETAIL_OPERATIONS.contains(&key))
        && service_common::restated_refusal::routes(svc.definition(), req)
}

/// The routing key the protocol this service declares resolves for `req`, or `None` for a
/// request that names none. It is the operation's own shape name, which is what
/// [`LOWERCASE_DETAIL_OPERATIONS`] names its operations by.
fn routing_key<'a>(svc: &dyn Service, req: &'a RtRequest) -> Option<&'a str> {
    svc.definition().protocol().routing_key(req).ok()
}

/// Whether the operation the request being served was routed to is one of the operations above.
///
/// For the refusal seam, which the framework hands no request: it reads the operation out of the
/// scope [`LAYER`] opens ([`service_common::restated_refusal::served_operation`]), so a wire fact
/// that belongs to these operations is not stated for the rest of the service.
#[must_use]
pub fn serving_one_of_these_operations() -> bool {
    service_common::restated_refusal::served_operation()
        .is_some_and(|operation| LOWERCASE_DETAIL_OPERATIONS.contains(&operation.as_str()))
}

/// Erase [`LAYER`] for the seam that hands it back.
#[must_use]
pub fn layer() -> &'static dyn ErasedOperation {
    &LAYER
}
