// SPDX-License-Identifier: CC0-1.0

//! The AGENT plane: what a `Submit*StateChange` report may say.
//!
//! Those operations are the container agent's — "This action is only used by the Amazon ECS
//! agent, and it is not intended for use outside of the agent" — and Amazon ECS holds a
//! report to the VALUES it may carry before it records anything.
//! `SubmitTaskStateChange$status` and `AttachmentStateChange$status` are plain strings in the
//! model, so the accepted set is recorded behavior: a task is reported at one of the stages
//! of the ECS task lifecycle ([`AGENT_REPORT_TASK_STATUSES`], and a value outside it is
//! refused naming the value itself) and an attachment is reported ATTACHED and nothing else
//! ([`AGENT_REPORT_ATTACHMENT_STATUSES`], refused with the sentence this service words every
//! out-of-set value with, [`super::value_set_message`]) — the one transition the agent makes,
//! from the `ATTACHING` Amazon ECS leaves the interface at.
//!
//! WHO may report is a question only the TASK report asks: a task's own `lastStatus` is
//! written by the agent that RUNS it, and that agent is identified by the container instance
//! it is registered as, so a task placed on infrastructure with no container instance has no
//! agent identity to verify and its state report is refused
//! ([`unverified_task_report_violation`]). The rest of the family — the containers and
//! attachments a report describes — is about what the agent observed inside the task, which
//! the plane records about a task on any capacity.

use super::*;

/// The stages a task may be REPORTED at by its agent: the ECS task lifecycle, in the order a
//  task passes through it.
///
/// `SubmitTaskStateChange$status` is "The status of the state change request" with no
/// modelled value set, so this is the lifecycle the Amazon ECS developer guide publishes
/// ("Task lifecycle"): the stages this service also stores and ranks a retry against
/// ([`TASK_LIFECYCLE`]), plus the ones only the agent observes between them.
pub const AGENT_REPORT_TASK_STATUSES: [&str; 8] = [
    STATUS_PROVISIONING,
    STATUS_PENDING,
    STATUS_ACTIVATING,
    STATUS_RUNNING,
    STATUS_DEACTIVATING,
    "STOPPING",
    "DEPROVISIONING",
    STATUS_STOPPED,
];

/// The states an ATTACHMENT may be reported in: `ATTACHED` alone.
///
/// Amazon ECS creates the interface and takes it as far as `ATTACHING` itself; the agent is
/// what reports the attach it completed, so the one state change it sends is to
/// [`ATTACHMENT_STATUS_ATTACHED`]. Every other `Attachment$status` value is a state Amazon
/// ECS itself puts the attachment in, not one a report may name.
pub const AGENT_REPORT_ATTACHMENT_STATUSES: [&str; 1] = [ATTACHMENT_STATUS_ATTACHED];

/// The stages of [`AGENT_REPORT_TASK_STATUSES`] that are a TEARDOWN of the task: the stages
/// the ECS task lifecycle passes through on its way OUT, after `RUNNING` and before
/// `STOPPED`.
///
/// A task is in one of them only because it is being stopped, so a report naming one says the
/// task is on its way out ([`reports_task_teardown`]).
pub const AGENT_REPORT_TEARDOWN_STATUSES: [&str; 3] =
    [STATUS_DEACTIVATING, "STOPPING", "DEPROVISIONING"];

/// Whether a report naming `status` says the task is being TORN DOWN
/// ([`AGENT_REPORT_TEARDOWN_STATUSES`]).
pub fn reports_task_teardown(status: &str) -> bool {
    AGENT_REPORT_TEARDOWN_STATUSES.contains(&status)
}

/// The member `AttachmentStateChange$status` is named by in the refusal of a value outside
/// [`AGENT_REPORT_ATTACHMENT_STATUSES`].
pub const AGENT_REPORT_ATTACHMENT_STATUS_MEMBER: &str = "attachmentStatus";

/// `InvalidParameterException$message` for a task status a report names that is not one of
/// [`AGENT_REPORT_TASK_STATUSES`].
///
/// Amazon ECS states the value it could not read rather than the set it accepts, so the
/// variable part is the status the REQUEST carried and the rest is fixed text.
pub fn invalid_task_status_message(status: &str) -> String {
    format!("The status {status} is not a valid status.")
}

/// The refusal a task status a report NAMES earns, or `None` when it names one of
/// [`AGENT_REPORT_TASK_STATUSES`] (or none at all, which reports no stage).
pub fn agent_report_task_status_violation(status: Option<&str>) -> Option<String> {
    let reported = status?;
    (!AGENT_REPORT_TASK_STATUSES.contains(&reported))
        .then(|| invalid_task_status_message(reported))
}

/// Whether a TASK report of `reported` against a task that has reached `reached` names no
/// transition the task can still make: the stage it names is one the task is already at or has
/// passed, or the task has reached the terminal [`STATUS_STOPPED`], which makes no further
/// transition at all.
///
/// `SubmitTaskStateChange` is the agent-facing SIGNAL api — "sent to acknowledge that a task
/// changed states" — and the agent delivers at least once, so a signal naming a stage already
/// behind the task is that agent's retry, a duplicate or a replay of one that landed. Such a
/// report is ABSORBED: it is acknowledged and the task is left exactly where it was, so
/// `lastStatus` stays the sequence a client can rely on (a stopped task is never resurrected)
/// without at-least-once delivery turning into a client error.
///
/// A stage this service's own lifecycle does not name ([`TASK_LIFECYCLE`]) is not ranked
/// against the stored one, so the agent's word on it stands — unless the task has already
/// stopped, which no report moves.
pub fn task_report_does_not_advance(reported: &str, reached: &str) -> bool {
    if reached == STATUS_STOPPED {
        return true;
    }
    matches!(
        (task_stage_rank(reported), task_stage_rank(reached)),
        (Some(reported_rank), Some(reached_rank)) if reported_rank <= reached_rank
    )
}

/// `AccessDeniedException$message` for a TASK state report Amazon ECS cannot attribute to a
/// verified container agent.
///
/// Entirely fixed text: the condition is that the task runs on no container instance at all,
/// so there is no identity, no value of the request and nothing of the record to state.
pub const UNVERIFIED_TASK_REPORT_MESSAGE: &str =
    "Fargate task state changes from the agent must have the instance verified";

/// The refusal a TASK state report about `task` earns when the agent that would be reporting
/// it has no identity Amazon ECS can verify, or `None` when it has one.
///
/// The rule: a task's `lastStatus` is written by the container agent that RUNS the task
/// ("This action is only used by the Amazon ECS agent"), and that agent's identity is the
/// container instance it is registered as — so Amazon ECS takes the report only where such an
/// instance exists to be verified. A task placed on the infrastructure Amazon Web Services
/// manages runs on no container instance of this account at all
/// ([`TaskRecord::runs_on_fargate`]), so no caller can be verified as its agent: the report is
/// refused with `AccessDeniedException` and the task is left exactly where it was, which is
/// what keeps `lastStatus` the server's own sequence for such a task.
///
/// Scoped to the TASK report: a container or attachment entry says what the agent observed
/// INSIDE the task, and Amazon ECS takes those about a task on any capacity.
///
/// What is weighed here is the TASK, which is what carries the hosting identity: whether the
/// caller holds that agent's own credentials is not a question this service answers, since the
/// emulator verifies a request's signature and resolves no agent principal behind it.
pub fn unverified_task_report_violation(task: &TaskRecord) -> Option<&'static str> {
    task.runs_on_fargate()
        .then_some(UNVERIFIED_TASK_REPORT_MESSAGE)
}

/// The task id a `task` reference names: the last segment of the value when it is an ARN
/// (`arn:aws:ecs:<region>:<account>:task/<cluster>/<id>`), and the value itself otherwise —
/// both forms of the member ("The task ID or full ARN of the task") name the same task, and
/// the agent plane names a task by its ID.
///
/// The `task` member's counterpart of the readings the other identifier-or-ARN members of
/// this service have ([`super::container_instance_id_from_reference`],
/// [`super::attachment_id_from_reference`]): one member, one reading.
pub fn task_id_from_reference(reference: &str) -> &str {
    if reference.starts_with("arn:") {
        reference.rsplit('/').next().unwrap_or(reference)
    } else {
        reference
    }
}

/// `InvalidParameterException$message` for a report entry naming a container the task it was
/// weighed against does not hold, BUILT FROM THE REQUEST: Amazon ECS names the container the
/// report referred to and the task it looked for it in, so an agent acknowledging a batch can
/// tell which entry was rejected and against what. The fixed words are the frame; the
/// container name is the request's own value and the task is named by its ID, which is why
/// the reference is reduced to one by [`task_id_from_reference`] rather than echoed whole.
///
/// The ONE place this service words that refusal, whichever container-scoped member of the
/// agent plane carried the name — `SubmitTaskStateChange$containers`,
/// `SubmitTaskStateChange$managedAgents` and `SubmitContainerStateChange$containerName` all
/// resolve a container of the task the report named, so one unresolved name is one sentence.
pub fn unresolved_container_message(container_name: &str, task_reference: &str) -> String {
    format!(
        "Unable to find container {container_name} for task {}",
        task_id_from_reference(task_reference)
    )
}

/// The refusal the attachment states a report NAMES earn, or `None` when every entry names
/// one of [`AGENT_REPORT_ATTACHMENT_STATUSES`].
pub fn agent_report_attachment_status_violation<'a>(
    statuses: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    statuses
        .into_iter()
        .any(|status| !AGENT_REPORT_ATTACHMENT_STATUSES.contains(&status))
        .then(|| {
            value_set_message(
                AGENT_REPORT_ATTACHMENT_STATUS_MEMBER,
                &AGENT_REPORT_ATTACHMENT_STATUSES,
            )
        })
}

impl TaskRecord {
    /// Whether an ESSENTIAL container of this task has STOPPED: the stage a container reaches
    /// when its process is gone, whether or not an `exitCode` was reported with it — a
    /// container that was killed stops without one, and `Container$lastStatus` is the stage
    /// either way.
    fn essential_container_stopped(&self) -> bool {
        self.containers
            .iter()
            .any(|container| container.essential && container.last_status == STATUS_STOPPED)
    }

    /// Stop this task, as of `at`, when the report just recorded has STOPPED an essential
    /// container of it.
    ///
    /// `ContainerDefinition$essential`: "If the `essential` parameter of a container is marked
    /// as `true`, and that container fails or stops for any reason, all other containers that
    /// are part of the task are stopped" — so the task itself is on its way out, with the
    /// [`STOP_CODE_ESSENTIAL_CONTAINER_EXITED`] stop ("The task stopped because an essential
    /// container exited") that end of its work earns ([`TaskRecord::finish_work`]).
    ///
    /// The same stop the container runs this emulator performs record for an exit they
    /// observed ([`super::container_runtime`]): only a task something else has not already
    /// stopped takes it ([`TaskRecord::work_is_running`]). The agent's word overtakes what the
    /// clock still owed the task — the end of a standalone task's work was owed at an instant
    /// of its own ([`CONTAINER_WORK_SPAN`]) and the container it was waiting on is gone — so
    /// the stop is recorded at the instant the exit was reported, whether the task was placed
    /// on its own or by a service's or a daemon's scheduler.
    pub fn stop_on_reported_container_exit(&mut self, at: SystemTime) {
        if self.essential_container_stopped() && self.work_is_running() {
            self.finish_work(at);
        }
    }
}
