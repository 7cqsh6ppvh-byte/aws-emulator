// SPDX-License-Identifier: CC0-1.0

//! How each SURFACE of this service words a request it refuses at the boundary.
//!
//! THE RULE under test, in two halves:
//!
//! * the service's general envelope states the MEMBER PATH and the REQUIREMENT only — an
//!   enumerated type's value set listed in the order the front door in front of it
//!   enumerates that set (ascending bucket of each value's own string hash, the order of a
//!   hash table keyed on the values themselves), and a `@length` bound broken by a
//!   COLLECTION stated with no value at all, because a list and a map have no scalar
//!   rendering to quote;
//! * the PAYMENTS surface words its own refusals instead: one sentence naming the parameter
//!   as the request carries it — a header-bound member by its HEADER — and the requirement
//!   in prose, with no clause count around it.
//!
//! Each half is a property of the SURFACE rather than of one operation or one member, so the
//! rows span the operations, the members, the bindings the value arrived in and the
//! constraint classes each half covers — including enumerated types and operations no report
//! cited.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so the routes, the status codes and the `restJson1` error bodies are exercised and
//! not just the handler functions.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;

use super::harness::label;

/// The error code every refusal under test carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// A payment-manager ARN inside `PaymentManagerArn`'s own pattern and length (len 66..2048,
/// `^arn:(aws|aws-[a-z0-9-]+):bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:payment-manager/\
/// [a-z0-9]([a-z0-9-]{0,47}[a-z0-9])?-[a-z0-9]{10}$`), so a row about another member of the
/// same request is refused for that member alone.
const MANAGER_ARN: &str =
    "arn:aws:bedrock-agentcore:us-east-1:000000000000:payment-manager/demo-manager-0123456789";

/// The two headers the payments surface carries its caller identity in (source: smithy_query
/// query="operation" operation="ListPaymentSessions").
const USER_ID_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Payments-User-Id";
const AGENT_NAME_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Payments-Agent-Name";

/// The emulator, with request authentication off so a test signs nothing.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(engine));
    router
}

/// Send one request and return its status and parsed JSON body. The SigV4 credential scope
/// is what routes the request to this service.
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |value| {
        bytes::Bytes::from(value.to_string())
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/\
             aws4_request, SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, value.as_str());
    }
    let response = router
        .dispatch(request.body(payload).expect("build the request"))
        .await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One row: the request to send and the whole message it must be refused with.
struct Case {
    name: &'static str,
    method: &'static str,
    path: String,
    headers: Vec<(&'static str, String)>,
    body: Option<Value>,
    expected: String,
    /// A fragment the message must NOT carry — the value the request submitted, which
    /// neither half of the rule echoes.
    withheld: Option<String>,
}

/// Run `cases`, asserting each is the 400 `ValidationException` carrying exactly its
/// message.
async fn refuse_each(router: &MultiServiceRouter, cases: Vec<Case>) {
    for row in cases {
        let Case {
            name: case,
            method,
            path,
            headers,
            body,
            expected,
            withheld,
        } = row;
        let (status, refused) = send(router, method, &path, &headers, body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {refused:?}"
        );
        assert_eq!(
            message(&refused),
            expected,
            "case {case:?}: expected message {expected:?}, got {:?}",
            message(&refused)
        );
        if let Some(withheld) = withheld {
            assert!(
                !message(&refused).contains(&withheld),
                "case {case:?}: the message must not echo {withheld:?}, got {:?}",
                message(&refused)
            );
        }
    }
}

/// The whole message a value outside an enumerated type's value set is refused with.
fn enum_refusal(member: &str, values: &[&str]) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         Member must satisfy enum value set: [{}]",
        values.join(", ")
    )
}

/// A value outside an enumerated type's set is refused with the type's values in the order
/// the front door enumerates them, whichever operation and whichever binding carried it.
///
/// The orders below are the ones that order yields for these types' declared value sets
/// (`service_common::validation_message::hashed_enum_order` over
/// `agentcore::ops::types::RECOMMENDATION_STATUS_VALUES`, `BROWSER_SESSION_STATUS_VALUES`
/// and `CODE_INTERPRETER_SESSION_STATUS_VALUES`), written out so the row states the
/// expectation rather than restating the code.
#[tokio::test]
async fn an_enum_value_set_is_listed_in_the_order_the_front_door_enumerates_it() {
    let router = emulator();
    let cases = vec![
        Case {
            name: "ListRecommendations, the filter bound to a query parameter",
            method: "GET",
            path: "/recommendations?status=NOT_A_STATUS".to_string(),
            headers: Vec::new(),
            body: None,
            expected: enum_refusal(
                "statusFilter",
                &["IN_PROGRESS", "DELETING", "COMPLETED", "PENDING", "FAILED"],
            ),
            withheld: Some("NOT_A_STATUS".to_string()),
        },
        Case {
            name: "ListBrowserSessions, the filter in the body",
            method: "POST",
            path: format!("/browsers/{}/sessions/list", label("browser-1")),
            headers: Vec::new(),
            body: Some(json!({"status": "STOPPED"})),
            expected: enum_refusal("status", &["TERMINATED", "READY"]),
            withheld: Some("STOPPED".to_string()),
        },
        Case {
            // An operation and an enumerated type no report cited: the order belongs to the
            // TYPE, so it needs nothing added for this one.
            name: "ListCodeInterpreterSessions, another operation of the same shape",
            method: "POST",
            path: format!(
                "/code-interpreters/{}/sessions/list",
                label("aws.codeinterpreter.v1")
            ),
            headers: Vec::new(),
            body: Some(json!({"status": "STOPPED"})),
            expected: enum_refusal("status", &["TERMINATED", "READY"]),
            withheld: Some("STOPPED".to_string()),
        },
    ];
    refuse_each(&router, cases).await;
}

/// A `@length` bound broken by a COLLECTION states the member and the requirement and no
/// value: the walk's own `<n> items` summary is not something any caller sent.
#[tokio::test]
async fn a_collection_past_or_below_its_length_states_no_value() {
    let router = emulator();
    let cases = vec![
        Case {
            name: "SearchRegistryRecords with two registry ids, one past its maximum",
            method: "POST",
            path: "/registry-records/search".to_string(),
            headers: Vec::new(),
            body: Some(json!({
                "searchQuery": "payments",
                // `RegistryId` admits 12..16 alphanumerics, or a registry ARN.
                "registryIds": ["registryOne123", "registryTwo123"],
            })),
            expected: "1 validation error detected: Value at 'registryIds' failed to satisfy \
                       constraint: Member must have length less than or equal to 1"
                .to_string(),
            withheld: Some("items".to_string()),
        },
        Case {
            name: "SearchRegistryRecords with no registry id at all, one below its minimum",
            method: "POST",
            path: "/registry-records/search".to_string(),
            headers: Vec::new(),
            body: Some(json!({"searchQuery": "payments", "registryIds": []})),
            expected: "1 validation error detected: Value at 'registryIds' failed to satisfy \
                       constraint: Member must have length greater than or equal to 1"
                .to_string(),
            withheld: Some("items".to_string()),
        },
    ];
    refuse_each(&router, cases).await;
}

/// The PAYMENTS surface states its own sentence: the parameter as the request carries it and
/// the requirement in prose, for every operation of that surface and for the member that
/// addresses the payment manager as well as the two the caller's identity arrives in.
#[tokio::test]
async fn the_payments_surface_states_its_own_refusal_sentence() {
    let router = emulator();
    let manager_sentence =
        "paymentManagerArn is missing or does not match the required pattern".to_string();
    let cases = vec![
        Case {
            name: "ListPaymentSessions carrying no payment manager at all",
            method: "POST",
            path: "/payments/listPaymentSessions".to_string(),
            headers: Vec::new(),
            body: Some(json!({})),
            expected: manager_sentence.clone(),
            withheld: Some("validation error".to_string()),
        },
        Case {
            name: "ListPaymentSessions naming a manager that is no ARN",
            method: "POST",
            path: "/payments/listPaymentSessions".to_string(),
            headers: Vec::new(),
            body: Some(json!({"paymentManagerArn": "not-an-arn"})),
            expected: manager_sentence.clone(),
            withheld: Some("not-an-arn".to_string()),
        },
        Case {
            name: "ListPaymentSessions naming a manager ARN of another service",
            method: "POST",
            path: "/payments/listPaymentSessions".to_string(),
            headers: Vec::new(),
            body: Some(json!({
                "paymentManagerArn":
                    "arn:aws:bedrock:us-east-1:000000000000:payment-manager/demo-manager-0123456789",
            })),
            expected: manager_sentence.clone(),
            // The modelled expression is not quoted back.
            withheld: Some("payment-manager/[a-z0-9]".to_string()),
        },
        Case {
            // Another operation of the same surface: the sentence belongs to the surface.
            name: "ListPaymentInstruments carrying no payment manager",
            method: "POST",
            path: "/payments/listPaymentInstruments".to_string(),
            headers: Vec::new(),
            body: Some(json!({})),
            expected: manager_sentence.clone(),
            withheld: Some("validation error".to_string()),
        },
        Case {
            name: "ListPaymentSessions with a user id past the length its header admits",
            method: "POST",
            path: "/payments/listPaymentSessions".to_string(),
            headers: vec![(USER_ID_HEADER, "u".repeat(121))],
            body: Some(json!({"paymentManagerArn": MANAGER_ARN})),
            expected: format!("{USER_ID_HEADER} must not exceed 120 characters."),
            withheld: Some("u".repeat(121)),
        },
        Case {
            // The same surface, the other header, another bound: one rule, not one row.
            name: "ListPaymentSessions with an agent name past the length its header admits",
            method: "POST",
            path: "/payments/listPaymentSessions".to_string(),
            headers: vec![(AGENT_NAME_HEADER, "a".repeat(257))],
            body: Some(json!({"paymentManagerArn": MANAGER_ARN})),
            expected: format!("{AGENT_NAME_HEADER} must not exceed 256 characters."),
            withheld: Some("a".repeat(257)),
        },
        Case {
            name: "GetPaymentSession, a read of the same surface, carrying no manager",
            method: "POST",
            path: "/payments/getPaymentSession".to_string(),
            headers: Vec::new(),
            body: Some(json!({"paymentSessionId": "payment-session-0123456789abcde"})),
            expected: manager_sentence,
            withheld: Some("validation error".to_string()),
        },
    ];
    refuse_each(&router, cases).await;
}

/// A member of ANOTHER surface whose name the payments surface also uses keeps the service's
/// general envelope: the payments sentence belongs to that surface's own parameters, and
/// `userId` on the identity plane is refused against its own bound.
#[tokio::test]
async fn another_surfaces_member_of_the_same_name_keeps_the_general_envelope() {
    let router = emulator();
    let (status, refused) = send(
        &router,
        "POST",
        "/identities/GetWorkloadAccessTokenForUserId",
        &[],
        Some(json!({"workloadName": "demo.agent", "userId": "u".repeat(129)})),
    )
    .await;
    assert_eq!(
        status, 400,
        "expected HTTP 400 for a user id past its own length, got {status} with {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        VALIDATION_EXCEPTION,
        "expected {VALIDATION_EXCEPTION}, got {refused:?}"
    );
    let stated = message(&refused);
    assert!(
        stated.starts_with("1 validation error detected: ")
            && stated.contains("at 'userId'")
            && stated.contains("Member must have length less than or equal to 128"),
        "expected the service's general envelope for another surface's member, got {stated:?}"
    );
}
