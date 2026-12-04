// SPDX-License-Identifier: CC0-1.0

//! The `GetCreditAllocationHistory` window rule, read off EVERY ordered pair of
//! candidate bounds rather than a hand-picked table.
//!
//! The one rule: the window is HALF-OPEN and selects whole billing periods by
//! their own START — a billing month is reported exactly when the first instant
//! of its UTC calendar month falls at or after `startDate` and before `endDate`
//! ("you get credit allocations for bills whose billing period starts on or
//! after `startDate` and before `endDate`. If `startDate` is in the middle of a
//! billing period, that period isn't included", with `endDate` "the exclusive
//! end date of the range": smithy_query doc,
//! `GetCreditAllocationHistoryRequest$startDate` and `$endDate`).
//!
//! `credit_allocation_window_months.rs` states that rule over named windows;
//! this suite is the same rule as an INVARIANT, checked exhaustively over the
//! cross product of four bound positions inside each of five consecutive
//! calendar months (a month's own first instant, one second past it, the middle
//! of the month, and its last second) — every window those instants can spell,
//! in both the months that hold an allocation and the months that hold none.
//! The expected answer is derived from the rule by the civil-calendar helpers
//! this operation's suites share (`credit_allocation_history.rs`), so no case
//! carries a hand-copied answer.
//!
//! The emulator runs no billing pipeline, so nothing applies a credit to a bill
//! and the store is empty on a fresh emulator: like this operation's other
//! suites, the seeds below go into state directly (the same shared engine the
//! router hands every handler) and the API is then asked what it reports.

use serde_json::json;
use service_com_amazonaws_billing_awsbilling::state::{CreditAllocation, CreditAmount};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use std::sync::Arc;

use crate::credit_allocation_history::{
    at, billing_month, call, emulator, month_begins, next_month, reported_months, ACCOUNT_ID,
};

/// The consecutive calendar months the candidate bounds are taken from, as
/// `(year, month)`: a year boundary in the middle, and both months that hold an
/// allocation and months that hold none.
const CALENDAR: [(i64, i64); 5] = [(2024, 12), (2025, 1), (2025, 2), (2025, 3), (2025, 4)];

/// The months that hold one allocation of the caller's own account. A strict
/// subset of [`CALENDAR`], so a selected month can be one with no allocation
/// (which reports nothing) as well as one with an allocation.
const SEEDED: [(i64, i64); 3] = [(2025, 1), (2025, 2), (2025, 4)];

/// Every candidate window bound, as `(case, epoch seconds)`, in ascending
/// order: for each calendar month its own first instant, one second past it, an
/// instant in the middle of it, and its last second.
fn candidate_bounds() -> Vec<(String, i64)> {
    let mut bounds = Vec::new();
    for month in CALENDAR {
        let name = billing_month(month);
        let begins = month_begins(month);
        let next_begins = month_begins(next_month(month));
        bounds.push((format!("{name} first instant"), begins));
        bounds.push((format!("{name} first instant + 1s"), begins + 1));
        bounds.push((format!("{name} mid-month"), at(month.0, month.1, 14, 12)));
        bounds.push((format!("{name} last second"), next_begins - 1));
    }
    bounds
}

/// Put one allocation in each seeded billing month.
fn seed(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for month in SEEDED {
        let month = billing_month(month);
        assert!(
            state.record_credit_allocation(CreditAllocation {
                credit_id: "7".to_string(),
                credit_amount: CreditAmount {
                    currency_code: "USD".to_string(),
                    currency_amount: "31.50".to_string(),
                },
                description: None,
                account_id: ACCOUNT_ID.to_string(),
                applied_service_name: "Amazon Elastic Compute Cloud".to_string(),
                billing_month: month.clone(),
                is_estimated_bill: false,
            }),
            "setup: the seeded allocation of {month:?} must fit in the store"
        );
    }
}

/// The billing months the RULE selects for the window `start..end`, newest
/// first: every seeded month whose own first instant falls at or after `start`
/// and before `end`.
fn selected_by_the_rule(start: i64, end: i64) -> Vec<String> {
    let mut months: Vec<String> = SEEDED
        .into_iter()
        .filter(|month| (start..end).contains(&month_begins(*month)))
        .map(billing_month)
        .collect();
    months.sort_by(|left, right| right.cmp(left));
    months
}

#[tokio::test]
async fn every_window_reports_exactly_the_periods_that_start_inside_it() {
    let (router, engine) = emulator();
    seed(&engine);

    let bounds = candidate_bounds();
    // Every ordered pair of distinct candidate instants spells one window; the
    // bounds are ascending, so the earlier one is always a `startDate` strictly
    // before its `endDate`. The widest of them spans five calendar months, well
    // inside the published 24-calendar-month maximum, so each is accepted.
    for (lower, (start_case, start)) in bounds.iter().enumerate() {
        for (end_case, end) in bounds.iter().skip(lower + 1) {
            let case = format!("{start_case} .. {end_case}");
            let request = json!({ "accountId": ACCOUNT_ID, "startDate": start, "endDate": end });
            let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} {body:?}"
            );
            let expected = selected_by_the_rule(*start, *end);
            let got = reported_months(&body);
            assert_eq!(
                got, expected,
                "case {case:?}: expected the months {expected:?}, got {got:?}"
            );
            assert_eq!(
                body["partialResults"],
                json!(false),
                "case {case:?}: every month is answered from the store, got {body:?}"
            );
        }
    }

    // Those reads wrote nothing: the documented one-month recipe still reports
    // exactly the month it names, for every seeded month.
    for month in SEEDED {
        let case = billing_month(month);
        let request = json!({
            "accountId": ACCOUNT_ID,
            "startDate": month_begins(month),
            "endDate": month_begins(next_month(month)),
        });
        let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
        let got = reported_months(&body);
        assert_eq!(
            (status, got.as_slice()),
            (200, [case.clone()].as_slice()),
            "case {case:?}: the reads above must leave the store as it was, got {body:?}"
        );
    }
}
