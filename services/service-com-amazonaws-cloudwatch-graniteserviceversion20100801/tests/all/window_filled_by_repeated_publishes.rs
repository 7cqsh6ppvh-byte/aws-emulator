// SPDX-License-Identifier: CC0-1.0

//! A window FILLED AGAIN by a later publish, read back end to end over the wire.
//!
//! ONE rule, asserted over a table: **a publish ADDS its observations to the series it names, so
//! the datapoints a window holds are every observation ever published into it — a later publish
//! into a window an earlier one already filled leaves BOTH sets of observations there.**
//! "Publishes metric data to Amazon CloudWatch. CloudWatch associates the data with the specified
//! metric. If the specified metric does not exist, CloudWatch creates the metric."
//! (`smithy_query(query="operation",operation="PutMetricData")`), and a datapoint "encapsulates
//! the statistical data that CloudWatch computes from metric data"
//! (`smithy_query(query="shape",shape="Datapoint")`) — so after every pass the window's
//! `SampleCount` is "the number of metric values that contributed to the aggregate value of this
//! data point", which is everything published into it so far, its `Sum` their total and its
//! `Minimum`/`Maximum` the extremes of their union; a percentile a read asks for is taken over
//! that union too. A store that REPLACED the window with the newest publish, or that dropped a
//! publish stamped in a window it already held, fails every pass after the first.
//!
//! Why it matters beyond one call: a client that backfills a component's latency series publishes
//! a window at a time and often the same window twice, as readings that belong to it arrive late.
//! What it then reads back — and what an alarm over the series is graded from — is the fold of
//! everything published, so a window that forgot a pass hides exactly the readings the backfill
//! was for.
//!
//! The rows differ along what the rule generalises over: the publication form each pass carries
//! its observations in (a datum per occurrence, one `Values`/`Counts` histogram, one
//! `StatisticValues` set), whether the passes of a row use the same form or different ones, how
//! many passes fill the window (two and three), whether a pass repeats the observations of the one
//! before it, and the storage class the series is published at together with the period the read
//! asks for (high resolution read at 30 seconds, regular resolution read at a minute).
//!
//! Nothing here waits on the clock: every instant asserted is computed from the time stamps the
//! publishes carried, so no row's outcome depends on how fast the host runs.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, now_secs, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/BackfilledLatency";

/// The dimension naming the component each reading covers.
const DIMENSION_NAME: &str = "Operation";
const DIMENSION_VALUE: &str = "ProcessFrame";

/// The unit every observation carries: a latency reading is milliseconds, one of the values
/// `StandardUnit` enumerates (`smithy_query(query="shape",shape="StandardUnit")`).
const UNIT: &str = "Milliseconds";

/// The grid the base instant sits on, so the window every row reads opens exactly at it whatever
/// period the row asks for.
const GRID: f64 = 300.0;

/// How far back the window sits, in minutes: behind the clock, and inside the tier a sub-minute
/// period is served from ("Data points with a period of less than 60 seconds are available for 3
/// hours", `GetMetricStatisticsInput$Period`).
const DISPLACEMENT_MINUTES: f64 = 10.0;

/// Where inside the window the observations of a pass are stamped, in seconds: every offset inside
/// the first half-minute, so the high-resolution rows fold into one 30-second bucket as well.
const OFFSETS: [f64; 3] = [3.0, 11.0, 19.0];

/// One observation: the value, and how many times it occurred.
type Observation = (f64, u32);

/// How a pass carries its observations — the three forms `MetricDatum` offers for the same
/// occurrences (`smithy_query(query="shape",shape="MetricDatum")`).
#[derive(Debug, Clone, Copy)]
enum Form {
    /// One `Value` datum per occurrence.
    Each,
    /// One datum carrying `Values` and the `Counts` beside them.
    Histogram,
    /// One datum carrying the `StatisticValues` set those occurrences fold to.
    StatisticSet,
}

impl Form {
    /// How a case names this form.
    fn name(self) -> &'static str {
        match self {
            Self::Each => "a datum per occurrence",
            Self::Histogram => "a Values/Counts histogram",
            Self::StatisticSet => "a StatisticValues set",
        }
    }
}

/// The `(SampleCount, Sum, Minimum, Maximum)` a set of observations folds to.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Aggregate {
    sample_count: f64,
    sum: f64,
    minimum: f64,
    maximum: f64,
}

/// The aggregate `observations` fold to: the occurrences counted, their total, and the extremes of
/// the values that occurred.
fn folded(observations: &[Observation]) -> Aggregate {
    let mut fold = Aggregate {
        sample_count: 0.0,
        sum: 0.0,
        minimum: f64::INFINITY,
        maximum: f64::NEG_INFINITY,
    };
    for (value, count) in observations {
        let count = f64::from(*count);
        fold.sample_count += count;
        fold.sum += value * count;
        fold.minimum = fold.minimum.min(*value);
        fold.maximum = fold.maximum.max(*value);
    }
    fold
}

/// One pass of a row: the form it publishes in and the observations it carries.
type Pass = (Form, &'static [Observation]);

/// One row of the table: the storage class the series is published at, the period the read asks
/// for, and the passes that fill the one window.
struct Row {
    case: &'static str,
    resolution: i64,
    period: i64,
    passes: &'static [Pass],
}

/// The table: the publication forms, the pass counts and the two storage classes the rule holds
/// over.
const ROWS: &[Row] = &[
    Row {
        case: "two high-resolution backfills, a datum per occurrence",
        resolution: 1,
        period: 30,
        passes: &[
            (Form::Each, &[(12_000.0, 1), (14_000.0, 1), (19_500.0, 1)]),
            (Form::Each, &[(18_000.0, 1), (21_000.0, 2)]),
        ],
    },
    Row {
        case: "two regular-resolution backfills of one histogram window",
        resolution: 60,
        period: 60,
        passes: &[
            (Form::Histogram, &[(1_200.0, 10), (1_500.0, 2)]),
            (Form::Histogram, &[(16_000.0, 3)]),
        ],
    },
    Row {
        case: "three passes, each in a different publication form",
        resolution: 60,
        period: 60,
        passes: &[
            (Form::Each, &[(900.0, 1)]),
            (Form::Histogram, &[(950.0, 4), (1_000.0, 1)]),
            (Form::StatisticSet, &[(2_000.0, 1), (6_000.0, 1)]),
        ],
    },
    Row {
        case: "a high-resolution datum added to a window a statistic set filled",
        resolution: 1,
        period: 30,
        passes: &[
            (Form::StatisticSet, &[(5_000.0, 2), (5_000.0, 1)]),
            (Form::Each, &[(25_000.0, 1)]),
        ],
    },
    Row {
        case: "the very same observations published a second time",
        resolution: 60,
        period: 60,
        passes: &[
            (Form::Histogram, &[(3_000.0, 5)]),
            (Form::Histogram, &[(3_000.0, 5)]),
        ],
    },
];

/// The minute-aligned instant every row publishes into and reads over.
fn base_window() -> f64 {
    (now_secs() / GRID).floor() * GRID - DISPLACEMENT_MINUTES * MINUTE
}

/// One datum of `metric`, stamped at the `index`th offset inside `base` and carrying
/// `observations` as its own members.
fn datum(
    metric: &str,
    base: f64,
    resolution: i64,
    index: usize,
    observations: &Value,
) -> Value {
    let mut datum = json!({
        "MetricName": metric,
        "Dimensions": [{"Name": DIMENSION_NAME, "Value": DIMENSION_VALUE}],
        "Unit": UNIT,
        "StorageResolution": resolution,
        "Timestamp": base + OFFSETS[index % OFFSETS.len()],
    });
    for (member, value) in observations.as_object().cloned().unwrap_or_default() {
        datum[member] = value;
    }
    datum
}

/// The `MetricData` list one pass publishes: `observations` carried in `form`.
fn pass_data(
    form: Form,
    metric: &str,
    base: f64,
    resolution: i64,
    observations: &[Observation],
) -> Vec<Value> {
    match form {
        Form::Each => {
            let mut data = Vec::new();
            for (index, (value, count)) in observations.iter().enumerate() {
                for _ in 0..*count {
                    data.push(datum(
                        metric,
                        base,
                        resolution,
                        index,
                        &json!({"Value": value}),
                    ));
                }
            }
            data
        }
        Form::Histogram => {
            let values: Vec<f64> = observations.iter().map(|(value, _)| *value).collect();
            let counts: Vec<f64> = observations
                .iter()
                .map(|(_, count)| f64::from(*count))
                .collect();
            vec![datum(
                metric,
                base,
                resolution,
                0,
                &json!({"Values": values, "Counts": counts}),
            )]
        }
        Form::StatisticSet => {
            let fold = folded(observations);
            vec![datum(
                metric,
                base,
                resolution,
                0,
                &json!({"StatisticValues": {
                    "SampleCount": fold.sample_count,
                    "Sum": fold.sum,
                    "Minimum": fold.minimum,
                    "Maximum": fold.maximum,
                }}),
            )]
        }
    }
}

/// What `GetMetricStatistics` answers for the window at `base`, folded over the datapoints it
/// reports: the occurrences counted, their total and the extremes — beside the body itself, so an
/// assertion can name what the read said.
async fn window_fold(
    router: &MultiServiceRouter,
    metric: &str,
    base: f64,
    period: i64,
) -> (Aggregate, Value) {
    let body = ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [{"Name": DIMENSION_NAME, "Value": DIMENSION_VALUE}],
            "StartTime": base,
            "EndTime": base + MINUTE,
            "Period": period,
            "Statistics": ["SampleCount", "Sum", "Minimum", "Maximum"],
        }),
    )
    .await;
    let mut fold = Aggregate {
        sample_count: 0.0,
        sum: 0.0,
        minimum: f64::INFINITY,
        maximum: f64::NEG_INFINITY,
    };
    for point in body["Datapoints"].as_array().cloned().unwrap_or_default() {
        let number = |member: &str| point.get(member).and_then(Value::as_f64).unwrap_or_default();
        fold.sample_count += number("SampleCount");
        fold.sum += number("Sum");
        fold.minimum = fold.minimum.min(number("Minimum"));
        fold.maximum = fold.maximum.max(number("Maximum"));
    }
    (fold, body)
}

/// RULE: every pass ADDS its observations to the window, so the fold a read answers is the fold of
/// everything published into it so far.
#[tokio::test]
async fn a_later_publish_adds_to_the_window_an_earlier_one_filled() {
    let router = build_router();
    let base = base_window();

    for (index, row) in ROWS.iter().enumerate() {
        let metric = format!("Latency{index}");
        let mut published: Vec<Observation> = Vec::new();
        for (pass, (form, observations)) in row.passes.iter().enumerate() {
            let data = pass_data(*form, &metric, base, row.resolution, observations);
            ok(
                &router,
                "PutMetricData",
                &json!({"Namespace": NAMESPACE, "MetricData": data}),
            )
            .await;
            published.extend_from_slice(observations);

            let expected = folded(&published);
            let (got, body) = window_fold(&router, &metric, base, row.period).await;
            assert_eq!(
                got,
                expected,
                "case {:?}: after pass {} of {} ({}), expected the window to hold every \
                 observation published into it so far and fold to {expected:?}, got {got:?} \
                 from {body}",
                row.case,
                pass + 1,
                row.passes.len(),
                form.name(),
            );
        }
    }
}

/// The percentiles the second test reads, each a value `ExtendedStatistics` takes ("The percentile
/// statistic for the data point", `smithy_query(query="shape",shape="Datapoint")`), and each one a
/// pass of higher readings has to move.
const PERCENTILES: [&str; 3] = ["p50", "p90", "p99"];

/// The readings the first pass publishes, one occurrence each.
const FIRST_PASS: [f64; 10] = [
    1_000.0, 1_100.0, 1_200.0, 1_300.0, 1_400.0, 1_500.0, 1_600.0, 1_700.0, 1_800.0, 1_900.0,
];

/// The reading the second pass publishes into the SAME window, ten times over: well above every
/// reading of the first pass, so a percentile taken over the union cannot stay where it was.
const SECOND_PASS_VALUE: f64 = 20_000.0;
const SECOND_PASS_OCCURRENCES: u32 = 10;

/// The percentile `name` of the window at `base`, as `GetMetricStatistics` reports it — read on
/// its own, since "you must specify either Statistics or ExtendedStatistics, but not both"
/// (`GetMetricStatisticsInput$ExtendedStatistics`).
async fn window_percentile(
    router: &MultiServiceRouter,
    metric: &str,
    base: f64,
    name: &str,
) -> Option<f64> {
    let body = ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [{"Name": DIMENSION_NAME, "Value": DIMENSION_VALUE}],
            "StartTime": base,
            "EndTime": base + MINUTE,
            "Period": 60,
            "ExtendedStatistics": [name],
        }),
    )
    .await;
    body["Datapoints"]
        .as_array()
        .and_then(|points| points.first().cloned())
        .and_then(|point| point.pointer(&format!("/ExtendedStatistics/{name}")).and_then(Value::as_f64))
}

/// RULE, its percentile half: a percentile is computed over the observations the window HOLDS, so
/// a pass that adds higher readings to a window already filled moves every percentile of it up,
/// and none of them past the highest reading published.
#[tokio::test]
async fn a_percentile_is_taken_over_every_observation_the_window_holds() {
    let router = build_router();
    let base = base_window();
    let metric = "PercentileLatency";

    let first: Vec<Observation> = FIRST_PASS.iter().map(|value| (*value, 1)).collect();
    ok(
        &router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": pass_data(Form::Each, metric, base, 60, &first),
        }),
    )
    .await;
    let mut before = Vec::new();
    for name in PERCENTILES {
        let got = window_percentile(&router, metric, base, name).await;
        assert!(
            got.is_some_and(|value| (FIRST_PASS[0]..=FIRST_PASS[FIRST_PASS.len() - 1])
                .contains(&value)),
            "case {name:?} over the first pass: expected a percentile inside the readings \
             published ({:?}..={:?}), got {got:?}",
            FIRST_PASS[0],
            FIRST_PASS[FIRST_PASS.len() - 1],
        );
        before.push((name, got.unwrap_or_default()));
    }

    // The second pass fills the SAME window with readings an order of magnitude higher.
    ok(
        &router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": pass_data(
                Form::Each,
                metric,
                base,
                60,
                &[(SECOND_PASS_VALUE, SECOND_PASS_OCCURRENCES)],
            ),
        }),
    )
    .await;

    // Both passes are in the window, which is what the percentiles below are taken over.
    let published: Vec<Observation> = first
        .iter()
        .copied()
        .chain([(SECOND_PASS_VALUE, SECOND_PASS_OCCURRENCES)])
        .collect();
    let (got, body) = window_fold(&router, metric, base, 60).await;
    assert_eq!(
        got,
        folded(&published),
        "case \"both passes\": expected the window to fold to {:?}, got {got:?} from {body}",
        folded(&published),
    );

    for (name, was) in before {
        let now = window_percentile(&router, metric, base, name).await;
        assert!(
            now.is_some_and(|value| value > was && value <= SECOND_PASS_VALUE),
            "case {name:?} over both passes: expected a percentile above the {was} of the first \
             pass alone and no higher than the {SECOND_PASS_VALUE} just published, got {now:?}"
        );
    }
}
