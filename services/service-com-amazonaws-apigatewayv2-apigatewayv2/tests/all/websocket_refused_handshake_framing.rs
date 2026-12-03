// SPDX-License-Identifier: CC0-1.0

//! What a client READS when a WEBSOCKET api's socket does not switch the protocol: the
//! framing of the answer a refused opening handshake carries.
//!
//! The rule these rows assert:
//!
//! > An opening handshake this plane does not complete is answered with an ordinary HTTP
//! > response, so the answer DECLARES the body it carries: a refusal states its
//! > `Content-Length`, and the bytes that follow the head are exactly that many. Nothing else
//! > delimits the body on a connection the server does not close and does not switch, so a
//! > refusal that declared no length would reach the client as a status with no body at all —
//! > and the sentence the refusal is worded in, the two ids that name the call, and a
//! > `$connect` integration's own refusal body are then readable by nobody. A handshake that
//! > IS completed carries no body and declares none: `101 Switching Protocols` switches the
//! > connection to frames.
//!
//! The rows span what the rule generalises over: WHO refused the handshake (the gateway
//! itself, for a stage this endpoint does not serve and for a connection request its
//! configuration cannot be served from, and the `$connect` route's own BACKEND, whose status
//! and body are what the client is refused with) and so WHAT the body is (the gateway's
//! `{"message": …}` envelope naming the call, a function's own bytes, and the empty body of a
//! completed handshake).
//!
//! WHICH status each class earns is owned elsewhere — `websocket_transport_data_plane.rs` and
//! `websocket_connect_backend.rs` — so what is added here is the framing of the answer.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::http_api_backend_dispatch::{emulator_with_lambda, given_function};
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at, Answered, SWITCHING_PROTOCOLS,
};
use crate::websocket_transport_data_plane::{
    create_api, create_integration, create_route, create_stage, dial_loopback,
};

/// The stage the api is deployed to, and a stage name it does not hold.
const STAGE: &str = "live";
const UNSERVED_STAGE: &str = "staging";

/// The field this suite's handler reads its answer off, so one function serves every row.
const ANSWER_FIELD: &str = "x-answer";

/// The `$connect` handler: it admits the connection request, refuses it with a status and a
/// body of its own, or answers something the gateway cannot read as a reply at all — whichever
/// the handshake asked for.
const ANSWERS_AS_ASKED: &str = r#"
def lambda_handler(event, context):
    sent = {name.lower(): value for name, value in (event.get("headers") or {}).items()}
    asked = sent.get("x-answer", "admit")
    if asked == "refuse":
        return {"statusCode": 401, "body": "{\"message\":\"the backend refused this client\"}"}
    if asked == "unreadable":
        return {"nothing": True}
    return {"statusCode": 200}
"#;

/// The statuses the rows expect: the gateway's own for a stage it does not serve and for a
/// connection request it could not read a reply for, and the backend's own refusal.
const FORBIDDEN: u16 = 403;
const INTERNAL_SERVER_ERROR: u16 = 500;
const BACKEND_REFUSAL: u16 = 401;

/// How long the warm-up keeps offering a handshake the backend admits, and how long between
/// two offers: generous, because what is waited for is the function's first answer and no row
/// asserts on how fast this host runs.
const ADMISSION_BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The value `name` carries in a response head, or `None` when the head has no such field.
fn field(head: &str, name: &str) -> Option<String> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(field, _)| field.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
}

/// Offer one handshake at `path` with `fields` beside the RFC 6455 ones, and read the answer
/// off the wire.
async fn answered(
    case: &str,
    authority: &str,
    path: &str,
    fields: &[(&str, &str)],
) -> Answered {
    let stream = dial_loopback(case, authority).await.unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the announced socket {authority:?} must accept a connection, got \
             {error}"
        )
    });
    answered_at(case, stream, authority, path, fields).await
}

/// One row: what the handshake asks for, the status it must be answered with, and the body it
/// must then be able to read.
struct Row {
    case: &'static str,
    /// The stage the handshake addresses.
    stage: &'static str,
    /// The answer the `$connect` handler is asked for, when the row reaches it.
    asked: Option<&'static str>,
    status: u16,
    /// The `message` member the body carries, which is what makes the body READABLE at all.
    message: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a stage this endpoint does not serve, refused by the gateway",
        stage: UNSERVED_STAGE,
        asked: None,
        status: FORBIDDEN,
        message: "Forbidden",
    },
    Row {
        case: "a connection request the gateway could not read a reply for",
        stage: STAGE,
        asked: Some("unreadable"),
        status: INTERNAL_SERVER_ERROR,
        message: "Internal server error",
    },
    Row {
        case: "a connection request the backend itself refused",
        stage: STAGE,
        asked: Some("refuse"),
        status: BACKEND_REFUSAL,
        message: "the backend refused this client",
    },
];

#[tokio::test]
async fn a_refused_handshake_declares_the_body_the_client_reads() {
    let case = "a refused opening handshake";
    let (emulator, engine) = emulator_with_lambda();
    let api = create_api(&emulator, case, "refused-handshake-framing").await;
    let function = given_function(
        &emulator,
        &engine,
        case,
        "websocket-answers-as-asked",
        ANSWERS_AS_ASKED,
    )
    .await;
    let integration = create_integration(
        &emulator,
        case,
        &api.api_id,
        json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function,
            "integrationMethod": "POST"
        }),
    )
    .await;
    create_route(&emulator, case, &api.api_id, "$connect", &integration, false).await;
    create_stage(&emulator, case, &api.api_id, STAGE, true).await;

    // A handshake the backend ADMITS, offered until its function has answered one: a `101`
    // switches the connection and carries no body, so it declares no length either. It runs
    // first so the rows below read their own refusal rather than the gateway's answer for a
    // backend whose runtime was still starting.
    let deadline = Instant::now() + ADMISSION_BUDGET;
    let completed = loop {
        let answer = answered(case, &api.authority, &format!("/{STAGE}"), &[]).await;
        if answer.status == SWITCHING_PROTOCOLS || Instant::now() >= deadline {
            break answer;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        completed.status, SWITCHING_PROTOCOLS,
        "case \"a handshake the backend admits\": expected the upgrade completed, got {} with \
         head {:?} and body {:?}",
        completed.status, completed.head, completed.body
    );
    assert_eq!(
        field(&completed.head, "content-length"),
        None,
        "case \"a handshake the backend admits\": a completed upgrade carries no body, so it \
         declares no length, got head {:?}",
        completed.head
    );
    assert!(
        completed.body.is_empty(),
        "case \"a handshake the backend admits\": expected no body behind the head, got {:?}",
        completed.body
    );

    for row in ROWS {
        let fields: Vec<(&str, &str)> = row
            .asked
            .map(|asked| vec![(ANSWER_FIELD, asked)])
            .unwrap_or_default();
        let answer = answered(
            row.case,
            &api.authority,
            &format!("/{}", row.stage),
            &fields,
        )
        .await;
        assert_eq!(
            answer.status, row.status,
            "case {:?}: expected {}, got {} with head {:?} and body {:?}",
            row.case, row.status, answer.status, answer.head, answer.body
        );
        let declared = field(&answer.head, "content-length");
        assert_eq!(
            declared.as_deref(),
            Some(answer.body.len().to_string().as_str()),
            "case {:?}: expected the refusal to declare its {} body bytes, got {declared:?} in \
             head {:?}",
            row.case,
            answer.body.len(),
            answer.head
        );
        let read: Value = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
        assert_eq!(
            read.get("message").and_then(Value::as_str),
            Some(row.message),
            "case {:?}: expected the body the client reads to word the refusal {:?}, got {:?}",
            row.case,
            row.message,
            answer.body
        );
    }
}
