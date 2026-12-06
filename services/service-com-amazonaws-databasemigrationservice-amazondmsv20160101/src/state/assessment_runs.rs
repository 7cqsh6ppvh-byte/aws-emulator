// SPDX-License-Identifier: CC0-1.0

//! The premigration assessment RUNS of a replication task: the record
//! `StartReplicationTaskAssessmentRun` persists, the individual assessments one run was
//! asked to perform, the clock-owed transition a started run arrives at its terminal
//! status over, and the one projection every operation that answers with a
//! `ReplicationTaskAssessmentRun` goes through.
//!
//! A run is held under its own ARN, and the runs of ONE replication task are ordered
//! among themselves by their creation sequence, which is what
//! `ReplicationTaskAssessmentRun$IsLatestTaskAssessmentRun` reports
//! ([`ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State::is_latest_assessment_run`]).
//!
//! [`ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State::is_latest_assessment_run`]: crate::state::ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State::is_latest_assessment_run

use std::time::SystemTime;

use crate::ops::types::{
    ReplicationTaskAssessmentRun, ReplicationTaskAssessmentRunProgress,
    ReplicationTaskAssessmentRunResultStatistic, Tag,
};
use crate::state::{
    tstamp, ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State, Owed, Pending,
    TASK_READY, TASK_STOPPED,
};

/// The resource-type field of a premigration assessment run's ARN, as the DMS ARN for
/// one is written: `arn:<partition>:dms:<region>:<account>:assessment-run:<resource id>`.
pub const ASSESSMENT_RUN_RESOURCE_TYPE: &str = "assessment-run";

/// The resource-type field of ONE individual assessment's ARN, which
/// `ReplicationTaskIndividualAssessment$ReplicationTaskIndividualAssessmentArn` carries.
pub const INDIVIDUAL_ASSESSMENT_RESOURCE_TYPE: &str = "individual-assessment";

/// A run `StartReplicationTaskAssessmentRun` has accepted: "the assessment run is
/// starting, but resources are not yet being provisioned for individual assessments"
/// (`ReplicationTaskAssessmentRun$Status` doc). Not terminal — the run is owed the status
/// it completes in ([`AssessmentRunRecord::settle`]).
pub const ASSESSMENT_RUN_STARTING: &str = "starting";

/// The status a run whose individual assessments were all skipped completes in: "at least
/// one individual assessment completed with a `warning` status or all individual
/// assessments were skipped (completed with a `skipped` status)"
/// (`ReplicationTaskAssessmentRun$Status` doc).
pub const ASSESSMENT_RUN_WARNING: &str = "warning";

/// The status of an individual assessment this emulator has not run:
/// `ReplicationTaskAssessmentRunResultStatistic$Skipped` counts "the number of individual
/// assessments that were skipped during the assessment run", and that is what every
/// individual assessment a run here completes as — see [`AssessmentRunRecord::settle`].
pub const INDIVIDUAL_ASSESSMENT_SKIPPED: &str = "skipped";

/// The status an individual assessment carries before the run it belongs to has completed.
pub const INDIVIDUAL_ASSESSMENT_PENDING: &str = "pending";

/// The encryption modes `ResultEncryptionMode` accepts: "You can specify one of the
/// options following: \"SSE_S3\" – The server-side encryption provided as a default by
/// Amazon S3. \"SSE_KMS\" – Key Management Service (KMS) encryption"
/// (`StartReplicationTaskAssessmentRunMessage$ResultEncryptionMode` doc).
pub const RESULT_ENCRYPTION_MODES: &[&str] = &["SSE_S3", "SSE_KMS"];

/// The mode under which the results are encrypted with a KMS key — "either a custom KMS
/// encryption key that you specify or the default KMS encryption key that DMS provides"
/// (same doc), which is why a request naming this mode and no key gets the account's
/// default key rather than a refusal.
pub const RESULT_ENCRYPTION_SSE_KMS: &str = "SSE_KMS";

/// The statuses of a replication task a premigration assessment run can be started for:
/// a task that is not on a run. "To run this operation, your migration task must already
/// be created" and "you can also run the migration task manually after the assessment run
/// and its individual assessments complete"
/// (`StartReplicationTaskAssessmentRun` doc) — the assessment happens BESIDE the
/// migration, never during one.
pub const ASSESSABLE_TASK_STATUSES: &[&str] = &[TASK_READY, TASK_STOPPED];

/// The most premigration assessment runs this emulator's store holds — the emulator's own
/// ceiling on a store that lives for the life of the process, not a published DMS quota.
pub const MAX_ASSESSMENT_RUNS: usize = 1000;

/// ONE individual assessment of a run: the named check DMS performs, and how it ended.
#[derive(Debug, Clone)]
pub struct IndividualAssessmentRecord {
    /// This individual assessment's own ARN.
    pub arn: String,
    /// The name the run selected it by, which `IncludeOnly` carries.
    pub name: String,
    /// [`INDIVIDUAL_ASSESSMENT_PENDING`] until the run completes, and from then on how it
    /// ended.
    pub status: String,
}

/// One premigration assessment run of a replication task.
///
/// `StartReplicationTaskAssessmentRun` is the operation that persists one and
/// `DescribeReplicationTaskAssessmentRuns` the one that reports them, so every operation
/// that resolves an assessment-run ARN reads the one place runs are held.
#[derive(Debug, Clone)]
pub struct AssessmentRunRecord {
    /// This run's ARN, which is the key it is held under.
    pub arn: String,
    /// The replication task the run assesses.
    pub replication_task_arn: String,
    /// "Unique name to identify the assessment run" (`AssessmentRunName` doc).
    pub assessment_run_name: String,
    /// The run's status, one of the values the `Status` doc publishes.
    pub status: String,
    /// When `StartReplicationTaskAssessmentRun` created the run.
    pub creation_date: SystemTime,
    /// The role the run was started with.
    pub service_access_role_arn: String,
    /// The bucket DMS stores the run's results in.
    pub result_location_bucket: String,
    /// The folder within that bucket, when the request named one.
    pub result_location_folder: Option<String>,
    /// The mode the results are encrypted under, when the request named one.
    pub result_encryption_mode: Option<String>,
    /// The KMS key the results are encrypted with, which a request naming
    /// [`RESULT_ENCRYPTION_SSE_KMS`] always resolves to one of.
    pub result_kms_key_arn: Option<String>,
    /// The individual assessments the run performs, in the order the request selected
    /// them.
    pub individual_assessments: Vec<IndividualAssessmentRecord>,
    /// The names the request asked to be left out (`Exclude`), kept because they are part
    /// of what the run was told to do.
    pub excluded: Vec<String>,
    /// "Last message generated by an individual assessment failure" — none while no
    /// individual assessment has failed.
    pub last_failure_message: Option<String>,
    /// The tags the request attached to the run.
    pub tags: Vec<Tag>,
    /// The transition the clock owes this run, or `None` once it is terminal.
    pub pending: Option<Pending>,
    /// Creation order, so a describe scans the runs oldest first and the latest run of a
    /// task is the one with the greatest sequence.
    pub sequence: u64,
}

impl AssessmentRunRecord {
    /// Materialise the transition the clock owes this run, if it has fallen due.
    ///
    /// A started run is answered in [`ASSESSMENT_RUN_STARTING`], which is not terminal, so
    /// it is owed the status it completes in. Reaching that status completes every
    /// individual assessment the run selected: this emulator provisions no assessment
    /// resources and reads no source schema, so no individual assessment is PERFORMED and
    /// each one completes [`INDIVIDUAL_ASSESSMENT_SKIPPED`] rather than carrying a verdict
    /// nothing produced. That is exactly the outcome the run's own terminal status is
    /// [`ASSESSMENT_RUN_WARNING`] for.
    pub fn settle(&mut self, now: SystemTime) {
        let Some(pending) = self.pending else {
            return;
        };
        if now < pending.due {
            return;
        }
        self.pending = None;
        if let Owed::ToStatus(next) = pending.owed {
            self.status = next.to_string();
        }
        for assessment in &mut self.individual_assessments {
            assessment.status = INDIVIDUAL_ASSESSMENT_SKIPPED.to_string();
        }
    }

    /// Whether the run has completed, which is what decides whether it reports result
    /// statistics at all: "result statistics for a COMPLETED assessment run"
    /// (`ResultStatistic` doc).
    pub fn is_complete(&self) -> bool {
        self.pending.is_none()
    }

    /// How many of the run's individual assessments have completed, "successfully or not"
    /// (`IndividualAssessmentCompletedCount` doc).
    fn completed_count(&self) -> i32 {
        let completed = self
            .individual_assessments
            .iter()
            .filter(|assessment| assessment.status != INDIVIDUAL_ASSESSMENT_PENDING)
            .count();
        i32::try_from(completed).unwrap_or(i32::MAX)
    }

    /// How many individual assessments the run is specified to perform
    /// (`IndividualAssessmentCount` doc).
    fn selected_count(&self) -> i32 {
        i32::try_from(self.individual_assessments.len()).unwrap_or(i32::MAX)
    }

    /// How many of the run's individual assessments were skipped, which every completed
    /// one here is.
    fn skipped_count(&self) -> i32 {
        let skipped = self
            .individual_assessments
            .iter()
            .filter(|assessment| assessment.status == INDIVIDUAL_ASSESSMENT_SKIPPED)
            .count();
        i32::try_from(skipped).unwrap_or(i32::MAX)
    }

    /// The modelled view of this run, as every operation that answers with one reports it.
    ///
    /// `is_latest` is the store's reading of whether this is the newest run of its task,
    /// which only the store can answer.
    pub fn to_shape(&self, is_latest: bool) -> ReplicationTaskAssessmentRun {
        ReplicationTaskAssessmentRun {
            replication_task_assessment_run_arn: Some(self.arn.clone()),
            replication_task_arn: Some(self.replication_task_arn.clone()),
            status: Some(self.status.clone()),
            replication_task_assessment_run_creation_date: Some(tstamp(self.creation_date)),
            assessment_progress: Some(ReplicationTaskAssessmentRunProgress {
                individual_assessment_count: self.selected_count(),
                individual_assessment_completed_count: self.completed_count(),
            }),
            last_failure_message: self.last_failure_message.clone(),
            service_access_role_arn: Some(self.service_access_role_arn.clone()),
            result_location_bucket: Some(self.result_location_bucket.clone()),
            result_location_folder: self.result_location_folder.clone(),
            result_encryption_mode: self.result_encryption_mode.clone(),
            result_kms_key_arn: self.result_kms_key_arn.clone(),
            assessment_run_name: Some(self.assessment_run_name.clone()),
            is_latest_task_assessment_run: is_latest,
            // A run that has not completed has no result statistics yet.
            result_statistic: self.is_complete().then(|| {
                ReplicationTaskAssessmentRunResultStatistic {
                    skipped: self.skipped_count(),
                    ..ReplicationTaskAssessmentRunResultStatistic::default()
                }
            }),
        }
    }
}

/// What DMS answers an `AssessmentRunName` the task already holds a run under.
///
/// The name is "unique name to identify the assessment run" of a task, so the sentence
/// names the value the request carried and the task it was asked for — both from the
/// request — and nothing of the run that already holds it, whose ARN travels in the
/// modelled `resourceArn` member instead.
pub fn assessment_run_name_in_use_message(name: &str, task_arn: &str) -> String {
    format!("Assessment run {name} already exists for replication task {task_arn}")
}

/// What DMS answers when the results of an assessment run cannot be written to the result
/// location the request points it at.
///
/// Recorded behaviour: the verdict is about the WRITE of the results as the service access
/// role, so the sentence opens with that role, quoted, and names the object-store action it
/// could not perform and the bucket it could not perform it on. Both variable parts come
/// from the request — the role from `ServiceAccessRoleArn`, the bucket from
/// `ResultLocationBucket` — and nothing of what made the write fail (an absent bucket, an
/// absent encryption key) appears beyond that: what the caller is told is which role could
/// not store results where.
pub fn result_location_inaccessible_message(role_arn: &str, bucket: &str) -> String {
    format!("Role '{role_arn}' is not authorized to perform PutObject on the bucket '{bucket}'")
}

impl ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State {
    /// The premigration assessment runs this emulator holds, oldest first — the order a
    /// paged describe scans and resumes against.
    pub fn ordered_assessment_runs(&self) -> Vec<&AssessmentRunRecord> {
        let mut records: Vec<&AssessmentRunRecord> = self.assessment_runs.values().collect();
        records.sort_by_key(|record| record.sequence);
        records
    }

    /// Whether `record` is the newest assessment run of its replication task, which is
    /// what `IsLatestTaskAssessmentRun` reports.
    pub fn is_latest_assessment_run(&self, record: &AssessmentRunRecord) -> bool {
        !self.assessment_runs.values().any(|other| {
            other.replication_task_arn == record.replication_task_arn
                && other.sequence > record.sequence
        })
    }

    /// The run `task_arn` already holds under `name`, if any: the reading that makes a
    /// second run of the same name a resource that already exists.
    pub fn assessment_run_named(&self, task_arn: &str, name: &str) -> Option<&AssessmentRunRecord> {
        self.assessment_runs.values().find(|record| {
            record.replication_task_arn == task_arn && record.assessment_run_name == name
        })
    }

    /// Materialise every assessment run's clock-owed transition, called from the store's
    /// own [`settle`].
    ///
    /// [`settle`]: ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State::settle
    pub fn settle_assessment_runs(&mut self, now: SystemTime) {
        for record in self.assessment_runs.values_mut() {
            record.settle(now);
        }
    }
}
