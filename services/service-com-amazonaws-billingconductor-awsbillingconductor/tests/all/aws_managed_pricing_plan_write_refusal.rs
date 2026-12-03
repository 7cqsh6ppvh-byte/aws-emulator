// SPDX-License-Identifier: CC0-1.0

//! The ONE refusal every write to a pricing plan Amazon Web Services owns earns,
//! driven end to end through each operation that writes to a pricing plan:
//! `AssociatePricingRules`, `DisassociatePricingRules`, `UpdatePricingPlan` and
//! `DeletePricingPlan`.
//!
//! RULE: the modelled `PricingPlanArn` pattern admits the plans Amazon Web Services
//! owns beside an account's own, and this service reports them as existing, so a write
//! addressed to one of them is refused with the modelled 400 `ValidationException`,
//! `Reason` `MISMATCHED_PRICINGPLAN_ARN` and `Fields` naming the `Arn` member that
//! carried the plan — whichever of those operations carried the write, and whichever
//! spelling the pattern allows named the plan; a plan the account does hold is served
//! by each of them.
//!
//! Every one of the four decides it through the crate's single shared refusal
//! constructor, so the reason, the member and the message cannot drift between them —
//! which the rows below pin: they differ along which AWS-managed plan is addressed, the
//! spelling it is addressed by, and the operation asked.

use crate::pricing_rule_association_periods::Emulator;
use serde_json::{json, Value};

/// The pricing plan ids Amazon Web Services owns, as the modelled `PricingPlanArn`
/// pattern enumerates them beside a customer-minted id
/// (`^(arn:aws(-cn)?:billingconductor::(aws|[0-9]{12}):pricingplan/)?(BasicPricingPlan|Passthrough|[a-zA-Z0-9]{10})$`,
/// `smithy_query(query="shape",shape="PricingPlanArn")`).
const AWS_MANAGED_PLAN_IDS: [&str; 2] = ["BasicPricingPlan", "Passthrough"];

/// The modelled reason for a plan ARN an operation may not act on
/// (`smithy_query(query="shape",shape="ValidationExceptionReason")`).
const MISMATCHED: &str = "MISMATCHED_PRICINGPLAN_ARN";

/// The ARN of an AWS-managed plan: the account segment is the literal `aws` the
/// modelled pattern allows beside a 12-digit account, because those plans belong to no
/// account.
fn managed_plan_arn(id: &str) -> String {
    format!("arn:aws:billingconductor::aws:pricingplan/{id}")
}

/// One operation's answer to a write addressed at `plan`: the operation's name, the
/// status, the body, and the trailing clause of the refusal message naming what cannot
/// be done to a managed plan through it.
type Answer = (&'static str, u16, Value, &'static str);

/// Ask every operation that writes to a pricing plan to write to `plan`, each with an
/// otherwise serviceable request: `rule` exists and `plan` is the only thing that can
/// make the request fail.
///
/// `DeletePricingPlan` is asked LAST, so on a plan that is served the earlier writes
/// still address a plan that is there.
async fn writes(em: &Emulator, plan: &str, rule: &str, rename: &str) -> Vec<Answer> {
    let rules = json!([rule]);
    let mut answers = Vec::new();

    let (status, body) = em
        .put(
            "/associate-pricing-rules",
            &json!({"Arn": plan, "PricingRuleArns": rules}),
        )
        .await;
    answers.push((
        "AssociatePricingRules",
        status,
        body,
        "its pricing rules cannot be changed",
    ));

    let (status, body) = em
        .put(
            "/disassociate-pricing-rules",
            &json!({"Arn": plan, "PricingRuleArns": rules}),
        )
        .await;
    answers.push((
        "DisassociatePricingRules",
        status,
        body,
        "its pricing rules cannot be changed",
    ));

    let (status, body) = em
        .put("/update-pricing-plan", &json!({"Arn": plan, "Name": rename}))
        .await;
    answers.push(("UpdatePricingPlan", status, body, "cannot be updated"));

    let (status, body) = em.post("/delete-pricing-plan", &json!({"Arn": plan})).await;
    answers.push(("DeletePricingPlan", status, body, "cannot be deleted"));

    answers
}

/// The wire error code of a failure response (`__type`), without any namespace.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The member `Fields` names as being at fault.
fn field_at_fault(body: &Value) -> Option<&str> {
    body.get("Fields")
        .and_then(Value::as_array)
        .and_then(|fields| fields.first())
        .and_then(|field| field.get("Name"))
        .and_then(Value::as_str)
}

#[tokio::test]
async fn every_write_to_an_aws_managed_plan_earns_the_one_shared_refusal() {
    let em = Emulator::new();
    let rule = em.create_rule("Managed-Plan-Write-Rule").await;

    // The rows differ along which AWS-managed plan is addressed and the spelling it is
    // addressed by: the bare id the pattern allows, and the full ARN with the `aws`
    // account segment. Both name the same plan, so both earn the same refusal.
    for id in AWS_MANAGED_PLAN_IDS {
        for (spelling, addressed) in [
            ("the bare id", id.to_string()),
            ("the full ARN", managed_plan_arn(id)),
        ] {
            let expected_arn = managed_plan_arn(id);
            for (operation, status, body, clause) in
                writes(&em, &addressed, &rule, "Managed-Plan-Renamed").await
            {
                let case = format!("{id} addressed by {spelling} at {operation}");
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "ValidationException",
                    "case {case:?}: expected the modelled ValidationException, got {body}"
                );
                assert_eq!(
                    body.get("Reason").and_then(Value::as_str),
                    Some(MISMATCHED),
                    "case {case:?}: expected the modelled Reason, got {body}"
                );
                assert_eq!(
                    field_at_fault(&body),
                    Some("Arn"),
                    "case {case:?}: expected Fields to name the member at fault, got {body}"
                );
                // One constructor builds this sentence for all four, from the plan's
                // full ARN and the clause the operation hands it — so the spelling the
                // request used never shows through.
                let expected_message = format!(
                    "the pricing plan {expected_arn} is managed by Amazon Web Services \
                     and {clause}"
                );
                assert_eq!(
                    body.get("Message").and_then(Value::as_str),
                    Some(expected_message.as_str()),
                    "case {case:?}: expected the shared refusal sentence \
                     {expected_message:?}, got {body}"
                );
                // The refusal is the WHOLE answer: a managed plan is reported as
                // existing, so nothing of it is reported changed either.
                assert!(
                    body.get("Arn").is_none(),
                    "case {case:?}: a refused write reports no plan, got {body}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_shared_guard_lets_a_plan_the_account_holds_through_every_write() {
    let em = Emulator::new();

    // The rows differ along the spelling the account's OWN plan is addressed by — the
    // two spellings that earn the refusal above for a managed plan — so the guard is
    // shown to turn on which plan is addressed, not on how it was spelled.
    for (tag, spelling, as_bare_id) in [
        ("bare", "the bare id", true),
        ("full", "the full ARN", false),
    ] {
        // A plan associating no rule yet, so the rule the writes name can be
        // associated and then disassociated through the very operations under test.
        let plan_arn = em.create_plan(&format!("Held-Plan-{tag}"), &[]).await;
        let rule = em.create_rule(&format!("Held-Plan-Rule-{tag}")).await;
        let addressed = if as_bare_id {
            plan_arn
                .rsplit('/')
                .next()
                .expect("a full plan ARN ends in its id")
                .to_string()
        } else {
            plan_arn.clone()
        };

        for (operation, status, body, _) in
            writes(&em, &addressed, &rule, &format!("Held-Renamed-{tag}")).await
        {
            let case = format!("the account's own plan addressed by {spelling} at {operation}");
            assert_eq!(
                status, 200,
                "case {case:?}: a plan the account holds is served, got {status} with {body}"
            );
            assert_eq!(
                body.get("Arn").and_then(Value::as_str),
                Some(plan_arn.as_str()),
                "case {case:?}: expected the served answer to name the plan, got {body}"
            );
        }
    }
}
