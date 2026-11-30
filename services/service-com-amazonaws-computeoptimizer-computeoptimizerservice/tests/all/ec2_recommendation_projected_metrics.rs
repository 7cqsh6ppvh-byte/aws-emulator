// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `GetEC2RecommendationProjectedMetrics`.
//!
//! Every assertion drives the service the way a client does — an awsJson1_0 `POST /` through
//! the same `MultiServiceRouter` the emulator binary mounts — so a response that is not
//! computed from persisted state fails here.
//!
//! The instances Compute Optimizer projects for are the ones the account RUNS: Amazon EC2's own
//! inventory, with the utilization published for each of them. No operation of THIS API creates
//! either, so the fixtures below put each instance in the store that owns it and the utilization
//! in the metric store its publisher writes to, and then read the projection back only over the
//! wire. What is asserted is the RULE the read follows, over a table of inputs rather than one
//! recorded call:
//!
//! * the series spans the requested window at the requested granularity — one data point per
//!   period that begins inside it;
//! * each metric is projected onto each recommended instance type: a metric measured as a
//!   percentage of a resource the instance type sizes (its vCPUs, its memory) scales by the
//!   ratio of the two types' capacities for THAT resource — the capacities Amazon EC2 publishes
//!   for the two types — and cannot pass 100, and those two are the only metrics this action
//!   reports a series for: an observation of the workload's own traffic is projected by no
//!   option;
//! * `stat` selects which observed statistic is projected, and the CPU vendor architecture
//!   preference selects which candidates are projected at all;
//! * an instance whose own type carries its workload is one the analysis would not move, so it
//!   has no option and nothing to project;
//! * an instance this endpoint holds no analysis of has no projection either, which is a
//!   successful empty list rather than a failure.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state::{
    CPU_ARCHITECTURE_AWS_ARM64, CPU_ARCHITECTURE_CURRENT, MAX_PROJECTED_METRIC_DATA_POINTS,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, call_in_region, emulator_with_engine, error_code, make_analysis_due, opt_in,
    record_analysed_instances, AnalysedInstanceSpec, ACCOUNT,
};

/// The region the harness signs for, and so the regional endpoint every call below addresses
/// unless it names another.
const REGION: &str = "us-east-1";

/// The first data point every window below asks for, in epoch seconds.
const WINDOW_START: i64 = 1_761_000_000;

/// The `MetricName`s measured as a percentage of a resource the instance TYPE sizes.
const CPU: &str = "Cpu";
/// See [`CPU`].
const MEMORY: &str = "Memory";

/// The percentage scale a utilization metric is measured on.
const PERCENTAGE: f64 = 100.0;

/// How long a wire condition is waited for, and how often it is looked at: generous, because
/// what is waited for is a CONDITION the service's own clock makes true and not a span of the
/// wall clock.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// An EC2 instance ARN in `region`: `arn:aws:ec2:<region>:<account>:instance/<id>`
/// (`GetEC2RecommendationProjectedMetrics$instanceArn`).
fn instance_arn(region: &str, account_id: &str, instance_id: &str) -> String {
    format!("arn:aws:ec2:{region}:{account_id}:instance/{instance_id}")
}

/// What the Amazon EC2 catalog publishes about one instance type: its vCPUs and its memory in
/// GiB — the capacities a projection scales a percentage by, read from the service that
/// publishes instance types.
#[allow(clippy::cast_precision_loss)]
fn published(instance_type: &str) -> (f64, f64) {
    let record = ec2::state::instance_type_record(instance_type)
        .unwrap_or_else(|| panic!("Amazon EC2 publishes the instance type {instance_type}"));
    (
        f64::from(record.default_vcpus),
        record.memory_mib as f64 / 1_024.0,
    )
}

/// One instance the account runs, as this suite declares it: the type Amazon EC2 holds for it
/// and the utilization published for it, under each statistic.
struct Analysed {
    /// The instance id.
    instance_id: &'static str,
    /// The type it runs.
    instance_type: &'static str,
    /// The peak and the average percentage of its vCPUs the workload used.
    cpu: (f64, f64),
    /// The same for its memory, or `None` for an instance nothing published a memory series
    /// for.
    memory: Option<(f64, f64)>,
    /// A COUNT series published for it, as `(the MetricName it is reported as, the per-second
    /// rate)` — a measurement of the workload's own traffic, which the instance type does not
    /// size.
    traffic: Option<(&'static str, f64)>,
}

/// The ids of the instances [`corpus`] puts in the Amazon EC2 inventory.
const SIZED_DOWN: &str = "i-0b1b2c3d4e5f70001";
const MEMORY_BOUND: &str = "i-0b1b2c3d4e5f70002";
const NEARLY_IDLE: &str = "i-0b1b2c3d4e5f70003";
const NOT_MOVED: &str = "i-0b1b2c3d4e5f70005";
const SIZED_UP: &str = "i-0b1b2c3d4e5f70007";

/// The instances every fixture below reads: workloads that leave most of a large instance
/// unused, one bound by its memory, one nearly idle on a very large instance, one its own type
/// already carries (so the analysis would move it nowhere) and one that needs more than its type
/// provides. Two publish a measurement of the workload's own traffic beside the two the instance
/// type sizes.
fn corpus() -> Vec<Analysed> {
    vec![
        Analysed {
            instance_id: SIZED_DOWN,
            instance_type: "c5.4xlarge",
            cpu: (20.0, 11.0),
            memory: Some((30.0, 30.0)),
            traffic: Some(("NETWORK_IN_BYTES_PER_SECOND", 4_096.0)),
        },
        Analysed {
            instance_id: MEMORY_BOUND,
            instance_type: "r5.2xlarge",
            cpu: (10.0, 10.0),
            memory: Some((70.0, 70.0)),
            traffic: None,
        },
        Analysed {
            instance_id: NEARLY_IDLE,
            instance_type: "r5.12xlarge",
            cpu: (3.0, 3.0),
            memory: Some((3.0, 3.0)),
            traffic: Some(("NETWORK_PACKETS_IN_PER_SECOND", 2_048.0)),
        },
        Analysed {
            instance_id: NOT_MOVED,
            instance_type: "m5.large",
            cpu: (58.0, 58.0),
            memory: Some((60.0, 60.0)),
            traffic: None,
        },
        Analysed {
            instance_id: SIZED_UP,
            instance_type: "c5.9xlarge",
            cpu: (60.0, 60.0),
            memory: Some((98.0, 98.0)),
            traffic: None,
        },
    ]
}

impl Analysed {
    /// The spec [`record_analysed_instances`] puts in the stores that own it.
    fn spec(&self) -> AnalysedInstanceSpec {
        let mut spec = AnalysedInstanceSpec::new(self.instance_id, self.instance_type)
            .observing(CPU, self.cpu.0, self.cpu.1);
        if let Some((peak, average)) = self.memory {
            spec = spec.observing(MEMORY, peak, average);
        }
        if let Some((metric_name, rate)) = self.traffic {
            spec = spec.observing_rate(metric_name, rate);
        }
        spec
    }

    /// The utilization published for the resource `metric_name` measures under `statistic`, or
    /// `None` where nothing published that series.
    fn observed(&self, metric_name: &str, statistic: &str) -> Option<f64> {
        let (peak, average) = if metric_name == MEMORY {
            self.memory?
        } else {
            self.cpu
        };
        Some(if statistic == "Average" { average } else { peak })
    }

    /// What `metric_name` is projected to read once the workload runs on `instance_type`: the
    /// same absolute usage over the capacity THAT type provides of the resource the metric
    /// measures, and no percentage can pass 100.
    fn projected(&self, metric_name: &str, statistic: &str, instance_type: &str) -> f64 {
        let observed = self
            .observed(metric_name, statistic)
            .unwrap_or_else(|| panic!("{} published a {metric_name} series", self.instance_id));
        let (from_vcpus, from_memory) = published(self.instance_type);
        let (to_vcpus, to_memory) = published(instance_type);
        let (from, to) = if metric_name == MEMORY {
            (from_memory, to_memory)
        } else {
            (from_vcpus, to_vcpus)
        };
        round_hundredths((observed * from / to).clamp(0.0, PERCENTAGE))
    }
}

/// Two decimal places, the precision every percentage of this service is reported to.
fn round_hundredths(value: f64) -> f64 {
    (value * PERCENTAGE).round() / PERCENTAGE
}

/// The analysed instance of the corpus with this id.
fn analysed_instance(instance_id: &str) -> Analysed {
    corpus()
        .into_iter()
        .find(|instance| instance.instance_id == instance_id)
        .unwrap_or_else(|| panic!("the corpus holds no instance {instance_id}"))
}

/// Opt the account in and make the analysis its enrollment starts DUE — the gate every
/// recommendation reader of this service applies. The stored enrollment instant is moved back
/// a span ([`make_analysis_due`]) rather than waited out, so the condition holds however fast
/// or loaded the host is.
async fn analysed(router: &MultiServiceRouter, engine: &Arc<engine::InMemoryEngine>) {
    opt_in(router).await;
    make_analysis_due(engine);
}

/// An emulator whose account is opted in, whose analysis is due and whose Amazon EC2 inventory
/// holds [`corpus`] with the utilization published for it.
async fn emulator_with_corpus() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = emulator_with_engine();
    let specs: Vec<AnalysedInstanceSpec> =
        corpus().iter().map(|instance| instance.spec()).collect();
    record_analysed_instances(&engine, &specs);
    analysed(&router, &engine).await;
    (router, engine)
}

/// A request for one instance over one window.
fn request(instance_id: &str, stat: &str, period: i64, start: i64, end: i64) -> Value {
    json!({
        "instanceArn": instance_arn(REGION, ACCOUNT, instance_id),
        "stat": stat,
        "period": period,
        "startTime": start,
        "endTime": end,
    })
}

/// Read, asserting the call was accepted.
async fn projected(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let (status, response) = call(
        router,
        "GetEC2RecommendationProjectedMetrics",
        body.clone(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {body}, got {status}: {response}"
    );
    response
}

/// The options a response reports.
fn options_of(case: &str, response: &Value) -> Vec<Value> {
    response["recommendedOptionProjectedMetrics"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list, got {response}"))
        .clone()
}

/// The top-ranked option a response reports, asserting there is one.
fn top_option(case: &str, response: &Value) -> Value {
    options_of(case, response)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an option, got {response}"))
}

/// The instance type one option recommends.
fn recommended_type(option: &Value) -> String {
    option["recommendedInstanceType"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The `CpuVendorArchitecture` an instance type runs under: `AWS_ARM64` for a Graviton
/// (`arm64`) type, `CURRENT` for every other.
fn architecture_of(instance_type: &str) -> &'static str {
    let record = ec2::state::instance_type_record(instance_type)
        .unwrap_or_else(|| panic!("Amazon EC2 publishes the instance type {instance_type}"));
    if record.architecture.starts_with("arm64") {
        CPU_ARCHITECTURE_AWS_ARM64
    } else {
        CPU_ARCHITECTURE_CURRENT
    }
}

/// The projected series of one metric name, or `None` when the option reports none.
fn series(option: &Value, name: &str) -> Option<Value> {
    option["projectedMetrics"]
        .as_array()?
        .iter()
        .find(|metric| metric["name"] == json!(name))
        .cloned()
}

/// The metric names an option reports, in the order reported.
fn reported_names(option: &Value) -> Vec<String> {
    option["projectedMetrics"]
        .as_array()
        .map(|metrics| {
            metrics
                .iter()
                .map(|metric| metric["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The values of one projected series.
fn values_of(case: &str, reported: &Value) -> Vec<f64> {
    reported["values"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a list of values, got {reported}"))
        .iter()
        .map(|value| value.as_f64().unwrap_or(f64::NAN))
        .collect()
}

/// Two metric values agree when they agree to the hundredth the service rounds to.
fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

/// The series reported over `[start, end)` at a `period`-second granularity carries one data
/// point per period that BEGINS inside the window, the first at `startTime`, and one value
/// per timestamp. Each row differs along the granularity, the window length, and whether the
/// window divides into whole periods.
#[tokio::test]
async fn the_series_spans_the_requested_window_at_the_requested_granularity() {
    let (router, _engine) = emulator_with_corpus().await;
    let instance = analysed_instance(SIZED_DOWN);

    // (case, period in seconds, window length in seconds, the data points expected)
    let rows: Vec<(&str, i64, i64, usize)> = vec![
        ("one hour at an hourly granularity", 3_600, 3_600, 1),
        ("four hours of hourly points", 3_600, 4 * 3_600, 4),
        ("an hour of five-minute points", 300, 3_600, 12),
        ("a window shorter than one period", 600, 599, 1),
        ("a window that is not whole periods", 60, 90, 2),
        ("a fortnight of daily points", 86_400, 14 * 86_400, 14),
        (
            "the most data points one response carries",
            60,
            60 * MAX_PROJECTED_METRIC_DATA_POINTS as i64,
            MAX_PROJECTED_METRIC_DATA_POINTS,
        ),
    ];

    for (case, period, length, points) in rows {
        let response = projected(
            &router,
            case,
            request(
                SIZED_DOWN,
                "Maximum",
                period,
                WINDOW_START,
                WINDOW_START + length,
            ),
        )
        .await;
        let option = top_option(case, &response);
        let cpu = series(&option, CPU)
            .unwrap_or_else(|| panic!("case {case:?}: a projected Cpu series, got {option}"));
        let timestamps = cpu["timestamps"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: a list of timestamps, got {cpu}"));
        assert_eq!(
            timestamps.len(),
            points,
            "case {case:?}: expected {points} data points, got {}",
            timestamps.len()
        );
        let expected: Vec<f64> = (0..points)
            .map(|index| (WINDOW_START + period * index as i64) as f64)
            .collect();
        let reported: Vec<f64> = timestamps
            .iter()
            .map(|at| at.as_f64().unwrap_or(f64::NAN))
            .collect();
        assert!(
            reported
                .iter()
                .zip(&expected)
                .all(|(actual, wanted)| close(*actual, *wanted)),
            "case {case:?}: expected data points every {period}s from {WINDOW_START}, \
             got {reported:?}"
        );
        assert!(
            reported.last() < Some(&((WINDOW_START + length) as f64)),
            "case {case:?}: every data point begins inside the window, got {reported:?}"
        );
        let values = values_of(case, &cpu);
        assert_eq!(
            values.len(),
            timestamps.len(),
            "case {case:?}: one value per timestamp, got {cpu}"
        );
        // The analysis folded ONE figure per metric and statistic out of the published window,
        // so every data point carries the same projected value.
        let wanted = instance.projected(CPU, "Maximum", &recommended_type(&option));
        assert!(
            values.iter().all(|value| close(*value, wanted)),
            "case {case:?}: expected the observed CPU over the option's own vCPUs ({wanted}), \
             got {cpu}"
        );
    }
}

/// The projection rule: a metric measured as a percentage of a resource the instance type
/// sizes scales by the ratio of the two types' capacities for THAT resource. Each row differs
/// along the direction and the size of the capacity change, and along which of the two
/// resources the workload is bound by.
#[tokio::test]
async fn each_metric_is_projected_onto_the_recommended_instance_type() {
    let (router, _engine) = emulator_with_corpus().await;

    // (case, instance, the statistic asked for)
    let rows: Vec<(&str, &str, &str)> = vec![
        ("a workload that leaves most of its instance unused", SIZED_DOWN, "Maximum"),
        ("the same instance under the other statistic", SIZED_DOWN, "Average"),
        ("a workload bound by its memory", MEMORY_BOUND, "Maximum"),
        ("a nearly idle workload on a very large instance", NEARLY_IDLE, "Maximum"),
        ("a workload that needs more than its instance provides", SIZED_UP, "Maximum"),
    ];

    for (case, instance_id, stat) in rows {
        let instance = analysed_instance(instance_id);
        let response = projected(
            &router,
            case,
            request(
                instance_id,
                stat,
                3_600,
                WINDOW_START,
                WINDOW_START + 2 * 3_600,
            ),
        )
        .await;
        let options = options_of(case, &response);
        assert!(
            !options.is_empty(),
            "case {case:?}: expected an option to project onto, got {response}"
        );
        for (index, option) in options.iter().enumerate() {
            let instance_type = recommended_type(option);
            let case = format!("{case}/{instance_type}");
            // "The projected metric rank correlates to the recommendation option rank": the
            // top option is ranked 1.
            assert_eq!(
                option["rank"],
                json!(index as i64 + 1),
                "case {case:?}: expected rank {}, got {option}",
                index + 1
            );
            // "The `Cpu` and `Memory` metrics are the only projected utilization metrics
            // returned when you run this action": exactly the series the analysis observed of
            // the two resources the instance type sizes.
            let mut wanted_names: Vec<String> = vec![CPU.to_string()];
            if instance.memory.is_some() {
                wanted_names.push(MEMORY.to_string());
            }
            let mut reported = reported_names(option);
            reported.sort();
            wanted_names.sort();
            assert_eq!(
                reported, wanted_names,
                "case {case:?}: expected exactly {wanted_names:?}, got {option}"
            );
            for metric_name in reported {
                let wanted = instance.projected(&metric_name, stat, &instance_type);
                let reported = series(option, &metric_name).unwrap_or_else(|| {
                    panic!("case {case:?}: a projected {metric_name} series, got {option}")
                });
                let values = values_of(&case, &reported);
                assert_eq!(
                    values.len(),
                    2,
                    "case {case:?}: two hourly data points were asked for, got {reported}"
                );
                assert!(
                    values.iter().all(|value| close(*value, wanted)),
                    "case {case:?}: metric {metric_name:?}: expected {wanted} at every data \
                     point, got {values:?}"
                );
            }
        }
    }
}

/// `stat` is "The statistic of the projected metrics": the observation projected is the one the
/// analysis folded under THAT statistic, so a workload whose peak sits well above its average
/// projects a different figure under each.
#[tokio::test]
async fn the_requested_statistic_selects_the_observations_projected() {
    let (router, _engine) = emulator_with_corpus().await;
    let instance = analysed_instance(SIZED_DOWN);

    let mut projections: Vec<(String, f64)> = Vec::new();
    for (case, stat) in [
        ("the maximum observations", "Maximum"),
        ("the average observations", "Average"),
    ] {
        let response = projected(
            &router,
            case,
            request(SIZED_DOWN, stat, 3_600, WINDOW_START, WINDOW_START + 3_600),
        )
        .await;
        let option = top_option(case, &response);
        let instance_type = recommended_type(&option);
        let cpu = series(&option, CPU)
            .unwrap_or_else(|| panic!("case {case:?}: a projected Cpu series, got {option}"));
        let wanted = instance.projected(CPU, stat, &instance_type);
        let values = values_of(case, &cpu);
        assert!(
            values.iter().all(|value| close(*value, wanted)),
            "case {case:?}: expected the {stat} observation projected ({wanted}), got {values:?}"
        );
        projections.push((stat.to_string(), wanted));
    }
    let maximum = projections[0].1;
    let average = projections[1].1;
    assert!(
        maximum > average,
        "the peak this workload reached is above its average, so the two statistics project \
         different figures, got {maximum} and {average}"
    );
}

/// "The `Cpu` and `Memory` metrics are the only projected utilization metrics returned when
/// you run this action" (`RecommendedOptionProjectedMetric`): the observations this action
/// projects are exactly the ones measured as a percentage of a resource the instance TYPE
/// sizes, so an observation of the workload's own traffic — which the analysis records all the
/// same — gets no series here, under either statistic and on either candidate.
#[tokio::test]
async fn only_the_metrics_the_instance_type_sizes_are_projected() {
    let (router, _engine) = emulator_with_corpus().await;

    for (case, instance_id) in [("network bytes", SIZED_DOWN), ("network packets", NEARLY_IDLE)] {
        let traffic = analysed_instance(instance_id)
            .traffic
            .map(|(metric_name, _)| metric_name)
            .unwrap_or_else(|| panic!("case {case:?}: the corpus publishes a traffic series"));
        for stat in ["Maximum", "Average"] {
            let response = projected(
                &router,
                case,
                request(instance_id, stat, 3_600, WINDOW_START, WINDOW_START + 3_600),
            )
            .await;
            for option in options_of(case, &response) {
                let reported = reported_names(&option);
                assert!(
                    !reported.contains(&traffic.to_string()),
                    "case {case:?} at {stat:?}: {traffic} measures the workload, not a \
                     resource the instance type sizes, so this action reports no series for \
                     it, got {reported:?}"
                );
                assert!(
                    reported.iter().all(|name| name == CPU || name == MEMORY),
                    "case {case:?} at {stat:?}: only Cpu and Memory are projected, got \
                     {reported:?}"
                );
            }
        }
    }
}

/// One row of the architecture table: the case, the CPU vendor architectures the request asks
/// for (`None` where it states no preference), and the instance types expected in rank order.
type ArchitectureRow<'a> = (&'a str, Option<Vec<&'a str>>, Vec<String>);

/// `cpuVendorArchitectures` selects which candidates are projected — "Compute Optimizer
/// returns projected utilization metrics for Graviton instance type recommendations only"
/// when a request asks for `AWS_ARM64` — and the options reported are ranked from the top of
/// what the preference admits. A value outside the model's vocabulary names no architecture.
#[tokio::test]
async fn the_requested_cpu_architecture_selects_the_candidates_projected() {
    let (router, _engine) = emulator_with_corpus().await;
    let window = (WINDOW_START, WINDOW_START + 3_600);

    // The options the analysis found with no preference stated: one per architecture.
    let unrestricted: Vec<String> = options_of(
        "no preference",
        &projected(
            &router,
            "no preference",
            request(SIZED_DOWN, "Maximum", 3_600, window.0, window.1),
        )
        .await,
    )
    .iter()
    .map(recommended_type)
    .collect();
    assert_eq!(
        unrestricted.len(),
        2,
        "the analysis finds an option of each architecture for this workload, got \
         {unrestricted:?}"
    );
    let of = |architecture: &str| -> Vec<String> {
        unrestricted
            .iter()
            .filter(|instance_type| architecture_of(instance_type) == architecture)
            .cloned()
            .collect()
    };

    // (case, the preference asked for, the instance types expected in rank order)
    let rows: Vec<ArchitectureRow> = vec![
        ("no preference restricts nothing", None, unrestricted.clone()),
        (
            "Graviton only",
            Some(vec![CPU_ARCHITECTURE_AWS_ARM64]),
            of(CPU_ARCHITECTURE_AWS_ARM64),
        ),
        (
            "the architecture the instance runs today",
            Some(vec![CPU_ARCHITECTURE_CURRENT]),
            of(CPU_ARCHITECTURE_CURRENT),
        ),
        (
            "both architectures",
            Some(vec![CPU_ARCHITECTURE_CURRENT, CPU_ARCHITECTURE_AWS_ARM64]),
            unrestricted.clone(),
        ),
    ];

    for (case, preference, wanted) in rows {
        let mut body = request(SIZED_DOWN, "Maximum", 3_600, window.0, window.1);
        if let Some(architectures) = &preference {
            body["recommendationPreferences"] =
                json!({"cpuVendorArchitectures": architectures});
        }
        let response = projected(&router, case, body).await;
        let options = options_of(case, &response);
        let reported: Vec<String> = options.iter().map(recommended_type).collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the candidates {wanted:?}, got {response}"
        );
        let ranks: Vec<i64> = options
            .iter()
            .map(|option| option["rank"].as_i64().unwrap_or_default())
            .collect();
        let expected_ranks: Vec<i64> = (1..=wanted.len() as i64).collect();
        assert_eq!(
            ranks, expected_ranks,
            "case {case:?}: the top option is ranked 1, got {response}"
        );
        // The projection follows the candidate's own capacity, not its architecture.
        let instance = analysed_instance(SIZED_DOWN);
        for option in &options {
            let instance_type = recommended_type(option);
            let cpu = series(option, CPU)
                .unwrap_or_else(|| panic!("case {case:?}: a projected Cpu series, got {option}"));
            let expected = instance.projected(CPU, "Maximum", &instance_type);
            assert!(
                values_of(case, &cpu)
                    .iter()
                    .all(|value| close(*value, expected)),
                "case {case:?}: expected {expected} on {instance_type}, got {option}"
            );
        }
    }

    let mut body = request(SIZED_DOWN, "Maximum", 3_600, window.0, window.1);
    body["recommendationPreferences"] = json!({"cpuVendorArchitectures": ["Bicycle"]});
    let (status, response) =
        call(&router, "GetEC2RecommendationProjectedMetrics", body.clone()).await;
    assert_eq!(
        status, 400,
        "a CPU vendor architecture the model does not declare must be refused, got \
         {status}: {response}"
    );
}

/// An instance the analysis would not move has no recommendation option, so there is nothing
/// to project metrics onto: its own instance type carries the workload observed on it, and no
/// type that takes a specification down does.
#[tokio::test]
async fn an_instance_the_analysis_would_not_move_reports_no_option() {
    let (router, _engine) = emulator_with_corpus().await;

    let response = projected(
        &router,
        "no candidate",
        request(
            NOT_MOVED,
            "Maximum",
            3_600,
            WINDOW_START,
            WINDOW_START + 3_600,
        ),
    )
    .await;
    assert_eq!(
        response["recommendedOptionProjectedMetrics"],
        json!([]),
        "no candidate, so nothing to project, got {response}"
    );
}

/// A request that is not a series — a granularity that is not a positive span, a window that
/// does not run forwards — or one that would carry more data points than a response can, is
/// refused with the parameter named; an instance this endpoint holds no analysis for is
/// reported missing, and an identifier that is not an instance ARN, or names another
/// account's instance, is refused.
#[tokio::test]
async fn a_request_that_is_not_a_series_is_refused() {
    let (router, _engine) = emulator_with_corpus().await;
    let window = (WINDOW_START, WINDOW_START + 3_600);
    let with_arn = |arn: String| {
        json!({
            "instanceArn": arn,
            "stat": "Maximum",
            "period": 3_600,
            "startTime": window.0,
            "endTime": window.1,
        })
    };

    // (case, request, the status expected, the error code expected)
    let rows: Vec<(&str, Value, u16, &str)> = vec![
        (
            "the modelled default granularity divides the window into nothing",
            request(SIZED_DOWN, "Maximum", 0, window.0, window.1),
            400,
            "InvalidParameterValueException",
        ),
        (
            "a granularity that is not a span of time",
            request(SIZED_DOWN, "Maximum", -60, window.0, window.1),
            400,
            "InvalidParameterValueException",
        ),
        (
            "an empty window",
            request(SIZED_DOWN, "Maximum", 3_600, window.0, window.0),
            400,
            "InvalidParameterValueException",
        ),
        (
            "a window that runs backwards",
            request(SIZED_DOWN, "Maximum", 3_600, window.1, window.0),
            400,
            "InvalidParameterValueException",
        ),
        (
            "one data point past the most a response carries",
            request(
                SIZED_DOWN,
                "Maximum",
                60,
                WINDOW_START,
                WINDOW_START + 60 * (MAX_PROJECTED_METRIC_DATA_POINTS as i64 + 1),
            ),
            400,
            "InvalidParameterValueException",
        ),
        (
            "an identifier that is not an ARN",
            with_arn(SIZED_DOWN.to_string()),
            400,
            "InvalidParameterValueException",
        ),
        (
            "an ARN that names no instance",
            with_arn(format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:orders-primary")),
            400,
            "InvalidParameterValueException",
        ),
        (
            "another account's instance",
            with_arn(instance_arn(REGION, "210987654321", SIZED_DOWN)),
            400,
            "InvalidParameterValueException",
        ),
    ];

    for (case, body, status_wanted, code) in rows {
        let (status, response) = call(
            &router,
            "GetEC2RecommendationProjectedMetrics",
            body.clone(),
        )
        .await;
        assert_eq!(
            status, status_wanted,
            "case {case:?}: {body} must be refused with {status_wanted}, got {status}: \
             {response}"
        );
        assert_eq!(
            error_code(&response),
            code,
            "case {case:?}: expected {code}, got {response}"
        );
    }

    // An instance this service holds no analysis of has no projection to report, which is a
    // SUCCESSFUL empty list rather than a failure: a caller charting the projection of each
    // instance renders an empty series instead of aborting.
    let case = "an instance this service holds no analysis of";
    let response = projected(
        &router,
        case,
        request(
            "i-0b1b2c3d4e5f79999",
            "Maximum",
            3_600,
            window.0,
            window.1,
        ),
    )
    .await;
    assert_eq!(
        response["recommendedOptionProjectedMetrics"],
        json!([]),
        "case {case:?}: expected an empty list of projections, got {response}"
    );

    // The ceiling itself is served: the bound is on the response, not on the request's shape.
    let case = "the ceiling itself";
    let response = projected(
        &router,
        case,
        request(
            SIZED_DOWN,
            "Maximum",
            60,
            WINDOW_START,
            WINDOW_START + 60 * MAX_PROJECTED_METRIC_DATA_POINTS as i64,
        ),
    )
    .await;
    let option = top_option(case, &response);
    assert_eq!(
        series(&option, CPU)
            .and_then(|metric| metric["timestamps"].as_array().map(Vec::len))
            .unwrap_or_default(),
        MAX_PROJECTED_METRIC_DATA_POINTS,
        "case {case:?}: the ceiling is served in full, got {option}"
    );
}

/// Compute Optimizer is a REGIONAL service: the endpoint a request addresses is the region
/// whose resources it reports on, so an instance named by the ARN of another region is one
/// this endpoint holds no analysis for — and is answered with the empty list of projections.
#[tokio::test]
async fn an_instance_of_another_region_is_not_this_endpoints() {
    let (router, _engine) = emulator_with_corpus().await;
    let body = request(
        SIZED_DOWN,
        "Maximum",
        3_600,
        WINDOW_START,
        WINDOW_START + 3_600,
    );

    // (case, the region the read is made at, whether that endpoint holds the analysis)
    for (case, region, analysed_here) in [
        ("the region the instance was read in", REGION, true),
        ("another commercial region", "eu-west-1", false),
        ("a region on another continent", "ap-southeast-2", false),
    ] {
        let (status, response) = call_in_region(
            &router,
            region,
            "GetEC2RecommendationProjectedMetrics",
            body.clone(),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: at {region}, expected 200, got {status}: {response}"
        );
        assert_eq!(
            response["recommendedOptionProjectedMetrics"] != json!([]),
            analysed_here,
            "case {case:?}: at {region}, the projection is reported exactly where the \
             analysis is held, got {response}"
        );
    }
}

/// The service analyses an account's resources only once it has opted in, and only once the
/// analysis that enrollment starts is due: an account that never opted in reads no projection
/// at all, and one that has just opted in reads no analysis yet.
#[tokio::test]
async fn the_read_waits_for_the_enrollment_and_the_analysis() {
    let (router, engine) = emulator_with_engine();
    let specs: Vec<AnalysedInstanceSpec> =
        corpus().iter().map(|instance| instance.spec()).collect();
    record_analysed_instances(&engine, &specs);

    let body = request(
        SIZED_DOWN,
        "Maximum",
        3_600,
        WINDOW_START,
        WINDOW_START + 3_600,
    );
    let (status, response) = call(
        &router,
        "GetEC2RecommendationProjectedMetrics",
        body.clone(),
    )
    .await;
    assert_eq!(
        status, 403,
        "before opting in: expected 403, got {status}: {response}"
    );
    assert_eq!(
        error_code(&response),
        "OptInRequiredException",
        "before opting in: expected OptInRequiredException, got {response}"
    );

    opt_in(&router).await;
    let response = projected(&router, "just opted in", body.clone()).await;
    assert_eq!(
        response["recommendedOptionProjectedMetrics"],
        json!([]),
        "just opted in: the analysis is not due yet, so there is nothing to project, got \
         {response}"
    );

    // The analysis the enrollment started comes due on the service's own span. What is waited
    // for is that CONDITION — a projection being served — looked for again until it holds or a
    // generous deadline passes, so nothing here depends on how fast the host runs.
    let until = Instant::now() + DEADLINE;
    loop {
        let response = projected(&router, "once the analysis is due", body.clone()).await;
        if !options_of("once the analysis is due", &response).is_empty() {
            break;
        }
        assert!(
            Instant::now() < until,
            "once the analysis is due the projection is served, got {response}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A read REPORTS: the projection of an instance is computed from the inventory and the
/// published utilization, so reading it twice answers the same thing and changes nothing a
/// later caller sees.
#[tokio::test]
async fn reading_a_projection_twice_answers_the_same_thing() {
    let (router, engine) = emulator_with_corpus().await;
    let body = request(
        SIZED_DOWN,
        "Maximum",
        3_600,
        WINDOW_START,
        WINDOW_START + 3 * 3_600,
    );
    let case = "the analysed instance";
    let response = projected(&router, case, body.clone()).await;
    let options = options_of(case, &response);
    assert_eq!(
        options.len(),
        2,
        "case {case:?}: the analysis found an option of each architecture, got {response}"
    );
    let again = projected(&router, "the same read again", body).await;
    assert_eq!(
        again, response,
        "a second read must report the same projection, got {again}"
    );
    // And the instances the account runs are the ones Amazon EC2 still holds: the read added
    // and dropped none of them.
    let held = ec2::state::service_state(&*engine)
        .expect("the engine bears the account's Amazon EC2 store")
        .lock()
        .instances
        .len();
    assert_eq!(
        held,
        corpus().len(),
        "a read must not add or drop an instance of the account's inventory"
    );
}
