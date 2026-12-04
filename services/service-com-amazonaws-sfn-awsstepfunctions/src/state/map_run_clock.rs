// SPDX-License-Identifier: CC0-1.0

//! The second half of a DISTRIBUTED `Map` state: the Map Run works its items, and the
//! states after the `Map` state run once it has.
//!
//! The first half is the walk's. A Distributed Map runs each item as a child workflow
//! execution, and a `Task` state of one of those children whose `Resource` names an
//! ACTIVITY schedules a task a worker claims with `GetActivityTask`: that child waits at
//! the task, so the item it runs has reached no outcome, the Map Run goes on RUNNING, and
//! the `Map` state — with the execution around it — suspends there
//! ([`super::asl::ParkedMapRun`]). That is where this module takes over.
//!
//! ## Why it is not the request that waits
//!
//! The call that started the execution has to ANSWER, and what the items are waiting for
//! is a WORKER: "an activity is a worker — a program — that you host", which polls for the
//! task and reports its result with the `SendTask*` actions. Nothing the clock owes
//! decides when that happens, so the wait is work of its own, held by a task that outlives
//! the call exactly as the poll of a parked job is ([`super::run_a_job`]) — and it ends
//! when the Map Run's children have reached their outcomes, or when the execution around
//! them is stopped, deleted or runs out of its own allowance.
//!
//! ## What it writes
//!
//! Only what another entry into the `Map` state computes. Once no child of the run is
//! still running, the state is entered AGAIN, over the same Map Run, with the raw input it
//! was entered with ([`super::asl::resume_map_run`]): the items whose children have
//! finished are not run a second time — what those children produced is what the run
//! counts ([`super::map_runs::ChildrenKept::Finished`]) — and the items the run had not
//! started yet are started now, each as a child workflow execution of its own. So an entry
//! either finds the run's work done, which carries the execution on past the `Map` state
//! exactly as a worker's reply carries one past a `Task` state, or leaves more children
//! waiting at tasks of their own, which this task goes on holding.

use std::sync::Arc;

use smithy_server_runtime::EmbeddedEmulator;

use super::asl;
use super::integration;

/// Hold the execution `execution_arn` at the `Map` state `parked` names until the Map Run
/// it suspended at has finished its items, and run the states after it then.
///
/// Returns at once: the holding is handed to a task of its own, because the call that
/// suspended the state must answer while the execution is still running. The caller hands
/// over its own clone of the in-process callback and the chain depth its request arrived
/// at, so a call a state after the `Map` state makes is made exactly where a call of the
/// states before it was made, and a chain of executions starting executions stays as
/// bounded as it was.
pub fn watch<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    callback: EmbeddedEmulator,
    depth: u8,
    execution_arn: String,
    parked: super::PlannedMapRunPark,
) {
    ::tokio::spawn(async move {
        hold(&engine, &callback, depth, &execution_arn, parked).await;
    });
}

/// Record what a planned run left for a `Map` state it suspended at, if it suspended at
/// one, and hold the execution there.
///
/// The one shape every call that records a plan uses, so a `Map` state that suspends is
/// held the same way wherever the walk that reached it ran: the call that started the
/// execution, the reply that continued it, and the clock.
pub fn watch_parked<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &EmbeddedEmulator,
    depth: u8,
    execution_arn: &str,
    parked: Option<super::PlannedMapRunPark>,
) {
    if let Some(parked) = parked {
        watch(
            Arc::clone(engine),
            callback.clone(),
            depth,
            execution_arn.to_string(),
            parked,
        );
    }
}

/// Look at the Map Run until its children have reached their outcomes, enter its `Map`
/// state again then, and go on holding the execution for as long as each entry leaves
/// children of it waiting.
///
/// The looking is done in slices of one [`super::PARKED_JOB_POLL_INTERVAL`], with the
/// execution read between them, so an execution that was stopped, deleted or ended by a
/// bound of its own releases this task at the next slice.
///
/// The loop ENDS ON ITS OWN, without anybody calling: an entry that carried the execution
/// past the `Map` state, one that found the execution gone and one whose own continuation
/// suspended elsewhere leaves nothing to hold.
async fn hold<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &EmbeddedEmulator,
    depth: u8,
    execution_arn: &str,
    parked: super::PlannedMapRunPark,
) {
    let mut parked = parked;
    loop {
        if !still_running(engine, execution_arn, &parked.map_run_arn) {
            return;
        }
        if awaits_a_child(engine, &parked.map_run_arn) {
            ::tokio::time::sleep(super::PARKED_JOB_POLL_INTERVAL).await;
            continue;
        }
        match run_on(engine, callback, depth, execution_arn, &parked).await {
            Some(next) => parked = next,
            None => return,
        }
        // One entry per slice at most, whatever it found: an entry that left the state
        // suspended again is followed by the same pause an entry that found a child still
        // working is, so this task never walks a definition in a tight loop.
        ::tokio::time::sleep(super::PARKED_JOB_POLL_INTERVAL).await;
    }
}

/// Whether the execution `execution_arn` is still one an entry into its `Map` state may
/// carry on: there, not terminal, and with the Map Run it suspended at still running.
///
/// A Map Run that has STOPPED is one the stop of its execution aborted, or one a
/// definition-level bound ended: its items are not worked on any more, and the execution
/// around it reached its own outcome with it.
fn still_running<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    execution_arn: &str,
    map_run_arn: &str,
) -> bool {
    let Some(state) = super::service_state(&**engine) else {
        return false;
    };
    let mut store = state.lock();
    store.settle(super::now());
    let running = store
        .executions
        .get(execution_arn)
        .is_some_and(|execution| !execution.is_terminal());
    running
        && store
            .map_runs
            .get(map_run_arn)
            .is_some_and(|map_run| !map_run.is_terminal())
}

/// Whether the Map Run `map_run_arn` is still working on an item: one of the child
/// workflow executions it started has not reached an outcome yet — it is waiting at an
/// activity task of its own, or the outcome a reply computed for it is still owed to the
/// clock — or a child it is about to start has not been started yet.
///
/// Those are the children an entry into the `Map` state would have to run its items
/// again to report, so the state is entered only once none of them is left.
fn awaits_a_child<Eng: Send + Sync + 'static>(engine: &Arc<Eng>, map_run_arn: &str) -> bool {
    let Some(state) = super::service_state(&**engine) else {
        return false;
    };
    let mut store = state.lock();
    store.settle(super::now());
    let waiting_item = store
        .map_runs
        .get(map_run_arn)
        .is_some_and(super::MapRun::awaits_a_child);
    waiting_item
        || store
            .child_executions_newest_first(map_run_arn)
            .iter()
            .any(|child| !child.is_terminal())
}

/// Enter the `Map` state again, and report the `Map` state the entry suspended at: this
/// same one, when the items it started are waiting at tasks of their own.
///
/// `None` when there is nothing left to hold: the entry carried the execution past the
/// `Map` state, the definition no longer declares it, or the execution is no longer one a
/// continuation may reach.
async fn run_on<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &EmbeddedEmulator,
    depth: u8,
    execution_arn: &str,
    parked: &super::PlannedMapRunPark,
) -> Option<super::PlannedMapRunPark> {
    let state = super::service_state(&**engine)?;
    let now = super::now();
    // What an execution's own KEY owes an outcome the clock has already made due, decided
    // before this pass settles and with no store of this service locked, exactly as the
    // poll of a parked job decides it.
    super::encryption::fail_due_runs_the_key_refuses(&**engine, now);

    // Phase 1, under the lock: read what the entry needs, and stop if there is nothing
    // left to continue. The lock is RELEASED before the walk, so no other request waits
    // on an interpretation.
    let (definition, input, start_date, machine_arn, context, previous_event_id, entered_at) = {
        let mut store = state.lock();
        store.settle(now);
        let execution = store
            .executions
            .get(execution_arn)
            .filter(|execution| !execution.is_terminal());
        let machine = execution.and_then(|execution| {
            store
                .state_machines
                .get(&execution.state_machine_arn)
                .map(|machine| (execution, machine))
        });
        let (execution, machine) = machine?;
        // The context object (`$$`) the entry reads is the SAME execution's identity: the
        // Map Run finishing its items carries this execution on rather than starting one.
        let context = asl::Context {
            execution_arn: execution.arn.clone(),
            execution_name: execution.name.clone(),
            state_machine_arn: machine.arn.clone(),
            state_machine_name: machine.name.clone(),
            role_arn: machine.role_arn.clone(),
            redrive_count: execution.redrive_count,
            express: machine.sm_type == super::STATE_MACHINE_TYPE_EXPRESS,
        };
        // The execution runs the definition it was STARTED on, which for one started
        // through a version ARN is that version's immutable snapshot.
        let definition = execution
            .state_machine_version_arn
            .as_deref()
            .and_then(|version_arn| store.state_machine_versions.get(version_arn))
            .map_or_else(
                || machine.definition.clone(),
                |version| version.definition.clone(),
            );
        (
            definition,
            execution.input.clone(),
            execution.start_date,
            machine.arn.clone(),
            context,
            execution.last_event_id(),
            // The event the PRESERVED history holds the entry of the `Map` state at,
            // which this entry does not record again.
            execution.entered_event_id(&parked.state_name),
        )
    };

    let from = asl::RedriveStep {
        state_name: parked.state_name.clone(),
        state_input: parked.state_input.clone(),
    };

    // Phase 2, OUTSIDE the lock: the entry is interpreted, from the `Map` state itself.
    // The items it starts are child workflow executions whose own states may be service
    // integrations, so their calls are made through the same seam a request's own walk
    // makes them through — as the execution role the items before them acted as.
    let region = super::arn_region(&machine_arn);
    let interpreted = {
        let definition = definition.clone();
        let input = input.clone();
        let region = region.clone();
        let unassumable = super::task_authorization::unassumable_role(
            callback,
            &region,
            &context.role_arn,
            &context.state_machine_arn,
        )
        .await;
        let acting = super::task_authorization::acting(
            engine,
            &region,
            &context.role_arn,
            unassumable,
            // The entry is made by the CLOCK rather than by a request, so there is no
            // credential store to record a fresh assume in.
            None,
        );
        // This entry CONTINUES the Map Run the state already started: it keeps that ARN,
        // and the items whose child workflow execution has reached an outcome are not run
        // again — those items really ran, and what they reached is what the run counts.
        let acting = super::task_authorization::Acting {
            map_runs: super::map_runs::resumed(
                engine,
                execution_arn,
                super::map_runs::ChildrenKept::Finished,
            ),
            ..acting
        };
        integration::interpret_through(callback, depth, &region, None, acting, move |tasks| {
            super::plan_map_run_reply(
                &definition,
                &input,
                start_date,
                now,
                &context,
                &from,
                entered_at,
                previous_event_id,
                tasks,
            )
        })
        .await
    };
    // The definition no longer declares the `Map` state — the state machine was updated
    // under an execution started through an unqualified ARN — so there is nothing to
    // continue it with, and the execution is left exactly as it was.
    let Ok(Some(planned)) = interpreted else {
        return None;
    };
    // A job this entry STARTED and then abandoned is stopped through its own integration,
    // as a start's own is. Done with no store of this service locked.
    integration::stop_abandoned(
        callback,
        &region,
        &planned.abandoned,
        planned.abandoned_stop_at(),
    )
    .await;

    // Phase 3, under the lock again: record it. Everything is re-read, because the
    // execution could have been stopped while the walk ran. The lock is held for THIS
    // block alone, because the publication below must not hold the store.
    let (watching, parked_wait, parked_map_run) = {
        let mut store = state.lock();
        store.settle(now);
        let waiting = planned.waiting;
        let parked_job = planned.parked;
        let parked_wait = planned.parked_wait;
        let parked_map_run = planned.parked_map_run;
        let extra_bytes = waiting
            .as_ref()
            .map_or(0, super::PlannedActivityTask::measure)
            + parked_job.as_ref().map_or(0, super::PlannedJob::measure)
            + parked_wait.as_ref().map_or(0, super::PlannedWait::measure)
            + parked_map_run
                .as_ref()
                .map_or(0, super::PlannedMapRunPark::measure)
            + super::planned_map_run_bytes(&planned.map_runs);
        if store
            .continue_execution(
                execution_arn,
                planned.opening,
                planned.pending,
                extra_bytes,
                planned.stopped_at.clone(),
            )
            .is_err()
        {
            return None;
        }
        // The entry reached an activity task, or parked at a job of its own: each is
        // recorded exactly as the call that started the execution records one.
        if let Some(waiting) = waiting {
            store.schedule_activity_task(execution_arn, waiting);
        }
        let watching = parked_job.is_some();
        if let Some(parked_job) = parked_job {
            store.park_job(execution_arn, parked_job, &region);
        }
        // The Map Run this entry reported is the one it carried on, so what it has done
        // so far is written onto the record a client is already reading.
        store.continue_map_runs(execution_arn, &machine_arn, planned.map_runs);
        (watching, parked_wait, parked_map_run)
    };
    // A job the entry started is polled by a watcher of its own, exactly as a start's is.
    if watching {
        super::run_a_job::watch(
            Arc::clone(engine),
            callback.clone(),
            depth,
            execution_arn.to_string(),
        );
    }
    // And a `Wait` state it parked at is held by one of its own, as a start's is.
    if let Some(parked_wait) = parked_wait {
        super::wait_clock::watch(
            Arc::clone(engine),
            callback.clone(),
            depth,
            execution_arn.to_string(),
            parked_wait,
        );
    }
    // The states after the `Map` state may have carried the execution to its terminal
    // status, which is a status change this service publishes. Published with no store of
    // this service locked.
    super::events::publish(engine, callback).await;
    parked_map_run
}
