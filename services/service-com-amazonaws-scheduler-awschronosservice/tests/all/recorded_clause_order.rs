// SPDX-License-Identifier: CC0-1.0

//! The ORDER two clauses about ONE member are stated in, per POSITION — the operation and
//! the member path a clause names — rather than per constraint class.
//!
//! The rule this suite spans: when one value breaks both the `@length` bound and the
//! `@pattern` of the member carrying it, the refusal states both violations in one counted
//! `ValidationException` envelope, and the sequence of those two clauses is this service's
//! own recorded one for that position: the BOUND clause before the EXPRESSION clause
//! everywhere but at `CreateSchedule`'s `clientToken`, whose refusals state its expression
//! clause first — the same `ClientToken` shape, with the same two constraints, bound to the
//! same member name of `CreateScheduleGroup` and `DeleteSchedule`, is stated bound-first, and
//! so is `CreateSchedule`'s own `target.eventBridgeParameters.source`. A member whose value
//! breaks ONE requirement states one clause whatever its position, and the MEMBERS of one
//! message keep the order the operation's input shape declares them around each member's own
//! pair.
//!
//! Every row is a REFUSAL answered before the request is resolved against anything this
//! service holds, so no row needs a schedule or a group to exist. The constraints each row
//! names are read off `smithy_query(query="operation",
//! operation="CreateSchedule,UpdateSchedule,CreateScheduleGroup,DeleteSchedule")`:
//! `ClientToken` is `@length 1..64` with `@pattern ^[a-zA-Z0-9-_]+$`, `ScheduleGroupName`
//! `@length 1..64` with `@pattern ^[0-9a-zA-Z-_.]+$`, and `EventBridgeParameters$Source`
//! `@length 1..256` with an expression written with look-around.

use crate::wire_harness::{
    call, clause, envelope, error_code, error_message, pattern_requirement, scheduler_router,
};

/// The queue a schedule's target names, and the role it is invoked with.
const QUEUE: &str = "arn:aws:sqs:eu-west-2:000000000000:nightly";
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// `ClientToken`'s expression as this service publishes it: the modelled `@pattern` without
/// the whole-value anchors the model writes it with.
const TOKEN_PATTERN: &str = "[a-zA-Z0-9-_]+";

/// The same for `ScheduleGroupName`.
const NAME_PATTERN: &str = "[0-9a-zA-Z-_.]+";

/// The expression `EventBridgeParameters$Source` declares, as this service publishes it.
const SOURCE_PATTERN: &str =
    r"(?=[/\.\-_A-Za-z0-9]+)((?!aws\.).*)|(\$(\.[\w_-]+(\[(\d+|\*)\])*)*)";

/// The path a clause names the source of `Target$EventBridgeParameters` at.
const SOURCE_PATH: &str = "target.eventBridgeParameters.source";

/// The inclusive `@length` maximum `ClientToken` and `ScheduleGroupName` both declare.
const MAX_LENGTH: usize = 64;

/// A character outside both expressions, and unreserved in a URI so it survives a query
/// parameter unencoded.
const OUTSIDE: char = '~';

/// The requirement sentence a `@length` minimum states.
fn min_length(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The requirement sentence a `@length` maximum states.
fn max_length(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// A write body naming a valid queue target, with `client_token` as its `ClientToken`.
fn write_body(client_token: &str) -> serde_json::Value {
    serde_json::json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "ClientToken": client_token,
        "Target": { "Arn": QUEUE, "RoleArn": ROLE }
    })
}

/// The `Message` the refusal of `body` on `uri` carries, asserting the status and the error
/// code every row of this suite shares.
async fn refusal_message(
    case: &str,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> String {
    let router = scheduler_router();
    let (status, answer) = call(&router, method, uri, body).await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {answer}"
    );
    error_message(&answer)
}

/// One refused request: the case, the method and the URI, the body, the member path a clause
/// names, the value submitted, and the requirements that value breaks in the order stated.
type Row = (
    String,
    &'static str,
    String,
    Option<serde_json::Value>,
    &'static str,
    String,
    Vec<String>,
);

#[tokio::test]
async fn the_two_clauses_about_one_member_follow_that_positions_recorded_order() {
    let over_long_outside = format!("{}{OUTSIDE}", "a".repeat(MAX_LENGTH));
    let over_long_admitted = "a".repeat(MAX_LENGTH + 1);
    let inside_but_outside_the_expression = OUTSIDE.to_string();
    let rows: Vec<Row> = vec![
        (
            "CreateSchedule with an empty client token".to_string(),
            "POST",
            "/schedules/clause-order".to_string(),
            Some(write_body("")),
            "clientToken",
            String::new(),
            vec![pattern_requirement(TOKEN_PATTERN), min_length(1)],
        ),
        (
            "CreateSchedule with a client token past the maximum and outside the expression"
                .to_string(),
            "POST",
            "/schedules/clause-order".to_string(),
            Some(write_body(&over_long_outside)),
            "clientToken",
            over_long_outside.clone(),
            vec![pattern_requirement(TOKEN_PATTERN), max_length(MAX_LENGTH)],
        ),
        (
            "CreateSchedule with a client token past the maximum the expression admits"
                .to_string(),
            "POST",
            "/schedules/clause-order".to_string(),
            Some(write_body(&over_long_admitted)),
            "clientToken",
            over_long_admitted.clone(),
            vec![max_length(MAX_LENGTH)],
        ),
        (
            "CreateSchedule with a client token inside the bounds and outside the expression"
                .to_string(),
            "POST",
            "/schedules/clause-order".to_string(),
            Some(write_body(&inside_but_outside_the_expression)),
            "clientToken",
            inside_but_outside_the_expression.clone(),
            vec![pattern_requirement(TOKEN_PATTERN)],
        ),
        (
            // The same shape and the same member name on another operation: the collected
            // order, which is the bound first.
            "CreateScheduleGroup with an empty client token".to_string(),
            "POST",
            "/schedule-groups/clause-order".to_string(),
            Some(serde_json::json!({ "ClientToken": "" })),
            "clientToken",
            String::new(),
            vec![min_length(1), pattern_requirement(TOKEN_PATTERN)],
        ),
        (
            "DeleteSchedule with an empty client token query parameter".to_string(),
            "DELETE",
            "/schedules/clause-order?clientToken=".to_string(),
            None,
            "clientToken",
            String::new(),
            vec![min_length(1), pattern_requirement(TOKEN_PATTERN)],
        ),
        (
            "DeleteSchedule with an empty group name query parameter".to_string(),
            "DELETE",
            "/schedules/clause-order?groupName=".to_string(),
            None,
            "groupName",
            String::new(),
            vec![min_length(1), pattern_requirement(NAME_PATTERN)],
        ),
        (
            // Another member of the operation that inverts one of its own: the position is
            // the key, not the operation.
            "CreateSchedule with an empty templated event source".to_string(),
            "POST",
            "/schedules/clause-order".to_string(),
            Some(serde_json::json!({
                "ScheduleExpression": "rate(1 day)",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "Target": {
                    "Arn": "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                    "RoleArn": ROLE,
                    "EventBridgeParameters": { "DetailType": "Roll-Up", "Source": "" }
                }
            })),
            SOURCE_PATH,
            String::new(),
            vec![min_length(1), pattern_requirement(SOURCE_PATTERN)],
        ),
        (
            // A position with no recorded inversion of its own keeps the collected order.
            "UpdateSchedule with an empty client token".to_string(),
            "PUT",
            "/schedules/clause-order".to_string(),
            Some(write_body("")),
            "clientToken",
            String::new(),
            vec![min_length(1), pattern_requirement(TOKEN_PATTERN)],
        ),
    ];

    for (case, method, uri, body, path, value, requirements) in rows {
        let message = refusal_message(&case, method, &uri, body).await;
        let expected = envelope(
            &requirements
                .iter()
                .map(|requirement| clause(&value, path, requirement))
                .collect::<Vec<String>>(),
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn each_members_own_order_sits_inside_the_declared_member_order() {
    // `CreateScheduleInput` declares `Target` before `ClientToken`, so a request breaking
    // both constraints of a member inside the target and both of the client token states
    // four clauses: the members in that declared order, the source's bound clause first and
    // the client token's expression clause first.
    let case = "CreateSchedule with an empty templated event source and an empty client token";
    let message = refusal_message(
        case,
        "POST",
        "/schedules/clause-order",
        Some(serde_json::json!({
            "ScheduleExpression": "rate(1 day)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "ClientToken": "",
            "Target": {
                "Arn": "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                "RoleArn": ROLE,
                "EventBridgeParameters": { "DetailType": "Roll-Up", "Source": "" }
            }
        })),
    )
    .await;
    let expected = envelope(&[
        clause("", SOURCE_PATH, &min_length(1)),
        clause("", SOURCE_PATH, &pattern_requirement(SOURCE_PATTERN)),
        clause("", "clientToken", &pattern_requirement(TOKEN_PATTERN)),
        clause("", "clientToken", &min_length(1)),
    ]);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}
