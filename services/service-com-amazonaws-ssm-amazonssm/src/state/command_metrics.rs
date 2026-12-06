// SPDX-License-Identifier: CC0-1.0

//! The CloudWatch metrics RUN COMMAND publishes about the commands it ran.
//!
//! # The rule this module implements
//!
//! A command's outcome is reported twice over: to whoever polls the command
//! ([`super::commands`]) and, as a METRIC, to whoever watches the fleet. Run Command publishes
//! the second reading itself — the Systems Manager User Guide's Run Command metrics, in the
//! [`METRIC_NAMESPACE`] namespace — so a command that reaches a terminal status contributes ONE
//! observation of 1 to the series that names the outcome it reached: [`COMMANDS_SUCCEEDED_METRIC`]
//! for a command that succeeded, [`COMMANDS_FAILED_METRIC`] for one that failed, and
//! [`COMMANDS_DELIVERY_TIMED_OUT_METRIC`] for one whose nodes never took it. A `Sum` over any
//! window is therefore how many commands of that outcome that window held, and the window's
//! `SampleCount` is the same number.
//!
//! One observation per command, and only for an outcome one of those three series names: the
//! datapoint is published when the command REACHES its terminal status and never again
//! ([`CommandRecord::counted_in_command_metrics`]), so a client polling a command cannot make it
//! count twice, and a command a caller cancelled is no command that succeeded, failed or went
//! undelivered — so it contributes to none of the three.
//!
//! The observation carries no dimension: these series are Run Command's own, one per outcome for
//! the endpoint as a whole, which is why a reader selects them by namespace and metric name
//! alone.
//!
//! # Where the datapoints go, and who asks for them
//!
//! They are appended to the CloudWatch metric store directly rather than sent through
//! `PutMetricData`: CloudWatch reserves the `AWS/` namespaces for the services that own them
//! ("you should not specify a namespace that begins with `AWS/`", `PutMetricData$Namespace`), so
//! a service's own metric never travels over that API. It goes into the very store
//! `GetMetricStatistics`, `GetMetricData` and `ListMetrics` read, through that service's own
//! bounded append, so a published datapoint and a read of it cannot disagree — and storing one
//! makes the alarms over that series due for evaluation, exactly as an ingested publish does.
//!
//! The move that earns the datapoint is owed to the CLOCK: an invocation finishes at the instant
//! the send fixed, whether or not anybody calls ([`CommandRecord::materialize_due`]). And the
//! client that READS these series calls CloudWatch and nothing of this service, so a series
//! published only off this service's own traffic would stop at the last Systems Manager call. So
//! this service records itself in the engine's register of the publishers that owe CloudWatch
//! datapoints to the clock ([`register_as_a_due_metric_publisher`],
//! [`::service_common::due_metric_publishers`]) and the service that serves a metric read asks
//! the register before it answers. Nothing is invented by that ask: each datapoint stands for a
//! terminal status this store's own due instants had already made due, stamped with the instant
//! the command's work ENDED rather than with the instant it happened to be published
//! ([`CommandRecord::ended_at`]). The only writes it makes to THIS service's store are that
//! clock-owed move and the mark that keeps one command from being counted twice; nothing else of
//! this service's state is touched, and no other service's state is read.
//!
//! Publishing is best effort, as every cross-service publication in this tree is: an emulator
//! with no CloudWatch mounted has nowhere to publish and a metric store at capacity keeps what
//! it holds, and neither may fail the call whose command the datapoint is about.

use std::time::{SystemTime, UNIX_EPOCH};

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;

use super::commands::{
    is_terminal_status, CommandRecord, DELIVERY_TIMED_OUT_STATUS_DETAILS,
    ERROR_INVOCATION_STATUSES, INVOCATION_STATUS_SUCCESS, STATUS_CANCELLED,
};
use super::ComAmazonawsSsmAmazonssmState;

/// The namespace Run Command publishes its own metrics to.
pub const METRIC_NAMESPACE: &str = "AWS/SSM-RunCommand";

/// The series counting the commands that SUCCEEDED: "Success: The command successfully ran on
/// all invocations" (`Command$StatusDetails`).
pub const COMMANDS_SUCCEEDED_METRIC: &str = "CommandsSucceeded";

/// The series counting the commands that FAILED: "Failed: The value of MaxErrors or more command
/// invocations shows a status of Failed" (same doc).
pub const COMMANDS_FAILED_METRIC: &str = "CommandsFailed";

/// The series counting the commands whose nodes never took them: "Delivery Timed Out: The
/// command wasn't delivered to the managed node before the delivery timeout expired"
/// (`CommandInvocation$StatusDetails`).
pub const COMMANDS_DELIVERY_TIMED_OUT_METRIC: &str = "CommandsDeliveryTimedOut";

/// The `StandardUnit` one command is counted in: `Count`, the member for a plain tally of
/// occurrences (`smithy_query(query="shape",shape="StandardUnit")`, read against the CloudWatch
/// model) — a number of commands is neither a rate nor a size.
pub const COUNT_UNIT: &str = "Count";

/// How much ONE observation of these series stands for: one command.
const ONE_COMMAND: f64 = 1.0;

/// The `StorageResolution` the datapoints are published at, in seconds: regular resolution,
/// "which CloudWatch stores at 1-minute resolution" (`MetricDatum$StorageResolution`) — the
/// minute Run Command publishes these metrics per.
const STANDARD_STORAGE_RESOLUTION_SECONDS: i32 = 60;

/// ONE datapoint a settled command owes: the series its outcome belongs to, and the instant the
/// command's work ended at.
#[derive(Debug, Clone, Copy)]
pub struct SettledCommand {
    /// The metric this command counts one of ([`settled_metric`]).
    pub metric: &'static str,
    /// When the command's work was over, which is what the observation is stamped with.
    pub at: SystemTime,
}

/// The series `command` counts one of, or `None` for a command that has reached no terminal
/// status and for one whose outcome none of the three series names.
///
/// The command's OWN terminal status decides first: "Success: The command successfully ran on all
/// invocations" is the succeeded class, and "Cancelled: The command was terminated before it was
/// completed" (`Command$StatusDetails`) is the outcome of a command a caller stopped — which
/// neither succeeded, failed nor went undelivered, whatever its invocations had reached when the
/// cancel reached them, so it counts towards nothing.
///
/// For a command that FAILED, which class of failure it was is read off its invocations, because
/// that is where this store records the distinction: a failure whose erring invocations were all
/// nodes that never took the command is the undelivered class ("the command wasn't delivered to
/// the managed node before the delivery timeout expired", `CommandInvocation$StatusDetails`, which
/// `Command$DeliveryTimedOutCount` counts), while one whose invocations ran and ended on a
/// non-zero exit code is the failed class.
#[must_use]
pub fn settled_metric(command: &CommandRecord) -> Option<&'static str> {
    if !is_terminal_status(&command.status) {
        return None;
    }
    match command.status.as_str() {
        INVOCATION_STATUS_SUCCESS => Some(COMMANDS_SUCCEEDED_METRIC),
        STATUS_CANCELLED => None,
        _ => failed_metric(command),
    }
}

/// Which failure class a command that FAILED counts one of, read off its invocations; `None` for
/// a command none of whose invocations erred, which is no failure this store recorded.
fn failed_metric(command: &CommandRecord) -> Option<&'static str> {
    let errored = command
        .invocations
        .values()
        .filter(|invocation| ERROR_INVOCATION_STATUSES.contains(&invocation.status.as_str()))
        .count();
    if errored == 0 {
        return None;
    }
    let undelivered = command
        .invocations
        .values()
        .filter(|invocation| invocation.status_details == DELIVERY_TIMED_OUT_STATUS_DETAILS)
        .count();
    if undelivered == errored {
        Some(COMMANDS_DELIVERY_TIMED_OUT_METRIC)
    } else {
        Some(COMMANDS_FAILED_METRIC)
    }
}

impl ComAmazonawsSsmAmazonssmState {
    /// Materialise what the clock owes this store's commands at `now` and TAKE the datapoints
    /// the ones that have just settled owe.
    ///
    /// Taken rather than copied: a datapoint this hands back is appended by the caller, and one
    /// appended twice would count one command twice ([the module docs](self)). A command whose
    /// terminal outcome counts towards none of the three series is still marked as counted, so it
    /// is weighed once and never looked at again.
    pub fn take_due_command_metrics(&mut self, now: SystemTime) -> Vec<SettledCommand> {
        let mut owed: Vec<SettledCommand> = Vec::new();
        for command in self.commands.values_mut() {
            command.materialize_due(now);
            if command.counted_in_command_metrics || !is_terminal_status(&command.status) {
                continue;
            }
            command.counted_in_command_metrics = true;
            if let Some(metric) = settled_metric(command) {
                owed.push(SettledCommand {
                    metric,
                    at: command.ended_at().unwrap_or(now),
                });
            }
        }
        owed
    }
}

/// Publish every datapoint the commands of `engine` already owe at this instant.
///
/// The ONE write these series go through, so the register's ask and any other caller cannot
/// publish them differently. Takes this service's own store first and the metric store second,
/// holding neither while it takes the other.
pub fn publish_due_command_metrics<Eng: Send + Sync + 'static>(engine: &Eng) {
    // Resolved BEFORE anything is taken: with no CloudWatch on this engine there is nowhere to
    // publish, and a datapoint taken off a command is gone from it.
    let Some(metrics) = cloudwatch::service_state(engine) else {
        return;
    };
    let Some(state) = super::service_state(engine) else {
        return;
    };
    let owed = state.lock().take_due_command_metrics(SystemTime::now());
    if owed.is_empty() {
        return;
    }
    let mut written: Vec<cloudwatch::WrittenSeries> = Vec::with_capacity(owed.len());
    let mut store = metrics.lock();
    for settled in owed {
        let key = cloudwatch::MetricKey {
            namespace: METRIC_NAMESPACE.to_string(),
            metric_name: settled.metric.to_string(),
            dimensions: cloudwatch::DimensionSet::new(),
        };
        let datum = cloudwatch::StoredDatum {
            timestamp_secs: epoch_secs(settled.at),
            sample_count: ONE_COMMAND,
            sum: ONE_COMMAND,
            minimum: ONE_COMMAND,
            maximum: ONE_COMMAND,
            unit: Some(COUNT_UNIT.to_string()),
            storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
        };
        if store.append_datapoints(key.clone(), vec![datum]).is_err() {
            ::tracing::warn!(
                metric = settled.metric,
                "the CloudWatch metric store is at capacity, so this command was not counted"
            );
            continue;
        }
        written.push(cloudwatch::WrittenSeries {
            key,
            units: vec![COUNT_UNIT.to_string()],
        });
    }
    store.make_alarms_due(&written, cloudwatch::now_secs());
}

/// `at` as the epoch seconds a stored datapoint is stamped with.
fn epoch_secs(at: SystemTime) -> f64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// The owner this publisher is recorded under in the engine's register of due-datapoint
/// publishers ([`::service_common::due_metric_publishers`]).
///
/// Names the SERIES it publishes rather than the service, because that is what the register is a
/// register of, and it is a `&'static str` of this crate, so no request text can reach the key.
const DUE_PUBLISHER_OWNER: &str = "AWS/SSM-RunCommand command metrics";

/// Record this service as a publisher that owes `AWS/SSM-RunCommand` datapoints to the clock,
/// which it does when it is mounted on the engine ([`crate::service::EmulatedService::new`]).
///
/// What it then owes, whenever it is asked, is exactly what [`publish_due_command_metrics`]
/// publishes: one observation per command whose terminal status the clock had already made due
/// and which has not been counted yet. The service that answers a metric READ asks the register
/// before it answers, so a client that sends commands and then watches these series — calling
/// nothing of this service in between — still reads every command the clock had settled by the
/// instant of its read.
pub fn register_as_a_due_metric_publisher<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let Some(register) = ::service_common::due_metric_publishers::DueMetricPublishers::of(engine)
    {
        register.registering(DUE_PUBLISHER_OWNER, publish_due_command_metrics_of);
    }
}

/// The registered publisher itself: a free function of the shared engine, so the register keeps
/// no handle on the engine it lives in and nothing of this service outlives it.
fn publish_due_command_metrics_of(engine: &::engine::InMemoryEngine) {
    publish_due_command_metrics(engine);
}
