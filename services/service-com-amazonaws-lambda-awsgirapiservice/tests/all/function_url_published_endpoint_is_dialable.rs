// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests that the address `CreateFunctionUrlConfig` PUBLISHES can be DIALLED as
//! published — connected to on the interface and port the announced value names, over a real
//! socket, by a client that holds nothing but that value.
//!
//! RULE under test: the value `FunctionUrlConfig$FunctionUrl` announces ("The HTTP URL
//! endpoint for your function") is an address THIS EMULATOR ANSWERS AT — an authority the
//! core itself admits as its own (`emulator_server::is_loopback_host`, the `Host` allowlist
//! of every listener it opens) and a port it bound — with the URL's identity carried where
//! the address can carry it. So a client that takes the announced value and requests it,
//! appending a path of its own unchanged, reaches the function the URL is attached to. An
//! announced name nothing on this machine resolves, or a port nothing bound, is no endpoint
//! at all however AWS-shaped it reads.
//!
//! Every row asserts the announced authority is one of this emulator's own and then DIALS it:
//! the connection is opened to the loopback interface the core binds on, at the PORT the
//! announced value names, the request target is the announced path with the client's own path
//! appended, and the `Host` is the announced authority itself. A published address that only
//! looks like one — a composed name, or a port nothing answers at — fails here.
//!
//! The rows differ along what the rule generalises over: the endpoint the control-plane
//! create was addressed at (the emulator's own loopback literal with a port, the same
//! endpoint by its loopback NAME, a bracketed IPv6 literal, this service's own AWS endpoint
//! host, and an operator's own endpoint name long enough to crowd the member's length
//! ceiling), the qualifier the URL is attached to (the function's unpublished version and an
//! alias), and the path the client appends below the announced value (none, a nested path,
//! and one carrying a query).
//!
//! The harness (`control_at`, `given_configured_url_at`, `grant_public_access`, `router_on`)
//! is the one `function_url_data_plane` builds; `tests/all/main.rs` is this binary's crate
//! root, so it is reached through `crate::function_url_data_plane`.

use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::function_url_data_plane::{
    control_at, given_configured_url_at, grant_public_access, router_on,
};
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The runtime every function below is created with, and the handler its package exposes.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// The bounds the model puts on `FunctionUrl`
/// (`smithy_query(query="shape", shape="FunctionUrl")`: `@length(min: 40, max: 100)`).
const FUNCTION_URL_MIN_LEN: usize = 40;
/// See [`FUNCTION_URL_MIN_LEN`].
const FUNCTION_URL_MAX_LEN: usize = 100;

/// The zones AWS publishes its own endpoints in, none of which a client on the machine this
/// emulator runs on resolves
/// (`service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES`; these two are the
/// suffixes a function URL and a service endpoint carry).
const AWS_ZONES: [&str; 2] = ["on.aws", "amazonaws.com"];

/// How long the condition-waiting loop below may take before it gives up, and how long one
/// exchange on the published socket may take. Both are generous: what is waited for is a
/// CONDITION, never a span of the host's clock, so a slow or loaded machine only waits
/// longer.
const READY_DEADLINE: Duration = Duration::from_secs(60);
/// See [`READY_DEADLINE`].
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(30);

/// How long the loop below waits between two looks at the state it is waiting for.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One row: the endpoint the create is addressed at and the qualifier the URL is attached to.
struct Row {
    case: &'static str,
    function: &'static str,
    marker: &'static str,
    /// The `Host` the control-plane create carries — the endpoint the client is configured
    /// with.
    created_at: &'static str,
    /// The alias the URL is attached to, `None` for the function's unpublished version.
    alias: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded case: a client configured with the emulator's own loopback \
                   endpoint",
            function: "dialable-loopback-literal",
            marker: "LOOPBACK-LITERAL",
            created_at: "127.0.0.1:9297",
            alias: None,
        },
        Row {
            case: "the same endpoint named by its loopback NAME, on an alias",
            function: "dialable-loopback-name",
            marker: "LOOPBACK-NAME",
            created_at: "localhost:9297",
            alias: Some("live"),
        },
        Row {
            case: "the same endpoint named by a bracketed IPv6 literal",
            function: "dialable-ipv6-literal",
            marker: "IPV6-LITERAL",
            created_at: "[::1]:9297",
            alias: None,
        },
        Row {
            case: "a client that resolves AWS's own hosts",
            function: "dialable-aws-host",
            marker: "AWS-HOST",
            created_at: "lambda.us-east-1.amazonaws.com",
            alias: None,
        },
        Row {
            case: "an operator's own endpoint name, long enough to crowd the member's ceiling",
            function: "dialable-operator-name",
            marker: "OPERATOR-NAME",
            created_at: "emulator.platform.eu.operators.example.internal:8443",
            alias: Some("stable"),
        },
    ]
}

/// The handler every row runs: it reports the marker of the function it is, the path the event
/// carried and the query beside it, so the answer is the RUN's and says which path within the
/// URL the dialled request reached.
fn reporting_handler(marker: &str) -> String {
    format!(
        r#"
def lambda_handler(event, context):
    return {{
        "marker": "{marker}",
        "reached": event["rawPath"],
        "query": event.get("rawQueryString", ""),
    }}
"#
    )
}

/// Create the row's function and wait for the `State` the clock owes it, by LOOKING AGAIN
/// until it is `Active` or [`READY_DEADLINE`] passes.
async fn given_active_function(router: &MultiServiceRouter, row: &Row) {
    let created = control_at(
        router,
        row.created_at,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": row.function,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": 20,
            "MemorySize": 512,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&reporting_handler(row.marker))),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {:?}: CreateFunction must answer 201, got {}",
        row.case,
        created.summary()
    );
}

/// Wait for `function` to report `Active`, looking again until it does.
async fn awaited_active(router: &MultiServiceRouter, row: &Row) {
    let deadline = tokio::time::Instant::now() + READY_DEADLINE;
    loop {
        let read = control_at(
            router,
            row.created_at,
            "GET",
            &format!("{FUNCTIONS_URI}/{}/configuration", row.function),
            &Value::Null,
        )
        .await;
        let state = read
            .json()
            .get("State")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if state == "Active" {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {:?}: the function never reached Active, last reported {state:?}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Publish the row's version and alias, for a row whose URL is attached to one.
async fn given_alias(router: &MultiServiceRouter, row: &Row) {
    let Some(alias) = row.alias else {
        return;
    };
    let published = control_at(
        router,
        row.created_at,
        "POST",
        &format!("{FUNCTIONS_URI}/{}/versions", row.function),
        &Value::Null,
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "case {:?}: PublishVersion must answer 201, got {}",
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
        &format!("{FUNCTIONS_URI}/{}/aliases", row.function),
        &json!({ "Name": alias, "FunctionVersion": version }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {:?}: CreateAlias must answer 201, got {}",
        row.case,
        created.summary()
    );
}

/// The announced value split into the authority a client resolves and dials and the path it
/// then requests.
fn announced_parts(case: &str, announced: &str) -> (String, String) {
    let rest = announced.strip_prefix("https://").unwrap_or_else(|| {
        panic!("case {case:?}: a function URL is an https endpoint, got {announced:?}")
    });
    match rest.find('/') {
        Some(at) => (rest[..at].to_string(), rest[at..].to_string()),
        None => (rest.to_string(), "/".to_string()),
    }
}

/// Assert the announced value is an address this emulator answers at, and answer the authority
/// and path a client dials it by.
fn assert_an_own_address(case: &str, announced: &str) -> (String, String) {
    assert!(
        announced.len() >= FUNCTION_URL_MIN_LEN && announced.len() <= FUNCTION_URL_MAX_LEN,
        "case {case:?}: the announced FunctionUrl must fit the modelled \
         {FUNCTION_URL_MIN_LEN}..{FUNCTION_URL_MAX_LEN} length, got {} in {announced:?}",
        announced.len()
    );
    let (authority, path) = announced_parts(case, announced);
    let host = ::service_common::data_plane_addressing::host_only(&authority).to_string();
    for zone in AWS_ZONES {
        assert!(
            !host.ends_with(zone),
            "case {case:?}: the announced host must not sit in a zone AWS serves ({zone}), got \
             {announced:?}"
        );
    }
    assert!(
        ::emulator_server::is_loopback_host(&host),
        "case {case:?}: the announced authority must be one this emulator answers at, got \
         {announced:?}"
    );
    assert!(
        path.starts_with('/') && path.ends_with('/'),
        "case {case:?}: the announced value must address the URL's own root, got {announced:?}"
    );
    (authority, path)
}

/// What the dialled socket answered.
struct Served {
    status: u16,
    raw: String,
    body: String,
}

/// Dial the published address and exchange one HTTP/1.1 request on it, as a client handed the
/// announced value does: the PORT is the one the announced authority names, the connection is
/// opened to the loopback interface the core binds its listeners on (`EMULATOR_BIND_ADDRESS`,
/// `127.0.0.1` by default — which [`assert_an_own_address`] has already proved the announced
/// host is one of the spellings of, so this dial is the announced address), and the request
/// names that authority as its `Host`. A port nothing bound fails here.
async fn dialled(case: &str, authority: &str, target: &str) -> Served {
    let port = ::service_common::data_plane_addressing::addressed_port(Some(authority))
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the published address {authority:?} carries no port to dial")
        });
    let stream = tokio::time::timeout(
        EXCHANGE_DEADLINE,
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .unwrap_or_else(|_| {
        panic!("case {case:?}: the published address {authority:?} did not accept a connection")
    });
    let mut stream = stream.unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the published address {authority:?} could not be dialled as \
             published: {error}"
        )
    });
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\ncontent-length: 0\r\n\
         connection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request was not sent: {error}"));
    let mut answered = Vec::new();
    tokio::time::timeout(EXCHANGE_DEADLINE, stream.read_to_end(&mut answered))
        .await
        .unwrap_or_else(|_| {
            panic!("case {case:?}: the published address did not answer {target:?} in time")
        })
        .unwrap_or_else(|error| panic!("case {case:?}: the answer was not read: {error}"));
    let raw = String::from_utf8_lossy(&answered).to_string();
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: no status line in {raw:?}"));
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_headers, body)| body.to_string())
        .unwrap_or_default();
    Served { status, raw, body }
}

/// RULE: every address this service publishes for a function URL is one this emulator answers
/// at, and a client that dials the announced value reaches the URL's own function — at the
/// announced root and at every path it appends below it.
#[tokio::test]
async fn a_published_function_url_is_dialled_as_published() {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let rows = rows();
    // Every function is created first and then waited for: the provisioning window of one is
    // the window of all, so the suite waits once for the condition rather than once per row.
    for row in &rows {
        given_active_function(&router, row).await;
    }
    for row in &rows {
        awaited_active(&router, row).await;
        given_alias(&router, row).await;
    }

    let mut announced_addresses: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let endpoint = given_configured_url_at(
            &router,
            row.created_at,
            row.function,
            row.alias,
            "NONE",
            &Value::Null,
        )
        .await;
        grant_public_access(&router, row.function, row.alias).await;

        let announced = format!("https://{}{}", endpoint.host, endpoint.base_path);
        let (authority, base) = assert_an_own_address(case, &announced);
        announced_addresses.push(announced.clone());

        // (the path a client appends, the path within the URL it must reach, the query)
        let appended: &[(&str, &str, &str, &str)] = &[
            ("the announced value followed verbatim", "", "/", ""),
            ("a nested path below it", "orders/42", "/orders/42", ""),
            (
                "a path carrying a query",
                "orders?page=2",
                "/orders",
                "page=2",
            ),
        ];
        for (appended_case, append, reached, query) in appended {
            let target = format!("{base}{append}");
            let served = dialled(case, &authority, &target).await;
            assert_eq!(
                served.status, 200,
                "case {case:?}/{appended_case:?}: the published address must serve \
                 {target:?}, got {}",
                served.raw
            );
            let document: Value = serde_json::from_str(&served.body).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}/{appended_case:?}: expected the function's own document, got \
                     {error}: {:?}",
                    served.body
                )
            });
            assert_eq!(
                document.get("marker").and_then(Value::as_str),
                Some(row.marker),
                "case {case:?}/{appended_case:?}: expected this URL's own function to answer, \
                 got {:?}",
                served.body
            );
            assert_eq!(
                document.get("reached").and_then(Value::as_str),
                Some(*reached),
                "case {case:?}/{appended_case:?}: expected the path within the URL to be \
                 {reached:?}, got {:?}",
                served.body
            );
            assert_eq!(
                document.get("query").and_then(Value::as_str),
                Some(*query),
                "case {case:?}/{appended_case:?}: expected the query {query:?}, got {:?}",
                served.body
            );
        }
    }

    // Each URL is published at an address of its own, which is what lets a consumer that was
    // handed one reach that URL and no other.
    for (index, address) in announced_addresses.iter().enumerate() {
        for (other, another) in announced_addresses.iter().enumerate() {
            assert!(
                index == other || address != another,
                "case \"one address per function URL\": expected every URL to be published at \
                 an address of its own, got {address:?} twice"
            );
        }
    }
}
