// SPDX-License-Identifier: CC0-1.0

//! The `RequestId` an exception of this service states, on the one layer that cannot state
//! it from a handler.
//!
//! Every exception shape this model declares — `ValidationException`, `ConflictException`,
//! `ResourceNotFoundException`, `AccessDeniedException`, `ServiceQuotaExceededException`,
//! `ThrottlingException` and `InternalServerException` — carries a `RequestId` member
//! documented as the globally unique id the service generates for each sent request and
//! returns INSIDE the exception when that request fails
//! (`smithy_query(query="doc",shape="ValidationException",member="RequestId")`). A handler
//! fills it through [`crate::state::new_request_id`], the service's one minting function.
//!
//! A refusal the BOUNDARY validator raises — an absent `@required` member, a value outside
//! a declared `@length`/`@pattern`/`@range` — is answered before any handler runs, and the
//! seam that words it (`Service::override_refusal`) carries an error code and a message and
//! nothing else, so no handler and no renderer on that path can state the member. This
//! module is where it is stated instead: the response an operation produced — whichever
//! layer inside the framework's deserialize -> validate -> handle -> serialize sequence
//! answered it — passes through one report on the way out, which names the request in the
//! modelled member of a JSON error body and leaves every other byte, header and status as
//! the renderer wrote them.
//!
//! The report, its idempotence (a body that already names its request keeps the id it has,
//! so a handler-raised exception is untouched) and its silence about a success are
//! `service_common::query_error_envelope`'s, the workspace's one statement of the request
//! id a response names its request by. What this service brings is the two facts that are
//! its own: the MEMBER its error bodies spell the id in ([`REQUEST_ID_MEMBER`], the member
//! name the model declares) and the FORM it mints ([`crate::state::new_request_id`]), so
//! both paths report one spelling of one kind of id.

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::service_common::query_error_envelope::{
    with_stated_request_id_error_member_named, RequestIdReportedOperation,
};

/// The member an exception body of this service carries its request id in: the member name
/// the model declares on every one of its exception shapes
/// (`smithy_query(query="shape",shape="ValidationException,ConflictException,
/// ResourceNotFoundException")`), which is what the `awsJson1_1` renderer writes for a
/// handler-raised exception and so what a client of this service reads.
const REQUEST_ID_MEMBER: &str = "RequestId";

/// The lowest HTTP status that reports a failure, and so the lowest one answered by an
/// exception body at all: a success states its request id through no member the model
/// declares, and mints none.
const FIRST_FAILURE_STATUS: u16 = 400;

/// The one operation this service serves every modelled request through: the framework's
/// own sequence for the operation the routing table names, with [`reported`] applied to
/// whatever it answered.
///
/// It holds no operation of its own — the one it delegates to is the one the generated
/// table names for the request — so every status, code and message stays with the layer
/// that rendered it.
pub type ExceptionsNamingTheirRequest = RequestIdReportedOperation;

/// That operation, built once per service.
pub fn exceptions_naming_their_request() -> ExceptionsNamingTheirRequest {
    RequestIdReportedOperation::new(reported)
}

/// One answer with the request it failed named in the modelled `RequestId` member of its
/// exception body.
///
/// A success is handed back untouched and mints nothing: the member belongs to the
/// exception shapes, so a successful output has none to fill. A failure whose body already
/// names its request — every exception a handler built, which states the id it minted —
/// keeps that id, so one call is never reported under two.
fn reported(resp: RtResponse) -> RtResponse {
    if resp.status().as_u16() < FIRST_FAILURE_STATUS {
        return resp;
    }
    with_stated_request_id_error_member_named(
        resp,
        &crate::state::new_request_id(),
        REQUEST_ID_MEMBER,
    )
}
