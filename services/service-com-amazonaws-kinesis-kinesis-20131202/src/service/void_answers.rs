// SPDX-License-Identifier: CC0-1.0

//! The BODY this api answers an operation that has no output with.
//!
//! An operation of this service whose modelled output declares NO MEMBER leaves its caller
//! nothing to read, and this api answers such a success with no body at all: a stream removal,
//! a tag write, a retention change and every other void operation of it answer their success
//! status carrying nothing. The protocol's own serializer cannot write that, because a
//! members-less output is still a `structure` to it and every `structure` renders as a JSON
//! object — the empty one, `{}` — so a client that distinguishes "no payload" from "an empty
//! document" reads a document this api never sends, and a relay of the answer (an API Gateway
//! `AWS` integration passing it through) hands that document on to its own caller.
//!
//! The correction is keyed on the OUTPUT SCHEMA rather than on a list of operations: an
//! operation answers no document exactly when its output has no member to write one from, so
//! every void operation of the model is covered and a new one needs nothing added here. An
//! output with members is untouched — its document IS the answer — and so is every status but
//! the operation's own success, because a modelled failure's envelope is what names the
//! failure.
//!
//! It is applied at [`super::StatedPerOperation`], the one seam every answer a modelled
//! operation of this crate produces passes through, to the JSON representation of this
//! protocol. The CBOR representation an SDK may negotiate ([`super::cbor`]) is left exactly as
//! that codec frames it: what that encoding carries for a void answer is its own question, and
//! this service's observed answers are of the JSON one.

use aws_smithy_runtime_api::http::Response as RtResponse;
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::Operation;

/// The length such an answer states for the body it does not carry.
const EMPTY_BODY_LENGTH: &str = "0";

/// `answered` as this api frames the answer of an operation with no output: no body at all,
/// and the length it has.
///
/// An answer of an operation whose output HAS members, and an answer at any status but that
/// operation's own success — every modelled failure — is returned untouched, status, headers
/// and every body byte exactly as the serializer wrote them. Idempotent: framing an answer
/// that already carries nothing changes nothing.
pub(super) fn framed<O: Operation>(mut answered: RtResponse) -> RtResponse {
    if !O::OUTPUT_SCHEMA.members().is_empty() || answered.status().as_u16() != O::SUCCESS_STATUS {
        return answered;
    }
    *answered.body_mut() = SdkBody::empty();
    // A decimal length is always a valid header value, so this cannot fail today; if it ever
    // did, the header is REMOVED rather than left describing the body that was dropped.
    if answered
        .headers_mut()
        .try_insert("content-length", EMPTY_BODY_LENGTH)
        .is_err()
    {
        answered.headers_mut().remove("content-length");
    }
    answered
}
