// SPDX-License-Identifier: CC0-1.0

//! HOW this service reads the endpoint host a request is addressed to, as opposed to
//! `endpoint_host_claiming.rs`, which pins WHICH hosts it claims.
//!
//! RULE: the endpoint host a request addresses is the host the request NAMED — its `Host`
//! header, or the authority of an absolute-form request target for a request that carries
//! its endpoint there and no header — with any userinfo and `:port` removed, a bracketed
//! IPv6 literal keeping the brackets its own colons live inside, and compared without
//! regard to case. That is one reading for the whole tree, so every spelling of one
//! published name is the same endpoint however the client wrote it, and the claim verdict
//! follows from the name alone.
//!
//! Each row therefore states the published name its spelling denotes, which is asserted
//! against the shared reading itself, and the verdict that name earns, which is asserted
//! end to end: over a route this model binds (a listing answered out of seeded state) and
//! over a path it does not bind (which every name but another service's endpoint answers,
//! with this service's own modelled not-found). Every row is sent in all three forms a
//! request can carry its endpoint in, so no row can be satisfied by reading only one of
//! them.

use crate::portal_session::{body_json, body_text, error_code, Portal};
use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};

/// The header the model binds the access token to (`OPERATIONS.md`).
const ACCESS_TOKEN_HEADER: &str = "x-amz-sso_bearer_token";

/// The account every row's session is assigned to, and its name and email, as
/// [`Portal`]'s own fixture seeds them (`portal_session.rs`'s `FIXTURE`).
const ACCOUNT_ID: &str = "111111111111";
const ACCOUNT_NAME: &str = "Production";
const ACCOUNT_EMAIL: &str = "production@example.com";

/// A route this model binds, with every `@required` http-bound parameter present.
const LISTING_PATH: &str = "/assignment/accounts";

/// A path no `@http` binding of this model names, inside the URI path namespace those
/// bindings publish.
const UNMODELLED_PATH: &str = "/assignment/nope";

/// What this service answers for such a path when it is the request's claimant: the
/// modelled not-found (`unbound_path_not_found.rs` pins the whole envelope).
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// What the name a host spelling denotes says about which service answers at it. The same
/// three verdicts `endpoint_host_claiming.rs` reads hosts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// No service at all: the request is attributed by its own modelled addressing — a
    /// bound (method, path), or the path namespace the bindings publish.
    NoService,
    /// This service's own published endpoint, claimed WHOLE.
    ThisEndpoint,
    /// Another service's published endpoint. Nothing is claimed.
    AnotherEndpoint,
}

/// Where a request carries the endpoint it was addressed to. All three are forms a portal
/// request really arrives in, and the shared reading answers the same name for each.
#[derive(Debug, Clone, Copy)]
enum Carries {
    /// A request off the wire: an origin-form target and a `Host` header.
    HostHeader,
    /// A request that carries its endpoint in an absolute-form target and no header
    /// (HTTP/2, or an SDK-built request).
    AbsoluteTarget,
    /// Both, which is what an SDK over HTTP/1.1 sends.
    Both,
}

/// One spelling of an endpoint, the published name it denotes, and what that name names:
/// `(case, the authority as written, the name it denotes, verdict)`.
///
/// The rows differ along everything the shared reading generalises over: whether the
/// authority carries a port, whether it carries userinfo, whether its host is a DNS name
/// or a bracketed IPv6 literal (whose own colons are not a port — the case a hand-rolled
/// `:port` strip gets wrong), and the case it is written in.
const SPELLINGS: &[(&str, &str, &str, Names)] = &[
    (
        "this endpoint with the port the emulator is served on",
        "portal.sso.us-east-1.amazonaws.com:9297",
        "portal.sso.us-east-1.amazonaws.com",
        Names::ThisEndpoint,
    ),
    (
        "this endpoint with userinfo and a port",
        "portal@portal.sso.us-east-1.amazonaws.com:9297",
        "portal.sso.us-east-1.amazonaws.com",
        Names::ThisEndpoint,
    ),
    (
        "this endpoint in upper case",
        "PORTAL.SSO.US-EAST-1.AMAZONAWS.COM",
        "portal.sso.us-east-1.amazonaws.com",
        Names::ThisEndpoint,
    ),
    (
        "the endpoint prefix alone with a port",
        "portal.sso:443",
        "portal.sso",
        Names::ThisEndpoint,
    ),
    (
        "another service's endpoint with userinfo and a port",
        "user@S3.US-WEST-2.AMAZONAWS.COM:443",
        "s3.us-west-2.amazonaws.com",
        Names::AnotherEndpoint,
    ),
    (
        "a bracketed IPv6 loopback literal with a port",
        "[::1]:9297",
        "[::1]",
        Names::NoService,
    ),
    (
        "a bracketed IPv6 literal with no port",
        "[2001:db8::1]",
        "[2001:db8::1]",
        Names::NoService,
    ),
    (
        "an operator hostname with userinfo and a port",
        "operator@EMULATOR.CORP.LOCAL:9297",
        "emulator.corp.local",
        Names::NoService,
    ),
];

/// A portal request addressed to `authority`, carrying it where `carries` says, with the
/// modelled access-token header.
fn portal_request(
    method: &Method,
    path: &str,
    authority: &str,
    carries: Carries,
    token: &str,
) -> Request<Bytes> {
    let absolute = format!("https://{authority}{path}");
    let builder = Request::builder().method(method.clone());
    let builder = match carries {
        Carries::HostHeader => builder.uri(path).header("host", authority),
        Carries::AbsoluteTarget => builder.uri(absolute),
        Carries::Both => builder.uri(absolute).header("host", authority),
    };
    builder
        .header(ACCESS_TOKEN_HEADER, token)
        .body(Bytes::new())
        .expect("the test built a well-formed request")
}

/// Assert a response is a failure carrying this status and this wire error code.
fn assert_error(case: &str, response: &Response<Bytes>, expected: (StatusCode, &str)) {
    assert_eq!(
        (response.status(), error_code(response).as_str()),
        expected,
        "case {case}: expected {} {}, got {} {:?}",
        expected.0,
        expected.1,
        response.status(),
        body_text(response)
    );
}

/// Assert a listing reported the one account the presented session is assigned to, so a
/// claimed row cannot be satisfied by an empty answer.
fn assert_account_list(case: &str, response: &Response<Bytes>) {
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case {case}: expected 200, got {} {:?}",
        response.status(),
        body_text(response)
    );
    let payload = body_json(response);
    let reported: Vec<(String, String, String)> = payload["accountList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|account| {
            (
                account["accountId"].as_str().unwrap_or_default().to_string(),
                account["accountName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                account["emailAddress"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    assert_eq!(
        reported,
        vec![(
            ACCOUNT_ID.to_string(),
            ACCOUNT_NAME.to_string(),
            ACCOUNT_EMAIL.to_string()
        )],
        "case {case}: expected the account the session is assigned to, got {reported:?}"
    );
}

/// RULE (the reading itself): the name a spelling denotes is the tree's shared reading of
/// it — the authority without its userinfo or `:port`, an IPv6 literal keeping its
/// brackets, compared without regard to case — and nothing this service states separately.
#[test]
fn every_spelling_denotes_the_published_name_the_shared_reading_gives_it() {
    for (case, authority, name, _) in SPELLINGS {
        let read = ::service_common::data_plane_addressing::host_only(authority)
            .to_ascii_lowercase();
        assert_eq!(
            read, *name,
            "case {case}: expected {authority:?} to denote {name:?}, got {read:?}"
        );
    }
}

/// RULE (a route this model binds): on every spelling of a name that names no service —
/// and on every spelling of this service's own endpoint — the request is attributed to
/// this service and a live session is served out of state; on every spelling of another
/// service's endpoint nothing is claimed, so the router answers its own `UnknownService`.
#[tokio::test]
async fn a_modelled_route_is_served_by_the_name_a_spelling_denotes() {
    let portal = Portal::new();
    let token = "tok-host-reading";
    portal.sign_in(token, &[ACCOUNT_ID]);

    for (spelling, authority, _, names) in SPELLINGS {
        for carries in [Carries::HostHeader, Carries::AbsoluteTarget, Carries::Both] {
            let case = format!("{spelling} / carried in {carries:?}");
            let response = portal
                .dispatch(portal_request(
                    &Method::GET,
                    LISTING_PATH,
                    authority,
                    carries,
                    token,
                ))
                .await;
            match names {
                Names::NoService | Names::ThisEndpoint => assert_account_list(&case, &response),
                Names::AnotherEndpoint => {
                    assert_error(&case, &response, (StatusCode::NOT_FOUND, "UnknownService"))
                }
            }
        }
    }
}

/// RULE (how far the claim reaches): a path no binding names, inside the namespace this
/// model publishes, is this service's request on every name that is not another service's
/// endpoint — its own endpoint, claimed whole in every spelling of it, and a name that
/// names no service, where the path space attributes it — and another service's endpoint
/// claims nothing at all.
#[tokio::test]
async fn an_unmodelled_path_follows_the_name_a_spelling_denotes() {
    let portal = Portal::new();
    let token = "tok-host-reading-unmodelled";
    portal.sign_in(token, &[ACCOUNT_ID]);

    for (spelling, authority, _, names) in SPELLINGS {
        for carries in [Carries::HostHeader, Carries::AbsoluteTarget, Carries::Both] {
            let case = format!("{spelling} / an unmodelled path carried in {carries:?}");
            let response = portal
                .dispatch(portal_request(
                    &Method::GET,
                    UNMODELLED_PATH,
                    authority,
                    carries,
                    token,
                ))
                .await;
            let expected = match names {
                Names::ThisEndpoint | Names::NoService => {
                    (StatusCode::NOT_FOUND, NOT_FOUND_CODE)
                }
                Names::AnotherEndpoint => (StatusCode::NOT_FOUND, "UnknownService"),
            };
            assert_error(&case, &response, expected);
        }
    }
}
