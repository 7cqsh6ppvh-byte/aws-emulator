// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 instances Compute Optimizer has analysed FOR AN ACCOUNT.
//!
//! Compute Optimizer "generates recommendations for Amazon Elastic Compute Cloud (Amazon EC2)
//! instances that meet a specific set of requirements" from the utilization it observes on an
//! instance the account OWNS, so the instances it can report are the account's own inventory
//! and nothing else: an instance no EC2 instance of the account corresponds to has no
//! recommendation to report, and an account that runs no instance at all reads the empty list.
//! The inventory is Amazon EC2's own store — the service that owns an instance — and the
//! utilization is what is published for that instance: the `AWS/EC2` series Amazon EC2
//! publishes about it, and, for its memory, the CloudWatch agent series the Compute Optimizer
//! User Guide names ([`AGENT_MEMORY_METRIC`]).
//!
//! The same shape as the other inventory analyses of this service: the Amazon EBS analysis
//! reads the Amazon EC2 inventory and the `AWS/EBS` series ([`super::ebs_inventory`]), the
//! Amazon ECS analysis the ECS inventory and the `AWS/ECS` series ([`super::ecs_analysis`]),
//! the database analysis the Amazon RDS inventory ([`super::rds_inventory`]) and the Lambda
//! analysis the AWS Lambda inventory ([`super::lambda_inventory`]).
//!
//! [`analysed_instances`] is the ONE selection every Amazon EC2 instance surface of this
//! service reads — the recommendation reader, the projection of its options' metrics, the
//! summary that counts those rows and the export of the same rows — so no two of them can
//! disagree about which instances the account has an analysis for. What is DERIVED from one
//! observation lives in [`super::instances`].
//!
//! Reads only: the Amazon EC2 inventory and the CloudWatch series are another service's state,
//! and nothing here writes to either, nor to this service's own store. Each store is read
//! under its OWN lock, taken and released in turn, so no two of them are ever held at once;
//! and the sweep is bounded by [`MAX_ANALYSED_INSTANCES`], so no number of instances another
//! service's store holds can size the work one request does.

use std::sync::LazyLock;

use super::*;

use ::service_com_amazonaws_ec2_amazonec2 as ec2;

use crate::ops::types::METRIC_NAME_VALUES;

/// The CloudWatch namespace Amazon EC2 publishes an instance's utilization in, and the
/// dimension that identifies ONE instance's series in it.
///
/// Taken from the service that AUTHORS them (`ec2::state::instance_telemetry`) rather than
/// spelled again here, so the series this analysis reads are the series that service writes.
pub const EC2_METRIC_NAMESPACE: &str = ec2::state::instance_telemetry::NAMESPACE;
/// See [`EC2_METRIC_NAMESPACE`].
pub const EC2_INSTANCE_DIMENSION: &str = ec2::state::instance_telemetry::INSTANCE_ID_DIMENSION;

/// The namespace the CloudWatch agent publishes a guest's own measurements under, and the
/// measurement the memory utilization of an instance is read from.
///
/// Amazon EC2 publishes no memory series about an instance — memory is measured INSIDE the
/// guest — so "Compute Optimizer requires the CloudWatch agent" for it and names the series it
/// reads: the agent's `mem_used_percent` measurement, published in its own namespace
/// (`ec2::state::guest_cloudwatch_agent::DEFAULT_NAMESPACE`, the namespace an agent whose
/// configuration names none publishes under) under the same instance dimension. An instance no
/// agent publishes that measurement for has no memory observation at all, and the analysis then
/// states nothing about its memory rather than a figure nothing measured.
pub const AGENT_METRIC_NAMESPACE: &str = ec2::state::guest_cloudwatch_agent::DEFAULT_NAMESPACE;
/// See [`AGENT_METRIC_NAMESPACE`].
pub const AGENT_MEMORY_METRIC: &str = "mem_used_percent";

/// How many instances ONE analysis builds a row for, whatever the Amazon EC2 inventory holds:
/// the ceiling of the sweep itself, so the work behind a read is bounded by a number THIS
/// service states rather than by how many instances a caller launched.
///
/// Stated as a multiple of the largest page any reader of this service hands out
/// ([`MAX_PAGE_SIZE`]) rather than as a figure of its own, so the bound can never cut a page
/// short; past it the sweep stops rather than growing with the inventory. The same bound the
/// Lambda sweep of this service takes ([`MAX_ANALYSED_FUNCTION_VERSIONS`]).
pub const MAX_ANALYSED_INSTANCES: usize = 2 * MAX_PAGE_SIZE;

/// How many datapoints of one published series ONE analysis folds, and how many intervals of a
/// COUNT series it folds them into, for the same reason: a caller can publish a series without
/// limit, so what this service reads out of one per request is bounded here.
const MAX_ANALYSED_SAMPLES: usize = 2_000;

/// How one published series is READ: as the percentage it measures, or as the per-second rate
/// of the count it totals over the period a datapoint stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// A series published as a percentage (`CPUUtilization` is "the percentage of allocated
    /// EC2 compute units that are currently in use on the instance"), reported as that
    /// percentage.
    Percentage,
    /// A series published as a COUNT over the datapoint's period (`NetworkIn` is "the number
    /// of bytes received on all network interfaces by the instance" in the period), reported as
    /// the per-second rate that count came to — which is what every `*_PER_SECOND` member of
    /// this API's metric vocabulary carries.
    Rate,
}

/// The published series this analysis reads, each as `(namespace, published metric, the
/// `MetricName` this API reports it as, how it is read)`.
///
/// Left columns: the series the service that owns the measurement publishes — the `AWS/EC2`
/// instance metrics Amazon EC2 documents for one instance
/// (`ec2::state::instance_telemetry::INSTANCE_METRICS`), and the agent measurement an
/// instance's memory is observed with ([`AGENT_MEMORY_METRIC`]). Right columns: the member of
/// this API's own metric vocabulary ([`METRIC_NAME_VALUES`]) that measures the same thing, and
/// the reading that turns one into the other. A series the account published nothing of in the
/// look-back window is reported on no member at all, rather than as a zero nobody observed.
///
/// The `EBS_*` and `GPU_*` members of that vocabulary are NOT among them: a per-instance
/// Amazon EBS or accelerator series is published by nothing in this emulator, so the analysis
/// records no observation of one instead of inventing one.
const ANALYSED_SERIES: &[(&str, &str, &str, Reading)] = &[
    (
        EC2_METRIC_NAMESPACE,
        "CPUUtilization",
        METRIC_CPU,
        Reading::Percentage,
    ),
    (
        AGENT_METRIC_NAMESPACE,
        AGENT_MEMORY_METRIC,
        METRIC_MEMORY,
        Reading::Percentage,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "NetworkIn",
        "NETWORK_IN_BYTES_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "NetworkOut",
        "NETWORK_OUT_BYTES_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "NetworkPacketsIn",
        "NETWORK_PACKETS_IN_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "NetworkPacketsOut",
        "NETWORK_PACKETS_OUT_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "DiskReadOps",
        "DISK_READ_OPS_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "DiskWriteOps",
        "DISK_WRITE_OPS_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "DiskReadBytes",
        "DISK_READ_BYTES_PER_SECOND",
        Reading::Rate,
    ),
    (
        EC2_METRIC_NAMESPACE,
        "DiskWriteBytes",
        "DISK_WRITE_BYTES_PER_SECOND",
        Reading::Rate,
    ),
];

/// The MiB in one GiB, for reading an instance type's memory (which the Amazon EC2 catalog
/// publishes in MiB) as the GiB a capacity comparison and a price are stated in.
const MIB_PER_GIB: f64 = 1_024.0;

/// The analysed Amazon EC2 instances of one account at the endpoint of `region`, in instance-id
/// order — the order every reader reports and pages them in, so a page boundary is stable
/// across calls.
///
/// An instance becomes an analysed resource only once the analysis has something to compute
/// from, which is the "specific set of requirements" Compute Optimizer documents for an
/// instance: the account is enrolled and the analysis its enrollment started is due
/// ([`Enrollment::analysis_visible`], the gate every reader of this service applies), Amazon
/// EC2 still holds the instance in this endpoint's Region and is RUNNING it (Compute Optimizer
/// analyses the workload an instance runs, so an instance that is starting, stopped or on its
/// way out has no workload to analyse), its instance type is one the Amazon EC2 catalog
/// publishes a capacity for, and the account has published CPU utilization for it in the
/// look-back window — the series an instance type is sized against, and so the one the analysis
/// cannot do without. An instance that fails any of those is absent from the answer — the state
/// of every instance of a freshly enrolled account, which Compute Optimizer has accumulated no
/// metric history for yet — rather than reported with an invented finding.
///
/// Two bounded passes, each under ONE store's lock: WHICH instances this endpoint analyses and
/// what each runs is snapshotted from the Amazon EC2 store, then what was published for each is
/// read from the metric store.
pub fn analysed_instances<Eng: Send + Sync + 'static>(
    engine: &Eng,
    store: &ComAmazonawsComputeoptimizerComputeoptimizerserviceState,
    region: &str,
    account_id: &str,
    now: f64,
) -> Vec<ObservedInstance> {
    // The gate every recommendation reader applies, ahead of any inventory read: an account
    // that never opted in, one that opted out and one that has just opted in hold no analysis
    // at all, whatever their inventory holds.
    if !store.enrollment.analysis_visible() {
        return Vec::new();
    }
    // The inventory holds the resources of the ONE account this emulator presents
    // ([`engine::emulator_account_id`]), so an account the request named that is not it — a
    // member account of the organization this service records — owns no instance here and has
    // no inventory swept on its behalf.
    if account_id != ::engine::emulator_account_id() {
        return Vec::new();
    }
    // An emulator that does not hold the Amazon EC2 inventory, or the metric store the analysis
    // reads, has no instance to analyse — the same answer as an account that runs none —
    // rather than a recommendation computed from an input nothing provided.
    let (Some(inventory), Some(observations)) = (
        ec2::state::service_state(engine),
        cloudwatch::state::service_state(engine),
    ) else {
        return Vec::new();
    };
    // Pass one, under the Amazon EC2 store's lock alone: the instances of this Region and what
    // each of them runs. The lock is released before the metric store is read.
    let candidates = analysed_candidates(&inventory.lock(), region);
    // Pass two, under the metric store's lock alone: what was published for each of them.
    let observations = observations.lock();
    candidates
        .into_iter()
        .filter_map(|candidate| {
            observed_instance(store, &observations, candidate, region, account_id, now)
        })
        .collect()
}

/// One instance this endpoint analyses, as the Amazon EC2 inventory describes it: the parts of
/// the record the analysis reads, taken while that store's lock is held so the lock is not held
/// while anything else is read.
#[derive(Debug, Clone)]
struct AnalysedCandidate {
    /// The EC2 instance id, which is this analysis's key.
    instance_id: String,
    /// The configuration the instance runs today: the type Amazon EC2 holds for it, read
    /// through [`instance_configuration`].
    current: InstanceConfiguration,
    /// Whether the hour of this instance carries a Windows licence premium
    /// ([`windows_licence`]), which is the basis a candidate type's hour is priced on too.
    windows_licence: bool,
    /// The `InstanceState` Amazon EC2 holds for it.
    instance_state: String,
    /// Its tags, as Amazon EC2 holds them.
    tags: Vec<(String, String)>,
    /// The `InferredWorkloadType`s the applications running in its guest give it
    /// ([`inferred_workload_types`]).
    inferred_workload_types: Vec<String>,
}

/// The instances of `region` this analysis builds a row for, in instance-id order, up to
/// [`MAX_ANALYSED_INSTANCES`].
///
/// Amazon EC2 holds its instances unordered (by id, in a hash map), and every reader of this
/// service pages its answer by a boundary identifier, so the sweep orders them by instance id:
/// one order, stable across calls, whatever order the inventory iterates in. The rows KEPT are
/// the lowest ids, and an instance above the ceiling costs one comparison rather than a row, so
/// neither the rows nor the allocation behind them grows with the inventory.
fn analysed_candidates(
    inventory: &ec2::state::ComAmazonawsEc2Amazonec2State,
    region: &str,
) -> Vec<AnalysedCandidate> {
    let live = ::std::time::Instant::now();
    let mut candidates: BTreeMap<String, AnalysedCandidate> = BTreeMap::new();
    for record in inventory.instances.values() {
        if instance_region(record) != region {
            continue;
        }
        // Compute Optimizer analyses the workload an instance is RUNNING, so an instance whose
        // guest is not up — one still starting, one stopped, one on its way out — is not one
        // the analysis has a workload for. The state is the Amazon EC2 store's own, settled by
        // that service's clock; this only reads it ([`instance_state`]).
        let instance_state = instance_state(record, live);
        if instance_state != ec2::state::InstanceStateName::Running {
            continue;
        }
        // The ceiling of the sweep: once this many rows are held, an instance whose id sits
        // past the last of them is no row at all, so nothing is built for it.
        if candidates.len() >= MAX_ANALYSED_INSTANCES
            && candidates
                .last_key_value()
                .is_some_and(|(held, _)| *held <= record.instance_id)
        {
            continue;
        }
        let windows_licence = windows_licence(inventory, record);
        let Some(current) = instance_configuration(record, windows_licence) else {
            continue;
        };
        candidates.insert(
            record.instance_id.clone(),
            AnalysedCandidate {
                instance_id: record.instance_id.clone(),
                current,
                windows_licence,
                instance_state: instance_state.as_str().to_string(),
                tags: record
                    .tags
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                inferred_workload_types: inferred_workload_types(&record.guest_runtime),
            },
        );
        if candidates.len() > MAX_ANALYSED_INSTANCES {
            candidates.pop_last();
        }
    }
    candidates.into_values().collect()
}

/// The Region one stored instance is in: the Region of the Availability Zone it was placed in
/// ([`ec2::state::region_of_zone_name`], Amazon EC2's own reading of which Region a zone belongs
/// to) — the same reading the Amazon EBS analysis of this service takes of a volume's zone.
fn instance_region(record: &ec2::state::InstanceRecord) -> &str {
    ec2::state::region_of_zone_name(&record.placement_az)
}

/// The state one stored instance is in AT `live`: the last state the clock already owes it
/// ([`ec2::state::InstanceRecord::owed_transitions`], Amazon EC2's own reading of where an
/// instance is headed), and the state the record holds where the clock owes it nothing yet.
///
/// Read rather than materialised: the move belongs to the store that owns the instance, and a
/// reporting operation of THIS service writes to no store at all.
fn instance_state(
    record: &ec2::state::InstanceRecord,
    live: ::std::time::Instant,
) -> ec2::state::InstanceStateName {
    record
        .owed_transitions()
        .into_iter()
        .filter(|(_, due_at)| *due_at <= live)
        .map(|(state, _)| state)
        .next_back()
        .unwrap_or(record.state)
}

/// The configuration one stored instance runs today, or `None` for an instance whose type the
/// Amazon EC2 catalog publishes no capacity for — which this analysis can compare with no other
/// type, and so has no finding to reach for.
fn instance_configuration(
    record: &ec2::state::InstanceRecord,
    windows_licence: bool,
) -> Option<InstanceConfiguration> {
    let published = ec2::state::instance_type_record(&record.instance_type)?;
    Some(type_configuration(&published, windows_licence))
}

/// Whether the hour of `record` carries a Windows licence premium: its AMI's own platform —
/// "`Some(Windows)` for a Windows image" — which is what makes the On-Demand hour of a Windows
/// instance sit above the hour of a Linux instance of the same type.
fn windows_licence(
    inventory: &ec2::state::ComAmazonawsEc2Amazonec2State,
    record: &ec2::state::InstanceRecord,
) -> bool {
    record
        .image_id
        .as_deref()
        .and_then(|image_id| inventory.images.get(image_id))
        .and_then(|image| image.platform.as_deref())
        .is_some_and(|platform| platform == ec2::state::IMAGE_PLATFORM_WINDOWS)
}

/// One instance type as this analysis compares it: the capacity the Amazon EC2 catalog publishes
/// for it and what one hour of it costs, priced `windows_licence` or not.
///
/// Every figure comes from the service that publishes instance types: its vCPUs and its memory
/// are the catalog's own ([`ec2::state::InstanceTypeRecord`]), and the price is that service's
/// ONE On-Demand hour ([`ec2::state::on_demand_hour_micros`], "every operation that prices an
/// instance hour prices it from the same basis") — so what this analysis says an instance costs
/// and what Amazon EC2 charges for the same hour cannot disagree, and a larger size of a family
/// costs more than a smaller one.
fn type_configuration(
    published: &ec2::state::InstanceTypeRecord,
    windows_licence: bool,
) -> InstanceConfiguration {
    InstanceConfiguration {
        instance_type: published.instance_type.clone(),
        vcpus: f64::from(published.default_vcpus.max(0)),
        memory_gib: memory_gib(published.memory_mib),
        hourly_price: hourly_price(ec2::state::on_demand_hour_micros(published, windows_licence)),
        architecture: vendor_architecture(&published.architecture).to_string(),
    }
}

/// An instance type's memory in GiB, from the MiB the Amazon EC2 catalog publishes it in.
#[allow(clippy::cast_precision_loss)]
fn memory_gib(memory_mib: i64) -> f64 {
    memory_mib.max(0) as f64 / MIB_PER_GIB
}

/// An On-Demand hour in [`CURRENCY_USD`], from the micro-dollars Amazon EC2 prices one in.
#[allow(clippy::cast_precision_loss)]
fn hourly_price(micros: u64) -> f64 {
    micros as f64 / ec2::state::MICROS_PER_DOLLAR as f64
}

/// The `CpuVendorArchitecture` an instance type of the Amazon EC2 architecture `architecture`
/// runs under: [`CPU_ARCHITECTURE_AWS_ARM64`] for a Graviton type — "when you specify
/// `AWS_ARM64` … Compute Optimizer returns recommendations that consist of Graviton instance
/// types only", and an AWS Graviton processor is the `arm64` architecture Amazon EC2 publishes —
/// and [`CPU_ARCHITECTURE_CURRENT`] for every other, the architecture an instance of them runs
/// today.
fn vendor_architecture(architecture: &str) -> &'static str {
    if architecture.starts_with("arm64") {
        CPU_ARCHITECTURE_AWS_ARM64
    } else {
        CPU_ARCHITECTURE_CURRENT
    }
}

/// The `InferredWorkloadType`s one instance's guest gives it: "the applications that might be
/// running on the instance as inferred by Compute Optimizer".
///
/// What an instance is running is a fact of its GUEST, which Amazon EC2 holds: the programs the
/// machine has installed, the ones it runs and the ones listening on a port
/// (`ec2::state::guest_services::GuestRuntime`). So a workload type is inferred from the daemon
/// of that workload being on the machine — the inference AWS states no rule for — rather than
/// claimed for an instance whose guest runs nothing. Each entry of [`WORKLOAD_DAEMONS`] names
/// the programs one modelled workload type runs, and the types are reported in that catalog's
/// order so two reads of one instance report them alike.
fn inferred_workload_types(runtime: &ec2::state::GuestRuntime) -> Vec<String> {
    let listening: Vec<&str> = runtime
        .listening
        .values()
        .map(|server| server.program.as_str())
        .collect();
    let runs = |program: &str| {
        runtime.running.contains(program)
            || runtime.installed.contains(program)
            || listening.contains(&program)
    };
    WORKLOAD_DAEMONS
        .iter()
        .filter(|(_, daemons)| daemons.iter().any(|daemon| runs(daemon)))
        .map(|(workload, _)| (*workload).to_string())
        .collect()
}

/// Each `InferredWorkloadType` the model declares
/// (`crate::ops::types::INFERRED_WORKLOAD_TYPE_VALUES`) paired with the programs that workload
/// RUNS on a machine — the daemon each of those applications is started as, which is the name
/// a guest's own process and package lists carry it under.
///
/// One row per workload type the model names, so neither list can drift out of step with the
/// other unnoticed; a type whose daemon no guest of this emulator runs is simply inferred for
/// nobody.
const WORKLOAD_DAEMONS: &[(&str, &[&str])] = &[
    ("AmazonEmr", &["emr", "emr-instance-controller"]),
    ("ApacheCassandra", &["cassandra"]),
    ("ApacheHadoop", &["hadoop", "hdfs", "yarn"]),
    ("Memcached", &["memcached"]),
    ("Nginx", &["nginx"]),
    ("PostgreSql", &["postgres", "postgresql"]),
    ("Redis", &["redis", "redis-server"]),
    ("Kafka", &["kafka"]),
    ("SQLServer", &["sqlservr", "mssql-server"]),
];

/// One instance of the account's Amazon EC2 inventory as the analysis this service reports, or
/// `None` for one it has nothing to compute a recommendation from (see [`analysed_instances`]).
fn observed_instance(
    store: &ComAmazonawsComputeoptimizerComputeoptimizerserviceState,
    observations: &cloudwatch::state::ComAmazonawsCloudwatchGraniteserviceversion20100801State,
    candidate: AnalysedCandidate,
    region: &str,
    account_id: &str,
    now: f64,
) -> Option<ObservedInstance> {
    debug_assert!(
        ANALYSED_SERIES
            .iter()
            .all(|(_, _, reported, _)| METRIC_NAME_VALUES.contains(reported)),
        "an analysed series may only be reported as a modelled MetricName"
    );
    debug_assert!(
        WORKLOAD_DAEMONS
            .iter()
            .all(|(workload, _)| INFERRED_WORKLOAD_TYPE_VALUES.contains(workload)),
        "the catalog may only infer modelled InferredWorkloadType values"
    );
    let arn_resource = format!("instance/{}", candidate.instance_id);
    let resource_arn = resource_arn_in("ec2", region, account_id, &arn_resource);
    // The preferences in force for THIS instance, by the one scope precedence this service
    // resolves a preference with: the look-back period is the window the analysis folds, so the
    // utilization it reads is the utilization the recommendation says it was generated over, and
    // the utilization preference states the capacity a candidate instance type has to provide.
    let preferences =
        store.effective_preferences_for(&resource_arn, RESOURCE_TYPE_EC2_INSTANCE, account_id);
    let oldest = now - look_back_period_in_days(&preferences.look_back_period) * SECONDS_PER_DAY;
    let utilization = observed_utilization(observations, &candidate.instance_id, oldest, now);
    // "Compute Optimizer generates recommendations for ... instances that meet a specific set of
    // requirements": the utilization observed on the instance over the look-back period is the
    // analysis's input, so an instance the account published none for has no recommendation at
    // all. CPU is the series the instance type is sized against, so it is the one the analysis
    // cannot do without.
    if !utilization
        .iter()
        .any(|metric| metric.name == METRIC_CPU && metric.statistic == METRIC_STATISTIC_MAXIMUM)
    {
        return None;
    }
    let mut observed = ObservedInstance {
        instance_id: candidate.instance_id,
        account_id: account_id.to_string(),
        current: candidate.current,
        candidates: Vec::new(),
        utilization,
        finding_reason_codes: Vec::new(),
        current_performance_risk: PERFORMANCE_RISK_VERY_LOW.to_string(),
        inferred_workload_types: candidate.inferred_workload_types,
        instance_state: candidate.instance_state,
        tags: candidate.tags,
    };
    observed.candidates =
        recommended_candidates(&observed, &preferences, candidate.windows_licence);
    observed.finding_reason_codes = finding_reason_codes(&observed, &preferences);
    observed.current_performance_risk = current_performance_risk(&observed);
    Some(observed)
}

/// What the account published for one instance over the window `oldest..now`, as the
/// observations a recommendation is computed from: for each [`ANALYSED_SERIES`] row the window
/// holds a datapoint of, the peak the series reached and its average over the window.
///
/// Both statistics are recorded because the sizing reads the percentile of the metric's
/// distribution the utilization preference in force names
/// ([`ObservedInstance::analysed_utilization`], over [`utilization_at_percentile`]), which is
/// anchored on the two; a reader of this API reports the peak alone — "the Compute Optimizer
/// API, Command Line Interface (CLI), and SDKs return utilization metrics using only the
/// `Maximum` statistic".
///
/// A percentage series is folded as CloudWatch itself would fold the window
/// ([`cloudwatch::state::BasicStatistics`], the fold `GetMetricStatistics` aggregates a period
/// with). A COUNT series is read as the per-second rate of each interval it was published in
/// ([`cloudwatch::state::StoredDatum::aggregated_span`]) and folded over those rates, because
/// what this API's `*_PER_SECOND` members carry is a rate rather than a total.
fn observed_utilization(
    observations: &cloudwatch::state::ComAmazonawsCloudwatchGraniteserviceversion20100801State,
    instance_id: &str,
    oldest: f64,
    now: f64,
) -> Vec<ObservedInstanceMetric> {
    let mut observed: Vec<ObservedInstanceMetric> = Vec::new();
    for (namespace, published, reported, reading) in ANALYSED_SERIES {
        let key = cloudwatch::state::MetricKey {
            namespace: (*namespace).to_string(),
            metric_name: (*published).to_string(),
            dimensions: [(
                EC2_INSTANCE_DIMENSION.to_string(),
                instance_id.to_string(),
            )]
            .into_iter()
            .collect(),
        };
        let Some(data) = observations.metrics.get(&key) else {
            continue;
        };
        let Some((peak, average)) = folded_series(data, *reading, oldest, now) else {
            continue;
        };
        observed.push(ObservedInstanceMetric {
            name: (*reported).to_string(),
            statistic: METRIC_STATISTIC_MAXIMUM.to_string(),
            value: peak,
        });
        observed.push(ObservedInstanceMetric {
            name: (*reported).to_string(),
            statistic: METRIC_STATISTIC_AVERAGE.to_string(),
            value: average,
        });
    }
    observed
}

/// The peak and the average of one series over the window `oldest..now`, read as `reading`
/// says, or `None` when the account published nothing of it in that window.
///
/// A datapoint whose aggregates are not finite describes no utilization, so it is left out of
/// the fold exactly as one outside the window is — the same rule the other analyses of this
/// service fold a series by. At most [`MAX_ANALYSED_SAMPLES`] datapoints of a percentage series
/// and as many intervals of a rate series are folded, so a series a caller published without
/// limit costs a bounded fold; and a fold that reached no finite figure is no observation.
fn folded_series(
    data: &[cloudwatch::state::StoredDatum],
    reading: Reading,
    oldest: f64,
    now: f64,
) -> Option<(f64, f64)> {
    let in_window = |datum: &&cloudwatch::state::StoredDatum| {
        datum.timestamp_secs.is_finite()
            && datum.minimum.is_finite()
            && datum.maximum.is_finite()
            && datum.sum.is_finite()
            && datum.sample_count.is_finite()
            && datum.aggregated_instant() >= oldest
            && datum.aggregated_instant() <= now
    };
    let analysed = || data.iter().filter(in_window).take(MAX_ANALYSED_SAMPLES);
    if reading == Reading::Percentage {
        let folded = cloudwatch::state::BasicStatistics::of(analysed());
        let peak = folded.named(METRIC_STATISTIC_MAXIMUM)?;
        let average = folded.average().unwrap_or(peak);
        return (peak.is_finite() && average.is_finite()).then_some((peak, average));
    }
    // A count series is a rate per interval, so the intervals are folded first and the peak and
    // the average are taken over those rates.
    let mut rates: BTreeMap<i64, f64> = BTreeMap::new();
    for datum in analysed() {
        let at = datum.aggregated_instant() as i64;
        let rate = datum.sum.max(0.0) / datum.aggregated_span();
        let observed = rates.entry(at).or_insert(0.0);
        *observed += rate;
    }
    if rates.is_empty() {
        return None;
    }
    let peak = rates.values().copied().fold(f64::NEG_INFINITY, f64::max);
    #[allow(clippy::cast_precision_loss)]
    let average = rates.values().sum::<f64>() / rates.len() as f64;
    (peak.is_finite() && average.is_finite()).then_some((peak, average))
}

/// The candidate instance types the analysis found for `observed`, best first — the options
/// every reader of its recommendation reports, under the preferences in force for it.
///
/// A candidate has to CARRY the analysed workload: it must provide, of every resource the
/// instance type sizes, the capacity the utilization preference in force states
/// ([`ObservedInstance::required_capacity`] — the analysed utilization at the percentile the
/// preference reads, with the headroom it keeps on top), and at least what the instance has
/// today of a resource the analysis observed NOTHING of, since an analysis that measured no
/// memory cannot find memory to give back.
///
/// Among the types that do, the analysis reports the SMALLEST one per `CpuVendorArchitecture` —
/// the least vCPUs, then the least memory, then the cheapest hour of those — which is the same
/// sizing rule this service applies to an Amazon ECS task and an Amazon RDS DB instance ("the
/// smallest size the catalog offers that holds what both dimensions need"). One per architecture
/// is what still offers a Graviton option a request can ask for on its own: "when you specify
/// `AWS_ARM64` … Compute Optimizer returns recommendations that consist of Graviton instance
/// types only".
///
/// An option is a MOVE the analysis would make: a type that takes no specification DOWN is no
/// rightsizing option of an instance whose own type already carries its workload — "an instance
/// is `Overprovisioned` if at least one specification … can be sized down" — so such an instance
/// is reported `Optimized` with no option at all. An instance whose type does not carry the
/// workload is sized UP, and then the smallest type that does carry it is the option.
///
/// The options are ranked cheapest first, so the top option — "the top recommendation option is
/// ranked as 1" — is the one adopting which saves most.
///
/// The candidates are the CURRENT-GENERATION types Amazon EC2 publishes
/// ([`instance_type_catalog`]), so a type this analysis recommends is a type an instance could
/// actually be launched with today.
fn recommended_candidates(
    observed: &ObservedInstance,
    preferences: &EffectivePreferences,
    windows_licence: bool,
) -> Vec<InstanceConfiguration> {
    // What the workload needs of each resource the instance type sizes. A resource the analysis
    // observed nothing of states the capacity the instance runs today.
    let required = |metric_name: &str| {
        observed
            .required_capacity(metric_name, preferences)
            .or_else(|| observed.current.metric_capacity(metric_name))
            .unwrap_or(0.0)
    };
    let required_vcpus = required(METRIC_CPU);
    let required_memory_gib = required(METRIC_MEMORY);
    // A candidate sized exactly at a figure a share and a headroom were multiplied into is
    // admitted whichever way the last bit of that arithmetic fell — the tolerance the reader of
    // these options applies to the same comparison.
    let carries = |required: f64, provided: f64| required <= provided * (1.0 + SIZING_TOLERANCE);
    // An instance whose own type carries its workload is one the analysis would LEAVE where it
    // is unless the move takes a specification down: "Overprovisioned if at least one
    // specification … can be sized down", so a type that shrinks neither dimension is no
    // rightsizing option. An instance whose type does NOT carry the workload is sized up, and
    // then every type that does carry it is an option.
    let current_carries = carries(required_vcpus, observed.current.vcpus)
        && carries(required_memory_gib, observed.current.memory_gib);
    // The catalog is walked by the capacities each published type offers, and a configuration is
    // built only for a type that wins its architecture, so the pass costs the catalog's own size
    // and allocates per OPTION rather than per candidate.
    let mut best: Vec<(&'static ec2::state::InstanceTypeRecord, f64, f64)> = Vec::new();
    for published in instance_type_catalog() {
        if published.instance_type == observed.current.instance_type {
            continue;
        }
        let vcpus = f64::from(published.default_vcpus.max(0));
        let memory_gib = memory_gib(published.memory_mib);
        if !carries(required_vcpus, vcpus) || !carries(required_memory_gib, memory_gib) {
            continue;
        }
        if current_carries
            && vcpus >= observed.current.vcpus
            && memory_gib >= observed.current.memory_gib
        {
            continue;
        }
        let architecture = vendor_architecture(&published.architecture);
        match best
            .iter_mut()
            .find(|(held, _, _)| vendor_architecture(&held.architecture) == architecture)
        {
            // The smaller of two candidates of one architecture is the one the analysis would
            // move the workload to, and the cheaper where they are the same size — which, since
            // an hour is priced on the capacity the type provides, is the same type.
            Some(held) if (vcpus, memory_gib) < (held.1, held.2) => *held = (published, vcpus, memory_gib),
            Some(_) => {}
            None => best.push((published, vcpus, memory_gib)),
        }
    }
    let mut options: Vec<InstanceConfiguration> = best
        .into_iter()
        .map(|(published, _, _)| type_configuration(published, windows_licence))
        .collect();
    options.sort_by(|left, right| {
        left.hourly_price
            .partial_cmp(&right.hourly_price)
            .unwrap_or(::std::cmp::Ordering::Equal)
            .then_with(|| left.instance_type.cmp(&right.instance_type))
    });
    options
}

/// The `FindingReasonCode`s behind `observed`'s finding.
///
/// The model declares two (`crate::ops::types::FINDING_REASON_CODE_VALUES`), and both are about
/// MEMORY: `MemoryUnderprovisioned` where the memory the analysed workload needs is more than
/// the instance type provides — "at least one specification does not meet the performance
/// requirements of your workload" — and `MemoryOverprovisioned` where the option the analysis
/// would move the instance to provides less memory than it has today, which is memory the
/// workload does not need. An instance whose memory the analysis observed nothing of carries
/// neither, because neither statement could be made about a resource nothing measured.
fn finding_reason_codes(
    observed: &ObservedInstance,
    preferences: &EffectivePreferences,
) -> Vec<String> {
    let Some(required) = observed.required_capacity(METRIC_MEMORY, preferences) else {
        return Vec::new();
    };
    let provided = observed.current.memory_gib;
    if required > provided * (1.0 + SIZING_TOLERANCE) {
        return vec![METRIC_REASON_MEMORY_UNDERPROVISIONED.to_string()];
    }
    let shrinks = observed
        .recommended_configuration()
        .is_some_and(|option| option.memory_gib < provided);
    if shrinks {
        return vec![METRIC_REASON_MEMORY_OVERPROVISIONED.to_string()];
    }
    Vec::new()
}

/// The `CurrentPerformanceRisk` `observed` runs: how close the peaks observed on it came to the
/// capacity its own instance type provides, on this service's one risk scale
/// ([`performance_risk_score`]), reported in the band the model names it by
/// ([`performance_risk_band`]) — so an instance's risk and a database's mean the same thing.
///
/// The peaks read are the ones measured as a share of a resource the instance TYPE sizes
/// ([`metric_sized_by_instance_type`]): a metric measuring the workload's own traffic is a
/// quantity with no capacity to be close to. An instance is as risky as its most loaded
/// dimension, the same rule an option's risk follows
/// ([`ObservedInstance::option_performance_risk`]).
fn current_performance_risk(observed: &ObservedInstance) -> String {
    let peak = observed
        .utilization
        .iter()
        .filter(|metric| metric.statistic == METRIC_STATISTIC_MAXIMUM)
        .filter(|metric| metric_sized_by_instance_type(&metric.name))
        .map(|metric| metric.value)
        .fold(0.0_f64, f64::max);
    performance_risk_band(performance_risk_score(peak, UTILIZATION_PERCENTAGE_CEILING)).to_string()
}

/// The instance types a rightsizing recommendation's options are chosen from, sorted by type
/// name: every CURRENT-GENERATION instance type the Amazon EC2 catalog publishes a capacity for.
///
/// Read from the service that publishes instance types
/// (`ec2::ops::types::INSTANCE_TYPE_VALUES` through `ec2::state::instance_type_record`, the
/// same catalog a preferred-resource value is resolved against
/// [`super::preferred_resources`]), so a type this analysis recommends is a type Amazon EC2
/// itself names. A PREVIOUS-generation type is not among them: Compute Optimizer rightsizes onto
/// the generation an instance can be launched with today, so the options it reports are
/// current-generation types.
///
/// Built once, on first use, because it is a fact of the model rather than of the account; in
/// name order so the cheapest-fitting candidate of an architecture is the same one on every
/// read when two types are priced alike.
fn instance_type_catalog() -> &'static [ec2::state::InstanceTypeRecord] {
    static CATALOG: LazyLock<Vec<ec2::state::InstanceTypeRecord>> = LazyLock::new(|| {
        let mut catalog: Vec<ec2::state::InstanceTypeRecord> =
            ec2::ops::types::INSTANCE_TYPE_VALUES
                .iter()
                .filter_map(|instance_type| ec2::state::instance_type_record(instance_type))
                .filter(|published| published.current_generation)
                .collect();
        catalog.sort_by(|left, right| left.instance_type.cmp(&right.instance_type));
        catalog
    });
    CATALOG.as_slice()
}
