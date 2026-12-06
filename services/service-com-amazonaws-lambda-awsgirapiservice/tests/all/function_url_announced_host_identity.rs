// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHERE a function URL's identity sits in the value
//! `FunctionUrlConfig$FunctionUrl` announces.
//!
//! The rule under test, one level above the recorded case that filed the issue (one create
//! whose announced value named a host nothing on this machine resolves):
//!
//! > A function URL is announced at an address this emulator is reached at, and that whole
//! > address identifies the URL: the AUTHORITY is a `host:port` the core bound and the url id
//! > sits in the PATH behind the reserved data-plane marker
//! > (`https://<host:port>/_aws/lambda-url/<url-id>/`). That is how a consumer of a published
//! > endpoint uses one: it carries the announced address and supplies the request path itself,
//! > so a request to the announced address reaches the function the URL is attached to
//! > whatever path it supplies below it, that whole supplied path is the path WITHIN the URL,
//! > and two function URLs are announced at two different addresses.
//!
//! The HOST and PORT of any one replay are the environment's and are NOT the requirement:
//! this suite asserts the url id's PLACE in the value, the marker around it and the address's
//! shape, and then FETCHES the announced value against a function whose package RUNS.
//!
//! The rows differ along what the rule generalises over: the qualifier the URL is attached to
//! (the function's unpublished version and an alias), the endpoint the create was addressed at
//! (this service's own endpoint host and the emulator's loopback address), and the path a
//! consumer then supplies under the announced address (the root, a nested path, a path
//! carrying a query, and one spelled like the reserved local addressing of another URL).
//!
//! The harness (`Endpoint`, `addressed`, `given_function`, `given_configured_url_at`,
//! `grant_public_access`, `router_on`, `send`) is the one `function_url_data_plane` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::function_url_data_plane`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_url_data_plane::{
    addressed, control, given_configured_url_at, given_function, grant_public_access, router_on,
    send, Addressing, Endpoint,
};

/// The label that names this plane inside a published address, as
/// `crate::state::function_url` spells it behind the reserved data-plane namespace, and the
/// label `FunctionUrlConfig$FunctionUrl`'s documented form carries after the url id
/// (`https://<url-id>.lambda-url.<region>.on.aws`).
const PLANE_LABEL: &str = "lambda-url";

/// The reserved path segment a data plane is named behind on an address this emulator serves
/// its whole surface at (`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`).
const EMULATOR_NAMESPACE: &str = "_aws";

/// The zones AWS publishes its own endpoints in, none of which a client of this emulator
/// resolves (`service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES` lists them;
/// these two are the suffixes a function URL and a service endpoint carry).
const AWS_ZONES: [&str; 2] = ["on.aws", "amazonaws.com"];

/// The bounds the model puts on `FunctionUrl`
/// (`smithy_query(query="shape", shape="FunctionUrl")`: `@length(min: 40, max: 100)`).
const FUNCTION_URL_MIN_LEN: usize = 40;
/// See [`FUNCTION_URL_MIN_LEN`].
const FUNCTION_URL_MAX_LEN: usize = 100;

/// This service's own endpoint host, which a client that resolves AWS's own hostnames reaches
/// it at, and the emulator's own loopback address, which every other client is configured
/// with.
const SERVICE_HOST: &str = "lambda.us-east-1.amazonaws.com";
/// See [`SERVICE_HOST`].
const OWN_ENDPOINT: &str = "127.0.0.1:9297";

/// The handler every function below runs: it reports the path the event carried, so the answer
/// is the RUN's and it says which path within the URL the request reached.
fn reporting_handler(marker: &str) -> String {
    format!(
        r#"
def lambda_handler(event, context):
    return {{"marker": "{marker}", "reached": event["rawPath"], "query": event.get("rawQueryString", "")}}
"#
    )
}

/// One row: the qualifier the URL is attached to and the endpoint its create was addressed at.
struct Row {
    case: &'static str,
    function: &'static str,
    marker: &'static str,
    /// The alias the URL is attached to, `None` for the function's unpublished version.
    alias: Option<&'static str>,
    /// The endpoint the control-plane create is addressed at.
    created_at: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a URL on the unpublished version, created through this service's endpoint",
            function: "url-host-latest",
            marker: "LATEST",
            alias: None,
            created_at: SERVICE_HOST,
        },
        Row {
            case: "a URL on an alias, created through the emulator's own endpoint",
            function: "url-host-alias",
            marker: "ALIAS",
            alias: Some("live"),
            created_at: OWN_ENDPOINT,
        },
    ]
}

/// The authority of an announced URL, the port it is dialled on included, and the path the
/// value carries.
fn announced_parts(case: &str, announced: &str) -> (String, String) {
    let rest = announced.strip_prefix("https://").unwrap_or_else(|| {
        panic!("case {case:?}: a function URL is an https endpoint, got {announced:?}")
    });
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    (authority.to_string(), path.to_string())
}

/// Assert the announced value is an address this emulator is reached at and carries the url id
/// behind the reserved marker, with the endpoint's own root below it. Answers that url id.
fn assert_url_id_is_in_the_announced_address(case: &str, announced: &str) -> String {
    assert!(
        announced.len() >= FUNCTION_URL_MIN_LEN && announced.len() <= FUNCTION_URL_MAX_LEN,
        "case {case:?}: the announced FunctionUrl must fit the modelled \
         {FUNCTION_URL_MIN_LEN}..{FUNCTION_URL_MAX_LEN} length, got {} in {announced:?}",
        announced.len()
    );
    let (authority, path) = announced_parts(case, announced);
    assert!(
        authority
            .rsplit_once(':')
            .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok()),
        "case {case:?}: the announced authority must be the host:port this emulator answers \
         on, got {authority:?} in {announced:?}"
    );
    let host = ::service_common::data_plane_addressing::host_only(&authority).to_string();
    for zone in AWS_ZONES {
        assert!(
            !host.ends_with(zone),
            "case {case:?}: the announced host must not sit in a zone AWS serves ({zone}), got \
             {host:?}"
        );
    }
    let url_id = path
        .strip_prefix(&format!("/{EMULATOR_NAMESPACE}/{PLANE_LABEL}/"))
        .and_then(|rest| rest.strip_suffix('/'))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the announced path must carry the url id behind the reserved \
                 /{EMULATOR_NAMESPACE}/{PLANE_LABEL}/ marker and then the endpoint's own root, \
                 got {announced:?}"
            )
        });
    assert!(
        !url_id.is_empty()
            && url_id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
        "case {case:?}: the url id must be the opaque lowercase alphanumeric label this \
         service mints, got {url_id:?} in {announced:?}"
    );
    url_id.to_string()
}

/// Create the row's function, its alias when it has one, and the public URL whose announced
/// value is under test.
async fn given_public_url(router: &MultiServiceRouter, row: &Row) -> Endpoint {
    given_function(router, row.function, &reporting_handler(row.marker)).await;
    if let Some(alias) = row.alias {
        let published = control(
            router,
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
        let created = control(
            router,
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

/// RULE: the announced value is an address this emulator is reached at, carrying the url id in
/// its path, and that whole address identifies the URL whatever path a consumer supplies under
/// it.
#[tokio::test]
async fn the_announced_url_carries_the_url_id_in_the_address_it_is_served_at() {
    // (case, the path a consumer supplies under the announced address, the path within the URL
    // it must reach, the query)
    let supplied: &[(&str, &str, &str, &str)] = &[
        ("the endpoint's own root", "/", "/", ""),
        ("a nested path", "/orders/42", "/orders/42", ""),
        (
            "a path carrying a query",
            "/orders?page=2",
            "/orders",
            "page=2",
        ),
        (
            "a path spelled like the reserved local addressing of another URL",
            "/_aws/lambda-url/elsewhere/orders",
            "/_aws/lambda-url/elsewhere/orders",
            "",
        ),
    ];

    let mut announced_addresses: Vec<String> = Vec::new();
    for row in rows() {
        // One emulator per row, so each row's URL is the only one its store holds.
        let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let case = row.case;
        let endpoint = given_public_url(&router, &row).await;

        let announced = format!("https://{}{}", endpoint.host, endpoint.base_path);
        let url_id = assert_url_id_is_in_the_announced_address(case, &announced);
        assert_eq!(
            url_id, endpoint.url_id,
            "case {case:?}: the url id in the announced address must be the one the endpoint \
             was minted with, got {url_id:?}"
        );
        announced_addresses.push(announced.clone());

        for (supplied_case, within, reached, query) in supplied {
            // The address exactly as announced, with the consumer's own path below it.
            let (authority, target) = addressed(&endpoint, Addressing::PublishedAuthority, within);
            let answer = send(&router, "GET", &authority, &target, &[], &[]).await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}/{supplied_case:?}: the announced address must reach the \
                 function, got {}",
                answer.summary()
            );
            let document = answer.json();
            assert_eq!(
                document.get("marker").and_then(Value::as_str),
                Some(row.marker),
                "case {case:?}/{supplied_case:?}: expected this URL's own function to answer, \
                 got {}",
                answer.summary()
            );
            assert_eq!(
                document.get("reached").and_then(Value::as_str),
                Some(*reached),
                "case {case:?}/{supplied_case:?}: the whole supplied path is the path within \
                 the URL, expected {reached:?}, got {}",
                answer.summary()
            );
            assert_eq!(
                document.get("query").and_then(Value::as_str),
                Some(*query),
                "case {case:?}/{supplied_case:?}: expected the query {query:?}, got {}",
                answer.summary()
            );
        }
    }

    // Two function URLs are announced at two different addresses, which is what makes the
    // announced address the URL's identity.
    assert_ne!(
        announced_addresses.first(),
        announced_addresses.last(),
        "case \"two function URLs\": each must be announced at an address of its own, got \
         {announced_addresses:?}"
    );
}
