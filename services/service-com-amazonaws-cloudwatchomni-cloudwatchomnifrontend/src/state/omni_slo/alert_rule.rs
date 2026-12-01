// SPDX-License-Identifier: CC0-1.0

//! What an alert rule built on an SLO has to be, and the refusal text a rule that is
//! not it renders.
//!
//! It lives beside the record because the rule names an SLO of the store, and its
//! shared blocks — the evaluation cadence and the no-data behaviour — are held to the
//! same rules a telemetry rule's are ([`super::super::alert_evaluation_rejection`]).

use super::*;

/// Why `rule` is not a complete SLO alert rule, or `None` when it is one.
///
/// `SloRule`'s model doc: "CreateAlert requires sloId, condition and evaluation.
/// UpdateAlert applies each supplied member independently and preserves omitted
/// members" — so this is the create-side validator, and it holds the shared blocks
/// (`evaluation`, `noData`) to the same rules a telemetry rule's are held to.
pub fn slo_rule_rejection(rule: &SloRule) -> Option<String> {
    if rule.slo_id.is_none() {
        return Some("rule.sloRule.sloId is required.".to_string());
    }
    let Some(condition) = rule.condition.as_ref() else {
        return Some("rule.sloRule.condition is required.".to_string());
    };
    if let Some(reason) = slo_condition_rejection(condition) {
        return Some(reason);
    }
    let Some(evaluation) = rule.evaluation.as_ref() else {
        return Some("rule.sloRule.evaluation is required.".to_string());
    };
    if let Some(reason) =
        super::super::alert_evaluation_rejection("rule.sloRule.evaluation", evaluation)
    {
        return Some(reason);
    }
    super::super::no_data_rejection("rule.sloRule.noData", rule.no_data.as_ref())
}

/// Why `condition` is not a condition an SLO alert can fire on, or `None` when it is.
fn slo_condition_rejection(condition: &SloAlertCondition) -> Option<String> {
    match condition {
        SloAlertCondition::burnRate(burn_rate) => {
            // `windowMinutes`'s model doc: "The burn-rate window in multiples of 5
            // minutes, from 5 through 10080 (7 days)"; its `@range` is enforced at the
            // boundary, the granularity here.
            if burn_rate.window_minutes % BURN_RATE_WINDOW_GRANULARITY_MINUTES != 0 {
                return Some(format!(
                    "rule.sloRule.condition.burnRate.windowMinutes: {} must be a multiple of {}",
                    burn_rate.window_minutes, BURN_RATE_WINDOW_GRANULARITY_MINUTES
                ));
            }
            // `shortWindowMinutes`'s model doc: "The short window of a pair, in multiples
            // of 5 minutes from 5 through 10080 and shorter than windowMinutes."
            if let Some(short) = burn_rate.short_window_minutes {
                if short % BURN_RATE_WINDOW_GRANULARITY_MINUTES != 0 {
                    return Some(format!(
                        "rule.sloRule.condition.burnRate.shortWindowMinutes: {short} must be a \
                         multiple of {BURN_RATE_WINDOW_GRANULARITY_MINUTES}"
                    ));
                }
                if short >= burn_rate.window_minutes {
                    return Some(format!(
                        "rule.sloRule.condition.burnRate.shortWindowMinutes: {short} must be \
                         shorter than windowMinutes {}",
                        burn_rate.window_minutes
                    ));
                }
            }
            // The condition's own doc: "At least one threshold is required; each is
            // breached at or above its value", each "Greater than 0", and
            // `criticalThreshold` "greater than warningThreshold when both are set".
            threshold_pair_rejection(
                "rule.sloRule.condition.burnRate",
                burn_rate.warning_threshold,
                burn_rate.critical_threshold,
                None,
            )
        }
        // `SloErrorBudgetCondition`'s doc: thresholds on "the share of the error budget
        // consumed over the SLO's window, from 0 to 1. At least one threshold is
        // required", each "Greater than 0 and at most 1", critical "greater than
        // warningThreshold when both are set".
        SloAlertCondition::errorBudget(error_budget) => threshold_pair_rejection(
            "rule.sloRule.condition.errorBudget",
            error_budget.warning_threshold,
            error_budget.critical_threshold,
            Some(1.0),
        ),
    }
}

/// Why a condition's warning/critical pair is not usable, or `None` when it is.
///
/// One rule for both condition kinds, because both state it: at least one threshold,
/// each greater than 0 (and at most `upper_bound` where the kind has one), and critical
/// above warning when both are set.
fn threshold_pair_rejection(
    path: &str,
    warning: Option<f64>,
    critical: Option<f64>,
    upper_bound: Option<f64>,
) -> Option<String> {
    if warning.is_none() && critical.is_none() {
        return Some(format!(
            "{path} must set warningThreshold, criticalThreshold, or both."
        ));
    }
    for (member, threshold) in [("warningThreshold", warning), ("criticalThreshold", critical)] {
        if let Some(threshold) = threshold {
            let within = threshold > 0.0 && upper_bound.is_none_or(|bound| threshold <= bound);
            if !within {
                return Some(match upper_bound {
                    None => format!("{path}.{member}: {threshold} must be greater than 0"),
                    Some(bound) => format!(
                        "{path}.{member}: {threshold} must be greater than 0 and at most {bound}"
                    ),
                });
            }
        }
    }
    if let (Some(warning), Some(critical)) = (warning, critical) {
        if critical <= warning {
            return Some(format!(
                "{path}.criticalThreshold: {critical} must be greater than warningThreshold \
                 {warning}"
            ));
        }
    }
    None
}
