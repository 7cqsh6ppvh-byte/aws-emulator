// SPDX-License-Identifier: CC0-1.0

//! The test sets this control plane holds: what a test-set import creates, and what
//! `DescribeTestSet`, `ListTestSets`, `ListTestSetRecords` and `UpdateTestSet` read back.
//!
//! `StartImport` with a `testSetImportResourceSpecification` "starts importing a test set",
//! so an import that completes has to leave the test set behind: the record written here is
//! the very record those four operations serve, and its turns are the rows of the CSV the
//! import read (see [`super::test_set_records`]).
//!
//! A test set starts [`TEST_SET_STATUS_IMPORTING`] — the status of a set Amazon Lex is
//! still importing — and the [`TEST_SET_STATUS_READY`] the clock owes falls due
//! [`TEST_SET_BECOMES_READY_AFTER`] later, materialised by the next read exactly as an
//! import job's own terminal status is (see [`super::imports`]): the two fall due together,
//! so a client that polls the import to `Completed` finds the set it created ready.
//!
//! The map is BOUNDED by [`TEST_SETS_PER_ACCOUNT_QUOTA`]: an import that would create one
//! past it reports the quota as the reason it could not be completed, so a caller cannot
//! grow this store without end.

use std::collections::HashMap;

use super::*;
use crate::ops::types::{
    TestSetImportResourceSpecification, TestSetStorageLocation, TestSetSummary, TestSetTurnRecord,
};

/// `TestSetStatus` members this crate names. The full modelled set is
/// `smithy_query(query="shape",shape="TestSetStatus")`:
/// Importing | PendingAnnotation | Deleting | ValidationError | Ready. AWS documents this
/// one as the status of a test set Amazon Lex is still importing.
pub const TEST_SET_STATUS_IMPORTING: &str = "Importing";
/// See [`TEST_SET_STATUS_IMPORTING`]: the status of a test set that can be used, which is
/// what a completed import leaves behind.
pub const TEST_SET_STATUS_READY: &str = "Ready";

/// Every member of the modelled `TestSetModality` enum
/// (`smithy_query(query="shape",shape="TestSetModality")`), which is what a refusal tells a
/// caller it may send instead.
pub const TEST_SET_MODALITIES: [&str; 2] = ["Text", "Audio"];

/// Every member of the modelled `TestSetSortAttribute` enum
/// (`smithy_query(query="shape",shape="TestSetSortAttribute")`), which is what `ListTestSets`
/// may be asked to sort by.
pub const TEST_SET_SORT_ATTRIBUTES: [&str; 2] = ["TestSetName", "LastUpdatedDateTime"];

/// How long after the import that created it a test set becomes [`TEST_SET_STATUS_READY`].
///
/// The same span the import job itself settles in ([`IMPORT_SETTLES_AFTER`]), for the same
/// reason: AWS documents the transition but not its duration, so the span is CHOSEN,
/// non-zero — a caller that reads the set straight back still observes it importing — and
/// short enough that a client polling for it moves on quickly. The two are the SAME span, so
/// the job that reports the set and the set itself become usable at one instant. Nothing
/// sleeps for it: the due instant is stored and the status is materialised by the next read.
pub const TEST_SET_BECOMES_READY_AFTER: Duration = IMPORT_SETTLES_AFTER;

/// How many test sets this account holds.
///
/// A CHOSEN bound — AWS publishes a test-set quota per account but this model states none —
/// and the one that keeps the store from growing without end: an import that would create a
/// test set past it reports the quota rather than writing one.
pub const TEST_SETS_PER_ACCOUNT_QUOTA: usize = 100;

/// How Amazon Lex V2 names a test set in a message about a name that is already in use. See
/// [`name_already_exists`].
pub const TEST_SET_RESOURCE_LABEL: &str = "Test Set";

/// A test set, as an import created it and the test-set reads serve it.
#[derive(Debug, Clone)]
pub struct TestSet {
    pub test_set_id: String,
    pub test_set_name: String,
    pub description: Option<String>,
    pub modality: String,
    pub status: String,
    pub role_arn: String,
    /// Where the test set is stored, exactly as the import specified it: one read reports it
    /// back, so what a caller asked for is what every later read states.
    pub storage_location: TestSetStorageLocation,
    /// The turns the imported file carried, in the order it laid them out. `numTurns` is
    /// their count, and `ListTestSetRecords` serves them.
    pub records: Vec<TestSetTurnRecord>,
    /// The tags the import asked for. "You can only add tags when you import/generate a new
    /// test set", so nothing but the import writes them.
    pub tags: Option<HashMap<String, String>>,
    pub creation_date_time: SystemTime,
    pub last_updated_date_time: SystemTime,
    /// The transition the clock owes this test set. `None` once it has reached a status
    /// nothing further is owed from.
    pub pending_status: Option<PendingJobStatus>,
}

impl TestSet {
    /// The test set an import creates: importing from the call that read the file, with the
    /// `Ready` the clock owes due [`TEST_SET_BECOMES_READY_AFTER`] later.
    ///
    /// Every member comes from the SPECIFICATION the import carried (the name, the
    /// description, the role, the storage location, the modality and the tags are the
    /// request's) or from the file it read (the turns), so nothing here is invented.
    #[must_use]
    pub fn imported(
        test_set_id: String,
        specification: &TestSetImportResourceSpecification,
        records: Vec<TestSetTurnRecord>,
        now: SystemTime,
    ) -> Self {
        let mut test_set = Self {
            test_set_id,
            test_set_name: specification.test_set_name.clone(),
            description: specification.description.clone(),
            modality: specification.modality.clone(),
            status: TEST_SET_STATUS_IMPORTING.to_string(),
            role_arn: specification.role_arn.clone(),
            storage_location: specification.storage_location.clone(),
            records,
            tags: specification.test_set_tags.clone(),
            creation_date_time: now,
            last_updated_date_time: now,
            pending_status: None,
        };
        test_set.pending_status = Some(PendingJobStatus {
            status: TEST_SET_STATUS_READY.to_string(),
            due: Instant::now() + TEST_SET_BECOMES_READY_AFTER,
            due_at: now + TEST_SET_BECOMES_READY_AFTER,
            failure_reasons: Vec::new(),
        });
        test_set
    }

    /// How many turns this test set holds, as `numTurns` reports it.
    #[must_use]
    pub fn num_turns(&self) -> i32 {
        i32::try_from(self.records.len()).unwrap_or(i32::MAX)
    }

    /// Apply the status transition the clock has already made due, if any — the same
    /// contract as [`Import::settle`]. The instant the set was last updated moves to the
    /// instant that transition fell due, because that transition is what updated it.
    pub fn settle(&mut self) {
        let Some(pending) = self.pending_status.take() else {
            return;
        };
        if Instant::now() >= pending.due {
            self.status = pending.status;
            self.last_updated_date_time = pending.due_at;
        } else {
            self.pending_status = Some(pending);
        }
    }

    /// This test set as a `ListTestSets` summary entry.
    #[must_use]
    pub fn summary(&self) -> TestSetSummary {
        TestSetSummary {
            test_set_id: Some(self.test_set_id.clone()),
            test_set_name: Some(self.test_set_name.clone()),
            description: self.description.clone(),
            modality: Some(self.modality.clone()),
            status: Some(self.status.clone()),
            role_arn: Some(self.role_arn.clone()),
            num_turns: Some(self.num_turns()),
            storage_location: Some(self.storage_location.clone()),
            creation_date_time: Some(to_date_time(self.creation_date_time)),
            last_updated_date_time: Some(to_date_time(self.last_updated_date_time)),
        }
    }
}

impl ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State {
    /// Mint an unused `testSetId`, from the same counter and in the same `[0-9a-zA-Z]{10}`
    /// space [`Self::mint_bot_id`] draws from, checked against the stored test sets before
    /// it is handed out.
    pub fn mint_test_set_id(&mut self) -> String {
        loop {
            self.id_seq += 1;
            let candidate = render_id(self.id_seq);
            if !self.test_sets.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// The stored test set the id names, with any due status transition applied first — the
    /// same contract as [`Self::settled_import`].
    pub fn settled_test_set(&mut self, test_set_id: &str) -> Option<&TestSet> {
        let test_set = self.test_sets.get_mut(test_set_id)?;
        test_set.settle();
        Some(test_set)
    }

    /// The same, for the one operation that CHANGES what it reads back
    /// (`UpdateTestSet`): the transition the clock owed is applied before the update, so an
    /// update never reports a status the clock had already moved on from.
    pub fn settled_test_set_mut(&mut self, test_set_id: &str) -> Option<&mut TestSet> {
        let test_set = self.test_sets.get_mut(test_set_id)?;
        test_set.settle();
        Some(test_set)
    }

    /// Apply every due test-set transition, so a listing reports the same status a
    /// per-test-set read would.
    pub fn settle_test_sets(&mut self) {
        for test_set in self.test_sets.values_mut() {
            test_set.settle();
        }
    }

    /// Whether another test set already carries `name`, which is the conflict the import's
    /// merge strategy decides. The test set with `except` is not in the way of itself.
    pub fn test_set_named(&self, name: &str, except: Option<&str>) -> Option<String> {
        self.test_sets
            .values()
            .find(|test_set| {
                test_set.test_set_name == name
                    && except.is_none_or(|except| test_set.test_set_id != except)
            })
            .map(|test_set| test_set.test_set_id.clone())
    }

    /// Create the test set an import defines out of the turns it read, and answer what the
    /// job reports for it — or the reasons the import failed, with nothing written.
    ///
    /// "The name of the test set" has to identify one set, so a set already carrying the
    /// name the import asks for is the conflict the merge strategy decides: under
    /// [`MERGE_STRATEGY_FAIL_ON_CONFLICT`] "existing resources are not overwritten and the
    /// import fails", and under [`MERGE_STRATEGY_OVERWRITE`] the imported file replaces what
    /// that set held, keeping its identifier.
    pub fn import_test_set(
        &mut self,
        specification: &TestSetImportResourceSpecification,
        records: Vec<TestSetTurnRecord>,
        merge_strategy: &str,
        now: SystemTime,
    ) -> Result<ImportedResource, Vec<String>> {
        let replaced = self.test_set_named(&specification.test_set_name, None);
        if replaced.is_some() && merge_strategy == MERGE_STRATEGY_FAIL_ON_CONFLICT {
            return Err(vec![test_set_conflict_reason(&specification.test_set_name)]);
        }
        if replaced.is_none() && self.test_sets.len() >= TEST_SETS_PER_ACCOUNT_QUOTA {
            return Err(vec![test_sets_quota_reason()]);
        }
        let test_set_id = match &replaced {
            // "Existing resources are overwritten": the set that carries the name keeps its
            // identifier, and the file the import read replaces the turns it held.
            Some(existing) => existing.clone(),
            None => self.mint_test_set_id(),
        };
        let test_set = TestSet::imported(test_set_id.clone(), specification, records, now);
        let imported = ImportedResource {
            resource_id: test_set.test_set_id.clone(),
            resource_name: test_set.test_set_name.clone(),
        };
        self.test_sets.insert(test_set_id, test_set);
        Ok(imported)
    }
}

/// Why an import under [`MERGE_STRATEGY_FAIL_ON_CONFLICT`] failed: a test set already
/// carries the name the import asked for, and that strategy does not overwrite it.
fn test_set_conflict_reason(name: &str) -> String {
    format!(
        "{}. Use the {MERGE_STRATEGY_OVERWRITE} merge strategy to replace it, or import \
         under another name.",
        name_already_exists(TEST_SET_RESOURCE_LABEL, name)
    )
}

/// Why an import that would create a test set past the account's quota failed.
fn test_sets_quota_reason() -> String {
    format!(
        "You have reached the quota of {TEST_SETS_PER_ACCOUNT_QUOTA} test sets for this \
         account; delete a test set or request a quota increase."
    )
}
