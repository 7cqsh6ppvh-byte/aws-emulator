// SPDX-License-Identifier: CC0-1.0

//! Which `nextToken` `ListEnterpriseSupportLinkedAccountCharges` takes back, end
//! to end over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule: a `nextToken` is a position among the
//! bills ONE request selected, so this read takes it back only from a request
//! that selects the same bills. Both members that select them — the
//! `billingMonth` whose bills are walked, the store being keyed billing month
//! FIRST, and the `accountId` the breakdown is narrowed to, which decides which
//! of the month's bills the walk holds at all — travel in the token and are
//! compared with the resuming request; a token minted under another selection is
//! refused with the modeled `ValidationException` instead of being applied as a
//! cut point of this walk — where it would drop every bill sorting at or below
//! it (an earlier month: all of them) or be passed by every key and restart the
//! walk (a later month). `maxResults` is no part of a selection: a page size is
//! how much of one walk a caller takes, so it may change between pages.
//!
//! The rows span what the rule generalises over: which month the resuming
//! request names (the walked month again, the month just before it, a month
//! further back, a later month, a month holding bills but none of this
//! profile's), which account it narrows the breakdown to (none, the account the
//! first page reported, an account still to come, an account with no bill in the
//! month) and the page size. The other two tests are the invariant behind the
//! rule: for every ORDERED PAIR of selections — of months the profile is billed
//! in, and of selections differing in month or in account filter — a token of
//! one is refused by the other, and that other still reports every bill it
//! selects exactly once when it is paged with its OWN tokens.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    SupportEligibleSpend, SupportServiceSpend, SPEND_ITEM_TYPE_USAGE, SUPPORT_PLAN_BUSINESS,
    SUPPORT_PLAN_ENTERPRISE,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

// The awsJson1_0 harness — a router over ONE shared engine, the call it makes
// and the error reader — already exists for the billing-view lifecycle suite, so
// this module reuses it instead of building a second one. The default state
// makes the caller the payer account of the billing family, which is the account
// this read answers for.
use crate::billing_views::{call, error_code, standalone_emulator_with_engine, ACCOUNT_ID};

/// Further 12-digit accounts of the caller's consolidated billing family, so
/// each month's walk holds more than one bill. They sort above the caller's own
/// account id, so an ascending walk of a month visits the caller first.
const MEMBER_ACCOUNT_ID: &str = "111111111111";
const OTHER_MEMBER_ACCOUNT_ID: &str = "222222222222";

/// The billing month whose walk mints the token every row below replays. Far
/// enough in the past that the clock cannot move it out of the months this read
/// answers for.
const WALKED_MONTH: &str = "2024-03";

/// The month immediately BEFORE the walked one — a 29-day February, so the pair
/// also differs in the length of its billing period — and a month further back
/// still. Their keys sort below every key of the walked month, so a cursor of
/// that month honoured here would drop their whole breakdown.
const ADJACENT_EARLIER_MONTH: &str = "2024-02";
const EARLIER_MONTH: &str = "2024-01";

/// A month AFTER the walked one, still in the past: its keys all sort above a
/// cursor of the walked month, so one honoured here would be ignored and restart
/// the walk at the month's first account.
const LATER_MONTH: &str = "2024-05";

/// A past month the family IS billed in, under the Business Support plan only,
/// so it holds bills but none this Enterprise Support report selects.
const MONTH_WITHOUT_ENTERPRISE_BILLS: &str = "2024-04";

/// The `message` this read refuses a token it cannot read back at all with,
/// which a token it DID mint for another month must not be answered with: what
/// makes that token unusable is the sequence it is a cut point of.
const UNUSABLE_TOKEN_REFUSAL: &str = "nextToken is not a token this service issued";

/// The `ValidationExceptionReason` a refusal about a request member carries
/// (`fieldValidationFailed`, `state::VALIDATION_REASON_FIELD`).
const REASON_FIELD: &str = "fieldValidationFailed";

/// What the two members that select this read's sequence are called in the
/// refusal of a token minted under another selection, as the handler words them.
const SCOPE_BILLING_MONTH: &str = "billing month";
const SCOPE_ACCOUNT_FILTER: &str = "account filter";

/// A 12-digit account of the family that no seeded bill names, so narrowing a
/// month to it selects nothing.
const UNBILLED_ACCOUNT_ID: &str = "444444444444";

/// One account-month of Support-eligible spend under the Support plan `plan`.
fn spend_in(billing_month: &str, account_id: &str, plan: &str) -> SupportEligibleSpend {
    SupportEligibleSpend {
        account_id: account_id.to_string(),
        billing_month: billing_month.to_string(),
        support_plan_name: plan.to_string(),
        currency_code: "USD".to_string(),
        by_service: vec![SupportServiceSpend {
            contributing_service: "AmazonEC2".to_string(),
            item_type: SPEND_ITEM_TYPE_USAGE.to_string(),
            description: None,
            charge_amount_minor: 100_000,
        }],
        discount: None,
        reserved_instance_spend_minor: 0,
        savings_plan_spend_minor: 0,
        is_estimated_bill: false,
    }
}

/// The accounts every billed month below holds a bill for, in the ascending
/// order the walk reports them in.
fn billed_accounts() -> Vec<String> {
    vec![
        ACCOUNT_ID.to_string(),
        MEMBER_ACCOUNT_ID.to_string(),
        OTHER_MEMBER_ACCOUNT_ID.to_string(),
    ]
}

/// The months this profile is billed in, each selecting a walk of its own.
fn enterprise_months() -> Vec<&'static str> {
    vec![
        EARLIER_MONTH,
        ADJACENT_EARLIER_MONTH,
        WALKED_MONTH,
        LATER_MONTH,
    ]
}

/// The world every test here reads over: the caller's consolidated billing
/// family, billed under the Enterprise Support plan in each of
/// [`enterprise_months`] and under the Business plan in
/// [`MONTH_WITHOUT_ENTERPRISE_BILLS`].
///
/// The emulator runs no billing pipeline, so the spend store is empty on a fresh
/// emulator and the Support suites seed it this way.
fn seed(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for account_id in billed_accounts() {
        state
            .consolidated_billing_family
            .insert(account_id, "Linked Account".to_string());
    }
    for billing_month in enterprise_months() {
        for account_id in billed_accounts() {
            assert!(
                state.record_support_eligible_spend(spend_in(
                    billing_month,
                    &account_id,
                    SUPPORT_PLAN_ENTERPRISE,
                )),
                "setup: the seeded {billing_month} spend of {account_id:?} must fit in the store"
            );
        }
    }
    for account_id in billed_accounts() {
        assert!(
            state.record_support_eligible_spend(spend_in(
                MONTH_WITHOUT_ENTERPRISE_BILLS,
                &account_id,
                SUPPORT_PLAN_BUSINESS,
            )),
            "setup: the seeded {MONTH_WITHOUT_ENTERPRISE_BILLS} spend of {account_id:?} must fit \
             in the store"
        );
    }
}

/// Ask for one page of linked-account charges.
async fn charges(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(
        router,
        "ListEnterpriseSupportLinkedAccountCharges",
        request,
    )
    .await
}

/// The accounts a response reports a charge for, in the order it reports them.
fn accounts(body: &Value) -> Vec<String> {
    body["linkedAccount"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry["accountId"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The accounts `request` reports in one page, asserting the call succeeded.
async fn walk(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<String> {
    let (status, body) = charges(router, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    accounts(&body)
}

/// The token a first page of ONE charge of `billing_month` carries.
async fn first_token(router: &MultiServiceRouter, case: &str, billing_month: &str) -> String {
    let (status, body) = charges(
        router,
        &json!({ "billingMonth": billing_month, "maxResults": 1 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a first page of one charge, got {status} {body}"
    );
    body["nextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a first page of one of several charges must carry a nextToken, \
                 got {body}"
            )
        })
        .to_string()
}

/// Page `billing_month` with its OWN tokens, `page_size` charges at a time, and
/// report every account it reported in order.
async fn whole_walk(
    router: &MultiServiceRouter,
    case: &str,
    billing_month: &str,
    page_size: usize,
) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    // The seeded months hold three bills each, so a walk of pages of at least
    // one charge ends well inside this many pages; the bound is what keeps a
    // read that mints a token for an empty page from looping forever.
    for _ in 0..=billed_accounts().len() + 1 {
        let mut request = json!({ "billingMonth": billing_month, "maxResults": page_size });
        if let Some(token) = next_token.as_deref() {
            request["nextToken"] = json!(token);
        }
        let (status, body) = charges(router, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
        );
        reported.extend(accounts(&body));
        next_token = body["nextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            return reported;
        }
    }
    panic!("case {case:?}: paging {billing_month} with its own tokens never ended, got {reported:?}")
}

/// Assert that `body` is the refusal this read answers a token minted while
/// paging another selection of bills with: 400 `ValidationException` naming
/// `nextToken` and the member that put the caller on another walk, in the
/// wording this crate's sibling reads of a billing period refuse such a token
/// with.
fn assert_other_selection_refusal(case: &str, status: u16, body: &Value, names: &str) {
    let constraint = format!("must have been issued for the {names} the request names");
    assert_eq!(
        (status, error_code(body).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} {body}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(format!("InvalidArgument: nextToken (DetailedCode=nextToken {constraint})").as_str()),
        "case {case:?}: expected the refusal naming the {names} the token was issued for, \
         got {body}"
    );
    assert_ne!(
        body["message"].as_str(),
        Some(UNUSABLE_TOKEN_REFUSAL),
        "case {case:?}: a token this service DID mint must not be refused as one it did not, \
         got {body}"
    );
    assert_eq!(
        body["reason"].as_str(),
        Some(REASON_FIELD),
        "case {case:?}: expected the reason for a member the request got wrong, got {body}"
    );
    assert_eq!(
        (
            body["fieldList"][0]["name"].as_str(),
            body["fieldList"][0]["message"].as_str(),
        ),
        (
            Some("nextToken"),
            Some(format!("Member {constraint}").as_str())
        ),
        "case {case:?}: expected the fieldList to name nextToken and the constraint, got {body}"
    );
}

/// What this read owes a request that offers it a `nextToken` of the
/// [`WALKED_MONTH`] walk.
enum Owed {
    /// The request selects the same bills, so the walk resumes and reports
    /// exactly the accounts of it that follow the cursor.
    Resumes(Vec<String>),
    /// The request selects other bills, so the token is refused as one issued
    /// under another selection — named by the member that differs.
    RefusedFor(&'static str),
}

#[tokio::test]
async fn a_charge_token_resumes_only_a_request_that_selects_the_same_bills() {
    let (router, engine) = standalone_emulator_with_engine();
    seed(&engine);

    let walked = walk(
        &router,
        "the walked month",
        &json!({ "billingMonth": WALKED_MONTH }),
    )
    .await;
    assert_eq!(
        walked,
        billed_accounts(),
        "setup: expected {WALKED_MONTH} to report every billed account of the family, \
         got {walked:?}"
    );
    let token = first_token(&router, "the walked month", WALKED_MONTH).await;
    // The cursor is the first account of the walk, so what follows it is the
    // rest of the walked month's accounts.
    let after_the_cursor: Vec<String> = walked[1..].to_vec();

    let rows: Vec<(&str, Value, Owed)> = vec![
        (
            "the walked month again",
            json!({ "billingMonth": WALKED_MONTH }),
            Owed::Resumes(after_the_cursor.clone()),
        ),
        (
            "the walked month with a larger page size",
            json!({ "billingMonth": WALKED_MONTH, "maxResults": 100 }),
            Owed::Resumes(after_the_cursor.clone()),
        ),
        (
            "the walked month narrowed to one account still to come",
            json!({ "billingMonth": WALKED_MONTH, "accountId": OTHER_MEMBER_ACCOUNT_ID }),
            Owed::RefusedFor(SCOPE_ACCOUNT_FILTER),
        ),
        (
            "the walked month narrowed to the account the cursor is at",
            json!({ "billingMonth": WALKED_MONTH, "accountId": ACCOUNT_ID }),
            Owed::RefusedFor(SCOPE_ACCOUNT_FILTER),
        ),
        (
            "the walked month narrowed to an account with no bill in it",
            json!({ "billingMonth": WALKED_MONTH, "accountId": UNBILLED_ACCOUNT_ID }),
            Owed::RefusedFor(SCOPE_ACCOUNT_FILTER),
        ),
        (
            "the month just before the walked one, whose keys all sort below the cursor",
            json!({ "billingMonth": ADJACENT_EARLIER_MONTH }),
            Owed::RefusedFor(SCOPE_BILLING_MONTH),
        ),
        (
            "a month further back still",
            json!({ "billingMonth": EARLIER_MONTH }),
            Owed::RefusedFor(SCOPE_BILLING_MONTH),
        ),
        (
            "a later month, whose keys all sort above the cursor",
            json!({ "billingMonth": LATER_MONTH }),
            Owed::RefusedFor(SCOPE_BILLING_MONTH),
        ),
        (
            "a month billed under another Support plan, which selects no bill of this profile",
            json!({ "billingMonth": MONTH_WITHOUT_ENTERPRISE_BILLS }),
            Owed::RefusedFor(SCOPE_BILLING_MONTH),
        ),
        (
            "a later month with the page size the token was minted under",
            json!({ "billingMonth": LATER_MONTH, "maxResults": 1 }),
            Owed::RefusedFor(SCOPE_BILLING_MONTH),
        ),
    ];

    for (case, mut request, owed) in rows {
        request["nextToken"] = json!(token.clone());
        let (status, body) = charges(&router, &request).await;
        match owed {
            Owed::Resumes(expected) => {
                assert_eq!(
                    (status, accounts(&body)),
                    (200, expected.clone()),
                    "case {case:?}: expected the accounts of the walk following the cursor \
                     {expected:?}, got {status} {body}"
                );
                // Every resuming row above takes the whole tail of its walk in
                // one page, so the walk is over and there is nothing left to
                // cut: a page that reported the last entry — or none at all —
                // carries no cursor for a caller to come back with.
                assert!(
                    body["nextToken"].is_null(),
                    "case {case:?}: a page that reported the rest of the walk must carry no \
                     nextToken, got {body}"
                );
            }
            Owed::RefusedFor(names) => {
                assert_other_selection_refusal(case, status, &body, names);
            }
        }
    }

    // What the refusals kept: narrowed to the account the cursor is at, the
    // month still reports that account's charge, and unnarrowed it still reports
    // every billed account of the family — the entries a foreign cut point
    // honoured here would have dropped.
    let narrowed = walk(
        &router,
        "the walked month narrowed, after the refusals",
        &json!({ "billingMonth": WALKED_MONTH, "accountId": ACCOUNT_ID }),
    )
    .await;
    assert_eq!(
        narrowed,
        vec![ACCOUNT_ID.to_string()],
        "case \"the walked month narrowed, after the refusals\": expected that account's charge, \
         got {narrowed:?}"
    );
    let whole = walk(
        &router,
        "the walked month after the refusals",
        &json!({ "billingMonth": WALKED_MONTH }),
    )
    .await;
    assert_eq!(
        whole,
        billed_accounts(),
        "case \"the walked month after the refusals\": expected every billed account of the \
         family, got {whole:?}"
    );
}

/// One sequence a request selects: the request itself, and the two things a
/// `nextToken` of its walk carries — the billing month whose bills it walks and
/// the account it is narrowed to.
struct Selection {
    case: &'static str,
    request: Value,
    month: &'static str,
    account: Option<&'static str>,
}

/// The member whose value differs first between two selections — the one the
/// refusal names, in the order a token carries them.
fn differing_member(minted: &Selection, replayed: &Selection) -> Option<&'static str> {
    if minted.month != replayed.month {
        Some(SCOPE_BILLING_MONTH)
    } else if minted.account != replayed.account {
        Some(SCOPE_ACCOUNT_FILTER)
    } else {
        None
    }
}

/// The selections the invariant below crosses with each other: they differ along
/// the billing month walked and the account the breakdown is narrowed to —
/// including a month holding bills under another Support plan only and an
/// account of the family no bill names.
fn selections() -> Vec<Selection> {
    vec![
        Selection {
            case: "the walked month",
            request: json!({ "billingMonth": WALKED_MONTH }),
            month: WALKED_MONTH,
            account: None,
        },
        Selection {
            case: "the month just before it",
            request: json!({ "billingMonth": ADJACENT_EARLIER_MONTH }),
            month: ADJACENT_EARLIER_MONTH,
            account: None,
        },
        Selection {
            case: "a month further back still",
            request: json!({ "billingMonth": EARLIER_MONTH }),
            month: EARLIER_MONTH,
            account: None,
        },
        Selection {
            case: "a later month",
            request: json!({ "billingMonth": LATER_MONTH }),
            month: LATER_MONTH,
            account: None,
        },
        Selection {
            case: "a month billed under another Support plan",
            request: json!({ "billingMonth": MONTH_WITHOUT_ENTERPRISE_BILLS }),
            month: MONTH_WITHOUT_ENTERPRISE_BILLS,
            account: None,
        },
        Selection {
            case: "the walked month narrowed to the first billed account",
            request: json!({ "billingMonth": WALKED_MONTH, "accountId": ACCOUNT_ID }),
            month: WALKED_MONTH,
            account: Some(ACCOUNT_ID),
        },
        Selection {
            case: "the walked month narrowed to a later billed account",
            request: json!({ "billingMonth": WALKED_MONTH, "accountId": MEMBER_ACCOUNT_ID }),
            month: WALKED_MONTH,
            account: Some(MEMBER_ACCOUNT_ID),
        },
        Selection {
            case: "the walked month narrowed to the last billed account",
            request: json!({ "billingMonth": WALKED_MONTH, "accountId": OTHER_MEMBER_ACCOUNT_ID }),
            month: WALKED_MONTH,
            account: Some(OTHER_MEMBER_ACCOUNT_ID),
        },
        Selection {
            case: "the walked month narrowed to an account with no bill in it",
            request: json!({ "billingMonth": WALKED_MONTH, "accountId": UNBILLED_ACCOUNT_ID }),
            month: WALKED_MONTH,
            account: Some(UNBILLED_ACCOUNT_ID),
        },
        Selection {
            case: "an earlier month narrowed to one billed account",
            request: json!({ "billingMonth": EARLIER_MONTH, "accountId": OTHER_MEMBER_ACCOUNT_ID }),
            month: EARLIER_MONTH,
            account: Some(OTHER_MEMBER_ACCOUNT_ID),
        },
    ]
}

/// The token a first page of ONE charge of `request` carries.
async fn first_token_of(router: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let mut paged = request.clone();
    paged["maxResults"] = json!(1);
    let (status, body) = charges(router, &paged).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a first page of one charge, got {status} {body}"
    );
    body["nextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a first page of one of several charges must carry a nextToken, \
                 got {body}"
            )
        })
        .to_string()
}

/// Walk `request` to the end one charge a page, following only the tokens the
/// read itself issues, and report every account it reported in order.
///
/// The loop is bounded by the number of accounts the suite bills, so a walk that
/// fails to advance fails the test instead of running forever.
async fn paged_walk(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..=billed_accounts().len() + 1 {
        let mut page = request.clone();
        page["maxResults"] = json!(1);
        if let Some(token) = &token {
            page["nextToken"] = json!(token);
        }
        let (status, body) = charges(router, &page).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for a page of {request}, got {status} {body}"
        );
        reported.extend(accounts(&body));
        token = body["nextToken"].as_str().map(ToString::to_string);
        if token.is_none() {
            return reported;
        }
    }
    panic!("case {case:?}: the paged walk of {request} must end, got {reported:?}")
}

/// The invariant behind the rule, over every ORDERED PAIR of selections that
/// differ in the month walked or in the account the breakdown is narrowed to: a
/// token of one selection is refused by the other, and the other still reports
/// every charge it selects, exactly once and in order, when it is paged with its
/// OWN tokens.
#[tokio::test]
async fn a_selection_still_reports_every_charge_it_holds_after_another_selection_s_token() {
    let (router, engine) = standalone_emulator_with_engine();
    seed(&engine);
    let selections = selections();

    for minted in &selections {
        let held = walk(&router, minted.case, &minted.request).await;
        // The store holds one bill per account-month, so a selection narrowed to
        // one account reports that single charge: its walk has no second entry
        // to cut and mints no token at all. Only the unnarrowed selections below
        // mint one, and the pairs they are crossed with cover both directions of
        // the rule — a token replayed under another month, and one replayed
        // under another account filter.
        if minted.account.is_some() {
            assert!(
                held.len() <= 1,
                "case {:?}: a selection narrowed to one account holds at most its one charge, \
                 got {held:?}",
                minted.case
            );
        }
        if held.len() < 2 {
            continue;
        }
        let token = first_token_of(&router, minted.case, &minted.request).await;

        for replayed in &selections {
            let Some(names) = differing_member(minted, replayed) else {
                continue;
            };
            let case = format!("{} resuming a {} token", replayed.case, minted.case);
            let mut request = replayed.request.clone();
            request["nextToken"] = json!(token.clone());
            let (status, body) = charges(&router, &request).await;
            assert_other_selection_refusal(&case, status, &body, names);

            // The refusal is what keeps the other selection's charges from being
            // dropped: paged with its OWN tokens it still reports every charge
            // it holds, exactly once and in the order one page reports them.
            let whole = walk(&router, &case, &replayed.request).await;
            let paged = paged_walk(&router, &case, &replayed.request).await;
            assert_eq!(
                paged, whole,
                "case {case:?}: expected the paged walk to report every charge of {} exactly \
                 once, got {paged:?} against {whole:?}",
                replayed.request
            );
        }
    }
}

#[tokio::test]
async fn every_month_reports_its_own_bills_whatever_month_a_token_came_from() {
    let (router, engine) = standalone_emulator_with_engine();
    seed(&engine);

    for minted_for in enterprise_months() {
        let token = first_token(&router, minted_for, minted_for).await;
        for replayed_with in enterprise_months() {
            if replayed_with == minted_for {
                continue;
            }
            let case = format!("a {minted_for} token replayed with {replayed_with}");
            let (status, body) = charges(
                &router,
                &json!({ "billingMonth": replayed_with, "nextToken": token.clone() }),
            )
            .await;
            assert_other_selection_refusal(&case, status, &body, SCOPE_BILLING_MONTH);

            // The refusal is what keeps the replayed month's breakdown from
            // being dropped: paged with its OWN tokens, that month still
            // reports every bill it selects, once and in order.
            let its_own = whole_walk(&router, &case, replayed_with, 1).await;
            assert_eq!(
                its_own,
                billed_accounts(),
                "case {case:?}: expected {replayed_with} to still report every billed account \
                 of the family, got {its_own:?}"
            );
        }
    }
}
