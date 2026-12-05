// SPDX-License-Identifier: CC0-1.0

//! The SERIALIZATION this endpoint answers a QUERY-FORM request in, when the caller asked
//! for another one.
//!
//! That form's own serialization is XML — `<{Action}Response><{Action}Result>…` for a call it
//! served, `<ErrorResponse><Error><Type/><Code/><Message/></Error><RequestId/>` for one it
//! refused — and that is what a request which asks for nothing in particular is answered
//! with: an old SDK, which is the only kind that still sends this form without being asked
//! to, reads it with an XML parser.
//!
//! A request that ASKS for `application/json` is answered the same document serialized as
//! JSON instead:
//!
//! * `{"{Action}Response":{"{Action}Result":{…},"ResponseMetadata":{"RequestId":…}}}`
//! * `{"Error":{"Type":…,"Code":…,"Message":…},"RequestId":…}`
//!
//! That is what this api's migration off the query protocol leaves for a caller with no XML
//! parser: its model declares `awsJson1_0` with the `awsQueryCompatible` modifier beside it
//! (`smithy_query(query="service_info")`), so the legacy error CODES a query-era client knows
//! a class by survive while the documents a modern caller reads are JSON. An API Gateway
//! `AWS` integration placing a queue call for a client is such a caller — it assumes
//! `application/json` for an integration request — so a REST stage fronting a queue reads
//! `$.{Action}Response.{Action}Result.MessageId` off an accepted send and `$.Error.Code` /
//! `$.Error.Message` off a refused one.
//!
//! WHAT that negotiation is — which requests ask for it, what the JSON document of each of
//! the two documents is, and that nothing but the body and the media type is touched — is the
//! tree's ONE statement of it ([`::service_common::negotiated_json_document`]), shared with
//! the other front door of an AWS Query api that owes the same negotiation. This module is
//! where it is APPLIED to this service, and [`answered_as_asked`] is the one way out of this
//! surface: every layer that can answer a query-form request goes through it
//! ([`super::query_protocol`]), so one caller cannot be answered XML by one layer and JSON by
//! another.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};

/// `resp` as this surface answers it: the request it answers named in the error envelope and
/// in the header (`service_common::query_error_envelope::with_request_id`, the `awsQuery`
/// report — a successful document already names it in its `ResponseMetadata`), then
/// serialized the way the request ASKED for it.
///
/// Total and idempotent, because the negotiation is: a response whose body is no XML document
/// and one the caller asked for no serialization in particular are handed back as they were,
/// so every layer can pass its answer through without knowing which kind it is.
pub(super) fn answered_as_asked(req: &RtRequest, resp: RtResponse) -> RtResponse {
    ::service_common::negotiated_json_document::as_negotiated(
        req,
        ::service_common::query_error_envelope::with_request_id(resp),
    )
}
