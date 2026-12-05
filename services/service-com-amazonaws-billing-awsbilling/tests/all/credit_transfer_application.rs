// SPDX-License-Identifier: CC0-1.0

//! The credit-application pass at a `TransferCredit`, end to end over the
//! awsJson1_0 wire.
//!
//! The RULE under test: a credit is applied to the bills of the account that
//! OWNS it, so a write that changes which account owns a credit makes every
//! application that credit owes its new owner's already-recorded bills due at
//! that instant — and the writer materialises them before answering, exactly as
//! the writers that mint a credit and the writers that record a bill do.
//! Whichever order a credit and the bill it covers reached one account in, what
//! they owe each other is readable straight after the call that completed the
//! pair, never only after some further, unrelated write. The pass is
//! convergent, so a transfer that owes nothing applies nothing and an
//! application already recorded is neither repeated nor undone.
//!
//! The rows span what the rule generalises over: the size of the moved balance
//! against the size of the new owner's bill (smaller, larger, exact, the
//! smallest amount a currency has), how many services the bill charges, which
//! accounts the credit moves between (payer to member, member to payer, member
//! to member), whether the bill is in flight or finalized, which billing month
//! it is, and each reason the moved credit covers a charge not at all (no bill,
//! another currency, a product restriction, a validity period that starts after
//! the bill's month).
//!
//! The transfer is driven over the WIRE, and what it applied is read back
//! through `GetCreditAllocationHistory` and `GetCredits`. The bills are recorded
//! in state the way every other Support charge suite of this crate records them,
//! and the credit the way the billing systems that mint one do (the seams
//! `tests/all/credit_application.rs` and `tests/all/credits.rs` own), since no
//! operation of this service bills usage.
//!
//! Entries are compared as SETS: the order
//! `GetCreditAllocationHistory` reports them in is pinned by
//! `tests/all/credit_allocation_history.rs` and
//! `tests/all/credit_allocation_family.rs`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    self as billing_state, Credit, CreditAmount,
};
use service_com_amazonaws_billing_awsbilling::{
    ComAmazonawsBillingAwsbillingState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, now_secs, ACCOUNT_ID};
use crate::business_support_account_charges::{month_from_now, units};
use crate::credit_application::{bill, record_bill, EC2, LAMBDA, S3};
use crate::credits::{credit, seed};

/// A linked account of the same consolidated billing family as the caller.
const MEMBER_A: &str = "210987654321";

/// A second linked account of that family.
const MEMBER_B: &str = "123456789012";

/// A 12-digit account id that is in no consolidated billing family of this
/// emulator.
const OUTSIDE_ACCOUNT: &str = "999999999999";

/// The one credit every emulator below holds, under the id the ledger keys it
/// by.
const CREDIT_ID: &str = "9";

/// Seconds in a day, for placing a credit's validity period.
const DAY: u64 = 24 * 60 * 60;

/// How long before the current instant a credit that covers every billing month
/// these rows bill starts. A year and more, so the period covers the current
/// month and the one before it whichever day of the month the clock is on.
const LONG_LIVED_DAYS: u64 = 400;

/// The currency the shared bill builder denominates a bill in
/// (`crate::credit_application::bill`), and so the currency a credit's balance
/// must be in to pay any of it.
const BILL_CURRENCY: &str = "USD";

/// A currency no bill below is in, for the credit that can pay none of them.
const OTHER_CURRENCY: &str = "EUR";

/// A service no bill below charges for, for the credit restricted away from
/// every charge there is. Any `appliedServiceName` is a string the bill names,
/// so this is only a name none of the rows use.
const RDS: &str = "AmazonRDS";

/// Where a credit's validity period begins — what decides which billing months
/// it can cover.
#[derive(Debug, Clone, Copy)]
enum Start {
    /// Well before every month billed below, so the credit covers them all.
    LongBefore,
    /// The first instant of the billing month `offset` whole months from the one
    /// the clock is in, so the credit covers that month and every later one and
    /// no earlier one — the period being half-open at its start.
    FirstInstantOfMonth(i32),
}

/// One allocation entry as this suite compares them: which credit was applied
/// to which service of which account's bill in which month, how much of it, and
/// whether that bill was still in flight.
type Application = (String, String, String, String, String, bool);

/// One row of the transfer table: the credit the ledger holds, where it goes,
/// and the bill its new owner already has recorded.
struct Row {
    case: &'static str,
    /// The account that owns the credit before the transfer.
    owner: &'static str,
    /// The account that owns it after — the `destinationAccountId`.
    destination: &'static str,
    /// The credit's whole balance, in minor units.
    credit_balance_minor: i64,
    /// The currency that balance is in.
    credit_currency: &'static str,
    /// Where the credit's validity period starts.
    credit_start: Start,
    /// The services the credit applies to; empty for a credit restricted to no
    /// product, which applies to every one.
    applicable_products: Vec<&'static str>,
    /// The billing month the destination's bill is for, as whole months from the
    /// one the clock is in.
    bill_month_offset: i32,
    /// The destination's per-service charges for that month, in minor units.
    destination_bill: Vec<(&'static str, i64)>,
    /// Whether that bill is still in flight rather than finalized.
    bill_in_flight: bool,
}

impl Row {
    /// A row with the credit every other varies from: a long-lived credit of the
    /// payer, restricted to no product, and a finalized bill of the current
    /// month.
    fn new(
        case: &'static str,
        owner: &'static str,
        destination: &'static str,
        credit_balance_minor: i64,
        destination_bill: Vec<(&'static str, i64)>,
    ) -> Self {
        Self {
            case,
            owner,
            destination,
            credit_balance_minor,
            credit_currency: BILL_CURRENCY,
            credit_start: Start::LongBefore,
            applicable_products: Vec::new(),
            bill_month_offset: 0,
            destination_bill,
            bill_in_flight: false,
        }
    }

    /// The billing month the destination's bill is for.
    fn billing_month(&self) -> String {
        month_from_now(self.bill_month_offset)
    }

    /// The instant the credit's validity period begins.
    fn start_instant(&self) -> SystemTime {
        match self.credit_start {
            Start::LongBefore => SystemTime::now() - Duration::from_secs(LONG_LIVED_DAYS * DAY),
            Start::FirstInstantOfMonth(offset) => {
                let (month_start, _) = month_bounds_secs(&month_from_now(offset));
                UNIX_EPOCH + Duration::from_secs(month_start as u64)
            }
        }
    }

    /// The credit this row puts in the ledger.
    fn ledger_credit(&self) -> Credit {
        let mut held = credit(CREDIT_ID, self.owner);
        let balance = CreditAmount {
            currency_code: self.credit_currency.to_string(),
            currency_amount: billing_state::amount(self.credit_balance_minor),
        };
        held.initial_amount = balance.clone();
        held.remaining_amount = balance;
        held.start_date = self.start_instant();
        held.applicable_product_names = self
            .applicable_products
            .iter()
            .map(|product| (*product).to_string())
            .collect();
        held
    }

    /// The balance the moved credit may draw on for the destination's bill: its
    /// whole balance when the credit is in the bill's currency and its validity
    /// period covers the bill's month, and nothing when it is in another
    /// currency or begins after that month has ended.
    fn balance_available_to_the_bill(&self) -> i64 {
        let (_, month_end) = month_bounds_secs(&self.billing_month());
        let starts_at = epoch_secs_f64(self.start_instant());
        if self.credit_currency == BILL_CURRENCY && starts_at < month_end {
            self.credit_balance_minor
        } else {
            0
        }
    }

    /// What the destination's bill takes out of the moved credit, service by
    /// service — the rule's own arithmetic, so a row states its bill and its
    /// balance rather than the answer.
    fn payments(&self) -> Vec<(String, i64)> {
        let mut charges: BTreeMap<String, i64> = BTreeMap::new();
        for (service, charge_minor) in &self.destination_bill {
            *charges.entry((*service).to_string()).or_default() += *charge_minor;
        }
        let mut left = self.balance_available_to_the_bill();
        let mut paid = Vec::new();
        for (service, charge_minor) in charges {
            // A credit restricted to some products pays for those only; one
            // restricted to none pays for every service.
            if !self.applicable_products.is_empty()
                && !self.applicable_products.contains(&service.as_str())
            {
                continue;
            }
            let payment = charge_minor.min(left);
            if payment <= 0 {
                continue;
            }
            left -= payment;
            paid.push((service, payment));
        }
        paid
    }

    /// The applications the rule owes after the transfer, as the history reports
    /// them.
    fn expected_applications(&self) -> Vec<Application> {
        let month = self.billing_month();
        let mut expected: Vec<Application> = self
            .payments()
            .into_iter()
            .map(|(service, payment_minor)| {
                (
                    month.clone(),
                    CREDIT_ID.to_string(),
                    self.destination.to_string(),
                    service,
                    billing_state::amount(payment_minor),
                    self.bill_in_flight,
                )
            })
            .collect();
        expected.sort();
        expected
    }

    /// What the destination's bill takes out of the credit in total.
    fn paid_minor(&self) -> i64 {
        self.payments().iter().map(|(_, paid)| *paid).sum()
    }

    /// "The unused balance of the credit" after the transfer: what an
    /// application to a FINALIZED bill took out of it, an application to a bill
    /// still in flight leaving it whole.
    fn expected_remaining_minor(&self) -> i64 {
        if self.bill_in_flight {
            self.credit_balance_minor
        } else {
            self.credit_balance_minor - self.paid_minor()
        }
    }

    /// "The estimated remaining balance, including in-flight (open) bills that
    /// have not yet been finalized", which is reported only while it differs
    /// from the unused balance.
    fn expected_estimated_minor(&self) -> Option<i64> {
        (self.bill_in_flight && self.paid_minor() > 0)
            .then(|| self.credit_balance_minor - self.paid_minor())
    }
}

/// The transfers whose applications the rule owes, spanning the moved balance
/// against the bill, the accounts the credit moves between, the bill's shape,
/// month and standing, and each reason the moved credit covers a charge not at
/// all.
fn rows() -> Vec<Row> {
    let mut in_flight = Row::new(
        "a bill of the new owner that is still in flight",
        ACCOUNT_ID,
        MEMBER_A,
        units(40),
        vec![(EC2, units(100))],
    );
    in_flight.bill_in_flight = true;

    let mut last_month = Row::new(
        "a bill of the new owner for the previous billing month",
        MEMBER_A,
        MEMBER_B,
        units(25),
        vec![(LAMBDA, units(60))],
    );
    last_month.bill_month_offset = -1;

    let mut other_currency = Row::new(
        "a credit in a currency the new owner's bill is not in",
        ACCOUNT_ID,
        MEMBER_A,
        units(80),
        vec![(EC2, units(100))],
    );
    other_currency.credit_currency = OTHER_CURRENCY;

    let mut one_product = Row::new(
        "a credit restricted to one of the services the bill charges",
        ACCOUNT_ID,
        MEMBER_B,
        units(100),
        vec![(EC2, units(30)), (S3, units(30))],
    );
    one_product.applicable_products = vec![EC2];

    let mut no_product = Row::new(
        "a credit restricted to a service the bill charges nothing for",
        MEMBER_B,
        MEMBER_A,
        units(100),
        vec![(EC2, units(30))],
    );
    no_product.applicable_products = vec![RDS];

    let mut starts_later = Row::new(
        "a credit whose validity period begins after the bill's month",
        ACCOUNT_ID,
        MEMBER_A,
        units(50),
        vec![(S3, units(90))],
    );
    starts_later.credit_start = Start::FirstInstantOfMonth(0);
    starts_later.bill_month_offset = -1;

    vec![
        Row::new(
            "a moved balance smaller than the new owner's bill",
            ACCOUNT_ID,
            MEMBER_A,
            units(40),
            vec![(EC2, units(100))],
        ),
        Row::new(
            "a moved balance larger than the new owner's bill",
            ACCOUNT_ID,
            MEMBER_B,
            units(250),
            vec![(S3, units(100))],
        ),
        Row::new(
            "a moved balance exactly covering the new owner's bill",
            MEMBER_A,
            ACCOUNT_ID,
            units(100),
            vec![(LAMBDA, units(100))],
        ),
        Row::new(
            "the smallest amount the currency has, against a larger bill",
            MEMBER_A,
            MEMBER_B,
            1,
            vec![(EC2, units(5))],
        ),
        Row::new(
            "a bill charging three services, the balance covering two of them",
            ACCOUNT_ID,
            MEMBER_A,
            units(120),
            vec![(LAMBDA, units(50)), (EC2, units(100)), (S3, units(70))],
        ),
        Row::new(
            "two lines of one service on the new owner's bill",
            MEMBER_B,
            MEMBER_A,
            units(100),
            vec![(EC2, units(30)), (EC2, units(45))],
        ),
        Row::new(
            "a new owner with no bill recorded at all",
            ACCOUNT_ID,
            MEMBER_A,
            units(100),
            Vec::new(),
        ),
        in_flight,
        last_month,
        other_currency,
        one_product,
        no_product,
        starts_later,
    ]
}

/// One router over ONE shared engine — what `core/router` builds in production,
/// so every call in a test observes the same state — holding a consolidated
/// billing family of the caller plus [`MEMBER_A`] and [`MEMBER_B`].
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let mut state = state.lock();
        state
            .consolidated_billing_family
            .insert(MEMBER_A.to_string(), "Linked Account A".to_string());
        state
            .consolidated_billing_family
            .insert(MEMBER_B.to_string(), "Linked Account B".to_string());
    }
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// An instant in epoch seconds, the scale this service's validity periods are
/// compared on.
fn epoch_secs_f64(at: SystemTime) -> f64 {
    at.duration_since(UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64()
}

/// The first and the last instant of a billing month, in epoch seconds: the
/// half-open period a credit's validity period must reach into to cover it.
fn month_bounds_secs(billing_month: &str) -> (f64, f64) {
    let (start, end) = billing_state::month_period(billing_month).expect("a calendar month");
    (
        billing_state::date_time_secs(&start),
        billing_state::date_time_secs(&end),
    )
}

/// The first instant of a billing month, as the epoch seconds a request carries
/// for a modeled `Timestamp`.
fn month_start_secs(billing_month: &str) -> i64 {
    month_bounds_secs(billing_month).0 as i64
}

/// Send one `TransferCredit` call.
async fn transfer(
    router: &MultiServiceRouter,
    credit_id: &str,
    destination_account_id: &str,
    dry_run: Option<bool>,
) -> (u16, Value) {
    let mut body = json!({
        "creditId": credit_id,
        "destinationAccountId": destination_account_id,
    });
    if let Some(flag) = dry_run {
        body["dryRun"] = json!(flag);
    }
    call(router, "TransferCredit", &body).await
}

/// Every application `GetCreditAllocationHistory` reports for the whole
/// consolidated billing family, as a set.
///
/// The read is made FOR the payer account, whose history covers the bills of
/// every member of its family, so one read sees whichever account's bill a
/// credit was applied to. The window runs from the first instant of the previous
/// billing month to the current instant, which covers every month these rows
/// bill.
async fn applications(router: &MultiServiceRouter, case: &str) -> Vec<Application> {
    let (status, body) = call(
        router,
        "GetCreditAllocationHistory",
        &json!({
            "accountId": ACCOUNT_ID,
            "startDate": month_start_secs(&month_from_now(-1)),
            "endDate": now_secs(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetCreditAllocationHistory to answer 200, got {status} with \
         {body}"
    );
    let mut entries: Vec<Application> = body["creditAllocationHistoryList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the history must be a list, got {body}"))
        .iter()
        .map(|entry| {
            let field = |name: &str| entry[name].as_str().unwrap_or_default().to_string();
            (
                field("billingMonth"),
                field("creditId"),
                field("accountId"),
                field("appliedServiceName"),
                entry["creditAmount"]["currencyAmount"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                entry["isEstimatedBill"].as_bool().unwrap_or_default(),
            )
        })
        .collect();
    entries.sort();
    entries
}

/// The `CreditData` `GetCredits` reports for [`CREDIT_ID`] when `account_id`
/// owns it — the read every balance assertion here goes through, so it reports
/// the owner as well.
async fn reported_credit(router: &MultiServiceRouter, case: &str, account_id: &str) -> Value {
    let (status, body) = call(router, "GetCredits", &crate::credits::request(account_id, 300)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetCredits to answer 200, got {status} with {body}"
    );
    body["credits"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: credits must be a list, got {body}"))
        .iter()
        .find(|reported| {
            reported["creditId"].as_str() == Some(CREDIT_ID)
                && reported["accountId"].as_str() == Some(account_id)
        })
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: {account_id} must be reported to own {CREDIT_ID}, got {body}")
        })
}

/// A long-lived credit of `owner`, restricted to no product, with
/// `balance_minor` of the bill currency left — the credit the tests outside the
/// table move.
fn long_lived_credit(owner: &'static str, balance_minor: i64) -> Credit {
    Row::new("", owner, owner, balance_minor, Vec::new()).ledger_credit()
}

#[tokio::test]
async fn a_transfer_applies_the_moved_credit_to_the_new_owners_recorded_bills() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = emulator();
        // The bill is recorded BEFORE the credit enters the ledger, so the pass
        // each recording runs has no credit of that account to apply: every
        // application the reads below find is one this transfer owed.
        if !row.destination_bill.is_empty() {
            record_bill(
                &engine,
                case,
                bill(
                    row.destination,
                    &row.billing_month(),
                    &row.destination_bill,
                    row.bill_in_flight,
                ),
            );
        }
        seed(&engine, vec![row.ledger_credit()]);

        let before = applications(&router, case).await;
        assert!(
            before.is_empty(),
            "case {case:?}: expected no application before the transfer, got {before:?}"
        );

        let (status, body) = transfer(&router, CREDIT_ID, row.destination, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected TransferCredit to answer 200, got {status} with {body}"
        );
        // The answer reports the balance the transfer MOVED, which is what the
        // applications it then makes due are taken out of.
        assert_eq!(
            body["amount"].as_str(),
            Some(billing_state::amount(row.credit_balance_minor).as_str()),
            "case {case:?}: expected the moved available balance, got {body}"
        );

        let got = applications(&router, case).await;
        let expected = row.expected_applications();
        assert_eq!(
            got, expected,
            "case {case:?}: expected the transfer to materialise {expected:?}, got {got:?}"
        );

        let reported = reported_credit(&router, case, row.destination).await;
        let remaining = billing_state::amount(row.expected_remaining_minor());
        assert_eq!(
            reported["remainingAmount"]["currencyAmount"].as_str(),
            Some(remaining.as_str()),
            "case {case:?}: expected an unused balance of {remaining}, got {reported}"
        );
        match row.expected_estimated_minor() {
            Some(estimated_minor) => {
                let estimated = billing_state::amount(estimated_minor);
                assert_eq!(
                    reported["estimatedAmount"]["currencyAmount"].as_str(),
                    Some(estimated.as_str()),
                    "case {case:?}: expected an estimated balance of {estimated}, got {reported}"
                );
            }
            None => assert!(
                reported["estimatedAmount"].is_null(),
                "case {case:?}: expected no estimated balance while no bill is in flight, got \
                 {reported}"
            ),
        }
        let exhausted = row.expected_remaining_minor() == 0;
        assert_eq!(
            !reported["exhaustDate"].is_null(),
            exhausted,
            "case {case:?}: expected exhaustDate recorded = {exhausted}, got {reported}"
        );
    }
}

#[tokio::test]
async fn a_transfer_keeps_the_former_owners_applications_and_covers_the_new_owners_bill() {
    let case = "a credit already applied to its former owner's bill";
    let (router, engine) = emulator();
    let month = month_from_now(0);
    seed(&engine, vec![long_lived_credit(ACCOUNT_ID, units(100))]);
    // Recording the payer's bill makes an application due and materialises it:
    // 30 of the credit's 100 covers that charge.
    record_bill(&engine, case, bill(ACCOUNT_ID, &month, &[(EC2, units(30))], false));
    // The member's bill is recorded while the credit is still the payer's, so
    // the pass that runs for it owes nothing.
    record_bill(&engine, case, bill(MEMBER_A, &month, &[(S3, units(50))], false));

    let payer_application: Application = (
        month.clone(),
        CREDIT_ID.to_string(),
        ACCOUNT_ID.to_string(),
        EC2.to_string(),
        billing_state::amount(units(30)),
        false,
    );
    let before = applications(&router, case).await;
    assert_eq!(
        before,
        vec![payer_application.clone()],
        "case {case:?}: expected the bill of the owning account to be covered on recording, got \
         {before:?}"
    );

    let (status, body) = transfer(&router, CREDIT_ID, MEMBER_A, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected TransferCredit to answer 200, got {status} with {body}"
    );
    assert_eq!(
        body["amount"].as_str(),
        Some(billing_state::amount(units(70)).as_str()),
        "case {case:?}: expected the balance left after the earlier application, got {body}"
    );

    let mut expected = vec![
        payer_application,
        (
            month,
            CREDIT_ID.to_string(),
            MEMBER_A.to_string(),
            S3.to_string(),
            billing_state::amount(units(50)),
            false,
        ),
    ];
    expected.sort();
    let got = applications(&router, case).await;
    assert_eq!(
        got, expected,
        "case {case:?}: expected the earlier application kept and the new owner's bill covered, \
         got {got:?}"
    );

    let reported = reported_credit(&router, case, MEMBER_A).await;
    let remaining = billing_state::amount(units(20));
    assert_eq!(
        reported["remainingAmount"]["currencyAmount"].as_str(),
        Some(remaining.as_str()),
        "case {case:?}: expected an unused balance of {remaining}, got {reported}"
    );
}

#[tokio::test]
async fn transferring_the_credit_on_applies_nothing_already_applied() {
    let case = "the credit moved on after its application was recorded";
    let (router, engine) = emulator();
    let month = month_from_now(0);
    record_bill(&engine, case, bill(MEMBER_A, &month, &[(EC2, units(40))], false));
    seed(&engine, vec![long_lived_credit(ACCOUNT_ID, units(100))]);

    let (status, body) = transfer(&router, CREDIT_ID, MEMBER_A, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the first transfer to answer 200, got {status} with {body}"
    );
    let first = applications(&router, case).await;
    let expected = vec![(
        month,
        CREDIT_ID.to_string(),
        MEMBER_A.to_string(),
        EC2.to_string(),
        billing_state::amount(units(40)),
        false,
    )];
    assert_eq!(
        first, expected,
        "case {case:?}: expected the transfer to cover the new owner's bill, got {first:?}"
    );

    // The credit moves on to an account with no bill: the pass runs again over
    // the same bills and the same credit, and a charge already covered is
    // covered once.
    let (status, body) = transfer(&router, CREDIT_ID, MEMBER_B, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the second transfer to answer 200, got {status} with {body}"
    );
    let again = applications(&router, case).await;
    assert_eq!(
        again, first,
        "case {case:?}: expected a second pass to record nothing further, got {again:?}"
    );

    let reported = reported_credit(&router, case, MEMBER_B).await;
    let remaining = billing_state::amount(units(60));
    assert_eq!(
        reported["remainingAmount"]["currencyAmount"].as_str(),
        Some(remaining.as_str()),
        "case {case:?}: expected a second pass to consume nothing further, got {reported}"
    );
}

#[tokio::test]
async fn a_call_that_performs_no_transfer_applies_nothing() {
    // (case, the destination asked for, dryRun, the status the call answers)
    let cases: Vec<(&str, &str, Option<bool>, u16)> = vec![
        ("a dry run", MEMBER_A, Some(true), 200),
        (
            "a destination outside the consolidated billing family",
            OUTSIDE_ACCOUNT,
            None,
            400,
        ),
    ];

    for (case, destination, dry_run, expected_status) in cases {
        let (router, engine) = emulator();
        let month = month_from_now(0);
        record_bill(&engine, case, bill(MEMBER_A, &month, &[(EC2, units(40))], false));
        seed(&engine, vec![long_lived_credit(ACCOUNT_ID, units(100))]);

        let (status, body) = transfer(&router, CREDIT_ID, destination, dry_run).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} with {body}"
        );
        if expected_status != 200 {
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {body}"
            );
        }

        let got = applications(&router, case).await;
        assert!(
            got.is_empty(),
            "case {case:?}: expected a call that moves no credit to apply nothing, got {got:?}"
        );
        let reported = reported_credit(&router, case, ACCOUNT_ID).await;
        let whole = billing_state::amount(units(100));
        assert_eq!(
            reported["remainingAmount"]["currencyAmount"].as_str(),
            Some(whole.as_str()),
            "case {case:?}: expected the credit to keep its whole balance, got {reported}"
        );
    }
}
