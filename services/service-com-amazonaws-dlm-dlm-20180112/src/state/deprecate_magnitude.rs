// SPDX-License-Identifier: CC0-1.0

//! How much a deprecation rule may deprecate: the MAGNITUDE half of the
//! documented deprecation sentences, beside the FORM half
//! `super::deprecate_rule_violation` judges.
//!
//! A deprecation rule acts on the AMIs a retention rule keeps, so what it
//! deprecates is bounded by what that retention retains, and each member that
//! carries the magnitude states the bound on itself:
//!
//! * `DeprecateRule$Count` — "If the schedule has a count-based retention rule,
//!   this parameter specifies the number of oldest AMIs to deprecate. The count
//!   must be less than or equal to the schedule's retention count, and it can't
//!   be greater than 1000." (`smithy_query(query="doc", shape="DeprecateRule",
//!   member="Count")`).
//! * `DeprecateRule$Interval` — "If the schedule has an age-based retention
//!   rule, this parameter specifies the period after which to deprecate AMIs
//!   created by the schedule. The period must be less than or equal to the
//!   schedule's retention period, and it can't be greater than 10 years."
//!   (`smithy_query(query="doc", shape="DeprecateRule", member="Interval")`).
//! * `CrossRegionCopyDeprecateRule$Interval` — "The period after which to
//!   deprecate the cross-Region AMI copies. The period must be less than or
//!   equal to the cross-Region AMI copy retention period, and it can't be
//!   greater than 10 years." (`smithy_query(query="doc",
//!   shape="CrossRegionCopyDeprecateRule", member="Interval")`).
//!
//! So each deprecation is judged against the retention of the rule it deprecates
//! WITHIN — a schedule's `DeprecateRule` against that schedule's `RetainRule`, a
//! copy rule's `DeprecateRule` against that copy rule's own
//! `CrossRegionCopyRetainRule` — and against the absolute ceiling the same
//! sentence publishes. Nothing in the model expresses either bound: the counts
//! and the periods are plain members of sibling structures
//! (`DeprecateRule$Count` is `@range(min: 1, max: 1000)`, which is the count
//! ceiling and nothing more, and `Interval` is `@range(min: 1)`), so both are
//! enforced here, on EVERY element of `Schedules` (`@length(min: 1, max: 4)`) and
//! of `CrossRegionCopyRules` (`@length(min: 0, max: 3)`).
//!
//! A deprecation is bounded only by a retention that is STATED beside it: a copy
//! rule carrying no retention rule, or a schedule stating none, publishes no
//! period for the deprecation to be measured against, and such a schedule is
//! judged by the rules that decide whether it may omit its retention at all
//! (`super::retention_required_violation`). The two magnitudes compared are
//! always in the same mode, since the form rules refuse a deprecation stated in
//! the mode its schedule does not retain by.
//!
//! The periods are compared as spans of time rather than as member values, so a
//! deprecation and a retention stated in different units of
//! `RetentionIntervalUnitValues` are comparable: a week is 7 days and a year is
//! 365 days, and a month is a twelfth of that year — the equivalence the members
//! themselves publish, "10 years ... equivalent to 120 months, 520 weeks, or 3650
//! days".

use super::*;

/// One DAY, in the unit periods are compared in.
///
/// That unit is a twelfth of a day, so that a MONTH — a twelfth of the year the
/// members' own equivalence states ("10 years ... equivalent to 120 months, 520
/// weeks, or 3650 days") — is a whole number of them, and the four units the
/// documented equivalence equates stay equal to each other after conversion.
const DAY: i64 = 12;

/// One WEEK: 7 days, as the same equivalence states (520 weeks for 3650 days).
const WEEK: i64 = 7 * DAY;

/// One YEAR: 365 days, as the same equivalence states (10 years for 3650 days).
const YEAR: i64 = 365 * DAY;

/// One MONTH: a twelfth of a year, as the same equivalence states (120 months
/// for 10 years).
const MONTH: i64 = YEAR / 12;

/// The longest period a deprecation rule may state, in YEARS: both deprecation
/// members document "it can't be greater than 10 years".
pub const DEPRECATE_PERIOD_MAX_YEARS: i64 = 10;

/// How a refusal names the retention a SCHEDULE's deprecation rule is bounded by,
/// as `DeprecateRule$Interval` names it.
const SCHEDULE_RETENTION: &str = "the schedule's retention period";

/// How a refusal names the retention a cross-Region COPY rule's deprecation rule
/// is bounded by, as `CrossRegionCopyDeprecateRule$Interval` names it.
const COPY_RETENTION: &str = "the cross-Region AMI copy retention period";

/// Why Amazon Data Lifecycle Manager refuses how much one of the deprecation
/// rules `schedule` carries deprecates, or `None` when every one of them
/// deprecates no more than the retention it deprecates within retains and no more
/// than the documented ceiling.
///
/// Both write paths run it through [`schedule_rule_violation`], after the rules
/// that judge which FORM each nested rule states — the magnitude is read from the
/// form the rule stated, so a rule whose form is refused has no magnitude to
/// judge — and before the first write, so no stored policy carries a deprecation
/// the documentation rules out and no read reports one.
///
/// `label` is how the refusal names the schedule, as every other schedule refusal
/// names it ([`schedule_label`]).
pub fn deprecate_magnitude_violation(
    label: &str,
    schedule: &Schedule,
) -> Option<InvalidRequestException> {
    schedule_deprecation_violation(label, schedule)
        .or_else(|| copy_rule_deprecation_violation(label, schedule))
}

/// Why the schedule's own `DeprecateRule` deprecates too much, or `None` when the
/// schedule carries none or deprecates within its retention.
fn schedule_deprecation_violation(
    label: &str,
    schedule: &Schedule,
) -> Option<InvalidRequestException> {
    let rule: &DeprecateRule = schedule.deprecate_rule.as_ref()?;
    let deprecated = stated_period(rule.interval, rule.interval_unit.as_deref());
    if let Some(refusal) = above_maximum_period(label, "DeprecateRule.Interval", deprecated.as_ref())
    {
        return Some(refusal);
    }

    // A retention stated beside the deprecation is what bounds it; a schedule
    // stating none states no bound for it.
    let retain_rule: &RetainRule = schedule.retain_rule.as_ref()?;
    if let (Some(deprecated), Some(retained)) = (rule.count, retain_rule.count) {
        if deprecated > retained {
            return Some(count_refused(label, "DeprecateRule.Count", deprecated, retained));
        }
    }
    let retained = stated_period(retain_rule.interval, retain_rule.interval_unit.as_deref());
    period_refused_against(
        label,
        "DeprecateRule.Interval",
        deprecated.as_ref(),
        SCHEDULE_RETENTION,
        retained.as_ref(),
    )
}

/// Why one of the schedule's cross-Region copy rules deprecates its copies for
/// longer than it keeps them, or `None` when no copy rule carries a deprecation
/// rule or every one of them deprecates within its own retention.
fn copy_rule_deprecation_violation(
    label: &str,
    schedule: &Schedule,
) -> Option<InvalidRequestException> {
    schedule
        .cross_region_copy_rules
        .as_ref()?
        .iter()
        .enumerate()
        .find_map(|(position, copy_rule)| {
            let rule = copy_rule.deprecate_rule.as_ref()?;
            let member = member_path(
                &member_path(
                    &collection_element("CrossRegionCopyRules", &element_key(position)),
                    "DeprecateRule",
                ),
                "Interval",
            );
            let deprecated = stated_period(rule.interval, rule.interval_unit.as_deref());
            if let Some(refusal) = above_maximum_period(label, &member, deprecated.as_ref()) {
                return Some(refusal);
            }
            let retain_rule = copy_rule.retain_rule.as_ref()?;
            let retained = stated_period(retain_rule.interval, retain_rule.interval_unit.as_deref());
            period_refused_against(
                label,
                &member,
                deprecated.as_ref(),
                COPY_RETENTION,
                retained.as_ref(),
            )
        })
}

/// A span of time one of these rules states: an `Interval` in the `IntervalUnit`
/// beside it, measured in the unit the periods are compared in.
struct Period<'a> {
    /// The interval as the request stated it, which a refusal reports.
    interval: i32,
    /// The unit as the request stated it, which a refusal reports.
    unit: &'a str,
    /// The same span in the comparison unit ([`DAY`]).
    measured: i64,
}

impl ::std::fmt::Display for Period<'_> {
    /// A period as a refusal reports it: the two members that state it, in the
    /// order and the spelling the request used.
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        write!(formatter, "{} {}", self.interval, self.unit)
    }
}

/// The span `interval` of `unit` states, or `None` when the pair states no span
/// this check can measure.
///
/// A rule states a period only by stating BOTH members, and
/// [`UNSET_RULE_INTERVAL`] is the interval this service itself materializes for a
/// rule that stated none ([`materialized_policy_details`]), so it is not a period
/// the request asked for — the same reading of the pair as the form rules'
/// ([`EitherOrRule::states_interval_form`]). A unit outside
/// `RetentionIntervalUnitValues` cannot reach a handler, the member being
/// validated against that enum, so no span is measured for one.
fn stated_period<'a>(interval: Option<i32>, unit: Option<&'a str>) -> Option<Period<'a>> {
    let interval = interval.filter(|value| *value != UNSET_RULE_INTERVAL)?;
    let unit = unit?;
    let measured = i64::from(interval).checked_mul(unit_span(unit)?)?;
    Some(Period {
        interval,
        unit,
        measured,
    })
}

/// How long one `unit` is in the comparison unit, or `None` when it is not one of
/// `RetentionIntervalUnitValues` (`smithy_query(query="shape",
/// shape="RetentionIntervalUnitValues")`: `DAYS`, `WEEKS`, `MONTHS`, `YEARS`).
fn unit_span(unit: &str) -> Option<i64> {
    match unit {
        "DAYS" => Some(DAY),
        "WEEKS" => Some(WEEK),
        "MONTHS" => Some(MONTH),
        "YEARS" => Some(YEAR),
        _ => None,
    }
}

/// Why `deprecated` is refused for exceeding the documented ceiling on a
/// deprecation period, or `None` when it states no period or states one within it.
fn above_maximum_period(
    label: &str,
    member: &str,
    deprecated: Option<&Period<'_>>,
) -> Option<InvalidRequestException> {
    let deprecated = deprecated?;
    (deprecated.measured > DEPRECATE_PERIOD_MAX_YEARS * YEAR).then(|| {
        invalid_request(format!(
            "The parameter {member} in schedule {{{label}}} was {deprecated}. The period can't be \
             greater than {DEPRECATE_PERIOD_MAX_YEARS} years."
        ))
    })
}

/// Why `deprecated` is refused for exceeding `retained`, the retention named by
/// `retention`, or `None` when either side states no period or the deprecation
/// falls within the retention.
fn period_refused_against(
    label: &str,
    member: &str,
    deprecated: Option<&Period<'_>>,
    retention: &str,
    retained: Option<&Period<'_>>,
) -> Option<InvalidRequestException> {
    let (deprecated, retained) = (deprecated?, retained?);
    (deprecated.measured > retained.measured).then(|| {
        invalid_request(format!(
            "The parameter {member} in schedule {{{label}}} was {deprecated}. The period must be \
             less than or equal to {retention}, which is {retained}."
        ))
    })
}

/// The `InvalidRequestException` for a deprecation count above the retention
/// count beside it. The message is built from the request: it names the member
/// that states the count, the schedule carrying it, the count itself and the
/// retention it exceeds.
fn count_refused(
    label: &str,
    member: &str,
    deprecated: i32,
    retained: i32,
) -> InvalidRequestException {
    invalid_request(format!(
        "The parameter {member} in schedule {{{label}}} was {deprecated}. The count must be less \
         than or equal to the schedule's retention count, which is {retained}."
    ))
}
