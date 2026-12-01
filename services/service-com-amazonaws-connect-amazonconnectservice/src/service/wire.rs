// SPDX-License-Identifier: CC0-1.0

//! The wire form of the FAILURES of this service's operations: the body member a modelled
//! exception reports its explanatory text in, and how the layer in FRONT of a handler names (or
//! does not name) an error shape.
//!
//! Amazon Connect's surface is fronted by more than one stack, and the operations this module
//! names are served through the newer one. Three facts of that stack's wire cannot be expressed
//! by the model, so they are stated here, once; each names the operations it is applied to, and no
//! response of any other operation of this service is touched:
//!
//! * THE MEMBER — the operations in [`LOWERCASE_DETAIL_OPERATIONS`]. Every error document one of
//!   those operations answers with reports the text of the failure under the lowercase wire key
//!   `message`, whatever member name the model declares that text under. Each error shape of this
//!   model declares exactly one text member and spells it `Message`
//!   (`smithy_query(query="shape",shape="ResourceNotFoundException,InvalidParameterException",model_path="services/service-com-amazonaws-connect-amazonconnectservice/smithy-model/com-amazonaws-connect-amazonconnectservice.json")`
//!   reports `{"Message": {"target": "Message"}}` for each), and the JSON codecs key a member by
//!   its `@jsonName` or else by its member name — neither of which this model makes lowercase.
//!   The recorded refusals of the contact and metric operations beside them DO key it `Message`,
//!   so the key is a fact of the plane rather than of the model. Keyed otherwise, a client
//!   reading one of these operations' refusals finds no text at all — an SDK substitutes the
//!   empty string for a key the document does not carry — so the sentence reaches nobody.
//! * THE VALIDATION SHAPE'S FORM. A value that plane's own validation refuses is answered under
//!   [`VALIDATION_SHAPE`], which this model declares for no operation, and named in that layer's
//!   own form: the shape name, a `:`, and the locator of the namespace that declares it. A
//!   modelled error one of this service's HANDLERS answers names its shape bare, so only the
//!   validation shape is qualified.
//! * THE BODY REJECTION — the operations named by [`GATEWAY_READ_BODY_MEMBERS`], whose request
//!   body that gateway reads. A violation naming a member the model binds to the request BODY is
//!   the body the gateway in front of the operation could not read against the model, whatever the
//!   value broke — a member the model requires that the request did not carry, a value outside the
//!   set its member's enum admits, a number outside a declared range, a string or list outside a
//!   declared length, at any depth — so the request never reaches the service: the gateway refuses
//!   it under its OWN error shape ([`BODY_REJECTION_SHAPE`]) and with its own fixed sentence, in a
//!   document that carries that sentence alone — no body discriminator, because the shape is the
//!   gateway's rather than one of this model's — and that reflects back neither the member path nor
//!   the value the caller sent. A violation naming a member the URI binds (a label, a query
//!   parameter) is no body at all and keeps the validation envelope above, which
//!   names the member path. The service's refusal seam states the shape and the sentence
//!   (`crate::service::EmulatedService::override_refusal`) and notes the class for this module,
//!   which is the only place that can see the rendered response.
//!
//! None of the three is this service's alone, so none is written here:
//! [`service_common::error_detail_member::with_renamed_detail_member`] moves the member,
//! [`service_common::error_type_locator`] owns both the qualified form and the dropping of the
//! body's discriminator, and [`service_common::restated_refusal`] is the plumbing that carries
//! the refusal seam's words to the rendered response. This module states WHICH of them an
//! operation takes, and nothing else about a response changes: the status, the routing, the
//! request deserialization and every success body stay with the framework.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use service_common::error_detail_member::with_renamed_detail_member;
use service_common::error_type_locator::{
    header_shape_named, namespace_locator, with_error_type_locator, without_error_shape_in_body,
    ERROR_TYPE_HEADER,
};
use service_common::restated_refusal::RestatedRefusalOperation;
use smithy_server_runtime::{ErasedOperation, Service};

/// The operations served through the newer stack whose failure TEXT travels in the lowercase wire
/// key, whose wire facts this module states.
///
/// Read off the recorded refusals of this service: each of these answers `$.message`, while the
/// contact and metric operations beside them answer `$.Message`. An operation not named here
/// keeps the member its error shape's model declares and the shape the framework named, so
/// adding an operation to this service changes nothing about how it answers until its own
/// recordings say it belongs here.
pub const LOWERCASE_DETAIL_OPERATIONS: &[&str] =
    &["EvaluateDataTableValues", "ListTestCaseExecutions"];

/// The operations whose request BODY the gateway in FRONT of them reads, each with the input
/// schema this service's model generated for it.
///
/// WHICH of an operation's members that gateway read is not written here: it is read off those
/// bindings ([`service_common::front_door::binds_to_body`]) — a member the model binds to a
/// label, a query parameter, a header or the query-parameter map travels in the URI, and every
/// other member is the body — so no list of member names is kept beside the model, and none can
/// drift from it.
///
/// An operation is listed once its own recordings show that gateway's refusal in front of it, and
/// both contact media-processing operations are, because they are the one plane: the start's
/// recorded refusal of a body it could not read carries that shape and that sentence, and the
/// stop beside it words a body rejection identically rather than in a second voice (no violation
/// can reach it today — both of its members carry `skip_validation` in `crate::ops::types` — so
/// listing it states the wording rather than changing an answer). The three metric endpoints are
/// listed on the same evidence: the recorded refusal of an off-enum `Filters.Channels` value, of
/// an absent `HistoricalMetrics` and of an off-enum `FailureMode` beside them all carry that
/// shape and that one sentence, and the three are one plane with each other. An operation NOT
/// listed is one no recording puts behind that gateway, so its refusals keep the framework's.
///
/// The list is what this service's own seam needs and what
/// [`service_common::front_door::FrontDoor`] would otherwise remove: that wrapper answers a
/// refused body with the shared document, which NAMES the shape in the body, while the document
/// this service's gateway is recorded answering carries the sentence alone (see
/// `service_common::front_door::rejection` against `restate` below). So the split is the
/// shared module's and only the document is this service's.
pub const GATEWAY_READ_BODY_MEMBERS: &[(&str, &::aws_smithy_schema::Schema)] = &[
    (
        "EvaluateDataTableValues",
        crate::ops::types::EVALUATE_DATA_TABLE_VALUES_INPUT_SCHEMA,
    ),
    (
        "ListTestCaseExecutions",
        crate::ops::types::LIST_TEST_CASE_EXECUTIONS_INPUT_SCHEMA,
    ),
    (
        "StartContactMediaProcessing",
        crate::ops::types::START_CONTACT_MEDIA_PROCESSING_INPUT_SCHEMA,
    ),
    (
        "StopContactMediaProcessing",
        crate::ops::types::STOP_CONTACT_MEDIA_PROCESSING_INPUT_SCHEMA,
    ),
    (
        "GetCurrentMetricData",
        crate::ops::types::GET_CURRENT_METRIC_DATA_INPUT_SCHEMA,
    ),
    (
        "GetMetricData",
        crate::ops::types::GET_METRIC_DATA_INPUT_SCHEMA,
    ),
    (
        "GetMetricDataV2",
        crate::ops::types::GET_METRIC_DATA_V2_INPUT_SCHEMA,
    ),
];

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

/// The error shape the gateway in front of these operations names when it refuses a request body
/// it could not read against the model: the shape every REST front door names
/// ([`service_common::front_door::BAD_REQUEST_EXCEPTION`]), which this service's model declares
/// nowhere.
///
/// The gateway answers that refusal as `400` with the sentence
/// [`service_common::front_door::INVALID_REQUEST_BODY`] and this shape in `x-amzn-errortype`,
/// before the request reaches the service at all, which is why neither the shape nor the sentence
/// is one of the service's own — and neither is written here.
pub use service_common::front_door::BAD_REQUEST_EXCEPTION as BODY_REJECTION_SHAPE;

/// The words the gateway in front of these operations refuses a request body it could not read
/// with, noted by this service's refusal seam so the restatement below recognises that one
/// refusal class. It is a note, not a second copy of the sentence: the seam states the words.
pub const BODY_REJECTION_NOTE: &str = "body-rejection";

/// The per-operation layer `service.rs` serves the operations above through: it delegates to the
/// operation this service's routing table names and then states the wire facts that apply to that
/// operation over whatever it answered.
pub const LAYER: RestatedRefusalOperation = RestatedRefusalOperation::new(restate);

/// How an operation answers: the response the framework rendered, with the member the text
/// travels in and the way an error shape is named (or not named) corrected.
fn restate(req: &RtRequest, resp: RtResponse, noted: Option<String>) -> RtResponse {
    // The request decides nothing here: which operation was served is read from the scope this
    // layer opens, and the rest is read off the response.
    let _ = req;
    let reported = if serving_a_lowercase_detail_operation() {
        with_renamed_detail_member(
            resp,
            MODELLED_ERROR_SHAPES,
            MODELLED_MESSAGE_MEMBER,
            WIRE_MESSAGE_KEY,
        )
    } else {
        // An operation whose recorded failures carry the member its model declares keeps it:
        // only the body-rejection shape below is this gateway's rather than the service's.
        resp
    };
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
    routing_key(svc, req).is_some_and(served_through_this_layer)
        && service_common::restated_refusal::routes(svc.definition(), req)
}

/// Whether `operation` is one whose wire this module states anything about: the member its
/// failure text travels in, or the shape the gateway in front of it names.
fn served_through_this_layer(operation: &str) -> bool {
    LOWERCASE_DETAIL_OPERATIONS.contains(&operation)
        || GATEWAY_READ_BODY_MEMBERS
            .iter()
            .any(|(named, _)| *named == operation)
}

/// The routing key the protocol this service declares resolves for `req`, or `None` for a
/// request that names none. It is the operation's own shape name, which is what
/// [`LOWERCASE_DETAIL_OPERATIONS`] names its operations by.
fn routing_key<'a>(svc: &dyn Service, req: &'a RtRequest) -> Option<&'a str> {
    svc.definition().protocol().routing_key(req).ok()
}

/// Whether the operation being served is one whose failure text travels in the lowercase wire
/// key.
///
/// For the restatement, which is handed no operation either: it reads the operation out of the
/// scope [`LAYER`] opens, so a wire fact that belongs to those operations is not stated for the
/// rest of the service.
fn serving_a_lowercase_detail_operation() -> bool {
    service_common::restated_refusal::served_operation()
        .is_some_and(|operation| LOWERCASE_DETAIL_OPERATIONS.contains(&operation.as_str()))
}

/// Whether every one of `violation_paths` names a member the gateway in front of the operation
/// being served READ — that is, whether this refusal is that gateway's: the body it could not
/// read against the model, rather than a value the service's own validation judged.
///
/// For the refusal seam, which the framework hands no request: the operation comes from the scope
/// [`LAYER`] opens ([`service_common::restated_refusal::served_operation`]), so no wording is
/// stated for an operation this module says nothing about. The split itself is the shared one
/// ([`service_common::front_door::binds_to_body`]), read off that operation's own input schema, so
/// a member nested inside a body member is placed with the member it hangs off and this module
/// states no rule of its own about a violation path.
#[must_use]
pub fn gateway_read_every_member<'paths>(
    violation_paths: impl IntoIterator<Item = &'paths str>,
) -> bool {
    let Some(operation) = service_common::restated_refusal::served_operation() else {
        return false;
    };
    let Some((_, input)) = GATEWAY_READ_BODY_MEMBERS
        .iter()
        .find(|(named, _)| *named == operation)
    else {
        return false;
    };
    violation_paths
        .into_iter()
        .all(|path| service_common::front_door::binds_to_body(input, path))
}

/// Erase [`LAYER`] for the seam that hands it back.
#[must_use]
pub fn layer() -> &'static dyn ErasedOperation {
    &LAYER
}
