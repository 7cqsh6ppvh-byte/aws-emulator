// SPDX-License-Identifier: CC0-1.0

//! The environment INFORMATION a `RequestEnvironmentInfo` compiles and a later
//! `RetrieveEnvironmentInfo` reports, and the completion a status change the
//! clock has made due records.
//!
//! Split out of [`super`], which holds the store these records live on.

use super::*;

/// The compile of one environment's information that a `RequestEnvironmentInfo`
/// started, and what a later `RetrieveEnvironmentInfo` of the same `InfoType`
/// reports from it.
///
/// "Initiates a request to compile the specified type of information of the
/// deployed environment … Use RetrieveEnvironmentInfo to obtain the set of
/// logs": the two operations are a request and a later read of its result, so
/// this record is what the store holds between them. One record per environment
/// and `InfoType`, kept until the clock deletes the files the compile produced
/// ([`ENVIRONMENT_INFO_RETENTION`]).
#[derive(Debug, Clone)]
pub struct EnvironmentInfoCompilation {
    /// The information compiled, one of
    /// [`crate::ops::types::ENVIRONMENT_INFO_TYPE_VALUES`] — the `InfoType` the
    /// request asked for and the one a retrieve of it reports.
    pub info_type: String,
    /// When the compile finishes, one [`ENVIRONMENT_INFO_COMPILE_SPAN`] after
    /// the call that started it. Until then there is nothing to retrieve.
    pub due_at: Instant,
    /// The same instant on the server clock: the `SampleTimestamp` every entry
    /// of this compile reports ("the time stamp when this information was
    /// retrieved"), dated when the compile FINISHED rather than when some later
    /// retrieve happened to observe it as finished.
    pub sample_timestamp: ::aws_smithy_types::DateTime,
    /// When the files this compile produced are deleted, one
    /// [`ENVIRONMENT_INFO_RETENTION`] after it finished.
    pub expires_at: Instant,
    /// The Amazon EC2 instances the information is compiled from, and the file
    /// compiled from each: the environment's own inventory at the moment of the
    /// request, so an instance its Auto Scaling group has since replaced is not
    /// reported as sampled and one it has since added is not either.
    pub files: Vec<CompiledEnvironmentInfoFile>,
    /// The Amazon S3 bucket the compiled files were stored in.
    pub bucket: String,
    /// The request that started the compile, which the event its completion
    /// records belongs to.
    pub request_id: String,
    /// Whether the event the FINISHED compile owes has been recorded yet, so
    /// the completion is recorded exactly once however many calls observe it.
    pub completion_recorded: bool,
}

impl EnvironmentInfoCompilation {
    /// The compile `RequestEnvironmentInfo` starts for `info_type` from
    /// `compiled`, due one [`ENVIRONMENT_INFO_COMPILE_SPAN`] from now.
    pub fn started(info_type: &str, compiled: CompiledEnvironmentInfo, request_id: &str) -> Self {
        let due_at = Instant::now() + ENVIRONMENT_INFO_COMPILE_SPAN;
        Self {
            info_type: info_type.to_string(),
            due_at,
            // The same span on the server clock; the two constants are one
            // value, so `due_date` dates this compile too.
            sample_timestamp: due_date(),
            expires_at: due_at + ENVIRONMENT_INFO_RETENTION,
            files: compiled.files,
            bucket: compiled.bucket,
            request_id: request_id.to_string(),
            completion_recorded: false,
        }
    }

    /// Whether the compile has finished by `at`.
    pub fn is_compiled(&self, at: Instant) -> bool {
        self.due_at <= at
    }

    /// Whether the files the compile produced have been deleted by `at`.
    pub fn is_deleted(&self, at: Instant) -> bool {
        self.expires_at <= at
    }

    /// What object storage must forget once the files are deleted.
    pub fn to_discarded(&self) -> DiscardedEnvironmentInfo {
        DiscardedEnvironmentInfo {
            bucket: self.bucket.clone(),
            s3_keys: self.files.iter().map(|file| file.s3_key.clone()).collect(),
        }
    }

    /// What `RetrieveEnvironmentInfo` reports from this compile: one
    /// `EnvironmentInfoDescription` per instance the information was compiled
    /// from, each naming the information compiled, the instance it came from,
    /// the instant the compile sampled it and the URL its file downloads at.
    pub fn to_descriptions(&self) -> Vec<EnvironmentInfoDescription> {
        self.files
            .iter()
            .map(|file| EnvironmentInfoDescription {
                info_type: Some(self.info_type.clone()),
                ec2_instance_id: Some(file.ec2_instance_id.clone()),
                sample_timestamp: Some(self.sample_timestamp),
                // "The retrieved information. Currently contains a presigned
                // Amazon S3 URL."
                message: file.message.clone(),
            })
            .collect()
    }
}

/// A status change the clock has made due and this store has applied, and the
/// event that change records: the request it belongs to, its message, the
/// instant it came due and the resources it is about.
#[derive(Debug, Clone)]
pub(super) struct CompletedTransition {
    pub(super) request_id: String,
    pub(super) message: String,
    /// The severity the event carries, from the change's own
    /// [`PendingStatus::completion_severity`].
    pub(super) severity: &'static str,
    pub(super) at: ::aws_smithy_types::DateTime,
    pub(super) subject: EventSubject,
    /// The event the DEPLOYMENT this change landed records, ahead of the
    /// completion above and at the same instant — `None` for a change that
    /// landed no application version (see
    /// [`InFlightDeployment::landing_event`]).
    pub(super) landed: Option<&'static str>,
}
