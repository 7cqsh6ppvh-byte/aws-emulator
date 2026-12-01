// SPDX-License-Identifier: CC0-1.0

//! The CloudWatch Logs log group a queue's sessions write their logs to.
//!
//! This service NAMES that group in two of its answers — `jobDetails.logGroupName`
//! (`BatchGetJobEntity`, [`super::job_entities`]) and
//! `assignedSessions[*].logConfiguration.options.logGroupName`
//! (`UpdateWorkerSchedule`, [`super::Session::log_configuration`]) — and both derive it
//! from the queue's ids in one place ([`super::session_log_group_name`]). A name this
//! service hands a worker as the destination of a job's logs is a group a CLIENT then
//! reads through CloudWatch Logs: it describes the group, creates a stream in it and
//! reads the events back. So the group has to BE there from the moment the queue is
//! created, exactly as a reported endpoint has to be one something answers on — a group
//! this service advertises and CloudWatch Logs does not hold is two answers
//! contradicting each other, and leaves a reader with `ResourceNotFoundException` at the
//! first step of the documented path.
//!
//! The group is created in the CloudWatch Logs service's OWN store in the SAME shared
//! engine ([`logs`]), through that service's own record constructor
//! ([`logs::LogGroupRecord::new`]) and under its own per-account ceiling
//! ([`logs::MAX_LOG_GROUPS`]), so what this service created is what that service's own
//! readers (`DescribeLogGroups`, `CreateLogStream`, `GetLogEvents`) report. It is
//! written there directly rather than sent through `logs:CreateLogGroup`, because the
//! create resolves every refusal it owes under THIS service's store guard and answers in
//! one step: going out over the in-process API would mean awaiting with that guard held,
//! and would make a group already under that name a refusal to work around rather than
//! the state this step owes the caller. That is the lock order the pair of stores is
//! taken in — this service's guard may be held while the destination's is taken, never
//! the other way round — and it is how a table import's error log group is minted in
//! this tree too.
//!
//! What this does NOT do:
//!
//! * nothing is WRITTEN into the group. These are the groups the queue's own session
//!   agent publishes into, and this emulator runs no such agent, so a log event nothing
//!   produced is not invented for it: the group is there, and what it holds is what a
//!   client puts in it.
//! * deleting the queue leaves the group where it is. The session logs already in it
//!   belong to the account — a client reads a finished job's logs after the queue that
//!   ran it is gone — and nothing documents this service deleting them.

use ::std::time::{SystemTime, UNIX_EPOCH};

use ::service_com_amazonaws_cloudwatchlogs_logs_20140328::state as logs;

/// The Region to stamp into the ARN of the log group a request's queue publishes to: the
/// SigV4 credential scope's Region, or the destination store's own default for a request
/// that carries no credential scope to read one from.
///
/// The fallback is the OWNING service's default ([`logs::DEFAULT_REGION`]) rather than a
/// second constant here, so a group this service opens and a group a client opens
/// through CloudWatch Logs itself land in the same Region.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| logs::DEFAULT_REGION.to_string())
}

/// `at` in milliseconds since the Unix epoch, which is what every CloudWatch Logs
/// timestamp is expressed in (`LogGroup$creationTime`). An instant before the epoch,
/// which no clock reports, reads as the epoch itself.
fn epoch_millis(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// Open the log group the sessions of the queue `queue_id` of the farm `farm_id` write
/// to, in `region`, as of `at` — the side effect creating that queue owes.
///
/// `true` once CloudWatch Logs holds the group. A group already under that name is left
/// exactly as it is and answers `true` too: it is the group this service's workers are
/// being pointed at, and overwriting it would discard the events and the settings
/// (retention, tags, filters) already on it.
///
/// `false` when no group could be opened — an emulator assembled with no CloudWatch Logs
/// store in the shared engine, or a destination holding as many log groups as it may.
/// Nothing is claimed in that case: the group is simply not there, which is what a reader
/// of CloudWatch Logs sees.
///
/// Callable with this service's own store guard HELD: it takes the destination store's
/// guard and no other, so the queue and the group it publishes to are decided together.
pub fn open_queue_log_group<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    farm_id: &str,
    queue_id: &str,
    at: SystemTime,
) -> bool {
    open_log_group(
        engine,
        region,
        &super::session_log_group_name(farm_id, queue_id),
        at,
    )
}

/// Open the log group `name` in this emulator's CloudWatch Logs, in `region`, as of `at`.
///
/// The one place a log group this service advertises is created, so every destination it
/// names — a queue's session group ([`open_queue_log_group`], a fleet's worker group
/// ([`super::open_fleet_log_group`]) — is held by the service that owns log groups, under
/// that service's own record constructor and its own per-account ceiling.
pub fn open_log_group<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    name: &str,
    at: SystemTime,
) -> bool {
    let Some(state) = logs::service_state(engine) else {
        return false;
    };
    let created_at = epoch_millis(at);
    let mut store = state.lock();
    if store.log_groups.contains_key(name) {
        return true;
    }
    if store.log_groups.len() >= logs::MAX_LOG_GROUPS {
        return false;
    }
    store.log_groups.insert(
        name.to_string(),
        logs::LogGroupRecord::new(region, name, created_at),
    );
    true
}

/// Whether the log group the sessions of the queue `queue_id` of the farm `farm_id` write to
/// is MISSING from the service that owns it, right now.
///
/// What a session's `logConfiguration` reports depends on it: a destination CloudWatch Logs
/// does not hold is reported as the error a reader of it would meet, rather than named as a
/// group a client can read ([`super::Session::log_configuration`]). So the question is put to
/// the owning store on every read, and a group a client deletes through CloudWatch Logs — or
/// re-creates there — changes the answer with no call on this service.
///
/// `false` for an emulator assembled with NO CloudWatch Logs store in the shared engine:
/// there is no owning service to ask, so nothing contradicts the destination this service
/// names and no failure is reported for it.
///
/// Call it with this service's store guard GIVEN UP: it takes the destination store's guard,
/// and a handler never holds one while taking the other.
pub fn queue_log_group_missing<Eng: Send + Sync + 'static>(
    engine: &Eng,
    farm_id: &str,
    queue_id: &str,
) -> bool {
    let Some(state) = logs::service_state(engine) else {
        return false;
    };
    let name = super::session_log_group_name(farm_id, queue_id);
    let held = state.lock().log_groups.contains_key(&name);
    !held
}

/// Open the log STREAM the session `session_id` of the queue `queue_id` of the farm `farm_id`
/// writes to, in `region`, as of `at` — the side effect assigning that session owes — and
/// answer whether its destination is there.
///
/// A session's `logConfiguration` names a stream a CLIENT then reads through CloudWatch Logs,
/// so the stream has to BE there from the moment the session is assigned, exactly as the
/// group has to be there from the moment the queue is created ([`open_queue_log_group`]) and
/// for the same reason: a destination this service advertises and CloudWatch Logs does not
/// hold is two answers contradicting each other. Nothing is WRITTEN into the stream — this
/// emulator runs no session agent, so the events it would hold are a client's to put there.
///
/// `true` once the group holds the stream, and for an emulator with no CloudWatch Logs store
/// to open one in (see [`queue_log_group_missing`]); `false` when the group itself is not
/// there, which is what a session's configuration reports as its error. A group holding as
/// many streams as that service may hold leaves the stream unopened and says so, rather than
/// claiming a destination that is not there.
///
/// Idempotent: a stream already under that name is left exactly as it is, events included.
///
/// Call it with this service's store guard GIVEN UP, as [`queue_log_group_missing`] says.
pub fn open_session_log_stream<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    farm_id: &str,
    queue_id: &str,
    session_id: &str,
    at: SystemTime,
) -> bool {
    let Some(state) = logs::service_state(engine) else {
        return true;
    };
    let name = super::session_log_group_name(farm_id, queue_id);
    let created_at = epoch_millis(at);
    let mut store = state.lock();
    let Some(group) = store.log_groups.get_mut(&name) else {
        return false;
    };
    if group.streams.contains_key(session_id) {
        return true;
    }
    if group.streams.len() >= logs::MAX_STREAMS_PER_GROUP {
        return false;
    }
    group.streams.insert(
        session_id.to_string(),
        logs::LogStreamRecord::new(region, &name, session_id, created_at),
    );
    true
}
