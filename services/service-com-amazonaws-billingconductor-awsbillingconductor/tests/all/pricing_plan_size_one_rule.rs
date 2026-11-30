// SPDX-License-Identifier: CC0-1.0

//! `Size` — "the pricing rules count that's currently associated with this pricing plan" —
//! across the two operations that report it, end to end over the service's real `restJson1`
//! wire through [`MultiServiceRouter::dispatch`], the same path the production router
//! serves.
//!
//! RULE: ONE rule answers `Size` for every reader of a pricing plan — the pricing rules
//! whose association with that plan is in force in the billing period asked about — so the
//! number `UpdatePricingPlan` answers with and the one the read-only `ListPricingPlans`
//! reports for the same plan in the same period are the SAME number, whatever the plan
//! associates and whatever the update changed.
//!
//! The rows differ along what the rule generalises over: how many rules the plan was
//! created with (none, one, several, the modelled maximum of `PricingRuleArnsInput`), how
//! many an `AssociatePricingRules` brought in afterwards, and how many a
//! `DisassociatePricingRules` released again — and each row drives the update twice, once
//! with a member for it to change and once with nothing to change, because only one of
//! those two writes a generation at all.
//!
//! A second test holds the same two readers to the per-plan and per-period scope of the
//! count: a rule two plans associate counts once for each of them, and a period reports the
//! associations that were in force in IT. `tests/all/pricing_rule_association_periods.rs`
//! owns the per-period dimension of the association itself; this suite is about the two
//! readers agreeing on the count derived from it.

use serde_json::{json, Value};

use crate::pricing_rule_association_periods::{shift_period, Emulator, DISASSOCIATE_PATH};

/// `UpdatePricingPlan`, at the method its modelled HTTP binding names
/// (`smithy_query(query="operation",operation="UpdatePricingPlan")`: a `PUT`) — the first
/// of the two readers under test. The second is `ListPricingPlans`, which the shared
/// harness reads `Size` from (`Emulator::plan_size`).
const UPDATE_PATH: &str = "/update-pricing-plan";

/// The modelled maximum length of the rule lists a plan is built out of
/// (`smithy_query(query="shape",shape="CreatePricingPlanInput")`: `PricingRuleArns` is
/// `len 0..30`; `AssociatePricingRulesInput`'s is `len 1..30`), which is also the number of
/// rules one plan may associate at a time.
const MAX_PRICING_RULES_PER_PLAN: usize = 30;

/// The billing period the service calls current, read from the same clock it answers from
/// so an expectation holds whatever month the suite runs in.
fn current_period() -> String {
    service_com_amazonaws_billingconductor_awsbillingconductor::state::current_billing_period()
}

/// One row of the table: the associations the plan ends up with, assembled out of the three
/// writes that can build one.
struct Row {
    label: &'static str,
    /// How many rules the create lists.
    created: usize,
    /// How many further rules an `AssociatePricingRules` brings in.
    associated: usize,
    /// How many of the created rules a `DisassociatePricingRules` releases again.
    released: usize,
}

impl Row {
    /// The count both readers must report once the row's writes are served.
    fn expected_size(&self) -> i64 {
        i64::try_from(self.created + self.associated - self.released).unwrap_or(i64::MAX)
    }
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a plan associating no rule at all",
            created: 0,
            associated: 0,
            released: 0,
        },
        Row {
            label: "one rule at create",
            created: 1,
            associated: 0,
            released: 0,
        },
        Row {
            label: "two rules at create",
            created: 2,
            associated: 0,
            released: 0,
        },
        Row {
            label: "one rule at create and three brought in by an association",
            created: 1,
            associated: 3,
            released: 0,
        },
        Row {
            label: "three rules at create, two of them released again",
            created: 3,
            associated: 0,
            released: 2,
        },
        Row {
            label: "rules associated and released in the same billing period",
            created: 2,
            associated: 3,
            released: 1,
        },
        Row {
            label: "the modelled maximum rule list at create",
            created: MAX_PRICING_RULES_PER_PLAN,
            associated: 0,
            released: 0,
        },
        Row {
            label: "the modelled maximum reached by one association",
            created: 1,
            associated: MAX_PRICING_RULES_PER_PLAN - 1,
            released: 0,
        },
    ]
}

/// `count` fresh pricing rules for the `row`-th row, named from `offset` so one row's
/// blocks never collide (a rule name is unique to each rule).
async fn create_rules(em: &Emulator, row: usize, offset: usize, count: usize) -> Vec<String> {
    let mut arns = Vec::with_capacity(count);
    for index in 0..count {
        arns.push(
            em.create_rule(&format!("SizeRule_{row}_{}", offset + index))
                .await,
        );
    }
    arns
}

/// `DisassociatePricingRules`: end the plan's association with `rules` from the period this
/// call is made in onward.
async fn disassociate(em: &Emulator, case: &str, plan: &str, rules: &[String]) {
    if rules.is_empty() {
        return;
    }
    let (status, answer) = em
        .put(
            DISASSOCIATE_PATH,
            &json!({"Arn": plan, "PricingRuleArns": rules}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup DisassociatePricingRules expected 200, got {status} with \
         {answer:?}"
    );
}

/// `UpdatePricingPlan` against `plan` carrying `patch` beside the ARN: the `Size` it answers
/// with.
async fn update_size(em: &Emulator, case: &str, plan: &str, patch: &Value) -> i64 {
    let mut body = patch.clone();
    body["Arn"] = json!(plan);
    let (status, answer) = em.put(UPDATE_PATH, &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected UpdatePricingPlan to be served with 200, got {status} with \
         {answer:?}"
    );
    answer["Size"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: no Size in the update's answer {answer:?}"))
}

/// The two readers of ONE plan, asked for the period the update answers for: the update's
/// own `Size` and the listing's, which must be the one number.
async fn assert_both_readers_report(em: &Emulator, case: &str, plan: &str, expected: i64) {
    let now = current_period();
    // The update twice: once with a member for it to change, once with nothing to change,
    // since only the first of them writes a generation at all.
    let patches = [
        ("a member to change", json!({"Description": case})),
        ("nothing to change", json!({})),
    ];
    for (patch_label, patch) in patches {
        let case = format!("{case}, the update carrying {patch_label}");
        let answered = update_size(em, &case, plan, &patch).await;
        assert_eq!(
            answered, expected,
            "case {case:?}: expected the update to report Size {expected}, got {answered}"
        );
        // The same number out of the other reader, for the period this call was made in —
        // named explicitly and left unnamed, which asks about that same period.
        for period in [None, Some(now.as_str())] {
            let case = format!("{case}, listed at {period:?}");
            let listed = em.plan_size(&case, plan, period).await;
            assert_eq!(
                listed, expected,
                "case {case:?}: expected the listing to report Size {expected}, got {listed}"
            );
            assert_eq!(
                listed, answered,
                "case {case:?}: the two readers of one plan must report one Size, the update \
                 answered {answered} and the listing {listed}"
            );
        }
    }
}

#[tokio::test]
async fn the_update_and_the_listing_report_the_same_size_for_the_same_plan() {
    let em = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.label;
        let created = create_rules(&em, index, 0, row.created).await;
        let plan = em
            .create_plan(&format!("SizeOneRule-{index}"), &created)
            .await;

        let brought_in = create_rules(&em, index, MAX_PRICING_RULES_PER_PLAN, row.associated).await;
        if !brought_in.is_empty() {
            em.associate(&plan, &brought_in).await;
        }
        // Released from the end of the created block, so which rules go is independent of
        // which ones an association brought in.
        let released: Vec<String> = created[created.len() - row.released..].to_vec();
        disassociate(&em, case, &plan, &released).await;

        assert_both_readers_report(&em, case, &plan, row.expected_size()).await;
    }
}

#[tokio::test]
async fn the_size_counts_the_rules_this_plan_associates_in_the_period_asked_about() {
    let em = Emulator::new();
    let now = current_period();

    // A rule two plans associate is in force for BOTH of them, so it counts once for each:
    // the count belongs to the plan, not to the rule.
    let rules = create_rules(&em, 100, 0, 3).await;
    let shared = em.create_plan("SizeShared-0", &rules[0..2]).await;
    let other = em.create_plan("SizeShared-1", &rules[1..3]).await;
    let none = em.create_plan("SizeShared-2", &[]).await;
    for (case, plan, expected) in [
        ("the first plan of a shared rule", &shared, 2),
        ("the second plan of a shared rule", &other, 2),
        ("a plan beside them associating nothing", &none, 0),
    ] {
        assert_both_readers_report(&em, case, plan, expected).await;
    }

    // A period reports the associations that were in force IN IT: an association made in a
    // past period counts there and in every later one, and a rule associated now counts
    // only from now on. The update answers for the period it is made in, so it reports the
    // current count whatever the earlier periods hold.
    let started = shift_period(&now, -13);
    let backdated = em.create_plan("SizeBackdated", &rules[0..1]).await;
    em.start_association_in(&backdated, &rules[0], &started);
    let later = create_rules(&em, 101, 0, 1).await;
    em.associate(&backdated, &later).await;

    for (case, period, expected) in [
        (
            "before the plan existed at all",
            shift_period(&started, -1),
            0,
        ),
        ("the period the association started in", started.clone(), 1),
        ("the period after it started", shift_period(&started, 1), 1),
        ("the current period, which holds both", now.clone(), 2),
    ] {
        let listed = em.plan_size(case, &backdated, Some(&period)).await;
        assert_eq!(
            listed, expected,
            "case {case:?} at {period:?}: expected the listing to report Size {expected}, got \
             {listed}"
        );
    }
    // Both readers still agree on the period the update answers for, and the reads above
    // changed none of the earlier periods' answers.
    assert_both_readers_report(&em, "a plan with a backdated association", &backdated, 2).await;
    let listed = em
        .plan_size("re-read at the start period", &backdated, Some(&started))
        .await;
    assert_eq!(
        listed, 1,
        "case \"re-read at the start period\": a read must not change what a later caller \
         sees, expected Size 1, got {listed}"
    );
}
