// SPDX-License-Identifier: CC0-1.0

//! A credit that participates in no billing run, end to end over the awsJson1_0
//! wire.
//!
//! The RULE under test: the status that says a credit "participates in billing
//! runs" decides only whether the credit-application pass APPLIES it to a
//! charge — a credit recording `DISABLED` is applied to none — while an
//! application the pass had already recorded against a bill that was then in
//! flight is still finalized when that same bill is recorded as finalized: the
//! amount it took comes out of the credit's unused balance, `exhaustDate` is
//! recorded once that balance reaches zero, and the entry stops reporting an
//! in-flight bill. Finalizing is bookkeeping on money already committed to that
//! bill, not a new application of the credit.
//!
//! That is also what makes `SplitCredit`'s "a reserved amount stays on the
//! original credit and still applies to that bill" true of the credit the split
//! cancels: the reservation the split leaves on it is exactly such an
//! application.
//!
//! The rows span what the rule generalises over: how the credit came to
//! participate in no billing run (the cancellation `SplitCredit` performs over
//! the wire, and the status AWS's billing systems record on a credit they
//! disable), how much of the credit's balance the in-flight bill took (part of
//! it, all of it), and how many services of that bill it was applied to (one,
//! two).
//!
//! The wire harness (`call`, `standalone_emulator_with_engine`, `ACCOUNT_ID`),
//! the bill and credit builders and the readers of the two reports are the ones
//! `billing_views.rs`, `business_support_account_charges.rs`, `credits.rs` and
//! `credit_application.rs` own.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state as billing_state;
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, standalone_emulator_with_engine, ACCOUNT_ID};
use crate::business_support_account_charges::{month_from_now, units};
use crate::credit_application::{
    after, applications, before, bill, candidate, record_bill, reported_credit, Application,
    CREDIT_STATUS_DISABLED, EC2, LAMBDA, S3,
};
use crate::credits::seed;

/// The id the ledger holds the one seeded credit under.
const CREDIT_ID: &str = "1";

/// How a credit came to participate in no billing run.
#[derive(Debug, Clone)]
enum Cancellation {
    /// `SplitCredit` over the wire, which "cancels the original credit": the
    /// portions its available balance is divided into, as the request states
    /// them.
    Split(Vec<&'static str>),
    /// The `DISABLED` status recorded on the credit, which no operation of this
    /// API sets — AWS's billing systems do, the way they mint the credit
    /// itself.
    StatusRecorded,
}

/// One row: the credit, the in-flight bill it is applied to, how it is then
/// cancelled, and the balances and entries the rule owes afterwards. Amounts are
/// in the minor units the store holds money in.
struct Row {
    case: &'static str,
    /// The credit's whole balance.
    balance_minor: i64,
    /// The per-service charges of the bill, recorded as still in flight.
    lines: Vec<(&'static str, i64)>,
    cancel: Cancellation,
    /// The application the in-flight bill owes per service.
    applied: Vec<(&'static str, i64)>,
    /// The unused balance the credit holds once cancelled.
    cancelled_remaining_minor: i64,
    /// The estimated balance it holds then.
    cancelled_estimated_minor: i64,
    /// The unused balance left once the bill is finalized.
    finalized_remaining_minor: i64,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a credit a split cancelled, its reserved amount in flight",
            balance_minor: units(1000),
            lines: vec![(EC2, units(400))],
            // The available balance is the estimated one, 600.00, and "each
            // portion must be at least 100.00 in the currency of the credit".
            cancel: Cancellation::Split(vec!["300.00", "300.00"]),
            applied: vec![(EC2, units(400))],
            cancelled_remaining_minor: units(400),
            cancelled_estimated_minor: 0,
            finalized_remaining_minor: 0,
        },
        Row {
            case: "a credit a split cancelled, with two services in flight",
            balance_minor: units(1000),
            lines: vec![(EC2, units(400)), (S3, units(200))],
            cancel: Cancellation::Split(vec!["200.00", "200.00"]),
            applied: vec![(EC2, units(400)), (S3, units(200))],
            cancelled_remaining_minor: units(600),
            cancelled_estimated_minor: 0,
            finalized_remaining_minor: 0,
        },
        Row {
            case: "a disabled credit with part of its balance in flight",
            balance_minor: units(1000),
            lines: vec![(EC2, units(400))],
            cancel: Cancellation::StatusRecorded,
            applied: vec![(EC2, units(400))],
            cancelled_remaining_minor: units(1000),
            cancelled_estimated_minor: units(600),
            finalized_remaining_minor: units(600),
        },
        Row {
            case: "a disabled credit with its whole balance in flight",
            balance_minor: units(400),
            lines: vec![(EC2, units(400))],
            cancel: Cancellation::StatusRecorded,
            applied: vec![(EC2, units(400))],
            cancelled_remaining_minor: units(400),
            cancelled_estimated_minor: 0,
            finalized_remaining_minor: 0,
        },
        Row {
            case: "a disabled credit with two services in flight",
            balance_minor: units(1000),
            lines: vec![(EC2, units(400)), (S3, units(200))],
            cancel: Cancellation::StatusRecorded,
            applied: vec![(EC2, units(400)), (S3, units(200))],
            cancelled_remaining_minor: units(1000),
            cancelled_estimated_minor: units(400),
            finalized_remaining_minor: units(400),
        },
    ]
}

/// What the account's credit reports of its consumption over the wire: the
/// unused balance, the estimated balance (absent while nothing is in flight),
/// whether a date the balance reached zero is recorded, and the status that says
/// whether it participates in billing runs.
async fn reported_consumption(
    router: &MultiServiceRouter,
    case: &str,
) -> (String, Option<String>, bool, Option<String>) {
    let reported = reported_credit(router, case, CREDIT_ID).await;
    (
        reported["remainingAmount"]["currencyAmount"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        reported["estimatedAmount"]["currencyAmount"]
            .as_str()
            .map(str::to_string),
        !reported["exhaustDate"].is_null(),
        reported["creditStatus"].as_str().map(str::to_string),
    )
}

/// The entries the history owes for one credit's applications to one month's
/// bill: one per service, reported in DESCENDING service order (one month's
/// entries are walked in reverse key order).
fn expected_entries(
    billing_month: &str,
    applied: &[(&str, i64)],
    in_flight: bool,
) -> Vec<Application> {
    let mut entries: Vec<Application> = applied
        .iter()
        .map(|(service, amount_minor)| {
            (
                billing_month.to_string(),
                CREDIT_ID.to_string(),
                (*service).to_string(),
                billing_state::amount(*amount_minor),
                in_flight,
            )
        })
        .collect();
    entries.sort_by(|left, right| right.2.cmp(&left.2));
    entries
}

/// Record the `DISABLED` status on the seeded credit, the way the billing
/// systems that disable one do: no operation of this API sets a credit's status.
fn record_disabled_status(engine: &Arc<engine::InMemoryEngine>, case: &str) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    let credit = state
        .credits
        .get_mut(CREDIT_ID)
        .unwrap_or_else(|| panic!("case {case:?}: the store must hold the seeded credit"));
    credit.credit_status = Some(CREDIT_STATUS_DISABLED.to_string());
}

/// Split the seeded credit into `portions` over the wire, which cancels it.
async fn split(router: &MultiServiceRouter, case: &str, portions: &[&str]) {
    let body = json!({
        "creditId": CREDIT_ID,
        "portions": portions
            .iter()
            .map(|amount| json!({ "amount": amount }))
            .collect::<Vec<Value>>(),
    });
    let (status, answered) = call(router, "SplitCredit", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the split must answer 200, got {status} with {answered}"
    );
    assert_eq!(
        answered["childCredits"].as_array().map(Vec::len),
        Some(portions.len()),
        "case {case:?}: the split must report one new credit per portion, got {answered}"
    );
}

/// A credit that participates in no billing run still has its in-flight
/// application finalized with the bill, and is applied to no further charge.
#[tokio::test]
async fn a_cancelled_credit_still_has_its_in_flight_application_finalized() {
    let billing_month = month_from_now(0);
    // A bill of ANOTHER month, which the cancelled credit's validity period
    // covers as well, so only its status can keep it from paying that charge.
    let other_month = month_from_now(-1);
    for row in rows() {
        let case = row.case;
        let (router, engine) = standalone_emulator_with_engine();
        let now = SystemTime::now();
        seed(
            &engine,
            vec![candidate(
                CREDIT_ID,
                row.balance_minor,
                before(now, 400),
                Some(after(now, 400)),
                &[],
            )],
        );
        let applied_total: i64 = row.applied.iter().map(|(_, minor)| *minor).sum();

        // The bill, still in flight: the application reduces only the estimated
        // balance, and the entry reports an in-flight bill.
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &billing_month, &row.lines, true),
        );
        assert_eq!(
            applications(&router, case).await,
            expected_entries(&billing_month, &row.applied, true),
            "case {case:?}: expected the in-flight bill's charges to be covered"
        );
        assert_eq!(
            reported_consumption(&router, case).await,
            (
                billing_state::amount(row.balance_minor),
                Some(billing_state::amount(row.balance_minor - applied_total)),
                false,
                None,
            ),
            "case {case:?}: expected an in-flight application to reduce only the estimated \
             balance"
        );

        // The credit stops participating in billing runs.
        match &row.cancel {
            Cancellation::Split(portions) => split(&router, case, portions).await,
            Cancellation::StatusRecorded => record_disabled_status(&engine, case),
        }
        assert_eq!(
            reported_consumption(&router, case).await,
            (
                billing_state::amount(row.cancelled_remaining_minor),
                Some(billing_state::amount(row.cancelled_estimated_minor)),
                false,
                Some(CREDIT_STATUS_DISABLED.to_string()),
            ),
            "case {case:?}: expected the cancelled credit to keep the amount reserved for the \
             bill that isn't finalized, and no available balance"
        );
        assert_eq!(
            applications(&router, case).await,
            expected_entries(&billing_month, &row.applied, true),
            "case {case:?}: expected the cancellation to leave the recorded application alone"
        );

        // The SAME bill, now finalized: what the application took is spent for
        // good, whatever the credit's status says about billing runs.
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &billing_month, &row.lines, false),
        );
        let finalized = expected_entries(&billing_month, &row.applied, false);
        assert_eq!(
            applications(&router, case).await,
            finalized,
            "case {case:?}: expected the finalized bill to carry the same applications, \
             reporting no in-flight bill"
        );
        assert_eq!(
            reported_consumption(&router, case).await,
            (
                billing_state::amount(row.finalized_remaining_minor),
                None,
                row.finalized_remaining_minor == 0,
                Some(CREDIT_STATUS_DISABLED.to_string()),
            ),
            "case {case:?}: expected the finalized application to come out of the unused \
             balance, exhausting a credit it leaves nothing of"
        );

        // A charge the cancelled credit was never applied to: it participates in
        // no billing run, so it pays none of it and keeps every balance.
        record_bill(
            &engine,
            case,
            bill(ACCOUNT_ID, &other_month, &[(LAMBDA, units(50))], false),
        );
        assert_eq!(
            applications(&router, case).await,
            finalized,
            "case {case:?}: expected a cancelled credit to be applied to no further charge"
        );
        assert_eq!(
            reported_consumption(&router, case).await,
            (
                billing_state::amount(row.finalized_remaining_minor),
                None,
                row.finalized_remaining_minor == 0,
                Some(CREDIT_STATUS_DISABLED.to_string()),
            ),
            "case {case:?}: expected a cancelled credit to keep its balance"
        );
    }
}
