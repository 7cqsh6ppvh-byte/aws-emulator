// SPDX-License-Identifier: CC0-1.0

//! WHICH billing months a `GetCreditAllocationHistory` window selects, end to
//! end over the awsJson1_0 wire.
//!
//! The one rule every assertion here is about: the window is HALF-OPEN and
//! selects whole billing periods by their own START, so a billing month is
//! reported exactly when the first instant of its UTC calendar month falls at
//! or after `startDate` and before `endDate` — the model's "you get credit
//! allocations for bills whose billing period starts on or after `startDate`
//! and before `endDate`. If `startDate` is in the middle of a billing period,
//! that period isn't included", with `endDate` "the exclusive end date of the
//! range" (smithy_query doc, `GetCreditAllocationHistoryRequest$startDate` and
//! `$endDate`).
//!
//! The rows span what the rule generalises over: where each bound sits inside
//! its own month (its first instant, the middle of it, its last hours), the
//! width of the window (one second, part of a month, one month, several, the
//! published 24-calendar-month maximum), where it sits on the calendar (a leap
//! February, a year boundary, past every persisted month) and how many months
//! it selects (none, one, many). Each row names only the window; what it must
//! report is derived from the rule itself, applied to the seeded months by this
//! test's own civil-calendar arithmetic, so no row restates a hand-copied
//! answer.
//!
//! The emulator runs no billing pipeline, so nothing applies a credit to a bill
//! and the store is empty on a fresh emulator: like this operation's other
//! suites, the seeds below go into state directly (the same shared engine the
//! router hands every handler) and the API is then asked what it reports.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{CreditAllocation, CreditAmount};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use std::sync::Arc;

use crate::credit_allocation_history::{at, call, emulator, error_code, reported, ACCOUNT_ID};

/// One billing month holding one allocation of the caller's own account, as
/// `(year, month)` — the whole calendar this suite asks about.
///
/// A leap February and the month after it, a year boundary, and months far
/// enough apart that one window cannot reach from the first to the last without
/// passing the published 24-calendar-month bound.
const SEEDED: [(i64, i64); 8] = [
    (2024, 2),
    (2024, 3),
    (2024, 11),
    (2024, 12),
    (2025, 1),
    (2025, 2),
    (2025, 3),
    (2026, 1),
];

/// A `(year, month)` as the modeled `BillingMonth` `YYYY-MM` string.
fn billing_month((year, month): (i64, i64)) -> String {
    format!("{year:04}-{month:02}")
}

/// The month after `(year, month)` on the civil calendar.
fn next_month((year, month): (i64, i64)) -> (i64, i64) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

/// The first instant of `(year, month)` in Unix epoch seconds — the instant the
/// rule places inside or outside a window.
fn month_begins((year, month): (i64, i64)) -> i64 {
    at(year, month, 1, 0)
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
                    currency_amount: "12.00".to_string(),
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

/// The billing months a response reports, in the order it reports them.
fn reported_months(body: &Value) -> Vec<String> {
    reported(body).into_iter().map(|entry| entry.0).collect()
}

#[tokio::test]
async fn a_window_selects_the_billing_months_whose_period_starts_inside_it() {
    let (router, engine) = emulator();
    seed(&engine);

    // (case, startDate, endDate)
    let windows: Vec<(&str, i64, i64)> = vec![
        (
            "a month named by its own two bounds, the documented recipe",
            at(2025, 2, 1, 0),
            at(2025, 3, 1, 0),
        ),
        (
            "a month's first instant to an instant inside that month",
            at(2025, 2, 1, 0),
            at(2025, 2, 14, 12),
        ),
        (
            "a start in the middle of a period, ending inside it",
            at(2025, 2, 14, 12),
            at(2025, 3, 1, 0),
        ),
        (
            "a start in the middle of a period, reaching into the next one",
            at(2025, 2, 14, 12),
            at(2025, 3, 15, 0),
        ),
        (
            "a start on the last hour of a month",
            at(2024, 11, 30, 23),
            at(2025, 1, 1, 0),
        ),
        (
            "an end at a month's first instant",
            at(2024, 12, 1, 0),
            at(2025, 2, 1, 0),
        ),
        (
            "an end one second past a month's first instant",
            at(2024, 12, 1, 0),
            at(2025, 2, 1, 0) + 1,
        ),
        (
            "a window one second wide, inside one period",
            at(2025, 1, 10, 5),
            at(2025, 1, 10, 5) + 1,
        ),
        (
            "a window one second wide, at a period's first instant",
            at(2025, 1, 1, 0),
            at(2025, 1, 1, 0) + 1,
        ),
        (
            "a window across a year boundary",
            at(2024, 11, 1, 0),
            at(2025, 3, 1, 0),
        ),
        (
            "a window over a leap February, named by its own bounds",
            at(2024, 2, 1, 0),
            at(2024, 3, 1, 0),
        ),
        (
            "a start on a leap day, reaching into March",
            at(2024, 2, 29, 12),
            at(2024, 3, 31, 23),
        ),
        (
            // The published bound: "the range can't exceed 24 calendar months".
            "the widest accepted window, 24 calendar months",
            at(2024, 2, 1, 0),
            at(2026, 2, 1, 0),
        ),
        (
            "a window past every persisted month",
            at(2026, 6, 1, 0),
            at(2026, 7, 1, 0),
        ),
        (
            "a window before every persisted month",
            at(2023, 6, 1, 0),
            at(2024, 1, 1, 0),
        ),
    ];

    for (case, start, end) in windows {
        let request = json!({ "accountId": ACCOUNT_ID, "startDate": start, "endDate": end });
        let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {body:?}"
        );
        let expected = selected_by_the_rule(start, end);
        let got = reported_months(&body);
        assert_eq!(
            got, expected,
            "case {case:?}: expected the months {expected:?}, got {got:?}"
        );
    }
}

#[tokio::test]
async fn the_documented_one_month_recipe_reports_exactly_that_month() {
    // "To get one billing month, set startDate to the first day of that month.
    // Then set endDate to the first day of the next month. Use 00:00 UTC for
    // both." — every seeded month, including the one a year boundary follows and
    // the leap February.
    let (router, engine) = emulator();
    seed(&engine);

    for month in SEEDED {
        let case = billing_month(month);
        let request = json!({
            "accountId": ACCOUNT_ID,
            "startDate": month_begins(month),
            "endDate": month_begins(next_month(month)),
        });
        let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {body:?}"
        );
        let got = reported_months(&body);
        assert_eq!(
            got,
            vec![case.clone()],
            "case {case:?}: expected that one month, got {got:?}"
        );
    }
}

#[tokio::test]
async fn the_published_bound_counts_the_months_the_window_selects() {
    // "The range can't exceed 24 calendar months" (smithy_query doc,
    // `GetCreditAllocationHistoryRequest$startDate`): the bound is counted over
    // the months the window selects, so where its two bounds sit inside their
    // own months decides how many months a given distance selects.
    let (router, engine) = emulator();
    seed(&engine);

    // (case, startDate, endDate, the months the window selects, accepted?)
    let rows: Vec<(&str, i64, i64, i64, bool)> = vec![
        ("one month, the documented recipe", at(2025, 2, 1, 0), at(2025, 3, 1, 0), 1, true),
        (
            "24 months, both bounds at a month's first instant",
            at(2024, 2, 1, 0),
            at(2026, 2, 1, 0),
            24,
            true,
        ),
        (
            "24 months, both bounds in the middle of their months",
            at(2024, 1, 15, 0),
            at(2026, 1, 20, 0),
            24,
            true,
        ),
        (
            // One past the bound, at the same bound distance as the accepted
            // row above it: a mid-month end takes its own month in as well.
            "25 months, an end in the middle of its month",
            at(2024, 2, 1, 0),
            at(2026, 2, 15, 0),
            25,
            false,
        ),
        (
            "25 months, both bounds at a month's first instant",
            at(2024, 2, 1, 0),
            at(2026, 3, 1, 0),
            25,
            false,
        ),
        (
            "25 months, both bounds in the middle of their months",
            at(2024, 1, 15, 0),
            at(2026, 2, 5, 0),
            25,
            false,
        ),
    ];

    for (case, start, end, months, accepted) in rows {
        let request = json!({ "accountId": ACCOUNT_ID, "startDate": start, "endDate": end });
        let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
        if accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: {months} selected months is within the bound, got {status} {body:?}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: {months} selected months is past the bound, got {status} {body:?}"
        );
        assert_eq!(
            body["fieldList"][0]["name"].as_str(),
            Some("endDate"),
            "case {case:?}: expected fieldList to name endDate, got {:?}",
            body["fieldList"]
        );
    }
}

#[tokio::test]
async fn a_window_that_selects_no_month_is_an_empty_page_and_persists_nothing() {
    let (router, engine) = emulator();
    seed(&engine);

    // Windows holding no month's first instant: each is well formed, so each is
    // answered with an empty page rather than refused, and none of them changes
    // what a later caller sees.
    let windows: Vec<(&str, i64, i64)> = vec![
        (
            "inside a month that holds an allocation",
            at(2025, 2, 2, 0),
            at(2025, 2, 27, 0),
        ),
        (
            "inside a month that holds none",
            at(2025, 6, 2, 0),
            at(2025, 6, 27, 0),
        ),
        (
            "from the middle of a month to the next month's first instant",
            at(2025, 1, 15, 0),
            at(2025, 2, 1, 0),
        ),
    ];

    for (case, start, end) in windows {
        let request = json!({ "accountId": ACCOUNT_ID, "startDate": start, "endDate": end });
        let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {body:?}"
        );
        assert_eq!(
            body["creditAllocationHistoryList"],
            json!([]),
            "case {case:?}: expected an empty list, got {body:?}"
        );
        assert_eq!(
            body["partialResults"],
            json!(false),
            "case {case:?}: every month is answered from the store, got {body:?}"
        );
        assert!(
            body.get("nextToken").is_none_or(Value::is_null),
            "case {case:?}: there is no further page, got {:?}",
            body.get("nextToken")
        );
    }

    // The reads above wrote nothing: the documented recipe still reports every
    // seeded month it names.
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
            "case {case:?}: the empty reads must leave the store as it was, got {body:?}"
        );
    }
}
