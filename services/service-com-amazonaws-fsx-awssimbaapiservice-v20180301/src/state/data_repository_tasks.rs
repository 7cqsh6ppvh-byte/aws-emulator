// SPDX-License-Identifier: CC0-1.0

//! The data-repository-task slice of this service's state: the bulk operations
//! `CreateDataRepositoryTask` starts between an FSx for Lustre file system and the data
//! repository linked to it, what `DescribeDataRepositoryTasks` reads, and what
//! `CancelDataRepositoryTask` stops.
//!
//! A task is a resource of its own — "the system-generated, unique 17-digit ID of the data
//! repository task" (`DataRepositoryTask$TaskId`) — so it is minted and stored here rather
//! than folded into the file system's record, and it belongs to the file system it runs on:
//! the records go when the file system does, which is also what keeps this store bounded by
//! the live file systems.
//!
//! The work itself is ASYNCHRONOUS, and that is the whole of what this slice models: AWS
//! documents the lifecycle as "`PENDING` - The task has not started", "`EXECUTING` - The task
//! is in process" and "`SUCCEEDED` - The task has completed successfully", so a created task
//! starts `PENDING` and the clock owes it its way through `EXECUTING` to `SUCCEEDED`. Each
//! step is stored as a due instant and materialised by whichever later call observes the
//! record — nothing is ever slept on — and the timestamps a settled step writes are the
//! instant the step fell DUE, so what a task reports does not depend on when somebody
//! happened to look.

use std::collections::BTreeMap;
use std::time::{Instant, SystemTime};

use crate::ops::types::{
    CompletionReport, DataRepositoryTask, DataRepositoryTaskStatus, ReleaseConfiguration,
};

use super::{
    epoch_date_time, fsx_arn, tag_list, within_error_message_length,
    ComAmazonawsFsxAwssimbaapiserviceV20180301State, DescribedRecord,
    DATA_REPOSITORY_ASSOCIATION_FILTER_FILE_CACHE_ID, LIFECYCLE_TRANSITION, MAX_FILE_SYSTEMS,
    ONTAP_FILTER_FILE_SYSTEM_ID,
};

/// `DataRepositoryTaskLifecycle` members, from the modelled enum
/// (`smithy_query(query="shape", shape="DataRepositoryTaskLifecycle")`: PENDING | EXECUTING |
/// FAILED | SUCCEEDED | CANCELED | CANCELING).
///
/// "`PENDING` - The task has not started": a created task starts here.
pub const DATA_REPOSITORY_TASK_PENDING: &str = "PENDING";
/// See [`DATA_REPOSITORY_TASK_PENDING`]. "`EXECUTING` - The task is in process."
pub const DATA_REPOSITORY_TASK_EXECUTING: &str = "EXECUTING";
/// See [`DATA_REPOSITORY_TASK_PENDING`]. "`SUCCEEDED` - The task has completed successfully."
pub const DATA_REPOSITORY_TASK_SUCCEEDED: &str = "SUCCEEDED";
/// See [`DATA_REPOSITORY_TASK_PENDING`]. "`CANCELING` - The task is in process of being
/// canceled."
pub const DATA_REPOSITORY_TASK_CANCELING: &str = "CANCELING";
/// See [`DATA_REPOSITORY_TASK_PENDING`]. "`CANCELED` - The task was canceled and it did not
/// complete."
pub const DATA_REPOSITORY_TASK_CANCELED: &str = "CANCELED";
/// See [`DATA_REPOSITORY_TASK_PENDING`]. "`FAILED` - The task was not able to be completed."
/// No task this slice runs fails, so this member is only ever read, when deciding whether a
/// task has ENDED.
pub const DATA_REPOSITORY_TASK_FAILED: &str = "FAILED";

/// The lifecycles a task has ENDED in, from the sentence AWS words the retry rule with: "the
/// data repository task is finished (with a status of `CANCELED`, `SUCCEEDED`, or `FAILED`)".
/// A task in any other lifecycle is still work in progress.
pub const ENDED_DATA_REPOSITORY_TASK_LIFECYCLES: &[&str] = &[
    DATA_REPOSITORY_TASK_CANCELED,
    DATA_REPOSITORY_TASK_SUCCEEDED,
    DATA_REPOSITORY_TASK_FAILED,
];

/// The lifecycles a task is IN PROGRESS in, from the sentence `DeleteFileSystem` words its one
/// refusal with: "if a data repository task is in a `PENDING` or `EXECUTING` state, deleting an
/// Amazon FSx for Lustre file system will fail". A task being canceled is on its way out, so
/// it is not one of these.
pub const IN_PROGRESS_DATA_REPOSITORY_TASK_LIFECYCLES: &[&str] =
    &[DATA_REPOSITORY_TASK_PENDING, DATA_REPOSITORY_TASK_EXECUTING];

/// The resource type a task's `ResourceARN` names, as the `<type>/<id>` half of an FSx ARN
/// (one of [`super::FSX_RESOURCE_TYPES`]).
pub const TASK_RESOURCE_TYPE: &str = "task";

/// The largest page `DescribeDataRepositoryTasks` returns, from the modelled
/// `DataRepositoryTasks` list's own `length max 50`
/// (`smithy_query(query="operation", operation="DescribeDataRepositoryTasks")`).
pub const MAX_DATA_REPOSITORY_TASKS_PER_PAGE: usize = 50;

/// The most tasks this store holds for ONE file system.
///
/// CHOSEN, not published by AWS in the model: the modelled `ServiceLimit` enum
/// (`smithy_query(query="shape", shape="ServiceLimit")`) names no data-repository-task limit
/// at all, so the store — which a caller grows one entry per `CreateDataRepositoryTask`,
/// since an ENDED task stays readable — is bounded at the most one page of
/// `DescribeDataRepositoryTasks` can report ([`MAX_DATA_REPOSITORY_TASKS_PER_PAGE`], which is
/// also the most `TaskIds` can name in one request).
///
/// A create past it is refused with `BadRequest` ("a generic error indicating a failure with
/// a client request") rather than with the modelled `ServiceLimitExceeded`: that error's
/// `Limit` member is REQUIRED and the enum above has no value naming tasks, so there is no
/// limit value to report.
pub const MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM: usize = MAX_DATA_REPOSITORY_TASKS_PER_PAGE;

/// The most tasks this store holds AT ALL: the per-file-system maximum over the account's own
/// bound on live file systems ([`MAX_FILE_SYSTEMS`]), which is the most a client can hold at
/// once. Deleting a file system releases its tasks and makes room again.
pub const MAX_DATA_REPOSITORY_TASKS: usize =
    MAX_FILE_SYSTEMS * MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM;

/// The modelled `DataRepositoryTaskFilterName`s `DescribeDataRepositoryTasks` selects tasks
/// by (`smithy_query(query="shape", shape="DataRepositoryTaskFilterName")`: file-system-id |
/// task-lifecycle | data-repository-association-id | file-cache-id), which its `Filters`
/// member documents as "use `file-system-id` to retrieve data repository tasks for specific
/// file systems ... use `task-lifecycle` to retrieve data repository tasks with one or more
/// specific lifecycle states".
pub const DATA_REPOSITORY_TASK_FILTER_NAMES: &[&str] = &[
    ONTAP_FILTER_FILE_SYSTEM_ID,
    DATA_REPOSITORY_TASK_FILTER_LIFECYCLE,
    DATA_REPOSITORY_TASK_FILTER_ASSOCIATION_ID,
    DATA_REPOSITORY_ASSOCIATION_FILTER_FILE_CACHE_ID,
];
/// See [`DATA_REPOSITORY_TASK_FILTER_NAMES`].
pub const DATA_REPOSITORY_TASK_FILTER_LIFECYCLE: &str = "task-lifecycle";
/// See [`DATA_REPOSITORY_TASK_FILTER_NAMES`].
pub const DATA_REPOSITORY_TASK_FILTER_ASSOCIATION_ID: &str = "data-repository-association-id";

/// The `ReportFormat` a completion report is delivered in when the request names none, from
/// `CompletionReport$Format`: "`REPORT_CSV_20191124` is the only format currently supported."
pub const DEFAULT_REPORT_FORMAT: &str = "REPORT_CSV_20191124";

/// The `ReportScope` a completion report covers when the request names none, from
/// `CompletionReport$Scope`: "`FAILED_FILES_ONLY` is the only scope currently supported."
pub const DEFAULT_REPORT_SCOPE: &str = "FAILED_FILES_ONLY";

/// [`ComAmazonawsFsxAwssimbaapiserviceV20180301State::insert_data_repository_task`] refused
/// the record, and which bound it refused against. See
/// [`MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM`] for which error the caller answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataRepositoryTaskLimitReached {
    /// The file system already holds [`MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM`].
    PerFileSystem,
    /// The store already holds [`MAX_DATA_REPOSITORY_TASKS`].
    Store,
}

/// Where the clock takes a task next, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingTaskStage {
    /// When the step falls due. Never slept on;
    /// [`ComAmazonawsFsxAwssimbaapiserviceV20180301State::settle_due_transitions`] applies it
    /// on the first call at or after this instant.
    pub due: Instant,
    /// The same instant on the wall clock, so the `StartTime`, `EndTime` and
    /// `Status$LastUpdatedTime` a settled step writes are when the step fell DUE rather than
    /// when a caller happened to observe it.
    pub due_at: SystemTime,
    pub stage: DataRepositoryTaskStage,
}

/// The lifecycle a [`PendingTaskStage`] lands a task in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataRepositoryTaskStage {
    /// The task starts being processed (out of `PENDING`).
    Executing,
    /// The task completes (out of `EXECUTING`).
    Succeeded,
    /// The cancellation a caller asked for completes (out of `CANCELING`).
    Canceled,
}

impl PendingTaskStage {
    /// A step of [`LIFECYCLE_TRANSITION`] from now.
    pub fn due_now_plus_span(stage: DataRepositoryTaskStage) -> Self {
        Self {
            due: Instant::now() + LIFECYCLE_TRANSITION,
            due_at: SystemTime::now() + LIFECYCLE_TRANSITION,
            stage,
        }
    }

    /// The step that follows this one, one span after it.
    ///
    /// Measured from THIS step's due instant rather than from now, so a task observed late
    /// settles through every step the clock already owed it and lands where it would have
    /// landed had somebody been watching.
    fn then(self, stage: DataRepositoryTaskStage) -> Self {
        Self {
            due: self.due + LIFECYCLE_TRANSITION,
            due_at: self.due_at + LIFECYCLE_TRANSITION,
            stage,
        }
    }
}

/// One stored data repository task. Mirrors the modelled `DataRepositoryTask` shape so
/// [`DataRepositoryTaskRecord::to_data_repository_task`] is a projection and never a second
/// source of truth.
#[derive(Debug, Clone)]
pub struct DataRepositoryTaskRecord {
    pub task_id: String,
    /// The file system this task runs on; the record is removed with it.
    pub file_system_id: String,
    /// The modelled `DataRepositoryTask$Type`, as the create named it.
    pub task_type: String,
    pub lifecycle: String,
    pub paths: Vec<String>,
    pub report: CompletionReport,
    pub capacity_to_release: Option<i64>,
    pub release_configuration: Option<ReleaseConfiguration>,
    pub creation_time: SystemTime,
    /// "The time the system began processing the task" — written when the `EXECUTING` step
    /// falls due, so a task that has not started reports none.
    pub start_time: Option<SystemTime>,
    /// "The time the system completed processing the task, populated after the task is
    /// complete" — written when the task's last step falls due.
    pub end_time: Option<SystemTime>,
    /// "The time at which the task status was last updated": the instant of the last step
    /// this record settled, which is its creation until the first one falls due.
    pub last_updated_time: SystemTime,
    pub resource_arn: String,
    pub tags: BTreeMap<String, String>,
    pub pending: Option<PendingTaskStage>,
}

impl DataRepositoryTaskRecord {
    /// This record as the modelled `DataRepositoryTask` shape. Every member comes from the
    /// stored record, so a response can never disagree with what a later read sees.
    pub fn to_data_repository_task(&self) -> DataRepositoryTask {
        DataRepositoryTask {
            task_id: self.task_id.clone(),
            lifecycle: self.lifecycle.clone(),
            r#type: self.task_type.clone(),
            creation_time: epoch_date_time(self.creation_time),
            start_time: self.start_time.map(epoch_date_time),
            end_time: self.end_time.map(epoch_date_time),
            resource_arn: Some(self.resource_arn.clone()),
            tags: tag_list(&self.tags),
            file_system_id: Some(self.file_system_id.clone()),
            // "(Default) If `Paths` is not specified, Amazon FSx uses the file system root
            // directory": a task created without paths stored none, so it reports none.
            paths: (!self.paths.is_empty()).then(|| self.paths.clone()),
            // "Failure message describing why the task failed, it is populated only when
            // `Lifecycle` is set to `FAILED`", and no task this slice runs fails.
            failure_details: None,
            status: Some(self.to_status()),
            report: Some(self.report.clone()),
            capacity_to_release: self.capacity_to_release,
            // An Amazon File Cache resource is not one this service stores — `CreateFileCache`
            // is still 501 — so a task here belongs to a file system and reports no cache.
            file_cache_id: None,
            release_configuration: self.release_configuration.clone(),
        }
    }

    /// This record's `DataRepositoryTaskStatus`: "a running total of the total number of files
    /// to be processed, the number successfully processed, and the number of files the task
    /// failed to process", and when that status last changed.
    ///
    /// The file systems this emulator serves have no file data plane — a client mounts
    /// nothing, so there are no files on them and none in the linked repository — so a task
    /// over them processes NO files, and the counts report exactly that rather than a number
    /// nothing counted. The documented invariant holds: "when the task is complete,
    /// `TotalCount` equals the sum of `SucceededCount` plus `FailedCount`".
    fn to_status(&self) -> DataRepositoryTaskStatus {
        DataRepositoryTaskStatus {
            total_count: Some(0),
            succeeded_count: Some(0),
            failed_count: Some(0),
            last_updated_time: Some(epoch_date_time(self.last_updated_time)),
            // "The total amount of data, in GiB, released by an Amazon File Cache
            // AUTO_RELEASE_DATA task": no cache is stored here and no data is released, so
            // there is no released capacity to report.
            released_capacity: None,
        }
    }

    /// Whether this task has ENDED, i.e. is in one of
    /// [`ENDED_DATA_REPOSITORY_TASK_LIFECYCLES`].
    pub fn has_ended(&self) -> bool {
        ENDED_DATA_REPOSITORY_TASK_LIFECYCLES.contains(&self.lifecycle.as_str())
    }

    /// Whether this task is IN PROGRESS, i.e. is in one of
    /// [`IN_PROGRESS_DATA_REPOSITORY_TASK_LIFECYCLES`].
    pub fn is_in_progress(&self) -> bool {
        IN_PROGRESS_DATA_REPOSITORY_TASK_LIFECYCLES.contains(&self.lifecycle.as_str())
    }

    /// Apply one step the clock has made due: the lifecycle it lands in, the timestamps that
    /// step writes, and the step that follows it.
    fn apply_due_stage(&mut self, pending: PendingTaskStage) {
        self.last_updated_time = pending.due_at;
        match pending.stage {
            DataRepositoryTaskStage::Executing => {
                self.lifecycle = DATA_REPOSITORY_TASK_EXECUTING.to_string();
                self.start_time = Some(pending.due_at);
                self.pending = Some(pending.then(DataRepositoryTaskStage::Succeeded));
            }
            DataRepositoryTaskStage::Succeeded => {
                self.lifecycle = DATA_REPOSITORY_TASK_SUCCEEDED.to_string();
                self.end_time = Some(pending.due_at);
                self.pending = None;
            }
            DataRepositoryTaskStage::Canceled => {
                self.lifecycle = DATA_REPOSITORY_TASK_CANCELED.to_string();
                self.end_time = Some(pending.due_at);
                self.pending = None;
            }
        }
    }
}

impl DescribedRecord for DataRepositoryTaskRecord {
    fn filtered_value(&self, filter_name: &str) -> Option<&str> {
        match filter_name {
            ONTAP_FILTER_FILE_SYSTEM_ID => Some(self.file_system_id.as_str()),
            DATA_REPOSITORY_TASK_FILTER_LIFECYCLE => Some(self.lifecycle.as_str()),
            // A task of this store runs on a file system as a whole rather than on one of its
            // associations, and a cache is a resource this service does not hold, so no value
            // of either filter selects a task here.
            _ => None,
        }
    }
}

/// What a `CancelDataRepositoryTask` does to the task it named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataRepositoryTaskCancellation {
    /// The task had not ended, so it is being canceled: the lifecycle it now reports.
    Canceling(String),
    /// The task has already ended, which the caller answers with the modelled
    /// `DataRepositoryTaskEnded`: the lifecycle it ended in, which that refusal names.
    Ended(String),
}

impl ComAmazonawsFsxAwssimbaapiserviceV20180301State {
    /// Apply every task step the clock has already made due. Called from
    /// [`ComAmazonawsFsxAwssimbaapiserviceV20180301State::settle_due_transitions`], which
    /// every handler runs.
    ///
    /// A record can owe more than one step at once (a task nobody looked at for a while), so
    /// each is applied in turn until the next one is still in the future.
    pub(super) fn settle_due_data_repository_task_transitions(&mut self, now: Instant) {
        for record in self.data_repository_tasks.values_mut() {
            while let Some(pending) = record.pending {
                if pending.due > now {
                    break;
                }
                record.apply_due_stage(pending);
            }
        }
    }

    /// Store a newly created task, refusing once its file system holds
    /// [`MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM`] or the store holds
    /// [`MAX_DATA_REPOSITORY_TASKS`].
    ///
    /// The ONE write path for a new record, so neither bound can be bypassed. Replacing a
    /// record that is already stored is not growth, so it is always allowed.
    pub fn insert_data_repository_task(
        &mut self,
        record: DataRepositoryTaskRecord,
    ) -> Result<(), DataRepositoryTaskLimitReached> {
        if self.data_repository_tasks.contains_key(&record.task_id) {
            self.data_repository_tasks
                .insert(record.task_id.clone(), record);
            return Ok(());
        }
        if self.data_repository_tasks.len() >= MAX_DATA_REPOSITORY_TASKS {
            return Err(DataRepositoryTaskLimitReached::Store);
        }
        if self.data_repository_task_count_of_file_system(&record.file_system_id)
            >= MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM
        {
            return Err(DataRepositoryTaskLimitReached::PerFileSystem);
        }
        self.data_repository_tasks
            .insert(record.task_id.clone(), record);
        Ok(())
    }

    /// How many stored tasks belong to `file_system_id`.
    pub fn data_repository_task_count_of_file_system(&self, file_system_id: &str) -> usize {
        self.data_repository_tasks
            .values()
            .filter(|record| record.file_system_id == file_system_id)
            .count()
    }

    /// The stored task of `file_system_id` that has NOT ended, if the file system has one.
    ///
    /// At most one task runs on a file system at a time: AWS answers a create while one is
    /// still going with `DataRepositoryTaskExecuting` ("an existing data repository task is
    /// currently executing on the file system. Wait until the existing task has completed"),
    /// and a task being canceled has not completed either, so it too holds the next one back.
    pub fn unfinished_data_repository_task_of_file_system(
        &self,
        file_system_id: &str,
    ) -> Option<&DataRepositoryTaskRecord> {
        self.data_repository_tasks
            .values()
            .find(|record| record.file_system_id == file_system_id && !record.has_ended())
    }

    /// The stored task of `file_system_id` that is IN PROGRESS, if the file system has one.
    ///
    /// What `DeleteFileSystem` refuses on, in exactly the two lifecycles its own rule names
    /// ([`IN_PROGRESS_DATA_REPOSITORY_TASK_LIFECYCLES`]).
    pub fn data_repository_task_in_progress_on_file_system(
        &self,
        file_system_id: &str,
    ) -> Option<&DataRepositoryTaskRecord> {
        self.data_repository_tasks
            .values()
            .find(|record| record.file_system_id == file_system_id && record.is_in_progress())
    }

    /// Move one stored task into `CANCELING` and let the clock finish the cancellation,
    /// answering what became of it.
    ///
    /// `None` when the store holds no such task, which the caller answers with the modelled
    /// `DataRepositoryTaskNotFound`. A task that has already ended is
    /// [`DataRepositoryTaskCancellation::Ended`] and is NOT touched: "the data repository task
    /// could not be canceled because the task has already ended". A task that is already
    /// being canceled is answered as it stands rather than moved again, so a retried cancel
    /// answers as the first one did (the operation is `@idempotent`).
    pub fn begin_data_repository_task_cancellation(
        &mut self,
        task_id: &str,
    ) -> Option<DataRepositoryTaskCancellation> {
        let record = self.data_repository_tasks.get_mut(task_id)?;
        if record.has_ended() {
            return Some(DataRepositoryTaskCancellation::Ended(
                record.lifecycle.clone(),
            ));
        }
        if record.lifecycle != DATA_REPOSITORY_TASK_CANCELING {
            record.lifecycle = DATA_REPOSITORY_TASK_CANCELING.to_string();
            record.last_updated_time = SystemTime::now();
            record.pending = Some(PendingTaskStage::due_now_plus_span(
                DataRepositoryTaskStage::Canceled,
            ));
        }
        Some(DataRepositoryTaskCancellation::Canceling(
            record.lifecycle.clone(),
        ))
    }

    /// Remove every task of `file_system_id`.
    ///
    /// A task is work ON a file system, so the records go when the file system does — which is
    /// also what keeps this store bounded by the live file systems.
    pub fn remove_data_repository_tasks_of_file_system(&mut self, file_system_id: &str) {
        self.data_repository_tasks
            .retain(|_, record| record.file_system_id != file_system_id);
    }

    /// Mint the next `TaskId`.
    ///
    /// Shaped to the modelled `TaskId` pattern `^(task-[0-9a-f]{17,})$` with `length 12..128`:
    /// `task-` plus 17 lowercase hex digits, the form AWS documents as "the system-generated,
    /// unique 17-digit ID of the data repository task".
    pub fn mint_data_repository_task_id(&mut self) -> String {
        self.next_data_repository_task_id_counter += 1;
        format!("task-{:017x}", self.next_data_repository_task_id_counter)
    }
}

/// The `DataRepositoryTaskNotFound$Message` for a task id this store holds nothing for.
///
/// Amazon FSx words the not-found class of its DATA REPOSITORY resources as one FIXED
/// sentence naming the resource type and nothing else: unlike the not-found messages that
/// name the resource they were asked about (see [`super::file_system_not_found_message`]),
/// it does not echo the requested id back, exactly as
/// [`super::data_repository_association_not_found_message`] already states for the other
/// resource of that family, so neither does this.
pub fn data_repository_task_not_found_message() -> String {
    within_error_message_length(format!("{DATA_REPOSITORY_TASK} does not exist."))
}

/// This resource's name as AWS writes it in prose, which the message above is built from.
const DATA_REPOSITORY_TASK: &str = "Data repository task";

/// The `DataRepositoryTaskEnded$Message` for a cancel of a task that has already ended.
///
/// AWS words this error class as one sentence whose only variable part is the lifecycle the
/// task is in — read off the stored record, which is what tells the caller WHY the task can
/// no longer be canceled — and clamped to the modelled `ErrorMessage` `length 1..256`.
pub fn data_repository_task_ended_message(lifecycle: &str) -> String {
    within_error_message_length(format!(
        "Data repository task cannot be canceled if it is in the lifecycle state of \
         {lifecycle}."
    ))
}

/// The `DataRepositoryTaskExecuting$Message` for a create while the file system already has a
/// task that has not ended — the sentence AWS words this error class with.
pub fn data_repository_task_executing_message() -> String {
    within_error_message_length(
        "An existing data repository task is currently executing on the file system. Wait \
         until the existing task has completed, then create the new task."
            .to_string(),
    )
}

/// The `BadRequest$Message` for deleting a file system that still has a task in progress, in
/// the words AWS states the rule with on `DataRepositoryTask$Lifecycle`.
pub fn data_repository_task_blocks_deletion_message() -> String {
    within_error_message_length(
        "You cannot delete an FSx for Lustre file system if there are data repository tasks \
         for the file system in the PENDING or EXECUTING states. Please retry when the data \
         repository task is finished (with a status of CANCELED, SUCCEEDED, or FAILED)."
            .to_string(),
    )
}

/// The `BadRequest$Message` for a `CompletionReport` that is enabled without the location it
/// is delivered to, from `CompletionReport$Path`: "Required if `Enabled` is set to `true`.
/// Specifies the location of the report on the file system's linked S3 data repository."
pub fn report_path_required_message() -> String {
    within_error_message_length(
        "Path is required when the CompletionReport is enabled.".to_string(),
    )
}

/// The `BadRequest$Message` for a create that would hold more tasks than
/// [`MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM`] of one file system, or more than
/// [`MAX_DATA_REPOSITORY_TASKS`] in all, worded once beside the bounds themselves.
pub fn data_repository_task_limit_message(limit: DataRepositoryTaskLimitReached) -> String {
    match limit {
        DataRepositoryTaskLimitReached::PerFileSystem => within_error_message_length(format!(
            "This file system already has the maximum of \
             {MAX_DATA_REPOSITORY_TASKS_PER_FILE_SYSTEM} data repository tasks."
        )),
        DataRepositoryTaskLimitReached::Store => within_error_message_length(format!(
            "This account already has the maximum of {MAX_DATA_REPOSITORY_TASKS} data \
             repository tasks in this Region."
        )),
    }
}

/// The `BadRequest$Message` for a `DescribeDataRepositoryTasks` `Filter` whose name this
/// listing does not select by, from the shared wording in
/// [`super::unsupported_filter_name_message_for`] with this listing's own accepted names.
pub fn unsupported_data_repository_task_filter_name_message(filter_name: &str) -> String {
    super::unsupported_filter_name_message_for(
        "DescribeDataRepositoryTasks",
        DATA_REPOSITORY_TASK_FILTER_NAMES,
        filter_name,
    )
}

/// The pagination scope of one `DescribeDataRepositoryTasks` listing, from the shared
/// [`super::filtered_page_scope`] under this listing's own name.
pub fn data_repository_tasks_page_scope(
    selected: &[String],
    filters: &[(String, Vec<String>)],
) -> String {
    super::filtered_page_scope("data-repository-tasks", selected, filters)
}

/// The ARN of a stored task, through the one canonical builder ([`super::fsx_arn`]).
pub fn data_repository_task_arn(region: &str, task_id: &str) -> String {
    fsx_arn(region, TASK_RESOURCE_TYPE, task_id)
}

/// The `CompletionReport` a task is stored with, from the one the create stated.
///
/// The documented defaults are MATERIALISED rather than echoed, so a stored task reports the
/// report it really has: when a report is enabled, `Format` and `Scope` each have exactly one
/// value the service supports ([`DEFAULT_REPORT_FORMAT`], [`DEFAULT_REPORT_SCOPE`]), so a
/// request that names neither is stored with them. A report that is not enabled carries no
/// location at all.
pub fn stored_completion_report(requested: &CompletionReport) -> CompletionReport {
    if !requested.enabled {
        return CompletionReport {
            enabled: false,
            path: None,
            format: None,
            scope: None,
        };
    }
    CompletionReport {
        enabled: true,
        path: requested.path.clone(),
        format: Some(
            requested
                .format
                .clone()
                .unwrap_or_else(|| DEFAULT_REPORT_FORMAT.to_string()),
        ),
        scope: Some(
            requested
                .scope
                .clone()
                .unwrap_or_else(|| DEFAULT_REPORT_SCOPE.to_string()),
        ),
    }
}
