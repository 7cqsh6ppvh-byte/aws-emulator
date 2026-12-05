// SPDX-License-Identifier: CC0-1.0

//! The credit-application pass: how the credits an account holds are applied to
//! the bills this store records, and what that application leaves behind.
//!
//! A credit in [`ComAmazonawsBillingAwsbillingState::credits`] is a balance, not
//! an event; what a client reads back as history is each APPLICATION of that
//! balance to a charge on a bill. The modeled `CreditData$remainingAmount` is
//! "the unused balance of the credit", its `estimatedAmount` "the estimated
//! remaining balance, including in-flight (open) bills that have not yet been
//! finalized" and its `exhaustDate` "the date the credit balance reached zero" —
//! three readings of the same consumption — and
//! `CreditAllocationHistoryEntry` records one of them: "how a credit was applied
//! to a specific service during a billing month".
//!
//! So this pass is where a balance becomes history. It takes the bills this
//! store holds — the per-service charges of one account and billing month in
//! [`ComAmazonawsBillingAwsbillingState::support_eligible_spend`] — and applies
//! the credits of the billed account to their charges, oldest billing month
//! first, in the order AWS documents for a bill with several applicable credits:
//! the soonest-expiring credit first, then the credit restricted to the fewest
//! products, then the oldest. Each application is persisted through
//! [`ComAmazonawsBillingAwsbillingState::record_credit_allocation`], the store
//! `GetCreditAllocationHistory` reports from, and consumes the credit's balance
//! by the amount it applied.
//!
//! It is CONVERGENT, not incremental: an application already recorded is the
//! amount of that charge the credit has already covered, so running the pass
//! again over the same bills and credits records and consumes nothing. That is
//! what lets it run at every event that can make an application due — a credit
//! entering the ledger, a credit moving to another account of the family, a
//! bill being recorded — without applying one twice.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::{
    amount, amount_minor, date_time_secs, epoch_secs, month_period,
    ComAmazonawsBillingAwsbillingState, CreditAllocation, CreditAmount, SupportEligibleSpend,
};

/// `DISABLED`, the `CreditStatus` of a credit that does not participate in
/// billing runs.
///
/// From the modeled `CreditData$creditStatus` doc — "Whether the credit
/// participates in billing runs. Valid values: `ENABLED`, `DISABLED`" — so a
/// credit recording this status is applied to no charge, while one recording
/// nothing records no such restriction and is applied. It does not undo an
/// application already recorded: one made to a bill then in flight is still
/// finalized when that bill is ([`CreditBudget::applicable_minor`]).
pub const CREDIT_STATUS_DISABLED: &str = "DISABLED";

/// One application the pass has decided on: the allocation entry to persist and
/// the balances the credit it came out of is left with.
///
/// The balances are the credit's state AFTER this application, so the entries of
/// one credit can be committed in order and stopped part way — the store is
/// bounded — without the credit being consumed for an application that was not
/// recorded.
#[derive(Debug, Clone)]
struct PlannedApplication {
    allocation: CreditAllocation,
    credit_id: String,
    remaining_after_minor: i64,
    estimated_after_minor: i64,
}

/// One credit's balances and restrictions as the pass consumes them, in the
/// minor units the money arithmetic of this service works on.
#[derive(Debug, Clone)]
struct CreditBudget {
    credit_id: String,
    /// The account that owns the credit: a credit is applied to the bills of its
    /// own account.
    account_id: String,
    /// The currency of the credit's balance, which must be the currency the
    /// bill is in for the balance to pay any of it.
    currency_code: String,
    description: String,
    /// The services the credit applies to; empty for a credit restricted to no
    /// product, which therefore applies to every one.
    applicable_products: Vec<String>,
    /// The credit's validity period, on [`epoch_secs`]' scale; `None` as the
    /// end of a credit that does not expire.
    start_secs: f64,
    end_secs: Option<f64>,
    /// "The unused balance of the credit" — what applications to FINALIZED
    /// bills have left of it.
    remaining_minor: i64,
    /// "The estimated remaining balance, including in-flight (open) bills that
    /// have not yet been finalized" — the balance an application may still
    /// draw on.
    estimated_minor: i64,
    /// Whether the credit participates in billing runs, which the modeled
    /// `CreditData$creditStatus` states (see [`CREDIT_STATUS_DISABLED`]).
    ///
    /// A credit that participates in none is applied to no charge; finalizing an
    /// application it had ALREADY recorded against a bill then in flight is not
    /// an application of it but bookkeeping on money already committed, so that
    /// is the one thing the pass still does with it.
    in_billing_runs: bool,
}

impl CreditBudget {
    /// Whether this credit may be applied to the charge for `service` on the
    /// bill `spend` records: a bill of the account that owns the credit, in the
    /// credit's own currency, for a billing month its validity period covers,
    /// and for a service it is not restricted away from.
    ///
    /// The month's period is half-open — the first instant of the month to the
    /// first instant of the next — so a credit that starts when the month has
    /// ended, or expired before it began, covers none of it.
    fn applies_to(&self, spend: &SupportEligibleSpend, service: &str, month: (f64, f64)) -> bool {
        let (month_start, month_end) = month;
        self.account_id == spend.account_id
            && self.currency_code == spend.currency_code
            && self.start_secs < month_end
            && self.end_secs.is_none_or(|end| end >= month_start)
            && (self.applicable_products.is_empty()
                || self
                    .applicable_products
                    .iter()
                    .any(|product| product == service))
    }

    /// The balance a NEW application to a charge may draw on: "the estimated
    /// remaining balance, including in-flight (open) bills that have not yet
    /// been finalized" of a credit that participates in billing runs, and
    /// nothing at all of one that participates in none.
    fn applicable_minor(&self) -> i64 {
        if self.in_billing_runs {
            self.estimated_minor.max(0)
        } else {
            0
        }
    }

    /// Whether this credit can still change anything: it has a balance a new
    /// application may draw on, or an application of it to a bill still in
    /// flight that the pass finalizes once that bill is — which a credit
    /// participating in no billing run has just as much, that amount being
    /// already committed to that bill.
    fn has_work(&self) -> bool {
        self.applicable_minor() > 0 || self.remaining_minor > self.estimated_minor
    }
}

/// What one bill's already-recorded applications say: how much of each service's
/// charge the credits have covered between them, and what each ONE credit has
/// recorded against that service.
#[derive(Debug, Default)]
struct RecordedApplications {
    /// service -> the amount of its charge that recorded allocations cover.
    covered_minor: BTreeMap<String, i64>,
    /// (credit id, service) -> the amount that credit has recorded against that
    /// service, and whether the bill it was recorded against was in flight.
    by_credit: BTreeMap<(String, String), (i64, bool)>,
}

impl ComAmazonawsBillingAwsbillingState {
    /// Apply the credits this store holds to the bills it records, persisting
    /// each application as a credit-allocation entry and consuming the balance
    /// it drew on. Answers how many entries were written.
    ///
    /// `at` is the instant the applications become due, which is the instant a
    /// credit this pass exhausts "reached zero" (`CreditData$exhaustDate`).
    ///
    /// Convergent and so safe to run at every event that can make an
    /// application due: an application already recorded covers that much of the
    /// charge, so it is neither recorded nor consumed a second time (see the
    /// module docs). An application to an in-flight bill reduces only the
    /// estimated balance — the bill is not final, so the credit's unused
    /// balance is not spent yet — and is finalized, against the credit's
    /// `remainingAmount`, by the pass that sees the same bill recorded as
    /// finalized, whatever the credit's status then says about billing runs:
    /// that amount is already committed to that bill.
    pub fn apply_credits_to_bills(&mut self, at: SystemTime) -> usize {
        let mut recorded = 0;
        for planned in self.planned_credit_applications() {
            let credit_id = planned.credit_id;
            if !self.record_credit_allocation(planned.allocation) {
                // The allocation store is at its resident bound. The credit
                // keeps the balance of an application nothing recorded, so the
                // pass that runs once there is room applies it then.
                break;
            }
            if let Some(credit) = self.credits.get_mut(&credit_id) {
                credit.remaining_amount.currency_amount = amount(planned.remaining_after_minor);
                // `estimatedAmount` is the balance INCLUDING in-flight bills,
                // so it is reported only while it differs from the unused
                // balance, i.e. while some application is still in flight.
                credit.estimated_amount = (planned.estimated_after_minor
                    != planned.remaining_after_minor)
                    .then(|| CreditAmount {
                        currency_code: credit.remaining_amount.currency_code.clone(),
                        currency_amount: amount(planned.estimated_after_minor),
                    });
                if planned.remaining_after_minor == 0 && credit.exhaust_date.is_none() {
                    credit.exhaust_date = Some(at);
                }
            }
            recorded += 1;
        }
        recorded
    }

    /// Every application this store's credits owe its bills, in the order they
    /// are to be written: a pure decision over the store, taken before anything
    /// is changed in it.
    fn planned_credit_applications(&self) -> Vec<PlannedApplication> {
        let mut budgets = self.credit_budgets();
        if budgets.is_empty() {
            return Vec::new();
        }
        let mut planned = Vec::new();
        // The bills are keyed billing month first, so this walks them oldest
        // month first: a credit is applied to the earliest bill it can pay
        // before a later one.
        for spend in self.support_eligible_spend.values() {
            let Some((period_start, period_end)) = month_period(&spend.billing_month) else {
                // A record whose month names no calendar month is no month's
                // bill, so no credit's validity period covers it.
                continue;
            };
            let month = (
                date_time_secs(&period_start),
                date_time_secs(&period_end),
            );
            let recorded = self.recorded_applications(spend);
            for (service, charged_minor) in bill_lines(spend) {
                let mut uncovered_minor = charged_minor.saturating_sub(
                    recorded
                        .covered_minor
                        .get(&service)
                        .copied()
                        .unwrap_or_default(),
                );
                for budget in budgets.iter_mut() {
                    if !budget.applies_to(spend, &service, month) {
                        continue;
                    }
                    let (already_minor, was_in_flight) = recorded
                        .by_credit
                        .get(&(budget.credit_id.clone(), service.clone()))
                        .copied()
                        .unwrap_or_default();
                    // An amount this credit applied to the bill while it was in
                    // flight is spent for good once that bill is finalized, so
                    // the pass that sees it finalized takes it out of the unused
                    // balance as well.
                    let finalizing = already_minor > 0 && was_in_flight && !spend.is_estimated_bill;
                    let applied_minor = uncovered_minor.min(budget.applicable_minor()).max(0);
                    if applied_minor == 0 && !finalizing {
                        continue;
                    }
                    uncovered_minor -= applied_minor;
                    budget.estimated_minor -= applied_minor;
                    if !spend.is_estimated_bill {
                        budget.remaining_minor = budget
                            .remaining_minor
                            .saturating_sub(applied_minor)
                            .saturating_sub(if finalizing { already_minor } else { 0 })
                            .max(0);
                    }
                    planned.push(PlannedApplication {
                        allocation: CreditAllocation {
                            credit_id: budget.credit_id.clone(),
                            // The whole of what this credit has applied to this
                            // charge, so one credit's application to one service
                            // in one month is one entry however many passes
                            // built it up.
                            credit_amount: CreditAmount {
                                currency_code: budget.currency_code.clone(),
                                currency_amount: amount(already_minor + applied_minor),
                            },
                            description: Some(budget.description.clone()),
                            account_id: spend.account_id.clone(),
                            applied_service_name: service.clone(),
                            billing_month: spend.billing_month.clone(),
                            // "`true` when the entry was applied to an in-flight
                            // bill that has not yet been finalized" — the bill's
                            // own standing, which the record of it carries.
                            is_estimated_bill: spend.is_estimated_bill,
                        },
                        credit_id: budget.credit_id.clone(),
                        remaining_after_minor: budget.remaining_minor,
                        estimated_after_minor: budget.estimated_minor,
                    });
                    if uncovered_minor == 0 {
                        break;
                    }
                }
            }
            // A credit with no balance a new application may draw on and
            // nothing in flight to finalize pays no later bill, so it leaves the
            // walk: the work one pass does is bounded by the bills that have
            // charges and the credits that can still pay for them.
            budgets.retain(CreditBudget::has_work);
            if budgets.is_empty() {
                break;
            }
        }
        planned
    }

    /// The credits that may still pay for something, in the order AWS applies
    /// several credits to one bill: the soonest-expiring credit first, then the
    /// credit restricted to the fewest products, then the oldest.
    ///
    /// A credit that does not expire is applied after every one that does — it
    /// is the one nothing is lost by keeping — and two credits alike on all
    /// three are ordered by their `creditId` read as the number the modeled
    /// `^[0-9]+$` makes it, so the order is total and a pass is deterministic.
    ///
    /// Left out: a credit with neither a balance a new application may draw on
    /// nor an application still to finalize ([`CreditBudget::has_work`]), and
    /// one whose balance is not an amount this service's money arithmetic can
    /// read, which is applied rather than rounded nowhere.
    ///
    /// A credit recording [`CREDIT_STATUS_DISABLED`] participates in no billing
    /// run, which [`CreditBudget::applicable_minor`] is what makes true: it is
    /// applied to no charge, while an application of it the pass had already
    /// recorded against a bill then in flight is still finalized with that bill.
    /// Dropping such a credit here instead would leave that application in
    /// flight for ever.
    fn credit_budgets(&self) -> Vec<CreditBudget> {
        let mut budgets: Vec<CreditBudget> = self
            .credits
            .values()
            .filter_map(|credit| {
                let remaining_minor = amount_minor(&credit.remaining_amount.currency_amount)?;
                let estimated_minor = match credit.estimated_amount.as_ref() {
                    Some(estimated) => amount_minor(&estimated.currency_amount)?,
                    None => remaining_minor,
                };
                let budget = CreditBudget {
                    credit_id: credit.credit_id.clone(),
                    account_id: credit.account_id.clone(),
                    currency_code: credit.remaining_amount.currency_code.clone(),
                    description: credit.description.clone(),
                    applicable_products: credit.applicable_product_names.clone(),
                    start_secs: epoch_secs(credit.start_date),
                    end_secs: credit.end_date.map(epoch_secs),
                    remaining_minor,
                    estimated_minor,
                    in_billing_runs: credit.credit_status.as_deref()
                        != Some(CREDIT_STATUS_DISABLED),
                };
                budget.has_work().then_some(budget)
            })
            .collect();
        budgets.sort_by(|left, right| {
            left.end_secs
                .is_none()
                .cmp(&right.end_secs.is_none())
                .then_with(|| {
                    left.end_secs
                        .unwrap_or_default()
                        .total_cmp(&right.end_secs.unwrap_or_default())
                })
                .then_with(|| {
                    left.applicable_products
                        .len()
                        .cmp(&right.applicable_products.len())
                })
                .then_with(|| left.start_secs.total_cmp(&right.start_secs))
                // A digit string orders numerically by length, then by its own
                // characters.
                .then_with(|| left.credit_id.len().cmp(&right.credit_id.len()))
                .then_with(|| left.credit_id.cmp(&right.credit_id))
        });
        budgets
    }

    /// What is already recorded against the bill `spend`: one pass over that
    /// billing month's allocations, which is one contiguous key range of the
    /// allocation store.
    fn recorded_applications(&self, spend: &SupportEligibleSpend) -> RecordedApplications {
        let (lower, upper) = CreditAllocation::month_key_bounds(&spend.billing_month);
        let mut recorded = RecordedApplications::default();
        for allocation in self.credit_allocations.range(lower..upper).map(|(_, it)| it) {
            if allocation.account_id != spend.account_id {
                continue;
            }
            // How much of the charge the entry covers is its magnitude: the
            // amount applied, whichever sign the record states it with.
            let covered_minor = amount_minor(&allocation.credit_amount.currency_amount)
                .unwrap_or_default()
                .saturating_abs();
            *recorded
                .covered_minor
                .entry(allocation.applied_service_name.clone())
                .or_default() += covered_minor;
            recorded.by_credit.insert(
                (
                    allocation.credit_id.clone(),
                    allocation.applied_service_name.clone(),
                ),
                (covered_minor, allocation.is_estimated_bill),
            );
        }
        recorded
    }
}

/// The charges on one bill a credit can be applied to: the service the charge is
/// for, and how much of it is charged, in minor units.
///
/// The lines of one service are summed, because one application of one credit to
/// one service in one billing month is ONE allocation entry (the key
/// [`CreditAllocation::key`] lays out), and a service charged nothing is left
/// out: there is nothing of it for a credit to pay.
fn bill_lines(spend: &SupportEligibleSpend) -> BTreeMap<String, i64> {
    let mut lines: BTreeMap<String, i64> = BTreeMap::new();
    for line in &spend.by_service {
        if line.charge_amount_minor <= 0 {
            continue;
        }
        let charged = lines.entry(line.contributing_service.clone()).or_default();
        *charged = charged.saturating_add(line.charge_amount_minor);
    }
    lines
}
