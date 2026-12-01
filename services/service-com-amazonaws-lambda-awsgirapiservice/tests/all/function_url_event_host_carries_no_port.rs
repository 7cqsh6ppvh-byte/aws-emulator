// SPDX-License-Identifier: CC0-1.0

//! What a function URL's payload-format-2.0 event says the request's HOST is, driven end to
//! end over this service's own data plane through the production `MultiServiceRouter`.
//!
//! RULE under test:
//!
//! > A function URL is published as an HTTPS endpoint, reached on that scheme's own port, so
//! > the authority of the announced `FunctionUrl` is a bare HOST — and that host, carrying no
//! > port, is what the event reports as `headers.host` and as `requestContext.domainName`. A
//! > client that takes the host out of the announced value and a handler that reads the
//! > event's `host` therefore read ONE string, whatever port this emulator happens to answer
//! > that host on; the port of the hop the front door terminated is stated separately, as the
//! > `x-forwarded-port` of the scheme the endpoint is published under.
//!
//! The rows span what the rule generalises over: the address the URL is PUBLISHED at (a
//! create addressed at the emulator's own loopback endpoint and one addressed at this
//! service's own host), the addressing a client reaches the endpoint BY (the published
//! authority a consumer dials, the reserved local-endpoint path, and the url id as the first
//! path segment), and the path within the URL (its own root, a path below it, a path with a
//! query). The host a client reads out of the announced value comes from the shared harness's
//! one reading of it (`Endpoint::announced_host`) rather than being written down, because
//! which address this emulator can bind is not the test's to choose.
//!
//! The harness (`Endpoint`, `addressed`, `given_configured_url_at`, `given_function`,
//! `grant_public_access`, `router_on`, `send`) is the one `function_url_data_plane` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::function_url_data_plane`.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::function_url_data_plane::{
    addressed, given_configured_url_at, given_function, grant_public_access, router_on, send,
    Addressing, Endpoint,
};

/// The control-plane endpoint of this service, which a client that resolves AWS's own hosts
/// reaches it at, as the shared harness addresses it.
const SERVICE_HOST: &str = "lambda.us-east-1.amazonaws.com";

/// The emulator's own loopback endpoint, which a client that resolves no AWS hostname is
/// configured with — and which a URL created through it is therefore published at.
const OWN_ENDPOINT: &str = "127.0.0.1:9297";

/// The port the front door states for the hop it terminated, which is the one the scheme a
/// function URL is published under is reached at (`x-forwarded-port`). Asserted beside the
/// host, because it is where the port of the endpoint is reported.
const ENDPOINT_PORT: &str = "443";

/// The handler every row runs: it answers what the event said about WHERE the request
/// arrived, so every assertion below is about a document the RUN produced.
fn reporting_handler() -> String {
    r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps(
            {
                "host": event["headers"].get("host"),
                "domainName": event["requestContext"]["domainName"],
                "forwardedPort": event["headers"].get("x-forwarded-port"),
            }
        ),
    }
"#
    .to_string()
}

/// Create a PUBLIC function URL on `function` through a request addressed at `created_at`,
/// and answer the endpoint it announces.
///
/// `AuthType=NONE` bypasses IAM authentication and the function's resource-based policy is
/// what admits the anonymous caller, so a public endpoint is that `AuthType` plus the grants
/// to the wildcard principal.
async fn given_public_url(
    router: &MultiServiceRouter,
    function: &str,
    created_at: &str,
) -> Endpoint {
    let endpoint =
        given_configured_url_at(router, created_at, function, None, "NONE", &Value::Null).await;
    grant_public_access(router, function, None).await;
    endpoint
}

/// One request through `addressing` to the path `within` the URL, answering what the handler
/// reported about the endpoint.
async fn reported(
    router: &MultiServiceRouter,
    case: &str,
    endpoint: &Endpoint,
    addressing: Addressing,
    within: &str,
) -> Value {
    let (host, uri) = addressed(endpoint, addressing, within);
    let answer = send(router, "GET", &host, &uri, &[], &[]).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: the function URL must serve {uri:?} at {host:?}, got {}",
        answer.summary()
    );
    answer.json()
}

/// The value the handler reported under `member`.
fn text(case: &str, document: &Value, member: &str) -> String {
    document
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the handler must report {member}, got {document}"))
        .to_string()
}

#[tokio::test]
async fn the_event_reports_the_published_host_and_never_a_port() {
    // (case, the endpoint the create was addressed at, the function's name)
    let published_at: &[(&str, &str, &str)] = &[
        (
            "a URL created through the emulator's own loopback endpoint",
            OWN_ENDPOINT,
            "url-host-local",
        ),
        (
            "a URL created through this service's own host",
            SERVICE_HOST,
            "url-host-service",
        ),
    ];
    // (case, the addressing a client reaches the endpoint by)
    let addressings: &[(&str, Addressing)] = &[
        ("the published authority a consumer dials", Addressing::PublishedAuthority),
        ("the reserved local-endpoint path", Addressing::LocalEndpointPath),
        ("the url id as the first path segment", Addressing::PathStyle),
    ];
    // (case, the path within the URL)
    let paths: &[(&str, &str)] = &[
        ("the URL's own root", ""),
        ("a path below it", "/probe/one"),
        ("a path carrying a query", "/probe/two?q=1"),
    ];

    for (published_case, created_at, function) in published_at {
        let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        given_function(&router, function, &reporting_handler()).await;
        let endpoint = given_public_url(&router, function, created_at).await;
        // What a client reads out of the announced value, through the harness's one reading
        // of it.
        let expected = endpoint.announced_host().to_string();
        assert!(
            !expected.is_empty(),
            "case {published_case:?}: the announced address must name a host, got {:?}",
            endpoint.announced_authority()
        );

        for (addressing_case, addressing) in addressings {
            for (path_case, within) in paths {
                let case = format!("{published_case}, reached by {addressing_case}, at {path_case}");
                let document = reported(&router, &case, &endpoint, *addressing, within).await;
                for member in ["host", "domainName"] {
                    let value = text(&case, &document, member);
                    assert_eq!(
                        value, expected,
                        "case {case:?}: expected {member} to be the host a client reads out of \
                         the announced {:?}, which is {expected:?}, got {value:?}",
                        endpoint.announced_authority()
                    );
                    assert_eq!(
                        value,
                        ::service_common::data_plane_addressing::host_only(&value),
                        "case {case:?}: the host a function URL is published under carries \
                         neither port nor userinfo, got {member} = {value:?}"
                    );
                }
                let port = text(&case, &document, "forwardedPort");
                assert_eq!(
                    port, ENDPOINT_PORT,
                    "case {case:?}: the port of the endpoint is stated as the forwarded port of \
                     the scheme it is published under, got {port:?}"
                );
            }
        }
    }
}
