// SPDX-License-Identifier: CC0-1.0

//! Which state machines have execution DATA included in what they report, as a walk
//! asks it.
//!
//! "Determines whether execution data is included in your log": a state machine's
//! `loggingConfiguration` decides whether the documents an execution was handed and
//! produced travel out of the service with the records of that execution. The service
//! answers that question about its OWN writing too — the cause it GENERATES for a
//! failed run-a-job child is the child's execution report, and the input the child was
//! handed is part of that report ([`super::integration::jobs::RunAJob::outcome_of`]) —
//! so a state machine configured for no execution data gets a cause with the data
//! redacted, in its history, its failure and its log alike.
//!
//! The state machines live in this service's own store, which the walk cannot read — it
//! runs on a blocking thread with no store locked — so the question is handed to it as
//! a closure over the engine the operation holds
//! ([`super::integration::LoggedExecutionData`]), exactly as the workflow type of a
//! nested execution's child is ([`super::express_machines`]).

use ::std::sync::Arc;

use super::integration::LoggedExecutionData;

/// What answers whether the state machine an ARN names has execution data included in
/// what it reports, over this service's own store; `None` for an engine carrying no
/// store of this service, where there is nothing to ask.
pub fn logged_execution_data<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> Option<LoggedExecutionData> {
    super::service_state(&**engine)?;
    let engine = Arc::clone(engine);
    Some(Arc::new(move |arn: &str| {
        super::service_state(&*engine)
            .is_some_and(|state| state.lock().logs_execution_data(arn))
    }))
}
