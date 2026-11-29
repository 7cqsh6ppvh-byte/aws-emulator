// SPDX-License-Identifier: CC0-1.0

//! The test-case executions of an instance: the records a listing of them pages over, the
//! filters it applies, and the status values this service accepts for one.
//!
//! One concern, so one file. The store is keyed by execution id on the instance the
//! executions belong to, the same way every other resource that lives inside an instance is
//! kept, so an instance's delete drops its executions with it. `StartTestCaseExecution` —
//! still a scaffold of its own — is what writes a record here; until it does, an instance
//! holds none and a listing of a resolved instance reports an empty page, which is what its
//! store says.
//!
//! The accepted STATUS set is this module's other half, and it is wider than the model's own
//! enum: see [`TEST_CASE_EXECUTION_STATUS_VALUES`].

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::ops::types::TestCaseExecution;

use super::{to_date_time, InstanceRecord};

/// The `TestCaseExecutionStatus` values this service accepts and enumerates, in the order it
/// enumerates them.
///
/// The model's own enum carries five
/// (`smithy_query(query="shape",shape="TestCaseExecutionStatus")` -> INITIATED, PASSED,
/// FAILED, IN_PROGRESS, STOPPED), and the recorded refusal of an off-set value enumerates SIX
/// — these — so the on-disk enum is stale against the service's wire and `PROCESSING` is a
/// value a caller may filter by. The set is stated here, once, because it is both what the
/// filter accepts and what the refusal of a value outside it enumerates: a request carrying
/// one of these reaches the listing, and any other value is refused in the validation envelope
/// quoting this very list.
pub const TEST_CASE_EXECUTION_STATUS_VALUES: &[&str] = &[
    "IN_PROGRESS",
    "INITIATED",
    "STOPPED",
    "PASSED",
    "PROCESSING",
    "FAILED",
];

/// Whether `value` is one of the statuses this service accepts
/// ([`TEST_CASE_EXECUTION_STATUS_VALUES`]). Compared exactly: the model's enum values are
/// upper-case tokens and a differently-cased spelling is a different value.
#[must_use]
pub fn is_test_case_execution_status(value: &str) -> bool {
    TEST_CASE_EXECUTION_STATUS_VALUES.contains(&value)
}

/// The page size `ListTestCaseExecutions` uses when the caller sends no `MaxResults`: its
/// page-size member documents no default
/// (`smithy_query(query="operation",operation="ListTestCaseExecutions")` -> "The maximum
/// number of results to return per page."), so the modelled maximum of the shape it targets
/// stands in (`MaxResult100` -> range 1..100).
pub const LIST_TEST_CASE_EXECUTIONS_DEFAULT_PAGE_SIZE: usize = 100;

/// One test-case execution of an instance, as this service records it.
#[derive(Debug, Clone)]
pub struct TestCaseExecutionRecord {
    /// `TestCaseExecutionId`: this execution's identifier, and this record's key in the
    /// instance.
    pub id: String,
    /// `TestCaseId`: the test case this execution ran.
    pub test_case_id: String,
    /// The name of that test case, which a listing filters by (`TestCaseName`) and no output
    /// member reports.
    pub test_case_name: String,
    /// The execution's status, one of [`TEST_CASE_EXECUTION_STATUS_VALUES`].
    pub status: String,
    /// When the execution started — the instant both time filters compare against.
    pub started_at: SystemTime,
    /// When it finished, for an execution that has.
    pub ended_at: Option<SystemTime>,
    /// The execution's tags, in deterministic order.
    pub tags: BTreeMap<String, String>,
}

impl TestCaseExecutionRecord {
    /// This record as the modelled summary a listing reports.
    #[must_use]
    pub fn to_summary(&self) -> TestCaseExecution {
        TestCaseExecution {
            start_time: Some(to_date_time(self.started_at)),
            end_time: self.ended_at.map(to_date_time),
            test_case_execution_id: Some(self.id.clone()),
            test_case_id: Some(self.test_case_id.clone()),
            test_case_execution_status: Some(self.status.clone()),
            tags: super::tags_out(&self.tags),
        }
    }
}

/// The filters a listing of test-case executions narrows an instance's records by, as the
/// request carried them.
///
/// Every member is optional and each is applied independently, so a request that carries none
/// pages over every execution of the instance.
#[derive(Debug, Default, Clone, Copy)]
pub struct TestCaseExecutionFilters<'a> {
    /// `TestCaseId`: keep only the executions of that test case.
    pub test_case_id: Option<&'a str>,
    /// `TestCaseName`: keep only the executions of the test case with that name.
    pub test_case_name: Option<&'a str>,
    /// `StartTime`, in epoch milliseconds: keep only the executions that started AFTER this
    /// instant, as that member documents ("Filter executions that started after this time").
    pub started_after: Option<i64>,
    /// `EndTime`, in epoch milliseconds: keep only the executions that started BEFORE this
    /// instant, as that member documents ("Filter executions that started before this time").
    pub started_before: Option<i64>,
    /// `Status`: keep only the executions in that status.
    pub status: Option<&'a str>,
}

impl InstanceRecord {
    /// This instance's test-case executions that `filters` keeps, each paired with its
    /// execution id as the pagination key, in ascending id order.
    ///
    /// A pure read of the store: the page a listing reports is cut out of this by
    /// [`super::paginate`], and nothing here changes what a later caller sees.
    #[must_use]
    pub fn test_case_execution_entries(
        &self,
        filters: TestCaseExecutionFilters<'_>,
    ) -> Vec<(String, TestCaseExecution)> {
        self.test_case_executions
            .iter()
            .filter(|(_, record)| {
                filters
                    .test_case_id
                    .is_none_or(|wanted| record.test_case_id == wanted)
                    && filters
                        .test_case_name
                        .is_none_or(|wanted| record.test_case_name == wanted)
                    && filters.status.is_none_or(|wanted| record.status == wanted)
                    && filters
                        .started_after
                        .is_none_or(|after| epoch_milliseconds(record.started_at) > after)
                    && filters
                        .started_before
                        .is_none_or(|before| epoch_milliseconds(record.started_at) < before)
            })
            .map(|(id, record)| (id.clone(), record.to_summary()))
            .collect()
    }
}

/// `at` as the epoch milliseconds the modelled `EpochMilliseconds` filters are expressed in.
fn epoch_milliseconds(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accepted set is the model's five plus the one the recorded refusal enumerates, and
    /// nothing else: a value of another spelling, or of another case, is not one of them.
    #[test]
    fn the_accepted_status_set_is_the_recorded_one() {
        for accepted in [
            "INITIATED",
            "PASSED",
            "FAILED",
            "IN_PROGRESS",
            "STOPPED",
            "PROCESSING",
        ] {
            assert!(
                is_test_case_execution_status(accepted),
                "case {accepted:?}: expected accepted, got refused"
            );
        }
        for refused in ["FINISHED", "processing", "In_Progress", "", "COMPLETED"] {
            assert!(
                !is_test_case_execution_status(refused),
                "case {refused:?}: expected refused, got accepted"
            );
        }
        assert_eq!(
            TEST_CASE_EXECUTION_STATUS_VALUES.len(),
            6,
            "the accepted set has six members, got {TEST_CASE_EXECUTION_STATUS_VALUES:?}"
        );
    }
}
