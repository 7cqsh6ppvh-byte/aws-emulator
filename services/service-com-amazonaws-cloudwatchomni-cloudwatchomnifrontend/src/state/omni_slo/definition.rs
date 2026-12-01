// SPDX-License-Identifier: CC0-1.0

//! What an SLO's definition — its SLI and its objective — has to be, and the refusal
//! text a definition that is not it renders.
//!
//! It lives beside the record because every operation that takes a definition applies
//! the same rules to it: the model expresses the SHAPE of each block and leaves which
//! halves combine, which lengths are admitted and which bounds a target keeps to prose.

use super::*;

/// Why `sli` and `objective` are not an SLO definition this service can measure, or
/// `None` when they are.
///
/// The one validator every operation taking a definition reaches, so a create and an
/// update cannot admit different definitions.
pub fn slo_definition_rejection(sli: Option<&Sli>, objective: Option<&SloObjective>) -> Option<String> {
    if let Some(sli) = sli {
        if let Some(reason) = sli_rejection(sli) {
            return Some(reason);
        }
    }
    objective.and_then(objective_rejection)
}

/// Why `sli` is not an SLI this service can measure, or `None` when it is.
fn sli_rejection(sli: &Sli) -> Option<String> {
    match sli {
        // `SliEvents`'s model doc: "Provide total and exactly one of bad or good. When
        // good is provided, bad is derived as total minus good." `total` is
        // `@required`, so the boundary has it already.
        Sli::Events(events) => {
            if events.good.is_some() == events.bad.is_some() {
                return Some(
                    "sli.events: exactly one of good or bad is required beside total."
                        .to_string(),
                );
            }
            for (member, query) in [
                ("total", Some(&events.total)),
                ("good", events.good.as_ref()),
                ("bad", events.bad.as_ref()),
            ] {
                if let Some(query) = query {
                    if let Some(reason) = query_rejection(&format!("sli.events.{member}"), query) {
                        return Some(reason);
                    }
                }
            }
            None
        }
        // `SliPeriods`'s model doc: "The query produces one value per period, and each
        // period is judged good or bad against a threshold. Provide exactly one of good
        // or bad."
        Sli::Periods(periods) => {
            if periods.good.is_some() == periods.bad.is_some() {
                return Some("sli.periods: exactly one of good or bad is required.".to_string());
            }
            if let Some(reason) = query_rejection("sli.periods.query", &periods.query) {
                return Some(reason);
            }
            if let Some(minutes) = periods.period_minutes {
                if !SLI_PERIOD_MINUTES.contains(&minutes) {
                    return Some(format!(
                        "sli.periods.periodMinutes: {minutes} is not a supported period length; \
                         expected one of [{}]",
                        number_list(SLI_PERIOD_MINUTES)
                    ));
                }
            }
            for (member, condition) in [
                ("good", periods.good.as_ref()),
                ("bad", periods.bad.as_ref()),
            ] {
                if let Some(condition) = condition {
                    if !super::super::COMPARATOR_VALUES.contains(&condition.comparator.as_str())
                    {
                        return Some(format!(
                            "sli.periods.{member}.comparator: '{}' is not a valid Comparator; \
                             expected one of [{}]",
                            condition.comparator,
                            super::super::COMPARATOR_VALUES.join(", ")
                        ));
                    }
                }
            }
            None
        }
    }
}

/// Why `query` is not a query this service can run, or `None` when it is.
///
/// `AlertRuleQuery.language` is an enumerated member, which arrives as text, so the
/// value set the model declares for it is checked here — the same rule a telemetry
/// rule's query is held to.
fn query_rejection(path: &str, query: &AlertRuleQuery) -> Option<String> {
    if QUERY_LANGUAGE_VALUES.contains(&query.language.as_str()) {
        return None;
    }
    Some(format!(
        "{path}.language: '{}' is not a valid QueryLanguage; expected one of [{}]",
        query.language,
        QUERY_LANGUAGE_VALUES.join(", ")
    ))
}

/// Why `objective` is not a reliability target this service can measure against, or
/// `None` when it is.
fn objective_rejection(objective: &SloObjective) -> Option<String> {
    // `SloObjective.target`'s model doc: "The target attainment as a percentage, greater
    // than 0 and less than 100, with at most three decimal places."
    let target = objective.target;
    if !(target > 0.0 && target < 100.0) || !has_at_most_three_decimals(target) {
        return Some(format!(
            "objective.target: {target} is not a valid target attainment; expected a \
             percentage greater than 0 and less than 100 with at most three decimal places"
        ));
    }
    // `warningBudgetConsumedRatio`'s model doc: "greater than 0 and less than 1. There
    // is no default: when absent, the SLO is never WARNING."
    if let Some(ratio) = objective.warning_budget_consumed_ratio {
        if !(ratio > 0.0 && ratio < 1.0) {
            return Some(format!(
                "objective.warningBudgetConsumedRatio: {ratio} is out of range; expected \
                 greater than 0 and less than 1"
            ));
        }
    }
    match &objective.time_window {
        SloTimeWindow::Rolling(window) => {
            if !SLO_ROLLING_WINDOW_DAYS.contains(&window.days) {
                return Some(format!(
                    "objective.timeWindow.rolling.days: {} is not a supported window length; \
                     expected one of [{}]",
                    window.days,
                    number_list(SLO_ROLLING_WINDOW_DAYS)
                ));
            }
            None
        }
        SloTimeWindow::Calendar(window) => {
            if !SLO_CALENDAR_UNIT_VALUES.contains(&window.unit.as_str()) {
                return Some(format!(
                    "objective.timeWindow.calendar.unit: '{}' is not a valid SloCalendarUnit; \
                     expected one of [{}]",
                    window.unit,
                    SLO_CALENDAR_UNIT_VALUES.join(", ")
                ));
            }
            match window.week_start_day.as_deref() {
                None => None,
                // `weekStartDay`'s model doc: "The day a week starts on. Allowed only
                // when the unit is WEEK."
                Some(_) if window.unit != CALENDAR_UNIT_WEEK => Some(
                    "objective.timeWindow.calendar.weekStartDay is allowed only when unit is WEEK."
                        .to_string(),
                ),
                Some(day) if !SLO_WEEK_DAY_VALUES.contains(&day) => Some(format!(
                    "objective.timeWindow.calendar.weekStartDay: '{day}' is not a valid \
                     SloWeekDay; expected one of [{}]",
                    SLO_WEEK_DAY_VALUES.join(", ")
                )),
                Some(_) => None,
            }
        }
    }
}

/// `SloCalendarUnit`'s value for a window that restarts at each week boundary — the one
/// unit `weekStartDay` may accompany.
const CALENDAR_UNIT_WEEK: &str = "WEEK";

/// Whether `value` carries at most three decimal places, which is what
/// `SloObjective.target` admits.
fn has_at_most_three_decimals(value: f64) -> bool {
    let scaled = value * 1000.0;
    (scaled - scaled.round()).abs() < 1e-6
}

/// How a list of admitted numbers is rendered inside a refusal.
fn number_list(values: &[i32]) -> String {
    values
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
