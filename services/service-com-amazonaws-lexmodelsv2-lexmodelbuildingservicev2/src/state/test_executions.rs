// SPDX-License-Identifier: CC0-1.0

//! The test set executions this control plane holds, and what `ListTestExecutions` serves
//! out of them.
//!
//! One record per execution, keyed by the `testExecutionId` it carries. Every member a
//! listing entry reports is read off that record ([`TestExecution::summary`]) — the test set
//! the execution ran, the name that set carried when it started, the target it ran against,
//! the API mode and the modality it was started with, its status, and the instants it was
//! created and last updated at — so a listing states what the store holds and nothing a
//! read invented.
//!
//! The records are written by the operation that STARTS an execution, which is still a
//! scaffold in this emulator (`src/ops/start_test_execution.rs` answers HTTP 501, tracked by
//! its own stub issue): running a test set means driving the recorded conversations against
//! a bot through the Amazon Lex runtime, which this control plane cannot do, so no execution
//! is recorded here until that is served. An account that has started none is exactly the
//! account the listing answers for today — it holds no execution, so it lists none — and the
//! listing needs no change once the start is served, because it already reports whatever
//! this map holds.
//!
//! The map is therefore bounded by that writer: an execution exists only where one was
//! started, and no read adds one.

use super::*;
use crate::ops::types::{TestExecutionSummary, TestExecutionTarget};

/// Every member of the modelled `TestExecutionSortAttribute` enum
/// (`smithy_query(query="shape",shape="TestExecutionSortAttribute")`), which is what
/// `ListTestExecutions` may be asked to sort by. The first is the attribute a listing that
/// asks for no order is returned in.
pub const TEST_EXECUTION_SORT_ATTRIBUTES: [&str; 2] = ["TestSetName", "CreationDateTime"];

/// A test set execution, as the start recorded it and the test-execution reads serve it.
#[derive(Debug, Clone)]
pub struct TestExecution {
    pub test_execution_id: String,
    /// The test set the execution ran, and the name that set carried when it was started:
    /// a listing reports both, and the name is held beside the id because an execution
    /// states the set it ran as it ran it.
    pub test_set_id: String,
    pub test_set_name: String,
    /// The bot the execution ran against, exactly as the start specified it.
    pub target: TestExecutionTarget,
    pub api_mode: String,
    /// The modality the start asked for — `None` where it asked for none, which is not the
    /// same as a modality this service chose.
    pub test_execution_modality: Option<String>,
    pub test_execution_status: String,
    pub creation_date_time: SystemTime,
    pub last_updated_date_time: SystemTime,
}

impl TestExecution {
    /// This execution as a `ListTestExecutions` summary entry.
    #[must_use]
    pub fn summary(&self) -> TestExecutionSummary {
        TestExecutionSummary {
            test_execution_id: Some(self.test_execution_id.clone()),
            creation_date_time: Some(to_date_time(self.creation_date_time)),
            last_updated_date_time: Some(to_date_time(self.last_updated_date_time)),
            test_execution_status: Some(self.test_execution_status.clone()),
            test_set_id: Some(self.test_set_id.clone()),
            test_set_name: Some(self.test_set_name.clone()),
            target: Some(self.target.clone()),
            api_mode: Some(self.api_mode.clone()),
            test_execution_modality: self.test_execution_modality.clone(),
        }
    }
}
