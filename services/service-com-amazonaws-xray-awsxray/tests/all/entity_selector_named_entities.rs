// SPDX-License-Identifier: CC0-1.0

//! How `GetTimeSeriesServiceStatistics` reads the entity selector, and what it
//! judges FIRST, end to end over the wire (the `Xray` harness in
//! [`super::xray_wire`]).
//!
//! Two rules:
//!
//! * the `service(…)` / `edge(…)` / `id(…)` entity functions name an entity in
//!   either spelling this crate's one reader of X-Ray's filter language admits —
//!   an `id(…)` function labelling the entity's members, or the entity's NAME as
//!   a quoted string — so a text accepted as a group's `FilterExpression` is
//!   accepted as an `EntitySelectorExpression` too, and a well-formed selector
//!   naming nothing the store recorded is ANSWERED with
//!   `TimeSeriesServiceStatistics` empty and `ContainsOldGroupVersions` false
//!   rather than refused ("A filter expression defining entities that will be
//!   aggregated for statistics. Supports ID, service, and edge functions",
//!   `smithy_query(query="doc",shape="GetTimeSeriesServiceStatisticsRequest",
//!   member="EntitySelectorExpression",
//!   model_path="services/service-com-amazonaws-xray-awsxray/smithy-model/com-amazonaws-xray-awsxray.json")`);
//! * the REQUIRED window is judged before the optional expression, so a request
//!   whose `EndTime` precedes its `StartTime` is refused in the crate's one
//!   wording for that mistake whatever its expression says — a caller that mixed
//!   up its bounds is told so instead of being told its expression is
//!   unreadable.
//!
//! The rows differ along what the rules generalise over: the function a selector
//! names its entities with, the spelling each entity is named in (quoted name,
//! `id(…)`, a name with a type beside it), whether the entity is one the store
//! recorded, and — for the precedence rule — whether the expression beside the
//! inverted window is well formed, unreadable, or absent.

use serde_json::{json, Value};
use service_com_amazonaws_xray_awsxray::state::INVERTED_WINDOW_MESSAGE;

use super::xray_wire::{array, root_document, trace_id, Answer, Xray};

/// The `/TimeSeriesServiceStatistics` URI this operation is bound to.
const PATH: &str = "/TimeSeriesServiceStatistics";

/// A 60-second-aligned epoch instant well in the past, so a case's aggregation
/// periods are easy to read: `1_699_999_980 == 60 * 28_333_333`.
const ALIGNED: f64 = 1_699_999_980.0;

/// The traffic every selector row is evaluated over: a `frontend` request that
/// called `backend`, and one request of `other` — so a selector along a name, a
/// type or an edge direction selects a different subset.
async fn seed(xray: &Xray) {
    let trace = trace_id(901);
    let mut frontend = root_document(
        "9010000000000001",
        &trace,
        "frontend",
        ALIGNED + 1.0,
        Some(ALIGNED + 2.0),
    );
    frontend["origin"] = json!("AWS::EC2::Instance");
    let mut backend = root_document(
        "9010000000000002",
        &trace,
        "backend",
        ALIGNED + 1.2,
        Some(ALIGNED + 1.8),
    );
    backend["parent_id"] = json!("9010000000000001");
    let other = root_document(
        "9010000000000003",
        &trace,
        "other",
        ALIGNED + 3.0,
        Some(ALIGNED + 3.5),
    );

    let put = xray
        .put_segments(&[
            frontend.to_string(),
            backend.to_string(),
            other.to_string(),
        ])
        .await;
    assert_eq!(
        (put.status, array(&put.body, "UnprocessedTraceSegments").len()),
        (200, 0),
        "seeding the selector fixture must store every document, got {put:?}"
    );
}

/// `GetTimeSeriesServiceStatistics` over the fixture's window with `selector`.
async fn statistics(xray: &Xray, selector: Option<&str>) -> Answer {
    let mut body = json!({
        "StartTime": ALIGNED,
        "EndTime": ALIGNED + 60.0,
        "Period": 60,
    });
    if let Some(selector) = selector {
        body["EntitySelectorExpression"] = json!(selector);
    }
    xray.call(PATH, &body).await
}

/// One period's `(ServiceSummaryStatistics, EdgeSummaryStatistics)`
/// `TotalCount`.
fn totals(period: &Value) -> (Option<i64>, Option<i64>) {
    let count = |member: &str| {
        period
            .get(member)
            .and_then(|summary| summary.get("TotalCount"))
            .and_then(Value::as_i64)
    };
    (
        count("ServiceSummaryStatistics"),
        count("EdgeSummaryStatistics"),
    )
}

// =============================================================================
// 1. An entity is named by a quoted name exactly as it is by an id(…) function
// =============================================================================

/// `(service TotalCount, edge TotalCount)` one period must report.
type Period = (Option<i64>, Option<i64>);

#[tokio::test]
async fn an_entity_named_by_a_quoted_string_selects_what_the_id_function_does() {
    let xray = Xray::new();
    seed(&xray).await;

    // Rows differ along the function, the spelling of each entity it names, and
    // whether that entity is one the store recorded. Each pair of rows that
    // names ONE entity in the two spellings must answer identically.
    let rows: Vec<(&str, &str, Vec<Period>)> = vec![
        (
            "a service named by a quoted string",
            "service(\"frontend\")",
            vec![(Some(1), Some(1))],
        ),
        (
            "the same service named by an id function",
            "service(id(name: \"frontend\"))",
            vec![(Some(1), Some(1))],
        ),
        (
            "a quoted name with the type the segment reports beside it",
            "service(\"frontend\", \"AWS::EC2::Instance\")",
            vec![(Some(1), Some(1))],
        ),
        (
            "a quoted name with a type the segment does not report",
            "service(\"frontend\", \"AWS::ECS::Container\")",
            Vec::new(),
        ),
        (
            "another service named by a quoted string",
            "service(\"other\")",
            vec![(Some(1), Some(1))],
        ),
        (
            "an edge whose ends are quoted names",
            "edge(\"frontend\", \"backend\")",
            vec![(None, Some(1))],
        ),
        (
            "the same edge named by id functions",
            "edge(id(name: \"frontend\"), id(name: \"backend\"))",
            vec![(None, Some(1))],
        ),
        (
            "that edge the other way about",
            "edge(\"backend\", \"frontend\")",
            Vec::new(),
        ),
        (
            "a quoted name nothing recorded",
            "service(\"nonexistent-service\")",
            Vec::new(),
        ),
        (
            "an edge nothing recorded",
            "edge(\"nonexistent-source\", \"nonexistent-target\")",
            Vec::new(),
        ),
    ];

    for (case, selector, expected) in rows {
        let answered = statistics(&xray, Some(selector)).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: a well-formed selector is answered, not refused, got {answered:?}"
        );
        let actual: Vec<Period> = array(&answered.body, "TimeSeriesServiceStatistics")
            .iter()
            .map(totals)
            .collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected (service, edge) TotalCount per period {expected:?}, got \
             {answered:?}"
        );
        // Selecting nothing is an empty aggregation, and no aggregation here
        // spans a changed group version.
        assert_eq!(
            answered.get("ContainsOldGroupVersions"),
            &json!(false),
            "case {case:?}: expected ContainsOldGroupVersions false, got {answered:?}"
        );
        assert!(
            answered.get("TimeSeriesServiceStatistics").is_array(),
            "case {case:?}: an answered aggregation carries the list, got {answered:?}"
        );
    }
}

// =============================================================================
// 2. One language: what a group stores as its FilterExpression a selector reads
// =============================================================================

#[tokio::test]
async fn a_text_a_group_accepts_is_a_text_the_selector_accepts() {
    let xray = Xray::new();
    seed(&xray).await;

    // Rows: the entity-function texts a group's `FilterExpression` is stored
    // with, each of which the selector must read too — one naming recorded
    // traffic and one naming none, in both spellings.
    let texts = [
        "service(\"frontend\")",
        "service(id(name: \"frontend\"))",
        "service(\"nonexistent-service\")",
        "edge(\"frontend\", \"backend\")",
    ];

    for (index, text) in texts.iter().enumerate() {
        let group = format!("selector-parity-{index}");
        let created = xray
            .call(
                "/CreateGroup",
                &json!({"GroupName": group, "FilterExpression": text}),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {text:?}: the group must store the expression, got {created:?}"
        );
        let selected = statistics(&xray, Some(text)).await;
        assert_eq!(
            selected.status, 200,
            "case {text:?}: the same text must be read as a selector, got {selected:?}"
        );
    }
}

// =============================================================================
// 3. The window mistake is reported ahead of anything the expression says
// =============================================================================

#[tokio::test]
async fn an_inverted_window_is_refused_in_the_windows_own_words() {
    let xray = Xray::new();
    seed(&xray).await;

    // Rows differ along what the request carries BESIDE the inverted window: a
    // well-formed selector in each spelling, one that is not of the language at
    // all, a group that does not exist, a period nothing serves, and nothing —
    // none of which changes which mistake is reported.
    let rows: Vec<(&str, Value)> = vec![
        ("nothing beside the window", json!({})),
        (
            "a selector naming a service by a quoted string",
            json!({"EntitySelectorExpression": "service(\"frontend\")"}),
        ),
        (
            "a selector naming a service with an id function",
            json!({"EntitySelectorExpression": "service(id(name: \"frontend\"))"}),
        ),
        (
            "a selector that is not of the language",
            json!({"EntitySelectorExpression": "select everything"}),
        ),
        (
            "a GroupName that names no group",
            json!({"GroupName": "absent"}),
        ),
        ("a Period nothing serves", json!({"Period": 0})),
    ];

    for (case, extra) in rows {
        // The window runs BACKWARDS: the end precedes the start.
        let mut body = json!({"StartTime": ALIGNED + 60.0, "EndTime": ALIGNED});
        for (member, value) in extra.as_object().expect("the row is an object") {
            body[member.as_str()] = value.clone();
        }
        let refused = xray.call(PATH, &body).await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (400, Some("InvalidRequestException")),
            "case {case:?}: an inverted window is an invalid request, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            Some(INVERTED_WINDOW_MESSAGE),
            "case {case:?}: expected {INVERTED_WINDOW_MESSAGE:?}, got {refused:?}"
        );
    }

    // And a window that runs forwards is answered, so the refusal above is the
    // window's order and not the rest of the request.
    let answered = statistics(&xray, Some("service(\"frontend\")")).await;
    assert_eq!(
        answered.status, 200,
        "the same request over a forward window must be answered, got {answered:?}"
    );
}
