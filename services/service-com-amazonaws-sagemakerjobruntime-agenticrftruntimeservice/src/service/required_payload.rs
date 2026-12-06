// SPDX-License-Identifier: CC0-1.0

//! Whether a request carries the request BODY the operation it names requires.
//!
//! Two operations of this service bind the whole request body to one input member with
//! `@httpPayload`, and the model marks that member `@required`
//! (`smithy_query(query="operation",operation="Sample,SampleWithResponseStream")`:
//! `Body`, `@httpPayload`, `@required`, `@sensitive`, targeting a blob). A request that
//! carries NO body therefore does not carry that member at all — the payload is the
//! member's whole value, so no bytes means no value — and the request is refused as a
//! `@required` member absent: the same class, with the same wording, as every other
//! member the model requires.
//!
//! The framework's own validating walk cannot see it. A blob bound to the payload is
//! deserialized from the body bytes themselves, so an empty body binds the member to an
//! empty blob rather than leaving it absent, and the walk is handed a value. So the
//! condition is read HERE, off the request, and reported as the violation the walk would
//! have collected, which is what keeps one sentence for the whole class rather than a
//! second wording for the payload member alone.
//!
//! It is read in the layer every operation of this service is served behind
//! ([`super::InModelledEnvelope`]), beside the violations the walk does collect and ahead
//! of what the request ADDRESSES ([`super::job_arn_scope`]) and of the job it names, so a
//! request the model would not admit is answered about its own values first.

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::smithy_server_runtime::{Violation, ViolationKind};

/// The input member an operation of this service binds the request body to as
/// `@required`, in the lowerCamel spelling the validating walk paths a member by, and
/// whether the model marks it `@sensitive` — which decides whether a clause about it may
/// show a value.
///
/// Source: `smithy_query(query="operation",operation="Sample,SampleWithResponseStream,\
/// CompleteRollout,UpdateReward")` — the two sampling operations bind `Body`
/// (`@httpPayload`, `@required`, `@sensitive`); the two rollout operations bind no payload
/// member at all, so a request to them carries no such requirement and this module says
/// nothing about it.
const REQUIRED_PAYLOAD_MEMBERS: [(&str, &str, bool); 2] =
    [("Sample", "body", true), ("SampleWithResponseStream", "body", true)];

/// The violation a request to `operation` that carries no body states, and `None` when it
/// carries one or when the operation requires no payload member.
///
/// A body the transport has not buffered states nothing: this reads the bytes the request
/// carries, and only bytes it has.
pub(super) fn absent_payload(operation: &str, req: &RtRequest) -> Option<Violation> {
    let (_, member, sensitive) = REQUIRED_PAYLOAD_MEMBERS
        .iter()
        .find(|(named, _, _)| *named == operation)?;
    req.body().bytes().filter(|bytes| bytes.is_empty())?;
    Some(absent_member(member, *sensitive))
}

/// The sentence a request carrying none of the body its operation requires is refused
/// with: the modelled `@required` violation of the payload member, worded by the one
/// renderer every refusal of this service is worded by ([`super::refusal_message`]).
///
/// Public to the crate because the sampling pre-flight states the same requirement for a
/// call that reaches it without a payload (`crate::state::serve_sampling_turn`), and one
/// requirement is one sentence.
#[must_use]
pub(crate) fn absent_payload_message() -> String {
    let (_, member, sensitive) = REQUIRED_PAYLOAD_MEMBERS[0];
    super::refusal_message(&[absent_member(member, sensitive)])
        .unwrap_or_else(|| absent_member(member, sensitive).message())
}

/// The violation a `@required` member absent from a request states, at `member`'s path.
fn absent_member(member: &str, sensitive: bool) -> Violation {
    Violation {
        path: member.to_string(),
        kind: ViolationKind::MissingRequiredMember,
        // An absent member submitted no value, and a `@sensitive` member's value is shown
        // nowhere even when there is one.
        value: None,
        sensitive,
    }
}
