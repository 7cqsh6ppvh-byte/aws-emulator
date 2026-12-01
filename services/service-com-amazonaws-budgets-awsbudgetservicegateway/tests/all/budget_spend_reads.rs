// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the SPEND reads of a budget: `DescribeBudgetSpend` and
//! `DescribeBudgetSpendForPrincipal`, driven over the wire through the same
//! `MultiServiceRouter` the production router serves from.
//!
//! Each test states a RULE and asserts it over a table whose rows differ along what the
//! rule generalises over:
//!
//! 1. A spend read reports the budget's own limit and dimension, the grouping the answer
//!    uses — the `GroupBy` the request named, or the budget's own
//!    `BudgetLimitDimensions` — and the rows of spend under that grouping: one row for the
//!    budget's total spend where the answer is grouped by nothing, and one row per PRINCIPAL
//!    that has spend where it is grouped. Nothing spends behind a budget in this emulator,
//!    so a grouped read reports no rows at all and the one total row reports the attributed
//!    zero in the unit the budget's limit names, `LIMIT_REACHED` exactly where that zero has
//!    reached the limit.
//! 2. The per-principal read reports one item per USER-BASED budget of the account — the
//!    budgets whose metric is `PublicOnDemandCost` or `EstimatedContractedCost` — in
//!    `BudgetName` order, each with that budget's own current period, limit and spend, and
//!    the principal as the key of the row for a budget that limits each principal
//!    separately.
//! 3. Both are reporting operations: a second call reports the same thing, and the budget
//!    they read is left exactly as it was.
//!
//! The harness (`router`, `call`, `caller_account`, `is_error`, `same`) is the one
//! `tests/all/budget_lifecycle.rs` builds, so every suite in this target drives the service
//! the same way.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::time::SystemTime;

/// The model-derived catalogs and the service's own published constants, so the tables below
/// cannot drift from the model or from the code under test.
use service_com_amazonaws_budgets_awsbudgetservicegateway::ops::types::{
    BUDGET_LIMIT_DIMENSION_TYPE_VALUES, LIMIT_STATUS_VALUES, METRIC_VALUES,
    SPEND_ATTRIBUTION_VALUES, SPEND_PRINCIPAL_TYPE_VALUES,
};
use service_com_amazonaws_budgets_awsbudgetservicegateway::state::{
    ATTRIBUTED_SPEND_AMOUNT, LIMIT_STATUS_LIMIT_REACHED, LIMIT_STATUS_WITHIN_LIMIT,
    USER_BASED_METRICS,
};

use super::budget_lifecycle::{account, call, caller_account, is_error, router, same};

/// The `Metric` a user-based budget below is aggregated by, and a metric that is NOT one
/// (both from the model's own catalog, by way of the service's published list of the two
/// that make a budget user-based).
fn user_based_metric() -> &'static str {
    USER_BASED_METRICS[0]
}

/// A `Metric` the model lists that does NOT make a budget user-based — the rows that must be
/// left out of the per-principal listing and reported without a `SpendSummary`.
fn other_metric() -> &'static str {
    METRIC_VALUES
        .iter()
        .find(|metric| !USER_BASED_METRICS.contains(metric))
        .expect("the model lists a metric that is not one of the two user-based ones")
}

/// The one `BudgetLimitDimensionType` the model lists ("the only valid value is
/// `DIMENSION`").
fn dimension_type() -> &'static str {
    BUDGET_LIMIT_DIMENSION_TYPE_VALUES[0]
}

/// A `CreateBudget` body for a budget named `name`.
///
/// `metric` is the `Metrics` entry the budget is aggregated by, or `None` for a budget that
/// selects no metric at all; `attribution` is the `SpendAttributions` entry whose principals
/// the limit applies to separately, and a budget that names one also carries the
/// `BudgetLimitDimensions` keyed by it — "the dimension key must be the same value as the
/// budget's `SpendAttributions`" (`Budget$BudgetLimitDimensions`).
fn budget_body(
    account_id: &str,
    name: &str,
    time_unit: &str,
    amount: &str,
    metric: Option<&str>,
    attribution: Option<&str>,
) -> Value {
    let mut budget = json!({
        "BudgetName": name,
        "TimeUnit": time_unit,
        "BudgetType": "COST",
        "BudgetLimit": {"Amount": amount, "Unit": "USD"},
    });
    if let Some(metric) = metric {
        budget["Metrics"] = json!([metric]);
    }
    if let Some(attribution) = attribution {
        budget["SpendAttributions"] = json!([attribution]);
        budget["BudgetLimitDimensions"] =
            json!([{"Type": dimension_type(), "Key": attribution}]);
    }
    json!({"AccountId": account_id, "Budget": budget})
}

/// Create one budget, which every row of this suite must be allowed to create.
async fn create(router: &MultiServiceRouter, case: &str, body: &Value) {
    let (status, answered) = call(router, "CreateBudget", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateBudget to answer 200, got {status} {answered}"
    );
}

/// One `DescribeBudgetSpend` call.
async fn describe_spend(
    router: &MultiServiceRouter,
    account_id: &str,
    budget_name: &str,
    group_by: Option<Value>,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> (u16, Value) {
    let mut request = json!({"AccountId": account_id, "BudgetName": budget_name});
    if let Some(group_by) = group_by {
        request["GroupBy"] = group_by;
    }
    if let Some(max) = max_results {
        request["MaxResults"] = json!(max);
    }
    if let Some(token) = next_token {
        request["NextToken"] = json!(token);
    }
    call(router, "DescribeBudgetSpend", &request).await
}

/// One `DescribeBudgetSpendForPrincipal` call.
async fn describe_spend_for_principal(
    router: &MultiServiceRouter,
    account_id: &str,
    principal: &Value,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> (u16, Value) {
    let mut request = json!({"AccountId": account_id, "Principal": principal.clone()});
    if let Some(max) = max_results {
        request["MaxResults"] = json!(max);
    }
    if let Some(token) = next_token {
        request["NextToken"] = json!(token);
    }
    call(router, "DescribeBudgetSpendForPrincipal", &request).await
}

/// Whether `period` is a `TimePeriod` that covers `at`: a start at or before it and an end
/// after it, which is what "the current period of the budget" means.
fn covers(period: &Value, at: SystemTime) -> bool {
    let secs = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| since.as_secs_f64())
        .unwrap_or_default();
    let bound = |member: &str| period.get(member).and_then(Value::as_f64);
    matches!((bound("Start"), bound("End")), (Some(start), Some(end)) if start <= secs && secs < end)
}

/// One row of the spend-read table.
struct SpendRow {
    case: &'static str,
    time_unit: &'static str,
    amount: &'static str,
    metric: Option<&'static str>,
    attribution: Option<&'static str>,
    /// The `GroupBy` the request names, or `None` for a request that names none.
    group_by: Option<Value>,
    /// The `LimitStatus` the one total-spend row must carry, or `None` where the answer is
    /// grouped and so reports no row at all.
    limit_status: Option<&'static str>,
}

/// The spend-read table. The rows differ along whether the budget limits each principal
/// separately (and so along the grouping the answer takes from the budget), whether the
/// request names its own `GroupBy`, the metric the budget is aggregated by, the budget's
/// granularity, and whether the attributed zero has reached the budget's limit.
fn spend_rows() -> Vec<SpendRow> {
    vec![
        SpendRow {
            case: "a user-based budget with one limit for the whole budget",
            time_unit: "MONTHLY",
            amount: "500",
            metric: Some(user_based_metric()),
            attribution: None,
            group_by: None,
            limit_status: Some(LIMIT_STATUS_WITHIN_LIMIT),
        },
        SpendRow {
            case: "the same budget at a limit the attributed zero has reached",
            time_unit: "MONTHLY",
            amount: "0",
            metric: Some(user_based_metric()),
            attribution: None,
            group_by: None,
            limit_status: Some(LIMIT_STATUS_LIMIT_REACHED),
        },
        SpendRow {
            case: "a budget aggregated by a metric that is not user-based",
            time_unit: "DAILY",
            amount: "12.50",
            metric: Some(other_metric()),
            attribution: None,
            group_by: None,
            limit_status: Some(LIMIT_STATUS_WITHIN_LIMIT),
        },
        SpendRow {
            case: "a budget that selects no metric at all",
            time_unit: "WEEKLY",
            amount: "250",
            metric: None,
            attribution: None,
            group_by: None,
            limit_status: Some(LIMIT_STATUS_WITHIN_LIMIT),
        },
        SpendRow {
            case: "a budget with a limit for each IAM principal",
            time_unit: "QUARTERLY",
            amount: "100",
            metric: Some(user_based_metric()),
            attribution: Some("IAM_PRINCIPAL"),
            group_by: None,
            limit_status: None,
        },
        SpendRow {
            case: "a budget with a limit for each Identity Center user, grouped by that key",
            time_unit: "ANNUALLY",
            amount: "100",
            metric: Some(user_based_metric()),
            attribution: Some("IDENTITY_CENTER_USER"),
            group_by: Some(json!([{"Type": "DIMENSION", "Key": "IDENTITY_CENTER_USER"}])),
            limit_status: None,
        },
        SpendRow {
            case: "a budget with one limit for all principals, grouped by a principal key",
            time_unit: "MONTHLY",
            amount: "500",
            metric: Some(user_based_metric()),
            attribution: None,
            group_by: Some(json!([{"Type": "DIMENSION", "Key": "IAM_PRINCIPAL"}])),
            limit_status: None,
        },
    ]
}

/// RULE 1: a spend read reports the budget's own limit and dimension, the grouping the
/// answer uses, and the rows of spend under that grouping — the budget's total spend where
/// nothing groups it, and one row per principal with spend where something does.
#[tokio::test]
async fn a_spend_read_reports_the_rows_of_the_grouping_it_uses() {
    let router = router();
    let account_id = caller_account();

    for (index, row) in spend_rows().into_iter().enumerate() {
        let case = row.case;
        let budget_name = format!("spend-{index}");
        create(
            &router,
            case,
            &budget_body(
                &account_id,
                &budget_name,
                row.time_unit,
                row.amount,
                row.metric,
                row.attribution,
            ),
        )
        .await;

        let at = SystemTime::now();
        let (status, body) =
            describe_spend(&router, &account_id, &budget_name, row.group_by.clone(), None, None)
                .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeBudgetSpend to answer 200, got {status} {body}"
        );

        // The limit the budget was written with, reported as the budget's own read reports
        // it — character for character, since a caller's `Spend$Amount` is an opaque
        // decimal string.
        assert!(
            same(&body["BudgetLimit"], &json!({"Amount": row.amount, "Unit": "USD"})),
            "case {case:?}: expected the budget's own limit, got {}",
            body["BudgetLimit"]
        );

        // The dimension the budget carries, and the grouping the answer uses: the
        // `GroupBy` the request named, else the budget's own dimension, and no member at
        // all where the answer is grouped by nothing.
        let dimensions = row
            .attribution
            .map(|key| json!([{"Type": dimension_type(), "Key": key}]));
        match &dimensions {
            Some(expected) => assert!(
                same(&body["BudgetLimitDimensions"], expected),
                "case {case:?}: expected the budget's dimension {expected}, got {}",
                body["BudgetLimitDimensions"]
            ),
            None => assert!(
                body.get("BudgetLimitDimensions").is_none(),
                "case {case:?}: expected no dimension on a budget written without one, got {}",
                body["BudgetLimitDimensions"]
            ),
        }
        let grouping = row.group_by.clone().or(dimensions);
        match &grouping {
            Some(expected) => assert!(
                same(&body["GroupDefinitions"], expected),
                "case {case:?}: expected the grouping {expected}, got {}",
                body["GroupDefinitions"]
            ),
            None => assert!(
                body.get("GroupDefinitions").is_none(),
                "case {case:?}: expected no grouping member on an answer grouped by nothing, \
                 got {}",
                body["GroupDefinitions"]
            ),
        }

        // The rows themselves.
        match row.limit_status {
            Some(limit_status) => {
                let expected = json!([{
                    "Keys": [],
                    "Spend": {"Amount": ATTRIBUTED_SPEND_AMOUNT, "Unit": "USD"},
                    "LimitStatus": limit_status,
                }]);
                assert!(
                    same(&body["SpendByGroup"], &expected),
                    "case {case:?}: expected the one total-spend row {expected}, got {}",
                    body["SpendByGroup"]
                );
            }
            None => assert!(
                body.get("SpendByGroup").is_none(),
                "case {case:?}: expected no row for a grouping no principal has spend under, \
                 got {}",
                body["SpendByGroup"]
            ),
        }

        // The period in progress, and nothing of a spend update that never ran.
        assert!(
            covers(&body["TimePeriod"], at),
            "case {case:?}: expected the period in progress to cover the call, got {}",
            body["TimePeriod"]
        );
        assert!(
            body.get("LastUpdatedTime").is_none(),
            "case {case:?}: expected no spend-update instant, got {}",
            body["LastUpdatedTime"]
        );
        assert!(
            body.get("NextToken").is_none(),
            "case {case:?}: expected a single page to carry no token, got {}",
            body["NextToken"]
        );
    }
}

/// RULE 3 for the per-budget read: it reports, and writes nothing — a second call answers
/// the same thing and the budget reads back exactly as it did before.
#[tokio::test]
async fn reading_the_spend_twice_reports_the_same_thing_and_changes_no_budget() {
    let router = router();
    let account_id = caller_account();
    let budget_name = "spend-read-purity";
    create(
        &router,
        "read purity",
        &budget_body(
            &account_id,
            budget_name,
            "MONTHLY",
            "750",
            Some(user_based_metric()),
            Some("IAM_PRINCIPAL"),
        ),
    )
    .await;

    let before = call(
        &router,
        "DescribeBudget",
        &json!({"AccountId": &account_id, "BudgetName": budget_name}),
    )
    .await;
    let (first_status, first) =
        describe_spend(&router, &account_id, budget_name, None, None, None).await;
    let (second_status, second) =
        describe_spend(&router, &account_id, budget_name, None, None, None).await;
    assert_eq!(
        (first_status, second_status),
        (200, 200),
        "expected both spend reads to answer 200, got {first_status} {first} and \
         {second_status} {second}"
    );
    assert!(
        same(&first, &second),
        "expected a repeated spend read to report the same answer, got {second} after {first}"
    );
    let after = call(
        &router,
        "DescribeBudget",
        &json!({"AccountId": &account_id, "BudgetName": budget_name}),
    )
    .await;
    assert!(
        same(&before.1, &after.1),
        "expected the spend reads to leave the budget alone, got {} after {}",
        after.1,
        before.1
    );
}

/// RULE 1's refusals: the budget a spend read names has to be one this account holds, the
/// account has to be the caller's own, and a pagination token this service never minted
/// decodes nowhere.
#[tokio::test]
async fn a_spend_read_refuses_what_it_cannot_report_on() {
    let router = router();
    let account_id = caller_account();
    let budget_name = "spend-refusals";
    create(
        &router,
        "refusals",
        &budget_body(
            &account_id,
            budget_name,
            "MONTHLY",
            "500",
            Some(user_based_metric()),
            None,
        ),
    )
    .await;

    let (status, body) = describe_spend(&router, &account_id, "no-such-budget", None, None, None).await;
    assert_eq!(
        status, 400,
        "expected a budget this account does not hold to be refused, got {status} {body}"
    );
    assert!(
        is_error(&body, "NotFoundException"),
        "expected NotFoundException for a missing budget, got {body}"
    );

    let foreign = account(210_987_654_321);
    let (status, body) = describe_spend(&router, &foreign, budget_name, None, None, None).await;
    assert_eq!(
        status, 400,
        "expected another account's budget to be refused, got {status} {body}"
    );
    assert!(
        is_error(&body, "AccessDeniedException"),
        "expected AccessDeniedException for a foreign account, got {body}"
    );

    for token in ["ZZZZ", "0123456789abcdef"] {
        let (status, body) =
            describe_spend(&router, &account_id, budget_name, None, None, Some(token)).await;
        assert_eq!(
            status, 400,
            "token {token:?}: expected a token this service never minted to be refused with \
             400, got {status} {body}"
        );
        assert!(
            is_error(&body, "InvalidNextTokenException"),
            "token {token:?}: expected InvalidNextTokenException, got {body}"
        );
    }
}

/// The principals a per-principal read asks about: one of each `SpendPrincipalType` the
/// model lists, each id satisfying `SpendPrincipalInputId`'s pattern (an IAM ARN, and the
/// UUID form an Identity Center user is named by).
fn principals() -> Vec<(&'static str, Value)> {
    assert_eq!(
        SPEND_PRINCIPAL_TYPE_VALUES,
        &["IAM_PRINCIPAL", "IDENTITY_CENTER_USER"],
        "the principal-type catalog this table spans changed: {SPEND_PRINCIPAL_TYPE_VALUES:?}"
    );
    vec![
        (
            "an IAM role",
            json!({
                "Type": "IAM_PRINCIPAL",
                "Id": "arn:aws:iam::111122223333:role/app-runtime"
            }),
        ),
        (
            "an Identity Center user",
            json!({
                "Type": "IDENTITY_CENTER_USER",
                "Id": "a1b2c3d4-5e6f-47a8-b9c0-d1e2f3a4b5c6"
            }),
        ),
    ]
}

/// RULE 2: the per-principal read reports one item per user-based budget of the account, in
/// `BudgetName` order, each with that budget's own period, limit and spend — and the
/// principal as the row's key for a budget that limits each principal separately.
#[tokio::test]
async fn the_per_principal_read_reports_one_item_per_user_based_budget() {
    let router = router();
    let account_id = caller_account();

    // Three budgets, differing along what the rule selects on: a user-based budget with one
    // limit for all principals, a user-based budget with a limit for each principal, and a
    // budget aggregated by a metric that is not user-based.
    let seeded = [
        ("b-shared", "500", Some(user_based_metric()), None),
        (
            "a-per-principal",
            "0",
            Some(user_based_metric()),
            Some("IAM_PRINCIPAL"),
        ),
        ("c-other-metric", "900", Some(other_metric()), None),
    ];
    for (name, amount, metric, attribution) in seeded {
        create(
            &router,
            name,
            &budget_body(&account_id, name, "MONTHLY", amount, metric, attribution),
        )
        .await;
    }

    for (case, principal) in principals() {
        let at = SystemTime::now();
        let (status, body) =
            describe_spend_for_principal(&router, &account_id, &principal, None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeBudgetSpendForPrincipal to answer 200, got \
             {status} {body}"
        );
        let items = body["SpendByBudget"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            items
                .iter()
                .map(|item| item["BudgetName"].as_str().unwrap_or_default())
                .collect::<Vec<&str>>(),
            vec!["a-per-principal", "b-shared"],
            "case {case:?}: expected the user-based budgets in BudgetName order, got {body}"
        );

        let principal_id = principal["Id"].as_str().unwrap_or_default();
        let expected = [
            // The per-principal budget: its limit applies to this principal, whose id is
            // the key of the row, and the attributed zero has reached that zero limit.
            json!({
                "BudgetName": "a-per-principal",
                "BudgetLimit": {"Amount": "0", "Unit": "USD"},
                "BudgetLimitDimensions": [{"Type": dimension_type(), "Key": "IAM_PRINCIPAL"}],
                "Spend": {"Amount": ATTRIBUTED_SPEND_AMOUNT, "Unit": "USD"},
                "LimitStatus": LIMIT_STATUS_LIMIT_REACHED,
                "Keys": [principal_id],
            }),
            // The budget with one limit for all principals: no dimension, so no key.
            json!({
                "BudgetName": "b-shared",
                "BudgetLimit": {"Amount": "500", "Unit": "USD"},
                "Spend": {"Amount": ATTRIBUTED_SPEND_AMOUNT, "Unit": "USD"},
                "LimitStatus": LIMIT_STATUS_WITHIN_LIMIT,
                "Keys": [],
            }),
        ];
        for (item, want) in items.iter().zip(expected) {
            let mut without_period = item.clone();
            let period = without_period
                .as_object_mut()
                .expect("an item is an object")
                .remove("TimePeriod")
                .unwrap_or(Value::Null);
            assert!(
                same(&without_period, &want),
                "case {case:?}: expected the item {want}, got {item}"
            );
            assert!(
                covers(&period, at),
                "case {case:?}: expected the budget's period in progress to cover the call, \
                 got {period}"
            );
        }
        assert!(
            body.get("NextToken").is_none(),
            "case {case:?}: expected a single page to carry no token, got {}",
            body["NextToken"]
        );
    }
}

/// RULE 2's pagination: the items are served in one order, a page at a time, and the token
/// of the last page is withheld — so a caller walking the pages sees every item once.
#[tokio::test]
async fn the_per_principal_read_pages_the_budgets_in_one_order() {
    let router = router();
    let account_id = caller_account();
    let names = ["p-one", "p-three", "p-two"];
    for name in names {
        create(
            &router,
            name,
            &budget_body(
                &account_id,
                name,
                "MONTHLY",
                "400",
                Some(user_based_metric()),
                None,
            ),
        )
        .await;
    }
    let (_, principal) = principals().remove(0);

    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..names.len() {
        let (status, body) = describe_spend_for_principal(
            &router,
            &account_id,
            &principal,
            Some(1),
            token.as_deref(),
        )
        .await;
        assert_eq!(
            status, 200,
            "page {page}: expected the paginated read to answer 200, got {status} {body}"
        );
        let items = body["SpendByBudget"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            items.len(),
            1,
            "page {page}: expected one item per page, got {body}"
        );
        walked.push(items[0]["BudgetName"].as_str().unwrap_or_default().to_string());
        token = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        assert_eq!(
            token.is_some(),
            page + 1 < names.len(),
            "page {page}: expected a token only while items remain, got {body}"
        );
    }
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    assert_eq!(
        walked, sorted,
        "expected the walk to report every budget once, in BudgetName order"
    );
}

/// RULE 2's refusals, and RULE 3 for the per-principal read: another account is refused, a
/// token this service never minted decodes nowhere, and an account holding no user-based
/// budget is answered with the empty list the `@required` member must carry.
#[tokio::test]
async fn the_per_principal_read_refuses_what_it_cannot_report_on() {
    let router = router();
    let account_id = caller_account();
    let (_, principal) = principals().remove(0);

    let (status, body) = describe_spend_for_principal(
        &router,
        &account(210_987_654_321),
        &principal,
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 400,
        "expected another account to be refused, got {status} {body}"
    );
    assert!(
        is_error(&body, "AccessDeniedException"),
        "expected AccessDeniedException for a foreign account, got {body}"
    );

    for token in ["ZZZZ", "0123456789abcdef"] {
        let (status, body) =
            describe_spend_for_principal(&router, &account_id, &principal, None, Some(token)).await;
        assert_eq!(
            status, 400,
            "token {token:?}: expected a token this service never minted to be refused with \
             400, got {status} {body}"
        );
        assert!(
            is_error(&body, "InvalidNextTokenException"),
            "token {token:?}: expected InvalidNextTokenException, got {body}"
        );
    }

    // An account with no user-based budget at all: the member is `@required`, so the answer
    // carries the empty list rather than leaving it out.
    create(
        &router,
        "no user-based budget",
        &budget_body(
            &account_id,
            "only-legacy",
            "MONTHLY",
            "100",
            Some(other_metric()),
            None,
        ),
    )
    .await;
    let (status, body) =
        describe_spend_for_principal(&router, &account_id, &principal, None, None).await;
    assert_eq!(
        status, 200,
        "expected an account with no user-based budget to be served, got {status} {body}"
    );
    assert!(
        same(&body["SpendByBudget"], &json!([])),
        "expected the required item list to be empty, got {body}"
    );
}

/// RULE: the value sets these reads report are the model's own, so the constants this
/// service publishes for them cannot drift from it.
#[test]
fn the_reported_value_sets_are_the_models_own() {
    for metric in USER_BASED_METRICS {
        assert!(
            METRIC_VALUES.contains(&metric),
            "the model's Metric catalog no longer lists {metric:?}: {METRIC_VALUES:?}"
        );
    }
    assert_eq!(
        LIMIT_STATUS_VALUES,
        &[LIMIT_STATUS_LIMIT_REACHED, LIMIT_STATUS_WITHIN_LIMIT],
        "the LimitStatus catalog changed: {LIMIT_STATUS_VALUES:?}"
    );
    assert_eq!(
        SPEND_ATTRIBUTION_VALUES, SPEND_PRINCIPAL_TYPE_VALUES,
        "a budget attributes spend to the kinds of principal the per-principal read asks \
         about, so the two catalogs must agree: {SPEND_ATTRIBUTION_VALUES:?} and \
         {SPEND_PRINCIPAL_TYPE_VALUES:?}"
    );
    assert_eq!(
        BUDGET_LIMIT_DIMENSION_TYPE_VALUES,
        &["DIMENSION"],
        "the BudgetLimitDimensionType catalog changed: {BUDGET_LIMIT_DIMENSION_TYPE_VALUES:?}"
    );
}
