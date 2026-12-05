// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHERE a function URL's identity sits in the value
//! `FunctionUrlConfig$FunctionUrl` announces.
//!
//! The rule under test, one level above the recorded case that filed the issue (one create
//! whose announced value carried the url id as a path segment):
//!
//! > A function URL is announced in the FORM AWS publishes one in:
//! > `https://<url-id>.lambda-url.<region>.<zone>/` — the url id is the FIRST LABEL of the
//! > HOST, the `lambda-url` label and the URL's own Region follow it, and the path is the
//! > endpoint's own root. That is how every consumer of a published endpoint reads one: it
//! > carries the HOST and supplies the request path itself, and a client parses the url id or
//! > the `lambda-url` label out of the host. So the announced HOST identifies the URL — a
//! > request to it reaches the function the URL is attached to whatever path it carries, and
//! > that whole path is the path WITHIN the URL — and two function URLs are announced under
//! > two different host labels.
//!
//! The HOST and PORT of any one replay are the environment's and are NOT the requirement:
//! this suite asserts the url id's PLACE in the value, the labels around it and the path, and
//! then FETCHES the announced value against a function whose package RUNS.
//!
//! The rows differ along what the rule generalises over: the qualifier the URL is attached to
//! (the function's unpublished version and an alias), the endpoint the create was addressed at
//! (this service's own endpoint host and the emulator's loopback address), and the path a
//! consumer then supplies under the announced host (the root, a nested path, a path carrying a
//! query, and one spelled like the reserved local addressing of another URL).
//!
//! The harness (`Endpoint`, `given_function`, `given_configured_url_at`,
//! `grant_public_access`, `router_on`, `send`) is the one `function_url_data_plane` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::function_url_data_plane`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_url_data_plane::{
    control, given_configured_url_at, given_function, grant_public_access, router_on, send,
    Endpoint,
};

/// The label `FunctionUrlConfig$FunctionUrl`'s documented form carries after the url id
/// (`https://<url-id>.lambda-url.<region>.on.aws`).
const PLANE_LABEL: &str = "lambda-url";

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

/// The Region the harness's credential scope names, which is the Region the URL's own function
/// lives in and so the label the announced host carries.
const REGION: &str = "us-east-1";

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

/// The host of an announced URL, without its port, and the path the value carries.
fn announced_parts(case: &str, announced: &str) -> (String, String) {
    let rest = announced.strip_prefix("https://").unwrap_or_else(|| {
        panic!("case {case:?}: a function URL is an https endpoint, got {announced:?}")
    });
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    (
        ::service_common::data_plane_addressing::host_only(authority).to_string(),
        path.to_string(),
    )
}

/// Assert the announced value carries the url id as its first host label, the documented
/// labels after it, and the endpoint's own root as its path. Answers the url id the HOST
/// names.
fn assert_url_id_is_the_host_label(case: &str, announced: &str, region: &str) -> String {
    assert!(
        announced.len() >= FUNCTION_URL_MIN_LEN && announced.len() <= FUNCTION_URL_MAX_LEN,
        "case {case:?}: the announced FunctionUrl must fit the modelled \
         {FUNCTION_URL_MIN_LEN}..{FUNCTION_URL_MAX_LEN} length, got {} in {announced:?}",
        announced.len()
    );
    let (host, path) = announced_parts(case, announced);
    assert_eq!(
        path, "/",
        "case {case:?}: the announced path must be the endpoint's own root, got {announced:?}"
    );
    let labels: Vec<&str> = host.split('.').collect();
    assert!(
        labels.len() >= 4,
        "case {case:?}: the announced host must carry the url id, the {PLANE_LABEL} label, the \
         Region and a zone, got {host:?}"
    );
    assert_eq!(
        (labels[1], labels[2]),
        (PLANE_LABEL, region),
        "case {case:?}: the labels after the url id must be {PLANE_LABEL} and the Region, got \
         {host:?}"
    );
    let url_id = labels[0];
    assert!(
        !url_id.is_empty()
            && url_id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
        "case {case:?}: the first host label must be the opaque lowercase alphanumeric url id, \
         got {url_id:?} in {announced:?}"
    );
    for zone in AWS_ZONES {
        assert!(
            !host.ends_with(zone),
            "case {case:?}: the announced host must not sit in a zone AWS serves ({zone}), got \
             {host:?}"
        );
    }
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

/// RULE: the announced value carries the url id in its HOST, and that host identifies the URL
/// whatever path a consumer supplies under it.
#[tokio::test]
async fn the_announced_url_carries_the_url_id_as_its_first_host_label() {
    // (case, the path a consumer supplies, the path within the URL it must reach, the query)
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

    let mut announced_hosts: Vec<String> = Vec::new();
    for row in rows() {
        // One emulator per row, so each row's URL is the only one its store holds.
        let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let case = row.case;
        let endpoint = given_public_url(&router, &row).await;

        let announced = format!("https://{}{}", endpoint.host, endpoint.base_path);
        let url_id = assert_url_id_is_the_host_label(case, &announced, REGION);
        assert_eq!(
            url_id, endpoint.url_id,
            "case {case:?}: the url id in the host must be the one the endpoint was minted \
             with, got {url_id:?}"
        );
        announced_hosts.push(endpoint.announced_host().to_string());

        for (supplied_case, path, reached, query) in supplied {
            let answer = send(&router, "GET", endpoint.announced_authority(), path, &[], &[]).await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}/{supplied_case:?}: the announced host must reach the function, \
                 got {}",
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

    // Two function URLs are announced under two different host labels, which is what makes
    // the host the URL's identity.
    assert_ne!(
        announced_hosts.first(),
        announced_hosts.last(),
        "case \"two function URLs\": each must be announced under a host of its own, got \
         {announced_hosts:?}"
    );
}
