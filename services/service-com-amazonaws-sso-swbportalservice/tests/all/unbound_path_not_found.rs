// SPDX-License-Identifier: CC0-1.0

//! What this service answers for a path it OWNS that no `@http` binding names.
//!
//! RULE: the first path segment of each of this service's `@http` bindings is this
//! service's URI path space and no other service's, so a request under one of those
//! segments is this service's request even when the (method, path) pair it carries binds
//! nothing — and such a request is answered with the model's own not-found error, the 404
//! `ResourceNotFoundException` every bound operation declares, in this service's own
//! `restJson1` envelope (`content-type: application/json`), worded with the full URL of the
//! request as RECEIVED: `Could not find resource for full path: <url>`.
//!
//! Three things follow and are pinned below. The URL is the request's own — scheme, the
//! host it was addressed to, and the target that matched nothing — so it names whatever
//! address the client actually reached this emulator at and nothing written into the
//! service. The answer precedes the credential: which resource a request addresses is
//! resolved before the session it presents, so the same 404 comes back for a request with
//! no token, an unusable one and a live one alike. And the claim is exactly the namespace:
//! a path OUTSIDE it, on a host that names no service, is still nobody's request and stays
//! the router's own `UnknownService`, while this service's published endpoint is claimed
//! whole and answers the modelled 404 for any path at all.

use crate::portal_session::{body_json, body_text, error_code, error_message, Portal};
use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};

/// The header the model binds the access token to (`OPERATIONS.md`).
const ACCESS_TOKEN_HEADER: &str = "x-amz-sso_bearer_token";

/// The account the fixture assigns every session below, as `portal_session.rs`'s `FIXTURE`
/// seeds it.
const ACCOUNT_ID: &str = "111111111111";

/// The fixed text of the not-found message, ahead of its one variable part — the URL of the
/// request that matched nothing.
const NOT_FOUND_PREFIX: &str = "Could not find resource for full path: ";

/// The wire error code of the shape the model declares for a resource that does not exist
/// (`com.amazonaws.sso#ResourceNotFoundException`, `@error("client")`, `@httpError(404)`).
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// How a request carries the endpoint it was addressed to, which is what decides the URL
/// the refusal echoes.
#[derive(Debug, Clone, Copy)]
enum Addressed {
    /// Origin-form target and no `Host` header: the request names no host at all, so its
    /// URL is the target alone.
    NoHost,
    /// Origin-form target plus a `Host` header — a request off the wire.
    HostHeader(&'static str),
    /// Absolute-form target plus a `Host` header — what an SDK over HTTP/1.1 sends.
    AbsoluteTarget(&'static str),
}

impl Addressed {
    /// The URL a request addressed this way, for `path_and_query`, was received at.
    fn url(self, path_and_query: &str) -> String {
        match self {
            Addressed::NoHost => path_and_query.to_string(),
            Addressed::HostHeader(host) | Addressed::AbsoluteTarget(host) => {
                format!("https://{host}{path_and_query}")
            }
        }
    }

    /// A request addressed this way, carrying `token` when the row presents one and the
    /// extra headers the row needs.
    fn request(
        self,
        method: &Method,
        path_and_query: &str,
        token: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Request<Bytes> {
        let mut builder = Request::builder().method(method.clone());
        builder = match self {
            Addressed::NoHost => builder.uri(path_and_query),
            Addressed::HostHeader(host) => builder.uri(path_and_query).header("host", host),
            Addressed::AbsoluteTarget(host) => builder
                .uri(format!("https://{host}{path_and_query}"))
                .header("host", host),
        };
        if let Some(token) = token {
            builder = builder.header(ACCESS_TOKEN_HEADER, token);
        }
        for (name, value) in extra {
            builder = builder.header(*name, *value);
        }
        builder
            .body(Bytes::new())
            .expect("the test built a well-formed request")
    }
}

/// The endpoints a client can be pointed at, as `(case, how it is addressed)`.
///
/// The rows span what the URL the refusal echoes generalises over: a request with no host
/// at all, the emulator's own loopback name and IP, an ordinary operator hostname, and this
/// service's own published endpoint in two regions — carried in the `Host` header, in an
/// absolute-form target, or (the first row) nowhere.
const ADDRESSINGS: &[(&str, Addressed)] = &[
    ("no host at all", Addressed::NoHost),
    (
        "the emulator's own loopback endpoint",
        Addressed::HostHeader("localhost:9297"),
    ),
    (
        "a loopback IP with a port",
        Addressed::AbsoluteTarget("127.0.0.1:9297"),
    ),
    (
        "an ordinary operator hostname",
        Addressed::HostHeader("emulator.corp.local:9297"),
    ),
    (
        "this service's published endpoint",
        Addressed::AbsoluteTarget("portal.sso.us-east-1.amazonaws.com"),
    ),
    (
        "this service's published endpoint in another region",
        Addressed::HostHeader("portal.sso.us-west-2.amazonaws.com"),
    ),
];

/// Paths inside this service's own namespace that no `@http` binding names:
/// `(case, method, path and query)`.
///
/// The namespace is the first segment of each binding `smithy_query(query="digest")`
/// reports — `GET /assignment/accounts`, `GET /assignment/roles`,
/// `GET /federation/credentials`, `POST /logout` — so the rows differ along the ways a
/// (method, path) pair inside it can bind nothing: an unbound sibling of a bound path in
/// each family, a bound path under a deeper segment, a namespace segment addressed alone, a
/// percent-encoded spelling of a bound path, an unbound path carrying a query string, and a
/// bound path under a method it does not bind.
const UNBOUND: &[(&str, Method, &str)] = &[
    (
        "an unbound sibling of a bound path in the assignment family",
        Method::GET,
        "/assignment/accountz",
    ),
    (
        "an unbound sibling of a bound path in the federation family",
        Method::GET,
        "/federation/credentialz",
    ),
    (
        "an unbound sibling of the other assignment binding",
        Method::GET,
        "/assignment/rolez",
    ),
    (
        "a bound path under a deeper segment",
        Method::GET,
        "/assignment/accounts/extra",
    ),
    (
        "a namespace segment addressed alone",
        Method::GET,
        "/federation",
    ),
    (
        "a percent-encoded spelling of a bound path",
        Method::GET,
        "/federation/cred%20entials",
    ),
    (
        "an unbound path carrying a query string",
        Method::GET,
        "/assignment/accountz?account_id=111111111111&max_result=1",
    ),
    (
        "a bound path under a method it does not bind",
        Method::POST,
        "/assignment/accounts",
    ),
    (
        "the logout binding's path under a method it does not bind",
        Method::GET,
        "/logout",
    ),
    (
        "a path under the logout segment that binds nothing",
        Method::POST,
        "/logout/everywhere",
    ),
];

/// Assert `response` is exactly this service's modelled not-found for `url`: the status and
/// error code the model declares, this protocol's own content type, the message AWS words
/// it with, and a body carrying nothing but those two members.
fn assert_not_found(case: &str, response: &Response<Bytes>, url: &str) {
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert_eq!(
        (
            response.status(),
            error_code(response).as_str(),
            content_type
        ),
        (StatusCode::NOT_FOUND, NOT_FOUND_CODE, "application/json"),
        "case {case}: expected 404 {NOT_FOUND_CODE} as application/json, got {} {:?}",
        response.status(),
        body_text(response)
    );
    let expected = format!("{NOT_FOUND_PREFIX}{url}");
    assert_eq!(
        error_message(response),
        expected,
        "case {case}: expected the message {expected:?}, got {:?}",
        body_text(response)
    );
    let members: Vec<String> = body_json(response)
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    assert_eq!(
        members.len(),
        2,
        "case {case}: the refusal body must carry only __type and message, got {members:?}"
    );
}

/// RULE: a (method, path) pair inside this service's own URI path namespace that no `@http`
/// binding names is answered with the modelled 404 `ResourceNotFoundException`, worded with
/// the full URL of the request as received — whatever endpoint the client was pointed at,
/// and whether or not the request carried a host at all.
#[tokio::test]
async fn an_unbound_path_in_this_services_namespace_is_the_modelled_not_found() {
    let portal = Portal::new();
    portal.sign_in("tok-live", &[ACCOUNT_ID]);

    for (endpoint, addressed) in ADDRESSINGS {
        for (unbound, method, path_and_query) in UNBOUND {
            let response = portal
                .dispatch(addressed.request(method, path_and_query, Some("tok-live"), &[]))
                .await;
            assert_not_found(
                &format!("{endpoint} / {unbound}"),
                &response,
                &addressed.url(path_and_query),
            );
        }
    }
}

/// RULE: which resource a request addresses is resolved BEFORE the session it presents, so
/// an unbound path is the same modelled 404 for a request presenting no credential, one
/// presenting a credential that names no session, and one presenting a live session.
#[tokio::test]
async fn the_not_found_precedes_the_credential_the_request_presents() {
    let portal = Portal::new();
    portal.sign_in("tok-live", &[ACCOUNT_ID]);

    // The credential a row presents: none at all, one naming no session this service holds,
    // an empty one, and a live one.
    let credentials: &[(&str, Option<&str>)] = &[
        ("no access-token header at all", None),
        (
            "a token that was never issued",
            Some("a-token-that-was-never-issued"),
        ),
        ("an empty token", Some("")),
        ("a live session", Some("tok-live")),
    ];
    let addressed = Addressed::HostHeader("localhost:9297");

    for (credential, token) in credentials {
        for (unbound, method, path_and_query) in UNBOUND {
            let response = portal
                .dispatch(addressed.request(method, path_and_query, *token, &[]))
                .await;
            assert_not_found(
                &format!("{unbound} with {credential}"),
                &response,
                &addressed.url(path_and_query),
            );
        }
    }
}

/// RULE: the URL the refusal echoes is the one the request was RECEIVED at, so the scheme a
/// forwarding front end states the client dialled it over is the scheme it names — the only
/// statement of that which survives the hop.
#[tokio::test]
async fn the_echoed_url_names_the_scheme_the_request_was_dialled_over() {
    let portal = Portal::new();

    // `(case, the scheme the front end states, the scheme the URL must name)`. The last row
    // states a scheme no URL this emulator answers at is dialled over, which leaves the
    // service's own.
    let rows: &[(&str, &str, &str)] = &[
        ("a front end that states https", "https", "https"),
        ("a front end that states http", "http", "http"),
        ("the same statement in upper case", "HTTP", "http"),
        ("a chain of front ends", "http, https", "http"),
        ("a scheme no URL here is dialled over", "gopher", "https"),
    ];
    let addressed = Addressed::HostHeader("gateway.internal");

    for (case, stated, expected) in rows {
        let response = portal
            .dispatch(addressed.request(
                &Method::GET,
                "/assignment/accountz",
                Some("tok-live"),
                &[("x-forwarded-proto", stated)],
            ))
            .await;
        assert_not_found(
            case,
            &response,
            &format!("{expected}://gateway.internal/assignment/accountz"),
        );
    }
}

/// RULE (the converse half): the claim is exactly this service's namespace. A path outside
/// it, on a host that names no service, is nobody's request and stays the router's own
/// `UnknownService`; the same path on this service's published endpoint, which is claimed
/// whole, is the modelled 404.
#[tokio::test]
async fn a_path_outside_this_services_namespace_is_claimed_only_on_its_own_endpoint() {
    let portal = Portal::new();
    portal.sign_in("tok-live", &[ACCOUNT_ID]);

    // Rows differ along the ways a path can fall outside the namespace: another service's
    // path space, a segment that merely starts with one of this service's, one of this
    // service's segments in another case, the root, and a deeper path under none of them.
    let outside: &[(&str, Method, &str)] = &[
        ("another service's path space", Method::GET, "/v1/token"),
        (
            "a segment that merely starts with one of this service's",
            Method::GET,
            "/assignments/accounts",
        ),
        (
            "one of this service's segments in another case",
            Method::GET,
            "/Assignment/Accounts",
        ),
        ("the root", Method::GET, "/"),
        (
            "a deeper path under no segment of this service's",
            Method::POST,
            "/some/other/resource",
        ),
    ];
    let anonymous = Addressed::HostHeader("localhost:9297");
    let own_endpoint = Addressed::AbsoluteTarget("portal.sso.us-east-1.amazonaws.com");

    for (case, method, path) in outside {
        let unclaimed = portal
            .dispatch(anonymous.request(method, path, Some("tok-live"), &[]))
            .await;
        assert_eq!(
            (unclaimed.status(), error_code(&unclaimed).as_str()),
            (StatusCode::NOT_FOUND, "UnknownService"),
            "case {case} on a host that names no service: expected the router's own \
             UnknownService, got {} {:?}",
            unclaimed.status(),
            body_text(&unclaimed)
        );

        let claimed = portal
            .dispatch(own_endpoint.request(method, path, Some("tok-live"), &[]))
            .await;
        assert_not_found(
            &format!("{case} on this service's own endpoint"),
            &claimed,
            &own_endpoint.url(path),
        );
    }
}

/// RULE (the serving half): claiming the whole namespace does not swallow the routes inside
/// it — each of the four `@http` bindings is still served out of state on a host that names
/// no service, and none of them is answered as a not-found.
#[tokio::test]
async fn every_bound_route_is_still_served_inside_the_claimed_namespace() {
    let portal = Portal::new();

    // The four bindings with every `@required` http-bound parameter present, and the output
    // member each 200 reports (`Logout` models none).
    let bound: &[(&str, Method, &str, Option<&str>)] = &[
        (
            "ListAccounts",
            Method::GET,
            "/assignment/accounts",
            Some("accountList"),
        ),
        (
            "ListAccountRoles",
            Method::GET,
            "/assignment/roles?account_id=111111111111",
            Some("roleList"),
        ),
        (
            "GetRoleCredentials",
            Method::GET,
            "/federation/credentials?account_id=111111111111&role_name=AdministratorAccess",
            Some("roleCredentials"),
        ),
        ("Logout", Method::POST, "/logout", None),
    ];
    let addressed = Addressed::HostHeader("localhost:9297");

    for (operation, method, path_and_query, reports) in bound {
        // A fresh session per row: `Logout` ends the one it is given.
        let token = format!("tok-{operation}");
        portal.sign_in(&token, &[ACCOUNT_ID]);
        let response = portal
            .dispatch(addressed.request(method, path_and_query, Some(&token), &[]))
            .await;
        let body = body_text(&response);
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "case {operation}: expected 200, got {} {body:?}",
            response.status()
        );
        assert!(
            !body.contains(NOT_FOUND_PREFIX),
            "case {operation}: a bound route must not be answered as a not-found, got {body:?}"
        );
        if let Some(member) = reports {
            assert!(
                !body_json(&response)[member].is_null(),
                "case {operation}: expected a 200 reporting {member}, got {body:?}"
            );
        }
    }
}
