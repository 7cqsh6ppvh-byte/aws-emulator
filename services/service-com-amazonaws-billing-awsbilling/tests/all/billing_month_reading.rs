// SPDX-License-Identifier: CC0-1.0

//! Where an INSTANT sits on the UTC billing calendar, end to end over the
//! awsJson1_0 wire and through both halves of the service that place one.
//!
//! The one rule every assertion here is about: a billing period is one UTC
//! calendar month, so the month an instant belongs to is the month its RFC 3339
//! UTC rendering names (`YYYY-MM-DDThh:mm:ss[.fff]Z`, at a four-digit year), and
//! an instant opens a billing period only when it is that month's very first
//! instant. Both halves of the service that place an instant read it that way:
//! the term Amazon Web Services provisions a private pricing agreement with,
//! whose bounds are whole billing periods around the month the CLOCK is in
//! (`ListContracts`), and the half-open window `GetCreditAllocationHistory`
//! selects whole billing periods with. They must agree, instant for instant, on
//! which month an instant is in and on whether it opens one.
//!
//! The rows span what the rule generalises over: where the instant sits inside
//! its month (its first instant, one second into it, the middle of it, its last
//! second), which month of the calendar it is (a leap February, a leap day, a
//! 31-day month, a December and a January across the year boundary), and the
//! ends of the calendar a four-digit year covers. The months a provisioned term
//! names are read off the emulator's own clock, so that half of the cross-check
//! asks about whatever month the run happens to be in.
//!
//! The emulator runs no billing pipeline, so nothing applies a credit to a bill
//! and the allocation store is empty on a fresh emulator: like this operation's
//! other suites, the months below are seeded into state directly (the same
//! shared engine the router hands every handler) and the API is then asked what
//! it reports for a window over them.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use serde_json::json;
use service_com_amazonaws_billing_awsbilling::state::{CreditAllocation, CreditAmount};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;

use crate::credit_allocation_history::{at, call, emulator, error_code, reported, ACCOUNT_ID};

/// The UTC civil instant an epoch-seconds value names, read with the same
/// calendar crate this service itself depends on — so every expectation below
/// comes from a reading of the calendar INDEPENDENT of the one under test.
fn utc(instant: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(instant, 0)
        .unwrap_or_else(|| panic!("{instant} must name a UTC instant"))
}

/// The modeled `BillingMonth` `YYYY-MM` string of the month `instant` falls in.
fn billing_month(instant: i64) -> String {
    let at = utc(instant);
    format!("{:04}-{:02}", at.year(), at.month())
}

/// The first instant of the month `instant` falls in.
fn month_start(instant: i64) -> i64 {
    let at = utc(instant);
    NaiveDate::from_ymd_opt(at.year(), at.month(), 1)
        .and_then(|first| first.and_hms_opt(0, 0, 0))
        .map(|first| first.and_utc().timestamp())
        .unwrap_or_else(|| panic!("the month of {instant} must begin at an instant"))
}

/// The first instant of the month AFTER the one `instant` falls in — the
/// calendar's own month width, never a fixed number of days.
fn next_month_start(instant: i64) -> i64 {
    utc(month_start(instant))
        .checked_add_months(Months::new(1))
        .map(|next| next.timestamp())
        .unwrap_or_else(|| panic!("the month after {instant} must begin at an instant"))
}

/// The first instant of the second month after the one `instant` falls in — the
/// exclusive end of a window wide enough to show BOTH the month an instant is
/// in and the month after it.
fn second_month_start(instant: i64) -> i64 {
    next_month_start(next_month_start(instant))
}

/// Put one allocation of the caller's own account in each of `months`, so a
/// window that selects a month has something of that month to report.
fn seed(engine: &Arc<engine::InMemoryEngine>, months: &BTreeSet<String>) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for month in months {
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

/// The billing months `GetCreditAllocationHistory` reports for the window
/// `start..end`, in the order it reports them.
async fn months_selected(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    start: i64,
    end: i64,
) -> Vec<String> {
    let request = json!({ "accountId": ACCOUNT_ID, "startDate": start, "endDate": end });
    let (status, body) = call(router, "GetCreditAllocationHistory", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 for the window {start}..{end}, got {status} {body:?}"
    );
    reported(&body).into_iter().map(|entry| entry.0).collect()
}

#[tokio::test]
async fn the_clock_month_a_provisioned_term_opens_is_a_month_a_history_window_takes_in() {
    let (router, engine) = emulator();

    // The instants the clock's own month reading produced: every bound of every
    // private pricing agreement term this account is provisioned with. The term
    // is whole billing periods, so its inclusive start IS a month's first
    // instant and the second after its inclusive end is the next month's.
    let (status, body) = call(&router, "ListContracts", &json!({})).await;
    assert_eq!(
        status, 200,
        "setup: the provisioned agreements must be listable, got {status} {body:?}"
    );
    let items = body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("setup: items must be a list, got {body}"))
        .clone();
    assert!(
        !items.is_empty(),
        "setup: the account holds provisioned agreements, so this cross-check has a term bound to \
         read, got {body}"
    );

    let mut bounds: Vec<(String, i64)> = Vec::new();
    for item in &items {
        let arn = item["contractArn"].as_str().unwrap_or_default();
        let start = item["contractTerm"]["startDateInclusive"]
            .as_f64()
            .unwrap_or_else(|| panic!("setup: a term start is an instant, got {item}")) as i64;
        let end = item["contractTerm"]["endDateInclusive"]
            .as_f64()
            .unwrap_or_else(|| panic!("setup: a term end is an instant, got {item}")) as i64;
        bounds.push((format!("{arn}: the term's inclusive start"), start));
        bounds.push((format!("{arn}: the instant after the term's inclusive end"), end + 1));
    }

    // Both halves must agree: the instant the clock-month reading placed at a
    // month's start is a month's start by this test's own calendar arithmetic...
    for (case, bound) in &bounds {
        assert_eq!(
            *bound,
            month_start(*bound),
            "case {case:?}: expected the first instant of a UTC calendar month, got {bound} \
             (the month {:?} begins at {})",
            billing_month(*bound),
            month_start(*bound)
        );
    }

    let months: BTreeSet<String> = bounds
        .iter()
        .map(|(_, bound)| billing_month(*bound))
        .collect();
    seed(&engine, &months);

    // ...and the window reading places the very same instant in the very same
    // month, and treats it as that period's own start: a window opening there
    // takes the month in, and one opening a second later — inside the period —
    // leaves it out.
    for (case, bound) in &bounds {
        let month = billing_month(*bound);
        let got = months_selected(&router, case, *bound, next_month_start(*bound)).await;
        assert_eq!(
            got,
            vec![month.clone()],
            "case {case:?}: a window opening at the period's start takes {month:?} in, got {got:?}"
        );
        let got = months_selected(&router, case, *bound + 1, next_month_start(*bound)).await;
        assert!(
            got.is_empty(),
            "case {case:?}: a window opening inside the period of {month:?} leaves it out, \
             got {got:?}"
        );
    }
}

#[tokio::test]
async fn a_window_bound_is_placed_in_the_month_its_utc_rendering_names() {
    let (router, engine) = emulator();

    // (case, the instant) — where it sits inside its month, and which month of
    // the calendar it is. What each row must report is derived from the rule by
    // this test's own calendar arithmetic, so no row restates a copied answer.
    let instants: Vec<(&str, i64)> = vec![
        ("the first instant of a leap February", at(2024, 2, 1, 0)),
        ("one second into a leap February", at(2024, 2, 1, 0) + 1),
        ("the middle of a leap February", at(2024, 2, 14, 12)),
        ("a leap day", at(2024, 2, 29, 12)),
        ("the last second of a leap February", at(2024, 3, 1, 0) - 1),
        ("the first instant of a 31-day month", at(2025, 7, 1, 0)),
        ("the middle of a 31-day month", at(2025, 7, 17, 3)),
        ("the last second of a 31-day month", at(2025, 8, 1, 0) - 1),
        ("the first instant of a December", at(2024, 12, 1, 0)),
        ("the last second of a year", at(2025, 1, 1, 0) - 1),
        ("the first instant of a January", at(2025, 1, 1, 0)),
    ];

    // Every month a row's window can reach: the month the instant is in, and
    // the two after it.
    let months: BTreeSet<String> = instants
        .iter()
        .flat_map(|(_, instant)| {
            [
                billing_month(*instant),
                billing_month(next_month_start(*instant)),
                billing_month(second_month_start(*instant)),
            ]
        })
        .collect();
    seed(&engine, &months);

    for (case, instant) in instants {
        // A window from the instant to the first instant of the second month
        // after it: it always takes the FOLLOWING month in, and it takes the
        // instant's own month in exactly when the instant opens that month.
        let own_month = billing_month(instant);
        let following = billing_month(next_month_start(instant));
        let opens_its_month = instant == month_start(instant);
        let mut expected = vec![following.clone()];
        if opens_its_month {
            expected.push(own_month.clone());
        }
        let got = months_selected(&router, case, instant, second_month_start(instant)).await;
        assert_eq!(
            got, expected,
            "case {case:?}: the instant is in {own_month:?} and opens it: {opens_its_month}, so \
             the window must report {expected:?}, got {got:?}"
        );

        // And the same instant as the window's EXCLUSIVE end: the month it
        // falls in is taken in exactly when the instant is PAST that month's
        // first instant, which is the other reading of the same placement.
        let case = format!("{case}, as the window's exclusive end");
        let got = months_selected(&router, &case, month_start(instant) - 1, instant).await;
        let mut expected = vec![own_month.clone()];
        if opens_its_month {
            expected.clear();
        }
        // The window opens one second before the month, so it never takes the
        // month before it in.
        assert_eq!(
            got, expected,
            "case {case:?}: an end at a month's first instant leaves that month out and one past \
             it takes it in, so the window must report {expected:?}, got {got:?}"
        );
    }
}

#[tokio::test]
async fn an_instant_off_the_four_digit_calendar_names_no_billing_month() {
    // The placement admits only the four-digit year the modeled `BillingMonth`
    // (`^\d{4}-(0[1-9]|1[0-2])$`) states and a `Timestamp` renders, so an
    // instant past the last such year names no billing month at all: the
    // request is refused rather than answered over a key range the store's
    // month-first ordering does not define.
    let (router, _engine) = emulator();

    // (case, startDate, endDate, the member the refusal must name)
    let rows: Vec<(&str, i64, i64, &str)> = vec![
        (
            "a start past the last four-digit year",
            at(10_000, 1, 1, 0),
            at(10_000, 2, 1, 0),
            "startDate",
        ),
        (
            "an end past the last four-digit year",
            at(9_999, 12, 1, 0),
            at(10_000, 1, 1, 0),
            "endDate",
        ),
        (
            "a start before the first four-digit year",
            at(-1, 12, 1, 0),
            at(0, 1, 1, 0),
            "startDate",
        ),
    ];

    for (case, start, end, member) in rows {
        let request = json!({ "accountId": ACCOUNT_ID, "startDate": start, "endDate": end });
        let (status, body) = call(&router, "GetCreditAllocationHistory", &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the window to be refused, got {status} {body:?}"
        );
        assert_eq!(
            body["fieldList"][0]["name"].as_str(),
            Some(member),
            "case {case:?}: expected the refusal to name {member}, got {body:?}"
        );
    }
}
