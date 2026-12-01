// SPDX-License-Identifier: CC0-1.0

//! The SPEND a budget's reads report — the figures `DescribeBudgetSpend`,
//! `DescribeBudgetSpendForPrincipal` and the `SpendSummary` of a budget's own read are
//! built from.
//!
//! A budget tracks cost or usage, and what this emulator has attributed to any one of them
//! is the sum over an empty set of usage ([`super::ATTRIBUTED_SPEND_AMOUNT`]): it holds
//! budgets, their notifications, their actions and their tags, and no usage records at all.
//! So every figure here is read off the one `CalculatedSpend` a budget's own read reports
//! ([`super::budget_as_read`]) rather than measured a second way — the spend operations and
//! `DescribeBudget` cannot come to report different spend for one budget — and a figure
//! nothing measured is left out rather than invented (the time of a usage, the instant the
//! spend was last updated).
//!
//! What the figures are grouped BY is the budget's own dimension. A budget may carry a
//! `BudgetLimitDimensions`: "when you set a dimension, the `BudgetLimit` applies to each
//! value of that dimension separately instead of to the budget as a whole. For example, with
//! the `IDENTITY_CENTER_USER` key, each IAM Identity Center user gets their own limit of
//! `BudgetLimit`" (`Budget$BudgetLimitDimensions`). The values of that dimension are the
//! PRINCIPALS the budget has attributed spend to — "`Budgets` returns spend for every
//! principal that has spend in the budget" (`DescribeBudgetSpendRequest$FilterExpression`) —
//! and this emulator has attributed spend to none, so a grouped read reports no rows and the
//! counts of principals and of limits reached are zero. The ungrouped read reports the one
//! row a budget without a dimension has: its total spend for the period in progress.

use super::StoredBudget;
use crate::ops::types::{
    Budget, GroupDefinition, Notification, PerBudgetSpendItem, Spend, SpendGroup, SpendSummary,
    TimePeriod,
};
use std::time::SystemTime;

/// The `Metric` values that make a budget USER-BASED: "a user-based budget uses the
/// `PublicOnDemandCost` or `EstimatedContractedCost` metric"
/// (`DescribeBudgetSpendForPrincipal`), which is also the condition under which a budget's
/// own read reports a `SpendSummary` ("`DescribeBudget` and `DescribeBudgets` return this
/// field for budgets that use the `PublicOnDemandCost` or `EstimatedContractedCost` metric",
/// `Budget$SpendSummary`) and a notification of it an `InAlarmCount`.
///
/// Both are members of the modelled `Metric` catalog, which
/// `tests/all/budget_spend_reads.rs` pins them against.
pub const USER_BASED_METRICS: [&str; 2] = ["PublicOnDemandCost", "EstimatedContractedCost"];

/// Whether `budget` is user-based — whether the metric it is aggregated by is one of
/// [`USER_BASED_METRICS`].
///
/// A budget selects no metric at all when its `Metrics` list is absent or empty
/// (`@length(min: 0)`), which is the legacy `CostFilters`/`CostTypes` syntax, so such a
/// budget is not user-based.
pub fn user_based(budget: &Budget) -> bool {
    budget
        .metrics
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|metric| USER_BASED_METRICS.contains(&metric.as_str()))
}

/// Whether `budget` passes the `Metrics` filter an account-wide listing was asked for:
/// "the metrics to filter by. If you specify this parameter, the response includes only
/// budgets that use one of the specified metrics" (`DescribeBudgetsRequest$Metrics`, and the
/// same sentence over the actions and the notifications of those budgets on
/// `DescribeBudgetActionsForAccountRequest$Metrics` and
/// `DescribeBudgetNotificationsForAccountRequest$Metrics`).
///
/// One rule for all three listings, so a budget cannot be filtered out of one and into
/// another. A filter that names NO metric restricts nothing: a filter that was sent names at
/// least one (`MetricsFilter` is `@length(min: 1, max: 10)`, which request validation holds
/// every caller to), so that is the absent filter — and an empty list reaching this rule any
/// other way selects nothing to filter by, the reading every other collection member of this
/// service gets.
pub fn uses_one_of_metrics(budget: &Budget, filter: Option<&[String]>) -> bool {
    let Some(wanted) = filter.filter(|named| !named.is_empty()) else {
        return true;
    };
    budget
        .metrics
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|metric| wanted.contains(metric))
}

/// The period of `budget` that is IN PROGRESS at `now` — "the current period of the budget"
/// (`DescribeBudgetSpendResponse$TimePeriod`).
///
/// The periods a budget has been measured over are [`super::covered_periods`], oldest first
/// and ending with the one in progress, so the current period is the last of them — and a
/// budget none of whose periods has begun has none, so nothing is reported for it.
pub fn current_period(budget: &Budget, now: SystemTime) -> Option<TimePeriod> {
    super::covered_periods(budget, now).pop()
}

/// The spend attributed to `budget` in the period in progress, as the figure this service
/// MEASURED: [`super::ATTRIBUTED_SPEND_AMOUNT`] in the unit the budget tracks.
///
/// Read off the `CalculatedSpend` the budget's own read reports — `budget` is the budget AS
/// READ ([`super::budget_as_read`]), so a planned limit resolves to the entry in force —
/// which is what keeps `DescribeBudget`'s spend and the spend operations' in agreement.
///
/// `None` for a budget whose read reports no limit at all, since nothing in such a record
/// names a unit of measurement and `Spend$Unit` is `@required`.
pub fn measured_total_spend(budget: &Budget) -> Option<Spend> {
    budget
        .calculated_spend
        .as_ref()
        .map(|calculated| super::measured_spend(calculated.actual_spend.clone()))
}

/// `LimitStatus$WITHIN_LIMIT` — the status of spend that has not reached the limit it counts
/// toward.
pub const LIMIT_STATUS_WITHIN_LIMIT: &str = "WITHIN_LIMIT";

/// `LimitStatus$LIMIT_REACHED` — the status of spend that has.
pub const LIMIT_STATUS_LIMIT_REACHED: &str = "LIMIT_REACHED";

/// The `LimitStatus` of `spend` against `limit` — "specifies whether the spend has reached
/// the budget limit that the row counts toward" (`SpendGroup$LimitStatus`).
///
/// The limit is REACHED once the spend is at or above it, which is what "has reached"
/// states, and [`LIMIT_STATUS_WITHIN_LIMIT`] below that. Both amounts are `NumericValue`
/// strings, so the comparison reads the numbers out of them
/// ([`super::threshold_in_budget_unit`] reads a limit the same way) rather than comparing
/// spellings.
///
/// `None` where there is no limit to compare against, or where either amount names no
/// number: nothing has reached a limit that was never stated, so no status is reported
/// rather than one of the two invented.
pub fn limit_status(spend: &Spend, limit: Option<&Spend>) -> Option<String> {
    let spent = super::numeric_amount(&spend.amount)?;
    let limit = super::numeric_amount(&limit?.amount)?;
    Some(
        if spent >= limit {
            LIMIT_STATUS_LIMIT_REACHED
        } else {
            LIMIT_STATUS_WITHIN_LIMIT
        }
        .to_string(),
    )
}

/// The `SpendSummary` a read reports for `budget` — "a read-only summary of a budget's spend
/// for the current budget period" (`SpendSummary`), which a request cannot set
/// (`Budget$SpendSummary`: "you can't set it in `CreateBudget` or `UpdateBudget`") and the
/// write path therefore drops ([`super::drop_service_derived`]).
///
/// Reported only for a user-based budget ([`user_based`]), as `Budget$SpendSummary`
/// documents. Each member is the figure this service has for that budget, and a member it
/// has no figure for is left out:
///
/// * `TotalSpend` is "the total spend of the budget in the current period"
///   ([`measured_total_spend`]).
/// * `PrincipalsWithSpend` is "the number of principals that have spend in the current
///   period", and `LimitsReached` "the number of budget limits that have been reached in the
///   current period" — each reported only for a budget that HAS a `BudgetLimitDimensions`
///   ("Amazon Web Services Budgets doesn't return this field for a budget without
///   `BudgetLimitDimensions`", on both members), because only such a budget has a limit per
///   principal. Nothing has spent behind a budget here, so no principal has spend and no
///   per-principal limit has been reached: both counts are zero, which is a count over an
///   empty set rather than a figure nothing measured.
/// * `LastUpdatedTime` is "the time when Amazon Web Services Budgets last updated the spend
///   for the current period". No run of this service updates a spend figure — every read
///   reports the sum over the usage it holds — so there is no such instant and the member is
///   left out, the way an auto-adjusting budget's `LastAutoAdjustTime` is
///   ([`super::drop_service_derived`]).
pub fn spend_summary(budget: &Budget) -> Option<SpendSummary> {
    if !user_based(budget) {
        return None;
    }
    let per_principal_limits = budget
        .budget_limit_dimensions
        .as_deref()
        .is_some_and(|dimensions| !dimensions.is_empty());
    Some(SpendSummary {
        principals_with_spend: per_principal_limits.then_some(PRINCIPALS_WITH_SPEND),
        limits_reached: per_principal_limits.then_some(LIMITS_REACHED),
        total_spend: measured_total_spend(budget),
        last_updated_time: None,
    })
}

/// How many principals have spend in the period in progress, for every budget this emulator
/// holds: none has, because nothing spends behind a budget here (see the module docs).
const PRINCIPALS_WITH_SPEND: i32 = 0;

/// How many of a budget's per-principal limits have been reached in the period in progress:
/// a limit is reached by the spend counted toward it, and no principal has any.
const LIMITS_REACHED: i32 = 0;

/// The `InAlarmCount` a read reports for `notification` of `budget` — "the number of budget
/// limits that are at or above the notification threshold in the current period"
/// (`Notification$InAlarmCount`), which a request cannot set ("Amazon Web Services Budgets
/// ignores this field in a request") and the write path therefore drops
/// ([`super::stamp_notification_owned`]).
///
/// Reported only for "a budget that has `BudgetLimitDimensions` set and uses the
/// `PublicOnDemandCost` or `EstimatedContractedCost` metric", as that member documents: the
/// limits counted are the budget's per-principal ones, which only a budget with a dimension
/// has.
///
/// Those limits are one per value of the dimension — per principal the budget has attributed
/// spend to — and this emulator has attributed spend to none, so no limit has spend counted
/// toward it and none is at or above any threshold. The count is therefore zero for every
/// notification, whatever its threshold: it counts the budget's own limits, not the
/// whole-budget comparison the notification's own `NotificationState` reports
/// ([`super::notification_state`]).
pub fn in_alarm_count(budget: &Budget, notification: &Notification) -> Option<i32> {
    let _ = notification;
    let per_principal_limits = budget
        .budget_limit_dimensions
        .as_deref()
        .is_some_and(|dimensions| !dimensions.is_empty());
    (per_principal_limits && user_based(budget)).then_some(LIMITS_IN_ALARM)
}

/// How many of a budget's per-principal limits are at or above a notification's threshold:
/// none, for the same reason [`LIMITS_REACHED`] is zero.
const LIMITS_IN_ALARM: i32 = 0;

/// The grouping a `DescribeBudgetSpend` answer uses — "the grouping that the response uses.
/// The `Keys` of each row in `SpendByGroup` follow this order"
/// (`DescribeBudgetSpendResponse$GroupDefinitions`).
///
/// It is the `GroupBy` the request named, and for a request that named none the budget's own
/// dimension: "if you don't specify `GroupBy`, the response uses the budget's
/// `BudgetLimitDimensions`" (`DescribeBudgetSpendRequest$GroupBy`). A `BudgetLimitDimension`
/// and a `GroupDefinition` are the same pair of members — a `DIMENSION` type and the key it
/// names — so the budget's dimension is reported as the grouping it is.
///
/// EMPTY for a request that named no grouping over a budget that carries no dimension: that
/// answer is the budget's total spend, which is grouped by nothing.
pub fn group_definitions(budget: &Budget, group_by: Option<&[GroupDefinition]>) -> Vec<GroupDefinition> {
    if let Some(named) = group_by.filter(|named| !named.is_empty()) {
        return named.to_vec();
    }
    budget
        .budget_limit_dimensions
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|dimension| GroupDefinition {
            r#type: dimension.r#type.clone(),
            key: dimension.key.clone(),
        })
        .collect()
}

/// The rows of `budget`'s spend for the period in progress, under `grouping` — "the rows of
/// spend for the current period" (`DescribeBudgetSpendResponse$SpendByGroup`), each "the
/// spend of one limit, or of one principal's share when you group by the budget's
/// `SpendAttributions` key" (`SpendGroup`).
///
/// `budget` is the budget AS READ, so the limit and the spend the rows report are the ones
/// its own read reports.
///
/// A GROUPED read reports one row per value of the grouping's key — per principal that has
/// spend in the budget — and this emulator has attributed spend to no principal, so it
/// reports none. Filling such a row from the principals a `FilterExpression` names would be
/// reporting spend for a principal that has none.
///
/// An UNGROUPED read reports the one row a budget without a dimension has: "by default, the
/// response has one row for each budget limit" (`DescribeBudgetSpend`), and such a budget has
/// the one limit that applies to it as a whole. That row carries
///
/// * `Keys` empty — "the list is empty for the total spend of a budget without
///   `BudgetLimitDimensions`" (`SpendGroup$Keys`);
/// * `Spend`, the spend of the row in the current period ([`measured_total_spend`]), and the
///   `LimitStatus` of that spend against the budget's limit ([`limit_status`]);
/// * no `LastUsageTime` — "Amazon Web Services Budgets doesn't return this field when the
///   budget has no `BudgetLimitDimensions` or when the budget has no usage in the current
///   period yet" (`SpendGroup$LastUsageTime`), and no budget here has usage.
///
/// The rows are reported highest spend first ("rows are sorted by spend, from highest to
/// lowest", `DescribeBudgetSpend`), which an answer of at most one row already is.
pub fn spend_by_group(budget: &Budget, grouping: &[GroupDefinition]) -> Vec<SpendGroup> {
    if !grouping.is_empty() {
        return Vec::new();
    }
    let Some(spend) = measured_total_spend(budget) else {
        return Vec::new();
    };
    vec![SpendGroup {
        keys: Some(Vec::new()),
        limit_status: limit_status(&spend, budget.budget_limit.as_ref()),
        spend: Some(spend),
        last_usage_time: None,
    }]
}

/// One principal's spend in `stored` for that budget's period in progress — "a principal's
/// spend in one budget for that budget's current period" (`PerBudgetSpendItem`).
///
/// `principal_id` is the `SpendPrincipal$Id` the request asked about, which is what identifies
/// the row rather than any figure: the SPEND reported for it is the one this service has for
/// that budget ([`measured_total_spend`]), which is the attributed zero, so nothing of the
/// request's own values is reported as a measurement.
///
/// * `BudgetLimit` is "the budget limit that applies to the principal": a budget with a
///   dimension gives "each … user … their own limit of `BudgetLimit`"
///   (`Budget$BudgetLimitDimensions`) and a budget without one applies that limit to the
///   whole budget, so either way it is the limit the budget's own read reports.
/// * `Keys` is "the values of the budget's `BudgetLimitDimensions`, in the same order. For a
///   budget with a limit for each principal, this is the ID of the principal. For a budget
///   with one limit for all principals, the list is empty" (`PerBudgetSpendItem$Keys`).
/// * `LastUsageTime` is "the time of the principal's most recent usage that counts toward the
///   budget" and `LastUpdatedTime` the instant the spend was last updated: nothing used
///   anything and no run updates a spend figure, so neither instant exists and both are left
///   out.
pub fn per_budget_spend_item(
    stored: &StoredBudget,
    principal_id: &str,
    now: SystemTime,
) -> PerBudgetSpendItem {
    let budget = super::project_budget(stored, now);
    let spend = measured_total_spend(&budget);
    let per_principal_limits = budget
        .budget_limit_dimensions
        .as_deref()
        .is_some_and(|dimensions| !dimensions.is_empty());
    PerBudgetSpendItem {
        budget_name: Some(budget.budget_name.clone()),
        budget_limit: budget.budget_limit.clone(),
        time_period: current_period(&budget, now),
        limit_status: spend
            .as_ref()
            .and_then(|spend| limit_status(spend, budget.budget_limit.as_ref())),
        spend,
        last_usage_time: None,
        budget_limit_dimensions: budget.budget_limit_dimensions.clone(),
        last_updated_time: None,
        keys: Some(if per_principal_limits {
            vec![principal_id.to_string()]
        } else {
            Vec::new()
        }),
    }
}
