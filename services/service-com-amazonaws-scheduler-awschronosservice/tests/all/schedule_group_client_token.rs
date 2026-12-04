// SPDX-License-Identifier: CC0-1.0

//! The client token a schedule-GROUP write has to CARRY.
//!
//! `CreateScheduleGroup$ClientToken` and `DeleteScheduleGroup$ClientToken` are
//! `@idempotencyToken` members targeting `ClientToken` (`@length 1..64`, `@pattern
//! ^[a-zA-Z0-9-_]+$`), one bound to the body and one to the `clientToken` query parameter,
//! and both OPTIONAL in the model (`smithy_query(query="operation",
//! operation="CreateScheduleGroup,DeleteScheduleGroup")`) — so the request boundary admits a
//! request that names no token at all. EventBridge Scheduler does not: a schedule-group write
//! that reaches it carrying none is refused with HTTP 400 `ValidationException`, the modelled
//! error type on the wire, and the fixed message `ClientToken cannot be empty.`, and the group
//! it addressed is neither created nor deleted.
//!
//! The rule is about the token being THERE, so the rows below differ along the ways a request
//! can fail to carry one and along the tokens it can carry — never along the group being
//! addressed. Two neighbouring rules are driven here as well, because they bound this one:
//!
//! * a token the request DOES carry is held to the member's own modelled constraints, which
//!   the boundary applies ahead of every handler, so an EMPTY one is refused as the
//!   constraint violations it is rather than with the sentence above (the clauses themselves
//!   are `bound_before_pattern_clause_order`'s);
//! * the three operations that write a SCHEDULE carry the same member and require nothing:
//!   "If you do not specify a client token, EventBridge Scheduler uses a randomly generated
//!   token for the request to ensure idempotency"
//!   (`smithy_query(query="doc", shape="com.amazonaws.scheduler#CreateScheduleInput",
//!   member="ClientToken")`), so a schedule write carrying none is served.
//!
//! Requests go through the real restJson1 front door. A request whose case is the token it
//! does NOT carry is dispatched as written (`crate::wire_harness::request`), since the shared
//! harness otherwise completes a group write the way an SDK client does.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{
    call, error_code, error_message, group_arn, request, scheduler_router, REGION,
};

/// The whole sentence a schedule-group write carrying no client token is refused with.
/// Spelled out here rather than read from the crate, so the text is asserted against a
/// literal and not against itself.
const MISSING_TOKEN: &str = "ClientToken cannot be empty.";

/// The execution role and target every schedule write below names, which carry the modelled
/// patterns for their members, so nothing in those cases is refused for the target.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";
const TARGET: &str = "arn:aws:sqs:eu-west-2:000000000000:q";

/// Dispatch the request EXACTLY as written and answer `(status, the x-amzn-errortype header,
/// parsed body)`: the modelled error type travels in that header, which is what an SDK reads
/// the error shape from.
async fn dispatch_as_written(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, String, Value) {
    let response = router.dispatch(request(method, uri, REGION, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, error_type, parsed)
}

/// Assert one refusal: the status, the modelled code, the error type header and the whole
/// message.
fn assert_refused_for_the_missing_token(
    case: &str,
    status: u16,
    error_type: &str,
    body: &Value,
) {
    let message = error_message(body);
    assert_eq!(
        (status, error_code(body).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {body}"
    );
    assert!(
        error_type.contains("ValidationException"),
        "case {case:?}: expected the modelled error type on the wire, got {error_type:?}"
    );
    assert_eq!(
        message, MISSING_TOKEN,
        "case {case:?}: expected {MISSING_TOKEN:?}, got {message:?}"
    );
}

/// The ways a `CreateScheduleGroup` request can reach the service naming no token: no body at
/// all, a body naming no member, and a body naming the operation's other members only.
fn creates_naming_no_token() -> Vec<(&'static str, Option<Value>)> {
    vec![
        ("no body at all", None),
        ("a body naming no member", Some(json!({}))),
        (
            "a body naming only the tags to apply",
            Some(json!({ "Tags": [{ "Key": "owner", "Value": "platform" }] })),
        ),
        (
            "a body naming only an empty tag list",
            Some(json!({ "Tags": [] })),
        ),
    ]
}

#[tokio::test]
async fn a_group_create_naming_no_client_token_is_refused_and_mints_nothing() {
    let router = scheduler_router();

    for (index, (case, body)) in creates_naming_no_token().into_iter().enumerate() {
        let name = format!("no-token-create-{index}");
        let (status, error_type, answer) =
            dispatch_as_written(&router, "POST", &format!("/schedule-groups/{name}"), body).await;
        assert_refused_for_the_missing_token(case, status, &error_type, &answer);

        // The refused create minted nothing: the name answers as a group this account does
        // not hold.
        let (status, read) = call(&router, "GET", &format!("/schedule-groups/{name}"), None).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a refused create must mint nothing, got {status} {read}"
        );
        assert_eq!(
            error_message(&read),
            format!("Schedule group {name} does not exist."),
            "case {case:?}: expected the group reported missing by name, got {read}"
        );

        // And the name is still free: a create that DOES carry a token takes it.
        let (status, created) = call(
            &router,
            "POST",
            &format!("/schedule-groups/{name}"),
            Some(json!({ "ClientToken": format!("retry-{index}") })),
        )
        .await;
        assert_eq!(
            (status, created["ScheduleGroupArn"].as_str()),
            (200, Some(group_arn(REGION, &name).as_str())),
            "case {case:?}: the name must still be free after the refusal, got {status} \
             {created}"
        );
    }
}

#[tokio::test]
async fn a_group_delete_naming_no_client_token_is_refused_and_removes_nothing() {
    let router = scheduler_router();
    // (case, the group the delete addresses, whether this account holds it)
    let rows: [(&str, &str, bool); 2] = [
        ("a group this account holds", "no-token-delete", true),
        ("a name no group holds", "no-token-absent", false),
    ];

    for (case, name, held) in rows {
        if held {
            let (status, created) = call(
                &router,
                "POST",
                &format!("/schedule-groups/{name}"),
                Some(json!({ "ClientToken": "seed-token" })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the seeding create answered {status} {created}"
            );
        }

        let (status, error_type, answer) =
            dispatch_as_written(&router, "DELETE", &format!("/schedule-groups/{name}"), None).await;
        assert_refused_for_the_missing_token(case, status, &error_type, &answer);

        // The refused delete removed nothing: a group this account holds is still ACTIVE,
        // and one it never held is still missing.
        let (status, read) = call(&router, "GET", &format!("/schedule-groups/{name}"), None).await;
        let expected = if held {
            (200, Some("ACTIVE"))
        } else {
            (404, None)
        };
        assert_eq!(
            (status, read["State"].as_str()),
            expected,
            "case {case:?}: expected the group untouched by the refusal, got {status} {read}"
        );
    }

    // A delete that DOES carry a token takes the group out, so the refusal above was about
    // the token and nothing else.
    let (status, answer) = call(
        &router,
        "DELETE",
        "/schedule-groups/no-token-delete?clientToken=the-delete-token",
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a delete carrying a token\": expected 200, got {status} {answer}"
    );
}

#[tokio::test]
async fn every_token_the_member_admits_is_served_on_both_group_writes() {
    let router = scheduler_router();
    // The rows span `ClientToken`'s `@length` bounds (1 and 64) and the character classes
    // its `@pattern` `^[a-zA-Z0-9-_]+$` admits. Source: `smithy_query(query="shape",
    // shape="com.amazonaws.scheduler#ClientToken")`.
    let longest = "t".repeat(64);
    let rows: [(&str, &str); 5] = [
        ("a single character, the length minimum", "a"),
        ("the length maximum", longest.as_str()),
        ("a generated identifier", "8f7a1b2c-4d5e-6f70-8192-a3b4c5d6e7f8"),
        ("underscores and digits", "retry_token_19700101"),
        ("mixed case", "AbCdEf"),
    ];

    for (index, (case, token)) in rows.into_iter().enumerate() {
        let name = format!("token-class-{index}");
        let (status, created) = call(
            &router,
            "POST",
            &format!("/schedule-groups/{name}"),
            Some(json!({ "ClientToken": token })),
        )
        .await;
        assert_eq!(
            (status, created["ScheduleGroupArn"].as_str()),
            (200, Some(group_arn(REGION, &name).as_str())),
            "case {case:?}: CreateScheduleGroup answered {status} {created}"
        );

        let (status, read) = call(&router, "GET", &format!("/schedule-groups/{name}"), None).await;
        assert_eq!(
            (status, read["Name"].as_str()),
            (200, Some(name.as_str())),
            "case {case:?}: the created group must read back, got {status} {read}"
        );

        let (status, deleted) = call(
            &router,
            "DELETE",
            &format!("/schedule-groups/{name}?clientToken={token}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteScheduleGroup answered {status} {deleted}"
        );
    }
}

#[tokio::test]
async fn a_token_the_request_carries_is_judged_by_its_modelled_constraints() {
    let router = scheduler_router();
    // (case, method, URI, body) — an EMPTY token on each binding the member travels in.
    let rows: [(&str, &str, &str, Option<Value>); 2] = [
        (
            "an empty token in the create's body",
            "POST",
            "/schedule-groups/empty-token-create",
            Some(json!({ "ClientToken": "" })),
        ),
        (
            "an empty clientToken query parameter on the delete",
            "DELETE",
            "/schedule-groups/empty-token-delete?clientToken=",
            None,
        ),
    ];

    for (case, method, uri, body) in rows {
        let (status, error_type, answer) = dispatch_as_written(&router, method, uri, body).await;
        let message = error_message(&answer);
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} {answer}"
        );
        assert!(
            error_type.contains("ValidationException"),
            "case {case:?}: expected the modelled error type on the wire, got {error_type:?}"
        );
        // The value the request DID carry is stated, at the member that carried it: this is
        // the boundary's constraint refusal, not the missing-token sentence.
        assert!(
            message.contains("Value '' at 'clientToken'") && message != MISSING_TOKEN,
            "case {case:?}: expected the submitted value stated at its member, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_schedule_write_naming_no_client_token_is_served() {
    let router = scheduler_router();
    let name = "schedule-without-a-token";
    let body = json!({
        "ScheduleExpression": "rate(10 minutes)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "Target": { "Arn": TARGET, "RoleArn": ROLE }
    });
    // (case, method, URI, body) — every operation that writes a schedule, each naming no
    // token at all.
    let rows: [(&str, &str, String, Option<Value>); 3] = [
        (
            "CreateSchedule",
            "POST",
            format!("/schedules/{name}"),
            Some(body.clone()),
        ),
        (
            "UpdateSchedule",
            "PUT",
            format!("/schedules/{name}"),
            Some(body),
        ),
        (
            "DeleteSchedule",
            "DELETE",
            format!("/schedules/{name}"),
            None,
        ),
    ];

    for (case, method, uri, request_body) in rows {
        let (status, _error_type, answer) =
            dispatch_as_written(&router, method, &uri, request_body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a schedule write names its own token or the service generates \
             one, so this must be served, got {status} {answer}"
        );
    }
}
