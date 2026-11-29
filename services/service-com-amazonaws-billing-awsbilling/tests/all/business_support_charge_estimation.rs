// SPDX-License-Identifier: CC0-1.0

//! When `ListBusinessSupportAccountCharges` reports its month's charges as
//! estimated, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule, the one the modeled member states
//! ("Specifies whether the Support charge amount is estimated. When false, the
//! charge amount is finalized"): the charge amounts a response reports are
//! finalized only when the billing month has closed AND every stored bill those
//! amounts are computed from is itself finalized, so `isEstimated` is true
//! while the month is still in progress or while any bill the report prices
//! still carries the store's not-yet-finalized flag. A bill the report does not
//! price — one recording a Support plan this report cannot name, or one of an
//! account outside the caller's consolidated billing family — is no part of the
//! amounts, so its flag is no part of the answer either; and because the month's
//! totals and account count cover ALL accounts in the month, the `accountId`
//! filter and the page a caller takes cannot move the answer.
//!
//! The rows differ along what the rule generalises over: where the month sits on
//! the calendar (the current one, a month two back, a fixed month far in the
//! past), how many bills the month holds, how many of them are estimates and
//! which one it is, which plan the estimated bill records, whether the account
//! it belongs to is in the billing family, and — in the second test — the
//! `accountId` the breakdown is narrowed to and the size of the page taken.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, SupportEligibleSpend, SupportServiceSpend, SPEND_ITEM_TYPE_USAGE,
    SUPPORT_PLAN_BASIC, SUPPORT_PLAN_BUSINESS, SUPPORT_PLAN_DEVELOPER, SUPPORT_PLAN_ENTERPRISE,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

// The awsJson1_0 harness — a router over ONE shared engine, the one call this
// suite makes, the response reader and the minor-unit scale — already exists for
// this operation's pricing suite, so this module reuses it instead of building a
// second one.
use crate::business_support_account_charges::{
    call, emulator, month_from_now, reported_accounts, units, MEMBER_ACCOUNT_ID,
    OTHER_MEMBER_ACCOUNT_ID, PAST_MONTH,
};

/// A 12-digit account that is NOT put in the consolidated billing family, so no
/// bill of its own belongs to the caller's answer — whatever flag it carries.
const OUTSIDE_ACCOUNT_ID: &str = "999999999999";

/// One stored account-month bill to seed: the account it is billed to, the
/// Support plan it records, its Support-eligible usage spend in minor units,
/// whether the store holds it as not yet finalized, and whether its account is
/// in the caller's consolidated billing family.
struct Bill {
    account_id: &'static str,
    support_plan_name: &'static str,
    basis_minor: i64,
    is_estimated_bill: bool,
    in_family: bool,
}

impl Bill {
    /// A finalized bill of a family account, the shape most rows start from.
    fn final_bill(account_id: &'static str, support_plan_name: &'static str) -> Self {
        Self {
            account_id,
            support_plan_name,
            basis_minor: units(20_000),
            is_estimated_bill: false,
            in_family: true,
        }
    }

    /// The same bill, held by the store as not yet finalized.
    fn estimated(mut self) -> Self {
        self.is_estimated_bill = true;
        self
    }

    /// The same bill, billed to an account outside the consolidated billing
    /// family.
    fn outside_the_family(mut self) -> Self {
        self.in_family = false;
        self
    }
}

/// Persist every bill of `billing_month`, putting each account the rows keep in
/// the family there so the caller's answer covers its bill.
fn persist_bills(engine: &Arc<engine::InMemoryEngine>, billing_month: &str, bills: &[Bill]) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for bill in bills {
        if bill.in_family {
            state
                .consolidated_billing_family
                .insert(bill.account_id.to_string(), "Linked Account".to_string());
        }
        assert!(
            state.record_support_eligible_spend(SupportEligibleSpend {
                account_id: bill.account_id.to_string(),
                billing_month: billing_month.to_string(),
                support_plan_name: bill.support_plan_name.to_string(),
                currency_code: "USD".to_string(),
                by_service: vec![SupportServiceSpend {
                    contributing_service: "Amazon Elastic Compute Cloud".to_string(),
                    item_type: SPEND_ITEM_TYPE_USAGE.to_string(),
                    description: None,
                    charge_amount_minor: bill.basis_minor,
                }],
                discount: None,
                reserved_instance_spend_minor: 0,
                savings_plan_spend_minor: 0,
                is_estimated_bill: bill.is_estimated_bill,
            }),
            "case {:?}: the seeded bill must fit in the store",
            (billing_month, bill.account_id)
        );
    }
}

/// The stored not-yet-finalized flag of every bill of `billing_month`, keyed by
/// account — so a read can be shown to report the flags rather than to move
/// them.
fn stored_flags(
    engine: &Arc<engine::InMemoryEngine>,
    billing_month: &str,
) -> Vec<(String, bool)> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    let mut flags: Vec<(String, bool)> = state
        .support_eligible_spend
        .values()
        .filter(|spend| spend.billing_month == billing_month)
        .map(|spend| (spend.account_id.clone(), spend.is_estimated_bill))
        .collect();
    flags.sort();
    flags
}

/// Ask for one billing month's Business Support charges.
async fn charges(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "ListBusinessSupportAccountCharges", request).await
}

/// Where the requested month sits on the calendar: the rows name it this way so
/// the clock, not a literal, decides which month is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Month {
    /// The month the clock is in — still accruing spend.
    Current,
    /// A month that has closed, named relative to today's.
    MonthsBack(i32),
    /// A month far enough in the past that the clock cannot move it.
    FixedPast,
}

impl Month {
    fn name(self) -> String {
        match self {
            Self::Current => month_from_now(0),
            Self::MonthsBack(back) => month_from_now(-back),
            Self::FixedPast => PAST_MONTH.to_string(),
        }
    }
}

#[tokio::test]
async fn estimates_a_month_still_open_or_priced_from_a_bill_that_is_not_final() {
    // (case, which month, the month's stored bills, the `isEstimated` owed)
    let rows: Vec<(&str, Month, Vec<Bill>, bool)> = vec![
        (
            "a closed month whose only bill is final",
            Month::FixedPast,
            vec![Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS)],
            false,
        ),
        (
            "a closed month whose only bill is still an estimate",
            Month::MonthsBack(2),
            vec![Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS).estimated()],
            true,
        ),
        (
            "a closed month where the last of three bills is an estimate",
            Month::FixedPast,
            vec![
                Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS),
                Bill::final_bill(MEMBER_ACCOUNT_ID, SUPPORT_PLAN_DEVELOPER),
                Bill::final_bill(OTHER_MEMBER_ACCOUNT_ID, SUPPORT_PLAN_BASIC).estimated(),
            ],
            true,
        ),
        (
            "a closed month where the first of three bills is an estimate",
            Month::MonthsBack(5),
            vec![
                Bill::final_bill(MEMBER_ACCOUNT_ID, SUPPORT_PLAN_DEVELOPER).estimated(),
                Bill::final_bill(OTHER_MEMBER_ACCOUNT_ID, SUPPORT_PLAN_BASIC),
                Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS),
            ],
            true,
        ),
        (
            "a closed month every bill of which is an estimate",
            Month::MonthsBack(13),
            vec![
                Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS).estimated(),
                Bill::final_bill(MEMBER_ACCOUNT_ID, SUPPORT_PLAN_BASIC).estimated(),
            ],
            true,
        ),
        (
            "a closed month that holds no bill at all",
            Month::MonthsBack(3),
            vec![],
            false,
        ),
        (
            // The selection decides which bills the reported amounts are
            // computed from: an Enterprise Support bill is that plan's charge to
            // report, so neither its spend nor its estimate reaches this answer.
            "a closed month whose only estimate is a bill this report does not price",
            Month::MonthsBack(4),
            vec![
                Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS),
                Bill::final_bill(MEMBER_ACCOUNT_ID, SUPPORT_PLAN_ENTERPRISE).estimated(),
            ],
            false,
        ),
        (
            "a closed month whose only estimate is a bill outside the billing family",
            Month::FixedPast,
            vec![
                Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS),
                Bill::final_bill(OUTSIDE_ACCOUNT_ID, SUPPORT_PLAN_BUSINESS)
                    .estimated()
                    .outside_the_family(),
            ],
            false,
        ),
        (
            // The month is still accruing spend, so its charges are estimates
            // whatever its stored bills say.
            "the current month whose only bill is final",
            Month::Current,
            vec![Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS)],
            true,
        ),
        (
            "the current month whose only bill is an estimate",
            Month::Current,
            vec![Bill::final_bill(caller_account_id(), SUPPORT_PLAN_BUSINESS).estimated()],
            true,
        ),
        (
            "the current month that holds no bill at all",
            Month::Current,
            vec![],
            true,
        ),
    ];

    for (case, month, bills, owed) in rows {
        let (router, engine) = emulator();
        let name = month.name();
        persist_bills(&engine, &name, &bills);
        let before = stored_flags(&engine, &name);

        let (status, body) = charges(&router, &json!({ "billingMonth": name })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for {name}, got {status} {body}"
        );
        // Guard against the calendar turning over mid-test: a month named
        // relative to today's is only that month while it still is.
        if month.name() != name {
            continue;
        }
        assert_eq!(
            body["isEstimated"].as_bool(),
            Some(owed),
            "case {case:?}: expected isEstimated {owed} for {name}, got {body}"
        );
        // A reporting operation: reading the flags does not move them.
        assert_eq!(
            stored_flags(&engine, &name),
            before,
            "case {case:?}: expected the stored bills untouched by the read, got {:?}",
            stored_flags(&engine, &name)
        );
    }
}

#[tokio::test]
async fn the_account_filter_and_the_page_do_not_change_the_month_s_estimate() {
    // The month's totals and account count are documented for ALL accounts in
    // the billing month, so what the caller narrows or pages to cannot change
    // whether the amounts the response reports are finalized.
    let narrowings: [(&str, Value); 5] = [
        ("the whole month", json!({})),
        (
            "narrowed to the account whose bill is the estimate",
            json!({ "accountId": MEMBER_ACCOUNT_ID }),
        ),
        (
            "narrowed to an account whose bill is final",
            json!({ "accountId": caller_account_id() }),
        ),
        (
            "narrowed to another account whose bill is final",
            json!({ "accountId": OTHER_MEMBER_ACCOUNT_ID }),
        ),
        ("one bill a page", json!({ "maxResults": 1 })),
    ];

    for (month_case, estimated_account, owed) in [
        ("one bill of three is an estimate", Some(MEMBER_ACCOUNT_ID), true),
        ("every bill is final", None, false),
    ] {
        let (router, engine) = emulator();
        let month = PAST_MONTH;
        let bills: Vec<Bill> = [
            caller_account_id(),
            MEMBER_ACCOUNT_ID,
            OTHER_MEMBER_ACCOUNT_ID,
        ]
        .into_iter()
        .map(|account| {
            let bill = Bill::final_bill(account, SUPPORT_PLAN_BUSINESS);
            if estimated_account == Some(account) {
                bill.estimated()
            } else {
                bill
            }
        })
        .collect();
        persist_bills(&engine, month, &bills);

        for (narrowing_case, narrowing) in &narrowings {
            let case = format!("{month_case}, {narrowing_case}");
            let mut request = narrowing.clone();
            request["billingMonth"] = json!(month);
            let (status, body) = charges(&router, &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
            );
            assert_eq!(
                body["isEstimated"].as_bool(),
                Some(owed),
                "case {case:?}: expected isEstimated {owed}, got {body}"
            );
            assert_eq!(
                body["accountCount"].as_i64(),
                Some(3),
                "case {case:?}: expected the month's own account count, got {body}"
            );

            // The next page of the paged walk carries the same answer: the
            // estimate is the month's, not the page's.
            if let Some(token) = body["nextToken"].as_str() {
                let mut next = request.clone();
                next["nextToken"] = json!(token);
                let (status, page) = charges(&router, &next).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200 for the next page, got {status} {page}"
                );
                assert_eq!(
                    page["isEstimated"].as_bool(),
                    Some(owed),
                    "case {case:?}: expected the next page to report isEstimated {owed}, \
                     got {page}"
                );
                assert!(
                    !reported_accounts(&page).is_empty(),
                    "case {case:?}: expected the next page to report a bill, got {page}"
                );
            }
        }
    }
}
