// SPDX-License-Identifier: CC0-1.0

//! The CloudWatch Logs group a server's logging configuration publishes to, and how a
//! server write provisions it.
//!
//! A server configured with a `LoggingRole` and no structured destination publishes its
//! activity to the SERVICE-managed log group, whose name is the service's own logging
//! prefix followed by the server's identifier ([`vended_log_group_name`]) — the
//! predictable place a client reads a server's logs, and the destination the metric
//! filters and alarms built on those logs name. So that name has to name a log group
//! that EXISTS: a client which reads a server's logs (`logs:DescribeLogGroups`,
//! `logs:FilterLogEvents`), sets retention on the group or puts a metric filter on it
//! must find it there. The group is therefore created by the write that configures the
//! role, through the one shared vended-logs provisioning path
//! ([`::service_common::cloudwatch_logs::provisioned`]), which calls the emulator's own
//! CloudWatch Logs service over the in-process callback (`logs:CreateLogGroup`) — the
//! same path every other service's vended group is created through.
//!
//! Three consequences, each deliberate:
//!
//! * the group belongs to the ACCOUNT, so it is created once and left alone afterwards:
//!   provisioning the same name again is a success that changes nothing, and clearing
//!   the role or deleting the server does not delete the logs already in it;
//! * a router that mounts this service WITHOUT CloudWatch Logs cannot provision it. The
//!   server itself is unaffected — nothing this service reports about a server names the
//!   group — so the server write still succeeds and the failure is reported in that
//!   shared path's own tracing, rather than refusing a `CreateServer` the caller asked
//!   for over a managed side effect of its logging configuration;
//! * it runs AFTER the server is stored, since the group's name is the identifier the
//!   store minted, and a refused write therefore provisions nothing.

/// The prefix the service-managed log group of a server carries: the group a server
/// configured with a `LoggingRole` alone publishes to is this prefix followed by the
/// server's own `ServerId`.
pub const VENDED_LOG_GROUP_PREFIX: &str = "/aws/transfer/";

/// The name of the service-managed log group `server_id`'s activity is published to.
///
/// `ServerId` is `len 19..19`, pattern `^s-([0-9a-f]{17})$`, so the name is within
/// CloudWatch Logs' own `LogGroupName` (1..512 characters matching
/// `^[\.\-_/#A-Za-z0-9]+$`) for every server identifier this service mints.
pub fn vended_log_group_name(server_id: &str) -> String {
    format!("{VENDED_LOG_GROUP_PREFIX}{server_id}")
}

/// Create the service-managed log group of the server `server_id` in `region`, so the
/// name a client builds from the server's identifier names a group CloudWatch Logs
/// finds.
///
/// Called by the server write that leaves the server with a `LoggingRole` configured.
/// The provisioning itself is the SHARED vended-logs one
/// ([`::service_common::cloudwatch_logs::provisioned`]): the group already existing is
/// the same outcome as this call creating it — a group under that name is exactly what
/// the step owes — and everything else is traced there and the server write goes on,
/// because the group is a managed side effect of the server's logging configuration, not
/// part of the answer the caller asked for.
pub async fn provision(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    server_id: &str,
) {
    let log_group = vended_log_group_name(server_id);
    ::service_common::cloudwatch_logs::provisioned(ctx, region, &log_group).await;
}
