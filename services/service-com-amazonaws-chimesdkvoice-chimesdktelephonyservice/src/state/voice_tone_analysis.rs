// SPDX-License-Identifier: CC0-1.0

//! The VOICE TONE ANALYSIS TASK: the asynchronous request `StartVoiceToneAnalysisTask`
//! creates and `GetVoiceToneAnalysisTask` reports.
//!
//! A task is a "representation of an asynchronous request to perform voice tone analysis on
//! a Voice Connector call" (`smithy_query(query="shape", shape="VoiceToneAnalysisTask")`),
//! so it is a RESOURCE of its own rather than a field of the connector: it is minted by the
//! start, addressed afterwards by its own id under the connector's path, and it outlives the
//! one call that reported it. Its records therefore live in a map beside the connectors
//! ([`super::ComAmazonawsChimesdkvoiceChimesdktelephonyserviceState::voice_tone_analysis_tasks`]),
//! keyed by the minted task id, and every read projects THAT record — so the start's answer
//! and every later read of the same task cannot disagree about it.
//!
//! The task's `IN_QUEUE -> IN_PROGRESS` move belongs to the service's own clock
//! ([`QUEUED_TO_IN_PROGRESS`]) and is materialised, not slept for: an operation settles the
//! clock before it answers
//! ([`super::ComAmazonawsChimesdkvoiceChimesdktelephonyserviceState::settle_voice_tone_analysis_clock`]),
//! so the status a caller is told is the one that was due at that instant whether or not
//! anybody called.

use std::time::{Duration, SystemTime};

use ::aws_smithy_types::DateTime;

use crate::ops::types::{
    CallDetails, NotFoundException, ResourceLimitExceededException, VoiceToneAnalysisTask,
};

/// The status a task carries from the start until the clock owes it the next one.
///
/// From the model: `VoiceToneAnalysisTask$VoiceToneAnalysisTaskStatus` is "The status of a
/// voice tone analysis task, `IN_QUEUE`, `IN_PROGRESS`, `PARTIAL_SUCCESS`, `SUCCEEDED`,
/// `FAILED`, or `STOPPED`" (`smithy_query(query="shape",
/// shape="VoiceToneAnalysisTask")`), and a task that has only just been requested is the
/// queued one of those.
pub const TASK_STATUS_IN_QUEUE: &str = "IN_QUEUE";

/// The status a queued task reaches once the service picks it up — the second value of the
/// set [`TASK_STATUS_IN_QUEUE`] quotes. Voice tone analysis runs for as long as the call it
/// analyses does, so this is where a task stays until something ends it.
pub const TASK_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// How long after `StartVoiceToneAnalysisTask` a task's `IN_QUEUE -> IN_PROGRESS` transition
/// falls due.
///
/// `IN_QUEUE` is a NON-TERMINAL status of the set quoted on [`TASK_STATUS_IN_QUEUE`], so the
/// real service leaves that transition to its own clock rather than to a caller's call. AWS
/// publishes no duration for it, so this span is CHOSEN: never zero, so a caller reading the
/// task straight back still observes the queued status, and short enough not to stall a
/// client workflow.
pub const QUEUED_TO_IN_PROGRESS: Duration = Duration::from_secs(3);

/// The most voice tone analysis tasks this store holds at once.
///
/// The RESOURCE BOUND for the collection `StartVoiceToneAnalysisTask` grows: the record
/// count rises once per start, so without a ceiling a caller could grow resident memory
/// without limit and make the per-read clock sweep arbitrarily long while holding the shared
/// lock. The number itself is CHOSEN, not quoted — AWS's concurrent-task quota is in neither
/// the model nor the API reference, and is adjustable per account — and set far above any
/// realistic client workflow.
pub const MAX_VOICE_TONE_ANALYSIS_TASKS: usize = 1_000;

/// One persisted voice tone analysis task.
///
/// Mirrors the model's `VoiceToneAnalysisTask` plus the two facts that identify the call it
/// was started on (its `CallDetails`): the Voice Connector it belongs to and the transaction
/// the start named. Both are kept exactly as the start submitted them, so a later read says
/// what the task was started on rather than having to recover it from a request.
#[derive(Debug, Clone)]
pub struct VoiceToneAnalysisTaskRecord {
    pub voice_tone_analysis_task_id: String,
    /// The `VoiceConnectorId` the task runs under: a task is addressed under its connector,
    /// so the pair is what identifies it.
    pub voice_connector_id: String,
    pub transaction_id: String,
    /// The `LanguageCode` the start named. Held because it is what the analysis was
    /// requested for, even though the modelled task shape reports no member for it.
    pub language_code: String,
    pub status: String,
    pub created_timestamp: DateTime,
    pub updated_timestamp: DateTime,
    pub started_timestamp: DateTime,
    /// When the `IN_QUEUE -> IN_PROGRESS` transition the clock owes falls due, or `None`
    /// once it has been materialised.
    pub in_progress_due_at: Option<SystemTime>,
}

impl VoiceToneAnalysisTaskRecord {
    /// The record a `StartVoiceToneAnalysisTask` request asks for, started at `now`.
    ///
    /// The task opens QUEUED and owes its own move to in-progress
    /// ([`QUEUED_TO_IN_PROGRESS`]), so a caller that reads it straight back still sees the
    /// transient status.
    #[must_use]
    pub fn started(
        voice_tone_analysis_task_id: String,
        voice_connector_id: String,
        transaction_id: String,
        language_code: String,
        now: SystemTime,
    ) -> Self {
        let at = super::timestamp(now);
        Self {
            voice_tone_analysis_task_id,
            voice_connector_id,
            transaction_id,
            language_code,
            status: TASK_STATUS_IN_QUEUE.to_string(),
            created_timestamp: at,
            updated_timestamp: at,
            started_timestamp: at,
            in_progress_due_at: Some(now + QUEUED_TO_IN_PROGRESS),
        }
    }

    /// This task as the modelled `VoiceToneAnalysisTask` the start and every later read
    /// return.
    ///
    /// `is_caller` is the side of the call the answer is about: `GetVoiceToneAnalysisTask`
    /// carries it as a `@required` member of the request, so a read reports the leg it was
    /// asked about, while the start — which carries no such member — reports none.
    #[must_use]
    pub fn to_shape(&self, is_caller: Option<bool>) -> VoiceToneAnalysisTask {
        VoiceToneAnalysisTask {
            voice_tone_analysis_task_id: Some(self.voice_tone_analysis_task_id.clone()),
            voice_tone_analysis_task_status: Some(self.status.clone()),
            call_details: Some(CallDetails {
                voice_connector_id: Some(self.voice_connector_id.clone()),
                transaction_id: Some(self.transaction_id.clone()),
                is_caller,
            }),
            created_timestamp: Some(self.created_timestamp),
            updated_timestamp: Some(self.updated_timestamp),
            started_timestamp: Some(self.started_timestamp),
            // `StatusMessage` is what a service has to ADD about a status — a failure, a
            // partial success. A task that is queued or running has nothing to add, so the
            // member is absent rather than carrying prose this emulator invented.
            status_message: None,
        }
    }
}

/// `NotFoundException`'s payload for a well-formed id that names no stored voice tone
/// analysis task: the resource class that could not be resolved, and the id the request
/// gave, quoted.
///
/// The two PARTS are the ones every not-found refusal of this service states (see
/// [`super::voice_connector_not_found`], whose fixed half is recorded); the sentence itself
/// is worded for the TASK class, because a refusal states the class it could not resolve and
/// no recording of this service shows AWS's sentence for this one. A recording that shows it
/// replaces this text.
pub fn voice_tone_analysis_task_not_found(voice_tone_analysis_task_id: &str) -> NotFoundException {
    super::not_found(format!(
        "Could not find VoiceToneAnalysisTask with Id '{voice_tone_analysis_task_id}'"
    ))
}

/// `ResourceLimitExceededException`'s payload for a store already holding
/// [`MAX_VOICE_TONE_ANALYSIS_TASKS`] tasks.
///
/// The CLASS and the status are the model's for exactly this case
/// (`smithy_query(query="operation", operation="StartVoiceToneAnalysisTask")` lists
/// `ResourceLimitExceededException`, `@httpError 400`); the SENTENCE is this emulator's own,
/// worded like the other ceilings of this service for the reason
/// [`super::voice_connector_group_limit_reached`] gives.
pub fn voice_tone_analysis_task_limit_reached() -> ResourceLimitExceededException {
    ResourceLimitExceededException {
        code: Some("ResourceLimitExceeded".to_string()),
        message: Some(format!(
            "this account already holds the maximum of {MAX_VOICE_TONE_ANALYSIS_TASKS} voice \
             tone analysis tasks"
        )),
    }
}

impl super::ComAmazonawsChimesdkvoiceChimesdktelephonyserviceState {
    /// Mint a fresh `VoiceToneAnalysisTaskId` that no stored task holds.
    ///
    /// Drawn from the one derivation this store mints every id with: 21 lowercase hex
    /// characters of a digest of a counter, which is inside the `\S` and the 1..256 length
    /// the model constrains `NonEmptyString256` — and so this id — to. Private, and called
    /// only by [`Self::start_voice_tone_analysis_task`] once that has decided a record WILL
    /// be stored, so the counter stays in step with the records the store holds and an id is
    /// never handed back without its record.
    fn mint_voice_tone_analysis_task_id(&mut self) -> String {
        loop {
            self.next_voice_tone_analysis_task_seq += 1;
            let candidate = super::minted_id(
                "chime-sdk-voice/voice-tone-analysis-task",
                self.next_voice_tone_analysis_task_seq,
            );
            if !self.voice_tone_analysis_tasks.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// The stored task `voice_tone_analysis_task_id` names UNDER `voice_connector_id`, or
    /// `None` when no task of that connector has that id.
    ///
    /// A task is addressed under its connector, so both halves have to match: an id that
    /// names a task of a DIFFERENT connector names nothing under this one. One place answers
    /// that question, so a read and any later operation on the same task cannot disagree
    /// about which task a path addresses.
    #[must_use]
    pub fn voice_tone_analysis_task(
        &self,
        voice_connector_id: &str,
        voice_tone_analysis_task_id: &str,
    ) -> Option<&VoiceToneAnalysisTaskRecord> {
        self.voice_tone_analysis_tasks
            .get(voice_tone_analysis_task_id)
            .filter(|task| task.voice_connector_id == voice_connector_id)
    }

    /// The task a previous start on `voice_connector_id` minted for `client_request_token`,
    /// or `None` when no start of THAT connector carrying that token minted one.
    ///
    /// Scoped to the connector because the token identifies a repeat of one request, and a
    /// request addressing another connector's path is a different request: a token replayed
    /// against a connector it was not used on starts that connector's own task (or is that
    /// connector's not-found), rather than answering with a task of the first one.
    #[must_use]
    pub fn voice_tone_analysis_task_for_request_token(
        &self,
        voice_connector_id: &str,
        client_request_token: &str,
    ) -> Option<&VoiceToneAnalysisTaskRecord> {
        let id = self
            .voice_tone_analysis_task_tokens
            .get(&request_token_key(voice_connector_id, client_request_token))?;
        self.voice_tone_analysis_tasks.get(id)
    }

    /// Start a task on `voice_connector_id` for the call `transaction_id` names, and hand
    /// back the stored record.
    ///
    /// `None` when the store is already at [`MAX_VOICE_TONE_ANALYSIS_TASKS`]: nothing is
    /// written, no id is minted, and the caller answers the limit error its own model
    /// declares. The ceiling, the mint and the insert are ONE step so the counter cannot
    /// advance for a start that was refused, and `client_request_token` — when the start
    /// named one — is remembered beside the task it minted, so a replay of that request on
    /// the same connector answers with this task instead of starting a second.
    pub fn start_voice_tone_analysis_task(
        &mut self,
        voice_connector_id: &str,
        transaction_id: String,
        language_code: String,
        client_request_token: Option<String>,
        now: SystemTime,
    ) -> Option<&VoiceToneAnalysisTaskRecord> {
        if self.voice_tone_analysis_tasks.len() >= MAX_VOICE_TONE_ANALYSIS_TASKS {
            return None;
        }
        let id = self.mint_voice_tone_analysis_task_id();
        let task = VoiceToneAnalysisTaskRecord::started(
            id.clone(),
            voice_connector_id.to_string(),
            transaction_id,
            language_code,
            now,
        );
        if let Some(token) = client_request_token {
            self.voice_tone_analysis_task_tokens
                .insert(request_token_key(voice_connector_id, &token), id.clone());
        }
        self.voice_tone_analysis_tasks.insert(id.clone(), task);
        // Inserted under this id just above, so the lookup resolves.
        self.voice_tone_analysis_tasks.get(&id)
    }

    /// Materialise every voice tone analysis transition the clock already owes as of `now`.
    ///
    /// An operation calls this before it answers: the change was due at `due` whether or not
    /// anybody called, so the timestamp recorded is `due` and not the instant of the call
    /// that happened to observe it.
    pub fn settle_voice_tone_analysis_clock(&mut self, now: SystemTime) {
        for task in self.voice_tone_analysis_tasks.values_mut() {
            let Some(due) = task.in_progress_due_at else {
                continue;
            };
            if now < due {
                continue;
            }
            task.status = TASK_STATUS_IN_PROGRESS.to_string();
            task.updated_timestamp = super::timestamp(due);
            task.in_progress_due_at = None;
        }
    }
}

/// How a remembered `ClientRequestToken` is keyed: the connector the start addressed and the
/// token, so one token names at most one task PER connector.
///
/// Both halves are drawn from character sets that exclude the separator — a
/// `VoiceConnectorId` is `^([a-z0-9]{21,22}|<uuid>)$` and a `ClientRequestId` is
/// `[-_a-zA-Z0-9]*` (`smithy_query(query="shape",
/// shape="VoiceConnectorId,ClientRequestId")`) — so no pair of (connector, token) can spell
/// another pair's key.
fn request_token_key(voice_connector_id: &str, client_request_token: &str) -> String {
    format!("{voice_connector_id}/{client_request_token}")
}
