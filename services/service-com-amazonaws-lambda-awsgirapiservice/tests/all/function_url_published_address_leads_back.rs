// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH ADDRESS `FunctionUrlConfig$FunctionUrl` announces: one a client
//! of this emulator can actually dial.
//!
//! The rule under test, one level above the recorded case that filed the issue (one client
//! configured with the emulator's loopback endpoint, refused on the announced value before it
//! could send a request to it):
//!
//! > A URL this service hands a caller to FETCH names an authority this emulator is REACHED
//! > at — the `host:port` of a socket the core bound, or the endpoint the request itself
//! > arrived on — and never a name this process composed under a zone, because no resolver on
//! > the machine this emulator runs on maps such a name back to it. The resource's identity
//! > therefore travels in the PATH, behind the reserved data-plane marker, so the announced
//! > value followed verbatim reaches the function the URL is attached to.
//!
//! The HOST and PORT of any one run are the environment's and are NOT the requirement: this
//! suite asserts that the announced authority is an address this emulator answers on, that no
//! label of it was invented for the resource, and that a client following the value verbatim
//! is served by the function the URL is attached to.
//!
//! The rows differ along what the rule generalises over: the endpoint the client that creates
//! the URL is configured with — an IPv4 loopback literal with a port, a loopback NAME with a
//! port, a bracketed IPv6 literal with a port, one of AWS's own service hosts, and an
//! operator's own long endpoint name — and the qualifier the URL is attached to.
//!
//! The harness (`Endpoint`, `addressed`, `control_at`, `given_function`,
//! `given_configured_url_at`, `grant_public_access`, `router_on`, `send`) is the one
//! `function_url_data_plane` builds; `tests/all/main.rs` is this binary's crate root, so it is
//! reached through `crate::function_url_data_plane`.

use std::net::IpAddr;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_url_data_plane::{
    addressed, control_at, given_configured_url_at, grant_public_access, given_function, router_on,
    send, Addressing, Endpoint,
};

/// The bounds the model puts on `FunctionUrl`
/// (`smithy_query(query="shape", shape="FunctionUrl")`: `@length(min: 40, max: 100)`).
const FUNCTION_URL_MIN_LEN: usize = 40;
/// See [`FUNCTION_URL_MIN_LEN`].
const FUNCTION_URL_MAX_LEN: usize = 100;

/// The label that names this plane inside a published address, as
/// `crate::state::function_url` spells it behind the reserved data-plane namespace, and the
/// label the documented host form carries after the url id.
const PLANE_LABEL: &str = "lambda-url";

/// The reserved path segment a data plane is named behind on an address this emulator serves
/// its whole surface at (`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`).
const EMULATOR_NAMESPACE: &str = "_aws";

/// Where `GetFunctionUrlConfig` is bound.
const URL_URI: &str = "/2021-10-31/functions";

/// The handler every function below runs: it reports the path the event carried, so the answer
/// is the RUN's and it says which path within the URL the request reached.
fn reporting_handler(marker: &str) -> String {
    format!(
        r#"
def lambda_handler(event, context):
    return {{"marker": "{marker}", "reached": event["rawPath"]}}
"#
    )
}

/// One row: the endpoint the client that creates the URL is configured with, and the qualifier
/// the URL is attached to.
struct Row {
    case: &'static str,
    function: &'static str,
    marker: &'static str,
    /// The `Host` the control-plane create carries.
    created_at: &'static str,
    /// The alias the URL is attached to, `None` for the function's unpublished version.
    alias: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded case: a client configured with an IPv4 loopback literal",
            function: "published-loopback-literal",
            marker: "LOOPBACK",
            created_at: "127.0.0.1:9297",
            alias: None,
        },
        Row {
            case: "a client configured with a loopback NAME",
            function: "published-loopback-name",
            marker: "NAME",
            created_at: "localhost:9297",
            alias: None,
        },
        Row {
            case: "a client configured with a bracketed IPv6 literal",
            function: "published-ipv6",
            marker: "IPV6",
            created_at: "[::1]:9297",
            alias: None,
        },
        Row {
            case: "a client configured with one of AWS's own service hosts",
            function: "published-aws-host",
            marker: "AWSHOST",
            created_at: "lambda.us-east-1.amazonaws.com",
            alias: None,
        },
        Row {
            case: "a client configured with an operator's own long endpoint name, on an alias",
            function: "published-operator-name",
            marker: "OPERATOR",
            created_at: "emulator.platform.corp.example.test:8443",
            alias: Some("live"),
        },
    ]
}

/// Create the row's function, its alias when it has one, and the public URL whose announced
/// address is under test.
async fn given_public_url(router: &MultiServiceRouter, row: &Row) -> Endpoint {
    given_function(router, row.function, &reporting_handler(row.marker)).await;
    if let Some(alias) = row.alias {
        let published = control_at(
            router,
            row.created_at,
            "POST",
            &format!("/2015-03-31/functions/{}/versions", row.function),
            &Value::Null,
        )
        .await;
        assert_eq!(
            published.status,
            201,
            "case {:?}: PublishVersion must succeed, got {}",
            row.case,
            published.summary()
        );
        let version = published
            .json()
            .get("Version")
            .and_then(Value::as_str)
            .unwrap_or("1")
            .to_string();
        let created = control_at(
            router,
            row.created_at,
            "POST",
            &format!("/2015-03-31/functions/{}/aliases", row.function),
            &json!({ "Name": alias, "FunctionVersion": version }),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "case {:?}: CreateAlias must succeed, got {}",
            row.case,
            created.summary()
        );
    }
    let endpoint = given_configured_url_at(
        router,
        row.created_at,
        row.function,
        row.alias,
        "NONE",
        &Value::Null,
    )
    .await;
    grant_public_access(router, row.function, row.alias).await;
    endpoint
}

/// Assert `announced` is an address this emulator is reached at, carrying the url id behind the
/// reserved marker and nothing this service invented in its host.
///
/// `reached_at` is the endpoint the client that created the URL was configured with: an
/// announced host is either that endpoint's own host or an address literal the core bound, and
/// nothing else leads back to this process.
fn assert_announced_address(case: &str, announced: &str, reached_at: &str, url_id: &str) {
    assert!(
        announced.len() >= FUNCTION_URL_MIN_LEN && announced.len() <= FUNCTION_URL_MAX_LEN,
        "case {case:?}: the announced FunctionUrl must fit the modelled \
         {FUNCTION_URL_MIN_LEN}..{FUNCTION_URL_MAX_LEN} length, got {} in {announced:?}",
        announced.len()
    );
    let rest = announced.strip_prefix("https://").unwrap_or_else(|| {
        panic!("case {case:?}: a function URL is an https endpoint, got {announced:?}")
    });
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    // An ADDRESS a client dials: a host and the port this emulator answers it on.
    let (host, port) = authority.rsplit_once(':').unwrap_or_else(|| {
        panic!(
            "case {case:?}: the announced authority must be the host:port this emulator \
             answers on, got {authority:?} in {announced:?}"
        )
    });
    assert!(
        !host.is_empty() && port.parse::<u16>().is_ok(),
        "case {case:?}: the announced authority must be the host:port this emulator answers \
         on, got {authority:?} in {announced:?}"
    );
    // An address this emulator is REACHED at: the literal the core bound its socket on, or the
    // endpoint this very request arrived at. Never a name composed for the resource — a name
    // carrying the url id or this plane's label is one no resolver here maps back to this
    // process, which is exactly the defect under test.
    let is_an_address_literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok();
    let reached_host = ::service_common::data_plane_addressing::host_only(reached_at);
    assert!(
        is_an_address_literal || host.eq_ignore_ascii_case(reached_host),
        "case {case:?}: the announced host must be an address this emulator is reached at \
         (an address literal, or {reached_host:?}), got {host:?} in {announced:?}"
    );
    assert!(
        !host.to_ascii_lowercase().contains(PLANE_LABEL) && !host.contains(url_id),
        "case {case:?}: the announced host must carry no label composed for this resource, \
         got {host:?} in {announced:?}"
    );
    // The resource's identity, in the path this plane claims it behind.
    assert_eq!(
        path,
        format!("/{EMULATOR_NAMESPACE}/{PLANE_LABEL}/{url_id}/"),
        "case {case:?}: the announced path must name this url id behind the reserved marker, \
         got {announced:?}"
    );
}

/// RULE: every announced `FunctionUrl` names an address this emulator is reached at, and a
/// client that follows it verbatim is served by the function the URL is attached to.
#[tokio::test]
async fn a_published_function_url_names_an_address_this_emulator_is_reached_at() {
    for row in rows() {
        // One emulator per row, so each row's URL is the only one its store holds.
        let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let case = row.case;
        let endpoint = given_public_url(&router, &row).await;

        let announced = format!("https://{}{}", endpoint.host, endpoint.base_path);
        assert_announced_address(case, &announced, row.created_at, &endpoint.url_id);

        // The reader reports the same address, byte for byte: the value is resolved once, at
        // creation, so a consumer that reads it back dials what the create announced.
        let query = row
            .alias
            .map_or_else(String::new, |alias| format!("?Qualifier={alias}"));
        let fetched = control_at(
            &router,
            row.created_at,
            "GET",
            &format!("{URL_URI}/{}/url{query}", row.function),
            &Value::Null,
        )
        .await;
        assert_eq!(
            fetched.json().get("FunctionUrl").and_then(Value::as_str),
            Some(announced.as_str()),
            "case {case:?}: GetFunctionUrlConfig must report the announced address, got {}",
            fetched.summary()
        );

        // The value followed VERBATIM, and a path a consumer supplies below it.
        for (supplied, reached) in [("/", "/"), ("/orders/42", "/orders/42")] {
            let (authority, target) = addressed(&endpoint, Addressing::PublishedAuthority, supplied);
            let answer = send(&router, "GET", &authority, &target, &[], &[]).await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}/{supplied:?}: the announced address must reach the function, \
                 got {}",
                answer.summary()
            );
            let document = answer.json();
            assert_eq!(
                document.get("marker").and_then(Value::as_str),
                Some(row.marker),
                "case {case:?}/{supplied:?}: expected this URL's own function to answer, got {}",
                answer.summary()
            );
            assert_eq!(
                document.get("reached").and_then(Value::as_str),
                Some(reached),
                "case {case:?}/{supplied:?}: expected the path within the URL {reached:?}, got {}",
                answer.summary()
            );
        }
    }
}
