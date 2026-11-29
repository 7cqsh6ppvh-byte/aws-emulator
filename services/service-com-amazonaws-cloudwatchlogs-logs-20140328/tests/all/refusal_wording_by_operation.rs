// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the three facts about a modelled-constraint refusal of this service
//! that belong to the OPERATION being served rather than to the member that failed.
//!
//! The rules under test:
//!
//! * An operation that ADDRESSES one resource of the delivery surface by its identifier
//!   pre-flights that identifier: a BLANK one names no resource to address, so the call is
//!   refused with the fixed sentence `Must specify a valid resourceId. ` — trailing space
//!   included, nothing of the request in it — instead of the clause the modelled walk would
//!   report at the member. An identifier that is THERE and outside a modelled constraint keeps
//!   its clause, an identifier the request does not carry at all keeps the absent-member
//!   clause, and an operation that addresses no resource by identifier states the clause for
//!   the very same violation.
//! * A clause names the input position by the name the served operation states it under: the
//!   scheduled-query operations address a query by `identifier` and state that position as
//!   `scheduledQueryName`, while the S3-table-source operations state their own `identifier`
//!   as it is spelled.
//! * A `queryId` outside the length bounds the model declares for one is refused with the
//!   wording the served operation states that bound in: the query reads' own sentence, and the
//!   modelled clause on the log-group listing OF a query, whose refusal body carries that
//!   clause at `queryId`.
//!
//! And one rule about a refusal with nothing to say: a body that words no sentence carries NO
//! `message` member at all, rather than one holding an empty string — the log-group listing of
//! a query id this account holds no query under is answered with the bare authorization code.
//!
//! The rows span what the rules generalise over: every operation of the delivery surface that
//! addresses a resource by identifier and each of the three members such an identifier arrives
//! on, both ends of the modelled length bounds and a value outside a `@pattern`, each
//! scheduled-query operation addressed by an identifier, and the forms a query id takes.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! a handler does not actually compute cannot pass.

use serde_json::{json, Map, Value};

use crate::harness::Logs;

/// The refusal error the delivery, scheduled-query and S3-table-source families declare
/// (`smithy_query(query="operation",operation="DeleteDelivery")`: `ValidationException`, client
/// error, HTTP 400).
const VALIDATION: &str = "ValidationException";

/// The refusal error every other operation here declares
/// (`smithy_query(query="operation",operation="ListLogGroupsForQuery")`:
/// `InvalidParameterException`, client error, HTTP 400).
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The code a call refused for want of permission answers under, which is how the log-group
/// listing of a query answers an id it holds no query under.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The sentence the delivery surface refuses a BLANK resource identifier with, pinned
/// LITERALLY here rather than read out of the crate — TRAILING SPACE included — so a wording
/// that is wrong but consistent with the implementation cannot pass.
const BLANK_RESOURCE_ID: &str = "Must specify a valid resourceId. ";

/// Every operation of the delivery surface that addresses ONE delivery resource by its
/// identifier, with the member that identifier arrives on and whatever else the operation
/// requires — so the only thing a row varies is the identifier. Source: the crate root's
/// `OPERATIONS.md`, which lists each operation's input members and which are `@required`.
fn addressing_the_delivery_surface() -> Vec<(&'static str, &'static str, Value)> {
    let destination_policy = json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": "logs:*", "Principal": {"AWS": "*"}}],
    })
    .to_string();
    vec![
        ("DeleteDelivery", "id", json!({})),
        ("DeleteDeliveryDestination", "name", json!({})),
        (
            "DeleteDeliveryDestinationPolicy",
            "deliveryDestinationName",
            json!({}),
        ),
        ("DeleteDeliverySource", "name", json!({})),
        ("GetDelivery", "id", json!({})),
        ("GetDeliveryDestination", "name", json!({})),
        (
            "GetDeliveryDestinationPolicy",
            "deliveryDestinationName",
            json!({}),
        ),
        ("GetDeliverySource", "name", json!({})),
        ("PutDeliveryDestination", "name", json!({})),
        (
            "PutDeliveryDestinationPolicy",
            "deliveryDestinationName",
            json!({"deliveryDestinationPolicy": destination_policy}),
        ),
        (
            "PutDeliverySource",
            "name",
            json!({
                "resourceArn": "arn:aws:wafv2:eu-west-2:000000000000:regional/webacl/site/abc",
                "logType": "WAFLOGS",
            }),
        ),
        ("UpdateDeliveryConfiguration", "id", json!({})),
    ]
}

/// `rest` with `member` set to `value`: one request body, built the way a client would send it.
fn request(rest: &Value, member: &str, value: &str) -> Value {
    let mut body: Map<String, Value> = rest
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("the row's body is an object, got {rest}"));
    body.insert(member.to_string(), json!(value));
    Value::Object(body)
}

/// The clause a refusal states for one member: the position and the requirement, and nothing of
/// the value that was submitted there.
fn clause(position: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{position}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// A BLANK identifier is refused with the surface's own sentence on every operation of the
/// delivery surface that addresses a resource by one.
#[tokio::test]
async fn a_blank_delivery_identifier_is_refused_with_the_surfaces_own_sentence() {
    let logs = Logs::new();
    for (operation, member, rest) in addressing_the_delivery_surface() {
        let case = format!("{operation}: a blank {member}");
        let (code, message) = logs.refusal(operation, &request(&rest, member, "")).await;
        assert_eq!(
            code, VALIDATION,
            "case {case:?}: expected {VALIDATION}, got {code} {message:?}"
        );
        assert_eq!(
            message, BLANK_RESOURCE_ID,
            "case {case:?}: expected {BLANK_RESOURCE_ID:?}, got {message:?}"
        );
    }
}

/// What the pre-flight does NOT take over: an identifier that is THERE and outside a modelled
/// constraint, an identifier the request does not carry at all, and the same blank value on an
/// operation that addresses no resource by an identifier — each keeps the clause the modelled
/// walk reports.
///
/// The bounds and expressions below are the model's own, as `OPERATIONS.md` lists them:
/// `DeliveryId` is 1..64 with `^[0-9A-Za-z]+$`, `DeliverySourceName` and
/// `DeliveryDestinationName` are 1..60 with `^[\w-]*$` (published unanchored).
#[tokio::test]
async fn an_identifier_outside_a_constraint_keeps_its_clause() {
    let logs = Logs::new();

    // (case, operation, body, the whole message the rule requires)
    let cases: Vec<(&str, &str, Value, String)> = vec![
        (
            "a delivery id one character past its maximum",
            "DeleteDelivery",
            json!({"id": "a".repeat(65)}),
            clause("id", "Member must have length less than or equal to 64"),
        ),
        (
            "a delivery id outside its pattern",
            "GetDelivery",
            json!({"id": "not a valid id!"}),
            clause(
                "id",
                "Member must satisfy regular expression pattern: ^[0-9A-Za-z]+$",
            ),
        ),
        (
            "a delivery source name one character past its maximum",
            "DeleteDeliverySource",
            json!({"name": "n".repeat(61)}),
            clause("name", "Member must have length less than or equal to 60"),
        ),
        (
            "a delivery destination name outside its pattern",
            "GetDeliveryDestinationPolicy",
            json!({"deliveryDestinationName": "not a valid name!"}),
            clause(
                "deliveryDestinationName",
                r"Member must satisfy regular expression pattern: [\w-]*",
            ),
        ),
        (
            "no delivery id at all",
            "GetDelivery",
            json!({}),
            clause("id", "Member must not be null"),
        ),
        (
            "no delivery destination name at all",
            "DeleteDeliveryDestinationPolicy",
            json!({}),
            clause("deliveryDestinationName", "Member must not be null"),
        ),
        (
            // `CreateDelivery` names the source and the destination a NEW delivery connects
            // rather than the resource the call addresses, so the clause stands.
            "a blank source name on the create that connects two of them",
            "CreateDelivery",
            json!({
                "deliverySourceName": "",
                "deliveryDestinationArn": "arn:aws:logs:eu-west-2:000000000000:delivery-destination:dest",
            }),
            clause(
                "deliverySourceName",
                "Member must have length greater than or equal to 1",
            ),
        ),
    ];

    for (case, operation, body, expected) in cases {
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            code, VALIDATION,
            "case {case:?}: expected {VALIDATION}, got {code} {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// The IAM role a scheduled query executes under: "The ARN of the IAM role used to execute the
/// query and deliver results."
const SCHEDULED_QUERY_ROLE: &str = "arn:aws:iam::000000000000:role/scheduled-query-execution";

/// A clause about the scheduled-query identifier names the position that surface states it
/// under (`scheduledQueryName`) on every operation addressed by one, whichever end of the
/// modelled length the value breaks — while the S3-table-source surface, whose own identifier
/// member is spelled the same way, states it as it is spelled.
///
/// Source: `ScheduledQueryIdentifier` is `@length(1..300)` and
/// `S3TableIntegrationSourceIdentifier` is `@length(1..2048)`, as `OPERATIONS.md` lists them.
#[tokio::test]
async fn a_scheduled_query_identifier_is_stated_at_the_position_the_surface_names() {
    let logs = Logs::new();

    // Whatever else an update requires, all valid, so a row varies only the identifier.
    let update_rest = json!({
        "queryLanguage": "CWLI",
        "queryString": "fields @message",
        "scheduleExpression": "rate(5 minutes)",
        "executionRoleArn": SCHEDULED_QUERY_ROLE,
    });
    let history_rest = json!({"startTime": 0, "endTime": 1_000});

    // (operation, whatever else it requires)
    let addressed: Vec<(&str, Value)> = vec![
        ("DeleteScheduledQuery", json!({})),
        ("GetScheduledQuery", json!({})),
        ("GetScheduledQueryHistory", history_rest),
        ("UpdateScheduledQuery", update_rest),
    ];

    // (case, the identifier, the requirement the clause states)
    let outside: Vec<(&str, String, &str)> = vec![
        (
            "an empty identifier, one character short of the minimum",
            String::new(),
            "Member must have length greater than or equal to 1",
        ),
        (
            "an identifier one character past the maximum",
            "q".repeat(301),
            "Member must have length less than or equal to 300",
        ),
    ];

    for (operation, rest) in &addressed {
        for (case, identifier, requirement) in &outside {
            let case = format!("{operation}: {case}");
            let (code, message) = logs
                .refusal(operation, &request(rest, "identifier", identifier))
                .await;
            assert_eq!(
                code, VALIDATION,
                "case {case:?}: expected {VALIDATION}, got {code} {message:?}"
            );
            let expected = clause("scheduledQueryName", requirement);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }

    // The other surface whose identifier member is spelled `identifier`: it states the member
    // as the input carries it.
    let (code, message) = logs
        .refusal(
            "DisassociateSourceFromS3TableIntegration",
            &json!({"identifier": ""}),
        )
        .await;
    assert_eq!(
        code, VALIDATION,
        "case an S3-table-source identifier: expected {VALIDATION}, got {code} {message:?}"
    );
    let expected = clause(
        "identifier",
        "Member must have length greater than or equal to 1",
    );
    assert_eq!(
        message, expected,
        "case an S3-table-source identifier: expected {expected:?}, got {message:?}"
    );
}

/// A `queryId` outside the model's bounds is refused with the wording the served operation
/// states that bound in, and the log-group listing OF a query states the modelled clause at
/// that member.
///
/// Source: `QueryId` is `@length(1..256)`, which every `queryId` member of this service
/// targets (`OPERATIONS.md`).
#[tokio::test]
async fn the_log_group_listing_of_a_query_states_the_modelled_clause_for_its_query_id() {
    let logs = Logs::new();

    // (case, the query id, the requirement the clause states)
    let outside: Vec<(&str, String, &str)> = vec![
        (
            "the blank id",
            String::new(),
            "Member must have length greater than or equal to 1",
        ),
        (
            "one character past the maximum",
            "q".repeat(257),
            "Member must have length less than or equal to 256",
        ),
        (
            "far past the maximum",
            "q".repeat(2_000),
            "Member must have length less than or equal to 256",
        ),
    ];
    for (case, query_id, requirement) in &outside {
        let case = format!("ListLogGroupsForQuery: {case}");
        let (code, message) = logs
            .refusal("ListLogGroupsForQuery", &json!({"queryId": query_id}))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {code} {message:?}"
        );
        let expected = clause("queryId", requirement);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The two query reads beside it word the same bound with the sentence they state it in, so
    // the wording is the operation's and not the member's.
    for operation in ["GetQueryResults", "StopQuery"] {
        let (code, message) = logs
            .refusal(operation, &json!({"queryId": "q".repeat(257)}))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {operation}: expected {INVALID_PARAMETER}, got {code} {message:?}"
        );
        assert_eq!(
            message, "Query id is blank or exceeded max length 256",
            "case {operation}: expected the query reads' own sentence, got {message:?}"
        );
    }
}

/// A refusal this service words NO sentence for carries no `message` member at all: the
/// log-group listing of a query id this account holds no query under is answered with the bare
/// authorization code, and a client that tests for a message finds none.
///
/// The rows are each well formed against `QueryId` (`@length(1..256)`) and held by no query of
/// this account, at both published bounds of that length and in the shape `StartQuery` mints.
#[tokio::test]
async fn a_refusal_with_no_sentence_carries_no_message_member() {
    let logs = Logs::new();
    let cases: Vec<(&str, String)> = vec![
        (
            "a well-formed id in the shape StartQuery mints",
            "00000000-0000-4000-8000-00000000beef".to_string(),
        ),
        ("an id of one character, the modelled minimum", "q".to_string()),
        (
            "an id of 256 characters, the modelled maximum",
            "q".repeat(256),
        ),
        ("an id that is not a uuid at all", "no-such-query".to_string()),
    ];
    for (case, query_id) in cases {
        let (status, body) = logs
            .call("ListLogGroupsForQuery", &json!({"queryId": query_id}))
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            crate::harness::error_code(&body),
            ACCESS_DENIED,
            "case {case}: expected {ACCESS_DENIED}, got {body}"
        );
        assert!(
            body.get("message").is_none() && body.get("Message").is_none(),
            "case {case}: expected no message member at all, got {body}"
        );
    }
}
