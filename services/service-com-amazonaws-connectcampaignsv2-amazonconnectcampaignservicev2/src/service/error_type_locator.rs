// SPDX-License-Identifier: CC0-1.0

//! The error TYPE a refusal of this service names in `x-amzn-errortype` — which depends on
//! WHICH LAYER refused the request — and the payload that refusal carries.
//!
//! Two layers can refuse a request: the one that READS it into an operation's input shape,
//! and the one that WEIGHS the values it read. They refuse it differently, and a client tells
//! them apart before parsing anything:
//!
//! ```text
//! HTTP/1.1 400 Bad Request          # a value the request carried, weighed and refused
//! x-amzn-errortype: ValidationException
//!
//! {"__type":"ValidationException","message":"1 validation error detected: Value at …"}
//! ```
//!
//! ```text
//! HTTP/1.1 400 Bad Request          # a required member the request does not carry
//! x-amzn-errortype: SerializationException
//!
//! {}
//! ```
//!
//! A required member the request does not carry never becomes the operation's input at all,
//! so the reading layer answers it: its own error type — the name of no shape this service's
//! model declares, which is what says the request got no further — and no modelled payload.
//! Everything the reading layer DID turn into an input and the weighing layer then refused
//! keeps this service's modelled `ValidationException` and the clause that names the member
//! and the requirement ([`super::validation`]).
//!
//! The rule, the error type, the bodiless answer and the response the payload is dropped from
//! all live in [`service_common::serialization_refusal`], which is where this wire family's one
//! statement of that split lives — the framework's own walk reports absence and a bad value
//! as ONE refusal, so a service whose wire shows two layers has to tell them apart again, and
//! the sibling ConnectCampaigns v1 API, served by the same front door, tells them apart at
//! the same place. What this module holds is this service's own mounting of it: the refusal
//! seam renders a JSON envelope around whatever code and message it is handed, so the payload
//! is dropped from the rendered response, at the layer every routed request is served through
//! ([`super::served_operation`]).
//!
//! Nothing else about a response changes: the status, the other headers and every byte of
//! every other response stay as the renderer wrote them.

/// `resp` with the modelled payload of a reading-layer refusal dropped, and every other
/// response handed back exactly as its producer wrote it — the shared rule, re-exported
/// rather than restated, so this service and its sibling drop one payload one way.
pub use ::service_common::serialization_refusal::without_the_payload;
