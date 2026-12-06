// SPDX-License-Identifier: CC0-1.0

//! The WINDOW a query of this service's query interface may ask for, over every
//! family that interface binds.
//!
//! Two rules are pinned here, each asserted over a SET of inputs rather than over the
//! one window a recording happens to carry:
//!
//! RULE 1 (the look-back): the data a query of this interface aggregates is retained
//! for seven days, so a `StartQuery*` whose `startTime` is further than that before
//! the instant the call runs is refused with the modelled `ValidationException`
//! (HTTP 400) and mints no query, while a start inside the seven days is accepted,
//! reaches `SUCCEEDED` and has its results served. The refusal states one fixed
//! sentence: it interpolates no instant, no limit and no member name.
//!
//! RULE 2 (a window with no width): a window whose `startTime` equals its `endTime`
//! names no interval to aggregate over. Such a start IS accepted and its query runs
//! to `SUCCEEDED`, and the window is reported when the RESULTS are read — the
//! modelled `ValidationException` (400) in two fixed sentences naming the two input
//! members — rather than served as an empty page a caller could not tell from a
//! period with no traffic in it. The refusal is specific to that query: the results
//! of a query of the same owner over a window with width are still served.
//!
//! The rows span every query family the model binds (the three top-contributors
//! lifecycles and the performance-monitor one), the distance of the start from the
//! call (a second, an hour, days, decades, the epoch), and both sides of each bound.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::harness::{is_uuid_shaped, seconds_ago, targets, Answer, Emulator, REGION};

/// How far back this interface answers from: the seven days this service retains the
/// data a query aggregates, which is what RULE 1 bounds a `startTime` by.
const LOOK_BACK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// An hour, the width most rows below give their window.
const HOUR: Duration = Duration::from_secs(60 * 60);

/// The sentence a start outside the look-back is refused with, whole: fixed text,
/// with nothing of the request in it.
const START_TOO_OLD: &str = "StartTime cannot be more than 7 days in the past";

/// The sentence the results read of a collapsed-window query is refused with, whole:
/// two fixed sentences naming the two input members that bound the window.
const COLLAPSED_WINDOW: &str = "The parameter StartTime must not equal parameter EndTime. \
                                StartTime must be at least 15 minutes before the current time.";

/// How long a poll for a status the clock owes keeps looking before it gives up.
/// Deliberately far longer than the span a started query settles after, so a loaded
/// host does not decide the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long one round of such a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One of the query lifecycles the model binds: each has its own URI family, its own
/// `StartQuery*` members and its own results shape, so every table below runs over
/// all of them rather than over the one the issue recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// `/monitors/{monitorName}/topContributorsQueries`.
    Monitor,
    /// `/workloadInsights/{scopeId}/topContributorsQueries`.
    WorkloadInsights,
    /// `/workloadInsights/{scopeId}/topContributorsDataQueries`.
    WorkloadInsightsData,
    /// `/performance-monitors/{monitorName}/queries`.
    Performance,
}

/// Every family, so a table spans the whole query interface.
const FAMILIES: &[Family] = &[
    Family::Monitor,
    Family::WorkloadInsights,
    Family::WorkloadInsightsData,
    Family::Performance,
];

/// The one value `PerformanceMonitorQueryType` declares
/// (`smithy_query(query="shape",shape="PerformanceMonitorQueryType")`).
const PERFORMANCE_QUERY_TYPE: &str = "TOP_PATHS";

/// One emulator with every owner a query of this interface can hang off already in
/// it: a scope, a monitor and a performance monitor.
struct Plane {
    emulator: Emulator,
    monitor_name: String,
    performance_name: String,
    scope_id: String,
}

impl Plane {
    async fn new() -> Self {
        let emulator = Emulator::new();
        let scope = emulator
            .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
            .await;
        assert_eq!(
            scope.status, 200,
            "the parent scope must be created, got {} with body {}",
            scope.status, scope.body
        );
        let scope_id = scope.text("scopeId");
        let scope_arn = scope.text("scopeArn");

        let monitor_name = "window-bounds-monitor".to_string();
        let monitor = emulator
            .create_monitor(json!({
                "monitorName": monitor_name,
                "scopeArn": scope_arn,
                "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-0123456789abcdef0" }]
            }))
            .await;
        assert_eq!(
            monitor.status, 200,
            "the parent monitor must be created, got {} with body {}",
            monitor.status, monitor.body
        );

        let performance_name = "window-bounds-performance".to_string();
        let performance = emulator
            .create_performance_monitor(json!({
                "monitorName": performance_name,
                "targets": [{
                    // `PerformanceMonitorTarget$type`'s own value set
                    // (`smithy_query(query="shape",shape="PerformanceMonitorTarget")`).
                    "type": "AWS::EC2::VPC",
                    "identifier": format!("arn:aws:ec2:{REGION}:123456789012:vpc/vpc-{:017x}", 1),
                }],
            }))
            .await;
        assert_eq!(
            performance.status, 201,
            "the parent performance monitor must be created, got {} with body {}",
            performance.status, performance.body
        );

        Self {
            emulator,
            monitor_name,
            performance_name,
            scope_id,
        }
    }

    /// The resource this family's queries hang off.
    fn owner(&self, family: Family) -> &str {
        match family {
            Family::Monitor => &self.monitor_name,
            Family::Performance => &self.performance_name,
            _ => &self.scope_id,
        }
    }

    /// The query collection of `family`, from its `StartQuery*` operation's `@http`
    /// URI.
    fn collection(&self, family: Family) -> String {
        let owner = self.owner(family);
        match family {
            Family::Monitor => format!("/monitors/{owner}/topContributorsQueries"),
            Family::WorkloadInsights => format!("/workloadInsights/{owner}/topContributorsQueries"),
            Family::WorkloadInsightsData => {
                format!("/workloadInsights/{owner}/topContributorsDataQueries")
            }
            Family::Performance => format!("/performance-monitors/{owner}/queries"),
        }
    }

    /// A `StartQuery*` body for `family` over the window `start`..`end`: the window
    /// plus whichever members that family's own model marks `@required` — a metric of
    /// its own metric enum and a `destinationCategory` for the top-contributors
    /// families, a `queryType` for the performance-monitor one.
    fn body(family: Family, start: &str, end: &str) -> Value {
        match family {
            Family::Performance => json!({
                "startTime": start,
                "endTime": end,
                "queryType": PERFORMANCE_QUERY_TYPE,
            }),
            // `MonitorMetric` for the monitor family, `WorkloadInsightsMetric` for the
            // two workload-insights ones.
            Family::Monitor => json!({
                "startTime": start,
                "endTime": end,
                "metricName": "ROUND_TRIP_TIME",
                "destinationCategory": "INTRA_AZ",
            }),
            _ => json!({
                "startTime": start,
                "endTime": end,
                "metricName": "RETRANSMISSIONS",
                "destinationCategory": "INTRA_AZ",
            }),
        }
    }

    async fn start(&self, family: Family, start: &str, end: &str) -> Answer {
        self.emulator
            .call(
                "POST",
                &self.collection(family),
                Some(Self::body(family, start, end)),
            )
            .await
    }

    async fn status(&self, family: Family, query_id: &str) -> Answer {
        let path = format!("{}/{query_id}/status", self.collection(family));
        self.emulator.call("GET", &path, None).await
    }

    async fn results(&self, family: Family, query_id: &str) -> Answer {
        let path = format!("{}/{query_id}/results", self.collection(family));
        self.emulator.call("GET", &path, None).await
    }

    /// Look again until the query reports `SUCCEEDED`, so a test that needs a
    /// finished query waits for the CONDITION rather than for a span of the clock.
    async fn await_succeeded(&self, family: Family, query_id: &str, case: &str) {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let read = self.status(family, query_id).await;
            if read.text("status") == "SUCCEEDED" {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {family:?} query {query_id:?} never reached SUCCEEDED; last \
                 status {:?} with body {}",
                read.text("status"),
                read.body
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// The result set `family`'s results read reports its rows in, so an answer can be
/// asserted to be a page of that family rather than merely a 200.
fn rows_member(family: Family) -> &'static str {
    match family {
        Family::WorkloadInsightsData => "datapoints",
        Family::Performance => "data",
        _ => "topContributors",
    }
}

/// RULE 1, the refused side: a `startTime` further before the call than the
/// seven-day look-back is refused, on every family of the interface.
///
/// The rows differ in HOW FAR past the bound the start is — a second, an hour (the
/// recorded shape), a day, a month, a decade, and the epoch — so the refusal is about
/// the bound rather than about one distance, and in whether the window's END is
/// inside the look-back or outside it too.
#[tokio::test]
async fn a_start_past_the_seven_day_look_back_is_refused_on_every_query_family() {
    let plane = Plane::new().await;

    // (case, startTime, endTime). The end is never before the start, so each row is
    // refused for the start's distance and not for an inverted window.
    let rows: Vec<(&str, String, String)> = vec![
        (
            "one second past the bound",
            seconds_ago(LOOK_BACK + Duration::from_secs(1)),
            seconds_ago(LOOK_BACK + Duration::from_secs(1) - HOUR),
        ),
        (
            "an hour past the bound, the recorded shape",
            seconds_ago(LOOK_BACK + HOUR),
            seconds_ago(LOOK_BACK),
        ),
        (
            "a day past the bound",
            seconds_ago(LOOK_BACK + Duration::from_secs(24 * 60 * 60)),
            seconds_ago(LOOK_BACK + Duration::from_secs(23 * 60 * 60)),
        ),
        (
            "a month before the call, end outside the bound too",
            seconds_ago(Duration::from_secs(30 * 24 * 60 * 60)),
            seconds_ago(Duration::from_secs(29 * 24 * 60 * 60)),
        ),
        (
            "a decade before the call, end inside the bound",
            seconds_ago(Duration::from_secs(10 * 365 * 24 * 60 * 60)),
            seconds_ago(HOUR),
        ),
        (
            "the epoch",
            "1970-01-01T00:00:00Z".to_string(),
            "1970-01-01T01:00:00Z".to_string(),
        ),
    ];

    for family in FAMILIES {
        for (case, start, end) in &rows {
            let answer = plane.start(*family, start, end).await;
            assert_eq!(
                answer.status, 400,
                "case {family:?}/{case:?}: expected 400 for a start past the look-back, got {} \
                 with body {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.class(),
                "ValidationException",
                "case {family:?}/{case:?}: expected ValidationException, got {:?} with body {}",
                answer.class(),
                answer.body
            );
            assert_eq!(
                answer.sentence(),
                START_TOO_OLD,
                "case {family:?}/{case:?}: expected the fixed look-back sentence, got {:?}",
                answer.sentence()
            );
            assert_eq!(
                answer.member("queryId"),
                &Value::Null,
                "case {family:?}/{case:?}: a refused start mints no query, got {}",
                answer.body
            );
        }
    }
}

/// RULE 1, the accepted side: a `startTime` inside the look-back is accepted, mints a
/// query, and that query reaches `SUCCEEDED` and has its results served.
///
/// The rows differ in where inside the seven days the window sits — ending at the
/// call, an hour ago, a day ago, and beginning in the last hour the bound admits (the
/// recorded accepted neighbour) — so the rule is shown to admit the whole retained
/// period and not just a recent window. The bound instant ITSELF is not a row: the
/// clock moves between rendering a request and the handler reading it, so a start
/// rendered as exactly seven days ago is already past the bound by the time it is
/// judged.
#[tokio::test]
async fn a_start_inside_the_seven_day_look_back_is_served_on_every_query_family() {
    let plane = Plane::new().await;

    // (case, how long before the call the window starts, how long before it ends).
    let rows: Vec<(&str, Duration, Duration)> = vec![
        (
            "a window ending at the call",
            Duration::from_secs(10 * 60),
            Duration::ZERO,
        ),
        ("an hour-long window an hour ago", HOUR * 2, HOUR),
        (
            "a window a day ago",
            Duration::from_secs(25 * 60 * 60),
            Duration::from_secs(24 * 60 * 60),
        ),
        (
            "the last hour the bound admits, the recorded neighbour",
            LOOK_BACK - HOUR,
            LOOK_BACK - HOUR * 2,
        ),
    ];

    for family in FAMILIES {
        for (case, starts_ago, ends_ago) in &rows {
            let start = seconds_ago(*starts_ago);
            let end = seconds_ago(*ends_ago);
            let answer = plane.start(*family, &start, &end).await;
            assert_eq!(
                answer.status, 200,
                "case {family:?}/{case:?}: expected 200 for a start inside the look-back, got \
                 {} with body {}",
                answer.status, answer.body
            );
            let query_id = answer.text("queryId");
            assert!(
                is_uuid_shaped(&query_id),
                "case {family:?}/{case:?}: expected a minted queryId, got {query_id:?}"
            );

            // The accepted query is answerable: it finishes on the clock and its
            // results are served, which is what makes the refusal above a refusal of
            // the window rather than of the whole family.
            plane.await_succeeded(*family, &query_id, case).await;
            let results = plane.results(*family, &query_id).await;
            assert_eq!(
                results.status, 200,
                "case {family:?}/{case:?}: expected the results of a succeeded query to be \
                 served, got {} with body {}",
                results.status, results.body
            );
            assert!(
                results.member(rows_member(*family)).is_array(),
                "case {family:?}/{case:?}: expected a page of {:?}, got {}",
                rows_member(*family),
                results.body
            );
        }
    }
}

/// RULE 2: a query whose window has no width is started and runs, and its RESULTS
/// read is refused — on every family, and without that refusal touching another
/// query of the same owner.
///
/// The rows differ in WHERE in the retained period the collapsed instant sits (a
/// quarter of an hour, an hour, a day and nearly the whole look-back before the
/// call), so the rule is about the two instants being equal and not about which
/// instant they are.
#[tokio::test]
async fn the_results_of_a_zero_width_window_are_refused_on_every_query_family() {
    let plane = Plane::new().await;

    let rows: Vec<(&str, Duration)> = vec![
        ("a quarter of an hour before the call", Duration::from_secs(15 * 60)),
        ("an hour before the call, the recorded shape", HOUR),
        ("a day before the call", Duration::from_secs(24 * 60 * 60)),
        ("the oldest instant the look-back admits", LOOK_BACK - HOUR),
    ];

    for family in FAMILIES {
        for (case, at) in &rows {
            let instant = seconds_ago(*at);
            // The start is ACCEPTED: the collapsed window is reported at the read.
            let started = plane.start(*family, &instant, &instant).await;
            assert_eq!(
                started.status, 200,
                "case {family:?}/{case:?}: a collapsed window is accepted by the start, got {} \
                 with body {}",
                started.status, started.body
            );
            let query_id = started.text("queryId");
            assert!(
                is_uuid_shaped(&query_id),
                "case {family:?}/{case:?}: expected a minted queryId, got {query_id:?}"
            );

            // And it runs to the terminal status, exactly as a query with a window
            // does.
            plane.await_succeeded(*family, &query_id, case).await;

            let refused = plane.results(*family, &query_id).await;
            assert_eq!(
                refused.status, 400,
                "case {family:?}/{case:?}: expected 400 from the results of a collapsed \
                 window, got {} with body {}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.class(),
                "ValidationException",
                "case {family:?}/{case:?}: expected ValidationException, got {:?} with body {}",
                refused.class(),
                refused.body
            );
            assert_eq!(
                refused.sentence(),
                COLLAPSED_WINDOW,
                "case {family:?}/{case:?}: expected the two fixed sentences for a collapsed \
                 window, got {:?}",
                refused.sentence()
            );
            assert_eq!(
                refused.member(rows_member(*family)),
                &Value::Null,
                "case {family:?}/{case:?}: a refused read serializes no page, got {}",
                refused.body
            );
            // Reading it again answers the same way: the refusal is a property of the
            // stored window, not of the first read.
            let again = plane.results(*family, &query_id).await;
            assert_eq!(
                again.body, refused.body,
                "case {family:?}/{case:?}: two reads of one query answer the same body, got {} \
                 then {}",
                refused.body, again.body
            );
        }

        // The complement: the refusal is specific to the query whose window
        // collapsed. A query of the SAME owner over a window with width is still
        // served afterwards.
        let start = seconds_ago(HOUR * 2);
        let end = seconds_ago(HOUR);
        let neighbour = plane.start(*family, &start, &end).await;
        assert_eq!(
            neighbour.status, 200,
            "case {family:?}: the neighbouring query must start, got {} with body {}",
            neighbour.status, neighbour.body
        );
        let neighbour_id = neighbour.text("queryId");
        plane
            .await_succeeded(*family, &neighbour_id, "the neighbouring query")
            .await;
        let served = plane.results(*family, &neighbour_id).await;
        assert_eq!(
            served.status, 200,
            "case {family:?}: a window with width is still served, got {} with body {}",
            served.status, served.body
        );
        assert!(
            served.member(rows_member(*family)).is_array(),
            "case {family:?}: expected a page of {:?}, got {}",
            rows_member(*family),
            served.body
        );
    }
}
