// SPDX-License-Identifier: CC0-1.0

//! Where a worker's own agent writes the logs it produces.
//!
//! A worker runs the agent that reports it to this service, and that agent publishes its
//! logs to CloudWatch Logs: one log group per FLEET, under a stream named for the worker
//! itself. That destination is what every read of a worker reports as its `log`
//! ([`super::Worker::log_configuration`]), and it is derived from the ids and nothing
//! else, so a worker's log destination has one source the way a session's does
//! ([`super::Session::log_configuration`]).
//!
//! The group is opened where CloudWatch Logs holds every log group the moment the fleet
//! exists, exactly as a queue's session group is (`super::session_log_groups`): a
//! destination this service advertises and that service does not hold would fail a reader
//! at the first step of the documented path. Nothing is WRITTEN into it — this emulator
//! runs no worker agent, so a worker reports where its logs would go and never that any
//! were collected.

use ::std::time::SystemTime;

/// Where the agent of a worker of the fleet `fleet_id` of the farm `farm_id` writes its
/// logs: one log group per fleet.
///
/// Computed from the ids of the farm and the fleet, and nothing else — the same shape the
/// group of a queue's session logs carries ([`super::session_log_group_name`]), with the
/// fleet in place of the queue, because it is the same service naming both.
pub fn worker_log_group_name(farm_id: &str, fleet_id: &str) -> String {
    format!("{}/{farm_id}/{fleet_id}", super::LOG_GROUP_PREFIX)
}

/// Open the log group the workers of the fleet `fleet_id` of the farm `farm_id` write to,
/// in `region`, as of `at` — the side effect creating that fleet owes.
///
/// `true` once CloudWatch Logs holds the group, including when it already held it.
/// `false` when no group could be opened, and nothing is claimed in that case. See
/// [`super::open_log_group`], which this and the queue's own group share.
pub fn open_fleet_log_group<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    farm_id: &str,
    fleet_id: &str,
    at: SystemTime,
) -> bool {
    super::open_log_group(
        engine,
        region,
        &worker_log_group_name(farm_id, fleet_id),
        at,
    )
}

impl super::Worker {
    /// Where this worker's agent writes its logs, as a read of the worker reports it.
    ///
    /// The group is the worker's own fleet's and the stream the worker itself, under the
    /// one destination constructor this service builds every log configuration with
    /// ([`super::awslogs_destination`]). Derived from the stored ids, so `GetWorker`,
    /// `ListWorkers` and `UpdateWorker` all report one destination.
    pub fn log_configuration(&self) -> crate::ops::types::LogConfiguration {
        super::awslogs_destination(
            worker_log_group_name(&self.farm_id, &self.fleet_id),
            self.worker_id.clone(),
        )
    }
}
