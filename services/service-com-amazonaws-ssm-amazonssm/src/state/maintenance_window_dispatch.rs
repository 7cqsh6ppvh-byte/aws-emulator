// SPDX-License-Identifier: CC0-1.0

//! What a dispatched maintenance-window task PERFORMS in the service its `TaskArn` names:
//! the `STEP_FUNCTIONS` task starting the state machine it was registered to run.
//!
//! "The ARN of the task to run" is an ARN of ANOTHER service for every task type a window
//! takes, and a `STEP_FUNCTIONS` task's is a state machine: "For STEP_FUNCTIONS tasks, the
//! value is the state machine ARN" (`MaintenanceWindowTask$TaskArn`). So a run of the window
//! that dispatched such a task owes that service one call — `states:StartExecution` on the
//! state machine, carrying "the inputs for the STEP_FUNCTIONS task"
//! (`MaintenanceWindowStepFunctionsParameters$Input`) — and the invocation reports what that
//! service minted for it: "the ID of the action performed in the service that actually
//! handled the task invocation" (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`).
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
//! role whose policies do not allow the start cannot make it. Nothing about the decision is
//! taken here: a window whose service role carries a policy allowing the action starts the
//! state machine, and one whose role does not is answered that service's own refusal, which
//! the invocation then reports as its failure.
//!
//! WHERE the call goes is the seam's own answer and never the stored `TaskArn`'s: it is
//! dispatched through the framework's in-process callback into THIS emulator's own router
//! ([`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::aws_api`]), so no
//! socket is opened, no host is resolved and nothing leaves this process — the ARN decides
//! which state machine of this emulator is started and nothing about where the request is
//! sent.
//!
//! # When the call happens
//!
//! The instant the run OPENED, which is the instant the window's schedule named and the clock
//! reached ([`super::maintenance_window_runs`]) — a run dispatches its tasks when it opens, so
//! the call was owed to the run from then on, whoever calls next. The walk that materialises a
//! run is pure computation under this store's lock, so a call cannot be made there: the run
//! records the call as OWED on the invocation ([`OwedStateMachineStart`]) and this module
//! performs it, with no guard held, for whichever request next reports that surface
//! ([`advance_maintenance_window_dispatches`]) — including the very request whose read opened
//! the run. What ONE request performs is bounded both ways — at most [`MAX_STARTS_PER_CALL`]
//! calls, and only while it has [`STARTS_CALL_CEILING`] left — so a request's cost does not
//! grow with what the Region holds; the rest stay owed for the next one. A call one request
//! TOOK is not taken by another until that request has recorded it or its claim has lapsed
//! ([`START_CLAIM_LEASE`]), so one dispatch starts one execution.
//!
//! A dispatch a cancel of the run reached never ran at all — "cancels any tasks in the window
//! that haven't already starting running"
//! (`smithy_query(query="doc",shape="CancelMaintenanceWindowExecution")`) — so the call it
//! owed is given up rather than made.
//!
//! Nothing here is synthesised. The id an invocation reports is the one the serving service
//! answered, and a call that was not made leaves the invocation reporting the failure it was
//! refused with rather than an id nothing minted.

use std::time::{Duration, Instant, SystemTime};

use ::serde_json::{Map, Value};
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

/// The service token the seam reaches AWS Step Functions by, which is the name an AWS SDK
/// client of that service is built under.
const STEP_FUNCTIONS_SERVICE: &str = "stepfunctions";

/// The operation a dispatched `STEP_FUNCTIONS` task performs on the state machine it names.
const START_EXECUTION_OPERATION: &str = "StartExecution";

/// The input member `StartExecution` names the state machine in, as that service's model
/// spells it.
const STATE_MACHINE_ARN_MEMBER: &str = "stateMachineArn";

/// The input member it carries the execution's input document in, same spelling.
const INPUT_MEMBER: &str = "input";

/// The input member it names the execution in, same spelling.
const NAME_MEMBER: &str = "name";

/// The output member it answers the started execution's ARN in, same spelling — the id this
/// service then reports as the invocation's `ExecutionId`.
const EXECUTION_ARN_MEMBER: &str = "executionArn";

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

/// The call one dispatched `STEP_FUNCTIONS` invocation still owes Step Functions.
///
/// Held on the invocation the run recorded, so the owed call travels with the record it
/// belongs to and is dropped with it; the whole of what making the call needs is here,
/// because it is copied out from under the store lock and made with no guard held.
#[derive(Debug, Clone)]
pub struct OwedStateMachineStart {
    /// "The ARN of the task to run", which for this task type is the state machine's.
    pub state_machine_arn: String,
    /// The role the task runs as, whose session the call is signed with.
    pub service_role_arn: String,
    /// "The inputs for the STEP_FUNCTIONS task", or `None` where the registration stated
    /// none.
    pub input: Option<String>,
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
    pub owed: OwedStateMachineStart,
}

/// What one owed call came to.
#[derive(Debug, Clone)]
pub enum StartOutcome {
    /// Step Functions admitted the execution and answered its ARN.
    Started(String),
    /// It refused the start, or the call reached it and came back a failure: this is the
    /// sentence the invocation reports.
    Refused(String),
    /// Nothing was established about the call — it was not made at all. The dispatch stays
    /// owed, so no outcome is recorded for work nothing performed.
    NotMade,
}

impl ComAmazonawsSsmAmazonssmState {
    /// TAKE one owed call of `region` at `now`, or `None` when the Region owes none a request
    /// may take.
    ///
    /// A call is takeable once the RUN it belongs to has OPENED, because that is when a run
    /// dispatches its tasks: what the clock then carries is how far the dispatch has GOT
    /// ([`super::maintenance_window_runs`]), not when the call is made, so a caller that reads
    /// the run the moment it opens has already had the call made for it. It stays takeable
    /// while no other request holds a claim on it that has not lapsed
    /// ([`START_CLAIM_LEASE`]). A dispatch a cancel of the run reached is not takeable at all:
    /// the call it owed is given up here, because such a dispatch never ran.
    pub fn claim_maintenance_window_start(
        &mut self,
        region: &str,
        now: SystemTime,
    ) -> Option<ClaimedStart> {
        // Which runs of this Region the clock has opened, read before the invocations are
        // walked so no two borrows of this store are held at once.
        let opened: ::std::collections::BTreeSet<String> = self
            .maintenance_window_executions
            .iter()
            .filter(|((held_region, _), run)| held_region == region && run.started_at <= now)
            .map(|((_, window_execution_id), _)| window_execution_id.clone())
            .collect();
        let mut given_up: Vec<(String, String, String, String)> = Vec::new();
        let mut claimed: Option<ClaimedStart> = None;
        for ((held_region, run, task, invocation), record) in
            self.maintenance_window_execution_task_invocations.iter_mut()
        {
            if held_region != region {
                continue;
            }
            let Some(owed) = record.owed_start.as_mut() else {
                continue;
            };
            if record.status == EXECUTION_STATUS_CANCELLED
                || record.status == EXECUTION_STATUS_CANCELLING
            {
                given_up.push((
                    held_region.clone(),
                    run.clone(),
                    task.clone(),
                    invocation.clone(),
                ));
                continue;
            }
            if !opened.contains(run) {
                continue;
            }
            let taken = owed.claimed_at.is_some_and(|at| {
                at <= now && now.duration_since(at).unwrap_or_default() < START_CLAIM_LEASE
            });
            if taken {
                continue;
            }
            owed.claimed_at = Some(now);
            claimed = Some(ClaimedStart {
                region: held_region.clone(),
                window_execution_id: run.clone(),
                task_execution_id: task.clone(),
                invocation_id: invocation.clone(),
                owed: owed.clone(),
            });
            break;
        }
        for key in given_up {
            if let Some(record) = self.maintenance_window_execution_task_invocations.get_mut(&key) {
                record.owed_start = None;
            }
        }
        claimed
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

/// Perform what `region`'s maintenance-window dispatches are owed at this instant: each
/// `STEP_FUNCTIONS` task the clock has dispatched starting the state machine it names,
/// bounded by [`MAX_STARTS_PER_CALL`] and [`STARTS_CALL_CEILING`].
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
            return;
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
            return;
        };
        let outcome = start_state_machine(engine, ctx, region, &claimed).await;
        // What this request did to the run, as the one record of a dispatch having been
        // performed: the ids and the task type, all of them this store's own, and nothing of
        // the input or the answer.
        ::tracing::debug!(
            region = %claimed.region,
            window_execution = %claimed.window_execution_id,
            invocation = %claimed.invocation_id,
            outcome = match &outcome {
                StartOutcome::Started(_) => "started",
                StartOutcome::Refused(_) => "refused",
                StartOutcome::NotMade => "stays owed",
            },
            "a maintenance window task's state machine start was performed"
        );
        let now = SystemTime::now();
        state
            .lock()
            .record_maintenance_window_start(&claimed, outcome, now);
    }
}

/// Start the state machine `claimed` names, as the role the task runs as, and answer what the
/// call came to.
async fn start_state_machine<Eng: Send + Sync + 'static>(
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
    let mut parameters = Map::new();
    parameters.insert(
        STATE_MACHINE_ARN_MEMBER.to_string(),
        Value::String(claimed.owed.state_machine_arn.clone()),
    );
    // "The inputs for the STEP_FUNCTIONS task": the document the execution is started with,
    // exactly as the registration stated it. A task that stated none starts an execution
    // carrying none, which is the input Step Functions' own default supplies.
    if let Some(input) = &claimed.owed.input {
        parameters.insert(INPUT_MEMBER.to_string(), Value::String(input.clone()));
    }
    // The execution is named for the INVOCATION it was started for, which is what makes one
    // dispatch start one execution: "the name must be unique for your Amazon Web Services
    // account, Region, and state machine for 90 days" (`StartExecution$name`), so a repeat of
    // this very call — a claim that lapsed while the first attempt was in flight — is answered
    // with the execution it already started rather than starting a second one. The task's own
    // `Name` is not that name: it names the TASK and is the same for every run of the window,
    // so naming the execution after it would make the second run of a window a repeat of the
    // first rather than a run of its own.
    parameters.insert(
        NAME_MEMBER.to_string(),
        Value::String(claimed.invocation_id.clone()),
    );
    let body = Value::Object(parameters).to_string();
    match access
        .call_within(
            STEP_FUNCTIONS_SERVICE,
            START_EXECUTION_OPERATION,
            region,
            &body,
            START_CEILING,
        )
        .await
    {
        Ok(answer) if (200..300).contains(&answer.status) => started(&answer.body),
        // What the serving service answered, worded by this crate's ONE rendering of a relayed
        // refusal ([`aws_api_step::client_error`]): its own code and its own message.
        Ok(answer) => StartOutcome::Refused(aws_api_step::client_error(
            START_EXECUTION_OPERATION,
            &answer,
        )),
        // A call that could not be made at all establishes nothing about the dispatch, so it
        // stays owed rather than failing the invocation for a call nothing served.
        Err(Refusal::TimedOut | Refusal::NotMade(_)) => StartOutcome::NotMade,
        // The seam itself could not carry the call — it reaches no such service or operation,
        // or the documents are outside what one call may carry — which is a statement about
        // this dispatch rather than a transient one, so the invocation reports it, in the same
        // crate's one wording of a call that was not made.
        Err(refused) => StartOutcome::Refused(format!(
            "{START_EXECUTION_OPERATION} could not be called: {}",
            aws_api_step::not_made(&refused, START_CEILING)
        )),
    }
}

/// The execution a served `StartExecution` admitted, read off the document it answered.
///
/// An answer carrying no `executionArn` is not an execution this service can report, so the
/// dispatch reports that rather than an id nothing minted.
fn started(body: &str) -> StartOutcome {
    let document: Value = ::serde_json::from_str(body).unwrap_or(Value::Null);
    match document.get(EXECUTION_ARN_MEMBER).and_then(Value::as_str) {
        Some(execution_arn) => StartOutcome::Started(execution_arn.to_string()),
        None => StartOutcome::Refused(format!(
            "{START_EXECUTION_OPERATION} answered no {EXECUTION_ARN_MEMBER}"
        )),
    }
}

#[cfg(test)]
mod tests {
    //! The rules this module owns, over a SET of inputs rather than one dispatch. What the
    //! whole surface answers — a window's `STEP_FUNCTIONS` task really starting its state
    //! machine — is driven through real requests across both services in
    //! `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`.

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
            owed_start: Some(OwedStateMachineStart {
                state_machine_arn: "arn:aws:states:us-west-2:123456789012:stateMachine:ssm-probe"
                    .to_string(),
                service_role_arn: "arn:aws:iam::123456789012:role/window".to_string(),
                input: Some("{}".to_string()),
                claimed_at: None,
            }),
        }
    }

    /// RULE: a call is taken once the RUN it belongs to has opened — including by the very
    /// read that opened it, before the invocation's own dispatch instant — is not taken twice
    /// while a claim on it stands, and is given up for a dispatch a cancel reached. The rows
    /// differ along the instant the claim is attempted at and the status the invocation stands
    /// at.
    #[test]
    fn an_owed_call_is_taken_once_its_run_has_opened() {
        // (case, the invocation's status, when the claim is attempted, taken)
        let rows: [(&str, &str, SystemTime, bool); 5] = [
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
                true,
            ),
            ("long after it", "SUCCESS", epoch(100_000), true),
            (
                "a dispatch a cancel stopped",
                EXECUTION_STATUS_CANCELLED,
                epoch(1_000),
                false,
            ),
            (
                "a dispatch a cancel is stopping",
                EXECUTION_STATUS_CANCELLING,
                epoch(1_000),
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
            // A second request finds nothing to take: the call is claimed, or given up.
            let again = store.claim_maintenance_window_start("us-west-2", at);
            assert!(
                again.is_none(),
                "case {case:?}: expected the call not to be taken twice, got {again:?}"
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
            let first = epoch(1_000);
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
                .claim_maintenance_window_start(REGION, epoch(1_000))
                .expect("the owed call is taken");
            store.record_maintenance_window_start(&claimed, outcome, epoch(1_010));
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

    /// RULE: the id an invocation reports is the one the ANSWER carried, and an answer carrying
    /// none reports no id at all. The rows differ along what the answer holds.
    #[test]
    fn the_reported_id_is_the_one_the_answer_carried() {
        // (case, the body the start answered, the id reported)
        let rows: [(&str, &str, Option<&str>); 4] = [
            (
                "an admitted execution",
                r#"{"executionArn":"arn:aws:states:us-west-2:123456789012:execution:m:r",
                   "startDate":1.0}"#,
                Some("arn:aws:states:us-west-2:123456789012:execution:m:r"),
            ),
            (
                "another execution of another machine",
                r#"{"executionArn":"arn:aws:states:eu-central-1:123456789012:execution:n:s"}"#,
                Some("arn:aws:states:eu-central-1:123456789012:execution:n:s"),
            ),
            ("a document naming no execution", "{}", None),
            ("an answer that is no document", "", None),
        ];

        for (case, body, reported) in rows {
            let outcome = started(body);
            let id = match &outcome {
                StartOutcome::Started(execution_arn) => Some(execution_arn.as_str()),
                _ => None,
            };
            assert_eq!(
                id, reported,
                "case {case:?}: expected the id the answer carried, got {outcome:?}"
            );
        }
    }
}
