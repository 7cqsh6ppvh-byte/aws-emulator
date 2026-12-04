// SPDX-License-Identifier: CC0-1.0

//! WHERE a deployed agent's own output goes: the CloudWatch Logs group the agent runtime
//! endpoint vends, in a stream named for the session the invocation ran under.
//!
//! An agent runtime's logs are a MANAGED destination. The component that owns agent runtimes
//! vends the group when the runtime is created
//! ([`::service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::state::runtime_logs`]),
//! and nothing in either plane's output names it: a client derives the name from the
//! `agentRuntimeId` and the endpoint its invocations are addressed to, and then reads the
//! runtime's logs there (`logs:FilterLogEvents`). So the only thing left for an INVOCATION to
//! do is put what the deployed code wrote into that same group, which is what this module
//! does — and until it does, the group a client reads is empty whatever the agent printed, so
//! an operator debugging a deployed agent has no evidence it ran at all.
//!
//! What is delivered is the agent's OWN output and nothing else: the lines its process wrote
//! to its standard streams while the invocation was served ([`super::AgentInvocation::output`]),
//! one line per log event, in the order it wrote them. No frame, no report and no line this
//! emulator composed is added to them — the log of a runtime is what the deployed code
//! reported, so a line in that group is a line the agent wrote.
//!
//! Three properties of the delivery:
//!
//! * the GROUP is the endpoint's own vended group, named by the one template the component
//!   that owns the runtime states
//!   ([`::service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::state::runtime_log_group`]),
//!   so the group an invocation writes to and the group that create vends cannot drift apart;
//! * the STREAM is named for the SESSION the invocation ran under ([`runtime_log_stream`]),
//!   because that is what a reader of the group tells one caller's conversation from
//!   another's: every invocation of one session writes to the one stream, and a new session
//!   opens a stream of its own;
//! * it happens whatever the run came to. An agent that raised, or that one of the
//!   invocation's bounds stopped, wrote the lines it had already written, and those lines are
//!   exactly what an operator diagnosing the failure reads.
//!
//! The write is the one vended-logs write this workspace makes
//! ([`::service_common::cloudwatch_logs::delivered`]): the group and the stream are created
//! and the events are put over CloudWatch Logs' own ingest path, through the in-process hop
//! into this emulator's own CloudWatch Logs, so a delivered line and `DescribeLogStreams`,
//! `GetLogEvents` and `FilterLogEvents` cannot disagree about it.
//!
//! It is BEST EFFORT, as every vended-logs destination's write is: the caller's invocation has
//! already been served by the agent, so a group the account has since deleted — or an emulator
//! assembled without CloudWatch Logs to write to — loses the lines and is traced rather than
//! failing an invocation the deployed code answered.

use std::time::SystemTime;

use ::service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;

/// The marker a runtime log stream's name carries, naming what the stream holds: the logs of
/// the RUNTIME serving one session, as against any other kind of record the group could
/// carry.
const RUNTIME_LOGS_MARKER: &str = "runtime-logs";

/// The stream the logs of one runtime SESSION are written to: the date the session's
/// invocation was served, and the marker naming the session whose runtime logs it holds.
///
/// The form is the one a vended log stream of this kind has — a date path, then a bracketed
/// marker — so a reader tells the streams of one day's sessions apart by name alone and finds
/// a session's own by the marker. Every invocation of one session writes here, so a session's
/// whole conversation is read in order from one stream.
///
/// Every character of it is one CloudWatch Logs admits in a stream name (`LogStreamName`,
/// `@length(1..512)` and `@pattern ^[^:*]*$`, `smithy_query(query="shape",
/// shape="LogStreamName", model_path="services/service-com-amazonaws-cloudwatchlogs-logs-\
/// 20140328/smithy-model/com-amazonaws-cloudwatchlogs-logs-20140328.json")`): a `SessionType`
/// is 33..256 characters of a session id, and the date and marker around it leave the name
/// well inside that length.
#[must_use]
pub fn runtime_log_stream(session_id: &str, at: SystemTime) -> String {
    format!("{}/[{RUNTIME_LOGS_MARKER}-{session_id}]", date_path(at))
}

/// The `YYYY/MM/DD` of `at`, which is what a vended log stream's name opens with.
///
/// Read off the one timestamp rendering this workspace has (`aws_smithy_types`' calendar
/// arithmetic) rather than computed here.
fn date_path(at: SystemTime) -> String {
    let rendered = ::aws_smithy_types::DateTime::from(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_default();
    rendered
        .split('T')
        .next()
        .unwrap_or_default()
        .replace('-', "/")
}

/// Put `output` — the lines one invocation's deployed code wrote — into the log group the
/// `endpoint_name` endpoint of `agent_runtime_id` vends, in the stream of the session
/// `session_id`.
///
/// Best effort; see this module's header. Call it with NO state guard held — it awaits.
pub async fn deliver_runtime_output(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    agent_runtime_id: &str,
    endpoint_name: &str,
    session_id: &str,
    at: SystemTime,
    output: &[String],
) {
    if output.is_empty() {
        // A run that wrote nothing leaves nothing behind: an empty stream would report an
        // invocation as having logged where it logged nothing.
        return;
    }
    let log_group = control_plane::state::runtime_log_group(agent_runtime_id, endpoint_name);
    let log_stream = runtime_log_stream(session_id, at);
    if !::service_common::cloudwatch_logs::delivered(ctx, region, &log_group, &log_stream, output)
        .await
    {
        ::tracing::warn!(
            %agent_runtime_id,
            %endpoint_name,
            %log_group,
            %log_stream,
            lines = output.len(),
            "the deployed agent's output could not be delivered to the runtime's log group, so \
             a client that tails the runtime will not read this invocation",
        );
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// RULE: a runtime log stream is named for the DAY its session's invocation was served and
    /// for the session itself, so one session's runtime logs are found by the marker its name
    /// carries and two sessions never share a stream.
    #[test]
    fn a_runtime_log_stream_is_named_for_the_day_and_the_session() {
        let day = Duration::from_secs(24 * 60 * 60);
        // (case, the instant the invocation was served, the session it ran under, the date
        // path the stream's name has to open with)
        let rows: &[(&str, SystemTime, &str, &str)] = &[
            (
                "the epoch itself",
                SystemTime::UNIX_EPOCH,
                "session-at-the-epoch-0000000000000",
                "1970/01/01",
            ),
            (
                "a day later",
                SystemTime::UNIX_EPOCH + day,
                "session-one-day-later-00000000000",
                "1970/01/02",
            ),
            (
                "a leap day",
                // 2024-02-29T00:00:00Z
                SystemTime::UNIX_EPOCH + Duration::from_secs(1_709_164_800),
                "session-on-a-leap-day-00000000000",
                "2024/02/29",
            ),
            (
                "the last instant of a year",
                // 2026-12-31T23:59:59Z
                SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_761_599),
                "session-at-the-years-end-00000000",
                "2026/12/31",
            ),
        ];
        let mut named: Vec<String> = Vec::new();
        for (case, at, session, date) in rows {
            let stream = runtime_log_stream(session, *at);
            assert!(
                stream.starts_with(&format!("{date}/")),
                "case {case:?}: expected a stream named for {date}, got {stream:?}"
            );
            assert!(
                stream.contains(&format!("[{RUNTIME_LOGS_MARKER}-{session}]")),
                "case {case:?}: expected the stream to name the session it holds the runtime \
                 logs of, got {stream:?}"
            );
            // Every character of it is one CloudWatch Logs holds a stream name of.
            assert!(
                !stream.is_empty()
                    && stream.len() <= 512
                    && !stream.contains(':')
                    && !stream.contains('*'),
                "case {case:?}: expected a name CloudWatch Logs admits, got {stream:?}"
            );
            assert!(
                !named.contains(&stream),
                "case {case:?}: expected a stream of this session's own, got {stream:?} again"
            );
            named.push(stream);
        }
    }
}
