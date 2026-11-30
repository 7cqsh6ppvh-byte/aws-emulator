// SPDX-License-Identifier: CC0-1.0

//! `ExecuteGremlinProfileQuery` end to end over HTTP.
//!
//! The rule under test: a profile RUNS the submitted traversal against the one property
//! graph this engine holds and answers with the report of what that run MEASURED. So every
//! section follows from the run and from the stored graph — the steps the traversal compiles
//! to, the traversers each step produced, the span and the index work each step and the
//! serialization took, the predicates the graph holds and the results the traversal answered
//! with — and the three request flags choose only what the report states: whether the
//! gathered results are displayed as well as counted (`profile.results`), where the results
//! string is cut (`profile.chop`), in which format the gathered results are written
//! (`profile.serializer`) and whether the index operations are reported
//! (`profile.indexOps`). A traversal that writes is committed, because the profile ran it.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::state::{
    ComAmazonawsNeptunedataAmazonneptunedataplaneState, QueryState, DEFAULT_RESULTS_CHOP,
    GREMLIN_RESULT_SERIALIZERS,
};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service. `neptune-db` is neptunedata's sigv4
/// signing name, and it is what routes a request to this service.
const SIGNED_FOR_NEPTUNE_DB: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/neptune-db/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The title the profile report is headed with, which is also what tells the report apart
/// from a JSON error body on the wire.
const REPORT_TITLE: &str = "Neptune Gremlin Profile";

/// The traversals every case is seeded with: two airports and one continent, each carrying
/// one property, so a filter, a property read and a count all have something to answer
/// from.
const SEED: &[&str] = &[
    "g.addV('airport').property('code','ANC')",
    "g.addV('airport').property('code','ATL')",
    "g.addV('continent').property('code','NA')",
];

/// One emulator: a router carrying only this service, over one shared engine. The engine is
/// handed back so a test can read the graph and the query registry the handler writes.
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

/// What the emulator answered: the status, the media type it announced and the raw body,
/// which on a success is the report text rather than JSON.
struct Answer {
    status: u16,
    content_type: String,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The wire error code (`__type`) without its shape namespace, or the empty string when
    /// the body is not a modelled error.
    fn error_code(&self) -> String {
        serde_json::from_slice::<Value>(&self.body)
            .ok()
            .and_then(|body| {
                body["__type"]
                    .as_str()
                    .and_then(|code| code.rsplit('#').next())
                    .map(str::to_owned)
            })
            .unwrap_or_default()
    }

    fn detailed_message(&self) -> String {
        serde_json::from_slice::<Value>(&self.body)
            .ok()
            .and_then(|body| body["detailedMessage"].as_str().map(str::to_owned))
            .unwrap_or_default()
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
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    Answer {
        status,
        content_type,
        body: response.into_body().to_vec(),
    }
}

/// `ExecuteGremlinProfileQuery` is `POST /gremlin/profile`, with the query in the body
/// member `gremlin` and each flag under its own `profile.` name.
/// Source: smithy_query(query="operation", operation="ExecuteGremlinProfileQuery") — the
/// http binding and each member's `jsonName`.
async fn profile(router: &MultiServiceRouter, body: Value) -> Answer {
    call(router, "POST", "/gremlin/profile", Some(body)).await
}

/// The profile of `query` with no flag set, which is what a request carrying only the
/// mandatory member asks for.
async fn profiled(router: &MultiServiceRouter, query: &str) -> Answer {
    profile(router, json!({ "gremlin": query })).await
}

/// `ExecuteGremlinQuery` is `POST /gremlin`: the endpoint the cases seed the graph through
/// and read it back with.
async fn execute_gremlin(router: &MultiServiceRouter, query: &str) -> Answer {
    call(router, "POST", "/gremlin", Some(json!({ "gremlin": query }))).await
}

/// The GraphSON data a Gremlin query answered with.
fn gremlin_data(answer: &Answer) -> Vec<Value> {
    serde_json::from_slice::<Value>(&answer.body)
        .ok()
        .and_then(|body| body["result"]["data"]["@value"].as_array().cloned())
        .unwrap_or_default()
}

/// Seed the graph with [`SEED`], through the endpoint that writes it.
async fn seeded(router: &MultiServiceRouter) {
    for write in SEED {
        let written = execute_gremlin(router, write).await;
        assert_eq!(
            written.status, 200,
            "the seed {write:?} must be evaluated, got {} with {:?}",
            written.status,
            written.text()
        );
    }
}

/// The lines of one section of the report: the lines after the section's name and its
/// underline, up to the next blank line.
fn section(report: &str, name: &str) -> Vec<String> {
    let mut lines = report.lines();
    assert!(
        lines.by_ref().any(|line| line == name),
        "the report has no {name:?} section:\n{report}"
    );
    let underline = lines.next().unwrap_or_default();
    assert!(
        !underline.is_empty() && underline.chars().all(|character| character == '='),
        "the {name:?} section is not underlined, found {underline:?}:\n{report}"
    );
    lines
        .take_while(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether the report carries a section under `name` at all.
fn has_section(report: &str, name: &str) -> bool {
    let mut lines = report.lines();
    lines.by_ref().any(|line| line == name)
        && lines
            .next()
            .is_some_and(|underline| underline.starts_with('='))
}

/// One row of the metrics table: the step it names and the measurements beside it.
#[derive(Debug)]
struct MetricRow {
    step: String,
    count: String,
    traversers: String,
    time: f64,
    share: f64,
}

/// The rows of the `Traversal Metrics` table: the step rows and the row totalling them.
/// The two heading lines are checked here, because a column read from the wrong place is a
/// different number.
fn metric_rows(report: &str) -> (Vec<MetricRow>, MetricRow) {
    let lines = section(report, "Traversal Metrics");
    let headings = lines.first().cloned().unwrap_or_default();
    for column in ["Step", "Count", "Traversers", "Time (ms)", "% Dur"] {
        assert!(
            headings.contains(column),
            "the metrics table has no {column:?} column, found {headings:?}:\n{report}"
        );
    }
    let rule = lines.get(1).cloned().unwrap_or_default();
    assert!(
        !rule.is_empty() && rule.chars().all(|character| character == '-'),
        "the metrics headings are not ruled off, found {rule:?}:\n{report}"
    );

    let mut rows: Vec<MetricRow> = Vec::new();
    for line in lines.iter().skip(2) {
        let columns: Vec<&str> = line.split_whitespace().collect();
        let [step, count, traversers, time, share] = columns.as_slice() else {
            panic!("a metrics row must carry five columns, found {line:?}:\n{report}");
        };
        rows.push(MetricRow {
            step: (*step).to_string(),
            count: (*count).to_string(),
            traversers: (*traversers).to_string(),
            // A column that does not total carries `-`, which is not a measurement: it
            // reads as zero and the row it belongs to is the one checked for it.
            time: time.parse().unwrap_or_default(),
            share: share.parse().unwrap_or_default(),
        });
    }
    let total = rows
        .pop()
        .expect("the metrics table always carries the row that totals it");
    assert_eq!(
        total.step, ">TOTAL",
        "the last metrics row totals the table, found {:?}:\n{report}",
        total.step
    );
    (rows, total)
}

/// One query to profile, and what the report for it must say about the run.
///
/// The rows differ along everything the rule generalises over: which steps the traversal is
/// made of, how many elements each one reaches (all of them, some, one, none), what kind of
/// result it answers (elements, a property value, a label, a count) and how many results
/// that is.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    query: &'static str,
    /// The whole `Original Traversal` line: the steps the query compiles to.
    traversal: &'static str,
    /// The step column of each metrics row, in order, with the traversers that step
    /// produced.
    steps: &'static [(&'static str, usize)],
    /// How many results the traversal answered with.
    results: usize,
    /// The whole `Output:` line's value, or `None` when it names engine-generated element
    /// ids (covered by `the_printed_output_names_the_elements_the_graph_holds`).
    output: Option<&'static str>,
}

const CASES: &[Case] = &[
    Case {
        case: "a count over a label filter",
        query: "g.V().hasLabel('airport').count()",
        traversal: "[GraphStep(vertex,[]), HasStep([~label.eq(airport)]), CountGlobalStep]",
        steps: &[
            ("GraphStep(vertex,[])", 3),
            ("HasStep([~label.eq(airport)])", 2),
            ("CountGlobalStep", 1),
        ],
        results: 1,
        output: Some("[2]"),
    },
    Case {
        case: "a property read behind a property filter",
        query: "g.V().has('code','ANC').values('code')",
        traversal: "[GraphStep(vertex,[]), HasStep([code.eq(ANC)]), PropertiesStep([code],value)]",
        steps: &[
            ("GraphStep(vertex,[])", 3),
            ("HasStep([code.eq(ANC)])", 1),
            ("PropertiesStep([code],value)", 1),
        ],
        results: 1,
        output: Some("[ANC]"),
    },
    Case {
        case: "a label read over one label",
        query: "g.V().hasLabel('continent').label()",
        traversal: "[GraphStep(vertex,[]), HasStep([~label.eq(continent)]), LabelStep]",
        steps: &[
            ("GraphStep(vertex,[])", 3),
            ("HasStep([~label.eq(continent)])", 1),
            ("LabelStep", 1),
        ],
        results: 1,
        output: Some("[continent]"),
    },
    Case {
        case: "a filter that matches nothing answers nothing",
        query: "g.V().hasLabel('city')",
        traversal: "[GraphStep(vertex,[]), HasStep([~label.eq(city)])]",
        steps: &[
            ("GraphStep(vertex,[])", 3),
            ("HasStep([~label.eq(city)])", 0),
        ],
        results: 0,
        output: Some("[]"),
    },
    Case {
        case: "every vertex the graph holds",
        query: "g.V()",
        traversal: "[GraphStep(vertex,[])]",
        steps: &[("GraphStep(vertex,[])", 3)],
        results: 3,
        output: None,
    },
    Case {
        case: "a range the step iterators apply",
        query: "g.V().limit(2)",
        traversal: "[GraphStep(vertex,[]), RangeGlobalStep(0,2)]",
        steps: &[("GraphStep(vertex,[])", 3), ("RangeGlobalStep(0,2)", 2)],
        results: 2,
        output: None,
    },
];

/// RULE: the report states the traversal that was submitted and, for each step the
/// traversal compiles to, the traversers that step produced — read off the run against the
/// stored graph.
#[tokio::test]
async fn the_metrics_report_what_each_step_of_the_run_produced() {
    for case in CASES {
        let Emulator { router, .. } = emulator();
        seeded(&router).await;

        let answer = profiled(&router, case.query).await;
        assert_eq!(
            answer.status,
            200,
            "case {:?}: the profile must be served, got {} with {:?}",
            case.case,
            answer.status,
            answer.text()
        );
        let report = answer.text();
        assert!(
            report.contains(REPORT_TITLE),
            "case {:?}: the report must be headed {REPORT_TITLE:?}, got:\n{report}",
            case.case
        );
        assert_eq!(
            section(&report, "Query String"),
            vec![case.query.to_string()],
            "case {:?}: the report must state the query as submitted, got:\n{report}",
            case.case
        );
        assert_eq!(
            section(&report, "Original Traversal"),
            vec![case.traversal.to_string()],
            "case {:?}: expected the traversal {:?}, got:\n{report}",
            case.case,
            case.traversal
        );

        let (rows, total) = metric_rows(&report);
        let listed: Vec<(String, String)> = rows
            .iter()
            .map(|row| (row.step.clone(), row.count.clone()))
            .collect();
        let expected: Vec<(String, String)> = case
            .steps
            .iter()
            .map(|(step, count)| ((*step).to_string(), count.to_string()))
            .collect();
        assert_eq!(
            listed, expected,
            "case {:?}: expected the steps {expected:?}, got {listed:?}:\n{report}",
            case.case
        );
        for row in &rows {
            assert_eq!(
                row.traversers, row.count,
                "case {:?}: one traverser carries one element, so {:?} reports as many \
                 traversers as results, got {:?} and {:?}:\n{report}",
                case.case, row.step, row.traversers, row.count
            );
        }
        assert_eq!(
            total.count, "-",
            "case {:?}: a count of traversers is per step, so the total row carries none, \
             got {:?}:\n{report}",
            case.case, total.count
        );

        assert_eq!(
            section(&report, "Results").first().cloned(),
            Some(format!("Count: {}", case.results)),
            "case {:?}: expected {} results, got:\n{report}",
            case.case,
            case.results
        );
        if let Some(output) = case.output {
            assert_eq!(
                section(&report, "Results").get(1).cloned(),
                Some(format!("Output: {output}")),
                "case {:?}: expected the output {output:?}, got:\n{report}",
                case.case
            );
        }
    }
}

/// RULE: the time column of each row is the span that step took and its share of the run,
/// so the shares of the rows account for the whole table and the total row reports the sum
/// of the rows' spans.
#[tokio::test]
async fn the_metrics_table_accounts_for_the_whole_run() {
    for case in CASES {
        let Emulator { router, .. } = emulator();
        seeded(&router).await;
        let report = profiled(&router, case.query).await.text();
        let (rows, total) = metric_rows(&report);

        let summed: f64 = rows.iter().map(|row| row.time).sum();
        // Each column is rounded to the resolution the report states a span at, so the sum
        // of the rows meets the total within one rounding step per row.
        let rounding = 0.001 * (rows.len() as f64 + 1.0);
        assert!(
            (summed - total.time).abs() <= rounding,
            "case {:?}: the total {} must be the sum of the rows {summed} within \
             {rounding}:\n{report}",
            case.case,
            total.time
        );
        for row in &rows {
            assert!(
                (0.0..=100.0).contains(&row.share),
                "case {:?}: the share of {:?} must be a percentage, got {}:\n{report}",
                case.case,
                row.step,
                row.share
            );
        }
        let shares: f64 = rows.iter().map(|row| row.share).sum();
        let accounted = (shares - 100.0).abs() <= 0.01 * (rows.len() as f64 + 1.0);
        // A run whose every step measured zero — one the clock could not separate — has no
        // share to apportion, and every row reports none of it.
        let unmeasured = total.time == 0.0 && shares == 0.0;
        assert!(
            accounted || unmeasured,
            "case {:?}: the rows must account for the whole run, got shares summing to \
             {shares} with a total of {}:\n{report}",
            case.case,
            total.time
        );
    }
}

/// RULE: the results the report states are the results the traversal answered with, so the
/// elements it printed are the ones the engine holds, named by the ids it addresses them by.
#[tokio::test]
async fn the_printed_output_names_the_elements_the_graph_holds() {
    let Emulator { router, .. } = emulator();
    seeded(&router).await;

    let ids: Vec<String> = gremlin_data(&execute_gremlin(&router, "g.V().id()").await)
        .iter()
        .map(|id| id.as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        ids.len(),
        SEED.len(),
        "the seeded graph holds one vertex per seed, got {ids:?}"
    );

    // The chop is off, so the whole printed string is compared rather than its first
    // characters.
    let report = profile(
        &router,
        json!({ "gremlin": "g.V()", "profile.chop": 0 }),
    )
    .await
    .text();
    let printed = ids
        .iter()
        .map(|id| format!("v[{id}]"))
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(
        section(&report, "Results").get(1).cloned(),
        Some(format!("Output: [{printed}]")),
        "the output must name the stored elements, expected [{printed}]:\n{report}"
    );
}

/// One request's flags, and what the `Results` section must then state.
#[derive(Debug, Clone, Copy)]
struct ResultsCase {
    case: &'static str,
    /// The `profile.results` member, or `None` to leave it out.
    results: Option<bool>,
    /// Whether the gathered results are displayed.
    displayed: bool,
}

const RESULTS_CASES: &[ResultsCase] = &[
    // Source: the documented default of the Gremlin profile API's `profile.results`
    // parameter — the results are displayed when the request does not say otherwise.
    ResultsCase {
        case: "no flag at all",
        results: None,
        displayed: true,
    },
    ResultsCase {
        case: "the flag set",
        results: Some(true),
        displayed: true,
    },
    ResultsCase {
        case: "the flag cleared",
        results: Some(false),
        displayed: false,
    },
];

/// RULE: the count of results is always reported; the results themselves are reported only
/// when the request asks for them.
#[tokio::test]
async fn the_results_section_follows_the_results_flag() {
    for case in RESULTS_CASES {
        let Emulator { router, .. } = emulator();
        seeded(&router).await;

        let mut body = json!({ "gremlin": "g.V().hasLabel('airport').count()" });
        if let Some(results) = case.results {
            body["profile.results"] = Value::Bool(results);
        }
        let report = profile(&router, body).await.text();
        let stated = section(&report, "Results");
        assert_eq!(
            stated.first().cloned(),
            Some("Count: 1".to_string()),
            "case {:?}: the count is always stated, got {stated:?}:\n{report}",
            case.case
        );
        let output = stated.get(1).cloned();
        if case.displayed {
            assert_eq!(
                output,
                Some("Output: [2]".to_string()),
                "case {:?}: the results must be displayed, got {output:?}:\n{report}",
                case.case
            );
        } else {
            assert_eq!(
                output, None,
                "case {:?}: only the count is displayed, got {output:?}:\n{report}",
                case.case
            );
        }
    }
}

/// RULE: `profile.chop` is where the results string is cut: zero keeps all of it, a positive
/// value keeps that many characters, and a request that names none is answered at the
/// parameter's documented default.
#[tokio::test]
async fn the_results_string_is_cut_where_the_request_asked() {
    let Emulator { router, .. } = emulator();
    // Enough vertices that the printed string is longer than the default chop, so a cut is
    // visible at every row below.
    for _ in 0..20 {
        let written = execute_gremlin(&router, "g.addV('airport')").await;
        assert_eq!(written.status, 200, "the seed must be evaluated");
    }

    let whole = output_of(&profile(&router, json!({ "gremlin": "g.V()", "profile.chop": 0 })).await);
    assert!(
        whole.chars().count() > DEFAULT_RESULTS_CHOP,
        "the seeded output must be longer than the default chop, got {} characters",
        whole.chars().count()
    );

    // (the `profile.chop` member, how many characters the output must then carry)
    let cases: &[(Option<i32>, usize)] = &[
        (Some(0), whole.chars().count()),
        (Some(1), 1),
        (Some(40), 40),
        (None, DEFAULT_RESULTS_CHOP),
        // A chop longer than the string cuts nothing off it.
        (Some(i32::MAX), whole.chars().count()),
    ];
    for (chop, kept) in cases {
        let mut body = json!({ "gremlin": "g.V()" });
        if let Some(chop) = chop {
            body["profile.chop"] = Value::from(*chop);
        }
        let answer = profile(&router, body).await;
        assert_eq!(
            answer.status,
            200,
            "case {chop:?}: the profile must be served, got {} with {:?}",
            answer.status,
            answer.text()
        );
        let output = output_of(&answer);
        assert_eq!(
            output.chars().count(),
            *kept,
            "case {chop:?}: expected {kept} characters, got {}: {output:?}",
            output.chars().count()
        );
        assert!(
            whole.starts_with(&output),
            "case {chop:?}: the kept characters are the first ones, got {output:?}"
        );
    }

    // A negative chop names no point in a string, so it is refused rather than read as one.
    let refused = profile(
        &router,
        json!({ "gremlin": "g.V()", "profile.chop": -1 }),
    )
    .await;
    assert_eq!(
        refused.status,
        400,
        "a negative chop must be refused, got {} with {:?}",
        refused.status,
        refused.text()
    );
    assert_eq!(
        refused.error_code(),
        "InvalidParameterException",
        "a parameter value that is not valid is an InvalidParameterException, got {:?}",
        refused.text()
    );
    assert!(
        refused.detailed_message().contains("profile.chop"),
        "the refusal must name the member that was wrong, got {:?}",
        refused.detailed_message()
    );
}

/// The `Output:` value of one answer.
fn output_of(answer: &Answer) -> String {
    let report = answer.text();
    section(&report, "Results")
        .get(1)
        .and_then(|line| line.strip_prefix("Output: ").map(str::to_owned))
        .unwrap_or_else(|| panic!("the report must carry an output line:\n{report}"))
}

/// RULE: a serializer names the FORMAT the gathered results are written in; one this engine
/// does not write is refused, naming the ones it does.
#[tokio::test]
async fn the_serializer_writes_the_results_in_the_format_it_names() {
    let Emulator { router, .. } = emulator();
    seeded(&router).await;

    // A count answers one 64-bit number, so what each format writes for the same results is
    // compared exactly.
    let query = "g.V().hasLabel('airport').count()";
    // (the `profile.serializer` member, the output it must write)
    let cases: &[(&str, &str)] = &[
        (
            "application/vnd.gremlin-v3.0+json",
            "{\"@type\":\"g:List\",\"@value\":[{\"@type\":\"g:Int64\",\"@value\":2}]}",
        ),
        ("application/vnd.gremlin-v3.0+json;types=false", "[2]"),
        ("application/json", "[2]"),
        // A media type is case-insensitive and its parameters are written with or without
        // spaces, so the same serializer is named either way.
        ("Application/VND.Gremlin-v3.0+JSON; types=false", "[2]"),
    ];
    for (serializer, written) in cases {
        let answer = profile(
            &router,
            json!({ "gremlin": query, "profile.serializer": serializer, "profile.chop": 0 }),
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {serializer:?}: the profile must be served, got {} with {:?}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            output_of(&answer),
            *written,
            "case {serializer:?}: expected the results written as {written:?}"
        );
    }

    let refused = profile(
        &router,
        json!({ "gremlin": query, "profile.serializer": "application/vnd.graphbinary-v1.0" }),
    )
    .await;
    assert_eq!(
        refused.status,
        400,
        "a serializer this engine does not write must be refused, got {} with {:?}",
        refused.status,
        refused.text()
    );
    assert_eq!(
        refused.error_code(),
        "IllegalArgumentException",
        "an argument that is not supported is an IllegalArgumentException, got {:?}",
        refused.text()
    );
    for accepted in GREMLIN_RESULT_SERIALIZERS {
        assert!(
            refused.detailed_message().contains(accepted),
            "the refusal must name the formats this engine writes, got {:?}",
            refused.detailed_message()
        );
    }
}

/// RULE: the index operations the run charged are reported only when the request asks for
/// them, and what is reported is per step as well as in total.
#[tokio::test]
async fn the_index_operations_follow_their_flag() {
    let Emulator { router, .. } = emulator();
    seeded(&router).await;
    let query = "g.V().hasLabel('airport').values('code')";

    // (the `profile.indexOps` member, whether the section is reported)
    let cases: &[(Option<bool>, bool)] = &[(None, false), (Some(false), false), (Some(true), true)];
    for (flag, reported) in cases {
        let mut body = json!({ "gremlin": query });
        if let Some(flag) = flag {
            body["profile.indexOps"] = Value::Bool(*flag);
        }
        let report = profile(&router, body).await.text();
        assert_eq!(
            has_section(&report, "Index Operations"),
            *reported,
            "case {flag:?}: expected the index operations {}:\n{report}",
            if *reported { "reported" } else { "left out" }
        );
        if !*reported {
            continue;
        }

        let stated = section(&report, "Index Operations");
        let charged = charged_ops(&stated, "Query execution:");
        let serialized = charged_ops(&stated, "Serialization:");
        let (rows, _) = metric_rows(&report);
        let per_step: usize = rows
            .iter()
            .map(|row| {
                stated
                    .iter()
                    .find_map(|line| {
                        line.trim()
                            .strip_prefix(&format!("{}: ", row.step))
                            .and_then(|charged| charged.parse::<usize>().ok())
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "the index operations must be reported for {:?}:\n{report}",
                            row.step
                        )
                    })
            })
            .sum();
        assert!(
            charged >= per_step,
            "the run charged at least what its steps charged, got {charged} against \
             {per_step}:\n{report}"
        );
        // Every result is written from the element the store holds for it, so writing a
        // non-empty answer reads the store at least once per result.
        assert!(
            serialized >= rows.last().map_or(0, |row| row.count.parse().unwrap_or(0)),
            "writing the answer charged at least one operation per result, got \
             {serialized}:\n{report}"
        );
    }
}

/// The `# of statement index ops:` figure one phase of the index-operation section reports.
fn charged_ops(stated: &[String], phase: &str) -> usize {
    let mut lines = stated.iter();
    assert!(
        lines.by_ref().any(|line| line.trim() == phase),
        "the index operations must be reported for {phase:?}, got {stated:?}"
    );
    lines
        .next()
        .and_then(|line| {
            line.trim()
                .strip_prefix("# of statement index ops: ")
                .and_then(|charged| charged.parse().ok())
        })
        .unwrap_or_else(|| panic!("{phase:?} must state the operations it charged: {stated:?}"))
}

/// RULE: a profile RUNS the traversal, so what the traversal writes is committed and a later
/// read answers from it — and the report states what that run measured.
#[tokio::test]
async fn a_profiled_write_is_committed_to_the_graph() {
    let Emulator { router, .. } = emulator();

    let answer = profiled(&router, "g.addV('airport').property('code','SEA')").await;
    assert_eq!(
        answer.status,
        200,
        "the profile must be served, got {} with {:?}",
        answer.status,
        answer.text()
    );
    let report = answer.text();
    assert_eq!(
        section(&report, "Results").first().cloned(),
        Some("Count: 1".to_string()),
        "the traversal answered the one element it added, got:\n{report}"
    );

    let read = execute_gremlin(&router, "g.V().values('code')").await;
    assert_eq!(
        gremlin_data(&read),
        vec![Value::from("SEA")],
        "the write the profile ran must be committed, got {:?}",
        read.text()
    );

    // The graph the run left is what the predicate count states: the statement carrying
    // the vertex's label, and the one property the traversal wrote.
    assert_eq!(
        section(&report, "Predicates"),
        vec!["# of predicates: 2".to_string()],
        "the predicates stated are the graph's own, got:\n{report}"
    );
}

/// RULE: the predicates stated are the ones the graph the traversal ran against holds, so
/// the figure follows the writes the graph has taken rather than the query.
#[tokio::test]
async fn the_predicate_count_is_the_graph_s_own() {
    // (the traversals the graph is seeded with, the predicates it then holds)
    //
    // Every statement the store holds is a quad whose predicate names what it says: a
    // property's key, a relationship's type, and the one predicate carrying an element's
    // own label. So a labelled vertex carrying one property holds two.
    let cases: &[(&[&str], usize)] = &[
        (&[], 0),
        (&["g.addV('airport').property('code','ANC')"], 2),
        (
            &["g.addV('airport').property('code','ANC').property('runways',3)"],
            3,
        ),
        (
            &[
                "g.addV('airport').property('code','ANC')",
                "g.addV('airport').property('code','ATL')",
            ],
            2,
        ),
        // A predicate many elements use is one predicate, and a vertex added with no
        // property carries only its label.
        (&["g.addV()"], 1),
    ];
    for (writes, predicates) in cases {
        let Emulator { router, .. } = emulator();
        for write in *writes {
            let written = execute_gremlin(&router, write).await;
            assert_eq!(
                written.status, 200,
                "case {writes:?}: the seed {write:?} must be evaluated, got {:?}",
                written.text()
            );
        }
        let report = profiled(&router, "g.V().count()").await.text();
        assert_eq!(
            section(&report, "Predicates"),
            vec![format!("# of predicates: {predicates}")],
            "case {writes:?}: expected {predicates} predicates, got:\n{report}"
        );
    }
}

/// RULE: the profile report is announced under the ONE media type this plane announces on
/// every response, like the refusal of the same endpoint — the type its blob payload implies
/// is announced on nothing.
#[tokio::test]
async fn the_report_announces_the_media_type_this_plane_announces() {
    let Emulator { router, .. } = emulator();

    let served = profiled(&router, "g.V().count()").await;
    assert_eq!(
        served.content_type, "application/json; charset=UTF-8",
        "the profile report is announced under this plane's media type, got {:?} with {:?}",
        served.content_type,
        served.text()
    );

    let refused = profiled(&router, "g.V(").await;
    assert_eq!(
        refused.content_type, "application/json; charset=UTF-8",
        "a refusal is this service's JSON envelope, got {:?} with {:?}",
        refused.content_type,
        refused.text()
    );
}

/// RULE: the query the engine ran is recorded once in the Gremlin registry, which the
/// status family then reports it from; the profile is answered within the call, so the
/// query is finished.
#[tokio::test]
async fn a_profiled_query_is_recorded_and_read_back_through_the_status_api() {
    let Emulator { router, engine } = emulator();
    let query = "g.V().hasLabel('airport').count()";

    let answer = profiled(&router, query).await;
    assert_eq!(
        answer.status,
        200,
        "the profile must be served, got {} with {:?}",
        answer.status,
        answer.text()
    );

    let store = engine.state::<ComAmazonawsNeptunedataAmazonneptunedataplaneState>();
    let recorded = store
        .lock()
        .gremlin_queries
        .values()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        recorded.len(),
        1,
        "the profiled query must be the one record in the registry, got {recorded:?}"
    );
    let record = &recorded[0];
    assert_eq!(
        record.query_string, query,
        "the record must hold the query as submitted, got {:?}",
        record.query_string
    );
    assert_eq!(
        record.state,
        QueryState::Done,
        "a profile is answered within the call, so its query is finished, got {:?}",
        record.state
    );

    let status = call(
        &router,
        "GET",
        &format!("/gremlin/status/{}", record.query_id),
        None,
    )
    .await;
    assert_eq!(
        status.status,
        200,
        "the recorded query must be readable through the status API, got {} with {:?}",
        status.status,
        status.text()
    );
}

/// One request the profile endpoint refuses, and how.
#[derive(Debug, Clone, Copy)]
struct Refusal {
    case: &'static str,
    query: &'static str,
    status: u16,
    code: &'static str,
}

const REFUSALS: &[Refusal] = &[
    Refusal {
        case: "a query carrying no traversal at all",
        query: "   ",
        status: 400,
        code: "MissingParameterException",
    },
    Refusal {
        case: "a traversal that does not close its step",
        query: "g.V(",
        status: 400,
        code: "MalformedQueryException",
    },
    Refusal {
        case: "a text that is not a traversal",
        query: "SELECT * FROM airports",
        status: 400,
        code: "MalformedQueryException",
    },
    Refusal {
        case: "a step applied to something it does not take",
        query: "g.V().count().values('code')",
        status: 400,
        code: "MalformedQueryException",
    },
    Refusal {
        // A step the evaluation does not cover measured nothing, so there is nothing to
        // report for it: the one answer that states that is the 501 naming the step.
        case: "a step this engine does not evaluate yet",
        query: "g.V().order().by('code')",
        status: 501,
        code: "NotImplemented",
    },
];

#[tokio::test]
async fn a_query_the_engine_cannot_run_is_refused_and_recorded_nowhere() {
    let Emulator { router, engine } = emulator();
    seeded(&router).await;
    let before = recorded_queries(&engine);

    for refusal in REFUSALS {
        let answer = profiled(&router, refusal.query).await;
        assert_eq!(
            answer.status, refusal.status,
            "case {:?}: expected HTTP {}, got {} with {:?}",
            refusal.case,
            refusal.status,
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.error_code(),
            refusal.code,
            "case {:?}: expected {}, got {:?}",
            refusal.case,
            refusal.code,
            answer.text()
        );
        assert!(
            !answer.text().contains(REPORT_TITLE),
            "case {:?}: a refusal carries no report, got {:?}",
            refusal.case,
            answer.text()
        );
    }

    assert_eq!(
        recorded_queries(&engine),
        before,
        "a query the engine did not run is recorded nowhere"
    );
}

/// How many queries the Gremlin registry holds.
fn recorded_queries(engine: &Arc<engine::InMemoryEngine>) -> usize {
    engine
        .state::<ComAmazonawsNeptunedataAmazonneptunedataplaneState>()
        .lock()
        .gremlin_queries
        .values()
        .count()
}
