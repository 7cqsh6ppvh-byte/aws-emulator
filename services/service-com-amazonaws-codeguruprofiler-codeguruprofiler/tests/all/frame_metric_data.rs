// SPDX-License-Identifier: CC0-1.0

//! `BatchGetFrameMetricData`, end to end over HTTP through the router this service mounts
//! in production.
//!
//! The rules these cases assert, each over a table of inputs rather than one request:
//!
//! * The time period reported is the one the request names with EXACTLY TWO of
//!   `startTime`, `endTime` and `period`, the third derived from them — and a request
//!   naming any other number of them, a period that is no interval, or a period longer
//!   than the one day `period`'s doc fixes as the maximum, is refused.
//! * The time steps are the aggregation windows of the reported resolution, aligned to
//!   UTC, and the series carries BOTH bounds of the period: it runs from the window the
//!   period STARTS in through the window it ENDS in, both included, so consecutive steps
//!   are one resolution apart and a period whose bounds sit on a window boundary holds its
//!   length over the resolution PLUS ONE step — five five-minute steps over twenty
//!   minutes, the last of them stamped at the period's own end. A
//!   period that sits inside one window still holds that window. Each step is
//!   reported as the instant it begins. A step whose window holds a profile the service has
//!   not aggregated yet is reported as an unprocessed instance instead, leaving a missing
//!   time step.
//! * A frame metric's value for a step is the metric's own definition over the profiles
//!   stored for that step: for `AggregatedRelativeTotalTime` ("Metric value aggregated for
//!   all instances of a frame name in a profile relative to the root frame"), the sample
//!   count recorded for every frame of that name over the count recorded for the profile's
//!   ROOT frame — both only in the thread states the metric asks about, and neither side
//!   adding a frame's count to the counts of the frames it calls, which that count already
//!   covers. A step whose profiles hold no frame of that name carries no value at all,
//!   while one that holds the frame and recorded nothing for it in those states scores
//!   zero.
//!
//! The emulator, the HTTP plumbing and the response reducer are the shared
//! [`crate::profiling_group_lifecycle`] harness, and a profile is placed at a chosen
//! instant through the one shared [`crate::profile_times::place_receipts`].

use std::collections::BTreeMap;

use aws_smithy_types::DateTime;
use aws_smithy_types::date_time::Format;

use crate::profile_times::{place_profile, place_receipts};
use crate::profiling_group_lifecycle::{ACCOUNT, Answer, Harness};

/// 2020-06-01T00:00:00Z, the reference instant these cases place receipts around. It is a
/// whole number of days past the epoch, so an aggregation window aligned to UTC starts
/// here for every one of the three resolutions.
const DAY_START: i64 = 1_590_969_600;

/// One day in seconds.
const DAY: i64 = 24 * 60 * 60;

/// One hour in seconds.
const HOUR: i64 = 60 * 60;

/// Five minutes in seconds — the service's most granular aggregation period, and so the
/// finest resolution a series can be reported at.
const FIVE_MINUTES: i64 = 5 * 60;

/// How close two metric values have to be to count as the same ratio. The values are
/// doubles (the modelled `FrameMetricValue`), so a ratio such as 6/9 is compared with a
/// tolerance rather than bit for bit. `pub(crate)` so every suite asserting a reported
/// ratio compares it the same way.
pub(crate) const TOLERANCE: f64 = 1e-9;

/// How many frame metrics one request may ask about
/// (`state::MAX_FRAME_METRICS_PER_REQUEST`), restated here so these cases pin the wire
/// behaviour at the bound rather than importing the value they compare against.
const MAX_FRAME_METRICS: usize = 100;

/// How many thread states one frame metric may name
/// (`state::MAX_THREAD_STATES_PER_METRIC`), restated here for the same reason.
const MAX_THREAD_STATES: usize = 32;

/// An instant as the ISO 8601 form the modelled `date-time` members use. `pub(crate)` so
/// a sibling suite spells an instant the one way.
pub(crate) fn iso(at: i64) -> String {
    DateTime::from_secs(at)
        .fmt(Format::DateTime)
        .unwrap_or_else(|error| panic!("unformattable instant {at}: {error}"))
}

/// An instant as this service renders one it NAMES IN A MESSAGE: the same ISO 8601 form,
/// carrying the fixed, zero-padded 3-digit millisecond field the model's own doc spells
/// that form with. The one shared [`crate::interval_validation::canonical`] states that
/// rendering for every suite in this target.
fn iso_in_message(at: i64) -> String {
    crate::interval_validation::canonical(&iso(at))
}

/// The emulator's own clock, as the test reads it: a case about a window that ends "now"
/// has to say which instant it expected.
fn now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs(),
    )
    .expect("the current instant fits in an i64")
}

/// One modelled timestamp read back as epoch seconds. restJson1 carries a `Timestamp`
/// either in the ISO 8601 form or as epoch seconds depending on the member's
/// `timestampFormat`, and these cases are about WHICH instant is reported, so both
/// renderings are read the same way.
fn instant(value: &serde_json::Value) -> i64 {
    match value {
        serde_json::Value::String(text) => DateTime::from_str(text, Format::DateTime)
            .unwrap_or_else(|error| panic!("unparseable instant {text:?}: {error}"))
            .as_secs_f64() as i64,
        serde_json::Value::Number(seconds) => seconds
            .as_f64()
            .unwrap_or_else(|| panic!("unparseable instant {seconds:?}")) as i64,
        other => panic!("neither a timestamp string nor epoch seconds: {other:?}"),
    }
}

/// The response's `startTime` and `endTime`, as epoch seconds.
fn reported_period(answer: &Answer) -> (i64, i64) {
    let json = answer.json();
    let start = json
        .get("startTime")
        .unwrap_or_else(|| panic!("no startTime in {json:?}"));
    let end = json
        .get("endTime")
        .unwrap_or_else(|| panic!("no endTime in {json:?}"));
    (instant(start), instant(end))
}

/// The response's `resolution`.
fn reported_resolution(answer: &Answer) -> String {
    let json = answer.json();
    json.get("resolution")
        .and_then(|value| value.as_str())
        .unwrap_or_else(|| panic!("no resolution in {json:?}"))
        .to_string()
}

/// The response's `endTimes`, as epoch seconds in the order they are reported.
/// `pub(crate)` so a sibling suite about the steps of a series reads them through this one
/// reducer rather than forking it.
pub(crate) fn end_times(answer: &Answer) -> Vec<i64> {
    let json = answer.json();
    json.get("endTimes")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("no endTimes array in {json:?}"))
        .iter()
        .map(|entry| {
            instant(
                entry
                    .get("value")
                    .unwrap_or_else(|| panic!("no value in end time {entry:?}")),
            )
        })
        .collect()
}

/// The time steps the period `[start, end]` is reported over at a resolution of
/// `step_seconds`, as the epoch seconds each step BEGINS at: the aggregation windows from
/// the one `start` falls in through the one `end` falls in, both included.
///
/// The rule the series' steps follow, written out once here so every suite that predicts a
/// series reads it the same way. The series carries both bounds of the period, so a window
/// is a step of it when it OPENS at or before the period's end — which makes the count the
/// period over the resolution PLUS ONE for a period whose bounds are window-aligned, the
/// last step being the one stamped at the period's own end.
pub(crate) fn series_steps(start: i64, end: i64, step_seconds: i64) -> Vec<i64> {
    let first = start.div_euclid(step_seconds) * step_seconds;
    let mut steps = vec![first];
    let mut at = first + step_seconds;
    while at <= end {
        steps.push(at);
        at += step_seconds;
    }
    steps
}

/// The response's `unprocessedEndTimes`, as epoch seconds per key.
/// `pub(crate)` so a sibling suite asserting which steps could be reported on reads the
/// instances through this one reducer rather than forking it.
pub(crate) fn unprocessed_end_times(answer: &Answer) -> BTreeMap<String, Vec<i64>> {
    let json = answer.json();
    json.get("unprocessedEndTimes")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| panic!("no unprocessedEndTimes map in {json:?}"))
        .iter()
        .map(|(key, times)| {
            (
                key.clone(),
                times
                    .as_array()
                    .unwrap_or_else(|| panic!("unprocessed instances are not a list: {times:?}"))
                    .iter()
                    .map(|entry| {
                        instant(
                            entry
                                .get("value")
                                .unwrap_or_else(|| panic!("no value in instance {entry:?}")),
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}

/// The `values` of the datum at `index`, and the `frameMetric` it is reported for. A
/// position carrying NO value — a step the group holds no metric data for, which the
/// series keeps a position for so it stays index-aligned with `endTimes` — reads back as
/// `None`.
/// `pub(crate)` so a sibling suite asserting what this operation reports for one stored
/// profile reads a datum through this one reducer rather than forking it.
pub(crate) fn datum(answer: &Answer, index: usize) -> (serde_json::Value, Vec<Option<f64>>) {
    let json = answer.json();
    let data = json
        .get("frameMetricData")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("no frameMetricData array in {json:?}"));
    let datum = data
        .get(index)
        .unwrap_or_else(|| panic!("no datum {index} in {json:?}"));
    let values = datum
        .get("values")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("no values in datum {datum:?}"))
        .iter()
        .map(|value| match value {
            serde_json::Value::Null => None,
            number => Some(
                number
                    .as_f64()
                    .unwrap_or_else(|| panic!("a value that is neither a number nor null: {number:?}")),
            ),
        })
        .collect();
    let metric = datum
        .get("frameMetric")
        .cloned()
        .unwrap_or_else(|| panic!("no frameMetric in datum {datum:?}"));
    (metric, values)
}

/// Assert the series reports `expected` at `index`: a number, within [`TOLERANCE`], or no
/// value at all for a step the group holds no metric data for.
///
/// `pub(crate)` so every suite asserting one reported value states the expectation the one
/// way, whichever of the two it is.
pub(crate) fn assert_value(
    values: &[Option<f64>],
    index: usize,
    expected: Option<f64>,
    label: &str,
) {
    let actual = values
        .get(index)
        .copied()
        .unwrap_or_else(|| panic!("case {label:?}: no value {index} in {values:?}"));
    match expected {
        Some(expected) => assert!(
            actual.is_some_and(|value| (value - expected).abs() < TOLERANCE),
            "case {label:?}: expected {expected} at {index}, got {actual:?}"
        ),
        None => assert!(
            actual.is_none(),
            "case {label:?}: expected no value at {index} for a step with no metric data, \
             got {actual:?}"
        ),
    }
}

/// How many datums the response reports. `pub(crate)` so a sibling suite about a BATCH of
/// metrics counts the answered datums through this one reducer rather than forking it.
pub(crate) fn datum_count(answer: &Answer) -> usize {
    let json = answer.json();
    json.get("frameMetricData")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("no frameMetricData array in {json:?}"))
        .len()
}

/// One requested frame metric, with the only aggregation the model's `MetricType`
/// declares (`AggregatedRelativeTotalTime`). `pub(crate)` so a sibling suite about a
/// refusal of this operation sends the same body rather than forking it.
pub(crate) fn frame_metric(frame_name: &str, thread_states: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "frameName": frame_name,
        "type": "AggregatedRelativeTotalTime",
        "threadStates": thread_states,
    })
}

async fn create_group(harness: &Harness, name: &str) -> Answer {
    harness
        .send(
            "POST",
            &format!("/profilingGroups?clientToken=tok-{name}"),
            "application/json",
            serde_json::to_vec(&serde_json::json!({ "profilingGroupName": name }))
                .expect("a serializable body"),
        )
        .await
}

/// `BatchGetFrameMetricData` with `frameMetrics` in the body, the way an SDK sends it:
/// the period and the resolution bind to the query string, the group to the path.
/// `pub(crate)` so a sibling suite drives this operation through the one sender.
pub(crate) async fn frame_metric_data(
    harness: &Harness,
    name: &str,
    query: &str,
    frame_metrics: &[serde_json::Value],
) -> Answer {
    harness
        .send(
            "POST",
            &format!("/profilingGroups/{name}/frames/-/metrics{query}"),
            "application/json",
            serde_json::to_vec(&serde_json::json!({ "frameMetrics": frame_metrics }))
                .expect("a serializable body"),
        )
        .await
}

/// A group holding one profile with `body` as its document, received at `at`.
///
/// `submittable` says whether `body` is a profile a caller could submit: `PostAgentProfile`
/// parses the data it is handed and refuses data that is not an agent profile, so a case
/// about what a READER tallies for bytes that are NO profile document places them in the
/// store directly ([`crate::profile_times::place_profile`]) instead of posting them.
async fn group_with_profile(
    harness: &Harness,
    name: &str,
    body: Vec<u8>,
    at: i64,
    submittable: bool,
) {
    assert_eq!(
        create_group(harness, name).await.status,
        201,
        "creating group {name} must succeed"
    );
    if !submittable {
        place_profile(harness, name, "application/json", body, at);
        return;
    }
    assert_eq!(
        harness
            .post_agent_profile(name, "application/json", None, body)
            .await
            .status,
        204,
        "posting a profile to {name} must succeed"
    );
    place_receipts(harness, name, &[at]);
}

/// One row of the metric-value table: a stored profile document, the metric asked about
/// and the ratio the one step of the series must report.
struct ValueCase {
    label: &'static str,
    body: Vec<u8>,
    frame_name: &'static str,
    thread_states: &'static [&'static str],
    /// The ratio the step must report, or `None` where the step holds no metric data for
    /// the metric at all — which the series reports as NO value rather than as zero.
    expected: Option<f64>,
}

/// One row of the ratio table stated as the CALL GRAPH a profile records rather than as
/// stored bytes: the frames and counts, the metric asked about them, and the ratio the
/// step must report.
///
/// `pub(crate)` because the ratio a frame metric reports is one rule read by more than
/// this suite: the sibling suite about which representation a stored profile is read in
/// crosses these same rows with the media types a profile can be announced under, so the
/// rows are written once and encoded by whoever stores them.
pub(crate) struct CallgraphCase {
    pub(crate) label: &'static str,
    pub(crate) callgraph: serde_json::Value,
    pub(crate) frame_name: &'static str,
    pub(crate) thread_states: &'static [&'static str],
    /// The ratio the step must report, or `None` where the profile holds no frame of the
    /// name the metric asks about: there is no metric data for that step, so the series
    /// reports its position with no value.
    pub(crate) expected: Option<f64>,
}

/// A submitted profile document: the call graph `callgraph` records, beside the `start`
/// member a submitted profile has to carry
/// ([`crate::profiling_group_lifecycle::PROFILE_START_MILLIS`], which `PostAgentProfile`
/// refuses a submitted profile without). The instant itself is immaterial to a frame
/// metric, which is computed from the counts the document records.
///
/// `pub(crate)` so the sibling suite that stores the same call graphs in either
/// representation builds the document the one way, beside the one
/// [`callgraph_cases`] table.
pub(crate) fn profile_of(callgraph: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "callgraph": callgraph,
        "start": crate::profiling_group_lifecycle::PROFILE_START_MILLIS,
    })
}

/// [`profile_of`] as the JSON bytes an agent submits a profile as.
fn document(callgraph: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&profile_of(callgraph)).expect("a serializable document")
}

/// The ratio table. Rows differ along what the rule generalises over: how many frames the
/// profile holds, how deeply they nest, how many instances share a frame name, whether
/// the frames are keyed or listed, whether the profile states a frame's counts in the
/// `counts` map an agent profile records them in or straight under the frame, how many
/// thread states the metric asks about, whether the profile records a count in them at
/// all, and whether the counts are whole, fractional or no count at all.
///
/// The count a frame records already covers the frames it calls, so a frame is credited
/// the count it records and the quotient's denominator is the ROOT frame's own count; a
/// frame that records no count in the states asked about is credited the counts of the
/// frames it calls, which is where such a profile states its time.
///
/// A row whose profile holds NO frame of the name the metric asks about expects no value:
/// there is no metric data for that step at all, so it is reported with its position but no
/// number. A row whose profile DOES hold the frame but recorded nothing for it in the
/// states asked about is metric data all the same, and scores zero.
pub(crate) fn callgraph_cases() -> Vec<CallgraphCase> {
    vec![
        CallgraphCase {
            label: "one frame of two, one thread state",
            callgraph: serde_json::json!({ "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.8),
        },
        CallgraphCase {
            label: "a frame's own count already covers the frames it calls",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": 4, "B": { "RUNNABLE": 2 } },
                "C": { "RUNNABLE": 3 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(4.0 / 7.0),
        },
        CallgraphCase {
            label: "the called frame of the same profile carries its own time",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": 4, "B": { "RUNNABLE": 2 } },
                "C": { "RUNNABLE": 3 }
            }),
            frame_name: "B",
            thread_states: &["RUNNABLE"],
            expected: Some(2.0 / 7.0),
        },
        CallgraphCase {
            label: "two thread states count together",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": 4, "BLOCKED": 1 },
                "C": { "RUNNABLE": 3, "WAITING": 2 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE", "BLOCKED"],
            expected: Some(5.0 / 8.0),
        },
        CallgraphCase {
            label: "a thread state the profile never recorded scores the frame it holds zero",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": 4, "BLOCKED": 1 },
                "C": { "RUNNABLE": 3 }
            }),
            frame_name: "A",
            thread_states: &["TERMINATED"],
            expected: Some(0.0),
        },
        CallgraphCase {
            label: "a metric that asks about no thread state scores the frame it holds zero",
            callgraph: serde_json::json!({ "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } }),
            frame_name: "A",
            thread_states: &[],
            expected: Some(0.0),
        },
        CallgraphCase {
            label: "every instance of the frame name is aggregated",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": 2 },
                "B": { "A": { "RUNNABLE": 3 } },
                "C": { "RUNNABLE": 5 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.5),
        },
        CallgraphCase {
            label: "a frame inside a frame of the same name counts its samples once",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": 2, "B": { "A": { "RUNNABLE": 3 } } },
                "C": { "RUNNABLE": 5 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(2.0 / 7.0),
        },
        CallgraphCase {
            label: "a frame name the profile does not hold",
            callgraph: serde_json::json!({ "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } }),
            frame_name: "NotInTheProfile",
            thread_states: &["RUNNABLE"],
            // The profile records counts in the state the metric asks about, but none of
            // them for a frame of that name, so the step holds no metric data for this
            // metric and carries no value.
            expected: None,
        },
        CallgraphCase {
            label: "fractional counts",
            callgraph: serde_json::json!({ "A": { "RUNNABLE": 0.5 }, "B": { "RUNNABLE": 1.5 } }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.25),
        },
        CallgraphCase {
            label: "frames listed rather than keyed sit in the enclosing frame",
            callgraph: serde_json::json!({
                "A": [{ "RUNNABLE": 2 }, { "RUNNABLE": 1 }],
                "B": { "RUNNABLE": 1 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.75),
        },
        CallgraphCase {
            label: "a negative number is no sample count",
            callgraph: serde_json::json!({
                "A": { "RUNNABLE": -1, "B": { "RUNNABLE": 2 } },
                "C": { "RUNNABLE": 2 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.5),
        },
        CallgraphCase {
            label: "a count five frames down still belongs to the frame",
            callgraph: serde_json::json!({
                "A": { "B": { "C": { "D": { "E": { "RUNNABLE": 3 } } } } },
                "F": { "RUNNABLE": 1 }
            }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            expected: Some(0.75),
        },
        CallgraphCase {
            label: "a document that records no count at all",
            callgraph: serde_json::json!({ "A": {}, "B": {} }),
            frame_name: "A",
            thread_states: &["RUNNABLE"],
            // The document holds the frame, so the step has metric data for it; it
            // recorded no count in the state asked about, which is the share zero.
            expected: Some(0.0),
        },
        // The shape an agent profile records a call graph in: a frame states its own
        // counts in a `counts` map keyed by thread state, and the frames it calls under
        // `children` keyed by frame name. The root frame's `counts` is then the time the
        // whole profile recorded, which is what every value is relative to.
        CallgraphCase {
            label: "a child of the root frame scores against the root's own count",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 50 },
                "children": { "media.Transcoder.encode": { "counts": { "RUNNABLE": 20 } } }
            }),
            frame_name: "media.Transcoder.encode",
            thread_states: &["RUNNABLE"],
            expected: Some(0.4),
        },
        CallgraphCase {
            label: "two children of one root frame score against that one count",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 60 },
                "children": {
                    "ledger.Posting.apply": { "counts": { "RUNNABLE": 45 } },
                    "ledger.Posting.audit": { "counts": { "RUNNABLE": 15 } }
                }
            }),
            frame_name: "ledger.Posting.apply",
            thread_states: &["RUNNABLE"],
            expected: Some(0.75),
        },
        CallgraphCase {
            label: "the other child of that root frame scores the rest of it",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 60 },
                "children": {
                    "ledger.Posting.apply": { "counts": { "RUNNABLE": 45 } },
                    "ledger.Posting.audit": { "counts": { "RUNNABLE": 15 } }
                }
            }),
            frame_name: "ledger.Posting.audit",
            thread_states: &["RUNNABLE"],
            expected: Some(0.25),
        },
        CallgraphCase {
            label: "a frame two levels down is not added to the frame that calls it",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 100 },
                "children": {
                    "api.Handler.serve": {
                        "counts": { "RUNNABLE": 40 },
                        "children": { "db.Client.query": { "counts": { "RUNNABLE": 30 } } }
                    }
                }
            }),
            frame_name: "api.Handler.serve",
            thread_states: &["RUNNABLE"],
            expected: Some(0.4),
        },
        CallgraphCase {
            label: "the frame it calls scores against the same root count",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 100 },
                "children": {
                    "api.Handler.serve": {
                        "counts": { "RUNNABLE": 40 },
                        "children": { "db.Client.query": { "counts": { "RUNNABLE": 30 } } }
                    }
                }
            }),
            frame_name: "db.Client.query",
            thread_states: &["RUNNABLE"],
            expected: Some(0.3),
        },
        CallgraphCase {
            label: "two thread states of a recorded count map count together",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 8, "BLOCKED": 2 },
                "children": { "cache.Loader.load": { "counts": { "RUNNABLE": 3, "BLOCKED": 1 } } }
            }),
            frame_name: "cache.Loader.load",
            thread_states: &["RUNNABLE", "BLOCKED"],
            expected: Some(0.4),
        },
        CallgraphCase {
            label: "a state only the root frame recorded scores the child zero",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 8, "BLOCKED": 2 },
                "children": { "cache.Loader.load": { "counts": { "RUNNABLE": 3 } } }
            }),
            frame_name: "cache.Loader.load",
            thread_states: &["BLOCKED"],
            expected: Some(0.0),
        },
        CallgraphCase {
            label: "a frame that records no count of its own carries what it calls",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 10 },
                "children": {
                    "worker.Task.run": {
                        "children": { "worker.Task.step": { "counts": { "RUNNABLE": 6 } } }
                    }
                }
            }),
            frame_name: "worker.Task.run",
            thread_states: &["RUNNABLE"],
            expected: Some(0.6),
        },
        CallgraphCase {
            label: "a frame that states a zero count recorded zero, whatever it calls",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 10 },
                "children": {
                    "queue.Poller.poll": {
                        "counts": { "RUNNABLE": 0 },
                        "children": { "queue.Poller.wait": { "counts": { "RUNNABLE": 4 } } }
                    }
                }
            }),
            frame_name: "queue.Poller.poll",
            thread_states: &["RUNNABLE"],
            expected: Some(0.0),
        },
        // A frame NAME is whatever a profile keys a frame under, so one that happens to
        // carry the name of the count map or of the child-frame map is still the frame it
        // is: what tells a count map apart is that its members are numbers.
        CallgraphCase {
            label: "a frame carrying the count map's name is still read as a frame",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 10 },
                "children": { "counts": { "counts": { "RUNNABLE": 4 } } }
            }),
            frame_name: "counts",
            thread_states: &["RUNNABLE"],
            expected: Some(0.4),
        },
        CallgraphCase {
            label: "a frame carrying the child-frame map's name is still read as a frame",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 10 },
                "children": { "children": { "counts": { "RUNNABLE": 5 } } }
            }),
            frame_name: "children",
            thread_states: &["RUNNABLE"],
            expected: Some(0.5),
        },
    ]
}

/// The table this suite stores: every row of [`callgraph_cases`] as the JSON document a
/// profile is submitted as, plus the one row whose bytes are no document at all — which
/// has no call graph to state, and so belongs to the READER rule this suite asserts rather
/// than to the shared ratio table.
fn value_cases() -> Vec<ValueCase> {
    let mut cases: Vec<ValueCase> = callgraph_cases()
        .into_iter()
        .map(|case| ValueCase {
            label: case.label,
            body: document(case.callgraph),
            frame_name: case.frame_name,
            thread_states: case.thread_states,
            expected: case.expected,
        })
        .collect();
    cases.push(ValueCase {
        label: "bytes that are no document hold no frames",
        body: b"this is not a profile document".to_vec(),
        frame_name: "A",
        thread_states: &["RUNNABLE"],
        expected: None,
    });
    cases
}

#[tokio::test]
async fn a_frame_metric_is_the_frames_counts_over_the_profiles_counts() {
    let harness = Harness::new();

    for (index, case) in value_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("frame-values-{index}");
        // A row whose bytes are no document at all cannot be POSTED — `PostAgentProfile`
        // parses the data it is handed — so it is placed in the store directly, which is
        // the only way such bytes get there; every other row is submitted the way an
        // agent submits one.
        let submittable = serde_json::from_slice::<serde_json::Value>(&case.body).is_ok();
        group_with_profile(
            &harness,
            &name,
            case.body.clone(),
            DAY_START + 60,
            submittable,
        )
        .await;

        let requested = frame_metric(case.frame_name, case.thread_states);
        let answer = frame_metric_data(
            &harness,
            &name,
            &format!(
                "?startTime={}&endTime={}&targetResolution=PT1H",
                iso(DAY_START),
                iso(DAY_START + HOUR - 1)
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
        assert_eq!(
            reported_resolution(&answer),
            "PT1H",
            "case {label:?}: expected the requested resolution, got {:?}",
            reported_resolution(&answer)
        );
        assert_eq!(
            end_times(&answer),
            vec![DAY_START],
            "case {label:?}: expected the hourly window the period reaches into, got {:?}",
            end_times(&answer)
        );
        let (metric, values) = datum(&answer, 0);
        assert_eq!(
            metric, requested,
            "case {label:?}: the datum must name the metric it was asked for, got {metric:?}"
        );
        assert_eq!(
            values.len(),
            1,
            "case {label:?}: expected one value per reported step, got {values:?}"
        );
        assert_value(&values, 0, case.expected, label);
    }
}

/// One row of the resolution table: the requested resolution, the one reported, and how
/// many steps one day is cut into at it.
struct ResolutionCase {
    label: &'static str,
    /// `targetResolution` as sent, or `None` to send none.
    requested: Option<&'static str>,
    reported: &'static str,
    step_seconds: i64,
    steps: usize,
}

/// The three resolutions the model's `AggregationPeriod` declares, and the request that
/// names none. The step count is the windows of that resolution from the one the period
/// starts in through the one it ends in, both included — so an aligned day holds the 288
/// five-minute intervals it is made of plus the boundary stamped at its end, and the same
/// day in 24 hourly intervals plus one, or one daily interval plus one.
fn resolution_cases() -> Vec<ResolutionCase> {
    vec![
        ResolutionCase {
            label: "five minutes",
            requested: Some("PT5M"),
            reported: "PT5M",
            step_seconds: FIVE_MINUTES,
            steps: 289,
        },
        ResolutionCase {
            label: "one hour",
            requested: Some("PT1H"),
            reported: "PT1H",
            step_seconds: HOUR,
            steps: 25,
        },
        ResolutionCase {
            label: "one day",
            requested: Some("P1D"),
            reported: "P1D",
            step_seconds: DAY,
            steps: 2,
        },
        ResolutionCase {
            label: "no resolution asked for",
            requested: None,
            reported: "PT5M",
            step_seconds: FIVE_MINUTES,
            steps: 289,
        },
    ]
}

#[tokio::test]
async fn the_steps_are_the_aligned_windows_of_the_reported_resolution() {
    let harness = Harness::new();
    // The profile sits in the FIRST window of the period at every resolution, so the one
    // non-zero value is the first step's whatever the resolution is.
    let body = document(serde_json::json!({ "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } }));

    for (index, case) in resolution_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("frame-steps-{index}");
        group_with_profile(&harness, &name, body.clone(), DAY_START + 60, true).await;

        let mut query = format!(
            "?startTime={}&endTime={}",
            iso(DAY_START),
            iso(DAY_START + DAY)
        );
        if let Some(requested) = case.requested {
            query.push_str(&format!("&targetResolution={requested}"));
        }
        let answer = frame_metric_data(
            &harness,
            &name,
            &query,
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
        assert_eq!(
            reported_resolution(&answer),
            case.reported,
            "case {label:?}: expected resolution {:?}, got {:?}",
            case.reported,
            reported_resolution(&answer)
        );
        assert_eq!(
            reported_period(&answer),
            (DAY_START, DAY_START + DAY),
            "case {label:?}: expected the requested period, got {:?}",
            reported_period(&answer)
        );

        let times = end_times(&answer);
        assert_eq!(
            times.len(),
            case.steps,
            "case {label:?}: expected {} steps over one day, got {}",
            case.steps,
            times.len()
        );
        let expected: Vec<i64> = (0..case.steps)
            .map(|step| DAY_START + case.step_seconds * i64::try_from(step).unwrap_or_default())
            .collect();
        assert_eq!(
            times, expected,
            "case {label:?}: the steps must be the aligned windows of {:?}",
            case.reported
        );

        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            times.len(),
            "case {label:?}: expected one value per step, got {} values for {} steps",
            values.len(),
            times.len()
        );
        assert_value(&values, 0, Some(0.8), label);
        assert!(
            values[1..].iter().all(|value| value.is_none()),
            "case {label:?}: a step holding no profile has no metric data, got {values:?}"
        );
    }
}

#[tokio::test]
async fn a_step_whose_aggregation_is_not_due_is_an_unprocessed_instance() {
    let harness = Harness::new();
    let name = "frame-pending";
    assert_eq!(
        create_group(&harness, name).await.status,
        201,
        "create must succeed"
    );
    // Posted with the period the service is STILL COLLECTING into, so the window its data
    // falls in has not closed and the aggregation that window owes has not fallen due.
    let data_millis = crate::profiling_group_lifecycle::pending_profile_start_millis();
    let body = serde_json::to_vec(&serde_json::json!({
        "callgraph": { "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } },
        "start": data_millis,
    }))
    .expect("a serializable document");
    let before = now();
    assert_eq!(
        harness
            .post_agent_profile(name, "application/json", None, body)
            .await
            .status,
        204,
        "the post must succeed"
    );
    let after = now();

    // A period around the post, at the finest resolution, so the step holding it is one
    // of several.
    let period_start = before - 2 * FIVE_MINUTES;
    let period_end = after + 2 * FIVE_MINUTES;
    let query = format!(
        "?startTime={}&endTime={}&targetResolution=PT5M",
        iso(period_start),
        iso(period_end)
    );
    let metrics = [frame_metric("A", &["RUNNABLE"])];
    let answer = frame_metric_data(&harness, name, &query, &metrics).await;
    assert_eq!(
        answer.status,
        200,
        "expected 200, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );

    // The steps of the series: one per five-minute window from the one the period's start
    // falls in through the one its end falls in.
    let all_steps: Vec<i64> = series_steps(period_start, period_end, FIVE_MINUTES);
    // The data covers an instant in the window the service is still collecting into, so
    // the step holding it is that window.
    let pending_candidates: Vec<i64> = [data_millis.div_euclid(1_000)]
        .iter()
        .map(|at| at.div_euclid(FIVE_MINUTES) * FIVE_MINUTES)
        .collect();

    let unprocessed = unprocessed_end_times(&answer);
    assert_eq!(
        unprocessed.keys().cloned().collect::<Vec<String>>(),
        vec![name.to_string()],
        "the unprocessed instances must be keyed by the group they are about, got {unprocessed:?}"
    );
    let pending = unprocessed
        .get(name)
        .unwrap_or_else(|| panic!("no instances under {name} in {unprocessed:?}"))
        .clone();
    assert_eq!(
        pending.len(),
        1,
        "exactly the step holding the pending profile is unprocessed, got {pending:?}"
    );
    assert!(
        pending_candidates.contains(&pending[0]),
        "the unprocessed instance must be the window holding the receipt, expected one of \
         {pending_candidates:?}, got {:?}",
        pending[0]
    );

    let reported = end_times(&answer);
    assert!(
        !reported.contains(&pending[0]),
        "an unprocessed instance leaves a missing time step, got {reported:?}"
    );
    let expected_reported: Vec<i64> = all_steps
        .iter()
        .copied()
        .filter(|at| *at != pending[0])
        .collect();
    assert_eq!(
        reported, expected_reported,
        "every other step of the period must be reported, got {reported:?}"
    );
    let (_, values) = datum(&answer, 0);
    assert_eq!(
        values.len(),
        reported.len(),
        "expected one value per reported step, got {} values for {} steps",
        values.len(),
        reported.len()
    );
    assert!(
        values.iter().all(|value| value.is_none()),
        "a profile that is in no aggregated profile yet leaves its step with no metric \
         data, got {values:?}"
    );

    // Once the aggregation that window owes has fallen due, the step it lands in is
    // reported with the stored profile's ratio and nothing is unprocessed.
    harness.complete_aggregation(name);
    let served = frame_metric_data(&harness, name, &query, &metrics).await;
    assert_eq!(
        served.status,
        200,
        "expected 200 after the aggregation fell due, got {} {}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
    assert!(
        unprocessed_end_times(&served).is_empty(),
        "an aggregated profile leaves no unprocessed instance, got {:?}",
        unprocessed_end_times(&served)
    );
    let served_steps = end_times(&served);
    assert_eq!(
        served_steps, all_steps,
        "every step of the period must be reported, got {served_steps:?}"
    );
    let (_, served_values) = datum(&served, 0);
    let scored: Vec<f64> = served_values.iter().flatten().copied().collect();
    assert_eq!(
        scored.len(),
        1,
        "exactly the step the profile moved into carries a value, got {served_values:?}"
    );
    assert!(
        (scored[0] - 0.8).abs() < TOLERANCE,
        "expected the stored profile's ratio, got {:?}",
        scored[0]
    );

    // The read is reporting: asking twice answers the same, and the group still reports
    // the receipt it recorded.
    let again = frame_metric_data(&harness, name, &query, &metrics).await;
    assert_eq!(
        again.body, served.body,
        "two reads of one period must agree"
    );
    assert!(
        harness
            .describe(name)
            .await
            .json()
            .pointer("/profilingStatus/latestAgentProfileReportedAt")
            .is_some(),
        "reading a series must leave the group's recorded receipt in place"
    );
}

#[tokio::test]
async fn a_request_that_names_no_metric_still_reports_the_period_and_its_steps() {
    let harness = Harness::new();
    let name = "frame-no-metrics";
    group_with_profile(
        &harness,
        name,
        document(serde_json::json!({ "A": { "RUNNABLE": 1 } })),
        DAY_START + 60,
        true,
    )
    .await;

    for (label, body) in [
        ("no frameMetrics member", serde_json::json!({})),
        ("an empty frameMetrics list", serde_json::json!({ "frameMetrics": [] })),
    ] {
        let answer = harness
            .send(
                "POST",
                &format!(
                    "/profilingGroups/{name}/frames/-/metrics?startTime={}&endTime={}\
                     &targetResolution=PT1H",
                    iso(DAY_START),
                    iso(DAY_START + HOUR - 1)
                ),
                "application/json",
                serde_json::to_vec(&body).expect("a serializable body"),
            )
            .await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            datum_count(&answer),
            0,
            "case {label:?}: a request naming no metric reports no datum"
        );
        assert_eq!(
            end_times(&answer),
            vec![DAY_START],
            "case {label:?}: the steps of the period are reported all the same, got {:?}",
            end_times(&answer)
        );
    }
}

/// One row of the period table: how the request names its time period with two of the
/// three members, and the period the response must report for it.
struct PeriodCase {
    label: &'static str,
    query: String,
    /// The start the response must report.
    start: i64,
    /// How long the reported period must be, in seconds.
    length: i64,
}

/// The period table: every PAIR of the three members, over lengths of an hour, five
/// minutes and the longest period the operation reports over, so the rule "two of the
/// trio determine the period, the third is derived" is asserted for each pair rather than
/// for one privileged naming.
fn period_cases() -> Vec<PeriodCase> {
    vec![
        PeriodCase {
            label: "both bounds",
            query: format!(
                "?startTime={}&endTime={}",
                iso(DAY_START),
                iso(DAY_START + HOUR)
            ),
            start: DAY_START,
            length: HOUR,
        },
        PeriodCase {
            label: "a start and a length",
            query: format!("?startTime={}&period=PT1H", iso(DAY_START)),
            start: DAY_START,
            length: HOUR,
        },
        PeriodCase {
            label: "an end and a length",
            query: format!("?endTime={}&period=PT1H", iso(DAY_START + HOUR)),
            start: DAY_START,
            length: HOUR,
        },
        PeriodCase {
            label: "a start and a length with a sub-hour part",
            query: format!("?startTime={}&period=PT5M", iso(DAY_START)),
            start: DAY_START,
            length: FIVE_MINUTES,
        },
        PeriodCase {
            label: "an end and the longest length the operation reports over",
            query: format!("?endTime={}&period=PT24H", iso(DAY_START + DAY)),
            start: DAY_START,
            length: DAY,
        },
        PeriodCase {
            label: "a pair of bounds the longest period apart",
            query: format!("?startTime={}&endTime={}", iso(DAY_START), iso(DAY_START + DAY)),
            start: DAY_START,
            length: DAY,
        },
    ]
}

#[tokio::test]
async fn the_reported_period_is_the_one_the_request_names() {
    let harness = Harness::new();
    let name = "frame-period";
    group_with_profile(
        &harness,
        name,
        document(serde_json::json!({ "A": { "RUNNABLE": 1 } })),
        DAY_START + 60,
        true,
    )
    .await;

    for case in period_cases() {
        let label = case.label;
        let answer = frame_metric_data(
            &harness,
            name,
            &case.query,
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
        let (start, end) = reported_period(&answer);
        assert_eq!(
            end - start,
            case.length,
            "case {label:?}: expected a period {} seconds long, got {start} to {end}",
            case.length
        );
        assert_eq!(
            start, case.start,
            "case {label:?}: expected the period to start at {}, got {start}",
            case.start
        );
        // However the period was named, the steps still cover it.
        let times = end_times(&answer);
        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            times.len(),
            "case {label:?}: expected one value per step, got {} values for {} steps",
            values.len(),
            times.len()
        );
        assert!(
            !times.is_empty(),
            "case {label:?}: a period has at least one step"
        );
    }
}

/// One row of the refusal table: the request, and the refusal it must answer with.
#[tokio::test]
async fn a_period_far_from_the_epoch_is_still_a_bounded_series() {
    let harness = Harness::new();
    let name = "frame-far-future";
    group_with_profile(
        &harness,
        name,
        document(serde_json::json!({ "A": { "RUNNABLE": 1 } })),
        DAY_START + 60,
        true,
    )
    .await;

    // Instants far from the epoch, in both directions, are stepped like any others: the
    // series is a one-day period at the finest resolution, so it holds the same steps as
    // any other one-day period and holds no profile data. Each row names two of the three
    // period members, as every request must.
    for (label, query) in [
        (
            "a start in the year 9999",
            "?startTime=9999-01-01T00:00:00Z&period=PT24H",
        ),
        (
            "an end in the year 9999",
            "?endTime=9999-01-01T00:00:00Z&period=PT24H",
        ),
        (
            "a start in the year 1800",
            "?startTime=1800-01-01T00:00:00Z&period=PT24H",
        ),
    ] {
        let answer =
            frame_metric_data(&harness, name, query, &[frame_metric("A", &["RUNNABLE"])]).await;
        assert_eq!(
            answer.status,
            200,
            "case {label:?}: expected 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let (start, end) = reported_period(&answer);
        assert_eq!(
            end - start,
            DAY,
            "case {label:?}: expected the named period, got {start} to {end}"
        );
        let times = end_times(&answer);
        assert_eq!(
            times.len(),
            series_steps(start, end, FIVE_MINUTES).len(),
            "case {label:?}: expected the five-minute steps a day holds, got {}",
            times.len()
        );
        let (_, values) = datum(&answer, 0);
        assert!(
            values.iter().all(|value| value.is_none()),
            "case {label:?}: the group holds no profile in that period, so no step has \
             metric data, got {values:?}"
        );
    }
}

/// One row of the refusal table: the request, and the refusal it must answer with.
struct RefusalCase {
    label: &'static str,
    group: &'static str,
    query: String,
    metrics: Vec<serde_json::Value>,
    status: u16,
    code: &'static str,
    message: String,
}

/// The sentence a request that does not name exactly two of `startTime`, `endTime` and
/// `period` is refused with, restated here so these cases pin the wire text rather than
/// importing the value they compare against: the arity the operation requires, then each
/// of the three members with the value the request carried for it — a bound in the ISO
/// 8601 form this service names an instant in a message by, the length as the request sent
/// it, and [`UNNAMED`] where the request named no value at all.
fn arity_message(start: &str, end: &str, period: &str) -> String {
    format!(
        "Please specify exactly two of `startTime` (got `{start}`), `endTime` (got \
         `{end}`) and `period` (got `{period}`)."
    )
}

/// How a refusal names a period member the request did not carry.
const UNNAMED: &str = "null";

/// The longest period this operation reports over, as a refusal states it: the ISO 8601
/// duration naming that span in the hours form this service writes a span in, and the
/// same span in whole seconds. SOURCE: the `period` member's own doc — "The maximum period
/// duration is one day (PT24H or P1D)".
const MAX_PERIOD: &str = "PT24H";

/// The sentence a period longer than that maximum is refused with, over the length the
/// request ended up asking for — restated here so these cases pin the wire text rather
/// than importing the value they compare against.
fn too_long_message(duration: &str, seconds: i64) -> String {
    format!(
        "Invalid profile interval. Requested interval with duration {duration} ({seconds} \
         seconds), maximum allowed is {MAX_PERIOD} ({DAY} seconds)."
    )
}

fn refusal_cases(group: &'static str) -> Vec<RefusalCase> {
    let two_days_on = DAY_START + 2 * DAY;
    vec![
        RefusalCase {
            label: "a group that is not stored",
            group: "no-such-group",
            query: format!("?startTime={}&period=PT1H", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 404,
            code: "ResourceNotFoundException",
            message: format!("Profiling group for {ACCOUNT}/no-such-group does not exist!"),
        },
        RefusalCase {
            label: "all three members of the period",
            group,
            query: format!(
                "?startTime={}&endTime={}&period=PT1H",
                iso(DAY_START),
                iso(DAY_START + HOUR)
            ),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: arity_message(
                &iso_in_message(DAY_START),
                &iso_in_message(DAY_START + HOUR),
                "PT1H",
            ),
        },
        RefusalCase {
            label: "a start alone",
            group,
            query: format!("?startTime={}", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: arity_message(&iso_in_message(DAY_START), UNNAMED, UNNAMED),
        },
        RefusalCase {
            label: "an end alone",
            group,
            query: format!("?endTime={}", iso(DAY_START + HOUR)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: arity_message(UNNAMED, &iso_in_message(DAY_START + HOUR), UNNAMED),
        },
        RefusalCase {
            label: "a length alone",
            group,
            query: "?period=PT1H".to_string(),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: arity_message(UNNAMED, UNNAMED, "PT1H"),
        },
        RefusalCase {
            label: "no member of the period at all",
            group,
            query: String::new(),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: arity_message(UNNAMED, UNNAMED, UNNAMED),
        },
        RefusalCase {
            // The arity is about which members a request NAMES, so it is answered before
            // any of their values is read: a length alone is refused for being one member
            // whatever it says.
            label: "a length alone that names no span",
            group,
            query: "?period=yesterday".to_string(),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: arity_message(UNNAMED, UNNAMED, "yesterday"),
        },
        RefusalCase {
            label: "a reversed pair of bounds",
            group,
            query: format!(
                "?startTime={}&endTime={}",
                iso(DAY_START + HOUR),
                iso(DAY_START)
            ),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: format!(
                "Interval start time ({}) must be before end time ({})",
                iso_in_message(DAY_START + HOUR),
                iso_in_message(DAY_START)
            ),
        },
        RefusalCase {
            label: "a zero-width pair of bounds",
            group,
            query: format!("?startTime={}&endTime={}", iso(DAY_START), iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: format!(
                "Interval start time ({}) must be before end time ({})",
                iso_in_message(DAY_START),
                iso_in_message(DAY_START)
            ),
        },
        RefusalCase {
            label: "a length of zero",
            group,
            query: format!("?startTime={}&period=PT0S", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: format!(
                "Interval start time ({}) must be before end time ({})",
                iso_in_message(DAY_START),
                iso_in_message(DAY_START)
            ),
        },
        RefusalCase {
            label: "a pair of bounds two days apart",
            group,
            query: format!(
                "?startTime={}&endTime={}",
                iso(DAY_START),
                iso(two_days_on)
            ),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: too_long_message("PT48H", 2 * DAY),
        },
        RefusalCase {
            label: "a length of two days",
            group,
            query: format!("?startTime={}&period=P2D", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            // The same length the row above names as a pair of bounds: a span is stated
            // one way however the request spelled it.
            message: too_long_message("PT48H", 2 * DAY),
        },
        RefusalCase {
            label: "a length one second past the maximum",
            group,
            query: format!("?startTime={}&period=PT86401S", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: too_long_message("PT24H1S", DAY + 1),
        },
        RefusalCase {
            label: "a length that names no span",
            group,
            query: format!("?startTime={}&period=yesterday", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: "period must name a fixed span of time in the ISO 8601 duration \
                      format, for example P1DT1H1M1S, got yesterday"
                .to_string(),
        },
        RefusalCase {
            label: "a resolution the service does not aggregate at",
            group,
            query: format!("?startTime={}&period=PT1H&targetResolution=PT7M", iso(DAY_START)),
            metrics: vec![frame_metric("A", &["RUNNABLE"])],
            status: 400,
            code: "ValidationException",
            message: "1 validation error detected: Value 'PT7M' at 'targetResolution' failed \
                      to satisfy constraint: Member must satisfy enum value set: \
                      [P1D, PT1H, PT5M]"
                .to_string(),
        },
        RefusalCase {
            label: "an aggregation the metric type does not declare",
            group,
            query: format!("?startTime={}&period=PT1H", iso(DAY_START)),
            metrics: vec![serde_json::json!({
                "frameName": "A",
                "type": "TotalSelfTime",
                "threadStates": ["RUNNABLE"],
            })],
            status: 400,
            code: "ValidationException",
            message: "1 validation error detected: Value 'TotalSelfTime' at \
                      'frameMetrics.1.member.type' failed to satisfy constraint: Member must \
                      satisfy enum value set: [AggregatedRelativeTotalTime]"
                .to_string(),
        },
        RefusalCase {
            label: "the SECOND metric names an aggregation that is not declared",
            group,
            query: format!("?startTime={}&period=PT1H", iso(DAY_START)),
            metrics: vec![
                frame_metric("A", &["RUNNABLE"]),
                serde_json::json!({
                    "frameName": "B",
                    "type": "",
                    "threadStates": ["RUNNABLE"],
                }),
            ],
            status: 400,
            code: "ValidationException",
            message: "1 validation error detected: Value '' at 'frameMetrics.2.member.type' \
                      failed to satisfy constraint: Member must satisfy enum value set: \
                      [AggregatedRelativeTotalTime]"
                .to_string(),
        },
        RefusalCase {
            label: "one frame metric more than the service answers about",
            group,
            query: format!("?startTime={}&period=PT1H", iso(DAY_START)),
            metrics: (0..=MAX_FRAME_METRICS)
                .map(|index| frame_metric(&format!("Frame{index}"), &["RUNNABLE"]))
                .collect(),
            status: 400,
            code: "ValidationException",
            message: format!(
                "Value at 'frameMetrics' failed to satisfy constraint: Member must have \
                 length less than or equal to {MAX_FRAME_METRICS}"
            ),
        },
        RefusalCase {
            label: "one thread state more than a frame metric may name",
            group,
            query: format!("?startTime={}&period=PT1H", iso(DAY_START)),
            metrics: vec![
                frame_metric("A", &["RUNNABLE"]),
                serde_json::json!({
                    "frameName": "B",
                    "type": "AggregatedRelativeTotalTime",
                    "threadStates": (0..=MAX_THREAD_STATES)
                        .map(|index| format!("STATE_{index}"))
                        .collect::<Vec<String>>(),
                }),
            ],
            status: 400,
            code: "ValidationException",
            message: format!(
                "Value at 'frameMetrics.2.threadStates' failed to satisfy constraint: Member \
                 must have length less than or equal to {MAX_THREAD_STATES}"
            ),
        },
    ]
}

#[tokio::test]
async fn a_request_the_operation_cannot_report_on_is_refused() {
    let harness = Harness::new();
    let group = "frame-refusals";
    group_with_profile(
        &harness,
        group,
        document(serde_json::json!({ "A": { "RUNNABLE": 1 } })),
        DAY_START + 60,
        true,
    )
    .await;

    for case in refusal_cases(group) {
        let label = case.label;
        let answer = frame_metric_data(&harness, case.group, &case.query, &case.metrics).await;
        assert_eq!(
            answer.status, case.status,
            "case {label:?}: expected {}, got {} {}",
            case.status,
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_code(),
            case.code,
            "case {label:?}: expected {}, got {}",
            case.code,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_message(),
            case.message,
            "case {label:?}: expected {:?}, got {:?}",
            case.message,
            answer.error_message()
        );
    }

    // At the bound itself the request is answered, so the refusal above is about the
    // length and not about asking for many metrics at all.
    let at_the_bound: Vec<serde_json::Value> = (0..MAX_FRAME_METRICS)
        .map(|index| frame_metric(&format!("Frame{index}"), &["RUNNABLE"]))
        .collect();
    let answer = frame_metric_data(
        &harness,
        group,
        &format!("?startTime={}&period=PT1H", iso(DAY_START)),
        &at_the_bound,
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case \"as many frame metrics as the service answers about\": expected 200, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(
        datum_count(&answer),
        MAX_FRAME_METRICS,
        "case \"as many frame metrics as the service answers about\": expected one datum per \
         requested metric"
    );

    // Likewise at the thread-state bound: as many states as a metric may name is answered,
    // and the stored profile's one state is still what counts.
    let mut states: Vec<String> = vec!["RUNNABLE".to_string()];
    while states.len() < MAX_THREAD_STATES {
        states.push(format!("STATE_{}", states.len()));
    }
    let answer = frame_metric_data(
        &harness,
        group,
        &format!("?startTime={}&period=PT1H", iso(DAY_START)),
        &[serde_json::json!({
            "frameName": "A",
            "type": "AggregatedRelativeTotalTime",
            "threadStates": states,
        })],
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case \"as many thread states as a frame metric may name\": expected 200, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    let (_, values) = datum(&answer, 0);
    assert_value(
        &values,
        0,
        Some(1.0),
        "as many thread states as a frame metric may name",
    );
    assert!(
        values[1..].iter().all(|value| value.is_none()),
        "case \"as many thread states as a frame metric may name\": a step holding no profile \
         has no metric data, got {values:?}"
    );
}

/// One row of the share table: the call graph an agent profile records, the count its ROOT
/// frame records in the states asked about, and the frames a metric names with the count
/// each of them records in those same states.
struct ShareCase {
    label: &'static str,
    /// The root frame node: its own counts in the `counts` map an agent profile records a
    /// frame's counts in, and the frames it calls under `children`.
    callgraph: serde_json::Value,
    /// The root frame's own count in the thread states asked about — the denominator of
    /// every share of the row.
    root_count: f64,
    /// Each frame a metric names, with the count IT records in those states.
    frames: &'static [(&'static str, f64)],
    thread_states: &'static [&'static str],
}

/// The share table. Every row records its counts the way an agent profile does — a frame
/// states its own counts in `counts` and the frames it calls in `children` — and rows
/// differ along what the rule generalises over: how large the root's count is, how many
/// frames it calls, whether they partition it or leave time unattributed, how deep the
/// named frame sits, how many thread states the metric asks about, and whether the counts
/// are whole or fractional.
fn share_cases() -> Vec<ShareCase> {
    vec![
        ShareCase {
            label: "one frame of a sampled root",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 50 },
                "children": { "media.Transcoder.encode": { "counts": { "RUNNABLE": 20 } } }
            }),
            root_count: 50.0,
            frames: &[("media.Transcoder.encode", 20.0)],
            thread_states: &["RUNNABLE"],
        },
        ShareCase {
            label: "two frames that partition the root's count",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 60 },
                "children": {
                    "ledger.Posting.apply": { "counts": { "RUNNABLE": 45 } },
                    "ledger.Posting.audit": { "counts": { "RUNNABLE": 15 } }
                }
            }),
            root_count: 60.0,
            frames: &[("ledger.Posting.apply", 45.0), ("ledger.Posting.audit", 15.0)],
            thread_states: &["RUNNABLE"],
        },
        ShareCase {
            label: "a frame and the frame it calls are each relative to the root",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 100 },
                "children": {
                    "api.Handler.serve": {
                        "counts": { "RUNNABLE": 40 },
                        "children": { "db.Client.query": { "counts": { "RUNNABLE": 30 } } }
                    }
                }
            }),
            root_count: 100.0,
            frames: &[("api.Handler.serve", 40.0), ("db.Client.query", 30.0)],
            thread_states: &["RUNNABLE"],
        },
        ShareCase {
            label: "fractional counts",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 10 },
                "children": {
                    "report.Render.page": { "counts": { "RUNNABLE": 2.5 } },
                    "report.Render.chart": { "counts": { "RUNNABLE": 7.5 } }
                }
            }),
            root_count: 10.0,
            frames: &[("report.Render.page", 2.5), ("report.Render.chart", 7.5)],
            thread_states: &["RUNNABLE"],
        },
        ShareCase {
            label: "two thread states count on both sides of the share",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 8, "BLOCKED": 2 },
                "children": {
                    "cache.Loader.load": { "counts": { "RUNNABLE": 3, "BLOCKED": 1 } }
                }
            }),
            root_count: 10.0,
            frames: &[("cache.Loader.load", 4.0)],
            thread_states: &["RUNNABLE", "BLOCKED"],
        },
        ShareCase {
            label: "a root frame with time of its own beside the frames it calls",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 10 },
                "children": {
                    "net.Server.accept": { "counts": { "RUNNABLE": 3 } },
                    "net.Server.close": { "counts": { "RUNNABLE": 2 } }
                }
            }),
            root_count: 10.0,
            frames: &[("net.Server.accept", 3.0), ("net.Server.close", 2.0)],
            thread_states: &["RUNNABLE"],
        },
        ShareCase {
            label: "a large root and a frame that is a thousandth of it",
            callgraph: serde_json::json!({
                "counts": { "RUNNABLE": 1000 },
                "children": { "boot.Startup.init": { "counts": { "RUNNABLE": 1 } } }
            }),
            root_count: 1000.0,
            frames: &[("boot.Startup.init", 1.0)],
            thread_states: &["RUNNABLE"],
        },
    ]
}

/// `AggregatedRelativeTotalTime` is the named frame's own recorded count over the count
/// the profile's ROOT frame records, in the thread states the metric asks about — so no
/// frame's share exceeds the whole and the shares of the frames the root calls never
/// oversubscribe it.
#[tokio::test]
async fn a_frames_share_is_relative_to_the_root_frames_own_count() {
    let harness = Harness::new();

    for (index, case) in share_cases().into_iter().enumerate() {
        let label = case.label;
        let name = format!("frame-share-{index}");
        group_with_profile(
            &harness,
            &name,
            document(case.callgraph.clone()),
            DAY_START + 60,
            true,
        )
        .await;

        // One batch naming every frame of the row, so the shares are read off ONE series.
        let metrics: Vec<serde_json::Value> = case
            .frames
            .iter()
            .map(|(frame_name, _)| frame_metric(frame_name, case.thread_states))
            .collect();
        let answer = frame_metric_data(
            &harness,
            &name,
            &format!(
                "?startTime={}&endTime={}&targetResolution=PT1H",
                iso(DAY_START),
                iso(DAY_START + HOUR)
            ),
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

        let mut shares = 0.0f64;
        for (position, (frame_name, count)) in case.frames.iter().enumerate() {
            let (metric, values) = datum(&answer, position);
            assert_eq!(
                metric, metrics[position],
                "case {label:?}: the datum must name the metric it was asked for, got {metric:?}"
            );
            let expected = count / case.root_count;
            assert_value(
                &values,
                0,
                Some(expected),
                &format!("{label}: {frame_name}"),
            );
            let share = values[0].unwrap_or_else(|| {
                panic!("case {label:?}: {frame_name} must carry a share, got {values:?}")
            });
            assert!(
                share <= 1.0 + TOLERANCE,
                "case {label:?}: {frame_name} cannot exceed the root frame it is relative to, \
                 got {share}"
            );
            shares += share;
        }
        assert!(
            shares <= 1.0 + TOLERANCE,
            "case {label:?}: the shares of the frames the root calls cannot oversubscribe it, \
             got {shares}"
        );
    }
}

/// The window of `step` seconds, aligned to UTC, that holds `at`.
///
/// `pub(crate)` so every suite that predicts where an aggregation window begins reads the
/// alignment rule the one way, beside the one [`series_steps`] predictor.
pub(crate) fn window_start(at: i64, step: i64) -> i64 {
    at.div_euclid(step) * step
}

/// One row of the step-span table: the resolution asked for and how long the period is.
struct SpanCase {
    label: &'static str,
    resolution: &'static str,
    /// The reported resolution's length in seconds.
    step: i64,
    /// The period's length in seconds.
    length: i64,
}

/// The step-span table. Rows differ along the resolution (each of the three the model's
/// `AggregationPeriod` declares), the period's length in steps (one, a handful, the
/// longest the operation reports over, a length that is not a whole number of steps, and a
/// length shorter than one step) and whether its end sits on a window boundary.
fn span_cases() -> Vec<SpanCase> {
    vec![
        SpanCase {
            label: "a twenty-minute period aligned to five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            length: 20 * 60,
        },
        SpanCase {
            label: "an hour of five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            length: HOUR,
        },
        SpanCase {
            label: "the longest period of five-minute steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            length: DAY,
        },
        SpanCase {
            label: "one five-minute step",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            length: FIVE_MINUTES,
        },
        SpanCase {
            label: "a period shorter than one step",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            length: 1,
        },
        SpanCase {
            label: "a period that is not a whole number of steps",
            resolution: "PT5M",
            step: FIVE_MINUTES,
            length: 17 * 60,
        },
        SpanCase {
            label: "one hourly step",
            resolution: "PT1H",
            step: HOUR,
            length: HOUR,
        },
        SpanCase {
            label: "a day of hourly steps",
            resolution: "PT1H",
            step: HOUR,
            length: DAY,
        },
        SpanCase {
            label: "one daily step",
            resolution: "P1D",
            step: DAY,
            length: DAY,
        },
    ]
}

/// The series reports one step per aggregation window from the window `startTime` falls in
/// through the window `endTime` falls in, each one step past the one before it — the series
/// carrying both bounds of the period.
#[tokio::test]
async fn the_series_steps_through_every_window_the_period_reaches() {
    let harness = Harness::new();
    let name = "frame-span";
    group_with_profile(
        &harness,
        name,
        document(serde_json::json!({ "A": { "RUNNABLE": 1 } })),
        DAY_START + 60,
        true,
    )
    .await;

    for case in span_cases() {
        let label = case.label;
        let end = DAY_START + case.length;
        let answer = frame_metric_data(
            &harness,
            name,
            &format!(
                "?startTime={}&endTime={}&targetResolution={}",
                iso(DAY_START),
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

        let times = end_times(&answer);
        // One step per window from the one the period's start falls in through the one its
        // end falls in, each reported as the instant it begins.
        let expected: Vec<i64> = series_steps(DAY_START, end, case.step);
        assert_eq!(
            times, expected,
            "case {label:?}: expected the windows {expected:?}, got {times:?}"
        );
        let gaps: Vec<i64> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            gaps.iter().all(|gap| *gap == case.step),
            "case {label:?}: every step must be {} seconds past the one before it, got \
             {gaps:?}",
            case.step
        );
        let (_, values) = datum(&answer, 0);
        assert_eq!(
            values.len(),
            times.len(),
            "case {label:?}: expected one position per step, got {} for {}: {values:?}",
            values.len(),
            times.len()
        );
    }
}

/// The window a period ENDS part-way through is the window its end FALLS IN, so it opens
/// the series' LAST step: the series carries both bounds of the period, so a period of
/// twelve whole five-minute windows that ends part-way through the thirteenth reports
/// thirteen steps, the last of them that part window. Each step carries ITS own data.
#[tokio::test]
async fn the_window_the_period_ends_inside_opens_the_last_step() {
    let harness = Harness::new();
    let name = "frame-last-step";
    // A period whose end sits part-way through a five-minute window, with the group's one
    // profile received inside the last window the period holds WHOLE.
    let start = DAY_START + 100;
    let end = start + HOUR;
    let part_window = window_start(end, FIVE_MINUTES);
    assert!(
        part_window < end,
        "the case needs an end part-way through its window, got {part_window} and {end}"
    );
    let last_whole = part_window - FIVE_MINUTES;
    group_with_profile(
        &harness,
        name,
        document(serde_json::json!({ "A": { "RUNNABLE": 4 }, "B": { "RUNNABLE": 1 } })),
        last_whole + 30,
        true,
    )
    .await;

    let answer = frame_metric_data(
        &harness,
        name,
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
    let times = end_times(&answer);
    assert_eq!(
        times.len(),
        usize::try_from(HOUR / FIVE_MINUTES + 1).expect("thirteen steps"),
        "an hour-long period holds its twelve whole five-minute windows and the window its \
         end falls in, so thirteen steps are reported, got {times:?}"
    );
    assert_eq!(
        times.last().copied(),
        Some(part_window),
        "the last step must be the window the period's end falls in, got {times:?}"
    );
    let (_, values) = datum(&answer, 0);
    assert_eq!(
        values.len(),
        times.len(),
        "expected one value position per step, got {} for {}: {values:?}",
        values.len(),
        times.len()
    );
    let holding = times
        .iter()
        .position(|at| *at == last_whole)
        .unwrap_or_else(|| panic!("the window holding the profile must be a step, got {times:?}"));
    assert_value(&values, holding, Some(0.8), "the window holding the profile");
    assert!(
        values
            .iter()
            .enumerate()
            .all(|(index, value)| index == holding || value.is_none()),
        "no other step holds a profile, got {values:?}"
    );
}
