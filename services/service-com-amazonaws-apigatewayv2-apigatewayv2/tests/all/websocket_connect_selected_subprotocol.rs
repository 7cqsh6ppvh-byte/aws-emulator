// SPDX-License-Identifier: CC0-1.0

//! The SUBPROTOCOL a WEBSOCKET api's opening handshake is answered with, over the socket the
//! api announces.
//!
//! The rule these rows assert, one level above the recorded case (one offer, one selection):
//!
//! > A client names the subprotocols it is willing to speak in the `Sec-WebSocket-Protocol`
//! > field of its opening handshake (RFC 6455 §4.1), and the api chooses among them in the
//! > CONNECTION REQUEST: the offer reaches the `$connect` route's integration as a header of
//! > the connection request's event, and the subprotocol that integration's reply names in its
//! > own `Sec-WebSocket-Protocol` field is the one the `101 Switching Protocols` states back
//! > — which is how a client learns which of its subprotocols this connection speaks (RFC 6455
//! > §4.2.2). A connection nothing selected a subprotocol for is still established, and the
//! > field is then absent: a reply that named none, and one naming a token the client never
//! > offered, select nothing, since "the value … MUST be one of the elements of the client's
//! > Sec-WebSocket-Protocol field".
//!
//! Every row drives ONE handler, which reads the offer out of the event it is given and names
//! its selection from the row's own field — so what the `101` carries is a value a function
//! RAN and returned, never one this emulator filled in. AWS Lambda is mounted beside this
//! service on one engine for that reason.
//!
//! The rows span what the rule generalises over: how many subprotocols the client OFFERS (none,
//! one, several), WHICH of them the reply selects (the only one, the first, a later one, all of
//! them at once), and the selections that name nothing the client can be answered (a token
//! outside the offer, no field at all, a selection made against no offer).
//!
//! What the handshake's own STATUS turns on is not restated here: `websocket_connect_backend.rs`
//! and `websocket_transport_data_plane.rs` own the admission of the connection request, and
//! every row below is a connection request the backend ADMITS.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::http_api_backend_dispatch::{emulator_with_lambda, given_function};
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at, Answered, SWITCHING_PROTOCOLS,
};
use crate::websocket_transport_data_plane::{
    create_api, create_integration, create_route, create_stage, dial_loopback,
};

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The status the gateway answers while the `$connect` route's function has not produced a
/// reply yet — which on a loaded host happens transiently while its runtime starts. A row
/// offers its handshake again until the backend's own answer arrives.
const NO_REPLY_YET: u16 = 500;

/// How long a row keeps offering its handshake, and how long between two offers: generous,
/// because what is waited for is the BACKEND's answer and no row asserts on how fast this host
/// runs.
const ADMISSION_BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The field a client offers its subprotocols in and a server names the selected one in.
const SUBPROTOCOL_FIELD: &str = "sec-websocket-protocol";

/// The field this suite's handler reads its SELECTION off, so one function serves every row:
/// the handler names in its reply exactly what the client sent here, which is what makes the
/// selection a value that travelled through the connection request's event and back.
const SELECTION_FIELD: &str = "x-select-subprotocol";

/// The `$connect` handler every row fronts: it admits the connection request, and names a
/// subprotocol in its reply when the handshake asked it to — the way a `$connect` handler
/// chooses a subprotocol at AWS.
const SELECTS_THE_SUBPROTOCOL: &str = r#"
def lambda_handler(event, context):
    sent = {name.lower(): value for name, value in (event.get("headers") or {}).items()}
    reply = {"statusCode": 200}
    selected = sent.get("x-select-subprotocol")
    if selected is not None:
        reply["headers"] = {"Sec-WebSocket-Protocol": selected}
    return reply
"#;

/// The value `name` carries in a response head, or `None` when the head has no such field.
fn field(head: &str, name: &str) -> Option<String> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(field, _)| field.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
}

/// One row: what the client offers, what the handler is told to select, and the subprotocol the
/// `101` must then name.
struct Row {
    case: &'static str,
    /// The `Sec-WebSocket-Protocol` the handshake carries, or `None` for a client offering
    /// none.
    offered: Option<&'static str>,
    /// The selection the handler is asked to name, or `None` for a reply naming no field.
    selected: Option<&'static str>,
    /// The subprotocol the completed handshake must name, or `None` for a connection
    /// established under none.
    expected: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one subprotocol offered and selected",
        offered: Some("graphql-ws"),
        selected: Some("graphql-ws"),
        expected: Some("graphql-ws"),
    },
    Row {
        case: "several offered, the first selected",
        offered: Some("graphql-ws, wamp.2.json, mqtt"),
        selected: Some("graphql-ws"),
        expected: Some("graphql-ws"),
    },
    Row {
        case: "several offered, a later one selected",
        offered: Some("graphql-ws, wamp.2.json, mqtt"),
        selected: Some("mqtt"),
        expected: Some("mqtt"),
    },
    Row {
        case: "several offered and the reply names them all, so the first offered one is \
               selected",
        offered: Some("graphql-ws, wamp.2.json"),
        selected: Some("graphql-ws, wamp.2.json"),
        expected: Some("graphql-ws"),
    },
    Row {
        case: "one offered and the reply names a token outside the offer",
        offered: Some("graphql-ws"),
        selected: Some("mqtt"),
        expected: None,
    },
    Row {
        case: "one offered and the reply names no subprotocol at all",
        offered: Some("graphql-ws"),
        selected: None,
        expected: None,
    },
    Row {
        case: "none offered and the reply names one anyway",
        offered: None,
        selected: Some("mqtt"),
        expected: None,
    },
    Row {
        case: "none offered and none selected",
        offered: None,
        selected: None,
        expected: None,
    },
];

#[tokio::test]
async fn the_connect_replys_selection_names_the_subprotocol_the_upgrade_is_answered_with() {
    let case = "a $connect route selecting the subprotocol";
    let (emulator, engine) = emulator_with_lambda();
    let api = create_api(&emulator, case, "subprotocol-negotiation").await;
    let function = given_function(
        &emulator,
        &engine,
        case,
        "websocket-selects-subprotocol",
        SELECTS_THE_SUBPROTOCOL,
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

    for row in ROWS {
        let mut fields: Vec<(&str, &str)> = Vec::new();
        if let Some(offered) = row.offered {
            fields.push((SUBPROTOCOL_FIELD, offered));
        }
        if let Some(selected) = row.selected {
            fields.push((SELECTION_FIELD, selected));
        }
        let answered = admitted(row.case, &api.authority, &fields).await;
        assert_eq!(
            answered.status, SWITCHING_PROTOCOLS,
            "case {:?}: expected the handshake completed, got {} with head {:?} and body {:?}",
            row.case, answered.status, answered.head, answered.body
        );
        let named = field(&answered.head, SUBPROTOCOL_FIELD);
        assert_eq!(
            named.as_deref(),
            row.expected,
            "case {:?}: expected the upgrade to name the subprotocol {:?}, got {named:?} in \
             head {:?}",
            row.case,
            row.expected,
            answered.head
        );
    }
}

/// Offer the handshake, with `fields` beside the RFC 6455 ones, until the connection
/// request's backend has answered it — and answer what the socket then said.
///
/// The repeat is for the FIRST row only in practice: it starts the function's runtime, and
/// until that run produces a reply the gateway answers its own [`NO_REPLY_YET`]. What is
/// waited for is the backend's answer, a condition; nothing here asserts on the clock.
async fn admitted(case: &str, authority: &str, fields: &[(&str, &str)]) -> Answered {
    let deadline = Instant::now() + ADMISSION_BUDGET;
    loop {
        let stream = dial_loopback(case, authority).await.unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the announced socket {authority:?} must accept a connection, \
                 got {error}"
            )
        });
        let answered = answered_at(case, stream, authority, &format!("/{STAGE}"), fields).await;
        if answered.status != NO_REPLY_YET || Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}
