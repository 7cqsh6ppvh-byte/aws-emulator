// SPDX-License-Identifier: CC0-1.0

//! The credit-application pass, end to end over the awsJson1_0 wire.
//!
//! The RULE under test: a credit the account's ledger holds is APPLIED to the
//! charges of the bills this emulator records that it covers — a bill of the
//! account that owns it, in its currency, for a billing month its validity
//! period covers, and for a service it is not restricted away from — up to the
//! balance it has left, several credits in the order AWS applies them to one
//! bill (soonest expiring, then fewest applicable products, then oldest); each
//! application is persisted as the per-month entry `GetCreditAllocationHistory`
//! reports, and consumes the balance it drew on: the unused balance
//! (`remainingAmount`) for a finalized bill, the estimated balance
//! (`estimatedAmount`) while the bill is still in flight, with `exhaustDate`
//! recorded once the unused balance reaches zero. Applying again applies
//! nothing: an application already recorded is that much of the charge already
//! covered.
//!
//! The rows span what the rule generalises over: the size of the credit against
//! the size of the bill (smaller, larger, exact), how many services the bill
//! charges (and two lines of one service), the smallest amount a currency has,
//! whether the bill is in flight or finalized, which attribute decides the order
//! of two credits, and each reason a credit covers a charge not at all.
//!
//! The credit side is driven over the WIRE wherever a client can drive it:
//! `RedeemCredits` mints the one kind of credit this API produces, and the
//! applications it makes are read back through `GetCreditAllocationHistory` and
//! `GetCredits`. The bills are recorded in state the way every other Support
//! charge suite of this crate records them (`record_support_eligible_spend`),
//! since no operation of this service bills usage.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    self as billing_state, Credit, CreditAmount, SupportEligibleSpend, SupportServiceSpend,
};
use service_com_amazonaws_billing_awsbilling::{
    ComAmazonawsBillingAwsbillingState, EmulatedService as BillingService,
};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state as partner_state;
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::EmulatedService as PartnerBenefitsService;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, standalone_emulator_with_engine, ACCOUNT_ID};
use crate::business_support_account_charges::{month_from_now, units};
use crate::credits::{credit, seed};

/// A second 12-digit account, for a credit somebody else owns.
const OTHER_ACCOUNT_ID: &str = "210987654321";

/// Seconds in a day, for placing a credit's validity period.
const DAY: u64 = 24 * 60 * 60;

/// Milliseconds in a day, the scale the code registry places a code's validity
/// period on.
const DAY_MILLIS: i64 = 24 * 60 * 60 * 1000;

/// The currency every amount below is denominated in
/// (`partner_state::ALLOCATION_CURRENCY`), so a credit's balance and the bill it
/// pays are in one currency.
const CURRENCY_CODE: &str = "USD";

/// A currency no bill below is in, for the credit that can pay none of them.
const OTHER_CURRENCY_CODE: &str = "EUR";

/// The catalog of the issuer this suite issues its promotional codes against
/// (one of `partner_state::SEEDED_CATALOGS`).
const CATALOG: &str = "AWS";

/// `DISABLED`, the `CreditStatus` of a credit that participates in no billing
/// run (`billing_state::CREDIT_STATUS_DISABLED`).
pub(crate) const CREDIT_STATUS_DISABLED: &str = "DISABLED";

/// Services a bill below charges for. Any `appliedServiceName` is a string the
/// bill names, so these are only distinct names in a deliberate alphabetical
/// spread: the pass walks a bill's charges in ascending service order.
pub(crate) const EC2: &str = "AmazonEC2";
pub(crate) const LAMBDA: &str = "AWSLambda";
pub(crate) const S3: &str = "AmazonS3";

/// One row of the redemption table: the case, the bill's per-service charges,
/// and the amount of the promotion the redeemed code names, in minor units.
type RedemptionCase = (&'static str, Vec<(&'static str, i64)>, i64);

/// One row of the application-order table: the case, the two credits it puts in
/// the ledger (built at one instant, so they differ in one attribute only), and
/// the credit the rule applies FIRST.
type OrderCase = (&'static str, fn(SystemTime) -> (Credit, Credit), &'static str);

/// One row of the covers-nothing table: the case and the credit that covers no
/// charge of the bill.
type CoverageCase = (&'static str, fn(SystemTime) -> Credit);

/// One bill: the per-service charges of one account for one billing month, in
/// the minor units the store holds money in.
pub(crate) fn bill(
    account_id: &str,
    billing_month: &str,
    lines: &[(&str, i64)],
    in_flight: bool,
) -> SupportEligibleSpend {
    SupportEligibleSpend {
        account_id: account_id.to_string(),
        billing_month: billing_month.to_string(),
        support_plan_name: billing_state::SUPPORT_PLAN_BUSINESS.to_string(),
        currency_code: CURRENCY_CODE.to_string(),
        by_service: lines
            .iter()
            .map(|(service, charge_amount_minor)| SupportServiceSpend {
                contributing_service: (*service).to_string(),
                item_type: billing_state::SPEND_ITEM_TYPE_USAGE.to_string(),
                description: None,
                charge_amount_minor: *charge_amount_minor,
            })
            .collect(),
        reserved_instance_spend_minor: 0,
        savings_plan_spend_minor: 0,
        is_estimated_bill: in_flight,
        discount: None,
    }
}

/// Record one bill, the way a billing run records it.
pub(crate) fn record_bill(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    spend: SupportEligibleSpend,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_support_eligible_spend(spend),
        "case {case:?}: the seeded bill must fit in the store"
    );
}

/// The first instant of a billing month, as the epoch seconds a request carries
/// for a modeled `Timestamp`.
fn month_start_secs(billing_month: &str) -> i64 {
    let (start, _) = billing_state::month_period(billing_month).expect("a calendar month");
    billing_state::date_time_secs(&start) as i64
}

/// An instant as the epoch seconds a request carries for a modeled `Timestamp`.
fn epoch_secs(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs() as i64
}

/// The current instant on the code registry's millisecond scale.
fn now_millis() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .expect("an instant that fits")
}

/// One allocation entry as this suite compares them: which credit was applied to
/// which service of which month's bill, how much of it, and whether that bill
/// was still in flight.
pub(crate) type Application = (String, String, String, String, bool);

/// The applications `GetCreditAllocationHistory` reports for `account_id` over
/// every billing month this suite records a bill in, in the order it reports
/// them.
///
/// The window runs from the first instant of the earliest of those months to the
/// current instant, which is a range of two billing months — well inside the 24
/// the operation documents — and `endDate` is exclusive of nothing this suite
/// records, every bill being of the current month or the one before it.
pub(crate) async fn applications(router: &MultiServiceRouter, case: &str) -> Vec<Application> {
    let (status, body) = call(
        router,
        "GetCreditAllocationHistory",
        &json!({
            "accountId": ACCOUNT_ID,
            "startDate": month_start_secs(&month_from_now(-2)),
            "endDate": epoch_secs(SystemTime::now()),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetCreditAllocationHistory to answer 200, got {status} with \
         {body}"
    );
    assert_eq!(
        body["partialResults"].as_bool(),
        Some(false),
        "case {case:?}: expected partialResults false, got {body}"
    );
    assert_eq!(
        body["failedMonths"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: expected no failed months, got {body}"
    );
    body["creditAllocationHistoryList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the history must be a list, got {body}"))
        .iter()
        .map(|entry| {
            (
                entry["billingMonth"].as_str().unwrap_or_default().to_string(),
                entry["creditId"].as_str().unwrap_or_default().to_string(),
                entry["appliedServiceName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                entry["creditAmount"]["currencyAmount"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                entry["isEstimatedBill"].as_bool().unwrap_or_default(),
            )
        })
        .collect()
}

/// A `GetCredits` request body for this emulator's account over the last 30
/// days.
///
/// `endDate` is deliberately OMITTED — "defaults to the current date when
/// omitted" — so the period the read asks about reaches the instant the handler
/// runs at, which is after the instant a credit minted by a redemption in the
/// same test became valid. A bound this test rendered itself would be the whole
/// second that instant fell in, and so could fall before it.
fn credits_request() -> Value {
    json!({
        "accountId": ACCOUNT_ID,
        "startDate": epoch_secs(SystemTime::now()) - 30 * DAY as i64,
    })
}

/// The one `CreditData` `GetCredits` reports for `credit_id`.
pub(crate) async fn reported_credit(
    router: &MultiServiceRouter,
    case: &str,
    credit_id: &str,
) -> Value {
    let (status, body) = call(router, "GetCredits", &credits_request()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetCredits to answer 200, got {status} with {body}"
    );
    body["credits"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: credits must be a list, got {body}"))
        .iter()
        .find(|credit| credit["creditId"].as_str() == Some(credit_id))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: {credit_id} must be reported, got {body}"))
}

/// What the store holds of a credit's consumption: its unused balance, its
/// estimated balance and whether it has been exhausted — read from state for the
/// rows whose credit falls outside any period `GetCredits` may be asked about.
fn stored_balance(
    engine: &Arc<engine::InMemoryEngine>,
    credit_id: &str,
) -> (String, Option<String>, bool) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    let credit = state
        .credits
        .get(credit_id)
        .unwrap_or_else(|| panic!("the store must still hold the credit {credit_id:?}"));
    (
        credit.remaining_amount.currency_amount.clone(),
        credit
            .estimated_amount
            .as_ref()
            .map(|estimated| estimated.currency_amount.clone()),
        credit.exhaust_date.is_some(),
    )
}

/// The applications the rule owes one bill out of one balance: the charges are
/// paid in ascending service order, each up to what is left of the balance, and
/// the lines of one service are one charge.
///
/// This is the expectation every table below compares against, so a row states
/// its bill and its balance and not the answer.
fn expected_payments(lines: &[(&str, i64)], balance_minor: i64) -> Vec<(String, i64)> {
    let mut charges: BTreeMap<String, i64> = BTreeMap::new();
    for (service, charge_minor) in lines {
        *charges.entry((*service).to_string()).or_default() += *charge_minor;
    }
    let mut left = balance_minor;
    let mut paid = Vec::new();
    for (service, charge_minor) in charges {
        let payment = charge_minor.min(left);
        if payment <= 0 {
            continue;
        }
        left -= payment;
        paid.push((service, payment));
    }
    paid
}

/// Those payments as the entries the history reports them in: one billing
/// month's entries are walked in reverse key order, so one credit's are in
/// DESCENDING service order.
fn expected_applications(
    billing_month: &str,
    credit_id: &str,
    lines: &[(&str, i64)],
    balance_minor: i64,
    in_flight: bool,
) -> Vec<Application> {
    let mut expected: Vec<Application> = expected_payments(lines, balance_minor)
        .into_iter()
        .map(|(service, payment_minor)| {
            (
                billing_month.to_string(),
                credit_id.to_string(),
                service,
                billing_state::amount(payment_minor),
                in_flight,
            )
        })
        .collect();
    expected.reverse();
    expected
}

/// One emulator holding the billing service and the service that ISSUES
/// promotional credit codes on ONE shared engine — what `core/router` assembles
/// in production, so a code issued on one surface is redeemable on the other.
fn emulator_with_issuer() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature itself is not under test here.
    router.set_request_authentication(false);
    router.register_service(BillingService::new(Arc::clone(&engine)));
    router.register_service(PartnerBenefitsService::new(Arc::clone(&engine)));
    // The issuer refuses every request from an account holding no active AWS
    // partner benefit, and its API models no partner registration, so the
    // entitlement its own reads need is recorded in process (see
    // `tests/all/redeem_credits.rs`).
    partner_state::service_state(&*engine)
        .expect("the in-memory engine carries the issuer's state")
        .lock()
        .grant_partner_entitlement(ACCOUNT_ID);
    (router, engine)
}

/// Issue one promotional credit code worth `minor_units` to `ACCOUNT_ID`, the
/// way AWS's own fulfillment workflow does: against a benefit allocation in the
/// ISSUER's store, which is where the redemption spends it.
fn issue_code(engine: &Arc<engine::InMemoryEngine>, code: &str, minor_units: i64) {
    let state = partner_state::service_state(&**engine)
        .expect("the in-memory engine carries the issuer's state");
    let mut store = state.lock();
    let allocation_id = store
        .catalogs
        .get(CATALOG)
        .expect("a catalog the issuer seeds")
        .allocations
        .values()
        .find(|allocation| {
            matches!(
                allocation.fulfillment,
                Some(partner_state::AllocationFulfillment::Credits { .. })
            )
        })
        .expect("the issuer seeds a credit allocation")
        .id
        .clone();
    let allocation = store
        .catalogs
        .get_mut(CATALOG)
        .expect("a catalog the issuer seeds")
        .allocations
        .get_mut(&allocation_id)
        .expect("an allocation the issuer seeds");
    let Some(partner_state::AllocationFulfillment::Credits { codes, .. }) =
        allocation.fulfillment.as_mut()
    else {
        panic!("a credit allocation is fulfilled with credit codes");
    };
    // A code valid for another year, so the credit it mints covers the billing
    // months below.
    let expires_at_millis = now_millis() + 365 * DAY_MILLIS;
    codes.push(partner_state::AllocatedCreditCode {
        aws_account_id: ACCOUNT_ID.to_string(),
        code: code.to_string(),
        value: partner_state::Money::new(minor_units),
        status: partner_state::ALLOCATION_STATUS_ACTIVE.to_string(),
        issued_at_millis: expires_at_millis - 365 * DAY_MILLIS,
        expires_at_millis,
    });
}

/// A credit a redemption over the wire minted: the ONE credit the ledger holds.
async fn minted_credit(router: &MultiServiceRouter, case: &str) -> Value {
    let (status, body) = call(router, "GetCredits", &credits_request()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetCredits to answer 200, got {status} with {body}"
    );
    let credits = body["credits"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: credits must be a list, got {body}"));
    assert_eq!(
        credits.len(),
        1,
        "case {case:?}: expected the redemption to mint exactly one credit, got {body}"
    );
    credits[0].clone()
}

/// A credit of `ACCOUNT_ID` with `balance_minor` of `CURRENCY_CODE` left, valid
/// from `started` until `expires`, restricted to `products` (none of them being
/// every service).
pub(crate) fn candidate(
    credit_id: &str,
    balance_minor: i64,
    started: SystemTime,
    expires: Option<SystemTime>,
    products: &[&str],
) -> Credit {
    let mut one = credit(credit_id, ACCOUNT_ID);
    one.initial_amount = CreditAmount {
        currency_code: CURRENCY_CODE.to_string(),
        currency_amount: billing_state::amount(balance_minor),
    };
    one.remaining_amount = one.initial_amount.clone();
    one.start_date = started;
    one.end_date = expires;
    one.applicable_product_names = products.iter().map(|name| (*name).to_string()).collect();
    one
}

/// `days` before `now`.
pub(crate) fn before(now: SystemTime, days: u64) -> SystemTime {
    now - Duration::from_secs(days * DAY)
}

/// `days` after `now`.
pub(crate) fn after(now: SystemTime, days: u64) -> SystemTime {
    now + Duration::from_secs(days * DAY)
}

/// A credit redeemed over the wire is applied to the charges of the bill it
/// covers, and the applications are what the history reports.
///
/// `RedeemCredits` mints a credit valid from the instant it redeems the code, so
/// the bill it covers is the account's in-flight bill for the current billing
/// month: an application to a bill that is not finalized reduces the credit's
/// ESTIMATED balance and leaves its unused balance whole, which is what the
/// modeled `estimatedAmount` ("including in-flight (open) bills") says.
#[tokio::test]
async fn a_redeemed_credit_is_applied_to_the_charges_of_the_bill_it_covers() {
    let rows: Vec<RedemptionCase> = vec![
        (
            "a credit smaller than the bill",
            vec![(EC2, units(100))],
            units(25),
        ),
        (
            "a credit larger than the bill",
            vec![(EC2, units(10))],
            units(50),
        ),
        (
            "a credit the bill takes exactly",
            vec![(EC2, units(40))],
            units(40),
        ),
        (
            "a bill charging several services",
            vec![(EC2, units(10)), (LAMBDA, units(20)), (S3, 500)],
            units(26),
        ),
        ("a bill charging one cent", vec![(S3, 1)], units(1)),
        (
            "two charges of one service",
            vec![(EC2, units(5)), (EC2, units(7))],
            units(100),
        ),
        (
            "a five-figure promotion",
            vec![(EC2, units(1_500))],
            units(10_000),
        ),
    ];
    let billing_month = month_from_now(0);
    for (case, lines, promotion_minor) in rows {
        let (router, engine) = emulator_with_issuer();
        record_bill(&engine, case, bill(ACCOUNT_ID, &billing_month, &lines, true));
        let code = format!("PROMO-{}", lines.len());
        issue_code(&engine, &code, promotion_minor);

        let (status, body) = call(&router, "RedeemCredits", &json!({ "promoCode": code })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RedeemCredits to answer 200, got {status} with {body}"
        );

        let minted = minted_credit(&router, case).await;
        let credit_id = minted["creditId"].as_str().unwrap_or_default().to_string();
        let expected =
            expected_applications(&billing_month, &credit_id, &lines, promotion_minor, true);
        assert_eq!(
            applications(&router, case).await,
            expected,
            "case {case:?}: expected the redeemed credit to be applied to the bill's charges, \
             credit {minted}"
        );

        let paid_minor: i64 = expected_payments(&lines, promotion_minor)
            .iter()
            .map(|(_, payment)| *payment)
            .sum();
        assert_eq!(
            minted["remainingAmount"]["currencyAmount"].as_str(),
            Some(billing_state::amount(promotion_minor).as_str()),
            "case {case:?}: expected an in-flight application to leave the unused balance \
             whole, got {minted}"
        );
        assert_eq!(
            minted["estimatedAmount"]["currencyAmount"].as_str(),
            Some(billing_state::amount(promotion_minor - paid_minor).as_str()),
            "case {case:?}: expected the estimated balance to be the balance less what the \
             in-flight bill took, got {minted}"
        );
        assert!(
            minted["exhaustDate"].is_null(),
            "case {case:?}: expected no exhaustDate while the unused balance is whole, got \
             {minted}"
        );
        let description = minted["description"].as_str().unwrap_or_default();
        let (_, history) = call(
            &router,
            "GetCreditAllocationHistory",
            &json!({
                "accountId": ACCOUNT_ID,
                "startDate": month_start_secs(&month_from_now(-2)),
                "endDate": epoch_secs(SystemTime::now()),
            }),
        )
        .await;
        assert_eq!(
            history["creditAllocationHistoryList"][0]["description"].as_str(),
            Some(description),
            "case {case:?}: expected each entry to describe the credit it came out of \
             ({description:?}), got {history}"
        );
        assert_eq!(
            history["creditAllocationHistoryList"][0]["accountId"].as_str(),
            Some(ACCOUNT_ID),
            "case {case:?}: expected the entry to name the billed account, got {history}"
        );
    }
}

/// Several credits are applied to one bill in the order AWS applies them: the
/// soonest-expiring credit first, then the one restricted to the fewest
/// products, then the oldest. A credit that never expires comes after every one
/// that does.
///
/// Each row's bill charges more than one credit can pay, so the order decides
/// which credit is spent whole and which pays the rest.
#[tokio::test]
async fn several_credits_are_applied_to_one_bill_in_the_standard_order() {
    let billing_month = month_from_now(-1);
    let charge_minor = units(30);
    let balance_minor = units(20);
    // Each row: the case, the two credits, and the credit the rule spends FIRST.
    let rows: Vec<OrderCase> = vec![
        (
            "the soonest expiring credit first",
            |now| {
                (
                    candidate("1", units(20), before(now, 400), Some(after(now, 100)), &[]),
                    candidate("2", units(20), before(now, 400), Some(after(now, 10)), &[]),
                )
            },
            "2",
        ),
        (
            "a credit that never expires is applied last",
            |now| {
                (
                    candidate("1", units(20), before(now, 400), None, &[]),
                    candidate("2", units(20), before(now, 400), Some(after(now, 100)), &[]),
                )
            },
            "2",
        ),
        (
            "the credit restricted to the fewest products first",
            |now| {
                (
                    candidate(
                        "1",
                        units(20),
                        before(now, 400),
                        Some(after(now, 50)),
                        &[EC2, S3],
                    ),
                    candidate("2", units(20), before(now, 400), Some(after(now, 50)), &[EC2]),
                )
            },
            "2",
        ),
        (
            "the oldest credit first",
            |now| {
                (
                    candidate("1", units(20), before(now, 400), Some(after(now, 50)), &[]),
                    candidate("2", units(20), before(now, 380), Some(after(now, 50)), &[]),
                )
            },
            "1",
        ),
    ];
    for (case, build, first) in rows {
        let (router, engine) = standalone_emulator_with_engine();
        // One instant for both credits, so two rows that differ only in one
        // attribute are alike in every other.
        let (left, right) = build(SystemTime::now());
        seed(&engine, vec![left, right]);
        let second = if first == "1" { "2" } else { "1" };
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &billing_month, &[(EC2, charge_minor)], false),
        );

        let reported = applications(&router, case).await;
        let mut expected: Vec<Application> = vec![first, second]
            .into_iter()
            .map(|credit_id| {
                (
                    billing_month.clone(),
                    credit_id.to_string(),
                    EC2.to_string(),
                    billing_state::amount(if credit_id == first {
                        balance_minor
                    } else {
                        charge_minor - balance_minor
                    }),
                    false,
                )
            })
            .collect();
        // One month's entries are reported in reverse key order, so by
        // descending credit id — not by the order the credits were applied in.
        expected.sort_by(|left, right| right.1.cmp(&left.1));
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the credit {first:?} to be applied first and {second:?} to \
             pay the rest"
        );

        let spent = reported_credit(&router, case, first).await;
        assert_eq!(
            spent["remainingAmount"]["currencyAmount"].as_str(),
            Some(billing_state::amount(0).as_str()),
            "case {case:?}: expected the credit applied first to have nothing left, got {spent}"
        );
        assert!(
            !spent["exhaustDate"].is_null(),
            "case {case:?}: expected a credit whose balance reached zero to record an \
             exhaustDate, got {spent}"
        );
        assert!(
            spent["estimatedAmount"].is_null(),
            "case {case:?}: expected no estimated balance while no bill is in flight, got {spent}"
        );
        let partly_spent = reported_credit(&router, case, second).await;
        assert_eq!(
            partly_spent["remainingAmount"]["currencyAmount"].as_str(),
            Some(billing_state::amount(2 * balance_minor - charge_minor).as_str()),
            "case {case:?}: expected the second credit to keep what the bill did not take, got \
             {partly_spent}"
        );
        assert!(
            partly_spent["exhaustDate"].is_null(),
            "case {case:?}: expected no exhaustDate for a credit with a balance left, got \
             {partly_spent}"
        );
    }
}

/// A credit that covers nothing on a bill is applied to nothing, and keeps its
/// whole balance: the history stays empty.
///
/// One row per reason a credit covers a charge not at all — the status that
/// participates in no billing run, a validity period that does not reach the
/// billing month, a product restriction the charge is outside, another currency,
/// another account, and a balance already spent.
#[tokio::test]
async fn a_credit_that_covers_nothing_is_applied_to_nothing() {
    let billing_month = month_from_now(-1);
    let rows: Vec<CoverageCase> = vec![
        ("a credit that participates in no billing run", |now| {
            let mut one = candidate("1", units(50), before(now, 400), None, &[]);
            one.credit_status = Some(CREDIT_STATUS_DISABLED.to_string());
            one
        }),
        ("a credit that expired before the billing month", |now| {
            candidate("1", units(50), before(now, 400), Some(before(now, 380)), &[])
        }),
        ("a credit that starts after the billing month", |now| {
            candidate("1", units(50), after(now, 10), Some(after(now, 400)), &[])
        }),
        ("a credit restricted to another service", |now| {
            candidate("1", units(50), before(now, 400), None, &[S3])
        }),
        ("a credit in another currency", |now| {
            let mut one = candidate("1", units(50), before(now, 400), None, &[]);
            one.initial_amount.currency_code = OTHER_CURRENCY_CODE.to_string();
            one.remaining_amount.currency_code = OTHER_CURRENCY_CODE.to_string();
            one
        }),
        ("a credit another account owns", |now| {
            let mut one = candidate("1", units(50), before(now, 400), None, &[]);
            one.account_id = OTHER_ACCOUNT_ID.to_string();
            one
        }),
        ("a credit with nothing left", |now| {
            let mut one = candidate("1", units(50), before(now, 400), None, &[]);
            one.remaining_amount.currency_amount = billing_state::amount(0);
            one
        }),
    ];
    for (case, build) in rows {
        let (router, engine) = standalone_emulator_with_engine();
        let one = build(SystemTime::now());
        let balance = one.remaining_amount.currency_amount.clone();
        seed(&engine, vec![one]);
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &billing_month, &[(EC2, units(50))], false),
        );

        assert_eq!(
            applications(&router, case).await,
            Vec::new(),
            "case {case:?}: expected a credit covering nothing to be applied to nothing"
        );
        assert_eq!(
            stored_balance(&engine, "1"),
            (balance.clone(), None, false),
            "case {case:?}: expected the credit to keep its balance of {balance:?}"
        );
    }
}

/// An application to a bill that is still in flight is FINALIZED when the bill
/// is: what the estimated balance had taken comes out of the unused balance, the
/// entry stops reporting an estimated bill, and the amount applied does not
/// change. A credit the in-flight bill took whole is exhausted only then — the
/// balance "reached zero" when the bill it went to became final.
#[tokio::test]
async fn an_application_to_an_in_flight_bill_is_finalized_with_the_bill() {
    let billing_month = month_from_now(0);
    // The case, the credit's balance and the bill's one charge, in minor units.
    let rows: Vec<(&str, i64, i64)> = vec![
        ("a bill that takes part of the credit", units(30), units(20)),
        ("a bill that takes the whole credit", units(20), units(20)),
    ];
    for (case, balance_minor, charge_minor) in rows {
        let (router, engine) = standalone_emulator_with_engine();
        let now = SystemTime::now();
        seed(
            &engine,
            vec![candidate(
                "1",
                balance_minor,
                before(now, 400),
                Some(after(now, 400)),
                &[],
            )],
        );
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &billing_month, &[(EC2, charge_minor)], true),
        );

        assert_eq!(
            applications(&router, case).await,
            vec![(
                billing_month.clone(),
                "1".to_string(),
                EC2.to_string(),
                billing_state::amount(charge_minor),
                true,
            )],
            "case {case:?}: expected the in-flight bill's charge to be covered"
        );
        assert_eq!(
            stored_balance(&engine, "1"),
            (
                billing_state::amount(balance_minor),
                Some(billing_state::amount(balance_minor - charge_minor)),
                false,
            ),
            "case {case:?}: expected an in-flight application to reduce only the estimated \
             balance"
        );

        // The same bill, now finalized: the application is the same one, and
        // what it took is spent for good.
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &billing_month, &[(EC2, charge_minor)], false),
        );
        assert_eq!(
            applications(&router, case).await,
            vec![(
                billing_month.clone(),
                "1".to_string(),
                EC2.to_string(),
                billing_state::amount(charge_minor),
                false,
            )],
            "case {case:?}: expected the finalized bill to carry the same one application"
        );
        assert_eq!(
            stored_balance(&engine, "1"),
            (
                billing_state::amount(balance_minor - charge_minor),
                None,
                balance_minor == charge_minor,
            ),
            "case {case:?}: expected the finalized application to come out of the unused \
             balance, exhausting a credit it leaves nothing of"
        );
    }
}

/// The amount a credit's balance and an allocation entry carry is read back on
/// the scale the arithmetic is done on: rendering an amount of minor units and
/// reading it again is the amount itself, and a value that states no such amount
/// is read as none at all rather than as a rounded one.
///
/// The amounts cover each boundary of the rendering: nothing, a single minor
/// unit, one short of a whole unit, a whole unit, a large amount, and the
/// negative counterpart of each — `Amount$currencyAmount` documenting that
/// "negative values represent credits that reduce a bill".
#[test]
fn an_amount_round_trips_through_the_scale_the_arithmetic_uses() {
    for minor in [0_i64, 1, 99, 100, 101, 1_234_567, -1, -99, -100, -1_234_567] {
        let rendered = billing_state::amount(minor);
        assert_eq!(
            billing_state::amount_minor(&rendered),
            Some(minor),
            "case {minor:?}: expected {rendered:?} to be read back as the amount itself"
        );
    }
    // The case, the stated amount, and the minor units it states (`None` for a
    // value stating no amount on this scale).
    let rows: Vec<(&str, &str, Option<i64>)> = vec![
        ("the modeled example", "743.21", Some(74_321)),
        ("the smallest amount a currency has", "0.01", Some(1)),
        ("a coarser fraction than a minor unit", "1.5", Some(150)),
        ("a whole number of units", "12", Some(1_200)),
        ("a finer fraction than a minor unit", "1.234", None),
        ("no digits at all", "", None),
        ("a value that is not a number", "ten", None),
        ("a fraction with no whole part", ".5", None),
    ];
    for (case, stated, expected) in rows {
        assert_eq!(
            billing_state::amount_minor(stated),
            expected,
            "case {case:?}: expected {stated:?} to state {expected:?} minor units"
        );
    }
}

/// Applying the credits again applies nothing: an application already recorded
/// is that much of the charge already covered, so a bill recorded again, and a
/// second credit minted over the wire, leave every entry and every balance where
/// they were.
#[tokio::test]
async fn applying_the_credits_again_applies_nothing() {
    let case = "the same bills and credits again";
    let billing_month = month_from_now(-1);
    let charge_minor = units(20);
    let balance_minor = units(50);
    let (router, engine) = emulator_with_issuer();
    let now = SystemTime::now();
    seed(
        &engine,
        vec![candidate(
            "1",
            balance_minor,
            before(now, 400),
            Some(after(now, 400)),
            &[],
        )],
    );
    let billed = bill(ACCOUNT_ID, &billing_month, &[(EC2, charge_minor)], false);
    record_bill(&engine, case, billed.clone());

    let expected = vec![(
        billing_month.clone(),
        "1".to_string(),
        EC2.to_string(),
        billing_state::amount(charge_minor),
        false,
    )];
    let expected_balance = (
        billing_state::amount(balance_minor - charge_minor),
        None,
        false,
    );
    assert_eq!(
        applications(&router, case).await,
        expected,
        "case {case:?}: expected the bill's charge to be covered once"
    );
    assert_eq!(
        stored_balance(&engine, "1"),
        expected_balance,
        "case {case:?}: expected the application to come out of the unused balance once"
    );

    // Recording the bill again runs the pass again; redeeming a code runs it
    // once more, with a second credit in the ledger that the bill has no charge
    // left for.
    record_bill(&engine, case, billed.clone());
    record_bill(&engine, case, billed);
    issue_code(&engine, "PROMO-AGAIN", units(10));
    let (status, body) = call(
        &router,
        "RedeemCredits",
        &json!({ "promoCode": "PROMO-AGAIN" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RedeemCredits to answer 200, got {status} with {body}"
    );

    assert_eq!(
        applications(&router, case).await,
        expected,
        "case {case:?}: expected a covered charge to be covered no further"
    );
    assert_eq!(
        stored_balance(&engine, "1"),
        expected_balance,
        "case {case:?}: expected no second application out of the same balance"
    );
}
