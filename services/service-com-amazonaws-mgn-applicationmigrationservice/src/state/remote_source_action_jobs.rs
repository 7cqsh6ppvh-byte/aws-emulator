// SPDX-License-Identifier: CC0-1.0

//! The REMOTE SOURCE ACTION JOB concern of this service's state: the job
//! `StartRemoteSourceActionJob` records, the per-source-server invocations it runs
//! through a connector, and the refusals those operations word.
//!
//! A job runs ONE source action on every source server the start named, through one
//! connector. The invocations are the runs of that action on each of those servers; they
//! are started together, so the job's own work is due when theirs is. Neither status is
//! stored: both follow from the stored instants, so no read has to move one on and two
//! reads at the same instant answer the same status.

use std::time::{Duration, SystemTime};

use super::*;

/// The most source action jobs this store holds at a time — per account AND in total.
///
/// The emulator's own bound on a caller-driven growth site, not a claim about any AWS
/// quota: the same reasoning as [`APPLICATION_QUOTA`]. `StartRemoteSourceActionJob`
/// checks
/// [`ComAmazonawsMgnApplicationmigrationserviceState::remote_source_action_job_store_is_full`]
/// before minting anything and refuses past it with the modelled
/// `ServiceQuotaExceededException`, so the record count cannot be grown past the bound
/// by varying the request's `accountID`.
pub const REMOTE_SOURCE_ACTION_JOB_QUOTA: usize = 1_000;

/// How long the run of a source action on one source server takes before the clock owes
/// its completion.
///
/// The emulator's own span for a transition it owes rather than a figure AWS documents:
/// a real run takes as long as the script the source action names takes. It is never
/// zero, so a caller that reads the job straight after starting it still sees the work
/// running. The job's invocations are started together, so the job's own completion is
/// due one span after the start rather than one span per invocation.
pub const REMOTE_SOURCE_ACTION_INVOCATION_DURATION: Duration = Duration::from_secs(3);

/// The `remoteSourceActionJobID` prefix the model's `^rsajob-[0-9a-zA-Z]{17}$` pattern
/// requires.
const REMOTE_SOURCE_ACTION_JOB_ID_PREFIX: &str = "rsajob-";

/// How many `[0-9a-zA-Z]` characters follow the prefix of a `RemoteSourceActionJobID`
/// (model pattern `^rsajob-[0-9a-zA-Z]{17}$`, length 24..24).
const REMOTE_SOURCE_ACTION_JOB_ID_BODY_LEN: usize = 17;

/// The `RemoteSourceActionJobStatus` a job carries while the invocations it runs are
/// still due, taken from the model's own generated value list.
pub const REMOTE_SOURCE_ACTION_JOB_STATUS_RUNNING: &str = remote_source_action_job_status("RUNNING");

/// The `RemoteSourceActionJobStatus` a job carries once every invocation it runs is due
/// to have finished, likewise.
pub const REMOTE_SOURCE_ACTION_JOB_STATUS_COMPLETED: &str =
    remote_source_action_job_status("COMPLETED");

/// The `RemoteSourceActionInvocationStatus` an invocation carries while its command is
/// still due, taken from the model's own generated value list.
pub const REMOTE_SOURCE_ACTION_INVOCATION_STATUS_IN_PROGRESS: &str =
    remote_source_action_invocation_status("IN_PROGRESS");

/// The `RemoteSourceActionInvocationStatus` an invocation carries once its command is
/// due to have finished, likewise.
pub const REMOTE_SOURCE_ACTION_INVOCATION_STATUS_SUCCESS: &str =
    remote_source_action_invocation_status("SUCCESS");

/// The `RemoteSourceActionJobStatus` value the model spells `wanted`, resolved at
/// compile time against `ops::types::REMOTE_SOURCE_ACTION_JOB_STATUS_VALUES` (generated
/// from the Smithy model), exactly as [`super::VALIDATION_FIELD_FAILED`] is: a name the
/// model does not declare is a compile error, not a wire value no client would
/// recognise.
const fn remote_source_action_job_status(wanted: &str) -> &str {
    let declared = crate::ops::types::REMOTE_SOURCE_ACTION_JOB_STATUS_VALUES;
    let mut index = 0;
    while index < declared.len() {
        if same_ascii(declared[index], wanted) {
            return declared[index];
        }
        index += 1;
    }
    panic!("the model declares no such RemoteSourceActionJobStatus")
}

/// The `RemoteSourceActionInvocationStatus` value the model spells `wanted`, resolved
/// the same way [`remote_source_action_job_status`] resolves a job's.
const fn remote_source_action_invocation_status(wanted: &str) -> &str {
    let declared = crate::ops::types::REMOTE_SOURCE_ACTION_INVOCATION_STATUS_VALUES;
    let mut index = 0;
    while index < declared.len() {
        if same_ascii(declared[index], wanted) {
            return declared[index];
        }
        index += 1;
    }
    panic!("the model declares no such RemoteSourceActionInvocationStatus")
}

/// One run of a source action on ONE source server, as part of a job.
///
/// The status is NOT stored: it follows from [`Self::completes_at`], the instant the
/// clock owes this command's completion at.
#[derive(Debug, Clone)]
pub struct RemoteSourceActionInvocationRecord {
    /// The ARN of the source server this command runs on, as the start named it.
    pub source_server_arn: String,
    /// The ARN of the source action this command runs, as the start named it.
    pub remote_source_action_arn: String,
    /// The Systems Manager command invocation this run is, in the model's
    /// `SsmCommandInvocationID` form.
    pub ssm_command_invocation_id: String,
    pub started_at: SystemTime,
    /// The instant this command is due to have finished: until then it is in progress,
    /// from then on it has succeeded.
    pub completes_at: SystemTime,
}

impl RemoteSourceActionInvocationRecord {
    /// Whether this command is still running at `now`: the clock has not reached the
    /// instant its completion is owed at.
    pub fn is_running(&self, now: SystemTime) -> bool {
        now < self.completes_at
    }

    /// This invocation's `status` at `now`: one of the model's
    /// `RemoteSourceActionInvocationStatus` values, read from the stored instants.
    pub fn status(&self, now: SystemTime) -> &'static str {
        if self.is_running(now) {
            REMOTE_SOURCE_ACTION_INVOCATION_STATUS_IN_PROGRESS
        } else {
            REMOTE_SOURCE_ACTION_INVOCATION_STATUS_SUCCESS
        }
    }

    /// The instant this command finished, or `None` while it is still running.
    pub fn ended_at(&self, now: SystemTime) -> Option<SystemTime> {
        if self.is_running(now) {
            None
        } else {
            Some(self.completes_at)
        }
    }

    /// This invocation as the model's `RemoteSourceActionInvocation` structure — the
    /// shape `ListRemoteSourceActionInvocations` lists — as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> RemoteSourceActionInvocationShape {
        RemoteSourceActionInvocationShape {
            source_server_arn: Some(self.source_server_arn.clone()),
            remote_source_action_arn: Some(self.remote_source_action_arn.clone()),
            ssm_command_invocation_id: Some(self.ssm_command_invocation_id.clone()),
            status: Some(self.status(now).to_string()),
            started_at: Some(to_date_time(self.started_at)),
            ended_at: self.ended_at(now).map(to_date_time),
        }
    }

    /// This invocation as the model's `RemoteSourceActionInvocationResult` structure —
    /// the shape `ListRemoteSourceActionInvocationResults` lists for one source server —
    /// as of `now`, where `action_id` is the `remoteSourceActionID` its action ARN
    /// addresses and `connector_owner_account_id` the account that owns the connector
    /// the job ran through.
    pub fn to_result_shape(
        &self,
        action_id: &str,
        connector_owner_account_id: &str,
        now: SystemTime,
    ) -> RemoteSourceActionInvocationResult {
        RemoteSourceActionInvocationResult {
            remote_source_action_id: Some(action_id.to_string()),
            connector_owner_account_id: Some(connector_owner_account_id.to_string()),
            status: Some(self.status(now).to_string()),
            started_at: Some(to_date_time(self.started_at)),
            ended_at: self.ended_at(now).map(to_date_time),
        }
    }
}

/// One stored source action job: the run `StartRemoteSourceActionJob` recorded for one
/// source action, one connector and the source servers the start named.
///
/// The status is NOT stored, for the same reason an invocation's is not: it follows from
/// the invocations' due instants, so no read has to move it on.
#[derive(Debug, Clone)]
pub struct RemoteSourceActionJobRecord {
    pub remote_source_action_job_id: String,
    pub arn: String,
    /// The account the job lives in, so one account's jobs are never another's to read.
    pub account_id: String,
    /// The ARN of the connector that runs the job, as the start named it.
    pub connector_arn: String,
    /// The ARNs of the source actions the job runs, as the start named them (the model
    /// bounds the list at one).
    pub remote_source_action_arns: Vec<String>,
    /// The ARNs of the source servers the job runs on, as the start named them.
    pub source_server_arns: Vec<String>,
    /// The request's `clientToken`, which an `@idempotencyToken` replay is recognised
    /// by, or absent when the start named none.
    pub client_token: Option<String>,
    /// Stored sorted, so the tags a read reports are in one stable order.
    pub tags: BTreeMap<String, String>,
    pub started_at: SystemTime,
    /// The runs of the job's source action on each of its source servers, in the order
    /// the start named the servers.
    pub invocations: Vec<RemoteSourceActionInvocationRecord>,
}

impl RemoteSourceActionJobRecord {
    /// Whether any of this job's invocations is still running at `now`.
    pub fn is_running(&self, now: SystemTime) -> bool {
        self.invocations
            .iter()
            .any(|invocation| invocation.is_running(now))
    }

    /// This job's `status` at `now`: one of the model's `RemoteSourceActionJobStatus`
    /// values, read from its invocations' stored instants — a job is running while any
    /// of the commands it runs is, and has completed once every one of them has.
    pub fn status(&self, now: SystemTime) -> &'static str {
        if self.is_running(now) {
            REMOTE_SOURCE_ACTION_JOB_STATUS_RUNNING
        } else {
            REMOTE_SOURCE_ACTION_JOB_STATUS_COMPLETED
        }
    }

    /// The instant this job ended — the last of its invocations to finish — or `None`
    /// while any of them is still running.
    pub fn ended_at(&self, now: SystemTime) -> Option<SystemTime> {
        if self.is_running(now) {
            return None;
        }
        self.invocations
            .iter()
            .map(|invocation| invocation.completes_at)
            .max()
    }

    /// The `tags` member: the stored tags, or absent when the job carries none.
    pub fn tags_shape(&self) -> Option<std::collections::HashMap<String, String>> {
        map_shape(&self.tags)
    }

    /// This job as the model's `RemoteSourceActionJob` structure — the shape
    /// `StartRemoteSourceActionJob` answers with and `ListRemoteSourceActionJobs` lists
    /// — as of `now`.
    ///
    /// `statusReason` is absent: the member is the reason a job FAILED, and a job the
    /// emulator ran to its due instant has none.
    pub fn to_shape(&self, now: SystemTime) -> RemoteSourceActionJobShape {
        RemoteSourceActionJobShape {
            remote_source_action_job_id: Some(self.remote_source_action_job_id.clone()),
            arn: Some(self.arn.clone()),
            status: Some(self.status(now).to_string()),
            source_server_arns: list_shape(&self.source_server_arns),
            remote_source_action_arns: list_shape(&self.remote_source_action_arns),
            connector_arn: Some(self.connector_arn.clone()),
            started_at: Some(to_date_time(self.started_at)),
            ended_at: self.ended_at(now).map(to_date_time),
            status_reason: None,
            tags: self.tags_shape(),
        }
    }
}

impl ComAmazonawsMgnApplicationmigrationserviceState {
    /// Every source action job of `account_id`, in creation order.
    pub fn remote_source_action_jobs_of(
        &self,
        account_id: &str,
    ) -> Vec<&RemoteSourceActionJobRecord> {
        self.remote_source_action_job_order
            .iter()
            .filter_map(|id| self.remote_source_action_jobs.get(id))
            .filter(|job| job.account_id == account_id)
            .collect()
    }

    /// The job `job_id` names within `account_id`, or `None` — a job of another account
    /// is not visible to this one.
    pub fn remote_source_action_job_of(
        &self,
        account_id: &str,
        job_id: &str,
    ) -> Option<&RemoteSourceActionJobRecord> {
        self.remote_source_action_jobs
            .get(job_id)
            .filter(|job| job.account_id == account_id)
    }

    /// The job of `account_id` recorded under the idempotency token `client_token`, or
    /// `None`: `StartRemoteSourceActionJob` carries an `@idempotencyToken`, so a repeat
    /// under a token a job was already started with is a replay of that job rather than
    /// a second one.
    pub fn remote_source_action_job_with_token(
        &self,
        account_id: &str,
        client_token: &str,
    ) -> Option<&RemoteSourceActionJobRecord> {
        self.remote_source_action_jobs_of(account_id)
            .into_iter()
            .find(|job| job.client_token.as_deref() == Some(client_token))
    }

    /// A fresh `remoteSourceActionJobID` no stored job holds.
    pub fn mint_remote_source_action_job_id(&self) -> String {
        loop {
            let candidate = mint_id(
                REMOTE_SOURCE_ACTION_JOB_ID_PREFIX,
                REMOTE_SOURCE_ACTION_JOB_ID_BODY_LEN,
            );
            if !self.remote_source_action_jobs.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// Whether the job store is full: either the account already holds
    /// [`REMOTE_SOURCE_ACTION_JOB_QUOTA`] jobs, or the whole store does. Read before a
    /// start mints anything, so neither count can be grown past the bound by varying the
    /// request's `accountID`.
    pub fn remote_source_action_job_store_is_full(&self, account_id: &str) -> bool {
        self.remote_source_action_jobs.len() >= REMOTE_SOURCE_ACTION_JOB_QUOTA
            || self.remote_source_action_jobs_of(account_id).len()
                >= REMOTE_SOURCE_ACTION_JOB_QUOTA
    }

    /// Store a started source action job, remembering its place in creation order.
    ///
    /// Answers whether it was stored, exactly as [`Self::insert_application`] does: a
    /// store already at [`REMOTE_SOURCE_ACTION_JOB_QUOTA`] refuses rather than growing
    /// past the bound, and an insert under an id another account already holds is
    /// refused rather than replacing that account's record.
    pub fn insert_remote_source_action_job(&mut self, job: RemoteSourceActionJobRecord) -> bool {
        let id = job.remote_source_action_job_id.clone();
        let held = self.remote_source_action_jobs.get(&id);
        if held.is_some_and(|held| held.account_id != job.account_id) {
            return false;
        }
        let known = held.is_some();
        if !known && self.remote_source_action_jobs.len() >= REMOTE_SOURCE_ACTION_JOB_QUOTA {
            return false;
        }
        if !known {
            self.remote_source_action_job_order.push(id.clone());
        }
        self.remote_source_action_jobs.insert(id, job);
        true
    }

    /// The job of `account_id` that is still running the source action `action_id` names
    /// at `now`, or `None` when none is: the work in flight that a request to remove
    /// that source action conflicts with, since the runs in flight are of the record the
    /// removal would drop.
    pub fn running_remote_source_action_job_of_action(
        &self,
        account_id: &str,
        action_id: &str,
        now: SystemTime,
    ) -> Option<&RemoteSourceActionJobRecord> {
        self.remote_source_action_jobs_of(account_id)
            .into_iter()
            .rev()
            .find(|job| {
                job.is_running(now)
                    && job.remote_source_action_arns.iter().any(|arn| {
                        arn_resource_id(arn).is_some_and(|named| named == action_id)
                    })
            })
    }

    /// The job of `account_id` that is still running the source action `action_arn`
    /// addresses on one of `source_server_arns` at `now`, with that server's ARN, or
    /// `None` when none is.
    ///
    /// One source server runs one invocation of a given source action at a time, so a
    /// start that would run the same action again on a server a job is still running it
    /// on conflicts with that job.
    pub fn running_remote_source_action_invocation_among(
        &self,
        account_id: &str,
        action_arn: &str,
        source_server_arns: &[String],
        now: SystemTime,
    ) -> Option<(&RemoteSourceActionJobRecord, &str)> {
        self.remote_source_action_jobs_of(account_id)
            .into_iter()
            .rev()
            .find_map(|job| {
                job.invocations
                    .iter()
                    .find(|invocation| {
                        invocation.is_running(now)
                            && invocation.remote_source_action_arn == action_arn
                            && source_server_arns.contains(&invocation.source_server_arn)
                    })
                    .map(|invocation| (job, invocation.source_server_arn.as_str()))
            })
    }

    /// The LATEST invocation of each source action on the source server `source_server_arn`
    /// addresses, within `account_id`, newest job last.
    ///
    /// One pair of (source server, source action) has one latest run, which is what the
    /// model's `RemoteSourceActionInvocationResult` reports ("The latest invocation
    /// result of a source action on a source server"), so a later job's run of the same
    /// action on the same server replaces an earlier one here. Answers each result
    /// beside the account that owns the connector its job ran through.
    pub fn latest_remote_source_action_invocations_on(
        &self,
        account_id: &str,
        source_server_arn: &str,
    ) -> Vec<(&RemoteSourceActionInvocationRecord, &str)> {
        let mut latest: Vec<(&RemoteSourceActionInvocationRecord, &str)> = Vec::new();
        for job in self.remote_source_action_jobs_of(account_id) {
            for invocation in &job.invocations {
                if invocation.source_server_arn != source_server_arn {
                    continue;
                }
                let held = latest.iter().position(|(existing, _)| {
                    existing.remote_source_action_arn == invocation.remote_source_action_arn
                });
                match held {
                    Some(index) => latest[index] = (invocation, job.account_id.as_str()),
                    None => latest.push((invocation, job.account_id.as_str())),
                }
            }
        }
        latest
    }
}

/// The ARN of a source action job:
/// `arn:aws:mgn:<region>:<account>:remote-source-action-job/<remoteSourceActionJobID>`.
pub fn remote_source_action_job_arn(region: &str, job_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("remote-source-action-job/{job_id}"),
    )
}

/// A fresh `SsmCommandInvocationID`: 32 `[0-9a-f]` characters grouped 8-4-4-4-12, inside
/// the `[0-9A-Fa-f]` alphabet the model's pattern declares.
pub fn mint_ssm_command_invocation_id() -> String {
    mint_uuid_shaped_id()
}

/// The `resourceType` a source-action-job refusal names: the modelled resource shape
/// `com.amazonaws.mgn#RemoteSourceActionJobResource` without the `Resource` suffix, as
/// the API spells the kind.
const REMOTE_SOURCE_ACTION_JOB_RESOURCE_TYPE: &str = "RemoteSourceActionJob";

/// The modelled refusal for a `remoteSourceActionJobID` the account holds no record of.
pub fn remote_source_action_job_not_found(job_id: &str) -> ResourceNotFoundException {
    resource_not_found(REMOTE_SOURCE_ACTION_JOB_RESOURCE_TYPE, job_id)
}

/// The modelled refusal for an account already holding
/// [`REMOTE_SOURCE_ACTION_JOB_QUOTA`] source action jobs, so no further run can be
/// recorded.
pub fn remote_source_action_job_quota_exceeded(account_id: &str) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: Some(format!(
            "Account {account_id} already holds the maximum of \
             {REMOTE_SOURCE_ACTION_JOB_QUOTA} remote source action jobs."
        )),
        code: None,
        resource_id: None,
        resource_type: Some(REMOTE_SOURCE_ACTION_JOB_RESOURCE_TYPE.to_string()),
        service_code: Some(ARN_NAMESPACE.to_string()),
        quota_code: None,
        quota_value: i32::try_from(REMOTE_SOURCE_ACTION_JOB_QUOTA).ok(),
    }
}

/// The modelled server fault for a job the store would not take, though the bound was
/// read and the id minted unheld under the same lock.
pub fn remote_source_action_job_not_stored() -> InternalServerException {
    InternalServerException {
        message: "the remote source action job could not be stored".to_string(),
        retry_after_seconds: 0,
    }
}

/// The modelled refusal for a request to remove a source action while a job that runs
/// it is still running: the removal conflicts with the action's current state, since the
/// work in flight runs the record the removal would drop.
pub fn remote_source_action_job_in_progress(action_id: &str, job_id: &str) -> ConflictException {
    ConflictException {
        message: Some(format!(
            "Remote source action {action_id} cannot be deleted while job {job_id} is running."
        )),
        code: None,
        resource_id: Some(action_id.to_string()),
        resource_type: Some(REMOTE_SOURCE_ACTION_RESOURCE_TYPE.to_string()),
        errors: None,
    }
}

/// The modelled refusal for a start that would run a source action on a source server a
/// job is already running it on: one source server runs one invocation of a given source
/// action at a time, so the request conflicts with the server's current state.
pub fn remote_source_action_invocation_in_progress(
    source_server_arn: &str,
    job_id: &str,
) -> ConflictException {
    ConflictException {
        message: Some(format!(
            "A remote source action job cannot be started because job {job_id} is already \
             running this source action on {source_server_arn}."
        )),
        code: None,
        resource_id: Some(source_server_arn.to_string()),
        resource_type: Some(SOURCE_SERVER_RESOURCE_TYPE.to_string()),
        errors: None,
    }
}

/// The modelled refusal for a connector ARN that addresses no connector of the account.
pub fn connector_arn_not_found(arn: &str) -> ResourceNotFoundException {
    resource_not_found(CONNECTOR_RESOURCE_TYPE, arn)
}

/// The `resourceType` a connector refusal names: the modelled shape
/// `com.amazonaws.mgn#Connector`, as the API spells the kind.
const CONNECTOR_RESOURCE_TYPE: &str = "Connector";

/// The modelled refusal for a source server ARN that addresses no source server of the
/// account.
pub fn source_server_arn_not_found(arn: &str) -> ResourceNotFoundException {
    resource_not_found(SOURCE_SERVER_RESOURCE_TYPE, arn)
}

/// The modelled refusal for a `sourceServerID` the account holds no record of.
pub fn source_server_not_found(source_server_id: &str) -> ResourceNotFoundException {
    resource_not_found(SOURCE_SERVER_RESOURCE_TYPE, source_server_id)
}

/// The `resourceType` a source-server refusal names: the modelled resource shape
/// `com.amazonaws.mgn#SourceServerResource` without the `Resource` suffix, as the API
/// spells the kind.
const SOURCE_SERVER_RESOURCE_TYPE: &str = "SourceServer";
