// SPDX-License-Identifier: CC0-1.0

//! The size a dashboard listing reports, as an INVARIANT over DRAWN dashboard documents.
//!
//! THE RULE UNDER TEST: **"The size of the dashboard, in bytes." (`DashboardEntry$Size`, a long —
//! `smithy_query(query="shape",shape="DashboardEntry")`) is the byte length of the document the
//! service HOLDS for that dashboard** — the text the write submitted, byte for byte, which is the
//! text its reader answers ("The detailed information about the dashboard, including what widgets
//! are included and their location on the dashboard.",
//! `smithy_query(query="doc",shape="GetDashboardOutput",member="DashboardBody")`), completed with
//! the top-level members of the dashboard body structure the body left to the service. So the
//! number a listing reports for a dashboard is fixed by that dashboard's own document and by
//! nothing else: not by the other dashboards the same listing pages, not by how often it is read,
//! and not by how many times the same document was written.
//!
//! The suites beside this one state the rule on hand-picked documents
//! (`tests/all/dashboard_document_size.rs`), measure the completion as a constant over a table of
//! them (`tests/all/dashboard_size_completion_offset.rs`), and pin what the number must NOT carry
//! (`tests/all/dashboard_size_terms.rs`). What is new here is the INVARIANT form, over documents
//! that are DRAWN rather than chosen — their widget kinds, widget counts, text, member order,
//! rendering, extra top-level members and whether they name the member the service fills in — and
//! held in ONE store at once, which is where these three consequences of the rule can be asserted
//! and nowhere else:
//!
//! * every entry of one listing is measured by ITS OWN document, so a store holding many
//!   dashboards of different sizes reports each of them rather than one shared or summed number;
//! * the size a client reads is tied to the body it can retrieve: `Size` less the bytes
//!   `GetDashboard` answers is the completion, which is one constant for every document that
//!   leaves the member to the service and zero for every document that names it;
//! * the number is stable — listing again, and writing the very same document again, report the
//!   same bytes, because a listing reports a dashboard rather than changing one.
//!
//! The generator is `proptest`, seeded from a constant that every assertion names, so a failure is
//! reproducible; the case count is bounded and failure persistence is off, so nothing is written to
//! disk. The rule itself is stated once, by `tests/all/dashboard_document_size.rs`
//! (`expected_size`), and read from there rather than restated here.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::dashboard_document_size::expected_size;
use crate::harness::{build_router, ok};

/// How many documents are drawn. Bounded: each case writes a dashboard, reads it back, is listed
/// beside every other case, and is then written a second time.
const DRAWN_DOCUMENTS: usize = 12;

/// The generator's seed, 32 bytes, named by every assertion so a failure is reproducible.
const DOCUMENT_SEED: &str = "cloudwatch-dashboard-size-draw01";

/// The longest widget list a drawn document holds. Three is enough for a document to hold one
/// widget, a mixture of kinds, and more bytes of widget than of anything else.
const MAX_WIDGETS: usize = 3;

/// The longest list of extra top-level members a drawn document names, out of
/// [`EXTRA_TOP_LEVEL_MEMBERS`].
const MAX_EXTRA_MEMBERS: usize = 2;

/// The values the one top-level member the service fills in may name, as the dashboard body
/// structure defines them for `periodOverride` — AWS's "Dashboard Body Structure and Syntax"
/// reference, which `PutDashboardInput$DashboardBody` points at ("For more information about the
/// syntax, see Dashboard Body Structure and Syntax."): a dashboard either inherits the period its
/// time range implies or lets each widget keep its own.
const PERIOD_OVERRIDE_VALUES: &[&str] = &["auto", "inherit"];

/// Top-level members of the dashboard body structure that a document may name and the service
/// fills in no value for, so a document naming them is held with exactly what it named: the time
/// range a dashboard may fix (`start`, `end`) and the variables its widgets read.
///
/// Source: the same "Dashboard Body Structure and Syntax" reference. They are drawn so that a
/// document's top-level object holds members beside `widgets` and `periodOverride` — a completion
/// that measured a re-rendering, or that filled these in too, would not land on the document's own
/// bytes.
const EXTRA_TOP_LEVEL_MEMBERS: &[(&str, &str)] = &[
    ("start", "\"-PT3H\""),
    ("end", "\"2024-01-01T00:00:00Z\""),
    ("variables", "[{\"type\":\"property\",\"property\":\"region\"}]"),
];

/// The text a drawn widget renders, by index: nothing, one character, text whose bytes outnumber
/// its characters, and text long enough to outweigh everything else the document holds.
fn drawn_labels() -> Vec<String> {
    vec![
        String::new(),
        "x".to_string(),
        "héllo ✅ 日本".to_string(),
        "long ".repeat(40),
    ]
}

/// One widget of the drawn kind, rendering the drawn text, with its position and size on the grid
/// written out or left out.
///
/// The kinds and the member each one needs are the ones `src/ops/put_dashboard.rs` reads off AWS's
/// "Dashboard Body Structure and Syntax" reference (`DEFINING_PROPERTY`, `METRIC_WIDGET` and
/// `EXPLORER_WIDGET`): a metric widget names a data source, a text widget renders `markdown`, an
/// alarm widget names the `alarms` it watches, a log widget runs a `query`, a custom widget calls
/// an `endpoint`, and an explorer widget names what it explores.
fn drawn_widget(kind: usize, label: &str, laid_out: bool) -> Value {
    let properties = match kind % 6 {
        0 => json!({"metrics": [["MyApp", format!("Latency{label}")]], "region": "us-east-1"}),
        1 => json!({"markdown": label}),
        2 => json!({
            "alarms": [format!(
                "arn:aws:cloudwatch:us-east-1:000000000000:alarm:probe{}",
                label.len()
            )],
        }),
        3 => json!({"query": format!("fields @timestamp | filter @message like /{label}/")}),
        4 => json!({
            "endpoint": "arn:aws:lambda:us-east-1:000000000000:function:widget",
            "title": label,
        }),
        _ => json!({"metrics": [{"metricName": "CPUUtilization", "label": label}]}),
    };
    let kind_name = ["metric", "text", "alarm", "log", "custom", "explorer"][kind % 6];
    let mut widget = Map::new();
    widget.insert("type".to_string(), json!(kind_name));
    if laid_out {
        widget.insert("x".to_string(), json!(0));
        widget.insert("y".to_string(), json!(6));
        widget.insert("width".to_string(), json!(12));
        widget.insert("height".to_string(), json!(6));
    }
    widget.insert("properties".to_string(), properties);
    Value::Object(widget)
}

/// What one drawn case is: the widgets the document holds (kind, text and whether the widget's
/// layout is written out), which value it names for the member the service fills in (or none),
/// whether it names that member before `widgets` rather than after, which extra top-level members
/// it names, and whether its text is rendered compactly or indented.
type DrawnDocument = (
    Vec<(usize, usize, bool)>,
    Option<usize>,
    bool,
    Vec<usize>,
    bool,
);

/// Render a drawn case as the `DashboardBody` text a write submits.
///
/// The member order is the order the members are inserted in, so a drawn case that names the
/// defaulted member first really does carry it first; the rendering is the caller's own, compact or
/// indented over several lines, which is what makes two documents of the same value different
/// numbers of bytes.
fn render(drawn: &DrawnDocument) -> String {
    let (widgets, period_override, period_override_first, extras, compact) = drawn;
    let labels = drawn_labels();
    let mut document = Map::new();
    let member = period_override.map(|index| {
        serde_json::from_str::<Value>(&format!(
            "\"{}\"",
            PERIOD_OVERRIDE_VALUES[index % PERIOD_OVERRIDE_VALUES.len()]
        ))
        .expect("a quoted value is JSON")
    });
    if *period_override_first {
        if let Some(value) = member.clone() {
            document.insert("periodOverride".to_string(), value);
        }
    }
    document.insert(
        "widgets".to_string(),
        Value::Array(
            widgets
                .iter()
                .map(|(kind, label, laid_out)| {
                    drawn_widget(*kind, &labels[*label % labels.len()], *laid_out)
                })
                .collect(),
        ),
    );
    for extra in extras {
        let (name, value) = EXTRA_TOP_LEVEL_MEMBERS[extra % EXTRA_TOP_LEVEL_MEMBERS.len()];
        document.insert(
            name.to_string(),
            serde_json::from_str::<Value>(value).expect("an extra member's value is JSON"),
        );
    }
    if !*period_override_first {
        if let Some(value) = member {
            document.insert("periodOverride".to_string(), value);
        }
    }
    let document = Value::Object(document);
    if *compact {
        serde_json::to_string(&document).expect("a drawn document renders")
    } else {
        serde_json::to_string_pretty(&document).expect("a drawn document renders")
    }
}

/// The drawn documents, as the text each one's write submits. Nothing is written to disk — failure
/// persistence is off and a drawn case is a plain tuple of indices.
fn drawn_documents() -> Vec<String> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        DOCUMENT_SEED.len(),
        32,
        "seed {DOCUMENT_SEED:?}: the generator's seed is 32 bytes, got {}",
        DOCUMENT_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The case count is this function's own, which draws one value tree per case; what
            // this configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, DOCUMENT_SEED.as_bytes()),
    );

    let widget = (
        0..6_usize,
        0..drawn_labels().len(),
        proptest::bool::ANY,
    );
    let strategy = (
        proptest::collection::vec(widget, 0..=MAX_WIDGETS),
        proptest::option::of(0..PERIOD_OVERRIDE_VALUES.len()),
        proptest::bool::ANY,
        proptest::collection::vec(
            0..EXTRA_TOP_LEVEL_MEMBERS.len(),
            0..=MAX_EXTRA_MEMBERS,
        ),
        proptest::bool::ANY,
    );
    (0..DRAWN_DOCUMENTS)
        .map(|case| {
            let drawn: DrawnDocument = strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {DOCUMENT_SEED:?}: case {case} could not be drawn: {error}")
                })
                .current();
            render(&drawn)
        })
        .collect()
}

/// The name the case at `index` writes its dashboard under: "The maximum length is 255, and valid
/// characters are A-Z, a-z, 0-9, "-", and "_"." (`PutDashboardInput$DashboardName`).
fn case_name(index: usize) -> String {
    format!("drawn-document-{index:02}")
}

/// The document `GetDashboard` answers for `name`.
async fn read_back(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
) -> Option<String> {
    ok(router, "GetDashboard", &json!({"DashboardName": name}))
        .await
        .get("DashboardBody")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// The size every dashboard the account holds is listed at, by dashboard name — read through ONE
/// listing that names no prefix, so each entry is measured beside every other dashboard the store
/// holds.
async fn listed_sizes(
    router: &smithy_server_runtime::MultiServiceRouter,
) -> BTreeMap<String, i64> {
    let listed = ok(router, "ListDashboards", &json!({})).await;
    assert!(
        listed.get("NextToken").is_none_or(Value::is_null),
        "seed {DOCUMENT_SEED:?}: {DRAWN_DOCUMENTS} dashboards fit on one page, got a \
         continuation in {listed}"
    );
    listed
        .get("DashboardEntries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("seed {DOCUMENT_SEED:?}: a listing answers entries: {listed}"))
        .iter()
        .map(|entry| {
            let name = entry
                .get("DashboardName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("seed {DOCUMENT_SEED:?}: an entry names its dashboard: {entry}")
                })
                .to_string();
            let size = entry
                .get("Size")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    panic!("seed {DOCUMENT_SEED:?}: entry {name:?} reports a size: {entry}")
                });
            (name, size)
        })
        .collect()
}

/// Write `body` as the dashboard `name`.
async fn put(router: &smithy_server_runtime::MultiServiceRouter, name: &str, body: &str) {
    ok(
        router,
        "PutDashboard",
        &json!({"DashboardName": name, "DashboardBody": body}),
    )
    .await;
}

#[tokio::test]
async fn every_drawn_document_is_listed_at_the_bytes_the_service_holds_for_it() {
    let router = build_router();
    let bodies = drawn_documents();
    assert_eq!(
        bodies.len(),
        DRAWN_DOCUMENTS,
        "seed {DOCUMENT_SEED:?}: expected {DRAWN_DOCUMENTS} drawn documents, got {}",
        bodies.len()
    );

    // Each drawn document is written under its own name, so one listing then measures them all at
    // once.
    for (index, body) in bodies.iter().enumerate() {
        let name = case_name(index);
        put(&router, &name, body).await;
        let answered = read_back(&router, &name).await;
        assert_eq!(
            answered.as_deref(),
            Some(body.as_str()),
            "seed {DOCUMENT_SEED:?} case {index}: the document the service holds is the one its \
             reader answers, got {answered:?}"
        );
    }

    let sizes = listed_sizes(&router).await;
    assert_eq!(
        sizes.len(),
        DRAWN_DOCUMENTS,
        "seed {DOCUMENT_SEED:?}: expected one entry per drawn document, got {sizes:?}"
    );

    // Every entry against its OWN document, and the gap between the size reported and the bytes
    // the reader answers collected across the cases: it is the completion, so it is one constant
    // for every document that left the member to the service and zero for every document that
    // named it. A size that mixed the store's dashboards up, or that measured a re-rendering,
    // breaks one of the two.
    let mut completed: Vec<(usize, i64)> = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        let name = case_name(index);
        let reported = *sizes.get(&name).unwrap_or_else(|| {
            panic!("seed {DOCUMENT_SEED:?} case {index}: {name:?} must be listed, got {sizes:?}")
        });
        let expected = expected_size(body);
        assert_eq!(
            reported, expected,
            "seed {DOCUMENT_SEED:?} case {index}: expected the {expected} bytes the service holds \
             for this {}-byte document, got {reported}",
            body.len()
        );
        let gap = reported - i64::try_from(body.len()).expect("a drawn document fits in an i64");
        let names_the_member = serde_json::from_str::<Value>(body)
            .expect("a drawn document is JSON")
            .get("periodOverride")
            .is_some();
        if names_the_member {
            assert_eq!(
                gap, 0,
                "seed {DOCUMENT_SEED:?} case {index}: a document naming the member holds nothing \
                 for the service to fill in, so its {}-byte text is its size, got a gap of {gap}",
                body.len()
            );
        } else {
            completed.push((index, gap));
        }
    }

    assert!(
        !completed.is_empty(),
        "seed {DOCUMENT_SEED:?}: the drawn cases must include a document that leaves the member to \
         the service, got {completed:?}"
    );
    let (first_case, first_gap) = completed[0];
    assert!(
        first_gap > 0,
        "seed {DOCUMENT_SEED:?} case {first_case}: a document completed by the service is \
         measured above its own bytes, got a gap of {first_gap}"
    );
    for (index, gap) in &completed[1..] {
        assert_eq!(
            *gap, first_gap,
            "seed {DOCUMENT_SEED:?} case {index}: the completion is one top-level member, so this \
             document's gap must be case {first_case}'s {first_gap}, got {gap}"
        );
    }
}

#[tokio::test]
async fn listing_again_and_writing_the_same_document_again_report_the_same_bytes() {
    let router = build_router();
    let bodies = drawn_documents();
    for (index, body) in bodies.iter().enumerate() {
        put(&router, &case_name(index), body).await;
    }

    // A listing REPORTS a dashboard, so asking again answers what the first listing answered — and
    // writing the very same document again replaces the dashboard with itself, which is the same
    // dashboard and so the same number of bytes.
    let first = listed_sizes(&router).await;
    let again = listed_sizes(&router).await;
    assert_eq!(
        again, first,
        "seed {DOCUMENT_SEED:?}: a second listing must report the same sizes, got {again:?} \
         against {first:?}"
    );
    for (index, body) in bodies.iter().enumerate() {
        put(&router, &case_name(index), body).await;
    }
    let rewritten = listed_sizes(&router).await;
    assert_eq!(
        rewritten, first,
        "seed {DOCUMENT_SEED:?}: writing each document again leaves every dashboard the size it \
         was, got {rewritten:?} against {first:?}"
    );
}

#[tokio::test]
async fn a_replaced_document_is_measured_by_the_replacement_alone() {
    let router = build_router();
    let bodies = drawn_documents();
    // "If you update a dashboard, the entire contents are replaced with what you specify here."
    // (`PutDashboard`) — so each dashboard is measured by the drawn document it now holds, however
    // large the one it held before was, and the dashboards beside it are untouched.
    let name = case_name(0);
    for (index, body) in bodies.iter().enumerate() {
        put(&router, &case_name(index), body).await;
    }
    let mut standing = listed_sizes(&router).await;

    for (index, body) in bodies.iter().enumerate().rev() {
        put(&router, &name, body).await;
        let answered = read_back(&router, &name).await;
        assert_eq!(
            answered.as_deref(),
            Some(body.as_str()),
            "seed {DOCUMENT_SEED:?} case {index}: the replacement is the document the dashboard \
             holds, got {answered:?}"
        );
        let expected = expected_size(body);
        let sizes = listed_sizes(&router).await;
        assert_eq!(
            sizes.get(&name).copied(),
            Some(expected),
            "seed {DOCUMENT_SEED:?} case {index}: expected the replacement's {expected} bytes, \
             got {sizes:?}"
        );
        standing.insert(name.clone(), expected);
        assert_eq!(
            sizes, standing,
            "seed {DOCUMENT_SEED:?} case {index}: replacing one dashboard's document leaves every \
             other dashboard the size it was, got {sizes:?} against {standing:?}"
        );
    }
}
