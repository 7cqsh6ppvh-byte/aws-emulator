// SPDX-License-Identifier: CC0-1.0

//! Which pricing plans a BILLING PERIOD holds, and as which generation of themselves —
//! the projection every period-scoped read of a plan is answered from.
//!
//! A pricing plan is a billing-period-scoped record: "the billing period for which the
//! described pricing plans are applicable" scopes the listing, the generation in force in
//! that period carries the values it reports and the associations in force then are what
//! its `Size` counts. So the plans a period holds are fixed by THAT period rather than by
//! what the store holds now — the stored plans that existed by then together with the
//! plans a delete has since removed, for the periods before that delete took effect — the
//! same answer the sibling resources give
//! ([`ComAmazonawsBillingconductorAwsbillingconductorState::pricing_rules_in`],
//! [`ComAmazonawsBillingconductorAwsbillingconductorState::billing_groups_in`]), and from
//! the same projection ([`resources_in`]), so no reader of a plan can disagree with
//! another about the period it is read for.

use super::*;

impl ComAmazonawsBillingconductorAwsbillingconductorState {
    /// The pricing plans `billing_period` holds, each with the generation of itself that
    /// was in force then — the plans a read scoped to that period reports
    /// (`ListPricingPlans`).
    ///
    /// The crate's ONE answer to "which plans does this billing period hold": the stored
    /// plans that existed by then ([`PricingPlanRecord::effective_in`]) together with the
    /// plans a delete has since removed, for the periods BEFORE that delete took effect
    /// ([`DeletedRecord::reported_in`]). A stored plan wins over a deleted record of the
    /// same ARN, which no live store can hold at once — an id is minted once
    /// ([`Self::mint_resource_id`]) — so one plan is reported once. The plans Amazon Web
    /// Services owns belong to no account and are stored by nobody, so they are not among
    /// the plans an account's listing reports; [`Self::pricing_plan_exists_in`] is where
    /// they exist.
    ///
    /// Keyed by ARN, and an ARN carries the monotonic id this service mints, so the
    /// sequence is creation order whether or not a plan is still stored, and a `NextToken`
    /// names the same cut point on the next call. The projection is [`resources_in`]'s,
    /// the one the sibling listings ([`Self::pricing_rules_in`],
    /// [`Self::billing_groups_in`]) answer from.
    pub fn pricing_plans_in(
        &self,
        billing_period: &str,
    ) -> BTreeMap<String, (&PricingPlanRecord, PricingPlanVersion)> {
        resources_in(&self.pricing_plans, &self.deleted_pricing_plans, billing_period)
    }

    /// The pricing plan `plan_arn` as a read SCOPED TO `billing_period` resolves it, or
    /// `None` when that period holds no such plan.
    ///
    /// The same question the period-scoped LISTING answers for a whole period
    /// ([`Self::pricing_plans_in`]), asked about the ONE plan a read addresses by ARN, so a
    /// read of one plan cannot disagree with the listing of the period it asks about: a
    /// stored plan is held from the period it was created in on
    /// ([`VersionedResource::exists_in`]) and a plan a delete has since removed was held up
    /// to, but not including, the period that delete was made in
    /// ([`DeletedRecord::reported_in`]). The record carries the plan's whole history, so
    /// what the period reports OF it — its generation, and the rule associations in force
    /// there — is projected from the record the same way for a stored and a deleted plan.
    pub fn pricing_plan_in(
        &self,
        plan_arn: &str,
        billing_period: &str,
    ) -> Option<&PricingPlanRecord> {
        if let Some(plan) = self.pricing_plans.get(plan_arn) {
            return plan.exists_in(billing_period).then_some(plan);
        }
        self.deleted_pricing_plan(plan_arn)
            .filter(|deleted| deleted.reported_in(billing_period))
            .map(|deleted| &deleted.record)
    }

    /// The record a delete kept of the pricing plan `plan_arn`, if any: the NEWEST
    /// deletion of it, the way [`Self::deleted_pricing_rule`] takes the newest deletion of
    /// a rule.
    ///
    /// How a read that addresses ONE plan by ARN reaches a plan the store no longer holds;
    /// which periods that record still answers for is [`DeletedRecord::reported_in`].
    pub fn deleted_pricing_plan(&self, plan_arn: &str) -> Option<&DeletedPricingPlanRecord> {
        self.deleted_pricing_plans
            .iter()
            .rev()
            .find(|deleted| deleted.record.arn == plan_arn)
    }

    /// Keep the record of a deleted pricing plan, so the billing periods it existed in
    /// still hold it. The only writer of `deleted_pricing_plans`, so the cap
    /// [`MAX_DELETED_PRICING_PLANS`] holds wherever a plan is deleted; the rule is
    /// [`record_deletion`]'s, as it is for a deleted pricing rule.
    pub(super) fn record_deleted_pricing_plan(
        &mut self,
        record: PricingPlanRecord,
        deletion_time_millis: i64,
    ) {
        record_deletion(
            &mut self.deleted_pricing_plans,
            record,
            deletion_time_millis,
            MAX_DELETED_PRICING_PLANS,
            "pricingplan",
        );
    }
}
