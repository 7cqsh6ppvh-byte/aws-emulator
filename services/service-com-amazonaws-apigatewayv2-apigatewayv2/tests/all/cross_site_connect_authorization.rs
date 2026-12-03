// SPDX-License-Identifier: CC0-1.0

//! What a `$connect` route's authorization owes a handshake that arrives with the
//! browser-set fields saying a browser sent it from ANOTHER SITE.
//!
//! The rule these cases assert:
//!
//! > A route's authorization is decided by what the ROUTE declares and what the request
//! > carries, and by nothing else. The browser-set fields (`Origin`, `Sec-Fetch-Site`)
//! > decide only which seam of this service answers the handshake — the request's own
//! > operation, or the routing-error seam the front door leaves it to — so the answer a
//! > `$connect` route's authorization owes is the SAME for both: an `AWS_IAM` route reached
//! > with no credential at all is refused `403`
//! > `{"message":"Missing Authentication Token"}` however the
//! > handshake was labelled, and one that carries a credential is past that step either way.
//! > `Route$AuthorizationType` is "NONE for open access … AWS_IAM for using AWS IAM
//! > permissions" (`smithy_query(query="shape", shape="Route")`), which names no browser
//! > field, and a cross-site request to an api's endpoint is an ordinary request to that api.
//!
//! What a handshake this step LETS THROUGH earns here is the answer of the connection
//! request's own integration, and the `MOCK` integration every row's `$connect` route fronts
//! reaches no backend that could decide the connection, so the gateway answers `500`
//! `{"message":"Internal server error"}` (`websocket_transport_data_plane.rs` owns that
//! rule). So a `500` below means "this step let the handshake through", exactly as in
//! `websocket_connect_iam_credential.rs`, whose table this one varies the browser fields of.
//!
//! The rows span what the rule generalises over: the `AuthorizationType` the `$connect` route
//! declares, whether the handshake carries a credential, and which browser labelling it
//! carries (none at all, same-origin, cross-site, and a foreign `Origin` with no
//! classification) — the last two being the labellings that move the answer to the other
//! seam.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator, mock_integration, REGION};
use crate::websocket_handshake_data_plane::{message, send, Answer, CLIENT_KEY};

/// The status the gateway refuses a connection request whose credential did not admit it
/// with, and the sentence it words a request that presented NO credential at all in — which is
/// its own class, told apart from the `Forbidden` a refused credential earns.
const FORBIDDEN: u16 = 403;
const MISSING_TOKEN_MESSAGE: &str = "Missing Authentication Token";

/// The status and sentence a handshake this step LET THROUGH earns: see the module docs.
const LET_THROUGH: u16 = 500;
const LET_THROUGH_MESSAGE: &str = "Internal server error";

/// A successful upgrade, asserted ABSENT everywhere below.
const SWITCHING_PROTOCOLS: u16 = 101;

/// The stage every row deploys.
const STAGE: &str = "live";

/// A SigV4 `Authorization` field in the shape an authenticator reads one, with a credential
/// scope naming this plane's own signing name. The access key id names no credential of any
/// emulator: what these rows assert is that the credential STEP is reached, which
/// `websocket_connect_iam_credential.rs` owns the verdict of.
const SIGNED_FIELD: &str = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/eu-west-1/\
                            execute-api/aws4_request, SignedHeaders=host, Signature=00";

/// An origin that is not this emulator's, which is what makes a labelling cross-site.
const FOREIGN_ORIGIN: &str = "https://attacker.example";

/// Create a WEBSOCKET api whose `$connect` route declares `authorization_type` over a `MOCK`
/// integration, with [`STAGE`] and a deployment released to it, and answer the host of the
/// api's own default `execute-api` endpoint.
async fn deploy(emulator: &MultiServiceRouter, case: &str, authorization_type: &str) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "cross-site-connect",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {created}"
    );
    let api_id = as_str(&created, "apiId");
    let integration_id = mock_integration(emulator, case, &api_id).await;

    for route_key in ["$default", "$connect"] {
        let mut body = json!({
            "routeKey": route_key,
            "target": format!("integrations/{integration_id}")
        });
        if route_key == "$connect" {
            body["authorizationType"] = json!(authorization_type);
        }
        let (status, route) = call(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute {body} must answer 201, got {route}"
        );
        // Read the route back, so what the data plane decides from is the stored record.
        let route_id = as_str(&route, "routeId");
        let (status, fetched) = call(
            emulator,
            "GET",
            &format!("/v2/apis/{api_id}/routes/{route_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetRoute must answer 200, got {fetched}"
        );
        if route_key == "$connect" {
            assert_eq!(
                as_str(&fetched, "authorizationType"),
                authorization_type,
                "case {case:?}: the stored route must report its AuthorizationType, got {fetched}"
            );
        }
    }

    let (status, stage) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {stage}"
    );
    let (status, deployment) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({ "stageName": STAGE })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateDeployment must answer 201, got {deployment}"
    );

    format!("{api_id}.execute-api.{REGION}.amazonaws.com")
}

/// Send one RFC 6455 opening handshake to `host`'s stage, carrying `fields` beside the four
/// fields §4.1 requires.
async fn handshake(
    emulator: &MultiServiceRouter,
    host: &str,
    fields: &[(&str, &str)],
) -> Answer {
    let mut carried: Vec<(&str, &str)> = vec![
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-key", CLIENT_KEY),
        ("sec-websocket-version", "13"),
    ];
    carried.extend_from_slice(fields);
    send(emulator, host, "GET", &format!("/{STAGE}"), &carried).await
}

/// One browser labelling a handshake can carry.
struct Labelling {
    case: &'static str,
    fields: &'static [(&'static str, &'static str)],
}

/// Every labelling a handshake arrives with, including the two that leave the answer to the
/// routing-error seam (a cross-site classification, and a foreign origin with none).
const LABELLINGS: &[Labelling] = &[
    Labelling {
        case: "no browser fields at all",
        fields: &[],
    },
    Labelling {
        case: "a same-origin classification",
        fields: &[("sec-fetch-site", "same-origin")],
    },
    Labelling {
        case: "a cross-site classification",
        fields: &[("sec-fetch-site", "cross-site")],
    },
    Labelling {
        case: "a foreign origin with a cross-site classification",
        fields: &[
            ("origin", FOREIGN_ORIGIN),
            ("sec-fetch-site", "cross-site"),
        ],
    },
    Labelling {
        case: "a foreign origin and no classification",
        fields: &[("origin", FOREIGN_ORIGIN)],
    },
];

#[tokio::test]
async fn an_iam_connect_route_refuses_an_uncredentialed_handshake_however_it_is_labelled() {
    let emulator = emulator();
    let host = deploy(&emulator, "an AWS_IAM $connect route", "AWS_IAM").await;

    for labelling in LABELLINGS {
        let case = labelling.case;
        let answer = handshake(&emulator, &host, labelling.fields).await;
        assert_eq!(
            answer.status, FORBIDDEN,
            "case {case:?}: an AWS_IAM $connect route reached with no credential is refused \
             {FORBIDDEN} whichever seam answers, got {}",
            answer.summary()
        );
        assert_eq!(
            message(&answer),
            MISSING_TOKEN_MESSAGE,
            "case {case:?}: expected the {MISSING_TOKEN_MESSAGE:?} body, got {}",
            answer.summary()
        );
        assert_ne!(
            answer.status, SWITCHING_PROTOCOLS,
            "case {case:?}: a refused handshake is never upgraded, got {}",
            answer.summary()
        );
        assert_eq!(
            answer.accept, None,
            "case {case:?}: no upgrade happened, so no Sec-WebSocket-Accept is sent, got {:?}",
            answer.accept
        );
    }
}

#[tokio::test]
async fn a_credentialed_handshake_is_past_the_step_however_it_is_labelled() {
    let emulator = emulator();
    let host = deploy(&emulator, "an AWS_IAM $connect route", "AWS_IAM").await;

    for labelling in LABELLINGS {
        let case = labelling.case;
        let mut fields: Vec<(&str, &str)> = vec![("authorization", SIGNED_FIELD)];
        fields.extend_from_slice(labelling.fields);
        let answer = handshake(&emulator, &host, &fields).await;
        assert_eq!(
            answer.status, LET_THROUGH,
            "case {case:?}: a handshake carrying a credential is past the credential step \
             whichever seam answers, got {}",
            answer.summary()
        );
        assert_eq!(
            message(&answer),
            LET_THROUGH_MESSAGE,
            "case {case:?}: expected the {LET_THROUGH_MESSAGE:?} body, got {}",
            answer.summary()
        );
    }
}

#[tokio::test]
async fn an_open_access_connect_route_is_served_however_it_is_labelled() {
    let emulator = emulator();
    let host = deploy(&emulator, "a NONE $connect route", "NONE").await;

    for labelling in LABELLINGS {
        let case = labelling.case;
        let answer = handshake(&emulator, &host, labelling.fields).await;
        assert_eq!(
            answer.status, LET_THROUGH,
            "case {case:?}: a NONE $connect route is open access whichever seam answers, got {}",
            answer.summary()
        );
        assert_ne!(
            answer.status, FORBIDDEN,
            "case {case:?}: open access requires no credential, got {}",
            answer.summary()
        );
    }
}
