// SPDX-License-Identifier: CC0-1.0

//! The recommendation plane's state: the recommendation jobs this service holds.
//!
//! A recommendation is MINTED by `StartRecommendation` — the call that starts it chooses
//! what is to be optimized (a system prompt or a set of tool descriptions), the agent
//! traces the optimization is read from and the evaluators that judge it, and this
//! emulator mints the `recommendationId` and the ARN it is addressed by
//! ([`mint_recommendation_id`], [`recommendation_arn`]). `GetRecommendation` reports one of
//! them back, so a `recommendationId` this plane holds no job for is refused with the
//! shared not-found sentence ([`super::resource_not_found_message`]).
//!
//! A job's `status` is read off the CLOCK rather than stored: `StartRecommendation` answers
//! 202 Accepted, so a job that was just started is still `PENDING`, is `IN_PROGRESS` once
//! [`RECOMMENDATION_TRANSITION_SPAN`] has passed and has run to its end one span after that,
//! with no call needed to make it so ([`RecommendationRecord::status_as_of`]). Nothing is
//! slept for and nothing is written by a read: the instants a transition falls due follow
//! from the instant the job was started.
//!
//! What such a job does NOT carry is a recommendation: an optimized system prompt or tool
//! description is a generative model's output, and no model runs in this emulator, so
//! `recommendationResult` is absent from every read of a job however far its lifecycle has
//! run — the same reason the sibling batch-evaluation plane reports no `evaluationResults`
//! ([`super::batch_evaluations`]).
//!
//! The plane has an explicit ceiling: `StartRecommendation` is its growth site and a caller
//! chooses both the names it starts jobs under and the `clientToken` each insert is recorded
//! with, so it is bounded by [`MAX_RECOMMENDATIONS`] and
//! [`MAX_RECOMMENDATION_IDEMPOTENCY_RECORDS`], each evicting its least recently started
//! record once that maximum is passed.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use crate::ops::types::RecommendationConfig;

use super::{
    resource_not_found_message, ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState,
    NotFoundResource, ARN_SERVICE,
};

/// The most recommendation jobs this emulator retains; the least recently started one is
/// evicted once the store passes it.
///
/// An EMULATOR ceiling, not an AWS quota: every `StartRecommendation` appends a record, so
/// without one a caller looping on the start would grow the process heap without end.
pub const MAX_RECOMMENDATIONS: usize = 256;

/// The most `StartRecommendation` `clientToken` records this emulator retains.
pub const MAX_RECOMMENDATION_IDEMPOTENCY_RECORDS: usize = 1_000;

/// How long each step of a recommendation job's lifecycle takes: `PENDING` until one span
/// has passed, `IN_PROGRESS` for the span after that.
///
/// `StartRecommendation` answers 202 Accepted — the job is accepted for execution rather
/// than finished — and AWS publishes no duration for how long analyzing a set of agent
/// traces takes, so this span is the EMULATOR's own: long enough that a caller which starts
/// a job and reads it back at once still observes the transient status, short enough not to
/// hold a test suite up.
pub const RECOMMENDATION_TRANSITION_SPAN: Duration = Duration::from_secs(3);

/// `RecommendationStatus` for a job that has been accepted and has not started running yet
/// (source: smithy_query query="shape" shape="RecommendationStatus", values PENDING |
/// IN_PROGRESS | COMPLETED | FAILED | DELETING — the same list the wire-value table
/// [`crate::ops::types::RECOMMENDATION_STATUS_VALUES`] carries).
pub const RECOMMENDATION_STATUS_PENDING: &str = "PENDING";

/// `RecommendationStatus` for a job that is running, from the same enum.
pub const RECOMMENDATION_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// `RecommendationStatus` for a job that has run to its end, from the same enum.
pub const RECOMMENDATION_STATUS_COMPLETED: &str = "COMPLETED";

/// One recommendation job: what `StartRecommendation` persisted, which is what every later
/// read of the job reports.
#[derive(Debug, Clone)]
pub struct RecommendationRecord {
    /// Minted by [`mint_recommendation_id`]; never client-supplied.
    pub recommendation_id: String,
    /// Minted by [`recommendation_arn`] for the region the starting request was signed for.
    pub recommendation_arn: String,
    pub name: String,
    pub description: Option<String>,
    /// `RecommendationType`: which of the agent's configurations this job optimizes.
    pub r#type: String,
    /// What is to be optimized, where the agent traces come from and how the result is to
    /// be judged, as the starting request asked for it.
    pub recommendation_config: RecommendationConfig,
    pub kms_key_arn: Option<String>,
    pub tags: Option<HashMap<String, String>>,
    pub created_at: SystemTime,
    /// The value [`ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState::next_seq`]
    /// handed this job: its eviction order, and what keeps two jobs started in the same
    /// millisecond apart.
    pub seq: u64,
}

impl RecommendationRecord {
    /// A job as the call that starts it leaves it: the configuration that call asked for,
    /// started at `created_at`.
    #[allow(clippy::too_many_arguments)]
    pub fn started(
        seq: u64,
        region: &str,
        name: String,
        description: Option<String>,
        r#type: String,
        recommendation_config: RecommendationConfig,
        kms_key_arn: Option<String>,
        tags: Option<HashMap<String, String>>,
        created_at: SystemTime,
    ) -> Self {
        let recommendation_id = mint_recommendation_id(&name, created_at, seq);
        Self {
            recommendation_arn: recommendation_arn(region, &recommendation_id),
            recommendation_id,
            name,
            description,
            r#type,
            recommendation_config,
            kms_key_arn,
            tags,
            created_at,
            seq,
        }
    }

    /// The instant this job starts running, or `None` when that instant is not
    /// representable (so nothing can be past it).
    pub fn running_at(&self) -> Option<SystemTime> {
        self.created_at.checked_add(RECOMMENDATION_TRANSITION_SPAN)
    }

    /// The instant this job has run to its end, read the same way as [`Self::running_at`]:
    /// one more span after it started running.
    pub fn finished_at(&self) -> Option<SystemTime> {
        self.running_at()
            .and_then(|running_at| running_at.checked_add(RECOMMENDATION_TRANSITION_SPAN))
    }

    /// This job's `RecommendationStatus` at `now`: `PENDING` until it starts running,
    /// `IN_PROGRESS` while it is, and `COMPLETED` once it has run to its end. Read off the
    /// stored start instant and the clock, so a report of the job states the transition that
    /// was already due without writing anything.
    pub fn status_as_of(&self, now: SystemTime) -> &'static str {
        match (self.running_at(), self.finished_at()) {
            (_, Some(finished_at)) if now >= finished_at => RECOMMENDATION_STATUS_COMPLETED,
            (Some(running_at), _) if now >= running_at => RECOMMENDATION_STATUS_IN_PROGRESS,
            _ => RECOMMENDATION_STATUS_PENDING,
        }
    }

    /// When this job last changed at `now`: the instant of the most recent lifecycle
    /// transition the clock has made due, which is its start instant while it is still
    /// `PENDING`.
    pub fn updated_at_as_of(&self, now: SystemTime) -> SystemTime {
        match (self.running_at(), self.finished_at()) {
            (_, Some(finished_at)) if now >= finished_at => finished_at,
            (Some(running_at), _) if now >= running_at => running_at,
            _ => self.created_at,
        }
    }
}

/// Mint a `recommendationId` for a job of `name` started at `created_at`.
///
/// `RecommendationId` publishes the pattern `^[0-9a-zA-Z_-]{1,48}-[0-9A-Z]{10}$`, so the id
/// is the name the request asked for (itself `^[a-zA-Z][a-zA-Z0-9_-]{0,47}$`, so every
/// character of it is one the id admits) followed by a ten-character discriminator — the low
/// bits of the creation instant in epoch milliseconds and of the engine-wide sequence, five
/// hex digits each, which keeps two jobs started in one millisecond apart.
///
/// The discriminator's alphabet is what keeps this off
/// [`super::mint_named_resource_id`], which spells the same two fields in LOWERCASE hex for
/// the shapes whose pattern ends `[a-zA-Z0-9]{10}`: this one admits uppercase and digits
/// only.
pub fn mint_recommendation_id(name: &str, created_at: SystemTime, seq: u64) -> String {
    let millis = created_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_millis());
    format!("{name}-{:05X}{:05X}", millis & 0xf_ffff, seq & 0xf_ffff)
}

/// The ARN a recommendation job is addressed by in `region`.
///
/// `RecommendationArn` publishes
/// `^arn:aws[a-zA-Z-]*:bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:recommendation/[0-9a-zA-Z_-]{1,48}-[0-9A-Z]{10}$`
/// (source: smithy_query query="operation" operation="StartRecommendation"), so the resource
/// segment is `recommendation/<recommendationId>` — which is also the path segment the
/// operation is bound to (`/recommendations`), singular.
pub fn recommendation_arn(region: &str, recommendation_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("recommendation/{recommendation_id}"),
    )
}

impl ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState {
    /// The recommendation job this `StartRecommendation` `clientToken` already started, or
    /// `None` when it has started none this store still holds.
    pub fn recommendation_for_token(&self, client_token: &str) -> Option<&RecommendationRecord> {
        self.recommendation_idempotency
            .get(client_token)
            .and_then(|recommendation_id| self.recommendations.get(recommendation_id))
    }

    /// Store a started recommendation job, recording `client_token` as the token that
    /// started it, and hold every bound this plane declares.
    pub fn insert_recommendation(
        &mut self,
        record: RecommendationRecord,
        client_token: Option<String>,
    ) {
        if let Some(token) = client_token {
            self.recommendation_idempotency
                .insert(token, record.recommendation_id.clone());
        }
        self.recommendations
            .insert(record.recommendation_id.clone(), record);

        while self.recommendations.len() > MAX_RECOMMENDATIONS {
            // The least recently started job gives way first; the jobs a live workflow just
            // started are the ones that stay readable.
            let Some(oldest) = self
                .recommendations
                .values()
                .min_by_key(|held| held.seq)
                .map(|held| held.recommendation_id.clone())
            else {
                break;
            };
            self.recommendations.remove(&oldest);
            // The tokens that pointed at it go with it: a token whose job is gone would
            // otherwise let a replayed start mint a SECOND job instead of answering with the
            // one it already started.
            self.recommendation_idempotency
                .retain(|_, held| held != &oldest);
        }
        while self.recommendation_idempotency.len() > MAX_RECOMMENDATION_IDEMPOTENCY_RECORDS {
            // A token whose job is already gone is of no use to a replay, so it gives way
            // before one that can still be answered.
            let Some(oldest) = self
                .recommendation_idempotency
                .iter()
                .min_by_key(|(token, recommendation_id)| {
                    (
                        self.recommendations
                            .get(*recommendation_id)
                            .map_or(0, |held| held.seq),
                        (*token).clone(),
                    )
                })
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            self.recommendation_idempotency.remove(&oldest);
        }
    }

    /// The recommendation job a read addressed, or the sentence naming it as the missing
    /// resource — the SHARED not-found wording this service words every missed lookup with.
    pub fn resolve_recommendation(
        &self,
        recommendation_id: &str,
    ) -> Result<&RecommendationRecord, String> {
        self.recommendations.get(recommendation_id).ok_or_else(|| {
            resource_not_found_message(NotFoundResource::Recommendation, recommendation_id)
        })
    }
}
