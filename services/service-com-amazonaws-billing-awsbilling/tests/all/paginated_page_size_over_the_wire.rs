// SPDX-License-Identifier: CC0-1.0

//! The ONE page-size rule every paginated read of this service answers by, as
//! each of those reads serves it over the awsJson1_0 wire.
//!
//! Every assertion here is about that single rule — the page a read answers is
//! the size the request named, or the size its `maxResults` member documents
//! when the request named none, held inside the bounds that member's modelled
//! range declares (`state::page_limit`). `tests/all/paginated_page_size.rs`
//! drives the rule itself over the sizes it generalises over; this suite drives
//! it through EVERY read that resolves a page size, so the rule stays one rule:
//! a read that grew a page-size computation of its own again — the drift that
//! once left one read's size outside its modelled bounds — fails here.
//!
//! The reads differ in everything but that rule: the records they report
//! (billing views, the source views of one view, a view's segment timeline,
//! credit allocations, two kinds of Support charge, a Support subscription
//! history, billing preferences), the member each page is carried in, what
//! names one entry of it, and the bounds of each one's `maxResults`. So what
//! each test below states is its own seeding and that data; the walk itself is
//! `page_walk::assert_the_page_size_rule`, which every read is driven through:
//! at a page size of one, at sizes under and at its stored count, at the
//! largest size its own modelled range admits, at one past that size (refused),
//! and with a request that names no size at all. One test per read, so a read
//! that answers wrongly is named by the failure.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, BillingViewSegment, CreditAllocation, CreditAmount, SupportEligibleSpend,
    SupportServiceSpend, BILLING_DOMAIN_BILLABLE, SPEND_ITEM_TYPE_USAGE, SUPPORT_PLAN_BUSINESS,
    SUPPORT_PLAN_ENTERPRISE,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{
    call, emulator_with_engine, plant_source_views, standalone_emulator_with_engine, ACCOUNT_ID,
    PRIMARY_ARN,
};
// The two family accounts and the past billing month the Support suites already
// name, so one set of account ids serves every suite that pages over them.
use crate::business_support_account_charges::{
    MEMBER_ACCOUNT_ID, OTHER_MEMBER_ACCOUNT_ID, PAST_MONTH,
};
use crate::credit_allocation_history::at;
use crate::page_walk::{assert_the_page_size_rule, Read};

/// The page sizes a read whose `maxResults` is modelled `@range(min: 1, max:
/// 100)` is walked at: one entry a page, two, every stored entry at once, and
/// the largest page the surface admits.
const SIZES_TO_100: &[i64] = &[1, 2, 3, 100];

const LIST_BILLING_VIEWS: Read = Read {
    operation: "ListBillingViews",
    page_member: "billingViews",
    identity: &["arn"],
    page_sizes: SIZES_TO_100,
};

const LIST_SOURCE_VIEWS: Read = Read {
    operation: "ListSourceViewsForBillingView",
    page_member: "sourceViews",
    identity: &[],
    page_sizes: SIZES_TO_100,
};

const LIST_BILLING_VIEW_SEGMENTS: Read = Read {
    operation: "ListBillingViewSegments",
    page_member: "items",
    identity: &["timeRange.beginDateInclusive"],
    page_sizes: SIZES_TO_100,
};

const GET_CREDIT_ALLOCATION_HISTORY: Read = Read {
    operation: "GetCreditAllocationHistory",
    page_member: "creditAllocationHistoryList",
    identity: &["billingMonth", "creditId", "appliedServiceName"],
    // `maxResults` of this read is modelled `@range(min: 1, max: 1000)`.
    page_sizes: &[1, 2, 3, 1000],
};

const LIST_BUSINESS_SUPPORT_ACCOUNT_CHARGES: Read = Read {
    operation: "ListBusinessSupportAccountCharges",
    page_member: "accountCharges",
    identity: &["accountId"],
    page_sizes: SIZES_TO_100,
};

const LIST_BUSINESS_SUPPORT_SUBSCRIPTION_HISTORY: Read = Read {
    operation: "ListBusinessSupportSubscriptionHistory",
    page_member: "subscriptionContracts",
    identity: &["accountId"],
    page_sizes: SIZES_TO_100,
};

const LIST_ENTERPRISE_SUPPORT_LINKED_ACCOUNT_CHARGES: Read = Read {
    operation: "ListEnterpriseSupportLinkedAccountCharges",
    page_member: "linkedAccount",
    identity: &["accountId"],
    page_sizes: SIZES_TO_100,
};

const GET_BILLING_PREFERENCES: Read = Read {
    operation: "GetBillingPreferences",
    page_member: "billingPreferences",
    identity: &["key"],
    // `maxResults` of this read is modelled `@range(min: 1, max: 50)`.
    page_sizes: &[1, 2, 3, 50],
};

/// Create `count` custom billing views beside the account's PRIMARY view.
async fn create_views(router: &MultiServiceRouter, count: usize) -> Vec<String> {
    let mut arns = Vec::with_capacity(count);
    for index in 0..count {
        let (status, created) = call(
            router,
            "CreateBillingView",
            &json!({
                "name": format!("page-size-{index}"),
                "sourceViews": [PRIMARY_ARN],
                "clientToken": format!("page-size-{index}"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"setup\": expected view {index} to be created, got {status} {created}"
        );
        arns.push(
            created["arn"]
                .as_str()
                .unwrap_or_else(|| panic!("a create answers an arn, got {created}"))
                .to_string(),
        );
    }
    arns
}

/// Record one account-month of Support-eligible spend under `plan`, and put the
/// account in the consolidated billing family so the payer account's answer
/// covers its bill.
///
/// The emulator runs no billing pipeline, so no modelled operation accrues
/// spend: these records go into the shared engine's store directly, exactly as
/// the suites that own these reads seed theirs.
fn record_spend(
    engine: &Arc<engine::InMemoryEngine>,
    account_id: &str,
    billing_month: &str,
    plan: &str,
    spend_minor: i64,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    state
        .consolidated_billing_family
        .insert(account_id.to_string(), format!("Account {account_id}"));
    assert!(
        state.record_support_eligible_spend(SupportEligibleSpend {
            account_id: account_id.to_string(),
            billing_month: billing_month.to_string(),
            support_plan_name: plan.to_string(),
            currency_code: "USD".to_string(),
            by_service: vec![SupportServiceSpend {
                contributing_service: "Amazon Elastic Compute Cloud".to_string(),
                item_type: SPEND_ITEM_TYPE_USAGE.to_string(),
                description: None,
                charge_amount_minor: spend_minor,
            }],
            discount: None,
            reserved_instance_spend_minor: 0,
            savings_plan_spend_minor: 0,
            is_estimated_bill: false,
        }),
        "case \"setup\": the seeded spend of {account_id:?} must fit in the store"
    );
}

/// The accounts every Support read below pages over: the caller's own account
/// and two members of its consolidated billing family.
fn support_accounts() -> [&'static str; 3] {
    [caller_account_id(), MEMBER_ACCOUNT_ID, OTHER_MEMBER_ACCOUNT_ID]
}

/// One emulator whose store holds one month of Support-eligible spend under
/// `plan` for each of [`support_accounts`].
fn emulator_holding_support_spend(plan: &str) -> MultiServiceRouter {
    let (router, engine) = standalone_emulator_with_engine();
    for account in support_accounts() {
        record_spend(&engine, account, PAST_MONTH, plan, 1_000_000);
    }
    router
}

/// The views the account holds, the PRIMARY one included.
#[tokio::test]
async fn list_billing_views_answers_by_the_one_page_size_rule() {
    let (router, _engine) = emulator_with_engine();
    let created = create_views(&router, 2).await;
    assert_the_page_size_rule(&router, &LIST_BILLING_VIEWS, &json!({}), created.len() + 1).await;
}

/// The source views of one created view.
#[tokio::test]
async fn list_source_views_for_billing_view_answers_by_the_one_page_size_rule() {
    let (router, engine) = emulator_with_engine();
    let sources: Vec<String> = std::iter::once(PRIMARY_ARN.to_string())
        .chain(
            (0..2).map(|index| {
                format!("arn:aws:billing::{ACCOUNT_ID}:billingview/page-size-source-{index}")
            }),
        )
        .collect();
    // A create resolves every ARN its `sourceViews` names against the store, so
    // the views this read reports are planted first.
    plant_source_views(&engine, &sources);
    let (status, created) = call(
        &router,
        "CreateBillingView",
        &json!({
            "name": "page-size-sources",
            "sourceViews": sources,
            "clientToken": "page-size-sources",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"setup\": expected the view to be created, got {status} {created}"
    );
    let arn = created["arn"].as_str().expect("a create answers an arn");
    assert_the_page_size_rule(
        &router,
        &LIST_SOURCE_VIEWS,
        &json!({ "arn": arn }),
        sources.len(),
    )
    .await;
}

/// A segment timeline of the PRIMARY view: three recorded periods of unchanged
/// relationships, reported over a period that covers them all. The first is
/// bounded on neither its begin side — it was in effect before any period a
/// caller can ask about — and so replaces the one segment a fresh account's
/// timeline carries.
#[tokio::test]
async fn list_billing_view_segments_answers_by_the_one_page_size_rule() {
    let (router, engine) = standalone_emulator_with_engine();
    let period = (at(2024, 3, 1, 0), at(2024, 4, 1, 0));
    let recorded: [(Option<i64>, Option<i64>); 3] = [
        (None, Some(at(2024, 3, 10, 0))),
        (Some(at(2024, 3, 10, 0)), Some(at(2024, 3, 20, 0))),
        (Some(at(2024, 3, 20, 0)), Some(period.1)),
    ];
    {
        // The store holds a segment's bounds as instants; a bound this test
        // names is epoch seconds, the scale `at` reads the civil calendar on.
        let stored = |secs: i64| {
            UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).expect("a post-epoch instant"))
        };
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let mut state = state.lock();
        for (begin, end) in recorded {
            assert!(
                state.record_billing_view_segment(BillingViewSegment {
                    begin_date_inclusive: begin.map(stored),
                    end_date_exclusive: end.map(stored),
                    ..BillingViewSegment::in_effect(PRIMARY_ARN, BILLING_DOMAIN_BILLABLE)
                }),
                "case \"setup\": the seeded segment beginning {begin:?} must fit in the store"
            );
        }
    }
    assert_the_page_size_rule(
        &router,
        &LIST_BILLING_VIEW_SEGMENTS,
        &json!({
            "arn": PRIMARY_ARN,
            "timeRange": {
                "beginDateInclusive": period.0,
                "endDateExclusive": period.1,
            },
        }),
        recorded.len(),
    )
    .await;
}

/// Three applications of one credit, each in its own billing month inside the
/// requested range.
#[tokio::test]
async fn get_credit_allocation_history_answers_by_the_one_page_size_rule() {
    let (router, engine) = standalone_emulator_with_engine();
    let months = ["2025-01", "2025-02", "2025-03"];
    {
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
                    account_id: caller_account_id().to_string(),
                    applied_service_name: "Amazon Elastic Compute Cloud".to_string(),
                    billing_month: month.to_string(),
                    is_estimated_bill: false,
                }),
                "case \"setup\": the seeded allocation of {month:?} must fit in the store"
            );
        }
    }
    assert_the_page_size_rule(
        &router,
        &GET_CREDIT_ALLOCATION_HISTORY,
        &json!({
            "accountId": caller_account_id(),
            "startDate": at(2025, 1, 1, 0),
            "endDate": at(2025, 3, 31, 23),
        }),
        months.len(),
    )
    .await;
}

/// One month's Business Support bills of three accounts of the family.
#[tokio::test]
async fn list_business_support_account_charges_answers_by_the_one_page_size_rule() {
    let router = emulator_holding_support_spend(SUPPORT_PLAN_BUSINESS);
    assert_the_page_size_rule(
        &router,
        &LIST_BUSINESS_SUPPORT_ACCOUNT_CHARGES,
        &json!({ "billingMonth": PAST_MONTH }),
        support_accounts().len(),
    )
    .await;
}

/// The Support subscription the same three bills record.
#[tokio::test]
async fn list_business_support_subscription_history_answers_by_the_one_page_size_rule() {
    let router = emulator_holding_support_spend(SUPPORT_PLAN_BUSINESS);
    assert_the_page_size_rule(
        &router,
        &LIST_BUSINESS_SUPPORT_SUBSCRIPTION_HISTORY,
        &json!({ "billingMonth": PAST_MONTH }),
        support_accounts().len(),
    )
    .await;
}

/// The same month's bills, for a family subscribed to Enterprise Support.
#[tokio::test]
async fn list_enterprise_support_linked_account_charges_answers_by_the_one_page_size_rule() {
    let router = emulator_holding_support_spend(SUPPORT_PLAN_ENTERPRISE);
    assert_the_page_size_rule(
        &router,
        &LIST_ENTERPRISE_SUPPORT_LINKED_ACCOUNT_CHARGES,
        &json!({ "billingMonth": PAST_MONTH }),
        support_accounts().len(),
    )
    .await;
}

/// Three preference keys of one feature, set over the wire and read back.
#[tokio::test]
async fn get_billing_preferences_answers_by_the_one_page_size_rule() {
    let (router, engine) = standalone_emulator_with_engine();
    let feature = "BILLING_ALERTS";
    // An organization-wide feature: the caller reaches it while it manages an
    // organization, the standing `tests/all/billing_feature_access.rs` pins.
    crate::billing_feature_access::manage_an_organization(&engine);
    let keys: Vec<String> = (0..3).map(|index| format!("key/{index:03}")).collect();
    let pairs: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "key": key, "value": "ENABLED" }))
        .collect();
    let (status, body) = call(
        &router,
        "UpdateBillingPreferences",
        &json!({ "feature": feature, "billingPreferencesPerKey": pairs }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"setup\": expected the preference keys to be stored, got {status} {body}"
    );
    assert_the_page_size_rule(
        &router,
        &GET_BILLING_PREFERENCES,
        &json!({ "features": [feature] }),
        keys.len(),
    )
    .await;
}
