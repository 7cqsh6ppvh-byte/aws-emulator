// SPDX-License-Identifier: CC0-1.0

//! The Recovery Plan resource: what the store holds for one plan, how a plan is
//! reported on the wire, and how a plan nothing holds is refused.
//!
//! A Recovery Plan is addressed by its ARN rather than by its id
//! (`GetRecoveryPlanRequest$recoveryPlanArn`), so the two directions of that
//! addressing live here together: [`arn`] builds a plan's ARN from the id the store
//! keys it by, and [`id_from_arn`] reads that id back out of an ARN a request named.
//!
//! The ONE place a stored plan becomes a wire plan ([`RecoveryPlanRecord::to_wire`]),
//! so a created plan and a plan read back cannot disagree about any member — and the
//! one place a plan's `status` is decided.
//!
//! The ONE place an ARN a request named becomes the stored plan it addresses, too
//! ([`ComAmazonawsDrsElasticdisasterrecoveryserviceState::recovery_plan`] and its two
//! siblings), so the read, the update and the delete of a plan cannot disagree about
//! which plan an ARN names or about whether this service holds it.

use std::collections::HashMap;

use super::recovery_plan_steps::RecoveryPlanStepRecord;
use super::ComAmazonawsDrsElasticdisasterrecoveryserviceState;
use crate::ops::types::{
    ConflictException, RecoveryPlan, RecoveryPlanStepConfiguration, RecoveryPlanSummary,
    ResourceNotFoundException,
};

/// The prefix of every Recovery Plan id: the model's `RecoveryPlanID` is
/// `^plan-[0-9a-zA-Z]{17,59}$` (length 22..64), which the 17-character suffix
/// [`crate::state::ComAmazonawsDrsElasticdisasterrecoveryserviceState::next_id`]
/// mints satisfies at its shortest form.
pub const ID_PREFIX: &str = "plan";

/// The resource part of a Recovery Plan's ARN, as the resource's own ARN template
/// spells it (`RecoveryPlanResource`: `recovery-plan/{recoveryPlanID}`).
///
/// Public because the tagging route reads the KIND of resource an ARN addresses off the
/// same prefixes (`crate::state::tags`), and the two must not spell it differently.
pub const ARN_RESOURCE_PREFIX: &str = "recovery-plan/";

/// How this service names the Recovery Plan resource when it reports one in an
/// error: the `resourceType` of a not-found refusal, and the subject of its message.
pub const RESOURCE_TYPE: &str = "Recovery Plan";

/// The status of a plan that can be executed, from the model's `RecoveryPlanStatus`
/// (see `crate::ops::types::RECOVERY_PLAN_STATUS_VALUES`), documented as "executable".
pub const STATUS_ACTIVE: &str = "ACTIVE";

/// The status of a plan whose steps cannot be executed: the same enum documents
/// `INVALID` as a plan that "has no `SERVER` type steps and cannot be executed".
pub const STATUS_INVALID: &str = "INVALID";

/// How many Recovery Plans the store holds before `CreateRecoveryPlan` refuses with
/// the modelled `ServiceQuotaExceededException`.
///
/// This is the emulator's OWN bound on the store, not a claim about any account's
/// AWS quota (Service Quotas is not modelled here). It is set far above any workflow
/// an emulator serves, and it is what stops a caller growing the state without end.
pub const QUOTA: usize = 1_000;

/// The create one `clientToken` was spent on: the token itself, and the parameters
/// the request that carried it stated.
///
/// The parameters are kept as that REQUEST stated them rather than read back off the
/// plan, because a plan's own members change after it is created
/// (`UpdateRecoveryPlan`, the tagging route) while the request a token was spent on
/// does not. A repeat of a create is the same request — and so is answered with the
/// plan the token already minted — only when it states those same parameters; a
/// create carrying a spent token with other parameters is a DIFFERENT request under
/// that token, which is the conflict `crate::state::idempotency_token_reused` builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenedCreate {
    /// The non-empty `clientToken` the create carried. An empty token names no
    /// request, so a create carrying one spends nothing (see
    /// `crate::ops::create_recovery_plan`).
    pub token: String,
    /// `name`, as that create stated it.
    pub name: String,
    /// `description`, as that create stated it — absent when it named none, which is
    /// a different request from one naming the empty description.
    pub description: Option<String>,
    /// `tags`, as that create stated them: a create that named none spent its token
    /// on the empty set, which is what the plan it minted carries.
    pub tags: HashMap<String, String>,
}

/// A stored Recovery Plan: the members a create supplies, the ones the service
/// assigns (`id`, `arn`, `createdAt`, `updatedAt`), the create a `clientToken` was
/// spent on, and the steps the plan orchestrates.
#[derive(Debug, Clone, Default)]
pub struct RecoveryPlanRecord {
    /// The `RecoveryPlanID` the store keys this plan by, and the resource part of
    /// [`Self::arn`].
    pub id: String,
    pub arn: String,
    pub name: String,
    pub description: Option<String>,
    /// A plan always carries a tag set, so a create that named none stores an empty
    /// one: the service reports this member whether or not a client sent it.
    pub tags: HashMap<String, String>,
    /// `createdAt`, as the model's `ISO8601DatetimeString`; never changed after the
    /// create that minted the plan.
    pub created_at: String,
    /// `updatedAt`: the instant of the last call that changed this plan, which is
    /// the create until one does.
    pub updated_at: String,
    /// The tokened create that minted this plan, which is what makes a repeat of
    /// that create report THIS plan instead of minting a second one — and what makes
    /// a create reusing its token for other parameters a conflict. `None` for a
    /// create that named no token.
    pub tokened_create: Option<TokenedCreate>,
    /// The steps this plan orchestrates, in step order. A plan is created holding
    /// none — steps are added by the step operations (see
    /// `crate::state::recovery_plan_steps`) — and a plan that holds steps has their
    /// composition judged by [`Self::status`].
    pub steps: Vec<RecoveryPlanStepRecord>,
}

impl RecoveryPlanRecord {
    /// Whether any step this plan holds is a `SERVER` step — a step that recovers
    /// source servers, the modelled `RecoveryPlanStepConfiguration` being a union of
    /// exactly that and a timed pause.
    ///
    /// The ONE scan over a plan's step composition: the plan's own [`Self::status`]
    /// reads it, and so does the rule that decides whether a plan has an execution to
    /// start (`crate::state::recovery_plan_executions`), so the two cannot disagree
    /// about what a plan's steps amount to.
    pub fn has_server_step(&self) -> bool {
        self.steps.iter().any(|held| {
            matches!(
                held.step.configuration,
                RecoveryPlanStepConfiguration::serverStepConfiguration(_)
            )
        })
    }

    /// The plan's `status`: [`STATUS_ACTIVE`] for a plan whose steps do not make it
    /// unexecutable, [`STATUS_INVALID`] for one whose step composition does.
    ///
    /// A plan is executable from the moment it is created, and only the composition
    /// of the steps it ACTUALLY holds can degrade it: the model documents `INVALID`
    /// as "the plan has no `SERVER` type steps and cannot be executed", which is a
    /// statement about a plan whose steps leave nothing to recover — a plan holding
    /// no step at all is not yet composed, so there is nothing to judge and it
    /// reports `ACTIVE`, as the service does for every plan a create has just
    /// minted.
    pub fn status(&self) -> &'static str {
        if self.steps.is_empty() || self.has_server_step() {
            STATUS_ACTIVE
        } else {
            STATUS_INVALID
        }
    }

    /// The stored plan as the modelled `RecoveryPlan` structure — the output member
    /// of every operation that reports one plan.
    pub fn to_wire(&self) -> RecoveryPlan {
        RecoveryPlan {
            recovery_plan_arn: self.arn.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            status: self.status().to_string(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            tags: Some(self.tags.clone()),
        }
    }

    /// The stored plan as the modelled `RecoveryPlanSummary` structure — the item
    /// shape of the operation that enumerates the account's plans.
    ///
    /// A summary is the same plan reported with fewer members: it carries no
    /// `description` and no `tags`, and every member it DOES carry is read off the
    /// same stored record (and the same derived [`Self::status`]) as
    /// [`Self::to_wire`], so a listed plan and a plan read back cannot disagree.
    pub fn to_summary(&self) -> RecoveryPlanSummary {
        RecoveryPlanSummary {
            recovery_plan_arn: self.arn.clone(),
            name: self.name.clone(),
            status: self.status().to_string(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

/// The ARN of a Recovery Plan:
/// `arn:aws:drs:<region>:<account>:recovery-plan/<recoveryPlanID>`, the resource's
/// own ARN template.
pub fn arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn("drs", region, &format!("{ARN_RESOURCE_PREFIX}{id}"))
}

/// The Region a plan's ARN carries, read through the shared ARN parse
/// (`service_common::arn`), or `None` for a value that is not a well-formed resource
/// ARN. It is the Region the create that minted the plan was signed for (see [`arn`]).
///
/// It is what scopes a plan's name to a Region: the store holds the plans of every
/// Region a caller has signed for, and a plan is addressed only under the Region its
/// own ARN names (see [`ComAmazonawsDrsElasticdisasterrecoveryserviceState::recovery_plan`]).
pub fn arn_region(plan_arn: &str) -> Option<&str> {
    ::service_common::arn::parse(plan_arn).map(|arn| arn.region)
}

/// The Recovery Plan id an ARN addresses, or `None` for an ARN that addresses no
/// plan of this service.
///
/// An ARN is `arn:<partition>:<service>:<region>:<account>:<resource>`, and a plan's
/// resource part is [`ARN_RESOURCE_PREFIX`] followed by the id the store keys it by,
/// so this is the read that turns an ARN a request named into a store lookup.
pub fn id_from_arn(arn: &str) -> Option<&str> {
    let resource = arn.splitn(6, ':').nth(5)?;
    let id = resource.strip_prefix(ARN_RESOURCE_PREFIX)?;
    (!id.is_empty()).then_some(id)
}

/// The modelled `ConflictException` (HTTP 409) for a create under a `name` a live
/// plan of the same Region already holds.
///
/// The ONE place that refusal is built. Its text is fixed but for the `name` the
/// REQUEST asked for, which is the value the caller has to act on: the name is the
/// key it addressed the plan by, and the refusal says that key is taken. The plan
/// holding it is not named, because the conflict is about the name rather than about
/// a resource the caller addressed.
pub fn name_taken(name: &str) -> ConflictException {
    ConflictException {
        message: Some(format!("A recovery plan with name '{name}' already exists.")),
        code: None,
        resource_id: None,
        resource_type: None,
    }
}

/// The modelled `ResourceNotFoundException` (HTTP 404) for a Recovery Plan this
/// store does not hold.
///
/// The ONE place that refusal is built, so every plan operation reports the same
/// `resourceType`, the same `resourceId` (the ARN the request named, verbatim) and
/// the same message.
///
/// The message names the plan the request asked for by its `recoveryPlanID` — the
/// id [`id_from_arn`] reads out of the ARN — because that is the identifier of the
/// resource the service could not find, and it is what a client parses back out of
/// the text. An ARN carrying no plan id addresses no plan at all, so there is no id
/// to name and the value the request supplied is reported instead.
pub fn not_found(plan_arn: &str) -> ResourceNotFoundException {
    let plan_id = id_from_arn(plan_arn).unwrap_or(plan_arn);
    ResourceNotFoundException {
        message: Some(format!("Recovery plan '{plan_id}' not found.")),
        code: None,
        resource_id: Some(plan_arn.to_string()),
        resource_type: Some(RESOURCE_TYPE.to_string()),
    }
}

impl ComAmazonawsDrsElasticdisasterrecoveryserviceState {
    /// The stored plan `plan_arn` addresses, or `None` for an ARN this service holds
    /// no plan for.
    ///
    /// The ONE reading every plan operation performs: the id the ARN carries is what
    /// the store is keyed by, and the stored plan's own ARN has to equal the one the
    /// request named in full — so an ARN carrying a stored plan's id under another
    /// partition, Region or account addresses nothing here.
    pub fn recovery_plan(&self, plan_arn: &str) -> Option<&RecoveryPlanRecord> {
        id_from_arn(plan_arn)
            .and_then(|id| self.recovery_plans.get(id))
            .filter(|plan| plan.arn == plan_arn)
    }

    /// The live plan of `region` holding `name`, or `None` when that name is free
    /// there.
    ///
    /// A plan's name is the key a client addresses it by within a Region, so at most
    /// one live plan of a Region holds one name: this is the reading a create
    /// performs before it mints anything (`crate::ops::create_recovery_plan`), and a
    /// plan taken out of the store frees its name by leaving this reading with
    /// nothing to find. The Region is read off each stored plan's own ARN
    /// ([`arn_region`]), so a name held in one Region is free in every other.
    pub fn recovery_plan_named(&self, region: &str, name: &str) -> Option<&RecoveryPlanRecord> {
        self.recovery_plans
            .values()
            .find(|plan| plan.name == name && arn_region(&plan.arn) == Some(region))
    }

    /// The plan minted by the create that carried `token` in `region`, or `None` when
    /// no plan of that Region was minted under it.
    ///
    /// `clientToken` is modelled `@idempotencyToken`, so it names ONE create: this is
    /// the reading that decides whether a create is a repeat, and the
    /// [`TokenedCreate`] on the plan it answers is what that repeat is compared
    /// against. A token is spent within the Region it was carried in — the same scope
    /// the plan's name is a key in ([`Self::recovery_plan_named`]) — so a create signed
    /// for another Region repeats nothing and mints a plan of its own.
    pub fn recovery_plan_created_with(
        &self,
        region: &str,
        token: &str,
    ) -> Option<&RecoveryPlanRecord> {
        self.recovery_plans.values().find(|plan| {
            arn_region(&plan.arn) == Some(region)
                && plan
                    .tokened_create
                    .as_ref()
                    .is_some_and(|spent| spent.token == token)
        })
    }

    /// The same plan, to CHANGE: what an operation that updates a plan mutates, so
    /// the write lands on the record every read reports.
    pub fn recovery_plan_mut(&mut self, plan_arn: &str) -> Option<&mut RecoveryPlanRecord> {
        id_from_arn(plan_arn)
            .and_then(|id| self.recovery_plans.get_mut(id))
            .filter(|plan| plan.arn == plan_arn)
    }

    /// Take the plan `plan_arn` addresses OUT of the store, answering the record that
    /// was removed, or `None` when this service holds no such plan.
    ///
    /// The plan's tags live on the record (`crate::state::tags`), so they leave with
    /// it: nothing of a deleted plan is left for a later read to report.
    pub fn remove_recovery_plan(&mut self, plan_arn: &str) -> Option<RecoveryPlanRecord> {
        // The same full-ARN reading as the lookups above, performed BEFORE the
        // removal: an ARN that addresses no plan of this account must not remove the
        // plan that happens to carry its id.
        let id = self.recovery_plan(plan_arn)?.id.clone();
        self.recovery_plans.remove(&id)
    }
}

/// How many digits the fractional-second field of a rendered instant carries: the
/// microsecond resolution this service reports an instant at.
const FRACTION_DIGITS: usize = 6;

/// How a rendered instant spells the UTC zone it is in: the offset written out as a
/// number, which is the designator this service's date-time strings carry.
const UTC_OFFSET: &str = "+00:00";

/// `at` as the form this service reports an `ISO8601DatetimeString` in — the
/// date-time members of a Recovery Plan (`createdAt`, `updatedAt`) and of a Recovery
/// Plan execution (`startedAt`, `completedAt`).
///
/// The form is the RFC-3339 date-time of the instant in UTC, with a
/// [`FRACTION_DIGITS`]-digit fractional-second field and the UTC zone spelled as the
/// numeric offset [`UTC_OFFSET`] rather than as `Z`:
/// `YYYY-MM-DDThh:mm:ss.ffffff+00:00`, the 32 characters the member's modelled length
/// (19..32) tops out at. The modelled `@pattern` of `ISO8601DatetimeString` admits
/// only the `Z` designator and leaves the fraction optional and of any width, so it
/// is narrower than what the service serves: the recorded responses carry the
/// numeric-offset form, which is the same instant written the other way RFC 3339
/// allows, and that is what a client of this API reads.
///
/// One width for every instant is what lets a client read these members with a single
/// fixed-width reader, and what makes two rendered instants order as TEXT the way the
/// instants they name order in time.
///
/// The calendar rendering fails only for an instant outside the years that form
/// covers, which the host clock does not produce; such an instant falls back to
/// [`EPOCH_INSTANT`] rather than to an empty string, so what is stored and reported
/// always has this form.
pub fn iso8601(at: std::time::SystemTime) -> String {
    let at = ::aws_smithy_types::DateTime::from(at);
    // The calendar part is rendered from the WHOLE second, through the tree's one
    // date-time rendering (`service_common::date_time_json`), so the fraction that
    // renderer would write for a sub-second reading — as wide as that reading happened
    // to need, and narrower still once its trailing zeroes are trimmed — never reaches
    // the member: the one fraction this service reports is written from the reading's
    // own sub-second part instead, TRUNCATED to the resolution it reports rather than
    // rounded, so the instant named is at or before the reading and never names a
    // moment that has not happened yet.
    let Some(whole_second) = ::service_common::date_time_json::date_time_text(
        &::aws_smithy_types::DateTime::from_secs(at.secs()),
    ) else {
        return EPOCH_INSTANT.to_string();
    };
    let seconds = whole_second.trim_end_matches('Z');
    let fraction = at.subsec_nanos() / 1_000;
    format!("{seconds}.{fraction:0>FRACTION_DIGITS$}{UTC_OFFSET}")
}

/// The instant an unrenderable clock reading is reported as: the start of the Unix
/// epoch, in the same form [`iso8601`] writes every instant with.
const EPOCH_INSTANT: &str = "1970-01-01T00:00:00.000000+00:00";

/// The instant of the call now being served, in that same form: what a create
/// stamps both of a plan's timestamps with, and what a later change stamps
/// `updatedAt` with.
pub fn now() -> String {
    iso8601(std::time::SystemTime::now())
}
