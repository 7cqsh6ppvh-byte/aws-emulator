// SPDX-License-Identifier: CC0-1.0

//! WHICH AUTHORITY the integration request of an HTTP endpoint integration is addressed by:
//! the `Host` header the backend receives.
//!
//! RULE: an integration that names an HTTP endpoint — `IntegrationType` `HTTP`, "for
//! integrating the API method request with an HTTP backend", and `HTTP_PROXY`, the same
//! backend "with the client request passed through as-is" — makes its integration request at
//! the endpoint `Integration$uri` names, so the request carries THAT endpoint's whole
//! authority as its `Host`: the host the `uri` spells and, whenever the `uri` names one, the
//! port beside it. The authority a CLIENT of the api addressed is not what the backend is
//! addressed by, and so does not travel.
//!
//! The rows differ along what the rule generalises over: the FORM of the authority the `uri`
//! names (a DNS name, a DNS name with a port, a loopback address with the kind of port an
//! endpoint this emulator publishes answers on, and an IPv6 literal in brackets with a port),
//! the integration TYPE the rule is stated for (`HTTP_PROXY`, whose answer is the backend's
//! own, and `HTTP`, whose answer the integration's own responses map), and the SCHEME the
//! `uri` is written in. Every row's expected value is read off the `uri` under test, never off
//! a recorded one: a port is part of an authority, so an authority spelled with one is
//! forwarded with it.
//!
//! Each row is read back through the BACKEND's own two readings of the request it answered —
//! the `host` header among its method request's parameters and `$context.domainName`, "the
//! full domain name used to invoke the API" — so a row whose request never reached the
//! backend, or reached it under the caller's own authority, fails here.

use serde_json::{json, Value};

use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};

/// The Region every endpoint host below is spelled in; any Region is served.
const REGION: &str = "us-east-1";

/// The stage the front api is deployed to, and the one the backend api is deployed to.
///
/// The backend's stage and route are `pub(crate)` for the sibling
/// `http_endpoint_integration_stated_host` suite, which addresses this same reporting
/// backend: one backend api reports the authority it was addressed by for both suites.
const FRONT_STAGE: &str = "live";
pub(crate) const BACKEND_STAGE: &str = "back";

/// The resource the backend api carries its one reporting `GET` on.
pub(crate) const BACKEND_ROUTE: &str = "seen";

/// The `execute-api` endpoint host of an api, which is the address its deployed stage is
/// reached by: `https://{rest-api-id}.execute-api.{region}.amazonaws.com`
/// (`RestApi$disableExecuteApiEndpoint`).
fn api_host(api: &str) -> String {
    format!("{api}.execute-api.{REGION}.amazonaws.com")
}

/// The BACKEND api: one `MOCK` `GET` whose integration response reports, twice over, the
/// authority the request it answered was addressed by — the `host` parameter of its own
/// method request and the `$context.domainName` of the call. As the api id.
///
/// `pub(crate)` for the sibling `http_endpoint_integration_stated_host` suite, which asks
/// the same backend what authority it was addressed by.
pub(crate) async fn reporting_backend(gateway: &Gateway) -> String {
    let (api, root) = create_api(gateway, "forwarded-host-backend").await;
    let resource = resource_under(gateway, &api, &root, BACKEND_ROUTE).await;
    put_method(
        gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    put_integration(
        gateway,
        &api,
        &resource,
        "GET",
        json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
        }),
    )
    .await;
    method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
    integration_response(
        gateway,
        &api,
        &resource,
        "GET",
        "200",
        json!({
            "selectionPattern": "",
            "responseTemplates": {
                "application/json": concat!(
                    r#"{"host":"$input.params('host')","#,
                    r#""domainName":"$context.domainName"}"#,
                ),
            },
        }),
    )
    .await;
    deploy(gateway, &api, BACKEND_STAGE).await;
    api
}

/// One row: the endpoint an integration's `uri` names, and how it names it.
struct Row {
    /// What this row is about.
    case: &'static str,
    /// The resource of the front api this row's method sits on, which is also the path a
    /// client reaches it at within the stage.
    path_part: &'static str,
    /// The `IntegrationType` the row's integration is of.
    integration_type: &'static str,
    /// The scheme the `uri` is written in.
    scheme: &'static str,
    /// The authority the `uri` names, which is what the backend has to be addressed by.
    authority: String,
    /// The path the `uri` addresses the backend's deployed method at, within that authority.
    target: String,
}

/// Whether the row's integration answers with the backend's own response, which decides
/// whether the front api needs responses of its own to map that answer with.
fn passes_through(row: &Row) -> bool {
    row.integration_type == "HTTP_PROXY"
}

/// The FRONT api: one `GET` per row, each an integration naming that row's endpoint. As the
/// api id.
///
/// A row whose integration MAPS the backend's answer carries the responses that mapping
/// needs, rendering the backend's own body onward (`$input.body`), so every row answers the
/// client with what the backend reported whichever type it is.
async fn forwarding_front(gateway: &Gateway, rows: &[Row]) -> String {
    let (api, root) = create_api(gateway, "forwarded-host-front").await;
    for row in rows {
        let resource = resource_under(gateway, &api, &root, row.path_part).await;
        put_method(
            gateway,
            &api,
            &resource,
            "GET",
            json!({ "authorizationType": "NONE" }),
        )
        .await;
        put_integration(
            gateway,
            &api,
            &resource,
            "GET",
            json!({
                "type": row.integration_type,
                "httpMethod": "GET",
                "uri": format!(
                    "{scheme}://{authority}{target}",
                    scheme = row.scheme,
                    authority = row.authority,
                    target = row.target,
                ),
            }),
        )
        .await;
        if !passes_through(row) {
            method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
            integration_response(
                gateway,
                &api,
                &resource,
                "GET",
                "200",
                json!({
                    "selectionPattern": "",
                    "responseTemplates": { "application/json": "$input.body" },
                }),
            )
            .await;
        }
    }
    deploy(gateway, &api, FRONT_STAGE).await;
    api
}

/// The rows: one endpoint spelling per form the rule generalises over, each naming the
/// backend's deployed method — by that api's own `execute-api` host, or at an arbitrary
/// authority through the prefixed path addressing this emulator also serves a stage at.
fn rows(backend: &str) -> Vec<Row> {
    let endpoint = api_host(backend);
    let on_the_stage = format!("/{BACKEND_STAGE}/{BACKEND_ROUTE}");
    let local = format!("/_aws/execute-api/{backend}{on_the_stage}");
    vec![
        Row {
            case: "the backend endpoint's own host, which names no port",
            path_part: "plain",
            integration_type: "HTTP_PROXY",
            scheme: "https",
            authority: endpoint.clone(),
            target: on_the_stage.clone(),
        },
        Row {
            case: "the same endpoint named with a port of its own",
            path_part: "ported",
            integration_type: "HTTP_PROXY",
            scheme: "https",
            authority: format!("{endpoint}:8443"),
            target: on_the_stage.clone(),
        },
        Row {
            case: "a loopback address and the kind of port a published endpoint answers on",
            path_part: "loopback",
            integration_type: "HTTP_PROXY",
            scheme: "https",
            authority: "127.0.0.1:36711".to_string(),
            target: local.clone(),
        },
        Row {
            case: "an IPv6 literal in brackets, beside its port",
            path_part: "bracketed",
            integration_type: "HTTP_PROXY",
            scheme: "https",
            authority: "[::1]:40127".to_string(),
            target: local.clone(),
        },
        Row {
            case: "an endpoint named over http, with a port of its own",
            path_part: "plain-scheme",
            integration_type: "HTTP_PROXY",
            scheme: "http",
            authority: format!("{endpoint}:8080"),
            target: on_the_stage.clone(),
        },
        Row {
            case: "a standard HTTP integration at an endpoint naming no port",
            path_part: "mapped",
            integration_type: "HTTP",
            scheme: "https",
            authority: endpoint.clone(),
            target: on_the_stage.clone(),
        },
        Row {
            case: "a standard HTTP integration at an endpoint with a port of its own",
            path_part: "mapped-ported",
            integration_type: "HTTP",
            scheme: "https",
            authority: format!("{endpoint}:8443"),
            target: on_the_stage,
        },
    ]
}

/// The `member` of an answered body, as text.
///
/// `pub(crate)` for the sibling `http_endpoint_integration_stated_host` suite, which reads
/// the same reporting backend's body.
pub(crate) fn member(case: &str, body: &str, member: &str) -> String {
    let document: Value = serde_json::from_str(body).unwrap_or_else(|error| {
        panic!("case {case:?}: expected a JSON body, got {body:?} ({error})")
    });
    document
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member:?} member, got {body:?}"))
        .to_string()
}

#[tokio::test]
async fn an_http_endpoint_integration_addresses_the_backend_by_the_uris_whole_authority() {
    let gateway = Gateway::new();
    let backend = reporting_backend(&gateway).await;
    let rows = rows(&backend);
    let front = forwarding_front(&gateway, &rows).await;
    // The authority the CLIENT addresses, which is the one that must NOT travel onward.
    let called_at = api_host(&front);

    for row in &rows {
        let answered = invoke(
            &gateway,
            &front,
            "GET",
            &format!("/{FRONT_STAGE}/{}", row.path_part),
            &[],
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {:?}: expected the front stage to serve the call through its integration, \
             got {} with {:?}",
            row.case, answered.status, answered.body
        );
        for reported in ["host", "domainName"] {
            let seen = member(row.case, &answered.body, reported);
            assert_eq!(
                seen, row.authority,
                "case {:?}: expected the backend's {reported} to be the integration uri's \
                 authority {:?}, got {seen:?}",
                row.case, row.authority
            );
            assert_ne!(
                seen, called_at,
                "case {:?}: expected the authority the caller addressed not to travel onward, \
                 got {seen:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn the_port_an_integration_uri_names_is_part_of_the_authority_the_backend_is_addressed_by()
{
    let gateway = Gateway::new();
    let backend = reporting_backend(&gateway).await;
    // One endpoint, named twice: once bare and once with a port beside it. The only
    // difference between the two integrations is that port, so what the backend reports has
    // to differ by exactly it — a forwarded authority that dropped the port would make the
    // two rows report the same address.
    let endpoint = api_host(&backend);
    let on_the_stage = format!("/{BACKEND_STAGE}/{BACKEND_ROUTE}");
    let paired = vec![
        Row {
            case: "the endpoint named bare",
            path_part: "bare",
            integration_type: "HTTP_PROXY",
            scheme: "https",
            authority: endpoint.clone(),
            target: on_the_stage.clone(),
        },
        Row {
            case: "the same endpoint named with a port",
            path_part: "with-port",
            integration_type: "HTTP_PROXY",
            scheme: "https",
            authority: format!("{endpoint}:9443"),
            target: on_the_stage,
        },
    ];
    let front = forwarding_front(&gateway, &paired).await;

    let mut reported: Vec<String> = Vec::new();
    for row in &paired {
        let answered = invoke(
            &gateway,
            &front,
            "GET",
            &format!("/{FRONT_STAGE}/{}", row.path_part),
            &[],
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {:?}: expected the front stage to serve the call through its integration, \
             got {} with {:?}",
            row.case, answered.status, answered.body
        );
        reported.push(member(row.case, &answered.body, "host"));
    }
    assert_eq!(
        reported,
        vec![endpoint.clone(), format!("{endpoint}:9443")],
        "case \"one endpoint named bare and with a port\": expected each integration to \
         address the backend by its own uri's authority, got {reported:?}"
    );
}
