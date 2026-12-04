// SPDX-License-Identifier: CC0-1.0

//! BY HOW MUCH the size a dashboard listing reports may differ from the body that was submitted.
//!
//! The rule under test: **"The size of the dashboard, in bytes." (`DashboardEntry$Size`, a long —
//! `smithy_query(query="shape",shape="DashboardEntry")`) is the byte length of the document the
//! service HOLDS — the submitted text, byte for byte, completed with the top-level members of the
//! dashboard body structure that the body left to the service — so the GAP between the reported
//! size and the submitted body's own bytes is the completion and nothing else.** The completion is
//! a TOP-LEVEL member, so that gap is a CONSTANT: it does not grow with the number of widgets a
//! document holds, with how long their text is, with which kinds of widget they are, or with how
//! the document is rendered, and it is zero for a document that already names the member.
//!
//! The rule itself is stated once, by `tests/all/dashboard_document_size.rs`: this suite measures
//! the gap through that statement (`expected_size`) and through the same write/list/read sequence
//! (`written_size_and_body`), rather than restating either. What is new here is the gap ACROSS the
//! dimensions the suites beside this one hold fixed, asserted as one number shared by every row: a
//! completion that filled a widget's layout or its rendering members in before measuring would
//! show up as a gap that grows with the widgets, and a size counted over a re-rendering of the
//! parsed document would show up as a gap that shrinks, and goes negative, as the same document is
//! written with more whitespace.

use crate::dashboard_document_size::{expected_size, written_size_and_body};
use crate::harness::build_router;
use serde_json::Value;

/// A dashboard document holding `widgets`, rendered compactly.
fn body_of(widgets: &[String]) -> String {
    format!("{{\"widgets\":[{}]}}", widgets.join(","))
}

/// One widget of each kind the dashboard body structure defines, written with nothing but what
/// that kind needs — the kinds and their defining members as `src/ops/put_dashboard.rs` reads them
/// off AWS's "Dashboard Body Structure and Syntax" reference (`DEFINING_PROPERTY`,
/// `METRIC_WIDGET` and `EXPLORER_WIDGET`): a metric widget names a data source, a text widget
/// renders `markdown`, an alarm widget names the `alarms` it watches, a log widget runs a `query`,
/// a custom widget calls an `endpoint`, and an explorer widget names what it explores.
fn widget_of_each_kind() -> Vec<(&'static str, String)> {
    vec![
        (
            "a metric widget",
            r#"{"type":"metric","properties":{"metrics":[["MyApp","Latency"]],"region":"us-east-1"}}"#
                .to_string(),
        ),
        (
            "a text widget",
            r#"{"type":"text","properties":{"markdown":"A note"}}"#.to_string(),
        ),
        (
            "an alarm widget",
            r#"{"type":"alarm","properties":{"alarms":["arn:aws:cloudwatch:us-east-1:000000000000:alarm:probe"]}}"#
                .to_string(),
        ),
        (
            "a log widget",
            r#"{"type":"log","properties":{"query":"fields @timestamp"}}"#.to_string(),
        ),
        (
            "a custom widget",
            r#"{"type":"custom","properties":{"endpoint":"arn:aws:lambda:us-east-1:000000000000:function:widget"}}"#
                .to_string(),
        ),
        (
            "an explorer widget",
            r#"{"type":"explorer","properties":{"metrics":[{"metricName":"CPUUtilization"}]}}"#
                .to_string(),
        ),
    ]
}

/// A text widget whose `markdown` holds `label`, with its layout written out and a space after
/// every separator — the rendering a caller's own serializer writes by default, which holds more
/// bytes than the compact one for the same value.
fn spaced_widget(label: &str) -> String {
    format!(
        "{{\"type\": \"text\", \"x\": 0, \"y\": 0, \"width\": 6, \"height\": 3, \"properties\": \
         {{\"markdown\": \"{label}\"}}}}"
    )
}

/// The gap the rule states for a document written with `body`: the size it must be measured at,
/// less the bytes the body itself holds. Taken from the one statement of the rule this crate has
/// (`tests/all/dashboard_document_size.rs`), so a row here cannot disagree with the suites beside
/// it about what the completion is.
fn gap_the_rule_states(body: &str) -> i64 {
    expected_size(body) - i64::try_from(body.len()).expect("a row's body fits in an i64")
}

/// Write `body` as the dashboard `name` and answer the gap the listing MEASURES for it — having
/// first asserted that the document a client reads back is the text that was written, since the
/// gap is only about a document the reader answers unchanged.
async fn measured_gap(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
    body: &str,
) -> i64 {
    let (size, read_back) = written_size_and_body(router, name, body).await;
    assert_eq!(
        read_back.as_deref(),
        Some(body),
        "case {case:?}: GetDashboard must answer the document that was written, got {read_back:?}"
    );
    let reported = size
        .unwrap_or_else(|| panic!("case {case:?}: the dashboard just written must be listed"));
    reported - i64::try_from(body.len()).expect("a row's body fits in an i64")
}

#[tokio::test]
async fn the_gap_is_one_top_level_member_whatever_the_document_holds() {
    let router = build_router();
    // Rows differ along everything the completion is NOT a function of: which kind of widget the
    // document holds, how many widgets it holds, how long the text inside them is, whether that
    // text is ASCII, and how the document is rendered. Every row leaves the one defaulted
    // top-level member to the service and holds a member of its own, so one gap answers all of
    // them.
    let mut rows: Vec<(String, String)> = vec![(
        "a document holding no widget".to_string(),
        "{\"widgets\":[]}".to_string(),
    )];
    for (case, widget) in widget_of_each_kind() {
        rows.push((
            format!("a document holding {case}"),
            body_of(std::slice::from_ref(&widget)),
        ));
    }
    // Widget COUNT: a completion that filled each widget in would grow the gap with the count.
    for count in [2_usize, 7, 30] {
        let widgets: Vec<String> = widget_of_each_kind()
            .into_iter()
            .map(|(_, widget)| widget)
            .cycle()
            .take(count)
            .collect();
        rows.push((
            format!("a document holding {count} widgets"),
            body_of(&widgets),
        ));
    }
    // Text LENGTH, including a label whose bytes outnumber its characters.
    for label in ["", "x", &"long ".repeat(120), "héllo ✅ 日本"] {
        rows.push((
            format!("a document whose widget holds {} bytes of text", label.len()),
            body_of(std::slice::from_ref(&spaced_widget(label))),
        ));
    }
    // RENDERING: a size counted over a re-rendering of the parsed document would answer one number
    // for these two and for the compact rows above, so their gap would not be the shared one.
    let spaced = format!("{{\"widgets\": [{}]}}", spaced_widget("## Dashboard"));
    let indented = serde_json::to_string_pretty(
        &serde_json::from_str::<Value>(&spaced).expect("the row is JSON"),
    )
    .expect("the row renders");
    rows.push(("a document rendered with spaces".to_string(), spaced));
    rows.push((
        "a document indented over several lines".to_string(),
        indented,
    ));

    let mut gaps: Vec<(String, i64)> = Vec::new();
    for (index, (case, body)) in rows.iter().enumerate() {
        let name = format!("completed-{index}");
        let measured = measured_gap(&router, case, &name, body).await;
        let stated = gap_the_rule_states(body);
        assert_eq!(
            measured, stated,
            "case {case:?}: expected the reported size to be this {}-byte body plus the {stated} \
             bytes of the member the service fills in, got a gap of {measured}",
            body.len()
        );
        gaps.push((case.clone(), measured));
    }

    // The rows against EACH OTHER, which is what states the gap as a CONSTANT rather than as a
    // number that happens to be right for one document. A gap carrying a per-widget term, or one
    // counted over a re-rendering, differs between these rows however it is computed.
    let (first_case, first_gap) = &gaps[0];
    assert!(
        *first_gap > 0,
        "case {first_case:?}: a document that leaves the member to the service is measured above \
         its own bytes, got a gap of {first_gap}"
    );
    for (case, gap) in &gaps[1..] {
        assert_eq!(
            gap, first_gap,
            "case {case:?}: the completion is one top-level member, so this document's gap must \
             be case {first_case:?}'s {first_gap}, got {gap}"
        );
    }
}

#[tokio::test]
async fn a_document_that_names_the_member_itself_shows_no_gap() {
    let router = build_router();
    // The other half of the rule, over the same widget kinds and renderings: a document that chose
    // a value for the member is held exactly as it was written, so there is nothing to complete
    // and the size is the body's own bytes — whatever the document holds, and whichever of the
    // member's two values it names.
    let mut rows: Vec<(String, String)> = Vec::new();
    for value in ["\"auto\"", "\"inherit\""] {
        for (case, widget) in widget_of_each_kind() {
            let widgets = body_of(std::slice::from_ref(&widget));
            let closes = widgets.rfind('}').expect("a row's document closes");
            rows.push((
                format!("{case} in a document naming {value}"),
                format!(
                    "{},\"periodOverride\":{value}{}",
                    &widgets[..closes],
                    &widgets[closes..]
                ),
            ));
        }
        rows.push((
            format!("a spaced document naming {value} first"),
            format!(
                "{{\"periodOverride\": {value}, \"widgets\": [{}]}}",
                spaced_widget("## Dashboard")
            ),
        ));
    }

    for (index, (case, body)) in rows.iter().enumerate() {
        let name = format!("named-{index}");
        let measured = measured_gap(&router, case, &name, body).await;
        assert_eq!(
            measured, 0,
            "case {case:?}: a document that names the member holds nothing for the service to \
             fill in, so its {}-byte text is its size, got a gap of {measured}",
            body.len()
        );
    }
}
