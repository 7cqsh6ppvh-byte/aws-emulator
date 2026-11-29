// SPDX-License-Identifier: CC0-1.0

//! The ID mapping JOBS an ID mapping workflow has been run with, and the ID MAPPING
//! TABLE those runs produce.
//!
//! An ID mapping job is a run of an ID mapping workflow: `StartIdMappingJob` mints the
//! modelled `jobId`, persists the job against the workflow it runs, and the job's
//! lifecycle is then clock-driven — `QUEUED` -> `RUNNING` -> a terminal status — exactly
//! as a matching job's is, through the one implementation every job of this service
//! shares ([`materialize_job_due`]). WHEN the terminal status is reported is owed to the
//! clock; WHICH status it is, with the `IdMappingJobMetrics` it counted and the failure
//! reason it gives, is the outcome of the run [`super::id_mapping_run`] performed.
//!
//! What such a run resolves is the workflow's ID MAPPING TABLE: "the `TARGET` contains a
//! configuration of `targetId` which all `sourceIds` will resolve to"
//! (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`), so the table
//! holds, per mapped source record, the target record it resolves to and the rule that
//! mapped it. It is persisted per workflow because a run's `jobType` is defined against
//! what earlier runs already mapped — an `INCREMENTAL` run processes "only new or
//! changed data \[…\] since the last job run" while a `BATCH` run processes "all data
//! \[…\] regardless of previous job runs"
//! (`smithy_query(query="operation",operation="StartIdMappingJob")`) — and because the
//! `newMapped*` and `mapped*Removed` metrics are counted from the difference between
//! what the table held and what it holds.

use std::collections::BTreeMap;

use super::*;
use crate::ops::types::{IdMappingJobMetrics, IdMappingJobOutputSource};

/// The `JobType` values, as `smithy_query(query="shape",shape="JobType")` gives them:
/// `BATCH | INCREMENTAL | DELETE_ONLY`.
///
/// A job's type is one of these strings and nothing else; a start that named none runs
/// with the one [`default_job_type`] resolves from the workflow.
pub mod job_type {
    pub const BATCH: &str = "BATCH";
    pub const INCREMENTAL: &str = "INCREMENTAL";
    pub const DELETE_ONLY: &str = "DELETE_ONLY";
}

/// Why an ID mapping job whose run left no outcome behind is `FAILED`, reported on the
/// modelled `ErrorDetails$errorMessage`.
///
/// The run is performed by the start that admitted the job
/// ([`super::id_mapping_run::perform`]) and its outcome is recorded against the job
/// record, so a job without one is a run that never finished: the request performing it
/// was dropped before it could record anything. The job is then failed once
/// [`RUN_OUTCOME_GRACE`] has passed, rather than left in progress for ever holding its
/// workflow's run slot.
pub const ID_MAPPING_JOB_RUN_INCOMPLETE_MESSAGE: &str =
    "The ID mapping job's run did not complete, so no ID mapping output was produced \
     and no records were counted.";

/// One run of an ID mapping workflow as this service persists it.
///
/// Every timestamp is epoch MILLISECONDS, the same precision [`now`] truncates to, so a
/// stored instant both compares against the clock and round-trips through the modelled
/// `Timestamp` members unchanged.
#[derive(Debug, Clone)]
pub struct IdMappingJob {
    /// The `jobId` minted when the job was started: 32 lowercase hex characters, as the
    /// modelled `JobId` (`^[a-f0-9]{32}$`) requires. See [`new_job_id`].
    pub job_id: String,
    /// The workflow this job runs, i.e. the `workflowName` the start call named,
    /// reduced to the key the store holds that workflow under.
    pub workflow_name: String,
    /// One of [`job_status`].
    pub status: String,
    /// `startTime`: the instant the job was started, in epoch milliseconds.
    pub start_time: i64,
    /// `endTime`: set only once the status is terminal.
    pub end_time: Option<i64>,
    /// `errorDetails.errorMessage`: set only on a `FAILED` job.
    pub error_message: Option<String>,
    /// The instant the next status transition becomes due, while one is owed.
    pub next_transition_at: Option<i64>,
    /// `jobType`: the type this job RUNS with — the one the start asked for, else the
    /// one the workflow's configuration makes the default ([`default_job_type`]).
    pub job_type: String,
    /// `outputSourceConfig`: the override the START carried, and `None` when it carried
    /// none. Stored as the caller supplied it, because it is what both this job's own
    /// answer and a later `GetIdMappingJob` report; where the run WRITES is resolved
    /// from it, falling back to the workflow's own output source.
    pub output_source_config: Option<Vec<IdMappingJobOutputSource>>,
    /// What this job's RUN produced — the terminal status the work reached, the records
    /// it counted and the reason a failed run gives — or `None` while the run is still
    /// in flight.
    pub outcome: Option<JobOutcome<IdMappingJobMetrics>>,
}

impl IdMappingJob {
    /// Apply every status transition the clock has ALREADY made due at `now` (epoch
    /// milliseconds), as [`materialize_job_due`] defines them for every job this
    /// service runs.
    pub fn materialize_due(&mut self, now: i64) {
        let reached = self
            .outcome
            .as_ref()
            .map(|outcome| (outcome.status.clone(), outcome.error_message.clone()));
        materialize_job_due(
            JobProgress {
                status: &mut self.status,
                end_time: &mut self.end_time,
                error_message: &mut self.error_message,
                next_transition_at: &mut self.next_transition_at,
            },
            now,
            reached,
            ID_MAPPING_JOB_RUN_INCOMPLETE_MESSAGE,
        );
    }

    /// The `IdMappingJobMetrics` this job REPORTS: what its run counted, once the job
    /// has reached the terminal status that run produced.
    ///
    /// A job that is still `QUEUED` or `RUNNING` reports none — the counts belong to a
    /// finished run, and a job whose run could not read its input at all finished
    /// without counting anything, so that job reports none either.
    pub fn reported_metrics(&self) -> Option<IdMappingJobMetrics> {
        if !is_terminal_job_status(&self.status) {
            return None;
        }
        self.outcome
            .as_ref()
            .and_then(|outcome| outcome.metrics.clone())
    }

    /// True while this job holds its workflow's single run slot: any status that is not
    /// terminal.
    ///
    /// This is what `StartIdMappingJob` refuses a concurrent start on (the "Workflow is
    /// currently running" conflict `ConflictException`'s own doc names), and what the
    /// [`MAX_JOBS_PER_WORKFLOW`] retention never drops.
    pub fn is_in_progress(&self) -> bool {
        !is_terminal_job_status(&self.status)
    }
}

impl WorkflowJob for IdMappingJob {
    fn job_id(&self) -> &str {
        &self.job_id
    }

    fn workflow_name(&self) -> &str {
        &self.workflow_name
    }

    fn start_time(&self) -> i64 {
        self.start_time
    }

    fn in_progress(&self) -> bool {
        self.is_in_progress()
    }

    fn materialize(&mut self, now: i64) {
        self.materialize_due(now);
    }
}

/// The `jobType` a start that named none runs with.
///
/// The model states the rule on the member itself: `INCREMENTAL` "is the default value
/// if the CreateIdMappingWorkflow API is configured with an incrementalRunConfig", and
/// `BATCH` "is the default value if the CreateIdMappingWorkflow API isn't configured
/// with an incrementalRunConfig"
/// (`smithy_query(query="operation",operation="StartIdMappingJob")`). So the workflow's
/// own configuration decides it, never this service.
pub fn default_job_type(workflow: &IdMappingWorkflow) -> &'static str {
    if workflow.incremental_run_config.is_some() {
        job_type::INCREMENTAL
    } else {
        job_type::BATCH
    }
}

/// One entry of a workflow's ID mapping table: the target record one source record
/// resolves to, and the rule that mapped it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdMapping {
    /// The `inputSourceARN` of the `SOURCE` input source the mapped record came from.
    pub source_namespace: String,
    /// That record's identity inside the workflow: the value of its schema mapping's
    /// `UNIQUE_ID` attribute.
    pub source_id: String,
    /// The `inputSourceARN` of the `TARGET` input source the record resolves to.
    pub target_namespace: String,
    /// The target record's `UNIQUE_ID` value, i.e. the `targetId` the source id
    /// resolves to.
    pub target_id: String,
    /// `Rule$ruleName` of the rule that mapped the two records.
    pub rule_name: String,
}

/// A workflow's ID mapping table: the mapping of each mapped source record, keyed by
/// that record's `(sourceNamespace, sourceId)`.
///
/// Keyed by the SOURCE record because "all `sourceIds` will resolve to" one `targetId`
/// (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`): a source record
/// has at most one mapping, so re-resolving it replaces that mapping rather than adding
/// a second one, and the namespace is part of the key because the same id in two source
/// namespaces is two records.
pub type IdMappingTable = BTreeMap<(String, String), IdMapping>;

/// How many mappings the store holds for ONE ID mapping workflow, past which a run
/// fails rather than storing a part of its table.
///
/// AWS publishes no such limit; this is the emulator's own bound on the one collection a
/// caller can grow without creating a resource, and it is self-healing in two ways: a
/// `BATCH` run REPLACES the table rather than adding to it, and
/// `DeleteIdMappingWorkflow` releases it
/// ([`ComAmazonawsEntityresolutionAwsveniceserviceState::release_id_mapping_table`]).
/// The run's own input is bounded well above it
/// ([`super::matching_run::MAX_RUN_RECORDS`]), so a run that resolves more than this is
/// reported as the stated reason it failed rather than quietly truncated.
pub const MAX_ID_MAPPINGS_PER_WORKFLOW: usize = 2_000;

impl ComAmazonawsEntityresolutionAwsveniceserviceState {
    /// Materialise the clock-owed transitions of the ID mapping job named by
    /// `(workflow_name, job_id)` and hand it back. See [`job_of_mut`].
    pub fn id_mapping_job_mut(
        &mut self,
        workflow_name: &str,
        job_id: &str,
        now: i64,
    ) -> Option<&mut IdMappingJob> {
        job_of_mut(&mut self.id_mapping_jobs, workflow_name, job_id, now)
    }

    /// Every ID mapping job OF ONE WORKFLOW, in `jobId` order, with its clock-owed
    /// transitions materialised. See [`jobs_of_mut`].
    pub fn id_mapping_jobs_of_mut(
        &mut self,
        workflow_name: &str,
        now: i64,
    ) -> impl Iterator<Item = &mut IdMappingJob> {
        jobs_of_mut(&mut self.id_mapping_jobs, workflow_name, now)
    }

    /// Drop `workflow_name`'s oldest finished ID mapping jobs until it holds at most
    /// `retain` of them, and report how many were dropped. See
    /// [`retain_newest_jobs_of`].
    pub fn retain_newest_id_mapping_jobs(
        &mut self,
        workflow_name: &str,
        retain: usize,
    ) -> usize {
        retain_newest_jobs_of(&mut self.id_mapping_jobs, workflow_name, retain)
    }

    /// Remove EVERY ID mapping job of `workflow_name`, in progress or not, and report
    /// how many were removed. See [`remove_jobs_of_workflow`].
    pub fn remove_id_mapping_jobs_of(&mut self, workflow_name: &str) -> usize {
        remove_jobs_of_workflow(&mut self.id_mapping_jobs, workflow_name)
    }

    /// The ID mapping table `workflow_name`'s runs have produced so far, empty for a
    /// workflow no run has mapped anything for.
    pub fn id_mapping_table(&self, workflow_name: &str) -> IdMappingTable {
        self.id_mapping_tables
            .get(workflow_name)
            .cloned()
            .unwrap_or_default()
    }

    /// Record `table` as `workflow_name`'s ID mapping table, i.e. what its runs have
    /// resolved so far.
    ///
    /// A workflow left with no mapping drops its (now empty) entry, so the map stays
    /// bounded by the workflows that actually hold a mapping.
    pub fn store_id_mapping_table(&mut self, workflow_name: &str, table: IdMappingTable) {
        if table.is_empty() {
            self.id_mapping_tables.remove(workflow_name);
            return;
        }
        self.id_mapping_tables
            .insert(workflow_name.to_string(), table);
    }

    /// Forget the whole ID mapping table of `workflow_name`.
    ///
    /// The table belongs to the workflow its runs mapped, so deleting the workflow
    /// releases it — which is what makes [`MAX_ID_MAPPINGS_PER_WORKFLOW`] self-healing
    /// and stops a workflow later created under the same name inheriting mappings no
    /// run of ITS ever produced.
    pub fn release_id_mapping_table(&mut self, workflow_name: &str) {
        self.id_mapping_tables.remove(workflow_name);
    }
}
