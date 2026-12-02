// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for how a query whose RUN this emulator could not carry to completion
//! ends, driven over the wire (`restJson1`) through the same router the emulator serves
//! from.
//!
//! The rule every assertion here is about: the bounds on the work and the intermediate
//! values ONE evaluation may spend here are this emulator's own, so meeting one refuses
//! nothing — the query is still the in-flight query it was admitted as, and it is answered
//! with the fact that ENDS it:
//!
//! * its own SPAN running out (`queryTimeoutMilliseconds`) — `UnprocessableException`
//!   (422) with the modelled `QUERY_TIMEOUT` reason
//!   (`smithy_query(query="shape",shape="UnprocessableExceptionReason")`) and the
//!   service's sentence for a terminated operation;
//! * a `CancelQuery` request STOPPING it — `ValidationException` (400) with the modelled
//!   `QUERY_CANCELLED` reason
//!   (`smithy_query(query="shape",shape="ValidationExceptionReason")`) and the sentence
//!   for the operation a user cancelled;
//! * for a query that was going to WRITE, another query's write COMMITTING on the same
//!   graph while it was in flight: the committed write is the one that landed, so the
//!   overtaken transaction is rolled back and refused as `ConflictException` (409) with
//!   the modelled `CONCURRENT_MODIFICATION` reason
//!   (`smithy_query(query="shape",shape="ConflictExceptionReason")`), the sentence naming
//!   how many transactions this service is rolling back.
//!
//! None of these is `INTERNAL_LIMIT_EXCEEDED`: that modelled reason states a capacity of
//! the service, and a correct query that generates a large intermediate result has met no
//! capacity of anything — so every row below asserts the reason it got.
//!
//! The rows span what the rule generalises over: reading and writing queries, several
//! spans the request asks for, and each of the three facts that can end such a query. The
//! sentences are fixed text, so each is asserted in full; the rolling-back count is read
//! out of the one the service worded, because it is a fact about the store rather than a
//! constant.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_cancellation::{call, cancel_query, emulator, error_code, graph_in_service};

/// The sentence a query that did not finish within its span is answered with.
const DEADLINE_SENTENCE: &str = "Operation terminated (deadline exceeded)";

/// The sentence a query a `CancelQuery` request stopped is answered with.
const CANCELLED_SENTENCE: &str = "Operation terminated (cancelled by user)";

/// What the conflict of an overtaken write states ahead of the count it carries.
const CONFLICT_PREFIX: &str =
    "Operation failed due to conflicting concurrent operations (please retry), ";

/// What it states after that count.
const CONFLICT_SUFFIX: &str = " transactions are currently rolling back.";

/// A span far longer than the cancel and the overtaking write below need, so the cases
/// that are not about the deadline are never decided by one.
const GENEROUS_TIMEOUT_MILLIS: i64 = 30_000;

/// How long the suite is willing to wait for a condition a call it already made owes:
/// generous, and a failure rather than a hang when it never holds.
const PATIENCE: Duration = Duration::from_secs(20);

/// How often it looks again while waiting for one.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// A query generating far more rows than one evaluation here can build: two expansions of
/// a long range, which is the portable openCypher way to ask for a run that cannot
/// finish. `label` makes each text its own query.
fn unfinishable_read(label: &str) -> String {
    format!(
        "UNWIND range(1, 900000) AS a UNWIND range(1, 900000) AS b \
         RETURN count(*) AS rows_{label}"
    )
}

/// The same, as a query that would also WRITE: it sets a property on the counter node and
/// then asks for the rows nothing can build.
fn unfinishable_write(label: &str) -> String {
    format!(
        "MATCH (n:Counter) SET n.v = 1 WITH n UNWIND range(1, 800000) AS a \
         UNWIND range(1, 800000) AS b WITH n, count(*) AS rows RETURN n.v AS v_{label}"
    )
}

/// One `ExecuteQuery` call under the span `timeout_millis`.
async fn execute_query_within(
    router: &MultiServiceRouter,
    graph_identifier: &str,
    query: &str,
    timeout_millis: i64,
) -> (u16, Value) {
    call(
        router,
        "POST",
        "/queries",
        Some(graph_identifier),
        Some(json!({
            "query": query,
            "language": "OPEN_CYPHER",
            "queryTimeoutMilliseconds": timeout_millis,
        })),
    )
    .await
}

/// One `ExecuteQuery` call under the span a request that names none runs under.
async fn execute_query(
    router: &MultiServiceRouter,
    graph_identifier: &str,
    query: &str,
) -> (u16, Value) {
    call(
        router,
        "POST",
        "/queries",
        Some(graph_identifier),
        Some(json!({"query": query, "language": "OPEN_CYPHER"})),
    )
    .await
}

/// The rows a result payload carries.
fn rows(case: &str, payload: &Value) -> Value {
    Value::Array(
        payload["results"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no results array in {payload}"))
            .clone(),
    )
}

/// Wait until `ListQueries` reports a RUNNING query carrying `query` on `graph`, and
/// answer its id.
///
/// Waits for the CONDITION — the record being in flight — rather than for a span, and
/// gives up after [`PATIENCE`] with the case that was waiting.
async fn running_query_id(router: &MultiServiceRouter, case: &str, graph: &str, query: &str) -> String {
    let attempts = PATIENCE.as_millis() / LOOK_AGAIN.as_millis();
    for _ in 0..attempts {
        let (status, listed) = call(
            router,
            "GET",
            "/queries?maxResults=50&state=RUNNING",
            Some(graph),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListQueries, got {status}: {listed}"
        );
        let found = listed["queries"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no queries list in {listed}"))
            .iter()
            .find(|summary| summary["queryString"] == json!(query))
            .and_then(|summary| summary["id"].as_str().map(ToString::to_string));
        if let Some(id) = found {
            return id;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("case {case:?}: the query was never reported as RUNNING on {graph}");
}

/// Assert one refusal body: its status, its code, its modelled reason and its sentence.
fn assert_refusal(case: &str, status: u16, body: &Value, expected: u16, code: &str, reason: &str, sentence: &str) {
    assert_eq!(
        status, expected,
        "case {case:?}: expected {expected}, got {status}: {body}"
    );
    assert_eq!(
        error_code(body),
        code,
        "case {case:?}: expected a {code}, got {body}"
    );
    assert_eq!(
        body["reason"],
        json!(reason),
        "case {case:?}: expected the {reason} reason, got {body}"
    );
    assert_eq!(
        body["message"],
        json!(sentence),
        "case {case:?}: expected the sentence {sentence:?}, got {body}"
    );
}

/// Seed the counter node a writing case updates, through the data plane itself.
async fn seed_counter(router: &MultiServiceRouter, case: &str, graph: &str) {
    let (status, created) = execute_query(
        router,
        graph,
        "CREATE (n:Counter {k: 'counter', v: 0}) RETURN n.v AS v",
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from the seeding write, got {status}: {created}"
    );
}

/// RULE: a run this emulator could not carry to completion is answered with the span it
/// did not finish within — never with a limit of a service that has none.
#[tokio::test]
async fn a_run_that_could_not_finish_is_answered_at_its_deadline() {
    let (router, _engine) = emulator();
    let graph = graph_in_service(&router, "unfinished-deadline").await;
    seed_counter(&router, "the seed", &graph).await;

    // (case, the query, the span the request asks for)
    let table: &[(&str, String, i64)] = &[
        ("a read under a short span", unfinishable_read("short"), 50),
        ("a read under a longer span", unfinishable_read("longer"), 250),
        ("a write under a short span", unfinishable_write("short"), 120),
    ];

    for (case, query, timeout) in table {
        let (status, body) = execute_query_within(&router, &graph, query, *timeout).await;
        assert_refusal(
            case,
            status,
            &body,
            422,
            "UnprocessableException",
            "QUERY_TIMEOUT",
            DEADLINE_SENTENCE,
        );
    }

    // The writing row wrote nothing: a query that did not finish leaves the graph as it
    // was, so the counter still holds what the seed created.
    let (status, payload) = execute_query(&router, &graph, "MATCH (n:Counter) RETURN n.v AS v").await;
    assert_eq!(
        status, 200,
        "case \"the graph after the deadlines\": expected 200, got {status}: {payload}"
    );
    assert_eq!(
        rows("the graph after the deadlines", &payload),
        json!([{"v": 0}]),
        "case \"the graph after the deadlines\": a run that did not finish commits \
         nothing, got {payload}"
    );
}

/// RULE: a `CancelQuery` request STOPS such a query, and the caller waiting on it is
/// answered as the cancelled query it is — whether the query was going to read or write.
#[tokio::test]
async fn a_cancel_ends_a_run_that_could_not_finish() {
    let (router, _engine) = emulator();
    let graph = graph_in_service(&router, "unfinished-cancel").await;
    seed_counter(&router, "the seed", &graph).await;

    for (case, query) in [
        ("a cancelled read", unfinishable_read("cancelled")),
        ("a cancelled write", unfinishable_write("cancelled")),
    ] {
        let (answered, cancelled) = tokio::join!(
            execute_query_within(&router, &graph, &query, GENEROUS_TIMEOUT_MILLIS),
            async {
                let id = running_query_id(&router, case, &graph, &query).await;
                cancel_query(&router, &graph, &id).await
            }
        );
        let (cancel_status, cancel_body) = cancelled;
        assert_eq!(
            cancel_status, 200,
            "case {case:?}: expected 200 from CancelQuery, got {cancel_status}: {cancel_body}"
        );
        let (status, body) = answered;
        assert_refusal(
            case,
            status,
            &body,
            400,
            "ValidationException",
            "QUERY_CANCELLED",
            CANCELLED_SENTENCE,
        );
    }
}

/// RULE: a WRITE that did not finish and that another query's committed write overtook is
/// refused as the concurrent modification it is, with the transactions this service is
/// rolling back as the one value of its sentence — and the committed write is the one the
/// graph holds afterwards.
#[tokio::test]
async fn a_committed_write_overtakes_a_write_that_could_not_finish() {
    let (router, _engine) = emulator();
    let graph = graph_in_service(&router, "unfinished-conflict").await;
    seed_counter(&router, "the seed", &graph).await;

    let case = "a write overtaken by a committed one";
    let overtaken_query = unfinishable_write("overtaken");
    let (overtaken, overtaking) = tokio::join!(
        execute_query_within(&router, &graph, &overtaken_query, GENEROUS_TIMEOUT_MILLIS),
        async {
            running_query_id(&router, case, &graph, &overtaken_query).await;
            execute_query(
                &router,
                &graph,
                "MATCH (n:Counter {k: 'counter'}) SET n.v = 7 RETURN n.v AS v",
            )
            .await
        }
    );

    // The write that COMMITTED is served.
    let (status, payload) = overtaking;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from the overtaking write, got {status}: {payload}"
    );
    assert_eq!(
        rows("the overtaking write", &payload),
        json!([{"v": 7}]),
        "case {case:?}: expected the overtaking write's own value back, got {payload}"
    );

    // The write it overtook is refused as the conflict it is, and the sentence carries the
    // count this service holds rather than a constant.
    let (status, body) = overtaken;
    assert_eq!(
        status, 409,
        "case {case:?}: expected 409 for the overtaken write, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "ConflictException",
        "case {case:?}: expected a ConflictException, got {body}"
    );
    assert_eq!(
        body["reason"],
        json!("CONCURRENT_MODIFICATION"),
        "case {case:?}: expected the CONCURRENT_MODIFICATION reason, got {body}"
    );
    let message = body["message"].as_str().unwrap_or_default().to_string();
    let counted = message
        .strip_prefix(CONFLICT_PREFIX)
        .and_then(|rest| rest.strip_suffix(CONFLICT_SUFFIX))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected {CONFLICT_PREFIX:?}<n>{CONFLICT_SUFFIX:?}, got \
                 {message:?}"
            )
        });
    let rolling_back: usize = counted.parse().unwrap_or_else(|_| {
        panic!("case {case:?}: expected a transaction count in {message:?}, got {counted:?}")
    });
    assert!(
        rolling_back >= 1,
        "case {case:?}: the refused transaction is itself rolling back, so the count is at \
         least one, got {rolling_back}"
    );

    // The graph holds what the COMMITTED write wrote, and nothing of the overtaken one:
    // its `SET n.v = 1` was never applied.
    let (status, payload) = execute_query(&router, &graph, "MATCH (n:Counter) RETURN n.v AS v").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 reading the counter back, got {status}: {payload}"
    );
    assert_eq!(
        rows("the graph after the conflict", &payload),
        json!([{"v": 7}]),
        "case {case:?}: expected the committed write's value and nothing of the overtaken \
         one, got {payload}"
    );
}
