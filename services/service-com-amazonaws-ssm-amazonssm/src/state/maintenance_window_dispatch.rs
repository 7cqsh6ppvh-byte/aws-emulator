// SPDX-License-Identifier: CC0-1.0

//! What a dispatched maintenance-window task PERFORMS in the service its `TaskArn` names, and
//! the statuses a run of a window announces.
//!
//! "The ARN of the task to run" names work in ANOTHER surface for every task type a window
//! takes — "for RUN_COMMAND and AUTOMATION task types, the value is the SSM document name or
//! ARN … for STEP_FUNCTIONS tasks, the value is the state machine ARN"
//! (`MaintenanceWindowTask$TaskArn`) — so a run of the window that dispatched such a task owes
//! that surface one call, and the invocation reports what it minted for it: "the ID of the
//! action performed in the service that actually handled the task invocation"
//! (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`). WHICH call each type owes,
//! and the document it carries, is [`super::maintenance_window_task_calls`]'s; this module
//! MAKES it and records what it came to.
//!
//! # Who the call is made as
//!
//! The role the task runs as: "the ARN of the IAM service role for Amazon Web Services
//! Systems Manager to assume when running a maintenance window task"
//! (`MaintenanceWindowTask$ServiceRoleArn`), which every registered task holds
//! ([`super::maintenance_window_tasks`]). The call is signed as a SESSION of that role — the
//! workspace's one mint of such a session
//! ([`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::function_sdk_access`]) —
//! so the service that SERVES it judges it against the policies in force on that role, and a
//! role whose policies do not allow the call cannot make it. Nothing about the decision is
//! taken here: a window whose service role carries a policy allowing the action has it
//! performed, and one whose role does not is answered that service's own refusal, which the
//! invocation then reports as its failure.
//!
//! WHERE the call goes is the seam's own answer and never the stored `TaskArn`'s: it is
//! dispatched through the framework's in-process callback into THIS emulator's own router
//! ([`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::aws_api`]), so no
//! socket is opened, no host is resolved and nothing leaves this process — the ARN decides
//! which state machine, document or runbook of this emulator the work is done on and nothing
//! about where the request is sent.
//!
//! # When the call happens
//!
//! The instant the run DISPATCHED the task, which is the instant the task's priority group was
//! dispatched ([`super::maintenance_window_runs`]) — "tasks in a maintenance window are
//! scheduled in priority order" (`MaintenanceWindowTask$Priority`), so a task of a
//! lower-priority group owes nothing while a higher-priority one is still running, and the
//! call is owed from the instant that group was dispatched on, whoever calls next. The walk
//! that materialises a run is pure computation under this store's lock, so a call cannot be
//! made there: the run records the call as OWED on the invocation ([`OwedTaskStart`]) and this
//! module performs it, with no guard held, for whichever request next reports that surface
//! ([`advance_maintenance_window_dispatches`]) — including the very request whose read
//! dispatched it. What ONE request performs is bounded both ways — at most [`MAX_STARTS_PER_CALL`]
//! calls, and only while it has [`STARTS_CALL_CEILING`] left — so a request's cost does not
//! grow with what the Region holds; the rest stay owed for the next one. A call one request
//! TOOK is not taken by another until that request has recorded it or its claim has lapsed
//! ([`START_CLAIM_LEASE`]), so one dispatch performs one piece of work — and a claim nothing was
//! established about, because the call was not made at all, is GIVEN BACK as the dispatch is
//! recorded, so the next request that reports the run makes it rather than the run waiting out a
//! claim no call came of.
//!
//! # The two kinds of call, and which of them a request waits for
//!
//! A dispatch either SUBMITS work or RUNS it ([`StartKind`]), and the called operation says
//! which: `SendCommand`, `StartAutomationExecution` and `StartExecution` answer as soon as the
//! work is admitted and that service goes on doing it, while `Invoke` of a function answers
//! only once the function has returned — "the amount of time (in seconds) that Lambda allows a
//! function to run before stopping it […] the maximum allowed value is 1,800 seconds"
//! (`CreateFunction$Timeout`), so such a call may take as long as that function runs.
//!
//! A submission is made inside the request that took it, because it answers at once. A call
//! that RUNS the work is handed to a task that outlives the request ([`run_the_work`]): a
//! request of this emulator cannot be held open for as long as a function may run, and it is
//! not asked to be — what the caller reads is a dispatch that is still running, which is
//! exactly what it is. The invocation records that the work is in flight
//! ([`super::maintenance_window_runs::DispatchWork`]), which is what keeps it — and the task
//! execution, the run and every priority group queued behind it — reported as running until
//! that service answers, and no other request takes the call while it is. That task always
//! records what the call came to, because the call itself is bounded ([`WORK_CEILING`]), so a
//! dispatch is never left running for work nothing is waiting for.
//!
//! # How long the WORK takes, for either kind of call
//!
//! What the call came to is not what the WORK came to: a submission is answered as soon as the
//! work is admitted, and the work itself goes on afterwards. A dispatch lasts as long as the
//! work it handed over does — which is why the group queued behind it has not been dispatched
//! while that work is still being performed ([`super::maintenance_window_runs`]) — so a
//! SUBMITTED dispatch whose work THIS service runs to completion is read off the record it
//! keeps of that work: the Automation execution an `AUTOMATION` dispatch started and the
//! command a `RUN_COMMAND` dispatch sent, each reached by the id that surface minted
//! ([`ComAmazonawsSsmAmazonssmState::observe_performed_maintenance_window_work`]). Nothing is
//! guessed: a dispatch is reported as running for exactly as long as that record is not
//! terminal, as having ended when that record says the work ended, and as having come to what
//! that record came to ([`work_outcome`]) — a window execution is a wrapper over the work its
//! tasks started, so it is reported as successful only where that work was. A dispatch whose
//! work another component keeps — a state machine execution — is left to the clock, because
//! this service holds no record of it to read.
//!
//! A dispatch a cancel of the run reached never ran at all — "cancels any tasks in the window
//! that haven't already starting running", as `CancelMaintenanceWindowExecution`'s own
//! documentation puts it — so the call it owed is given up rather than made, and what the work
//! of one the cancel caught RUNNING comes to afterwards changes nothing about the run that
//! stopped reporting it.
//!
//! Work this service RUNS TO COMPLETION itself is also DRIVEN from here: an Automation
//! execution's own steps are performed by whoever is waiting for the execution
//! ([`super::automation::actions::advance_automation_actions`]), and for work a window started
//! that is the window — nothing else need ever read it — so every request that reports a run
//! performs what the executions its dispatches started still owe
//! ([`ComAmazonawsSsmAmazonssmState::maintenance_window_automation_work_in_flight`]), bounded
//! the way the calls above are. A `RUN_COMMAND` dispatch's command needs no such driving: Run
//! Command performs its script in each node's guest as the send goes through and the delivery
//! a node whose guest was not up yet is still owed is armed for the instant it comes due at
//! ([`super::command_deliveries`]).
//!
//! The same seam PUBLISHES what the clock carried this Region's runs to
//! ([`super::maintenance_window_events`]): the walk that carries a run forward holds this
//! store's lock and records each status reached as owed, and this is the one place every
//! operation that reports a run drains it from.
//!
//! Nothing here is synthesised. The id an invocation reports is the one the serving service
//! answered, and a call that was not made leaves the invocation reporting the failure it was
//! refused with rather than an id nothing minted.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ::serde_json::Value;
use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    aws_api::{Answer, Refusal},
    function_sdk_access, AwsAccess,
};

use super::automation::actions::aws_api_step;
use super::maintenance_window_executions::EXECUTION_STATUS_PENDING;
use super::maintenance_window_runs::{
    DispatchWork, EXECUTION_STATUS_CANCELLED, EXECUTION_STATUS_CANCELLING,
    EXECUTION_STATUS_FAILED, EXECUTION_STATUS_TIMED_OUT,
};
use super::ComAmazonawsSsmAmazonssmState;

/// The `MaintenanceWindowTaskType` whose dispatch starts a state machine
/// (`crate::ops::types::MAINTENANCE_WINDOW_TASK_TYPE_VALUES`).
pub const TASK_TYPE_STEP_FUNCTIONS: &str = "STEP_FUNCTIONS";

/// The `MaintenanceWindowTaskType` whose dispatch sends a command to the nodes the task
/// targets, from the same modelled enum.
pub const TASK_TYPE_RUN_COMMAND: &str = "RUN_COMMAND";

/// The `MaintenanceWindowTaskType` whose dispatch starts an Automation execution of the
/// runbook the task names, from the same modelled enum.
pub const TASK_TYPE_AUTOMATION: &str = "AUTOMATION";

/// The `MaintenanceWindowTaskType` whose dispatch invokes the function the task names, from
/// the same modelled enum: "for LAMBDA tasks, the value is the function name or ARN"
/// (`MaintenanceWindowTask$TaskArn`).
pub const TASK_TYPE_LAMBDA: &str = "LAMBDA";

/// The service token the seam reaches AWS Step Functions by, which is the name an AWS SDK
/// client of that service is built under.
pub const STEP_FUNCTIONS_SERVICE: &str = "stepfunctions";

/// The same for Systems Manager itself, which is the service a `RUN_COMMAND` and an
/// `AUTOMATION` task's work is performed in: "for RUN_COMMAND and AUTOMATION task types, the
/// value is the SSM document name or ARN" (`MaintenanceWindowTask$TaskArn`), and a document
/// is run by Run Command and Automation — this service's own operations.
pub const SSM_SERVICE: &str = "ssm";

/// The same for AWS Lambda, which is the service a `LAMBDA` task's work is performed in: its
/// `TaskArn` names a function, and a function is run by Lambda.
pub const LAMBDA_SERVICE: &str = "lambda";

/// The operation a dispatched `LAMBDA` task performs: "invokes a Lambda function", as
/// `Invoke`'s own documentation puts it.
pub const INVOKE_OPERATION: &str = "Invoke";

/// The output member an answered `Invoke` names a failure of the FUNCTION in: "if present,
/// indicates that an error occurred during function execution" (`Invoke`'s `FunctionError`),
/// which is a failure of the work rather than of the call that ran it.
pub const FUNCTION_ERROR_MEMBER: &str = "FunctionError";

/// The output member it carries what the function ANSWERED in (`Invoke`'s `Payload`), which
/// for a failed run is what the function reported about the failure.
pub const PAYLOAD_MEMBER: &str = "Payload";

/// The operation a dispatched `STEP_FUNCTIONS` task performs on the state machine it names.
pub const START_EXECUTION_OPERATION: &str = "StartExecution";

/// The operation a dispatched `RUN_COMMAND` task performs: "runs commands on one or more
/// managed nodes", as `SendCommand`'s own documentation puts it.
pub const SEND_COMMAND_OPERATION: &str = "SendCommand";

/// The operation a dispatched `AUTOMATION` task performs: "initiates execution of an
/// Automation runbook", as `StartAutomationExecution`'s own documentation puts it.
pub const START_AUTOMATION_OPERATION: &str = "StartAutomationExecution";

/// Where in a served `StartExecution`'s answer the started execution's ARN is — the id this
/// service then reports as the invocation's `ExecutionId`.
pub const EXECUTION_ARN_PATH: &[&str] = &["executionArn"];

/// Where in a served `SendCommand`'s answer the command's id is: "the request as it was
/// received by Systems Manager" carries it (`SendCommandResult$Command`), and "a unique
/// identifier for this command" is what the invocation then reports as the id of the action
/// performed in the service that handled it.
pub const COMMAND_ID_PATH: &[&str] = &["Command", "CommandId"];

/// Where in a served `StartAutomationExecution`'s answer the execution's id is: "the unique
/// ID of a newly scheduled automation execution"
/// (`StartAutomationExecutionResult$AutomationExecutionId`).
pub const AUTOMATION_EXECUTION_ID_PATH: &[&str] = &["AutomationExecutionId"];

/// The name the session of a window task's service role is opened under.
///
/// CHOSEN by this service, which is what names such a session: the session belongs to the
/// maintenance-window RUNNER rather than to one run, so one session serves every dispatch a
/// role runs, and a refusal of a call it made names what the session was opened for.
const RUNNER_SESSION_NAME: &str = "SSM-MaintenanceWindow";

/// How long ONE in-process call a dispatch SUBMITS work with may take, from the instant this
/// emulator begins it.
///
/// CHOSEN, not an AWS duration: a request of this emulator cannot be held open for as long as
/// a started workflow runs — and it is not asked to be, since `StartExecution` answers as
/// soon as the execution is admitted.
pub const START_CEILING: Duration = Duration::from_secs(10);

/// How long ONE call that RUNS the work itself may take ([`StartKind::Awaited`]).
///
/// The longest such a call can legitimately take, from the serving service's own published
/// bound: "the amount of time (in seconds) that Lambda allows a function to run before
/// stopping it [...] the maximum allowed value is 1,800 seconds" (`CreateFunction$Timeout`),
/// so a function Lambda is still running inside that span is one this emulator is still
/// waiting for rather than one nothing answered. It bounds no REQUEST: a call of this kind is
/// made by a task of its own ([`run_the_work`]).
pub const WORK_CEILING: Duration = Duration::from_secs(1_800);

/// How many owed calls ONE request performs.
///
/// CHOSEN: a request that finds several dispatches owed performs this many and leaves the
/// rest to the next one, so no single request can be made to perform an unbounded number of
/// calls.
pub const MAX_STARTS_PER_CALL: usize = 8;

/// How many executions of the WORK a Region's dispatches handed to this service ONE request
/// drives ([`advance_maintenance_window_dispatches`]).
///
/// CHOSEN, for the reason the bound above is: a request that finds several runs waiting on work
/// of their own drives this many and leaves the rest to the next one, so no single request can
/// be made to run an unbounded number of steps.
pub const MAX_WORK_ADVANCED_PER_CALL: usize = 4;

/// How long ONE request spends performing owed calls before it leaves the rest to the next
/// one.
///
/// CHOSEN: the ceiling on what a REQUEST costs, beside the ceiling on one call's own
/// ([`START_CEILING`]). A further call is STARTED only while the request has this span left.
pub const STARTS_CALL_CEILING: Duration = Duration::from_secs(30);

/// How long a claim on one owed call is held before another request may take it.
///
/// CHOSEN: a request that took a call and never recorded what it came to — one that was
/// dropped mid-flight — must not leave the dispatch owed forever, so the claim lapses and a
/// later request takes it. Generously longer than one call's own ceiling, so a call still in
/// flight is never taken twice.
pub const START_CLAIM_LEASE: Duration = Duration::from_secs(120);

/// How much of a refusal an invocation reports as its `StatusDetails`, from the modelled
/// length of `MaintenanceWindowExecutionStatusDetails` (`length 0..250`).
const MAX_STATUS_DETAILS: usize = 250;

/// WHICH kind of call one dispatch owes, which is what decides who waits for it and where the
/// id the invocation reports comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartKind {
    /// A SUBMISSION: the serving service answers as soon as it has admitted the work and goes
    /// on performing it afterwards, so the answer carries an id for the work it admitted —
    /// "the ID of the action performed in the service that actually handled the task
    /// invocation" (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`) — at the
    /// path of its answer that operation states it at ([`COMMAND_ID_PATH`] and its siblings).
    Submitted(&'static [&'static str]),
    /// A RUN of the work itself: the serving service answers only once the work is over, so
    /// the dispatch takes as long as the work does and the id it reports is the one that
    /// service gave the request it ran it for.
    Awaited,
}

/// The call one dispatched invocation still owes the service its task's `TaskArn` names.
///
/// Held on the invocation the run recorded, so the owed call travels with the record it
/// belongs to and is dropped with it; the whole of what making the call needs is here,
/// because it is copied out from under the store lock and made with no guard held. WHICH call
/// it is comes from the task's type — a state machine to start, a command to send, an
/// Automation execution to start, a function to invoke ([`super::maintenance_window_runs`]
/// builds it) — so this module performs a dispatch of any of them the one way, and a task type
/// whose work nothing in this emulator performs owes no call at all.
#[derive(Debug, Clone)]
pub struct OwedTaskStart {
    /// The service token the call is made to ([`SSM_SERVICE`] and its siblings).
    pub service: &'static str,
    /// The operation it performs there ([`SEND_COMMAND_OPERATION`] and its siblings).
    pub operation: &'static str,
    /// The request document, built from what the task was REGISTERED with.
    pub body: String,
    /// Whether that operation submits the work or RUNS it, and where the id the invocation
    /// reports comes from ([`StartKind`]).
    pub kind: StartKind,
    /// The role the task runs as, whose session the call is signed with.
    pub service_role_arn: String,
    /// When a request TOOK this call, so two requests do not make it twice; `None` for one
    /// nothing has taken.
    pub claimed_at: Option<SystemTime>,
}

/// One owed call a request has TAKEN: which invocation of which run, and everything making it
/// needs.
#[derive(Debug, Clone)]
pub struct ClaimedStart {
    /// The Region the run lives in, which is the Region the call is made in.
    pub region: String,
    /// The run the invocation belongs to.
    pub window_execution_id: String,
    /// The task execution the invocation belongs to.
    pub task_execution_id: String,
    /// The invocation itself, which is what reports what the call came to.
    pub invocation_id: String,
    /// The call to make.
    pub owed: OwedTaskStart,
}

/// What one owed call came to.
#[derive(Debug, Clone)]
pub enum StartOutcome {
    /// The serving service admitted the work — or performed it, for a call that RUNS it — and
    /// this is the id it minted for what it did, where it minted one the invocation can report.
    Started(Option<String>),
    /// It refused the call, or the call reached it and came back a failure: this is the
    /// sentence the invocation reports.
    Refused(String),
    /// Nothing was established about the call — it was not made at all. The dispatch stays
    /// owed, so no outcome is recorded for work nothing performed.
    NotMade,
}

/// Where ONE invocation of a run lives in this store: `(Region, run, task execution,
/// invocation)`, the key its records are held under
/// ([`super::maintenance_window_execution_task_invocations`]).
type InvocationKey = (String, String, String, String);

impl ComAmazonawsSsmAmazonssmState {
    /// Read what the WORK each dispatch of this store SUBMITTED has come to at `now`, off the
    /// record the serving service keeps of it.
    ///
    /// A submission is answered as soon as the work is admitted, so the call having been made
    /// says nothing about the work being over: "tasks in a maintenance window are scheduled in
    /// priority order" (`MaintenanceWindowTask$Priority`) and a group is dispatched once the
    /// group before it has FINISHED, which means the dispatch lasts as long as the work it
    /// handed over does ([`super::maintenance_window_runs::DispatchWork`]). So a dispatch whose
    /// work this service RUNS TO COMPLETION itself — the Automation execution an `AUTOMATION`
    /// dispatch started ([`super::automation`]) and the command a `RUN_COMMAND` dispatch sent
    /// ([`super::commands`]), each reached by the id that surface minted and the invocation
    /// reports — is reported as running for exactly as long as that record is not terminal, and
    /// as having ended at the instant it reports ending at: a command whose script waits a
    /// minute is a dispatch that ran for a minute, and its own delivery timeout
    /// (`SendCommandRequest$TimeoutSeconds`) is enforced on that record by Run Command. A
    /// command no node's agent has taken has run nowhere, so such a dispatch has no record of a
    /// run to wait on either ([`super::commands::CommandRecord::was_taken`]).
    ///
    /// A dispatch that still OWES its call has handed nothing over at all, so nothing has
    /// performed its work and it cannot have finished — however long ago the clock alone would
    /// have ended it. That holds for every task type alike and is where every read of a run
    /// waits on it
    /// ([`super::maintenance_window_execution_task_invocations::MaintenanceWindowExecutionTaskInvocationRecord::work_in_hand`]),
    /// so there is no serving record to read for one here.
    ///
    /// Every other dispatch is left exactly as it stands. One whose call RAN the work reports
    /// the end of it by answering ([`StartKind::Awaited`]), and one whose work another
    /// component keeps — a state machine execution — is left to the clock, because this service
    /// holds no record of it to read. A dispatch this store has already recorded an end for is
    /// left where it stands; how long any dispatch may be reported as running is bounded by the
    /// one ceiling on it ([`WORK_CEILING`]), whatever the serving record says.
    pub fn observe_performed_maintenance_window_work(&mut self, now: SystemTime) {
        let mut observed: Vec<(InvocationKey, DispatchWork, Option<String>)> = Vec::new();
        for (key, record) in &self.maintenance_window_execution_task_invocations {
            // Work this store has already recorded an end for is over: the end is recorded
            // once, so a later pass neither moves it nor asks again.
            if matches!(record.work, DispatchWork::Ended(..)) {
                continue;
            }
            // A dispatch a cancel of its run stopped is one the run no longer reports as its
            // own, so what the work it had started does afterwards changes nothing about it.
            if record.status == EXECUTION_STATUS_CANCELLED
                || record.status == EXECUTION_STATUS_CANCELLING
            {
                continue;
            }
            // A dispatch that has not made its call yet has handed nothing over, so the
            // serving service keeps no record of it to read: what such a dispatch waits on is
            // the call itself, which every read of the run already waits on.
            if record.owed_start.is_some() {
                continue;
            }
            // A dispatch whose work no record of THIS service tracks is left exactly as it
            // was, which [`Self::performed_work`] answers nothing for.
            if record.task_type != TASK_TYPE_AUTOMATION && record.task_type != TASK_TYPE_RUN_COMMAND
            {
                continue;
            }
            // The call has been made. A dispatch that started work is as far along as that work
            // is; one that started none — a call the serving service refused, or a task with
            // nothing to run the work on — is left to the clock.
            let (work, why) = record
                .execution_id
                .as_deref()
                .and_then(|execution_id| {
                    self.performed_work(&record.region, &record.task_type, execution_id, now)
                })
                .unwrap_or_default();
            if work != record.work {
                observed.push((key.clone(), work, why));
            }
        }
        for (key, work, why) in observed {
            if let Some(record) = self
                .maintenance_window_execution_task_invocations
                .get_mut(&key)
            {
                record.work = work;
                // What EXPLAINS the dispatch's own outcome is the sentence the service that
                // performed the work answered, the same way a refused call's is
                // ([`Self::record_maintenance_window_start`]); a record that already states
                // one keeps it.
                if record.status_details.is_none() {
                    record.status_details = why.as_deref().map(bounded_detail);
                }
            }
        }
    }

    /// What the work `execution_id` names has come to, for a dispatch of `task_type` in
    /// `region` — as the work this dispatch waits on and the sentence explaining a non-success
    /// outcome of it — or `None` when this service keeps no record this service runs to
    /// completion under that id.
    ///
    /// The record's own status decides: an Automation execution that has not reached a terminal
    /// `AutomationExecutionStatus` ([`super::automation::is_terminal`]), and a command that has
    /// not reached a terminal `CommandStatus` ([`super::commands::is_terminal_status`]), are
    /// work still being performed; one that has is work that ended at the instant it reports
    /// ending at, carrying what it came to ([`work_outcome`]) — so a dispatch is never reported
    /// as having succeeded over work that failed.
    #[must_use]
    fn performed_work(
        &self,
        region: &str,
        task_type: &str,
        execution_id: &str,
        now: SystemTime,
    ) -> Option<(DispatchWork, Option<String>)> {
        match task_type {
            TASK_TYPE_AUTOMATION => {
                let execution = self.automation_execution(region, execution_id)?;
                Some(if execution.ended() {
                    let outcome = work_outcome(&execution.status);
                    (
                        DispatchWork::Ended(execution.ended_at.unwrap_or(now), outcome),
                        outcome.and(execution.failure_message.clone()),
                    )
                } else {
                    (DispatchWork::Running(execution.started_at), None)
                })
            }
            // The command a `RUN_COMMAND` dispatch sent, which Run Command runs to completion
            // itself: its invocations are the work on the nodes the task targeted, so the
            // dispatch lasts as long as they do ([`super::commands::CommandRecord::ended_at`])
            // and reports what the command came to. A command no node's agent has TAKEN has run
            // nowhere ([`super::commands::CommandRecord::was_taken`]), so there is no run to
            // wait on and the dispatch is left to the clock, like every other whose work this
            // service keeps no record of.
            TASK_TYPE_RUN_COMMAND => {
                let command = self.command(region, execution_id)?;
                if !command.was_taken() {
                    return None;
                }
                Some(match command.ended_at() {
                    Some(ended_at) => {
                        let outcome = work_outcome(&command.status);
                        (
                            DispatchWork::Ended(ended_at, outcome),
                            outcome.map(|_| command.status_details.clone()),
                        )
                    }
                    None => (DispatchWork::Running(command.requested_at), None),
                })
            }
            _ => None,
        }
    }

    /// Give up the call every dispatch of `region` a cancel STOPPED still owed, so nothing
    /// performs work for a task that never ran.
    ///
    /// "Cancels any tasks in the window that haven't already starting running", as
    /// `CancelMaintenanceWindowExecution`'s own documentation puts it: a dispatch the cancel
    /// stopped is one that never started, so the call it owed the service its `TaskArn` names
    /// is dropped rather than made — by the cancel itself, so no later request can find it
    /// owed, and by every claim, so a dispatch an earlier pass stopped is dropped too.
    pub fn give_up_stopped_maintenance_window_starts(&mut self, region: &str) {
        for ((held_region, _, _, _), record) in self
            .maintenance_window_execution_task_invocations
            .iter_mut()
        {
            if held_region != region || record.owed_start.is_none() {
                continue;
            }
            if record.status == EXECUTION_STATUS_CANCELLED
                || record.status == EXECUTION_STATUS_CANCELLING
            {
                record.owed_start = None;
            }
        }
    }

    /// TAKE one owed call of `region` at `now`, or `None` when the Region owes none a request
    /// may take.
    ///
    /// A call is takeable once the run has DISPATCHED the invocation that owes it, which is
    /// what the clock carrying that invocation out of `PENDING` records
    /// ([`super::maintenance_window_runs`]) — because a task performs its work when the run
    /// dispatches it and not before: "tasks in a maintenance window are scheduled in priority
    /// order" (`MaintenanceWindowTask$Priority`), so a task of a lower-priority group is still
    /// WAITING while a higher-priority one runs and nothing has been asked to perform it yet.
    /// What the clock then carries is how far the dispatch has GOT, not when the call is made,
    /// so a dispatch the clock has already carried to an outcome still has its call made — the
    /// run owed it from the instant it dispatched it, whoever calls next. It stays takeable
    /// while no other request holds a claim on it that has not lapsed
    /// ([`START_CLAIM_LEASE`]). A dispatch a cancel of the run reached is not takeable at all:
    /// the call it owed is given up
    /// ([`Self::give_up_stopped_maintenance_window_starts`]), because such a dispatch never
    /// ran.
    pub fn claim_maintenance_window_start(
        &mut self,
        region: &str,
        now: SystemTime,
    ) -> Option<ClaimedStart> {
        // A dispatch a cancel stopped owes nothing: the call it was going to make is given up
        // before anything is taken, so no request can take one.
        self.give_up_stopped_maintenance_window_starts(region);
        for ((held_region, run, task, invocation), record) in
            self.maintenance_window_execution_task_invocations.iter_mut()
        {
            if held_region != region {
                continue;
            }
            // A dispatch the RUN has not reached: a task still queued behind a higher-priority
            // group is one the clock has carried nowhere, and a task nothing has dispatched is
            // a task nothing has been asked to perform. The instant it WAS dispatched at is
            // what the record then holds as its own start.
            if record.status == EXECUTION_STATUS_PENDING || now < record.started_at {
                continue;
            }
            let Some(owed) = record.owed_start.as_mut() else {
                continue;
            };
            let taken = owed.claimed_at.is_some_and(|at| {
                at <= now && now.duration_since(at).unwrap_or_default() < START_CLAIM_LEASE
            });
            if taken {
                continue;
            }
            owed.claimed_at = Some(now);
            return Some(ClaimedStart {
                region: held_region.clone(),
                window_execution_id: run.clone(),
                task_execution_id: task.clone(),
                invocation_id: invocation.clone(),
                owed: owed.clone(),
            });
        }
        None
    }

    /// Record what the call `claimed` came to, on the invocation that owed it.
    ///
    /// A started execution is the id the serving service minted, which is what the invocation
    /// reports from now on; a refused one fails the invocation at `now`, carrying that
    /// service's own sentence, and the levels above it read their status off what they hold
    /// ([`super::maintenance_window_runs`]). A call that was NOT MADE leaves the dispatch owed
    /// and GIVES THE CLAIM BACK — the next request that reports the run makes it, rather than
    /// the dispatch waiting out a claim no call came of ([`START_CLAIM_LEASE`]) — so nothing is
    /// recorded for work nothing performed and nothing waits on a span for it either.
    ///
    /// For a call that RAN the work ([`StartKind::Awaited`]) this is also the instant the work
    /// itself ENDED, which is what carries the dispatch — and the levels above it — out of
    /// running ([`DispatchWork`]); a dispatch a cancel of the run reached in the meantime is
    /// left exactly as the cancel left it, because the run stopped reporting that work as its
    /// own when it was cancelled.
    pub fn record_maintenance_window_start(
        &mut self,
        claimed: &ClaimedStart,
        outcome: StartOutcome,
        now: SystemTime,
    ) {
        let key = (
            claimed.region.clone(),
            claimed.window_execution_id.clone(),
            claimed.task_execution_id.clone(),
            claimed.invocation_id.clone(),
        );
        let Some(record) = self.maintenance_window_execution_task_invocations.get_mut(&key) else {
            return;
        };
        let awaited = claimed.owed.kind == StartKind::Awaited;
        let stopped = record.status == EXECUTION_STATUS_CANCELLED
            || record.status == EXECUTION_STATUS_CANCELLING;
        if awaited && stopped {
            // The cancel stopped reporting this dispatch as the run's, so what the work came
            // to afterwards changes nothing about the record — and the work is no longer in
            // flight as far as the run is concerned.
            record.work = DispatchWork::None;
            record.owed_start = None;
            return;
        }
        match outcome {
            StartOutcome::Started(minted) => {
                if let Some(minted) = minted {
                    record.execution_id = Some(minted);
                }
                record.owed_start = None;
                if awaited {
                    // The call itself RAN the work and answered for it, so the work ended here
                    // without a failure of its own.
                    record.work = DispatchWork::Ended(now, None);
                }
            }
            StartOutcome::Refused(why) => {
                record.status = EXECUTION_STATUS_FAILED.to_string();
                record.status_details = Some(bounded_detail(&why));
                record.ended_at = Some(now);
                record.owed_start = None;
                if awaited {
                    // The refusal is the dispatch's own, already recorded on the record above.
                    record.work = DispatchWork::Ended(now, None);
                }
            }
            StartOutcome::NotMade => {
                if awaited {
                    // Nothing ran, so the dispatch owes its call again rather than reporting a
                    // run nothing performed: the work is not in flight and the call is owed.
                    record.work = DispatchWork::None;
                    record.owed_start = Some(OwedTaskStart {
                        claimed_at: None,
                        ..claimed.owed.clone()
                    });
                } else if let Some(owed) = record.owed_start.as_mut() {
                    // A SUBMITTED call nothing established anything about leaves the claim with
                    // nothing to record, so the claim is GIVEN BACK here: the dispatch is
                    // takeable by the next request that reports the run rather than waiting out
                    // the span a claim is held for ([`START_CLAIM_LEASE`]), which is longer than
                    // a caller waiting for the run would wait. A dispatch a cancel gave the call
                    // up owes none and is left exactly as the cancel left it.
                    owed.claimed_at = None;
                }
            }
        }
    }

    /// Hand the call `claimed` over to a task of its own, recording on the invocation that the
    /// work is now IN FLIGHT at the serving service.
    ///
    /// Only a call that RUNS the work is handed over ([`StartKind::Awaited`]): what it answers
    /// is the end of the work rather than its admission, so the request that took it cannot
    /// wait for it. The call stops being OWED at this instant — nothing else takes it while it
    /// is in flight — and the dispatch is reported as running until the task that holds it
    /// records what the work came to ([`Self::record_maintenance_window_start`]). `now` is the
    /// instant it was handed over, which is what bounds how long it can be reported as running
    /// ([`super::maintenance_window_runs`]).
    pub fn hand_over_maintenance_window_work(&mut self, claimed: &ClaimedStart, now: SystemTime) {
        let key = (
            claimed.region.clone(),
            claimed.window_execution_id.clone(),
            claimed.task_execution_id.clone(),
            claimed.invocation_id.clone(),
        );
        let Some(record) = self.maintenance_window_execution_task_invocations.get_mut(&key) else {
            return;
        };
        record.work = DispatchWork::Running(now);
        record.owed_start = None;
    }

    /// The work of `region`'s maintenance-window dispatches that THIS service is still
    /// performing and still owes a run: the Automation executions its `AUTOMATION` dispatches
    /// started, by the id Automation minted for each of them.
    ///
    /// A dispatch lasts as long as the work it handed over does, so the run — and every
    /// priority group queued behind it — is waiting on exactly these executions
    /// ([`Self::observe_performed_maintenance_window_work`]). An execution's own steps are run
    /// by whoever is WAITING for it ([`super::automation::actions::advance_automation_actions`]),
    /// which for work a window started is the window: nothing else need ever read it, so
    /// without this a run would wait on an execution no caller is driving.
    ///
    /// Work already over is left out, and so is a dispatch a cancel of its run stopped: the run
    /// stopped reporting that work as its own, so nothing goes on performing it.
    #[must_use]
    pub fn maintenance_window_automation_work_in_flight(&self, region: &str) -> Vec<String> {
        let mut in_flight: Vec<String> = Vec::new();
        for record in self.maintenance_window_execution_task_invocations.values() {
            if record.region != region || record.task_type != TASK_TYPE_AUTOMATION {
                continue;
            }
            if matches!(record.work, DispatchWork::Ended(..)) {
                continue;
            }
            if record.status == EXECUTION_STATUS_CANCELLED
                || record.status == EXECUTION_STATUS_CANCELLING
            {
                continue;
            }
            let Some(execution_id) = record.execution_id.as_deref() else {
                continue;
            };
            if self
                .automation_execution(region, execution_id)
                .is_none_or(super::automation::AutomationExecutionRecord::ended)
            {
                continue;
            }
            if !in_flight.iter().any(|held| held == execution_id) {
                in_flight.push(execution_id.to_string());
            }
        }
        in_flight
    }
}

/// A refusal as an invocation's `StatusDetails`: the sentence the serving service answered,
/// held to the modelled length of that member.
fn bounded_detail(why: &str) -> String {
    why.chars().take(MAX_STATUS_DETAILS).collect()
}

/// The `MaintenanceWindowExecutionStatus` a dispatch reports for work whose own record ended
/// at the status `status`, or `None` for work that ended without a failure of its own — where
/// the dispatch's own progression stands.
///
/// A window execution is a wrapper over the work its tasks started, so the outcome travels up
/// from that work's own record: a run is "SUCCESS" only where every one of them completed, and
/// reports the failure, the timeout or the cancellation of one that did not
/// ([`super::maintenance_window_runs::rolled_up_status`]). The three failures are spelled the
/// same way by the enums of the work a window's tasks start — an `AutomationExecutionStatus`
/// ([`super::automation::TERMINAL_STATUSES`]) and a `CommandStatus`
/// ([`super::commands::TERMINAL_INVOCATION_STATUSES`]) — so one reading serves both. Every
/// other terminal value is an end without a failure: `Success`, and the `Exited` of an
/// execution a step ended early as the runbook instructed.
#[must_use]
fn work_outcome(status: &str) -> Option<&'static str> {
    match status {
        super::automation::STATUS_FAILED => Some(EXECUTION_STATUS_FAILED),
        super::automation::STATUS_TIMED_OUT => Some(EXECUTION_STATUS_TIMED_OUT),
        super::automation::STATUS_CANCELLED => Some(EXECUTION_STATUS_CANCELLED),
        _ => None,
    }
}

/// Perform what `region`'s maintenance-window dispatches are owed at this instant — each task
/// the clock has dispatched making the call its type owes the service its `TaskArn` names,
/// bounded by [`MAX_STARTS_PER_CALL`] and [`STARTS_CALL_CEILING`] — and publish the statuses
/// the clock has carried this Region's runs to.
///
/// Called by every operation that reports a run of a maintenance window, BEFORE it reads the
/// store, with no guard held — the lock is taken to claim a call and again to record what it
/// came to, and never across the call itself.
///
/// A call that RUNS the work rather than submitting it is handed to a task of its own
/// ([`run_the_work`]) and this request goes on: what such a call answers is the END of the
/// work, which no request can be held open for.
pub async fn advance_maintenance_window_dispatches<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    let began = Instant::now();
    for _ in 0..MAX_STARTS_PER_CALL {
        if began.elapsed() >= STARTS_CALL_CEILING {
            break;
        }
        let claimed = {
            let now = SystemTime::now();
            let mut store = state.lock();
            // Everything the clock already owed at `now` is materialised first, because what
            // the run has dispatched is what decides whether a call is owed at all.
            store.materialize_due(now);
            store.claim_maintenance_window_start(region, now)
        };
        let Some(claimed) = claimed else {
            break;
        };
        // The seam the call travels on is built from THIS request's context, because that is
        // what carries the in-process callback and the session of the role the task runs as —
        // and it outlives the request, so a call handed over below is made exactly where a
        // call made here would have been.
        let access = function_sdk_access(
            &**engine,
            ctx,
            region,
            &claimed.owed.service_role_arn,
            RUNNER_SESSION_NAME,
        );
        let Some(access) = access else {
            // There is no seam at all, so nothing was established about the dispatch: it stays
            // owed rather than reporting work nothing performed.
            continue;
        };
        if claimed.owed.kind == StartKind::Awaited {
            {
                let mut store = state.lock();
                store.hand_over_maintenance_window_work(&claimed, SystemTime::now());
            }
            run_the_work(Arc::clone(engine), access, region.to_string(), claimed);
            continue;
        }
        let outcome = perform_start(&access, region, &claimed, START_CEILING).await;
        // What this request did to the run, as the one record of a dispatch having been
        // performed: the ids and the call made, all of them this store's own, and nothing of
        // the input or the answer.
        ::tracing::debug!(
            region = %claimed.region,
            window_execution = %claimed.window_execution_id,
            invocation = %claimed.invocation_id,
            operation = %claimed.owed.operation,
            outcome = outcome_reported(&outcome),
            "a maintenance window task's dispatch was performed"
        );
        let now = SystemTime::now();
        let established_nothing = matches!(outcome, StartOutcome::NotMade);
        state
            .lock()
            .record_maintenance_window_start(&claimed, outcome, now);
        if established_nothing {
            // The call was attempted and nothing was established about it, so it is owed again
            // from this instant, with the claim given back
            // ([`ComAmazonawsSsmAmazonssmState::record_maintenance_window_start`]). It is left
            // to the next request that reports the run rather than made again inside this one,
            // so what ONE request spends on a dispatch nothing came of stays bounded by one
            // call's own ceiling ([`START_CEILING`]).
            break;
        }
    }
    // The WORK the dispatches above handed to this service is run by whoever is waiting for
    // it, and for work a window started that is the window: the Automation executions its
    // `AUTOMATION` tasks started are driven here, before this request reports the run, so a run
    // waiting on one of them is carried along by the same calls that report it rather than
    // waiting for a caller that reads the automation surface instead
    // ([`ComAmazonawsSsmAmazonssmState::maintenance_window_automation_work_in_flight`]).
    // Bounded like the calls above: at most [`MAX_WORK_ADVANCED_PER_CALL`] executions, and
    // only while this request has [`STARTS_CALL_CEILING`] left.
    let in_flight = {
        let store = state.lock();
        store.maintenance_window_automation_work_in_flight(region)
    };
    for execution_id in in_flight.iter().take(MAX_WORK_ADVANCED_PER_CALL) {
        if began.elapsed() >= STARTS_CALL_CEILING {
            break;
        }
        super::automation::actions::advance_automation_actions(
            &**engine,
            ctx,
            region,
            Some(execution_id),
        )
        .await;
    }
    // The statuses the clock carried this Region's runs to while the calls above were made are
    // owed to EventBridge ([`super::maintenance_window_events`]), published here with no guard
    // of this store held: every operation that reports a run comes through this seam, so one
    // place drains what the walk recorded.
    let owed = {
        let mut store = state.lock();
        store.materialize_due(SystemTime::now());
        store.take_owed_window_events(region)
    };
    super::maintenance_window_events::publish(ctx.callback(), region, &owed).await;
}

/// How a dispatch's outcome is reported in this service's own record of having performed it.
#[must_use]
fn outcome_reported(outcome: &StartOutcome) -> &'static str {
    match outcome {
        StartOutcome::Started(_) => "started",
        StartOutcome::Refused(_) => "refused",
        StartOutcome::NotMade => "stays owed",
    }
}

/// Make the call `claimed` owes in a task that OUTLIVES the request that took it, and record
/// what the work came to when it is over.
///
/// Returns at once: the call runs the work itself, so it answers only once that work has
/// finished — a function Lambda is still running, say — and the request that took it has to
/// answer while the work is still going. The invocation is already recorded as holding work in
/// flight ([`ComAmazonawsSsmAmazonssmState::hand_over_maintenance_window_work`]), which is
/// what a read of the run reports until this records the end.
fn run_the_work<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    access: AwsAccess,
    region: String,
    claimed: ClaimedStart,
) {
    ::tokio::spawn(async move {
        let outcome = perform_start(&access, &region, &claimed, WORK_CEILING).await;
        ::tracing::debug!(
            region = %claimed.region,
            window_execution = %claimed.window_execution_id,
            invocation = %claimed.invocation_id,
            operation = %claimed.owed.operation,
            outcome = outcome_reported(&outcome),
            "a maintenance window task's work was performed"
        );
        let Some(state) = super::service_state(&*engine) else {
            return;
        };
        let now = SystemTime::now();
        state
            .lock()
            .record_maintenance_window_start(&claimed, outcome, now);
    });
}

/// Make the call `claimed` owes through `access` — the seam of the role the task runs as —
/// inside `within`, and answer what it came to.
async fn perform_start(
    access: &AwsAccess,
    region: &str,
    claimed: &ClaimedStart,
    within: Duration,
) -> StartOutcome {
    let owed = &claimed.owed;
    match access
        .call_within(owed.service, owed.operation, region, &owed.body, within)
        .await
    {
        Ok(answer) if (200..300).contains(&answer.status) => match owed.kind {
            StartKind::Submitted(id_path) => started(owed.operation, id_path, &answer.body),
            StartKind::Awaited => ran(owed.operation, &answer),
        },
        // What the serving service answered, worded by this crate's ONE rendering of a relayed
        // refusal ([`aws_api_step::client_error`]): its own code and its own message.
        Ok(answer) => StartOutcome::Refused(aws_api_step::client_error(owed.operation, &answer)),
        // A call that RAN the work and never answered inside the span it was given: the work
        // WAS handed over, so making the call again would run it twice — what the dispatch
        // reports is that the service never answered for it, in this crate's one wording of a
        // call that did not finish in time.
        Err(Refusal::TimedOut) if owed.kind == StartKind::Awaited => StartOutcome::Refused(
            format!(
                "{} did not answer: {}",
                owed.operation,
                aws_api_step::not_made(&Refusal::TimedOut, within)
            ),
        ),
        // A call that could not be made at all establishes nothing about the dispatch, so it
        // stays owed rather than failing the invocation for a call nothing served.
        Err(Refusal::TimedOut | Refusal::NotMade(_)) => StartOutcome::NotMade,
        // The seam itself could not carry the call — it reaches no such service or operation,
        // or the documents are outside what one call may carry — which is a statement about
        // this dispatch rather than a transient one, so the invocation reports it, in the same
        // crate's one wording of a call that was not made.
        Err(refused) => StartOutcome::Refused(format!(
            "{} could not be called: {}",
            owed.operation,
            aws_api_step::not_made(&refused, within)
        )),
    }
}

/// What a call that RAN the work came to, read off the answer of the service that ran it.
///
/// Such an answer reports a failure of the work ITSELF beside the status of the call — a
/// function that raised rather than returned is reported as "FunctionError […] the error type"
/// (`Invoke`'s output member, which every answer of a run that failed carries) — and that is
/// the dispatch's own failure, carrying what the work reported as its detail. Everything else
/// is work that ran to the end, and the id it reports is the one the serving service gave the
/// request it ran: "the ID of the action performed in the service that actually handled the
/// task invocation" (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`).
fn ran(operation: &str, answer: &Answer) -> StartOutcome {
    let document: Value = ::serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    let failed = document
        .get(FUNCTION_ERROR_MEMBER)
        .and_then(Value::as_str)
        .filter(|reported| !reported.is_empty());
    if let Some(failed) = failed {
        // What the work itself reported, which is the payload a failed run answers with, after
        // the class of failure the service named: the invocation explains its failure with
        // what the service that performed the work said about it and nothing invented here.
        let reported = document
            .get(PAYLOAD_MEMBER)
            .and_then(Value::as_str)
            .unwrap_or_default();
        return StartOutcome::Refused(format!("{operation} reported {failed}: {reported}"));
    }
    StartOutcome::Started(answer.request_id.clone())
}

/// The id a served call minted for the work it admitted, read at `id_path` of the document it
/// answered.
///
/// An answer carrying no id there is not work this service can report the id of, so the
/// dispatch reports that rather than an id nothing minted.
fn started(operation: &str, id_path: &[&str], body: &str) -> StartOutcome {
    let document: Value = ::serde_json::from_str(body).unwrap_or(Value::Null);
    let mut at = &document;
    for member in id_path {
        at = match at.get(*member) {
            Some(held) => held,
            None => &Value::Null,
        };
    }
    match at.as_str() {
        Some(id) => StartOutcome::Started(Some(id.to_string())),
        None => StartOutcome::Refused(format!("{operation} answered no {}", id_path.join("."))),
    }
}

#[cfg(test)]
mod tests {
    //! The rules this module owns, over a SET of inputs rather than one dispatch. What the
    //! whole surface answers — a window's `STEP_FUNCTIONS` task really starting its state
    //! machine, its `RUN_COMMAND` and `AUTOMATION` tasks really sending the command and
    //! starting the runbook, and its `LAMBDA` task really running the function — is driven
    //! through real requests in
    //! `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`,
    //! `core/router/tests/all/ssm_maintenance_window_lambda_task_runs_the_function.rs` and
    //! `tests/all/maintenance_window_task_execution_ids.rs`.

    use super::*;
    use crate::state::maintenance_window_execution_task_invocations::MaintenanceWindowExecutionTaskInvocationRecord;
    use crate::state::maintenance_window_executions::MaintenanceWindowExecutionRecord;
    use crate::state::maintenance_window_runs::{EXECUTION_STATUS_IN_PROGRESS, RUN_STEP};

    /// The region every record below lives in.
    const REGION: &str = "us-west-2";

    /// The run every record below belongs to.
    const RUN: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    /// A clock reading `seconds` after the epoch.
    fn epoch(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// A store holding one run opened at [`epoch(1_000)`](epoch) with one invocation owing a
    /// start — dispatched one span later, the way a run's own progression places it.
    fn owing_store(status: &str) -> ComAmazonawsSsmAmazonssmState {
        let mut store = ComAmazonawsSsmAmazonssmState::default();
        store.insert_maintenance_window_execution(MaintenanceWindowExecutionRecord {
            window_execution_id: RUN.to_string(),
            window_id: "mw-0123456789abcdef0".to_string(),
            region: REGION.to_string(),
            started_at: epoch(1_000),
            ended_at: None,
            status: EXECUTION_STATUS_PENDING.to_string(),
            status_details: None,
            task_execution_ids: vec!["11111111-2222-3333-4444-555555555555".to_string()],
            cancelled_at: None,
            // The run was opened for the occurrence it started at.
            occurrence: epoch(1_000),
        });
        store.insert_maintenance_window_execution_task_invocation(owing(status));
        store
    }

    /// One invocation owing a start, dispatched one span after the run opened.
    fn owing(status: &str) -> MaintenanceWindowExecutionTaskInvocationRecord {
        MaintenanceWindowExecutionTaskInvocationRecord {
            region: REGION.to_string(),
            window_execution_id: RUN.to_string(),
            task_execution_id: "11111111-2222-3333-4444-555555555555".to_string(),
            invocation_id: "66666666-7777-8888-9999-aaaaaaaaaaaa".to_string(),
            execution_id: None,
            task_type: TASK_TYPE_STEP_FUNCTIONS.to_string(),
            parameters: None,
            status: status.to_string(),
            status_details: None,
            started_at: epoch(1_000) + RUN_STEP,
            ended_at: None,
            owner_information: None,
            window_target_id: None,
            owed_start: Some(OwedTaskStart {
                service: STEP_FUNCTIONS_SERVICE,
                operation: START_EXECUTION_OPERATION,
                body: r#"{"stateMachineArn":"arn:aws:states:us-west-2:123456789012:stateMachine:ssm-probe","input":"{}"}"#
                    .to_string(),
                kind: StartKind::Submitted(EXECUTION_ARN_PATH),
                service_role_arn: "arn:aws:iam::123456789012:role/window".to_string(),
                claimed_at: None,
            }),
            work: DispatchWork::None,
        }
    }

    /// When the run of [`owing_store`] DISPATCHED its invocation, which is the earliest instant
    /// the call that dispatch owes may be taken at.
    fn dispatched_at() -> SystemTime {
        epoch(1_000) + RUN_STEP
    }

    /// RULE: a call is taken once the RUN has dispatched the invocation that owes it — which is
    /// what carries that invocation out of `PENDING`, so never while it is still queued however
    /// long the run it belongs to has been open — is not taken twice while a claim on it
    /// stands, and is given up for a dispatch a cancel reached. The rows differ along the
    /// instant the claim is attempted at and the status the invocation stands at.
    #[test]
    fn an_owed_call_is_taken_once_its_dispatch_instant_has_come() {
        // (case, the invocation's status, when the claim is attempted, taken)
        let rows: [(&str, &str, SystemTime, bool); 7] = [
            (
                "before the run opened",
                EXECUTION_STATUS_PENDING,
                epoch(999),
                false,
            ),
            (
                "the instant it opened, before the invocation's own dispatch instant",
                EXECUTION_STATUS_PENDING,
                epoch(1_000),
                false,
            ),
            (
                "a step into the run, one second before the dispatch instant",
                EXECUTION_STATUS_PENDING,
                dispatched_at() - Duration::from_secs(1),
                false,
            ),
            (
                "a dispatch the run has not reached, long after the run opened",
                EXECUTION_STATUS_PENDING,
                epoch(100_000),
                false,
            ),
            (
                "the instant the invocation was dispatched",
                EXECUTION_STATUS_IN_PROGRESS,
                dispatched_at(),
                true,
            ),
            ("long after it", "SUCCESS", epoch(100_000), true),
            (
                "a dispatch a cancel stopped",
                EXECUTION_STATUS_CANCELLED,
                epoch(100_000),
                false,
            ),
        ];

        for (case, status, at, taken) in rows {
            let mut store = owing_store(status);
            let claimed = store.claim_maintenance_window_start(REGION, at);
            assert_eq!(
                claimed.is_some(),
                taken,
                "case {case:?}: expected taken={taken}, got {claimed:?}"
            );
            // A second request finds nothing to take: the call is claimed, not yet dispatched,
            // or given up.
            let again = store.claim_maintenance_window_start("us-west-2", at);
            assert!(
                again.is_none(),
                "case {case:?}: expected the call not to be taken twice, got {again:?}"
            );
        }
    }

    /// RULE: a dispatch a cancel of its run STOPPED owes no call at all — the one it was going
    /// to make is given up, so nothing performs work for a task that never ran — while a
    /// dispatch the cancel did not stop keeps owing its own. The rows differ along the status
    /// the invocation stands at, which is what a cancel leaves a dispatch at.
    #[test]
    fn a_stopped_dispatch_gives_up_the_call_it_owed() {
        // (case, the invocation's status, the call still owed afterwards)
        let rows: [(&str, &str, bool); 4] = [
            ("a dispatch a cancel stopped", EXECUTION_STATUS_CANCELLED, false),
            (
                "a dispatch a cancel is stopping",
                EXECUTION_STATUS_CANCELLING,
                false,
            ),
            (
                "a dispatch still waiting to run",
                EXECUTION_STATUS_PENDING,
                true,
            ),
            ("a dispatch that finished", "SUCCESS", true),
        ];

        for (case, status, owed) in rows {
            let mut store = owing_store(status);
            store.give_up_stopped_maintenance_window_starts(REGION);
            let held = store
                .maintenance_window_execution_task_invocation(
                    REGION,
                    RUN,
                    "11111111-2222-3333-4444-555555555555",
                    "66666666-7777-8888-9999-aaaaaaaaaaaa",
                )
                .expect("the invocation is still held");
            assert_eq!(
                held.owed_start.is_some(),
                owed,
                "case {case:?}: expected still owed={owed}, got {:?}",
                held.owed_start
            );
        }
    }

    /// RULE: a claim that has LAPSED is taken again, so a request that never recorded what it
    /// came to does not leave the dispatch owed forever. The rows differ along how long after
    /// the first claim the second is attempted.
    #[test]
    fn a_lapsed_claim_is_taken_again() {
        // (case, how long after the first claim, taken again)
        let rows: [(&str, Duration, bool); 3] = [
            ("the same instant", Duration::ZERO, false),
            ("inside the lease", START_CLAIM_LEASE - Duration::from_secs(1), false),
            ("past the lease", START_CLAIM_LEASE, true),
        ];

        for (case, elapsed, again) in rows {
            let mut store = owing_store(EXECUTION_STATUS_IN_PROGRESS);
            let first = dispatched_at();
            assert!(
                store
                    .claim_maintenance_window_start(REGION, first)
                    .is_some(),
                "case {case:?}: the first claim must be taken"
            );
            let retaken = store.claim_maintenance_window_start(REGION, first + elapsed);
            assert_eq!(
                retaken.is_some(),
                again,
                "case {case:?}: expected taken again={again}, got {retaken:?}"
            );
        }
    }

    /// RULE: what the call came to is what the invocation reports — the id the serving service
    /// minted, or the failure it was refused with — and a call that was not made leaves the
    /// dispatch owed. The rows are the three outcomes.
    #[test]
    fn the_invocation_reports_what_the_call_came_to() {
        // (case, the outcome, the id reported, the status reported, still owed)
        let rows: [(&str, StartOutcome, Option<&str>, &str, bool); 3] = [
            (
                "a started execution",
                StartOutcome::Started(Some(
                    "arn:aws:states:us-west-2:123456789012:execution:m:r".to_string(),
                )),
                Some("arn:aws:states:us-west-2:123456789012:execution:m:r"),
                EXECUTION_STATUS_IN_PROGRESS,
                false,
            ),
            (
                "a refused start",
                StartOutcome::Refused("An error occurred (AccessDeniedException)".to_string()),
                None,
                EXECUTION_STATUS_FAILED,
                false,
            ),
            (
                "a call nothing made",
                StartOutcome::NotMade,
                None,
                EXECUTION_STATUS_IN_PROGRESS,
                true,
            ),
        ];

        for (case, outcome, execution_id, status, owed) in rows {
            let mut store = owing_store(EXECUTION_STATUS_IN_PROGRESS);
            let claimed = store
                .claim_maintenance_window_start(REGION, dispatched_at())
                .expect("the owed call is taken");
            store.record_maintenance_window_start(&claimed, outcome, dispatched_at() + RUN_STEP);
            let held = store
                .maintenance_window_execution_task_invocation(
                    &claimed.region,
                    &claimed.window_execution_id,
                    &claimed.task_execution_id,
                    &claimed.invocation_id,
                )
                .expect("the invocation is still held");
            assert_eq!(
                held.execution_id.as_deref(),
                execution_id,
                "case {case:?}: expected the id the call minted, got {held:?}"
            );
            assert_eq!(
                held.status, status,
                "case {case:?}: expected the status {status}, got {}",
                held.status
            );
            assert_eq!(
                held.owed_start.is_some(),
                owed,
                "case {case:?}: expected still owed={owed}, got {:?}",
                held.owed_start
            );
        }
    }

    /// RULE: a refusal the invocation reports is held to the modelled length of its
    /// `StatusDetails`. The rows differ along how long the sentence is.
    #[test]
    fn a_reported_refusal_fits_the_modelled_detail() {
        // (case, how many characters the sentence carries)
        let rows: [(&str, usize); 3] = [
            ("a short sentence", 10),
            ("exactly the bound", MAX_STATUS_DETAILS),
            ("past the bound", MAX_STATUS_DETAILS * 3),
        ];

        for (case, length) in rows {
            let sentence: String = "x".repeat(length);
            let detail = bounded_detail(&sentence);
            assert!(
                detail.chars().count() <= MAX_STATUS_DETAILS,
                "case {case:?}: expected at most {MAX_STATUS_DETAILS} characters, got {}",
                detail.chars().count()
            );
            assert!(
                sentence.starts_with(&detail),
                "case {case:?}: expected the sentence's own opening, got {detail:?}"
            );
        }
    }

    /// One row of [`the_reported_id_is_the_one_the_answer_carried`]: the case, the operation
    /// called, where its answer carries the id, the body it answered and the id reported.
    type AnsweredIdRow = (
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static str,
        Option<&'static str>,
    );

    /// RULE: the id an invocation reports is the one the ANSWER carried, at the place in that
    /// answer the called operation states it, and an answer carrying none reports no id at all.
    /// The rows differ along the operation called, where its answer carries the id and what the
    /// answer holds.
    #[test]
    fn the_reported_id_is_the_one_the_answer_carried() {
        // (case, the operation, where its answer carries the id, the body answered, the id
        //  reported)
        let rows: [AnsweredIdRow; 7] = [
            (
                "an admitted execution",
                START_EXECUTION_OPERATION,
                EXECUTION_ARN_PATH,
                r#"{"executionArn":"arn:aws:states:us-west-2:123456789012:execution:m:r",
                   "startDate":1.0}"#,
                Some("arn:aws:states:us-west-2:123456789012:execution:m:r"),
            ),
            (
                "another execution of another machine",
                START_EXECUTION_OPERATION,
                EXECUTION_ARN_PATH,
                r#"{"executionArn":"arn:aws:states:eu-central-1:123456789012:execution:n:s"}"#,
                Some("arn:aws:states:eu-central-1:123456789012:execution:n:s"),
            ),
            (
                "a command, whose id the answer nests",
                SEND_COMMAND_OPERATION,
                COMMAND_ID_PATH,
                r#"{"Command":{"CommandId":"11111111-2222-3333-4444-555555555555",
                   "Status":"Pending"}}"#,
                Some("11111111-2222-3333-4444-555555555555"),
            ),
            (
                "a command whose answer nests no id",
                SEND_COMMAND_OPERATION,
                COMMAND_ID_PATH,
                r#"{"Command":{"Status":"Pending"}}"#,
                None,
            ),
            (
                "an automation execution",
                START_AUTOMATION_OPERATION,
                AUTOMATION_EXECUTION_ID_PATH,
                r#"{"AutomationExecutionId":"66666666-7777-8888-9999-aaaaaaaaaaaa"}"#,
                Some("66666666-7777-8888-9999-aaaaaaaaaaaa"),
            ),
            (
                "a document naming no execution",
                START_EXECUTION_OPERATION,
                EXECUTION_ARN_PATH,
                "{}",
                None,
            ),
            (
                "an answer that is no document",
                START_EXECUTION_OPERATION,
                EXECUTION_ARN_PATH,
                "",
                None,
            ),
        ];

        for (case, operation, id_path, body, reported) in rows {
            let outcome = started(operation, id_path, body);
            let id = match &outcome {
                StartOutcome::Started(minted) => minted.as_deref(),
                _ => None,
            };
            assert_eq!(
                id, reported,
                "case {case:?}: expected the id the answer carried, got {outcome:?}"
            );
        }
    }

    /// One row of [`a_call_that_ran_the_work_reports_what_the_work_came_to`]: the case, the
    /// answer's body, the id the serving service gave the request, whether the dispatch
    /// failed, and the id it reports.
    type RanWorkRow = (
        &'static str,
        &'static str,
        Option<&'static str>,
        bool,
        Option<&'static str>,
    );

    /// RULE: a call that RAN the work reports the failure the serving service named for the
    /// work itself, and otherwise reports the id that service gave the request it ran it for.
    /// The rows differ along whether the answer names a failure of the work, what it answered
    /// and whether the service gave the request an id at all.
    #[test]
    fn a_call_that_ran_the_work_reports_what_the_work_came_to() {
        // (case, the answer's body, the request id, failed, the id reported)
        let rows: [RanWorkRow; 5] = [
            (
                "a function that returned",
                r#"{"StatusCode":200,"Payload":"{\"ok\":true}"}"#,
                Some("11111111-2222-3333-4444-555555555555"),
                false,
                Some("11111111-2222-3333-4444-555555555555"),
            ),
            (
                "a function that returned, the service naming no request id",
                r#"{"StatusCode":200,"Payload":"{}"}"#,
                None,
                false,
                None,
            ),
            (
                "a function that raised",
                r#"{"StatusCode":200,"FunctionError":"Unhandled","Payload":"{\"errorMessage\":\"boom\"}"}"#,
                Some("11111111-2222-3333-4444-555555555555"),
                true,
                None,
            ),
            (
                "an answer naming an empty failure, which names none",
                r#"{"StatusCode":200,"FunctionError":"","Payload":"{}"}"#,
                Some("66666666-7777-8888-9999-aaaaaaaaaaaa"),
                false,
                Some("66666666-7777-8888-9999-aaaaaaaaaaaa"),
            ),
            (
                "an answer that is no document",
                "",
                Some("66666666-7777-8888-9999-aaaaaaaaaaaa"),
                false,
                Some("66666666-7777-8888-9999-aaaaaaaaaaaa"),
            ),
        ];

        for (case, body, request_id, failed, reported) in rows {
            let answer = Answer {
                status: 200,
                body: body.to_string(),
                error_type: None,
                query_error_code: None,
                request_id: request_id.map(str::to_string),
                error_members: ::std::collections::BTreeMap::new(),
                streams: Vec::new(),
                blobs: Vec::new(),
                instants: Vec::new(),
                payload_blobs: Vec::new(),
            };
            let outcome = ran(INVOKE_OPERATION, &answer);
            assert_eq!(
                matches!(outcome, StartOutcome::Refused(_)),
                failed,
                "case {case:?}: expected failed={failed}, got {outcome:?}"
            );
            let id = match &outcome {
                StartOutcome::Started(minted) => minted.as_deref(),
                _ => None,
            };
            assert_eq!(
                id, reported,
                "case {case:?}: expected the id the serving service gave the run, got \
                 {outcome:?}"
            );
        }
    }

    /// RULE: a dispatch reports what the WORK it started came to, so every terminal
    /// `AutomationExecutionStatus` an execution may rest at names the
    /// `MaintenanceWindowExecutionStatus` the dispatch reports for it — and an execution that
    /// ran to its end names no failure, which leaves the dispatch's own progression standing.
    ///
    /// The catalog is the modelled `AutomationExecutionStatus` enum's terminal members
    /// (`crate::state::automation::TERMINAL_STATUSES`, from
    /// `smithy_query(query="shape",shape="AutomationExecutionStatus")`), with a non-terminal
    /// member beside them.
    #[test]
    fn a_dispatch_reports_what_the_work_it_started_came_to() {
        // (case, the execution's AutomationExecutionStatus, the status the dispatch reports)
        let rows: [(&str, &str, Option<&str>); 6] = [
            ("an execution that ran to its end", "Success", None),
            ("one a step ended early as instructed", "Exited", None),
            ("one that failed", "Failed", Some(EXECUTION_STATUS_FAILED)),
            (
                "one that outlasted its own window",
                "TimedOut",
                Some(EXECUTION_STATUS_TIMED_OUT),
            ),
            (
                "one a caller stopped",
                "Cancelled",
                Some(EXECUTION_STATUS_CANCELLED),
            ),
            ("one that is still running", "InProgress", None),
        ];

        for (case, status, expected) in rows {
            let reported = work_outcome(status);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected a dispatch over a {status} execution to report \
                 {expected:?}, got {reported:?}"
            );
        }

        // Every terminal status of that enum is one of these rows, so none of them is left
        // deciding nothing by accident.
        for status in crate::state::automation::TERMINAL_STATUSES {
            assert!(
                rows.iter().any(|(_, held, _)| held == status),
                "expected the terminal status {status} to name what a dispatch reports for it, \
                 the rows cover {:?}",
                rows.iter().map(|(_, held, _)| *held).collect::<Vec<_>>()
            );
        }
    }
}
