// SPDX-License-Identifier: CC0-1.0

//! The statistics endpoints of a cluster whose DFE generates no statistics, end to end over
//! HTTP, and the RDF (SPARQL) statistics family they are reached beside.
//!
//! The rule under test: the DFE's statistics generation is a property of the HARDWARE the
//! cluster's writer runs on — a writer on a burstable performance DB instance class (the
//! `db.t*` families) generates none at all — so every statistics ROUTE of such a cluster is
//! refused with HTTP 400 `BadRequestException` and the message "Statistics is disabled: "
//! followed by that route, whatever statistics state the engine holds and however many
//! management calls precede it. A cluster whose writer runs any other class, and an engine
//! answering for no provisioned cluster at all, answer those routes as usual: a read with no
//! generation run behind it is the modelled `StatisticsNotAvailableException`, a management
//! call is served, and a delete that found nothing says so.
//!
//! The class is read from the cluster the CONTROL PLANE provisioned — the shared directory
//! both planes read — so each case below records a cluster exactly as that plane records one
//! and this plane configures nothing.
//!
//! The tables span what the rule generalises over: both burstable families (Intel and
//! Graviton) at more than one size, the non-burstable purposes a graph cluster is offered on,
//! a cluster whose writer class nothing recorded, no cluster at all, and — for the routes —
//! each statistics family (property graph and RDF), each method bound to its route, and each
//! generation mode a management call can name.
//!
//! `DELETE /sparql/statistics` is absent from the routes below because no handler serves
//! `DeleteSparqlStatistics` yet (`src/ops/SKIPPED_STUBS.md`): it is modelled-but-unwired, so
//! a request on it never reaches this service's statistics state.
//!
//! The RDF statistics family also has a rule of its own under test here: it reports the
//! characteristic sets of the RDF READING of the stored graph — one signature per distinct set
//! of predicates a subject carries, where a label is an `rdf:type` statement — which is a
//! different count from the property-graph reading of the same graph, and the two families
//! keep their own record, so a management call on one says nothing about the other.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the handler,
//! the persisted state and serialization — the same path a client takes.

use std::sync::Arc;
use std::time::SystemTime;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::state;
use service_com_amazonaws_neptunedata_amazonneptunedataplane::state::GraphClusterConfiguration;
use service_com_amazonaws_neptunedata_amazonneptunedataplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service. `neptune-db` is neptunedata's sigv4
/// signing name, and it is what routes a request to this service.
const SIGNED_FOR_NEPTUNE_DB: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/neptune-db/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The route the property-graph statistics operations are bound to.
/// Source: smithy_query(query="digest") — the `http` binding of `GetPropertygraphStatistics`,
/// `ManagePropertygraphStatistics` and `DeletePropertygraphStatistics`.
const PROPERTYGRAPH_STATISTICS: &str = "/propertygraph/statistics";

/// The route the RDF (SPARQL) statistics operations are bound to.
/// Source: smithy_query(query="digest") — the `http` binding of `GetSparqlStatistics`,
/// `ManageSparqlStatistics` and `DeleteSparqlStatistics`.
const SPARQL_STATISTICS: &str = "/sparql/statistics";

/// The fixed text a disabled statistics route is refused with, the route following it.
const DISABLED_PREFIX: &str = "Statistics is disabled: ";

/// The three values the model's `StatisticsAutoGenerationMode` enum carries, spelled out here
/// rather than imported so a wrong spelling in a handler fails this test.
/// Source: smithy_query(query="shape", shape="StatisticsAutoGenerationMode").
const DISABLE_AUTO_COMPUTE: &str = "disableAutoCompute";
const ENABLE_AUTO_COMPUTE: &str = "enableAutoCompute";
const REFRESH: &str = "refresh";

/// `Statistics$statisticsId` when no run has produced statistics: "A value of -1 indicates
/// that no statistics have been generated".
const NO_STATISTICS: &str = "-1";

/// One emulator: a router carrying only this service, over one shared engine, and the engine
/// itself so a test can record a provisioned cluster the way the control plane records one.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// Record a provisioned cluster the way the Neptune control plane records one, with
/// `writer_instance_class` as the class its writer member runs (`None` for a cluster whose
/// writer no control plane has reported one for).
fn provision_cluster(emulator: &Emulator, writer_instance_class: Option<&str>) {
    let directory = state::GraphDbClusters::of(&*emulator.engine)
        .expect("the shared engine vends the cluster directory");
    directory.provision(
        "graph-under-test",
        GraphClusterConfiguration {
            engine_version: "1.4.8.0".to_string(),
            iam_database_authentication_enabled: false,
            audit_log_enabled: false,
            slow_query_log_enabled: false,
            provisioned_at: SystemTime::now(),
            writer_instance_class: writer_instance_class.map(str::to_string),
        },
    );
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

/// One statistics request: how it is made, and the route its disabled refusal must name.
#[derive(Debug, Clone, Copy)]
struct StatisticsCall {
    case: &'static str,
    method: &'static str,
    route: &'static str,
    /// The `mode` a management call carries; `None` for a request with no body.
    mode: Option<&'static str>,
}

/// Every statistics request this service serves: both families, each method bound to its
/// route, and each generation mode a management call can name.
const STATISTICS_CALLS: &[StatisticsCall] = &[
    StatisticsCall {
        case: "the property-graph read",
        method: "GET",
        route: PROPERTYGRAPH_STATISTICS,
        mode: None,
    },
    StatisticsCall {
        case: "the property-graph delete",
        method: "DELETE",
        route: PROPERTYGRAPH_STATISTICS,
        mode: None,
    },
    StatisticsCall {
        case: "the property-graph refresh",
        method: "POST",
        route: PROPERTYGRAPH_STATISTICS,
        mode: Some(REFRESH),
    },
    StatisticsCall {
        case: "the property-graph enableAutoCompute",
        method: "POST",
        route: PROPERTYGRAPH_STATISTICS,
        mode: Some(ENABLE_AUTO_COMPUTE),
    },
    StatisticsCall {
        case: "the property-graph disableAutoCompute",
        method: "POST",
        route: PROPERTYGRAPH_STATISTICS,
        mode: Some(DISABLE_AUTO_COMPUTE),
    },
    StatisticsCall {
        case: "the RDF read",
        method: "GET",
        route: SPARQL_STATISTICS,
        mode: None,
    },
    StatisticsCall {
        case: "the RDF refresh",
        method: "POST",
        route: SPARQL_STATISTICS,
        mode: Some(REFRESH),
    },
    StatisticsCall {
        case: "the RDF enableAutoCompute",
        method: "POST",
        route: SPARQL_STATISTICS,
        mode: Some(ENABLE_AUTO_COMPUTE),
    },
    StatisticsCall {
        case: "the RDF disableAutoCompute",
        method: "POST",
        route: SPARQL_STATISTICS,
        mode: Some(DISABLE_AUTO_COMPUTE),
    },
];

/// Make one statistics request.
async fn drive(router: &MultiServiceRouter, request: StatisticsCall) -> Answer {
    let body = request.mode.map(|mode| json!({ "mode": mode }));
    call(router, request.method, request.route, body).await
}

/// One cluster the control plane could have recorded, and whether its writer's class leaves
/// the DFE generating no statistics.
#[derive(Debug, Clone, Copy)]
struct WriterCase {
    case: &'static str,
    /// `None` for an engine answering for no provisioned cluster at all; `Some(None)` for a
    /// cluster whose writer class no control plane recorded.
    provisioned: Option<Option<&'static str>>,
    disabled: bool,
}

/// The classes the rows span: both burstable families Amazon Neptune publishes (`db.t3` and
/// `db.t4g`) at more than one size, the memory-optimized classes it publishes, a family whose
/// name merely CONTAINS a `t`, a recorded cluster with no writer class, and no cluster at all.
///
/// Source for the classes: the DB instance classes Amazon Neptune publishes — `db.t3.medium`
/// and `db.t4g.medium` are its burstable performance ones, `db.r5`/`db.r6g`/`db.x2g` its
/// memory-optimized ones.
const WRITER_CASES: &[WriterCase] = &[
    WriterCase {
        case: "a writer on the Intel burstable class",
        provisioned: Some(Some("db.t3.medium")),
        disabled: true,
    },
    WriterCase {
        case: "a writer on the Graviton burstable class",
        provisioned: Some(Some("db.t4g.medium")),
        disabled: true,
    },
    WriterCase {
        case: "a writer on a larger burstable size",
        provisioned: Some(Some("db.t4g.large")),
        disabled: true,
    },
    WriterCase {
        case: "a writer on a memory-optimized class",
        provisioned: Some(Some("db.r5.large")),
        disabled: false,
    },
    WriterCase {
        case: "a writer on a Graviton memory-optimized class",
        provisioned: Some(Some("db.r6g.2xlarge")),
        disabled: false,
    },
    WriterCase {
        case: "a writer on a high-memory class",
        provisioned: Some(Some("db.x2g.16xlarge")),
        disabled: false,
    },
    WriterCase {
        case: "a writer on a family that merely contains a t",
        provisioned: Some(Some("db.r5dt.large")),
        disabled: false,
    },
    WriterCase {
        case: "a cluster whose writer class nothing recorded",
        provisioned: Some(None),
        disabled: false,
    },
    WriterCase {
        case: "no provisioned cluster at all",
        provisioned: None,
        disabled: false,
    },
];

/// Assert one request was refused as disabled: HTTP 400, the modelled `BadRequestException`,
/// and the message naming the route the request was made on.
fn assert_disabled(case: &str, request: StatisticsCall, answer: &Answer) {
    let expected_message = format!("{DISABLED_PREFIX}{}", request.route);
    assert_eq!(
        answer.status, 400,
        "case {case:?} / {}: expected HTTP 400, got {} with body {:?}",
        request.case, answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "BadRequestException",
        "case {case:?} / {}: expected the modelled BadRequestException, got {:?}",
        request.case,
        answer.body
    );
    assert_eq!(
        answer.body["code"].as_str(),
        Some("BadRequestException"),
        "case {case:?} / {}: the error must carry its exception class in `code`, got {:?}",
        request.case,
        answer.body["code"]
    );
    assert_eq!(
        answer.detailed_message(),
        expected_message,
        "case {case:?} / {}: expected {expected_message:?}, got {:?}",
        request.case,
        answer.detailed_message()
    );
    assert_eq!(
        answer.body["message"].as_str(),
        Some(expected_message.as_str()),
        "case {case:?} / {}: the refusal's one text is written under `message` too, got {:?}",
        request.case,
        answer.body["message"]
    );
    assert!(
        !answer.request_id().is_empty(),
        "case {case:?} / {}: the error must name its request, got {:?}",
        request.case,
        answer.body["requestId"]
    );
}

/// Assert one request was answered the way a statistics-capable cluster answers it: a read
/// with no generation run behind it is the modelled `StatisticsNotAvailableException`, a
/// management call is served, and a delete that found nothing answers 204.
fn assert_answered_as_usual(case: &str, request: StatisticsCall, answer: &Answer) {
    match request.method {
        "GET" => {
            assert_eq!(
                answer.status, 400,
                "case {case:?} / {}: expected HTTP 400, got {} with body {:?}",
                request.case, answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "StatisticsNotAvailableException",
                "case {case:?} / {}: expected the modelled StatisticsNotAvailableException, \
                 got {:?}",
                request.case,
                answer.body
            );
        }
        "DELETE" => {
            assert_eq!(
                answer.status, 204,
                "case {case:?} / {}: a delete that found nothing answers 204, got {} with \
                 body {:?}",
                request.case, answer.status, answer.body
            );
        }
        _ => {
            assert_eq!(
                answer.status, 200,
                "case {case:?} / {}: a management call must be served, got {} with body {:?}",
                request.case, answer.status, answer.body
            );
            assert_eq!(
                answer.body["status"].as_str(),
                Some("200 OK"),
                "case {case:?} / {}: expected the served status, got {:?}",
                request.case,
                answer.body["status"]
            );
        }
    }
    assert!(
        !answer.detailed_message().starts_with(DISABLED_PREFIX),
        "case {case:?} / {}: statistics are not disabled for this cluster, got {:?}",
        request.case,
        answer.detailed_message()
    );
}

/// RULE: every statistics route is refused as disabled exactly where the cluster's writer runs
/// a burstable performance DB instance class, and answers as usual otherwise.
///
/// Each request is made on an emulator of its own, so what it answers follows from the
/// cluster's writer class alone rather than from a call that preceded it.
#[tokio::test]
async fn every_statistics_route_follows_the_writer_instance_class() {
    for writer in WRITER_CASES {
        for request in STATISTICS_CALLS {
            let emulator = emulator();
            if let Some(instance_class) = writer.provisioned {
                provision_cluster(&emulator, instance_class);
            }
            let answer = drive(&emulator.router, *request).await;
            if writer.disabled {
                assert_disabled(writer.case, *request, &answer);
            } else {
                assert_answered_as_usual(writer.case, *request, &answer);
            }
        }
    }
}

/// RULE: the refusal is a property of the cluster, not of a generation run — it is answered
/// identically before and after a refused management call, as often as it is asked — and the
/// endpoint goes on serving graph reads and writes while it is.
#[tokio::test]
async fn the_disabled_refusal_is_unchanged_by_the_calls_that_are_refused() {
    let emulator = emulator();
    provision_cluster(&emulator, Some("db.t4g.medium"));

    // A write and a read of the graph: the cluster serves queries, so a refused statistics
    // route is not a dead endpoint.
    for (case, query) in [
        ("a write traversal", "CREATE (:Person {name: 'Alice'})"),
        ("a read traversal", "MATCH (n:Person) RETURN n.name AS name"),
        ("a constant expression", "RETURN 7 AS seven"),
    ] {
        let answer = call(
            &emulator.router,
            "POST",
            "/opencypher",
            Some(json!({ "query": query })),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case}: the query {query:?} must be answered, got {} with body {:?}",
            answer.status, answer.body
        );
    }

    // The read, a refused refresh, the read again, every mode, and the read once more: one
    // refusal throughout, and no statistics state left behind by any of it.
    let reads = [
        StatisticsCall {
            case: "the property-graph read",
            method: "GET",
            route: PROPERTYGRAPH_STATISTICS,
            mode: None,
        },
        StatisticsCall {
            case: "the RDF read",
            method: "GET",
            route: SPARQL_STATISTICS,
            mode: None,
        },
    ];
    for round in 1..=3u32 {
        for read in reads {
            let case = format!("read #{round} on a burstable writer");
            let answer = drive(&emulator.router, read).await;
            assert_disabled(&case, read, &answer);
        }
        for request in STATISTICS_CALLS {
            let case = format!("round #{round} on a burstable writer");
            let answer = drive(&emulator.router, *request).await;
            assert_disabled(&case, *request, &answer);
        }
    }
}

/// RULE: the RDF statistics endpoints report the record their OWN family holds, counted from
/// the RDF reading of the stored graph — one signature per distinct set of predicates a
/// subject carries, one instance per subject, and every distinct predicate, where a label is
/// an `rdf:type` statement — so a management call on one family says nothing about the other,
/// and the two readings of one graph report their own counts.
#[tokio::test]
async fn the_rdf_statistics_report_the_characteristic_sets_of_the_rdf_reading() {
    let emulator = emulator();
    // The graph: a node carrying a property, a label and an outgoing relationship; the node it
    // points at; a node of another label carrying another property; and a node carrying a
    // LABEL ONLY — which is the subject of an `rdf:type` statement and carries no predicate at
    // all in the property-graph reading, so the two readings disagree by construction.
    for query in [
        "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
        "CREATE (:City {population: 5})",
        "CREATE (:Placeholder)",
    ] {
        let answer = call(
            &emulator.router,
            "POST",
            "/opencypher",
            Some(json!({ "query": query })),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "the seed query {query:?} must be answered, got {} with body {:?}",
            answer.status, answer.body
        );
    }

    // A refresh of the RDF statistics: the id it reports names the run it performed.
    let refreshed = call(
        &emulator.router,
        "POST",
        SPARQL_STATISTICS,
        Some(json!({ "mode": REFRESH })),
    )
    .await;
    assert_eq!(
        refreshed.status, 200,
        "case \"an RDF refresh\": expected 200, got {} with body {:?}",
        refreshed.status, refreshed.body
    );
    let statistics_id = refreshed.payload()["statisticsId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !statistics_id.is_empty() && statistics_id != NO_STATISTICS,
        "case \"an RDF refresh\": a run must report the id it was recorded under, got {:?}",
        refreshed.body
    );

    // The read reports that run: the counts of the RDF reading of the graph above —
    // 4 subjects (Alice, Bob, the city, the placeholder), 4 distinct structures
    // ({name, rdf:type, KNOWS}, {name, rdf:type}, {population, rdf:type}, {rdf:type}) and
    // 4 distinct predicates (name, population, KNOWS, rdf:type).
    let read = call(&emulator.router, "GET", SPARQL_STATISTICS, None).await;
    assert_eq!(
        read.status, 200,
        "case \"an RDF read after a run\": expected 200, got {} with body {:?}",
        read.status, read.body
    );
    let rdf_counts = [
        ("signatureCount", 4),
        ("instanceCount", 4),
        ("predicateCount", 4),
    ];
    for (member, expected) in rdf_counts {
        let answered = read.payload()["signatureInfo"][member].as_i64();
        assert_eq!(
            answered,
            Some(expected),
            "case \"an RDF read after a run\": expected signatureInfo.{member} {expected}, \
             got {answered:?}"
        );
    }
    for (member, expected) in [("autoCompute", true), ("active", true)] {
        let answered = read.payload()[member].as_bool();
        assert_eq!(
            answered,
            Some(expected),
            "case \"an RDF read after a run\": expected {member} {expected}, got {answered:?}"
        );
    }
    assert_eq!(
        read.payload()["statisticsId"].as_str(),
        Some(statistics_id.as_str()),
        "case \"an RDF read after a run\": expected the id of the run that was recorded, got {:?}",
        read.payload()["statisticsId"]
    );
    assert!(
        read.payload()["date"].is_string() || read.payload()["date"].is_number(),
        "case \"an RDF read after a run\": a run reports the instant it counted, got {:?}",
        read.payload()["date"]
    );
    // A second read answers the same statistics: a read writes nothing.
    let again = call(&emulator.router, "GET", SPARQL_STATISTICS, None).await;
    assert_eq!(
        again.body, read.body,
        "case \"a second RDF read\": a read must change nothing, got {:?}",
        again.body
    );

    // The property-graph family holds its own record: nothing has started one, so its read is
    // still refused as not available.
    let propertygraph = call(&emulator.router, "GET", PROPERTYGRAPH_STATISTICS, None).await;
    assert_eq!(
        propertygraph.error_code(),
        "StatisticsNotAvailableException",
        "case \"a property-graph read after an RDF refresh\": the families keep their own \
         record, got {:?}",
        propertygraph.body
    );

    // And a run of the property-graph family counts ITS reading of the same graph: a node
    // carrying a label only is the instance of no characteristic set there, and `rdf:type` is
    // not one of its predicates — 3 instances, 3 structures and 3 predicates
    // (name, population, KNOWS).
    let refreshed = call(
        &emulator.router,
        "POST",
        PROPERTYGRAPH_STATISTICS,
        Some(json!({ "mode": REFRESH })),
    )
    .await;
    assert_eq!(
        refreshed.status, 200,
        "case \"a property-graph refresh\": expected 200, got {} with body {:?}",
        refreshed.status, refreshed.body
    );
    let propertygraph = call(&emulator.router, "GET", PROPERTYGRAPH_STATISTICS, None).await;
    for (member, expected) in [
        ("signatureCount", 3),
        ("instanceCount", 3),
        ("predicateCount", 3),
    ] {
        let answered = propertygraph.payload()["signatureInfo"][member].as_i64();
        assert_eq!(
            answered,
            Some(expected),
            "case \"a property-graph read after a run\": expected signatureInfo.{member} \
             {expected}, got {answered:?}"
        );
    }
    // The RDF record is untouched by that run: it still reports its own counts and its own id.
    let rdf = call(&emulator.router, "GET", SPARQL_STATISTICS, None).await;
    assert_eq!(
        rdf.payload()["statisticsId"].as_str(),
        Some(statistics_id.as_str()),
        "case \"an RDF read after a property-graph run\": expected the RDF family's own run, \
         got {:?}",
        rdf.payload()["statisticsId"]
    );
    for (member, expected) in rdf_counts {
        let answered = rdf.payload()["signatureInfo"][member].as_i64();
        assert_eq!(
            answered,
            Some(expected),
            "case \"an RDF read after a property-graph run\": expected signatureInfo.{member} \
             {expected}, got {answered:?}"
        );
    }
}

/// RULE: an autocompute mode a management call sets persists on the RDF record and is what a
/// read reports, and a mode that only says HOW statistics are generated performs no run — so
/// it hands back no id and leaves `active` false until one has run.
///
/// The rows span what the rule generalises over: each autocompute mode, both orders of the
/// two, the same mode twice, and a run between them.
#[tokio::test]
async fn the_autocompute_mode_an_rdf_management_call_set_is_what_a_read_reports() {
    let rows: &[(&str, &[&str], bool, bool)] = &[
        ("generation turned off", &[DISABLE_AUTO_COMPUTE], false, false),
        ("generation turned on", &[ENABLE_AUTO_COMPUTE], true, false),
        ("a run alone", &[REFRESH], true, true),
        (
            "off then on",
            &[DISABLE_AUTO_COMPUTE, ENABLE_AUTO_COMPUTE],
            true,
            false,
        ),
        (
            "on then off",
            &[ENABLE_AUTO_COMPUTE, DISABLE_AUTO_COMPUTE],
            false,
            false,
        ),
        (
            "the same mode twice",
            &[DISABLE_AUTO_COMPUTE, DISABLE_AUTO_COMPUTE],
            false,
            false,
        ),
        (
            "a run between the toggles",
            &[DISABLE_AUTO_COMPUTE, REFRESH],
            false,
            true,
        ),
    ];
    for (case, modes, expected_auto_compute, expected_active) in rows {
        let emulator = emulator();
        for mode in *modes {
            let answer = call(
                &emulator.router,
                "POST",
                SPARQL_STATISTICS,
                Some(json!({ "mode": mode })),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: mode {mode:?} must be accepted, got {} with body {:?}",
                answer.status, answer.body
            );
            // "This is only returned for refresh mode": a mode that only says HOW statistics
            // are generated performs no run, so it hands back no id.
            if *mode == REFRESH {
                assert!(
                    answer.payload()["statisticsId"].is_string(),
                    "case {case:?}: a refresh must report the id of the run it performed, got {:?}",
                    answer.body
                );
            } else {
                assert!(
                    answer.payload().is_null(),
                    "case {case:?}: mode {mode:?} performs no run, so it reports no payload, \
                     got {:?}",
                    answer.body
                );
            }
        }

        let read = call(&emulator.router, "GET", SPARQL_STATISTICS, None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the statistics must be reported, got {} with body {:?}",
            read.status, read.body
        );
        let answered = read.payload()["autoCompute"].as_bool();
        assert_eq!(
            answered,
            Some(*expected_auto_compute),
            "case {case:?}: expected autoCompute {expected_auto_compute}, got {answered:?}"
        );
        let answered = read.payload()["active"].as_bool();
        assert_eq!(
            answered,
            Some(*expected_active),
            "case {case:?}: expected active {expected_active}, got {answered:?}"
        );
        if !*expected_active {
            assert_eq!(
                read.payload()["statisticsId"].as_str(),
                Some(NO_STATISTICS),
                "case {case:?}: with no run behind it the id reports {NO_STATISTICS}, got {:?}",
                read.payload()["statisticsId"]
            );
            assert!(
                read.payload()["signatureInfo"].is_null(),
                "case {case:?}: with no run behind it no characteristic set was counted, got {:?}",
                read.payload()["signatureInfo"]
            );
        }
    }
}
