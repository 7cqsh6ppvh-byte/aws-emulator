// SPDX-License-Identifier: CC0-1.0

//! The Recovery Plan Step resource: what the store holds for one step of a plan,
//! where a new step lands in the plan's order, and the composition rule a step
//! creation is judged against.
//!
//! A step is not addressed on its own in the store: it belongs to the plan that
//! orchestrates it (`crate::state::recovery_plans::RecoveryPlanRecord::steps`), held
//! in step order, so the plan's own record is the one place a step is read from and
//! written to — a plan read back and the steps listed for it cannot disagree about
//! what the plan holds.
//!
//! Two decisions live here, once each, so the create, the listing and any later step
//! operation cannot spell them differently:
//!
//! * the order a step takes ([`RecoveryPlanRecord::step_position`] and
//!   [`RecoveryPlanRecord::insert_step`]): `stepOrder` is modelled "the order of a
//!   step within a Recovery Plan (1-based)", so it names the position the new step
//!   takes among the steps the plan already holds, and every step the plan holds
//!   reports its own 1-based position — the orders of a plan stay distinct and
//!   contiguous, which is what `ReorderRecoveryPlanSteps` ("a complete ordered list
//!   of step ARNs") addresses them by;
//! * what a WAIT step may not be ([`is_wait`] and [`WAIT_CANNOT_BE_FIRST_MESSAGE`]):
//!   a WAIT step is a "timed pause between steps", so it is meaningless in the first
//!   position of a plan and a creation that would put it there is refused;
//! * which servers a SERVER step may recover ([`unresolved_servers`]): a SERVER step
//!   names the source servers it recovers, so the step can only be composed out of
//!   source servers this account holds (`crate::state::source_servers`).

use super::recovery_plans::RecoveryPlanRecord;
use super::ComAmazonawsDrsElasticdisasterrecoveryserviceState;
use crate::ops::types::{RecoveryPlanStep, RecoveryPlanStepConfiguration};

/// The prefix of every Recovery Plan Step id. The model declares no id shape for a
/// step — a step is addressed by its ARN alone — so this is the service's own
/// spelling, in the same `<prefix>-<17 base-62 characters>` form
/// [`crate::state::ComAmazonawsDrsElasticdisasterrecoveryserviceState::next_id`]
/// mints every id of this service in.
pub const ID_PREFIX: &str = "step";

/// What a step's ARN adds to the ARN of the plan that holds it: the step is a
/// sub-resource of its plan, and the model gives it no ARN template of its own (there
/// is no step `resource` shape), so its ARN is its plan's ARN followed by this and
/// the step's id.
///
/// Deriving it from the plan's ARN is what makes a step's ARN carry the same
/// partition, Region and account as the plan it belongs to, and what lets a step ARN
/// be read back to the plan that holds it.
pub const ARN_INFIX: &str = "/step/";

/// How this service names the Recovery Plan Step resource when it reports one in an
/// error: the `resourceType` of a refusal about a step.
pub const RESOURCE_TYPE: &str = "Recovery Plan Step";

/// How many steps one Recovery Plan holds.
///
/// It is the model's own bound rather than a quota of the emulator's: a step's
/// `stepOrder` is `@range(min: 1, max: 20)` and every step of a plan reports its own
/// position, so a plan cannot hold a 21st step and have it report an order the model
/// allows. `ReorderRecoveryPlanSteps$orderedStepArns` — "a complete ordered list of
/// step ARNs" — is `@length(min: 1, max: 20)`, the same bound read from the other
/// side.
pub const STEPS_PER_PLAN: usize = 20;

/// The whole message a step creation that would put a WAIT step first in a plan is
/// refused with: fixed text for that refusal, naming nothing of the request — not the
/// plan, not the step name and not the order asked for.
pub const WAIT_CANNOT_BE_FIRST_MESSAGE: &str = "A WAIT step cannot be the first step in a recovery plan.";

/// The creation one `clientToken` was spent on: the token itself, and the parameters
/// the request that carried it stated.
///
/// The parameters are kept as that REQUEST stated them rather than read back off the
/// stored step, whose `stepOrder` is restated whenever another step lands before it
/// and whose name and configuration a later update changes: a repeat of a creation is
/// the same request — and so is answered with the step the token already added — only
/// when it states those same parameters. A creation carrying a spent token with other
/// parameters is a DIFFERENT request under that token, which is the conflict
/// `crate::state::idempotency_token_reused` builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenedStepCreate {
    /// The non-empty `clientToken` the creation carried.
    pub token: String,
    /// `stepName`, as that creation stated it.
    pub step_name: String,
    /// `stepOrder`, as that creation stated it — absent when it named none, which is
    /// the request that adds the step after the last one the plan holds.
    pub step_order: Option<i32>,
    /// `configuration`, as that creation stated it.
    pub configuration: RecoveryPlanStepConfiguration,
}

/// A stored Recovery Plan Step: the step as every operation reports it, plus the
/// creation a `clientToken` was spent on.
///
/// The wire shape IS the stored state — a step has no member the service keeps to
/// itself — so a created step and a listed step are the same value, and the tokened
/// creation (which no response carries) is what makes a repeat of one creation report
/// THAT step instead of adding a second one.
#[derive(Debug, Clone)]
pub struct RecoveryPlanStepRecord {
    /// The step as the modelled `RecoveryPlanStep` structure. Its `stepOrder` is the
    /// step's 1-based position in the plan, restated by [`RecoveryPlanRecord::insert_step`]
    /// whenever that order changes.
    pub step: RecoveryPlanStep,
    /// The tokened creation that added this step, or `None` for a creation that named
    /// no token.
    pub tokened_create: Option<TokenedStepCreate>,
}

/// The ARN of a Recovery Plan Step: the ARN of the plan that holds it, then
/// [`ARN_INFIX`], then the step's id.
pub fn arn(plan_arn: &str, step_id: &str) -> String {
    format!("{plan_arn}{ARN_INFIX}{step_id}")
}

/// Whether `configuration` makes this a WAIT step — a timed pause — rather than a
/// SERVER step. The modelled `RecoveryPlanStepConfiguration` is a union of exactly
/// those two, and the member a request set is what decides a step's type.
pub fn is_wait(configuration: &RecoveryPlanStepConfiguration) -> bool {
    matches!(
        configuration,
        RecoveryPlanStepConfiguration::waitStepConfiguration(_)
    )
}

/// The source servers `configuration` names that this account holds none of, each as
/// the `sourceServerID` its ARN carries (see
/// [`ComAmazonawsDrsElasticdisasterrecoveryserviceState::unresolved_source_servers`]).
///
/// A SERVER step recovers the source servers its `servers` member names, so a step can
/// only be composed out of servers this account holds: this is the reading a step
/// creation or change performs over the configuration it was handed, before anything is
/// written. A WAIT step is a timed pause and names no server, so there is nothing to
/// resolve for it and it is never refused on this.
pub fn unresolved_servers(
    store: &ComAmazonawsDrsElasticdisasterrecoveryserviceState,
    configuration: &RecoveryPlanStepConfiguration,
) -> Vec<String> {
    match configuration {
        RecoveryPlanStepConfiguration::serverStepConfiguration(server_step) => store
            .unresolved_source_servers(
                server_step
                    .servers
                    .iter()
                    .map(|server| server.server_arn.as_str()),
            ),
        RecoveryPlanStepConfiguration::waitStepConfiguration(_) => Vec::new(),
    }
}

/// The `stepOrder` of the step at 0-based `position`: the 1-based position itself.
///
/// [`STEPS_PER_PLAN`] bounds how many steps a plan holds, so the order always fits
/// the member's modelled range; the fallback keeps the conversion total rather than
/// panicking on a width no store can reach.
pub fn step_order(position: usize) -> i32 {
    i32::try_from(position.saturating_add(1)).unwrap_or(i32::MAX)
}

impl RecoveryPlanRecord {
    /// The 0-based position a step created with `step_order` takes among the steps
    /// this plan already holds.
    ///
    /// `stepOrder` is 1-based and names where the new step goes, so position
    /// `stepOrder - 1`; a create that names no order adds the step after the last one
    /// the plan holds, and an order past the end does the same, because a plan's
    /// orders are contiguous and there is no position beyond the end to leave empty.
    pub fn step_position(&self, step_order: Option<i32>) -> usize {
        let last = self.steps.len();
        step_order.map_or(last, |order| {
            usize::try_from(order)
                .map_or(last, |order| order.saturating_sub(1).min(last))
        })
    }

    /// The step this plan was already given by the creation carrying `client_token`,
    /// if any: what makes a repeat of that creation report its step rather than add a
    /// second one, and what a repeat's parameters are compared against (see
    /// [`TokenedStepCreate`]).
    pub fn step_created_with(&self, client_token: &str) -> Option<&RecoveryPlanStepRecord> {
        self.steps.iter().find(|held| {
            held.tokened_create
                .as_ref()
                .is_some_and(|spent| spent.token == client_token)
        })
    }

    /// Put `record` at 0-based `position` in this plan's steps and answer the step as
    /// it now stands IN the plan.
    ///
    /// Every step the plan holds is then restated with its own 1-based position, so
    /// inserting a step before others renumbers them: the plan's orders stay
    /// contiguous and distinct, whatever order the inserts arrived in.
    pub fn insert_step(&mut self, position: usize, record: RecoveryPlanStepRecord) -> RecoveryPlanStep {
        let position = position.min(self.steps.len());
        self.steps.insert(position, record);
        for (index, held) in self.steps.iter_mut().enumerate() {
            held.step.step_order = step_order(index);
        }
        self.steps[position].step.clone()
    }
}
