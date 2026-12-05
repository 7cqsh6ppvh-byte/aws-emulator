// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-iotjobsdataplane-iotlaserthingjobmanagerexternalservice service.
//!
//! The job executions this data plane serves are NOT this crate's own store: an
//! execution is created when an IoT job targets a thing (the `iot` control plane's
//! `CreateJob`) or when a command is started here, and the device then polls, starts
//! and updates it through the five operations in `src/ops/`. Both services therefore
//! reach ONE store — [`service_common::iot_job_executions::JobExecutionStore`],
//! registered once in the shared engine under that shared type — instead of each
//! keeping its own copy keyed by its own state struct.
//!
//! What stays here is this crate's projection of a stored record onto the shapes
//! THIS model declares ([`to_job_execution`], [`to_summary`], [`to_execution_state`]),
//! the one write a DEVICE's report makes to a stored execution
//! ([`apply_device_update`], which both device-facing writers of this plane perform)
//! and the minting of a command execution's id ([`mint_execution_id`]). The store's
//! own rules — the lookups, the status classification and the quotas — live in the
//! shared module and are re-exported below, so a handler keeps writing
//! `crate::state::…`.

use crate::ops::types::{JobExecution, JobExecutionState, JobExecutionSummary};

use ::smithy_server_runtime::{Violation, ViolationKind};

pub use service_common::iot_job_executions::{
    check_command_parameter_names, check_status_details, check_step_timeout_minutes,
    is_modeled_execution_number, is_pending_status, is_terminal_status, now_epoch_seconds,
    step_timeout_refusal, transition_refusal, JobExecutionRecord, JobExecutionStore, StartedCommand,
    CANCEL_STEP_TIMER_MINUTES, COMMAND_PARAMETER_NAME_PATTERN, FIRST_EXECUTION_NUMBER,
    FIRST_VERSION_NUMBER, MAX_COMMAND_PARAMETER_NAME_LEN,
    MAX_CONCURRENT_COMMAND_EXECUTIONS_PER_THING, MAX_PENDING_EXECUTIONS_PER_THING,
    MAX_REMEMBERED_CLIENT_TOKENS, MAX_STATUS_DETAIL_NAME_LEN, MAX_STATUS_DETAIL_PAIRS,
    MAX_STATUS_DETAIL_VALUE_LEN, MAX_STEP_TIMEOUT_MINUTES, MAX_STORED_DOCUMENT_BYTES,
    MAX_STORED_EXECUTIONS, MAX_TERMINAL_EXECUTIONS_PER_THING, MAX_THINGS_WITH_EXECUTIONS,
    MIN_STEP_TIMEOUT_MINUTES, NEXT_JOB_ID, PENDING_STATUSES, STATUS_IN_PROGRESS, STATUS_QUEUED,
    STATUS_REJECTED, STATUS_SUCCEEDED,
};

/// The shared index of which IoT COMMANDS exist, which `StartCommandExecution`
/// validates its `commandArn` against before enqueuing anything.
///
/// Re-exported here for the same reason the job-execution store above is: commands
/// are owned by the IoT control plane (`iot:CreateCommand`, still a scaffold), the
/// engine keys state by TYPE, and a store two service crates share has to be
/// declared in a crate they both depend on. See `service_common::iot_commands`.
pub use ::service_common::iot_commands;

/// The command index in the shared engine: call it with a handler's
/// `&*self.engine`, exactly as [`service_state`] is called for this service's own
/// store.
///
/// The accessor lives here rather than in the shared crate so that crate needs no
/// dependency on the engine; the TYPE is shared, so this service and the IoT
/// control plane that writes it reach ONE index. Same contract as
/// [`service_state`]: answer `None` with a modelled server error, never with a
/// fresh engine, or the handler validates against a store nobody else can see.
pub fn command_registry<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<iot_commands::IotCommandRegistry>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<iot_commands::IotCommandRegistry>)
}

/// This service's state, under the name the generated `src/lib.rs` re-exports: the
/// shared job-execution store itself.
///
/// It is an ALIAS and not a struct of its own on purpose — the engine keys state by
/// TYPE, so a second struct wrapping the same records would hand this service and the
/// IoT control plane two stores and each would see only its own writes.
pub type ComAmazonawsIotjobsdataplaneIotlaserthingjobmanagerexternalserviceState =
    JobExecutionStore;

/// The fixed message AWS answers a terminal execution's read with, as
/// `TerminalStateException` (HTTP 410) carries it: the service states the condition
/// it refused on rather than naming the request. It carries nothing from the request,
/// so it is one string and not a template.
pub const TERMINAL_STATE_MESSAGE: &str =
    "Job Execution has reached terminal state. It is neither IN_PROGRESS nor QUEUED";

/// The message of a `ResourceNotFoundException` (HTTP 404) for a `jobId`/`thingName`
/// pair that has no execution: both are `@required` `@httpLabel` members, so the
/// service builds the message from the request it refused.
pub fn not_found_message(job_id: &str, thing_name: &str) -> String {
    format!("Job {job_id} not found for {thing_name}")
}

/// The fixed message a request-level refusal of `executionNumber` carries, as the
/// modelled `InvalidRequestException` (HTTP 400) states it: it names the member that is
/// out of range and nothing else, so no part of it comes from the request or from the
/// store and it is one string rather than a template.
pub const EXECUTION_NUMBER_OUT_OF_RANGE_MESSAGE: &str = "executionNumber is out of range";

/// Check an `executionNumber` a request carries against the ordinals an execution can
/// carry ([`is_modeled_execution_number`]: a device's executions of a job are numbered
/// from [`FIRST_EXECUTION_NUMBER`] upward, so a value below the first one names no
/// execution ordinal at all). `Err` carries [`EXECUTION_NUMBER_OUT_OF_RANGE_MESSAGE`],
/// which the caller answers with its modelled 400 request-validation error.
///
/// It is decided from the REQUEST alone — nothing of the store enters it — so a caller
/// runs it ahead of the thing/job lookup and the answer does not depend on whether the
/// named job has an execution on the named thing. An absent member selects no execution
/// at all ("If not specified, the latest job execution is returned") and is therefore
/// always acceptable.
///
/// Nothing bounds the member from ABOVE: the ordinals count up without a published
/// ceiling, so a number higher than any execution of the named job carries is a lookup
/// that misses (404) and not a malformed request.
///
/// The BOUND is the shared store's, stated once for both planes; what belongs to this
/// plane is only the wording of the refusal, exactly as
/// [`check_step_timeout_minutes`]/[`step_timeout_refusal`] divide the same work.
pub fn check_execution_number(execution_number: Option<i64>) -> Result<(), String> {
    match execution_number {
        Some(number) if !is_modeled_execution_number(number) => {
            Err(EXECUTION_NUMBER_OUT_OF_RANGE_MESSAGE.to_string())
        }
        _ => Ok(()),
    }
}

/// `DescribeJobExecution$jobId`'s pattern as a refusal quotes it: the model writes the
/// same expression as `^[a-zA-Z0-9_-]+|^\$next$`, which anchors only the START of each
/// alternative, and this is that expression GROUPED and anchored at both ends — the form
/// the recorded service states, and the one that says what the member means: the whole
/// value is either a job id of those characters or the literal `$next` label.
pub const DESCRIBE_JOB_ID_PATTERN: &str = r"^([a-zA-Z0-9_-]+|\$next)$";

/// The member a `jobId` refusal names, as the model spells it on the wire
/// (`DescribeJobExecution$jobId`).
const JOB_ID_MEMBER: &str = "jobId";

/// Whether `job_id` is a value `DescribeJobExecutionJobId` admits: the `$next` label
/// ([`NEXT_JOB_ID`]), or one or more alphanumerics, `_` and `-` and NOTHING else.
///
/// The test is over the WHOLE value. The model's own expression leaves each alternative
/// unanchored at the end, so a walk that looks for a match anywhere in the value admits
/// anything carrying an admissible PREFIX (`a.b` through `^[a-zA-Z0-9_-]+`) — which is
/// not a job id the plane can ever hold, since the label is what addresses the execution.
pub fn is_modeled_describe_job_id(job_id: &str) -> bool {
    job_id == NEXT_JOB_ID
        || (!job_id.is_empty()
            && job_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
}

/// Check a read's `jobId` against what its member admits
/// ([`is_modeled_describe_job_id`]) and answer `Err` with the message a request-validation
/// refusal carries: the framework's own counted envelope and clause over this member and
/// the value the request sent, quoting [`DESCRIBE_JOB_ID_PATTERN`].
///
/// It states the constraint the MODEL declares, so it is worded by the layer that reports
/// every other declared constraint rather than in a sentence of this plane's own, and it is
/// decided from the request alone — ahead of any thing/job lookup, like the constraints the
/// walk does report.
pub fn check_describe_job_id(job_id: &str) -> Result<(), String> {
    if is_modeled_describe_job_id(job_id) {
        return Ok(());
    }
    Err(pattern_refusal(
        JOB_ID_MEMBER,
        DESCRIBE_JOB_ID_PATTERN,
        job_id,
    ))
}

/// One `@pattern` violation in the envelope the request-validation layer words every
/// refusal of a declared constraint in, so a constraint a handler applies reads exactly
/// like one the layer reported itself.
fn pattern_refusal(member: &str, pattern: &str, value: &str) -> String {
    ::aws_smithy_schema_server::constraints::envelope(&[Violation {
        path: member.to_string(),
        kind: ViolationKind::Pattern(pattern.to_string()),
        value: Some(value.to_string()),
        sensitive: false,
    }])
    .unwrap_or_default()
}

/// The message of an `InvalidStateTransitionException` (HTTP 409) for an update of an
/// execution that has already finished: built from the request's `jobId` and
/// `thingName` and the status the execution finished in.
pub fn already_finished_message(job_id: &str, thing_name: &str, status: &str) -> String {
    format!("Job {job_id} for {thing_name} has already finished with status {status}")
}

/// The message of the `InvalidRequestException` (HTTP 400) an `expectedVersion` that
/// does not match the stored version is refused with: it names BOTH versions — the
/// one the request asked for and the one the service holds.
///
/// The message is only half of that refusal: the body also carries the execution's
/// current state ([`to_execution_state`], written by
/// `crate::ops::types::RefusalDocument`), which is what lets a device re-read and retry
/// without a separate `DescribeJobExecution`.
///
/// The SENTENCE is the execution store's own
/// ([`service_common::iot_job_executions::version_mismatch_message`]), so the guard reads
/// the same here as it does on every other plane that applies it to these records.
pub fn version_mismatch_message(expected: i64, stored: i64) -> String {
    ::service_common::iot_job_executions::version_mismatch_message(expected, stored)
}

/// Apply ONE device update to a stored execution — the whole write a device's own
/// report makes, in one place, for every operation of this plane that lets a device
/// write.
///
/// A device update records the status the device reports, REPLACES the execution's
/// `statusDetails` with the map the request carries (an absent member leaves the
/// stored map alone, "If not specified, the statusDetails are unchanged"), (re-)arms
/// the step timer the request asks for, STARTS the execution when the reported status
/// is `IN_PROGRESS` ([`JobExecutionRecord::start`] stamps `startedAt` and arms the
/// job's own in-progress timer on the first start), stamps `lastUpdatedAt` at the
/// instant of the call and advances the version — "Job execution versions are
/// incremented each time they are updated by a device"
/// (`JobExecution$versionNumber`).
///
/// `Err` names the reason a `statusDetails` map the record cannot hold is refused, for
/// the caller to report as its own modelled client error (HTTP 400); NOTHING is
/// written on that refusal, so a refused update leaves the execution exactly as it
/// was.
///
/// The service's own writes are deliberately NOT this: a timer expiring
/// ([`JobExecutionRecord::time_out_if_due`]) is not a device update and moves no
/// version. A cancel ([`JobExecutionRecord::cancel`]) is not a device update either, but
/// it DOES update the record, so it carries the record's version forward like any other
/// update of it.
pub fn apply_device_update(
    record: &mut JobExecutionRecord,
    status: &str,
    status_details: Option<&std::collections::HashMap<String, String>>,
    step_timeout_in_minutes: Option<i64>,
    now: i64,
) -> Result<(), String> {
    record.try_replace_status_details(status_details)?;
    record.status = status.to_string();
    record.arm_step_timer(step_timeout_in_minutes, now);
    if record.status == STATUS_IN_PROGRESS {
        record.start(now);
    }
    record.last_updated_at = now;
    record.version_number += 1;
    Ok(())
}

/// A stored record as the modeled `JobExecution`. `include_job_document` carries the
/// caller's `includeJobDocument` decision, which differs per operation; a job whose
/// document this emulator does not hold reports none whatever the caller asked for.
///
/// Two optional members are reported ONLY when there is something to report, which is
/// the wire form the recorded service answers these device-facing operations with:
/// `thingName` is not echoed at all (every one of these operations names the thing in
/// its own URI), and `statusDetails` is left out while the execution carries no
/// name/value pair rather than being sent as an empty map. Both members are optional
/// in the model (`smithy_query(query="shape", shape="JobExecution")`: neither is
/// `@required`).
///
/// The evidence for leaving `thingName` out is the recorded corpus
/// `simparity-wire-aws-v1`: the `$next` step
/// `iotjobsdata-job-execution-queue-poll-and-start#task#5` and the read
/// `#task#7` diverged on `$.execution.thingName` while this projection echoed it,
/// and both match with it absent. If a later recording of some operation DOES carry
/// the member, this projection takes a parameter rather than a constant.
pub fn to_job_execution(
    record: &JobExecutionRecord,
    include_job_document: bool,
    now: i64,
) -> JobExecution {
    JobExecution {
        job_id: Some(record.job_id.clone()),
        thing_name: None,
        status: Some(record.status.clone()),
        status_details: reported_status_details(record),
        queued_at: record.queued_at,
        started_at: record.started_at,
        last_updated_at: record.last_updated_at,
        approximate_seconds_before_timed_out: record.approximate_seconds_before_timed_out(now),
        version_number: record.version_number,
        execution_number: Some(record.execution_number),
        job_document: include_job_document
            .then(|| record.job_document.clone())
            .flatten(),
    }
}

/// The `statusDetails` a response carries: the record's pairs, or NOTHING while it
/// holds none — an execution with no details reports no map, not an empty one.
fn reported_status_details(
    record: &JobExecutionRecord,
) -> Option<std::collections::HashMap<String, String>> {
    (!record.status_details.is_empty()).then(|| record.status_details_map())
}

/// A stored record as the modeled `JobExecutionSummary` the pending lists carry.
pub fn to_summary(record: &JobExecutionRecord) -> JobExecutionSummary {
    JobExecutionSummary {
        job_id: Some(record.job_id.clone()),
        queued_at: record.queued_at,
        started_at: record.started_at,
        last_updated_at: record.last_updated_at,
        version_number: record.version_number,
        execution_number: Some(record.execution_number),
    }
}

/// A stored record as the modeled `JobExecutionState`. `statusDetails` follows the
/// same rule as in [`to_job_execution`]: no pairs, no map.
///
/// It is the projection BOTH an opted-in success response and a refusal decided against
/// the stored execution report, so the state a device is refused against is the same
/// object it would have been handed had the update been accepted.
pub fn to_execution_state(record: &JobExecutionRecord) -> JobExecutionState {
    JobExecutionState {
        status: Some(record.status.clone()),
        status_details: reported_status_details(record),
        version_number: record.version_number,
    }
}

/// Mint an opaque execution id: a digest of the store's monotonic counter and the
/// current clock, rendered as 32 hex characters so it satisfies
/// `CommandExecutionId` (len 1..64, pattern `^[a-zA-Z0-9_-]+$`). Derived from nothing
/// in the request, so two identical requests get different ids.
pub fn mint_execution_id(store: &mut JobExecutionStore) -> String {
    use sha2::{Digest, Sha256};
    use std::time::{SystemTime, UNIX_EPOCH};

    let sequence = store.next_sequence();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut hasher = Sha256::new();
    hasher.update(sequence.to_be_bytes());
    hasher.update(nanos.to_be_bytes());
    hex::encode(&hasher.finalize()[..16])
}

/// The shared job-execution store in the shared engine: call it with a handler's
/// `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<JobExecutionStore>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<JobExecutionStore>)
}
