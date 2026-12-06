// SPDX-License-Identifier: CC0-1.0

//! How this service states a NUMERIC value outside its member's declared range, over the
//! wire.
//!
//! The rule: a boundary refusal of a value outside a member's modelled `@range` QUOTES the
//! number the request wrote there, then names the member it sat at and the bound that
//! member's values have to respect — `Value '<submitted>' at '<member path>' failed to
//! satisfy constraint: Member must have value {less,greater} than or equal to <bound>`. The
//! value half and the member path come from the request and the bound from the member's
//! declared range, so the sentence reads the same way at whichever end of the range and on
//! whichever member. The rule holds for the CLASS, not for an operation or a member: every
//! `@range` member of this service's surface is stated that way, as is every other SCALAR
//! constraint class, each of which quotes the value it was handed; only a COLLECTION over its
//! `@length`, which has no scalar rendering to quote, states no value half at all. Everything
//! else about the refusal is the framework's and unchanged: HTTP 400, `ValidationException`,
//! the `N validation error(s) detected: ` envelope, and the member path including a list
//! index.
//!
//! The suite is a TABLE over every `@range`-constrained member of this service's surface —
//! `maxResults` on both listings (range 1..100) and a widget's `width` (2..6) and `height`
//! (4..10) on both dashboard writes — crossed with each end of the range: one past the
//! maximum and one past the minimum, each stated at a top-level member and at one nested
//! under a list element. Each range is also exercised ON each published bound, which must
//! still be served. Sources for the catalogue and the bounds: `smithy_query(query="closure",
//! operation="ListDashboards,ListScheduledReports,CreateDashboard")` — `MaxResults` range
//! 1..100, `WidgetWidth` 2..6, `WidgetHeight` 4..10; they are the only `@range` members the
//! model declares.
//!
//! Two neighbouring tests pin the SCOPE of the rule: another constraint class states the
//! value it was given the same way, and a request that breaks a range AND a length states
//! both clauses under one envelope, each quoting its own value.
//!
//! One test states the rule as an INVARIANT rather than row by row: the sentence is a
//! function of the number submitted, the member path and the modelled bound ALONE, so every
//! operation carrying that member answers a given number outside the range with the same one
//! sentence.
//!
//! A last table varies the COUNT: the clause is built per VIOLATION, so a request that breaks
//! several declared ranges at once is answered with one clause per violated member under the
//! counted envelope — two ranges on one widget, one range on each of several widgets, both
//! ends of both widget members on an update — each quoting its own number at its own member,
//! whatever the number of clauses stated.
//!
//! A closing table states the rule one level up, over the CLASSES: every scalar class quotes
//! the value the request submitted, and only a collection over its `@length` states none.
//!
//! Every call goes through the real router, so what these tests assert is what an SDK client
//! sees.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::dashboard_lifecycle::{call, error_code, graph_config, ok_call, router};
use super::refused_value_echo::outside;
use super::scheduled_report_lifecycle::{source_dashboard, EXECUTION_ROLE_ARN};

/// The `message` of an error body. Shared with the sibling sweep over the values a declared
/// range refuses (`tests/all/refused_value_echo.rs`), so one clause format serves both.
///
/// The whole body is handed to the assertions' messages, so a mismatch names what was read.
pub(crate) fn error_message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The envelope a single-clause refusal carries.
pub(crate) fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause a `@range` violation states: the number the request submitted, quoted, then
/// the member path it sat at and the bound that member's values have to respect.
pub(crate) fn range_clause(submitted: i64, path: &str, requirement: &str) -> String {
    valued_clause(&submitted.to_string(), path, requirement)
}

/// The clause a class states for a value it quotes: the value the request submitted, quoted,
/// then the member path and the requirement that value broke.
pub(crate) fn valued_clause(value: &str, path: &str, requirement: &str) -> String {
    format!("{VALUE_HALF_OPENING}{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The opening of a clause that states NO value: `Value` runs straight into `at` — what a
/// COLLECTION over its `@length` reads like, and what no scalar class of this service does.
pub(crate) const VALUELESS_OPENING: &str = "Value at '";

/// The opening of the half of a clause that QUOTES the value the request submitted — what
/// every scalar constraint class carries, `@range` among them.
pub(crate) const VALUE_HALF_OPENING: &str = "Value '";

/// The requirement a value above `max` broke, as the framework words that class.
pub(crate) fn at_most(max: i64) -> String {
    format!("Member must have value less than or equal to {max}")
}

/// The requirement a value below `min` broke, as the framework words that class.
pub(crate) fn at_least(min: i64) -> String {
    format!("Member must have value greater than or equal to {min}")
}

/// A well-formed dashboard ARN, so a row that breaks a widget's range on an update breaks
/// only that. It names no stored dashboard: the boundary refusal is answered before any
/// handler looks one up.
pub(crate) const WELL_FORMED_DASHBOARD_ARN: &str =
    "arn:aws:bcm-dashboards::000000000000:dashboard/no-such";

/// One widget, with `extra` merged over it — the member whose range a row breaks or
/// respects.
pub(crate) fn widget(title: &str, extra: Value) -> Value {
    let mut widget = json!({
        "title": title,
        "configs": [graph_config("UnblendedCost", "LINE", "MONTHLY")]
    });
    for (member, value) in extra.as_object().expect("the overrides are an object") {
        widget[member] = value.clone();
    }
    widget
}

/// One row of the table: a request that breaks exactly one member's `@range`, and the
/// refusal it must be answered with.
struct RangeCase {
    label: &'static str,
    operation: &'static str,
    request: Value,
    /// The dotted member path the clause states.
    path: &'static str,
    /// The bound clause, built from the member's modelled `@range`.
    requirement: String,
    /// The number the request submitted there, which the clause quotes back.
    submitted: i64,
}

fn range_cases() -> Vec<RangeCase> {
    vec![
        RangeCase {
            label: "a dashboard page size one past the maximum",
            operation: "ListDashboards",
            request: json!({"maxResults": 101}),
            path: "maxResults",
            requirement: at_most(100),
            submitted: 101,
        },
        RangeCase {
            label: "a dashboard page size far past the maximum",
            operation: "ListDashboards",
            request: json!({"maxResults": 4096}),
            path: "maxResults",
            requirement: at_most(100),
            submitted: 4096,
        },
        RangeCase {
            label: "a dashboard page size one past the minimum",
            operation: "ListDashboards",
            request: json!({"maxResults": 0}),
            path: "maxResults",
            requirement: at_least(1),
            submitted: 0,
        },
        RangeCase {
            label: "a negative dashboard page size",
            operation: "ListDashboards",
            request: json!({"maxResults": -7}),
            path: "maxResults",
            requirement: at_least(1),
            submitted: -7,
        },
        RangeCase {
            label: "a report page size one past the maximum",
            operation: "ListScheduledReports",
            request: json!({"maxResults": 101}),
            path: "maxResults",
            requirement: at_most(100),
            submitted: 101,
        },
        RangeCase {
            label: "a report page size one past the minimum",
            operation: "ListScheduledReports",
            request: json!({"maxResults": 0}),
            path: "maxResults",
            requirement: at_least(1),
            submitted: 0,
        },
        RangeCase {
            label: "a widget width one past the maximum, on a create",
            operation: "CreateDashboard",
            request: json!({
                "name": "Width Above Max",
                "widgets": [widget("Spend", json!({"width": 7}))]
            }),
            path: "widgets.1.member.width",
            requirement: at_most(6),
            submitted: 7,
        },
        RangeCase {
            label: "a widget width one past the minimum, on a create",
            operation: "CreateDashboard",
            request: json!({
                "name": "Width Below Min",
                "widgets": [widget("Spend", json!({"width": 1}))]
            }),
            path: "widgets.1.member.width",
            requirement: at_least(2),
            submitted: 1,
        },
        RangeCase {
            label: "a widget height one past the maximum, on the second widget of a create",
            operation: "CreateDashboard",
            request: json!({
                "name": "Height Above Max",
                "widgets": [
                    widget("Spend", json!({})),
                    widget("Coverage", json!({"height": 11}))
                ]
            }),
            path: "widgets.2.member.height",
            requirement: at_most(10),
            submitted: 11,
        },
        RangeCase {
            label: "a widget height one past the minimum, on a create",
            operation: "CreateDashboard",
            request: json!({
                "name": "Height Below Min",
                "widgets": [widget("Spend", json!({"height": 3}))]
            }),
            path: "widgets.1.member.height",
            requirement: at_least(4),
            submitted: 3,
        },
        RangeCase {
            label: "a widget width one past the maximum, on an update",
            operation: "UpdateDashboard",
            request: json!({
                "arn": WELL_FORMED_DASHBOARD_ARN,
                "name": "Updated Dashboard",
                "widgets": [widget("Spend", json!({"width": 7}))]
            }),
            path: "widgets.1.member.width",
            requirement: at_most(6),
            submitted: 7,
        },
        RangeCase {
            label: "a widget height one past the minimum, on an update",
            operation: "UpdateDashboard",
            request: json!({
                "arn": WELL_FORMED_DASHBOARD_ARN,
                "name": "Updated Dashboard",
                "widgets": [widget("Spend", json!({"height": 3}))]
            }),
            path: "widgets.1.member.height",
            requirement: at_least(4),
            submitted: 3,
        },
    ]
}

#[tokio::test]
async fn a_range_refusal_quotes_the_number_beside_the_member_and_the_bound() {
    let router = router();

    for case in range_cases() {
        let RangeCase {
            label,
            operation,
            request,
            path,
            requirement,
            submitted,
        } = case;

        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 400,
            "case {label:?}: expected HTTP 400 from {operation}, got {status}: {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {label:?}: expected ValidationException from {operation}, got {:?}: {body}",
            error_code(&body)
        );

        let message = error_message(&body);
        assert_eq!(
            message,
            one_error(&range_clause(submitted, path, &requirement)),
            "case {label:?}: expected the clause to quote the {submitted} it refused beside \
             the member and the bound, got {message:?}"
        );
        // The value half opens the clause: the number the request carried is quoted there,
        // and `Value` never runs straight into the member it refused.
        assert!(
            message.contains(&format!("{VALUE_HALF_OPENING}{submitted}' at '{path}'")),
            "case {label:?}: the clause must quote {submitted} at {path}, got {body}"
        );
        assert!(
            !message.contains(VALUELESS_OPENING),
            "case {label:?}: the clause must state a value half, got {body}"
        );
    }
}

/// One `@range` member of this service's surface, the operations that carry it, and how a
/// request puts a number at it. Bounds and the catalogue of members: the module header's
/// sources.
struct RangeMember {
    label: &'static str,
    /// Every operation whose input reaches this member. They state ONE sentence for it.
    operations: &'static [&'static str],
    /// The dotted member path the clause states.
    path: &'static str,
    min: i64,
    max: i64,
    /// A request for `operation` carrying `number` at this member and breaking nothing else.
    request: fn(&str, i64) -> Value,
}

/// A listing's page size, at the top level of the request.
fn page_size_request(_operation: &str, number: i64) -> Value {
    json!({"maxResults": number})
}

/// A widget's `width`, nested under a list element. An update names a well-formed ARN so the
/// range is the only thing the request breaks.
fn widget_width_request(operation: &str, number: i64) -> Value {
    widget_member_request(operation, "width", number)
}

/// A widget's `height`, nested under a list element.
fn widget_height_request(operation: &str, number: i64) -> Value {
    widget_member_request(operation, "height", number)
}

/// A dashboard write carrying `number` at a widget's `member`.
fn widget_member_request(operation: &str, member: &str, number: i64) -> Value {
    let mut request = json!({
        "name": "One Sentence Per Member",
        "widgets": [widget("Spend", json!({member: number}))]
    });
    if operation == "UpdateDashboard" {
        request["arn"] = json!(WELL_FORMED_DASHBOARD_ARN);
    }
    request
}

fn range_members() -> Vec<RangeMember> {
    vec![
        RangeMember {
            label: "a listing's page size",
            operations: &["ListDashboards", "ListScheduledReports"],
            path: "maxResults",
            min: 1,
            max: 100,
            request: page_size_request,
        },
        RangeMember {
            label: "a widget's width",
            operations: &["CreateDashboard", "UpdateDashboard"],
            path: "widgets.1.member.width",
            min: 2,
            max: 6,
            request: widget_width_request,
        },
        RangeMember {
            label: "a widget's height",
            operations: &["CreateDashboard", "UpdateDashboard"],
            path: "widgets.1.member.height",
            min: 4,
            max: 10,
            request: widget_height_request,
        },
    ]
}

/// The rule as an INVARIANT: the sentence a `@range` violation is stated with is a function
/// of the number submitted, the member path and the modelled bound ALONE.
///
/// The table above pins that sentence row by row; this one holds the member fixed and sweeps
/// the numbers outside its range (the whole domain sweep of `tests/all/refused_value_echo.rs`,
/// whose spread the recorded probe's value is one of), asserting for each that every
/// operation carrying the member stated the SAME one sentence. Were the value half to go
/// missing for this class, or were one operation to word the class its own way, the set of
/// sentences collected for a number would hold something else than that one.
#[tokio::test]
async fn one_sentence_states_a_range_whatever_operation_carried_the_number() {
    let router = router();

    for member in range_members() {
        let RangeMember {
            label,
            operations,
            path,
            min,
            max,
            request,
        } = member;

        // Collected per number submitted — each number is quoted in its own clause, and each
        // has to state ONE sentence over every operation carrying the member.
        let mut stated: BTreeMap<(i64, String), BTreeSet<String>> = BTreeMap::new();
        for (number, requirement) in outside(min, max) {
            for operation in operations {
                let (status, body) = call(&router, operation, &request(operation, number)).await;
                assert_eq!(
                    status, 400,
                    "case {label} {number} at {operation}: expected HTTP 400, got {status}: \
                     {body}"
                );
                assert!(
                    error_code(&body).ends_with("ValidationException"),
                    "case {label} {number} at {operation}: expected ValidationException, got \
                     {:?}: {body}",
                    error_code(&body)
                );
                stated
                    .entry((number, requirement.clone()))
                    .or_default()
                    .insert(error_message(&body));
            }
        }

        for ((number, requirement), sentences) in stated {
            let expected = BTreeSet::from([one_error(&range_clause(number, path, &requirement))]);
            assert_eq!(
                sentences, expected,
                "case {label} {number} against {requirement:?}: every operation carrying the \
                 member must state that one sentence, got {sentences:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_published_bound_is_still_served() {
    let router = router();

    // Each range ON its published bounds: the refusals above are about the value
    // submitted, not about the member. Sources as in the module header — `MaxResults`
    // 1..100, `WidgetWidth` 2..6, `WidgetHeight` 4..10.
    let widget_bounds = [
        ("width at its minimum", "width", 2),
        ("width at its maximum", "width", 6),
        ("height at its minimum", "height", 4),
        ("height at its maximum", "height", 10),
    ];
    for (label, member, bound) in widget_bounds {
        let created = ok_call(
            &router,
            "CreateDashboard",
            &json!({
                "name": format!("Bound {member} {bound}"),
                "widgets": [widget("Spend", json!({member: bound}))]
            }),
        )
        .await;
        let arn = created["arn"].as_str().unwrap_or_default();
        let fetched = ok_call(&router, "GetDashboard", &json!({"arn": arn})).await;
        assert_eq!(
            fetched["widgets"][0][member].as_i64(),
            Some(bound),
            "case {label}: the stored {member} must be the supplied bound: {fetched}"
        );
    }

    // The four dashboards above are what the page sizes below are read against, beside
    // whatever the account already held (this service's AWS-managed catalog lives in the
    // same store), so the total is counted rather than assumed: a page at the minimum
    // holds one dashboard and hands back a cursor, and a page at the maximum holds every
    // stored dashboard — the four created here among them — and hands back none.
    let stored = {
        let mut seen: Vec<Value> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = json!({"maxResults": 100});
            if let Some(token) = &token {
                request["nextToken"] = json!(token);
            }
            let page = ok_call(&router, "ListDashboards", &request).await;
            seen.extend(
                page["dashboards"]
                    .as_array()
                    .unwrap_or_else(|| panic!("expected a page of dashboards: {page}"))
                    .iter()
                    .cloned(),
            );
            match page.get("nextToken").and_then(Value::as_str) {
                Some(next) => token = Some(next.to_string()),
                None => break seen.len(),
            }
        }
    };
    assert!(
        stored >= widget_bounds.len(),
        "the {} dashboards created above must be among the {stored} stored",
        widget_bounds.len()
    );

    for (max_results, expected, cursor) in [(1, 1, true), (100, stored.min(100), stored > 100)] {
        let page = ok_call(&router, "ListDashboards", &json!({"maxResults": max_results})).await;
        let items = page["dashboards"]
            .as_array()
            .unwrap_or_else(|| panic!("case maxResults {max_results}: expected a page: {page}"));
        assert_eq!(
            items.len(),
            expected,
            "case maxResults {max_results}: expected {expected} of the {stored} stored \
             dashboards, got {page}"
        );
        assert_eq!(
            page.get("nextToken").is_some(),
            cursor,
            "case maxResults {max_results}: expected a cursor={cursor}, got {page}"
        );
    }

    // The other listing takes the same bounds, read the same way: two reports are stored
    // first, so a page at the minimum holds one of them and a cursor, and a page at the
    // maximum holds both and none.
    let (dashboard_arn, _) = source_dashboard(&router, "RangeBoundSource").await;
    let reports = ["Range Bound One", "Range Bound Two"];
    for name in reports {
        ok_call(
            &router,
            "CreateScheduledReport",
            &json!({
                "scheduledReport": {
                    "name": name,
                    "dashboardArn": dashboard_arn,
                    "scheduledReportExecutionRoleArn": EXECUTION_ROLE_ARN,
                    "scheduleConfig": {"scheduleExpression": "cron(0 8 1 * ? *)"}
                }
            }),
        )
        .await;
    }
    for (max_results, expected, cursor) in [(1, 1, true), (100, reports.len(), false)] {
        let page =
            ok_call(&router, "ListScheduledReports", &json!({"maxResults": max_results})).await;
        let items = page["scheduledReports"]
            .as_array()
            .unwrap_or_else(|| panic!("case maxResults {max_results}: expected a page: {page}"));
        assert_eq!(
            items.len(),
            expected,
            "case maxResults {max_results}: expected {expected} of the {} stored reports, \
             got {page}",
            reports.len()
        );
        assert_eq!(
            page.get("nextToken").is_some(),
            cursor,
            "case maxResults {max_results}: expected a cursor={cursor}, got {page}"
        );
    }
}

#[tokio::test]
async fn another_constraint_class_states_the_value_it_was_given() {
    let router = router();

    // The scope of the rule: every scalar class quotes what it was handed, the `@range` class
    // among them. `nextToken` targets `NextPageToken`, length 1..8192, so the empty token
    // breaks the length minimum and is stated with the (empty) value it submitted.
    let (status, body) = call(&router, "ListDashboards", &json!({"nextToken": ""})).await;
    assert_eq!(
        status, 400,
        "case an empty nextToken: expected HTTP 400, got {status}: {body}"
    );
    let message = error_message(&body);
    assert_eq!(
        message,
        one_error(
            "Value '' at 'nextToken' failed to satisfy constraint: \
             Member must have length greater than or equal to 1"
        ),
        "case an empty nextToken: expected the length clause to keep its value half, \
         got {message:?}"
    );
}

#[tokio::test]
async fn a_request_breaking_a_range_and_a_length_states_each_with_its_own_value() {
    let router = router();

    // One request, two classes: the page size is past its maximum and the cursor is under
    // its length minimum. Both clauses are stated under one envelope, each quoting the value
    // it was given — the range the number it refused, the length the empty string.
    let (status, body) = call(
        &router,
        "ListScheduledReports",
        &json!({"maxResults": 101, "nextToken": ""}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a bad page size and a bad cursor: expected HTTP 400, got {status}: {body}"
    );
    let message = error_message(&body);
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case a bad page size and a bad cursor: expected the plural envelope over two \
         clauses, got {message:?}"
    );
    for clause in [
        range_clause(101, "maxResults", &at_most(100)),
        "Value '' at 'nextToken' failed to satisfy constraint: \
         Member must have length greater than or equal to 1"
            .to_string(),
    ] {
        assert!(
            message.contains(&clause),
            "case a bad page size and a bad cursor: expected {clause:?} among the clauses, \
             got {message:?}"
        );
    }
}

/// The requirement a string shorter than `min` broke, as the framework words that class.
fn length_at_least(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// One row of the multi-violation table: a request that breaks several constraints at once,
/// and the whole clause set the refusal must state.
struct ClauseSetCase {
    label: &'static str,
    operation: &'static str,
    request: Value,
    /// Every clause the refusal must state, in no particular order.
    clauses: Vec<String>,
}

fn clause_set_cases() -> Vec<ClauseSetCase> {
    vec![
        ClauseSetCase {
            label: "two widgets, each one past a different member's maximum",
            operation: "CreateDashboard",
            request: json!({
                "name": "Two Ranges",
                "widgets": [
                    widget("Spend", json!({"width": 7})),
                    widget("Coverage", json!({"height": 11}))
                ]
            }),
            clauses: vec![
                range_clause(7, "widgets.1.member.width", &at_most(6)),
                range_clause(11, "widgets.2.member.height", &at_most(10)),
            ],
        },
        ClauseSetCase {
            label: "one widget past both of its members' ends",
            operation: "CreateDashboard",
            request: json!({
                "name": "Both Ends One Widget",
                "widgets": [widget("Spend", json!({"width": 1, "height": 11}))]
            }),
            clauses: vec![
                range_clause(1, "widgets.1.member.width", &at_least(2)),
                range_clause(11, "widgets.1.member.height", &at_most(10)),
            ],
        },
        ClauseSetCase {
            label: "three widgets, three ranges across both members and both ends",
            operation: "CreateDashboard",
            request: json!({
                "name": "Three Ranges",
                "widgets": [
                    widget("Spend", json!({"width": 7})),
                    widget("Coverage", json!({"height": 3})),
                    widget("Utilization", json!({"width": 1}))
                ]
            }),
            clauses: vec![
                range_clause(7, "widgets.1.member.width", &at_most(6)),
                range_clause(3, "widgets.2.member.height", &at_least(4)),
                range_clause(1, "widgets.3.member.width", &at_least(2)),
            ],
        },
        ClauseSetCase {
            label: "four ranges over two widgets, on an update",
            operation: "UpdateDashboard",
            request: json!({
                "arn": WELL_FORMED_DASHBOARD_ARN,
                "name": "Four Ranges",
                "widgets": [
                    widget("Spend", json!({"width": 7, "height": 11})),
                    widget("Coverage", json!({"width": 1, "height": 3}))
                ]
            }),
            clauses: vec![
                range_clause(7, "widgets.1.member.width", &at_most(6)),
                range_clause(11, "widgets.1.member.height", &at_most(10)),
                range_clause(1, "widgets.2.member.width", &at_least(2)),
                range_clause(3, "widgets.2.member.height", &at_least(4)),
            ],
        },
        ClauseSetCase {
            // The scope of the rule under the same envelope as a range: `description`
            // targets `Description`, length 1..200, so the empty description quotes its
            // (empty) value beside the widget's range clause, which quotes its number.
            label: "a widget range and an empty description, on a create",
            operation: "CreateDashboard",
            request: json!({
                "name": "Range And Length",
                "description": "",
                "widgets": [widget("Spend", json!({"width": 7}))]
            }),
            clauses: vec![
                valued_clause("", "description", &length_at_least(1)),
                range_clause(7, "widgets.1.member.width", &at_most(6)),
            ],
        },
    ]
}

/// The clauses `message` states, in the order it stated them, after checking that its
/// envelope counted `expected` of them.
fn stated_clauses(label: &str, message: &str, expected: usize) -> Vec<String> {
    let (counted, clauses) = message
        .split_once(" validation errors detected: ")
        .unwrap_or_else(|| {
            panic!(
                "case {label:?}: expected the plural envelope over {expected} clauses, got \
                 {message:?}"
            )
        });
    assert_eq!(
        counted,
        expected.to_string(),
        "case {label:?}: expected the envelope to count {expected} errors, got {message:?}"
    );
    clauses.split("; ").map(str::to_owned).collect()
}

#[tokio::test]
async fn several_ranges_in_one_request_each_name_their_own_member() {
    let router = router();

    for case in clause_set_cases() {
        let ClauseSetCase {
            label,
            operation,
            request,
            clauses,
        } = case;

        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 400,
            "case {label:?}: expected HTTP 400 from {operation}, got {status}: {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {label:?}: expected ValidationException from {operation}, got {:?}: {body}",
            error_code(&body)
        );

        let message = error_message(&body);
        let mut stated = stated_clauses(label, &message, clauses.len());
        let expected_halves = clauses.len();
        let mut expected = clauses;
        stated.sort();
        expected.sort();
        assert_eq!(
            stated, expected,
            "case {label:?}: expected one clause per violated member, got {message:?}"
        );
        // Every clause quotes the value it was handed, however many of them one envelope
        // carries: a `@range` clause its number, a `@length` clause on a string its string.
        assert_eq!(
            message.matches(VALUE_HALF_OPENING).count(),
            expected_halves,
            "case {label:?}: expected {expected_halves} clause(s) to quote a value, got \
             {message:?}"
        );
    }
}

/// The clause a COLLECTION over its `@length` states: the member it sat at and the bound it
/// broke, and no value half — a list or a map has no scalar rendering to quote, so the one
/// class of this surface that states none.
fn collection_clause(path: &str, requirement: &str) -> String {
    format!("{VALUELESS_OPENING}{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement a value with more elements (or characters) than `max` broke, as the
/// framework words that class.
fn length_at_most(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The expression a dashboard ARN has to satisfy, as a refusal publishes it: the member's
/// modelled `@pattern` without the pair of whole-value anchors
/// (`smithy_query(query="shape", shape="DashboardArn")` —
/// `^arn:aws[-a-z0-9]*:bcm-dashboards::[0-9]{12}:dashboard/(\*|[-a-z0-9]+)$`).
const DASHBOARD_ARN_EXPRESSION: &str =
    r"arn:aws[-a-z0-9]*:bcm-dashboards::[0-9]{12}:dashboard/(\*|[-a-z0-9]+)";

/// A dashboard ARN whose account-id position is not twelve digits: long enough to satisfy the
/// member's `@length`, so its `@pattern` is the only constraint the row breaks.
const ARN_OF_THE_WRONG_SHAPE: &str = "arn:aws:bcm-dashboards::123:dashboard/class-table";

/// One row of the class table: a request that breaks exactly ONE modelled constraint, the
/// clause it must be answered with, and what that clause's value half quotes.
struct ClassCase {
    label: &'static str,
    operation: &'static str,
    request: Value,
    /// The whole clause the refusal states, built from the class's own rendering.
    clause: String,
    /// The value the clause quotes, or `None` for a clause that quotes none — a collection's
    /// `@length`, and the `null` an absent member is stated as.
    value_half: Option<&'static str>,
}

/// A widget list of `count` valid widgets: the size is what a row breaks, not a member of
/// one of them.
fn widgets(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| widget(&format!("Widget-{index}"), json!({})))
            .collect(),
    )
}

fn class_cases() -> Vec<ClassCase> {
    vec![
        ClassCase {
            label: "a page size one past its range maximum",
            operation: "ListDashboards",
            request: json!({"maxResults": 101}),
            clause: range_clause(101, "maxResults", &at_most(100)),
            value_half: Some("101"),
        },
        ClassCase {
            label: "a page size one past its range minimum, on the other listing",
            operation: "ListScheduledReports",
            request: json!({"maxResults": 0}),
            clause: range_clause(0, "maxResults", &at_least(1)),
            value_half: Some("0"),
        },
        ClassCase {
            label: "a widget member past its range, nested under a list element",
            operation: "CreateDashboard",
            request: json!({
                "name": "Class Table Widget",
                "widgets": [widget("Spend", json!({"width": 7}))]
            }),
            clause: range_clause(7, "widgets.1.member.width", &at_most(6)),
            value_half: Some("7"),
        },
        ClassCase {
            label: "a cursor under its length minimum",
            operation: "ListDashboards",
            request: json!({"nextToken": ""}),
            clause: valued_clause("", "nextToken", &length_at_least(1)),
            value_half: Some(""),
        },
        ClassCase {
            label: "a description under its length minimum, on a write",
            operation: "CreateDashboard",
            request: json!({
                "name": "Class Table Description",
                "description": "",
                "widgets": [widget("Spend", json!({}))]
            }),
            clause: valued_clause("", "description", &length_at_least(1)),
            value_half: Some(""),
        },
        ClassCase {
            label: "an ARN its member's pattern does not admit",
            operation: "GetResourcePolicy",
            request: json!({"resourceArn": ARN_OF_THE_WRONG_SHAPE}),
            clause: valued_clause(
                ARN_OF_THE_WRONG_SHAPE,
                "resourceArn",
                &format!("Member must satisfy regular expression pattern: {DASHBOARD_ARN_EXPRESSION}"),
            ),
            value_half: Some(ARN_OF_THE_WRONG_SHAPE),
        },
        ClassCase {
            label: "a required member the request left out",
            operation: "CreateDashboard",
            request: json!({"widgets": [widget("Spend", json!({}))]}),
            clause: "Value null at 'name' failed to satisfy constraint: \
                     Member must not be null"
                .to_string(),
            value_half: None,
        },
        ClassCase {
            label: "a collection one past its length maximum",
            operation: "CreateDashboard",
            request: json!({"name": "Class Table Widgets", "widgets": widgets(21)}),
            clause: collection_clause("widgets", &length_at_most(20)),
            value_half: None,
        },
    ]
}

/// The rule one level up from the range class: EVERY scalar class states the value the
/// request submitted in its clause's value half, and only a COLLECTION over its `@length`
/// states none.
///
/// The table spans what that generalisation ranges over — the class (`@range` at either end,
/// `@length` on a string, `@pattern`, an absent required member, `@length` on a list), the
/// operation, the depth the member sits at, and the kind of value (a number, an empty string,
/// a long ARN) — so a class that lost or gained its value half would show up as one row
/// disagreeing with the rest.
#[tokio::test]
async fn every_scalar_class_quotes_its_value_and_only_a_collection_states_none() {
    let router = router();

    for case in class_cases() {
        let ClassCase {
            label,
            operation,
            request,
            clause,
            value_half,
        } = case;

        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 400,
            "case {label:?}: expected HTTP 400 from {operation}, got {status}: {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {label:?}: expected ValidationException from {operation}, got {:?}: {body}",
            error_code(&body)
        );

        let message = error_message(&body);
        assert_eq!(
            message,
            one_error(&clause),
            "case {label:?}: expected {:?}, got {message:?}",
            one_error(&clause)
        );
        match value_half {
            Some(value) => assert!(
                message.contains(&format!("{VALUE_HALF_OPENING}{value}' at '")),
                "case {label:?}: the clause must quote {value:?}, got {message:?}"
            ),
            None => assert!(
                !message.contains(VALUE_HALF_OPENING),
                "case {label:?}: the clause must quote no value, got {message:?}"
            ),
        }
    }
}
