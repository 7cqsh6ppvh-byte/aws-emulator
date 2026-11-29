// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHEN a graph has a data plane to address at all, driven over the
//! wire (`restJson1`) through the same router the emulator serves from.
//!
//! The rule every assertion here is about: a graph gets its OWN endpoint — the per-graph
//! address every operation the model binds to the host prefix `{graphIdentifier}.` is
//! reached at (`smithy_query(query="operation",
//! operation="ExecuteQuery,GetGraphSummary,ListQueries,GetQuery,CancelQuery")` ->
//! endpoint) — only when its FIRST provisioning finishes, so a request addressed to a
//! graph that has never finished coming up resolves to no endpoint and is refused as the
//! resource the data plane cannot find: HTTP 404, the error class
//! `ResourceNotFoundException` in `x-amzn-errortype` and in the body's `code`, and the
//! sentence this service words a graph it cannot find with — the account the address was
//! resolved in and the identifier it named. Once the graph has come up the identical
//! request is answered, and from then on the endpoint stays registered: a graph that is
//! reconfiguring or stopped IS at that address with nothing serving behind it, so it is
//! refused by the operation's own serving gate instead, which is a different answer.
//!
//! So the tables below span what the rule generalises over rather than re-running one
//! request:
//!
//! * every way this service mints a graph that has not finished coming up — `CreateGraph`
//!   and `RestoreGraphFromSnapshot` (which report `CREATING`) and
//!   `CreateGraphUsingImportTask` (which reports `IMPORTING`), so the refusal follows from
//!   the endpoint rather than from the name of the status;
//! * every operation bound to that host prefix, with the bodies and query ids each
//!   carries;
//! * for the operation that runs a query, query texts of different shapes — well-formed,
//!   unreadable, past the length the service reads, and one asking for an explain — so no
//!   row can be answered by something the request said rather than by the address;
//! * the three answers one address space has: no graph at all (403 "Authentication
//!   Failed"), a graph with no endpoint yet (this 404), and a registered endpoint that is
//!   not serving (the operation's own refusal).
//!
//! The status a graph is coming up in is held by pushing the instant the clock owes its
//! provisioning out, through the store the service itself reads — never by waiting — so no
//! assertion here depends on how fast the host runs; releasing it puts the transition back
//! in the past and the suite then polls `GetGraph` for the CONDITION that the graph serves.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_neptunegraph_amazonneptunegraph::state::{
    service_state, MAX_QUERY_STRING_CHARS, PROVISIONING_SPAN,
};
use smithy_server_runtime::MultiServiceRouter;

use super::query_cancellation::{admit_query, call, emulator, error_code, REGION};

/// The query id the two operations that address ONE query by id send.
const QUERY_ID: &str = "0f1e2d3c-4b5a-4968-8877-665544332211";

/// The text of that query, and of the well-formed query every row that is not about the
/// query text runs.
const QUERY_TEXT: &str = "MATCH (n) RETURN count(n) AS nodes";

/// An IAM role ARN matching the modelled `RoleArn` pattern
/// `^arn:aws[^:]*:iam::\d{12}:(role|role/service-role)(/[\w+=,.@-]+)+$`, for the one
/// graph-minting operation that starts an import.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/NeptuneLoadFromS3";

/// How far out the instant a graph's provisioning falls due is pushed while the suite
/// fires the requests that must be refused: long enough that no scheduling delay can let
/// the transition fall due mid-table, and never slept on by anything.
const HELD: Duration = Duration::from_secs(600);

/// Every operation the model reaches at a graph's OWN endpoint, as (operation, method,
/// path, body).
///
/// Source: the operations' `endpoint` traits and HTTP bindings
/// (`smithy_query(query="operation",operation="ExecuteQuery,GetGraphSummary,ListQueries,GetQuery,CancelQuery")`;
/// `ExecuteQuery` binds `queryString` as the body member `query`).
fn host_prefixed_requests() -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    vec![
        (
            "GetGraphSummary",
            "GET",
            "/summary?mode=BASIC".to_string(),
            None,
        ),
        (
            "ListQueries",
            "GET",
            "/queries?maxResults=10".to_string(),
            None,
        ),
        ("GetQuery", "GET", format!("/queries/{QUERY_ID}"), None),
        ("CancelQuery", "DELETE", format!("/queries/{QUERY_ID}"), None),
        (
            "ExecuteQuery",
            "POST",
            "/queries".to_string(),
            Some(json!({"query": QUERY_TEXT, "language": "OPEN_CYPHER"})),
        ),
    ]
}

/// Dispatch one request to a graph's own endpoint and answer the status, the
/// `x-amzn-errortype` header the error CLASS travels in, and the parsed body.
async fn addressed_call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    graph_identifier: &str,
    body: Option<Value>,
) -> (u16, Option<String>, Value) {
    let payload = body.map_or_else(Vec::new, |value| {
        serde_json::to_vec(&value).expect("a JSON request body serializes")
    });
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("graphIdentifier", graph_identifier)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/neptune-graph/\
                 aws4_request, SignedHeaders=host, Signature=deadbeef"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, error_type, parsed)
}

/// The whole sentence the door states for a graph with no endpoint registered under it.
///
/// Written out here rather than reached from the service's own builder, so the suite
/// states the expectation independently of the code under test; the account is read from
/// the framework, which is the one account every request of this emulator is served for.
fn unregistered_message(graph_id: &str) -> String {
    format!(
        "No graph found for customer [{}] with graph id [{graph_id}]",
        engine::emulator_account_id()
    )
}

/// Move the instant the clock owes `graph_id`'s provisioning by `hold`, so the graph stays
/// in the status it is coming up in for as long as a table needs — or, with `hold` zero,
/// so that transition falls due now.
///
/// Written through the SAME store the service reads, which is where the due instant lives;
/// nothing sleeps for it.
fn hold_provisioning(engine: &Arc<engine::InMemoryEngine>, graph_id: &str, hold: Duration) {
    let state = service_state(&**engine).expect("the neptune-graph store is mounted");
    let mut store = state.lock();
    let graph = store
        .graphs
        .get_mut(graph_id)
        .expect("the graph was created over the wire");
    let pending = graph
        .pending
        .as_mut()
        .expect("a graph that is still coming up owes a transition");
    pending.due = Instant::now() + hold;
}

/// Poll `GetGraph` until the graph reports `AVAILABLE`.
///
/// It waits for the CONDITION a read reports, with a deadline far past the span the
/// provisioning is owed, rather than for a fixed time.
async fn wait_until_serving(router: &MultiServiceRouter, case: &str, graph_id: &str) {
    for _ in 0..200 {
        let (status, graph) = call(router, "GET", &format!("/graphs/{graph_id}"), None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetGraph, got {status}: {graph}"
        );
        if graph["status"] == json!("AVAILABLE") {
            return;
        }
        tokio::time::sleep(PROVISIONING_SPAN / 4).await;
    }
    panic!("case {case:?}: the graph {graph_id} never reported AVAILABLE");
}

/// The status `GetGraph` reports for one graph right now.
async fn reported_status(router: &MultiServiceRouter, graph_id: &str) -> String {
    let (status, graph) = call(router, "GET", &format!("/graphs/{graph_id}"), None, None).await;
    assert_eq!(
        status, 200,
        "case reading {graph_id}: expected 200 from GetGraph, got {status}: {graph}"
    );
    graph["status"]
        .as_str()
        .unwrap_or_else(|| panic!("case reading {graph_id}: no status in {graph}"))
        .to_string()
}

/// Mint a graph with `CreateGraph` and answer its id.
async fn created_graph(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/graphs",
        None,
        Some(json!({"graphName": name, "provisionedMemory": 16})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateGraph, got {status}: {created}"
    );
    created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no id in {created}"))
        .to_string()
}

/// Mint a graph by restoring a snapshot of one that is already serving, and answer its id.
async fn restored_graph(router: &MultiServiceRouter, name: &str) -> String {
    let source = created_graph(router, &format!("{name}-source")).await;
    wait_until_serving(router, name, &source).await;
    let (status, snapshot) = call(
        router,
        "POST",
        "/snapshots",
        None,
        Some(json!({"graphIdentifier": source, "snapshotName": format!("{name}-snapshot")})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateGraphSnapshot, got {status}: {snapshot}"
    );
    let snapshot_id = snapshot["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no id in {snapshot}"))
        .to_string();
    // The snapshot holds a complete copy only once the capture the clock owes it is
    // through, which a restore of it waits for: polled for that CONDITION.
    for attempt in 0..200 {
        let (status, read) = call(
            router,
            "GET",
            &format!("/snapshots/{snapshot_id}"),
            None,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected 200 from GetGraphSnapshot, got {status}: {read}"
        );
        if read["status"] == json!("AVAILABLE") {
            break;
        }
        assert!(
            attempt < 199,
            "case {name:?}: the snapshot {snapshot_id} never became AVAILABLE"
        );
        tokio::time::sleep(PROVISIONING_SPAN / 4).await;
    }
    let (status, restored) = call(
        router,
        "POST",
        &format!("/snapshots/{snapshot_id}/restore"),
        None,
        Some(json!({"graphName": name, "provisionedMemory": 16})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from RestoreGraphFromSnapshot, got {status}: {restored}"
    );
    restored["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no id in {restored}"))
        .to_string()
}

/// Mint a graph with `CreateGraphUsingImportTask`, which provisions and loads it in one
/// call, and answer its id.
async fn imported_graph(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/importtasks",
        None,
        Some(json!({
            "graphName": name,
            "source": "s3://example-bucket/data/",
            "roleArn": ROLE_ARN,
            "format": "CSV",
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateGraphUsingImportTask, got {status}: {created}"
    );
    created["graphId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no graphId in {created}"))
        .to_string()
}

/// Assert one answer is the front door's refusal of an address with no endpoint behind it.
fn assert_unregistered(case: &str, graph_id: &str, answer: (u16, Option<String>, Value)) {
    let (status, error_type, body) = answer;
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404, got {status}: {body}"
    );
    assert_eq!(
        error_type.as_deref(),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected the error class in x-amzn-errortype, got {error_type:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected code ResourceNotFoundException, got {body}"
    );
    let wanted = unregistered_message(graph_id);
    let actual = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        actual, wanted,
        "case {case:?}: expected message {wanted:?}, got {actual:?}"
    );
    assert!(
        body["requestId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "case {case:?}: expected a requestId naming the response, got {body}"
    );
}

/// RULE: a graph that has not finished coming up for the first time has no endpoint of its
/// own, so every operation addressed to it is refused 404 `ResourceNotFoundException`
/// naming the account and the identifier — and the identical request is answered once the
/// graph serves.
///
/// The rows span every way this service mints such a graph (two of them reporting
/// `CREATING`, one `IMPORTING`) crossed with every operation bound to that host prefix.
#[tokio::test]
async fn a_graph_that_has_not_finished_coming_up_has_no_data_plane_to_address() {
    let (router, engine) = emulator();

    // (case, the id of a graph that is still coming up, the status it reports while it
    // does) — one row per graph-minting operation of this service.
    let created = created_graph(&router, "registration-created").await;
    hold_provisioning(&engine, &created, HELD);
    let restored = restored_graph(&router, "registration-restored").await;
    hold_provisioning(&engine, &restored, HELD);
    let imported = imported_graph(&router, "registration-imported").await;
    hold_provisioning(&engine, &imported, HELD);
    let coming_up = [
        ("CreateGraph", created, "CREATING"),
        ("RestoreGraphFromSnapshot", restored, "CREATING"),
        ("CreateGraphUsingImportTask", imported, "IMPORTING"),
    ];

    for (minted_by, graph, transient) in &coming_up {
        // The control plane's own read says the graph is there and is still coming up, so
        // the refusals below are about its endpoint and not about a missing record.
        let reported = reported_status(&router, graph).await;
        assert_eq!(
            &reported, transient,
            "case a graph minted by {minted_by}: expected {transient} while it comes up, \
             got {reported:?}"
        );
        for (operation, method, path, body) in host_prefixed_requests() {
            let case = format!("{operation} on a graph minted by {minted_by}");
            let answer = addressed_call(&router, method, &path, graph, body).await;
            assert_unregistered(&case, graph, answer);
        }
    }

    // Released: the provisioning the clock owes each graph falls due, so each gets its
    // endpoint — and the SAME five requests are answered for every one of them.
    for (minted_by, graph, _) in &coming_up {
        hold_provisioning(&engine, graph, Duration::ZERO);
        wait_until_serving(&router, minted_by, graph).await;
        // The two operations that address one query by id have a query to find once the
        // door is open, so a 200 from them is the door and not an empty query store.
        admit_query(&engine, graph, QUERY_ID, QUERY_TEXT, true);
        for (operation, method, path, body) in host_prefixed_requests() {
            let case = format!("{operation} on the graph minted by {minted_by}, now serving");
            let (status, _, answered) = addressed_call(&router, method, &path, graph, body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a serving graph answers its own data plane, got {status}: \
                 {answered}"
            );
        }
    }
}

/// RULE, the same one from the other side: the refusal is a function of the ADDRESS, so it
/// cannot depend on what the request carries.
///
/// The rows span the query texts the operation that runs one can be sent — a well-formed
/// read, text no openCypher parser can read, a text past the length this service reads, and
/// a request asking for an explain instead of results — plus the two operations that name a
/// query by id, with ids of different forms. Every one of them is the identical refusal.
#[tokio::test]
async fn the_refusal_of_an_unregistered_endpoint_does_not_depend_on_the_request() {
    let (router, engine) = emulator();
    let graph = created_graph(&router, "registration-request-shapes").await;
    hold_provisioning(&engine, &graph, HELD);

    let oversized = format!("RETURN 1 // {}", "x".repeat(MAX_QUERY_STRING_CHARS));
    // (case, the body `ExecuteQuery` is sent) — each body would earn a DIFFERENT answer
    // from the operation behind the door: results, a malformed-query refusal, a
    // too-large refusal, an unsupported-explain refusal.
    let bodies: Vec<(&str, Value)> = vec![
        (
            "a well-formed read",
            json!({"query": QUERY_TEXT, "language": "OPEN_CYPHER"}),
        ),
        (
            "a write",
            json!({"query": "CREATE (n:Person {name: 'ada'}) RETURN n", "language": "OPEN_CYPHER"}),
        ),
        (
            "text no parser can read",
            json!({"query": "MATCH ( RETURN", "language": "OPEN_CYPHER"}),
        ),
        (
            "a text past the length the service reads",
            json!({"query": oversized, "language": "OPEN_CYPHER"}),
        ),
        (
            "a request for an explain",
            json!({"query": QUERY_TEXT, "language": "OPEN_CYPHER", "explain": "DETAILS"}),
        ),
    ];
    for (case, body) in bodies {
        let answer = addressed_call(&router, "POST", "/queries", &graph, Some(body)).await;
        assert_unregistered(case, &graph, answer);
    }

    // And the operations that name a query by id, for ids of different forms: the store
    // holds none of them, which is a refusal of its own that is never reached either.
    for query_id in ["0", QUERY_ID, "a-query-id-no-store-holds"] {
        for (operation, method) in [("GetQuery", "GET"), ("CancelQuery", "DELETE")] {
            let case = format!("{operation} naming the query {query_id:?}");
            let answer = addressed_call(
                &router,
                method,
                &format!("/queries/{query_id}"),
                &graph,
                None,
            )
            .await;
            assert_unregistered(&case, &graph, answer);
        }
    }
}

/// RULE: an endpoint, once registered, STAYS registered — so a graph that has come up and
/// is then not serving is at its address with nothing behind it, and is refused by the
/// operation's own gate rather than as a graph the data plane cannot find.
///
/// The rows span the three answers one host-prefixed address space has: a graph with no
/// endpoint yet, the same graph once it has one and is not serving (reconfiguring, and
/// stopped), and an identifier no graph holds at all.
#[tokio::test]
async fn a_registered_endpoint_that_is_not_serving_is_refused_by_the_operations_own_gate() {
    let (router, engine) = emulator();
    let graph = created_graph(&router, "registration-keeps-its-endpoint").await;

    // Before: no endpoint at all.
    hold_provisioning(&engine, &graph, HELD);
    let answer = addressed_call(&router, "GET", "/summary?mode=BASIC", &graph, None).await;
    assert_unregistered("a graph still coming up", &graph, answer);
    hold_provisioning(&engine, &graph, Duration::ZERO);
    wait_until_serving(&router, "the graph under test", &graph).await;

    // (case, the request that takes the graph out of service, the status it reports) —
    // both ways a serving graph stops serving without being deleted.
    let out_of_service: Vec<(&str, &str, String, Option<Value>, &str)> = vec![
        (
            "a reconfiguring graph",
            "PATCH",
            format!("/graphs/{graph}"),
            Some(json!({"publicConnectivity": true})),
            "UPDATING",
        ),
        (
            "a stopping graph",
            "POST",
            format!("/graphs/{graph}/stop"),
            None,
            "STOPPING",
        ),
    ];
    for (case, method, path, body, transient) in out_of_service {
        // The row starts from a graph that IS serving, whatever the row before it left
        // the record in: polled for that condition rather than timed.
        wait_until_serving(&router, case, &graph).await;
        let (status, moved) = call(&router, method, &path, None, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from the call that takes the graph out of \
             service, got {status}: {moved}"
        );
        hold_provisioning(&engine, &graph, HELD);
        let reported = reported_status(&router, &graph).await;
        assert_eq!(
            reported, transient,
            "case {case:?}: expected {transient}, got {reported:?}"
        );

        // The address still resolves, so what answers is the operation behind the door:
        // the query endpoint's own server-side "not right now", and the summary's
        // modelled refusal naming the status that was read. Neither is the door's 404.
        let (status, _, body) = addressed_call(
            &router,
            "POST",
            "/queries",
            &graph,
            Some(json!({"query": QUERY_TEXT, "language": "OPEN_CYPHER"})),
        )
        .await;
        assert_eq!(
            status, 500,
            "case {case:?}: expected 500 from ExecuteQuery, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "InternalServerErrorException",
            "case {case:?}: unexpected error code in {body}"
        );
        assert_eq!(
            body["message"],
            json!("Request cannot be processed as graph is unavailable"),
            "case {case:?}: unexpected message in {body}"
        );

        let (status, _, body) =
            addressed_call(&router, "GET", "/summary?mode=BASIC", &graph, None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from GetGraphSummary, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: unexpected error code in {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(transient) && message.contains(graph.as_str()),
            "case {case:?}: expected the graph and the status that was read in the \
             refusal, got {message:?}"
        );

        // Let the transition the clock owes fall due again, so the next row starts from
        // the status that call left behind.
        hold_provisioning(&engine, &graph, Duration::ZERO);
    }

    // And an identifier NO graph holds is the third answer: there is nothing at that
    // address to have an endpoint or a status, so the request is not accepted at all.
    let (status, error_type, body) =
        addressed_call(&router, "GET", "/summary?mode=BASIC", "g-0000000000", None).await;
    assert_eq!(
        status, 403,
        "case an identifier no graph holds: expected 403, got {status}: {body}"
    );
    assert_eq!(
        error_type.as_deref(),
        Some("AccessDeniedException"),
        "case an identifier no graph holds: expected the error class in x-amzn-errortype, \
         got {error_type:?}"
    );
    assert_eq!(
        body["message"],
        json!("Authentication Failed"),
        "case an identifier no graph holds: unexpected message in {body}"
    );
}
