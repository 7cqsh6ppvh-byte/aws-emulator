// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for what a USER-BASED budget — one aggregated by the
//! `PublicOnDemandCost` or `EstimatedContractedCost` metric — adds to the reads of this
//! service, driven over the wire through the same `MultiServiceRouter` the production router
//! serves from.
//!
//! Each test states a RULE and asserts it over a table whose rows differ along what the rule
//! generalises over:
//!
//! 1. `Budget$SpendSummary` is the SERVICE's read-only summary of a budget's spend for the
//!    period in progress: reported by both budget reads for a user-based budget and by
//!    neither for any other, carrying the counts of principals and of reached limits only for
//!    a budget that limits each principal separately, and never a value a request claimed.
//! 2. `Notification$InAlarmCount` counts the budget's own limits at or above the
//!    notification's threshold: reported only for a notification of a user-based budget that
//!    limits each principal separately, and never a value a request claimed.
//! 3. An account-wide listing that takes `Metrics` reports only what belongs to budgets using
//!    one of the named metrics — the budgets themselves, the actions of those budgets, and
//!    their notifications — and a filter that names no metric restricts nothing.
//! 4. A budget's `BudgetLimitDimensions` has to be keyed by the kind of principal its spend
//!    is attributed to.
//!
//! The harness (`router`, `call`, `caller_account`, `is_error`, `same`) is the one
//! `tests/all/budget_lifecycle.rs` builds, and the action builders are
//! `tests/all/budget_action_execution.rs`', so every suite in this target drives the service
//! the same way.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The model-derived catalogs and the service's own published constants, so the tables below
/// cannot drift from the model or from the code under test.
use service_com_amazonaws_budgets_awsbudgetservicegateway::ops::types::{
    METRIC_VALUES, SPEND_ATTRIBUTION_VALUES,
};
use service_com_amazonaws_budgets_awsbudgetservicegateway::state::{
    ATTRIBUTED_SPEND_AMOUNT, NOTIFICATION_STATE_ALARM, NOTIFICATION_STATE_OK, USER_BASED_METRICS,
};

use super::budget_action_execution::{seed_action, simple_create_body};
use super::budget_lifecycle::{call, caller_account, is_error, router, same};

/// The `Metric` that makes a budget user-based in the rows below, and one the model lists
/// that does not.
fn user_based_metric() -> &'static str {
    USER_BASED_METRICS[0]
}

fn other_metric() -> &'static str {
    METRIC_VALUES
        .iter()
        .find(|metric| !USER_BASED_METRICS.contains(metric))
        .expect("the model lists a metric that is not one of the two user-based ones")
}

/// A budget body: `metric` is its `Metrics` entry (or none at all), and `attribution` the
/// kind of principal its limit applies to separately, which is also the key of the
/// `BudgetLimitDimensions` it then carries.
fn budget(name: &str, amount: &str, metric: Option<&str>, attribution: Option<&str>) -> Value {
    let mut budget = json!({
        "BudgetName": name,
        "TimeUnit": "MONTHLY",
        "BudgetType": "COST",
        "BudgetLimit": {"Amount": amount, "Unit": "USD"},
    });
    if let Some(metric) = metric {
        budget["Metrics"] = json!([metric]);
    }
    if let Some(attribution) = attribution {
        budget["SpendAttributions"] = json!([attribution]);
        budget["BudgetLimitDimensions"] = json!([{"Type": "DIMENSION", "Key": attribution}]);
    }
    budget
}

/// Create `budget` under the caller's account and fail the test if the setup call did not
/// take.
async fn create(router: &MultiServiceRouter, account_id: &str, case: &str, budget: &Value) {
    let (status, body) = call(
        router,
        "CreateBudget",
        &json!({"AccountId": account_id, "Budget": budget.clone()}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateBudget to answer 200, got {status} {body}"
    );
}

/// The `Budget` one `DescribeBudget` reports.
async fn describe(router: &MultiServiceRouter, account_id: &str, name: &str) -> Value {
    let (status, body) = call(
        router,
        "DescribeBudget",
        &json!({"AccountId": account_id, "BudgetName": name}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected DescribeBudget({name}) to answer 200, got {status} {body}"
    );
    body["Budget"].clone()
}

/// The same budget as the account-wide LISTING reports it.
async fn describe_in_list(router: &MultiServiceRouter, account_id: &str, name: &str) -> Value {
    let (status, body) = call(
        router,
        "DescribeBudgets",
        &json!({"AccountId": account_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected DescribeBudgets to answer 200, got {status} {body}"
    );
    body["Budgets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|budget| budget["BudgetName"] == json!(name))
        .unwrap_or_else(|| panic!("expected the listing to report {name}, got {body}"))
}

/// One row of the summary table: the budget to create, and the `SpendSummary` both reads
/// must report for it.
struct SummaryRow {
    case: &'static str,
    amount: &'static str,
    metric: Option<&'static str>,
    attribution: Option<&'static str>,
    summary: Option<Value>,
}

/// The summary table. The rows differ along the metric the budget is aggregated by (so along
/// whether it is user-based at all), whether the budget limits each principal separately (so
/// along whether the two counts are reported), the kind of principal it attributes spend to,
/// and the limit the total spend is summarised against.
fn summary_rows() -> Vec<SummaryRow> {
    let total = |amount: &str| json!({"TotalSpend": {"Amount": amount, "Unit": "USD"}});
    vec![
        SummaryRow {
            case: "a user-based budget with one limit for all principals",
            amount: "500",
            metric: Some(user_based_metric()),
            attribution: None,
            summary: Some(total(ATTRIBUTED_SPEND_AMOUNT)),
        },
        SummaryRow {
            case: "a user-based budget with a limit for each IAM principal",
            amount: "100",
            metric: Some(user_based_metric()),
            attribution: Some("IAM_PRINCIPAL"),
            summary: Some(json!({
                "TotalSpend": {"Amount": ATTRIBUTED_SPEND_AMOUNT, "Unit": "USD"},
                "PrincipalsWithSpend": 0,
                "LimitsReached": 0,
            })),
        },
        SummaryRow {
            case: "a user-based budget with a limit for each Identity Center user",
            amount: "0",
            metric: Some(USER_BASED_METRICS[1]),
            attribution: Some("IDENTITY_CENTER_USER"),
            summary: Some(json!({
                "TotalSpend": {"Amount": ATTRIBUTED_SPEND_AMOUNT, "Unit": "USD"},
                "PrincipalsWithSpend": 0,
                "LimitsReached": 0,
            })),
        },
        SummaryRow {
            case: "a budget aggregated by a metric that is not user-based",
            amount: "250",
            metric: Some(other_metric()),
            attribution: None,
            summary: None,
        },
        SummaryRow {
            case: "a budget that selects no metric at all",
            amount: "250",
            metric: None,
            attribution: None,
            summary: None,
        },
    ]
}

/// RULE 1: every read of a user-based budget reports the service's summary of its spend for
/// the period in progress, and no read of any other budget reports one.
#[tokio::test]
async fn a_user_based_budget_is_read_with_the_summary_of_its_spend() {
    let router = router();
    let account_id = caller_account();

    for (index, row) in summary_rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("summary-{index}");
        create(
            &router,
            &account_id,
            case,
            &budget(&name, row.amount, row.metric, row.attribution),
        )
        .await;

        // The single read and the account-wide listing report the same summary: it is the
        // service's own figure for one budget, so the two reads cannot disagree.
        for (read, reported) in [
            ("DescribeBudget", describe(&router, &account_id, &name).await),
            (
                "DescribeBudgets",
                describe_in_list(&router, &account_id, &name).await,
            ),
        ] {
            match &row.summary {
                Some(expected) => assert!(
                    same(&reported["SpendSummary"], expected),
                    "case {case:?}: expected {read} to report the summary {expected}, got {}",
                    reported["SpendSummary"]
                ),
                None => assert!(
                    reported.get("SpendSummary").is_none(),
                    "case {case:?}: expected {read} to report no summary, got {}",
                    reported["SpendSummary"]
                ),
            }
        }
    }
}

/// RULE 1's other half: `SpendSummary` is read-only — "you can't set it in `CreateBudget` or
/// `UpdateBudget`" — so a request claiming one changes nothing a read reports, whichever
/// write path carried the claim.
#[tokio::test]
async fn a_request_cannot_set_the_summary_of_a_budgets_spend() {
    let router = router();
    let account_id = caller_account();
    let claimed = json!({
        "TotalSpend": {"Amount": "4711", "Unit": "EUR"},
        "PrincipalsWithSpend": 9,
        "LimitsReached": 7,
        "LastUpdatedTime": 1_000_000_000_i64,
    });

    let name = "claimed-summary";
    let mut created = budget(name, "500", Some(user_based_metric()), Some("IAM_PRINCIPAL"));
    created["SpendSummary"] = claimed.clone();
    create(&router, &account_id, "a create that claims a summary", &created).await;

    let expected = json!({
        "TotalSpend": {"Amount": ATTRIBUTED_SPEND_AMOUNT, "Unit": "USD"},
        "PrincipalsWithSpend": 0,
        "LimitsReached": 0,
    });
    let after_create = describe(&router, &account_id, name).await;
    assert!(
        same(&after_create["SpendSummary"], &expected),
        "expected the create to drop the claimed summary and report {expected}, got {}",
        after_create["SpendSummary"]
    );

    let mut updated = budget(name, "900", Some(user_based_metric()), Some("IAM_PRINCIPAL"));
    updated["SpendSummary"] = claimed;
    let (status, body) = call(
        &router,
        "UpdateBudget",
        &json!({"AccountId": &account_id, "NewBudget": updated}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected UpdateBudget to answer 200, got {status} {body}"
    );
    let after_update = describe(&router, &account_id, name).await;
    assert!(
        same(&after_update["SpendSummary"], &expected),
        "expected the update to drop the claimed summary and report {expected}, got {}",
        after_update["SpendSummary"]
    );
}

/// One row of the in-alarm table.
struct AlarmRow {
    case: &'static str,
    metric: Option<&'static str>,
    attribution: Option<&'static str>,
    /// The notification's comparison, which decides the state it is reported in.
    comparison: &'static str,
    state: &'static str,
    /// The `InAlarmCount` a read must report, or `None` where it must report none.
    in_alarm_count: Option<i64>,
}

/// The in-alarm table. The rows differ along whether the budget limits each principal
/// separately and whether it is user-based (together, whether the member is reported at
/// all), and along the notification's own alarm state — nothing spends behind a budget here,
/// so a `LESS_THAN` notification of a limited budget is in alarm and a `GREATER_THAN` one is
/// not.
fn alarm_rows() -> Vec<AlarmRow> {
    vec![
        AlarmRow {
            case: "a notification of a user-based budget with a limit for each principal",
            metric: Some(user_based_metric()),
            attribution: Some("IAM_PRINCIPAL"),
            comparison: "GREATER_THAN",
            state: NOTIFICATION_STATE_OK,
            in_alarm_count: Some(0),
        },
        AlarmRow {
            case: "the same budget, with a notification that is in alarm",
            metric: Some(user_based_metric()),
            attribution: Some("IDENTITY_CENTER_USER"),
            comparison: "LESS_THAN",
            state: NOTIFICATION_STATE_ALARM,
            in_alarm_count: Some(0),
        },
        AlarmRow {
            case: "a notification of a user-based budget with one limit for all principals",
            metric: Some(user_based_metric()),
            attribution: None,
            comparison: "LESS_THAN",
            state: NOTIFICATION_STATE_ALARM,
            in_alarm_count: None,
        },
        AlarmRow {
            case: "a notification of a budget aggregated by another metric",
            metric: Some(other_metric()),
            attribution: None,
            comparison: "GREATER_THAN",
            state: NOTIFICATION_STATE_OK,
            in_alarm_count: None,
        },
        AlarmRow {
            case: "a notification of a budget that selects no metric",
            metric: None,
            attribution: None,
            comparison: "GREATER_THAN",
            state: NOTIFICATION_STATE_OK,
            in_alarm_count: None,
        },
    ]
}

/// RULE 2: a notification is reported with the number of the budget's own limits at or above
/// its threshold, for a user-based budget that limits each principal separately and for no
/// other — and never with a count a request claimed.
#[tokio::test]
async fn a_notification_of_a_user_based_budget_reports_the_limits_in_alarm() {
    let router = router();
    let account_id = caller_account();

    for (index, row) in alarm_rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("in-alarm-{index}");
        create(
            &router,
            &account_id,
            case,
            &budget(&name, "100", row.metric, row.attribution),
        )
        .await;

        // The create CLAIMS a count, which the service owns: "Amazon Web Services Budgets
        // ignores this field in a request".
        let (status, body) = call(
            &router,
            "CreateNotification",
            &json!({
                "AccountId": &account_id,
                "BudgetName": &name,
                "Notification": {
                    "NotificationType": "ACTUAL",
                    "ComparisonOperator": row.comparison,
                    "Threshold": 80.0,
                    "InAlarmCount": 6,
                },
                "Subscribers": [{"SubscriptionType": "EMAIL", "Address": "ops@example.com"}],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateNotification to answer 200, got {status} {body}"
        );

        let (status, body) = call(
            &router,
            "DescribeNotificationsForBudget",
            &json!({"AccountId": &account_id, "BudgetName": &name}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the notification read to answer 200, got {status} {body}"
        );
        let reported = body["Notifications"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected one notification, got {body}"));

        assert!(
            same(&reported["NotificationState"], &json!(row.state)),
            "case {case:?}: expected the notification to be reported in {}, got {}",
            row.state,
            reported["NotificationState"]
        );
        match row.in_alarm_count {
            Some(count) => assert!(
                same(&reported["InAlarmCount"], &json!(count)),
                "case {case:?}: expected the count {count}, got {}",
                reported["InAlarmCount"]
            ),
            None => assert!(
                reported.get("InAlarmCount").is_none(),
                "case {case:?}: expected no count on a budget that has no limit per \
                 principal, got {}",
                reported["InAlarmCount"]
            ),
        }
    }
}

/// The `Metrics` filters a listing is asked for, each with the budgets it must select out of
/// the three seeded below. The rows differ along the number of metrics named (`MetricsFilter`
/// is `@length(min: 1, max: 10)`, so a filter that is sent names at least one metric) and
/// whether the named metric is one any budget uses.
fn metric_filters() -> Vec<(&'static str, Option<Value>, Vec<&'static str>)> {
    vec![
        (
            "no filter at all",
            None,
            vec!["filter-none", "filter-other", "filter-user-based"],
        ),
        (
            "the user-based metric",
            Some(json!([user_based_metric()])),
            vec!["filter-user-based"],
        ),
        (
            "the other metric",
            Some(json!([other_metric()])),
            vec!["filter-other"],
        ),
        (
            "both metrics at once",
            Some(json!([user_based_metric(), other_metric()])),
            vec!["filter-other", "filter-user-based"],
        ),
        (
            "a metric no budget uses",
            Some(json!([USER_BASED_METRICS[1]])),
            vec![],
        ),
    ]
}

/// RULE 3: an account-wide listing that takes `Metrics` reports only what belongs to budgets
/// using one of the named metrics — asserted over all three listings that take the filter, so
/// one filter cannot select different budgets in different listings.
#[tokio::test]
async fn an_account_listing_filters_by_the_metrics_its_budgets_use() {
    let router = router();
    let account_id = caller_account();

    for (name, metric) in [
        ("filter-user-based", Some(user_based_metric())),
        ("filter-other", Some(other_metric())),
        ("filter-none", None),
    ] {
        create(&router, &account_id, name, &budget(name, "100", metric, None)).await;
        // One notification and one action on each, so every listing has something of every
        // budget to report.
        let (status, body) = call(
            &router,
            "CreateNotification",
            &json!({
                "AccountId": &account_id,
                "BudgetName": name,
                "Notification": {
                    "NotificationType": "ACTUAL",
                    "ComparisonOperator": "GREATER_THAN",
                    "Threshold": 80.0,
                },
                "Subscribers": [{"SubscriptionType": "EMAIL", "Address": "ops@example.com"}],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: expected CreateNotification({name}) to answer 200, got {status} {body}"
        );
        let _ = simple_create_body(&account_id, name);
        seed_action(&router, &account_id, name).await;
    }

    for (case, filter, expected) in metric_filters() {
        let mut request = json!({"AccountId": &account_id});
        if let Some(filter) = &filter {
            request["Metrics"] = filter.clone();
        }

        // The budgets themselves.
        let (status, body) = call(&router, "DescribeBudgets", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeBudgets to answer 200, got {status} {body}"
        );
        let listed: Vec<&str> = body["Budgets"]
            .as_array()
            .map(|budgets| {
                budgets
                    .iter()
                    .map(|budget| budget["BudgetName"].as_str().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected DescribeBudgets to report {expected:?}, got {body}"
        );

        // The notifications of those budgets.
        let (status, body) = call(&router, "DescribeBudgetNotificationsForAccount", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the notification listing to answer 200, got {status} {body}"
        );
        let listed: Vec<&str> = body["BudgetNotificationsForAccount"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| entry["BudgetName"].as_str().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the notification listing to report {expected:?}, got {body}"
        );

        // The actions of those budgets.
        let (status, body) = call(&router, "DescribeBudgetActionsForAccount", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the action listing to answer 200, got {status} {body}"
        );
        let listed: Vec<&str> = body["Actions"]
            .as_array()
            .map(|actions| {
                actions
                    .iter()
                    .map(|action| action["BudgetName"].as_str().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the action listing to report {expected:?}, got {body}"
        );
    }
}

/// RULE 4: "the dimension key must be the same value as the budget's `SpendAttributions`" —
/// asserted over every kind of principal the model lists, each paired with a dimension keyed
/// by it (served) and by the other kind, by a key no attribution names, and by nothing at all
/// (each refused).
#[tokio::test]
async fn a_budget_limit_dimension_is_keyed_by_the_kind_of_principal_it_attributes_spend_to() {
    let router = router();
    let account_id = caller_account();

    for attribution in SPEND_ATTRIBUTION_VALUES {
        let other = SPEND_ATTRIBUTION_VALUES
            .iter()
            .find(|kind| *kind != attribution)
            .expect("the model lists more than one kind of principal");
        let rows: Vec<(String, Option<&str>, Option<&str>, bool)> = vec![
            (
                format!("{attribution} attributed and keyed the same way"),
                Some(attribution),
                Some(attribution),
                true,
            ),
            (
                format!("{attribution} attributed and keyed by {other}"),
                Some(attribution),
                Some(other),
                false,
            ),
            (
                format!("{attribution} attributed and keyed by a dimension of its own"),
                Some(attribution),
                Some("LINKED_ACCOUNT"),
                false,
            ),
            (
                format!("a dimension keyed by {attribution} with nothing attributed"),
                None,
                Some(attribution),
                false,
            ),
            (
                format!("{attribution} attributed with no dimension at all"),
                Some(attribution),
                None,
                true,
            ),
        ];

        for (index, (case, attributed, key, served)) in rows.into_iter().enumerate() {
            let name = format!("dimension-{attribution}-{index}");
            let mut body = json!({
                "BudgetName": &name,
                "TimeUnit": "MONTHLY",
                "BudgetType": "COST",
                "BudgetLimit": {"Amount": "100", "Unit": "USD"},
                "Metrics": [user_based_metric()],
            });
            if let Some(attributed) = attributed {
                body["SpendAttributions"] = json!([attributed]);
            }
            if let Some(key) = key {
                body["BudgetLimitDimensions"] = json!([{"Type": "DIMENSION", "Key": key}]);
            }
            let (status, answered) = call(
                &router,
                "CreateBudget",
                &json!({"AccountId": &account_id, "Budget": body}),
            )
            .await;

            if served {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the budget to be created, got {status} {answered}"
                );
                continue;
            }
            assert_eq!(
                status, 400,
                "case {case:?}: expected a mismatched dimension key to be refused, got \
                 {status} {answered}"
            );
            assert!(
                is_error(&answered, "InvalidParameterException"),
                "case {case:?}: expected InvalidParameterException, got {answered}"
            );
            let (status, answered) = call(
                &router,
                "DescribeBudget",
                &json!({"AccountId": &account_id, "BudgetName": &name}),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the refused budget not to have been stored, got \
                 {status} {answered}"
            );
            assert!(
                is_error(&answered, "NotFoundException"),
                "case {case:?}: expected the refused budget to be absent, got {answered}"
            );
        }
    }
}
