// SPDX-License-Identifier: CC0-1.0

//! The reach of `DeletePricingRule`'s "must not be associated with a pricing plan"
//! precondition over the plans a delete has since REMOVED, end to end over the service's
//! real `restJson1` wire through [`MultiServiceRouter::dispatch`] — the same path the
//! production router serves.
//!
//! RULE: a delete that is refused while the resource is still associated decides that
//! precondition over every association a period-scoped read of this store can still
//! report, whether or not the resource holding it is still stored — a delete keeps the
//! removed record for the periods before it, so those closed bills go on reporting the
//! associations the record really held there, and an association reported for any period
//! holds the resource it names back. So `DeletePricingRule` is refused while a pricing plan
//! the store still holds OR a plan a delete has since removed reports an association to the
//! rule in one of the periods it is still reported for, and is served once no period
//! reports such an association.
//!
//! The invariant it serves is that the readers of one association cannot disagree: a rule
//! ARN `ListPricingRulesAssociatedToPricingPlan` reports for a billing period, and the
//! plans the inverse index `ListPricingPlansAssociatedWithPricingRule` names for a rule in
//! that period, resolve to resources the store still reports for that period — never an ARN
//! that resolves to nothing.
//!
//! `tests/all/association_delete_gate_spans_billing_periods.rs` owns this rule for a plan
//! that is still STORED, and `tests/all/deleted_billing_group_holds_pricing_plan_back.rs`
//! owns it for the sibling resource (a deleted billing group holding a pricing plan back);
//! this suite owns the associations of a plan a delete has removed, which
//! `tests/all/deleted_pricing_plan_period_reads.rs` shows the reads go on reporting for the
//! periods before that delete.
//!
//! Rows differ along what the rule generalises over: how many billing periods the deleted
//! plan's reported life spanned (none at all — created and deleted in one period — one,
//! two, three and thirteen, which crosses a year), where that life falls relative to the
//! current period (ending in it, ending a year back), where the association sits relative
//! to that life (starting with the plan, starting inside it, starting in the very period of
//! the delete, starting after it, and ended again since), whether a plan the store still
//! holds associates the rule too, and which spelling the modelled `PricingRuleArn` pattern
//! admits the delete addresses the rule by.
//!
//! The wire can neither write nor delete in a PAST billing period — a call happens now — so
//! a row writes through the real wire and then backdates the stored instants, through the
//! harness `tests/all/pricing_rule_association_periods.rs` owns.

use serde_json::json;

use crate::association_delete_gate_spans_billing_periods::error_code;
use crate::pricing_rule_association_periods::{
    periods_spanning_a_life, shift_period, Emulator, DELETE_PLAN_PATH, DELETE_RULE_PATH,
    DISASSOCIATE_PATH,
};

/// How a row spells the rule its delete addresses: both spellings the modelled
/// `PricingRuleArn` pattern
/// `^(arn:aws(-cn)?:billingconductor::[0-9]{12}:pricingrule/)?[a-zA-Z0-9]{10}$` admits name
/// the same record.
type Spelling = fn(&str) -> String;

/// The full ARN, unchanged.
fn as_full_arn(arn: &str) -> String {
    arn.to_string()
}

/// The bare resource id of a full ARN — the other spelling the modelled pattern admits.
fn bare_id(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .expect("a full ARN ends in its resource id")
        .to_string()
}

/// The billing period the service calls current, read from the same clock it answers from
/// so an expectation holds whatever month the suite runs in.
fn current_period() -> String {
    service_com_amazonaws_billingconductor_awsbillingconductor::state::current_billing_period()
}

/// One row of the table: a world in which ONE plan that associated the rule under test has
/// since been deleted.
struct Case {
    label: &'static str,
    /// How many billing periods back from the current one the plan was CREATED in.
    created_back: i64,
    /// How many periods back the plan's association with the rule STARTED in.
    association_back: i64,
    /// How many periods back the DELETE of the plan was made in.
    deleted_back: i64,
    /// Does a `DisassociatePricingRules` call end the association — in the current period,
    /// the only period the wire can end one in — before the plan is deleted?
    disassociated: bool,
    /// Does a plan the store still HOLDS associate the rule as well?
    stored_holder: bool,
    /// How the delete under test spells the rule's ARN.
    spelling: Spelling,
    /// Does any billing period report the DELETED plan's association to the rule? Stated
    /// per row rather than derived, so the table says what the rule requires; every row
    /// also checks it against what the period-scoped readers report. Together with
    /// [`Case::stored_holder`] it is what decides whether the delete is refused.
    deleted_plan_reports: bool,
}

impl Case {
    /// Is the delete of the rule refused in this world? While ANY holder a period-scoped
    /// read can still report associates the rule — a plan the store holds, or a deleted
    /// plan a period still reports the association of.
    fn refused(&self) -> bool {
        self.deleted_plan_reports || self.stored_holder
    }
}

/// The plan ARNs `ListPricingPlansAssociatedWithPricingRule` reports for `rule` in `period`
/// — the inverse index, which reports a plan for exactly the periods the plan's own listing
/// reports it for — or `None` when that period reports no such rule at all (the modelled
/// 404 for the resource the read REFERENCES).
///
/// Asserted from the raw answer rather than through the harness's own expectation, because
/// a period before the rule existed is the one period this read refuses and a DELETED plan
/// is still among the plans it names.
async fn plans_for_rule_in(
    em: &Emulator,
    label: &str,
    rule: &str,
    period: &str,
) -> Option<Vec<String>> {
    let (status, plans) = em.plans_for_rule_answer(rule, Some(period)).await;
    match status {
        200 => Some(plans),
        404 => None,
        other => panic!(
            "case {label:?}: ListPricingPlansAssociatedWithPricingRule for {period} expected \
             200 or 404, got {other} with {plans:?}"
        ),
    }
}

/// The rule ARNs `ListPricingRulesAssociatedToPricingPlan` reports for `plan` in `period`,
/// or `None` when that period reports no such plan — the plan-side reader of the same
/// associations.
async fn rules_for_plan_in(
    em: &Emulator,
    label: &str,
    plan: &str,
    period: &str,
) -> Option<Vec<String>> {
    let (status, body) = em.rules_for_plan_response(plan, Some(period)).await;
    match status {
        200 => Some(
            body["PricingRuleArns"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|arn| arn.as_str().unwrap_or_default().to_string())
                .collect(),
        ),
        404 => None,
        other => panic!(
            "case {label:?}: ListPricingRulesAssociatedToPricingPlan for {period} expected 200 \
             or 404, got {other} with {body:?}"
        ),
    }
}

/// The INVARIANT the gate exists for: over each of `periods`, every rule ARN the plan-side
/// reader reports names a rule `ListPricingRules` still reports for that period, and the two
/// readers of one association — the inverse index and the count
/// `PricingRuleListElement.AssociatedPricingPlanCount` — agree with each other.
async fn assert_readers_of_the_deleted_plan_agree(
    em: &Emulator,
    label: &str,
    plan: &str,
    periods: &[String],
) {
    for period in periods {
        for reported in rules_for_plan_in(em, label, plan, period)
            .await
            .unwrap_or_default()
        {
            assert!(
                em.rule_is_reported(label, &reported, Some(period)).await,
                "case {label:?}: the plan {plan} reports the rule {reported} for {period}, but \
                 ListPricingRules does not report that rule then"
            );
            let named = plans_for_rule_in(em, label, &reported, period).await;
            assert!(
                named
                    .as_ref()
                    .is_some_and(|plans| plans.iter().any(|arn| arn == plan)),
                "case {label:?}: the plan {plan} reports the rule {reported} for {period}, but \
                 the rule-side reader answered {named:?}"
            );
            let count = em.rule_plan_count(label, &reported, Some(period)).await;
            let expected = i64::try_from(named.unwrap_or_default().len())
                .expect("a small plan count fits in an i64");
            assert_eq!(
                count, expected,
                "case {label:?}: in {period} AssociatedPricingPlanCount reports {count} for \
                 {reported} while the inverse index names {expected} plan(s)"
            );
        }
    }
}

#[tokio::test]
async fn a_rule_a_deleted_pricing_plan_still_associates_cannot_be_deleted() {
    let em = Emulator::new();
    let now = current_period();

    let cases = [
        Case {
            label: "created one period back, deleted in the current one",
            created_back: 1,
            association_back: 1,
            deleted_back: 0,
            disassociated: false,
            stored_holder: false,
            spelling: as_full_arn,
            deleted_plan_reports: true,
        },
        Case {
            label: "created one period back, deleted in the current one, by bare id",
            created_back: 1,
            association_back: 1,
            deleted_back: 0,
            disassociated: false,
            stored_holder: false,
            spelling: bare_id,
            deleted_plan_reports: true,
        },
        Case {
            label: "a reported life of thirteen periods, crossing a year",
            created_back: 13,
            association_back: 13,
            deleted_back: 0,
            disassociated: false,
            stored_holder: false,
            spelling: as_full_arn,
            deleted_plan_reports: true,
        },
        Case {
            label: "a reported life of three periods that ended a year back",
            created_back: 15,
            association_back: 15,
            deleted_back: 12,
            disassociated: false,
            stored_holder: false,
            spelling: bare_id,
            deleted_plan_reports: true,
        },
        Case {
            label: "created and deleted in the current period, so no period reports it",
            created_back: 0,
            association_back: 0,
            deleted_back: 0,
            disassociated: false,
            stored_holder: false,
            spelling: as_full_arn,
            deleted_plan_reports: false,
        },
        Case {
            label: "created and deleted in one period a year back",
            created_back: 12,
            association_back: 12,
            deleted_back: 12,
            disassociated: false,
            stored_holder: false,
            spelling: bare_id,
            deleted_plan_reports: false,
        },
        Case {
            label: "the association started inside the reported life",
            created_back: 3,
            association_back: 2,
            deleted_back: 1,
            disassociated: false,
            stored_holder: false,
            spelling: as_full_arn,
            deleted_plan_reports: true,
        },
        Case {
            label: "the association started in the delete's own period, which no period reports",
            created_back: 3,
            association_back: 1,
            deleted_back: 1,
            disassociated: false,
            stored_holder: false,
            spelling: bare_id,
            deleted_plan_reports: false,
        },
        Case {
            label: "the association started after the delete, so no reported period holds it",
            created_back: 3,
            association_back: 0,
            deleted_back: 1,
            disassociated: false,
            stored_holder: false,
            spelling: as_full_arn,
            deleted_plan_reports: false,
        },
        Case {
            label: "an association ended since, in force over the reported periods",
            created_back: 3,
            association_back: 3,
            deleted_back: 1,
            disassociated: true,
            stored_holder: false,
            spelling: as_full_arn,
            deleted_plan_reports: true,
        },
        Case {
            label: "an association ended in the period it started, in force in none",
            created_back: 2,
            association_back: 0,
            deleted_back: 0,
            disassociated: true,
            stored_holder: false,
            spelling: bare_id,
            deleted_plan_reports: false,
        },
        Case {
            label: "a deleted plan and a stored plan both associate it",
            created_back: 1,
            association_back: 1,
            deleted_back: 0,
            disassociated: false,
            stored_holder: true,
            spelling: as_full_arn,
            deleted_plan_reports: true,
        },
        Case {
            label: "only the stored plan associates it, the deleted one reports it nowhere",
            created_back: 3,
            association_back: 1,
            deleted_back: 1,
            disassociated: false,
            stored_holder: true,
            spelling: bare_id,
            deleted_plan_reports: false,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let label = case.label;
        let created = shift_period(&now, -case.created_back);
        let association = shift_period(&now, -case.association_back);
        let deleted = shift_period(&now, -case.deleted_back);

        let rule = em.create_rule(&format!("DeletedPlanGateRule{index}")).await;
        let plan = em
            .create_plan(
                &format!("DeletedPlanGatePlan{index}"),
                std::slice::from_ref(&rule),
            )
            .await;
        // A plan and the association it holds are both created NOW by the wire, so the
        // world a row describes is set up by backdating the stored instants: the plan's
        // creation first, then the association's start period (which also moves the rule's
        // creation back, since a rule has to exist in the period its association is in
        // force in).
        em.create_plan_in(&plan, &created);
        if case.association_back != 0 {
            em.start_association_in(&plan, &rule, &association);
        }
        if case.disassociated {
            let (status, body) = em
                .put(
                    DISASSOCIATE_PATH,
                    &json!({"Arn": plan, "PricingRuleArns": [rule]}),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {label:?}: setup DisassociatePricingRules expected 200, got {status} with \
                 {body:?}"
            );
        }
        let (status, body) = em.post(DELETE_PLAN_PATH, &json!({"Arn": plan})).await;
        assert_eq!(
            status, 200,
            "case {label:?}: setup DeletePricingPlan expected 200, got {status} with {body:?}"
        );
        em.delete_plan_in(&plan, &deleted);

        // The plan the store still holds, when the row has one: a holder the gate found
        // before a deleted plan's associations were counted too, here to show that the two
        // kinds of holder are counted together.
        let mut holders = vec![plan.clone()];
        if case.stored_holder {
            let stored = em
                .create_plan(
                    &format!("DeletedPlanGateStored{index}"),
                    std::slice::from_ref(&rule),
                )
                .await;
            holders.push(stored);
        }

        // From one period before the plan was created through the period after the current
        // one, so the probe spans the whole life the reads report the plan for.
        let probes = periods_spanning_a_life(&now, case.created_back);
        // What the period-scoped readers say about the association BEFORE the delete of the
        // rule is what the gate has to decide from: the periods whose inverse index names
        // the deleted plan for this rule.
        let mut reporting: Vec<String> = Vec::new();
        for period in &probes {
            if plans_for_rule_in(&em, label, &rule, period)
                .await
                .is_some_and(|plans| plans.iter().any(|arn| arn == &plan))
            {
                reporting.push(period.clone());
            }
        }
        assert_eq!(
            !reporting.is_empty(),
            case.deleted_plan_reports,
            "case {label:?}: expected the periods reporting the deleted plan {plan} for the rule \
             {rule} to be {}, got {reporting:?}",
            if case.deleted_plan_reports { "some" } else { "none" }
        );

        let addressed = (case.spelling)(&rule);
        let (status, body) = em.post(DELETE_RULE_PATH, &json!({"Arn": addressed})).await;

        if !case.refused() {
            assert_eq!(
                status, 200,
                "case {label:?}: expected the delete of a rule no period reports an association \
                 to be served, got {status} with {body:?}"
            );
            assert!(
                !em.rule_is_reported(label, &rule, None).await,
                "case {label:?}: the deleted rule {rule} is still reported for the current period"
            );
            assert_readers_of_the_deleted_plan_agree(&em, label, &plan, &probes).await;
            continue;
        }

        assert_eq!(
            status, 409,
            "case {label:?}: expected HTTP 409 deleting {addressed}, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {label:?}: expected ConflictException, got {body:?}"
        );
        assert_eq!(
            body["Reason"].as_str(),
            Some("PRICING_RULE_ATTACHED_TO_PRICING_PLAN_DELETE_CONFLICT"),
            "case {label:?}: expected the reason the model enumerates for this conflict, got \
             {body:?}"
        );
        assert_eq!(
            body["ResourceId"].as_str(),
            Some(rule.as_str()),
            "case {label:?}: expected the conflict to name the rule in use, got {body:?}"
        );
        assert_eq!(
            body["ResourceType"].as_str(),
            Some("pricingrule"),
            "case {label:?}: expected the conflict to name the resource type, got {body:?}"
        );
        let message = body["Message"].as_str().unwrap_or_default();
        assert!(
            holders.iter().any(|holder| message.contains(holder)),
            "case {label:?}: expected the conflict to name a pricing plan that associates the \
             rule ({holders:?}), got {message:?}"
        );

        // The refusal wrote nothing, and it is what keeps the readers of the association
        // agreeing: the periods that reported the association still do, and the rule ARN
        // they report still resolves.
        assert!(
            em.rule_is_reported(label, &rule, None).await,
            "case {label:?}: a refused delete must leave the rule {rule} reported"
        );
        for period in &reporting {
            let named = plans_for_rule_in(&em, label, &rule, period).await;
            assert!(
                named
                    .as_ref()
                    .is_some_and(|plans| plans.iter().any(|arn| arn == &plan)),
                "case {label:?}: a refused delete must leave {period} reporting the deleted plan \
                 {plan} for the rule, got {named:?}"
            );
        }
        assert_readers_of_the_deleted_plan_agree(&em, label, &plan, &probes).await;
    }
}
