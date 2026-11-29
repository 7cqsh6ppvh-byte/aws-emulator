// SPDX-License-Identifier: CC0-1.0

//! The charges this emulator's services put on the account's bill, end to end
//! over the awsJson1_0 wire.
//!
//! RULE under test: Support-eligible spend is not this service's own fact — it
//! is what this emulator's services CHARGED the account. A service that charges
//! a fee hands it over through `crate::state::record_usage_charge`, and the
//! charge is added to the Support-eligible spend of the account-month it falls
//! in, as one line per contributing service, under the Support plan the Support
//! service records a subscription to (Basic Support when it records none). So
//! every Support charge report of this service answers from charges a client's
//! own calls produced: `ListBusinessSupportAccountCharges` prices them by that
//! plan's published schedule, `ListBusinessSupportSubscriptionHistory` reads the
//! subscription contract off the months they fall in, and the Enterprise Support
//! reads report them for a profile whose accounts are subscribed to Enterprise
//! Support.
//!
//! This suite exercises the charge entry point itself — the function a charging
//! service's handler calls — against the four reads over the wire; the
//! cross-service suite `core/router/tests/all/support_spend_follows_domain_charges.rs`
//! drives the wire path end to end, where a client registers a domain through
//! Route 53 Domains and reads the charge back here.
//!
//! The rows differ along what the rule generalises over: the amount charged, how
//! many charges land in one month, how many services they come from, the
//! currency, the billing month they fall in, and the Support subscription that
//! prices them.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    billing_month_of, billing_period, caller_account_id, month_period, record_usage_charge,
    UsageCharge, SPEND_ITEM_TYPE_USAGE, SUPPORT_PLAN_BASIC, SUPPORT_PLAN_BUSINESS,
    SUPPORT_PLAN_DEVELOPER,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use service_com_amazonaws_support_awssupport_20130415::state::ComAmazonawsSupportAwssupport20130415State as SupportState;

// The awsJson1_0 harness — a router over ONE shared engine, the call, the
// response readers and the minor-unit scale — already exists for this
// operation's pricing suite, so this module reuses it rather than building a
// second one.
use crate::business_support_account_charges::{call, emulator, month_from_now, units};

/// The service name a charge below is billed under. Any Amazon Web Services
/// service name serves: the rule is about the line a charge raises, not about
/// which service charged it.
const SERVICE_A: &str = "Amazon Route 53";
const SERVICE_B: &str = "Amazon Elastic Compute Cloud";

/// The currency the charges below are quoted in, and one they are not.
const USD: &str = "USD";
const EUR: &str = "EUR";

/// Two instants in fixed past calendar months, so a bill can be placed in a
/// month that has closed whatever today's date is — and two of them in
/// consecutive months, which is what makes one subscription contract.
const FEBRUARY: &str = "2024-02-15T00:00:00Z";
const MARCH: &str = "2024-03-15T00:00:00Z";

/// An RFC 3339 instant as the clock this emulator holds.
fn instant(rendered: &str) -> SystemTime {
    let at = ::aws_smithy_types::DateTime::from_str(
        rendered,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .expect("the test instant parses");
    UNIX_EPOCH + Duration::from_secs(u64::try_from(at.secs()).expect("an instant after the epoch"))
}

/// The billing month an instant falls in, as the modelled `YYYY-MM`.
fn month_of(at: SystemTime) -> String {
    let (year, month) = billing_period(at).expect("the instant names a month");
    billing_month_of(year, month)
}

/// An instant inside the billing month the clock is in: that month's own first
/// instant, read off the civil calendar.
///
/// A charge is charged at an instant, and what the rule turns on is the MONTH it
/// falls in — so the charges below are placed at a fixed point of the current
/// month rather than at the moment the test reaches them, and no assertion here
/// depends on how long the test takes to run.
fn in_the_current_month() -> SystemTime {
    let (start, _) =
        month_period(&month_from_now(0)).expect("the month the clock is in has a period");
    UNIX_EPOCH
        + Duration::from_secs(u64::try_from(start.secs()).expect("an instant after the epoch"))
}

/// Record the Premium Support subscription the Support service holds for this
/// account, the way an operator configures one out of band (that API models no
/// operation that changes a subscription, so its store reads `SUPPORT_PLAN` at
/// start-up). `None` leaves the account with no subscription, which is what a
/// new Amazon Web Services account has.
fn subscribe(engine: &Arc<engine::InMemoryEngine>, plan: Option<&str>) {
    let state = engine.state::<SupportState>();
    state.lock().support_plan = plan.map(ToString::to_string);
}

/// Put one charge of `amount_minor` for `service` on the account's bill at `at`,
/// through the entry point a charging service's handler calls.
fn charge(
    engine: &Arc<engine::InMemoryEngine>,
    service: &str,
    currency_code: &str,
    amount_minor: i64,
    at: SystemTime,
) -> bool {
    record_usage_charge(
        &**engine,
        UsageCharge {
            account_id: caller_account_id(),
            charged_at: at,
            contributing_service: service,
            currency_code,
            amount_minor,
        },
    )
}

/// The one account charge a response reports, or a panic naming the case.
fn only_charge<'a>(case: &str, body: &'a Value) -> &'a Value {
    let charges = body["accountCharges"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the response must carry accountCharges, got {body}"));
    assert_eq!(
        charges.len(),
        1,
        "case {case:?}: expected exactly one account charge, got {body}"
    );
    &charges[0]
}

/// The per-service spend lines of one account charge, as (service, item type,
/// amount) triples in the order they are reported.
fn spend_lines(charge: &Value) -> Vec<(String, String, String)> {
    charge["supportEligibleSpendByService"]
        .as_array()
        .unwrap_or_else(|| panic!("the charge must carry supportEligibleSpendByService, got {charge}"))
        .iter()
        .map(|line| {
            (
                line["contributingService"].as_str().unwrap_or_default().to_string(),
                line["itemType"].as_str().unwrap_or_default().to_string(),
                line["chargeAmount"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// How many account-month bills the store holds.
fn resident_bills(engine: &Arc<engine::InMemoryEngine>) -> usize {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state.support_eligible_spend.len()
}

/// One row of the pricing table: the case, the subscription the Support service
/// records, the charges that land in the month, and the `supportPlanName`,
/// `totalUsageBasis`, `totalCharge` and tier count the month's bill is then
/// reported with.
type PricedCase = (
    &'static str,
    Option<&'static str>,
    &'static [i64],
    &'static str,
    &'static str,
    &'static str,
    usize,
);

/// A charge opens the bill of the month it was charged in, and that bill is
/// priced by the published schedule of the plan the Support service records a
/// subscription to.
///
/// The expected charges are the published Support plan prices
/// (<https://aws.amazon.com/premiumsupport/pricing/>): Basic Support is free,
/// Developer Support the greater of 29 a month or 3% of monthly Support-eligible
/// spend, Business Support the greater of 100 a month or 10% of the first
/// 10,000, 7% of 10,000 to 80,000, 5% of 80,000 to 250,000 and 3% above that.
#[tokio::test]
async fn a_charge_opens_the_months_bill_and_its_subscription_prices_it() {
    let cases: &[PricedCase] = &[
        // No subscription recorded: Basic Support, which is free.
        ("no subscription, one charge", None, &[1_600], SUPPORT_PLAN_BASIC, "16.00", "0.00", 0),
        (
            "no subscription, three charges of one service",
            None,
            &[1_600, 4_700, 11_000],
            SUPPORT_PLAN_BASIC,
            "173.00",
            "0.00",
            0,
        ),
        // Business Support: the monthly minimum is a floor under the tiered
        // percentage, so a small month is charged the minimum and a large one
        // the summed tiers.
        (
            "business support below the monthly minimum",
            Some("business"),
            &[1_600],
            SUPPORT_PLAN_BUSINESS,
            "16.00",
            "100.00",
            1,
        ),
        (
            "business support across two tiers",
            Some("Business"),
            &[1_000_000, 1_000_000],
            SUPPORT_PLAN_BUSINESS,
            "20000.00",
            "1700.00",
            2,
        ),
        // A plan name is recorded as an operator spells it; the subscription is
        // identified the way the Support service identifies one.
        (
            "developer support, spelled with the vendor prefix",
            Some("AWS Developer"),
            &[200_000],
            SUPPORT_PLAN_DEVELOPER,
            "2000.00",
            "60.00",
            1,
        ),
    ];

    for (case, subscription, charges, plan, basis, total_charge, tiers) in cases {
        let (router, engine) = emulator();
        subscribe(&engine, *subscription);
        let month = month_from_now(0);
        for amount in charges.iter() {
            assert!(
                charge(&engine, SERVICE_A, USD, *amount, in_the_current_month()),
                "case {case:?}: the charge must be put on the account's bill"
            );
        }

        let (status, body) = call(
            &router,
            "ListBusinessSupportAccountCharges",
            &json!({ "billingMonth": month }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        assert_eq!(
            body["accountCount"].as_i64(),
            Some(1),
            "case {case:?}: expected the charged account to be counted, got {body}"
        );
        assert_eq!(
            body["totalSupportEligibleSpend"].as_str(),
            Some(*basis),
            "case {case:?}: expected the month's spend {basis:?}, got {body}"
        );
        assert_eq!(
            body["totalSupportCharge"].as_str(),
            Some(*total_charge),
            "case {case:?}: expected the month's charge {total_charge:?}, got {body}"
        );
        assert_eq!(
            body["isEstimated"].as_bool(),
            Some(true),
            "case {case:?}: the month the clock is in is still accruing spend, got {body}"
        );

        let reported = only_charge(case, &body);
        assert_eq!(
            reported["accountId"].as_str(),
            Some(caller_account_id()),
            "case {case:?}: expected the charged account, got {reported}"
        );
        assert_eq!(
            reported["supportPlanName"].as_str(),
            Some(*plan),
            "case {case:?}: expected the subscribed plan {plan:?}, got {reported}"
        );
        assert_eq!(
            reported["totalUsageBasis"].as_str(),
            Some(*basis),
            "case {case:?}: expected the usage basis {basis:?}, got {reported}"
        );
        assert_eq!(
            reported["totalCharge"].as_str(),
            Some(*total_charge),
            "case {case:?}: expected the account charge {total_charge:?}, got {reported}"
        );
        assert_eq!(
            reported["tierCharges"].as_array().map(Vec::len),
            Some(*tiers),
            "case {case:?}: expected {tiers} priced tier(s), got {reported}"
        );
        // However many charges landed, they are one line per service: the one
        // service that charged them, carrying their sum.
        assert_eq!(
            spend_lines(reported),
            vec![(
                SERVICE_A.to_string(),
                SPEND_ITEM_TYPE_USAGE.to_string(),
                (*basis).to_string()
            )],
            "case {case:?}: expected one summed line for the charging service, got {reported}"
        );
        assert_eq!(
            resident_bills(&engine),
            1,
            "case {case:?}: expected the month's charges to be one bill, got {}",
            resident_bills(&engine)
        );
    }
}

/// Charges from several services are several lines of ONE bill, each the sum of
/// that service's own charges.
#[tokio::test]
async fn each_charging_service_is_one_line_of_the_months_bill() {
    let (router, engine) = emulator();
    let month = month_from_now(0);
    for (service, amount) in [
        (SERVICE_A, units(16)),
        (SERVICE_B, units(100)),
        (SERVICE_A, units(47)),
    ] {
        assert!(
            charge(&engine, service, USD, amount, in_the_current_month()),
            "case {service:?}: the charge must be put on the account's bill"
        );
    }

    let (status, body) = call(
        &router,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month }),
    )
    .await;
    assert_eq!(status, 200, "case \"two services\": expected 200, got {status}: {body}");
    let reported = only_charge("two services", &body);
    assert_eq!(
        spend_lines(reported),
        vec![
            (SERVICE_A.to_string(), SPEND_ITEM_TYPE_USAGE.to_string(), "63.00".to_string()),
            (SERVICE_B.to_string(), SPEND_ITEM_TYPE_USAGE.to_string(), "100.00".to_string()),
        ],
        "case \"two services\": expected one summed line per service, got {reported}"
    );
    assert_eq!(
        reported["totalUsageBasis"].as_str(),
        Some("163.00"),
        "case \"two services\": expected the summed usage basis, got {reported}"
    );
    assert_eq!(
        resident_bills(&engine),
        1,
        "case \"two services\": expected one bill for the month, got {}",
        resident_bills(&engine)
    );
}

/// A charge lands on the bill of the month it was CHARGED in: a month it was not
/// charged in answers with the empty month it always did.
#[tokio::test]
async fn a_charge_lands_on_the_month_it_was_charged_in() {
    let (router, engine) = emulator();
    let february = instant(FEBRUARY);
    let march = instant(MARCH);
    assert!(
        charge(&engine, SERVICE_A, USD, units(16), february),
        "case \"february\": the charge must be put on the account's bill"
    );
    assert!(
        charge(&engine, SERVICE_A, USD, units(25), march),
        "case \"march\": the charge must be put on the account's bill"
    );

    for (case, month, basis) in [
        ("february", month_of(february), Some("16.00")),
        ("march", month_of(march), Some("25.00")),
        ("the month the clock is in", month_from_now(0), None),
    ] {
        let (status, body) = call(
            &router,
            "ListBusinessSupportAccountCharges",
            &json!({ "billingMonth": month }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        match basis {
            Some(basis) => {
                let reported = only_charge(case, &body);
                assert_eq!(
                    reported["totalUsageBasis"].as_str(),
                    Some(basis),
                    "case {case:?}: expected the month's own charge {basis:?}, got {reported}"
                );
                assert_eq!(
                    body["isEstimated"].as_bool(),
                    Some(false),
                    "case {case:?}: a closed month's recorded charges are final, got {body}"
                );
            }
            None => {
                assert_eq!(
                    body["accountCharges"].as_array().map(Vec::len),
                    Some(0),
                    "case {case:?}: expected a month nothing was charged in to be empty, got {body}"
                );
                assert_eq!(
                    body["accountCount"].as_i64(),
                    Some(0),
                    "case {case:?}: expected no charged account, got {body}"
                );
                assert_eq!(
                    body["totalSupportEligibleSpend"].as_str(),
                    Some("0.00"),
                    "case {case:?}: expected no spend, got {body}"
                );
            }
        }
    }
    assert_eq!(
        resident_bills(&engine),
        2,
        "case \"two months\": expected one bill per charged month, got {}",
        resident_bills(&engine)
    );
}

/// Consecutive months an account was charged in, on one Support plan, are ONE
/// subscription contract of its Business Support subscription history.
#[tokio::test]
async fn consecutive_charged_months_are_one_subscription_contract() {
    let (router, engine) = emulator();
    subscribe(&engine, Some("business"));
    let february = instant(FEBRUARY);
    let march = instant(MARCH);
    for (case, at) in [("february", february), ("march", march)] {
        assert!(
            charge(&engine, SERVICE_A, USD, units(16), at),
            "case {case:?}: the charge must be put on the account's bill"
        );
    }

    let (status, body) = call(
        &router,
        "ListBusinessSupportSubscriptionHistory",
        &json!({ "billingMonth": month_of(march) }),
    )
    .await;
    assert_eq!(status, 200, "case \"two charged months\": expected 200, got {status}: {body}");
    let contracts = body["subscriptionContracts"]
        .as_array()
        .unwrap_or_else(|| panic!("the response must carry subscriptionContracts, got {body}"));
    assert_eq!(
        contracts.len(),
        1,
        "case \"two charged months\": expected one contract over both months, got {body}"
    );
    assert_eq!(
        contracts[0]["accountId"].as_str(),
        Some(caller_account_id()),
        "case \"two charged months\": expected the charged account, got {body}"
    );
    assert_eq!(
        contracts[0]["planName"].as_str(),
        Some(SUPPORT_PLAN_BUSINESS),
        "case \"two charged months\": expected the subscribed plan, got {body}"
    );
}

/// An account whose subscription is Enterprise Support is billed inside the
/// Enterprise Support profile: its bill is the Enterprise Support reads' to
/// report, and the Business Support report — whose `supportPlanName` names that
/// plan for no account — leaves it to them.
#[tokio::test]
async fn an_enterprise_subscription_bills_the_enterprise_support_profile() {
    let (router, engine) = emulator();
    subscribe(&engine, Some("enterprise"));
    let february = instant(FEBRUARY);
    let month = month_of(february);
    assert!(
        charge(&engine, SERVICE_A, USD, units(20_000), february),
        "case \"enterprise\": the charge must be put on the account's bill"
    );

    let (status, body) = call(
        &router,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month }),
    )
    .await;
    assert_eq!(status, 200, "case \"enterprise\": expected 200, got {status}: {body}");
    assert_eq!(
        body["accountCharges"].as_array().map(Vec::len),
        Some(0),
        "case \"enterprise\": the Business Support report names no Enterprise plan, got {body}"
    );

    let (status, body) = call(
        &router,
        "ListEnterpriseSupportLinkedAccountCharges",
        &json!({ "billingMonth": month }),
    )
    .await;
    assert_eq!(status, 200, "case \"enterprise\": expected 200, got {status}: {body}");
    let accounts = body["linkedAccount"]
        .as_array()
        .unwrap_or_else(|| panic!("the response must carry linkedAccount, got {body}"));
    assert_eq!(
        accounts.len(),
        1,
        "case \"enterprise\": expected the charged account, got {body}"
    );
    assert_eq!(
        accounts[0]["totalSupportEligibleSpend"].as_str(),
        Some("20000.00"),
        "case \"enterprise\": expected the charged spend, got {body}"
    );
    // An account with no recorded subscription interval has the whole billing
    // period billable, so the prorated spend is the whole of it.
    let total_seconds = accounts[0]["totalSeconds"].as_i64().unwrap_or_default();
    assert!(
        total_seconds > 0,
        "case \"enterprise\": expected the month's own length in seconds, got {body}"
    );
    assert_eq!(
        accounts[0]["billableSeconds"].as_i64(),
        Some(total_seconds),
        "case \"enterprise\": expected the whole period billable, got {body}"
    );
    assert_eq!(
        accounts[0]["proratedTotalSupportEligibleSpend"].as_str(),
        Some("20000.00"),
        "case \"enterprise\": expected the whole charged spend prorated, got {body}"
    );

    let (status, body) = call(
        &router,
        "GetEnterpriseSupportChargeSummary",
        &json!({ "billingMonth": month }),
    )
    .await;
    assert_eq!(status, 200, "case \"enterprise\": expected 200, got {status}: {body}");
    assert_eq!(
        body["totalSupportEligibleSpend"].as_str(),
        Some("20000.00"),
        "case \"enterprise\": expected the profile's charged spend, got {body}"
    );
    assert_eq!(
        body["totalSupportEligibleUsageSpend"].as_str(),
        Some("20000.00"),
        "case \"enterprise\": a usage charge is usage spend, got {body}"
    );
    // The published Enterprise Support price is the greater of 15,000 a month
    // and the tiered percentage of monthly Support-eligible spend (10% of the
    // first 150,000), so a month of 20,000 spend is charged the minimum.
    assert_eq!(
        body["totalSupportCharge"].as_str(),
        Some("15000.00"),
        "case \"enterprise\": expected the charge the profile's plan prices that spend at, got {body}"
    );
    assert!(
        body["supportEffectivePricingPlan"]["pricingPlanId"].as_str().is_some(),
        "case \"enterprise\": expected the plan the charge was priced by, got {body}"
    );
}

/// What is NOT put on a bill: a charge of nothing, and a charge quoted in
/// another currency than the one the month's bill is denominated in. Neither
/// changes what the month reports.
#[tokio::test]
async fn a_charge_a_bill_cannot_take_is_not_put_on_it() {
    let (router, engine) = emulator();
    let month = month_from_now(0);
    assert!(
        !charge(&engine, SERVICE_A, USD, 0, in_the_current_month()),
        "case \"no amount\": a charge of nothing is not a charge"
    );
    assert_eq!(
        resident_bills(&engine),
        0,
        "case \"no amount\": expected no bill to be opened, got {}",
        resident_bills(&engine)
    );

    assert!(
        charge(&engine, SERVICE_A, USD, units(16), in_the_current_month()),
        "case \"first charge\": the charge must be put on the account's bill"
    );
    assert!(
        !charge(&engine, SERVICE_B, EUR, units(16), in_the_current_month()),
        "case \"another currency\": an account is billed in one currency"
    );

    let (status, body) = call(
        &router,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month }),
    )
    .await;
    assert_eq!(status, 200, "case \"another currency\": expected 200, got {status}: {body}");
    let reported = only_charge("another currency", &body);
    assert_eq!(
        spend_lines(reported),
        vec![(
            SERVICE_A.to_string(),
            SPEND_ITEM_TYPE_USAGE.to_string(),
            "16.00".to_string()
        )],
        "case \"another currency\": expected the bill to hold only the charge it could take, got {reported}"
    );
    assert_eq!(
        reported["supportEligibleSpendByService"][0]["currency"].as_str(),
        Some(USD),
        "case \"another currency\": expected the bill's own currency, got {reported}"
    );
}

/// A charge adds spend to a bill; it does not change which Support plan that
/// bill records, because a charge is not a change of subscription.
#[tokio::test]
async fn a_later_charge_does_not_rewrite_the_plan_the_bill_records() {
    let (router, engine) = emulator();
    subscribe(&engine, Some("business"));
    assert!(
        charge(&engine, SERVICE_A, USD, units(16), in_the_current_month()),
        "case \"first charge\": the charge must be put on the account's bill"
    );
    // The subscription is given up after the month's first charge: the bill
    // already records the plan it was opened under.
    subscribe(&engine, None);
    assert!(
        charge(&engine, SERVICE_A, USD, units(4), in_the_current_month()),
        "case \"second charge\": the charge must be put on the account's bill"
    );

    let (status, body) = call(
        &router,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month_from_now(0) }),
    )
    .await;
    assert_eq!(status, 200, "case \"subscription given up\": expected 200, got {status}: {body}");
    let reported = only_charge("subscription given up", &body);
    assert_eq!(
        reported["supportPlanName"].as_str(),
        Some(SUPPORT_PLAN_BUSINESS),
        "case \"subscription given up\": expected the plan the bill was opened under, got {reported}"
    );
    assert_eq!(
        reported["totalUsageBasis"].as_str(),
        Some("20.00"),
        "case \"subscription given up\": expected both charges on the bill, got {reported}"
    );
}

/// An engine with no Support subscription recorded and one with a subscription
/// the Support service does not identify both read as Basic Support, which is
/// what a new Amazon Web Services account holds.
#[tokio::test]
async fn an_unrecognised_subscription_is_basic_support() {
    for (case, subscription) in [
        ("no subscription", None),
        ("a name neither service identifies", Some("gold-plated")),
    ] {
        let (router, engine) = emulator();
        subscribe(&engine, subscription);
        assert!(
            charge(&engine, SERVICE_A, USD, units(16), in_the_current_month()),
            "case {case:?}: the charge must be put on the account's bill"
        );
        let (status, body) = call(
            &router,
            "ListBusinessSupportAccountCharges",
            &json!({ "billingMonth": month_from_now(0) }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        let reported = only_charge(case, &body);
        assert_eq!(
            reported["supportPlanName"].as_str(),
            Some(SUPPORT_PLAN_BASIC),
            "case {case:?}: expected Basic Support, got {reported}"
        );
    }
}
