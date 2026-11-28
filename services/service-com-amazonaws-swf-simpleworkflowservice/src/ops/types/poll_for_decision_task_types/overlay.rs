// SPDX-License-Identifier: CC0-1.0

//! The decision task this operation answers with, as AWS carries it on the wire: the
//! members that identify a task are OPTIONAL, because the documented empty result of an
//! idle long poll leaves each of them out.
//!
//! The snapshot in this crate's `smithy-model/` is kept EXACTLY as the upstream update
//! wrote it, so this shape is declared HERE rather than in [`super::snapshot`] —
//! generated, like every modelled shape in this crate, from the small overlay model
//! `smithy-model/local-additions.json`, which restates it member for member against the
//! snapshot's own targets and constraint traits, dropping `@required` from the two members
//! a task-less answer has no value for (see `smithy-model/LOCAL-ADDITIONS.md`). Nothing
//! about the wire is hand-written: a member the handler fills is serialized, one it leaves
//! unset is absent.
//!
//! WHICH members an answer carries is not decided here: the handler fills every one of
//! them for a task it hands over, and none of them for the empty result.
#![allow(unused_imports)]

use super::super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The answer of `PollForDecisionTask`: a task handed over, or the documented empty
/// result.
#[smithy_macros::smithy(shape = "com.amazonaws.swf#DecisionTask")]
#[derive(Debug, Clone, Default)]
pub struct PollForDecisionTaskOutput {
    pub task_token: String,
    pub started_event_id: i64,
    pub workflow_execution: Option<WorkflowExecution>,
    pub workflow_type: Option<WorkflowType>,
    pub events: Vec<HistoryEvent>,
    pub next_page_token: Option<String>,
    pub previous_started_event_id: i64,
}
