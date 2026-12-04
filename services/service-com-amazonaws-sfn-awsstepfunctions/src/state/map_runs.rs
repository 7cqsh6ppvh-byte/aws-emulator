// SPDX-License-Identifier: CC0-1.0

//! The Map Runs an execution is ALREADY running, as the walk that CONTINUES that
//! execution's attempt reads them.
//!
//! "When you redrive an execution, it continues the failed execution from the
//! unsuccessful step and uses the same input" (`RedriveExecution`), and for a
//! Distributed Map "you must redrive the parent workflow. The parent workflow redrives
//! all the unsuccessful states, including a failed Map Run."
//!
//! So a redriven attempt enters the same `Map` state again, and two things about it are
//! facts of the EXECUTION rather than of the walk: the Map Run it is a second attempt
//! of — which keeps the ARN a client is holding, so `DescribeMapRun` follows the same
//! resource across the redrive — and which of its items already have a child workflow
//! execution that finished, because those are the ones that are not run again.
//!
//! The same reading serves the entry into a `Map` state that CARRIES ONE MAP RUN ON,
//! which is what happens when a child of it was waiting at an activity task and the
//! worker answered ([`super::map_run_clock`]): the state is entered again, over the same
//! Map Run, and the items whose children have finished are not run again. What differs
//! is WHICH finished children count ([`ChildrenKept`]).
//!
//! Both live in this service's own store, so they are handed to the walk as the one
//! closure it asks them through ([`super::integration::MapRuns`]) — the shape
//! [`super::task_authorization::role_gate`], [`super::http_task::connections`] and
//! [`super::callbacks::handovers`] reach a store through: the walk knows nothing of the
//! store and only asks.

use ::std::sync::Arc;

use super::integration::{FinishedChild, MapRuns, ResumedMapRun};

/// Which of a Map Run's finished child workflow executions a continued entry into its
/// `Map` state KEEPS, so the items they ran are not run again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildrenKept {
    /// The ones that SUCCEEDED, for a REDRIVE: "it continues the failed execution from
    /// the unsuccessful step", so an item whose child failed is part of what the redrive
    /// re-runs.
    Succeeded,
    /// Every child that reached an outcome, for an entry that carries ONE Map Run on
    /// after a worker answered a child's task: those items really ran, so what they
    /// reached is what the run counts — re-running a failed one would run the item a
    /// second time inside one Map Run.
    Finished,
}

/// What the Map Runs of `execution_arn` answer a continued attempt of it with; `None`
/// for an engine carrying no store of this service, where there is nothing to read.
///
/// The Map Run is matched by the `Map` state's own LABEL — "a user-defined or an
/// auto-generated string that identifies a Map state" — and, among the Map Runs that
/// label has, by WHICH entry into that state the walk is making: one Distributed Map
/// nested inside another is entered once per outer item, and each of those entries is a
/// Map Run in its own right. A state the execution holds no Map Run for answers
/// nothing, so the walk starts one of its own.
pub fn resumed<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    execution_arn: &str,
    kept: ChildrenKept,
) -> Option<MapRuns> {
    super::service_state(&**engine)?;
    let engine = Arc::clone(engine);
    let execution_arn = execution_arn.to_string();
    Some(Arc::new(move |occurrence: usize, label: &str| {
        let state = super::service_state(&*engine)?;
        let store = state.lock();
        // The Map Runs this execution has, in the order their states were entered,
        // which is the order a second entry into the same state follows.
        let arn = store
            .map_runs_by_execution
            .get(&execution_arn)?
            .iter()
            .filter(|arn| {
                store
                    .map_runs
                    .get(*arn)
                    .is_some_and(|map_run| map_run.label == label)
            })
            .nth(occurrence)?
            .clone();
        // The children are listed in the order their items were STARTED, which is the
        // order of the items themselves, so the position in this list is the item's own
        // index. An item whose child is not one this entry keeps is left empty: it is
        // one of the items the continued attempt runs.
        let items = store
            .executions_by_map_run
            .get(&arn)
            .map(|children| {
                children
                    .iter()
                    .map(|child| finished_child(&store, child, kept))
                    .collect()
            })
            .unwrap_or_default();
        Some(ResumedMapRun { arn, items })
    }))
}

/// The child workflow execution `arn` names, for one this entry KEEPS; `None` for a
/// child the store no longer holds, one whose outcome the clock has still to make due —
/// which has not finished yet, so the item it ran is run again — and one whose outcome
/// `kept` does not keep.
fn finished_child(
    store: &super::ComAmazonawsSfnAwsstepfunctionsState,
    arn: &str,
    kept: ChildrenKept,
) -> Option<FinishedChild> {
    let child = store.executions.get(arn)?;
    let succeeded = child.status == super::EXECUTION_STATUS_SUCCEEDED;
    let keeps = match kept {
        ChildrenKept::Succeeded => succeeded,
        // Every child that reached an outcome, whichever one it reached: a stop and a
        // definition-level timeout end the Map Run around them, so the only outcomes an
        // entry that carries a run on can meet are the ones its own items reached.
        ChildrenKept::Finished => child.is_terminal(),
    };
    if !keeps {
        return None;
    }
    Some(FinishedChild {
        name: child.name.clone(),
        arn: child.arn.clone(),
        input: child.input.clone(),
        output: child.output.clone(),
        failed: !succeeded,
        error: child.error.clone(),
        cause: child.cause.clone(),
        start_date: child.start_date,
        // An execution the store reports as finished has stopped, so it carries the
        // instant it stopped at; the start stands in for a record that somehow does
        // not, rather than an instant nothing reached being invented for it.
        stop_date: child.stop_date.unwrap_or(child.start_date),
        // "The total number of items processed in a child workflow execution": the
        // count that execution already reports, which does not change by being kept.
        item_count: child.item_count.unwrap_or(1),
    })
}
