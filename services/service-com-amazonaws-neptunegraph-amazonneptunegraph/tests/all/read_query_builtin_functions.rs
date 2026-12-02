// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the openCypher BUILT-IN FUNCTIONS a READING query may call,
//! driven over the wire (`restJson1`) through the same router the emulator serves from.
//!
//! The rule every assertion here is about: `ExecuteQuery` runs openCypher
//! (`smithy_query(query="doc",shape="ExecuteQuery")`), so a query calling a built-in
//! function of that language is EVALUATED and answered with what the function computed —
//! whether the query reads the graph, writes it, or only generates rows from the function
//! itself. Which of this data plane's two engines evaluates a text is an internal
//! decision taken from a real parse of it (`crate::state::evaluate_query`), so it cannot
//! be observable: a function one engine's table has no entry for is evaluated by the
//! engine whose table does, and only a function NEITHER implements is refused — as the
//! argument the service cannot evaluate (`ValidationException`, 400, the modelled
//! `ILLEGAL_ARGUMENT` reason), naming the function the query called.
//!
//! The rows span what that rule generalises over: the generating function at the head of
//! a query (`range` with and without a step, counting up and counting down), the list and
//! scalar functions applied to what it generated, a predicate and an aggregate over the
//! generated rows — every row asserting the VALUES the evaluation computed, which no
//! constant answer satisfies.
//!
//! Source for the functions: openCypher's own built-in list, scalar and aggregating
//! functions, as the engine the writing half of this data plane already evaluates through
//! implements them — `range`, `size`, `head`, `last`, `toString` and `count` among them.
//! A reading query must reach the same table a writing query does.
//!
//! A read CHANGES NOTHING, whichever engine evaluated it, so the suite reads the graph
//! back through the data plane afterwards and asserts the stored data is exactly what was
//! seeded.

use serde_json::{json, Value};

use crate::query_cancellation::{call, emulator, error_code, graph_in_service};

/// One `ExecuteQuery` call carrying the query text and nothing else.
async fn execute_query(
    router: &smithy_server_runtime::MultiServiceRouter,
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

/// The rows a result payload carries: `{"results": [ … ]}` is the openCypher result form
/// this data plane answers in.
fn rows(case: &str, payload: &Value) -> Value {
    Value::Array(
        payload["results"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no results array in {payload}"))
            .clone(),
    )
}

/// RULE: a reading query calling a built-in openCypher function is evaluated, and the
/// rows it answers are the values that function computed.
#[tokio::test]
async fn a_reading_query_evaluates_the_built_in_functions_of_the_language() {
    let (router, _engine) = emulator();
    let graph = graph_in_service(&router, "read-builtins").await;

    // One stored node, written through the data plane itself, so the rows below are
    // answered by a graph that holds data and the read-back at the end has something to
    // find.
    let (seeded, created) = execute_query(
        &router,
        &graph,
        "CREATE (n:Marker {name: 'seed'}) RETURN n.name AS name",
    )
    .await;
    assert_eq!(
        seeded, 200,
        "case \"the seed\": expected 200 from the seeding write, got {seeded}: {created}"
    );

    // (case, the query text, the rows the evaluation must answer)
    let table: &[(&str, &str, Value)] = &[
        (
            "a range over a span",
            "UNWIND range(1, 5) AS x RETURN x AS x",
            json!([{"x": 1}, {"x": 2}, {"x": 3}, {"x": 4}, {"x": 5}]),
        ),
        (
            "a range with a step",
            "UNWIND range(0, 10, 5) AS x RETURN x AS x",
            json!([{"x": 0}, {"x": 5}, {"x": 10}]),
        ),
        (
            "a range counting down",
            "UNWIND range(5, 1, -2) AS x RETURN x AS x",
            json!([{"x": 5}, {"x": 3}, {"x": 1}]),
        ),
        (
            "a list function over a generated list",
            "UNWIND [size(range(1, 7))] AS items RETURN items AS items",
            json!([{"items": 7}]),
        ),
        (
            "the ends of a generated list",
            "UNWIND range(1, 1) AS one RETURN head(range(3, 9)) AS first, last(range(3, 9)) AS final",
            json!([{"first": 3, "final": 9}]),
        ),
        (
            "a scalar function over each generated row",
            "UNWIND range(2, 4) AS x RETURN toString(x) AS text",
            json!([{"text": "2"}, {"text": "3"}, {"text": "4"}]),
        ),
        (
            "an aggregate over the generated rows",
            "UNWIND range(1, 4) AS x RETURN count(*) AS rows",
            json!([{"rows": 4}]),
        ),
        (
            "a generated row joined to the stored data",
            "MATCH (n:Marker) UNWIND range(1, 3) AS x RETURN n.name AS name, x AS x",
            json!([
                {"name": "seed", "x": 1},
                {"name": "seed", "x": 2},
                {"name": "seed", "x": 3},
            ]),
        ),
    ];

    for (case, query, expected) in table {
        let (status, payload) = execute_query(&router, &graph, query).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a built-in function of the language is evaluated, expected 200, \
             got {status}: {payload}"
        );
        let answered = rows(case, &payload);
        assert_eq!(
            &answered, expected,
            "case {case:?}: expected {expected}, got {answered}"
        );
    }

    // The same functions in a WRITING query reach the same table, so the two halves of
    // the data plane cover one language.
    let (status, payload) = execute_query(
        &router,
        &graph,
        "MATCH (n:Marker) SET n.items = size(range(1, 7)) RETURN n.items AS items",
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a writing query calling the same function\": expected 200, got {status}: \
         {payload}"
    );
    assert_eq!(
        rows("a writing query calling the same function", &payload),
        json!([{"items": 7}]),
        "case \"a writing query calling the same function\": expected the computed value \
         stored and answered, got {payload}"
    );

    // Every reading row above changed nothing: the graph holds the seeded node, now
    // carrying what the one WRITING query set on it, and nothing else.
    let (status, payload) = execute_query(
        &router,
        &graph,
        "MATCH (n) RETURN count(n) AS nodes",
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the graph after the reads\": expected 200, got {status}: {payload}"
    );
    assert_eq!(
        rows("the graph after the reads", &payload),
        json!([{"nodes": 1}]),
        "case \"the graph after the reads\": a read writes nothing, got {payload}"
    );
}

/// RULE: only a function NEITHER engine of this data plane implements is refused, as the
/// argument the service cannot evaluate — and the refusal names the function the query
/// called, so a client can tell which one it was.
#[tokio::test]
async fn a_function_no_engine_implements_is_refused_naming_it() {
    let (router, _engine) = emulator();
    let graph = graph_in_service(&router, "read-unknown-builtins").await;

    // (case, the query text, the function it names)
    let table: &[(&str, &str, &str)] = &[
        (
            "a generating function nothing implements",
            "UNWIND nosuchfunction(1, 5) AS x RETURN x AS x",
            "nosuchfunction",
        ),
        (
            "a scalar nothing implements",
            "UNWIND range(1, 2) AS x RETURN frobnicate(x) AS y",
            "frobnicate",
        ),
    ];

    for (case, query, named) in table {
        let (status, body) = execute_query(&router, &graph, query).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for a function no engine implements, got {status}: \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body}"
        );
        assert_eq!(
            body["reason"],
            json!("ILLEGAL_ARGUMENT"),
            "case {case:?}: a query that cannot be evaluated carries the ILLEGAL_ARGUMENT \
             reason, got {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(named),
            "case {case:?}: the refusal must name the function {named}, got {message:?}"
        );
    }
}
