// SPDX-License-Identifier: CC0-1.0

//! The GRID of a `BatchGetFrameMetricData` series — how many time steps it holds, and
//! which of them carry a value — end to end over HTTP through the router this service
//! mounts in production.
//!
//! The two rules every case here asserts:
//!
//! * A series holds one time step per aggregation window from the one the requested period
//!   STARTS in through the one it ENDS in, both included — the series carries BOTH bounds of
//!   the period, so consecutive steps are one resolution apart and a period whose bounds sit
//!   on a window boundary holds its length over the resolution PLUS ONE step. The steps are
//!   the aggregation windows
//!   of the reported resolution aligned to UTC, each reported as the instant it begins, so a
//!   period whose bounds are not themselves window-aligned still reports on whole windows,
//!   and a period shorter than one step reports on the one window it sits in.
//! * A BATCH is answered entry by entry: one datum per requested frame metric, in the
//!   order the request asked about them, each echoing the metric it answers for and each
//!   carrying one value position per reported step.
//! * A step the group holds no metric data for keeps its position in
//!   `frameMetricData[].values` — the list is read index by index against `endTimes` — and
//!   carries NO value there. `AggregatedRelativeTotalTime` is the named frame's count
//!   "relative to the root frame", so a step whose profiles hold no frame of that name — a
//!   frame they never sampled, or no profile at all — has no value to report, while a step
//!   that holds the frame and recorded nothing for it in the states asked about scores
//!   zero.
//!
//! The emulator, the HTTP plumbing and the response reducers are the shared
//! [`crate::profiling_group_lifecycle`] and [`crate::frame_metric_data`] harnesses, not a
//! fork of them, and a profile is placed at a chosen instant through the one shared
//! [`crate::profile_times::place_receipts`].

use crate::frame_metric_data::{
    assert_value, datum, datum_count, end_times, frame_metric, frame_metric_data, iso, profile_of,
    series_steps, unprocessed_end_times, window_start,
};
use crate::interval_validation::create_group;
use crate::profile_times::place_receipts;
use crate::profiling_group_lifecycle::Harness;

/// 2020-06-01T00:00:00Z. A whole number of days past the epoch, so an aggregation window
/// aligned to UTC starts here for every one of the three resolutions, and long enough ago
/// that the aggregation every window owes has fallen due.
const DAY_START: i64 = 1_590_969_600;

/// One day in seconds.
const DAY: i64 = 24 * 60 * 60;

/// One hour in seconds.
const HOUR: i64 = 60 * 60;

/// Five minutes in seconds — the service's finest aggregation period, and so the finest
/// resolution a series is reported at.
const FIVE_MINUTES: i64 = 5 * 60;

/// How the period of a request is named: a request names it with 1 or 2 of `startTime`,
/// `endTime` and `period`, and the count of steps is about the period itself rather than
/// about which members named it.
#[derive(Debug, Clone, Copy)]
enum Naming {
    /// `startTime` and `endTime`.
    Bounds,
    /// `startTime` and `period`.
    StartAndLength,
    /// `endTime` and `period`.
    EndAndLength,
}

/// One row of the step-count table: the resolution asked for, where the period sits
/// relative to an aligned window of that resolution, how long it is, and how it is named.
struct GridCase {
    label: &'static str,
    /// `targetResolution` as sent, or `None` to send none — the series is then reported at
    /// the service's finest aggregation period.
    requested: Option<&'static str>,
    /// The reported resolution's length in seconds.
    step: i64,
    /// How far past an aligned window of that resolution the period starts. Always shorter
    /// than one step, so the window holding the start is the one beginning at
    /// [`DAY_START`].
    offset: i64,
    /// The period's length in seconds.
    length: i64,
    naming: Naming,
}

/// The step-count table. Rows differ along what the rule generalises over: the resolution
/// (each of the three the model's `AggregationPeriod` declares, and none asked for), how
/// far the period's bounds sit from an aligned window (on it, a little past it, nearly a
/// whole step past it), how long the period is (one step, several, the longest the
/// operation reports over, a length that is not a whole number of steps, and a length
/// shorter than one step), and which members named the period.
fn grid_cases() -> Vec<GridCase> {
    vec![
        GridCase {
            label: "five-minute steps over an aligned hour",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: HOUR,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "five-minute steps over an hour whose bounds are not window-aligned",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 100,
            length: HOUR,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "five-minute steps over an hour starting one second before a window",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: FIVE_MINUTES - 1,
            length: HOUR,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "five-minute steps over exactly one step, unaligned",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 120,
            length: FIVE_MINUTES,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "five-minute steps over the longest period, unaligned",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 61,
            length: DAY,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "hourly steps over an unaligned day",
            requested: Some("PT1H"),
            step: HOUR,
            offset: 1_234,
            length: DAY,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "daily steps over an unaligned day",
            requested: Some("P1D"),
            step: DAY,
            offset: 3_601,
            length: DAY,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "no resolution asked for steps by five minutes",
            requested: None,
            step: FIVE_MINUTES,
            offset: 7,
            length: 2 * HOUR,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "a period that is not a whole number of steps covers the whole ones",
            requested: Some("PT1H"),
            step: HOUR,
            offset: 0,
            length: 3 * HOUR + 10 * 60,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "a period shorter than one step reports on the window it sits in",
            requested: Some("PT1H"),
            step: HOUR,
            offset: 0,
            length: 10 * 60,
            naming: Naming::Bounds,
        },
        GridCase {
            label: "a period named by its start and its length",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 42,
            length: HOUR,
            naming: Naming::StartAndLength,
        },
        GridCase {
            label: "a period named by its end and its length",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 42,
            length: HOUR,
            naming: Naming::EndAndLength,
        },
    ]
}

/// The query one row sends: the period as the row names it, and the resolution it asks
/// for. A length is spelled as the ISO 8601 duration the modelled `period` carries.
fn query_of(case: &GridCase) -> String {
    let start = DAY_START + case.offset;
    let end = start + case.length;
    let mut query = match case.naming {
        Naming::Bounds => format!("?startTime={}&endTime={}", iso(start), iso(end)),
        Naming::StartAndLength => {
            format!("?startTime={}&period=PT{}S", iso(start), case.length)
        }
        Naming::EndAndLength => format!("?endTime={}&period=PT{}S", iso(end), case.length),
    };
    if let Some(requested) = case.requested {
        query.push_str(&format!("&targetResolution={requested}"));
    }
    query
}

/// A group holding one profile, received inside the window that starts at [`DAY_START`],
/// recording four `RUNNABLE` samples under frame `A` and one under `B`.
async fn group_with_a_profile(harness: &Harness, name: &str, received_at: i64) {
    create_group(harness, name).await;
    let body = serde_json::to_vec(&profile_of(
        serde_json::json!({ "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } }),
    ))
    .expect("a serializable document");
    let posted = harness
        .post_agent_profile(name, "application/json", None, body)
        .await;
    assert_eq!(
        posted.status,
        204,
        "posting a profile to {name} must succeed, got {} {}",
        posted.status,
        String::from_utf8_lossy(&posted.body)
    );
    place_receipts(harness, name, &[received_at]);
}

#[tokio::test]
async fn a_series_holds_every_window_the_period_covers() {
    let harness = Harness::new();

    for (index, case) in grid_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("series-grid-{index}");
        group_with_a_profile(&harness, &name, DAY_START + 30).await;

        let answer = frame_metric_data(
            &harness,
            &name,
            &query_of(&case),
            &[frame_metric("A", &["RUNNABLE"])],
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        // The windows the period reaches, from the one its start falls in — which is the
        // one beginning at `DAY_START`, every row's offset being shorter than its step —
        // through the one its end falls in, each reported as the instant it begins.
        let start = DAY_START + case.offset;
        let expected: Vec<i64> = series_steps(start, start + case.length, case.step);
        let reported = end_times(&answer);
        assert_eq!(
            reported.len(),
            expected.len(),
            "case {label:?}: expected {} steps for a {}s period at {}s steps, got {}: \
             {reported:?}",
            expected.len(),
            case.length,
            case.step,
            reported.len()
        );
        assert_eq!(
            reported, expected,
            "case {label:?}: expected the aligned windows {expected:?}, got {reported:?}"
        );

        // The values are read index by index against the end times, so there is exactly
        // one position per reported step.
        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            reported.len(),
            "case {label:?}: expected one position per reported step, got {} for {}: \
             {values:?}",
            values.len(),
            reported.len()
        );
    }
}

/// One row of the alignment table: which step of a multi-step series the group's one
/// profile sits in, the metric asked about it, and the value that step must carry.
struct AlignmentCase {
    label: &'static str,
    step_index: usize,
    frame_name: &'static str,
    thread_states: &'static [&'static str],
    /// The value the step holding the profile must carry, or `None` when that step holds
    /// no metric data for this metric either.
    expected: Option<f64>,
}

/// The alignment table. Rows differ along which step of the series holds the profile (the
/// first, one in the middle, the last of them) and along what metric data that step has: a
/// frame the profile does not hold leaves every step without data, while a thread state it
/// never recorded is still data for the frame it does hold — the share zero.
fn alignment_cases() -> Vec<AlignmentCase> {
    vec![
        AlignmentCase {
            label: "the profile sits in the first step",
            step_index: 0,
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.8),
        },
        AlignmentCase {
            label: "the profile sits in a middle step",
            step_index: 5,
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.8),
        },
        AlignmentCase {
            label: "the profile sits in the last step",
            step_index: 11,
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.8),
        },
        AlignmentCase {
            label: "a frame the profile does not hold leaves every step without data",
            step_index: 5,
            frame_name: "NotInTheProfile",
            thread_states: &["RUNNABLE"],
            expected: None,
        },
        AlignmentCase {
            label: "a thread state the profile never recorded scores its step zero",
            step_index: 5,
            frame_name: "A",
            thread_states: &["TERMINATED"],
            expected: Some(0.0),
        },
    ]
}

#[tokio::test]
async fn only_a_step_with_metric_data_carries_a_value() {
    let harness = Harness::new();
    // An hour at the finest resolution, starting part-way through a window: the twelve
    // five-minute windows that hour holds whole and the window its end falls in, the first
    // of them the window `DAY_START` begins.
    let start = DAY_START + 100;
    let steps = series_steps(start, start + HOUR, FIVE_MINUTES).len();

    for (index, case) in alignment_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("series-alignment-{index}");
        let received_at =
            DAY_START + i64::try_from(case.step_index).expect("a step index") * FIVE_MINUTES + 30;
        group_with_a_profile(&harness, &name, received_at).await;

        let requested = frame_metric(case.frame_name, case.thread_states);
        let answer = frame_metric_data(
            &harness,
            &name,
            &format!(
                "?startTime={}&endTime={}&targetResolution=PT5M",
                iso(start),
                iso(start + HOUR)
            ),
            std::slice::from_ref(&requested),
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        let reported = end_times(&answer);
        assert_eq!(
            reported.len(),
            steps,
            "case {label:?}: expected {steps} steps of the hour, got {}: {reported:?}",
            reported.len()
        );
        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            steps,
            "case {label:?}: expected one position per step, got {}: {values:?}",
            values.len()
        );
        // The profile's own step carries the metric's value; every other step holds no
        // profile at all, so it keeps its position and carries no value.
        assert_eq!(
            reported.get(case.step_index).copied(),
            Some(DAY_START + i64::try_from(case.step_index).expect("a step index") * FIVE_MINUTES),
            "case {label:?}: the profile's step must be the window holding its receipt, \
             got {reported:?}"
        );
        for step in 0..steps {
            let expected = if step == case.step_index {
                case.expected
            } else {
                None
            };
            assert_value(&values, step, expected, label);
        }
    }
}

/// One row of the covered-window table: how a failure names it, the resolution asked for and
/// its length in seconds, where the period starts relative to the aligned window [`DAY_START`]
/// opens, and how long the period is.
struct CoveredCase {
    label: &'static str,
    resolution: &'static str,
    step: i64,
    offset: i64,
    length: i64,
}

/// The covered-window rows. Each pairs a resolution with a period placed inside its windows,
/// so the table spans where the period's start sits in its window (on the boundary, just past
/// it, one second short of the next one), the period's length against the resolution (shorter
/// than one window, exactly one window, several, the longest the operation reports over), and
/// each of the three resolutions the model's `AggregationPeriod` declares.
fn covered_cases() -> Vec<CoveredCase> {
    vec![
        CoveredCase {
            label: "twenty minutes aligned to the five-minute windows",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: 20 * 60,
        },
        CoveredCase {
            label: "twenty minutes starting just past a five-minute boundary",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 90,
            length: 20 * 60,
        },
        CoveredCase {
            label: "twenty minutes starting one second short of a five-minute boundary",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: FIVE_MINUTES - 1,
            length: 20 * 60,
        },
        CoveredCase {
            label: "a period shorter than one five-minute window",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 10,
            length: 30,
        },
        CoveredCase {
            label: "a window-long period straddling two five-minute windows",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 120,
            length: FIVE_MINUTES,
        },
        CoveredCase {
            label: "the longest period, aligned to the five-minute windows",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: DAY,
        },
        CoveredCase {
            label: "the longest period, one second past the boundary",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 1,
            length: DAY,
        },
        CoveredCase {
            label: "two hours aligned to the hourly windows",
            resolution: "PT1H",
            step: HOUR,
            offset: 0,
            length: 2 * HOUR,
        },
        CoveredCase {
            label: "two hours starting just past an hourly boundary",
            resolution: "PT1H",
            step: HOUR,
            offset: 1_234,
            length: 2 * HOUR,
        },
        CoveredCase {
            label: "a day aligned to the daily window",
            resolution: "P1D",
            step: DAY,
            offset: 0,
            length: DAY,
        },
        CoveredCase {
            label: "a day starting just past the daily boundary",
            resolution: "P1D",
            step: DAY,
            offset: HOUR + 1,
            length: DAY,
        },
    ]
}

/// A series reports exactly the aligned windows of its resolution the requested period
/// reaches: the first is the window the period's start sits in, the last is the window its
/// END falls in — the last boundary at or before it — each is one window past the one
/// before it, and the window after the last opens no step, whether or not the period's
/// bounds are themselves aligned to the resolution.
#[tokio::test]
async fn a_series_reports_every_aligned_window_the_period_reaches() {
    let harness = Harness::new();

    for (index, case) in covered_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("covered-windows-{index}");
        create_group(&harness, &name).await;

        let start = DAY_START + case.offset;
        let end = start + case.length;
        let answer = frame_metric_data(
            &harness,
            &name,
            &format!(
                "?startTime={}&endTime={}&targetResolution={}",
                iso(start),
                iso(end),
                case.resolution
            ),
            &[frame_metric("A", &["RUNNABLE"])],
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        let expected = series_steps(start, end, case.step);
        let reported = end_times(&answer);
        assert_eq!(
            reported, expected,
            "case {label:?}: expected the windows {expected:?}, got {reported:?}"
        );
        let gaps: Vec<i64> = reported.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            gaps.iter().all(|gap| *gap == case.step),
            "case {label:?}: every step must be {} seconds past the one before it, got \
             {gaps:?}",
            case.step
        );
        assert_eq!(
            reported.first().copied(),
            Some(start.div_euclid(case.step) * case.step),
            "case {label:?}: the first step must be the window the start sits in, got \
             {reported:?}"
        );
        let last = reported
            .last()
            .copied()
            .unwrap_or_else(|| panic!("case {label:?}: a series reports at least one step"));
        assert!(
            last <= end,
            "case {label:?}: every step must BEGIN at or before the period's end {end}, got \
             {reported:?}"
        );
        assert!(
            last + case.step > end,
            "case {label:?}: the window after the last step opens past the period's end, \
             got {reported:?} for a period ending at {end}"
        );
        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            reported.len(),
            "case {label:?}: expected one value position per step, got {} for {}: {values:?}",
            values.len(),
            reported.len()
        );
    }
}

/// RULE, written out as literal instants rather than through the predictor above: a period of
/// twenty minutes whose bounds are aligned to the five-minute resolution reports FIVE steps,
/// each 300 seconds past the one before it — the window its start opens, the three after it
/// and the one its end opens — so both bounds of the period are on the series and the newest
/// five-minute bucket the caller asked about is reported rather than dropped.
#[tokio::test]
async fn an_aligned_twenty_minute_period_reports_five_five_minute_steps() {
    const WORK_GROUP: &str = "covered-windows-literal";
    let harness = Harness::new();
    create_group(&harness, WORK_GROUP).await;

    let start = DAY_START;
    let end = DAY_START + 20 * 60;
    let answer = frame_metric_data(
        &harness,
        WORK_GROUP,
        &format!(
            "?startTime={}&endTime={}&targetResolution=PT5M",
            iso(start),
            iso(end)
        ),
        &[frame_metric("A", &["RUNNABLE"])],
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "expected 200, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    let reported = end_times(&answer);
    assert_eq!(
        reported,
        vec![
            DAY_START,
            DAY_START + 300,
            DAY_START + 600,
            DAY_START + 900,
            DAY_START + 1_200,
        ],
        "expected the five five-minute steps of the twenty-minute period, its own end \
         included, got {reported:?}"
    );
    let gaps: Vec<i64> = reported.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(
        gaps,
        vec![300, 300, 300, 300],
        "expected five steps 300 seconds apart, got the gaps {gaps:?} over {reported:?}"
    );
    assert_eq!(
        reported.last().copied(),
        Some(end),
        "the last step must be the step stamped at the period's end, got {reported:?}"
    );
    let (_, values) = datum(&answer, 0);
    assert_eq!(
        values.len(),
        reported.len(),
        "expected one value position per step, got {} for {}: {values:?}",
        values.len(),
        reported.len()
    );
}

/// The group the batch cases below read, and when its one profile was received: inside the
/// window that begins at [`DAY_START`] at every resolution those cases report at, so the
/// step that window opens is the one carrying each datum's value.
const BATCH_GROUP: &str = "series-batch";
const BATCH_PROFILE_AT: i64 = DAY_START + 130;

/// The root frame's own count, per thread state, in the call graph that profile records —
/// the denominator every value of a batch is relative to.
const BATCH_ROOT_RUNNABLE: f64 = 100.0;
const BATCH_ROOT_WALL_TIME: f64 = 200.0;

/// The call graph the batch group's one profile records, in the shape an agent profile
/// records one: a frame states its own counts in `counts` keyed by thread state and the
/// frames it calls under `children`, so the root frame's `counts` is the time the whole
/// profile recorded.
///
/// `shop.Checkout.handle` calls `shop.Checkout.priceCart`, and `shop.Inventory.reserve`
/// records a count in one thread state only — so a batch can ask about a frame the profile
/// holds, a frame it holds but recorded nothing for in the states asked about, and a frame
/// it does not hold at all.
fn batch_callgraph() -> serde_json::Value {
    serde_json::json!({
        "counts": { "RUNNABLE": BATCH_ROOT_RUNNABLE, "WALL_TIME": BATCH_ROOT_WALL_TIME },
        "children": {
            "shop.Checkout.handle": {
                "counts": { "RUNNABLE": 80, "WALL_TIME": 50 },
                "children": {
                    "shop.Checkout.priceCart": { "counts": { "RUNNABLE": 10, "WALL_TIME": 30 } }
                }
            },
            "shop.Inventory.reserve": { "counts": { "RUNNABLE": 5 } }
        }
    })
}

/// One requested frame metric of a batch: the frame it names, the thread states it asks
/// about, and the value the step holding the group's one profile must carry for it —
/// `None` where that step holds no metric data for the metric at all.
struct BatchMetric {
    frame_name: &'static str,
    thread_states: &'static [&'static str],
    expected: Option<f64>,
}

/// One row of the batch table: the metrics a request asks about, in the order it asks.
struct BatchCase {
    label: &'static str,
    metrics: Vec<BatchMetric>,
}

/// The batch table. Rows differ along what the rule generalises over: how many metrics one
/// request asks about, whether they name distinct frames or one frame in several
/// thread-state sets, whether the same metric is asked about twice, the ORDER the states
/// are named in, and whether a named frame is one the profile holds, one it holds but
/// recorded nothing for in the states asked about, or one it does not hold at all.
///
/// Every expected value is the named frame's own recorded count over the ROOT frame's
/// count, both over the states the metric asks about, written out from
/// [`batch_callgraph`]'s numbers.
fn batch_cases() -> Vec<BatchCase> {
    vec![
        BatchCase {
            label: "a batch of one",
            metrics: vec![BatchMetric {
                frame_name: "shop.Checkout.handle",
                thread_states: &["RUNNABLE"],
                expected: Some(80.0 / BATCH_ROOT_RUNNABLE),
            }],
        },
        BatchCase {
            label: "a mixed batch of three over two thread states",
            metrics: vec![
                BatchMetric {
                    frame_name: "shop.Checkout.handle",
                    thread_states: &["RUNNABLE"],
                    expected: Some(80.0 / BATCH_ROOT_RUNNABLE),
                },
                BatchMetric {
                    frame_name: "shop.Inventory.reserve",
                    thread_states: &["RUNNABLE"],
                    expected: Some(5.0 / BATCH_ROOT_RUNNABLE),
                },
                BatchMetric {
                    frame_name: "shop.Checkout.priceCart",
                    thread_states: &["WALL_TIME"],
                    expected: Some(30.0 / BATCH_ROOT_WALL_TIME),
                },
            ],
        },
        BatchCase {
            label: "one frame asked about in four thread-state sets",
            metrics: vec![
                BatchMetric {
                    frame_name: "shop.Checkout.handle",
                    thread_states: &["RUNNABLE"],
                    expected: Some(80.0 / BATCH_ROOT_RUNNABLE),
                },
                BatchMetric {
                    frame_name: "shop.Checkout.handle",
                    thread_states: &["WALL_TIME"],
                    expected: Some(50.0 / BATCH_ROOT_WALL_TIME),
                },
                BatchMetric {
                    frame_name: "shop.Checkout.handle",
                    thread_states: &["RUNNABLE", "WALL_TIME"],
                    expected: Some(
                        (80.0 + 50.0) / (BATCH_ROOT_RUNNABLE + BATCH_ROOT_WALL_TIME),
                    ),
                },
                // The same two states named the other way round: the states a metric asks
                // about are the ones its counts are taken over, not an order.
                BatchMetric {
                    frame_name: "shop.Checkout.handle",
                    thread_states: &["WALL_TIME", "RUNNABLE"],
                    expected: Some(
                        (80.0 + 50.0) / (BATCH_ROOT_RUNNABLE + BATCH_ROOT_WALL_TIME),
                    ),
                },
            ],
        },
        BatchCase {
            label: "the same metric asked about twice keeps both positions",
            metrics: vec![
                BatchMetric {
                    frame_name: "shop.Checkout.priceCart",
                    thread_states: &["RUNNABLE"],
                    expected: Some(10.0 / BATCH_ROOT_RUNNABLE),
                },
                BatchMetric {
                    frame_name: "shop.Checkout.priceCart",
                    thread_states: &["RUNNABLE"],
                    expected: Some(10.0 / BATCH_ROOT_RUNNABLE),
                },
            ],
        },
        BatchCase {
            label: "a frame held with no count in the state asked about, beside one not held",
            metrics: vec![
                // The profile holds this frame, so the step has metric data for it; it
                // recorded nothing in this state, which is the share zero.
                BatchMetric {
                    frame_name: "shop.Inventory.reserve",
                    thread_states: &["WALL_TIME"],
                    expected: Some(0.0),
                },
                // No frame of this name anywhere in the profile: no metric data at all, so
                // the position is kept and carries no value.
                BatchMetric {
                    frame_name: "shop.Absent.frame",
                    thread_states: &["RUNNABLE"],
                    expected: None,
                },
                // A state no frame of the profile recorded, the root frame included.
                BatchMetric {
                    frame_name: "shop.Checkout.handle",
                    thread_states: &["BLOCKED"],
                    expected: Some(0.0),
                },
            ],
        },
    ]
}

/// One row of the batch period table: the period a request names, the resolution it asks
/// the series at, and how many steps the series must hold — written out as a literal
/// beside the predictor the other assertions use.
struct BatchPeriodCase {
    label: &'static str,
    resolution: &'static str,
    /// That resolution's length in seconds.
    step: i64,
    start: i64,
    end: i64,
    steps: usize,
}

/// The batch period table. Rows differ along the resolution, how long the period is in
/// steps, whether its bounds are themselves aligned to the resolution, and whether its
/// length is a whole number of steps.
///
/// Each row's step count is the windows from the one its start sits in through the one its
/// END falls in — so an aligned twenty-minute period at the five-minute resolution holds
/// FIVE steps, the four whole five-minute stretches its length holds and the step stamped at
/// its end, a period whose bounds sit mid-window holds the twelve whole windows of an hour
/// and the window its end falls in, and a period sitting inside one window holds that one.
fn batch_period_cases() -> Vec<BatchPeriodCase> {
    vec![
        BatchPeriodCase {
            label: "an aligned twenty-minute period at five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            start: DAY_START,
            end: DAY_START + 20 * 60,
            steps: 5,
        },
        BatchPeriodCase {
            label: "an aligned hour of five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            start: DAY_START,
            end: DAY_START + HOUR,
            steps: 13,
        },
        BatchPeriodCase {
            label: "an hour of five-minute steps whose bounds sit mid-window",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            start: DAY_START + 100,
            end: DAY_START + 100 + HOUR,
            steps: 13,
        },
        BatchPeriodCase {
            label: "a period sitting inside one five-minute window",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            start: DAY_START + 30,
            end: DAY_START + 90,
            steps: 1,
        },
        BatchPeriodCase {
            label: "two aligned hours at hourly steps",
            resolution: "PT1H",
            step: HOUR,
            start: DAY_START,
            end: DAY_START + 2 * HOUR,
            steps: 3,
        },
    ]
}

/// Every entry of a batch is answered, in request order and index-aligned with a series
/// that holds one step per aggregation window from the one the requested period starts in
/// through the one it ends in, both included — so a period whose bounds are window-aligned
/// reports its length over the resolution plus one step.
#[tokio::test]
async fn every_entry_of_a_batch_is_answered_against_the_series_steps() {
    let harness = Harness::new();
    create_group(&harness, BATCH_GROUP).await;
    let body =
        serde_json::to_vec(&profile_of(batch_callgraph())).expect("a serializable document");
    let posted = harness
        .post_agent_profile(BATCH_GROUP, "application/json", None, body)
        .await;
    assert_eq!(
        posted.status,
        204,
        "posting the profile must succeed, got {} {}",
        posted.status,
        String::from_utf8_lossy(&posted.body)
    );
    place_receipts(&harness, BATCH_GROUP, &[BATCH_PROFILE_AT]);

    for period in batch_period_cases() {
        for batch in batch_cases() {
            let label = format!("{} over {}", batch.label, period.label);
            let requested: Vec<serde_json::Value> = batch
                .metrics
                .iter()
                .map(|metric| frame_metric(metric.frame_name, metric.thread_states))
                .collect();
            let answer = frame_metric_data(
                &harness,
                BATCH_GROUP,
                &format!(
                    "?startTime={}&endTime={}&targetResolution={}",
                    iso(period.start),
                    iso(period.end),
                    period.resolution
                ),
                &requested,
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {label:?}: expected 200, got {} {}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );

            // The series: one step per window the period reaches, each reported as the
            // instant it begins.
            let reported = end_times(&answer);
            let expected_steps = series_steps(period.start, period.end, period.step);
            assert_eq!(
                reported, expected_steps,
                "case {label:?}: expected the windows {expected_steps:?}, got {reported:?}"
            );
            assert_eq!(
                reported.len(),
                period.steps,
                "case {label:?}: expected {} steps, got {}: {reported:?}",
                period.steps,
                reported.len()
            );
            // The last step is the window the period's END falls in: the series carries
            // both bounds of the period, so the window it ends part-way through is its last
            // step rather than no step at all.
            assert_eq!(
                reported.last().copied(),
                Some(
                    (period.start.div_euclid(period.step) * period.step)
                        + (i64::try_from(period.steps).expect("a small step count") - 1)
                            * period.step
                ),
                "case {label:?}: the last step must be the window the period's end falls \
                 in, got {reported:?}"
            );
            assert!(
                unprocessed_end_times(&answer).is_empty(),
                "case {label:?}: every window of the period has been aggregated, so no step \
                 is an unprocessed instance, got {:?}",
                unprocessed_end_times(&answer)
            );

            // The batch: one datum per requested metric, in request order, each echoing the
            // metric it answers for and index-aligned with the steps above.
            assert_eq!(
                datum_count(&answer),
                requested.len(),
                "case {label:?}: expected one datum per requested metric, got {}",
                datum_count(&answer)
            );
            let holding_window =
                BATCH_PROFILE_AT.div_euclid(period.step) * period.step;
            let holding = reported
                .iter()
                .position(|at| *at == holding_window)
                .unwrap_or_else(|| {
                    panic!(
                        "case {label:?}: the window {holding_window} holding the profile must \
                         be a step, got {reported:?}"
                    )
                });
            for (index, metric) in batch.metrics.iter().enumerate() {
                let (answered_for, values) = datum(&answer, index);
                assert_eq!(
                    answered_for, requested[index],
                    "case {label:?}: datum {index} must answer for the metric asked about at \
                     that position, expected {:?}, got {answered_for:?}",
                    requested[index]
                );
                assert_eq!(
                    values.len(),
                    reported.len(),
                    "case {label:?}: datum {index} must carry one position per step, got {} \
                     for {}: {values:?}",
                    values.len(),
                    reported.len()
                );
                assert_value(
                    &values,
                    holding,
                    metric.expected,
                    &format!("{label}: datum {index} at the step holding the profile"),
                );
                assert!(
                    values
                        .iter()
                        .enumerate()
                        .all(|(position, value)| position == holding || value.is_none()),
                    "case {label:?}: no step other than {holding} holds a profile, so no \
                     other position of datum {index} carries a value, got {values:?}"
                );
            }
        }
    }
}

/// One row of the cardinality table: the resolution asked for, its length in seconds, where
/// the period starts relative to the aligned window [`DAY_START`] opens, and how long the
/// period is.
struct CardinalityCase {
    label: &'static str,
    resolution: &'static str,
    step: i64,
    offset: i64,
    length: i64,
}

/// The cardinality rows: each resolution the model's `AggregationPeriod` declares, against
/// periods of one step, several, the longest the operation reports over, a length that is
/// not a whole number of steps and one shorter than a step — with an aligned start, and one
/// that is not aligned.
fn cardinality_cases() -> Vec<CardinalityCase> {
    vec![
        CardinalityCase {
            label: "one day of five-minute steps, the figure the endTimes doc states",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: DAY,
        },
        CardinalityCase {
            label: "an aligned hour of five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: HOUR,
        },
        CardinalityCase {
            label: "an aligned twenty minutes of five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: 20 * 60,
        },
        CardinalityCase {
            label: "exactly one five-minute step",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: FIVE_MINUTES,
        },
        CardinalityCase {
            label: "one day of hourly steps",
            resolution: "PT1H",
            step: HOUR,
            offset: 0,
            length: DAY,
        },
        CardinalityCase {
            label: "two aligned hours of hourly steps",
            resolution: "PT1H",
            step: HOUR,
            offset: 0,
            length: 2 * HOUR,
        },
        CardinalityCase {
            label: "one daily step",
            resolution: "P1D",
            step: DAY,
            offset: 0,
            length: DAY,
        },
        CardinalityCase {
            label: "an hour of five-minute steps starting mid-window",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 100,
            length: HOUR,
        },
        CardinalityCase {
            label: "a period that is not a whole number of five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: 17 * 60,
        },
        CardinalityCase {
            label: "a period shorter than one five-minute step",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: 42,
        },
    ]
}

/// RULE: the series carries BOTH bounds of the requested period, holding one step per
/// aggregation window of the reported resolution from the one the period starts in through
/// the one it ends in — so a period whose bounds are aligned to that resolution holds its
/// length over the resolution PLUS ONE step (the five-minute windows a day is made of, and
/// the boundary stamped at the day's end), and NO step of any series begins after the
/// instant the period ends, aligned bounds or not. The values are read index by index
/// against the steps, so they carry exactly as many positions.
#[tokio::test]
async fn the_series_holds_the_period_over_the_resolution_and_one_more_step() {
    let harness = Harness::new();

    for (index, case) in cardinality_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("series-cardinality-{index}");
        create_group(&harness, &name).await;

        let start = DAY_START + case.offset;
        let end = start + case.length;
        let answer = frame_metric_data(
            &harness,
            &name,
            &format!(
                "?startTime={}&endTime={}&targetResolution={}",
                iso(start),
                iso(end),
                case.resolution
            ),
            &[frame_metric("A", &["RUNNABLE"])],
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        let reported = end_times(&answer);
        let first = start.div_euclid(case.step) * case.step;
        // Every boundary of the resolution from the window the period starts in up to and
        // including the window its end falls in.
        let covered = (end - first).div_euclid(case.step) + 1;
        let expected = usize::try_from(covered).expect("a small step count");
        assert_eq!(
            reported.len(),
            expected,
            "case {label:?}: expected {expected} steps for a {}s period at {}s steps, got \
             {}: {reported:?}",
            case.length,
            case.step,
            reported.len()
        );
        if case.offset == 0 && case.length % case.step == 0 {
            // An aligned period of whole steps: its length over the resolution, plus the
            // step stamped at its end.
            let documented = usize::try_from(case.length / case.step + 1).expect("a small count");
            assert_eq!(
                reported.len(),
                documented,
                "case {label:?}: an aligned period holds its length over the resolution plus \
                 the step at its end, expected {documented}, got {}: {reported:?}",
                reported.len()
            );
        }
        assert!(
            reported.iter().all(|at| *at <= end),
            "case {label:?}: no step may begin after the period's end {end}, got {reported:?}"
        );
        assert_eq!(
            reported.first().copied(),
            Some(first),
            "case {label:?}: the first step must be the window the start sits in, got \
             {reported:?}"
        );
        let gaps: Vec<i64> = reported.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            gaps.iter().all(|gap| *gap == case.step),
            "case {label:?}: every step must be {} seconds past the one before it, got \
             {gaps:?}",
            case.step
        );

        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            reported.len(),
            "case {label:?}: the values are read index by index against the steps, so there \
             must be one position per step, got {} for {}: {values:?}",
            values.len(),
            reported.len()
        );
    }
}

/// One row of the upper-bound table: the resolution asked for, where the period starts
/// relative to an aligned window of that resolution, and how many whole windows of it the
/// period's length holds.
struct BoundaryCase {
    label: &'static str,
    /// `targetResolution` as sent, or `None` to send none — the series is then reported at
    /// the service's finest aggregation period.
    requested: Option<&'static str>,
    /// The reported resolution's length in seconds.
    step: i64,
    /// How far past the aligned window beginning at [`DAY_START`] the period starts.
    /// Always shorter than one step, so the window holding the start is that one.
    offset: i64,
    /// How many whole windows of the resolution the period's length holds: the series holds
    /// one step per window boundary from the first through the period's end, so it reports
    /// that many steps PLUS the one the period's end opens.
    windows: i64,
}

/// The upper-bound table. Rows differ along what the rule generalises over: the resolution
/// (each of the three the model's `AggregationPeriod` declares, and none asked for),
/// whether the period's bounds are themselves aligned to that resolution — so the last step
/// is stamped at the period's own end, or inside the window the period ends part-way
/// through — and how many windows the period's length holds, from one up to the longest
/// period the operation reports over.
fn boundary_cases() -> Vec<BoundaryCase> {
    vec![
        BoundaryCase {
            label: "five-minute steps over an aligned hour",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            windows: 12,
        },
        BoundaryCase {
            label: "five-minute steps over an hour whose bounds are not window-aligned",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 137,
            windows: 12,
        },
        BoundaryCase {
            label: "five-minute steps over a half hour starting just short of a window",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: FIVE_MINUTES - 1,
            windows: 6,
        },
        BoundaryCase {
            label: "hourly steps over the longest period, aligned",
            requested: Some("PT1H"),
            step: HOUR,
            offset: 0,
            windows: 24,
        },
        BoundaryCase {
            label: "hourly steps over twenty-three unaligned hours",
            requested: Some("PT1H"),
            step: HOUR,
            offset: HOUR - 1,
            windows: 23,
        },
        BoundaryCase {
            label: "daily steps over an aligned day",
            requested: Some("P1D"),
            step: DAY,
            offset: 0,
            windows: 1,
        },
        BoundaryCase {
            label: "daily steps over an unaligned day",
            requested: Some("P1D"),
            step: DAY,
            offset: HOUR,
            windows: 1,
        },
        BoundaryCase {
            label: "no resolution asked for steps by five minutes",
            requested: None,
            step: FIVE_MINUTES,
            offset: 7,
            windows: 3,
        },
    ]
}

/// The frame the profile stored inside the series' LAST step records.
const INSIDE_FRAME: &str = "Inside";

/// The frame the profile stored at the first instant PAST the series' last step records.
const PAST_FRAME: &str = "Past";

/// The frame both profiles record beside the one they are named for, so the root frame of
/// each document records more than the named frame alone.
const OTHER_FRAME: &str = "Other";

/// The share `AggregatedRelativeTotalTime` reports for a frame credited four of the five
/// `RUNNABLE` samples a document records: the named frame's count over the root frame's.
const INSIDE_SHARE: f64 = 0.8;

/// A document recording four `RUNNABLE` samples under `frame` and one under
/// [`OTHER_FRAME`], so a metric asking about `frame` scores [`INSIDE_SHARE`] and one asking
/// about any other name has no metric data at all.
fn profile_recording(frame: &str) -> Vec<u8> {
    let mut callgraph = serde_json::Map::new();
    callgraph.insert(frame.to_string(), serde_json::json!({ "RUNNABLE": 4 }));
    callgraph.insert(OTHER_FRAME.to_string(), serde_json::json!({ "RUNNABLE": 1 }));
    serde_json::to_vec(&profile_of(serde_json::Value::Object(callgraph)))
        .expect("a serializable document")
}

/// A group holding two profiles: one received at `inside_at`, inside the series' last step,
/// recording [`INSIDE_FRAME`], and one received at `boundary` — the first
/// instant the series does not report on — recording [`PAST_FRAME`].
async fn group_across_the_boundary(
    harness: &Harness,
    name: &str,
    inside_at: i64,
    boundary: i64,
) {
    create_group(harness, name).await;
    for frame in [INSIDE_FRAME, PAST_FRAME] {
        let posted = harness
            .post_agent_profile(name, "application/json", None, profile_recording(frame))
            .await;
        assert_eq!(
            posted.status,
            204,
            "posting the {frame} profile to {name} must succeed, got {} {}",
            posted.status,
            String::from_utf8_lossy(&posted.body)
        );
    }
    place_receipts(harness, name, &[inside_at, boundary]);
}

/// RULE: the series carries both bounds of the requested period and stops there — its last
/// step is the aggregation window the period's END falls in, and the window beginning where
/// THAT one ends opens no step, however a request names the period and whatever its
/// resolution. So no instant past the period's end is reported, as a step or as an
/// unprocessed instance, and the data a group holds there is reported in no value position;
/// every requested metric's `values` carry exactly one position per reported step, because
/// the two lists are read index by index.
#[tokio::test]
async fn the_window_past_the_series_last_step_opens_no_step() {
    let harness = Harness::new();

    for (index, case) in boundary_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("series-boundary-{index}");
        let start = DAY_START + case.offset;
        let end = start + case.windows * case.step;
        // The steps of the series, predicted by the one shared reading of the rule, and the
        // window that begins where the last of them ends: the first instant the series must
        // not report.
        let covered = series_steps(start, end, case.step);
        let boundary = covered.last().copied().expect("a reported step") + case.step;
        // Inside the last step of the series: the step whose value proves the series still
        // reports the window the period's end falls in.
        let inside_at = start.max(boundary - case.step) + 30;
        group_across_the_boundary(&harness, &name, inside_at, boundary).await;

        let mut query = format!("?startTime={}&endTime={}", iso(start), iso(end));
        if let Some(requested) = case.requested {
            query.push_str(&format!("&targetResolution={requested}"));
        }
        let metrics = [
            frame_metric(INSIDE_FRAME, &["RUNNABLE"]),
            frame_metric(PAST_FRAME, &["RUNNABLE"]),
        ];
        let answer = frame_metric_data(&harness, &name, &query, &metrics).await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        let reported = end_times(&answer);
        assert_eq!(
            reported, covered,
            "case {label:?}: expected the steps {covered:?}, got {reported:?}"
        );
        let steps = usize::try_from(case.windows + 1).expect("a small step count");
        assert_eq!(
            reported.len(),
            steps,
            "case {label:?}: a period of {} whole windows of {} seconds holds {steps} steps, \
             its own end included, got {}: {reported:?}",
            case.windows,
            case.step,
            reported.len()
        );
        assert!(
            reported.iter().all(|at| *at <= end),
            "case {label:?}: no step may begin after the period's end {end}, got {reported:?}"
        );
        assert!(
            !reported.contains(&boundary),
            "case {label:?}: the window beginning at {boundary} opens past the period's end, \
             so it opens no step, got {reported:?}"
        );

        let unprocessed = unprocessed_end_times(&answer);
        let past: Vec<i64> = unprocessed
            .values()
            .flatten()
            .copied()
            .filter(|at| *at >= boundary)
            .collect();
        assert!(
            past.is_empty(),
            "case {label:?}: no instance at or past {boundary} may be reported, got {past:?} \
             in {unprocessed:?}"
        );

        assert_eq!(
            datum_count(&answer),
            metrics.len(),
            "case {label:?}: expected one datum per requested metric, got {}",
            datum_count(&answer)
        );
        for (position, metric) in metrics.iter().enumerate() {
            let (echoed, values) = datum(&answer, position);
            assert_eq!(
                &echoed, metric,
                "case {label:?}: datum {position} must answer for the metric asked about, \
                 got {echoed:?}"
            );
            assert_eq!(
                values.len(),
                reported.len(),
                "case {label:?}: metric {position} is read index by index against the steps, \
                 so it carries one position per step, got {} for {}: {values:?}",
                values.len(),
                reported.len()
            );
            for step in 0..values.len() {
                // The profile stored inside the series' last step scores that step; the
                // profile stored at the boundary past it belongs to no step of the series,
                // so the metric asking about ITS frame has no data anywhere.
                let expected = (position == 0 && step + 1 == reported.len()).then_some(INSIDE_SHARE);
                assert_value(
                    &values,
                    step,
                    expected,
                    &format!("{label} / metric {position} / step {step}"),
                );
            }
        }
    }
}

/// One row of the inclusive-bounds table: the resolution asked for, where the period sits
/// relative to an aligned window of that resolution, how long it is, and how the request
/// names it.
struct InclusiveBoundsCase {
    label: &'static str,
    /// `targetResolution` as sent, or `None` to send none — the series is then reported at
    /// the service's finest aggregation period.
    requested: Option<&'static str>,
    /// The reported resolution's length in seconds.
    step: i64,
    /// How far past the aligned window beginning at [`DAY_START`] the period starts.
    offset: i64,
    /// The period's length in seconds.
    length: i64,
    naming: Naming,
}

/// The inclusive-bounds table. Rows differ along what the rule generalises over: each
/// resolution the model's `AggregationPeriod` declares and the request that names none, how
/// long the period is (one step, the four five-minute steps twenty minutes holds, several,
/// the longest the operation reports over, a length that is not a whole number of steps, and
/// a length shorter than one step), where its bounds sit relative to an aligned window (on
/// it, just past it, one second short of the next one), and which two members named it.
fn inclusive_bounds_cases() -> Vec<InclusiveBoundsCase> {
    vec![
        InclusiveBoundsCase {
            label: "twenty aligned minutes at five-minute steps",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: 20 * 60,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "one aligned five-minute step",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: FIVE_MINUTES,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "an aligned hour of five-minute steps",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: HOUR,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "twenty minutes starting just past a five-minute boundary",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 90,
            length: 20 * 60,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "twenty minutes starting one second short of a five-minute boundary",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: FIVE_MINUTES - 1,
            length: 20 * 60,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "a period shorter than one five-minute step",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 30,
            length: 45,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "a period that is not a whole number of five-minute steps",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: 17 * 60,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "the longest period at five-minute steps",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: DAY,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "the longest period at hourly steps, unaligned",
            requested: Some("PT1H"),
            step: HOUR,
            offset: 1_234,
            length: DAY,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "two aligned hours at hourly steps",
            requested: Some("PT1H"),
            step: HOUR,
            offset: 0,
            length: 2 * HOUR,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "an aligned day at daily steps",
            requested: Some("P1D"),
            step: DAY,
            offset: 0,
            length: DAY,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "no resolution asked for steps by five minutes",
            requested: None,
            step: FIVE_MINUTES,
            offset: 7,
            length: 2 * HOUR,
            naming: Naming::Bounds,
        },
        InclusiveBoundsCase {
            label: "twenty minutes named by its start and its length",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: 20 * 60,
            naming: Naming::StartAndLength,
        },
        InclusiveBoundsCase {
            label: "twenty minutes named by its end and its length",
            requested: Some("PT5M"),
            step: FIVE_MINUTES,
            offset: 0,
            length: 20 * 60,
            naming: Naming::EndAndLength,
        },
    ]
}

/// The query one inclusive-bounds row sends: the period as the row names it, and the
/// resolution it asks for. A length is spelled as the ISO 8601 duration the modelled
/// `period` carries.
fn inclusive_bounds_query(case: &InclusiveBoundsCase, start: i64, end: i64) -> String {
    let mut query = match case.naming {
        Naming::Bounds => format!("?startTime={}&endTime={}", iso(start), iso(end)),
        Naming::StartAndLength => format!("?startTime={}&period=PT{}S", iso(start), case.length),
        Naming::EndAndLength => format!("?endTime={}&period=PT{}S", iso(end), case.length),
    };
    if let Some(requested) = case.requested {
        query.push_str(&format!("&targetResolution={requested}"));
    }
    query
}

/// RULE, asserted as a COUNT over the class rather than through the predictor: a series
/// holds one step per resolution boundary from the window the period starts in through the
/// period's END, both bounds of the period on the axis — so its length is the period over
/// the resolution PLUS ONE for a window-aligned period, its last instant is the window the
/// period's end falls in, and every requested metric carries exactly that many value
/// positions.
///
/// A series one step short would make the newest resolution bucket invisible: a caller
/// deriving the covered range from the final instant would read the data as ending one
/// resolution period before the end it asked for, and one sizing a buffer from the period
/// over the resolution would find every values list one position short.
#[tokio::test]
async fn a_series_runs_from_the_period_start_through_the_period_end_inclusive() {
    let harness = Harness::new();
    let metrics = [
        frame_metric("Held", &["RUNNABLE"]),
        frame_metric("NotHeld", &["RUNNABLE"]),
    ];

    for (index, case) in inclusive_bounds_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("series-inclusive-{index}");
        create_group(&harness, &name).await;

        let start = DAY_START + case.offset;
        let end = start + case.length;
        let answer = frame_metric_data(
            &harness,
            &name,
            &inclusive_bounds_query(&case, start, end),
            &metrics,
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        let reported = end_times(&answer);
        // The count the rule fixes: one step per resolution boundary from the window the
        // period starts in through the period's end.
        let first = window_start(start, case.step);
        let expected_count =
            usize::try_from((end - first).div_euclid(case.step) + 1).expect("a small step count");
        assert_eq!(
            reported.len(),
            expected_count,
            "case {label:?}: expected {expected_count} steps for a {}s period at {}s steps, \
             got {}: {reported:?}",
            case.length,
            case.step,
            reported.len()
        );
        assert_eq!(
            reported.first().copied(),
            Some(first),
            "case {label:?}: the first step must be the window the period starts in, got \
             {reported:?}"
        );
        let last = reported
            .last()
            .copied()
            .unwrap_or_else(|| panic!("case {label:?}: a series reports at least one step"));
        assert_eq!(
            last,
            window_start(end, case.step),
            "case {label:?}: the last step must be the window the period's end falls in, got \
             {reported:?}"
        );
        assert!(
            last <= end && last + case.step > end,
            "case {label:?}: the last step must sit at or before the period's end {end} with \
             the next boundary past it, got {last}"
        );
        let gaps: Vec<i64> = reported.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            gaps.iter().all(|gap| *gap == case.step),
            "case {label:?}: every step must be {} seconds past the one before it, got {gaps:?}",
            case.step
        );

        assert_eq!(
            datum_count(&answer),
            metrics.len(),
            "case {label:?}: expected one datum per requested metric, got {}",
            datum_count(&answer)
        );
        for position in 0..metrics.len() {
            let (_, values) = datum(&answer, position);
            assert_eq!(
                values.len(),
                reported.len(),
                "case {label:?}: datum {position} must carry one position per step, got {} for \
                 {}: {values:?}",
                values.len(),
                reported.len()
            );
        }
    }
}

/// One row of the final-step table: the resolution asked for, its length in seconds, where
/// the period starts and how long it is, and how far into the window the period's end falls
/// in the group's one profile sits.
struct FinalStepCase {
    label: &'static str,
    resolution: &'static str,
    step: i64,
    offset: i64,
    length: i64,
    /// How far past the final step's own instant the profile was received.
    into_final_step: i64,
}

/// The final-step rows. They differ along the resolution, whether the period's bounds are
/// aligned to it — so the final step is stamped at the period's own end, or inside the
/// window its end falls in — and where in that final window the data sits.
fn final_step_cases() -> Vec<FinalStepCase> {
    vec![
        FinalStepCase {
            label: "data stamped at the end of an aligned twenty-minute period",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: 20 * 60,
            into_final_step: 0,
        },
        FinalStepCase {
            label: "data inside the five-minute window an unaligned period ends in",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            offset: 0,
            length: 17 * 60,
            into_final_step: 15,
        },
        FinalStepCase {
            label: "data stamped at the end of an aligned two-hour period",
            resolution: "PT1H",
            step: HOUR,
            offset: 0,
            length: 2 * HOUR,
            into_final_step: 0,
        },
        FinalStepCase {
            label: "data inside the hourly window an unaligned period ends in",
            resolution: "PT1H",
            step: HOUR,
            offset: 600,
            length: 2 * HOUR,
            into_final_step: 42,
        },
    ]
}

/// The step the period's END opens is a step like any other: it reports the data of its own
/// aggregation window, at the last position of the series and of every requested metric's
/// values. A series stopping one step short reports that window's data nowhere.
#[tokio::test]
async fn the_step_the_period_end_opens_reports_its_own_window() {
    let harness = Harness::new();

    for (index, case) in final_step_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("series-final-step-{index}");
        let start = DAY_START + case.offset;
        let end = start + case.length;
        let final_step = window_start(end, case.step);
        // The group's one profile sits in the window the period's end falls in — the window
        // the series' LAST step opens.
        group_with_a_profile(&harness, &name, final_step + case.into_final_step).await;

        let requested = frame_metric("A", &["RUNNABLE"]);
        let answer = frame_metric_data(
            &harness,
            &name,
            &format!(
                "?startTime={}&endTime={}&targetResolution={}",
                iso(start),
                iso(end),
                case.resolution
            ),
            std::slice::from_ref(&requested),
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        let reported = end_times(&answer);
        assert_eq!(
            reported.last().copied(),
            Some(final_step),
            "case {label:?}: the series must run through the window the period's end falls \
             in, got {reported:?}"
        );
        let (metric, values) = datum(&answer, 0);
        assert_eq!(
            metric, requested,
            "case {label:?}: the datum must name the metric it was asked for, got {metric:?}"
        );
        assert_eq!(
            values.len(),
            reported.len(),
            "case {label:?}: expected one position per step, got {} for {}: {values:?}",
            values.len(),
            reported.len()
        );
        // `AggregatedRelativeTotalTime` is the named frame's count over the root frame's:
        // four of the five samples the profile this harness stores records.
        assert_value(
            &values,
            values.len() - 1,
            Some(0.8),
            &format!("{label}: the step the period's end opens"),
        );
        assert!(
            values[..values.len() - 1]
                .iter()
                .all(|value| value.is_none()),
            "case {label:?}: no other step holds a profile, got {values:?}"
        );
    }
}
