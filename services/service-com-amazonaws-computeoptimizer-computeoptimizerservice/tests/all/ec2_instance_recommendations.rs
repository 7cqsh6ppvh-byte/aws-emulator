// SPDX-License-Identifier: CC0-1.0

//! `GetEC2InstanceRecommendations` over the wire: the recommendation this service derives for
//! each Amazon EC2 instance the account RUNS, and how a request narrows, pages and refuses.
//!
//! The RULE under test: a resource the account owns in another service is analysed from the
//! inventory that holds it and the utilization published for it, so for every instance Amazon
//! EC2 holds for the caller's own account in the endpoint's Region, whose utilization the
//! account has published, the read reports a recommendation computed from THAT instance — the
//! type Amazon EC2 holds for it and the capacity and On-Demand hour that service publishes for
//! the type, the utilization published for the instance, the finding those two yield, and one
//! ranked option per candidate instance type carrying the utilization projected onto that type
//! and the saving adopting it offers — narrowed by `accountIds`, `instanceArns`, `filters` and
//! `recommendationPreferences`, one page at a time. An instance Amazon EC2 does not hold has no
//! recommendation, an instance the account published no utilization for has none either, and a
//! request the service cannot honour is refused with the operation's modelled 400.
//!
//! Compute Optimizer has no API that creates an instance or an analysis of one, so the suites
//! below put each instance in the store that OWNS it and the utilization in the metric store
//! its publisher writes to, and then read the recommendation back only over the wire — the way
//! the Amazon EBS, Amazon RDS and Amazon ECS suites of this crate drive their analyses. One
//! suite goes the whole way round: it LAUNCHES an instance through Amazon EC2's own
//! `RunInstances` and reads the recommendation Compute Optimizer computes for the instance that
//! launch created.
//!
//! What is asserted is the rule over a TABLE of instances that differ in the type they run, in
//! how much of it their workload uses (so the analysis sizes one down, one up and leaves one
//! where it is), in the architectures their options consist of and in whether they carry tags.
//! Every capacity, money figure and projected percentage is recomputed here from what Amazon
//! EC2 publishes about the instance type and from the utilization published for the instance, so
//! a response that is not derived from those two inputs fails.
//!
//! The last suites here are about what the account's STORED preferences do to that answer: a
//! `utilizationPreferences` preference states the percentile of the analysed utilization the
//! sizing reads and the headroom it keeps above it, so it decides how big the instance type the
//! analysis would move a workload to has to be.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state::{
    service_state, CPU_ARCHITECTURE_AWS_ARM64, CPU_ARCHITECTURE_CURRENT,
    DEFAULT_PAGE_SIZE, FINDING_OPTIMIZED, FINDING_OVERPROVISIONED, FINDING_UNDERPROVISIONED,
    HOURS_PER_MONTH, MAX_REQUESTED_IDENTIFIERS, NAME_TAG_KEY, RECOMMENDATION_HEADROOM,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, call_ec2_in, call_in_region, element, emulator_with_engine,
    emulator_with_volume_inventory, error_code, make_analysis_due, opt_in, put_preference,
    record_analysed_instances, AnalysedInstanceSpec, ACCOUNT, AGENT_MEMORY_METRIC,
    AGENT_NAMESPACE, EC2_NAMESPACE, INSTANCE_DIMENSION, PERCENT_UNIT,
};

/// The region the harness signs for, and so the regional endpoint every call below addresses
/// unless it names another.
const REGION: &str = "us-east-1";

/// The one `MetricStatistic` this API reports: "The Compute Optimizer API, Command Line
/// Interface (CLI), and SDKs return utilization metrics using only the `Maximum` statistic"
/// (`UtilizationMetric$statistic`).
const MAXIMUM: &str = "Maximum";

/// The `MetricName`s measured as a percentage of a resource the instance TYPE sizes: "the `Cpu`
/// and `Memory` metrics are the only projected utilization metrics returned".
const CPU: &str = "Cpu";
/// See [`CPU`].
const MEMORY: &str = "Memory";

/// A `MetricName` measuring the workload's own traffic, which the instance type does not size.
const NETWORK_IN: &str = "NETWORK_IN_BYTES_PER_SECOND";

/// The ids of the instances [`corpus`] puts in the Amazon EC2 inventory.
const SIZED_DOWN: &str = "i-0c1b2c3d4e5f80001";
const SIZED_UP: &str = "i-0c1b2c3d4e5f80002";
const ALREADY_RIGHT_SIZED: &str = "i-0c1b2c3d4e5f80003";

/// The percentage scale a utilization metric is measured on, and so the figure a share is taken
/// of.
const PERCENTAGE: f64 = 100.0;

/// What the Amazon EC2 catalog publishes about one instance type: its vCPUs, its memory in GiB
/// and what one On-Demand hour of a Linux instance of it costs.
///
/// Read from the service that PUBLISHES instance types (`ec2::state::instance_type_record` and
/// its one On-Demand hour), because that is where the capacity a recommendation compares and
/// the price it computes a saving from come from — so the expectation here is the published fact
/// rather than a second copy of it.
#[allow(clippy::cast_precision_loss)]
fn published(instance_type: &str) -> (f64, f64, f64) {
    let record = ec2::state::instance_type_record(instance_type)
        .unwrap_or_else(|| panic!("Amazon EC2 publishes the instance type {instance_type}"));
    (
        f64::from(record.default_vcpus),
        record.memory_mib as f64 / 1_024.0,
        ec2::state::on_demand_hour_micros(&record, false) as f64
            / ec2::state::MICROS_PER_DOLLAR as f64,
    )
}

/// The `CpuVendorArchitecture` an instance type runs under: `AWS_ARM64` for a Graviton
/// (`arm64`) type, and `CURRENT` for every other — the architecture the instance runs today.
fn architecture_of(instance_type: &str) -> &'static str {
    let record = ec2::state::instance_type_record(instance_type)
        .unwrap_or_else(|| panic!("Amazon EC2 publishes the instance type {instance_type}"));
    if record.architecture.starts_with("arm64") {
        CPU_ARCHITECTURE_AWS_ARM64
    } else {
        CPU_ARCHITECTURE_CURRENT
    }
}

/// The estimated monthly on-demand cost of one instance of `instance_type`: the price of one
/// instance-hour × the hours in a month, which is how this service prices an instance.
fn monthly_cost(instance_type: &str) -> f64 {
    let (_, _, hourly_price) = published(instance_type);
    round_hundredths(hourly_price * HOURS_PER_MONTH)
}

/// Two decimal places, the precision every money figure and percentage of this service is
/// reported to.
fn round_hundredths(value: f64) -> f64 {
    (value * PERCENTAGE).round() / PERCENTAGE
}

/// One analysed instance of the corpus: the instance Amazon EC2 holds, and what the workload on
/// it was observed using of its vCPUs and its memory.
struct Analysed {
    /// The instance id.
    instance_id: &'static str,
    /// The type Amazon EC2 holds for it.
    instance_type: &'static str,
    /// The peak percentage of its vCPUs the workload used, and of its memory.
    cpu_peak: f64,
    /// See [`Analysed::cpu_peak`].
    memory_peak: f64,
    /// Its tags, in the order Amazon EC2 holds them.
    tags: &'static [(&'static str, &'static str)],
    /// The programs its guest runs, which is what an inferred workload type is inferred from,
    /// with the `InferredWorkloadType` each gives it.
    programs: &'static [(&'static str, &'static str)],
}

/// The instances the suites below analyse: one whose workload leaves most of its instance
/// unused (so the analysis moves it to a smaller, cheaper type), one that needs more memory than
/// its type provides (so the analysis moves it to a bigger one, which saves nothing) and one
/// already at the smallest type its workload fits on (so the analysis leaves it where it is).
///
/// Each observation is published with no spread between its peak and its average, so the
/// percentile the utilization preference reads is the peak whatever threshold is in force and
/// the only parameter that moves the sizing is the headroom — the spread is what
/// [`sizing_corpus`] varies.
fn corpus() -> Vec<Analysed> {
    vec![
        Analysed {
            instance_id: SIZED_DOWN,
            instance_type: "m5.2xlarge",
            cpu_peak: 22.5,
            memory_peak: 31.0,
            tags: &[(NAME_TAG_KEY, "reporting-db"), ("Owner", "TeamA")],
            programs: &[("postgres", "PostgreSql")],
        },
        Analysed {
            instance_id: SIZED_UP,
            instance_type: "m5.large",
            cpu_peak: 88.0,
            memory_peak: 97.0,
            tags: &[(NAME_TAG_KEY, "session-cache")],
            programs: &[("redis-server", "Redis")],
        },
        Analysed {
            instance_id: ALREADY_RIGHT_SIZED,
            instance_type: "m5.xlarge",
            cpu_peak: 80.0,
            memory_peak: 80.0,
            // An instance nobody tagged: it carries no tags, and so no name either.
            tags: &[],
            programs: &[],
        },
    ]
}

impl Analysed {
    /// The spec [`record_analysed_instances`] puts in the stores that own it: the instance in
    /// Amazon EC2's inventory, and the utilization published for it.
    fn spec(&self) -> AnalysedInstanceSpec {
        let programs: Vec<&str> = self.programs.iter().map(|(program, _)| *program).collect();
        let mut spec = AnalysedInstanceSpec::new(self.instance_id, self.instance_type)
            .tagged(self.tags)
            .running(&programs)
            .observing(CPU, self.cpu_peak, self.cpu_peak)
            .observing(MEMORY, self.memory_peak, self.memory_peak);
        if self.instance_id == SIZED_DOWN {
            // A series the instance type does not size: the workload's own network traffic,
            // which no option projects.
            spec = spec.observing_rate(NETWORK_IN, 1_250_000.0);
        }
        spec
    }

    /// The `InferredWorkloadType`s the applications in its guest give it.
    fn inferred_workload_types(&self) -> Vec<String> {
        self.programs
            .iter()
            .map(|(_, workload)| (*workload).to_string())
            .collect()
    }

    /// The capacity a candidate instance type has to provide of the resource `metric_name`
    /// measures, under a headroom of `headroom`: the share of the instance's own capacity the
    /// analysed peak stands for, with that headroom kept on top.
    fn required_capacity(&self, metric_name: &str, headroom: f64) -> f64 {
        let (vcpus, memory_gib, _) = published(self.instance_type);
        let (capacity, peak) = if metric_name == MEMORY {
            (memory_gib, self.memory_peak)
        } else {
            (vcpus, self.cpu_peak)
        };
        capacity * peak / PERCENTAGE * (1.0 + headroom)
    }
}

/// The analysed instance of the corpus with this id.
fn analysed(instance_id: &str) -> Analysed {
    corpus()
        .into_iter()
        .find(|instance| instance.instance_id == instance_id)
        .unwrap_or_else(|| panic!("the corpus holds no instance {instance_id}"))
}

/// One analysed instance's ARN at the endpoint of `region`.
fn instance_arn_in(region: &str, instance_id: &str) -> String {
    format!("arn:aws:ec2:{region}:{ACCOUNT}:instance/{instance_id}")
}

/// One analysed instance's ARN at the endpoint every fixture addresses.
fn instance_arn(instance_id: &str) -> String {
    instance_arn_in(REGION, instance_id)
}

/// The preferences as the store holds them, so a test can prove a read moved none of them.
fn snapshot(engine: &Arc<engine::InMemoryEngine>) -> String {
    let state = service_state(&**engine).expect("the engine bears this service's state");
    let guard = state.lock();
    format!("{:?} {:?}", guard.enrollment, guard.preferences)
}

/// An emulator whose account is opted in, whose analysis is due and whose Amazon EC2 inventory
/// holds [`corpus`] with the utilization published for it.
///
/// The stored enrollment instant is moved back a span ([`make_analysis_due`]) rather than waited
/// out, so nothing here depends on how fast the host runs.
async fn emulator_with_corpus() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = emulator_with_engine();
    let specs: Vec<AnalysedInstanceSpec> =
        corpus().iter().map(|instance| instance.spec()).collect();
    record_analysed_instances(&engine, &specs);
    opt_in(&router).await;
    make_analysis_due(&engine);
    (router, engine)
}

/// Read instance recommendations, asserting the call was served.
async fn recommendations(router: &MultiServiceRouter, case: &str, request: Value) -> Value {
    let (status, body) = call(router, "GetEC2InstanceRecommendations", request.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {request}, got {status}: {body}"
    );
    body
}

/// Assert a request is refused with the operation's modelled 400, and answer the message.
async fn refused(router: &MultiServiceRouter, case: &str, request: Value) -> String {
    let (status, body) = call(router, "GetEC2InstanceRecommendations", request.clone()).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected {request} to be refused, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidParameterValueException",
        "case {case:?}: expected InvalidParameterValueException, got {body}"
    );
    assert!(
        body["instanceRecommendations"].is_null(),
        "case {case:?}: a refused read reports no recommendations, got {body}"
    );
    body["message"].as_str().unwrap_or_default().to_string()
}

/// The `instanceArn` of every recommendation in a response, in the order reported.
fn reported_arns(body: &Value) -> Vec<String> {
    body["instanceRecommendations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|row| row["instanceArn"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The identifier of every entry of a response's `errors` list, in the order reported.
fn reported_error_identifiers(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|error| error["identifier"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The recommendation a response carries for one analysed instance.
fn recommendation_for(body: &Value, instance_id: &str) -> Value {
    let wanted = instance_arn(instance_id);
    body["instanceRecommendations"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {instance_id}: instanceRecommendations must be a list: {body}")
        })
        .iter()
        .find(|row| row["instanceArn"] == json!(wanted))
        .cloned()
        .unwrap_or_else(|| panic!("case {instance_id}: no recommendation for {wanted}: {body}"))
}

/// A number the wire carries, or `0` for one the protocol omitted because it equals the
/// member's modelled default.
fn number(value: &Value, member: &str) -> f64 {
    value[member].as_f64().unwrap_or(0.0)
}

/// The recommendation options of a recommendation, in the order reported.
fn options(recommendation: &Value) -> Vec<Value> {
    recommendation["recommendationOptions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The instance type of each reported option, in the order reported.
fn option_types(recommendation: &Value) -> Vec<String> {
    options(recommendation)
        .iter()
        .map(|option| {
            option["instanceType"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// One reported metric list as (name, statistic, value) triples, so a comparison is on the
/// figures rather than on how the protocol rendered them.
fn reported_metrics(value: &Value, member: &str) -> Vec<(String, String, f64)> {
    value[member]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap_or_default().to_string(),
                entry["statistic"].as_str().unwrap_or_default().to_string(),
                number(entry, "value"),
            )
        })
        .collect()
}

/// Every instance of the account's own Amazon EC2 inventory is reported from THAT instance and
/// the utilization published for it, and every option is an instance type that carries the
/// analysed workload — ranked, with the utilization projected onto it and the saving adopting it
/// offers. Reading it twice changes nothing a later caller sees.
#[tokio::test]
async fn every_instance_of_the_inventory_is_reported_from_its_published_utilization() {
    let (router, engine) = emulator_with_corpus().await;
    let before = snapshot(&engine);
    let body = recommendations(&router, "the whole inventory", json!({})).await;

    let mut reported = reported_arns(&body);
    reported.sort();
    let mut expected: Vec<String> = corpus()
        .iter()
        .map(|instance| instance_arn(instance.instance_id))
        .collect();
    expected.sort();
    assert_eq!(
        reported, expected,
        "one recommendation per instance the account runs, got {body}"
    );
    assert_eq!(
        body["errors"],
        json!([]),
        "a request naming no instance reports no per-identifier error, got {body}"
    );

    // (the instance, the finding its utilization yields, the reason codes behind it)
    let rows: [(&str, &str, Vec<&str>); 3] = [
        // A quarter of its vCPUs and under a third of its memory: a smaller type carries the
        // workload, so at least one specification can be sized down.
        (
            SIZED_DOWN,
            FINDING_OVERPROVISIONED,
            vec!["MemoryOverprovisioned"],
        ),
        // 97% of its memory, which with the headroom the analysis keeps is more than the type
        // provides: a specification does not meet the workload.
        (
            SIZED_UP,
            FINDING_UNDERPROVISIONED,
            vec!["MemoryUnderprovisioned"],
        ),
        // No smaller type carries it, so the analysis would leave it at this capacity.
        (ALREADY_RIGHT_SIZED, FINDING_OPTIMIZED, Vec::new()),
    ];

    for (instance_id, finding, reason_codes) in rows {
        let instance = analysed(instance_id);
        let recommendation = recommendation_for(&body, instance_id);
        let case = instance_id;
        let (current_vcpus, current_memory_gib, _) = published(instance.instance_type);

        assert_eq!(
            recommendation["accountId"],
            json!(ACCOUNT),
            "case {case:?}: every recommendation is of the caller's own account, got \
             {recommendation}"
        );
        assert_eq!(
            recommendation["currentInstanceType"],
            json!(instance.instance_type),
            "case {case:?}: expected the type Amazon EC2 holds for the instance, got \
             {recommendation}"
        );
        assert_eq!(
            recommendation["finding"],
            json!(finding),
            "case {case:?}: expected finding {finding}, got {recommendation}"
        );
        assert_eq!(
            recommendation["findingReasonCodes"],
            json!(reason_codes),
            "case {case:?}: expected the reason codes {reason_codes:?}, got {recommendation}"
        );
        // Compute Optimizer analyses the workload an instance is RUNNING, so that is the state
        // every analysed instance was observed in.
        assert_eq!(
            recommendation["instanceState"],
            json!("running"),
            "case {case:?}: expected the state Amazon EC2 holds for the instance, got \
             {recommendation}"
        );
        // "The applications that might be running on the instance as inferred by Compute
        // Optimizer": what its guest runs.
        assert_eq!(
            recommendation["inferredWorkloadTypes"],
            json!(instance.inferred_workload_types()),
            "case {case:?}: expected the workload types its guest gives it, got {recommendation}"
        );
        // "The number of days for which utilization metrics were analyzed": the length of the
        // look-back period in force, which no preference has changed here (`DAYS_14`).
        assert_eq!(
            number(&recommendation, "lookBackPeriodInDays"),
            14.0,
            "case {case:?}: expected the default look-back period's length, got {recommendation}"
        );
        assert_eq!(
            recommendation["idle"],
            json!("False"),
            "case {case:?}: this service holds no idle recommendation for the instance, got \
             {recommendation}"
        );
        assert_eq!(
            recommendation["recommendationSources"],
            json!([{
                "recommendationSourceArn": instance_arn(instance_id),
                "recommendationSourceType": "Ec2Instance",
            }]),
            "case {case:?}: the source of an instance recommendation is that instance, got \
             {recommendation}"
        );
        // An account that prefers no external metrics provider has no integration at all.
        assert_eq!(
            recommendation["externalMetricStatus"]["statusCode"],
            json!("NO_EXTERNAL_METRIC_SET"),
            "case {case:?}: expected no external metrics integration, got {recommendation}"
        );
        // The `Name` tag is what names an instance; one that carries no tag carries no name.
        let name = instance
            .tags
            .iter()
            .find(|(key, _)| *key == NAME_TAG_KEY)
            .map(|(_, value)| (*value).to_string());
        assert_eq!(
            recommendation["instanceName"],
            name.map_or(Value::Null, Value::from),
            "case {case:?}: expected the name the Name tag gives, got {recommendation}"
        );
        let tags: Vec<Value> = instance
            .tags
            .iter()
            .map(|(key, value)| json!({"key": key, "value": value}))
            .collect();
        assert_eq!(
            recommendation["tags"],
            if tags.is_empty() {
                Value::Null
            } else {
                Value::from(tags)
            },
            "case {case:?}: expected the tags Amazon EC2 holds, got {recommendation}"
        );

        // The utilization reported is the utilization PUBLISHED for the instance, under the one
        // statistic this API reports.
        let mut expected_metrics = vec![
            (CPU.to_string(), MAXIMUM.to_string(), instance.cpu_peak),
            (
                MEMORY.to_string(),
                MAXIMUM.to_string(),
                instance.memory_peak,
            ),
        ];
        if instance_id == SIZED_DOWN {
            expected_metrics.push((NETWORK_IN.to_string(), MAXIMUM.to_string(), 1_250_000.0));
        }
        let mut reported_utilization = reported_metrics(&recommendation, "utilizationMetrics");
        reported_utilization.sort_by(|left, right| left.0.cmp(&right.0));
        expected_metrics.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(
            reported_utilization, expected_metrics,
            "case {case:?}: expected the published utilization, got {recommendation}"
        );

        // Every option is an instance type that CARRIES the analysed workload, one per CPU
        // vendor architecture, and the instance's own type is no option of itself.
        let reported_options = options(&recommendation);
        let mut architectures: Vec<&'static str> = Vec::new();
        let mut previous_price = f64::NEG_INFINITY;
        for (index, option) in reported_options.iter().enumerate() {
            let instance_type = option["instanceType"].as_str().unwrap_or_default().to_string();
            let case = format!("{case}/{instance_type}");
            assert_ne!(
                instance_type, instance.instance_type,
                "case {case:?}: a recommendation is a MOVE, so the type the instance already \
                 runs is no option of itself"
            );
            let (vcpus, memory_gib, hourly_price) = published(&instance_type);
            for (metric_name, provided) in [(CPU, vcpus), (MEMORY, memory_gib)] {
                let required = instance.required_capacity(metric_name, RECOMMENDATION_HEADROOM);
                assert!(
                    provided >= required - 1e-9,
                    "case {case:?}: an option must carry the {metric_name} the workload needs \
                     ({required}), got {provided}"
                );
            }
            let architecture = architecture_of(&instance_type);
            assert!(
                !architectures.contains(&architecture),
                "case {case:?}: expected at most one option per architecture, got a second \
                 {architecture}: {reported_options:?}"
            );
            architectures.push(architecture);
            // "The top recommendation option is ranked as 1", and the options are ranked
            // cheapest first, so the top one is the one that saves most.
            let rank = (index + 1) as f64;
            assert_eq!(
                number(option, "rank"),
                rank,
                "case {case:?}: expected rank {rank}, got {option}"
            );
            assert!(
                hourly_price >= previous_price,
                "case {case:?}: expected the options ranked cheapest first, got {hourly_price} \
                 after {previous_price}"
            );
            previous_price = hourly_price;

            // The saving is what the move takes off the monthly bill, and the percentage is
            // that saving as a share of what the instance costs today; a move that costs no
            // less saves nothing rather than a negative amount.
            let current = monthly_cost(instance.instance_type);
            let saved = round_hundredths((current - monthly_cost(&instance_type)).max(0.0));
            let percentage = round_hundredths(saved / current * PERCENTAGE);
            assert_eq!(
                number(&option["savingsOpportunity"], "savingsOpportunityPercentage"),
                percentage,
                "case {case:?}: expected a saving of {percentage}% of {current}, got {option}"
            );
            let savings = &option["savingsOpportunity"]["estimatedMonthlySavings"];
            assert_eq!(
                savings["currency"],
                json!("USD"),
                "case {case:?}: expected the saving in USD, got {option}"
            );
            assert_eq!(
                number(savings, "value"),
                saved,
                "case {case:?}: expected a monthly saving of {saved}, got {option}"
            );
            assert!(
                option["savingsOpportunityAfterDiscounts"].is_null(),
                "case {case:?}: the after-discount member is reported only once the account \
                 activates the preference, got {option}"
            );

            // Only `Cpu` and `Memory` are projected, each scaled by the ratio of the capacity
            // it was observed on to the capacity it is projected onto — and no percentage can
            // pass 100.
            let projected = |observed: f64, from: f64, to: f64| {
                round_hundredths((observed * from / to).clamp(0.0, PERCENTAGE))
            };
            let expected_projected: Vec<(String, String, f64)> = vec![
                (
                    CPU.to_string(),
                    MAXIMUM.to_string(),
                    projected(instance.cpu_peak, current_vcpus, vcpus),
                ),
                (
                    MEMORY.to_string(),
                    MAXIMUM.to_string(),
                    projected(instance.memory_peak, current_memory_gib, memory_gib),
                ),
            ];
            let mut reported_projected = reported_metrics(option, "projectedUtilizationMetrics");
            reported_projected.sort_by(|left, right| left.0.cmp(&right.0));
            assert_eq!(
                reported_projected, expected_projected,
                "case {case:?}: expected the projected Cpu and Memory utilization, got {option}"
            );

            // A candidate of another CPU architecture is a platform difference, and moving to
            // it is more effort than staying on the same architecture.
            let differs = architecture != architecture_of(instance.instance_type);
            assert_eq!(
                option["platformDifferences"],
                if differs {
                    json!(["Architecture"])
                } else {
                    json!([])
                },
                "case {case:?}: expected the architecture difference to be stated, got {option}"
            );
            let effort = if !differs {
                "VeryLow"
            } else if instance.programs.is_empty() {
                "Medium"
            } else {
                "Low"
            };
            assert_eq!(
                option["migrationEffort"],
                json!(effort),
                "case {case:?}: expected migration effort {effort}, got {option}"
            );
            // The risk an option runs is bounded by the model's own 0..4 scale.
            let risk = number(option, "performanceRisk");
            assert!(
                (0.0..=4.0).contains(&risk),
                "case {case:?}: expected a performance risk in 0..4, got {risk}"
            );
        }
        // "Describes the CPU vendor and architecture for an instance … recommendation": the
        // architectures the reported options actually consist of.
        assert_eq!(
            recommendation["effectiveRecommendationPreferences"]["cpuVendorArchitectures"],
            json!(architectures),
            "case {case:?}: expected the architectures the options consist of, got \
             {recommendation}"
        );
    }

    // The instance already at the smallest type its workload fits on is offered nothing of its
    // OWN architecture: there is no smaller type of it to move to.
    let optimized = recommendation_for(&body, ALREADY_RIGHT_SIZED);
    let own_architecture = architecture_of(analysed(ALREADY_RIGHT_SIZED).instance_type);
    assert!(
        option_types(&optimized)
            .iter()
            .all(|instance_type| architecture_of(instance_type) != own_architecture),
        "an instance at the smallest type its workload fits on has no option of its own \
         architecture, got {optimized}"
    );
    // While the instance the analysis would size down is offered a CHEAPER type of its own
    // architecture, which is what a rightsizing recommendation saves.
    let sized_down = recommendation_for(&body, SIZED_DOWN);
    let current_cost = monthly_cost(analysed(SIZED_DOWN).instance_type);
    let top = options(&sized_down)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the over-provisioned instance has an option: {sized_down}"));
    assert!(
        number(&top["savingsOpportunity"]["estimatedMonthlySavings"], "value") > 0.0
            && monthly_cost(top["instanceType"].as_str().unwrap_or_default()) < current_cost,
        "sizing an instance down saves what the smaller type does not cost, got {top}"
    );
    // And the one that needs more than its type provides is offered a type that costs MORE, so
    // its recommendation saves nothing.
    let sized_up = recommendation_for(&body, SIZED_UP);
    let top = options(&sized_up)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the under-provisioned instance has an option: {sized_up}"));
    assert_eq!(
        number(&top["savingsOpportunity"]["estimatedMonthlySavings"], "value"),
        0.0,
        "a recommendation that costs more saves nothing, got {top}"
    );

    // A read is a READ: the same call answers the same thing, and the store did not move.
    let again = recommendations(&router, "the same read again", json!({})).await;
    assert_eq!(
        again, body,
        "two identical reads must answer identically, got {again}"
    );
    assert_eq!(
        snapshot(&engine),
        before,
        "reading recommendations must not write to the store"
    );
}

/// How long a wire condition is waited for, and how often it is looked at: generous, because
/// what is waited for is a CONDITION and not a span of the clock.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// An AMI id a launch names; `RunInstances` only has to accept it, since nothing below reads
/// anything of the image.
const AMI: &str = "ami-0123456789abcdef0";

/// An instance the account LAUNCHES through Amazon EC2 is an instance Compute Optimizer
/// analyses: the whole way round, over both services' own wires.
///
/// This is the rule the suites above assert, driven end to end: the instances Compute Optimizer
/// reports are the ones the Amazon EC2 emulator holds for the account, so an instance a client
/// creates with `RunInstances` has a recommendation computed from the type that launch chose and
/// the utilization published for the instance it created — and an instance id Amazon EC2 never
/// minted has none.
#[tokio::test]
async fn an_instance_the_account_launches_is_reported() {
    // Compute Optimizer, Amazon EC2 and CloudWatch on one engine with an EMPTY Amazon EC2
    // inventory — the store an instance and a volume both live in — so this drives the whole
    // path from "the account runs no instance" to "it runs this one".
    let (router, engine) = emulator_with_volume_inventory();
    opt_in(&router).await;
    make_analysis_due(&engine);

    // An account that runs no instance holds no instance recommendation at all.
    let body = recommendations(&router, "an account that runs nothing", json!({})).await;
    assert_eq!(
        body["instanceRecommendations"],
        json!([]),
        "an account whose Amazon EC2 inventory is empty has no instance recommendation, got \
         {body}"
    );

    // Launch one instance over Amazon EC2's own wire, and read back the id that service minted.
    let (status, launched) = call_ec2_in(
        &router,
        REGION,
        "RunInstances",
        &[
            ("ImageId", AMI.to_string()),
            ("MinCount", "1".to_string()),
            ("MaxCount", "1".to_string()),
            ("InstanceType", "m5.2xlarge".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "launching the instance must succeed, got {status}: {launched}"
    );
    let instance_id = element(&launched, "instanceId");
    assert!(
        instance_id.starts_with("i-"),
        "RunInstances must report the instance it launched, got {launched}"
    );

    // The utilization published for the instance Amazon EC2 just created, as the services that
    // measure it publish it: the instance's own `AWS/EC2` CPU series, and the agent measurement
    // a guest's memory is observed with.
    let now = ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::now_secs();
    for (namespace, metric_name, value) in [
        (EC2_NAMESPACE, "CPUUtilization", 20.0),
        (AGENT_NAMESPACE, AGENT_MEMORY_METRIC, 25.0),
    ] {
        crate::harness::seed_cloudwatch_series(
            &engine,
            namespace,
            metric_name,
            &[(INSTANCE_DIMENSION, instance_id.as_str())],
            Some(PERCENT_UNIT),
            now - 60.0,
            &[value],
        );
    }

    // A launch leaves the instance `pending` and Amazon EC2's own clock makes it `running`, and
    // Compute Optimizer analyses the workload a RUNNING instance carries — so the condition
    // this waits for is the recommendation appearing, looked at again until it does.
    let arn = instance_arn(&instance_id);
    let until = Instant::now() + DEADLINE;
    let recommendation = loop {
        let body = recommendations(
            &router,
            "the launched instance",
            json!({"instanceArns": [arn.clone()]}),
        )
        .await;
        if let Some(row) = body["instanceRecommendations"]
            .as_array()
            .and_then(|rows| rows.first())
            .cloned()
        {
            break row;
        }
        assert!(
            Instant::now() < until,
            "expected a recommendation for the launched instance {instance_id}, got {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    assert_eq!(
        recommendation["instanceArn"],
        json!(arn),
        "expected the recommendation of the launched instance, got {recommendation}"
    );
    assert_eq!(
        recommendation["currentInstanceType"],
        json!("m5.2xlarge"),
        "expected the type the launch chose, got {recommendation}"
    );
    assert_eq!(
        recommendation["finding"],
        json!(FINDING_OVERPROVISIONED),
        "a fifth of its vCPUs and a quarter of its memory in use is an over-provisioned \
         instance, got {recommendation}"
    );
    assert!(
        !options(&recommendation).is_empty(),
        "expected an option to move the workload to, got {recommendation}"
    );
    // The summary of the account's instances counts exactly what that reader reports.
    let (status, summaries) = call(&router, "GetRecommendationSummaries", json!({})).await;
    assert_eq!(
        status, 200,
        "reading the summaries must succeed, got {status}: {summaries}"
    );
    let instances = summaries["recommendationSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|summary| summary["recommendationResourceType"] == json!("Ec2Instance"))
        .unwrap_or_else(|| panic!("expected an Ec2Instance summary, got {summaries}"));
    let counted: f64 = instances["summaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| number(entry, "value"))
        .sum();
    assert_eq!(
        counted, 1.0,
        "the summary counts the instance the account runs, got {instances}"
    );

    // An instance id Amazon EC2 never minted names no instance of the account, so it selects
    // nothing — and that is no failure of the request.
    let unknown = instance_arn("i-0ffffffffffffffff");
    let body = recommendations(
        &router,
        "an instance Amazon EC2 does not hold",
        json!({"instanceArns": [unknown]}),
    )
    .await;
    assert_eq!(
        body["instanceRecommendations"],
        json!([]),
        "an instance Amazon EC2 does not hold has no recommendation, got {body}"
    );
    assert_eq!(
        reported_error_identifiers(&body),
        Vec::<String>::new(),
        "an identifier with no recommendation is no error of the request, got {body}"
    );
}

/// An instance Amazon EC2 holds but the account has published no utilization for is one the
/// analysis has nothing to compute from: it is absent from the answer rather than reported with
/// an invented finding.
#[tokio::test]
async fn an_instance_without_published_utilization_has_no_recommendation() {
    let (router, engine) = emulator_with_engine();
    // Two instances of the same type: one with published utilization, one with none.
    let observed = AnalysedInstanceSpec::new("i-0c1b2c3d4e5f80101", "m5.xlarge")
        .observing(CPU, 30.0, 30.0)
        .observing(MEMORY, 40.0, 40.0);
    let unobserved = AnalysedInstanceSpec::new("i-0c1b2c3d4e5f80102", "m5.xlarge");
    record_analysed_instances(&engine, &[observed, unobserved]);
    opt_in(&router).await;
    make_analysis_due(&engine);

    let body = recommendations(&router, "one of two observed", json!({})).await;
    assert_eq!(
        reported_arns(&body),
        vec![instance_arn("i-0c1b2c3d4e5f80101")],
        "only the instance the account published utilization for has a recommendation, got {body}"
    );
}

/// What a request SELECTS: `accountIds` reads the caller's own account only, `instanceArns`
/// picks instances out of the inventory, an identifier the account does not run is simply absent
/// from the answer, and an ARN of another Region names an instance this endpoint does not
/// analyse.
#[tokio::test]
async fn account_ids_and_instance_arns_select_what_is_reported() {
    let (router, _engine) = emulator_with_corpus().await;
    let all = reported_arns(&recommendations(&router, "the whole inventory", json!({})).await);
    let unknown = instance_arn("i-0c1b2c3d4e5f8ffff");
    let other_region = instance_arn_in("eu-west-1", SIZED_UP);
    // The SAME instance of the SAME Region, named in another partition: an ARN form the
    // service parses, which names an instance this endpoint analyses.
    let other_partition = format!("arn:aws-cn:ec2:{REGION}:{ACCOUNT}:instance/{SIZED_UP}");

    // (case, request, the ARNs reported)
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "the caller's own account, named",
            json!({"accountIds": [ACCOUNT]}),
            all.clone(),
        ),
        ("an empty account list", json!({"accountIds": []}), all.clone()),
        (
            "one instance",
            json!({"instanceArns": [instance_arn(SIZED_UP)]}),
            vec![instance_arn(SIZED_UP)],
        ),
        (
            "two instances",
            json!({"instanceArns": [instance_arn(SIZED_DOWN), instance_arn(ALREADY_RIGHT_SIZED)]}),
            vec![instance_arn(SIZED_DOWN), instance_arn(ALREADY_RIGHT_SIZED)],
        ),
        (
            "the same instance twice",
            json!({"instanceArns": [instance_arn(SIZED_UP), instance_arn(SIZED_UP)]}),
            vec![instance_arn(SIZED_UP)],
        ),
        (
            "an instance the account does not run",
            json!({"instanceArns": [unknown.clone()]}),
            Vec::new(),
        ),
        (
            "one held and one unheld instance",
            json!({"instanceArns": [instance_arn(SIZED_UP), unknown.clone()]}),
            vec![instance_arn(SIZED_UP)],
        ),
        (
            "an instance of another Region",
            json!({"instanceArns": [other_region.clone()]}),
            Vec::new(),
        ),
        (
            // The identifier names an analysed instance of this Region, so it is answered
            // with that instance's recommendation — whatever partition the ARN was written in.
            "an instance of this Region named in another partition",
            json!({"instanceArns": [other_partition.clone()]}),
            vec![instance_arn(SIZED_UP)],
        ),
    ];

    for (case, request, expected) in rows {
        let body = recommendations(&router, case, request).await;
        let mut reported = reported_arns(&body);
        reported.sort();
        let mut wanted = expected.clone();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected exactly {wanted:?}, got {body}"
        );
        // An identifier with no recommendation is absent from the answer and is NOT a
        // per-resource failure of the request: `errors` carries the instances an analysis
        // rejected as unsupported, which this inventory holds none of.
        assert_eq!(
            reported_error_identifiers(&body),
            Vec::<String>::new(),
            "case {case:?}: expected no errors entry, got {body}"
        );
    }

    // The instances are the ones of the endpoint's own Region: Amazon EC2 placed every instance
    // of this inventory in a zone of `us-east-1`, so another Region's endpoint analyses none of
    // them.
    let (status, body) = call_in_region(
        &router,
        "eu-west-1",
        "GetEC2InstanceRecommendations",
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "another Region's endpoint: got {body}");
    assert_eq!(
        body["instanceRecommendations"],
        json!([]),
        "another Region's endpoint analyses its own Region's instances, got {body}"
    );
}

/// The `Filters` of this surface select on the ANALYSIS: a filter matches on the member it
/// names, several values are ORed, several filters are ANDed, and a filter carrying no values
/// constrains nothing.
#[tokio::test]
async fn filters_select_by_the_analysis_they_name() {
    let (router, _engine) = emulator_with_corpus().await;
    let all = reported_arns(&recommendations(&router, "the whole inventory", json!({})).await);

    // (case, filters, the instances reported)
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "one Finding value",
            json!([{"name": "Finding", "values": ["Underprovisioned"]}]),
            vec![instance_arn(SIZED_UP)],
        ),
        (
            "two Finding values",
            json!([{"name": "Finding", "values": ["Underprovisioned", "Optimized"]}]),
            vec![instance_arn(SIZED_UP), instance_arn(ALREADY_RIGHT_SIZED)],
        ),
        (
            "the Finding the analysis reached for the instance it would size down",
            json!([{"name": "Finding", "values": ["Overprovisioned"]}]),
            vec![instance_arn(SIZED_DOWN)],
        ),
        (
            "one FindingReasonCodes value",
            json!([{"name": "FindingReasonCodes", "values": ["MemoryOverprovisioned"]}]),
            vec![instance_arn(SIZED_DOWN)],
        ),
        (
            "the other FindingReasonCodes value",
            json!([{"name": "FindingReasonCodes", "values": ["MemoryUnderprovisioned"]}]),
            vec![instance_arn(SIZED_UP)],
        ),
        (
            "an InferredWorkloadTypes value",
            json!([{"name": "InferredWorkloadTypes", "values": ["PostgreSql"]}]),
            vec![instance_arn(SIZED_DOWN)],
        ),
        (
            "an InferredWorkloadTypes value no guest runs",
            json!([{"name": "InferredWorkloadTypes", "values": ["AmazonEmr"]}]),
            Vec::new(),
        ),
        (
            "the RecommendationSourceType this reader reports",
            json!([{"name": "RecommendationSourceType", "values": ["Ec2Instance"]}]),
            all.clone(),
        ),
        (
            // The other resource type `Filter$values` admits for this name: well formed, and
            // no instance recommendation is of it, so the filter selects nothing.
            "the other RecommendationSourceType this filter admits",
            json!([{"name": "RecommendationSourceType", "values": ["AutoScalingGroup"]}]),
            Vec::new(),
        ),
        (
            "two filters, ANDed",
            json!([
                {"name": "Finding", "values": ["Overprovisioned"]},
                {"name": "FindingReasonCodes", "values": ["MemoryOverprovisioned"]},
            ]),
            vec![instance_arn(SIZED_DOWN)],
        ),
        (
            "two filters that select nothing together",
            json!([
                {"name": "Finding", "values": ["Optimized"]},
                {"name": "FindingReasonCodes", "values": ["MemoryOverprovisioned"]},
            ]),
            Vec::new(),
        ),
        (
            "a filter carrying no values",
            json!([{"name": "Finding", "values": []}]),
            all.clone(),
        ),
    ];

    for (case, filters, expected) in rows {
        let body = recommendations(&router, case, json!({"filters": filters})).await;
        let mut reported = reported_arns(&body);
        reported.sort();
        let mut wanted = expected.clone();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected exactly {wanted:?}, got {body}"
        );
    }
}

/// `cpuVendorArchitectures` selects which candidate instance types the options consist of:
/// "when you specify AWS_ARM64 … Compute Optimizer returns recommendations that consist of
/// Graviton instance types only", and the preferences a recommendation says it was generated
/// under name exactly the architectures its options carry.
#[tokio::test]
async fn a_cpu_vendor_architecture_preference_selects_the_options() {
    let (router, _engine) = emulator_with_corpus().await;
    // Read with no preference first: the options the analysis found, one per architecture.
    let body = recommendations(
        &router,
        "no preference",
        json!({"instanceArns": [instance_arn(SIZED_DOWN)]}),
    )
    .await;
    let unrestricted = option_types(&recommendation_for(&body, SIZED_DOWN));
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

    // (case, the preference stated, the option types then reported)
    let rows: Vec<(&str, Option<Value>, Vec<String>)> = vec![
        ("no preference", None, unrestricted.clone()),
        (
            "Graviton only",
            Some(json!({"cpuVendorArchitectures": ["AWS_ARM64"]})),
            of(CPU_ARCHITECTURE_AWS_ARM64),
        ),
        (
            "the current architecture only",
            Some(json!({"cpuVendorArchitectures": ["CURRENT"]})),
            of(CPU_ARCHITECTURE_CURRENT),
        ),
        (
            "both",
            Some(json!({"cpuVendorArchitectures": ["CURRENT", "AWS_ARM64"]})),
            unrestricted.clone(),
        ),
    ];

    for (case, preference, expected) in rows {
        let mut request = json!({"instanceArns": [instance_arn(SIZED_DOWN)]});
        if let Some(preference) = preference {
            request["recommendationPreferences"] = preference;
        }
        let body = recommendations(&router, case, request).await;
        let recommendation = recommendation_for(&body, SIZED_DOWN);
        assert_eq!(
            option_types(&recommendation),
            expected,
            "case {case:?}: expected options {expected:?}, got {recommendation}"
        );
        // Every option is ranked from 1 among the options REPORTED.
        let ranks: Vec<f64> = options(&recommendation)
            .iter()
            .map(|option| number(option, "rank"))
            .collect();
        let wanted: Vec<f64> = (1..=expected.len()).map(|rank| rank as f64).collect();
        assert_eq!(
            ranks, wanted,
            "case {case:?}: expected ranks {wanted:?}, got {recommendation}"
        );
        // "Describes the CPU vendor and architecture for an instance … recommendation": the
        // architectures the reported options actually consist of.
        let architectures: Vec<&str> = expected
            .iter()
            .map(|instance_type| architecture_of(instance_type))
            .collect();
        assert_eq!(
            recommendation["effectiveRecommendationPreferences"]["cpuVendorArchitectures"],
            json!(architectures),
            "case {case:?}: expected the architectures the options consist of, got \
             {recommendation}"
        );
    }
}

/// `maxResults` caps a page and the `nextToken` resumes exactly where the previous page
/// stopped: whatever page size walks the inventory, the sequence it reports is the same one an
/// unpaged read reports, each instance exactly once.
#[tokio::test]
async fn pages_walk_every_recommendation_exactly_once() {
    let (router, _engine) = emulator_with_corpus().await;
    let all = reported_arns(&recommendations(&router, "the unpaged read", json!({})).await);
    assert_eq!(
        all.len(),
        corpus().len(),
        "the whole inventory: expected {} rows, got {all:?}",
        corpus().len()
    );

    // Rows: every page size from one up to one past the sequence, plus `0` — the modelled
    // range's lower bound, which carries no documented meaning and so asks for no size at
    // all, which is the service's own default page.
    for page_size in [0, 1, 2, 3, 4] {
        let case = format!("maxResults {page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut finished = false;
        // One page per row plus one, so a token that never terminates fails the test instead
        // of hanging it.
        for page in 0..=corpus().len() {
            let mut request = json!({"maxResults": page_size});
            if let Some(token) = &token {
                request["nextToken"] = json!(token);
            }
            let body = recommendations(&router, &case, request).await;
            let reported = reported_arns(&body);
            let remaining = all.len() - walked.len();
            let expected_len = if page_size == 0 {
                remaining.min(DEFAULT_PAGE_SIZE)
            } else {
                page_size.min(remaining)
            };
            assert_eq!(
                reported.len(),
                expected_len,
                "case {case:?}: page {page} must carry {expected_len} rows, got {body}"
            );
            walked.extend(reported);
            match body["nextToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => {
                    finished = true;
                    break;
                }
            }
        }
        assert!(
            finished,
            "case {case:?}: the walk did not finish within {} pages: {walked:?}",
            corpus().len() + 1
        );
        assert_eq!(
            walked, all,
            "case {case:?}: a paged walk reports the unpaged sequence, got {walked:?}"
        );
    }
}

/// An input the service cannot honour is REFUSED, never answered with a selection of
/// something else: an account it cannot report on, an ARN that is not an instance's, a filter
/// outside this surface's vocabulary, and a page token it did not issue.
#[tokio::test]
async fn an_unhonourable_request_is_refused() {
    let (router, engine) = emulator_with_corpus().await;
    let before = snapshot(&engine);
    let cross_account = "Invalid permission to access another account. If this is an \
                         organization account, request the management account to enable \
                         service access.";

    // (case, request, the message the refusal carries)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "another account's id",
            json!({"accountIds": ["210987654321"]}),
            cross_account,
        ),
        (
            "an instance ARN of another account",
            json!({"instanceArns": [
                "arn:aws:ec2:us-east-1:210987654321:instance/i-0123456789abcdef0"
            ]}),
            cross_account,
        ),
        (
            "an ARN that is not an instance's",
            json!({"instanceArns": [
                format!("arn:aws:ec2:{REGION}:{ACCOUNT}:volume/vol-0123456789abcdef0")
            ]}),
            "Invalid instance arn.",
        ),
        (
            "a value that is not an ARN at all",
            json!({"instanceArns": ["i-0123456789abcdef0"]}),
            "Invalid instance arn.",
        ),
        (
            "a page token this service did not issue",
            json!({"nextToken": "not-a-token"}),
            "The value supplied for parameter nextToken is not valid.",
        ),
    ];

    for (case, request, message) in rows {
        let reported = refused(&router, case, request).await;
        assert_eq!(
            reported, message,
            "case {case:?}: expected the refusal {message:?}, got {reported:?}"
        );
    }

    // No request may name more instances than this service answers about in one call: the
    // bound is the crate's ([`MAX_REQUESTED_IDENTIFIERS`]), so a list at it is answered and the
    // first list past it is refused, naming the member and the bound.
    let at_the_bound: Vec<String> = (0..MAX_REQUESTED_IDENTIFIERS)
        .map(|index| instance_arn(&format!("i-0c1b2c3d4e5f9{index:05}")))
        .collect();
    let body = recommendations(
        &router,
        "as many instances as the bound allows",
        json!({"instanceArns": at_the_bound}),
    )
    .await;
    assert_eq!(
        reported_error_identifiers(&body),
        Vec::<String>::new(),
        "a list at the bound is answered, and an identifier with no recommendation is no \
         error of the request: got {body}"
    );
    let past_the_bound: Vec<String> = (0..=MAX_REQUESTED_IDENTIFIERS)
        .map(|index| instance_arn(&format!("i-0c1b2c3d4e5f9{index:05}")))
        .collect();
    let message = refused(
        &router,
        "one instance more than the bound allows",
        json!({"instanceArns": past_the_bound}),
    )
    .await;
    assert!(
        message.contains("instanceArns")
            && message.contains(&MAX_REQUESTED_IDENTIFIERS.to_string()),
        "the refusal must name the member and the bound, got {message:?}"
    );

    // A filter value outside the vocabulary the name selects on, and a filter with no name at
    // all: refused naming the member, rather than silently matching nothing.
    for (case, filters) in [
        (
            "a value outside the Finding vocabulary",
            json!([{"name": "Finding", "values": ["Enormous"]}]),
        ),
        (
            "a Finding value valid only for Auto Scaling group results",
            json!([{"name": "Finding", "values": ["NotOptimized"]}]),
        ),
        (
            "a RecommendationSourceType outside the two values this filter admits",
            json!([{"name": "RecommendationSourceType", "values": ["EbsVolume"]}]),
        ),
        ("a filter with no name", json!([{"values": ["Optimized"]}])),
    ] {
        let message = refused(&router, case, json!({"filters": filters})).await;
        assert!(
            message.contains("filters"),
            "case {case:?}: the refusal must name the member, got {message:?}"
        );
    }

    assert_eq!(
        snapshot(&engine),
        before,
        "a refused read must not write to the store"
    );
}

/// The enrollment gate: Compute Optimizer analyses an account's resources only once it has
/// opted in, and only once the analysis that enrollment starts is due — so an account that
/// never opted in is refused with the modelled 403, and one that has just opted in reads the
/// empty sequence rather than an analysis nothing has produced yet.
#[tokio::test]
async fn the_analysis_is_readable_only_once_the_enrollment_makes_it_due() {
    let (router, engine) = emulator_with_engine();
    let specs: Vec<AnalysedInstanceSpec> =
        corpus().iter().map(|instance| instance.spec()).collect();
    record_analysed_instances(&engine, &specs);

    let (status, body) = call(&router, "GetEC2InstanceRecommendations", json!({})).await;
    assert_eq!(
        status, 403,
        "an account that never opted in: expected 403, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "OptInRequiredException",
        "an account that never opted in: expected OptInRequiredException, got {body}"
    );

    opt_in(&router).await;
    let body = recommendations(&router, "just opted in", json!({})).await;
    assert_eq!(
        body["instanceRecommendations"],
        json!([]),
        "the analysis an enrollment starts is not due yet, got {body}"
    );

    // The analysis the enrollment started comes due on the service's own span. What is waited
    // for is that CONDITION — the analysis being readable — looked for again until it holds or
    // a generous deadline passes, so nothing here depends on how fast the host runs.
    let until = Instant::now() + DEADLINE;
    loop {
        let body = recommendations(&router, "the analysis is due", json!({})).await;
        if reported_arns(&body).len() == corpus().len() {
            break;
        }
        assert!(
            Instant::now() < until,
            "once the analysis is due every instance of the inventory is reported, got {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The preferences a recommendation says it was generated under are the account's STORED
/// ones: a longer look-back period is reported as the days analysed, and activating the
/// savings-estimation-mode preference is what makes an option carry its after-discount
/// savings.
#[tokio::test]
async fn the_reported_preferences_are_the_account_s_stored_preferences() {
    let (router, _engine) = emulator_with_corpus().await;

    // (case, the preference written, the days reported, whether an option carries the
    // after-discount member)
    let rows: Vec<(&str, Value, f64, bool)> = vec![
        (
            "a longer look-back period",
            json!({
                "resourceType": "Ec2Instance",
                "scope": {"name": "AccountId", "value": ACCOUNT},
                "lookBackPeriod": "DAYS_93",
            }),
            93.0,
            false,
        ),
        (
            "savings net of discounts",
            json!({
                "resourceType": "Ec2Instance",
                "scope": {"name": "AccountId", "value": ACCOUNT},
                "lookBackPeriod": "DAYS_93",
                "savingsEstimationMode": "AfterDiscounts",
            }),
            93.0,
            true,
        ),
    ];

    for (case, preference, days, after_discounts) in rows {
        let (status, body) =
            call(&router, "PutRecommendationPreferences", preference.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: writing {preference} expected 200, got {status}: {body}"
        );
        let body = recommendations(
            &router,
            case,
            json!({"instanceArns": [instance_arn(SIZED_DOWN)]}),
        )
        .await;
        let recommendation = recommendation_for(&body, SIZED_DOWN);
        assert_eq!(
            number(&recommendation, "lookBackPeriodInDays"),
            days,
            "case {case:?}: expected {days} days analysed, got {recommendation}"
        );
        assert_eq!(
            recommendation["effectiveRecommendationPreferences"]["lookBackPeriod"],
            json!("DAYS_93"),
            "case {case:?}: expected the stored look-back preference, got {recommendation}"
        );
        let option = options(&recommendation)
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected an option: {recommendation}"));
        assert_eq!(
            !option["savingsOpportunityAfterDiscounts"].is_null(),
            after_discounts,
            "case {case:?}: expected the after-discount member reported={after_discounts}, got \
             {option}"
        );
        if after_discounts {
            // This emulator records no Savings Plans or Reserved Instances commitment against
            // the account's spend, so the saving after discounts is the saving before them.
            assert_eq!(
                number(
                    &option["savingsOpportunityAfterDiscounts"]["estimatedMonthlySavings"],
                    "value"
                ),
                number(
                    &option["savingsOpportunity"]["estimatedMonthlySavings"],
                    "value"
                ),
                "case {case:?}: expected the same saving before and after discounts, got {option}"
            );
        }
    }
}

// What the account's UTILIZATION preference does to the option this operation reports.
//
// The rule under test: `UtilizationPreference` is "the preference to control the resource's CPU
// utilization threshold, CPU utilization headroom, and memory utilization headroom", and its
// `metricParameters` are "the parameters to set when customizing the resource utilization
// thresholds" — a `threshold` naming the percentile of the analysed utilization the sizing reads
// ("you can only specify the threshold value for CPU utilization") and a `headroom` giving "the
// headroom value in percentage used for the specified metric parameter". So the capacity a
// rightsizing candidate has to provide is the analysed utilization at that percentile plus that
// headroom, of EVERY resource the instance type sizes: a preference asking for more headroom —
// or reading a higher percentile — leaves a BIGGER instance type as the one the analysis would
// move the workload to, and never a smaller one. With nothing stored the service's documented
// defaults are in force ("CPU utilization: `P99_5` for threshold, `PERCENT_20` for headroom.
// Memory utilization: `PERCENT_20` for headroom").

/// The instance the sizing fixtures below analyse, and the window a projection asks for.
const SIZING_INSTANCE: &str = "i-0c1b2c3d4e5f80010";
/// See [`SIZING_INSTANCE`].
const SIZING_WINDOW_START: i64 = 1_761_000_000;

/// The instance the sizing fixtures read: an `m5.2xlarge` whose CPU observation has a wide
/// SPREAD — 30% on average against a 50% peak — so the percentile a threshold names decides what
/// the sizing reads at all, while its memory stays low enough to leave the CPU the deciding
/// dimension.
fn sizing_corpus() -> AnalysedInstanceSpec {
    AnalysedInstanceSpec::new(SIZING_INSTANCE, "m5.2xlarge")
        .observing(CPU, 50.0, 30.0)
        .observing(MEMORY, 20.0, 20.0)
}

/// An emulator whose account is opted in, whose analysis is DUE and whose inventory holds
/// [`sizing_corpus`].
async fn emulator_with_sizing_corpus() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = emulator_with_engine();
    record_analysed_instances(&engine, &[sizing_corpus()]);
    opt_in(&router).await;
    make_analysis_due(&engine);
    (router, engine)
}

/// A `PutRecommendationPreferences` request storing `utilization_preferences` for the
/// account's Amazon EC2 instances — the one resource type this preference may be set for
/// ("you can only set CPU and memory utilization preferences for the Amazon EC2 instance
/// resource type").
fn utilization_preference(utilization_preferences: Value) -> Value {
    json!({
        "resourceType": "Ec2Instance",
        "scope": {"name": "AccountId", "value": ACCOUNT},
        "utilizationPreferences": utilization_preferences,
    })
}

/// One stored utilization preference entry: the `CustomizableMetricName` and the
/// `metricParameters` set for it.
fn utilization_entry(metric_name: &str, threshold: Option<&str>, headroom: &str) -> Value {
    let mut parameters = json!({"headroom": headroom});
    if let Some(threshold) = threshold {
        parameters["threshold"] = json!(threshold);
    }
    json!({"metricName": metric_name, "metricParameters": parameters})
}

/// The vCPUs of the instance type the read reports as the top option of [`SIZING_INSTANCE`],
/// with the type itself.
async fn top_option(router: &MultiServiceRouter, case: &str) -> (String, f64) {
    let body = recommendations(router, case, json!({})).await;
    let recommendation = recommendation_for(&body, SIZING_INSTANCE);
    let instance_type = option_types(&recommendation)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an option, got {recommendation}"));
    let (vcpus, _, _) = published(&instance_type);
    (instance_type, vcpus)
}

/// The instance types `GetEC2RecommendationProjectedMetrics` projects for the sizing instance,
/// in the order reported.
async fn projected_option_types(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let request = json!({
        "instanceArn": instance_arn(SIZING_INSTANCE),
        "stat": MAXIMUM,
        "period": 3_600,
        "startTime": SIZING_WINDOW_START,
        "endTime": SIZING_WINDOW_START + 3_600,
    });
    let (status, body) =
        call(router, "GetEC2RecommendationProjectedMetrics", request.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {request}, got {status}: {body}"
    );
    body["recommendedOptionProjectedMetrics"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|option| {
            option["recommendedInstanceType"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The utilization preference in force decides HOW BIG the instance type the analysis would
/// move a workload to is: a higher percentile or a wider headroom asks for more capacity, so the
/// option it reports is never smaller than the one a lower percentile or a narrower headroom
/// reports — and every surface of the one analysis reports the same option.
#[tokio::test]
async fn the_utilization_preference_in_force_decides_how_big_the_option_is() {
    // The rows walk the vocabulary from the least capacity a preference can ask for to the
    // most: every `CustomizableMetricThreshold` (`P90` | `P95` | `P99_5`) at a rising
    // `CustomizableMetricHeadroom`, each metric's headroom taken from the values the model
    // lists for THAT metric (`CustomizableMetricParameters$headroom` — CPU utilization:
    // `PERCENT_30 | PERCENT_20 | PERCENT_0`, memory utilization:
    // `PERCENT_30 | PERCENT_20 | PERCENT_10`), so every value either metric admits appears and
    // neither metric is sent one it does not. The documented defaults are in force where
    // nothing is stored. The instance runs an `m5.2xlarge` (8 vCPUs), and its CPU observation
    // averages 30% with a 50% peak, so what each row asks for is a share of those 8 vCPUs that
    // rises along the table.
    let rows: Vec<(&str, Option<Value>)> = vec![
        (
            "the lowest percentile with the narrowest headroom each metric admits",
            Some(json!([
                utilization_entry("CpuUtilization", Some("P90"), "PERCENT_0"),
                utilization_entry("MemoryUtilization", None, "PERCENT_10"),
            ])),
        ),
        (
            "the middle percentile with the default headroom",
            Some(json!([
                utilization_entry("CpuUtilization", Some("P95"), "PERCENT_20"),
                utilization_entry("MemoryUtilization", None, "PERCENT_20"),
            ])),
        ),
        ("nothing stored, so the documented defaults are in force", None),
        (
            "the documented defaults written out",
            Some(json!([
                utilization_entry("CpuUtilization", Some("P99_5"), "PERCENT_20"),
                utilization_entry("MemoryUtilization", None, "PERCENT_20"),
            ])),
        ),
        (
            "the highest percentile with the widest headroom",
            Some(json!([
                utilization_entry("CpuUtilization", Some("P99_5"), "PERCENT_30"),
                utilization_entry("MemoryUtilization", None, "PERCENT_30"),
            ])),
        ),
    ];

    let mut previous: Option<(String, f64)> = None;
    for (case, preference) in rows {
        // A fresh emulator per row, so each row is read under exactly the preference it
        // states.
        let (router, _engine) = emulator_with_sizing_corpus().await;
        if let Some(stored) = &preference {
            put_preference(&router, &utilization_preference(stored.clone())).await;
        }
        let (instance_type, vcpus) = top_option(&router, case).await;
        if let Some((previous_type, previous_vcpus)) = &previous {
            assert!(
                vcpus >= *previous_vcpus,
                "case {case:?}: asking for more capacity cannot report a smaller option than \
                 {previous_type} ({previous_vcpus} vCPUs), got {instance_type} ({vcpus} vCPUs)"
            );
        }
        previous = Some((instance_type.clone(), vcpus));

        // The option the reader reports is the option the projection projects onto: both apply
        // the same sizing, so neither can report an option the other leaves out.
        let projected = projected_option_types(&router, case).await;
        let body = recommendations(&router, case, json!({})).await;
        assert_eq!(
            projected,
            option_types(&recommendation_for(&body, SIZING_INSTANCE)),
            "case {case:?}: the reader and the projection must report the same options"
        );
        // The preference a recommendation says it was generated under is the one the option
        // above was selected with, so a read cannot report a parameter it did not apply.
        if let Some(stored) = &preference {
            assert_eq!(
                recommendation_for(&body, SIZING_INSTANCE)["effectiveRecommendationPreferences"]
                    ["utilizationPreferences"],
                *stored,
                "case {case:?}: the read must report the stored utilization preference"
            );
        }
    }

    // The widest ask reports a bigger option than the narrowest: the preference is observable
    // in the answer rather than inert.
    let (router, _engine) = emulator_with_sizing_corpus().await;
    put_preference(
        &router,
        &utilization_preference(json!([
            utilization_entry("CpuUtilization", Some("P90"), "PERCENT_0"),
            utilization_entry("MemoryUtilization", None, "PERCENT_10"),
        ])),
    )
    .await;
    let (_, narrow) = top_option(&router, "the narrowest ask").await;
    let (router, _engine) = emulator_with_sizing_corpus().await;
    put_preference(
        &router,
        &utilization_preference(json!([
            utilization_entry("CpuUtilization", Some("P99_5"), "PERCENT_30"),
            utilization_entry("MemoryUtilization", None, "PERCENT_30"),
        ])),
    )
    .await;
    let (_, wide) = top_option(&router, "the widest ask").await;
    assert!(
        wide > narrow,
        "the widest ask must report an option with more vCPUs than the narrowest, got {wide} \
         against {narrow}"
    );
}
