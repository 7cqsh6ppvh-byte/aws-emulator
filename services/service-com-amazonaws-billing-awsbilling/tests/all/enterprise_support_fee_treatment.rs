// SPDX-License-Identifier: CC0-1.0

//! The Enterprise Support contract's Reserved Instance and Savings Plans
//! treatment methods, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about one RULE: a fee class of an account-month's
//! bill counts towards Support-eligible spend only when the contract's
//! treatment method for that class includes it, and the `None` method excludes
//! it, so the method decides every Support-eligible fee total reported, the
//! charge priced from their sum, the percentage that charge works out to and
//! each account's allocated share of it.
//!
//! Source: the model's `supportReservedInstanceTreatmentMethod` member doc,
//! which lists the five valid values — "None (RI fees excluded from
//! Support-eligible spend), Upfront (full upfront RI fees included in month of
//! purchase), Amortized (...), AmortizedCustom (...), AmortizedAll (...)" — and
//! its twin `supportSavingsPlansTreatmentMethod`, which reads the same for
//! Savings Plan fees. The crate enumerates them as
//! `SUPPORT_TREATMENT_METHODS`, and the tables below run over that whole
//! catalog, pairing each Reserved Instance method with each Savings Plans one,
//! so no method is covered only by the example the methods were introduced
//! with.
//!
//! The emulator runs no billing pipeline, so nothing accrues spend and the
//! store is empty on a fresh emulator: like the other Support suites, the
//! tables below put the records and the contract in state directly (the same
//! shared engine the router hands every handler) and then assert what the API
//! reports for them.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    amount_minor, caller_account_id, EnterpriseSupportPricingPlan, EnterpriseSupportPricingTier,
    SupportEligibleSpend, SupportServiceSpend, SPEND_ITEM_TYPE_USAGE, SUPPORT_PLAN_ENTERPRISE,
    SUPPORT_TREATMENT_METHODS, SUPPORT_TREATMENT_NONE, SUPPORT_TREATMENT_UPFRONT,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// A second 12-digit account, added to the consolidated billing family so the
/// payer account's Support profile covers its bill too — the profile's fee
/// totals are sums over more than one bill.
const MEMBER_ACCOUNT_ID: &str = "123456789012";

/// A billing month far enough in the past that the clock cannot move it.
const PAST_MONTH: &str = "2024-03";

/// One minor unit of currency (a cent), the scale the stored amounts use.
const CENTS: i64 = 100;

/// The profile's spend for [`PAST_MONTH`], in whole currency units: the payer's
/// bill and the member account's bill, each with a different mix of the three
/// kinds of spend, so excluding a fee class moves the profile total AND the
/// payer's share of it.
const PAYER_USAGE: i64 = 60_000;
const PAYER_RESERVED_INSTANCE: i64 = 30_000;
const PAYER_SAVINGS_PLAN: i64 = 10_000;
const MEMBER_USAGE: i64 = 40_000;
const MEMBER_RESERVED_INSTANCE: i64 = 50_000;
const MEMBER_SAVINGS_PLAN: i64 = 10_000;

/// The flat rate the negotiated plan installed below charges, in basis points
/// (10%), so each case's expected charge is one multiplication of the spend the
/// treatment methods leave eligible rather than a second copy of the tiered
/// schedule.
const FLAT_RATE_BASIS_POINTS: i64 = 1_000;

/// One router over ONE shared engine — what `core/router` builds in production,
/// so every call in a test observes the same state.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Send one awsJson1_0 call and return its HTTP status and decoded body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AWSBilling.{operation}"))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/billing/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

/// Ask for one billing month's Enterprise Support charge summary.
async fn summary(router: &MultiServiceRouter, billing_month: &str) -> (u16, Value) {
    call(
        router,
        "GetEnterpriseSupportChargeSummary",
        &json!({ "billingMonth": billing_month }),
    )
    .await
}

/// Ask for one billing month's Enterprise Support contract details.
async fn details(router: &MultiServiceRouter, billing_month: &str) -> (u16, Value) {
    call(
        router,
        "GetEnterpriseSupportContractDetails",
        &json!({ "billingMonth": billing_month }),
    )
    .await
}

/// Ask for one billing month's linked-account charge breakdown.
async fn linked_account_charges(
    router: &MultiServiceRouter,
    billing_month: &str,
) -> (u16, Value) {
    call(
        router,
        "ListEnterpriseSupportLinkedAccountCharges",
        &json!({ "billingMonth": billing_month }),
    )
    .await
}

/// The `linkedAccount` entry reported for `account_id`.
fn entry_for(body: &Value, account_id: &str) -> Value {
    body["linkedAccount"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|entry| entry["accountId"].as_str() == Some(account_id))
        .unwrap_or(Value::Null)
}

/// A whole number of currency units, in the minor units the store holds.
fn units(whole: i64) -> i64 {
    whole * CENTS
}

/// A whole number of currency units as the decimal string the modeled money
/// members carry.
fn money(whole_units: i64) -> String {
    format!("{whole_units}.00")
}

/// One account-month of Support-eligible spend to persist.
struct Seed {
    account_id: &'static str,
    usage: i64,
    reserved_instance: i64,
    savings_plan: i64,
}

impl Seed {
    fn record(&self) -> SupportEligibleSpend {
        SupportEligibleSpend {
            account_id: self.account_id.to_string(),
            billing_month: PAST_MONTH.to_string(),
            support_plan_name: SUPPORT_PLAN_ENTERPRISE.to_string(),
            currency_code: "USD".to_string(),
            by_service: vec![SupportServiceSpend {
                contributing_service: "AmazonEC2".to_string(),
                item_type: SPEND_ITEM_TYPE_USAGE.to_string(),
                description: None,
                charge_amount_minor: units(self.usage),
            }],
            discount: None,
            reserved_instance_spend_minor: units(self.reserved_instance),
            savings_plan_spend_minor: units(self.savings_plan),
            is_estimated_bill: false,
        }
    }
}

/// The profile's two bills for [`PAST_MONTH`].
fn seeds() -> [Seed; 2] {
    [
        Seed {
            account_id: caller_account_id(),
            usage: PAYER_USAGE,
            reserved_instance: PAYER_RESERVED_INSTANCE,
            savings_plan: PAYER_SAVINGS_PLAN,
        },
        Seed {
            account_id: MEMBER_ACCOUNT_ID,
            usage: MEMBER_USAGE,
            reserved_instance: MEMBER_RESERVED_INSTANCE,
            savings_plan: MEMBER_SAVINGS_PLAN,
        },
    ]
}

/// A negotiated pricing plan charging [`FLAT_RATE_BASIS_POINTS`] of the whole
/// Support-eligible spend, with no monthly minimum and no plan discount — in
/// effect from the epoch on, so it prices [`PAST_MONTH`].
fn flat_rate_plan() -> EnterpriseSupportPricingPlan {
    EnterpriseSupportPricingPlan {
        pricing_plan_id: "flat-rate-plan".to_string(),
        name: "Enterprise Support (negotiated)".to_string(),
        description: None,
        start_date: SystemTime::UNIX_EPOCH + Duration::from_secs(0),
        end_date: None,
        plan_discount_basis_points: 0,
        discount_applies_to_minimum_charge: false,
        minimum_charge_minor: 0,
        tiered: true,
        tiers: vec![EnterpriseSupportPricingTier {
            tier_minimum_minor: 0,
            tier_maximum_minor: None,
            base_charge_minor: 0,
            additional_rate_basis_points: FLAT_RATE_BASIS_POINTS,
            aggregate_charges_adjustment_minor: 0,
            incremental: true,
        }],
    }
}

/// Persist the profile's bills, put every account they name in the
/// consolidated billing family, store the contract's two treatment methods and
/// install the flat-rate pricing plan the cases price by.
fn persist(
    engine: &Arc<engine::InMemoryEngine>,
    reserved_instance_method: &str,
    savings_plans_method: &str,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for seed in seeds() {
        state
            .consolidated_billing_family
            .insert(seed.account_id.to_string(), "Linked Account".to_string());
        assert!(
            state.record_support_eligible_spend(seed.record()),
            "case {:?}: the seeded spend must fit in the store",
            seed.account_id
        );
    }
    let contract = &mut state.enterprise_support_contract;
    contract.reserved_instance_treatment_method = reserved_instance_method.to_string();
    contract.savings_plans_treatment_method = savings_plans_method.to_string();
    contract.pricing_plans = vec![flat_rate_plan()];
}

/// What one pair of treatment methods leaves Support-eligible, in whole
/// currency units: the profile's Reserved Instance and Savings Plan fee
/// totals, the profile's whole eligible spend, the payer's own eligible spend,
/// and the fee parts of the payer's and the member's bills.
struct Expected {
    reserved_instance: i64,
    savings_plan: i64,
    total: i64,
    payer_total: i64,
    payer_reserved_instance: i64,
    payer_savings_plan: i64,
    member_reserved_instance: i64,
    member_savings_plan: i64,
}

/// The rule: a fee class counts only when its treatment method is not `None`.
fn expected(reserved_instance_method: &str, savings_plans_method: &str) -> Expected {
    let counted = |included: bool, fee: i64| if included { fee } else { 0 };
    let reserved_instance_included = reserved_instance_method != SUPPORT_TREATMENT_NONE;
    let savings_plans_included = savings_plans_method != SUPPORT_TREATMENT_NONE;
    let payer_reserved_instance =
        counted(reserved_instance_included, PAYER_RESERVED_INSTANCE);
    let payer_savings_plan = counted(savings_plans_included, PAYER_SAVINGS_PLAN);
    let member_reserved_instance =
        counted(reserved_instance_included, MEMBER_RESERVED_INSTANCE);
    let member_savings_plan = counted(savings_plans_included, MEMBER_SAVINGS_PLAN);
    Expected {
        reserved_instance: payer_reserved_instance + member_reserved_instance,
        savings_plan: payer_savings_plan + member_savings_plan,
        total: PAYER_USAGE
            + MEMBER_USAGE
            + payer_reserved_instance
            + member_reserved_instance
            + payer_savings_plan
            + member_savings_plan,
        payer_total: PAYER_USAGE + payer_reserved_instance + payer_savings_plan,
        payer_reserved_instance,
        payer_savings_plan,
        member_reserved_instance,
        member_savings_plan,
    }
}

/// Every pair of a Reserved Instance treatment method and a Savings Plans one
/// the model documents, each named for the case it is.
fn method_pairs() -> Vec<(String, &'static str, &'static str)> {
    let mut pairs = Vec::new();
    for reserved_instance_method in SUPPORT_TREATMENT_METHODS {
        for savings_plans_method in SUPPORT_TREATMENT_METHODS {
            pairs.push((
                format!("RI {reserved_instance_method}, SP {savings_plans_method}"),
                *reserved_instance_method,
                *savings_plans_method,
            ));
        }
    }
    pairs
}

/// The charge summary prices only the fees the contract's treatment methods
/// include: the three Support-eligible spend totals, the charge computed from
/// their sum, the percentage it works out to and the payer's allocated share
/// all follow the two stored methods, and the methods the contract read
/// reports are the ones the summary priced by.
#[tokio::test]
async fn charge_summary_counts_only_the_fees_the_treatment_methods_include() {
    for (case, reserved_instance_method, savings_plans_method) in method_pairs() {
        let (router, engine) = emulator();
        persist(&engine, reserved_instance_method, savings_plans_method);
        let expected = expected(reserved_instance_method, savings_plans_method);

        // The contract read reports the methods the summary must price by, so
        // the two answers are about one stored contract.
        let (status, contract) = details(&router, PAST_MONTH).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the contract read, got {status} {contract}"
        );
        assert_eq!(
            (
                contract["supportReservedInstanceTreatmentMethod"].as_str(),
                contract["supportSavingsPlansTreatmentMethod"].as_str(),
            ),
            (Some(reserved_instance_method), Some(savings_plans_method)),
            "case {case:?}: expected both stored treatment methods reported, got {contract}"
        );

        let (status, body) = summary(&router, PAST_MONTH).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body}"
        );
        // Usage spend is Support-eligible whatever the fee methods are.
        for (member, expected_amount) in [
            (
                "totalSupportEligibleUsageSpend",
                money(PAYER_USAGE + MEMBER_USAGE),
            ),
            (
                "totalSupportEligibleReservedInstanceSpend",
                money(expected.reserved_instance),
            ),
            (
                "totalSupportEligibleSavingsPlanSpend",
                money(expected.savings_plan),
            ),
            ("totalSupportEligibleSpend", money(expected.total)),
            // The flat-rate plan charges 10% of whatever spend is eligible...
            (
                "totalSupportCharge",
                money(expected.total * FLAT_RATE_BASIS_POINTS / 10_000),
            ),
            // ...and the payer is charged that total in the proportion its own
            // eligible spend is of the profile's.
            (
                "supportCharge",
                money(expected.payer_total * FLAT_RATE_BASIS_POINTS / 10_000),
            ),
        ] {
            assert_eq!(
                body[member].as_str(),
                Some(expected_amount.as_str()),
                "case {case:?}: expected {member} {expected_amount}, got {body}"
            );
        }
        // "The percentage applied to the total Support-eligible spend to
        // calculate the total Support charge": the flat rate, on whatever spend
        // the methods leave eligible.
        assert_eq!(
            body["supportChargePercentage"].as_str(),
            Some("0.10"),
            "case {case:?}: expected the flat rate reported as the effective percentage, \
             got {body}"
        );
    }
}

/// The per-account breakdown reads the same rule as the profile total: an
/// account's reported fee spend, its whole Support-eligible spend and the
/// prorated spend computed from it count only the fees the contract's
/// treatment methods include.
#[tokio::test]
async fn linked_account_charges_count_only_the_fees_the_treatment_methods_include() {
    for (case, reserved_instance_method, savings_plans_method) in method_pairs() {
        let (router, engine) = emulator();
        persist(&engine, reserved_instance_method, savings_plans_method);
        let expected = expected(reserved_instance_method, savings_plans_method);

        let (status, body) = linked_account_charges(&router, PAST_MONTH).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body}"
        );

        for (account_id, usage, reserved_instance, savings_plan) in [
            (
                caller_account_id(),
                PAYER_USAGE,
                expected.payer_reserved_instance,
                expected.payer_savings_plan,
            ),
            (
                MEMBER_ACCOUNT_ID,
                MEMBER_USAGE,
                expected.member_reserved_instance,
                expected.member_savings_plan,
            ),
        ] {
            let entry = entry_for(&body, account_id);
            let account_total = usage + reserved_instance + savings_plan;
            for (member, expected_amount) in [
                (
                    "totalSupportEligibleReservedInstanceSpend",
                    money(reserved_instance),
                ),
                (
                    "totalSupportEligibleSavingsPlanSpend",
                    money(savings_plan),
                ),
                ("totalSupportEligibleSpend", money(account_total)),
                // No subscription interval is recorded, so the whole billing
                // period is billable and the prorated spend is the whole of it.
                (
                    "proratedTotalSupportEligibleSpend",
                    money(account_total),
                ),
            ] {
                assert_eq!(
                    entry[member].as_str(),
                    Some(expected_amount.as_str()),
                    "case {case:?}, account {account_id}: expected {member} \
                     {expected_amount}, got {entry}"
                );
            }
        }

        // The breakdown and the profile total are readings of one decision.
        let listed: i64 = body["linkedAccount"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| {
                amount_minor(entry["totalSupportEligibleSpend"].as_str().unwrap_or("0"))
                    .unwrap_or_default()
            })
            .sum();
        let (_, profile) = summary(&router, PAST_MONTH).await;
        assert_eq!(
            Some(listed),
            profile["totalSupportEligibleSpend"].as_str().and_then(amount_minor),
            "case {case:?}: expected the breakdown to sum to the profile's eligible spend \
             {listed}, got {profile}"
        );
    }
}

/// Excluding a fee class does not change what the bill holds: the stored
/// Reserved Instance and Savings Plan spend survives a read under the `None`
/// method, so switching the contract back to a method that includes fees
/// reports them again.
#[tokio::test]
async fn excluding_fees_does_not_change_the_stored_bills() {
    let (router, engine) = emulator();
    persist(&engine, SUPPORT_TREATMENT_NONE, SUPPORT_TREATMENT_NONE);

    let (status, body) = summary(&router, PAST_MONTH).await;
    assert_eq!(
        status, 200,
        "case \"both methods None\": expected HTTP 200, got {status} {body}"
    );
    assert_eq!(
        body["totalSupportEligibleSpend"].as_str(),
        Some(money(PAYER_USAGE + MEMBER_USAGE).as_str()),
        "case \"both methods None\": expected only usage spend eligible, got {body}"
    );

    // The fees are still on the bills the store holds...
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        let stored: i64 = state
            .support_eligible_spend
            .values()
            .map(|spend| spend.reserved_instance_spend_minor + spend.savings_plan_spend_minor)
            .sum();
        assert_eq!(
            stored,
            units(
                PAYER_RESERVED_INSTANCE
                    + PAYER_SAVINGS_PLAN
                    + MEMBER_RESERVED_INSTANCE
                    + MEMBER_SAVINGS_PLAN
            ),
            "case \"both methods None\": expected the stored fee spend untouched, got {stored}"
        );
    }

    // ...so a contract that includes them again prices them again.
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let mut state = state.lock();
        let contract = &mut state.enterprise_support_contract;
        contract.reserved_instance_treatment_method = SUPPORT_TREATMENT_UPFRONT.to_string();
        contract.savings_plans_treatment_method = SUPPORT_TREATMENT_UPFRONT.to_string();
    }
    let (status, body) = summary(&router, PAST_MONTH).await;
    assert_eq!(
        status, 200,
        "case \"switched back to Upfront\": expected HTTP 200, got {status} {body}"
    );
    assert_eq!(
        body["totalSupportEligibleSpend"].as_str(),
        Some(
            money(
                PAYER_USAGE
                    + MEMBER_USAGE
                    + PAYER_RESERVED_INSTANCE
                    + PAYER_SAVINGS_PLAN
                    + MEMBER_RESERVED_INSTANCE
                    + MEMBER_SAVINGS_PLAN
            )
            .as_str()
        ),
        "case \"switched back to Upfront\": expected the fees eligible again, got {body}"
    );
}
