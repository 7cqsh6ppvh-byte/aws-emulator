// SPDX-License-Identifier: CC0-1.0

//! What an RFC 6455 opening handshake made at this emulator's OWN endpoint — rather than at
//! the socket the api announces — leads a client to, followed through to the session it ends
//! in.
//!
//! RULE: **a handshake addressed to a deployed WEBSOCKET stage at an address of this emulator
//! that cannot switch the connection itself is answered the ADDRESS THAT CAN — `307` with
//! `Location` carrying the api's announced `ApiEndpoint`, the stage this handshake addressed
//! appended to it and the query string it carried kept — and a client that follows that field
//! completes the `101` there and holds a REAL session: the route its frame selects answers it
//! on that socket. A handshake the stage's own records refuse (no deployment released to that
//! stage) keeps its refusal and is sent nowhere.**
//!
//! Why an address and not the `101` itself: AWS answers the upgrade at the invoke address
//! directly, and this emulator's front door cannot — it serves one BUFFERED request per call
//! and hands a service no connection to switch protocols on
//! (`src/service/websocket.rs`). A `101` answered there would be a fabricated success: the
//! client would see the upgrade and then read EOF, with no socket to carry `$connect`, the
//! frames or `$disconnect`. The api's own socket carries all of it, so what this address
//! answers is where that socket is — which every WebSocket client library that honours the
//! redirect statuses re-makes its handshake at — rather than a refusal a client can do
//! nothing with. "The stage name is typically appended to this URI to form a complete path to
//! a deployed API stage" (`Api$ApiEndpoint`) is the form of the address it names.
//!
//! The rows span what the rule generalises over: how the handshake addresses the api (its own
//! `execute-api` host, this emulator's own endpoint with the api id in the path, that endpoint
//! with the stage alone naming the api, and the announced socket's own authority), the stage
//! name (a plain one and one at an unusual form), and the query string the client carried
//! (none, one parameter, and several with an encoded value).
//!
//! What the sibling suites own and this one does not restate: the statuses the api's records
//! give a handshake at this endpoint (`websocket_handshake_data_plane`), and everything the
//! session itself carries once it is open — the `$connect` event, the route dispatch, the
//! `@connections` traffic and the close (`websocket_transport_data_plane`,
//! `websocket_call_context`).

use std::collections::BTreeSet;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{call, emulator, REGION};
use crate::websocket_handshake_data_plane::{message, send, CLIENT_KEY};
use crate::websocket_transport_data_plane::{
    create_integration, create_integration_response, create_route, create_selecting_api,
    create_stage, exchange, handshake_at, Api, ClientSocket,
};

/// The status this endpoint answers a handshake it does not switch itself: the temporary
/// redirect of RFC 9110 §15.4.8, which names another address for this request and "does not
/// allow the method to be changed", so the client re-makes the same `GET` there. Temporary
/// because the address is this process's — the port the core assigned the api's listener.
const SWITCH_ADDRESS: u16 = 307;

/// The status an `execute-api` endpoint answers for a stage it serves nothing of, and the
/// sentence it carries.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The scheme a WEBSOCKET api's `ApiEndpoint` carries, which is what the answered address has
/// to be written in for a client library to dial it at all.
const WEBSOCKET_SCHEME: &str = "wss://";

/// The expression the api selects a route by, and the route a frame of this suite selects: a
/// NON-SPECIAL route key, so nothing of the api refuses the connection request and every row
/// reaches the address the rule is about.
const SELECTION_EXPRESSION: &str = "$request.body.op";
const ROUTE_KEY: &str = "whoami";

/// The frame a row sends once its session is open, and what the route's integration response
/// renders for it: the CONNECTION's own id, which is how a client learns the session it holds
/// is a real one.
const WHOAMI: &str = r#"{"op":"whoami"}"#;
const CONNECTION_ID_TEMPLATE: &str = "$context.connectionId";

/// The two stages the api deploys: a plain name, and one carrying the mixed case, the
/// underscore and the hyphen a stage name may hold.
const STAGE: &str = "prod";
const ODD_STAGE: &str = "Stage_1-x";

/// A stage that is created and never deployed, whose handshake the records refuse.
const UNDEPLOYED_STAGE: &str = "staging";

/// This emulator's own endpoint, which is where a client that cannot resolve the `execute-api`
/// host points its socket.
const EMULATOR_AUTHORITY: &str = "127.0.0.1:9297";

/// The path marker this emulator serves an api's data plane under when the host names no api:
/// `/_aws/execute-api/{api-id}/{stage}`, the addressing a client that rewrote the announced
/// URI onto the endpoint it was already talking to arrives with.
const LOCAL_MARKER: &str = "/_aws/execute-api";

/// How a row addresses the handshake: the `Host` it names, and the path it asks for.
#[derive(Debug, Clone, Copy)]
enum Addressed {
    /// The api's own `execute-api` host — the one AWS publishes — with the stage as the path.
    OwnHost,
    /// This emulator's own endpoint, with the api id carried in the path.
    LocalMarker,
    /// This emulator's own endpoint, with the stage alone naming the api.
    StageOnly,
    /// The announced socket's own authority, which is what a client that was given the
    /// announced URI states while its connection nonetheless reached the front door.
    AnnouncedAuthority,
}

/// One row: how the handshake is addressed, which stage it names, and the query string it
/// carries.
struct Row {
    case: &'static str,
    addressed: Addressed,
    stage: &'static str,
    /// The query string the client carried, without its `?`, and empty for a client that
    /// carried none.
    query: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the api's own execute-api host, the addressing AWS publishes",
        addressed: Addressed::OwnHost,
        stage: STAGE,
        query: "",
    },
    Row {
        case: "this emulator's own endpoint with the api id in the path, carrying one query \
               parameter",
        addressed: Addressed::LocalMarker,
        stage: STAGE,
        query: "agent=alice",
    },
    Row {
        case: "this emulator's own endpoint with the stage alone naming the api, carrying \
               several query parameters one of which is encoded",
        addressed: Addressed::StageOnly,
        stage: STAGE,
        query: "agent=alice&token=a%20b&seq=2",
    },
    Row {
        case: "the announced socket's own authority, on a stage name at an unusual form",
        addressed: Addressed::AnnouncedAuthority,
        stage: ODD_STAGE,
        query: "",
    },
    Row {
        case: "the api's own execute-api host on a stage name at an unusual form, carrying a \
               query parameter with no value",
        addressed: Addressed::OwnHost,
        stage: ODD_STAGE,
        query: "trace",
    },
];

impl Row {
    /// The `Host` this row's handshake names.
    fn host(&self, api: &Api) -> String {
        match self.addressed {
            Addressed::OwnHost => format!("{}.execute-api.{REGION}.amazonaws.com", api.api_id),
            Addressed::LocalMarker | Addressed::StageOnly => EMULATOR_AUTHORITY.to_string(),
            Addressed::AnnouncedAuthority => api.authority.clone(),
        }
    }

    /// The path this row's handshake asks for, with its query string.
    fn path(&self, api: &Api) -> String {
        let path = match self.addressed {
            Addressed::LocalMarker => {
                format!("{LOCAL_MARKER}/{}/{}", api.api_id, self.stage)
            }
            _ => format!("/{}", self.stage),
        };
        if self.query.is_empty() {
            path
        } else {
            format!("{path}?{}", self.query)
        }
    }

    /// The address the answer owes this row: the api's announced socket, the stage it named,
    /// and the query string it carried.
    fn owed_location(&self, api: &Api) -> String {
        let base = format!("{WEBSOCKET_SCHEME}{}/{}", api.authority, self.stage);
        if self.query.is_empty() {
            base
        } else {
            format!("{base}?{}", self.query)
        }
    }
}

/// The api every row drives: ONE two-way route over a MOCK integration whose selected
/// integration response renders the connection's own id, no `$connect` route — so nothing of
/// the api refuses a connection request — and two deployed stages beside one that was never
/// deployed.
async fn given_api(emulator: &MultiServiceRouter, case: &str) -> Api {
    let api = create_selecting_api(emulator, case, "switch-to-the-socket", SELECTION_EXPRESSION)
        .await;
    let integration = create_integration(
        emulator,
        case,
        &api.api_id,
        json!({
            "integrationType": "MOCK",
            "requestTemplates": { "$default": "{\"statusCode\": 200}" }
        }),
    )
    .await;
    create_integration_response(
        emulator,
        case,
        &api.api_id,
        &integration,
        json!({
            "integrationResponseKey": "$default",
            "responseTemplates": { "$default": CONNECTION_ID_TEMPLATE }
        }),
    )
    .await;
    create_route(emulator, case, &api.api_id, ROUTE_KEY, &integration, true).await;
    for stage in [STAGE, ODD_STAGE] {
        create_stage(emulator, case, &api.api_id, stage, true).await;
    }
    create_stage(emulator, case, &api.api_id, UNDEPLOYED_STAGE, false).await;
    api
}

/// One RFC 6455 opening handshake made at this emulator's own endpoint, through the front
/// door rather than on the api's socket: the fields RFC 6455 §4.1 requires of a client, under
/// the row's own `Host` and path.
async fn handshake_at_the_service_endpoint(
    emulator: &MultiServiceRouter,
    host: &str,
    path: &str,
) -> crate::websocket_handshake_data_plane::Answer {
    send(
        emulator,
        host,
        "GET",
        path,
        &[
            ("connection", "Upgrade"),
            ("upgrade", "websocket"),
            ("sec-websocket-key", CLIENT_KEY),
            ("sec-websocket-version", "13"),
        ],
    )
    .await
}

/// The authority and path of the address an answer named, having checked it is the WebSocket
/// address a client library can dial.
fn dialable(case: &str, location: &str) -> (String, String) {
    let rest = location.strip_prefix(WEBSOCKET_SCHEME).unwrap_or_else(|| {
        panic!(
            "case {case:?}: the address a handshake is sent to must be written in the scheme a \
             WebSocket client dials, got {location:?}"
        )
    });
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    (authority.to_string(), path.to_string())
}

/// RULE: a handshake this emulator's own endpoint cannot switch is answered the address of the
/// socket that completes it, and following that address yields a real session; a handshake the
/// stage's records refuse is sent nowhere. See the module docs.
#[tokio::test(flavor = "multi_thread")]
async fn a_handshake_this_endpoint_cannot_switch_is_sent_to_the_socket_that_completes_it() {
    let setup = "a deployed WEBSOCKET stage reached at this emulator's own endpoint";
    let emulator = emulator();
    let api = given_api(&emulator, setup).await;

    // Every row's session is held open to the end, so the ids they report are the ids of
    // connections that exist AT THE SAME TIME — which is what makes "its own session per
    // followed address" assertable.
    let mut sessions: Vec<ClientSocket> = Vec::new();
    let mut reported: BTreeSet<String> = BTreeSet::new();

    for row in ROWS {
        let case = row.case;
        let host = row.host(&api);
        let path = row.path(&api);
        let answer = handshake_at_the_service_endpoint(&emulator, &host, &path).await;

        assert_eq!(
            answer.status, SWITCH_ADDRESS,
            "case {case:?}: expected {SWITCH_ADDRESS} naming the socket that completes the \
             handshake, got {}",
            answer.summary()
        );
        assert_eq!(
            answer.accept, None,
            "case {case:?}: nothing was upgraded here, so no Sec-WebSocket-Accept is sent, got \
             {:?}",
            answer.accept
        );
        let owed = row.owed_location(&api);
        assert_eq!(
            answer.location.as_deref(),
            Some(owed.as_str()),
            "case {case:?}: expected the answered address {owed:?}, got {}",
            answer.summary()
        );
        assert!(
            message(&answer).contains(&api.authority),
            "case {case:?}: the answer must also say in words where this api is reached \
             ({:?}), got {}",
            api.authority,
            answer.summary()
        );

        // FOLLOW it, as a client library that honours the redirect statuses does: the address
        // is dialled as given and the handshake re-made there.
        let (authority, followed) = dialable(case, &owed);
        let mut session = handshake_at(case, &authority, &followed)
            .await
            .unwrap_or_else(|status| {
                panic!(
                    "case {case:?}: the address the answer named must complete the handshake, \
                     got {status}"
                )
            });

        // And the session is REAL: the route this frame selects answers it on that socket with
        // the connection's own id.
        let id = exchange(case, &mut session, WHOAMI)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the session must serve the frame its route selects, got no \
                     answer at all"
                )
            });
        assert!(
            !id.trim().is_empty(),
            "case {case:?}: expected the connection's own id from the route, got {id:?}"
        );
        assert!(
            reported.insert(id.clone()),
            "case {case:?}: every followed address must open its own connection, and {id:?} was \
             already held by one of {reported:?}"
        );
        sessions.push(session);
    }

    assert_eq!(
        (sessions.len(), reported.len()),
        (ROWS.len(), ROWS.len()),
        "every row must hold its own session at once, got {reported:?}"
    );

    // A stage the records serve nothing of keeps its refusal: nothing is sent on, because
    // there is nothing at the socket to send it to either.
    let refused = handshake_at_the_service_endpoint(
        &emulator,
        &format!("{}.execute-api.{REGION}.amazonaws.com", api.api_id),
        &format!("/{UNDEPLOYED_STAGE}"),
    )
    .await;
    assert_eq!(
        refused.status, FORBIDDEN,
        "a stage with no deployment released to it is refused, got {}",
        refused.summary()
    );
    assert_eq!(
        message(&refused),
        FORBIDDEN_MESSAGE,
        "that refusal carries the endpoint's own sentence, got {}",
        refused.summary()
    );
    assert_eq!(
        refused.location, None,
        "a refused handshake is sent nowhere, got {:?}",
        refused.location
    );

    // Releasing a deployment to that stage is what makes it serve: the same handshake is then
    // sent to the socket, which completes it.
    let (status, deployment) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{}/deployments", api.api_id),
        Some(json!({ "stageName": UNDEPLOYED_STAGE })),
    )
    .await;
    assert_eq!(
        status, 201,
        "CreateDeployment must answer 201, got {status} {deployment}"
    );
    let now_served = handshake_at_the_service_endpoint(
        &emulator,
        &format!("{}.execute-api.{REGION}.amazonaws.com", api.api_id),
        &format!("/{UNDEPLOYED_STAGE}"),
    )
    .await;
    assert_eq!(
        now_served.status, SWITCH_ADDRESS,
        "a stage with a deployment released to it is sent to the socket, got {}",
        now_served.summary()
    );
    assert_eq!(
        now_served.location.as_deref(),
        Some(format!("{WEBSOCKET_SCHEME}{}/{UNDEPLOYED_STAGE}", api.authority).as_str()),
        "that address is the api's announced socket with this stage appended, got {}",
        now_served.summary()
    );
}
