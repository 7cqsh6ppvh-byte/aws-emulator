// SPDX-License-Identifier: CC0-1.0

//! Where the output of a Run Command invocation is STREAMED: the CloudWatch Logs group the
//! send asked for, and the two streams one invocation writes into it.
//!
//! # The rule this module implements
//!
//! "Enables Systems Manager to send command output to CloudWatch Logs"
//! (`CloudWatchOutputConfig$CloudWatchOutputEnabled`): a send that enables it is a send whose
//! invocations' output is DELIVERED, so what the plugin in a node's guest wrote on each of its
//! two streams goes into a log group of CloudWatch Logs as it runs — the group the
//! configuration names, or the one Systems Manager creates for a configuration that names
//! none ("If you don't specify a group name, Amazon Web Services Systems Manager
//! automatically creates a log group for you. The log group uses the following naming format:
//! `aws/ssm/<SystemsManagerDocumentName>`",
//! `CloudWatchOutputConfig$CloudWatchLogGroupName`). The two streams stay APART, as the two
//! members reporting them do (`GetCommandInvocationResult$StandardOutputContent` and
//! `$StandardErrorContent`), so a consumer of the group reads what the plugin wrote and what
//! it reported it could not do as separate streams rather than as one interleaved text.
//!
//! Because the destination is a group CloudWatch Logs has to be able to HOLD, the name the
//! configuration carries is held to that service's own rule for a log group name
//! ([`::service_common::cloudwatch_logs::is_log_group_name`], the one reading of it in this
//! tree): a name outside it names no group this output could ever be delivered to, so such a
//! send is refused for that member instead of being accepted with its output addressed
//! nowhere.
//!
//! # How a run becomes log events
//!
//! Nothing here decides WHAT the plugin wrote: the run in the node's guest does
//! ([`super::guest_execution`]), and the lines it recorded on the invocation
//! ([`super::commands::InvocationOutcome`]) are the records delivered — so an invocation
//! nothing was delivered to streams nothing, and a stream the script wrote nothing on is no
//! stream at all. The delivery is made once per invocation, by whichever call PERFORMED that
//! invocation's run: the send itself for a node whose guest was up ([`crate::ops::send_command`]),
//! and the settle of a delivery the clock owed for a node whose guest came up later
//! ([`super::command_deliveries`]).
//!
//! The write goes in through CloudWatch Logs' OWN ingest path
//! ([`::service_common::cloudwatch_logs::delivered_over`]), reached over the framework's
//! in-process callback, so a delivered record and `GetLogEvents`/`FilterLogEvents` cannot
//! disagree about it and this crate names no other service's crate. It is best effort, as
//! every vended-logs write is: a group that cannot be written to loses the records and is
//! reported in tracing rather than failing the send the caller has already been answered.
//! Call it with NO guard of this service's store held — it awaits.

use super::commands::InvocationOutcome;
use crate::ops::types::CloudWatchOutputConfig;

/// The input member a refusal of a log-group name names, in the spelling a constraint clause
/// of this service writes a member path in: the configuration block and the member inside it.
pub const LOG_GROUP_NAME_MEMBER: &str = "cloudWatchOutputConfig.cloudWatchLogGroupName";

/// The regular expression a log-group name has to satisfy, as a refusal reports it.
///
/// The expression is CloudWatch Logs' own for the name of a log group — its `LogGroupName`
/// shape is `^[\.\-_/#A-Za-z0-9]+$` — without the anchors that model wraps it in, which is the
/// form the service publishes it in. Which names are ADMITTED is decided by the one reading of
/// that rule in this tree ([`::service_common::cloudwatch_logs::is_log_group_name`]) rather
/// than by this text.
pub const LOG_GROUP_NAME_PATTERN: &str = r"[\.\-_/#A-Za-z0-9]+";

/// The log group Systems Manager creates for a send that enabled CloudWatch output without
/// naming one, before the document's name.
///
/// The format the member's own documentation quotes for that group is
/// `aws/ssm/<SystemsManagerDocumentName>` (`CloudWatchOutputConfig$CloudWatchLogGroupName`),
/// under the leading separator every group a service vends on an account's behalf carries:
/// CloudWatch Logs holds NO group whose name starts with `aws/` ("Log group names can't start
/// with the string aws/", which `CreateLogGroup` refuses and
/// [`::service_common::cloudwatch_logs::is_reserved_log_group_name`] states), so this is the
/// one reading of that format under which the group it names can exist at all.
pub const DEFAULT_LOG_GROUP_PREFIX: &str = "/aws/ssm/";

/// The stream an invocation's STANDARD OUTPUT is written to, which closes its name.
pub const STANDARD_OUTPUT_STREAM: &str = "stdout";

/// The stream its STANDARD ERROR is written to; see [`STANDARD_OUTPUT_STREAM`].
pub const STANDARD_ERROR_STREAM: &str = "stderr";

/// How a send whose `CloudWatchLogGroupName` names no log group CloudWatch Logs could hold is
/// refused, or `None` for a configuration whose name is one it can.
///
/// The member carries an INSTRUCTION to write into a log group, so a value outside the rule
/// for such a name addresses output at a group nothing could ever read: the refusal states the
/// member and the expression the value had to satisfy, in the envelope every constraint
/// refusal of this service is stated in. A configuration that names no group at all breaks
/// nothing — the group is then Systems Manager's own ([`log_group`]).
#[must_use]
pub fn log_group_name_rejection(configured: Option<&CloudWatchOutputConfig>) -> Option<String> {
    let named = super::non_empty(
        configured
            .and_then(|held| held.cloud_watch_log_group_name.as_deref()),
    )?;
    if ::service_common::cloudwatch_logs::is_log_group_name(named) {
        return None;
    }
    let clause = format!(
        "Value '{}' at '{LOG_GROUP_NAME_MEMBER}' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: {LOG_GROUP_NAME_PATTERN}",
        ::service_common::validation::quoted_echo(named)
    );
    ::service_common::validation_message::envelope_over(&[clause])
}

/// The log group this command's output is streamed into, or `None` for a send that did not
/// enable CloudWatch output — which delivers nothing anywhere.
///
/// The group the configuration NAMES, and for one that names none the group Systems Manager
/// creates for the document the command runs ([`DEFAULT_LOG_GROUP_PREFIX`]).
#[must_use]
pub fn log_group(
    configured: Option<&CloudWatchOutputConfig>,
    document_name: &str,
) -> Option<String> {
    let configured = configured.filter(|held| held.cloud_watch_output_enabled)?;
    match super::non_empty(configured.cloud_watch_log_group_name.as_deref()) {
        Some(named) => Some(named.to_string()),
        None => Some(format!("{DEFAULT_LOG_GROUP_PREFIX}{document_name}")),
    }
}

/// The stream one invocation writes one of its two streams to: the command, the node it ran
/// on, the plugin that ran and which stream it is, which is what keeps the invocations of one
/// command and the two streams of one invocation apart inside the group.
#[must_use]
pub fn log_stream(
    command_id: &str,
    instance_id: &str,
    plugin_name: &str,
    stream: &str,
) -> String {
    format!(
        "{command_id}/{instance_id}/{}/{stream}",
        stream_name_part(plugin_name)
    )
}

/// `plugin_name` as a part of a log stream's name: a command plugin's own name carries a
/// COLON (`aws:runShellScript`), and CloudWatch Logs' `LogStreamName` is `^[^:*]*$` — so each
/// character such a name cannot carry stands as a HYPHEN, which is the name Run Command's
/// CloudWatch output is readable under (recorded behaviour: a delivered invocation's streams
/// are `<command id>/<node id>/aws-runShellScript/stdout` and `…/stderr`).
fn stream_name_part(plugin_name: &str) -> String {
    plugin_name
        .chars()
        .map(|character| match character {
            ':' | '*' => STREAM_NAME_SUBSTITUTE,
            held => held,
        })
        .collect()
}

/// What a character a log stream name cannot carry stands as; see [`stream_name_part`].
const STREAM_NAME_SUBSTITUTE: char = '-';

/// Stream what one invocation's plugin wrote into `log_group`: its standard output and its
/// standard error, each in its own stream.
///
/// `outcome` is the run that was recorded on the invocation, so the records are the lines the
/// guest wrote and nothing this service added. An invocation no guest took is one nothing ran
/// for, and a stream the script wrote nothing on has no record to deliver, so neither is
/// written anywhere.
pub async fn streamed(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    command_id: &str,
    instance_id: &str,
    outcome: &InvocationOutcome,
) {
    if !outcome.delivered {
        return;
    }
    for (stream, lines) in [
        (STANDARD_OUTPUT_STREAM, &outcome.output),
        (STANDARD_ERROR_STREAM, &outcome.errors),
    ] {
        if lines.is_empty() {
            continue;
        }
        let log_stream = log_stream(command_id, instance_id, &outcome.plugin_name, stream);
        let _delivered = ::service_common::cloudwatch_logs::delivered_over(
            callback,
            region,
            log_group,
            &log_stream,
            lines,
        )
        .await;
    }
}
