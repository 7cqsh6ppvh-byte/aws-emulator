// SPDX-License-Identifier: CC0-1.0

//! WHICH VALUE an HTTP endpoint integration's request STATES as the endpoint it addresses:
//! the `Host` the backend receives, for every form the integration `uri`'s authority can be
//! written in.
//!
//! RULE: an integration naming an HTTP endpoint — `IntegrationType` `HTTP`, "for integrating
//! the API method request with an HTTP backend", and `HTTP_PROXY`, the same backend "with the
//! client request passed through as-is" — makes its integration request at the endpoint
//! `Integration$uri` names, so the request states THAT endpoint's authority as its `Host`,
//! exactly as a client dialling the same URL would: the host the `uri` spells, and the port
//! beside it whenever the `uri` names one the scheme does not already default to. Two things
//! the `uri`'s authority may carry are not part of that value — the userinfo, which the field
//! excludes, and a port that IS the scheme's default, which the URL is equivalent without
//! (RFC 9110 sections 4.2.3 and 7.2) — and the authority a CLIENT of the api addressed is not
//! part of it either.
//!
//! The sibling `http_endpoint_integration_forwarded_host` suite pins the rule over the two
//! integration types and the ordinary authority forms; the rows HERE span what is left of
//! what the rule generalises over: whether the `uri` names a port at all, whether the port it
//! names is its own scheme's default (over both schemes that fix one, and the `uri` that names
//! the OTHER scheme's default port), the form of the host beside such a port (a DNS name, a
//! loopback address with the kind of port an endpoint this emulator publishes answers on, a
//! bracketed IPv6 literal), and a `uri` carrying userinfo — alone and beside each kind of
//! port.
//!
//! Every row's expected value is derived from the `uri` under test rather than written down,
//! and each is read back through the BACKEND's own report of the request it answered, so a row
//! whose request never reached the backend, or reached it under the caller's own authority,
//! fails here.

use serde_json::{json, Value};

use crate::execute_api_data_plane::{deploy, invoke, put_integration, put_method};
use crate::http_endpoint_integration_forwarded_host::{
    member, reporting_backend, BACKEND_ROUTE, BACKEND_STAGE,
};
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};

/// The Region the backend endpoint host below is spelled in; any Region is served.
const REGION: &str = "us-east-1";

/// The stage the front api is deployed to.
const FRONT_STAGE: &str = "front";

/// The `execute-api` endpoint host of an api, which is the address its deployed stage is
/// reached by: `https://{rest-api-id}.execute-api.{region}.amazonaws.com`
/// (`RestApi$disableExecuteApiEndpoint`).
fn api_host(api: &str) -> String {
    format!("{api}.execute-api.{REGION}.amazonaws.com")
}

/// One row: how the integration `uri` names the backend, and the authority a request
/// addressed there has to state.
struct Row {
    /// What this row is about.
    case: &'static str,
    /// The resource of the front api this row's method sits on, which is also the path a
    /// client reaches it at within the stage.
    path_part: &'static str,
    /// The scheme the `uri` is written in.
    scheme: &'static str,
    /// The authority the `uri` names, userinfo and port included.
    uri_authority: String,
    /// The path the `uri` addresses the backend's deployed method at, within that authority.
    target: String,
    /// The value the backend has to be addressed by: the authority a client of this `uri`
    /// would state.
    stated: String,
}

/// The FRONT api: one `HTTP_PROXY` `GET` per row, each naming that row's `uri`. As the api
/// id.
///
/// A proxy integration answers with the backend's own response, so the front api needs no
/// responses of its own to carry the backend's report to the client.
async fn forwarding_front(gateway: &Gateway, rows: &[Row]) -> String {
    let (api, root) = create_api(gateway, "stated-host-front").await;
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
                "type": "HTTP_PROXY",
                "httpMethod": "GET",
                "uri": format!(
                    "{scheme}://{authority}{target}",
                    scheme = row.scheme,
                    authority = row.uri_authority,
                    target = row.target,
                ),
            }),
        )
        .await;
    }
    deploy(gateway, &api, FRONT_STAGE).await;
    api
}

/// The rows: one `uri` spelling per form the rule still has to be read over, each naming the
/// backend's deployed method — by that api's own `execute-api` host, or at an arbitrary
/// authority through the prefixed path addressing this emulator also serves a stage at, which
/// is the addressing a `uri` carrying userinfo or a bare address names it by.
fn rows(backend: &str) -> Vec<Row> {
    let endpoint = api_host(backend);
    let on_the_stage = format!("/{BACKEND_STAGE}/{BACKEND_ROUTE}");
    let local = format!("/_aws/execute-api/{backend}{on_the_stage}");
    vec![
        Row {
            case: "an endpoint naming no port, the control for every row below",
            path_part: "bare",
            scheme: "https",
            uri_authority: endpoint.clone(),
            target: on_the_stage.clone(),
            stated: endpoint.clone(),
        },
        Row {
            case: "an endpoint naming a port of its own, which is part of its address",
            path_part: "ported",
            scheme: "https",
            uri_authority: format!("{endpoint}:8443"),
            target: on_the_stage.clone(),
            stated: format!("{endpoint}:8443"),
        },
        Row {
            case: "an endpoint naming the port https itself defaults to",
            path_part: "default-https",
            scheme: "https",
            uri_authority: format!("{endpoint}:443"),
            target: on_the_stage.clone(),
            stated: endpoint.clone(),
        },
        Row {
            case: "an endpoint named over http on the port http itself defaults to",
            path_part: "default-http",
            scheme: "http",
            uri_authority: format!("{endpoint}:80"),
            target: on_the_stage.clone(),
            stated: endpoint.clone(),
        },
        Row {
            case: "an endpoint named over http on the OTHER scheme's default port",
            path_part: "crossed-default",
            scheme: "http",
            uri_authority: format!("{endpoint}:443"),
            target: on_the_stage.clone(),
            stated: format!("{endpoint}:443"),
        },
        Row {
            case: "a loopback address and the kind of port a published endpoint answers on",
            path_part: "loopback",
            scheme: "https",
            uri_authority: "127.0.0.1:36711".to_string(),
            target: local.clone(),
            stated: "127.0.0.1:36711".to_string(),
        },
        Row {
            case: "a loopback address on the port its scheme defaults to",
            path_part: "loopback-default",
            scheme: "https",
            uri_authority: "127.0.0.1:443".to_string(),
            target: local.clone(),
            stated: "127.0.0.1".to_string(),
        },
        Row {
            case: "a bracketed IPv6 literal beside a port of its own",
            path_part: "bracketed",
            scheme: "https",
            uri_authority: "[::1]:40127".to_string(),
            target: local.clone(),
            stated: "[::1]:40127".to_string(),
        },
        Row {
            case: "a bracketed IPv6 literal on the port its scheme defaults to",
            path_part: "bracketed-default",
            scheme: "https",
            uri_authority: "[::1]:443".to_string(),
            target: local.clone(),
            stated: "[::1]".to_string(),
        },
        Row {
            case: "a uri carrying userinfo, which a Host field excludes",
            path_part: "userinfo",
            scheme: "https",
            uri_authority: "operator:secret@127.0.0.1".to_string(),
            target: local.clone(),
            stated: "127.0.0.1".to_string(),
        },
        Row {
            case: "a uri carrying userinfo beside a port of its own",
            path_part: "userinfo-ported",
            scheme: "https",
            uri_authority: "operator:secret@127.0.0.1:36711".to_string(),
            target: local.clone(),
            stated: "127.0.0.1:36711".to_string(),
        },
        Row {
            case: "a uri carrying userinfo beside the port its scheme defaults to",
            path_part: "userinfo-default",
            scheme: "https",
            uri_authority: "operator:secret@127.0.0.1:443".to_string(),
            target: local,
            stated: "127.0.0.1".to_string(),
        },
    ]
}

/// RULE: the authority an HTTP endpoint integration's request states is the one a client of
/// the integration `uri` would state — the `uri`'s host, its port where the scheme does not
/// default to that port, and never its userinfo or the caller's own authority.
#[tokio::test]
async fn an_integration_request_states_the_authority_a_client_of_its_uri_would() {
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
        let seen = member(row.case, &answered.body, "host");
        assert_eq!(
            seen, row.stated,
            "case {:?}: expected the backend to be addressed by {:?}, got {seen:?}",
            row.case, row.stated
        );
        assert_ne!(
            seen, called_at,
            "case {:?}: expected the authority the caller addressed not to travel onward, \
             got {seen:?}",
            row.case
        );
        assert!(
            !seen.contains('@'),
            "case {:?}: expected no userinfo in the authority the backend is addressed by, \
             got {seen:?}",
            row.case
        );
    }
}

/// RULE: a port the `uri` names that its scheme does not default to is part of the authority
/// the backend is addressed by, and one it DOES default to is not — so the same endpoint named
/// three ways is addressed by two distinct authorities.
#[tokio::test]
async fn the_scheme_decides_whether_a_named_port_is_part_of_the_stated_authority() {
    let gateway = Gateway::new();
    let backend = reporting_backend(&gateway).await;
    let endpoint = api_host(&backend);
    let on_the_stage = format!("/{BACKEND_STAGE}/{BACKEND_ROUTE}");
    // One endpoint, named three ways: bare, on the port its scheme defaults to, and on a port
    // of its own. The first two name the same address and so are stated the same; the third
    // names another and has to be stated with its port.
    let paired = vec![
        Row {
            case: "the endpoint named bare",
            path_part: "bare",
            scheme: "https",
            uri_authority: endpoint.clone(),
            target: on_the_stage.clone(),
            stated: endpoint.clone(),
        },
        Row {
            case: "the same endpoint named on the port https defaults to",
            path_part: "with-the-default",
            scheme: "https",
            uri_authority: format!("{endpoint}:443"),
            target: on_the_stage.clone(),
            stated: endpoint.clone(),
        },
        Row {
            case: "the same endpoint named on a port of its own",
            path_part: "with-a-port",
            scheme: "https",
            uri_authority: format!("{endpoint}:9443"),
            target: on_the_stage,
            stated: format!("{endpoint}:9443"),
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
        vec![endpoint.clone(), endpoint.clone(), format!("{endpoint}:9443")],
        "case \"one endpoint named bare, on its scheme's default port and on a port of its \
         own\": expected the two equivalent spellings to state one authority and the third its \
         own, got {reported:?}"
    );
    // And the two spellings of the same address really are one value, which is what makes the
    // default port no part of it.
    assert_eq!(
        reported.first(),
        reported.get(1),
        "case \"the default port is no part of the stated authority\": expected the bare \
         spelling and the default-port spelling to be stated alike, got {reported:?}"
    );
}

/// The reporting backend answers the authority it was addressed by, so a `uri` that names it
/// nowhere this emulator serves is answered as the integration the stage cannot perform —
/// which is what keeps the rows above from passing on a report nothing produced.
#[tokio::test]
async fn an_endpoint_nothing_serves_reports_no_authority_at_all() {
    let gateway = Gateway::new();
    let rows = vec![Row {
        case: "a uri naming an endpoint nothing in this emulator serves",
        path_part: "nowhere",
        scheme: "https",
        uri_authority: "backend.example.test:443".to_string(),
        target: "/seen".to_string(),
        stated: "backend.example.test".to_string(),
    }];
    let front = forwarding_front(&gateway, &rows).await;
    let answered = invoke(
        &gateway,
        &front,
        "GET",
        &format!("/{FRONT_STAGE}/nowhere"),
        &[],
    )
    .await;
    assert_eq!(
        answered.status, 500,
        "case {:?}: expected the api's own configuration error, got {} with {:?}",
        rows[0].case, answered.status, answered.body
    );
    let reported: Value = serde_json::from_str(&answered.body).unwrap_or(Value::Null);
    assert!(
        reported.get("host").is_none(),
        "case {:?}: expected no backend report at all, got {:?}",
        rows[0].case,
        answered.body
    );
}
