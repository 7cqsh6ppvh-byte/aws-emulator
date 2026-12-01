// SPDX-License-Identifier: CC0-1.0

//! The `AWS/EC2` series a RUNNING instance publishes about ITSELF: the instance metric
//! families, the cadence the instance's monitoring state selects them at, and where they are
//! stored.
//!
//! # What the series are
//!
//! Amazon EC2 publishes each of these measurements of one instance as its own `AWS/EC2`
//! metric, dimensioned on exactly that instance ([`INSTANCE_ID_DIMENSION`]) and measured in
//! that metric's own unit ([`INSTANCE_METRICS`] is the catalog, with the unit of each entry).
//! Those series are what a CPU dashboard plots and what every instance alarm — including the
//! ones a scaling policy or an EC2 instance action is built from — is evaluated against, so an
//! instance whose metrics are never published has no utilisation to graph and no breach to
//! fire on.
//!
//! # The aggregate series beside them
//!
//! A measurement of one instance is also a contribution to the series of the instances it is
//! one OF, which is what the aggregate dimensions select: "`InstanceType`: This dimension
//! filters the data you request for all instances running with this specified instance type"
//! and "`ImageId`: This dimension filters the data you request for all instances running this
//! Amazon EC2 Amazon Machine Image (AMI)", both "available for instances with detailed
//! monitoring enabled" (Amazon EC2 User Guide, instance metric dimensions). So a guest
//! measurement of an instance with DETAILED monitoring is published a second and a third time,
//! into the series dimensioned on that instance's type ([`INSTANCE_TYPE_DIMENSION`]) and on
//! the image it was launched from ([`IMAGE_ID_DIMENSION`]) — one contribution per instance per
//! period, so the statistics a reader takes of an aggregate period are the statistics of the
//! instances that were measured in it: its `SampleCount` is how many of them there were, its
//! `Maximum` the largest reading any of them took. An instance with BASIC monitoring
//! contributes to neither, which is what makes those dimensions a thing detailed monitoring
//! buys, and a status check's verdict contributes to neither either: it is a verdict about one
//! named instance rather than a quantity measured on a guest.
//!
//! # When a sample happens
//!
//! At the cadence the instance's MONITORING STATE selects, which is the distinction between
//! basic and detailed monitoring: "Basic monitoring | Status check metrics are available in
//! 1-minute periods. All other metrics are available in 5-minute periods" against "Detailed
//! monitoring | You can get metrics in 1-minute periods" (Amazon EC2 User Guide, instance
//! monitoring). So
//!
//! * every metric of an instance with detailed monitoring is published once per
//!   [`DETAILED_MONITORING_PERIOD`];
//! * the status-check metrics of an instance with basic monitoring are published once per
//!   [`STATUS_CHECK_PERIOD`] all the same, because those are available in 1-minute periods
//!   under basic monitoring too;
//! * every other metric of an instance with basic monitoring is published once per
//!   [`BASIC_MONITORING_PERIOD`].
//!
//! The periods are the windows of the WALL CLOCK whose bounds are multiples of the period's own
//! length, the grid CloudWatch itself aggregates a period on ("CloudWatch aggregates data points
//! based on the length of the period that you specify", `GetMetricStatistics`), and one reading
//! measures ONE of those windows. A datapoint carries the instant that window BEGINS — "The time
//! stamp used for the data point" (`Datapoint$Timestamp`), which is the stamp every reader of a
//! period folds a datapoint under — so the stamps of a 5-minute series are 5-minute boundaries
//! and a datapoint stamped off that grid can only be a reading of a 1-minute window.
//!
//! A WHOLE window is only a reading once it is OVER: the quantity a reading measures is measured
//! ACROSS that window, so the window the clock is still inside has not been measured yet and the
//! reading due at any instant is the last window that has ELAPSED ([`due_period_start`]) — the
//! same rule the volume series of this store are published by ([`super::volume_telemetry`]). A
//! reader therefore sees a series that stops one whole period behind the clock, and a 5-minute
//! series lags five minutes behind it where a 1-minute series lags one: at any instant a
//! 300-second window of a basic-monitoring series holds at most the one reading its period owes,
//! while a detailed one holds the five of its minutes. One window yields one reading however
//! often the sampler looks ([`ComAmazonawsEc2Amazonec2State::instance_metric_periods`] remembers
//! which window each series was last read for), so a period holds one reading of one instance
//! rather than as many as something happened to look.
//!
//! The window a series became MEASURABLE on an instance inside is the exception, because it is not
//! a whole window of that series at all: what there is to measure of it is what happened between
//! the instant the series became measurable and the instant the reading is taken, and that much has
//! been measured already. A guest measurement becomes measurable when the guest comes UP, and a
//! status check when it reaches a VERDICT ([`measurable_from`]) — "it can take a few minutes for
//! the instance to pass its status checks" (Amazon EC2 User Guide, status checks), and a check with
//! no verdict has none to publish for any window. So the reading of that PARTIAL window is owed as
//! soon as the series is measurable ([`owed_windows`]), which is what lets a client that has just
//! launched an instance read its series rather than wait a whole period for the series to exist at
//! all. It is one reading like any other — stamped with the window's own start, so it sits on that
//! cadence's grid, and taken once — and every LATER window of the same series is whole, so from the
//! second reading on the series advances one window per period, one period behind the clock.
//!
//! Only a RUNNING instance publishes: these measurements are taken on a guest that is up, so
//! an instance that is pending, stopped or terminated has nothing measuring it and no datapoint
//! at the instants it was not running at — which is what tells an idle instance from one that
//! is not there. That is a fact of each DATAPOINT and not only of the series as a whole: a
//! window is a reading of this instance only if its guest was up inside that window
//! ([`was_measured_in`]), so the series carries nothing for a window the instance did not exist
//! in and nothing for one it spent stopped, and the first reading of a freshly launched instance
//! is the window it came up in — measured across the part of it the guest was up for, as the
//! reading of the window a guest is taken away in is measured across the part it was up for.
//! Publication resumes with the instance: one started again is running again, so the next window
//! it is running in carries its reading.
//!
//! Three things drive those samples, and none of them decides WHICH window a sample is due for —
//! [`owed_windows`] alone decides that, so what they change is only how soon after a window owes
//! its reading that reading is taken:
//!
//! * [`publish_instance_metrics`], called from the one seam every request of this service
//!   passes through ([`crate::service`]), so what the request left the account's instances in
//!   is sampled as part of serving it;
//! * [`drive_instance_metric_clock`], the one bounded in-process task per store, which keeps
//!   sampling while the store holds a running instance;
//! * [`register_as_a_due_metric_publisher`], which records this service in the engine's register
//!   of the publishers that owe CloudWatch datapoints to the clock
//!   ([`::service_common::due_metric_publishers`]), so the service that answers a METRIC READ
//!   asks for these readings before it answers.
//!
//! The last of those is what makes the cadence observable to a client at all. A client watching
//! an instance's utilisation makes no further EC2 call before it looks for the next datapoint —
//! it reads the series through CloudWatch — so a series driven by this service's own traffic
//! alone stops at the last EC2 call, and one driven by a best-effort in-process task stops
//! wherever that task did. The reading of a period that has closed is owed by the clock whether
//! or not anybody called, so it is in the series by the time anything reads it.
//!
//! # The agent's series travel the same way
//!
//! A guest may also hold the CLOUDWATCH AGENT ([`super::guest_cloudwatch_agent`]), which
//! publishes the series its own configuration declares — measurements of the machine no API of
//! this account can derive, and the StatsD values its listener received. Those are datapoints
//! of the same account's metric store, due at the agent's own interval rather than at the
//! instance's monitoring cadence, so they are collected and appended by the two seams above
//! ([`due_agent_samples`]) instead of by a second clock over the same store.
//!
//! # What one sample says
//!
//! Each metric is a measurement taken on the instance's GUEST, and this emulator runs no guest
//! workload at all — so in every period the quantity each of them measures is zero, which is
//! what each metric's own definition says for exactly that period: `CPUUtilization` is "the
//! percentage of allocated EC2 compute units that are currently in use on the instance" and
//! nothing is using any of them, `NetworkIn`/`NetworkOut` are "the number of bytes received
//! on"/"sent out on all network interfaces by the instance" in the period and no byte crossed
//! one, the disk metrics are the operations "completed" and the bytes "read from"/"written to"
//! the instance's volumes in the period and none completed, and `MetadataNoToken` is the number
//! of accesses to the metadata service "without a token", of which the guest made none. Any
//! other number would be a measurement of work nothing performed, which a client could not tell
//! from a measured one.
//!
//! The status-check metrics are NOT that: they report the verdict of a check this service
//! really performs on the instance ([`super::instance_status_checks`]), as the 0 or 1 the
//! metric is defined to carry ("0 (passed) or 1 (failed)"), and an instance whose checks have
//! not reached a verdict yet — a guest still initializing — has no verdict to publish and so no
//! datapoint in that period.
//!
//! Nothing here fails a request: the datapoints are published off the answer, so a CloudWatch
//! store this engine does not hold, or one at capacity, drops the sample and the request is
//! answered as it was.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch;

use super::{
    instance_status_checks, service_state, ComAmazonawsEc2Amazonec2State, InstanceRecord,
    InstanceStateName, MONITORING_STATE_DISABLING, MONITORING_STATE_ENABLED, STATUS_CHECK_SPAN,
    SUMMARY_STATUS_IMPAIRED, SUMMARY_STATUS_OK,
};

/// The namespace Amazon EC2 publishes an instance's own metrics under.
pub const NAMESPACE: &str = "AWS/EC2";

/// The dimension an instance's OWN series is dimensioned on: "`InstanceId`: This dimension
/// filters the data you request for only the identified instance" (Amazon EC2 User Guide,
/// instance metric dimensions).
pub const INSTANCE_ID_DIMENSION: &str = "InstanceId";

/// The dimension the series of every instance of ONE instance type is rolled up under:
/// "`InstanceType`: This dimension filters the data you request for all instances running
/// with this specified instance type ... available for instances with detailed monitoring
/// enabled" (Amazon EC2 User Guide, instance metric dimensions).
pub const INSTANCE_TYPE_DIMENSION: &str = "InstanceType";

/// The dimension the series of every instance launched from ONE image is rolled up under:
/// "`ImageId`: This dimension filters the data you request for all instances running this
/// Amazon EC2 Amazon Machine Image (AMI) ... available for instances with detailed monitoring
/// enabled" (Amazon EC2 User Guide, instance metric dimensions).
pub const IMAGE_ID_DIMENSION: &str = "ImageId";

/// The `StandardUnit` value a percentage is published in.
pub const PERCENT_UNIT: &str = "Percent";

/// The `StandardUnit` value a number of bytes is published in.
pub const BYTES_UNIT: &str = "Bytes";

/// The `StandardUnit` value a number of things is published in.
pub const COUNT_UNIT: &str = "Count";

/// Which CADENCE CLASS a metric belongs to: what decides how often it is published, and what
/// its reading is OF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricClass {
    /// A measurement of the guest, published once per period of the instance's monitoring
    /// state: [`BASIC_MONITORING_PERIOD`] under basic monitoring and
    /// [`DETAILED_MONITORING_PERIOD`] under detailed.
    Instance,
    /// The verdict of the status check `which`, "available in 1-minute periods" under basic
    /// monitoring as well as detailed, so always published once per [`STATUS_CHECK_PERIOD`].
    StatusCheck(StatusCheck),
}

/// Which check a status-check metric reports the verdict of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCheck {
    /// The host the instance runs on (`StatusCheckFailed_System`).
    System,
    /// The instance's own software and network stack (`StatusCheckFailed_Instance`).
    Instance,
    /// Both of them at once: "reports whether the instance has passed both the instance status
    /// check and the system status check" (`StatusCheckFailed`), so it fails when either half
    /// did and has a verdict only once both halves have one.
    Both,
}

/// One metric of the `AWS/EC2` instance metric families: its name, the unit it is measured in
/// and the cadence class it is published at.
#[derive(Debug, Clone, Copy)]
pub struct InstanceMetric {
    /// The `MetricName` the series is published under.
    pub name: &'static str,
    /// The `StandardUnit` its datapoints carry.
    pub unit: &'static str,
    /// Which cadence class it belongs to ([`MetricClass`]).
    pub class: MetricClass,
}

/// The metrics a running instance publishes, with the unit of each.
///
/// The catalog and every unit in it come from the metrics Amazon EC2 documents for one INSTANCE
/// (Amazon EC2 User Guide, "Instance metrics" and "Status check metrics"); they are documented
/// metrics rather than Smithy shapes, so there is no model member to read them from. Only the
/// metrics EVERY instance publishes are here: the CPU-credit metrics of a burstable instance
/// measure credits a guest earns and spends, of which this store observes neither, and
/// `StatusCheckFailed_AttachedEBS` reports an attached-volume status this service does not
/// measure at all ([`super::instance_status_checks`] reports none), so neither is claimed.
pub const INSTANCE_METRICS: &[InstanceMetric] = &[
    InstanceMetric {
        name: "CPUUtilization",
        unit: PERCENT_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "NetworkIn",
        unit: BYTES_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "NetworkOut",
        unit: BYTES_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "NetworkPacketsIn",
        unit: COUNT_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "NetworkPacketsOut",
        unit: COUNT_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "DiskReadOps",
        unit: COUNT_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "DiskWriteOps",
        unit: COUNT_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "DiskReadBytes",
        unit: BYTES_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "DiskWriteBytes",
        unit: BYTES_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "MetadataNoToken",
        unit: COUNT_UNIT,
        class: MetricClass::Instance,
    },
    InstanceMetric {
        name: "StatusCheckFailed",
        unit: COUNT_UNIT,
        class: MetricClass::StatusCheck(StatusCheck::Both),
    },
    InstanceMetric {
        name: "StatusCheckFailed_Instance",
        unit: COUNT_UNIT,
        class: MetricClass::StatusCheck(StatusCheck::Instance),
    },
    InstanceMetric {
        name: "StatusCheckFailed_System",
        unit: COUNT_UNIT,
        class: MetricClass::StatusCheck(StatusCheck::System),
    },
];

/// The period an instance with DETAILED monitoring publishes every metric at: "Detailed
/// monitoring | You can get metrics in 1-minute periods".
pub const DETAILED_MONITORING_PERIOD: Duration = Duration::from_secs(60);

/// The period an instance with BASIC monitoring publishes its guest measurements at: "All other
/// metrics are available in 5-minute periods".
pub const BASIC_MONITORING_PERIOD: Duration = Duration::from_secs(300);

/// The period the status-check metrics are published at, whatever the monitoring state: "Status
/// check metrics are available in 1-minute periods".
pub const STATUS_CHECK_PERIOD: Duration = Duration::from_secs(60);

/// The `StorageResolution` these datapoints are published at, in seconds: the regular
/// resolution, "which CloudWatch stores at 1-minute resolution"
/// (`MetricDatum$StorageResolution`).
const STANDARD_STORAGE_RESOLUTION_SECONDS: i32 = 60;

/// How often the clock looks at the store for a sample that has come due.
///
/// Not a publishing schedule — what is published is decided by [`owed_windows`] alone —
/// only how soon after a window owes its reading that reading is taken. Far shorter than
/// the shortest period above, so no period waits long for the reading it owes.
const SAMPLE_TICK: Duration = Duration::from_secs(5);

/// How long a running clock's claim on the store stands before another call may start one.
///
/// Several ticks long, so a clock that is merely busy keeps its claim.
const CLOCK_LEASE: Duration = Duration::from_secs(30);

/// How many times one clock wakes up before it stands down.
///
/// A backstop, not a schedule: it bounds the work one request can start. Whatever the clock has
/// not reached when it is spent is sampled by the next clock — every request starts one if none
/// is running — or by the next request's own publish.
const MAX_CLOCK_WAKE_UPS: usize = 720;

/// Whether `monitoring_state` is DETAILED monitoring: the state an instance is in while every
/// one of its metrics is published at the 1-minute cadence.
///
/// `enabled` is detailed monitoring in force, and so is `disabling`: that is the transient state
/// of an `UnmonitorInstances` whose move to `disabled` the clock still owes, so detailed
/// monitoring has not been taken away yet. `pending` is the mirror of it on the way up — a
/// `MonitorInstances` whose move to `enabled` is still owed — which is not detailed monitoring
/// yet, so the instance is still publishing at the basic cadence.
pub fn is_detailed_monitoring(monitoring_state: &str) -> bool {
    monitoring_state == MONITORING_STATE_ENABLED || monitoring_state == MONITORING_STATE_DISABLING
}

/// The period `metric` is published at for an instance whose monitoring state is
/// `monitoring_state`.
pub fn publish_period(metric: &InstanceMetric, monitoring_state: &str) -> Duration {
    match metric.class {
        MetricClass::StatusCheck(_) => STATUS_CHECK_PERIOD,
        MetricClass::Instance if is_detailed_monitoring(monitoring_state) => {
            DETAILED_MONITORING_PERIOD
        }
        MetricClass::Instance => BASIC_MONITORING_PERIOD,
    }
}

/// The START of the `period`-long window `at` falls in, as epoch seconds.
///
/// The windows are anchored at multiples of the period, which is how CloudWatch aggregates one,
/// so this is the last BOUNDARY of that period the clock has passed — the window the clock is
/// still inside, which has not been measured yet ([`due_period_start`]).
pub fn period_start(at: SystemTime, period: Duration) -> i64 {
    let seconds = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let length = period.as_secs().max(1);
    i64::try_from(seconds - seconds % length).unwrap_or_default()
}

/// The window whose reading is DUE at `at`, as the epoch second it BEGINS at — the time stamp
/// that reading's datapoint carries.
///
/// A reading measures a whole `period`-long window of the wall clock, so the window the clock is
/// still inside is not a reading yet: the one due at any instant is the last window that has
/// ELAPSED, which begins one period before the boundary the clock has just passed. That is why a
/// reader sees a series that stops one whole period behind the clock, and why a 5-minute series
/// lags five minutes behind it where a 1-minute series lags one.
fn due_period_start(at: SystemTime, period: Duration) -> i64 {
    period_start(at, period).saturating_sub(period_secs(period))
}

/// The instant the `period`-long window beginning at `period_start_secs` is OVER: the boundary
/// the reading of that window is taken at.
fn period_end(period_start_secs: i64, period: Duration) -> i64 {
    period_start_secs.saturating_add(period_secs(period))
}

/// `period` as the whole seconds the window grid is laid out in.
fn period_secs(period: Duration) -> i64 {
    i64::try_from(period.as_secs().max(1)).unwrap_or(1)
}

/// One datapoint an instance owes: which series it belongs to, what it measured and the window
/// it is a reading of.
#[derive(Debug, Clone)]
struct DueSample {
    /// The instance the series is dimensioned on.
    instance_id: String,
    /// The metric it is a reading of.
    metric: &'static InstanceMetric,
    /// The value that reading took.
    value: f64,
    /// The instant the window it measures begins at, which is the time stamp it carries.
    period_start_secs: i64,
    /// The AGGREGATE series this reading is also a contribution to, as `(dimension name,
    /// dimension value)` — empty for a reading that is published under the instance's own
    /// dimension alone ([`aggregate_dimensions`]).
    aggregates: Vec<(&'static str, String)>,
}

/// Publish every `AWS/EC2` datapoint the account's instances owe, and answer whether this store
/// holds an instance that is publishing at all.
///
/// Call it with NO store lock held: it takes this service's lock to read the instances and
/// CloudWatch's to append the datapoints, one after the other. The answer is what tells the
/// clock whether there is anything left to sample — a store with no running instance publishes
/// nothing until a request starts one.
pub fn publish_instance_metrics<Eng: Send + Sync + 'static>(engine: &Eng) -> bool {
    publish_instance_metrics_at(engine, SystemTime::now())
}

/// The same publish as [`publish_instance_metrics`], for the instant `now`.
///
/// The instant is a parameter so that one definition serves the request seam, the clock and a
/// test that drives the cadence over a span of periods without waiting for them to pass; every
/// caller in `src/` passes the wall clock.
pub fn publish_instance_metrics_at<Eng: Send + Sync + 'static>(
    engine: &Eng,
    now: SystemTime,
) -> bool {
    let Some(state) = service_state(engine) else {
        return false;
    };
    let (samples, agent_samples, publishing) = {
        let mut store = state.lock();
        // Every move the clock already owed is materialised before the instances are read: an
        // instance whose launch has come due is RUNNING at this instant whether or not anybody
        // called, and so is the monitoring move that selects its cadence.
        store.materialize_due_transitions();
        let samples = due_samples(&mut store, now);
        // What the CloudWatch agent in each guest owes at this instant, which is due at its
        // own interval rather than at the instance's cadence ([`due_agent_samples`]), and the
        // datapoints the account's VOLUMES owe for the I/O their guests performed on them, which
        // are measurements of operations that already happened
        // ([`super::volume_telemetry::due_volume_samples`]).
        let mut agent_samples = due_agent_samples(&mut store, now);
        agent_samples.extend(super::volume_telemetry::due_volume_samples(&mut store, now));
        let publishing = store.instances.values().any(publishes_metrics);
        (samples, agent_samples, publishing)
    };
    if !samples.is_empty() {
        append(engine, &samples, now);
    }
    if !agent_samples.is_empty() {
        append_agent_samples(engine, &agent_samples, now);
    }
    publishing
}

/// The datapoints the CLOUDWATCH AGENT in each of this store's guests owes at `now`, recording
/// what it publishes as taken.
///
/// Only a RUNNING instance has a guest, and only a guest whose agent was started and configured
/// has an agent collecting at all ([`super::guest_cloudwatch_agent::due_samples`], which states
/// what one of those datapoints is). What each measurement reads is computed from the machine
/// — its memory and its root filesystem — so the series the agent publishes and what the
/// guest's own programs report about the same machine are one fact.
fn due_agent_samples(
    store: &mut ComAmazonawsEc2Amazonec2State,
    now: SystemTime,
) -> Vec<super::guest_cloudwatch_agent::AgentSample> {
    // What each running agent MEASURES, read while the whole store is to hand: the instance's
    // own record, its instance type's published memory and its root volume's size all have to
    // be read before the instance is taken for the collection itself.
    let measuring: Vec<(String, super::guest_cloudwatch_agent::GuestMeasurements)> = store
        .instances
        .values()
        .filter(|instance| {
            publishes_metrics(instance) && instance.guest_runtime.cloudwatch_agent.is_running()
        })
        .map(|instance| {
            (
                instance.instance_id.clone(),
                guest_measurements(store, instance),
            )
        })
        .collect();
    let mut samples: Vec<super::guest_cloudwatch_agent::AgentSample> = Vec::new();
    for (instance_id, measurements) in measuring {
        let Some(instance) = store.instances.get_mut(&instance_id) else {
            continue;
        };
        samples.extend(super::guest_cloudwatch_agent::due_samples(
            &mut instance.guest_runtime.cloudwatch_agent,
            &measurements,
            now,
        ));
    }
    samples
}

/// What the agent in the guest of `instance` can measure of that machine: its memory
/// ([`super::guest_memory`]) and its root filesystem ([`super::guest_filesystem`]), both read
/// off the stored instance.
fn guest_measurements(
    store: &ComAmazonawsEc2Amazonec2State,
    instance: &InstanceRecord,
) -> super::guest_cloudwatch_agent::GuestMeasurements {
    // What the machine's own storage accounts for: the files it holds and the space its
    // programs reserved, which is the ONE reading the guest's own `df` reports as well.
    let stored_bytes =
        super::guest_filesystem::storage_bytes(&instance.guest_files, &instance.guest_runtime);
    super::guest_cloudwatch_agent::GuestMeasurements {
        memory: super::guest_memory::guest_memory(
            super::instance_type_record(&instance.instance_type).map(|record| record.memory_mib),
        ),
        filesystem: super::guest_cloudwatch_agent::GuestFilesystem::of(
            store
                .launched_root_device(instance.image_id.as_deref())
                .and_then(|(_device, ebs)| ebs.volume_size),
            stored_bytes,
        ),
    }
}

/// Append the datapoints a guest's own activity owes to the CloudWatch metric store, and make the
/// alarms watching those series due for evaluation.
///
/// Two kinds travel this way, and both are measurements of things that already happened: what the
/// CloudWatch AGENT in a guest collected or received ([`super::guest_cloudwatch_agent`]) and the
/// I/O a guest performed on a VOLUME attached to it ([`super::volume_telemetry`]). Each carries the
/// namespace, the dimensions and the instant of its own measurement, so one append serves both.
///
/// The same store, through the same accessor, as the instance's own series
/// ([`append`]): a metric has one home, so these series and every reader of them cannot
/// drift. Each datapoint is ONE observation — a collection the agent took, a value its
/// listener received, or a transfer a guest performed — so a `Sum` over a period is what that
/// period's observations came to and an `Average` is their mean, exactly as a published datapoint
/// of the same series is.
fn append_agent_samples<Eng: Send + Sync + 'static>(
    engine: &Eng,
    samples: &[super::guest_cloudwatch_agent::AgentSample],
    at: SystemTime,
) {
    let Some(state) = cloudwatch::state::service_state(engine) else {
        return;
    };
    let mut store = state.lock();
    let mut written: Vec<cloudwatch::state::WrittenSeries> = Vec::new();
    for sample in samples {
        #[allow(clippy::cast_precision_loss)]
        let datum = cloudwatch::state::StoredDatum {
            timestamp_secs: sample.at_secs as f64,
            sample_count: 1.0,
            sum: sample.value,
            minimum: sample.value,
            maximum: sample.value,
            unit: sample.unit.clone(),
            storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
        };
        let key = cloudwatch::state::MetricKey {
            namespace: sample.namespace.clone(),
            metric_name: sample.metric_name.clone(),
            dimensions: sample.dimensions.clone(),
        };
        let unit = datum.unit().to_string();
        if store.append_datapoints(key.clone(), vec![datum]).is_err() {
            // The metric store holds no more series. Whatever request this reading came off was
            // already answered, so nothing is failed for it; the dropped reading is reported
            // where a developer can see it.
            ::tracing::warn!(
                namespace = %sample.namespace,
                metric = %sample.metric_name,
                "the CloudWatch metric store is at capacity, so this guest measurement was not \
                 published"
            );
            continue;
        }
        written.push(cloudwatch::state::WrittenSeries {
            key,
            units: vec![unit],
        });
    }
    store.make_alarms_due(&written, epoch_secs(at));
}

/// The owner this service's instance-metric publisher is recorded under in the engine's register
/// of due-datapoint publishers ([`::service_common::due_metric_publishers`]).
///
/// Names the SERIES it publishes rather than the service, because that is what the register is a
/// register of, and it is a `&'static str` of this crate, so no request text can reach the key.
const DUE_PUBLISHER_OWNER: &str = "AWS/EC2 instance metrics";

/// Record this service as a publisher that owes `AWS/EC2` datapoints to the clock, which it does
/// when it is mounted on the engine ([`crate::service::EmulatedService::new`]).
///
/// What it then owes, whenever it is asked, is exactly what [`publish_instance_metrics`]
/// publishes: the reading of every period of every running instance's cadence that has already
/// closed and has not been read yet. The service that answers a metric READ asks the register
/// before it answers, so a client that reads an instance's series and calls nothing of this
/// service still sees every reading the clock had made due by the instant of its read.
pub fn register_as_a_due_metric_publisher<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let Some(register) =
        ::service_common::due_metric_publishers::DueMetricPublishers::of(engine)
    {
        register.registering(DUE_PUBLISHER_OWNER, publish_due_instance_metrics);
    }
}

/// The registered publisher itself: the readings the account's instances owe at the instant the
/// register asks for them.
///
/// A free function of the shared engine, so the register holds no handle on the engine it lives
/// in and nothing of this service outlives it.
fn publish_due_instance_metrics(engine: &::engine::InMemoryEngine) {
    publish_instance_metrics(engine);
}

/// Start the one in-process task that keeps sampling this store's instances, and stands down
/// once none publishes or its wake-ups are spent.
///
/// At most one clock runs per store ([`CLOCK_LEASE`]), and with no async runtime to spawn onto
/// there is no clock — the series are then published by the next request alone, as
/// [`publish_instance_metrics`] always does.
pub fn drive_instance_metric_clock<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) {
    let Some(state) = service_state(&**engine) else {
        return;
    };
    let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
        return;
    };
    if !claim_clock(&mut state.lock(), SystemTime::now()) {
        return;
    }
    let engine = Arc::clone(engine);
    let handle = runtime.spawn(async move {
        for _ in 0..MAX_CLOCK_WAKE_UPS {
            // Every wake-up waits, so a store with nothing to sample costs a yield rather than
            // a spin, and the runtime is handed back in between.
            ::tokio::time::sleep(SAMPLE_TICK).await;
            let publishing = publish_instance_metrics(&*engine);
            if !renew_clock(&*engine, publishing) {
                return;
            }
        }
        release_clock(&*engine);
    });
    // The handle is kept in the store, so this task can be stopped: the next claim aborts a
    // clock that outlived its lease ([`claim_clock`]).
    state.lock().instance_metric_clock = Some(handle);
}

/// Whether `instance` is publishing its own series at all: only a RUNNING instance is being
/// measured.
fn publishes_metrics(instance: &InstanceRecord) -> bool {
    instance.state == InstanceStateName::Running
}

/// The datapoints the instances of `store` owe at `now`, and the windows they were read for
/// recorded as taken — so each window of each series yields exactly one.
///
/// The bookkeeping of instances this store no longer holds goes with them, so a terminated
/// instance that has been reclaimed leaves nothing behind.
fn due_samples(store: &mut ComAmazonawsEc2Amazonec2State, now: SystemTime) -> Vec<DueSample> {
    let ComAmazonawsEc2Amazonec2State {
        instances,
        instance_metric_periods,
        ..
    } = store;
    instance_metric_periods.retain(|instance_id, _| instances.contains_key(instance_id));
    let mut samples: Vec<DueSample> = Vec::new();
    for instance in instances.values() {
        if !publishes_metrics(instance) {
            continue;
        }
        let published = instance_metric_periods
            .entry(instance.instance_id.clone())
            .or_default();
        for metric in INSTANCE_METRICS {
            let period = publish_period(metric, &instance.monitoring_state);
            // The windows this series owes a reading of at this instant, oldest first: the last
            // one of this metric's period to have ELAPSED, and the one the clock is still inside
            // when this series became measurable inside it ([`owed_windows`]).
            for window in owed_windows(instance, metric, now, period) {
                // A window at or before the one this series was last read for is a window this
                // series has already passed — the same window looked at twice, or, right after a
                // monitoring move SHORTENED the periods it was read at, a coarse window whose
                // minutes were each read on their own — and a series gains no second reading of a
                // window it has passed.
                if published
                    .get(metric.name)
                    .is_some_and(|last_read| *last_read >= window.period_start_secs)
                {
                    continue;
                }
                // A guest that was up at no instant of the window was measured by nothing in it,
                // and the verdict a status check publishes for the window is the verdict it had
                // reached by the instant the reading is taken.
                if !was_measured_in(instance, window.taken_at) {
                    continue;
                }
                let Some(value) = measurement(instance, metric, window.taken_at) else {
                    continue;
                };
                published.insert(metric.name, window.period_start_secs);
                samples.push(DueSample {
                    instance_id: instance.instance_id.clone(),
                    metric,
                    value,
                    period_start_secs: window.period_start_secs,
                    aggregates: aggregate_dimensions(instance, metric),
                });
            }
        }
    }
    samples
}

/// One window a series owes a reading of: the instant that window BEGINS at, which is the stamp
/// the reading carries, and the instant the reading is TAKEN at.
#[derive(Debug, Clone, Copy)]
struct OwedWindow {
    /// The start of the window, as epoch seconds.
    period_start_secs: i64,
    /// The instant the reading of it is taken at — the window's close for a whole window, and the
    /// instant of the look for the partial one the clock is still inside.
    taken_at: SystemTime,
}

/// The windows of a `period`-long cadence whose reading `instance` owes for `metric` at `now`,
/// oldest first.
///
/// Two kinds of window can owe one:
///
/// * the last window to have ELAPSED ([`due_period_start`]). Its reading measures the whole of
///   it, so it is taken at the instant that window CLOSED — which is why a series stops one whole
///   period behind the clock.
/// * the window the clock is still INSIDE, when this series became measurable on the instance
///   inside it ([`measurable_from`]). That window is not a whole window of the series: what there
///   is to measure of it is what happened between the instant the series became measurable and the
///   instant the reading is taken, and that much is measured already, so its reading is owed as
///   soon as the series is measurable rather than a whole period later. It carries the window's own
///   start like every other reading, so it sits on the cadence's grid, and the bookkeeping of
///   windows already read is what keeps the whole-window rule from reading it a second time.
///
/// Both are listed whenever the second one applies, because which of them yields a reading is
/// decided where every other reason a window yields none is ([`was_measured_in`] and
/// [`measurement`], which the caller applies to each): a window the series was not measurable
/// across is no reading of it, whichever kind it is.
fn owed_windows(
    instance: &InstanceRecord,
    metric: &InstanceMetric,
    now: SystemTime,
    period: Duration,
) -> Vec<OwedWindow> {
    let elapsed = due_period_start(now, period);
    let mut windows = vec![OwedWindow {
        period_start_secs: elapsed,
        taken_at: instant_at(period_end(elapsed, period)),
    }];
    let current = period_start(now, period);
    if became_measurable_inside(instance, metric, current) {
        windows.push(OwedWindow {
            period_start_secs: current,
            taken_at: now,
        });
    }
    windows
}

/// Whether `metric` became measurable on `instance` INSIDE the window beginning at
/// `window_start_secs` — which is what makes that window a partial one for this series.
fn became_measurable_inside(
    instance: &InstanceRecord,
    metric: &InstanceMetric,
    window_start_secs: i64,
) -> bool {
    let window_start = instant_at(window_start_secs);
    measurable_from(instance, metric).is_some_and(|measurable| measurable >= window_start)
}

/// The instant `metric` became measurable on `instance`, or `None` for a guest that has not come
/// up at all.
///
/// A quantity measured ON the guest is measurable from the boot the guest actually had
/// ([`super::instance_boots`]), the same instant [`was_measured_in`] is measured from. A status
/// CHECK is measurable only once it has reached a VERDICT, which is [`STATUS_CHECK_SPAN`] past that
/// boot ([`super::instance_status_checks`], whose verdict this reads the same span off) — a check
/// still initializing publishes nothing for any window, so the window its verdict lands in is the
/// first one of its series.
fn measurable_from(instance: &InstanceRecord, metric: &InstanceMetric) -> Option<SystemTime> {
    let booted_at = super::instance_boots(instance)
        .last()
        .map(|boot| boot.booted_at)?;
    match metric.class {
        MetricClass::Instance => Some(booted_at),
        MetricClass::StatusCheck(_) => booted_at.checked_add(STATUS_CHECK_SPAN),
    }
}

/// The AGGREGATE series one reading of `metric` on `instance` is also a contribution to, as
/// `(dimension name, dimension value)`.
///
/// The two aggregate dimensions are "available for instances with detailed monitoring enabled"
/// (Amazon EC2 User Guide, instance metric dimensions — quoted in the module docs), so an
/// instance publishing at the basic cadence contributes to neither: there is no roll-up of a
/// measurement that was not taken every minute. What is rolled up is a quantity measured on the
/// guest; a status check's verdict is about one named instance, so it is published under that
/// instance's own dimension alone.
///
/// A dimension whose value this store does not hold for the instance — an instance with no
/// image recorded for it — yields no series rather than one dimensioned on nothing.
fn aggregate_dimensions(
    instance: &InstanceRecord,
    metric: &InstanceMetric,
) -> Vec<(&'static str, String)> {
    if !matches!(metric.class, MetricClass::Instance)
        || !is_detailed_monitoring(&instance.monitoring_state)
    {
        return Vec::new();
    }
    [
        (INSTANCE_TYPE_DIMENSION, Some(instance.instance_type.clone())),
        (IMAGE_ID_DIMENSION, instance.image_id.clone()),
    ]
    .into_iter()
    .filter_map(|(dimension, value)| {
        let value = value?;
        (!value.is_empty()).then_some((dimension, value))
    })
    .collect()
}

/// Whether the guest of `instance` was up inside the window whose reading is being taken at
/// `taken_at`.
///
/// A window this guest was up at no instant of is a window nothing of this instance was measured
/// in, so there is no reading of it: an instance that has just launched has no history of the
/// windows it did not exist in, and its series therefore carries nothing for a window wholly
/// before its launch. A guest that came up PART WAY through a window was measured in it all the
/// same — that part of it is what the window's reading measures — so the window a launch falls in
/// is the first reading of a freshly launched instance. The instant measured against is the boot
/// the guest actually had ([`super::instance_boots`]), which is also what the status checks are
/// measured from.
fn was_measured_in(instance: &InstanceRecord, taken_at: SystemTime) -> bool {
    super::instance_boots(instance)
        .last()
        .is_some_and(|boot| boot.booted_at < taken_at)
}

/// The instant the epoch second `secs` names, or the epoch itself for a second no instant can be
/// built from — a seconds count beyond what the platform's clock can represent is no instant to
/// take a reading at rather than a reason to unwind the sampler.
fn instant_at(secs: i64) -> SystemTime {
    SystemTime::UNIX_EPOCH
        .checked_add(Duration::from_secs(u64::try_from(secs).unwrap_or_default()))
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// What `metric` measures on `instance` as of `at`, or `None` when there is no measurement to
/// publish for it in this period.
///
/// Every guest measurement is zero for the reason the module docs give. A status-check metric
/// carries the verdict this service really reached for that check
/// ([`super::instance_status_checks`]), and a check that has reached no verdict yet — one whose
/// guest was still initializing — has nothing to publish for that period.
fn measurement(instance: &InstanceRecord, metric: &InstanceMetric, at: SystemTime) -> Option<f64> {
    let MetricClass::StatusCheck(which) = metric.class else {
        return Some(NOTHING_MEASURED);
    };
    let (system, instance_check) = instance_status_checks(instance, at);
    match which {
        StatusCheck::System => check_verdict(&system),
        StatusCheck::Instance => check_verdict(&instance_check),
        StatusCheck::Both => check_verdict(&system)
            .zip(check_verdict(&instance_check))
            .map(|(system, instance)| system.max(instance)),
    }
}

/// What one status check's summary publishes: 0 for a check that passed, 1 for one that failed,
/// and `None` for a summary that is no verdict at all — a check still initializing, or one that
/// does not apply.
fn check_verdict(summary: &crate::ops::types::InstanceStatusSummary) -> Option<f64> {
    match summary.status.as_deref()? {
        SUMMARY_STATUS_OK => Some(CHECK_PASSED),
        SUMMARY_STATUS_IMPAIRED => Some(CHECK_FAILED),
        _ => None,
    }
}

/// What every guest measurement of every instance this emulator holds measured: nothing, so
/// zero — see the module docs.
const NOTHING_MEASURED: f64 = 0.0;

/// What a status check that PASSED publishes: "0 (passed)" of "0 (passed) or 1 (failed)".
const CHECK_PASSED: f64 = 0.0;

/// What one that FAILED publishes: the "1 (failed)" of the same sentence.
const CHECK_FAILED: f64 = 1.0;

/// Append the samples to the CloudWatch metric store, and make the alarms watching those series
/// due for evaluation.
///
/// Each reading is appended to the instance's OWN series and to every aggregate series it is a
/// contribution to ([`DueSample::aggregates`]): CloudWatch aggregates the datapoints a period
/// holds, so one contribution per instance per period is what makes an aggregate period's
/// statistics the statistics of the instances measured in it.
///
/// The datapoints go into the CloudWatch emulator's OWN store — the same one `ListMetrics`,
/// `GetMetricStatistics` and the alarm evaluation read — so one metric has one home and the
/// publisher and its readers cannot drift. They never travel over `PutMetricData`, which refuses
/// a publish into a namespace the services own.
fn append<Eng: Send + Sync + 'static>(engine: &Eng, samples: &[DueSample], at: SystemTime) {
    let Some(state) = cloudwatch::state::service_state(engine) else {
        return;
    };
    let mut store = state.lock();
    let mut written: Vec<cloudwatch::state::WrittenSeries> = Vec::new();
    for sample in samples {
        let datum = cloudwatch::state::StoredDatum {
            // The instant the window this reading measures BEGINS at, which is the stamp
            // CloudWatch folds a reading of that window under, so an `Average`, a `Minimum` and a
            // `Maximum` over the window holding it all answer from this one datapoint.
            #[allow(clippy::cast_precision_loss)]
            timestamp_secs: sample.period_start_secs as f64,
            // One observation: the datapoint IS the reading taken of the instance.
            sample_count: 1.0,
            sum: sample.value,
            minimum: sample.value,
            maximum: sample.value,
            unit: Some(sample.metric.unit.to_string()),
            storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
        };
        let own = (INSTANCE_ID_DIMENSION, sample.instance_id.clone());
        for (dimension, value) in std::iter::once(own).chain(sample.aggregates.iter().cloned()) {
            let key = cloudwatch::state::MetricKey {
                namespace: NAMESPACE.to_string(),
                metric_name: sample.metric.name.to_string(),
                dimensions: [(dimension.to_string(), value)].into_iter().collect(),
            };
            if store
                .append_datapoints(key.clone(), vec![datum.clone()])
                .is_err()
            {
                // The metric store holds no more series. Whatever request this reading came off
                // was already answered, so nothing is failed for it; the dropped reading is
                // reported where a developer can see it.
                ::tracing::warn!(
                    instance = %sample.instance_id,
                    metric = %sample.metric.name,
                    dimension = %dimension,
                    "the CloudWatch metric store is at capacity, so this instance's measurement \
                     was not published"
                );
                continue;
            }
            written.push(cloudwatch::state::WrittenSeries {
                key,
                units: vec![sample.metric.unit.to_string()],
            });
        }
    }
    // An instance alarm is an alarm on one of these series, so the arriving datapoints are what
    // makes its next evaluation due — exactly as a published datapoint does.
    store.make_alarms_due(&written, epoch_secs(at));
}

/// `at` as the epoch seconds CloudWatch's own readers window by.
fn epoch_secs(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// Take the clock claim for this store when no clock holds a live lease, reporting whether the
/// caller may start one.
///
/// The task of a clock whose lease has lapsed without being released is ABORTED as the claim is
/// taken: such a clock has either ended already (where the abort does nothing) or is stuck, and
/// leaving a stuck one running beside the new one would be two clocks over one store.
fn claim_clock(store: &mut ComAmazonawsEc2Amazonec2State, now: SystemTime) -> bool {
    if store
        .instance_metric_clock_until
        .is_some_and(|until| now < until)
    {
        return false;
    }
    if let Some(previous) = store.instance_metric_clock.take() {
        previous.abort();
    }
    store.instance_metric_clock_until = now.checked_add(CLOCK_LEASE);
    true
}

/// Renew the running clock's lease, reporting whether it is to keep sampling.
///
/// A store with no instance that publishes has nothing to sample, so the clock releases its
/// claim and stands down; the next request starts one again.
fn renew_clock<Eng: Send + Sync + 'static>(engine: &Eng, publishing: bool) -> bool {
    let Some(state) = service_state(engine) else {
        return false;
    };
    let mut store = state.lock();
    if !publishing {
        release(&mut store);
        return false;
    }
    store.instance_metric_clock_until = SystemTime::now().checked_add(CLOCK_LEASE);
    true
}

/// Release the claim of a clock that has spent its wake-ups.
fn release_clock<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let Some(state) = service_state(engine) {
        release(&mut state.lock());
    }
}

/// Give up the clock claim: no clock holds the lease, and none holds a task either.
fn release(store: &mut ComAmazonawsEc2Amazonec2State) {
    store.instance_metric_clock_until = None;
    store.instance_metric_clock = None;
}
