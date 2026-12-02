// SPDX-License-Identifier: CC0-1.0

//! The account's own count of the requests this endpoint REFUSES, as CloudWatch carries it.
//!
//! The rule under test: every request this endpoint refuses for a fault in the request itself
//! — one it answers with HTTP 400, whichever layer decided it and whichever operation was
//! named — counts one into the `AWS/DynamoDB` `UserErrors` metric, which is the account's and
//! the Region's own series and therefore carries no dimensions at all. So the `Sum` over a
//! window is the number of requests refused in it, which is the standard signal a client's
//! error rate is alarmed on. A request SERVED counts nothing, and the two refusals DynamoDB
//! counts in a series of their own — a throughput ceiling's, counted in `ThrottledRequests`,
//! and a condition that was not met, counted in `ConditionalCheckFailedRequests` — are counted
//! there instead of here.
//!
//! The catalog spans what the rule generalises over: which error class the refusal is, which
//! operation was named (control plane and data plane), and which layer of the served path
//! refused it — the reading of the body, the validating walk, and an operation's own answer
//! about the resource it was asked for. A request refused AHEAD of that path, by the seam
//! that answers a target this endpoint binds nothing for, is answered before its caller has
//! been verified at all: that seam touches no state, so it counts nothing, and this suite
//! pins that too.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::emulator::{
    call, describe_when_active, dispatch_as, emulator_with_cloudwatch, error_code, ok,
    ok_cloudwatch, REGION,
};

/// The namespace Amazon DynamoDB publishes its own metrics under.
const NAMESPACE: &str = "AWS/DynamoDB";

/// The metric that counts the requests this endpoint refused for the caller's own fault.
const USER_ERRORS: &str = "UserErrors";

/// The metric a write whose condition was not met is counted in instead.
const CONDITIONAL_CHECK_FAILED: &str = "ConditionalCheckFailedRequests";

/// The dimension that names the table a table-wide series belongs to.
const TABLE_NAME: &str = "TableName";

/// The table every row that needs one addresses.
const TABLE: &str = "ue-table";

/// How close two counts must be to be the same count: both sides are whole tallies.
const TOLERANCE: f64 = 1e-9;

/// One row: a request this endpoint must refuse, and the class it must refuse it as.
struct Row {
    case: &'static str,
    /// The `X-Amz-Target` operation name, which a row may deliberately make one this
    /// endpoint binds nothing for.
    operation: &'static str,
    body: Value,
    /// The error class the refusal must name, as a client reads it off the wire.
    code: &'static str,
}

/// The catalog of refusals, each answered with HTTP 400 by a different layer or class.
fn refusals() -> Vec<Row> {
    vec![
        Row {
            case: "a read of a table this Region does not hold",
            operation: "DescribeTable",
            body: json!({"TableName": "ue-absent"}),
            code: "ResourceNotFoundException",
        },
        Row {
            case: "an item read of a table this Region does not hold",
            operation: "GetItem",
            body: json!({"TableName": "ue-absent", "Key": {"pk": {"S": "a"}}}),
            code: "ResourceNotFoundException",
        },
        Row {
            case: "a request leaving out a member its input requires",
            operation: "GetItem",
            body: json!({"TableName": TABLE}),
            code: "ValidationException",
        },
        Row {
            case: "a request whose page size is outside the range the member admits",
            operation: "Scan",
            body: json!({"TableName": TABLE, "Limit": 0}),
            code: "ValidationException",
        },
        Row {
            case: "a create naming a table name no shorter than the minimum",
            operation: "CreateTable",
            body: json!({
                "TableName": "x",
                "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
                "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
                "BillingMode": "PAY_PER_REQUEST",
            }),
            code: "ValidationException",
        },
    ]
}

#[tokio::test]
async fn every_refused_request_counts_one_into_the_account_user_errors_series() {
    let router = emulator_with_cloudwatch();
    create_table(&router).await;

    for row in refusals() {
        let case = row.case;
        let before = user_errors(&router).await;
        let (status, answered) = dispatch_as(
            &router,
            REGION,
            "dynamodb",
            &format!("DynamoDB_20120810.{}", row.operation),
            row.body.clone(),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected this endpoint to refuse the request with HTTP 400, got \
             {status} {answered:?}"
        );
        let code = error_code(&answered);
        assert_eq!(
            code, row.code,
            "case {case:?}: expected the refusal to name {:?}, got {code:?} in {answered:?}",
            row.code
        );
        let after = user_errors(&router).await;
        assert!(
            (after - before - 1.0).abs() < TOLERANCE,
            "case {case:?}: expected the {USER_ERRORS} Sum to rise by one over its {before}, \
             got {after}"
        );
    }
}

#[tokio::test]
async fn a_served_request_counts_nothing_into_the_refusal_series() {
    let router = emulator_with_cloudwatch();
    create_table(&router).await;

    for (case, operation, body) in [
        (
            "a write this endpoint served",
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": "a"}}}),
        ),
        (
            "a read this endpoint served",
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}}}),
        ),
        (
            "a read that matched nothing, which is still a served request",
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "nothing"}}}),
        ),
        (
            "a control-plane read this endpoint served",
            "DescribeTable",
            json!({"TableName": TABLE}),
        ),
    ] {
        let before = user_errors(&router).await;
        ok(&router, operation, body).await;
        let after = user_errors(&router).await;
        assert!(
            (after - before).abs() < TOLERANCE,
            "case {case:?}: expected the {USER_ERRORS} Sum to stay at {before}, got {after}"
        );
    }
}

/// A target this endpoint binds no operation for is refused ahead of the path that serves a
/// request, before the caller it speaks for has been verified — so that refusal is answered by
/// a render alone and counts nothing, rather than letting anybody who can reach the port drive
/// the account's own series.
#[tokio::test]
async fn a_refusal_answered_before_the_caller_is_verified_counts_nothing() {
    let router = emulator_with_cloudwatch();
    create_table(&router).await;

    let case = "a target this endpoint binds no operation for";
    let before = user_errors(&router).await;
    let (status, answered) = dispatch_as(
        &router,
        REGION,
        "dynamodb",
        "DynamoDB_20120810.DescribeNothing",
        json!({}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the front door to refuse the request with HTTP 400, got \
         {status} {answered:?}"
    );
    let code = error_code(&answered);
    assert_eq!(
        code, "UnknownOperationException",
        "case {case:?}: expected the refusal to name UnknownOperationException, got {code:?} \
         in {answered:?}"
    );
    let after = user_errors(&router).await;
    assert!(
        (after - before).abs() < TOLERANCE,
        "case {case:?}: expected the {USER_ERRORS} Sum to stay at {before}, got {after}"
    );
}

/// A write whose condition the stored item did not meet is a 400 too, and it is the one class
/// DynamoDB counts in `ConditionalCheckFailedRequests` instead — so the refusal series a
/// client reads for its own error rate does not count it twice.
#[tokio::test]
async fn a_refusal_counted_in_its_own_series_is_not_counted_as_a_user_error() {
    let router = emulator_with_cloudwatch();
    create_table(&router).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "held"}}}),
    )
    .await;

    let case = "a write whose condition the stored item did not meet";
    let before = user_errors(&router).await;
    let conditional_before = series_sum(
        &router,
        CONDITIONAL_CHECK_FAILED,
        json!([{"Name": TABLE_NAME, "Value": TABLE}]),
    )
    .await;
    let (status, answered) = call(
        &router,
        "PutItem",
        json!({
            "TableName": TABLE,
            "Item": {"pk": {"S": "held"}},
            "ConditionExpression": "attribute_not_exists(pk)",
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the conditional write to be refused with HTTP 400, got \
         {status} {answered:?}"
    );
    let code = error_code(&answered);
    assert_eq!(
        code, "ConditionalCheckFailedException",
        "case {case:?}: expected the refusal to name ConditionalCheckFailedException, got \
         {code:?} in {answered:?}"
    );

    let after = user_errors(&router).await;
    assert!(
        (after - before).abs() < TOLERANCE,
        "case {case:?}: expected the {USER_ERRORS} Sum to stay at {before}, got {after}"
    );
    let conditional_after = series_sum(
        &router,
        CONDITIONAL_CHECK_FAILED,
        json!([{"Name": TABLE_NAME, "Value": TABLE}]),
    )
    .await;
    assert!(
        (conditional_after - conditional_before - 1.0).abs() < TOLERANCE,
        "case {case:?}: expected the {CONDITIONAL_CHECK_FAILED} Sum of {TABLE:?} to rise by one \
         over its {conditional_before}, got {conditional_after}"
    );
}

/// Create the one table the rows address, and wait for it to be served.
async fn create_table(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(router, "the table the refusals address", TABLE).await;
}

/// The `Sum` the account's refusal series holds: the series carries NO dimensions, so it is
/// read with none.
async fn user_errors(router: &MultiServiceRouter) -> f64 {
    series_sum(router, USER_ERRORS, json!([])).await
}

/// The `Sum` CloudWatch reports for one `AWS/DynamoDB` series, over a window wide enough for
/// everything this suite published.
async fn series_sum(router: &MultiServiceRouter, metric: &str, dimensions: Value) -> f64 {
    /// How far either side of now the window reaches: generous, so nothing a suite published
    /// falls outside it whatever the host's clock was doing.
    const WINDOW_SECS: f64 = 3600.0;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64();
    let answered = ok_cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": now - WINDOW_SECS,
            "EndTime": now + WINDOW_SECS,
            "Period": 60,
            "Statistics": ["Sum"],
        }),
    )
    .await;
    answered["Datapoints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|point| point["Sum"].as_f64())
        .sum()
}
