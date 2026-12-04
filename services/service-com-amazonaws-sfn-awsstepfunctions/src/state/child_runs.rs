// SPDX-License-Identifier: CC0-1.0

//! How the CHILD workflow executions of a Distributed Map state are CONTINUED: what the
//! walk that resumes one is run against.
//!
//! "Step Functions starts a child workflow execution for each item", and a `Task` state
//! of such a child whose `Resource` names an ACTIVITY schedules a task a worker claims
//! with `GetActivityTask`: the child is the execution waiting at that task
//! ([`super::asl::StartedChildExecution::waiting`]), so the worker's reply continues THAT
//! execution. Which is the same continuation a reply to any other activity task drives —
//! the reply is the result of the state that scheduled the task, and the states after it
//! run from there ([`super::plan_reply`]) — over a different definition and a different
//! identity:
//!
//! * the DEFINITION is the `ItemProcessor` the `Map` state declares, which is the state
//!   machine the child ran ([`super::MapRun::processor_definition`]) rather than the state
//!   list around it;
//! * the CONTEXT OBJECT (`$$`) is the CHILD's own: its execution ARN, its name and its
//!   input, under the LABELED state machine ARN of the `Map` state that started it, which
//!   is what every report of that child names
//!   ([`super::Execution::executed_state_machine_arn`]).
//!
//! One reading of both, here, so every call that continues a child — a worker's reply, a
//! reported failure, and the clock closing a bound — resumes it the same way.

use super::asl;

/// What the walk continuing the child workflow execution `child` is run against.
pub struct ChildRun {
    /// The `ItemProcessor` the child ran, as a state machine definition.
    pub definition: String,
    /// The child's own identity, as the context object (`$$`) reports it.
    pub context: asl::Context,
}

/// What continuing `child` needs, for an execution that IS a child workflow execution of
/// a Map Run this store can walk again; `None` for every other execution — which is
/// continued against the state machine it was started on, as it always has been.
///
/// `machine` is the state machine the Map Run belongs to, which is the one the child's
/// own record carries: the role its states act as and the name its labeled ARN reports
/// are that state machine's.
pub fn of(
    store: &super::ComAmazonawsSfnAwsstepfunctionsState,
    child: &super::Execution,
    machine: &super::StateMachine,
) -> Option<ChildRun> {
    let map_run = store.map_runs.get(child.map_run_arn.as_deref()?)?;
    let definition = map_run.processor_definition.clone()?;
    Some(ChildRun {
        definition,
        context: asl::Context {
            execution_arn: child.arn.clone(),
            execution_name: child.name.clone(),
            // The state machine the CHILD ran, which is the processor the Map Run
            // executed: the ARN every report of this execution names for it.
            state_machine_arn: child.executed_state_machine_arn(),
            state_machine_name: machine.name.clone(),
            role_arn: machine.role_arn.clone(),
            // A child workflow execution is redriven with the parent that started it,
            // so its own record counts none of its own.
            redrive_count: 0,
            // Whether the child runs as an EXPRESS workflow, which its own execution ARN
            // carries ([`super::child_execution_arn`]): "the execution type [...] its
            // child workflow executions run as" decided that when the run started it.
            express: runs_as_express(&child.arn),
        },
    })
}

/// Whether the execution `arn` names runs as an EXPRESS workflow: the resource type a
/// child workflow execution of that type is minted under
/// ([`super::EXPRESS_EXECUTION_RESOURCE`]).
fn runs_as_express(arn: &str) -> bool {
    ::service_common::arn::parse(arn).is_some_and(|parsed| {
        parsed
            .resource
            .split(':')
            .next()
            .is_some_and(|kind| kind == super::EXPRESS_EXECUTION_RESOURCE)
    })
}
