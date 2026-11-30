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
//! ([`START_CLAIM_LEASE`]), so one dispatch performs one piece of work.
//!
//! A dispatch a cancel of the run reached never ran at all — "cancels any tasks in the window
//! that haven't already starting running", as `CancelMaintenanceWindowExecution`'s own
//! documentation puts it — so the call it owed is given up rather than made.
//!
//! The same seam PUBLISHES what the clock carried this Region's runs to
//! ([`super::maintenance_window_events`]): the walk that carries a run forward holds this
//! store's lock and records each status reached as owed, and this is the one place every
//! operation that reports a run drains it from.
//!
//! Nothing here is synthesised. The id an invocation reports is the one the serving service
//! answered, and a call that was not made leaves the invocation reporting the failure it was
//! refused with rather than an id nothing minted.

use std::time::{Duration, Instant, SystemTime};

use ::serde_json::Value;
use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    aws_api::Refusal, function_sdk_access,
};

use super::automation::actions::aws_api_step;
use super::maintenance_window_runs::{
    EXECUTION_STATUS_CANCELLED, EXECUTION_STATUS_CANCELLING, EXECUTION_STATUS_FAILED,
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

/// The service token the seam reaches AWS Step Functions by, which is the name an AWS SDK
/// client of that service is built under.
pub const STEP_FUNCTIONS_SERVICE: &str = "stepfunctions";

/// The same for Systems Manager itself, which is the service a `RUN_COMMAND` and an
/// `AUTOMATION` task's work is performed in: "for RUN_COMMAND and AUTOMATION task types, the
/// value is the SSM document name or ARN" (`MaintenanceWindowTask$TaskArn`), and a document
/// is run by Run Command and Automation — this service's own operations.
pub const SSM_SERVICE: &str = "ssm";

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

/// How long ONE in-process call a dispatch makes may take, from the instant this emulator
/// begins it.
///
/// CHOSEN, not an AWS duration: a request of this emulator cannot be held open for as long as
/// a started workflow runs — and it is not asked to be, since `StartExecution` answers as
/// soon as the execution is admitted.
pub const START_CEILING: Duration = Duration::from_secs(10);

/// How many owed calls ONE request performs.
///
/// CHOSEN: a request that finds several dispatches owed performs this many and leaves the
/// rest to the next one, so no single request can be made to perform an unbounded number of
/// calls.
pub const MAX_STARTS_PER_CALL: usize = 8;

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

/// The call one dispatched invocation still owes the service its task's `TaskArn` names.
///
/// Held on the invocation the run recorded, so the owed call travels with the record it
/// belongs to and is dropped with it; the whole of what making the call needs is here,
/// because it is copied out from under the store lock and made with no guard held. WHICH call
/// it is comes from the task's type — a state machine to start, a command to send, an
/// Automation execution to start ([`super::maintenance_window_runs`] builds it) — so this
/// module performs a dispatch of any of them the one way, and a task type whose work nothing
/// in this emulator performs owes no call at all.
#[derive(Debug, Clone)]
pub struct OwedTaskStart {
    /// The service token the call is made to ([`SSM_SERVICE`] and its sibling).
    pub service: &'static str,
    /// The operation it performs there ([`SEND_COMMAND_OPERATION`] and its siblings).
    pub operation: &'static str,
    /// The request document, built from what the task was REGISTERED with.
    pub body: String,
    /// Where in the answer the id the invocation reports stands ([`COMMAND_ID_PATH`] and its
    /// siblings): "the ID of the action performed in the service that actually handled the
    /// task invocation"
    /// (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`) is that service's to
    /// mint, so it is read out of what that service answered.
    pub id_path: &'static [&'static str],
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
    /// The serving service admitted the work and answered the id it minted for it.
    Started(String),
    /// It refused the call, or the call reached it and came back a failure: this is the
    /// sentence the invocation reports.
    Refused(String),
    /// Nothing was established about the call — it was not made at all. The dispatch stays
    /// owed, so no outcome is recorded for work nothing performed.
    NotMade,
}

impl ComAmazonawsSsmAmazonssmState {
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
    /// A call is takeable once the clock has DISPATCHED the invocation that owes it — the
    /// instant its priority group was dispatched, which is the instant the invocation reports
    /// as its own start ([`super::maintenance_window_runs`]) — because a task performs its
    /// work when the run dispatches it and not before: "tasks in a maintenance window are
    /// scheduled in priority order" (`MaintenanceWindowTask$Priority`), so a task of a
    /// lower-priority group is still WAITING while a higher-priority one runs and nothing has
    /// been asked to perform it yet. What the clock then carries is how far the dispatch has
    /// GOT, not when the call is made, so a dispatch the clock has already carried to an
    /// outcome still has its call made — the run owed it from the instant it dispatched it,
    /// whoever calls next. It stays takeable while no other request holds a claim on it that
    /// has not lapsed ([`START_CLAIM_LEASE`]). A dispatch a cancel of the run reached is not
    /// takeable at all: the call it owed is given up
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
            // The instant the RUN dispatched this invocation: a dispatch the clock has not
            // reached yet is a task still queued behind a higher-priority group, and a task
            // nothing has dispatched is a task nothing has been asked to perform.
            if now < record.started_at {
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
    /// — the claim lapses and a later request makes it — so nothing is recorded for work
    /// nothing performed.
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
        match outcome {
            StartOutcome::Started(execution_arn) => {
                record.execution_id = Some(execution_arn);
                record.owed_start = None;
            }
            StartOutcome::Refused(why) => {
                record.status = EXECUTION_STATUS_FAILED.to_string();
                record.status_details = Some(bounded_detail(&why));
                record.ended_at = Some(now);
                record.owed_start = None;
            }
            StartOutcome::NotMade => {}
        }
    }
}

/// A refusal as an invocation's `StatusDetails`: the sentence the serving service answered,
/// held to the modelled length of that member.
fn bounded_detail(why: &str) -> String {
    why.chars().take(MAX_STATUS_DETAILS).collect()
}

/// Perform what `region`'s maintenance-window dispatches are owed at this instant — each task
/// the clock has dispatched making the call its type owes the service its `TaskArn` names,
/// bounded by [`MAX_STARTS_PER_CALL`] and [`STARTS_CALL_CEILING`] — and publish the statuses
/// the clock has carried this Region's runs to.
///
/// Called by every operation that reports a run of a maintenance window, BEFORE it reads the
/// store, with no guard held — the lock is taken to claim a call and again to record what it
/// came to, and never across the call itself.
pub async fn advance_maintenance_window_dispatches<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) {
    let Some(state) = super::service_state(engine) else {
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
        let outcome = perform_start(engine, ctx, region, &claimed).await;
        // What this request did to the run, as the one record of a dispatch having been
        // performed: the ids and the call made, all of them this store's own, and nothing of
        // the input or the answer.
        ::tracing::debug!(
            region = %claimed.region,
            window_execution = %claimed.window_execution_id,
            invocation = %claimed.invocation_id,
            operation = %claimed.owed.operation,
            outcome = match &outcome {
                StartOutcome::Started(_) => "started",
                StartOutcome::Refused(_) => "refused",
                StartOutcome::NotMade => "stays owed",
            },
            "a maintenance window task's dispatch was performed"
        );
        let now = SystemTime::now();
        state
            .lock()
            .record_maintenance_window_start(&claimed, outcome, now);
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

/// Make the call `claimed` owes, as the role the task runs as, and answer what it came to.
async fn perform_start<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    claimed: &ClaimedStart,
) -> StartOutcome {
    let Some(access) = function_sdk_access(
        engine,
        ctx,
        region,
        &claimed.owed.service_role_arn,
        RUNNER_SESSION_NAME,
    ) else {
        return StartOutcome::NotMade;
    };
    let owed = &claimed.owed;
    match access
        .call_within(
            owed.service,
            owed.operation,
            region,
            &owed.body,
            START_CEILING,
        )
        .await
    {
        Ok(answer) if (200..300).contains(&answer.status) => {
            started(owed.operation, owed.id_path, &answer.body)
        }
        // What the serving service answered, worded by this crate's ONE rendering of a relayed
        // refusal ([`aws_api_step::client_error`]): its own code and its own message.
        Ok(answer) => StartOutcome::Refused(aws_api_step::client_error(owed.operation, &answer)),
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
            aws_api_step::not_made(&refused, START_CEILING)
        )),
    }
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
        Some(id) => StartOutcome::Started(id.to_string()),
        None => StartOutcome::Refused(format!("{operation} answered no {}", id_path.join("."))),
    }
}

#[cfg(test)]
mod tests {
    //! The rules this module owns, over a SET of inputs rather than one dispatch. What the
    //! whole surface answers — a window's `STEP_FUNCTIONS` task really starting its state
    //! machine, and its `RUN_COMMAND` and `AUTOMATION` tasks really sending the command and
    //! starting the runbook — is driven through real requests in
    //! `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs` and
    //! `tests/all/maintenance_window_task_execution_ids.rs`.

    use super::*;
    use crate::state::maintenance_window_execution_task_invocations::MaintenanceWindowExecutionTaskInvocationRecord;
    use crate::state::maintenance_window_executions::{
        MaintenanceWindowExecutionRecord, EXECUTION_STATUS_PENDING,
    };
    use crate::state::maintenance_window_runs::RUN_STEP;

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
                id_path: EXECUTION_ARN_PATH,
                service_role_arn: "arn:aws:iam::123456789012:role/window".to_string(),
                claimed_at: None,
            }),
        }
    }

    /// When the run of [`owing_store`] DISPATCHED its invocation, which is the earliest instant
    /// the call that dispatch owes may be taken at.
    fn dispatched_at() -> SystemTime {
        epoch(1_000) + RUN_STEP
    }

    /// RULE: a call is taken once the clock has DISPATCHED the invocation that owes it — never
    /// before that instant, however long the run it belongs to has been open — is not taken
    /// twice while a claim on it stands, and is given up for a dispatch a cancel reached. The
    /// rows differ along the instant the claim is attempted at and the status the invocation
    /// stands at.
    #[test]
    fn an_owed_call_is_taken_once_its_dispatch_instant_has_come() {
        // (case, the invocation's status, when the claim is attempted, taken)
        let rows: [(&str, &str, SystemTime, bool); 6] = [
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
                "the instant the invocation was dispatched",
                EXECUTION_STATUS_PENDING,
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
            let mut store = owing_store(EXECUTION_STATUS_PENDING);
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
                StartOutcome::Started("arn:aws:states:us-west-2:123456789012:execution:m:r".to_string()),
                Some("arn:aws:states:us-west-2:123456789012:execution:m:r"),
                EXECUTION_STATUS_PENDING,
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
                EXECUTION_STATUS_PENDING,
                true,
            ),
        ];

        for (case, outcome, execution_id, status, owed) in rows {
            let mut store = owing_store(EXECUTION_STATUS_PENDING);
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
                StartOutcome::Started(minted) => Some(minted.as_str()),
                _ => None,
            };
            assert_eq!(
                id, reported,
                "case {case:?}: expected the id the answer carried, got {outcome:?}"
            );
        }
    }
}
