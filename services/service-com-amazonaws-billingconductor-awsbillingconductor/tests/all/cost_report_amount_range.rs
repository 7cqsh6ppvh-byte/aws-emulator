// SPDX-License-Identifier: CC0-1.0

//! The amounts both of this service's cost reports report when a billing group's charges
//! combine out towards the end of the range they are carried in, end to end over the
//! wire: `CreateCustomLineItem` -> `GetBillingGroupCostReport` and
//! `ListBillingGroupCostReports`.
//!
//! RULE: every amount a cost report reports is an amount of money stated as a decimal, so
//! charges combine within the range an amount is carried in: a combination that would
//! leave that range is worth the largest amount of the sign it was heading in, and a
//! margin percentage that works out to no share at all — there being no pro forma amount
//! to take a share of, or no ratio of the two amounts — is reported as zero.
//!
//! The rows differ along how many levels of percentage custom line items the charges are
//! settled over (none at all, inside the range, the deepest level still inside it, the
//! first level past it, deeper still), along the sign the items' charge type gives those
//! charges (`FEE` / `CREDIT`), and — for the renderer and the margin summary themselves —
//! along the value an amount arrives as.

use crate::cost_report_mutual_percentage_associations::{listed_row, report_row};
use crate::percentage_custom_line_item_resource_associations::Emulator;
use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::state::{
    reported_amount, MarginSummary,
};

/// The flat charge the item at the root of every chain here carries: the modelled maximum
/// `ChargeValue` (`smithy_query(query="shape",shape="CustomLineItemFlatChargeDetails")`:
/// `range {min: 0, max: 1000000}`), so the fewest levels of chain reach the end of the
/// range an amount is carried in.
const ROOT_CHARGE: f64 = 1_000_000.0;

/// The `PercentageValue` every level above the root takes of the level below it: the
/// modelled maximum
/// (`smithy_query(query="shape",shape="CustomLineItemPercentageChargeDetails")`:
/// `range {min: 0, max: 10000}`), i.e. a hundredfold of what it is a percentage of.
const LEVEL_PERCENTAGE: f64 = 10_000.0;

/// The deepest chain rooted at [`ROOT_CHARGE`] whose every level is still an amount a
/// `double` holds: its top level is 1,000,000 x 100^151, just inside the range, and the
/// whole chain's combined value is too.
const LEVELS_INSIDE_THE_RANGE: usize = 152;

/// How far two amounts may differ and still be the same amount, as a share of the amount:
/// the amounts here run out to the end of the range a `double` holds, so what pins one is
/// a relative comparison rather than an absolute one. The reported strings are decimals
/// rounded well inside this.
const RELATIVE_TOLERANCE: f64 = 1e-9;

/// The charge type that ADDS its value to the bill, and the one that takes it off
/// ("whether the charge is a fee or credit";
/// `smithy_query(query="shape",shape="CustomLineItemType")`).
const FEE: &str = "FEE";
const CREDIT: &str = "CREDIT";

/// True where `actual` is the amount `expected` is.
fn same_amount(actual: f64, expected: f64) -> bool {
    if expected == 0.0 {
        actual == 0.0
    } else {
        (actual - expected).abs() <= RELATIVE_TOLERANCE * expected.abs()
    }
}

/// True where `text` carries a decimal: digits, an optional leading sign and at most one
/// point.
///
/// The floating-point sentinels a combination outside the range renders as (`inf`, `NaN`)
/// are themselves accepted by a `parse::<f64>()`, so what makes them no amount is checked
/// on the characters of the string a client has to read.
fn is_decimal(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    digits.chars().any(|c| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.chars().filter(|c| *c == '.').count() <= 1
}

/// One reported amount of a summary row, as the decimal amount its string carries.
fn decimal_amount(row: &Value, member: &str, case: &str) -> f64 {
    let text = row
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {row}"));
    assert!(
        is_decimal(text),
        "case {case:?}: expected {member} to carry a decimal amount, got {text:?}"
    );
    text.parse::<f64>()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a decimal {member}, got {text:?}"))
}

/// Assert the whole money side of one summary row: every amount is a decimal, the actual
/// cost is the metered usage this emulator records (none), the pro forma cost is
/// `proforma`, the margin is that amount less the actual cost, and the margin percentage
/// is the margin's share of the pro forma amount — zero where there is no pro forma amount
/// to take a share of.
fn assert_summary(row: &Value, proforma: f64, case: &str) {
    let share = if proforma == 0.0 { 0.0 } else { 100.0 };
    for (member, expected) in [
        ("AWSCost", 0.0),
        ("ProformaCost", proforma),
        ("Margin", proforma),
        ("MarginPercentage", share),
    ] {
        let actual = decimal_amount(row, member, case);
        assert!(
            same_amount(actual, expected),
            "case {case:?}: expected {member} {expected}, got {actual} in {row}"
        );
    }
}

/// Build a billing group holding a chain of `levels` custom line items: a flat item
/// carrying [`ROOT_CHARGE`] at its root and, above it, one percentage item per level, each
/// taking [`LEVEL_PERCENTAGE`] of the item below it. Every item carries `charge_type`, so
/// the whole chain moves the bill the one way. Returns the billing group's ARN.
async fn chain(em: &Emulator, group_name: &str, levels: usize, charge_type: &str) -> String {
    let group = em.billing_group(group_name).await;
    let mut below = String::new();
    for level in 0..levels {
        let charge = if level == 0 {
            json!({ "Type": charge_type, "Flat": { "ChargeValue": ROOT_CHARGE } })
        } else {
            json!({
                "Type": charge_type,
                "Percentage": {
                    "PercentageValue": LEVEL_PERCENTAGE,
                    "AssociatedValues": [below],
                },
            })
        };
        below = em
            .custom_line_item(&group, &format!("{group_name}level{level}"), charge)
            .await;
    }
    group
}

/// What a chain of `levels` items is worth while the range holds every level of it: the
/// root's flat charge, plus a hundredfold of the level below it at each level above, every
/// level of it signed by `sign`.
fn chain_total(levels: usize, sign: f64) -> f64 {
    let mut level_charge = ROOT_CHARGE;
    let mut total = 0.0;
    for level in 0..levels {
        if level > 0 {
            level_charge *= LEVEL_PERCENTAGE / 100.0;
        }
        total += sign * level_charge;
    }
    total
}

/// RULE (inside the range): the charges of a chain combine to the amount its levels come
/// to, and both reports state that amount as a decimal.
#[tokio::test]
async fn charges_inside_the_range_are_reported_as_the_amount_they_come_to() {
    let em = Emulator::new();

    // (case, how many levels of chain, the charge type every level carries, the sign that
    // type gives the bill)
    let cases: [(&str, usize, &str, f64); 5] = [
        ("a group with no custom line item at all", 0, FEE, 1.0),
        ("a flat charge with no level above it", 1, FEE, 1.0),
        ("a chain of three levels", 3, FEE, 1.0),
        ("a chain of three levels of credits", 3, CREDIT, -1.0),
        (
            "the deepest chain the range holds",
            LEVELS_INSIDE_THE_RANGE,
            FEE,
            1.0,
        ),
    ];

    for (row, (case, levels, charge_type, sign)) in cases.into_iter().enumerate() {
        let group = chain(&em, &format!("inside{row}"), levels, charge_type).await;
        let total = chain_total(levels, sign);
        assert_summary(&report_row(&em, case, &group).await, total, case);
        assert_summary(&listed_row(&em, case, &group).await, total, case);
    }
}

/// RULE (past the range): a combination of charges that would leave the range is worth the
/// largest amount of the sign it was heading in, which both reports state as a decimal —
/// never a floating-point sentinel.
#[tokio::test]
async fn charges_past_the_range_are_reported_as_the_largest_amount_of_their_sign() {
    let em = Emulator::new();

    // (case, how many levels of chain, the charge type every level carries, the amount the
    // combination is worth). A level past `LEVELS_INSIDE_THE_RANGE` is a hundredfold of an
    // amount already near the end of the range, so the chain's combined value is the
    // largest amount there is.
    let cases: [(&str, usize, &str, f64); 3] = [
        (
            "the first chain whose top level leaves the range",
            LEVELS_INSIDE_THE_RANGE + 1,
            FEE,
            f64::MAX,
        ),
        (
            "a chain several levels past the range",
            LEVELS_INSIDE_THE_RANGE + 4,
            FEE,
            f64::MAX,
        ),
        (
            "a chain of credits past the range",
            LEVELS_INSIDE_THE_RANGE + 1,
            CREDIT,
            -f64::MAX,
        ),
    ];

    for (row, (case, levels, charge_type, total)) in cases.into_iter().enumerate() {
        let group = chain(&em, &format!("past{row}"), levels, charge_type).await;
        assert_summary(&report_row(&em, case, &group).await, total, case);
        assert_summary(&listed_row(&em, case, &group).await, total, case);
    }
}

/// RULE (the renderer and the summary themselves): whatever value an amount arrives as,
/// the string reported for it is a decimal and the margin percentage is a share of the pro
/// forma amount — zero where the two amounts work out to no share at all.
///
/// The values below are the ones a combination of charges can arrive as, including the
/// ones no chain of items can reach now that each step of a bill is kept to an amount:
/// they are what this rule is about, so they are driven at the one place both reports
/// compute their money.
#[test]
fn every_amount_a_summary_can_arrive_at_is_reported_as_a_decimal() {
    // (case, the value the amount arrives as, the pro forma amount it is worth)
    let cases: [(&str, f64, f64); 9] = [
        ("no charges at all", 0.0, 0.0),
        ("a credit cancelling a fee", -0.0, 0.0),
        ("an everyday amount", 1_234.567_89, 1_234.567_89),
        ("a credit", -42.5, -42.5),
        ("the largest amount there is", f64::MAX, f64::MAX),
        ("the largest credit there is", f64::MIN, f64::MIN),
        ("a combination past the range", f64::INFINITY, f64::MAX),
        (
            "a combination of credits past the range",
            f64::NEG_INFINITY,
            f64::MIN,
        ),
        ("a combination left undefined", f64::NAN, 0.0),
    ];

    for (case, arrives_as, proforma) in cases {
        let summary = MarginSummary::of_proforma(arrives_as);
        assert!(
            same_amount(summary.proforma_cost, proforma),
            "case {case:?}: expected a pro forma cost of {proforma}, got {:?}",
            summary.proforma_cost
        );
        assert!(
            same_amount(summary.margin, proforma),
            "case {case:?}: expected a margin of {proforma}, got {:?}",
            summary.margin
        );
        let share = if proforma == 0.0 { 0.0 } else { 100.0 };
        assert!(
            same_amount(summary.margin_percentage, share),
            "case {case:?}: expected a margin percentage of {share}, got {:?}",
            summary.margin_percentage
        );
        for (member, amount) in [
            ("AWSCost", summary.aws_cost),
            ("ProformaCost", summary.proforma_cost),
            ("Margin", summary.margin),
            ("MarginPercentage", summary.margin_percentage),
        ] {
            let text = reported_amount(amount);
            assert!(
                is_decimal(&text),
                "case {case:?}: expected {member} to carry a decimal amount, got {text:?}"
            );
        }
        // Nothing reports a negative zero: a credit cancelling a fee is the one amount it
        // is, whichever way the arithmetic arrived at it.
        assert!(
            !reported_amount(arrives_as).starts_with("-0"),
            "case {case:?}: expected no amount to be reported as a negative zero, got {:?}",
            reported_amount(arrives_as)
        );
    }
}
