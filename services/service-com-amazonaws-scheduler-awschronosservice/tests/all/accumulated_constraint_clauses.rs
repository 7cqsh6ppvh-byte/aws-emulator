// SPDX-License-Identifier: CC0-1.0

//! One member, EVERY constraint it declares: the `ValidationException` a request is refused
//! with carries one clause per violation, counted, whichever layer of the
//! request-validation pass applied the constraint.
//!
//! The rule this suite spans: a member is held to every requirement the model states for it
//! on ONE pass of the request, so a value breaking several of them is refused with a clause
//! per violation inside the `<N> validation error(s) detected: ` envelope, and the clauses
//! about one member read in the order this service's refusals of THAT position are recorded
//! in — the BOUND requirement (`@length`) before the `@pattern` requirement everywhere but
//! the positions recorded the other way round, of which `CreateSchedule`'s own `clientToken`
//! is one (the orders themselves are spanned in `tests/all/recorded_clause_order.rs`). The
//! accumulation holds for a member whose expression the request boundary applies itself and
//! for one whose expression it declares and cannot compile alike:
//! `EventBridgeParameters$Source` and
//! `EventBridgePutEventsV2Parameters$Source` declare `@length 1..256` beside a `@pattern`
//! written with look-around, which the engine that boundary compiles an expression with
//! cannot express (`smithy_query(query="shape",
//! shape="com.amazonaws.scheduler#EventBridgeParameters")`).
//!
//! Every row below is a REFUSAL, and none of them needs a schedule to exist: a constraint
//! of the request is answered before the request is resolved against anything this service
//! holds, so `CreateSchedule` and `UpdateSchedule` are driven the same way.

use crate::wire_harness::{
    call, clause, envelope, error_code, error_message, pattern_requirement, scheduler_router,
};

/// The event bus a templated EventBridge target names, and the role it is invoked with.
const BUS: &str = "arn:aws:events:eu-west-2:000000000000:event-bus/orders";
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// The path a clause names the source of `Target$EventBridgeParameters` at: the walk spells
/// a path as the dotted lowerCamel member names from the root of the request.
const SOURCE_PATH: &str = "target.eventBridgeParameters.source";

/// The same member of the OTHER parameter block that declares it,
/// `Target$EventBridgePutEventsV2Parameters`.
const V2_SOURCE_PATH: &str = "target.eventBridgePutEventsV2Parameters.source";

/// The expression this service PUBLISHES for that member: the modelled `@pattern` without
/// the whole-value anchors the model writes it with, which is how this service quotes a
/// pattern. Source: `smithy_query(query="shape",
/// shape="com.amazonaws.scheduler#EventBridgeParameters")`.
const PUBLISHED_SOURCE_PATTERN: &str =
    r"(?=[/\.\-_A-Za-z0-9]+)((?!aws\.).*)|(\$(\.[\w_-]+(\[(\d+|\*)\])*)*)";

// The clause a constraint broken by the value `value` of the member `path` states, the
// envelope AWS states several of them in, and the requirement sentence a `@pattern` states,
// are the harness's (`crate::wire_harness`): one wording, shared by every suite that
// compares a `ValidationException` message.

/// A write body naming a templated EventBridge target, with `parameters` as the member
/// carrying the source and `source` as the value of that member.
fn write_body(parameters: &str, source: &str, client_token: Option<&str>) -> serde_json::Value {
    let mut target = serde_json::json!({ "Arn": BUS, "RoleArn": ROLE });
    target
        .as_object_mut()
        .expect("the target under construction")
        .insert(
            parameters.to_string(),
            serde_json::json!({ "DetailType": "Nightly Roll-Up", "Source": source }),
        );
    let mut body = serde_json::json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "Target": target
    });
    if let Some(token) = client_token {
        body.as_object_mut()
            .expect("the write body under construction")
            .insert("ClientToken".to_string(), serde_json::json!(token));
    }
    body
}

/// The `Message` the refusal of `body` on `uri` carries, asserting the status and code every
/// row of this suite shares.
async fn refusal_message(case: &str, method: &str, uri: &str, body: serde_json::Value) -> String {
    let router = scheduler_router();
    let (status, answer) = call(&router, method, uri, Some(body)).await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {answer}"
    );
    error_message(&answer)
}

#[tokio::test]
async fn every_constraint_one_member_breaks_is_counted_and_stated_bound_before_expression() {
    // The two writes that carry a `Target`, each with the member and the URI it addresses a
    // schedule by (`smithy_query(query="operation", operation="CreateSchedule")`).
    let writes: [(&str, &str, &str); 2] = [
        ("CreateSchedule", "POST", "/schedules/accumulated"),
        ("UpdateSchedule", "PUT", "/schedules/accumulated"),
    ];
    // The two parameter blocks that declare the member, each with the path a clause names
    // its source at.
    let blocks: [(&str, &str); 2] = [
        ("EventBridgeParameters", SOURCE_PATH),
        ("EventBridgePutEventsV2Parameters", V2_SOURCE_PATH),
    ];
    // A value past the member's `@length` maximum of 256 that the expression ALSO refuses:
    // it opens outside the character class the look-ahead requires.
    let over_long_outside = format!(" {}", "a".repeat(256));
    // The same length, inside the expression: one requirement broken, not two.
    let over_long_inside = "a".repeat(257);
    // (case, the source submitted, the requirements it breaks, in the order stated)
    let values: [(&str, &str, Vec<String>); 4] = [
        (
            "an empty source, which is under the minimum and matches no character run",
            "",
            vec![
                "Member must have length greater than or equal to 1".to_string(),
                pattern_requirement(PUBLISHED_SOURCE_PATTERN),
            ],
        ),
        (
            "a 257-character source of characters the expression opens outside",
            over_long_outside.as_str(),
            vec![
                "Member must have length less than or equal to 256".to_string(),
                pattern_requirement(PUBLISHED_SOURCE_PATTERN),
            ],
        ),
        (
            "the reserved namespace, which the expression alone refuses",
            "aws.scheduler",
            vec![pattern_requirement(PUBLISHED_SOURCE_PATTERN)],
        ),
        (
            "a 257-character source the expression admits",
            over_long_inside.as_str(),
            vec!["Member must have length less than or equal to 256".to_string()],
        ),
    ];

    for (operation, method, uri) in writes {
        for (block, path) in blocks {
            for (value_case, source, requirements) in &values {
                let case = format!("{operation} stating {value_case} in {block}");
                let message =
                    refusal_message(&case, method, uri, write_body(block, source, None)).await;
                let expected = envelope(
                    &requirements
                        .iter()
                        .map(|requirement| clause(source, path, requirement))
                        .collect::<Vec<String>>(),
                );
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_clauses_of_several_members_follow_the_order_the_input_declares_them() {
    // `ClientToken`: @length 1..64, @pattern `^[a-zA-Z0-9-_]+$` — a member whose BOTH
    // requirements the request boundary applies itself, so one request carries the clauses
    // of a member the boundary answers for and of one whose expression it cannot compile.
    // `CreateScheduleInput` declares `Target` before `ClientToken`
    // (`smithy_query(query="operation", operation="CreateSchedule")`), which is the order
    // the members read in; within each member the clauses read in this service's recorded
    // order, which for `CreateSchedule`'s `clientToken` puts its expression clause first.
    const TOKEN_PATTERN: &str = "[a-zA-Z0-9-_]+";
    let case = "an empty source and an empty client token";
    let message = refusal_message(
        case,
        "POST",
        "/schedules/accumulated-members",
        write_body("EventBridgeParameters", "", Some("")),
    )
    .await;
    let expected = envelope(&[
        clause(
            "",
            SOURCE_PATH,
            "Member must have length greater than or equal to 1",
        ),
        clause(
            "",
            SOURCE_PATH,
            &pattern_requirement(PUBLISHED_SOURCE_PATTERN),
        ),
        clause("", "clientToken", &pattern_requirement(TOKEN_PATTERN)),
        clause(
            "",
            "clientToken",
            "Member must have length greater than or equal to 1",
        ),
    ]);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_source_the_expression_admits_states_no_clause_about_itself() {
    // The other direction of the same rule: the expression is applied over the request, so
    // a source it ADMITS adds no clause — the refusal states the other member's clauses and
    // nothing about the source. The rows walk both branches of the expression and both
    // blocks that declare the member.
    const TOKEN_PATTERN: &str = "[a-zA-Z0-9-_]+";
    let rows: [(&str, &str, &str); 4] = [
        ("a custom namespace", "EventBridgeParameters", "orders.nightly"),
        (
            "the reserved letters without the dot, which the look-ahead does not exclude",
            "EventBridgeParameters",
            "aws",
        ),
        (
            "a reference path, which the other branch admits",
            "EventBridgeParameters",
            "$.detail.source[0]",
        ),
        (
            "a custom namespace in the v2 PutEvents block",
            "EventBridgePutEventsV2Parameters",
            "returns.intake",
        ),
    ];
    let expected = envelope(&[
        clause("", "clientToken", &pattern_requirement(TOKEN_PATTERN)),
        clause(
            "",
            "clientToken",
            "Member must have length greater than or equal to 1",
        ),
    ]);

    for (case, block, source) in rows {
        let message = refusal_message(
            case,
            "POST",
            "/schedules/admitted-source",
            write_body(block, source, Some("")),
        )
        .await;
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}
