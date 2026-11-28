// SPDX-License-Identifier: CC0-1.0

//! The page-size bound each operation declares, driven end-to-end over the
//! wire (`awsJson1_0`) through the same multi-service router the emulator
//! boots.
//!
//! The rule under test: a member is bounded by the `@range` the MEMBER
//! declares, which overrides the range of the shape it targets — so every
//! paginated operation enforces its own `maxResults` bound, and two operations
//! sharing the `MaxResults` shape can have different ones
//! (`smithy_query(query="operation", operation="ListRecommendations,ListEnrollmentStatuses,ListRecommendationSummaries,ListEfficiencyMetrics")`
//! gives `maxResults` `range` 0..1000 for three of them and 0..100 for
//! `ListEnrollmentStatuses`; `smithy_query(query="shape", shape="MaxResults")`
//! gives the shape's own 0..100).
//!
//! Asserted over a table holding, for every paginated operation of this
//! service, each published bound (accepted) and one value past each (refused
//! with HTTP 400 `ValidationException`, whose `fields` entry states the bound
//! that operation declares).
//!
//! The page the smallest published bound asks for is part of the same table: a
//! `maxResults` of zero is a page of no rows, and a read answers a continuation
//! token for every page that leaves rows after it, so that page hands out the
//! token resuming at the rows it stopped before and only a page reaching the end
//! of the list carries none.

use serde_json::{json, Value};

use crate::cost_optimization_hub::{
    call, compute_optimizer_opted_in_router, enrolled_router, error_code, fields, monthly_period,
    ok, router, FIELD_VALIDATION_FAILED, FIELD_VALIDATION_SUMMARY,
};

/// One paginated operation: its name, the rest of a well-formed request for it,
/// the bounds its own `maxResults` member declares, and the status a request
/// inside those bounds gets.
struct Paginated {
    operation: &'static str,
    request: Value,
    min: i64,
    max: i64,
    served: u16,
    /// The output member the read carries its rows in, as the model paginates
    /// it (`smithy_query(query="operation", operation="…")`:
    /// `paginated.items`).
    items: &'static str,
}

fn paginated_operations() -> Vec<Paginated> {
    // The period the time-series read is asked over comes from the clock: that
    // operation reports over a window ending at the present interval.
    let (start, end) = monthly_period(1, 1);
    vec![
        Paginated {
            operation: "ListRecommendations",
            request: json!({"includeAllRecommendations": true}),
            min: 0,
            max: 1000,
            served: 200,
            items: "items",
        },
        Paginated {
            operation: "ListEnrollmentStatuses",
            request: json!({"includeOrganizationInfo": false}),
            min: 0,
            max: 100,
            served: 200,
            items: "items",
        },
        Paginated {
            operation: "ListRecommendationSummaries",
            request: json!({"groupBy": "ActionType", "metrics": ["SavingsPercentage"]}),
            min: 0,
            max: 1000,
            served: 200,
            items: "items",
        },
        Paginated {
            operation: "ListEfficiencyMetrics",
            request: json!({
                "granularity": "Monthly",
                "timePeriod": {"start": start, "end": end},
            }),
            min: 0,
            max: 1000,
            served: 200,
            items: "efficiencyMetricsByGroup",
        },
    ]
}

/// A `maxResults` at either published bound of the operation's own `@range` is
/// served — including the documented maximum, which is the page size a client
/// paging at the limit sends on every call.
///
/// The account is opted into AWS Compute Optimizer, the precondition the
/// efficiency-metrics read of the table states before it is served at all
/// (`efficiency_metrics_compute_optimizer_gate` owns that rule): this suite is
/// about the page-size bound, so the request must reach it.
#[tokio::test]
async fn each_operation_accepts_its_own_published_page_size() {
    let router = compute_optimizer_opted_in_router().await;

    for op in paginated_operations() {
        // Both bounds, and a value strictly inside the range.
        for max_results in [op.min, op.max, (op.min + op.max) / 2] {
            let mut request = op.request.clone();
            request["maxResults"] = json!(max_results);
            let case = format!("{} maxResults {max_results}", op.operation);
            let (status, payload) = call(&router, op.operation, &request).await;
            assert_eq!(
                status, op.served,
                "case {case:?}: expected HTTP {}, got {status} with {payload}",
                op.served
            );
            assert!(
                payload["fields"].is_null(),
                "case {case:?}: a page size inside the bound carries no field list, got {payload}"
            );
        }
    }
}

/// A `maxResults` past either published bound is refused with HTTP 400
/// `ValidationException`, whose single `fields` entry names the member and
/// states the bound THAT operation declares.
#[tokio::test]
async fn each_operation_refuses_a_page_size_past_its_own_bound() {
    let router = router();

    for op in paginated_operations() {
        // (the value sent, the clause the field entry must state)
        let cases: [(i64, String); 2] = [
            (
                op.max + 1,
                format!("Member must have value less than or equal to {}", op.max),
            ),
            (
                op.min - 1,
                format!("Member must have value greater than or equal to {}", op.min),
            ),
        ];
        for (max_results, clause) in &cases {
            let mut request = op.request.clone();
            request["maxResults"] = json!(max_results);
            let case = format!("{} maxResults {max_results}", op.operation);
            let (status, payload) = call(&router, op.operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with {payload}"
            );
            let code = error_code(&payload);
            assert_eq!(
                code, "ValidationException",
                "case {case:?}: expected a ValidationException, got {code:?} in {payload}"
            );
            assert_eq!(
                payload["message"].as_str(),
                Some(FIELD_VALIDATION_SUMMARY),
                "case {case:?}: expected the fixed summary, got {payload}"
            );
            assert_eq!(
                payload["reason"].as_str(),
                Some(FIELD_VALIDATION_FAILED),
                "case {case:?}: expected reason {FIELD_VALIDATION_FAILED}, got {payload}"
            );
            assert_eq!(
                fields(&payload),
                vec![("maxResults".to_string(), clause.clone())],
                "case {case:?}: expected one entry stating {clause:?}, got {payload}"
            );
        }
    }
}

/// The bound is the operation's own, so the two operations that share the
/// `MaxResults` shape disagree about one page size: the shape's maximum plus
/// one is served by the operation whose member allows it and refused by the
/// one whose member does not.
#[tokio::test]
async fn two_operations_sharing_one_shape_keep_their_own_bounds() {
    let router = router();
    // One past `MaxResults`' own maximum (100), and the largest page
    // `ListRecommendations` declares (1000).
    for max_results in [101, 1000] {
        let served = call(
            &router,
            "ListRecommendations",
            &json!({"includeAllRecommendations": true, "maxResults": max_results}),
        )
        .await;
        assert_eq!(
            served.0, 200,
            "case ListRecommendations maxResults {max_results}: expected HTTP 200, got {} with {}",
            served.0, served.1
        );

        let refused = call(
            &router,
            "ListEnrollmentStatuses",
            &json!({"includeOrganizationInfo": false, "maxResults": max_results}),
        )
        .await;
        assert_eq!(
            refused.0, 400,
            "case ListEnrollmentStatuses maxResults {max_results}: expected HTTP 400, got {} with {}",
            refused.0, refused.1
        );
    }
}

// ---------------------------------------------------------------------------
// The page the smallest published bound asks for
// ---------------------------------------------------------------------------

/// The rows one answer carries in the member the model paginates the operation
/// over, in the order it carries them.
fn rows(payload: &Value, member: &str) -> Vec<Value> {
    payload[member]
        .as_array()
        .unwrap_or_else(|| panic!("case rows: expected a list in {member:?} of {payload}"))
        .clone()
}

/// The request one case sends: the operation's base request with the page size
/// and the resume token, if any, the case is about.
fn request(base: &Value, max_results: Option<i64>, token: Option<&str>) -> Value {
    let mut request = base.clone();
    if let Some(max_results) = max_results {
        request["maxResults"] = json!(max_results);
    }
    if let Some(token) = token {
        request["nextToken"] = json!(token);
    }
    request
}

/// A page size of zero — the smallest value every one of these members publishes
/// — is a page of no rows, and a read hands out a continuation token for every
/// page that leaves rows after it, so that page carries the token resuming at
/// the rows it stopped before: the rows a caller asked none of stay reachable.
/// Only a list with no rows left answers without one.
///
/// Spanned over every paginated read of this service (the rows of each being a
/// different kind of thing: records, accounts, groups of records and groups of a
/// series) and over both sides of the rule — a caller whose lists have rows, and
/// one whose lists are empty, which is the account that has not enrolled.
#[tokio::test]
async fn a_page_of_no_rows_carries_the_token_that_resumes_at_the_rows_left() {
    for (account, router) in [
        ("an enrolled account", enrolled_router().await),
        (
            "an account that has not enrolled",
            compute_optimizer_opted_in_router().await,
        ),
    ] {
        for op in paginated_operations() {
            let case = format!("{} for {account} with maxResults 0", op.operation);
            let whole = rows(&ok(&router, op.operation, &op.request).await, op.items);

            let page = ok(&router, op.operation, &request(&op.request, Some(0), None)).await;
            assert_eq!(
                rows(&page, op.items),
                Vec::<Value>::new(),
                "case {case:?}: expected a page of no rows, got {page}"
            );
            let token = page["nextToken"].as_str().map(str::to_string);
            assert_eq!(
                token.is_some(),
                !whole.is_empty(),
                "case {case:?}: a page carries a token exactly when rows remain after it, \
                 and {} rows remain, got {page}",
                whole.len()
            );

            let Some(token) = token else { continue };

            // The token resumes at the rows the zero-size page stopped before:
            // every row of the list, none of them having been served yet.
            let resumed = ok(
                &router,
                op.operation,
                &request(&op.request, None, Some(&token)),
            )
            .await;
            assert_eq!(
                rows(&resumed, op.items),
                whole,
                "case {case:?}: expected the token to resume at every row {whole:?}, \
                 got {resumed}"
            );

            // And it is a token like any other: presented with a page size of
            // zero again it is served, not refused, and still resumable.
            let again = ok(
                &router,
                op.operation,
                &request(&op.request, Some(0), Some(&token)),
            )
            .await;
            assert_eq!(
                rows(&again, op.items),
                Vec::<Value>::new(),
                "case {case:?}: expected a page of no rows, got {again}"
            );
            assert!(
                again["nextToken"].is_string(),
                "case {case:?}: expected the rows left to stay reachable, got {again}"
            );
        }
    }
}

/// The same rule at every other offset of a walk: a page of no rows taken after
/// an earlier page carries the token that resumes at the rows that earlier page
/// left, so a page size of zero never strands the rest of a list wherever in the
/// list it is asked for.
#[tokio::test]
async fn a_page_of_no_rows_partway_through_a_walk_keeps_the_rows_after_it_reachable() {
    let router = enrolled_router().await;

    for op in paginated_operations() {
        let case = format!("{} resumed with maxResults 0", op.operation);
        let whole = rows(&ok(&router, op.operation, &op.request).await, op.items);

        // The first page of one row, whose token names the second: the offset a
        // zero-size page is taken at here.
        let first = ok(&router, op.operation, &request(&op.request, Some(1), None)).await;
        let Some(token) = first["nextToken"].as_str().map(str::to_string) else {
            // A list of one row is wholly served by that page, so it has no
            // later offset to take a zero-size page at.
            assert_eq!(
                whole.len(),
                1,
                "case {case:?}: a page of one row carries no token only when it served the \
                 whole list, got {whole:?}"
            );
            continue;
        };

        let empty = ok(
            &router,
            op.operation,
            &request(&op.request, Some(0), Some(&token)),
        )
        .await;
        assert_eq!(
            rows(&empty, op.items),
            Vec::<Value>::new(),
            "case {case:?}: expected a page of no rows, got {empty}"
        );
        let resume = empty["nextToken"].as_str().map(str::to_string);
        let resume = resume.unwrap_or_else(|| {
            panic!("case {case:?}: expected the rows after the first to stay reachable, got {empty}")
        });

        let resumed = ok(
            &router,
            op.operation,
            &request(&op.request, None, Some(&resume)),
        )
        .await;
        assert_eq!(
            rows(&resumed, op.items),
            whole[1..].to_vec(),
            "case {case:?}: expected the rows from the second on ({:?}), got {resumed}",
            &whole[1..]
        );
    }
}
