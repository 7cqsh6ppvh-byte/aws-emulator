// SPDX-License-Identifier: CC0-1.0

//! The `Precedence` a group is created and updated with, over the wire, driven exactly as
//! an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **a member whose `@range` leaves a direction unbounded admits every
//! value in that direction, so a number past what the member's modelled integral type can
//! represent is served AT that type's limit rather than refused — while a bound the model
//! DOES declare still refuses the value that breaks it.** `PrecedenceType` is "a
//! non-negative integer value", an integer with `@range` min 0 and no maximum
//! (`smithy_query(query="shape",shape="PrecedenceType")`), so every value from 0 up is a
//! precedence a group can hold and the largest one it can CARRY is the largest the modelled
//! 32-bit integer holds; a negative precedence breaks the declared minimum and is refused.
//!
//! The rows span what the rule generalises over: the value (zero, one, the largest the type
//! holds, one past it, far past it, past every 64-bit integer, and a negative one), the
//! operation that submits it (the create and the update, which carry the same member), and
//! — as the control for the other half of the rule — a member the model bounds in BOTH
//! directions (`ListGroups.Limit`, `QueryLimitType` in `@range` 0..60), whose own maximum
//! keeps refusing a value past it.
//!
//! Every served row is read back through `GetGroup`, so each asserts the precedence a LATER
//! caller sees rather than the answer of the call that set it.
//!
//! The pools and groups are real: they come from `CreateUserPool`, `CreateGroup` and
//! `UpdateGroup`. Each assertion names its case and reports the value it saw.

use serde_json::{json, Value};

use super::log_delivery_configuration::{call, error_code, ok, pool, router};

/// The largest value the modelled 32-bit integer `PrecedenceType` can carry, which is the
/// precedence a request asking for more is served at.
const GREATEST_PRECEDENCE: i64 = i32::MAX as i64;

/// The error code a refused parameter of this service carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// One row: the precedence the request submits, and the precedence a later read reports —
/// `None` where the request is refused and the group keeps the precedence it had.
struct Row {
    case: &'static str,
    /// The `Precedence` the request carries, as JSON, so a row can submit a number no
    /// 32-bit integer holds.
    submitted: Value,
    /// The precedence a later `GetGroup` reports, or `None` for a refused row.
    served_at: Option<i64>,
}

/// The rows, written as the model's own bounds plus one past each: the declared minimum (0)
/// and one under it, and the type's own ceiling and values past it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the highest precedence, which is zero",
            submitted: json!(0),
            served_at: Some(0),
        },
        Row {
            case: "a precedence inside the type",
            submitted: json!(7),
            served_at: Some(7),
        },
        Row {
            case: "the largest precedence the type carries",
            submitted: json!(GREATEST_PRECEDENCE),
            served_at: Some(GREATEST_PRECEDENCE),
        },
        Row {
            case: "one past the largest precedence the type carries",
            submitted: json!(GREATEST_PRECEDENCE + 1),
            served_at: Some(GREATEST_PRECEDENCE),
        },
        Row {
            case: "far past the largest precedence the type carries",
            submitted: json!(GREATEST_PRECEDENCE * 1_000),
            served_at: Some(GREATEST_PRECEDENCE),
        },
        Row {
            case: "a precedence past every 64-bit integer",
            submitted: json!(u64::MAX),
            served_at: Some(GREATEST_PRECEDENCE),
        },
        Row {
            case: "a negative precedence, which the declared minimum refuses",
            submitted: json!(-1),
            served_at: None,
        },
    ]
}

/// The group `GetGroup` reports for `group_name`.
async fn stored(
    router: &smithy_server_runtime::MultiServiceRouter,
    user_pool_id: &str,
    group_name: &str,
) -> Value {
    ok(
        router,
        "GetGroup",
        &json!({ "UserPoolId": user_pool_id, "GroupName": group_name }),
    )
    .await["Group"]
        .clone()
}

#[tokio::test]
async fn a_created_groups_precedence_is_served_at_the_largest_the_type_carries() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose groups carry a precedence", None).await;

    for (at, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let group_name = format!("created-group-{at}");
        let (status, payload) = call(
            &router,
            "CreateGroup",
            &json!({
                "UserPoolId": user_pool_id,
                "GroupName": group_name,
                "Precedence": row.submitted,
            }),
        )
        .await;
        let Some(served_at) = row.served_at else {
            assert_eq!(
                (status, error_code(&payload)),
                (400, INVALID_PARAMETER),
                "case {case:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}"
            );
            let (status, payload) = call(
                &router,
                "GetGroup",
                &json!({ "UserPoolId": user_pool_id, "GroupName": group_name }),
            )
            .await;
            // Every refusal of the caller on this endpoint is a 400 whose class travels in
            // the body's `__type` (`src/service/error_wire.rs`).
            assert_eq!(
                (status, error_code(&payload)),
                (400, "ResourceNotFoundException"),
                "case {case:?}: a refused create stores no group, got {status} with {payload}"
            );
            continue;
        };
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to be served, got {status} with {payload}"
        );
        assert_eq!(
            payload["Group"]["Precedence"].as_i64(),
            Some(served_at),
            "case {case:?}: expected the create to answer precedence {served_at}, got {payload}"
        );
        // The answer is what a LATER read of the same group reports.
        let group = stored(&router, &user_pool_id, &group_name).await;
        assert_eq!(
            group["Precedence"].as_i64(),
            Some(served_at),
            "case {case:?}: expected the stored precedence {served_at}, got {group}"
        );
    }
}

#[tokio::test]
async fn an_updated_groups_precedence_is_served_at_the_largest_the_type_carries() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose group is re-precedenced", None).await;
    // One group, updated row by row, so each row's precedence replaces the one before it and
    // a refused row is seen to leave the stored value alone.
    let group_name = "updated-group";
    ok(
        &router,
        "CreateGroup",
        &json!({
            "UserPoolId": user_pool_id,
            "GroupName": group_name,
            "Precedence": 3,
        }),
    )
    .await;
    let mut held = 3_i64;

    for row in rows() {
        let case = row.case;
        let (status, payload) = call(
            &router,
            "UpdateGroup",
            &json!({
                "UserPoolId": user_pool_id,
                "GroupName": group_name,
                "Precedence": row.submitted,
            }),
        )
        .await;
        let expected = match row.served_at {
            Some(served_at) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the update to be served, got {status} with {payload}"
                );
                assert_eq!(
                    payload["Group"]["Precedence"].as_i64(),
                    Some(served_at),
                    "case {case:?}: expected the update to answer precedence {served_at}, got \
                     {payload}"
                );
                served_at
            }
            None => {
                assert_eq!(
                    (status, error_code(&payload)),
                    (400, INVALID_PARAMETER),
                    "case {case:?}: expected a 400 {INVALID_PARAMETER}, got {status} with \
                     {payload}"
                );
                // A refused update changes nothing, so the group keeps what it held.
                held
            }
        };
        let group = stored(&router, &user_pool_id, group_name).await;
        assert_eq!(
            group["Precedence"].as_i64(),
            Some(expected),
            "case {case:?}: expected the stored precedence {expected}, got {group}"
        );
        held = expected;
    }
}

#[tokio::test]
async fn a_member_the_model_bounds_keeps_refusing_a_value_past_its_maximum() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose groups are listed", None).await;
    ok(
        &router,
        "CreateGroup",
        &json!({ "UserPoolId": user_pool_id, "GroupName": "listed-group" }),
    )
    .await;

    // `ListGroups.Limit` is `QueryLimitType` in `@range` 0..60
    // (`smithy_query(query="operation",operation="ListGroups")`), so the model bounds it in
    // both directions: a page size past that maximum is refused rather than served at any
    // value the type could carry.
    for (case, limit) in [
        ("the declared maximum page size", json!(60)),
        ("one past the declared maximum", json!(61)),
        (
            "a page size past every 32-bit integer",
            json!(i64::from(i32::MAX) + 1),
        ),
        ("a page size past every 64-bit integer", json!(u64::MAX)),
    ] {
        let served = limit.as_i64() == Some(60);
        let (status, payload) = call(
            &router,
            "ListGroups",
            &json!({ "UserPoolId": user_pool_id, "Limit": limit }),
        )
        .await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the listing to be served, got {status} with {payload}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected the page size to be refused, got {status} with {payload}"
        );
    }
}
