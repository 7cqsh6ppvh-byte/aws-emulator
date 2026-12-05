// SPDX-License-Identifier: CC0-1.0

//! The FAR EDGE of the window `ListEfficiencyMetrics` reports a series over,
//! driven over the wire (`awsJson1_0`) through the same multi-service router the
//! emulator boots.
//!
//! The rule under test: a granularity's window is the number of intervals the
//! service states it supports, counted ENDING at the present interval, so the
//! earliest interval either bound of a `timePeriod` may name is that many
//! intervals back counting the present one, a period over the whole window
//! carries exactly that many data points, and the interval one step further back
//! is refused with the window stated in that granularity's own intervals.
//!
//! Each table spans both granularities and the periods the rule separates — the
//! whole window, one interval at either edge, a stretch in the middle, the first
//! interval outside the window and periods well before it — and every period is
//! built from the clock rather than written as a fixed date, because the window
//! moves with the clock.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cost_optimization_hub::{
    assert_stated_rule_refusal, call, day_text, enrolled_router, month_text, months_after,
    months_before, today,
};

/// The member a refusal about the start of the period attributes itself to.
const START_MEMBER: &str = "timePeriod.start";

/// How the service names this input member in a message: the capitalization of
/// the shape the member targets (`smithy_query(query="shape",
/// shape="TimePeriod")`), not the wire spelling `timePeriod`.
const MEMBER_IN_MESSAGE: &str = "TimePeriod";

/// How many attempts a case gets at a period derived from the clock: the UTC day
/// rolls over at most once, so one re-read is enough and two are slack.
const ATTEMPTS: usize = 3;

/// Each granularity with the window the service states for it and the name it
/// states that window's intervals in — the figures its own refusal sentence
/// carries ("Daily granularity supports up to 90 days.", "Monthly granularity
/// supports up to 3 months."), which are the service's own because the model
/// states no window.
struct Reported {
    granularity: &'static str,
    window: i64,
    window_unit: &'static str,
}

const REPORTED: &[Reported] = &[
    Reported {
        granularity: "Daily",
        window: 90,
        window_unit: "days",
    },
    Reported {
        granularity: "Monthly",
        window: 3,
        window_unit: "months",
    },
];

/// One case's period, stated as how many intervals back from the PRESENT one
/// each of its bounds names: `start_back` intervals back for the inclusive
/// start, `end_back` for the exclusive end, where `-1` is the interval AFTER the
/// present one — the bound of a series whose last data point is the present
/// interval.
struct Case {
    case: &'static str,
    granularity: &'static str,
    start_back: i64,
    end_back: i64,
}

/// A well-formed request for one granularity over one period.
fn request(granularity: &str, start: &str, end: &str) -> Value {
    json!({
        "granularity": granularity,
        "timePeriod": {"start": start, "end": end},
    })
}

/// The bound `intervals_back` intervals back from the interval `present` falls
/// in, as the text its granularity takes it in: `YYYY-MM-DD` for a daily series,
/// `YYYY-MM` for a monthly one. A negative count names an interval AFTER the
/// present one.
fn bound_back(granularity: &str, present: i64, intervals_back: i64) -> String {
    let months = u32::try_from(intervals_back.abs()).unwrap_or_default();
    if granularity == "Daily" {
        day_text(present - intervals_back)
    } else if intervals_back >= 0 {
        month_text(months_before(present, months))
    } else {
        month_text(months_after(present, months))
    }
}

/// Drive one case's request, re-issuing it while the UTC day rolls over between
/// this suite reading the clock and the handler reading it again: a case at the
/// far edge is about the one interval the two reads have to agree on, so a
/// rollover in between is re-read rather than reported as a difference in
/// behaviour.
async fn answer(router: &MultiServiceRouter, case: &str, which: &Case) -> (u16, Value, i64) {
    for _ in 0..ATTEMPTS {
        let present = today();
        let start = bound_back(which.granularity, present, which.start_back);
        let end = bound_back(which.granularity, present, which.end_back);
        let (status, payload) = call(
            router,
            "ListEfficiencyMetrics",
            &request(which.granularity, &start, &end),
        )
        .await;
        if today() == present {
            return (status, payload, present);
        }
    }
    panic!("case {case:?}: the UTC day rolled over on every attempt at the period");
}

/// The window the service states for one granularity, in its own intervals.
fn window(granularity: &str) -> i64 {
    REPORTED
        .iter()
        .find(|reported| reported.granularity == granularity)
        .map(|reported| reported.window)
        .unwrap_or_else(|| panic!("case {granularity}: expected a reported granularity"))
}

/// The timestamps one group's series carries, in order.
fn stamps(payload: &Value, case: &str) -> Vec<String> {
    let groups = payload["efficiencyMetricsByGroup"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list of groups in {payload}"));
    assert!(
        !groups.is_empty(),
        "case {case:?}: expected the period to be reported, got {payload}"
    );
    groups[0]["metricsByTime"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a series in {payload}"))
        .iter()
        .map(|point| {
            point["timestamp"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a timestamp in {point}"))
                .to_string()
        })
        .collect()
}

/// A period reaching back to the earliest interval of the window is served, and
/// its series carries one data point per interval of the period — at most as
/// many as the window the service states, which the whole window reaches
/// exactly.
#[tokio::test]
async fn a_period_over_the_whole_window_carries_the_stated_number_of_points() {
    let router = enrolled_router().await;

    let cases = [
        Case {
            case: "the whole window ending at the present day",
            granularity: "Daily",
            start_back: 89,
            end_back: -1,
        },
        Case {
            case: "the earliest day of the window alone",
            granularity: "Daily",
            start_back: 89,
            end_back: 88,
        },
        Case {
            case: "a fortnight in the middle of the window",
            granularity: "Daily",
            start_back: 45,
            end_back: 32,
        },
        Case {
            case: "the present day alone",
            granularity: "Daily",
            start_back: 0,
            end_back: -1,
        },
        Case {
            case: "the whole window ending at the present month",
            granularity: "Monthly",
            start_back: 2,
            end_back: -1,
        },
        Case {
            case: "the earliest month of the window alone",
            granularity: "Monthly",
            start_back: 2,
            end_back: 1,
        },
        Case {
            case: "the present month alone",
            granularity: "Monthly",
            start_back: 0,
            end_back: -1,
        },
    ];

    for which in &cases {
        let case = format!("{}, {}", which.granularity, which.case);
        let (status, payload, present) = answer(&router, &case, which).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the period inside the window to be served, \
             got {status} with {payload}"
        );
        let reported = stamps(&payload, &case);
        // One data point per interval of the period, the exclusive end's own
        // interval excluded.
        let expected = which.start_back - which.end_back;
        assert_eq!(
            i64::try_from(reported.len()).unwrap_or_default(),
            expected,
            "case {case:?}: expected {expected} data points, got {reported:?}"
        );
        let limit = window(which.granularity);
        assert!(
            i64::try_from(reported.len()).unwrap_or_default() <= limit,
            "case {case:?}: expected no more than the stated {limit} data points, got {} in \
             {reported:?}",
            reported.len()
        );
        // The series starts at the interval the inclusive start names.
        let first = bound_back(which.granularity, present, which.start_back);
        assert!(
            reported.first().is_some_and(|stamp| *stamp == first),
            "case {case:?}: expected the series to start at {first}, got {reported:?}"
        );
    }
}

/// The interval one step before the earliest one of the window is already
/// outside it: a period starting there is refused with the window stated in the
/// granularity's own intervals, however short or long that period is.
#[tokio::test]
async fn a_period_starting_one_interval_before_the_window_is_refused() {
    let router = enrolled_router().await;

    let cases = [
        Case {
            case: "the day before the window alone",
            granularity: "Daily",
            start_back: 90,
            end_back: 89,
        },
        Case {
            case: "the whole window shifted one day back",
            granularity: "Daily",
            start_back: 90,
            end_back: -1,
        },
        Case {
            case: "a period a year back",
            granularity: "Daily",
            start_back: 365,
            end_back: 364,
        },
        Case {
            case: "the month before the window alone",
            granularity: "Monthly",
            start_back: 3,
            end_back: 2,
        },
        Case {
            case: "the whole window shifted one month back",
            granularity: "Monthly",
            start_back: 3,
            end_back: -1,
        },
        Case {
            case: "a period a year back",
            granularity: "Monthly",
            start_back: 12,
            end_back: 11,
        },
    ];

    for which in &cases {
        let case = format!("{}, {}", which.granularity, which.case);
        let (status, payload, _present) = answer(&router, &case, which).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the period outside the window to be refused, \
             got {status} with {payload}"
        );
        assert_stated_rule_refusal(&payload, &case, START_MEMBER);
        assert!(
            payload["efficiencyMetricsByGroup"].is_null(),
            "case {case:?}: expected a refusal rather than metrics, got {payload}"
        );
        let reported = REPORTED
            .iter()
            .find(|reported| reported.granularity == which.granularity)
            .unwrap_or_else(|| panic!("case {case:?}: expected a reported granularity"));
        let message = payload["message"].as_str().unwrap_or_default();
        assert_eq!(
            message,
            format!(
                "Invalid {MEMBER_IN_MESSAGE} specified. {} granularity supports up to {} {}.",
                reported.granularity, reported.window, reported.window_unit
            ),
            "case {case:?}: expected the window rule, got {message:?}"
        );
    }
}
