// SPDX-License-Identifier: CC0-1.0

//! `GetRDFGraphSummary` end to end over HTTP: the RDF reading of the stored graph that the
//! latest DFE statistics generation run counted, and the two refusals a read gets while
//! there is no such run to report.
//!
//! The rule under test: a graph summary is the projection, for the requested data model, of
//! the snapshot the latest statistics generation run took of the one stored graph — so the
//! RDF route reports the STATEMENTS that graph stands for. The reading is the one a bulk
//! load of RDF writes its statements under: a literal object is a property of its subject
//! keyed by the predicate, `rdf:type` gives the subject a class, and any other resource
//! object is a statement joining two subjects. Counted that way, `numQuads` is how many
//! statements the graph holds, `predicates` is each distinct predicate with how many
//! statements carry it, `numDistinctSubjects` is how many elements are the subject of at
//! least one statement, `classes` is the distinct classes the `rdf:type` statements name,
//! and a `subjectStructure` is one distinct set of predicates with the number of subjects
//! that have it. A property set on a RELATIONSHIP is not a statement under that reading —
//! the statement that loads an edge carries none — so it is counted in no member here.
//!
//! The summary is computed BY statistics generation, so a read while no statistics are in
//! use for the data — before any management call, after one that turned automatic generation
//! off with no run behind it, or after a delete — is refused with the modelled
//! `BadRequestException` saying the summary is disabled along with the statistics, and a read
//! while they are in use but no run has produced any is refused with the modelled
//! `StatisticsNotAvailableException`.
//!
//! The tables below span what the rule generalises over: how many elements the graph holds,
//! which predicates each carries, whether two subjects share a structure, whether a subject
//! carries a class with no literal, how many statements leave one subject, which mode a read
//! asks for and the case that mode is spelled in.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service. `neptune-db` is neptunedata's sigv4
/// signing name, and it is what routes a request to this service.
const SIGNED_FOR_NEPTUNE_DB: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/neptune-db/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The route the RDF graph summary is read at.
/// Source: smithy_query(query="operation", operation="GetRDFGraphSummary") — the http
/// binding `GET /rdf/statistics/summary` and `mode`'s `httpQuery`.
const SUMMARY_PATH: &str = "/rdf/statistics/summary";

/// The route the statistics the summary is computed by are managed at.
/// Source: smithy_query(query="digest") — `POST /propertygraph/statistics`.
const STATISTICS_PATH: &str = "/propertygraph/statistics";

/// The modes the model's `StatisticsAutoGenerationMode` enum carries, spelled out here
/// rather than imported so a wrong spelling in the handler fails this test.
/// Source: smithy_query(query="shape", shape="StatisticsAutoGenerationMode").
const REFRESH: &str = "refresh";
const ENABLE_AUTO_COMPUTE: &str = "enableAutoCompute";
const DISABLE_AUTO_COMPUTE: &str = "disableAutoCompute";

/// `RDFGraphSummaryValueMap$version` — the version of the graph summary response Neptune
/// publishes.
const SUMMARY_VERSION: &str = "v1";

/// The predicate of the statement that gives a subject a class, written as the IRI the RDF
/// vocabulary defines `rdf:type` as — the IRI an `rdf:type` statement carries.
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// The values the model's `GraphSummaryType` enum carries, as the refusal lists them.
/// Source: smithy_query(query="shape", shape="GraphSummaryType").
const GRAPH_SUMMARY_TYPES: &str = "basic, detailed";

/// The message the summary API states where the statistics it is computed by are not in use.
const SUMMARY_DISABLED: &str = "Statistics are disabled, thus summary is also disabled.";

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`) without its shape namespace, or the empty string on a
    /// success.
    fn error_code(&self) -> &str {
        self.body["__type"]
            .as_str()
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
    }

    fn detailed_message(&self) -> &str {
        self.body["detailedMessage"].as_str().unwrap_or_default()
    }

    fn request_id(&self) -> &str {
        self.body["requestId"].as_str().unwrap_or_default()
    }

    fn payload(&self) -> &Value {
        &self.body["payload"]
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "neptune-db.us-east-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_NEPTUNE_DB);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// `GetRDFGraphSummary` is `GET /rdf/statistics/summary`, with `mode` in the query string;
/// `None` sends no `mode` at all, which is the member's default (`basic`).
async fn summary(router: &MultiServiceRouter, mode: Option<&str>) -> Answer {
    let uri = match mode {
        Some(mode) => format!("{SUMMARY_PATH}?mode={mode}"),
        None => SUMMARY_PATH.to_string(),
    };
    call(router, "GET", &uri, None).await
}

/// A summary read that must succeed, with the `graphSummary` it reported.
async fn summarised(router: &MultiServiceRouter, case: &str, mode: Option<&str>) -> Value {
    let answer = summary(router, mode).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: mode {mode:?} must be served, got {} with body {:?}",
        answer.status, answer.body
    );
    // `statusCode` is "the HTTP return code of the request", bound to the response's own
    // status, so the status line above is where it is read and the body carries no copy.
    assert!(
        answer.body["statusCode"].is_null(),
        "case {case}: the return code is the response's status, not a body member, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.payload()["version"].as_str(),
        Some(SUMMARY_VERSION),
        "case {case}: expected the published response version, got {:?}",
        answer.payload()
    );
    // The wire form of a timestamp is the framework's to choose; what the read must report
    // is the instant the run that counted this summary ran.
    let computed = &answer.payload()["lastStatisticsComputationTime"];
    assert!(
        computed.as_f64().is_some_and(|instant| instant > 0.0)
            || computed.as_str().is_some_and(|text| text.contains('T')),
        "case {case}: the summary must report when the statistics were computed, got {computed:?}"
    );
    answer.payload()["graphSummary"].clone()
}

/// Write to the graph through the openCypher endpoint, the way a client fills it.
async fn write_graph(router: &MultiServiceRouter, case: &str, query: &str) {
    let answer = call(
        router,
        "POST",
        "/opencypher",
        Some(json!({ "query": query })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case}: the seed query {query:?} must be answered, got {} with body {:?}",
        answer.status, answer.body
    );
}

/// A statistics management call that must succeed. `refresh` is what performs the generation
/// run the summary is the projection of.
async fn managed(router: &MultiServiceRouter, case: &str, mode: &str) {
    let answer = call(
        router,
        "POST",
        STATISTICS_PATH,
        Some(json!({ "mode": mode })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case}: mode {mode:?} must be accepted, got {} with body {:?}",
        answer.status, answer.body
    );
}

/// Assert a read was refused as disabled: the status, the modelled error class, the message
/// the summary API states, and the two members every Neptune error carries.
fn assert_summary_disabled(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case}: expected HTTP 400, got {} with body {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "BadRequestException",
        "case {case}: expected the modelled BadRequestException, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["code"].as_str(),
        Some("BadRequestException"),
        "case {case}: the error must carry its exception class in `code`, got {:?}",
        answer.body["code"]
    );
    assert_eq!(
        answer.detailed_message(),
        SUMMARY_DISABLED,
        "case {case}: expected {SUMMARY_DISABLED:?}, got {:?}",
        answer.detailed_message()
    );
    assert!(
        !answer.request_id().is_empty(),
        "case {case}: the error must name its request, got {:?}",
        answer.body["requestId"]
    );
}

/// Assert a read was refused as statistics-not-available: statistics are in use for the
/// data, but no run has produced the counts the summary projects.
fn assert_not_available(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case}: expected HTTP 400, got {} with body {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "StatisticsNotAvailableException",
        "case {case}: expected the modelled StatisticsNotAvailableException, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.detailed_message(),
        "Statistics are not available.",
        "case {case}: expected the statistics-not-available message, got {:?}",
        answer.detailed_message()
    );
    assert!(
        !answer.request_id().is_empty(),
        "case {case}: the error must name its request, got {:?}",
        answer.body["requestId"]
    );
}

/// One graph, and the RDF summary a run over it must report. The rows differ along how many
/// elements the graph holds, which predicates each carries, whether two subjects share a
/// structure, whether a subject carries a class with no literal, whether an element is named
/// only as an object, how many statements leave one subject, and whether a relationship
/// carries a property of its own.
///
/// The list members are stated as JSON so a row states the ORDER too: every list the summary
/// reports is sorted, so two reads of one run answer the same summary.
#[derive(Debug, Clone, Copy)]
struct RdfSummaryCase {
    case: &'static str,
    /// The openCypher writes that fill the graph, in order.
    seed: &'static [&'static str],
    /// "The number of distinct subjects in the graph."
    num_distinct_subjects: i64,
    /// "The number of quads in the graph."
    num_quads: i64,
    /// "A list of the classes in the graph."
    classes: &'static str,
    /// "A list of predicates in the graph, along with the predicate counts."
    predicates: &'static str,
    /// The subject structures, which only a detailed summary reports.
    subject_structures: &'static str,
}

const SUMMARY_CASES: &[RdfSummaryCase] = &[
    RdfSummaryCase {
        case: "an empty graph is summarised as empty",
        seed: &[],
        num_distinct_subjects: 0,
        num_quads: 0,
        classes: "[]",
        predicates: "[]",
        subject_structures: "[]",
    },
    RdfSummaryCase {
        case: "one subject with a class and a literal is two statements",
        seed: &["CREATE (:Person {name: 'Alice'})"],
        num_distinct_subjects: 1,
        num_quads: 2,
        classes: r#"["Person"]"#,
        predicates: r#"[
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 1},
            {"name": 1}
        ]"#,
        subject_structures: r#"[{
            "count": 1,
            "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
        }]"#,
    },
    RdfSummaryCase {
        case: "two subjects carrying the same predicates share one structure",
        seed: &["CREATE (:Person {name: 'Alice'}), (:Person {name: 'Bob'})"],
        num_distinct_subjects: 2,
        num_quads: 4,
        classes: r#"["Person"]"#,
        predicates: r#"[
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 2},
            {"name": 2}
        ]"#,
        subject_structures: r#"[{
            "count": 2,
            "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
        }]"#,
    },
    RdfSummaryCase {
        case: "distinct classes and predicates are listed once each, sorted",
        seed: &["CREATE (:Person {name: 'Alice', age: 30}), (:City {population: 5})"],
        num_distinct_subjects: 2,
        num_quads: 5,
        classes: r#"["City", "Person"]"#,
        predicates: r#"[
            {"age": 1},
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 2},
            {"name": 1},
            {"population": 1}
        ]"#,
        subject_structures: r#"[
            {
                "count": 1,
                "predicates": ["age", "http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
            },
            {
                "count": 1,
                "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "population"]
            }
        ]"#,
    },
    RdfSummaryCase {
        case: "a subject with a class and no literal is one statement of its own",
        seed: &["CREATE (:Person {name: 'Alice'}), (:Placeholder)"],
        num_distinct_subjects: 2,
        num_quads: 3,
        classes: r#"["Person", "Placeholder"]"#,
        predicates: r#"[
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 2},
            {"name": 1}
        ]"#,
        subject_structures: r#"[
            {"count": 1, "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type"]},
            {
                "count": 1,
                "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
            }
        ]"#,
    },
    RdfSummaryCase {
        case: "a relationship is one statement whose predicate is its type, and its own \
               property key is no statement at all",
        seed: &["CREATE (:Person {name: 'Alice'})-[:KNOWS {since: 2020}]->(:Person {name: 'Bob'})"],
        num_distinct_subjects: 2,
        num_quads: 5,
        classes: r#"["Person"]"#,
        predicates: r#"[
            {"KNOWS": 1},
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 2},
            {"name": 2}
        ]"#,
        subject_structures: r#"[
            {
                "count": 1,
                "predicates": [
                    "KNOWS", "http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"
                ]
            },
            {
                "count": 1,
                "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
            }
        ]"#,
    },
    RdfSummaryCase {
        case: "an element named only as the object of a statement is no subject",
        seed: &["CREATE (:Person {name: 'Alice'})-[:KNOWS]->(stranger)"],
        num_distinct_subjects: 1,
        num_quads: 3,
        classes: r#"["Person"]"#,
        predicates: r#"[
            {"KNOWS": 1},
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 1},
            {"name": 1}
        ]"#,
        subject_structures: r#"[{
            "count": 1,
            "predicates": ["KNOWS", "http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
        }]"#,
    },
    RdfSummaryCase {
        case: "two statements leaving one subject widen that subject's structure",
        seed: &[
            "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
            "MATCH (a:Person {name: 'Alice'}) CREATE (a)-[:LIKES]->(:Person {name: 'Carol'})",
        ],
        num_distinct_subjects: 3,
        num_quads: 8,
        classes: r#"["Person"]"#,
        predicates: r#"[
            {"KNOWS": 1},
            {"LIKES": 1},
            {"http://www.w3.org/1999/02/22-rdf-syntax-ns#type": 3},
            {"name": 3}
        ]"#,
        subject_structures: r#"[
            {
                "count": 1,
                "predicates": [
                    "KNOWS", "LIKES", "http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"
                ]
            },
            {
                "count": 2,
                "predicates": ["http://www.w3.org/1999/02/22-rdf-syntax-ns#type", "name"]
            }
        ]"#,
    },
];

/// The JSON a row states a list member as.
fn stated(case: &str, member: &str, json_text: &str) -> Value {
    serde_json::from_str(json_text)
        .unwrap_or_else(|error| panic!("case {case}: {member} is not JSON ({error}): {json_text}"))
}

#[tokio::test]
async fn a_detailed_rdf_summary_reports_the_statements_the_latest_run_counted() {
    for case in SUMMARY_CASES {
        let router = emulator();
        for query in case.seed {
            write_graph(&router, case.case, query).await;
        }
        managed(&router, case.case, REFRESH).await;

        let graph_summary = summarised(&router, case.case, Some("DETAILED")).await;

        for (member, expected) in [
            ("numDistinctSubjects", case.num_distinct_subjects),
            ("numQuads", case.num_quads),
        ] {
            assert_eq!(
                graph_summary[member].as_i64(),
                Some(expected),
                "case {}: expected {member}={expected}, got {graph_summary:?}",
                case.case
            );
        }

        for (member, json_text) in [
            ("classes", case.classes),
            ("predicates", case.predicates),
            ("subjectStructures", case.subject_structures),
        ] {
            let expected = stated(case.case, member, json_text);
            assert_eq!(
                graph_summary[member], expected,
                "case {}: expected {member} {expected:?}, got {:?}",
                case.case, graph_summary[member]
            );
        }

        // Each counter counts the list beside it, so the two cannot disagree.
        for (counter, member) in [
            ("numClasses", "classes"),
            ("numDistinctPredicates", "predicates"),
        ] {
            let counted = graph_summary[member].as_array().map(|list| list.len() as i64);
            assert_eq!(
                graph_summary[counter].as_i64(),
                counted,
                "case {}: {counter} must count {member}, got {graph_summary:?}",
                case.case
            );
        }
    }
}

/// One spelling of `mode`, and whether the summary it asks for carries the subject
/// structures. The rows differ along the CASE the value is spelled in — the model's own
/// lower case, the upper case the member's documentation states, and a mixed case that is
/// neither — and along whether the request names a mode at all.
const SUMMARY_MODES: &[(Option<&str>, bool)] = &[
    (None, false),
    (Some("basic"), false),
    (Some("BASIC"), false),
    (Some("bAsIc"), false),
    (Some("detailed"), true),
    (Some("DETAILED"), true),
    (Some("DeTaIlEd"), true),
];

#[tokio::test]
async fn the_subject_structures_are_reported_only_for_the_detailed_mode() {
    let router = emulator();
    write_graph(
        &router,
        "mode spellings",
        "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
    )
    .await;
    managed(&router, "mode spellings", REFRESH).await;

    for (mode, expects_structures) in SUMMARY_MODES {
        let case = format!("mode {mode:?}");
        let graph_summary = summarised(&router, &case, *mode).await;

        // Every mode reports the counts and the lists: only the structures are "only
        // present when the request mode is DETAILED".
        assert_eq!(
            graph_summary["numQuads"].as_i64(),
            Some(5),
            "case {case}: the summary must count the stored statements, got {graph_summary:?}"
        );
        assert_eq!(
            graph_summary["classes"],
            json!(["Person"]),
            "case {case}: the summary must list the classes, got {graph_summary:?}"
        );
        if *expects_structures {
            assert_eq!(
                graph_summary["subjectStructures"],
                json!([
                    { "count": 1, "predicates": ["KNOWS", RDF_TYPE, "name"] },
                    { "count": 1, "predicates": [RDF_TYPE, "name"] },
                ]),
                "case {case}: a detailed summary reports the subject structures, got \
                 {graph_summary:?}"
            );
        } else {
            assert!(
                graph_summary["subjectStructures"].is_null(),
                "case {case}: the structures are present only for the detailed mode, got \
                 {graph_summary:?}"
            );
        }
    }
}

/// A `mode` value that names none of the modelled values, in the spelling the request
/// carries it in. The rows span what a value can be beside a listed one: empty, a word
/// outside the set, a prefix and a suffix of a listed one, a listed one with a space in
/// front of it (percent-encoded, as a query string carries it), and two values at once.
const REFUSED_SUMMARY_MODES: &[(&str, &str)] = &[
    ("", ""),
    ("verbose", "verbose"),
    ("detaile", "detaile"),
    ("detailedly", "detailedly"),
    ("%20detailed", " detailed"),
    ("basic,detailed", "basic,detailed"),
];

#[tokio::test]
async fn a_summary_mode_outside_the_modelled_values_is_refused_as_an_illegal_argument() {
    let router = emulator();
    write_graph(&router, "refused modes", "CREATE (:Person {name: 'Alice'})").await;
    managed(&router, "refused modes", REFRESH).await;

    for (sent, decoded) in REFUSED_SUMMARY_MODES {
        let case = format!("mode {sent:?}");
        let answer = summary(&router, Some(sent)).await;
        assert_eq!(
            answer.status, 400,
            "case {case}: a value naming no mode must be refused, got {} with body {:?}",
            answer.status, answer.body
        );
        // The refusal must be one of the operation's OWN modelled error classes, so an SDK
        // can dispatch on it; `IllegalArgumentException` is "an argument in a request is not
        // supported".
        assert_eq!(
            answer.error_code(),
            "IllegalArgumentException",
            "case {case}: expected the modelled IllegalArgumentException, got {:?}",
            answer.body
        );
        let message = answer.detailed_message();
        assert!(
            message.contains("mode")
                && message.contains(decoded)
                && message.contains(GRAPH_SUMMARY_TYPES),
            "case {case}: the message must name the member, the value and the accepted \
             modes, got {message:?}"
        );

        // A refused read changes nothing: the summary a listed value asks for is still
        // there.
        let graph_summary = summarised(&router, &case, Some("DETAILED")).await;
        assert_eq!(
            graph_summary["numQuads"].as_i64(),
            Some(2),
            "case {case}: a refused read must not change the stored summary, got \
             {graph_summary:?}"
        );
    }
}

#[tokio::test]
async fn a_summary_read_is_refused_while_the_statistics_it_is_computed_by_hold_no_run() {
    let router = emulator();
    write_graph(
        &router,
        "no run yet",
        "CREATE (:Person {name: 'Alice'})",
    )
    .await;

    // The engine holds no statistics state at all, so the summary is off along with the
    // statistics — in either mode, and a read must not start a state either.
    for mode in [None, Some("DETAILED")] {
        let case = format!("before any management call, mode {mode:?}");
        assert_summary_disabled(&case, &summary(&router, mode).await);
        assert_summary_disabled(&case, &summary(&router, mode).await);
    }

    // A management call that only sets how statistics are generated starts the state without
    // performing a run. With automatic generation ON the statistics are in use and there is
    // nothing computed to report yet; with it OFF nothing is generating them either, so the
    // summary is disabled along with them.
    for (mode, in_use) in [(ENABLE_AUTO_COMPUTE, true), (DISABLE_AUTO_COMPUTE, false)] {
        managed(&router, mode, mode).await;
        for asked in [None, Some("DETAILED")] {
            let case = format!("after {mode}, mode {asked:?}");
            let answer = summary(&router, asked).await;
            if in_use {
                assert_not_available(&case, &answer);
            } else {
                assert_summary_disabled(&case, &answer);
            }
        }
    }

    // A run is what makes the summary reportable — and it is in use again once it has one,
    // whatever automatic generation was last set to.
    managed(&router, "a run", REFRESH).await;
    let graph_summary = summarised(&router, "a run", Some("DETAILED")).await;
    assert_eq!(
        graph_summary["numQuads"].as_i64(),
        Some(2),
        "case a run: the run must count the stored statements, got {graph_summary:?}"
    );

    // And a delete removes the statistics state the summary is computed by, so the summary
    // is disabled with it again.
    let deleted = call(&router, "DELETE", STATISTICS_PATH, None).await;
    assert_eq!(
        deleted.status, 200,
        "case after a delete: the delete must remove the statistics, got {} with body {:?}",
        deleted.status, deleted.body
    );
    assert_summary_disabled("after a delete", &summary(&router, Some("DETAILED")).await);
}

#[tokio::test]
async fn an_rdf_summary_is_the_snapshot_of_the_run_that_computed_it() {
    let router = emulator();
    write_graph(
        &router,
        "first run",
        "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
    )
    .await;
    managed(&router, "first run", REFRESH).await;

    // Two reads of one run answer the same summary: a read reports the state and changes
    // nothing a later caller sees.
    let first = summary(&router, Some("DETAILED")).await;
    let again = summary(&router, Some("DETAILED")).await;
    assert_eq!(
        first.body, again.body,
        "case first run: a read must not change what a later read sees, got {:?} then {:?}",
        first.body, again.body
    );

    // The graph grows after the run, and the run's summary does not move with it.
    write_graph(&router, "after a later write", "CREATE (:City {population: 5})").await;
    let unchanged = summarised(&router, "after a later write", Some("DETAILED")).await;
    assert_eq!(
        unchanged,
        first.payload()["graphSummary"],
        "case after a later write: a recorded run keeps the summary it counted, got \
         {unchanged:?}"
    );

    // The next run is what counts the graph as it then stands: two more statements, one
    // more class and one more predicate.
    managed(&router, "second run", REFRESH).await;
    let recounted = summarised(&router, "second run", Some("DETAILED")).await;
    assert_eq!(
        (
            recounted["numQuads"].as_i64(),
            recounted["numDistinctSubjects"].as_i64(),
            recounted["numClasses"].as_i64(),
            recounted["numDistinctPredicates"].as_i64()
        ),
        (Some(7), Some(3), Some(2), Some(4)),
        "case second run: the later run must count the graph as it then stood, got \
         {recounted:?}"
    );
    assert_eq!(
        recounted["classes"],
        json!(["City", "Person"]),
        "case second run: the later run must list the classes it then found, got {recounted:?}"
    );
}
