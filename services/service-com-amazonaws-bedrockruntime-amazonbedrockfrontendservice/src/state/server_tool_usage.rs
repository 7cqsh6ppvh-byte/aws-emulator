// SPDX-License-Identifier: CC0-1.0

//! The SERVER-SIDE tool work a served Converse-API turn reports in its usage envelope,
//! which this checkout's Smithy model does not declare.
//!
//! # The rule
//!
//! Both conversation surfaces report one turn's accounting in the same envelope —
//! `ConverseResponse$usage` and the `metadata` event's `usage`, both `TokenUsage`
//! (`smithy_query(query="shape",shape="TokenUsage")`: `inputTokens`, `outputTokens`,
//! `totalTokens`, `cacheReadInputTokens`, `cacheWriteInputTokens`, `cacheDetails`) — and
//! beside those counts the live wire carries [`SERVER_TOOL_USAGE_MEMBER`]: what the
//! SERVICE itself did for the turn, as opposed to the tools the caller runs and sends
//! results back for.
//!
//! It is on the usage of EVERY served turn, so a client that meters or audits that work
//! reads it unconditionally: a turn no server-side tool ran for reports it as the empty
//! object it is, rather than omitting it — which is what keeps "no server tool ran"
//! distinguishable from "this answer says nothing about server tools". Nothing here
//! invents work: no server-side tool runs in this emulator, so the report is empty on
//! every turn it serves.
//!
//! # Why it lives here
//!
//! The member is not declared by the model, so it cannot be a field of the generated
//! `TokenUsage` and cannot be written through the schema serializer. Each surface writes
//! it over the bytes its own renderer produced — the unary answer's JSON body
//! (`crate::service`), and the `metadata` frame of the stream
//! (`crate::ops::types::frame_padded_event`'s adjustment) — and both read WHAT to write
//! from here, so the two can never report one turn's usage differently.
//!
//! REMOVE this module when the model is refreshed to a snapshot that declares the
//! member: it is then a field of `TokenUsage` like every other.

/// `serverToolUsage` — the member a turn's usage envelope reports the server-side tool
/// work in.
pub const SERVER_TOOL_USAGE_MEMBER: &str = "serverToolUsage";

/// What that member holds for a turn no server-side tool ran for: the empty object,
/// which is how the wire says "none" without dropping the member.
///
/// Stated as the TEXT of the JSON value, so the surface that rewrites a rendered body
/// value by value writes exactly these bytes and the surface that works on a decoded
/// payload parses them — one statement of the value, two writers.
pub const NO_SERVER_TOOL_WORK: &str = "{}";

/// Report the server-side tool work of the turn in `usage`, the decoded usage envelope,
/// and answer whether anything was written.
///
/// Nothing is written over a member the envelope already carries, and nothing is written
/// at all to a value that is not an object — a usage envelope the renderer wrote is one,
/// and anything else is left exactly as it is.
pub fn report(usage: &mut serde_json::Value) -> bool {
    let Some(object) = usage.as_object_mut() else {
        return false;
    };
    if object.contains_key(SERVER_TOOL_USAGE_MEMBER) {
        return false;
    }
    let Ok(none) = serde_json::from_str::<serde_json::Value>(NO_SERVER_TOOL_WORK) else {
        return false;
    };
    object.insert(SERVER_TOOL_USAGE_MEMBER.to_string(), none);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a served turn's usage reports the server-side tool work it performed —
    /// empty where none ran — and an envelope that already reports it, or that is no
    /// envelope at all, is left alone. The rows differ along what the envelope carried.
    #[test]
    fn a_usage_envelope_reports_the_server_side_tool_work_of_its_turn() {
        // (case, the envelope, whether the member is written, what it then reports)
        for (case, envelope, written) in [
            ("the three required counts", r#"{"inputTokens":4,"outputTokens":8,"totalTokens":12}"#, true),
            (
                "the cache members beside them",
                r#"{"inputTokens":4,"outputTokens":8,"totalTokens":12,"cacheReadInputTokens":2}"#,
                true,
            ),
            (
                "an envelope already reporting it",
                r#"{"inputTokens":4,"outputTokens":8,"totalTokens":12,"serverToolUsage":{}}"#,
                false,
            ),
            ("no envelope at all", r#""none""#, false),
        ] {
            let mut usage: serde_json::Value =
                serde_json::from_str(envelope).expect("a JSON envelope");
            let answered = report(&mut usage);
            assert_eq!(
                answered, written,
                "case {case:?}: expected written={written}, got {answered} for {usage}"
            );
            if usage.is_object() {
                assert_eq!(
                    usage[SERVER_TOOL_USAGE_MEMBER],
                    serde_json::json!({}),
                    "case {case:?}: expected the empty report, got {usage}"
                );
            }
        }
    }
}
