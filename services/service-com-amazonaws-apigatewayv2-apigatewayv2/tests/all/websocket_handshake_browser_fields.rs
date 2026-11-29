// SPDX-License-Identifier: CC0-1.0

//! What the ADDRESSING of an RFC 6455 opening handshake — the `Host` it names and the fields a
//! BROWSER sets on it — decides at the socket a WEBSOCKET api announces as its `ApiEndpoint`,
//! driven over a real connection to that address.
//!
//! RULE: **the handshake's own address is what the socket admits. A handshake carrying no
//! browser-set field is no browser's and is served; one whose `Origin` is the very address it
//! was made to — which is what a WebSocket client library sends, in the scheme the announced
//! URI carries or its plaintext twin — is this address's own origin and is served too, and from
//! there only the api's records decide it (the stage, the deployment released to that stage, the
//! `$connect` route's authorization and that route's integration). A handshake a browser made
//! from ANOTHER site is refused `403 {"message":"Forbidden"}` before any record of the api is
//! read, and one addressed by a `Host` no bind of this emulator answers is refused `421` — the
//! two readings a core HTTP listener makes for every request on one of its own ports, which a
//! native listener has to make itself.**
//!
//! Why the self-origin half: an address that refused every `Origin` would be unreachable for
//! every client library there is, because a WebSocket client states the address it dialled as
//! the `Origin` of its handshake — while a page served from another site states that site, which
//! is the one request this guard exists for (a handshake needs no CORS preflight, and the frames
//! it carries are ones the page may read). A WEBSOCKET api has no CORS surface of its own to
//! decide it with either: `CreateApi$CorsConfiguration` is "a CORS configuration. Supported only
//! for HTTP APIs".
//!
//! The rows span what the rule generalises over: a handshake carrying no browser-set field at
//! all, one whose `Origin` is the dialled address in each of the two schemes one socket serves,
//! one whose `Origin` names another site, the `null` origin a sandboxed document sends, each of
//! the browser's own `Sec-Fetch-Site` classifications (`same-origin`, `same-site`, `cross-site`,
//! `none`) beside each of those origins, a value no browser spells, and a classification carried
//! with no `Origin` at all — and, for the `Host`, the name a page that rebound its own DNS to
//! this address would send. Each row is driven against the configuration the recorded case used:
//! an api with ONE non-special two-way route over a MOCK integration and NO `$connect` route,
//! where nothing of the api can refuse the connection.
//!
//! What the api's records themselves answer a handshake — an undeployed stage, a stage the api
//! does not hold, a `$connect` route whose integration cannot decide — is
//! `websocket_transport_data_plane`'s subject; what is added here is that an address-bearing
//! handshake reaches those records at all, and that the connection it established is a REAL
//! one: its route replies with that connection's own id.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{call, emulator};
use crate::websocket_transport_data_plane::{
    create_integration, create_integration_response, create_route, create_selecting_api,
    create_stage, dial_loopback, exchange, Api, ClientSocket,
};

/// The status a completed handshake carries (RFC 6455 §4.1); the one this address answers a
/// handshake it does not serve — a stage it has no deployment for, and a browser's request from
/// another site; and the one it answers a `Host` no bind of this emulator answers.
const SWITCHING_PROTOCOLS: u16 = 101;
const FORBIDDEN: u16 = 403;
const MISDIRECTED_REQUEST: u16 = 421;

/// The status the gateway answers a connection request its api's own configuration cannot
/// serve, which is what the `$connect` case below reads.
const UNPLACEABLE: u16 = 500;

/// The stage the api deploys, and the route it holds: a NON-SPECIAL route key, selected by a
/// path into the message body, with no `$connect` and no `$disconnect` route beside it.
const STAGE: &str = "push";
const SELECTION_EXPRESSION: &str = "$request.body.op";
const ROUTE_KEY: &str = "whoami";

/// The message that selects that route, and the reply its integration response renders: the
/// CONNECTION's own id, which is how a client learns the id `$context.connectionId` names.
const WHOAMI: &str = r#"{"op":"whoami"}"#;
const CONNECTION_ID_TEMPLATE: &str = "$context.connectionId";

/// The `Sec-WebSocket-Key` every handshake below offers: the 16-byte nonce RFC 6455 §1.3
/// writes its own example with. The client library derives nothing from it but the accept
/// value it checks, so one value serves every row.
const CLIENT_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

/// An origin naming ANOTHER site, and the `null` origin a sandboxed document, a `file://` page
/// and some redirects send.
const FOREIGN_ORIGIN: &str = "https://another.example";
const NULL_ORIGIN: &str = "null";

/// A name a page could resolve to this very loopback address to reach the socket under a
/// `Host` of its own choosing, which is what the `Host` reading exists to refuse.
const REBOUND_HOST: &str = "shop.api.example.test";

/// One handshake's browser-set fields, owned because the rows that carry the dialled address as
/// their `Origin` only know it once the api announced it.
type Fields = Vec<(String, String)>;

/// `pairs` as the fields a handshake carries.
fn fields(pairs: &[(&str, &str)]) -> Fields {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect()
}

/// One row: the browser-set fields a handshake carries, and whether this address serves it.
struct Row {
    case: &'static str,
    carried: Fields,
    /// `None` for a handshake this address serves, and the status of the refusal otherwise.
    refused: Option<u16>,
}

/// The rows: every browser-set field combination a client or a page can arrive with, read
/// against `authority` — the address the api announced and every row dials.
fn rows(authority: &str) -> Vec<Row> {
    // What a WebSocket client library states about the address it dialled: that address, under
    // the scheme of the URI it was given. One announced socket serves both, so both spellings
    // name it.
    let secure = format!("https://{authority}");
    let plaintext = format!("http://{authority}");
    let served = |case: &'static str, carried: Fields| Row {
        case,
        carried,
        refused: None,
    };
    let refused = |case: &'static str, carried: Fields| Row {
        case,
        carried,
        refused: Some(FORBIDDEN),
    };
    vec![
        served("a client that sets no browser field at all", fields(&[])),
        served(
            "the origin a client library states about the wss:// address it dialled",
            fields(&[("origin", secure.as_str())]),
        ),
        served(
            "the origin a client library states about the ws:// address it dialled",
            fields(&[("origin", plaintext.as_str())]),
        ),
        served(
            "the dialled origin classified same-origin",
            fields(&[("origin", secure.as_str()), ("sec-fetch-site", "same-origin")]),
        ),
        served(
            "the dialled origin classified none, as a document the user opened sends it",
            fields(&[("origin", secure.as_str()), ("sec-fetch-site", "none")]),
        ),
        served(
            "the dialled origin the browser nonetheless classified same-site",
            fields(&[("origin", secure.as_str()), ("sec-fetch-site", "same-site")]),
        ),
        served(
            "the dialled origin the browser nonetheless classified cross-site",
            fields(&[("origin", secure.as_str()), ("sec-fetch-site", "cross-site")]),
        ),
        refused(
            "an origin naming another site, with no Sec-Fetch-Site",
            fields(&[("origin", FOREIGN_ORIGIN)]),
        ),
        refused(
            "another site's origin with the browser's own cross-site classification",
            fields(&[
                ("origin", FOREIGN_ORIGIN),
                ("sec-fetch-site", "cross-site"),
            ]),
        ),
        refused(
            "another site's origin classified same-site",
            fields(&[("origin", FOREIGN_ORIGIN), ("sec-fetch-site", "same-site")]),
        ),
        // The browser's own classification is the unforgeable one, so a document it calls
        // same-origin is served whatever origin it names — and a classification no browser
        // spells is read by nothing and refused.
        served(
            "another site's origin the browser itself classified same-origin",
            fields(&[
                ("origin", FOREIGN_ORIGIN),
                ("sec-fetch-site", "same-origin"),
            ]),
        ),
        refused(
            "the dialled origin with a Sec-Fetch-Site no browser spells",
            fields(&[
                ("origin", secure.as_str()),
                ("sec-fetch-site", "not-a-classification"),
            ]),
        ),
        refused(
            "the null origin a sandboxed document sends",
            fields(&[("origin", NULL_ORIGIN), ("sec-fetch-site", "cross-site")]),
        ),
        refused(
            "a cross-site classification carried with no origin at all",
            fields(&[("sec-fetch-site", "cross-site")]),
        ),
    ]
}

/// Open an RFC 6455 handshake against `path` of the api's announced socket, addressed by `host`
/// and carrying `carried` beside the fields the protocol itself requires, as a client library
/// does: the established socket, or the status the refusal carried.
async fn handshake_carrying(
    case: &str,
    authority: &str,
    host: &str,
    path: &str,
    carried: &Fields,
) -> Result<ClientSocket, u16> {
    let stream = dial_loopback(case, authority).await.unwrap_or_else(|error| {
        panic!("case {case:?}: the announced socket {authority:?} must accept a connection: {error}")
    });
    // The RFC 6455 §4.1 fields are written field by field, because the fields these rows differ
    // along are ones no client library sends for a case to choose: a page's `Origin` and
    // `Sec-Fetch-Site` are the browser's own, the `Host` is the name the client resolved, and a
    // row that carries none of them has to carry none.
    let mut builder = http::Request::builder()
        .uri(format!("ws://{authority}{path}"))
        .header("host", host)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", CLIENT_KEY);
    for (name, value) in carried {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let request = builder
        .body(())
        .unwrap_or_else(|error| panic!("case {case:?}: the handshake request must build: {error}"));
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((socket, response)) => {
            assert_eq!(
                response.status().as_u16(),
                SWITCHING_PROTOCOLS,
                "case {case:?}: a completed handshake must answer {SWITCHING_PROTOCOLS}, got {}",
                response.status()
            );
            Ok(socket)
        }
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(error) => panic!("case {case:?}: the handshake failed before any answer: {error}"),
    }
}

/// The connection the established socket carries, as the api itself reports it: the route's
/// selected integration response renders `$context.connectionId`, so a reply proves both that
/// the frame was dispatched and which connection served it.
async fn reported_connection_id(case: &str, socket: &mut ClientSocket) -> String {
    let connection_id = exchange(case, socket, WHOAMI).await.unwrap_or_else(|| {
        panic!("case {case:?}: the route must reply with the connection's own id, got nothing")
    });
    assert!(
        !connection_id.is_empty(),
        "case {case:?}: expected the connection's own id, got {connection_id:?}"
    );
    connection_id
}

/// The api every case below drives: one TWO-WAY route over a MOCK integration whose selected
/// integration response renders the connection's own id, and NO `$connect` route — the
/// configuration a client that follows the documented minimum builds.
async fn given_api(emulator: &MultiServiceRouter, case: &str, name: &str, deploy: bool) -> Api {
    let api = create_selecting_api(emulator, case, name, SELECTION_EXPRESSION).await;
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
    create_stage(emulator, case, &api.api_id, STAGE, deploy).await;
    api
}

/// Release a deployment to the api's stage, as a client does once the stage exists.
async fn deploy(emulator: &MultiServiceRouter, case: &str, api_id: &str) {
    let (status, deployment) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({ "stageName": STAGE })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateDeployment must answer 201, got {status} {deployment}"
    );
}

/// RULE: the handshake's own address is what the socket admits — a client that states the
/// address it dialled (and one that states nothing) reaches the api's records and upgrades,
/// while a browser's handshake from another site is refused `403` before any record is read.
/// Every served row's connection is a real one: its route replies with that connection's own id,
/// distinct across the sockets held open at once.
#[tokio::test(flavor = "multi_thread")]
async fn the_handshakes_own_address_decides_and_the_apis_records_decide_the_rest() {
    let setup = "a deployed WEBSOCKET stage whose only route is a non-special MOCK route";
    let emulator = emulator();
    let api = given_api(&emulator, setup, "browser-fields-handshake", true).await;

    // Every served row's socket is kept open to the end: the ids the rows read are the ids of
    // connections that exist AT THE SAME TIME, which is what makes "distinct per socket"
    // assertable.
    let mut carried_sockets: Vec<ClientSocket> = Vec::new();
    let mut ids: BTreeSet<String> = BTreeSet::new();
    let mut served = 0usize;
    let path = format!("/{STAGE}");
    for row in rows(&api.authority) {
        let case = row.case;
        let answered =
            handshake_carrying(case, &api.authority, &api.authority, &path, &row.carried).await;
        match row.refused {
            Some(status) => assert_eq!(
                answered.err(),
                Some(status),
                "case {case:?}: expected this address's own {status}, got a completed handshake"
            ),
            None => {
                let mut socket = answered.unwrap_or_else(|status| {
                    panic!(
                        "case {case:?}: nothing of this api refuses the connection, so the \
                         handshake must be answered {SWITCHING_PROTOCOLS}, got {status}"
                    )
                });
                let connection_id = reported_connection_id(case, &mut socket).await;
                assert!(
                    ids.insert(connection_id.clone()),
                    "case {case:?}: expected an id no other live connection carries, got \
                     {connection_id:?} among {ids:?}"
                );
                carried_sockets.push(socket);
                served += 1;
            }
        }
    }
    assert_eq!(
        ids.len(),
        served,
        "expected one distinct connection per served row, got {ids:?}"
    );
}

/// RULE: a handshake addressed by a `Host` no bind of this emulator answers is refused `421`,
/// the same reading a core HTTP listener makes — the guard against a page that resolved a name
/// of its own to this address. On a wildcard bind the operator exposed the port deliberately
/// and no single address names it, so there every `Host` is served.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_no_bind_of_this_emulator_answers_is_refused() {
    let setup = "a deployed WEBSOCKET stage addressed by a host of the client's own choosing";
    let emulator = emulator();
    let api = given_api(&emulator, setup, "browser-fields-host", true).await;

    // What the bind this process runs under says about the reading: the same question the guard
    // asks, so the row states the answer that bind owes rather than one spelled out here.
    let confined = ::emulator_server::bind_address_from_env()
        .is_ok_and(|bound: std::net::IpAddr| !bound.is_unspecified());
    let path = format!("/{STAGE}");
    let case = "a handshake addressed by a name resolved to this loopback address";
    let answered =
        handshake_carrying(case, &api.authority, REBOUND_HOST, &path, &fields(&[])).await;
    if confined {
        assert_eq!(
            answered.err(),
            Some(MISDIRECTED_REQUEST),
            "case {case:?}: a confined bind must refuse the host it was not bound on"
        );
    } else {
        let mut socket = answered.unwrap_or_else(|status| {
            panic!("case {case:?}: a wildcard bind serves every host, got {status}")
        });
        let _id = reported_connection_id(case, &mut socket).await;
    }

    // The address the api announced is served either way, which is what shows the row above
    // turned on the `Host` and on nothing else.
    let case = "the same handshake addressed by the announced address";
    let mut socket = handshake_carrying(case, &api.authority, &api.authority, &path, &fields(&[]))
        .await
        .unwrap_or_else(|status| {
            panic!("case {case:?}: the announced address must be served, got {status}")
        });
    let _id = reported_connection_id(case, &mut socket).await;
}

/// RULE: past the handshake's own address it is the api's RECORDS that answer it, and they
/// answer a handshake stating the dialled origin exactly as one stating nothing — an undeployed
/// stage and a stage the api does not hold are refused `403` either way, and both are answered
/// `101` once the stage has a deployment.
#[tokio::test(flavor = "multi_thread")]
async fn the_apis_records_answer_the_handshake_an_address_bearing_client_makes() {
    let setup = "a WEBSOCKET api whose stage has no deployment released to it";
    let emulator = emulator();
    let api = given_api(&emulator, setup, "browser-fields-records", false).await;

    // The field sets this address serves: none at all, and the origin a client library states
    // about the very address it dialled, with and without the browser's own classification.
    let secure = format!("https://{}", api.authority);
    let carried_sets = [
        ("no browser-set field", fields(&[])),
        (
            "the dialled origin",
            fields(&[("origin", secure.as_str())]),
        ),
        (
            "the dialled origin classified same-origin",
            fields(&[("origin", secure.as_str()), ("sec-fetch-site", "same-origin")]),
        ),
    ];

    // The paths the rule is read over: the stage the api holds (which has no deployment yet)
    // and a stage name it does not hold at all.
    let absent_stage = "no-such-stage";
    for (label, carried) in &carried_sets {
        for (what, path) in [
            ("a stage with no deployment", format!("/{STAGE}")),
            ("a stage the api does not hold", format!("/{absent_stage}")),
        ] {
            let case = format!("{what}, carrying {label}");
            let answered =
                handshake_carrying(&case, &api.authority, &api.authority, &path, carried).await;
            assert_eq!(
                answered.err(),
                Some(FORBIDDEN),
                "case {case:?}: expected the address's own {FORBIDDEN} for a stage it does not \
                 serve, got a completed handshake"
            );
        }
    }

    // The ONE record that was missing, written: every one of those handshakes now upgrades.
    deploy(&emulator, setup, &api.api_id).await;
    let path = format!("/{STAGE}");
    for (label, carried) in &carried_sets {
        let case = format!("the stage once deployed, carrying {label}");
        let mut socket = handshake_carrying(&case, &api.authority, &api.authority, &path, carried)
            .await
            .unwrap_or_else(|status| {
                panic!(
                    "case {case:?}: a deployed stage with no $connect route must be answered \
                     {SWITCHING_PROTOCOLS}, got {status}"
                )
            });
        let _id = reported_connection_id(&case, &mut socket).await;
    }
}

/// The `$connect` route's own decision is what a handshake stating the dialled origin reads: a
/// route bound to the loopback integration type invokes no backend, so nothing decides the
/// connection request and the gateway answers its own `500` — the refusal is the api's
/// configuration's, reached past the handshake's address.
#[tokio::test(flavor = "multi_thread")]
async fn a_connect_route_that_decides_nothing_is_the_refusal_an_address_bearing_handshake_reads() {
    let setup = "a $connect route bound to a MOCK integration";
    let emulator = emulator();
    let api = given_api(&emulator, setup, "browser-fields-connect", false).await;
    let connect = create_integration(
        &emulator,
        setup,
        &api.api_id,
        json!({
            "integrationType": "MOCK",
            "requestTemplates": { "$default": "{\"statusCode\": 200}" }
        }),
    )
    .await;
    create_route(&emulator, setup, &api.api_id, "$connect", &connect, false).await;
    deploy(&emulator, setup, &api.api_id).await;

    let carried = fields(&[
        ("origin", format!("https://{}", api.authority).as_str()),
        ("sec-fetch-site", "same-origin"),
    ]);
    let case = "a $connect route nothing can decide, reached by a client stating its address";
    let answered = handshake_carrying(
        case,
        &api.authority,
        &api.authority,
        &format!("/{STAGE}"),
        &carried,
    )
    .await;
    assert_eq!(
        answered.err(),
        Some(UNPLACEABLE),
        "case {case:?}: expected the gateway's own {UNPLACEABLE} for a connection request \
         nothing decided, got a completed handshake"
    );
}

/// The api is reported as created with the endpoint these cases dial, so a row that fails has
/// not merely dialled the wrong address: the value asserted on is the one `GetApi` reports.
#[tokio::test]
async fn the_dialled_address_is_the_one_the_api_reports() {
    let case = "the announced ApiEndpoint of a WEBSOCKET api";
    let emulator = emulator();
    let api = given_api(&emulator, case, "browser-fields-endpoint", true).await;
    let (status, fetched) = call(&emulator, "GET", &format!("/v2/apis/{}", api.api_id), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi must answer 200, got {status} {fetched}"
    );
    assert_eq!(
        fetched.get("apiEndpoint").and_then(Value::as_str),
        Some(format!("wss://{}", api.authority).as_str()),
        "case {case:?}: expected the socket these cases dial to be the announced endpoint, got \
         {fetched}"
    );
}
