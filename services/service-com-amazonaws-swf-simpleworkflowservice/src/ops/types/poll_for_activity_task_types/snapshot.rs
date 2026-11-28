// SPDX-License-Identifier: CC0-1.0

//! The input of `PollForActivityTask`, as the published model snapshot declares it.
//!
//! Its sibling [`super::overlay`] declares the answer, the one shape of this generated
//! path that AWS states differently from the snapshot.
#![allow(unused_imports)]

use super::super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-swf-simpleworkflowservice.json");

#[smithy_macros::smithy(shape = "com.amazonaws.swf#PollForActivityTaskInput")]
#[derive(Debug, Clone, Default)]
pub struct PollForActivityTaskInput {
    pub domain: String,
    pub task_list: TaskList,
    pub identity: Option<String>,
}
