// SPDX-License-Identifier: CC0-1.0

//! What the period-scoped READS of a pricing plan answer for a plan a delete has since
//! removed, end to end over the service's real `restJson1` wire through
//! [`MultiServiceRouter::dispatch`] — the same path the production router serves.
//!
//! RULE: a delete that names no billing-period range of its own ends the
//! billing-period-scoped record it takes FROM the billing period the call is made in and
//! never earlier, so every read scoped to a billing period reports the pricing plans that
//! existed in THAT period — from the period a plan was created in through the last period
//! before the delete, whether or not the plan is still stored — each as the generation of
//! itself that was in force then and with the rule associations it held then, and reports
//! no such plan from the period of the delete onward. One plan, so the period-scoped
//! LISTING of the plans (`ListPricingPlans`, which also reports the `Size` those
//! associations count), the read that addresses ONE plan by ARN
//! (`ListPricingRulesAssociatedToPricingPlan`, which answers the modelled 404 for a period
//! that held no such plan) and the inverse index
//! (`ListPricingPlansAssociatedWithPricingRule`) cannot disagree about the period they are
//! read for.
//!
//! The rows differ along what the rule generalises over: how many billing periods the
//! plan's life spanned (none at all — created and deleted in one period — one, two and
//! thirteen, crossing a year), where that life falls relative to the current billing
//! period (ending in it, in the previous one, a year back), how many pricing rules the
//! plan associated (0, 1, 2), the period the read asks about (a year before the creation,
//! the period before it, the creation itself, the one after, the last period before the
//! delete, the period of the delete, the one after it, the current one and a future one),
//! and how many generations of itself the plan went through.
//!
//! `tests/all/pricing_plan_billing_periods.rs` owns this rule for a LIVE plan and
//! `tests/all/deleted_pricing_rule_period_reads.rs` the sibling resource; this suite owns
//! what the reads of the plan itself answer once it is deleted.
//!
//! The wire can neither create nor delete a plan in a PAST billing period — a write
//! happens now — so a row writes through the real wire and then backdates the stored
//! instants, which is the one thing the test cannot ask the service for.

use serde_json::{json, Value};

use crate::association_delete_gate_spans_billing_periods::error_code;
use crate::pricing_rule_association_periods::{shift_period, Emulator, DELETE_PLAN_PATH};

/// `POST /list-pricing-plans`, the period-scoped listing of the plans.
const LIST_PLANS_PATH: &str = "/list-pricing-plans";

/// `PUT /update-pricing-plan` — the write that opens a new generation of a plan
/// (`smithy_query(query="operation",operation="UpdatePricingPlan")`).
const UPDATE_PLAN_PATH: &str = "/update-pricing-plan";

/// The `Description` every plan of the first table is created with, so what a closed
/// period reports of a deleted plan is checked against a value no later write touched.
const CREATED_DESCRIPTION: &str = "the plan as the closed periods priced with it";

/// The billing period the service calls current, read from the same clock it answers from
/// so an expectation holds whatever month the suite runs in.
fn current_period() -> String {
    service_com_amazonaws_billingconductor_awsbillingconductor::state::current_billing_period()
}

/// The `PricingPlanListElement` `ListPricingPlans` reports for ONE plan in `period`, or
/// `None` when that period reports no such plan.
async fn element_in(em: &Emulator, case: &str, plan: &str, period: &str) -> Option<Value> {
    let (status, body) = em
        .post(
            LIST_PLANS_PATH,
            &json!({"BillingPeriod": period, "Filters": {"Arns": [plan]}}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case}: ListPricingPlans for {period} expected 200, got {status} with {body:?}"
    );
    body["PricingPlans"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|element| element["Arn"].as_str() == Some(plan))
}

/// Delete the plan through the real wire, which is the only way a plan is deleted.
async fn delete_plan(em: &Emulator, case: &str, plan: &str) {
    let (status, body) = em.post(DELETE_PLAN_PATH, &json!({"Arn": plan})).await;
    assert_eq!(
        status, 200,
        "case {case}: setup DeletePricingPlan expected 200, got {status} with {body:?}"
    );
}

/// The rule ARNs `ListPricingRulesAssociatedToPricingPlan` reports for `plan` in `period`,
/// beside the status it answered with — the read that addresses ONE plan by ARN, asserted
/// here rather than through the harness's own expectation so this suite decides what a
/// period holds.
async fn rules_of_plan(em: &Emulator, plan: &str, period: &str) -> (u16, Vec<String>) {
    let (status, body) = em.rules_for_plan_response(plan, Some(period)).await;
    let reported = body["PricingRuleArns"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|arn| arn.as_str().unwrap_or_default().to_string())
        .collect();
    (status, reported)
}

/// What a billing period reports of the plan whose generations the second table walks:
/// the `Name` and `Description` of the generation in force there, or nothing at all for a
/// period outside the ones the plan existed in.
type ReportedGeneration = Option<(&'static str, Option<&'static str>)>;

/// One row of the table: a plan whose life ran from `created` months from the current
/// billing period to the delete `deleted` months from it, associating `rules` pricing
/// rules all along.
struct Row {
    case: &'static str,
    /// Names differ along the characters the modelled `PricingPlanName` pattern
    /// `^[a-zA-Z0-9_\+=\.\-@]+$` allows
    /// (`smithy_query(query="shape",shape="PricingPlanName")`).
    name: &'static str,
    created: i64,
    deleted: i64,
    rules: usize,
}

/// The rows differ along how many billing periods the plan's life covered, where that life
/// falls relative to the CURRENT billing period, and how many pricing rules the plan
/// associated: a life of no period at all (created and deleted in one month, so no period
/// ever reports it), of one period, of two, and of thirteen crossing a year — ending in
/// the current period, in the previous one, and a year back.
const ROWS: &[Row] = &[
    Row {
        case: "created and deleted in the current billing period",
        name: "Erased_Now",
        created: 0,
        deleted: 0,
        rules: 1,
    },
    Row {
        case: "created and deleted in the previous billing period",
        name: "Erased@Prev",
        created: -1,
        deleted: -1,
        rules: 1,
    },
    Row {
        case: "one period of life, associating no rule",
        name: "Erased+One",
        created: -1,
        deleted: 0,
        rules: 0,
    },
    Row {
        case: "two periods of life, associating two rules",
        name: "Erased.Two",
        created: -3,
        deleted: -1,
        rules: 2,
    },
    Row {
        case: "thirteen periods of life, ending in the current billing period",
        name: "Erased-Year",
        created: -13,
        deleted: 0,
        rules: 1,
    },
    Row {
        case: "thirteen periods of life, ending a year back",
        name: "Erased=Ancient",
        created: -25,
        deleted: -12,
        rules: 2,
    },
];

/// The periods one row reads, as offsets in months from the current billing period: a
/// year before the creation, the period before it, the creation itself, the one after it,
/// the last period before the delete, the period of the delete, the one after it, the
/// current one and a year ahead.
fn read_offsets(row: &Row) -> Vec<i64> {
    vec![
        row.created - 13,
        row.created - 1,
        row.created,
        row.created + 1,
        row.deleted - 1,
        row.deleted,
        row.deleted + 1,
        0,
        12,
    ]
}

#[tokio::test]
async fn a_deleted_plan_is_reported_for_the_periods_it_existed_in_and_for_no_other() {
    let em = Emulator::new();
    let now = current_period();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let created = shift_period(&now, row.created);
        let deleted = shift_period(&now, row.deleted);

        let mut rules: Vec<String> = Vec::new();
        for ordinal in 0..row.rules {
            rules.push(em.create_rule(&format!("ErasedPlanRule{index}x{ordinal}")).await);
        }
        let (status, body) = em
            .post(
                "/create-pricing-plan",
                &json!({
                    "Name": row.name,
                    "Description": CREATED_DESCRIPTION,
                    "PricingRuleArns": rules,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: setup CreatePricingPlan expected 200, got {status} with {body:?}"
        );
        let plan = body["Arn"]
            .as_str()
            .expect("setup CreatePricingPlan: no Arn in the response")
            .to_string();
        // A plan associates a rule from the period the associating call was made in, so
        // the association, the plan and the rule are all backdated together: a closed
        // period reports the plan only if the plan was there, and the `Size` it reports is
        // the associations in force there.
        if rules.is_empty() {
            em.create_plan_in(&plan, &created);
        } else {
            for rule in &rules {
                em.start_association_in(&plan, rule, &created);
            }
        }
        delete_plan(&em, case, &plan).await;
        em.delete_plan_in(&plan, &deleted);

        let mut associated = rules.clone();
        associated.sort();

        for offset in read_offsets(row) {
            let period = shift_period(&now, offset);
            // The plan existed in every period from the one it was created in up to, but
            // not including, the one the delete was made in: the delete takes effect in
            // its own period, and the periods before it are closed bills the plan really
            // priced.
            let existed = offset >= row.created && offset < row.deleted;

            let element = element_in(&em, case, &plan, &period).await;
            assert_eq!(
                element.is_some(),
                existed,
                "case {case}: expected ListPricingPlans for {period} to report {plan}: \
                 {existed}, got {element:?}"
            );
            if let Some(element) = &element {
                assert_eq!(
                    element["Name"].as_str(),
                    Some(row.name),
                    "case {case}: expected the name the plan carried in {period}, got \
                     {element:?}"
                );
                assert_eq!(
                    element["Description"].as_str(),
                    Some(CREATED_DESCRIPTION),
                    "case {case}: expected the description the plan carried in {period}, got \
                     {element:?}"
                );
                assert_eq!(
                    element["Size"].as_i64(),
                    Some(i64::try_from(row.rules).expect("a small rule count fits in an i64")),
                    "case {case}: expected {period} to count the rules the plan associated \
                     then, got {element:?}"
                );
            }

            // The read that addresses the ONE plan by ARN resolves it in the period being
            // read, so it agrees with the listing of that period: 200 with the rules the
            // plan associated then while the period held the plan, and the modelled 404
            // otherwise.
            let (status, reported) = rules_of_plan(&em, &plan, &period).await;
            let expected_status = if existed { 200 } else { 404 };
            assert_eq!(
                status, expected_status,
                "case {case}: expected ListPricingRulesAssociatedToPricingPlan for {period} to \
                 answer {expected_status}, got {status} with {reported:?}"
            );
            if existed {
                assert_eq!(
                    reported, associated,
                    "case {case}: expected {period} to report the rules the plan associated \
                     then, got {reported:?}"
                );
            } else {
                let (_, body) = em.rules_for_plan_response(&plan, Some(&period)).await;
                assert_eq!(
                    error_code(&body),
                    "ResourceNotFoundException",
                    "case {case}: expected ResourceNotFoundException for {period}, got {body:?}"
                );
            }

            // The inverse index reports the plan for exactly the same periods: a rule the
            // plan associated names it back while that period held the plan.
            for rule in &rules {
                let (status, plans) = em.plans_for_rule_answer(rule, Some(&period)).await;
                // The rule itself is still stored, and it was backdated to the plan's own
                // creation period, so it is there to be read from that period on.
                if offset < row.created {
                    assert_eq!(
                        status, 404,
                        "case {case}: {period} precedes the rule {rule}, so its read must answer \
                         404, got {status} with {plans:?}"
                    );
                    continue;
                }
                assert_eq!(
                    status, 200,
                    "case {case}: ListPricingPlansAssociatedWithPricingRule for {period} \
                     expected 200, got {status} with {plans:?}"
                );
                assert_eq!(
                    plans.contains(&plan),
                    existed,
                    "case {case}: expected {period} to report {plan} for {rule}: {existed}, got \
                     {plans:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_generation_a_period_reports_for_a_deleted_plan_is_the_one_in_force_then() {
    let em = Emulator::new();
    let now = current_period();
    let case = "created a year back, changed in between, deleted now";

    // The plan is created a year before the current period, its second generation takes
    // effect six periods later, and the delete is made now — so the periods it existed in
    // split between the two generations, six periods each.
    let created = shift_period(&now, -12);
    let changed = shift_period(&now, -6);
    let plan = em.create_plan("GenerationFirst", &[]).await;
    em.create_plan_in(&plan, &created);
    let (status, body) = em
        .put(
            UPDATE_PLAN_PATH,
            &json!({
                "Arn": plan,
                "Name": "GenerationSecond",
                "Description": "the generation in force from the change on",
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case}: setup UpdatePricingPlan expected 200, got {status} with {body:?}"
    );
    em.restate_plan_generation_in(&plan, &changed);
    delete_plan(&em, case, &plan).await;

    // Per period: the generation the plan reports there, or `None` from the delete on.
    let expected: [(i64, ReportedGeneration); 7] = [
        (-13, None),
        (-12, Some(("GenerationFirst", None))),
        (-7, Some(("GenerationFirst", None))),
        (
            -6,
            Some((
                "GenerationSecond",
                Some("the generation in force from the change on"),
            )),
        ),
        (
            -1,
            Some((
                "GenerationSecond",
                Some("the generation in force from the change on"),
            )),
        ),
        (0, None),
        (1, None),
    ];
    for (offset, generation) in expected {
        let period = shift_period(&now, offset);
        let element = element_in(&em, case, &plan, &period).await;
        match generation {
            None => assert!(
                element.is_none(),
                "case {case}: {period} is outside the periods the plan existed in, so it must \
                 report no such plan, got {element:?}"
            ),
            Some((name, description)) => {
                let element = element.unwrap_or_else(|| {
                    panic!("case {case}: expected {period} to report the plan {plan}")
                });
                assert_eq!(
                    element["Name"].as_str(),
                    Some(name),
                    "case {case}: expected the name of the generation in force in {period}, got \
                     {element:?}"
                );
                assert_eq!(
                    element["Description"].as_str(),
                    description,
                    "case {case}: expected the description of the generation in force in \
                     {period}, got {element:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_period_lists_the_plans_it_held_live_and_deleted_in_one_sequence() {
    let em = Emulator::new();
    let now = current_period();
    let read_period = shift_period(&now, -6);
    let case = "three plans created together, the second and third deleted since";

    // Three plans created in the same earlier period, of which the SECOND is deleted in a
    // period after that one (so the period read still reports it) and the THIRD in the
    // very period the read asks about (so that period reports it no more).
    let mut plans: Vec<String> = Vec::new();
    for index in 0..3usize {
        let plan = em.create_plan(&format!("Sequenced{index}"), &[]).await;
        em.create_plan_in(&plan, &read_period);
        plans.push(plan);
    }
    delete_plan(&em, case, &plans[1]).await;
    em.delete_plan_in(&plans[1], &shift_period(&now, -3));
    delete_plan(&em, case, &plans[2]).await;
    em.delete_plan_in(&plans[2], &read_period);

    let (status, body) = em
        .post(LIST_PLANS_PATH, &json!({"BillingPeriod": read_period}))
        .await;
    assert_eq!(
        status, 200,
        "case {case}: ListPricingPlans expected 200, got {status} with {body:?}"
    );
    let reported: Vec<String> = body["PricingPlans"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|element| element["Arn"].as_str().unwrap_or_default().to_string())
        .collect();
    // An ARN carries the monotonic id this service mints, so the one sequence a period
    // lists its plans in is creation order whether or not a plan is still stored.
    assert_eq!(
        reported,
        vec![plans[0].clone(), plans[1].clone()],
        "case {case}: expected {read_period} to list the live plan and the plan deleted later, \
         in creation order, got {reported:?}"
    );
}
