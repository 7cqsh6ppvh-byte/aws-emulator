// SPDX-License-Identifier: CC0-1.0

//! The Recovery Plan Execution resource: what the store holds for one execution of a
//! plan, how an execution is reported on the wire, which plan can be executed at all,
//! and how an execution nothing holds is refused.
//!
//! An execution is addressed by its ARN alone (`GetRecoveryPlanExecutionRequest$recoveryPlanExecutionArn`),
//! and the model gives it no ARN template of its own, so — exactly as a step's ARN is
//! derived from the ARN of the plan that holds it (`crate::state::recovery_plan_steps`)
//! — an execution's ARN is the ARN of the plan it executes followed by [`ARN_INFIX`]
//! and the execution's id. That is what makes an execution's ARN carry the same
//! partition, Region and account as its plan, and what lets an ARN a request named be
//! read back to the execution the store holds ([`id_from_arn`] and
//! [`ComAmazonawsDrsElasticdisasterrecoveryserviceState::recovery_plan_execution`]).
//!
//! Three decisions live here, once each, so the start, the read and any later execution
//! operation cannot spell them differently:
//!
//! * which plan has an execution to start ([`RecoveryPlanRecord::executable`]): a
//!   Recovery Plan orchestrates the recovery of source servers, and only a `SERVER`
//!   step recovers any, so a plan whose steps recover nothing has nothing to execute —
//!   read off the same `SERVER`-step predicate the plan's own `status` is read from
//!   (`crate::state::recovery_plans::RecoveryPlanRecord::has_server_step`);
//! * which statuses an execution can still leave ([`is_terminal`]), which is what makes
//!   "a plan cannot have more than one execution in a non-terminal status at a time" a
//!   bound on the plan's RUNNING execution rather than on every execution it ever had;
//! * what an execution's status is at a given instant
//!   ([`RecoveryPlanExecutionRecord::status`]): an execution is accepted as
//!   [`STATUS_CREATED`] and the clock owes it its terminal status [`SETTLES_AFTER`]
//!   later, so the status is a function of the stored instants and the clock, never of
//!   who read it.
//!
//! That terminal status is the modelled failure state, carrying an `errorDetail` that
//! says the plan's steps were not executed ([`not_performed`]): recovering a source
//! server means launching a recovery instance, which this emulator does not do, so an
//! execution here recovers nothing and reporting it as still running — or as completed
//! — would claim work that nothing performed. The control plane around it is real: the
//! execution is minted, stored, reported and read back, and the plan it belongs to can
//! be executed again once this execution has reached that terminal status.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use super::recovery_plans::{iso8601, RecoveryPlanRecord};
use super::ComAmazonawsDrsElasticdisasterrecoveryserviceState;
use crate::ops::types::{
    ErrorDetail, RecoveryPlanExecution, RecoveryPlanExecutionSourceServer,
    ResourceNotFoundException,
};

/// The prefix of every Recovery Plan Execution id. The model declares no id shape for
/// an execution — an execution is addressed by its ARN alone — so this is the service's
/// own spelling, in the same `<prefix>-<17 base-62 characters>` form
/// [`ComAmazonawsDrsElasticdisasterrecoveryserviceState::next_id`] mints every id of
/// this service in.
pub const ID_PREFIX: &str = "exec";

/// What an execution's ARN adds to the ARN of the plan it executes: the execution is a
/// sub-resource of that plan, and the model gives it no ARN template of its own (there
/// is no execution `resource` shape), so its ARN is the plan's ARN followed by this and
/// the execution's id.
pub const ARN_INFIX: &str = "/execution/";

/// How this service names the Recovery Plan Execution resource when it reports one in
/// an error: the `resourceType` of a refusal about an execution.
pub const RESOURCE_TYPE: &str = "Recovery Plan Execution";

/// The status of an execution the service has accepted and not settled yet, from the
/// model's `RecoveryPlanExecutionStatus` (see
/// `crate::ops::types::RECOVERY_PLAN_EXECUTION_STATUS_VALUES`).
pub const STATUS_CREATED: &str = "CREATED";

/// The modelled status of an execution that did not carry out its plan's steps.
pub const STATUS_FAILED: &str = "FAILED";

/// The statuses of the model's `RecoveryPlanExecutionStatus` that an execution never
/// leaves again: it has completed, failed, or been cancelled.
///
/// The ONE place that set is written, so every operation judges "is this execution
/// still running" the same way — and so the statuses an execution CAN still leave
/// (`CREATED`, `IN_PROGRESS`, `CANCELLING`) need not be enumerated beside it.
pub const TERMINAL_STATUSES: &[&str] = &["CANCELLED", "COMPLETED", STATUS_FAILED];

/// Whether `status` is one an execution never leaves (see [`TERMINAL_STATUSES`]).
pub fn is_terminal(status: &str) -> bool {
    TERMINAL_STATUSES.contains(&status)
}

/// How long after it is accepted an execution reaches its terminal status — the
/// transition the start owes it.
///
/// AWS publishes no latency for a Recovery Plan execution, so the span is the
/// emulator's own: it is never zero, so a caller acting straight after the start still
/// sees the execution in the status the start reported, and its state errors.
pub const SETTLES_AFTER: Duration = Duration::from_secs(3);

/// The `code` of the `errorDetail` an execution that did not carry out its plan's steps
/// reports.
pub const NOT_PERFORMED_CODE: &str = "StepExecutionNotPerformed";

/// The whole `errorDetail` of such an execution: what was not done, and why there is no
/// recovery to report.
///
/// Executing a `SERVER` step means launching a recovery instance for each source server
/// the step names, which this emulator does not do — nothing here creates a recovery
/// instance or a job — so an execution recovers nothing, and the modelled failure state
/// with this reason is what it reports instead of a success or an endless run.
pub fn not_performed() -> ErrorDetail {
    ErrorDetail {
        code: NOT_PERFORMED_CODE.to_string(),
        message: "No step of this Recovery Plan was executed: this emulator does not \
                  launch recovery instances, so no source server was recovered."
            .to_string(),
    }
}

/// How many Recovery Plan Executions the store holds before
/// `StartRecoveryPlanExecution` refuses with the modelled
/// `ServiceQuotaExceededException`.
///
/// This is the emulator's OWN bound on the store, not a claim about any account's AWS
/// quota (Service Quotas is not modelled here). It is set far above any workflow an
/// emulator serves, and it is what stops a caller growing the state without end.
pub const QUOTA: usize = 1_000;

/// A stored Recovery Plan Execution: the members a start supplies, the ones the service
/// assigns (`id`, `arn`, `startedAt`), the `clientToken` the start carried, and the
/// instant the status transition that start owes falls due.
#[derive(Debug, Clone)]
pub struct RecoveryPlanExecutionRecord {
    /// The id the store keys this execution by, and the last segment of [`Self::arn`].
    pub id: String,
    pub arn: String,
    /// The ARN of the plan this execution executes — the plan [`Self::arn`] is derived
    /// from, so an execution can always be read back to its plan.
    pub plan_arn: String,
    /// `mode`, one of `crate::ops::types::RECOVERY_PLAN_EXECUTION_MODE_VALUES`.
    pub mode: String,
    /// `startedAt`, as the model's `ISO8601DatetimeString`: the instant of the start
    /// that minted this execution, never changed afterwards.
    pub started_at: String,
    /// An execution always carries a tag set, so a start that named none stores an
    /// empty one: the service reports this member whether or not a client sent it.
    pub tags: HashMap<String, String>,
    /// The non-empty `clientToken` of the start that minted this execution, which is
    /// what makes a repeat of that start report THIS execution instead of beginning a
    /// second one (see [`Self::started_by`]). `None` for a start that named no token.
    pub client_token: Option<String>,
    /// The source servers, each with the recovery snapshot to recover it from, that the
    /// start named — an empty list for a start that named none, which the model
    /// documents as "the latest snapshot is used for each server". Part of what the
    /// start asked for, so it is part of what a repeated `clientToken` is compared
    /// against.
    pub source_servers: Vec<RecoveryPlanExecutionSourceServer>,
    /// When the transition to this execution's terminal status falls due (see
    /// [`SETTLES_AFTER`]). Stored as the instant rather than waited for, so no call
    /// ever sleeps and every reader agrees about the status at a given instant.
    pub settles_at: SystemTime,
}

impl RecoveryPlanExecutionRecord {
    /// The execution's `status` at `now`: [`STATUS_CREATED`] until the clock owes it the
    /// transition the start promised, and from then on the terminal status it settles in
    /// — [`STATUS_FAILED`], because nothing here carries out the plan's steps (see
    /// [`not_performed`]).
    ///
    /// A function of the stored instants and the clock ALONE, so reading an execution
    /// cannot move it and two readers at the same instant cannot disagree.
    pub fn status(&self, now: SystemTime) -> &'static str {
        if now < self.settles_at {
            STATUS_CREATED
        } else {
            STATUS_FAILED
        }
    }

    /// Whether this execution is still running at `now`: a plan takes no second
    /// execution while one of its executions is in a status it can still leave.
    pub fn is_running(&self, now: SystemTime) -> bool {
        !is_terminal(self.status(now))
    }

    /// Whether this execution is the one a start of `plan_arn`, in `mode`, over
    /// `source_servers` and carrying `tags` asked for.
    ///
    /// What makes a repeat of ONE start report the execution it already began: a
    /// `clientToken` identifies a request, so a start repeating a token answers with
    /// that execution only when it is the same request — the same plan, the same mode
    /// and the same servers and tags. A token carried by a start that asks for anything
    /// else is a token reused, and the caller is told so rather than handed an
    /// execution of another plan.
    pub fn started_by(
        &self,
        plan_arn: &str,
        mode: &str,
        source_servers: &[RecoveryPlanExecutionSourceServer],
        tags: &HashMap<String, String>,
    ) -> bool {
        self.plan_arn == plan_arn
            && self.mode == mode
            && self.tags == *tags
            && self.source_servers.len() == source_servers.len()
            && self
                .source_servers
                .iter()
                .zip(source_servers)
                .all(|(held, asked)| {
                    held.source_server_id == asked.source_server_id
                        && held.recovery_snapshot_id == asked.recovery_snapshot_id
                })
    }

    /// The stored execution as the modelled `RecoveryPlanExecution` structure — the
    /// output member of every operation that reports one execution.
    ///
    /// The ONE place a stored execution becomes a wire execution, so a started
    /// execution and an execution read back cannot disagree about any member.
    ///
    /// `completedAt` and `errorDetail` are the members of an execution that has
    /// finished, so they are reported from the instant its terminal status falls due,
    /// and not before: `completedAt` is that instant, and `errorDetail` says what was
    /// not carried out.
    pub fn to_wire(&self, now: SystemTime) -> RecoveryPlanExecution {
        let settled = !self.is_running(now);
        RecoveryPlanExecution {
            recovery_plan_execution_arn: self.arn.clone(),
            recovery_plan_arn: self.plan_arn.clone(),
            mode: self.mode.clone(),
            status: self.status(now).to_string(),
            started_at: self.started_at.clone(),
            // The instant the execution finished is the instant the clock made that
            // transition due, not the instant someone looked, so two reads of a settled
            // execution report the same value.
            completed_at: settled.then(|| iso8601(self.settles_at)),
            error_detail: settled.then(not_performed),
            tags: Some(self.tags.clone()),
        }
    }
}

/// The ARN of a Recovery Plan Execution: the ARN of the plan it executes, then
/// [`ARN_INFIX`], then the execution's id.
pub fn arn(plan_arn: &str, execution_id: &str) -> String {
    format!("{plan_arn}{ARN_INFIX}{execution_id}")
}

/// The execution id an ARN addresses, or `None` for an ARN that addresses no execution
/// of this service.
pub fn id_from_arn(arn: &str) -> Option<&str> {
    let (_, id) = arn.rsplit_once(ARN_INFIX)?;
    (!id.is_empty()).then_some(id)
}

/// The modelled `ResourceNotFoundException` (HTTP 404) for a Recovery Plan Execution
/// this store does not hold.
///
/// The ONE place that refusal is built, so every execution operation reports the same
/// `resourceType`, the same `resourceId` (the ARN the request named, verbatim) and the
/// same message — which names the execution by its id, the identifier of the resource
/// the service could not find, exactly as a plan's refusal names the plan by its id
/// (`crate::state::recovery_plans::not_found`). An ARN carrying no execution id
/// addresses no execution at all, so the value the request supplied is reported
/// instead.
pub fn not_found(execution_arn: &str) -> ResourceNotFoundException {
    let execution_id = id_from_arn(execution_arn).unwrap_or(execution_arn);
    ResourceNotFoundException {
        message: Some(format!("Recovery plan execution '{execution_id}' not found.")),
        code: None,
        resource_id: Some(execution_arn.to_string()),
        resource_type: Some(RESOURCE_TYPE.to_string()),
    }
}

/// The whole message a start is refused with when the plan it names holds no step at
/// all: there is nothing for the execution to do, and the plan it asked for is named by
/// its `recoveryPlanID`.
///
/// Worded in the form this service refuses a Recovery Plan in: the plan's own id in
/// single quotes, then what is wrong with it, then a full stop — the shape
/// `crate::state::recovery_plans::not_found` reports a missing plan with, so a client
/// reading either refusal parses the plan out of the same place.
pub fn no_steps_message(plan_id: &str) -> String {
    format!("Recovery plan '{plan_id}' has no steps.")
}

/// The whole message a start is refused with when the plan it names holds steps that
/// recover nothing: the model documents such a plan's `RecoveryPlanStatus` as `INVALID`
/// — "the plan has no `SERVER` type steps and cannot be executed" — which is the reason
/// reported here, with the plan named by its `recoveryPlanID`.
pub fn no_server_steps_message(plan_id: &str) -> String {
    format!("Recovery plan '{plan_id}' has no SERVER type steps and cannot be executed.")
}

impl RecoveryPlanRecord {
    /// Whether this plan has an execution to start: a Recovery Plan orchestrates the
    /// recovery of source servers, and only a `SERVER` step recovers any, so a plan
    /// holding no step at all — and a plan whose steps are all timed pauses — has
    /// nothing to execute.
    ///
    /// Read off the one `SERVER`-step predicate the plan's own `status` is read from
    /// (`RecoveryPlanRecord::has_server_step`), so the composition the plan reports and
    /// the composition a start accepts are judged by the same scan. A plan a create has
    /// just minted still reports the `ACTIVE` status of a plan nothing is wrong with —
    /// it is not composed yet — and has no execution to start until a step of it
    /// recovers a server.
    pub fn executable(&self) -> bool {
        self.has_server_step()
    }
}

impl ComAmazonawsDrsElasticdisasterrecoveryserviceState {
    /// The stored execution `execution_arn` addresses, or `None` for an ARN this
    /// service holds no execution for.
    ///
    /// The ONE reading every execution operation performs: the id the ARN carries is
    /// what the store is keyed by, and the stored execution's own ARN has to equal the
    /// one the request named in full — so an ARN carrying a stored execution's id under
    /// another partition, Region, account or plan addresses nothing here.
    pub fn recovery_plan_execution(
        &self,
        execution_arn: &str,
    ) -> Option<&RecoveryPlanExecutionRecord> {
        id_from_arn(execution_arn)
            .and_then(|id| self.recovery_plan_executions.get(id))
            .filter(|execution| execution.arn == execution_arn)
    }

    /// The execution the start carrying `client_token` began, if any: a token names ONE
    /// request, so what that request already did is read by the token alone — whether
    /// the repeat asks for the same thing is [`RecoveryPlanExecutionRecord::started_by`].
    pub fn execution_started_with(
        &self,
        client_token: &str,
    ) -> Option<&RecoveryPlanExecutionRecord> {
        self.recovery_plan_executions
            .values()
            .find(|execution| execution.client_token.as_deref() == Some(client_token))
    }

    /// The execution of `plan_arn` that is still running at `now`, if any: a plan
    /// cannot have more than one execution in a non-terminal status at a time, so this
    /// is what a start checks before beginning another. An execution that has reached a
    /// terminal status holds nothing back.
    pub fn running_execution(
        &self,
        plan_arn: &str,
        now: SystemTime,
    ) -> Option<&RecoveryPlanExecutionRecord> {
        self.recovery_plan_executions
            .values()
            .find(|execution| execution.plan_arn == plan_arn && execution.is_running(now))
    }

    /// Begin an execution of the plan `plan_arn` addresses and answer the execution as
    /// it now stands IN the store.
    ///
    /// The id is minted first because the ARN is derived from it, and from the ARN of
    /// the plan being executed. `startedAt` and the instant the owed transition falls
    /// due are both taken from `now`, the instant of the call that started it.
    pub fn start_recovery_plan_execution(
        &mut self,
        plan_arn: &str,
        mode: String,
        tags: HashMap<String, String>,
        client_token: Option<String>,
        source_servers: Vec<RecoveryPlanExecutionSourceServer>,
        now: SystemTime,
    ) -> &RecoveryPlanExecutionRecord {
        let id = self.next_id(ID_PREFIX);
        let record = RecoveryPlanExecutionRecord {
            arn: arn(plan_arn, &id),
            id: id.clone(),
            plan_arn: plan_arn.to_string(),
            mode,
            started_at: iso8601(now),
            tags,
            client_token,
            source_servers,
            // The clock reading plus the span, kept total: an instant so far in the
            // future that the span does not fit is one no host clock produces, and it
            // would mean the transition is already due rather than that the store
            // panics.
            settles_at: now.checked_add(SETTLES_AFTER).unwrap_or(now),
        };
        // The id was just minted, so the entry is always vacant; `or_insert` is how one
        // step both writes the record and hands back the stored one, so what a start
        // reports can only be what was persisted.
        self.recovery_plan_executions.entry(id).or_insert(record)
    }
}
