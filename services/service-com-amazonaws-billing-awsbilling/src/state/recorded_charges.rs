// SPDX-License-Identifier: CC0-1.0

//! The Amazon Web Services charges other services of this emulator put on an
//! account's bill — how an account-month's Support-eligible spend comes to
//! exist.
//!
//! Spend is NOT this service's own fact. A charge is incurred where the service
//! that charges it serves the request — a domain registration is charged at the
//! registrar, out of the price list that registrar publishes — and a bill is
//! where those charges are summed. So the service that CHARGES an account hands
//! the charge over through [`record_usage_charge`], and this service adds it to
//! the Support-eligible spend of the account-month it falls in: the store
//! `ListBusinessSupportAccountCharges` and `GetEnterpriseSupportChargeSummary`
//! price, that `ListEnterpriseSupportLinkedAccountCharges` reports per linked
//! account, and that `ListBusinessSupportSubscriptionHistory` reads the Support
//! subscription contracts off. The charge itself stays the charging service's
//! record, so the two cannot disagree about what was charged.
//!
//! One charge is one line of a bill, summed per CONTRIBUTING SERVICE the way the
//! modeled `supportEligibleSpendByService` breaks a bill down: a second charge
//! for the same service in the same billing month raises that service's line
//! instead of adding a second one, so a bill holds at most one line per service
//! whatever a caller does.
//!
//! Which Support plan a bill records — the schedule the month's charge is priced
//! by — is not this service's fact either: a Premium Support subscription is
//! bought outside this API and held by the Support service
//! ([`subscribed_support_plan_name`]), so the plan a NEW bill records is read
//! off that store when the month's first charge lands, and an account with no
//! subscription recorded is on Basic Support, which is what a new Amazon Web
//! Services account holds. A later charge adds spend to a bill; it never
//! rewrites which plan that bill records, because a charge is not a change of
//! subscription.

use std::time::SystemTime;

use service_com_amazonaws_support_awssupport_20130415::state as support_state;

use super::{
    billing_period, ComAmazonawsBillingAwsbillingState, SupportEligibleSpend, SupportServiceSpend,
    SPEND_ITEM_TYPE_USAGE, SUPPORT_PLAN_BASIC, SUPPORT_PLAN_BUSINESS, SUPPORT_PLAN_DEVELOPER,
    SUPPORT_PLAN_ENTERPRISE,
};

/// One Amazon Web Services usage charge, as the service that charged it hands it
/// over to the bill.
#[derive(Debug, Clone, Copy)]
pub struct UsageCharge<'a> {
    /// The 12-digit account the charge is billed to.
    pub account_id: &'a str,
    /// When it was charged, which decides the billing month it falls in.
    pub charged_at: SystemTime,
    /// The Amazon Web Services service that charged it, as the modeled
    /// `BusinessSupportServiceSpend$contributingService` names one: "the name of
    /// the Amazon Web Services service contributing to the Support-eligible
    /// spend".
    pub contributing_service: &'a str,
    /// The ISO-4217 currency the amount is quoted in.
    pub currency_code: &'a str,
    /// The amount, in minor units of `currency_code` (the scale
    /// [`super::MINOR_UNITS_PER_UNIT`] puts every stored amount on).
    pub amount_minor: i64,
}

/// The most contributing-service lines one stored bill holds.
///
/// A bill is reported with its lines by both charge reports, and the tighter of
/// the two modeled list bounds is `BusinessSupportAccountCharge$supportEligibleSpendByService`
/// (`len ..50`, against 200 on the Enterprise Support reading of the same
/// vector), so a bill is kept inside the bound every report of it can carry.
/// Lines are summed per service, so the bound is a ceiling on how many DISTINCT
/// services one month's charges came from, not on how many charges a caller can
/// make.
pub const MAX_SPEND_LINES_PER_BILL: usize = 50;

/// An amount of a currency's major units — the scale a published price list
/// quotes a fee in — in the minor units a bill holds it in, rounded half away
/// from zero.
///
/// Money is held in minor units so that a percentage of it is an exact integer
/// computation (see the `money` module), and a quoted fee arrives as a decimal
/// amount of whole currency units, so this is the one conversion between the
/// two scales.
pub fn minor_units(amount: f64) -> i64 {
    let scaled = amount * super::MINOR_UNITS_PER_UNIT as f64;
    if scaled.is_nan() {
        return 0;
    }
    scaled.round() as i64
}

/// The modeled `supportPlanName` an account whose recorded Premium Support
/// subscription is `subscription` is billed under.
///
/// The Support service records a subscription as the plan NAME an operator
/// configured ("business", "Enterprise On-Ramp"), which it compares through its
/// own [`support_state::normalize_support_plan`]; the bill records the plan CODE
/// the modeled member carries. Basic Support is what an account with no
/// subscription recorded holds — "a new Amazon Web Services account" in that
/// service's own words — and so also what a name neither this service nor that
/// one recognises reads as, rather than a paid plan nothing recorded.
///
/// Enterprise On-Ramp and Unified Operations are subscriptions of the
/// Enterprise Support profile, which is the profile
/// `GetEnterpriseSupportChargeSummary` prices; the modeled `supportPlanName`
/// publishes a code for neither, so a bill of theirs records the profile's own
/// [`SUPPORT_PLAN_ENTERPRISE`].
pub fn support_plan_name_of(subscription: Option<&str>) -> &'static str {
    let Some(subscription) = subscription else {
        return SUPPORT_PLAN_BASIC;
    };
    match support_state::normalize_support_plan(subscription).as_str() {
        "business" | "businesssupport+" => SUPPORT_PLAN_BUSINESS,
        "developer" => SUPPORT_PLAN_DEVELOPER,
        "enterprise" | "enterprisesupport" | "enterpriseonramp" | "unifiedoperations" => {
            SUPPORT_PLAN_ENTERPRISE
        }
        _ => SUPPORT_PLAN_BASIC,
    }
}

/// The Support plan this emulator's account is billed under: the Premium Support
/// subscription the Support service records for it
/// ([`support_plan_name_of`]).
///
/// Reads that store under its own guard and releases it before answering, so a
/// caller holds no second guard while it takes one of its own — the lock
/// discipline every cross-store read of this service follows (see the
/// `account_relationships` module). An engine that carries no store at all —
/// one that is not this emulator's in-memory engine, which is what that store's
/// own reader resolves against — records no subscription, which is Basic
/// Support.
pub fn subscribed_support_plan_name<Eng: Send + Sync + 'static>(engine: &Eng) -> &'static str {
    let Some(support) = support_state::service_state(engine) else {
        return SUPPORT_PLAN_BASIC;
    };
    let subscription = support.lock().support_plan.clone();
    support_plan_name_of(subscription.as_deref())
}

/// Put one Amazon Web Services usage charge on the account's bill in `engine`'s
/// billing store: the entry point a charging service's handler calls.
///
/// Answers whether the charge was recorded. It is NOT recorded when the engine
/// carries no billing store (there is no bill to put it on), when the charge
/// carries no amount, when the clock cannot be read as a billing month, or when
/// the bill it belongs to cannot take it — see
/// [`ComAmazonawsBillingAwsbillingState::record_support_eligible_usage_charge`]
/// for those. The operation that was charged succeeded either way: the resource
/// it created is the charging service's own record, so a caller is never told a
/// charge failed as though the request had.
///
/// The subscription is read BEFORE the billing store is locked, so this holds
/// one store's guard at a time.
pub fn record_usage_charge<Eng: Send + Sync + 'static>(
    engine: &Eng,
    charge: UsageCharge<'_>,
) -> bool {
    let support_plan_name = subscribed_support_plan_name(engine);
    let Some(state) = super::service_state(engine) else {
        return false;
    };
    let mut store = state.lock();
    store.record_support_eligible_usage_charge(&charge, support_plan_name)
}

impl ComAmazonawsBillingAwsbillingState {
    /// Add `charge` to the Support-eligible spend of the account-month it was
    /// charged in, opening that bill on `support_plan_name` when the month holds
    /// none yet.
    ///
    /// The charge raises the contributing service's own line, so a month's bill
    /// carries one line per service whatever a caller does, and every reading of
    /// that bill — the account's usage basis, the month's totals, the per-service
    /// breakdown — moves together.
    ///
    /// Answers `false`, writing nothing, when:
    ///
    /// * the charge carries no amount: there is nothing to bill, and a line of
    ///   nothing would report a service that charged the account nothing (a
    ///   published price list can quote a fee of zero for an operation);
    /// * the instant it was charged at cannot be read as a billing month;
    /// * the month's bill is denominated in another currency: an account is
    ///   billed in one currency, and a charge quoted in another is not an amount
    ///   that can be added to it;
    /// * the bill already holds [`MAX_SPEND_LINES_PER_BILL`] lines and the
    ///   charge is for a further service, or the store is at
    ///   [`SupportEligibleSpend::MAX_RESIDENT`] and the charge opens a new bill
    ///   — the store bounds that keep it from growing without limit.
    ///
    /// A charge that is recorded grows a bill the account's credits are applied
    /// to, so the credit-application pass runs afterwards, as it does for a bill
    /// [`Self::record_support_eligible_spend`] records.
    pub fn record_support_eligible_usage_charge(
        &mut self,
        charge: &UsageCharge<'_>,
        support_plan_name: &str,
    ) -> bool {
        if charge.amount_minor == 0 {
            return false;
        }
        let Some((year, month)) = billing_period(charge.charged_at) else {
            return false;
        };
        let billing_month = super::billing_month_of(year, month);
        let line = SupportServiceSpend {
            contributing_service: charge.contributing_service.to_string(),
            // "The type of the line item. Valid values: `Usage`" — a charge for
            // usage of an Amazon Web Services service is that one type.
            item_type: SPEND_ITEM_TYPE_USAGE.to_string(),
            description: None,
            charge_amount_minor: charge.amount_minor,
        };
        let key = SupportEligibleSpend::key_of(&billing_month, charge.account_id);
        let Some(bill) = self.support_eligible_spend.get_mut(&key) else {
            return self.record_support_eligible_spend(SupportEligibleSpend {
                account_id: charge.account_id.to_string(),
                billing_month,
                support_plan_name: support_plan_name.to_string(),
                currency_code: charge.currency_code.to_string(),
                by_service: vec![line],
                // A usage charge is neither a Reserved Instance nor a Savings
                // Plan fee, the two parts of a bill the Enterprise Support
                // reading adds to its usage spend, so this bill records none of
                // either until something charges one.
                reserved_instance_spend_minor: 0,
                savings_plan_spend_minor: 0,
                // A recorded charge is an amount that was charged, not a
                // projection of one, so the bill itself is not an estimate.
                // Whether a MONTH's Support charge is estimated is the month's
                // own calendar placement — a month still accruing spend is
                // reported as estimated — which every report of this store
                // decides from the clock as it answers.
                is_estimated_bill: false,
                // A discount reduces a Support charge by a rate a distributor or
                // the Solution Provider Program arrangement sets, which no
                // charge carries: a bill records one only where such an
                // arrangement is recorded.
                discount: None,
            });
        };
        if !bill
            .currency_code
            .eq_ignore_ascii_case(charge.currency_code)
        {
            return false;
        }
        if let Some(existing) = bill.by_service.iter_mut().find(|existing| {
            existing.contributing_service == charge.contributing_service
                && existing.item_type == line.item_type
        }) {
            existing.charge_amount_minor =
                existing.charge_amount_minor.saturating_add(charge.amount_minor);
        } else if bill.by_service.len() >= MAX_SPEND_LINES_PER_BILL {
            return false;
        } else {
            bill.by_service.push(line);
        }
        // A charge raised a bill the account's credits are applied to, so the
        // credit-application pass runs over the store — the rule
        // [`Self::record_support_eligible_spend`] applies to the bill a month's
        // first charge opens, applied to every charge that grows one. The pass is
        // convergent, so what a previous charge's pass already applied is not
        // applied twice.
        self.apply_credits_to_bills(charge.charged_at);
        true
    }
}
