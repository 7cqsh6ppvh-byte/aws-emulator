// SPDX-License-Identifier: CC0-1.0

//! The input of `PollForDecisionTask`, as the published model snapshot declares it.
//!
//! Its sibling [`super::overlay`] declares the answer, the one shape of this generated
//! path that AWS states differently from the snapshot.
#![allow(unused_imports)]

use super::super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-swf-simpleworkflowservice.json");

#[smithy_macros::smithy(shape = "com.amazonaws.swf#PollForDecisionTaskInput")]
#[derive(Debug, Clone, Default)]
pub struct PollForDecisionTaskInput {
    pub domain: String,
    pub task_list: TaskList,
    pub identity: Option<String>,
    pub next_page_token: Option<String>,
    pub maximum_page_size: i32,
    pub reverse_order: bool,
    pub start_at_previous_started_event: bool,
}
