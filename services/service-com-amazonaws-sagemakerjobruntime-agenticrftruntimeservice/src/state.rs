// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice service.
//!
//! The service's primary resource is a **trajectory**: the ordered turns of one
//! rollout inside a SageMaker job, keyed by the JOB the `JobArn` of a call
//! resolves to and the `TrajectoryId` it carries ([`trajectory_key`]). The
//! lifecycle the model documents is linear:
//!
//! * `Sample` / `SampleWithResponseStream` create the trajectory on its first
//!   turn and append a turn on every later call — "Each turn (prompt and
//!   response) is captured for later use".
//! * `CompleteRollout` seals it — "no further turns will be appended to the
//!   trajectory. After calling this operation, the trajectory is sealed and
//!   eligible for reward submission via the UpdateReward operation".
//! * `UpdateReward` records the reward scores and "transitions it to
//!   reward-received status".
//!
//! Each of the last two is ONE transition of the stored trajectory, admitted only
//! from a status that allows it ([`TrajectoryStatus::admits`]) and refused with one
//! sentence when it is not ([`seal_refusal_message`], [`transition_message`]). A
//! captured turn is no precondition of marking a rollout FAILED: a rollout that failed
//! before it issued any inference call is the normal case of it, so that mark is what
//! establishes the trajectory and its terminal status, under the same lock that applies
//! the transition ([`MissingTrajectory::for_seal`]) — which is what makes exactly one of
//! any number of simultaneous marks the one that commits. A seal claiming the rollout
//! completed successfully is a claim ABOUT a rollout that ran, so it is served only by a
//! record this store already holds, as the reward submission is.
//!
//! The job itself is NOT a resource of this store. This service is the data plane
//! of a job the SageMaker control plane created: its model binds no operation that
//! creates, lists or deletes a job, so the job a call names is resolved against the
//! SHARED job directory ([`::service_common::agentic_rft_jobs::JobDirectory`]) that
//! the control plane writes when it mints one — see [`job_directory`] and
//! [`job_not_found_message`]. WHAT a call's `JobArn` names is read in two steps:
//!
//! * the ARN itself, which is a property of the request and of nothing it names, so it
//!   is settled before any lookup and alike on all four operations
//!   ([`unservable_job_arn_message`]): an ARN addressed to another Region names a
//!   resource of another endpoint, and one whose resource path names a job category no
//!   job is created under names no job of any;
//! * then the JOB, for the calls that have to route the request to it. A sampling call
//!   routes a turn to the job's model session, so a `JobArn` no create ever minted is
//!   refused rather than served an inference ([`serve_sampling_turn`]). `CompleteRollout`
//!   and `UpdateReward` route nothing — they move the lifecycle status of a trajectory
//!   this store owns — so they are served from these records whatever the directory
//!   holds, and the only absence they report is the trajectory's, for the ACCOUNT the
//!   call is served for ([`trajectory_not_found_message`], through the one resolution
//!   both of them serve a call by, [`serve_rollout_trajectory`]).
//!
//! Beside that, a sampling call is refused
//! on state this service owns: a trajectory `CompleteRollout` has sealed, and the
//! emulator bounds below.

use std::collections::HashMap;
use std::time::SystemTime;

use sha2::Digest;

/// How many turns one trajectory may hold.
///
/// An EMULATOR bound, not a published AWS quota: the turns of every trajectory
/// are kept in memory for the whole life of the process, so an unbounded
/// sampling loop would grow the store without limit. Reaching it is answered
/// with the modelled `ServiceQuotaExceededException`.
pub const MAX_TURNS_PER_TRAJECTORY: usize = 1_000;

/// How many trajectories the store keeps.
///
/// Same reason and same answer as [`MAX_TURNS_PER_TRAJECTORY`]: an emulator
/// bound on a store that is never garbage-collected.
pub const MAX_TRAJECTORIES: usize = 10_000;

/// How many bytes of inference payload ONE captured turn may retain.
///
/// An EMULATOR bound, not a published AWS quota, and the reason it exists is
/// different from the two counts above: a turn keeps the caller's payload
/// verbatim for the life of the process, so a count bound alone leaves the
/// RETAINED SIZE of the store chosen by the caller. A single oversized body is
/// refused rather than captured.
pub const MAX_TURN_BODY_BYTES: usize = 1 << 20;

/// How many bytes of payload the whole store may retain, across every turn of
/// every trajectory.
///
/// The store-wide half of the same bound: many in-bound bodies must not add up
/// to an unbounded store either, so the retained total is tracked
/// ([`ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState::retained_body_bytes`])
/// and a turn that would pass this ceiling is refused as a quota, with nothing
/// written.
pub const MAX_RETAINED_BODY_BYTES: usize = 64 << 20;

/// The wire value of the `Content-Type` the OpenAI-compatible inference response
/// is rendered in — the non-streaming body in full, and each chunk of a streamed
/// one — which is the MIME type of the inference result either way.
pub const JSON_CONTENT_TYPE: &str = "application/json";

/// The `:event-type` every frame of a streamed inference response names.
///
/// The model documents the streamed body as "delivered as a series of PayloadPart
/// events" (`smithy_query(query="doc",
/// shape="SampleWithResponseStreamResponse", member="Body")`), so one chunk of the
/// stream travels as one event of that name.
pub const PAYLOAD_PART_EVENT: &str = "PayloadPart";

/// The wire value of the `Content-Type` a streamed inference response is rendered
/// in.
///
/// The body is delivered as a series of [`PAYLOAD_PART_EVENT`] events, so it carries
/// the media type an event-delivered body has — the ONE value the shared framing seam
/// every streaming data plane of this project writes such a body with labels it with,
/// which is why it is that module's constant rather than a second spelling of it here.
/// The media type of the inference result INSIDE the stream travels on each frame's own
/// `:content-type` ([`JSON_CONTENT_TYPE`]), where the media type of an event's payload
/// belongs.
pub use ::service_common::event_stream::EVENT_STREAM_CONTENT_TYPE;

/// Where a trajectory is in the rollout lifecycle, and the vocabulary the service
/// REPORTS that position in.
///
/// The lifecycle is linear and each step is one transition of the stored
/// trajectory: a sampled rollout is in progress, `CompleteRollout` seals it with a
/// terminal status of the modelled `CompletionStatus` enum — which is the status
/// the trajectory then holds, so a sealed trajectory's current status is the one it
/// was sealed with — and `UpdateReward` "transitions it to reward-received status"
/// (`smithy_query(query="doc",shape="UpdateReward")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrajectoryStatus {
    /// Turns may still be appended.
    InProgress,
    /// `CompleteRollout` sealed it `ready`: no further turns, and it is eligible
    /// for reward submission.
    Ready,
    /// `CompleteRollout` sealed it `failed`: terminal, no further processing.
    Failed,
    /// `UpdateReward` has recorded the reward scores.
    RewardReceived,
}

impl TrajectoryStatus {
    /// The status as the service names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::RewardReceived => "reward_received",
        }
    }

    /// Whether a trajectory in this status may be moved to `target`.
    ///
    /// The lifecycle runs forwards once: an in-progress trajectory may be sealed
    /// with either terminal status, one sealed `ready` may receive its reward, and
    /// nothing else is a transition at all — a status that is already terminal
    /// cannot be re-entered, re-sealed or moved on, including by a call asking for
    /// the status it already holds. Every rollout-lifecycle call of this service is
    /// admitted by this one predicate ([`transition_message`] words the refusal), so
    /// `CompleteRollout` and `UpdateReward` cannot come to model two lifecycles.
    #[must_use]
    pub const fn admits(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::InProgress, Self::Ready | Self::Failed) | (Self::Ready, Self::RewardReceived)
        )
    }
}

/// How this service refuses a rollout-lifecycle call whose transition the
/// trajectory's current status does not admit ([`TrajectoryStatus::admits`]).
///
/// Built from the request's own trajectory id, the status the call would move the
/// trajectory to, and the status the stored trajectory is in.
#[must_use]
pub fn transition_message(
    trajectory_id: &str,
    target: TrajectoryStatus,
    current: TrajectoryStatus,
) -> String {
    format!(
        "Cannot transition trajectory {trajectory_id} to {} from current status: {}",
        target.as_str(),
        current.as_str()
    )
}

/// How this service refuses a lifecycle call that would make a trajectory the platform
/// already failed usable again.
///
/// `failed` is the status a rollout the platform terminated holds — "Trajectory failed;
/// terminal state, no further processing" — so a call asking for the status that makes a
/// trajectory eligible for further processing is answered by naming that termination,
/// rather than as a bare inadmissible transition: the caller's rollout did not merely
/// take a step the lifecycle forbids, the platform ended it.
///
/// Built from the request's own trajectory id, which is what the caller is told to quote.
#[must_use]
pub fn platform_termination_message(trajectory_id: &str) -> String {
    format!(
        "Trajectory {trajectory_id} was terminated by the platform. Contact AWS support with \
         this trajectory id if the issue persists."
    )
}

/// How this service refuses a `CompleteRollout` whose seal the trajectory's current status
/// does not admit ([`TrajectoryStatus::admits`]).
///
/// One wording per reason: sealing a trajectory the platform failed `ready` would make it
/// eligible for reward submission again, which is refused by naming the termination
/// ([`platform_termination_message`]); every other seal the lifecycle does not admit is a
/// transition refusal ([`transition_message`]).
#[must_use]
pub fn seal_refusal_message(
    trajectory_id: &str,
    target: TrajectoryStatus,
    current: TrajectoryStatus,
) -> String {
    if current == TrajectoryStatus::Failed && target == TrajectoryStatus::Ready {
        platform_termination_message(trajectory_id)
    } else {
        transition_message(trajectory_id, target, current)
    }
}

/// The terminal status `CompleteRollout` seals a trajectory with.
///
/// The modelled `CompletionStatus` enum: `ready` — "Trajectory completed
/// successfully; sealed and eligible for reward submission" — and `failed` —
/// "Trajectory failed; terminal state, no further processing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionStatus {
    /// `failed`: terminal, no further processing.
    Failed,
    /// `ready`: sealed and eligible for reward submission.
    Ready,
}

impl CompletionStatus {
    /// The wire value of this status.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Ready => "ready",
        }
    }

    /// The status a wire value names, or `None` when the value is not one the
    /// model declares.
    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "failed" => Some(Self::Failed),
            "ready" => Some(Self::Ready),
            _ => None,
        }
    }

    /// The lifecycle status a trajectory sealed with this terminal status is in.
    ///
    /// Sealing a rollout IS the transition that gives the trajectory its status, so
    /// the terminal status a `CompleteRollout` carries and the status the stored
    /// trajectory then reports are the same thing named once.
    #[must_use]
    pub const fn lifecycle_status(self) -> TrajectoryStatus {
        match self {
            Self::Failed => TrajectoryStatus::Failed,
            Self::Ready => TrajectoryStatus::Ready,
        }
    }
}

/// One captured turn of a trajectory: the prompt that was sent and the response
/// that was served for it.
#[derive(Debug, Clone)]
pub struct Turn {
    /// The raw inference request body, as the caller sent it.
    pub request_body: Vec<u8>,
    /// The `Content-Type` the caller labelled the request body with, when it
    /// sent one.
    pub request_content_type: Option<String>,
    /// The inference response body this emulator served for the turn.
    pub response_body: Vec<u8>,
    /// The `Content-Type` the response body was served with.
    pub response_content_type: Option<String>,
    /// Whether the turn was served by `SampleWithResponseStream` rather than
    /// `Sample`.
    pub streamed: bool,
    /// The turn's zero-based position in the trajectory.
    pub index: usize,
    /// When the turn was captured.
    pub at: SystemTime,
}

/// One rollout's trajectory: its turns, its lifecycle status and its rewards.
#[derive(Debug, Clone)]
pub struct Trajectory {
    /// The job the rollout belongs to, as the shared job directory identifies one: the
    /// `<category>/<name>` resource path of its ARN, which is also the job half of the
    /// key this trajectory is held under ([`trajectory_key`]).
    pub job: String,
    /// The trajectory id that groups the turns.
    pub trajectory_id: String,
    /// Where the trajectory is in the lifecycle.
    pub status: TrajectoryStatus,
    /// Every captured turn, in the order they were served.
    pub turns: Vec<Turn>,
    /// The terminal status `CompleteRollout` sealed it with, once sealed.
    pub completion_status: Option<CompletionStatus>,
    /// The reward scores `UpdateReward` recorded, once recorded.
    pub rewards: Option<Vec<f64>>,
    /// The `ClientToken` of the `CompleteRollout` call that sealed it.
    pub complete_rollout_token: Option<String>,
    /// The `ClientToken` of the `UpdateReward` call that rewarded it.
    pub update_reward_token: Option<String>,
    /// When the first turn created the trajectory.
    pub created_at: SystemTime,
    /// When the trajectory last changed.
    pub updated_at: SystemTime,
}

impl Trajectory {
    /// A fresh, empty, in-progress trajectory for `job_arn` / `trajectory_id`.
    #[must_use]
    pub fn new(job_arn: &str, trajectory_id: &str, now: SystemTime) -> Self {
        let (job, trajectory_id) = trajectory_key(job_arn, trajectory_id);
        Self {
            job,
            trajectory_id,
            status: TrajectoryStatus::InProgress,
            turns: Vec::new(),
            completion_status: None,
            rewards: None,
            complete_rollout_token: None,
            update_reward_token: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// The key a trajectory is stored under: the JOB it belongs to — as the shared directory
/// identifies one, NOT the ARN string a request spelled it with — and its id.
pub type TrajectoryKey = (String, String);

/// The key the trajectory of `job_arn` / `trajectory_id` is held under.
///
/// A trajectory belongs to the JOB a call resolves to, and this crate resolves a `JobArn`
/// against the shared directory, which identifies a job by the `<category>/<name>` resource
/// path of its ARN alone ([`::service_common::agentic_rft_jobs::job_identity_of_arn`]): the
/// partition, the Region and the account an ARN was addressed through identify no job, so
/// they cannot distinguish one job's trajectories either. Keying by the identity rather than
/// by the request's own string is what keeps the turns of one rollout in ONE trajectory
/// however its calls address the job, keeps the seal `CompleteRollout` writes in the way of
/// a later turn, and keeps the rollout-lifecycle pair resolving against the trajectory the
/// sampling calls built.
///
/// A value naming no job resource has no identity to key by and is held under itself; every
/// operation refuses such a call before it reaches the store, because no job can resolve for
/// it ([`job_exists`]).
#[must_use]
pub fn trajectory_key(job_arn: &str, trajectory_id: &str) -> TrajectoryKey {
    (job_identity(job_arn).to_string(), trajectory_id.to_string())
}

/// WHICH JOB the `JobArn` of a call resolves to, as the shared directory identifies one:
/// the `<category>/<name>` resource path of the ARN
/// ([`::service_common::agentic_rft_jobs::job_identity_of_arn`]).
///
/// This crate's ONE reading of a request's `JobArn` as the job it addresses, so nothing
/// this service keys, stores or REPORTS per job can be taken from the ARN string one call
/// happened to spell that job with: the partition, the Region and the account an ARN was
/// addressed through identify no job, so two calls of one rollout that differ only there
/// address one job and must agree about it. Everything per-job derives from here —
/// [`trajectory_key`] and [`Trajectory::new`] for where a turn is stored, [`completion_id`]
/// and [`completion_envelope`] for what a served turn reports.
///
/// A value naming no job resource has no identity to key or report by and stands for
/// itself; every operation refuses such a call before it reaches the store, because no job
/// can resolve for it ([`job_exists`]).
#[must_use]
pub fn job_identity(job_arn: &str) -> &str {
    ::service_common::agentic_rft_jobs::job_identity_of_arn(job_arn).unwrap_or(job_arn)
}

/// How this service reports a `(JobArn, TrajectoryId)` pair it holds no trajectory for.
///
/// Built from the request's own trajectory id and the account the call is served for —
/// the one account every emulated service presents
/// ([`::engine::emulator_account_id`]).
#[must_use]
pub fn trajectory_not_found_message(trajectory_id: &str) -> String {
    format!(
        "Trajectory {trajectory_id} not found for account {}",
        ::engine::emulator_account_id()
    )
}

/// Per-service state for com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice. A handler reaches it through [`service_state`].
#[derive(Debug)]
pub struct ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState {
    /// Every trajectory this emulator has served a turn for, keyed by
    /// `(JobArn, TrajectoryId)`.
    pub trajectories: HashMap<TrajectoryKey, Trajectory>,
    /// How many payload bytes every captured turn of this store retains, summed over
    /// both the request and the response body of each turn.
    ///
    /// Maintained by [`Self::append_turn`], which is the only writer of a turn, and
    /// read through [`Self::retained_body_bytes`]; it is what makes
    /// [`MAX_RETAINED_BODY_BYTES`] a real ceiling rather than a comment.
    retained_body_bytes: usize,
}

impl Default for ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState {
    fn default() -> Self {
        Self {
            trajectories: HashMap::new(),
            retained_body_bytes: 0,
        }
    }
}

impl ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState {
    /// The trajectory the JOB `job_arn` resolves to holds under `trajectory_id`, if
    /// this emulator has one.
    #[must_use]
    pub fn trajectory(&self, job_arn: &str, trajectory_id: &str) -> Option<&Trajectory> {
        self.trajectories
            .get(&trajectory_key(job_arn, trajectory_id))
    }

    /// The trajectory the JOB `job_arn` resolves to holds under `trajectory_id`, for
    /// writing.
    pub fn trajectory_mut(
        &mut self,
        job_arn: &str,
        trajectory_id: &str,
    ) -> Option<&mut Trajectory> {
        self.trajectories
            .get_mut(&trajectory_key(job_arn, trajectory_id))
    }

    /// How many bytes of payload every captured turn of this store retains.
    #[must_use]
    pub const fn retained_body_bytes(&self) -> usize {
        self.retained_body_bytes
    }

    /// Capture one turn on the trajectory `request` names, creating the
    /// trajectory when this is its first turn, and answer what was served for
    /// it.
    ///
    /// `respond` is handed the turn's index and answers the response body and
    /// its `Content-Type`, or [`ResponseBodyFailure`] when it could not render
    /// that body WHOLE; it runs BEFORE the turn is recorded, so what the
    /// caller is served and what the trajectory holds are the same bytes, and
    /// before the store-wide byte ceiling is checked, so the check can measure
    /// the whole turn it admits. It renders a body and writes nothing, so a turn
    /// refused after it ran leaves the store exactly as it was. The answer is
    /// the [`ServedTurn`] — the response alone, never a copy of the caller's own
    /// payload, which is retained exactly once.
    ///
    /// A body that could not be rendered whole captures NOTHING: there is no
    /// complete answer to serve, so a partial one is neither answered nor
    /// retained, and the caller is reported the failure
    /// ([`TurnNotCaptured::BodyNotRendered`]) instead of a success.
    ///
    /// `respond` runs while the store this method writes is LOCKED (the guard
    /// [`serve_sampling_turn`] takes), so it renders its bytes from what it was
    /// handed and must neither reach this store again ([`service_state`]) nor
    /// block.
    ///
    /// Refused — with nothing written — when the trajectory is already sealed
    /// ("no further turns will be appended to the trajectory") or when an
    /// emulator bound is reached, including the two BYTE bounds
    /// ([`MAX_TURN_BODY_BYTES`], [`MAX_RETAINED_BODY_BYTES`]) that keep the
    /// store's retained size from being the caller's choice.
    pub fn append_turn<F>(
        &mut self,
        request: &TurnRequest<'_>,
        respond: F,
    ) -> Result<ServedTurn, TurnNotCaptured>
    where
        F: FnOnce(usize) -> Result<(Vec<u8>, String), ResponseBodyFailure>,
    {
        // The job a call names is the job its caller is running under, created in the
        // SageMaker control plane and resolved by the handler against the shared job
        // directory before it gets here (`crate::state::job_exists`): the trajectory is
        // keyed by the JOB that resolution identifies and the request's trajectory id
        // (`trajectory_key`), and created on that pair's first turn.
        let key = trajectory_key(request.job_arn, request.trajectory_id);
        if !self.trajectories.contains_key(&key) && self.trajectories.len() >= MAX_TRAJECTORIES {
            return Err(AppendRefusal::TrajectoryQuota.into());
        }
        if let Some(existing) = self.trajectories.get(&key) {
            if existing.status != TrajectoryStatus::InProgress {
                return Err(AppendRefusal::Sealed {
                    status: existing.status,
                    completion_status: existing.completion_status,
                }
                .into());
            }
            if existing.turns.len() >= MAX_TURNS_PER_TRAJECTORY {
                return Err(AppendRefusal::TurnQuota.into());
            }
        }
        // The caller's payload is retained for the life of the process, so its
        // SIZE is bounded before anything is written: one body that is too big
        // to capture, and a turn that would pass the store-wide retained total,
        // are both refused here.
        let request_bytes = request.request_body.len();
        if request_bytes > MAX_TURN_BODY_BYTES {
            return Err(AppendRefusal::BodyTooLarge {
                bytes: request_bytes,
            }
            .into());
        }
        // The position the turn would take is what `respond` is handed, and it is
        // known before anything is written — the turns the trajectory already holds —
        // so the response half is rendered, and MEASURED, before the turn is admitted.
        let index = self
            .trajectories
            .get(&key)
            .map_or(0, |trajectory| trajectory.turns.len());
        // A response body the emulator could not render WHOLE is reported, never
        // served: the turn is not captured and nothing is written for it, so no
        // caller is answered a success for a body known to be incomplete and no
        // trajectory retains one.
        let (response_body, response_content_type) =
            respond(index).map_err(TurnNotCaptured::BodyNotRendered)?;
        // A captured turn retains BOTH halves, and both are what the counter below is
        // advanced by, so both are what the ceiling is measured against: a turn whose
        // request half alone would fit is still refused when the pair would pass the
        // ceiling, and nothing is written for it.
        let turn_bytes = request_bytes.saturating_add(response_body.len());
        let retained_before = self.retained_body_bytes;
        if retained_before.saturating_add(turn_bytes) > MAX_RETAINED_BODY_BYTES {
            return Err(AppendRefusal::RetainedBytesQuota {
                bytes: turn_bytes,
                retained: retained_before,
            }
            .into());
        }
        let served = ServedTurn {
            body: response_body.clone(),
            content_type: response_content_type.clone(),
            index,
        };
        let trajectory = self.trajectories.entry(key).or_insert_with(|| {
            Trajectory::new(request.job_arn, request.trajectory_id, request.at)
        });
        trajectory.turns.push(Turn {
            request_body: request.request_body.to_vec(),
            request_content_type: request.request_content_type(),
            response_body,
            response_content_type: Some(response_content_type),
            streamed: request.streamed,
            index,
            at: request.at,
        });
        trajectory.updated_at = request.at;
        self.retained_body_bytes = retained_before.saturating_add(turn_bytes);
        Ok(served)
    }
}

/// What one sampling call brings to a trajectory: which trajectory it is for,
/// the prompt it carries and the headers it labelled that prompt with, which
/// sampling operation served it, and when.
#[derive(Debug, Clone)]
pub struct TurnRequest<'a> {
    /// The job the rollout belongs to.
    pub job_arn: &'a str,
    /// The trajectory the turn is appended to.
    pub trajectory_id: &'a str,
    /// The raw inference request body.
    pub request_body: &'a [u8],
    /// The headers the sampling call arrived with, which is where everything a
    /// captured turn records about HOW the caller labelled its payload is read
    /// from ([`TurnRequest::request_content_type`]).
    pub headers: &'a ::http::HeaderMap,
    /// Whether `SampleWithResponseStream`, rather than `Sample`, serves it.
    pub streamed: bool,
    /// The instant the turn is served at.
    pub at: SystemTime,
}

impl TurnRequest<'_> {
    /// The `Content-Type` the caller labelled the request body with, when it
    /// sent one a header value can be read as text.
    ///
    /// Read HERE rather than at either handler: what a captured turn records
    /// about the request is the same for both sampling operations, so the read
    /// belongs to the one sampling path they share ([`serve_sampling_turn`]) and
    /// neither of them can drift from the other on how a turn of one trajectory
    /// labels its prompt.
    #[must_use]
    pub fn request_content_type(&self) -> Option<String> {
        self.headers
            .get(::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// What one captured turn served its caller: the response body and its
/// `Content-Type`, plus the turn's position in the trajectory.
///
/// The answer of
/// [`ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState::append_turn`].
/// Deliberately NOT the whole [`Turn`]: the caller's own payload is retained
/// once, in the store, and never copied back out into a response value.
#[derive(Debug, Clone)]
pub struct ServedTurn {
    /// The response body the turn was served with, byte for byte what the store
    /// holds for it.
    pub body: Vec<u8>,
    /// The `Content-Type` that body is served with.
    pub content_type: String,
    /// The turn's zero-based position in the trajectory.
    pub index: usize,
}

/// Why the emulator could not render the response body of a turn WHOLE, carrying
/// the sentence it is reported with.
///
/// Rendering the answer is the emulator's own work and no part of it is the
/// caller's choice, so a failure of it is not a refusal of the request: it is
/// reported as the calling operation's modelled server error
/// ([`SamplingRefusal::into_modelled_error`]), and the turn it was rendered for is
/// not captured. An incomplete body is never served and never retained — a client
/// that concatenates the chunks of a streamed completion would otherwise
/// reconstruct text with a piece missing, under a `usage` describing text the
/// stream did not deliver, and the stored turn would hold the same bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseBodyFailure {
    message: String,
}

impl ResponseBodyFailure {
    /// A failure reported with `message`.
    #[must_use]
    pub const fn new(message: String) -> Self {
        Self { message }
    }

    /// The sentence this failure is reported with, consuming it.
    #[must_use]
    pub fn into_message(self) -> String {
        self.message
    }

    /// The sentence this failure is reported with.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Why [`ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState::append_turn`]
/// captured no turn: the trajectory's own state or an emulator bound refused it, or
/// the response body it would have been served could not be rendered whole.
///
/// The two are different KINDS of answer — one is about the call, the other about
/// this emulator — and each sampling operation reports them through different
/// modelled errors, so they travel apart rather than as one worded sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnNotCaptured {
    /// The trajectory's state, or an emulator bound, refused the turn.
    Refused(AppendRefusal),
    /// The response body could not be rendered whole, so there was nothing
    /// complete to serve or to retain.
    BodyNotRendered(ResponseBodyFailure),
}

impl From<AppendRefusal> for TurnNotCaptured {
    fn from(refusal: AppendRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<ResponseBodyFailure> for TurnNotCaptured {
    fn from(failure: ResponseBodyFailure) -> Self {
        Self::BodyNotRendered(failure)
    }
}

/// Why [`ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState::append_turn`]
/// refused to capture a turn. Each sampling operation renders this as one of its
/// OWN modelled errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendRefusal {
    /// `CompleteRollout` has already sealed the trajectory.
    Sealed {
        /// The lifecycle status it is sealed in.
        status: TrajectoryStatus,
        /// The terminal status it was sealed with.
        completion_status: Option<CompletionStatus>,
    },
    /// The payload is larger than [`MAX_TURN_BODY_BYTES`], so no single turn can
    /// retain it.
    BodyTooLarge {
        /// How many bytes the request carried.
        bytes: usize,
    },
    /// The trajectory already holds [`MAX_TURNS_PER_TRAJECTORY`] turns.
    TurnQuota,
    /// The store already holds [`MAX_TRAJECTORIES`] trajectories.
    TrajectoryQuota,
    /// Capturing the turn would pass [`MAX_RETAINED_BODY_BYTES`], the store-wide
    /// ceiling on retained payload.
    RetainedBytesQuota {
        /// How many bytes capturing the turn would retain, summed over both of its
        /// halves — the quantity the ceiling is measured against.
        bytes: usize,
        /// How many bytes the store already retains for the turns it holds.
        retained: usize,
    },
}

impl AppendRefusal {
    /// The sentence this refusal is reported with, naming the trajectory and
    /// what about its state stops the turn being captured.
    #[must_use]
    pub fn message(self, trajectory_id: &str) -> String {
        match self {
            Self::Sealed {
                status,
                completion_status,
            } => {
                let sealed_with = completion_status.map_or_else(
                    || String::from("completed"),
                    |status| format!("completed with Status {}", status.as_str()),
                );
                format!(
                    "Trajectory {trajectory_id} is {sealed_with} and is in {} status; no further \
                     turns can be appended to a completed trajectory.",
                    status.as_str()
                )
            }
            Self::BodyTooLarge { bytes } => format!(
                "Body carries {bytes} byte(s), more than the {MAX_TURN_BODY_BYTES} bytes one \
                 captured turn of trajectory {trajectory_id} can hold."
            ),
            Self::TurnQuota => format!(
                "Trajectory {trajectory_id} already holds the maximum of \
                 {MAX_TURNS_PER_TRAJECTORY} turns."
            ),
            Self::TrajectoryQuota => trajectory_bound_message(trajectory_id),
            Self::RetainedBytesQuota { bytes, retained } => format!(
                "Capturing a turn of {bytes} byte(s) would take this emulator past the maximum of \
                 {MAX_RETAINED_BODY_BYTES} bytes of captured payload it retains, of which \
                 {retained} byte(s) are already retained, so no further turn can be appended to \
                 trajectory {trajectory_id}."
            ),
        }
    }

    /// Whether the refusal is a quota being reached — reported as the modelled
    /// `ServiceQuotaExceededException` — rather than a request that conflicts
    /// with the trajectory's state or carries too much to capture.
    ///
    /// `BodyTooLarge` is deliberately NOT one: it is a property of the request the
    /// caller sent, so it is refused as invalid rather than as a quota.
    #[must_use]
    pub const fn is_quota(self) -> bool {
        matches!(
            self,
            Self::TurnQuota | Self::TrajectoryQuota | Self::RetainedBytesQuota { .. }
        )
    }
}

/// How this emulator reports a trajectory it cannot create because the store already
/// holds [`MAX_TRAJECTORIES`].
///
/// The ONE wording of that bound: a trajectory is created either by a sampling call
/// capturing its first turn or by `CompleteRollout` sealing a rollout that was never
/// sampled, and both are refused with this sentence when the store is full.
#[must_use]
pub fn trajectory_bound_message(trajectory_id: &str) -> String {
    format!(
        "This emulator already holds the maximum of {MAX_TRAJECTORIES} trajectories, so \
         trajectory {trajectory_id} cannot be created."
    )
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine — which is what
/// [`require_service_state`] does, so no operation of this crate writes that branch itself.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState>)
}

/// The sentence a call is reported with when this service is mounted on an engine that
/// holds no state store at all, and so holds nothing this data plane could serve the call
/// from.
///
/// It names the emulator rather than anything the request carried, because the condition
/// is a property of how the service was mounted and of no value the caller sent.
pub const NO_STATE_STORE_MESSAGE: &str = "the AgenticRFT runtime emulator has no state store";

/// This service's store, or the calling operation's OWN modelled `InternalServiceError`
/// carrying [`NO_STATE_STORE_MESSAGE`]: the one way an operation of this crate reaches
/// [`service_state`].
///
/// The branch itself lives HERE, beside the lookup that decides it, so an operation hands
/// this its `InternalServiceError` constructor and names nothing but its own enum — no two
/// of them can come to report a store that answers nothing through a different error or
/// with a different sentence, which is exactly what four copies of the branch left open.
/// `InternalServiceError` is the server error every operation of this model binds
/// (`smithy_query(query="digest")`), at its modelled 500.
pub fn require_service_state<Eng, E>(
    engine: &Eng,
    internal_service_error: impl FnOnce(String) -> E,
) -> Result<
    ::engine::ServiceState<ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState>,
    E,
>
where
    Eng: Send + Sync + 'static,
{
    service_state(engine)
        .ok_or_else(|| internal_service_error(NO_STATE_STORE_MESSAGE.to_string()))
}

/// The SHARED job directory in the shared engine: call it with a handler's
/// `&*self.engine`.
///
/// A job is created in the SageMaker control plane and this is its data plane: a request
/// here names a job by ARN in a header and carries no job definition, and this model
/// binds no operation that creates one. So the directory the control plane writes when it
/// mints a job ([`::service_common::agentic_rft_jobs::JobDirectory`]) is the only place a
/// `JobArn` can be resolved against. The engine keys state by TYPE, so a copy of its own
/// inside this service's state would be invisible to the writer.
///
/// `None` only when this service is mounted on an engine that holds no state at all,
/// which is the same condition [`service_state`] answers `None` for: a handler answers it
/// with a modelled server error, never with a fresh engine.
pub fn job_directory<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<::service_common::agentic_rft_jobs::JobDirectory>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<::service_common::agentic_rft_jobs::JobDirectory>)
}

/// Whether `job_arn` names a job the SageMaker control plane created.
///
/// This is the ONE job resolution this data plane performs, so no two of its operations
/// can disagree about whether an ARN denotes a job: a job exists only because a create
/// minted one, and this API has no call that creates one. An engine holding no directory
/// at all holds no job either, so nothing resolves.
pub fn job_exists<Eng: Send + Sync + 'static>(engine: &Eng, job_arn: &str) -> bool {
    job_directory(engine)
        .is_some_and(|directory| directory.lock().get_by_arn(job_arn).is_some())
}

/// How this service reports a `JobArn` that names no job of this account.
///
/// Built from the request's own `JobArn`: the ARN the caller asked to be routed to is
/// what the sentence names, so the refusal says which value could not be resolved.
#[must_use]
pub fn job_not_found_message(job_arn: &str) -> String {
    format!("Could not find job with jobArn {job_arn}")
}

// ---------------------------------------------------------------------------
// How a call ADDRESSES the job, before anything it names is resolved
// ---------------------------------------------------------------------------

/// The AWS service an operation's `JobArn` names a resource of, from the member's own
/// `@pattern` (`^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/…`).
const JOB_ARN_VENDOR: &str = "sagemaker";

/// The Region a call is served in when its request names none.
///
/// A request reaching this data plane carries the Region it addressed in its SigV4
/// credential scope ([`serving_region`]); one signed with no scope at all addressed no
/// Region, and this is the Region the emulator then serves it in — the same default the
/// framework signs its own URLs in.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The Region this call is served in: the Region of the SigV4 credential scope the request
/// was signed under, or [`DEFAULT_REGION`] when it carries no scope or one whose Region is
/// not a Region label.
///
/// The scope is parsed by the framework's own single source of it
/// (`emulator_server::sigv4_credential_scope`), so this crate holds no second parse, and
/// the Region it reports is the one the CALLER addressed — which is what an input ARN of
/// this service has to agree with ([`misaddressed_job_arn_message`]).
#[must_use]
pub fn serving_region(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map(|scope| scope.region)
        .and_then(|region| {
            ::service_common::arn::region_label(region.as_str()).map(str::to_string)
        })
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// How this service refuses an input ARN addressed to a Region other than the one serving
/// the call.
///
/// Built from the ARN exactly as the request spelled it and the Region the call is served
/// in, so the sentence says both which value was refused and which Region the caller has
/// to address it in.
#[must_use]
pub fn region_mismatch_message(job_arn: &str, region: &str) -> String {
    format!("Input arn {job_arn} does not match the current region {region}")
}

/// The refusal a request's `JobArn` gets for the Region it is addressed to, or `None` when
/// the ARN is addressed to the Region serving the call.
///
/// A regional service answers only for its OWN Region: a resource ARN names the Region its
/// resource lives in, so an ARN naming another Region addresses an endpoint the caller did
/// not reach, and the service says so rather than looking for the resource it names. This
/// is a property of the ADDRESSING alone, so it is decided before the job, the trajectory
/// or anything else the request names is resolved, and it is the same rule for every
/// operation of this data plane — the two shared seams both of its operation families are
/// served by ([`serve_sampling_turn`], [`serve_rollout_trajectory`]) apply it first.
///
/// An ARN whose Region field is EMPTY — which this member's `@pattern` admits
/// (`[a-z0-9\-]*`) — names no Region to disagree with, so it is not refused here.
#[must_use]
pub fn misaddressed_job_arn_message(job_arn: &str, region: &str) -> Option<String> {
    let named = ::service_common::arn::region_of(job_arn, JOB_ARN_VENDOR)?;
    (named != region).then(|| region_mismatch_message(job_arn, region))
}

/// How this service refuses a `JobArn` whose resource path names a category no job is
/// created under.
///
/// Built from the category the ARN spelled and the ARN exactly as the request spelled it,
/// so the sentence says which segment was not recognised and in which value.
#[must_use]
pub fn unrecognized_job_category_message(category: &str, job_arn: &str) -> String {
    format!("Unrecognized job category '{category}' in ARN: {job_arn}")
}

/// The refusal a request's `JobArn` gets for the way it names a job, or `None` when the
/// ARN is one this data plane can serve a call for.
///
/// Two rules, both about the VALUE the request carries and about nothing it resolves to,
/// so both are decided before the job, the trajectory or anything else the request names
/// is looked up, and both are the same for every operation of this data plane:
///
/// 1. the ARN has to be addressed to the Region serving the call
///    ([`misaddressed_job_arn_message`]);
/// 2. its resource path has to name a category jobs are created under
///    ([`::service_common::agentic_rft_jobs::JOB_CATEGORIES`]) — the member's `@pattern`
///    admits any `[a-zA-Z0-9_\-]+` there, so a value outside that vocabulary is well
///    formed and still names no job of any category, which the service says rather than
///    reporting a job it looked for and did not find.
///
/// The ARN's own syntax is not re-checked here: `JobArn`'s `@pattern` is enforced at the
/// boundary before a handler runs, so a value reaching this is already an ARN of this
/// service naming a `job` resource.
#[must_use]
pub fn unservable_job_arn_message(job_arn: &str, region: &str) -> Option<String> {
    if let Some(misaddressed) = misaddressed_job_arn_message(job_arn, region) {
        return Some(misaddressed);
    }
    let category = ::service_common::agentic_rft_jobs::job_category_of_arn(job_arn)?;
    (!::service_common::agentic_rft_jobs::is_job_category(category))
        .then(|| unrecognized_job_category_message(category, job_arn))
}

// ---------------------------------------------------------------------------
// The rollout-lifecycle call, once
// ---------------------------------------------------------------------------

/// What the shared rollout resolution owes a resolved pair this store holds no
/// trajectory under.
///
/// Which of the two a call gets follows from what the operation DOES: one that
/// reports or scores a trajectory can only be served by a record that already
/// exists, while one whose own effect is to establish the trajectory's terminal
/// status is the call that brings the record into being.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingTrajectory {
    /// Refuse the call as a pair naming no trajectory
    /// ([`trajectory_not_found_message`]).
    Refuse,
    /// Create the record under the pair, in progress, and hand it to `apply` under
    /// the same lock — so the transition `apply` makes and the creation it is made
    /// on are one atomic step and, of any number of simultaneous calls, exactly one
    /// finds a trajectory its transition is admitted from.
    Create,
}

impl MissingTrajectory {
    /// What a `CompleteRollout` sealing a pair with `status` owes a pair this store holds
    /// no trajectory under.
    ///
    /// The two terminal statuses say different things about the rollout, so they need
    /// different records to be served by: `failed` is "Trajectory failed; terminal state,
    /// no further processing" — a rollout that failed before it captured anything is the
    /// normal case of it, so the mark itself is what establishes the trajectory and its
    /// terminal status — while `ready` is "Trajectory completed successfully; sealed and
    /// eligible for reward submission", which is a claim ABOUT a rollout that ran, so it
    /// is served only by a trajectory this service already holds and is otherwise reported
    /// absent for the account ([`trajectory_not_found_message`]).
    #[must_use]
    pub const fn for_seal(status: CompletionStatus) -> Self {
        match status {
            CompletionStatus::Failed => Self::Create,
            CompletionStatus::Ready => Self::Refuse,
        }
    }
}

/// Why a rollout-lifecycle call was not served by the shared resolution, in the only
/// terms the two rollout operations differ on when they report it: WHICH class of their
/// modelled errors answers it, and the sentence to report.
///
/// Each operation renders this as one of its OWN modelled errors — a bound as its
/// `ServiceQuotaExceededException`, a request this service will not accept as its
/// `ValidationException`, a pair naming no trajectory as its `ResourceNotFoundException`
/// — through [`RolloutRefusal::into_modelled_error`], the one place that branch is
/// written, so only the error enum is named at the handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloutRefusal {
    message: String,
    kind: RolloutRefusalKind,
}

/// WHICH class of a rollout operation's modelled errors a [`RolloutRefusal`] is answered
/// through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RolloutRefusalKind {
    /// The request itself is one this service will not accept.
    Invalid,
    /// The pair names no trajectory this call can be served by.
    NotFound,
    /// An emulator bound was reached.
    Quota,
}

impl RolloutRefusal {
    /// A request this service will not accept, whatever it names.
    fn invalid(message: String) -> Self {
        Self {
            message,
            kind: RolloutRefusalKind::Invalid,
        }
    }

    /// A pair that names no trajectory this call can be served by.
    fn not_found(message: String) -> Self {
        Self {
            message,
            kind: RolloutRefusalKind::NotFound,
        }
    }

    /// A refusal because an emulator bound was reached.
    fn quota(message: String) -> Self {
        Self {
            message,
            kind: RolloutRefusalKind::Quota,
        }
    }

    /// Whether a bound was reached, rather than the pair naming no trajectory.
    #[must_use]
    pub const fn is_quota(&self) -> bool {
        matches!(self.kind, RolloutRefusalKind::Quota)
    }

    /// Whether the request itself is what was refused, rather than anything it names.
    #[must_use]
    pub const fn is_invalid(&self) -> bool {
        matches!(self.kind, RolloutRefusalKind::Invalid)
    }

    /// The sentence this refusal is reported with, consuming the refusal.
    #[must_use]
    pub fn into_message(self) -> String {
        self.message
    }

    /// Report this refusal as one of the calling operation's OWN modelled errors: a
    /// bound through `quota`, a request this service will not accept through `invalid`,
    /// anything else through `not_found`, each handed the sentence to report.
    #[must_use]
    pub fn into_modelled_error<E>(
        self,
        quota: impl FnOnce(String) -> E,
        invalid: impl FnOnce(String) -> E,
        not_found: impl FnOnce(String) -> E,
    ) -> E {
        match self.kind {
            RolloutRefusalKind::Quota => quota(self.message),
            RolloutRefusalKind::Invalid => invalid(self.message),
            RolloutRefusalKind::NotFound => not_found(self.message),
        }
    }
}

/// Resolve the `(JobArn, TrajectoryId)` pair one rollout-lifecycle call carries and hand
/// the stored trajectory to `apply`, or answer the refusal the call gets.
///
/// `CompleteRollout` and `UpdateReward` reach the SAME state through this, so neither can
/// drift from the other on which calls are refused, in which order, or with which
/// sentence: HOW the call addressed the job is settled first, before the store is locked
/// and before anything the request names is looked up
/// ([`unservable_job_arn_message`] — a `JobArn` naming another Region addresses an
/// endpoint this call did not reach, and one naming an unknown job category names no job
/// of any), and only then is the pair looked up in this service's
/// own map. The job itself is NOT resolved here: a rollout-lifecycle call routes no turn to
/// a model session and carries no inference, it moves the lifecycle status of a trajectory
/// this service owns, which is why the only absence it reports is the trajectory's and is
/// reported for the ACCOUNT the call is served for ([`trajectory_not_found_message`]).
///
/// What a pair the store holds nothing under owes the caller is the calling operation's to
/// state ([`MissingTrajectory`]): a call that scores a trajectory, or one that claims a
/// rollout ran, is refused with the sentence an id that was never sampled gets, while the
/// call whose own effect establishes the trajectory's terminal status creates the record
/// here, under the lock the transition is applied in, and is bounded by the store's own
/// ceiling on trajectories ([`MAX_TRAJECTORIES`], reported as a quota through
/// [`trajectory_bound_message`]). What is left to each of them is what genuinely differs:
/// the modelled error constructor a refusal is reported through, the request checks that
/// operation owns, and what it does to the trajectory once it has it.
///
/// `apply` is handed the trajectory for writing and the instant the call is served
/// at, so both operations stamp one clock reading taken before the lock, and answers
/// whatever that operation owes its caller — including its own refusal, which is why the
/// answer is nested: the outer `Err` is the shared resolution's, the inner value
/// is the operation's own.
pub fn serve_rollout_trajectory<T, F>(
    state: &::engine::ServiceState<ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState>,
    region: &str,
    job_arn: &str,
    trajectory_id: &str,
    missing: MissingTrajectory,
    apply: F,
) -> Result<T, RolloutRefusal>
where
    F: FnOnce(&mut Trajectory, SystemTime) -> T,
{
    if let Some(message) = unservable_job_arn_message(job_arn, region) {
        return Err(RolloutRefusal::invalid(message));
    }
    let now = SystemTime::now();
    let mut guard = state.lock();
    // How many trajectories the store holds, read before the entry below borrows it: a
    // record is only ever ADDED to a store already at its ceiling.
    let held_count = guard.trajectories.len();
    let trajectory = match missing {
        MissingTrajectory::Refuse => {
            let Some(trajectory) = guard.trajectory_mut(job_arn, trajectory_id) else {
                return Err(RolloutRefusal::not_found(trajectory_not_found_message(
                    trajectory_id,
                )));
            };
            trajectory
        }
        MissingTrajectory::Create => {
            // ONE lookup: only a VACANT pair consumes new capacity, so the store's ceiling
            // is checked exactly where a record would be added.
            match guard.trajectories.entry(trajectory_key(job_arn, trajectory_id)) {
                ::std::collections::hash_map::Entry::Occupied(held) => held.into_mut(),
                ::std::collections::hash_map::Entry::Vacant(_) if held_count >= MAX_TRAJECTORIES => {
                    return Err(RolloutRefusal::quota(trajectory_bound_message(
                        trajectory_id,
                    )));
                }
                ::std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert(Trajectory::new(job_arn, trajectory_id, now))
                }
            }
        }
    };
    Ok(apply(trajectory, now))
}

// ---------------------------------------------------------------------------
// The sampling call, once
// ---------------------------------------------------------------------------

/// How a sampling call whose `Body` carries no inference request is reported.
///
/// `Body` is `@required` and `@httpPayload`, so a request without one is already
/// refused at the boundary; a request WITH an empty payload gets this far and
/// carries no inference request to capture.
pub const EMPTY_BODY_MESSAGE: &str = "Body must carry the inference request payload; it was empty.";

/// Why a sampling call was not served, in the only terms the two sampling
/// operations differ on when they report it: WHICH class of their modelled
/// errors the answer belongs to, and the sentence to report.
///
/// Each operation renders this as one of its OWN modelled errors — a quota as
/// its `ServiceQuotaExceededException`, a call this emulator could not serve as
/// its `InternalServiceError`, anything else as its `ValidationException` —
/// through [`SamplingRefusal::into_modelled_error`], the
/// one place that branch is written: the decision lives here, beside the value it
/// reads, and only the error enum is named at the handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamplingRefusal {
    message: String,
    kind: SamplingRefusalKind,
}

/// Which class of a sampling operation's modelled errors a [`SamplingRefusal`]
/// belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SamplingRefusalKind {
    /// The request itself, or what it conflicts with.
    Invalid,
    /// A bound was reached.
    Quota,
    /// This EMULATOR could not serve the call; nothing about the request is wrong.
    Internal,
}

impl SamplingRefusal {
    /// A refusal of the request itself, or of what it conflicts with.
    fn invalid(message: String) -> Self {
        Self {
            message,
            kind: SamplingRefusalKind::Invalid,
        }
    }

    /// A refusal because a bound was reached.
    fn quota(message: String) -> Self {
        Self {
            message,
            kind: SamplingRefusalKind::Quota,
        }
    }

    /// A call this emulator could not serve — a failure of the server, not of the
    /// request.
    fn internal(message: String) -> Self {
        Self {
            message,
            kind: SamplingRefusalKind::Internal,
        }
    }

    /// Whether a quota was reached, rather than the request being invalid or
    /// conflicting with the trajectory's state.
    #[must_use]
    pub const fn is_quota(&self) -> bool {
        matches!(self.kind, SamplingRefusalKind::Quota)
    }

    /// Whether this is a failure of the EMULATOR rather than anything about the
    /// request, which is what makes it a server error.
    #[must_use]
    pub const fn is_internal(&self) -> bool {
        matches!(self.kind, SamplingRefusalKind::Internal)
    }

    /// The sentence this refusal is reported with, consuming the refusal.
    #[must_use]
    pub fn into_message(self) -> String {
        self.message
    }

    /// Report this refusal as one of the calling operation's OWN modelled
    /// errors: a quota through `quota`, a call this emulator could not serve
    /// through `internal`, anything else through `invalid`, each handed the
    /// sentence to report.
    ///
    /// The branch itself lives HERE, beside the value that decides it, so a
    /// sampling operation hands this its error constructors and names
    /// nothing but its own enum — none of them can come to report a
    /// non-quota refusal as something else, or a failure of this emulator as a
    /// bad request, while this module still owns which refusal is which.
    #[must_use]
    pub fn into_modelled_error<E>(
        self,
        quota: impl FnOnce(String) -> E,
        invalid: impl FnOnce(String) -> E,
        internal: impl FnOnce(String) -> E,
    ) -> E {
        match self.kind {
            SamplingRefusalKind::Quota => quota(self.message),
            SamplingRefusalKind::Invalid => invalid(self.message),
            SamplingRefusalKind::Internal => internal(self.message),
        }
    }
}

/// Serve one sampling call: the pre-flight and the capture that `Sample` and
/// `SampleWithResponseStream` share, answering what was served or why it was
/// refused, or why this emulator could not serve it.
///
/// The two operations reach the SAME state through this, so one trajectory can
/// mix turns served by either of them and neither can drift from the other on
/// which calls are refused, in which order, or with which sentence. What is
/// left to each of them is what genuinely differs: the response body it renders
/// (`respond`), the `Content-Type` that body carries, the `streamed` flag the
/// captured turn records, and the modelled error enum it reports a
/// [`SamplingRefusal`] through. Everything a captured turn records about the
/// REQUEST — including the `Content-Type` the caller labelled its payload with
/// ([`TurnRequest::request_content_type`]) — is derived here, from the request
/// this path is handed.
///
/// In order: HOW the call addressed the job is settled first, because that is a
/// property of the request alone and of nothing it names
/// ([`unservable_job_arn_message`]); then a request carrying no inference
/// request payload is refused; then the `JobArn` is resolved, because it names
/// the job the turn belongs to, created in the SageMaker control plane — this
/// service's model binds no operation that creates, lists or deletes one, so the
/// job is resolved against the directory that control plane writes
/// ([`job_exists`]). The member's modelled constraints (`@length` 1..256 and the
/// ARN `@pattern`) are already enforced by the time a handler runs, and they
/// admit any partition, region, account and job name: an ARN no create ever
/// minted is well formed and still names no job, so the request cannot be routed
/// to a model session and is refused rather than served an inference. Only then
/// is the turn captured, with
/// [`ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState::append_turn`]
/// refusing it — writing nothing — on the trajectory's own state and the
/// emulator's bounds.
///
/// A `respond` that could not render the whole body is the one answer here that is
/// about this EMULATOR rather than about the call
/// ([`TurnNotCaptured::BodyNotRendered`]): it captures nothing and is reported as
/// the calling operation's modelled server error, so an incomplete body is never
/// answered as a success.
pub fn serve_sampling_turn<Eng, F>(
    engine: &Eng,
    state: &::engine::ServiceState<ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState>,
    region: &str,
    request: &TurnRequest<'_>,
    respond: F,
) -> Result<ServedTurn, SamplingRefusal>
where
    Eng: Send + Sync + 'static,
    F: FnOnce(usize) -> Result<(Vec<u8>, String), ResponseBodyFailure>,
{
    if let Some(message) = unservable_job_arn_message(request.job_arn, region) {
        return Err(SamplingRefusal::invalid(message));
    }
    if request.request_body.is_empty() {
        return Err(SamplingRefusal::invalid(EMPTY_BODY_MESSAGE.to_string()));
    }
    if !job_exists(engine, request.job_arn) {
        return Err(SamplingRefusal::invalid(job_not_found_message(
            request.job_arn,
        )));
    }
    state
        .lock()
        .append_turn(request, respond)
        .map_err(|not_captured| match not_captured {
            TurnNotCaptured::Refused(refusal) => {
                let message = refusal.message(request.trajectory_id);
                if refusal.is_quota() {
                    SamplingRefusal::quota(message)
                } else {
                    // Neither sampling operation models a `ConflictException`, so a
                    // request that conflicts with the trajectory's sealed state is
                    // refused with the client error they do model.
                    SamplingRefusal::invalid(message)
                }
            }
            // Nothing the caller sent decides this one: the emulator undertook to
            // serve a body and could not render it whole, which is the server's
            // failure and is reported as one.
            TurnNotCaptured::BodyNotRendered(failure) => {
                SamplingRefusal::internal(failure.into_message())
            }
        })
}

// ---------------------------------------------------------------------------
// Inference bodies
// ---------------------------------------------------------------------------

/// The field names an OpenAI-compatible inference request body carries prompt
/// text under.
///
/// Source: the OpenAI API request bodies this service's `Body` member is
/// documented to be in ("The raw inference request body in OpenAI-compatible
/// JSON format") — chat completions bind their text to
/// `messages[].content` (a string, or `content[].text` blocks), the
/// completions endpoint to `prompt`, and the responses/embeddings endpoints to
/// `input`.
pub const PROMPT_TEXT_FIELDS: [&str; 4] = ["content", "prompt", "input", "text"];

/// How deep the prompt-text walk descends before it stops, so a deeply nested
/// request body cannot drive unbounded recursion.
const MAX_BODY_DEPTH: usize = 32;

/// Every string the body binds under a [`PROMPT_TEXT_FIELDS`] name, joined by
/// newlines in key order.
fn prompt_text_of_json(value: &serde_json::Value) -> String {
    fn walk(value: &serde_json::Value, field: Option<&str>, depth: usize, out: &mut Vec<String>) {
        if depth > MAX_BODY_DEPTH {
            return;
        }
        match value {
            serde_json::Value::String(text) => {
                if field.is_some_and(|name| PROMPT_TEXT_FIELDS.contains(&name)) {
                    out.push(text.clone());
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, field, depth + 1, out);
                }
            }
            serde_json::Value::Object(members) => {
                for (name, member) in members {
                    walk(member, Some(name.as_str()), depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    walk(value, None, 0, &mut parts);
    parts.join("\n")
}

/// The prompt text an inference request body carries.
///
/// A JSON body contributes the strings it binds under a prompt-bearing field
/// name; a body that is not JSON, or that binds no such field, contributes its
/// own bytes as text, so no request is counted as zero tokens just because this
/// emulator does not know the field it used.
#[must_use]
pub fn prompt_text_of_body(body: &[u8]) -> String {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) {
        let text = prompt_text_of_json(&value);
        if !text.trim().is_empty() {
            return text;
        }
    }
    String::from_utf8_lossy(body).into_owned()
}

/// How many tokens `text` is, counted as whitespace-separated pieces.
///
/// An approximation this emulator computes itself — no tokenizer of any model
/// family runs here — so it is the same count for the same text on every call,
/// which is what makes a reported `usage` reproducible.
#[must_use]
pub fn count_text_tokens(text: &str) -> u64 {
    u64::try_from(text.split_whitespace().count()).unwrap_or(u64::MAX)
}

/// The opaque, stable id of one turn's completion.
///
/// Derived from the trajectory's identity — the JOB the call resolves to and the
/// trajectory id, the pair the turn is stored under ([`trajectory_key`]) — and the
/// turn's position, so the same turn always reports the same id however its call
/// addressed the job, and two different turns do not collide. It is not a random
/// value: nothing about it changes between reads.
#[must_use]
pub fn completion_id(job_arn: &str, trajectory_id: &str, index: usize) -> String {
    let (job, trajectory_id) = trajectory_key(job_arn, trajectory_id);
    let mut hasher = sha2::Sha256::new();
    hasher.update(job.as_bytes());
    hasher.update([0u8]);
    hasher.update(trajectory_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(index.to_be_bytes());
    format!("chatcmpl-{}", hex::encode(&hasher.finalize()[..12]))
}

/// The assistant text a turn of this emulator answers with.
///
/// No language model runs in this emulator, so this says so, and carries only
/// facts about the turn that was actually served: which turn of the trajectory
/// it is and how many tokens of prompt it carried. It is never the request's
/// own text echoed back as if it had been generated.
#[must_use]
pub fn emulated_turn_text(turn_number: usize, prompt_tokens: u64) -> String {
    format!(
        "No language model runs in this SageMaker AgenticRFT runtime emulator, so no text was \
         generated for turn {turn_number} of this trajectory. The prompt carried {prompt_tokens} \
         token(s) and the turn has been captured on the trajectory."
    )
}

/// The `object` an OpenAI-compatible chat-completions response names itself with,
/// and the one a single chunk of a streamed completion names itself with.
const COMPLETION_OBJECT: &str = "chat.completion";
const COMPLETION_CHUNK_OBJECT: &str = "chat.completion.chunk";

/// The role the assistant's own text is attributed to, and the reason a completion
/// that ran to its end finished for — both per the OpenAI chat-completions objects
/// this service's `Body` members are documented to carry.
const ASSISTANT_ROLE: &str = "assistant";
const FINISH_REASON_STOP: &str = "stop";

/// What one captured turn's completion reports, derived once for EITHER framing.
///
/// The one document `Sample` answers with and the successive chunks
/// `SampleWithResponseStream` delivers report the same facts about the same turn, so
/// they are derived here once and neither framing can report a different turn from the
/// other.
///
/// Both of the per-job values — the turn's `id` and the `model` that served it — are
/// derived from the JOB the call resolves to ([`job_identity`]), never from the ARN
/// string the request addressed that job through, so every retained turn of ONE
/// trajectory reports one job, whichever partition, Region or account its own call
/// spelled the ARN with. No language model runs here ([`emulated_turn_text`]), so the
/// job the turn was routed to is what `model` reports.
#[derive(Debug, Clone)]
struct TurnCompletion {
    /// The turn's opaque, stable id ([`completion_id`]).
    id: String,
    /// The job the turn was routed to, which is what `model` reports.
    model: String,
    /// `created`, in whole seconds since the epoch, as the OpenAI objects carry it.
    created_secs: u64,
    /// The assistant text the turn answers with ([`emulated_turn_text`]).
    text: String,
    /// How many tokens the prompt carried, and how many the answer does.
    prompt_tokens: u64,
    completion_tokens: u64,
}

/// What the turn at `index` of the trajectory `(job_arn, trajectory_id)` names reports
/// for the prompt it was served.
fn turn_completion(
    job_arn: &str,
    trajectory_id: &str,
    index: usize,
    prompt: &[u8],
    created: SystemTime,
) -> TurnCompletion {
    let prompt_tokens = count_text_tokens(&prompt_text_of_body(prompt));
    let text = emulated_turn_text(index + 1, prompt_tokens);
    let completion_tokens = count_text_tokens(&text);
    TurnCompletion {
        id: completion_id(job_arn, trajectory_id, index),
        model: job_identity(job_arn).to_string(),
        created_secs: created
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
        text,
        prompt_tokens,
        completion_tokens,
    }
}

impl TurnCompletion {
    /// One document of either framing: the turn's own identity, the `object` the
    /// framing names, the single `choices` entry this document carries and the `usage`
    /// it reports — `null` on a chunk that reports none, which is where an
    /// OpenAI-compatible stream carries the member before the totals are known.
    fn document(
        &self,
        object: &str,
        choice: serde_json::Value,
        usage: serde_json::Value,
    ) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "object": object,
            "created": self.created_secs,
            "model": self.model,
            "choices": [choice],
            "usage": usage,
        })
    }

    /// The token totals the turn reports once its whole answer is known.
    fn usage(&self) -> serde_json::Value {
        serde_json::json!({
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "total_tokens": self.prompt_tokens + self.completion_tokens,
        })
    }
}

/// The OpenAI-compatible chat-completion envelope for one captured turn.
///
/// Shape per the OpenAI chat-completions response object, which is the format
/// this service's `Body` members are documented to carry: `id`, `object`,
/// `created`, `model`, `choices[].message`, `choices[].finish_reason` and
/// `usage`. The facts it reports about the turn are [`TurnCompletion`]'s.
#[must_use]
pub fn completion_envelope(
    job_arn: &str,
    trajectory_id: &str,
    index: usize,
    prompt: &[u8],
    created: SystemTime,
) -> serde_json::Value {
    let completion = turn_completion(job_arn, trajectory_id, index, prompt, created);
    completion.document(
        COMPLETION_OBJECT,
        serde_json::json!({
            "index": 0,
            "message": { "role": ASSISTANT_ROLE, "content": completion.text },
            "finish_reason": FINISH_REASON_STOP,
        }),
        completion.usage(),
    )
}

/// The pieces one text is DELIVERED in, one per token [`count_text_tokens`] counts.
///
/// Each piece carries its token and the whitespace that follows it (the first also
/// whatever precedes it), so the pieces concatenate back into the text byte for byte and
/// there is exactly one of them per counted token, whatever whitespace the text uses —
/// the invariant the streamed framing's "one chunk per token" rests on.
fn text_chunks(text: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = Vec::new();
    let mut in_token = false;
    for (at, character) in text.char_indices() {
        if character.is_whitespace() {
            in_token = false;
        } else if !in_token {
            in_token = true;
            starts.push(at);
        }
    }
    // The first piece reaches back to the start of the text, so nothing is dropped.
    if let Some(first) = starts.first_mut() {
        *first = 0;
    }
    let mut chunks: Vec<&str> = Vec::with_capacity(starts.len());
    for (position, start) in starts.iter().enumerate() {
        let end = starts.get(position + 1).copied().unwrap_or(text.len());
        if let Some(chunk) = text.get(*start..end) {
            chunks.push(chunk);
        }
    }
    chunks
}

/// The successive chunks of ONE streamed turn's completion, in the order they are
/// delivered.
///
/// The stream is "composed of successive payload chunks"
/// (`smithy_query(query="doc", shape="ResponseStream")`), so the completion is
/// delivered as a SERIES rather than in one piece: one chunk per token of the
/// assistant text ([`text_chunks`], one piece per token [`count_text_tokens`] counts),
/// each carrying its own text as the `delta` an OpenAI-compatible stream reports a
/// chunk's increment in — and then a last chunk that carries no text, the
/// `finish_reason` the completion ended for and the turn's `usage`. A client that
/// concatenates the deltas reconstructs exactly the text [`completion_envelope`]
/// reports in one document, so the two framings deliver the same answer.
#[must_use]
pub fn stream_chunk_documents(
    job_arn: &str,
    trajectory_id: &str,
    index: usize,
    prompt: &[u8],
    created: SystemTime,
) -> Vec<serde_json::Value> {
    let completion = turn_completion(job_arn, trajectory_id, index, prompt, created);
    let mut documents: Vec<serde_json::Value> = text_chunks(&completion.text)
        .into_iter()
        .enumerate()
        .map(|(position, piece)| {
            // The role is on the first chunk's delta alone, as an OpenAI-compatible
            // stream reports it: every later chunk increments the same message.
            let delta = if position == 0 {
                serde_json::json!({ "role": ASSISTANT_ROLE, "content": piece })
            } else {
                serde_json::json!({ "content": piece })
            };
            completion.document(
                COMPLETION_CHUNK_OBJECT,
                serde_json::json!({
                    "index": 0,
                    "delta": delta,
                    "finish_reason": serde_json::Value::Null,
                }),
                serde_json::Value::Null,
            )
        })
        .collect();
    documents.push(completion.document(
        COMPLETION_CHUNK_OBJECT,
        serde_json::json!({
            "index": 0,
            "delta": {},
            "finish_reason": FINISH_REASON_STOP,
        }),
        completion.usage(),
    ));
    documents
}

/// The sentence a sampling call is reported with when this emulator could not render
/// the response body it undertook to serve.
///
/// It names WHICH part of the body could not be rendered and what the rendering said
/// about it, and nothing the caller sent, because the condition is a property of this
/// emulator's own rendering and of no value in the request — the same reason
/// [`NO_STATE_STORE_MESSAGE`] names the emulator.
#[must_use]
pub fn unrendered_body_message(part: &str, cause: &str) -> String {
    format!(
        "the AgenticRFT runtime emulator could not render {part} of the inference response for \
         this turn: {cause}"
    )
}

/// How the non-streaming body's one document is named in [`unrendered_body_message`].
const COMPLETION_DOCUMENT_PART: &str = "the completion document";

/// One document of an inference response, encoded as the bytes it travels as, or why
/// it could not be ([`unrendered_body_message`]).
fn encode_document(
    part: &str,
    document: &serde_json::Value,
) -> Result<Vec<u8>, ResponseBodyFailure> {
    serde_json::to_vec(document).map_err(|error| {
        ResponseBodyFailure::new(unrendered_body_message(part, &error.to_string()))
    })
}

/// The frames the chunk documents of ONE streamed turn are delivered as: one
/// [`PAYLOAD_PART_EVENT`] event per chunk, concatenated in order.
///
/// The frames are written by the shared seam every streaming data plane of this
/// project frames an event body with
/// (`service_common::event_stream::frame_payload_event`), so one chunk is one frame,
/// announcing the media type that chunk is in ([`JSON_CONTENT_TYPE`]).
///
/// A chunk that cannot be encoded or framed stops the whole body: the frames before it
/// are NOT answered, because a stream missing one chunk delivers text a client's
/// concatenation of the deltas cannot reconstruct, under totals describing text it
/// never received. The failure is reported instead ([`ResponseBodyFailure`]), and it
/// names which chunk of how many it was.
pub fn frame_stream_chunks(
    documents: &[serde_json::Value],
) -> Result<Vec<u8>, ResponseBodyFailure> {
    let total = documents.len();
    let mut body = Vec::new();
    for (position, document) in documents.iter().enumerate() {
        let part = format!("chunk {} of {total}", position + 1);
        let payload = encode_document(&part, document)?;
        let frame = ::service_common::event_stream::frame_payload_event(
            PAYLOAD_PART_EVENT,
            JSON_CONTENT_TYPE,
            payload,
        )
        .map_err(|error| {
            ResponseBodyFailure::new(unrendered_body_message(&part, &error.to_string()))
        })?;
        body.extend_from_slice(&frame);
    }
    Ok(body)
}

/// The non-streaming response body for one captured turn, or why it could not be
/// rendered ([`ResponseBodyFailure`]).
pub fn sample_response_body(
    job_arn: &str,
    trajectory_id: &str,
    index: usize,
    prompt: &[u8],
    created: SystemTime,
) -> Result<Vec<u8>, ResponseBodyFailure> {
    let envelope = completion_envelope(job_arn, trajectory_id, index, prompt, created);
    encode_document(COMPLETION_DOCUMENT_PART, &envelope)
}

/// The streamed response body for one captured turn: the successive chunks of the
/// same completion ([`stream_chunk_documents`]), each delivered as ONE
/// [`PAYLOAD_PART_EVENT`] event of an event-stream body ([`frame_stream_chunks`]).
///
/// That is the delivery the model documents for this member — "a series of PayloadPart
/// events" — under the media type an event-delivered body carries
/// ([`EVENT_STREAM_CONTENT_TYPE`]), while each frame announces the media type its own
/// chunk is in ([`JSON_CONTENT_TYPE`]).
///
/// `Err` when any chunk could not be rendered, so the caller of this is never handed a
/// body with a chunk missing to serve as a success.
pub fn sample_stream_response_body(
    job_arn: &str,
    trajectory_id: &str,
    index: usize,
    prompt: &[u8],
    created: SystemTime,
) -> Result<Vec<u8>, ResponseBodyFailure> {
    frame_stream_chunks(&stream_chunk_documents(
        job_arn,
        trajectory_id,
        index,
        prompt,
        created,
    ))
}

