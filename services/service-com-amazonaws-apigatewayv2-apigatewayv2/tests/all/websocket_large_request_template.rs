// SPDX-License-Identifier: CC0-1.0

//! A WEBSOCKET route whose integration carries a LARGE mapping template, driven over the
//! api's own socket.
//!
//! The rule these rows assert, one level above the recorded case (one template, one size):
//!
//! > A mapping template an api's integration HOLDS is a template that api's data plane
//! > RENDERS: neither the size of the template nor a part of it that renders nothing is a
//! > reason for the call it keys to be refused, up to and past the 300 KB API Gateway
//! > publishes as one template's quota — a template at that size is one the service stores and
//! > evaluates. So a frame whose route's integration keys a large request template is answered
//! > with that template rendered against the call, exactly as the same route with a small one
//! > is, and the references in it resolve to the same values wherever in the template they
//! > stand.
//!
//! A COMMENT is the part that renders nothing: `## …` to the end of its line and `#* … *#` are
//! what the language states a comment with, and both render as nothing at all — which is also
//! how a template is padded without changing the document it renders.
//!
//! What this is NOT about is the shape of the rendering, which `websocket_call_context.rs`
//! owns (every `$context` member a template reads) and `websocket_transport_data_plane.rs`
//! owns (how a `MOCK` integration's reply is selected): the rows here differ ONLY in the
//! template's size and in the form its bulk takes, and each one asserts the same rendered
//! answer.
//!
//! The rows span what the rule generalises over: the template's SIZE — a small one, one just
//! under the published quota, one exactly at it, one just past it, and one well past it — and
//! the FORM the bulk takes (a member of the rendered document, a line comment, a block
//! comment), with the reference the rendering has to resolve standing AFTER that bulk, which
//! is where a bound on the rendered body shows up at all.

use serde_json::{json, Value};

use crate::api_lifecycle::emulator;
use crate::websocket_transport_data_plane::{
    create_api, create_integration, create_integration_response, create_route, create_stage,
    exchanged_reply, handshake_at, ClientSocket,
};

/// The stage this api is deployed to.
const STAGE: &str = "live";

/// API Gateway's published quota for one mapping template's size: 300 KB. A template at this
/// size is one the service accepts and evaluates, so it is the size the rows below are
/// written around rather than a refusal point.
const PUBLISHED_TEMPLATE_QUOTA_BYTES: usize = 300 * 1024;

/// What the bulk of a row's template is.
#[derive(Debug, Clone, Copy)]
enum Bulk {
    /// A member of the document the template renders.
    Member,
    /// A `## …` comment, which renders nothing.
    LineComment,
    /// A `#* … *#` comment, which renders nothing.
    BlockComment,
}

/// The request template of one row: the `statusCode` a `MOCK` integration's request template
/// names, `pad_bytes` of bulk before it, and the reference the rendering has to resolve LAST —
/// so a rendering bounded by the bulk already read is refused rather than answered.
///
/// It stays one JSON object whatever the bulk, because the status a `MOCK` integration's call
/// produces is read off the member `statusCode` of what the template RENDERED to.
fn request_template(bulk: Bulk, pad_bytes: usize) -> String {
    let padding = "p".repeat(pad_bytes);
    let body = r#""statusCode": 200, "echo": $input.json('$.marker')"#;
    match bulk {
        Bulk::Member => format!("{{\"pad\": \"{padding}\", {body}}}"),
        Bulk::LineComment => format!("## {padding}\n{{{body}}}"),
        Bulk::BlockComment => format!("#* {padding} *#{{{body}}}"),
    }
}

/// The response template every row's integration renders for the client: the route that served
/// the call, and the marker the frame carried — so the frame read back is computed from the
/// call rather than from the template's own text.
const RESPONSE_TEMPLATE: &str =
    r#"{"route":"$context.routeKey","marker":$input.json('$.marker')}"#;

/// One row: what it is called, what its template's bulk is, and how many characters of it the
/// template carries.
struct Row {
    case: &'static str,
    bulk: Bulk,
    pad_bytes: usize,
}

#[tokio::test]
async fn a_routes_large_request_template_is_still_rendered_for_the_call() {
    let rows: &[Row] = &[
        Row {
            case: "a template of a few hundred characters",
            bulk: Bulk::Member,
            pad_bytes: 256,
        },
        Row {
            case: "a template just under the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES - 1,
        },
        Row {
            case: "a template at the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES,
        },
        Row {
            case: "a template one character past the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 1,
        },
        Row {
            case: "a template well past the published quota",
            bulk: Bulk::Member,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 64 * 1024,
        },
        Row {
            case: "a small template whose bulk is a line comment",
            bulk: Bulk::LineComment,
            pad_bytes: 256,
        },
        Row {
            case: "a template past the published quota whose bulk is a line comment",
            bulk: Bulk::LineComment,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 1,
        },
        Row {
            case: "a template past the published quota whose bulk is a block comment",
            bulk: Bulk::BlockComment,
            pad_bytes: PUBLISHED_TEMPLATE_QUOTA_BYTES + 1,
        },
    ];

    let emulator = emulator();
    let api = create_api(&emulator, "large request templates", "large-templates").await;
    // One route per row, each keyed by the row's own action so the frame a row sends selects
    // that row's template, and each two-way so the client reads the rendering back.
    let route_keys: Vec<String> = (0..rows.len()).map(|at| format!("size-{at}")).collect();
    for (row, route_key) in rows.iter().zip(&route_keys) {
        let integration = create_integration(
            &emulator,
            row.case,
            &api.api_id,
            json!({
                "integrationType": "MOCK",
                "requestTemplates": { "$default": request_template(row.bulk, row.pad_bytes) }
            }),
        )
        .await;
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
        create_route(
            &emulator,
            row.case,
            &api.api_id,
            route_key,
            &integration,
            true,
        )
        .await;
    }
    create_stage(&emulator, "large request templates", &api.api_id, STAGE, true).await;

    let mut socket: ClientSocket =
        handshake_at("large request templates", &api.authority, &format!("/{STAGE}"))
            .await
            .unwrap_or_else(|status| {
                panic!("the handshake to the deployed stage must complete, got {status}")
            });

    for (row, route_key) in rows.iter().zip(&route_keys) {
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
            json!({ "route": route_key, "marker": marker }),
            "case {:?}: a request template of {} characters of {:?} must still be rendered, so \
             the route answers the call's own values, got {answered}",
            row.case,
            row.pad_bytes,
            row.bulk
        );
    }
}
