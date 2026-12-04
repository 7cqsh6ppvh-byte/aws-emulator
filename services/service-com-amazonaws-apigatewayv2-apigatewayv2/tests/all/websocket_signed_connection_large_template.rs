// SPDX-License-Identifier: CC0-1.0

//! A WEBSOCKET message served for a connection whose `$connect` route REQUIRED a credential,
//! by an integration whose mapping templates are LARGE — the two halves of one call, driven
//! over the api's own socket.
//!
//! The rule these rows assert, one level above the recorded case (one assumed-role session,
//! one template of one size):
//!
//! > The opening handshake is the only call a client of a WebSocket api signs, so the gateway
//! > resolves the principal that credential speaks for once and reports it on EVERY later call
//! > of that connection under `requestContext.identity` — `userArn` is "the Amazon Resource
//! > Name (ARN) of the effective user identified after authentication", which for a temporary
//! > credential is the assumed-role session's own ARN. A mapping template of the integration
//! > serving such a call reads that identity through `$context.identity.<member>` like any
//! > other value the gateway knows about the call, and the SIZE of the template changes
//! > nothing about it: a template the api HOLDS is a template its data plane RENDERS, up to
//! > and past the 300 KB API Gateway publishes as one template's quota, so a route whose
//! > request template is oversize answers exactly what its small-template twin answers.
//!
//! What is net-new here is the INTERSECTION of those two halves, which is where the recorded
//! case lives: the identity reference stands AFTER the template's bulk, in the integration's
//! REQUEST template (the one whose rendering decides the status, and so which integration
//! response is selected) as well as in the RESPONSE template the client reads back. A size
//! guard ahead of the renderer, or an identity never bound to the connection, each turns the
//! frame into the gateway's own error frame rather than the rendering — and either would be
//! read here as a difference from the small-template row of the same table.
//!
//! The halves on their own are owned elsewhere and not restated: which principal a presented
//! credential names is `websocket_connection_caller_identity.rs` (whose assumed-role session
//! is seeded through the token service's own state and reused here), the sizes and bulk forms
//! a template takes are `websocket_large_request_template.rs`, and which credential an
//! `AWS_IAM` route requires at all is `websocket_connect_iam_credential.rs`.
//!
//! The rows span what the rule generalises over: the request template's SIZE — a small one,
//! one exactly at the published quota, one a single character past it, one well past it — and
//! the FORM its bulk takes (a member of the rendered document, and the line comments a
//! generated template is padded with, which render nothing at all). Every row expects the same
//! rendered answer but for the route that served it.

use serde_json::{json, Value};

use crate::api_lifecycle::call;
use crate::http_api_backend_dispatch::{emulator_with_lambda, given_function};
use crate::websocket_connection_caller_identity::{
    connected, given_session, presenting, session_arn, ADMITS_THE_CONNECTION, SESSION_KEY_ID,
};
use crate::websocket_transport_data_plane::{
    create_api, create_integration, create_integration_response, create_route, create_stage,
    exchanged_reply, ClientSocket,
};

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// API Gateway's published quota for the size of ONE mapping template: 300 KB. A template at
/// that size is one the service stores and evaluates, so it is the size these rows are written
/// around rather than a refusal point.
const PUBLISHED_TEMPLATE_QUOTA_BYTES: usize = 300 * 1024;

/// What the bulk of a row's request template is.
#[derive(Debug, Clone, Copy)]
enum Bulk {
    /// A member of the document the template renders.
    Member,
    /// `## …` comment lines, which render nothing — the form a generated or heavily annotated
    /// template grows by.
    LineComments,
}

/// The members the request template of EVERY row renders, written once so no row can differ in
/// what the rendered document carries: the status a `MOCK` integration's call produces, read off
/// the member `statusCode` of what the template rendered to, and the caller identity beside it.
const EFFECTIVE_MEMBERS: &str = r#""statusCode": 200, "signer": "$context.identity.userArn""#;

/// The request template of one row: `pad_bytes` of bulk, then [`EFFECTIVE_MEMBERS`] — the status
/// and the caller identity read AFTER that bulk, so the rendering has a reference to resolve
/// past it.
///
/// It stays one JSON object whatever the bulk, because the status such a call produces is read
/// off what the template RENDERED to.
fn request_template(bulk: Bulk, pad_bytes: usize) -> String {
    match bulk {
        Bulk::Member => {
            let padding = "p".repeat(pad_bytes);
            format!(r#"{{"pad": "{padding}", {EFFECTIVE_MEMBERS}}}"#)
        }
        Bulk::LineComments => {
            // Comment LINES rather than one long comment: the recorded template is a run of
            // them followed by the single effective line.
            let line = "## vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv\n";
            let lines = pad_bytes.div_ceil(line.len());
            format!("{}{{{EFFECTIVE_MEMBERS}}}", line.repeat(lines))
        }
    }
}

/// The response template every row's integration renders for the client: the route that served
/// the call, the principal the gateway reports for it, and the marker the frame carried — so
/// every member of the answer is computed from the call rather than from the template's text.
const RESPONSE_TEMPLATE: &str = concat!(
    r#"{"route":"$context.routeKey","#,
    r#""signer":"$context.identity.userArn","#,
    r#""marker":$input.json('$.marker')}"#
);

/// One row: what it is called, what its request template's bulk is, and how many characters of
/// it the template carries.
struct Row {
    case: &'static str,
    bulk: Bulk,
    pad_bytes: usize,
}

#[tokio::test]
async fn a_signed_connections_frames_render_the_caller_identity_through_a_large_template() {
    let rows: &[Row] = &[
        Row {
            case: "a request template of a few hundred characters",
            bulk: Bulk::Member,
            pad_bytes: 256,
        },
        Row {
            case: "a request template at the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES,
        },
        Row {
            case: "a request template one character past the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 1,
        },
        Row {
            case: "a request template well past the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 64 * 1024,
        },
        Row {
            case: "a request template past the published quota padded with comment lines",
            bulk: Bulk::LineComments,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 1,
        },
    ];

    let case = "a signed connection whose routes carry large templates";
    let (emulator, engine) = emulator_with_lambda();
    // The assumed-role session the handshake below presents, recorded the way `sts:AssumeRole`
    // records one.
    given_session(&engine);

    let api = create_api(&emulator, case, "signed-large-templates").await;
    // `$connect` requires a credential of its caller — "AWS_IAM for using AWS IAM
    // permissions" — and the function behind it admits every connection request, so what the
    // connection is attributed to is the credential the handshake presented.
    let admits = given_function(
        &emulator,
        &engine,
        case,
        "websocket-admits-the-signed-connection",
        ADMITS_THE_CONNECTION,
    )
    .await;
    let connect = create_integration(
        &emulator,
        case,
        &api.api_id,
        json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": admits,
            "integrationMethod": "POST"
        }),
    )
    .await;
    let (status, route) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{}/routes", api.api_id),
        Some(json!({
            "routeKey": "$connect",
            "authorizationType": "AWS_IAM",
            "target": format!("integrations/{connect}")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute for $connect must answer 201, got {route}"
    );

    // One route per row, each keyed by its own action so the frame a row sends selects that
    // row's template, and each two-way so the client reads the rendering back.
    let route_keys: Vec<String> = (0..rows.len()).map(|at| format!("size-{at}")).collect();
    // How long each row's template really is, kept so a divergence below names the template it
    // was served by rather than the bulk the row asked for.
    let mut template_lengths: Vec<usize> = Vec::with_capacity(rows.len());
    for (row, route_key) in rows.iter().zip(&route_keys) {
        let template = request_template(row.bulk, row.pad_bytes);
        template_lengths.push(template.len());
        let integration = create_integration(
            &emulator,
            row.case,
            &api.api_id,
            json!({
                "integrationType": "MOCK",
                "requestTemplates": { "$default": template }
            }),
        )
        .await;
        // The template the api HOLDS is the one it was given, whatever its size: read back
        // before any frame is sent, so a row that diverges later is known to have been stored
        // intact.
        let (status, held) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{}/integrations/{integration}", api.api_id),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: GetIntegration must answer 200, got {held}",
            row.case
        );
        assert_eq!(
            held.pointer("/requestTemplates/$default")
                .and_then(Value::as_str),
            Some(template.as_str()),
            "case {:?}: expected the {}-character template stored intact, got {} characters",
            row.case,
            template.len(),
            held.pointer("/requestTemplates/$default")
                .and_then(Value::as_str)
                .map_or(0, str::len)
        );
        create_integration_response(
            &emulator,
            row.case,
            &api.api_id,
            &integration,
            json!({
                "integrationResponseKey": "$default",
                "responseTemplates": { "$default": RESPONSE_TEMPLATE }
            }),
        )
        .await;
        create_route(&emulator, row.case, &api.api_id, route_key, &integration, true).await;
    }
    create_stage(&emulator, case, &api.api_id, STAGE, true).await;

    let mut socket: ClientSocket = connected(
        case,
        &api.authority,
        STAGE,
        Some(presenting(SESSION_KEY_ID)),
    )
    .await
    .unwrap_or_else(|status| {
        panic!("case {case:?}: the signed handshake must be admitted, got {status}")
    });

    for ((row, route_key), template_length) in
        rows.iter().zip(&route_keys).zip(&template_lengths)
    {
        let marker = format!("marker-for-{route_key}");
        let frame = exchanged_reply(
            row.case,
            &mut socket,
            &json!({ "action": route_key, "marker": marker }).to_string(),
        )
        .await;
        let answered: Value = serde_json::from_str(&frame).unwrap_or_else(|error| {
            panic!(
                "case {:?}: expected the rendered response template, got {frame:?} ({error})",
                row.case
            )
        });
        assert_eq!(
            answered,
            json!({
                "route": route_key,
                "signer": session_arn(),
                "marker": marker,
            }),
            "case {:?}: a {template_length}-character request template of {:?} bulk must still \
             be rendered for a call attributed to the session that signed the handshake, got \
             {answered}",
            row.case,
            row.bulk
        );
    }
}
