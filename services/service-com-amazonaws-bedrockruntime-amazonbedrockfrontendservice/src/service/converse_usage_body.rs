// SPDX-License-Identifier: CC0-1.0

//! The `Converse` usage envelope as Amazon Bedrock Runtime's own wire carries it: the
//! member reporting the SERVER-SIDE tool work of the turn, which this checkout's Smithy
//! model does not declare.
//!
//! # The gap this closes
//!
//! The model a service crate is generated from is a SNAPSHOT of the API, and the live
//! wire has moved past it here. `ConverseResponse$usage` is `@required` and targets
//! `TokenUsage` (`smithy_query(query="shape",shape="TokenUsage")` lists `inputTokens`,
//! `outputTokens`, `totalTokens`, `cacheReadInputTokens`, `cacheWriteInputTokens` and
//! `cacheDetails`), and beside those the answered usage carries:
//!
//! * `serverToolUsage` — the server-side tool work the service itself performed for the
//!   turn, reported on every served turn and empty where none ran. WHAT it reports is
//!   `crate::state::server_tool_usage`, which the streaming surface's `metadata` event
//!   reads the same rule from, so the two surfaces cannot report one turn's usage
//!   differently.
//!
//! Nothing here invents work: the member reports what this service did, and this
//! emulator's Converse turn invokes no server-side tool of its own, so it reports none.
//!
//! # Where it is applied
//!
//! A member the model does not declare cannot be a field of a generated shape, so it
//! cannot be written from the handler or through the schema serializer. It is written
//! HERE instead, over the body the framework's own serializer just wrote, at a seam
//! [`crate::service`] routes this one operation's answer through. Nothing else about the
//! response changes: the status, the headers and every member outside the usage envelope
//! stay as the renderer wrote them, byte for byte, through the shared plumbing every
//! service whose wire carries an unmodelled member rewrites a rendered success body with
//! ([`service_common::success_body_members`]); the envelope itself is the one value
//! decoded, so the one writer of the rule decides what goes in it.
//!
//! What one call does is bounded by the body the renderer just wrote: one turn's usage,
//! read once, and nothing here reads a size out of the request.
//!
//! REMOVE this rule when the model is refreshed to a snapshot that declares the member:
//! it is then a field of `TokenUsage` like every other, and
//! `tests/all/converse_usage_envelope.rs` pins the wire form either way.

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::service_common::success_body_members::{raw_value, with_rewritten_success_body, RawObject};

use crate::state::server_tool_usage;

/// The operation whose answer this rule owns, as the routing table names it.
const CONVERSE: &str = "Converse";

/// `usage` — the modelled, required member carrying the turn's token accounting.
const USAGE_MEMBER: &str = "usage";

/// `body` as this service sends it for one served turn, or `None` when this rule owns
/// nothing about it: a body that is not a JSON object, one reporting no usage to answer
/// for, and one that already carries what this rule writes.
///
/// The USAGE envelope alone is decoded, and what goes in it is decided by the one writer
/// of the rule ([`server_tool_usage::report`]) rather than a second time here; every
/// member outside it stays the bytes the renderer wrote.
#[must_use]
pub(super) fn served_success_body(body: &[u8]) -> Option<Vec<u8>> {
    let mut object: RawObject = ::serde_json::from_slice(body).ok()?;
    let carried = object.get(USAGE_MEMBER).copied()?;
    let mut reported: ::serde_json::Value = ::serde_json::from_str(carried.get()).ok()?;
    if !server_tool_usage::report(&mut reported) {
        return None;
    }
    // Written before the enclosing object is written to, so the new bytes outlive the
    // member that borrows them.
    let rewritten = ::serde_json::to_vec(&reported).ok()?;
    object.insert(USAGE_MEMBER.to_string(), raw_value(&rewritten)?);
    ::serde_json::to_vec(&object).ok()
}

/// `resp` as this service answers a conversation: a success whose usage carries the
/// member the live wire reports the turn's server-side tool work in
/// ([`served_success_body`]).
///
/// A response this rule owns nothing about is returned untouched — status, headers and
/// every byte of the body exactly as the renderer wrote them. A failure is one of those:
/// it reports no usage, and a refusal's wording belongs to the stage that made it.
#[must_use]
pub(super) fn with_served_success_body(resp: RtResponse) -> RtResponse {
    // The seam this runs at serves the URI space of the conversation surfaces, and the
    // operation the request was routed to is what decides whether this rule owns the
    // answer at all.
    if ::service_common::restated_refusal::served_operation().as_deref() != Some(CONVERSE) {
        return resp;
    }
    with_rewritten_success_body(resp, served_success_body)
}

#[cfg(test)]
mod tests {
    //! The rewriting rule, driven on bodies built by hand. The wire behaviour it adds up
    //! to — which members a served turn's usage carries, over the operation's own wire —
    //! is `tests/all/converse_usage_envelope.rs`.

    use super::*;
    use ::serde_json::Value;

    use crate::state::server_tool_usage::SERVER_TOOL_USAGE_MEMBER;

    /// RULE: the usage of a served turn carries the server-side tool work it performed,
    /// as the empty object where no server tool ran, and the counts it reported come back
    /// as the numbers the renderer wrote. The rows differ along which modelled members the
    /// usage reported beside the counts.
    #[test]
    fn a_served_turns_usage_reports_the_server_side_tool_work_it_performed() {
        for (case, body, kept) in [
            (
                "the three required counts",
                r#"{"output":{"message":{"role":"assistant","content":[{"text":"Mars."}]}},
                   "stopReason":"end_turn","usage":{"inputTokens":8,"outputTokens":8,
                   "totalTokens":16},"metrics":{"latencyMs":3}}"#,
                r#""totalTokens":16"#,
            ),
            (
                "the cache members beside them",
                r#"{"stopReason":"end_turn","usage":{"inputTokens":8,"outputTokens":8,
                   "totalTokens":16,"cacheReadInputTokens":4,"cacheWriteInputTokens":0,
                   "cacheDetails":[{"ttl":"5m","inputTokens":4}]},"metrics":{"latencyMs":3}}"#,
                r#""cacheReadInputTokens":4"#,
            ),
            (
                "a count of many digits, which no re-rendering may touch",
                r#"{"usage":{"inputTokens":1073741824,"outputTokens":0,
                   "totalTokens":1073741824}}"#,
                r#""inputTokens":1073741824"#,
            ),
        ] {
            let rewritten = served_success_body(body.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let rendered = String::from_utf8(rewritten.clone())
                .unwrap_or_else(|_| panic!("case {case:?}: the rewritten body is text"));
            assert!(
                rendered.contains(kept),
                "case {case:?}: expected {kept:?} written back unchanged, got {rendered}"
            );
            let document: Value = ::serde_json::from_slice(&rewritten)
                .unwrap_or_else(|_| panic!("case {case:?}: the rewritten body is JSON"));
            let reported = &document[USAGE_MEMBER][SERVER_TOOL_USAGE_MEMBER];
            assert_eq!(
                reported,
                &::serde_json::json!({}),
                "case {case:?}: expected the empty object for a turn no server tool ran \
                 for, got {reported}"
            );
        }
    }

    /// A body this rule does not own is left alone: one reporting no usage, one that
    /// already carries the member, and one that is not JSON at all.
    #[test]
    fn a_body_this_rule_does_not_own_is_left_alone() {
        for (case, body) in [
            ("no usage reported", r#"{"stopReason":"end_turn"}"#),
            (
                "already served",
                r#"{"usage":{"inputTokens":1,"outputTokens":1,"totalTokens":2,
                   "serverToolUsage":{}}}"#,
            ),
            (
                "a usage that is not an object",
                r#"{"usage":"none"}"#,
            ),
            ("not JSON", "<Error/>"),
        ] {
            assert!(
                served_success_body(body.as_bytes()).is_none(),
                "case {case:?}: the body must be left alone"
            );
        }
    }
}
