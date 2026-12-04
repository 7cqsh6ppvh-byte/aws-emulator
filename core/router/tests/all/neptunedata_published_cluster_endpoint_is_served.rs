// SPDX-License-Identifier: CC0-1.0

//! The address the Neptune control plane publishes for a DB cluster, DIALLED over a real
//! SOCKET: a TCP connection opened to `<DBCluster.Endpoint>:<DBCluster.Port>` and an HTTP
//! exchange over it.
//!
//! RULE: `DBCluster$Endpoint` carries no port of its own and `DBCluster$Port` is "the port
//! that the database engine is listening on", so the two together are ONE address — and since
//! the Neptune data plane (`neptunedata`, restJson1, signing name `neptune-db`) has no
//! regional endpoint of its own and is addressed at the cluster's connection endpoint and
//! nowhere else, that pair MUST be an address this emulator accepts connections on and answers
//! that API at. A port nothing is bound to, published beside a host that answers, sends a
//! client doing exactly the documented thing to an address that refuses the connection, with
//! no status, no error code and no body to classify or retry on.
//!
//! What this suite adds to its siblings, and why it exists separately from them: the VALUE the
//! pair must carry, over the table of addresses a request can arrive at and of ports a create
//! can ask for, is pinned by `neptune_cluster_endpoint_serves_the_graph_api.rs`, and the member
//! instance and the read-back by `neptune_graph_endpoint_is_dialable.rs` — both through the
//! router in process. Neither can show the one thing this report is about: that a connection
//! to the published pair is ACCEPTED. So here the assembled emulator is served on a real
//! ephemeral loopback port, the cluster is created through that socket, and the published pair
//! is then connected to and spoken HTTP over — an exchange a client cannot even begin if
//! nothing answers at that address, which is precisely how this defect showed
//! (`EndpointConnectionError`, with no status, no error code and no body). The harness, the
//! credential scope and the API version are the shared ones of this test target
//! (`crate::rds_docdb_neptune_signing_name_routing`), so no third copy of them lives here.
//!
//! The rows span the `Port` the create carries — none at all, the engine's documented default,
//! and another value in the published range — because none of them may change that the
//! published pair is an address something answers on.
//!
//! Nothing here waits for a span: the only waits are a connect's and a request's own generous
//! deadlines, and nothing asserts how long anything took.

use std::sync::Arc;
use std::time::Duration;

use aws_emulator_router::{build_router, InMemoryEngine};

use crate::query_wire::element;
use crate::rds_docdb_neptune_signing_name_routing::{authorization, API_VERSION, BOOT_STACK_SIZE};

/// The graph engine of the Amazon Neptune control plane the RDS front door serves.
const GRAPH_ENGINE: &str = "neptune";

/// The signing name an AWS SDK Neptune control-plane client signs with.
const CONTROL_PLANE_SIGNING_NAME: &str = "rds";

/// The SigV4 signing name of the Neptune graph API, which is what routes a request dialled at
/// an address whose host names no service to the neptunedata service.
const GRAPH_API_SIGNING_NAME: &str = "neptune-db";

/// The statuses `GetEngineStatusOutput$status` reports for an engine that is up.
const ENGINE_STATUSES: [&str; 2] = ["healthy", "recovery"];

/// How long a connect or one HTTP exchange on the published address may take. Generous:
/// nothing here measures the wait, only that the address answered.
const DIAL_DEADLINE: Duration = Duration::from_secs(60);

/// The name a resolver answers with the loopback interface, which is the host this emulator is
/// served at here and the one its clusters therefore publish.
const LOOPBACK_NAME: &str = "localhost";

/// One row: the `Port` the create carries, and the cluster it creates.
struct Row {
    case: &'static str,
    identifier: &'static str,
    /// The `Port` member the `CreateDBCluster` request carries, or `None` for a create that
    /// carries none.
    requested_port: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a create that names no port at all",
        identifier: "emu-socket-graph-default",
        requested_port: None,
    },
    Row {
        // `CreateDBClusterMessage$Port` of the Neptune model: "Default: 8182".
        case: "a create that names the engine's documented default",
        identifier: "emu-socket-graph-8182",
        requested_port: Some("8182"),
    },
    Row {
        // Inside the range an endpoint port may fall in ("Valid Values: 1150-65535").
        case: "a create that names another port in the published range",
        identifier: "emu-socket-graph-8183",
        requested_port: Some("8183"),
    },
];

/// One HTTP exchange over a real socket, answered as its status and the body text.
///
/// It runs on a blocking thread, so the emulator's own listener — a task of this same runtime
/// — is served while the call waits for the answer.
async fn over_the_socket(
    case: &str,
    url: String,
    method: &str,
    signing_name: &str,
    body: Option<(&'static str, String)>,
) -> (u16, String) {
    let verb = method.to_string();
    let named = case.to_string();
    let credential = authorization(signing_name);
    let dialled = url.clone();
    ::tokio::task::spawn_blocking(move || {
        let client = ::reqwest::blocking::Client::builder()
            .timeout(DIAL_DEADLINE)
            .build()
            .expect("an HTTP client");
        let verb = ::reqwest::Method::from_bytes(verb.as_bytes()).expect("a known HTTP method");
        let mut building = client
            .request(verb, &dialled)
            .header("authorization", credential);
        if let Some((content_type, payload)) = body {
            building = building.header("content-type", content_type).body(payload);
        }
        let answered = building.send().unwrap_or_else(|error| {
            panic!("case {named:?}: the address {dialled} answered nothing: {error}")
        });
        let status = answered.status().as_u16();
        (status, answered.text().unwrap_or_default())
    })
    .await
    .unwrap_or_else(|error| panic!("case {case:?}: the exchange with {url} did not finish: {error}"))
}

/// `CreateDBCluster` over the emulator's own socket, answered as the `<DBCluster>` body.
async fn create_cluster(case: &str, base: &str, row: &Row) -> String {
    let mut body = format!(
        "Action=CreateDBCluster&Version={API_VERSION}&DBClusterIdentifier={}&Engine={GRAPH_ENGINE}",
        row.identifier
    );
    if let Some(port) = row.requested_port {
        body.push_str(&format!("&Port={port}"));
    }
    let (status, answered) = over_the_socket(
        case,
        format!("{base}/"),
        "POST",
        CONTROL_PLANE_SIGNING_NAME,
        Some(("application/x-www-form-urlencoded", body)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDBCluster must be served, got {status} with {answered}"
    );
    answered
}

/// The pair one cluster publishes, held to being an address a client can compose and dial
/// before anything is sent to it: `https://<Endpoint>:<Port>/` has to parse as a URL naming
/// exactly the published port — which a host that smuggled a port or a scheme of its own
/// would break — and its host has to name the LOOPBACK interface this emulator's own socket
/// is bound on, since an AWS DNS name resolves nowhere on this machine.
fn published_pair(case: &str, cluster: &str) -> (String, u16) {
    let endpoint = element(cluster, "Endpoint");
    let port = element(cluster, "Port");
    let composed = format!("https://{endpoint}:{port}/")
        .parse::<::http::Uri>()
        .unwrap_or_else(|error| {
            panic!("case {case:?}: https://{endpoint}:{port}/ must be a dialable URL: {error}")
        });
    let dialable = composed
        .port_u16()
        .filter(|named| *named != 0)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected <Port> to be a port a client can dial, got {port:?}")
        });
    assert_eq!(
        dialable.to_string(),
        port,
        "case {case:?}: <Endpoint> carries no port of its own, so the composed URL must name \
         the published <Port>, got {composed}"
    );
    let host = composed.host().unwrap_or_default();
    assert!(
        host == LOOPBACK_NAME
            || host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<::std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback()),
        "case {case:?}: expected <Endpoint> to name the loopback interface this emulator is \
         served on — an AWS DNS name resolves nowhere on this machine — got {endpoint:?}"
    );
    (endpoint, dialable)
}

#[test]
fn a_connection_to_the_published_pair_is_accepted_and_answers_the_graph_api() {
    std::thread::Builder::new()
        .name("neptune-published-socket".to_string())
        // Assembling the whole router costs stack (`crate::boot_serve`), so it is built on a
        // thread sized for it rather than on a test thread.
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            // The signature is the emulator's own concern; these requests sign nothing, so
            // the credential scope is read for routing only.
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                // The emulator is SERVED on a socket here, so its accept loop and the
                // listeners a create opens need the IO driver and the timers.
                .enable_all()
                .build()
                .expect("a multi-thread runtime");

            runtime.block_on(async move {
                let (base, _served) =
                    ::emulator_server::serve_on_ephemeral_port(router).await;

                for row in ROWS {
                    let case = row.case;
                    let created = create_cluster(case, &base, row).await;
                    let (endpoint, port) = published_pair(case, &created);
                    // The address a client composes out of the two members, which is where
                    // every neptunedata operation of this cluster is addressed.
                    let published = format!("{endpoint}:{port}");
                    // The base the core reports for the socket it opened is the scheme and
                    // exactly that authority, so comparing the whole URL says the published
                    // pair is the address this emulator is served at and nothing else.
                    assert_eq!(
                        base,
                        format!("http://{published}"),
                        "case {case:?}: the published pair must be the address this emulator \
                         is served at, got {published:?}"
                    );

                    // THE TRANSPORT, and then the answer: the exchange below opens a
                    // connection to the published pair before it can send a byte — a client
                    // that cannot connect there fails with a connect error naming the address,
                    // which is exactly what this report records — and what comes back is the
                    // graph API's engine-status endpoint, at the root of that address, with
                    // nothing but the two published values to go on.
                    let (status, answered) = over_the_socket(
                        case,
                        format!("http://{published}/status"),
                        "GET",
                        GRAPH_API_SIGNING_NAME,
                        None,
                    )
                    .await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: GET http://{published}/status must be answered by the \
                         graph API, got {status} with {answered}"
                    );
                    let reported = ::serde_json::from_str::<::serde_json::Value>(&answered)
                        .ok()
                        .and_then(|document| {
                            document.get("status")?.as_str().map(ToString::to_string)
                        })
                        .unwrap_or_default();
                    assert!(
                        ENGINE_STATUSES.contains(&reported.as_str()),
                        "case {case:?}: expected an engine status in {ENGINE_STATUSES:?}, got \
                         {reported:?} in {answered}"
                    );
                }
            });
        })
        .expect("spawn the published-socket thread")
        .join()
        .expect("the published cluster endpoint must accept a connection and answer");
}
